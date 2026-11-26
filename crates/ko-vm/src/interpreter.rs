//! Bytecode interpreter loop (fetch / dispatch) for the KO Lang VM.
//!
//! ko-bytecode가 만든 [`Module`]을 실행한다(계획서 §4.2 Step 2.5.2의 마지막
//! 조각 — 이전에는 힙·값 모델만 존재하고 실행 루프가 없었다,
//! KO_LANG_REVIEW_2026-09-02.md B-1). 설계 규약:
//!
//! - 호출 프레임은 `Vec<Frame>`(힙)에 쌓인다 → 깊은 재귀에서도 네이티브
//!   스택 오버플로우가 나지 않으며, 한도(`MAX_FRAMES`) 초과 시
//!   [`VmError::StackOverflow`]로 명확히 실패한다.
//! - `JumpIfFalse`는 값을 **소비(pop)**한다. 컴파일러의 while/if/match
//!   드라이버와 일치하는 표준 의미론이다(패턴 컴파일 경로도 이에 맞춰
//!   정정됐다 — compile.rs Pat::Or/Tuple/Range).
//! - `print` 빌트인은 개행 없이, `println`은 개행을 붙여 출력 버퍼에
//!   적는다 — 트리 인터프리터와 동일한 관측 결과를 위해.
//! - GC는 기존 [`Heap`]의 mark-sweep을 그대로 쓴다: 값 스택 + 전역 +
//!   열린 업벨류를 루트로 잡고 임계점마다 수거한다.

use std::collections::HashMap;

use ko_bytecode::chunk::inst_size_at;
use ko_bytecode::{Constant, Module, Opcode as Op};

use crate::error::{display_value, truthy, values_equal, VmError, VmResult};
use crate::heap::Heap;
use crate::value::{Builtin, Obj, TaskError, TaskState, UpvalState, Value, WaitTarget};

/// 호출 프레임 한도. 힙 프레임이므로 네이티브 스택과 무관하며, 초과 시
/// 명확한 오류로 실패한다(무음 크래시 방지).
const MAX_FRAMES: usize = 100_000;

/// 한 명령 실행 결과 — 계속 진행하거나 프레임이 반환됐다.
enum Step {
    Continue,
    Returned(Value),
}

#[derive(Debug)]
struct Frame {
    func: u16,
    ip: usize,
    /// 이 프레임의 슬롯 0이 놓인 값 스택 인덱스. base-1에는 callee가
    /// 남아 있어 Return 시 함께 절단된다.
    base: usize,
    /// 클로저 업벨류 힙 인덱스(`Obj::Upvalue`). 일반 함수는 비어 있다.
    upvals: Vec<u32>,
}

/// 설치된 예외 핸들러(try/catch는 컴파일러가 아직 emit하지 않지만,
/// match 미일치 fallback의 `Throw`를 위해 명령 집합 전체를 지원한다).
#[derive(Debug, Clone, Copy)]
struct Handler {
    frame: usize,
    ip: usize,
    stack_len: usize,
}

pub struct Vm<'m> {
    module: &'m Module,
    stack: Vec<Value>,
    frames: Vec<Frame>,
    globals: HashMap<String, Value>,
    heap: Heap,
    /// 열린 업벨류: (값 스택 슬롯 절대 인덱스, 힙 인덱스).
    open_upvals: Vec<(usize, u32)>,
    handlers: Vec<Handler>,
    output: String,
    /// 등록된 전체 태스크(Value::Task) — GC 루트로도 사용된다.
    tasks: Vec<Value>,
    /// 핸들러 없는 throw가 방금 생산한 원본 값 — 태스크 경계를 넘어
    /// await가 재throw할 때 catch가 문자열이 아닌 원본 Value를 받도록
    /// 운반한다(route_throw → poll_task_step → schedule_until 체인).
    pending_thrown: Option<Value>,
    /// route_error가 예외를 라우팅한 핸들러의 프레임 인덱스 —
    /// 중첩 exec_until이 자기 callee 프레임이 언와인드됐는지 판별한다.
    unwind_to: Option<usize>,
}

impl<'m> Vm<'m> {
    pub fn new(module: &'m Module) -> Self {
        Self {
            module,
            stack: Vec::new(),
            frames: Vec::new(),
            globals: HashMap::new(),
            heap: Heap::new(),
            open_upvals: Vec::new(),
            handlers: Vec::new(),
            output: String::new(),
            tasks: Vec::new(),
            pending_thrown: None,
            unwind_to: None,
        }
    }

    /// 실행 중 모인 출력(print/println)을 빌려준다.
    pub fn output(&self) -> &str {
        &self.output
    }

    /// 출력 버퍼를 꺼낸다(이후 버퍼는 비어 있다).
    pub fn take_output(&mut self) -> String {
        std::mem::take(&mut self.output)
    }

    /// 모듈 엔트리(함수 0, `<main>` 스크립트 본문)를 실행한다.
    pub fn run(&mut self) -> VmResult<Value> {
        let base = self.stack.len();
        self.frames.push(Frame {
            func: 0,
            ip: 0,
            base,
            upvals: Vec::new(),
        });
        let result = self.exec_until(0);
        // await되지 않은 태스크도 종료 전 round-robin으로 drain한다.
        if result.is_ok() {
            self.drain_tasks()?;
        }
        result
    }

    /// `frames.len()`이 `depth`로 돌아올 때까지(=현재 최상위 프레임이
    /// 반환될 때까지) 명령을 실행한다. 일반 재귀 호출은 반복문으로
    /// 처리되어 네이티브 스택을 소모하지 않는다(빌트인이 클로저를
    /// 호출할 때만 이 루프를 재귀 사용 — 깊이는 빌트인 중첩에 비례).
    fn exec_until(&mut self, depth: usize) -> VmResult<Value> {
        loop {
            // 예외가 핸들러로 라우팅되며 callee 프레임이 제거됐다 —
            // 이 exec_until은 폐기하고 핸들러 프레임을 외부 루프가
            // 이어서 구동한다(프레임이 바닥나 "no active frame"이
            // 되는 것을 막는다).
            if self.frames.len() <= depth {
                return Ok(Value::Nil);
            }
            match self.step()? {
                Step::Continue => {}
                Step::Returned(v) => {
                    if self.frames.len() <= depth {
                        return Ok(v);
                    }
                    self.stack.push(v);
                }
            }
        }
    }

    /// 한 명령을 fetch/실행한다. 런타임 오류는 설치된 예외 핸들러로
    /// 라우팅된다(route_error) — 트리 인터프리터의 catch가 1/0 같은
    /// 런타임 오류도 잡는 것과 동작을 일치시키기 위함이다.
    fn step(&mut self) -> VmResult<Step> {
        let module = self.module;
        let Some(frame) = self.frames.last() else {
            return Err(VmError::Custom("no active frame".into()));
        };
        let (func, ip) = (frame.func, frame.ip);
        let bytes = module.function(func).chunk.bytes();
        if ip >= bytes.len() {
            return Err(VmError::Custom(format!(
                "missing Return at end of {}",
                module.function(func).name
            )));
        }
        let op_byte = bytes[ip];
        let op = Op::from_u8(op_byte).ok_or(VmError::InvalidOpcode(op_byte))?;

        // 피연산자를 미리 읽고 ip를 명령 끝으로 진행시킨다.
        let size = inst_size_at(bytes, ip).max(1);
        let next_ip = ip + size;
        let op_a16 = if bytes.len() >= ip + 3 {
            u16::from_le_bytes([bytes[ip + 1], bytes[ip + 2]])
        } else {
            0
        };
        let op_a8 = bytes.get(ip + 1).copied().unwrap_or(0);
        let frame = self.frames.last_mut().expect("checked above");
        frame.ip = next_ip;

        // KO_VM_TRACE=1 — 명령 추적(디버깅용, 평소 비활성).
        if let Ok("1") = std::env::var("KO_VM_TRACE").as_deref() {
            eprintln!("[{func:02} {ip:04}] {op:?} stack={:?}", self.stack);
        }

        match self.dispatch(op, ip, next_ip, op_a16, op_a8) {
            Ok(step) => Ok(step),
            Err(e) => self.route_error(e),
        }
    }

    /// 잡을 수 있는 오류를 가장 안쪽 핸들러로 전달한다. 잡힌 값은 오류
    /// 메시지 문자열이다. 핸들러가 없거나 내부 오류면 그대로 반환한다.
    fn route_error(&mut self, e: VmError) -> VmResult<Step> {
        // Unwind 센티널 — 이미 라우팅된 예외의 상위 정리 단계.
        // 상태를 건드리지 않고 외부 exec_until이 catch 코드를
        // 이어서 구동하게 한다.
        if matches!(e, VmError::Unwind) {
            return Ok(Step::Continue);
        }
        if !e.is_catchable() {
            return Err(e);
        }
        let Some(&handler) = self.handlers.last() else {
            return Err(e);
        };
        self.handlers.pop();
        self.unwind_to = Some(handler.frame);
        while self.frames.len() > handler.frame + 1 {
            let base = self.frame_base();
            self.close_upvals_from(base);
            self.frames.pop();
        }
        // 언윈드된 프레임 안에 남은 핸들러는 죽은 것 — 정리한다.
        let live = self.frames.len();
        self.handlers.retain(|h| h.frame < live);
        self.stack.truncate(handler.stack_len);
        self.frames.last_mut().expect("handler frame").ip = handler.ip;
        // 태스크 await 재throw 등 원본 throw 값이 보존된 경우 catch에는
        // 문자열 메시지가 아니라 원본 Value가 바인딩된다(인터프리터 parity).
        let thrown_val = if matches!(e, VmError::UncaughtException(_)) {
            self.pending_thrown.take()
        } else {
            None
        };
        match thrown_val {
            Some(v) => self.stack.push(v),
            None => {
                let msg = self.heap.alloc(Obj::Str(e.to_string()));
                self.stack.push(Value::Str(msg));
            }
        }
        Ok(Step::Continue)
    }

    /// 한 명령의 실행 본문. 오류는 `step`이 route_error로 전달한다.
    fn dispatch(
        &mut self,
        op: Op,
        ip: usize,
        next_ip: usize,
        op_a16: u16,
        op_a8: u8,
    ) -> VmResult<Step> {
        let module = self.module;
        let bytes = module.function(self.frame_func()).chunk.bytes().to_vec();
        match op {
            Op::Nop => {}
            Op::Pop => {
                self.stack.pop();
            }
            Op::Dup => {
                let v = *self.stack.last().ok_or(VmError::StackUnderflow)?;
                self.stack.push(v);
            }
            Op::Clone => {
                // 스택 최상단을 깊은 복제본으로 교체 — 비-Path 수신자의
                // rvalue 의미론(MethodCall 선행 emit)과 바인딩 복사에 사용.
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let c = self.clone_value(v)?;
                self.stack.push(c);
            }
            Op::LoadConst => {
                let v = self.const_value(op_a16)?;
                let v = self.materialize_none(v);
                self.stack.push(v);
            }
            Op::LoadLocal => {
                let pos = self.frame_base() + op_a16 as usize;
                match self.stack.get(pos) {
                    Some(v) => {
                        let v = self.materialize_none(*v);
                        self.stack.push(v);
                    }
                    None => return Err(VmError::BadSlot(op_a16)),
                }
            }
            Op::StoreLocal => {
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                // 값 의미론 — 컬렉션 바인딩은 깊은 복제(인터프리터 parity).
                let v = self.clone_value(v)?;
                let pos = self.frame_base() + op_a16 as usize;
                if pos >= self.stack.len() {
                    self.stack.resize(pos + 1, Value::Nil);
                }
                self.stack[pos] = v;
            }
            Op::LoadGlobal => {
                let name = self.const_name(op_a16)?;
                match self.lookup_global(name) {
                    Some(v) => {
                        let v = self.materialize_none(v);
                        self.stack.push(v);
                    }
                    None => {
                        return Err(VmError::UndefinedVariable(name.to_string()));
                    }
                }
            }
            Op::DefineGlobal => {
                let name = self.const_name(op_a16)?.to_string();
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let v = self.clone_value(v)?;
                self.globals.insert(name, v);
            }
            Op::LoadUpvalue => {
                let v = self.upval_read(op_a16)?;
                let v = self.materialize_none(v);
                self.stack.push(v);
            }
            Op::StoreUpvalue => {
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                self.upval_write(op_a16, v)?;
            }
            Op::MakeClosure => {
                if bytes.len() < ip + 4 {
                    return Err(VmError::InvalidOperand("truncated MakeClosure"));
                }
                let func_idx = u16::from_le_bytes([bytes[ip + 1], bytes[ip + 2]]);
                let count = bytes[ip + 3] as usize;
                if bytes.len() < ip + 4 + count * 3 {
                    return Err(VmError::InvalidOperand("truncated MakeClosure"));
                }
                let mut upvals = Vec::with_capacity(count);
                for d in 0..count {
                    let at = ip + 4 + d * 3;
                    let kind = bytes[at];
                    let idx = u16::from_le_bytes([bytes[at + 1], bytes[at + 2]]);
                    let heap_idx = if kind == 1 {
                        // 감싸는 프레임의 로컬 슬롯 → 열린 업벨류 공유.
                        let pos = self.frame_base() + idx as usize;
                        self.find_or_open_upval(pos)?
                    } else {
                        // 감싸는 클로저의 업벨류 전파.
                        *self
                            .frames
                            .last()
                            .expect("frame")
                            .upvals
                            .get(idx as usize)
                            .ok_or(VmError::BadUpvalue(idx))?
                    };
                    upvals.push(heap_idx);
                }
                let closure = self.alloc_gc(Obj::Closure {
                    func: func_idx,
                    upvalues: upvals,
                    name: self.module.function(func_idx).name.clone(),
                })?;
                self.stack.push(Value::Closure(closure));
            }
            Op::CloseUpvalue => {
                let pos = self.frame_base() + op_a16 as usize;
                self.close_upvals_from(pos);
            }
            Op::LoadNil => self.stack.push(Value::Nil),
            Op::LoadTrue => self.stack.push(Value::Bool(true)),
            Op::LoadFalse => self.stack.push(Value::Bool(false)),
            Op::Add => self.binary_add()?,
            Op::Sub | Op::Mul | Op::Div | Op::Rem => self.binary_arith(op)?,
            Op::Eq | Op::Ne => {
                let b = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let a = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let eq = values_equal(&self.heap, &a, &b);
                self.stack
                    .push(Value::Bool(if op == Op::Eq { eq } else { !eq }));
            }
            Op::Lt | Op::Le | Op::Gt | Op::Ge => self.binary_compare(op)?,
            Op::BitAnd | Op::BitOr | Op::BitXor | Op::Shl | Op::Shr => self.binary_bitwise(op)?,
            Op::Neg => self.unary_neg()?,
            Op::ToInt => {
                // range 패턴 전용 — 인터프리터 Value::to_int과 동일
                // (Int/Float 절단·포화/Char/Bool → i64, 나머지 오류).
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let i = self.int_of(v)?;
                self.stack.push(Value::Int(i));
            }
            Op::Not => {
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                self.stack.push(Value::Bool(!truthy(&self.heap, &v)));
            }
            Op::BitNot => {
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                match v {
                    Value::Int(i) => self.stack.push(Value::Int(!i)),
                    other => {
                        return Err(self.type_err(format!(
                            "cannot apply bitwise not to {}",
                            other.debug_kind()
                        )));
                    }
                }
            }
            Op::Jump => {
                let frame = self.frames.last_mut().expect("frame");
                frame.ip = next_ip + op_a16 as usize;
            }
            Op::JumpIfFalse => {
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                if !truthy(&self.heap, &v) {
                    let frame = self.frames.last_mut().expect("frame");
                    frame.ip = next_ip + op_a16 as usize;
                }
            }
            Op::Loop => {
                let frame = self.frames.last_mut().expect("frame");
                frame.ip = next_ip - op_a16 as usize;
            }
            Op::Call => {
                self.call_from_stack(op_a8 as usize)?;
            }
            Op::Return => {
                let result = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                // 반환값도 독립 사본 — `return g`가 전역/파라미터의
                // 컬렉션과 별칭을 공유하지 않게(인터프리터 parity).
                let result = self.clone_value(result)?;
                let base = self.frame_base();
                self.close_upvals_from(base);
                // callee 슬롯(base-1)까지 함께 제거한다. 엔트리 프레임은
                // callee가 없으므로 base까지 절단한다.
                let cut = if base == 0 { 0 } else { base - 1 };
                self.stack.truncate(cut);
                self.frames.pop();
                // 프레임이 사라지면 그 프레임에 설치된 예외 핸들러도
                // 죽은 것이 된다 — Return이 try 본문 안에서 일어나
                // PopHandler를 건너뛴 경우를 런타임에서 정리한다.
                let live = self.frames.len();
                self.handlers.retain(|h| h.frame < live);
                return Ok(Step::Returned(result));
            }
            Op::NewList => {
                let n = op_a16 as usize;
                let mut items = self.pop_n(n)?;
                // 리터럴 원소도 독립 소유 — `[xs]`가 xs와 별칭을 공유하지 않게.
                for it in items.iter_mut() {
                    *it = self.clone_value(*it)?;
                }
                let idx = self.alloc_gc_with_roots(Obj::List(items.clone()), &items)?;
                self.stack.push(Value::List(idx));
            }
            Op::NewMap => {
                let n = op_a16 as usize;
                let mut flat = self.pop_n(n * 2)?;
                for v in flat.iter_mut() {
                    *v = self.clone_value(*v)?;
                }
                let mut pairs = Vec::with_capacity(n);
                let mut it = flat.into_iter();
                while let (Some(k), Some(v)) = (it.next(), it.next()) {
                    // 인터프리터 맵 리터럴 규약 — 키는 display 문자열로
                    // 정규화해 어떤 키 타입이 와도 동일 동작을 보장한다.
                    let kdisp = display_value(&self.heap, &k);
                    let ks = self.heap.alloc(Obj::Str(kdisp.clone()));
                    let kstr = Value::Str(ks);
                    // 중복 키는 첫 위치를 유지하고 마지막 값으로
                    // 갱신한다 — {"a":1,"b":2,"a":3} → {a:3,b:2}
                    // (인터프리터/LLVM 맵 리터럴과 동일).
                    let dup = pairs.iter().position(|(ek, _)| match ek {
                        Value::Str(i) => match self.heap.get(*i) {
                            Obj::Str(s) => *s == kdisp,
                            _ => false,
                        },
                        _ => false,
                    });
                    match dup {
                        Some(p) => pairs[p].1 = v,
                        None => pairs.push((kstr, v)),
                    }
                }
                let roots: Vec<Value> = pairs.iter().flat_map(|(k, v)| [*k, *v]).collect();
                let idx = self.alloc_gc_with_roots(Obj::Map(pairs), &roots)?;
                self.stack.push(Value::Map(idx));
            }
            Op::NewTuple => {
                let n = op_a16 as usize;
                let mut items = self.pop_n(n)?;
                for it in items.iter_mut() {
                    *it = self.clone_value(*it)?;
                }
                let idx = self.alloc_gc_with_roots(Obj::Tuple(items.clone()), &items)?;
                self.stack.push(Value::Tuple(idx));
            }
            Op::NewRange => {
                let inclusive = op_a8 != 0;
                let hi = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let lo = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let (lo, hi) = match (lo, hi) {
                    (Value::Int(lo), Value::Int(hi)) => (lo, hi),
                    _ => return Err(self.type_err("range bounds must be integers".into())),
                };
                self.stack.push(Value::Range(lo, hi, inclusive));
            }
            Op::GetIndex => {
                let key = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let obj = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                // `Color::Red`는 enum 변형 맵의 GetIndex로 컴파일된다 —
                // 0-인자 생성자는 여기서도 유닛 변형으로 구체화해야
                // `==`/메서드/호출 의미론이 로드 경로와 같아진다.
                let v = self.materialize_none(self.index_get(&obj, &key, false)?);
                self.stack.push(v);
            }
            Op::GetField => {
                // `a.b` 필드 접근 — enum variant의 `e.0` 위치 필드를
                // 허용한다(인터프리터 eval_field). `e[0]`/`e["0"]`
                // 인덱스 문법은 GetIndex로 내려가 enum에서 오류가 된다.
                let key = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let obj = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let v = self.materialize_none(self.index_get(&obj, &key, true)?);
                self.stack.push(v);
            }
            Op::IterGet => {
                // for-in 전용 인덱스 — 맵은 삽입 순서의 (k,v) 튜플을
                // 열거한다(인터프리터 iter_to_vec와 동일). 나머지
                // 타입은 일반 인덱싱과 같다.
                let key = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let obj = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let v = match (&obj, &key) {
                    (Value::Map(idx), Value::Int(i)) => {
                        let Obj::Map(pairs) = self.heap.get(*idx) else {
                            return Err(self.type_err("corrupt map object".into()));
                        };
                        let i = Self::norm_index(*i, pairs.len())?;
                        let (k, v) = pairs[i].clone();
                        let t = self.heap.alloc(Obj::Tuple(vec![k, v]));
                        Value::Tuple(t)
                    }
                    _ => self.materialize_none(self.index_get(&obj, &key, false)?),
                };
                self.stack.push(v);
            }
            Op::IsTuple => {
                // 튜플 패턴의 타입 게이트 — 인터프리터 match_pattern의
                // `Value::Tuple` 검사와 동일. 리스트/맵이 같은 길이로
                // 오매칭되는 것을 막는다.
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                self.stack.push(Value::Bool(matches!(v, Value::Tuple(_))));
            }
            Op::IterLen => {
                // for-in 전용 길이 — Range를 포함한 length_of 의미론.
                // 사용자 len() 빌트인은 Range를 거부하므로 내부 순회와
                // 사용자 호출의 의미론이 이 opcode로 분리된다.
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let n = self.length_of(&v)?;
                self.stack.push(Value::Int(n as i64));
            }
            Op::SetIndex => {
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                // 저장되는 컬렉션은 독립 사본 — `xs[0] = ys` 후
                // ys 변형이 xs[0]에 새지 않게(인터프리터 parity).
                let v = self.clone_value(v)?;
                let key = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let obj = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                self.index_set(&obj, &key, v)?;
                // 결과를 푸시하지 않는다 — 컴파일러가 대입값을 별도
                // 스크래치 슬롯에서 다시 로드한다(compile_assign).
            }
            Op::Print => {
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                self.output.push_str(&display_value(&self.heap, &v));
                if op_a8 == 1 {
                    self.output.push('\n');
                }
            }
            Op::GetBuiltin => {
                self.stack.push(Value::Builtin(op_a8));
            }
            Op::PushHandler => {
                self.handlers.push(Handler {
                    frame: self.frames.len() - 1,
                    ip: next_ip + op_a16 as usize,
                    stack_len: self.stack.len(),
                });
            }
            Op::PopHandler => {
                self.handlers.pop();
            }
            Op::Throw => {
                // 명시적 throw도 route_error 경로를 탄다 — 런타임 오류와
                // 동일한 언윈드·정리 규칙을 공유한다.
                let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let err = VmError::UncaughtException(display_value(&self.heap, &v));
                return self.route_throw(err, v);
            }
            Op::RuntimeError => {
                // 컴파일 타임에 판정된 런타임 오류(예: rvalue 대입
                // 대상) — 인터프리터의 런타임 오류와 동일하게
                // route_error로 catch 라우팅된다.
                let msg = self.const_name(op_a16)?.to_string();
                return Err(VmError::Custom(msg));
            }
            Op::Concat => {
                let b = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let a = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                let (Value::Str(x), Value::Str(y)) = (a, b) else {
                    return Err(self.type_err("concat expects two strings".into()));
                };
                let s = match (self.heap.get(x), self.heap.get(y)) {
                    (Obj::Str(s1), Obj::Str(s2)) => format!("{s1}{s2}"),
                    _ => return Err(self.type_err("corrupt string object".into())),
                };
                let idx = self.alloc_gc(Obj::Str(s))?;
                self.stack.push(Value::Str(idx));
            }
            Op::MethodCall | Op::MethodCallRV => {
                // [receiver, arg0..argN-1] — argc만큼 인자를 떼고
                // receiver와 함께 메서드 테이블로 전달한다. 주의:
                // 피연산자는 [u16 name, u8 argc] 3바이트라 argc는
                // bytes[ip+3]이다(일반 op_a8은 u16 low byte를 가리킨다).
                let argc = bytes[ip + 3] as usize;
                let mut args = self.pop_n(argc)?;
                // 메서드 인자도 독립 사본 — `xs.push(ys)`가 ys와
                // 별칭을 공유하지 않게. Path 수신자는 변형 메서드가
                // 필요로 하므로 복제하지 않는다. rvalue 수신자는
                // 사본을 넘겨 변형이 원본에 닿지 않게 한다.
                for a in args.iter_mut() {
                    *a = self.clone_value(*a)?;
                }
                let mut receiver = self.stack.pop().ok_or(VmError::StackUnderflow)?;
                if op == Op::MethodCallRV {
                    receiver = self.clone_value(receiver)?;
                }
                let name = self.const_name(op_a16)?.to_string();
                let result = self.call_method(&receiver, &name, args, op == Op::MethodCallRV)?;
                self.stack.push(result);
            }
            Op::NewEnumType => {
                // [u16 type name, u8 count, count*(u16 variant, u8 arity)]
                if bytes.len() < ip + 4 {
                    return Err(VmError::InvalidOperand("truncated NewEnumType"));
                }
                let count = bytes[ip + 3] as usize;
                if bytes.len() < ip + 4 + count * 3 {
                    return Err(VmError::InvalidOperand("truncated NewEnumType"));
                }
                let type_name = self.const_name(op_a16)?.to_string();
                let mut pairs: Vec<(Value, Value)> = Vec::with_capacity(count);
                for d in 0..count {
                    let at = ip + 4 + d * 3;
                    let vidx = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
                    let arity = bytes[at + 2];
                    let variant_name = self.const_name(vidx)?.to_string();
                    let ctor = self.heap.alloc(Obj::EnumCtor {
                        type_name: type_name.clone(),
                        variant_name: variant_name.clone(),
                        arity,
                    });
                    pairs.push((
                        Value::Str(self.heap.alloc(Obj::Str(variant_name))),
                        Value::EnumCtor(ctor),
                    ));
                }
                let roots: Vec<Value> = pairs.iter().flat_map(|(k, v)| [*k, *v]).collect();
                let map_idx = self.alloc_gc_with_roots(Obj::Map(pairs), &roots)?;
                self.stack.push(Value::Map(map_idx));
            }
            Op::CheckVariant => {
                // [u16 slot, u16 variant name, u8 arity] — 슬롯의 값이
                // 지정 변형(이름·필드 수 일치)이면 true, 아니면 false.
                // 호출되지 않은 0-필드 생성자(EnumCtor)도 유닛 변형으로
                // 매칭한다(인터프리터 match_pattern 호환). 2바이트 슬롯
                // 피연산자는 ip+1..+3, 이름은 ip+3..+5, arity는 ip+5다.
                if bytes.len() < ip + 6 {
                    return Err(VmError::InvalidOperand("truncated CheckVariant"));
                }
                let slot = u16::from_le_bytes([bytes[ip + 1], bytes[ip + 2]]);
                let vidx = u16::from_le_bytes([bytes[ip + 3], bytes[ip + 4]]);
                let arity = bytes[ip + 5] as usize;
                let pos = self.frame_base() + slot as usize;
                let matches = match self.stack.get(pos) {
                    Some(Value::EnumVariant(i)) => match self.heap.get(*i) {
                        Obj::EnumVariant {
                            variant_name,
                            fields,
                            ..
                        } => match self.const_name(vidx) {
                            Ok(n) => n == variant_name.as_str() && fields.len() == arity,
                            Err(_) => false,
                        },
                        _ => false,
                    },
                    Some(Value::EnumCtor(i)) => match self.heap.get(*i) {
                        Obj::EnumCtor {
                            variant_name,
                            arity: ctor_arity,
                            ..
                        } => match self.const_name(vidx) {
                            Ok(n) => n == variant_name.as_str() && *ctor_arity as usize == arity,
                            Err(_) => false,
                        },
                        _ => false,
                    },
                    _ => false,
                };
                self.stack.push(Value::Bool(matches));
            }
            Op::MakeStruct => {
                // [u16 type name, u8 count, count*u16 field name] —
                // 스택의 count개 값을 필드 순서대로 떼어 구조체로 만든다.
                if bytes.len() < ip + 4 {
                    return Err(VmError::InvalidOperand("truncated MakeStruct"));
                }
                let count = bytes[ip + 3] as usize;
                if bytes.len() < ip + 4 + count * 2 {
                    return Err(VmError::InvalidOperand("truncated MakeStruct"));
                }
                let type_name = self.const_name(op_a16)?.to_string();
                let mut fields: Vec<(String, Value)> = Vec::with_capacity(count);
                for d in 0..count {
                    let kidx = u16::from_le_bytes([bytes[ip + 4 + d * 2], bytes[ip + 5 + d * 2]]);
                    let key = self.const_name(kidx)?.to_string();
                    fields.push((key, Value::Nil));
                }
                let values = self.pop_n(count)?;
                let mut values = values;
                for v in values.iter_mut() {
                    *v = self.clone_value(*v)?;
                }
                for ((_, slot), v) in fields.iter_mut().zip(values) {
                    *slot = v;
                }
                let roots: Vec<Value> = fields.iter().map(|(_, v)| *v).collect();
                let s = self.alloc_gc_with_roots(Obj::Struct { type_name, fields }, &roots)?;
                self.stack.push(Value::Struct(s));
            }
        }
        Ok(Step::Continue)
    }

    // ---------- helpers ----------

    /// 동적 오류 메시지 → [`VmError::Custom`] (오류 경로에서만 실행).
    fn type_err(&self, msg: String) -> VmError {
        let _ = self;
        VmError::Custom(msg)
    }

    /// 현재 프레임의 함수 인덱스.
    fn frame_func(&self) -> u16 {
        self.frames.last().map(|f| f.func).unwrap_or(0)
    }

    /// 메서드 디스패치 — 내장 테이블을 먼저 시도하고, 없으면 impl 블록에서
    /// 컴파일된 `Type::method` 함수로 폴백한다(트리 인터프리터의
    /// lookup_method 사용자 메서드 폴백과 동일 규약).
    fn call_method(
        &mut self,
        receiver: &Value,
        name: &str,
        args: Vec<Value>,
        rvalue: bool,
    ) -> VmResult<Value> {
        // 구조체는 impl 메서드가 내장(len/keys/values)보다 우선한다 —
        // 인터프리터/LLVM 의미론(impl 우선). enum은 반대로 내장
        // 필드 접근이 우선이라 기존 순서를 유지한다.
        if matches!(receiver, Value::Struct(_)) {
            if let Some(v) = self.call_user_method(receiver, name, args.clone())? {
                return Ok(v);
            }
        }
        match self.call_builtin_method(receiver, name, args.clone(), rvalue) {
            Err(e) => match self.call_user_method(receiver, name, args)? {
                Some(v) => Ok(v),
                None => Err(e),
            },
            ok => ok,
        }
    }

    /// impl 블록 메서드 조회 — `Type::method` 이름의 모듈 함수를 찾아
    /// 수신자를 첫 인자로 호출한다. 함수가 없으면 None.
    fn call_user_method(
        &mut self,
        receiver: &Value,
        name: &str,
        args: Vec<Value>,
    ) -> VmResult<Option<Value>> {
        let type_name = match receiver {
            Value::Struct(idx) => match self.heap.get(*idx) {
                Obj::Struct { type_name, .. } => type_name.clone(),
                _ => return Ok(None),
            },
            Value::EnumVariant(idx) => match self.heap.get(*idx) {
                Obj::EnumVariant { type_name, .. } => type_name.clone(),
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        let key = format!("{type_name}::{name}");
        let func = self
            .module
            .functions
            .iter()
            .position(|p| p.name == key)
            .map(|i| i as u16);
        let Some(func) = func else { return Ok(None) };
        let mut call_args = Vec::with_capacity(args.len() + 1);
        // self는 값 의미론 — 인터프리터/LLVM은 수신자를 복사해 전달하므로
        // `self.x = ...` 변형이 호출자의 원본에 새지 않는다. 힙 인덱스를
        // 그대로 넘기면 SetField가 원본 객체를 제자리 변형해 발산한다.
        call_args.push(self.clone_value(*receiver)?);
        call_args.extend(args);
        self.call_value(Value::Func(func), call_args).map(Some)
    }

    /// 내장 메서드 디스패치 — 트리 인터프리터 lookup_method의 핵심 셋을 VM 값
    /// 모델(힙 인덱스)에 맞게 이식했다. 고차 메서드(map/filter)는 클로저를
    /// 호출한다. `rvalue`는 비-Path 수신자(MethodCallRV) — 인터프리터의
    /// "비변수 수신자는 변형 메서드 미적용" 규약에 따라 push/append는 새
    /// 리스트를 반환하고 pop/insert/remove는 메서드 없음 오류가 된다.
    fn call_builtin_method(
        &mut self,
        receiver: &Value,
        name: &str,
        args: Vec<Value>,
        rvalue: bool,
    ) -> VmResult<Value> {
        // 메서드 호출은 최소 인자 규약 — 인터프리터 lookup_method처럼
        // 여분 인자를 무시하고 부족할 때만 WrongArity(함수형 빌트인의
        // call_builtin need는 엄격 != 유지). 단 need(0)은 pop처럼
        // 인터프리터/LLVM이 정확히 0인자를 요구하는 경우라 엄격 유지.
        let need = |n: usize| -> VmResult<()> {
            let bad = if n == 0 {
                !args.is_empty()
            } else {
                args.len() < n
            };
            if bad {
                return Err(VmError::WrongArity(
                    Box::leak(name.into()),
                    Box::leak(n.to_string().into_boxed_str()),
                    args.len(),
                ));
            }
            Ok(())
        };
        let arg1_display = |vm: &Self, i: usize| -> String { vm.display_of(&args[i]) };
        match receiver {
            Value::Str(idx) => {
                let Obj::Str(s) = self.heap.get(*idx) else {
                    return Err(self.type_err("corrupt string object".into()));
                };
                let s = s.clone();
                match name {
                    "len" => Ok(Value::Int(s.chars().count() as i64)),
                    "upper" => Ok(Value::Str(self.heap.alloc(Obj::Str(s.to_uppercase())))),
                    "lower" => Ok(Value::Str(self.heap.alloc(Obj::Str(s.to_lowercase())))),
                    "trim" => Ok(Value::Str(self.heap.alloc(Obj::Str(s.trim().to_string())))),
                    "split" => {
                        need(1)?;
                        let sep = arg1_display(self, 0);
                        if sep.is_empty() {
                            return Err(VmError::Custom("split: empty separator".into()));
                        }
                        let parts: Vec<Value> = s
                            .split(&sep)
                            .map(|p| Value::Str(self.heap.alloc(Obj::Str(p.to_string()))))
                            .collect();
                        Ok(Value::List(self.heap.alloc(Obj::List(parts))))
                    }
                    "replace" => {
                        need(2)?;
                        let from = arg1_display(self, 0);
                        let to = arg1_display(self, 1);
                        Ok(Value::Str(self.heap.alloc(Obj::Str(s.replace(&from, &to)))))
                    }
                    "find" | "index_of" | "indexOf" => {
                        need(1)?;
                        let sub = arg1_display(self, 0);
                        let char_idx = match s.find(&sub) {
                            Some(b) => s[..b].chars().count() as i64,
                            None => -1,
                        };
                        Ok(Value::Int(char_idx))
                    }
                    "starts_with" | "startsWith" => {
                        need(1)?;
                        let p = arg1_display(self, 0);
                        Ok(Value::Bool(s.starts_with(&p)))
                    }
                    "ends_with" | "endsWith" => {
                        need(1)?;
                        let p = arg1_display(self, 0);
                        Ok(Value::Bool(s.ends_with(&p)))
                    }
                    "contains" => {
                        need(1)?;
                        let p = arg1_display(self, 0);
                        Ok(Value::Bool(s.contains(&p)))
                    }
                    "sub" | "slice" => {
                        need(2)?;
                        // 인터프리터 to_int 의미론 — 음수는 usize 래핑 후
                        // 범위 검사에서 oob 오류가 된다(numeric_of의 f64
                        // 포화와 다름).
                        let start = self.int_of(args[0])? as usize;
                        let end = self.int_of(args[1])? as usize;
                        let chars: Vec<char> = s.chars().collect();
                        if start > end || end > chars.len() {
                            return Err(VmError::IndexOutOfBounds {
                                idx: start as i64,
                                len: chars.len(),
                            });
                        }
                        Ok(Value::Str(
                            self.heap
                                .alloc(Obj::Str(chars[start..end].iter().collect())),
                        ))
                    }
                    "chars" => {
                        let cs: Vec<Value> = s.chars().map(Value::Char).collect();
                        Ok(Value::List(self.heap.alloc(Obj::List(cs))))
                    }
                    "to_int" => s
                        .trim()
                        .parse::<i64>()
                        .map(Value::Int)
                        .map_err(|_| VmError::Custom(format!("cannot parse {s:?} as int"))),
                    "repeat" => {
                        need(1)?;
                        let n = self.int_of(args[0])?;
                        if n < 0 {
                            return Err(VmError::Custom("repeat: negative count".into()));
                        }
                        Ok(Value::Str(self.heap.alloc(Obj::Str(s.repeat(n as usize)))))
                    }
                    "to_string" => Ok(*receiver),
                    _ => Err(self.unknown_method(receiver, name)),
                }
            }
            Value::List(idx) => {
                let items = self.list_items(*receiver)?;
                match name {
                    "len" => Ok(Value::Int(items.len() as i64)),
                    "contains" => {
                        need(1)?;
                        Ok(Value::Bool(
                            items.iter().any(|v| values_equal(&self.heap, v, &args[0])),
                        ))
                    }
                    "index_of" | "indexOf" => {
                        need(1)?;
                        let pos = items
                            .iter()
                            .position(|v| values_equal(&self.heap, v, &args[0]))
                            .map(|i| i as i64)
                            .unwrap_or(-1);
                        Ok(Value::Int(pos))
                    }
                    "first" => items.first().copied().ok_or(VmError::IndexOutOfBounds {
                        idx: 0,
                        len: items.len(),
                    }),
                    "last" => items.last().copied().ok_or(VmError::IndexOutOfBounds {
                        idx: -1,
                        len: items.len(),
                    }),
                    "get" => {
                        need(1)?;
                        let i = self.int_of(args[0])?;
                        Self::norm_index(i, items.len()).map(|p| items[p])
                    }
                    "reverse" => {
                        let mut r = items;
                        r.reverse();
                        Ok(Value::List(self.heap.alloc(Obj::List(r))))
                    }
                    "sort" => {
                        // 트리 인터프리터 sort_values와 동일 규칙(혼합 계열 오류).
                        let all_int = items.iter().all(|v| matches!(v, Value::Int(_)));
                        let all_str = items.iter().all(|v| matches!(v, Value::Str(_)));
                        let all_num = items
                            .iter()
                            .all(|v| matches!(v, Value::Int(_) | Value::Float(_)));
                        // 함수형 sort(Builtin::Sort)와 동일 — char 동질
                        // 리스트도 코드포인트 순으로 정렬한다.
                        let all_char = items.iter().all(|v| matches!(v, Value::Char(_)));
                        let mut sorted = items;
                        if all_int {
                            sorted.sort_by_key(|v| match v {
                                Value::Int(i) => *i,
                                _ => 0,
                            });
                        } else if all_num {
                            sorted.sort_by(|a, b| {
                                let fa = match a {
                                    Value::Int(i) => *i as f64,
                                    Value::Float(f) => *f,
                                    _ => 0.0,
                                };
                                let fb = match b {
                                    Value::Int(i) => *i as f64,
                                    Value::Float(f) => *f,
                                    _ => 0.0,
                                };
                                fa.partial_cmp(&fb).unwrap_or(std::cmp::Ordering::Equal)
                            });
                        } else if all_str {
                            let keys: VmResult<Vec<String>> =
                                sorted.iter().map(|v| self.string_of(*v)).collect();
                            let keys = keys?;
                            let mut pairs: Vec<(String, Value)> =
                                keys.into_iter().zip(sorted).collect();
                            pairs.sort_by(|a, b| a.0.cmp(&b.0));
                            sorted = pairs.into_iter().map(|(_, v)| v).collect();
                        } else if all_char {
                            sorted.sort_by(|a, b| match (a, b) {
                                (Value::Char(x), Value::Char(y)) => x.cmp(y),
                                _ => std::cmp::Ordering::Equal,
                            });
                        } else {
                            return Err(VmError::Custom(
                                "sort expects comparable elements (int/float/string)".into(),
                            ));
                        }
                        Ok(Value::List(self.heap.alloc(Obj::List(sorted))))
                    }
                    "slice" => {
                        // 트리 인터프리터 eval.rs의 리스트 slice와 동일 —
                        // i64→usize 랩어라운드 후 start>end||end>len 검사.
                        // 요소는 clone_value로 깊은 복사해 인터프리터의
                        // 값 의미론(중첩 리스트 별칭 없음)과 맞춘다.
                        need(2)?;
                        let s = self.int_of(args[0])?;
                        let e = self.int_of(args[1])?;
                        let start = s as usize;
                        let end = e as usize;
                        if start > end || end > items.len() {
                            return Err(VmError::IndexOutOfBounds {
                                idx: s,
                                len: items.len(),
                            });
                        }
                        let mut out = Vec::with_capacity(end - start);
                        for v in &items[start..end] {
                            out.push(self.clone_value(*v)?);
                        }
                        Ok(Value::List(self.heap.alloc(Obj::List(out))))
                    }
                    "join" => {
                        need(1)?;
                        let sep = arg1_display(self, 0);
                        let parts: VmResult<Vec<String>> =
                            items.iter().map(|v| Ok(self.display_of(v))).collect();
                        Ok(Value::Str(self.heap.alloc(Obj::Str(parts?.join(&sep)))))
                    }
                    "push" | "append" => {
                        if rvalue {
                            // 인터프리터 lookup_method의 함수형 폴백 —
                            // 비-Path 수신자는 원본을 바꾸지 않고 새
                            // 리스트를 반환한다.
                            let mut n = items;
                            n.extend(args);
                            return Ok(Value::List(self.heap.alloc(Obj::List(n))));
                        }
                        // 인터프리터 try_mutating_method 규약 — 힙 객체를
                        // 제자리 변형하고 Unit 반환(값 의미론 별칭은 VM의
                        // 기존 mutable-heap 모델과 동일).
                        for a in args {
                            if let Obj::List(items) = self.heap.get_mut(*idx) {
                                items.push(a);
                            }
                        }
                        Ok(Value::Nil)
                    }
                    "pop" => {
                        // rvalue 수신자에는 pop이 없다 — 인터프리터는
                        // lookup_method 미스로 필드 접근 오류가 된다.
                        if rvalue {
                            return Err(self.unknown_method(receiver, name));
                        }
                        need(0)?;
                        let popped = match self.heap.get_mut(*idx) {
                            Obj::List(items) => items
                                .pop()
                                .ok_or(VmError::IndexOutOfBounds { idx: -1, len: 0 })?,
                            _ => return Err(self.unknown_method(receiver, name)),
                        };
                        Ok(popped)
                    }
                    "map" => {
                        need(1)?;
                        let f = args[0];
                        let mut out = Vec::with_capacity(items.len());
                        for v in items {
                            out.push(self.call_value(f, vec![v])?);
                        }
                        Ok(Value::List(self.heap.alloc(Obj::List(out))))
                    }
                    "filter" => {
                        need(1)?;
                        let f = args[0];
                        let mut out = Vec::new();
                        for v in items {
                            let _pred = self.call_value(f, vec![v])?;
                            if truthy(&self.heap, &_pred) {
                                out.push(v);
                            }
                        }
                        Ok(Value::List(self.heap.alloc(Obj::List(out))))
                    }
                    "reduce" => {
                        // 인터프리터 의미론 — 첫 인자(함수)만 사용하고
                        // 나머지 인자는 무시한다(args.first() 규약).
                        // init 있는 폴드는 reduce(list, f, init) 함수형.
                        if args.is_empty() {
                            return Err(VmError::WrongArity(
                                Box::leak(name.into()),
                                Box::leak("1".to_string().into_boxed_str()),
                                0,
                            ));
                        }
                        let f = args[0];
                        let mut it = items.into_iter();
                        let Some(acc0) = it.next() else {
                            return Err(VmError::Custom("reduce of empty list".into()));
                        };
                        let mut acc = acc0;
                        for v in it {
                            acc = self.call_value(f, vec![acc, v])?;
                        }
                        Ok(acc)
                    }
                    _ => Err(self.unknown_method(receiver, name)),
                }
            }
            Value::Map(idx) => {
                let pairs: Vec<(Value, Value)> = match self.heap.get(*idx) {
                    Obj::Map(pairs) => pairs.clone(),
                    _ => return Err(self.type_err("corrupt map object".into())),
                };
                match name {
                    "len" => Ok(Value::Int(pairs.len() as i64)),
                    "keys" => {
                        let ks = pairs.into_iter().map(|(k, _)| k).collect();
                        Ok(Value::List(self.heap.alloc(Obj::List(ks))))
                    }
                    "values" => {
                        let vs = pairs.into_iter().map(|(_, v)| v).collect();
                        Ok(Value::List(self.heap.alloc(Obj::List(vs))))
                    }
                    "has" | "contains" => {
                        need(1)?;
                        // 인터프리터 규약 — 키는 display 문자열로 정규화.
                        let want = self.display_of(&args[0]);
                        Ok(Value::Bool(
                            pairs.iter().any(|(k, _)| self.display_of(k) == want),
                        ))
                    }
                    "get" => {
                        need(1)?;
                        let want = self.display_of(&args[0]);
                        Ok(pairs
                            .iter()
                            .find(|(k, _)| self.display_of(k) == want)
                            .map(|(_, v)| *v)
                            .unwrap_or(Value::Nil))
                    }
                    "insert" if !rvalue => {
                        // 인터프리터 try_mutating_method 규약 — 제자리 삽입,
                        // Unit 반환. 키는 display 문자열 정규화.
                        // insert는 인터프리터/LLVM과 동일하게 정확히 2인자.
                        if args.len() != 2 {
                            return Err(VmError::WrongArity(
                                Box::leak("insert".into()),
                                Box::leak("2".into()),
                                args.len(),
                            ));
                        }
                        let key = self.heap.alloc(Obj::Str(self.display_of(&args[0])));
                        // 쌍은 위에서 clone됨 — 위치만 먼저 구해 get_mut으로 적용.
                        let pos = pairs
                            .iter()
                            .position(|(k, _)| values_equal(&self.heap, k, &Value::Str(key)));
                        match self.heap.get_mut(*idx) {
                            Obj::Map(p) => match pos {
                                Some(i) => p[i].1 = args[1],
                                None => p.push((Value::Str(key), args[1])),
                            },
                            _ => {}
                        }
                        Ok(Value::Nil)
                    }
                    "remove" if !rvalue => {
                        need(1)?;
                        let key_idx = self.heap.alloc(Obj::Str(self.display_of(&args[0])));
                        let pos = pairs
                            .iter()
                            .position(|(k, _)| values_equal(&self.heap, k, &Value::Str(key_idx)));
                        let removed = match self.heap.get_mut(*idx) {
                            Obj::Map(p) => pos.map(|i| p.remove(i).1).unwrap_or(Value::Nil),
                            _ => return Err(self.unknown_method(receiver, name)),
                        };
                        Ok(removed)
                    }
                    _ => {
                        // 인터프리터 폴백(C6): 메서드 테이블에 없는 이름이 맵의
                        // 키로 존재하면 그 값을 호출한다 — `Color::Rgb(255,0,0)`
                        // 이 Call{func: Field}로 내려와 MethodCall이 되는
                        // 생성자 호출 경로를 처리한다.
                        let key_idx = self.heap.alloc(Obj::Str(name.to_string()));
                        let hit = match self.heap.get(*idx) {
                            Obj::Map(pairs) => pairs
                                .iter()
                                .find(|(k, _)| values_equal(&self.heap, k, &Value::Str(key_idx)))
                                .map(|(_, v)| *v),
                            _ => None,
                        };
                        match hit {
                            // 0-인자 생성자는 인터프리터의 맵 get 규약과
                            // 같이 유닛 변형으로 구체화 — `Color::Red()`는
                            // 변형 값 호출이라 오류가 된다.
                            Some(callable) => {
                                let callable = self.materialize_none(callable);
                                self.call_value(callable, args)
                            }
                            None => Err(self.unknown_method(receiver, name)),
                        }
                    }
                }
            }
            Value::Tuple(idx) => {
                let items: Vec<Value> = match self.heap.get(*idx) {
                    Obj::Tuple(items) => items.clone(),
                    _ => return Err(self.type_err("corrupt tuple object".into())),
                };
                match name {
                    // 튜플은 len만 지원 — get/first/last는 인터프리터가
                    // "cannot access field"로 거부한다(튜플 인덱싱은 t[i]).
                    "len" => Ok(Value::Int(items.len() as i64)),
                    _ => Err(self.unknown_method(receiver, name)),
                }
            }
            Value::EnumCtor(idx) => {
                // `Color::Green.len()` — 0-필드 생성자의 len은 0
                // (인터프리터 lookup_method의 EnumConstructor 규약).
                let (arity, type_name, variant_name) = match self.heap.get(*idx) {
                    Obj::EnumCtor {
                        arity,
                        type_name,
                        variant_name,
                        ..
                    } => (*arity, type_name.clone(), variant_name.clone()),
                    _ => return Err(self.type_err("corrupt enum ctor object".into())),
                };
                // 미호출 0-필드 생성자가 값으로 흐르면 유닛 변형과
                // 동일 — Option/Result 프리앰블 메서드는 variant로
                // 구체화해 디스패치한다(`None.is_none()` 등).
                if arity == 0 && (type_name == "Option" || type_name == "Result") {
                    let inst = Value::EnumVariant(self.heap.alloc(Obj::EnumVariant {
                        type_name: type_name.clone(),
                        variant_name: variant_name.clone(),
                        fields: vec![],
                    }));
                    if let Some(v) = self.call_enum_prelude_method(
                        &inst,
                        &type_name,
                        &variant_name,
                        &[],
                        name,
                        &args,
                    )? {
                        return Ok(v);
                    }
                }
                match name {
                    "len" => Ok(Value::Int(arity as i64)),
                    _ => Err(self.unknown_method(receiver, name)),
                }
            }
            Value::EnumVariant(idx) => {
                let (fields, variant_name, type_name): (Vec<Value>, String, String) =
                    match self.heap.get(*idx) {
                        Obj::EnumVariant {
                            fields,
                            variant_name,
                            type_name,
                            ..
                        } => (fields.clone(), variant_name.clone(), type_name.clone()),
                        _ => return Err(self.type_err("corrupt enum variant object".into())),
                    };
                // Option/Result 프리앰블 — 트리 인터프리터 lookup_method의
                // unwrap/is_some/map 등과 동일 의미론.
                if type_name == "Option" || type_name == "Result" {
                    if let Some(v) = self.call_enum_prelude_method(
                        receiver,
                        &type_name,
                        &variant_name,
                        &fields,
                        name,
                        &args,
                    )? {
                        return Ok(v);
                    }
                }
                match name {
                    "len" => Ok(Value::Int(fields.len() as i64)),
                    "get" => {
                        need(1)?;
                        let i = self.int_of(args[0])?;
                        // 엄격 인덱스 — 인터프리터/LLVM의 `as usize`
                        // 의미론과 동일(음수는 래핑하지 않고 oob).
                        if i < 0 || i as usize >= fields.len() {
                            return Err(VmError::Custom(format!(
                                "{variant_name}: index out of bounds"
                            )));
                        }
                        Ok(fields[i as usize])
                    }
                    _ => Err(self.unknown_method(receiver, name)),
                }
            }
            Value::Struct(idx) => {
                let mut fields: Vec<(String, Value)> = match self.heap.get(*idx) {
                    Obj::Struct { fields, .. } => fields.clone(),
                    _ => return Err(self.type_err("corrupt struct object".into())),
                };
                // keys/values는 이름순 정렬 — 인터프리터/LLVM과 출력
                // 순서를 맞춘다(구조체 필드 접근 자체는 이름 기반이라
                // 순서 비의존).
                fields.sort_by(|a, b| a.0.cmp(&b.0));
                match name {
                    "len" => Ok(Value::Int(fields.len() as i64)),
                    "keys" => {
                        let ks: Vec<Value> = fields
                            .iter()
                            .map(|(k, _)| Value::Str(self.heap.alloc(Obj::Str(k.clone()))))
                            .collect();
                        Ok(Value::List(self.heap.alloc(Obj::List(ks))))
                    }
                    "values" => {
                        let vs: Vec<Value> = fields.iter().map(|(_, v)| *v).collect();
                        Ok(Value::List(self.heap.alloc(Obj::List(vs))))
                    }
                    _ => {
                        // 인터프리터 폴백(C6): impl/내장에 없는 이름이 필드로
                        // 존재하면 그 값을 호출한다 — `h.f(7)`이
                        // Call{func: Field}로 내려오는 경로.
                        let hit = fields.iter().find(|(k, _)| k == name).map(|(_, v)| *v);
                        match hit {
                            Some(callable) => {
                                let callable = self.materialize_none(callable);
                                self.call_value(callable, args)
                            }
                            None => Err(self.unknown_method(receiver, name)),
                        }
                    }
                }
            }
            _ => Err(self.unknown_method(receiver, name)),
        }
    }

    fn display_of(&self, v: &Value) -> String {
        display_value(&self.heap, v)
    }

    /// Option/Result 프리앰블 enum의 메서드 디스패치 —
    /// 트리 인터프리터 lookup_method의 Option/Result 규약과 동일.
    /// `Ok(None)`은 프리앰블 메서드가 아니므로 len/get 등 일반
    /// enum 메서드로 폴스루한다.
    fn call_enum_prelude_method(
        &mut self,
        receiver: &Value,
        type_name: &str,
        variant_name: &str,
        fields: &[Value],
        name: &str,
        args: &[Value],
    ) -> VmResult<Option<Value>> {
        // 메서드 호출 최소 인자 규약 — call_builtin_method의 need와 동일.
        let need = |n: usize| -> VmResult<()> {
            if args.len() < n {
                return Err(VmError::WrongArity(
                    Box::leak(name.into()),
                    Box::leak(n.to_string().into_boxed_str()),
                    args.len(),
                ));
            }
            Ok(())
        };
        let variant = |vm: &mut Self, v: &str, fs: Vec<Value>| -> Value {
            Value::EnumVariant(vm.heap.alloc(Obj::EnumVariant {
                type_name: type_name.to_string(),
                variant_name: v.to_string(),
                fields: fs,
            }))
        };
        let payload = fields.first().copied();
        let is_some = type_name == "Option" && variant_name == "Some";
        let is_ok = type_name == "Result" && variant_name == "Ok";

        macro_rules! handled {
            ($e:expr) => {
                return Ok(Some($e))
            };
        }
        match (type_name, variant_name, name) {
            // ---------- Option ----------
            ("Option", "Some", "unwrap") => handled!(payload.unwrap()),
            ("Option", "None", "unwrap") => {
                return Err(VmError::Custom("called unwrap() on None".into()))
            }
            ("Option", "Some", "unwrap_or") => {
                need(1)?;
                handled!(payload.unwrap())
            }
            ("Option", "None", "unwrap_or") => {
                need(1)?;
                handled!(args[0])
            }
            ("Option", _, "is_some") => handled!(Value::Bool(is_some)),
            ("Option", _, "is_none") => handled!(Value::Bool(!is_some)),
            ("Option", "Some", "map") => {
                need(1)?;
                let r = self.call_value(args[0], vec![payload.unwrap()])?;
                handled!(variant(self, "Some", vec![r]))
            }
            ("Option", "None", "map") => handled!(variant(self, "None", vec![])),
            ("Option", "Some", "and_then") => {
                need(1)?;
                handled!(self.call_value(args[0], vec![payload.unwrap()])?)
            }
            ("Option", "None", "and_then") => handled!(variant(self, "None", vec![])),
            ("Option", "Some", "filter") => {
                need(1)?;
                let _pred = self.call_value(args[0], vec![*receiver])?;
                if truthy(&self.heap, &_pred) {
                    handled!(*receiver)
                } else {
                    handled!(variant(self, "None", vec![]))
                }
            }
            ("Option", "None", "filter") => handled!(variant(self, "None", vec![])),
            ("Option", "Some", "or") => {
                need(1)?;
                handled!(*receiver)
            }
            ("Option", "None", "or") => {
                need(1)?;
                handled!(args[0])
            }
            // ---------- Result ----------
            ("Result", "Ok", "unwrap") => handled!(payload.unwrap()),
            ("Result", "Err", "unwrap") => {
                let e = self.display_of(&fields[0]);
                return Err(VmError::Custom(format!("called unwrap() on Err({e})")));
            }
            ("Result", "Ok", "unwrap_or") => {
                need(1)?;
                handled!(payload.unwrap())
            }
            ("Result", "Err", "unwrap_or") => {
                need(1)?;
                handled!(args[0])
            }
            ("Result", _, "is_ok") => handled!(Value::Bool(is_ok)),
            ("Result", _, "is_err") => handled!(Value::Bool(!is_ok)),
            ("Result", "Ok", "map") => {
                need(1)?;
                let r = self.call_value(args[0], vec![payload.unwrap()])?;
                handled!(variant(self, "Ok", vec![r]))
            }
            ("Result", "Err", "map") => handled!(*receiver),
            ("Result", "Ok", "and_then") => {
                need(1)?;
                handled!(self.call_value(args[0], vec![payload.unwrap()])?)
            }
            ("Result", "Err", "and_then") => handled!(*receiver),
            ("Result", "Err", "map_err") => {
                need(1)?;
                let r = self.call_value(args[0], vec![fields[0]])?;
                handled!(variant(self, "Err", vec![r]))
            }
            ("Result", "Ok", "map_err") => handled!(*receiver),
            ("Result", "Err", "unwrap_err") => handled!(fields[0]),
            ("Result", "Ok", "unwrap_err") => {
                return Err(VmError::Custom("called unwrap_err() on Ok".into()))
            }
            _ => return Ok(None),
        }
    }

    fn unknown_method(&self, receiver: &Value, name: &str) -> VmError {
        VmError::Custom(format!("no method `{name}` on {}", receiver.debug_kind()))
    }

    /// 명시적 throw 전달 — catch되면 throw된 값을 그대로 바인딩하고,
    /// 없으면 UncaughtException 오류로 변환한다.
    fn route_throw(&mut self, err: VmError, thrown: Value) -> VmResult<Step> {
        let Some(&handler) = self.handlers.last() else {
            // 원본 throw 값을 보존 — 태스크 실패 시 TaskError.thrown에
            // 실려 await 재throw가 catch에 원본을 전달하게 한다.
            self.pending_thrown = Some(thrown);
            return Err(VmError::UncaughtException(display_value(
                &self.heap, &thrown,
            )));
        };
        self.handlers.pop();
        self.unwind_to = Some(handler.frame);
        while self.frames.len() > handler.frame + 1 {
            let base = self.frame_base();
            self.close_upvals_from(base);
            self.frames.pop();
        }
        let live = self.frames.len();
        self.handlers.retain(|h| h.frame < live);
        self.stack.truncate(handler.stack_len);
        self.frames.last_mut().expect("handler frame").ip = handler.ip;
        self.stack.push(thrown);
        let _ = err;
        Ok(Step::Continue)
    }

    fn frame_base(&self) -> usize {
        self.frames.last().map(|f| f.base).unwrap_or(0)
    }

    fn pop_n(&mut self, n: usize) -> VmResult<Vec<Value>> {
        if self.stack.len() < n {
            return Err(VmError::StackUnderflow);
        }
        let at = self.stack.len() - n;
        Ok(self.stack.split_off(at))
    }

    fn const_value(&mut self, idx: u16) -> VmResult<Value> {
        match self.module.pool.get(idx) {
            Some(Constant::Int(i)) => Ok(Value::Int(*i)),
            Some(Constant::Float(f)) => Ok(Value::Float(*f)),
            Some(Constant::Char(c)) => Ok(Value::Char(*c)),
            Some(Constant::Str(s)) => {
                // 문자열 상수는 힙에 옮겨 담는다(런타임 객체는 전부 힙 소유).
                let i = self.heap.alloc(Obj::Str(s.clone()));
                Ok(Value::Str(i))
            }
            None => Err(VmError::BadConstant(idx)),
        }
    }

    fn const_name(&self, idx: u16) -> VmResult<&str> {
        match self.module.pool.get(idx) {
            Some(Constant::Str(s)) => Ok(s.as_str()),
            _ => Err(VmError::BadConstant(idx)),
        }
    }

    /// 전역 조회 실패 시 빌트인 이름 폴백(`let f = print;` 같은 값 위치
    /// 참조를 지원하기 위해 — 컴파일러는 직접 호출만 GetBuiltin으로 만든다).
    fn lookup_global(&self, name: &str) -> Option<Value> {
        if let Some(v) = self.globals.get(name) {
            return Some(*v);
        }
        // BUILTIN_NAMES 전체와 동일 집합 — compile_callee가 builtin
        // 호출을 LoadGlobal로 내리는 이상 모든 builtin 이름이 값으로
        // 해석돼야 한다(전역 섀도 `len = 5` 후 `len(...)`이 5를
        // 호출해 오류가 되는 인터프리터 의미론과 parity).
        const NAMES: [(&str, Builtin); 45] = [
            ("print", Builtin::Print),
            ("println", Builtin::Println),
            ("input", Builtin::Input),
            ("len", Builtin::Len),
            ("length", Builtin::Len),
            ("range", Builtin::Range),
            ("int", Builtin::ToInt),
            ("float", Builtin::ToFloat),
            ("str", Builtin::ToString),
            ("bool", Builtin::ToBool),
            ("abs", Builtin::Abs),
            ("min", Builtin::Min),
            ("max", Builtin::Max),
            ("sqrt", Builtin::Sqrt),
            ("pow", Builtin::Pow),
            ("append", Builtin::Append),
            ("push", Builtin::Append),
            ("pop", Builtin::Pop),
            ("contains", Builtin::Contains),
            ("split", Builtin::Split),
            ("join", Builtin::Join),
            ("sort", Builtin::Sort),
            ("reverse", Builtin::Reverse),
            ("map", Builtin::Map),
            ("filter", Builtin::Filter),
            // reduce도 값으로 노출 — interp BuiltinFunction(name:
            // "reduce")와 동일. call_builtin의 Reduce arm이
            // (list, fn, init) 3인자 규약을 구현한다.
            ("reduce", Builtin::Reduce),
            ("__ko_istask", Builtin::IsTask),
            ("__ko_suspend", Builtin::KoSuspend),
            ("__ko_await", Builtin::KoAwait),
            ("spawn", Builtin::Spawn),
            ("cancel", Builtin::Cancel),
            ("is_done", Builtin::IsDone),
            ("select", Builtin::Select),
            ("get", Builtin::Get),
            ("char", Builtin::ToChar),
            ("assert", Builtin::Assert),
            ("__ko_push_rebind", Builtin::PushRebind),
            ("__ko_pop_rebind", Builtin::PopRebind),
            ("channel", Builtin::Channel),
            ("send", Builtin::Send),
            ("recv", Builtin::Recv),
            ("try_recv", Builtin::TryRecv),
            ("close", Builtin::Close),
            ("is_closed", Builtin::IsClosed),
            ("stream", Builtin::Stream),
        ];
        NAMES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, b)| Value::Builtin(*b as u8))
    }

    fn find_or_open_upval(&mut self, pos: usize) -> VmResult<u32> {
        if let Some(&(_, idx)) = self.open_upvals.iter().find(|(p, _)| *p == pos) {
            return Ok(idx);
        }
        let idx = self.heap.alloc(Obj::Upvalue(UpvalState::Open(pos)));
        self.open_upvals.push((pos, idx));
        Ok(idx)
    }

    /// `from` 이상의 슬롯을 가리키는 열린 업벨류를 닫는다(값 포획).
    fn close_upvals_from(&mut self, from: usize) {
        let mut i = 0;
        while i < self.open_upvals.len() {
            let (pos, idx) = self.open_upvals[i];
            if pos >= from {
                let v = self.stack.get(pos).copied().unwrap_or(Value::Nil);
                if let Obj::Upvalue(state) = self.heap.get_mut(idx) {
                    *state = UpvalState::Closed(v);
                }
                self.open_upvals.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }

    fn upval_read(&self, idx: u16) -> VmResult<Value> {
        let heap_idx = *self
            .frames
            .last()
            .expect("frame")
            .upvals
            .get(idx as usize)
            .ok_or(VmError::BadUpvalue(idx))?;
        match self.heap.get(heap_idx) {
            Obj::Upvalue(UpvalState::Open(pos)) => {
                Ok(self.stack.get(*pos).copied().unwrap_or(Value::Nil))
            }
            Obj::Upvalue(UpvalState::Closed(v)) => Ok(*v),
            _ => Err(VmError::BadUpvalue(idx)),
        }
    }

    fn upval_write(&mut self, idx: u16, v: Value) -> VmResult<()> {
        let heap_idx = *self
            .frames
            .last()
            .expect("frame")
            .upvals
            .get(idx as usize)
            .ok_or(VmError::BadUpvalue(idx))?;
        match self.heap.get(heap_idx) {
            Obj::Upvalue(UpvalState::Open(pos)) => {
                let pos = *pos;
                if pos >= self.stack.len() {
                    self.stack.resize(pos + 1, Value::Nil);
                }
                self.stack[pos] = v;
            }
            _ => {
                if let Obj::Upvalue(state) = self.heap.get_mut(heap_idx) {
                    *state = UpvalState::Closed(v);
                }
            }
        }
        Ok(())
    }

    /// `Call argc`: 스택 `[callee, arg0..argN-1]`에서 호출을 준비한다.
    fn call_from_stack(&mut self, argc: usize) -> VmResult<()> {
        let len = self.stack.len();
        if len < argc + 1 {
            return Err(VmError::StackUnderflow);
        }
        let callee = self.stack[len - argc - 1];
        // 호출 인자도 독립 사본 — 인터프리터는 인자 평가마다 새 Value를
        // 만들어 callee의 파라미터 변형이 호출자에 새지 않는다.
        // 스택 위 값이라 복제 중에도 GC 근거는 유지된다.
        for i in (len - argc)..len {
            let v = self.stack[i];
            self.stack[i] = self.clone_value(v)?;
        }
        match callee {
            Value::Builtin(b) => {
                // 빌트인: callee+args를 모두 pop하고 결과를 푸시한다.
                let args = self.pop_n(argc)?;
                self.stack.pop();
                let b = Builtin::from_u8(b).ok_or(VmError::InvalidOperand("unknown builtin id"))?;
                let result = self.call_builtin(b, args)?;
                self.stack.push(result);
                Ok(())
            }
            Value::Closure(heap_idx) => {
                let (func, upvals) = match self.heap.get(heap_idx) {
                    Obj::Closure { func, upvalues, .. } => (*func, upvalues.clone()),
                    _ => return Err(self.type_err("corrupt closure object".into())),
                };
                if self.module.function(func).is_async {
                    // async fn — 프레임을 열지 않고 Task 값을 만든다.
                    let args = self.pop_n(argc)?;
                    self.stack.pop(); // callee
                    let task = self.spawn_task(callee, args)?;
                    self.stack.push(task);
                    return Ok(());
                }
                self.push_call_frame_checked(func, upvals, argc)?;
                // callee는 base-1에 남고 인자들이 슬롯 0..argc가 된다.
                Ok(())
            }
            Value::Func(func) => {
                if self.module.function(func).is_async {
                    let args = self.pop_n(argc)?;
                    self.stack.pop(); // callee
                    let task = self.spawn_task(callee, args)?;
                    self.stack.push(task);
                    return Ok(());
                }
                self.push_call_frame_checked(func, Vec::new(), argc)?;
                Ok(())
            }
            Value::EnumCtor(heap_idx) => {
                // 생성자 호출 — 프레임 없이 즉시 EnumVariant를 만든다.
                let (type_name, variant_name, arity) = match self.heap.get(heap_idx) {
                    Obj::EnumCtor {
                        type_name,
                        variant_name,
                        arity,
                    } => (type_name.clone(), variant_name.clone(), *arity),
                    _ => return Err(self.type_err("corrupt enum ctor object".into())),
                };
                if arity as usize != argc {
                    return Err(VmError::Custom(format!(
                        "{type_name}::{variant_name}() expects {arity} field(s), got {argc}"
                    )));
                }
                let args = self.pop_n(argc)?;
                self.stack.pop(); // callee
                let v = self.alloc_gc_with_roots(
                    Obj::EnumVariant {
                        type_name,
                        variant_name,
                        fields: args.clone(),
                    },
                    &args,
                )?;
                self.stack.push(Value::EnumVariant(v));
                Ok(())
            }
            other => Err(self.type_err(format!(
                "cannot call a {} value — {}",
                other.debug_kind(),
                display_value(&self.heap, &other)
            ))),
        }
    }

    /// Call 명령 경로: callee+args가 이미 스택 위에 있다(base는 그대로).
    fn push_call_frame_checked(
        &mut self,
        func: u16,
        upvals: Vec<u32>,
        argc: usize,
    ) -> VmResult<()> {
        let proto = self.module.function(func);
        if proto.arity as usize != argc {
            return Err(VmError::Custom(format!(
                "{}() expects {} argument(s), got {}",
                proto.name, proto.arity, argc
            )));
        }
        if self.frames.len() >= MAX_FRAMES {
            return Err(VmError::StackOverflow(MAX_FRAMES));
        }
        let base = self.stack.len() - argc;
        // 슬롯 영역을 사전 확보한다 — 로컬이 아직 정의되지 않은 상태에서
        // 스택 임시값이 push/pop돼도 슬롯 인덱스가 겹치지 않는다.
        let reserved = proto.slot_count as usize;
        if reserved > argc {
            self.stack.resize(base + reserved, Value::Nil);
        }
        self.frames.push(Frame {
            func,
            ip: 0,
            base,
            upvals,
        });
        Ok(())
    }

    /// 빌트인 함수 실행(인자는 호출 순서대로).
    fn call_builtin(&mut self, b: Builtin, args: Vec<Value>) -> VmResult<Value> {
        let need = |n: usize| -> VmResult<()> {
            if args.len() != n {
                return Err(VmError::WrongArity(
                    Box::leak(b.name().into()),
                    Box::leak(n.to_string().into_boxed_str()),
                    args.len(),
                ));
            }
            Ok(())
        };
        match b {
            Builtin::Print => {
                need(1)?;
                let v = args[0];
                self.output.push_str(&display_value(&self.heap, &v));
                Ok(Value::Nil)
            }
            Builtin::Println => {
                need(1)?;
                let v = args[0];
                self.output.push_str(&display_value(&self.heap, &v));
                self.output.push('\n');
                Ok(Value::Nil)
            }
            Builtin::Input => {
                // 인터프리터 builtin_input은 0-arity — 프롬프트 인자는
                // 허용하지 않는다(3백엔드 parity).
                if !args.is_empty() {
                    return Err(VmError::WrongArity("input", "0", args.len()));
                }
                use std::io::BufRead;
                let mut line = String::new();
                let _ = std::io::stdin().lock().read_line(&mut line);
                let line = line.trim_end_matches(['\n', '\r']).to_string();
                Ok(Value::Str(self.heap.alloc(Obj::Str(line))))
            }
            Builtin::Len => {
                need(1)?;
                // 사용자 len()은 Range를 거부 — 인터프리터/LLVM과 동일.
                // for-in 순회 길이는 Op::IterLen이 length_of로 별도 처리.
                if matches!(args[0], Value::Range(..)) {
                    return Err(self.type_err("len expects a string, list, map, or tuple".into()));
                }
                Ok(Value::Int(self.length_of(&args[0])? as i64))
            }
            Builtin::Range => {
                need(2)?;
                // 인터프리터 builtin_range와 동일 의미론: range(a,b)는
                // [a, a+1, ..., b-1] **리스트**(end 제외)를 반환한다.
                // 이전엔 Value::Range를 반환해 len()/표시가 divergence였다.
                // to_int과 같이 Int/Float/Char/Bool을 i64로 변환한다.
                let to_i = |v: &Value| -> VmResult<i64> {
                    match v {
                        Value::Int(i) => Ok(*i),
                        Value::Float(f) => Ok(*f as i64),
                        Value::Char(c) => Ok(*c as i64),
                        Value::Bool(b) => Ok(if *b { 1 } else { 0 }),
                        _ => Err(self.type_err("range expects integers".into())),
                    }
                };
                let lo = to_i(&args[0])?;
                let hi = to_i(&args[1])?;
                let items: Vec<Value> = (lo..hi).map(Value::Int).collect();
                Ok(Value::List(self.heap.alloc(Obj::List(items))))
            }
            Builtin::ToInt => {
                need(1)?;
                match args[0] {
                    Value::Int(i) => Ok(Value::Int(i)),
                    Value::Float(f) => Ok(Value::Int(f.trunc() as i64)),
                    Value::Bool(b) => Ok(Value::Int(i64::from(b))),
                    Value::Char(c) => Ok(Value::Int(c as u32 as i64)),
                    Value::Str(idx) => {
                        let Obj::Str(s) = self.heap.get(idx) else {
                            return Err(self.type_err("corrupt string object".into()));
                        };
                        let s = s.trim().to_string();
                        // 인터프리터와 동일 — i64 파싱 실패 시 f64로
                        // 파싱해 절하한다(int("3.9") == 3).
                        if let Ok(i) = s.parse::<i64>() {
                            Ok(Value::Int(i))
                        } else {
                            s.parse::<f64>()
                                .map(|f| Value::Int(f.trunc() as i64))
                                .map_err(|_| VmError::Custom(format!("cannot parse {s:?} as int")))
                        }
                    }
                    other => {
                        Err(self.type_err(format!("cannot apply int to {}", other.debug_kind())))
                    }
                }
            }
            Builtin::ToFloat => {
                need(1)?;
                match args[0] {
                    Value::Int(i) => Ok(Value::Float(i as f64)),
                    Value::Float(f) => Ok(Value::Float(f)),
                    Value::Bool(b) => Ok(Value::Float(if b { 1.0 } else { 0.0 })),
                    Value::Str(idx) => {
                        let Obj::Str(s) = self.heap.get(idx) else {
                            return Err(self.type_err("corrupt string object".into()));
                        };
                        let s = s.trim().to_string();
                        s.parse::<f64>()
                            .map(Value::Float)
                            .map_err(|_| VmError::Custom(format!("cannot parse {s:?} as float")))
                    }
                    other => {
                        Err(self.type_err(format!("cannot apply float to {}", other.debug_kind())))
                    }
                }
            }
            Builtin::ToString => {
                need(1)?;
                let v = args[0];
                Ok(Value::Str(
                    self.heap.alloc(Obj::Str(display_value(&self.heap, &v))),
                ))
            }
            Builtin::ToBool => {
                need(1)?;
                Ok(Value::Bool(truthy(&self.heap, &args[0])))
            }
            Builtin::ToChar => {
                need(1)?;
                // 인터프리터 builtin_char와 동일 — Char 통과,
                // Int는 코드포인트, String은 정확히 1글자만 허용.
                match args[0] {
                    Value::Char(c) => Ok(Value::Char(c)),
                    Value::Int(i) => char::from_u32(i as u32)
                        .map(Value::Char)
                        .ok_or_else(|| VmError::Custom(format!("cannot convert {i} to char"))),
                    Value::Str(idx) => {
                        let Obj::Str(st) = self.heap.get(idx) else {
                            return Err(self.type_err("corrupt string object".into()));
                        };
                        let mut cs = st.chars();
                        match (cs.next(), cs.next()) {
                            (Some(c), None) => Ok(Value::Char(c)),
                            _ => Err(VmError::Custom(format!("cannot convert {st:?} to char"))),
                        }
                    }
                    other => {
                        Err(self.type_err(format!("cannot apply char to {}", other.debug_kind())))
                    }
                }
            }
            Builtin::Assert => {
                need(1)?;
                // 인터프리터 builtin_assert와 동일 — falsy면 표시 값을
                // 포함한 "assertion failed" 오류.
                if truthy(&self.heap, &args[0]) {
                    Ok(Value::Nil)
                } else {
                    Err(VmError::Custom(format!(
                        "assertion failed: {}",
                        display_value(&self.heap, &args[0])
                    )))
                }
            }
            Builtin::Abs => {
                need(1)?;
                match args[0] {
                    Value::Int(i) => i
                        .checked_abs()
                        .map(Value::Int)
                        .ok_or(VmError::Arithmetic("integer overflow")),
                    Value::Float(f) => Ok(Value::Float(f.abs())),
                    other => {
                        Err(self.type_err(format!("cannot apply abs to {}", other.debug_kind())))
                    }
                }
            }
            Builtin::Min | Builtin::Max => {
                need(2)?;
                let is_min = b == Builtin::Min;
                let v = match (args[0], args[1]) {
                    (Value::Int(x), Value::Int(y)) => {
                        Value::Int(if is_min { x.min(y) } else { x.max(y) })
                    }
                    (x, y) => {
                        let (fx, fy) = (self.numeric_of(x)?, self.numeric_of(y)?);
                        Value::Float(if is_min { fx.min(fy) } else { fx.max(fy) })
                    }
                };
                Ok(v)
            }
            Builtin::Sqrt => {
                need(1)?;
                let f = self.numeric_of(args[0])?;
                Ok(Value::Float(f.sqrt()))
            }
            Builtin::Pow => {
                need(2)?;
                match (args[0], args[1]) {
                    (Value::Int(x), Value::Int(e)) if e >= 0 && e <= u32::MAX as i64 => x
                        .checked_pow(e as u32)
                        .map(Value::Int)
                        .ok_or(VmError::Arithmetic("integer overflow")),
                    (x, e) => {
                        let (fx, fe) = (self.numeric_of(x)?, self.numeric_of(e)?);
                        Ok(Value::Float(fx.powf(fe)))
                    }
                }
            }
            Builtin::Append => {
                need(2)?;
                let v = args[1];
                match args[0] {
                    Value::List(idx) => {
                        if let Obj::List(items) = self.heap.get_mut(idx) {
                            items.push(v);
                        }
                        Ok(Value::List(idx))
                    }
                    other => {
                        Err(self.type_err(format!("cannot apply append to {}", other.debug_kind())))
                    }
                }
            }
            Builtin::Pop => {
                need(1)?;
                match args[0] {
                    Value::List(idx) => {
                        let Obj::List(items) = self.heap.get_mut(idx) else {
                            return Err(self.type_err("corrupt list object".into()));
                        };
                        items
                            .pop()
                            .ok_or(VmError::Custom("pop from empty list".into()))
                    }
                    other => {
                        Err(self.type_err(format!("cannot apply pop to {}", other.debug_kind())))
                    }
                }
            }
            Builtin::PushRebind | Builtin::PopRebind => {
                // `push(변수, ...)`/`pop(변수)` 재바인딩 경로 — 컴파일러가
                // 첫 인자가 단순 Path일 때만 방출한다(interp
                // try_mutating_builtin parity). (새 리스트, ret) 튜플을
                // 반환하고 호출부가 변수를 재저장한다. 여기서는 값 의미론
                // 그대로 새 리스트를 만든다 — 인자는 call_from_stack이
                // 이미 깊은 복제해 원본 바인딩과 별칭을 공유하지 않는다.
                if args.is_empty() {
                    return Err(VmError::WrongArity(
                        Box::leak(b.name().into()),
                        Box::leak("1+".into()),
                        0,
                    ));
                }
                let src = args[0];
                let items = match src {
                    Value::List(idx) => match self.heap.get(idx) {
                        Obj::List(items) => items.clone(),
                        _ => return Err(self.type_err("corrupt list object".into())),
                    },
                    other => {
                        return Err(self.type_err(format!(
                            "cannot apply {} to {}",
                            b.name(),
                            other.debug_kind()
                        )))
                    }
                };
                let (mut new_items, ret) = if b == Builtin::PushRebind {
                    let mut v = items;
                    v.extend_from_slice(&args[1..]);
                    (v, Value::Nil)
                } else {
                    let mut v = items;
                    let popped = v
                        .pop()
                        .ok_or(VmError::IndexOutOfBounds { idx: -1, len: 0 })?;
                    (v, popped)
                };
                // 새 리스트/튜플 할당 — 요소들이 GC에서 살아있도록
                // temporary roots로 등록한다.
                let roots: Vec<Value> = new_items
                    .iter()
                    .chain(std::iter::once(&ret))
                    .copied()
                    .collect();
                let list_idx =
                    self.alloc_gc_with_roots(Obj::List(std::mem::take(&mut new_items)), &roots)?;
                let list_val = Value::List(list_idx);
                let tup_idx =
                    self.alloc_gc_with_roots(Obj::Tuple(vec![list_val, ret]), &[list_val, ret])?;
                Ok(Value::Tuple(tup_idx))
            }
            Builtin::Contains => {
                need(2)?;
                let (hay, needle) = (args[0], args[1]);
                let found = match hay {
                    Value::List(idx) => {
                        let Obj::List(items) = self.heap.get(idx) else {
                            return Err(self.type_err("corrupt list object".into()));
                        };
                        items.iter().any(|v| values_equal(&self.heap, v, &needle))
                    }
                    Value::Map(idx) => {
                        let Obj::Map(pairs) = self.heap.get(idx) else {
                            return Err(self.type_err("corrupt map object".into()));
                        };
                        // 인터프리터 builtin_contains와 동일 — 키는
                        // display 문자열로 정규화해 비교한다.
                        let want = display_value(&self.heap, &needle);
                        pairs
                            .iter()
                            .any(|(k, _)| display_value(&self.heap, k) == want)
                    }
                    Value::Str(idx) => {
                        // 함수형 contains는 인터프리터 builtin_contains와
                        // 동일하게 엄격 — needle은 Str/Char만 허용한다.
                        // (메서드 `"s".contains(x)`는 display 정규화 경로.)
                        match needle {
                            Value::Str(_) | Value::Char(_) => {}
                            ref other => {
                                return Err(self.type_err(format!(
                                    "type mismatch: expected string or char, got {}",
                                    other.debug_kind()
                                )));
                            }
                        }
                        let needle_s = display_value(&self.heap, &needle);
                        let Obj::Str(s) = self.heap.get(idx) else {
                            return Err(self.type_err("corrupt string object".into()));
                        };
                        s.contains(&needle_s)
                    }
                    other => {
                        return Err(self
                            .type_err(format!("cannot apply contains to {}", other.debug_kind())));
                    }
                };
                Ok(Value::Bool(found))
            }
            Builtin::Split => {
                need(2)?;
                let sep = self.string_of(args[1])?;
                // 메서드 경로(s.split)와 동일 — 빈 구분자는 명시 오류
                // (인터프리터/LLVM과 parity).
                if sep.is_empty() {
                    return Err(VmError::Custom("split: empty separator".into()));
                }
                let parts: Vec<Value> = match args[0] {
                    Value::Str(_) => {
                        let s = self.string_of(args[0])?;
                        s.split(&sep)
                            .map(|p| Value::Str(self.heap.alloc(Obj::Str(p.to_string()))))
                            .collect()
                    }
                    other => {
                        return Err(
                            self.type_err(format!("cannot apply split to {}", other.debug_kind()))
                        );
                    }
                };
                Ok(Value::List(self.heap.alloc(Obj::List(parts))))
            }
            Builtin::Join => {
                need(2)?;
                let sep = self.string_of(args[1])?;
                let parts: Vec<String> = match args[0] {
                    Value::List(idx) => {
                        let items = self.list_items(Value::List(idx))?;
                        items
                            .iter()
                            .map(|v| {
                                if let Value::Str(_) = v {
                                    self.string_of(*v)
                                } else {
                                    Ok(display_value(&self.heap, v))
                                }
                            })
                            .collect::<VmResult<Vec<_>>>()?
                    }
                    other => {
                        return Err(
                            self.type_err(format!("cannot apply join to {}", other.debug_kind()))
                        );
                    }
                };
                Ok(Value::Str(self.heap.alloc(Obj::Str(parts.join(&sep)))))
            }
            Builtin::Sort => {
                need(1)?;
                let items = self.list_items(args[0])?;
                // 인터프리터 sort_values_impl과 동일 규약 — 동질
                // int/float 혼합은 f64 키로 정렬하되 원소 타입은 보존,
                // 항상 새 리스트를 반환한다(원본 불변).
                let all_int = items.iter().all(|v| matches!(v, Value::Int(_)));
                let all_num = items
                    .iter()
                    .all(|v| matches!(v, Value::Int(_) | Value::Float(_)));
                let all_str = items.iter().all(|v| matches!(v, Value::Str(_)));
                let all_char = items.iter().all(|v| matches!(v, Value::Char(_)));
                let mut sorted = items;
                if all_int {
                    sorted.sort_by_key(|v| match v {
                        Value::Int(i) => *i,
                        _ => 0,
                    });
                } else if all_num {
                    sorted.sort_by(|a, b| {
                        let fa = match a {
                            Value::Int(i) => *i as f64,
                            Value::Float(f) => *f,
                            _ => 0.0,
                        };
                        let fb = match b {
                            Value::Int(i) => *i as f64,
                            Value::Float(f) => *f,
                            _ => 0.0,
                        };
                        fa.partial_cmp(&fb).unwrap_or(std::cmp::Ordering::Equal)
                    });
                } else if all_str {
                    let mut keys = Vec::with_capacity(sorted.len());
                    for v in &sorted {
                        keys.push(self.string_of(*v)?);
                    }
                    let mut paired: Vec<(String, Value)> = keys.into_iter().zip(sorted).collect();
                    paired.sort_by(|a, b| a.0.cmp(&b.0));
                    sorted = paired.into_iter().map(|(_, v)| v).collect();
                } else if all_char {
                    sorted.sort_by(|a, b| match (a, b) {
                        (Value::Char(x), Value::Char(y)) => x.cmp(y),
                        _ => std::cmp::Ordering::Equal,
                    });
                } else {
                    return Err(VmError::Custom(
                        "sort expects a list of one uniform type".into(),
                    ));
                }
                Ok(Value::List(self.heap.alloc(Obj::List(sorted))))
            }
            Builtin::Reverse => {
                need(1)?;
                match args[0] {
                    // 인터프리터와 동일 — 새 컬렉션을 반환하고 원본은
                    // 변경하지 않는다. 문자열도 문자 단위로 뒤집는다.
                    Value::List(idx) => {
                        let items = match self.heap.get(idx) {
                            Obj::List(items) => items.clone(),
                            _ => Vec::new(),
                        };
                        let mut items = items;
                        items.reverse();
                        Ok(Value::List(self.heap.alloc(Obj::List(items))))
                    }
                    Value::Str(idx) => {
                        let s = match self.heap.get(idx) {
                            Obj::Str(s) => s.clone(),
                            _ => String::new(),
                        };
                        Ok(Value::Str(
                            self.heap.alloc(Obj::Str(s.chars().rev().collect())),
                        ))
                    }
                    other => {
                        Err(self
                            .type_err(format!("cannot apply reverse to {}", other.debug_kind())))
                    }
                }
            }
            Builtin::Get => {
                need(2)?;
                // 맵은 인터프리터 builtin_get과 동일하게 display 문자열
                // 키로 조회한다 — VM 맵 키는 Value라 Char/Int 키도
                // 문자열 표현이 같으면 일치해야 parity가 유지된다.
                if let Value::Map(idx) = args[0] {
                    let want = display_value(&self.heap, &args[1]);
                    let Obj::Map(pairs) = self.heap.get(idx) else {
                        return Err(self.type_err("corrupt map object".into()));
                    };
                    return pairs
                        .iter()
                        .find(|(k, _)| display_value(&self.heap, k) == want)
                        .map(|(_, v)| *v)
                        .ok_or(VmError::Custom(format!("key not found: {want}")));
                }
                self.index_get(&args[0], &args[1], false)
            }
            Builtin::Map => {
                need(2)?;
                let f = args[1];
                let items = self.list_items(args[0])?;
                let mut out = Vec::with_capacity(items.len());
                for v in items {
                    out.push(self.call_value(f, vec![v])?);
                }
                Ok(Value::List(self.heap.alloc(Obj::List(out))))
            }
            Builtin::Filter => {
                need(2)?;
                let f = args[1];
                let items = self.list_items(args[0])?;
                let mut out = Vec::new();
                for v in items {
                    let _pred = self.call_value(f, vec![v])?;
                    if truthy(&self.heap, &_pred) {
                        out.push(v);
                    }
                }
                Ok(Value::List(self.heap.alloc(Obj::List(out))))
            }
            Builtin::Reduce => {
                // 인터프리터/LLVM과 동일한 3인자 형태 —
                // reduce(list, fn, init)는 빈 리스트에서도 init을 반환.
                need(3)?;
                let f = args[1];
                let items = self.list_items(args[0])?;
                let mut acc = args[2];
                for v in items {
                    acc = self.call_value(f, vec![acc, v])?;
                }
                Ok(acc)
            }
            // async 태스크 프로토콜 — desugar된 코드만 참조한다.
            Builtin::IsTask => {
                need(1)?;
                Ok(Value::Bool(matches!(
                    args[0],
                    Value::Task(_) | Value::ChanWait(_)
                )))
            }
            Builtin::KoSuspend => {
                need(3)?;
                let cont = args[1];
                let call_args = match args[2] {
                    Value::List(idx) => match self.heap.get(idx) {
                        Obj::List(items) => items.clone(),
                        _ => Vec::new(),
                    },
                    _ => Vec::new(),
                };
                match args[0] {
                    Value::Task(on) => {
                        let sidx = self.alloc_gc_with_roots(
                            Obj::Suspend {
                                on,
                                cont,
                                args: call_args,
                            },
                            &[],
                        )?;
                        Ok(Value::Suspend(sidx))
                    }
                    Value::ChanWait(ch) => {
                        let sidx = self.alloc_gc_with_roots(
                            Obj::SuspendChan {
                                ch,
                                cont,
                                args: call_args,
                            },
                            &[],
                        )?;
                        Ok(Value::SuspendChan(sidx))
                    }
                    _ => Err(VmError::Custom(
                        "__ko_suspend expects a task or channel wait as first argument".into(),
                    )),
                }
            }
            Builtin::KoAwait => {
                need(1)?;
                let v = args[0];
                self.await_value(v)
            }
            Builtin::Spawn => {
                // spawn(f, args...) — call_value가 async fn을 태스크로
                // 생성한다. 이미 Task인 값은 그대로 반환. 가변 인자.
                if args.is_empty() {
                    return Err(VmError::WrongArity(
                        Box::leak(b.name().into()),
                        Box::leak("1+".to_string().into_boxed_str()),
                        0,
                    ));
                }
                if matches!(args[0], Value::Task(_)) {
                    return Ok(args[0]);
                }
                let f = args[0];
                let rest = args[1..].to_vec();
                self.call_value(f, rest)
            }
            Builtin::Cancel => {
                // cancel(t) — 협조적 취소 요청. 태스크 핸들을 그대로 반환.
                need(1)?;
                match args[0] {
                    Value::Task(idx) => {
                        if let Obj::Task(t) = self.heap.get_mut(idx) {
                            t.cancelled = true;
                        }
                        Ok(args[0])
                    }
                    other => {
                        Err(self
                            .type_err(format!("cancel expects a task, got {}", other.debug_kind())))
                    }
                }
            }
            Builtin::IsDone => {
                // is_done(t) — 완료 여부 non-blocking 조회(에러 종료도 완료).
                need(1)?;
                match args[0] {
                    Value::Task(idx) => {
                        let done = match self.heap.get(idx) {
                            Obj::Task(t) => t.result.is_some(),
                            _ => false,
                        };
                        Ok(Value::Bool(done))
                    }
                    other => Err(self.type_err(format!(
                        "is_done expects a task, got {}",
                        other.debug_kind()
                    ))),
                }
            }
            Builtin::Select => {
                // select([t1, ...]) — 먼저 완료된 태스크의 인덱스.
                // 비태스크 원소는 명시 오류. 결과는 await로 획득한다.
                need(1)?;
                let Value::List(lidx) = args[0] else {
                    return Err(self.type_err(format!(
                        "select expects a list of tasks, got {}",
                        args[0].debug_kind()
                    )));
                };
                let items = match self.heap.get(lidx) {
                    Obj::List(v) => v.clone(),
                    _ => return Err(self.type_err("select expects a list of tasks".to_string())),
                };
                let mut targets = Vec::with_capacity(items.len());
                for (i, item) in items.iter().enumerate() {
                    match *item {
                        Value::Task(idx) => targets.push(idx),
                        other => {
                            return Err(self.type_err(format!(
                                "select expects a list of tasks, got {} at index {i}",
                                other.debug_kind()
                            )))
                        }
                    }
                }
                let idx = self.select_task(&targets)?;
                Ok(Value::Int(idx as i64))
            }
            // ---------- 채널 (설계 §7) ----------
            Builtin::Stream => {
                // stream(f) — 채널을 만들고 f(ch)를 호출한다(async fn
                // 값이면 태스크, 동기 callable이면 즉시 실행 — spawn과
                // 동일한 call_value 경로). 태스크 핸들은 버리고 채널을
                // 반환 — 소비자는 await recv(ch)로 순회한다(설계 §7.6).
                need(1)?;
                let ch_idx = self.alloc_gc(Obj::Channel {
                    queue: std::collections::VecDeque::new(),
                    closed: false,
                    id: crate::value::next_channel_id(),
                })?;
                let ch = Value::Channel(ch_idx);
                self.call_value(args[0], vec![ch])?;
                Ok(ch)
            }
            Builtin::Channel => {
                need(0)?;
                let idx = self.alloc_gc(Obj::Channel {
                    queue: std::collections::VecDeque::new(),
                    closed: false,
                    id: crate::value::next_channel_id(),
                })?;
                Ok(Value::Channel(idx))
            }
            Builtin::Send => {
                need(2)?;
                let (ch, v) = match args.as_slice() {
                    [Value::Channel(c), v] => (*c, *v),
                    [other, _] => {
                        return Err(self.type_err(format!(
                            "send expects a channel, got {}",
                            other.debug_kind()
                        )))
                    }
                    _ => unreachable!(),
                };
                match self.heap.get_mut(ch) {
                    Obj::Channel { queue, closed, .. } => {
                        if *closed {
                            return Err(VmError::Custom("cannot send on a closed channel".into()));
                        }
                        queue.push_back(v);
                        Ok(Value::Nil)
                    }
                    _ => Err(self.type_err("corrupt channel object".into())),
                }
            }
            Builtin::Recv => {
                need(1)?;
                let ch = match args[0] {
                    Value::Channel(c) => c,
                    other => {
                        return Err(self.type_err(format!(
                            "recv expects a channel, got {}",
                            other.debug_kind()
                        )))
                    }
                };
                // 빈+열림 → ChanWait 마커, 값 있음 또는 닫힘 → 즉시 수신.
                let ready = match self.heap.get(ch) {
                    Obj::Channel { queue, closed, .. } => !queue.is_empty() || *closed,
                    _ => return Err(self.type_err("corrupt channel object".into())),
                };
                if !ready {
                    return Ok(Value::ChanWait(ch));
                }
                let popped = match self.heap.get_mut(ch) {
                    Obj::Channel { queue, .. } => queue.pop_front(),
                    _ => unreachable!(),
                };
                Ok(match popped {
                    Some(v) => v,
                    // ready인데 큐가 비었다 = 닫힌 빈 채널 → None.
                    None => self.option_none(),
                })
            }
            Builtin::TryRecv => {
                need(1)?;
                let ch = match args[0] {
                    Value::Channel(c) => c,
                    other => {
                        return Err(self.type_err(format!(
                            "try_recv expects a channel, got {}",
                            other.debug_kind()
                        )))
                    }
                };
                let popped = match self.heap.get_mut(ch) {
                    Obj::Channel { queue, .. } => queue.pop_front(),
                    _ => return Err(self.type_err("corrupt channel object".into())),
                };
                Ok(match popped {
                    Some(v) => self.option_some(v),
                    None => self.option_none(),
                })
            }
            Builtin::Close => {
                need(1)?;
                let ch = match args[0] {
                    Value::Channel(c) => c,
                    other => {
                        return Err(self.type_err(format!(
                            "close expects a channel, got {}",
                            other.debug_kind()
                        )))
                    }
                };
                match self.heap.get_mut(ch) {
                    Obj::Channel { closed, .. } => {
                        *closed = true;
                        Ok(Value::Nil)
                    }
                    _ => Err(self.type_err("corrupt channel object".into())),
                }
            }
            Builtin::IsClosed => {
                need(1)?;
                let ch = match args[0] {
                    Value::Channel(c) => c,
                    other => {
                        return Err(self.type_err(format!(
                            "is_closed expects a channel, got {}",
                            other.debug_kind()
                        )))
                    }
                };
                match self.heap.get(ch) {
                    Obj::Channel { closed, .. } => Ok(Value::Bool(*closed)),
                    _ => Err(self.type_err("corrupt channel object".into())),
                }
            }
        }
    }

    /// `Option::Some(v)` / `Option::None` enum variant 값 생성 — 채널
    /// 빌트인의 try_recv/recv-closed 결과 표현에 사용한다.
    fn option_some(&mut self, v: Value) -> Value {
        Value::EnumVariant(self.heap.alloc(Obj::EnumVariant {
            type_name: "Option".into(),
            variant_name: "Some".into(),
            fields: vec![v],
        }))
    }

    fn option_none(&mut self) -> Value {
        Value::EnumVariant(self.heap.alloc(Obj::EnumVariant {
            type_name: "Option".into(),
            variant_name: "None".into(),
            fields: vec![],
        }))
    }

    /// 빌트인(map/filter/reduce)에서 클로저·함수를 호출한다.
    /// 인자를 직접 스택에 놓고 프레임을 Push한다(callee 더미 슬롯 포함 —
    /// Call 명령 경로와 Return 절단 레이아웃을 맞추기 위함).
    fn call_value(&mut self, callee: Value, args: Vec<Value>) -> VmResult<Value> {
        match callee {
            Value::Builtin(id) => {
                let b =
                    Builtin::from_u8(id).ok_or(VmError::InvalidOperand("unknown builtin id"))?;
                self.call_builtin(b, args)
            }
            Value::Closure(heap_idx) => {
                let (func, upvals) = match self.heap.get(heap_idx) {
                    Obj::Closure { func, upvalues, .. } => (*func, upvalues.clone()),
                    _ => return Err(self.type_err("corrupt closure object".into())),
                };
                if self.module.function(func).is_async {
                    return self.spawn_task(callee, args);
                }
                self.exec_call_frame(func, upvals, &args)
            }
            Value::Func(func) => {
                if self.module.function(func).is_async {
                    return self.spawn_task(callee, args);
                }
                self.exec_call_frame(func, Vec::new(), &args)
            }
            Value::EnumCtor(heap_idx) => {
                let (type_name, variant_name, arity) = match self.heap.get(heap_idx) {
                    Obj::EnumCtor {
                        type_name,
                        variant_name,
                        arity,
                    } => (type_name.clone(), variant_name.clone(), *arity),
                    _ => return Err(self.type_err("corrupt enum ctor object".into())),
                };
                if arity as usize != args.len() {
                    return Err(VmError::Custom(format!(
                        "{type_name}::{variant_name}() expects {arity} field(s), got {}",
                        args.len()
                    )));
                }
                let idx = self.alloc_gc_with_roots(
                    Obj::EnumVariant {
                        type_name,
                        variant_name,
                        fields: args.clone(),
                    },
                    &args,
                )?;
                Ok(Value::EnumVariant(idx))
            }
            other => Err(self.type_err(format!(
                "cannot call a {} value — {}",
                other.debug_kind(),
                display_value(&self.heap, &other)
            ))),
        }
    }

    /// async fn 호출 — 본문을 실행하지 않고 Task 값을 만들어 레지스트리에
    /// 등록한다. cont는 호출된 callee 값 자체(Func/Closure)다.
    fn spawn_task(&mut self, callee: Value, args: Vec<Value>) -> VmResult<Value> {
        let idx =
            self.alloc_gc_with_roots(Obj::Task(TaskState::new(callee, args.clone())), &args)?;
        let v = Value::Task(idx);
        self.tasks.push(v);
        Ok(v)
    }

    /// 태스크 continuation 호출 — is_async 검사를 우회해 프레임을 직접
    /// push한다(cont는 항상 is_async=false 세그먼트 함수 값).
    fn call_cont(&mut self, cont: Value, args: Vec<Value>) -> VmResult<Value> {
        match cont {
            Value::Func(func) => self.exec_call_frame(func, Vec::new(), &args),
            Value::Closure(heap_idx) => {
                let (func, upvals) = match self.heap.get(heap_idx) {
                    Obj::Closure { func, upvalues, .. } => (*func, upvalues.clone()),
                    _ => return Err(self.type_err("corrupt closure object".into())),
                };
                self.exec_call_frame(func, upvals, &args)
            }
            other => {
                Err(self.type_err(format!("invalid task continuation: {}", other.debug_kind())))
            }
        }
    }

    /// `await` 대상 처리 — Task면 스케줄러로 완료까지 구동, 채널 대기
    /// 마커(ChanWait)면 채널 준비까지 round-robin 구동, 아니면 즉시 반환.
    fn await_value(&mut self, v: Value) -> VmResult<Value> {
        match v {
            Value::Task(idx) => self.schedule_until(idx),
            Value::ChanWait(ch) => self.await_channel(ch),
            other => Ok(other),
        }
    }

    /// 채널이 준비될 때까지 round-robin으로 다른 태스크를 구동한다 —
    /// `await recv(ch)`의 비세그먼트 경로. 준비 판정은 poll_task_step의
    /// Chan 게이트와 동일: 큐 선두 pop, 닫힘+빈 큐면 `None`.
    fn await_channel(&mut self, ch: u32) -> VmResult<Value> {
        loop {
            let ready = match self.heap.get(ch) {
                Obj::Channel { queue, closed, .. } => !queue.is_empty() || *closed,
                _ => return Err(self.type_err("corrupt channel object".into())),
            };
            if ready {
                let popped = match self.heap.get_mut(ch) {
                    Obj::Channel { queue, .. } => queue.pop_front(),
                    _ => unreachable!(),
                };
                return Ok(match popped {
                    Some(v) => v,
                    None => self.option_none(),
                });
            }
            let tasks = self.tasks.clone();
            let mut progressed = false;
            for tv in &tasks {
                let Value::Task(idx) = *tv else { continue };
                if self.task_result(idx).is_some() || self.task_in_poll(idx) {
                    continue;
                }
                if self.poll_task_step(idx)? {
                    progressed = true;
                }
            }
            if !progressed {
                return Err(VmError::Custom(self.deadlock_report()));
            }
        }
    }

    /// 대상 태스크 완료까지 레지스트리 전체를 round-robin poll한다.
    fn schedule_until(&mut self, target: u32) -> VmResult<Value> {
        loop {
            if let Some(res) = self.task_result(target) {
                return match res {
                    Ok(v) => Ok(v),
                    Err(e) => Err(match e.thrown {
                        // 원본 throw 값을 재보존 — 호출자의 route_error가
                        // catch에 원본 Value를 바인딩한다(문자열 아님).
                        Some(v) => {
                            self.pending_thrown = Some(v);
                            VmError::UncaughtException(display_value(&self.heap, &v))
                        }
                        None => VmError::Custom(format!("task failed: {}", e.message)),
                    }),
                };
            }
            let tasks = self.tasks.clone();
            let mut progressed = false;
            for tv in &tasks {
                let Value::Task(idx) = *tv else { continue };
                if self.task_result(idx).is_some() {
                    continue;
                }
                if self.task_in_poll(idx) {
                    continue;
                }
                if self.poll_task_step(idx)? {
                    progressed = true;
                }
                if self.task_result(target).is_some() {
                    break;
                }
            }
            if self.task_result(target).is_some() {
                continue;
            }
            if !progressed {
                return Err(VmError::Custom(self.deadlock_report()));
            }
        }
    }

    /// `select` — 타겟 중 아무거나 완료될 때까지 round-robin poll하고
    /// 완료된 태스크의 인덱스(리스트 순서상 가장 앞선 것)를 반환한다.
    /// schedule_until과 동일하게 스텝 직후마다 완료를 확인한다.
    fn select_task(&mut self, targets: &[u32]) -> VmResult<usize> {
        if targets.is_empty() {
            return Err(VmError::Custom(
                "select expects a non-empty list of tasks".to_string(),
            ));
        }
        let first_done = |vm: &Self| {
            targets
                .iter()
                .position(|&idx| vm.task_result(idx).is_some())
        };
        loop {
            if let Some(i) = first_done(self) {
                return Ok(i);
            }
            let tasks = self.tasks.clone();
            let mut progressed = false;
            for tv in &tasks {
                if first_done(self).is_some() {
                    break;
                }
                let Value::Task(idx) = *tv else { continue };
                if self.task_result(idx).is_some() || self.task_in_poll(idx) {
                    continue;
                }
                if self.poll_task_step(idx)? {
                    progressed = true;
                }
                if first_done(self).is_some() {
                    break;
                }
            }
            if first_done(self).is_some() {
                continue;
            }
            if !progressed {
                return Err(VmError::Custom(self.deadlock_report()));
            }
        }
    }

    fn task_result(&self, idx: u32) -> Option<Result<Value, TaskError>> {
        match self.heap.get(idx) {
            Obj::Task(t) => t.result.clone(),
            _ => None,
        }
    }

    fn task_in_poll(&self, idx: u32) -> bool {
        matches!(self.heap.get(idx), Obj::Task(t) if t.in_poll)
    }

    /// 데드락 시 wait-for 관계를 나열한다 — 인터프리터 deadlock_report와
    /// 동일 형식. 태스크 id는 힙 인덱스.
    fn deadlock_report(&self) -> String {
        let mut lines = vec!["deadlock: no runnable tasks — wait-for edges:".to_string()];
        for tv in &self.tasks {
            let Value::Task(idx) = *tv else { continue };
            let (done, waiting) = match self.heap.get(idx) {
                Obj::Task(t) => (t.result.is_some(), t.waiting_on),
                _ => continue,
            };
            if done {
                continue;
            }
            match waiting {
                Some(WaitTarget::Task(w)) => lines.push(format!(
                    "  {} waits on {}",
                    self.task_label(idx),
                    self.task_label(w)
                )),
                Some(WaitTarget::Chan(ch)) => {
                    let id = match self.heap.get(ch) {
                        Obj::Channel { id, .. } => *id,
                        _ => 0,
                    };
                    lines.push(format!("  {} waits on channel#{id}", self.task_label(idx)))
                }
                None => lines.push(format!(
                    "  {} has no wait target (scheduler await or internal state)",
                    self.task_label(idx)
                )),
            }
        }
        lines.join("\n")
    }

    /// 태스크 표시명 — `task#<heap idx> '<cont 이름>'`.
    fn task_label(&self, idx: u32) -> String {
        let name = match self.heap.get(idx) {
            Obj::Task(t) if t.result.is_some() => return format!("task#{idx} <done>"),
            Obj::Task(t) => match t.cont {
                Some(Value::Func(f)) => self
                    .module
                    .functions
                    .get(f as usize)
                    .map(|p| clean_segment_name(&p.name))
                    .unwrap_or_else(|| format!("func#{f}")),
                Some(Value::Closure(c)) => match self.heap.get(c) {
                    Obj::Closure { func, .. } => self
                        .module
                        .functions
                        .get(*func as usize)
                        .map(|p| clean_segment_name(&p.name))
                        .unwrap_or_else(|| format!("closure#{c}")),
                    _ => format!("closure#{c}"),
                },
                Some(Value::Builtin(b)) => Builtin::from_u8(b)
                    .map(|x| x.name().to_string())
                    .unwrap_or_else(|| "builtin".into()),
                _ => "task".to_string(),
            },
            _ => "task".to_string(),
        };
        format!("task#{idx} '{name}'")
    }

    /// 태스크 한 턴 poll — 최대 1회 cont 호출. 반환: poll 실행 여부.
    fn poll_task_step(&mut self, idx: u32) -> VmResult<bool> {
        // 협조적 취소 — 다음 poll 경계에서 즉시 에러 결과로 종료한다.
        let cancelled = matches!(self.heap.get(idx), Obj::Task(t) if t.cancelled);
        if cancelled {
            if let Obj::Task(t) = self.heap.get_mut(idx) {
                t.result = Some(Err(TaskError {
                    message: "cancelled".into(),
                    thrown: None,
                }));
                t.waiting_on = None;
            }
            return Ok(true);
        }
        // 자식 완료 확인 → args 마지막 슬롯에 결과를 꿰어 재개 준비.
        let waiting = match self.heap.get(idx) {
            Obj::Task(t) => t.waiting_on,
            _ => return Ok(false),
        };
        if let Some(w) = waiting {
            match w {
                WaitTarget::Task(wt) => match self.task_result(wt) {
                    None => return Ok(false),
                    Some(Err(e)) => {
                        if let Obj::Task(t) = self.heap.get_mut(idx) {
                            t.result = Some(Err(e));
                            t.waiting_on = None;
                        }
                        return Ok(true);
                    }
                    Some(Ok(v)) => {
                        if let Obj::Task(t) = self.heap.get_mut(idx) {
                            t.waiting_on = None;
                            if let Some(last) = t.args.last_mut() {
                                *last = v;
                            }
                        }
                        if std::env::var("KO_VM_TRACE").is_ok() {
                            if let Obj::Task(t) = self.heap.get(idx) {
                                eprintln!("[trace] task#{idx} resume args={:?}", t.args);
                            }
                        }
                    }
                },
                WaitTarget::Chan(ch) => {
                    // 채널 게이트 — 큐가 비어있고 열려있으면 대기 유지.
                    // 준비되면 수신을 여기서 수행해 args 마지막 슬롯에 주입.
                    let ready = match self.heap.get(ch) {
                        Obj::Channel { queue, closed, .. } => !queue.is_empty() || *closed,
                        _ => return Err(self.type_err("corrupt channel object".into())),
                    };
                    if !ready {
                        return Ok(false);
                    }
                    let popped = match self.heap.get_mut(ch) {
                        Obj::Channel { queue, .. } => queue.pop_front(),
                        _ => unreachable!(),
                    };
                    let v = match popped {
                        Some(v) => v,
                        None => self.option_none(),
                    };
                    if let Obj::Task(t) = self.heap.get_mut(idx) {
                        t.waiting_on = None;
                        if let Some(last) = t.args.last_mut() {
                            *last = v;
                        }
                    }
                }
            }
        }
        let (cont, args) = match self.heap.get_mut(idx) {
            Obj::Task(t) => (t.cont.take(), std::mem::take(&mut t.args)),
            _ => return Ok(false),
        };
        let Some(c) = cont else {
            if let Obj::Task(t) = self.heap.get_mut(idx) {
                t.result = Some(Err(TaskError {
                    message: "task has no continuation and no result".into(),
                    thrown: None,
                }));
            }
            return Ok(true);
        };
        if let Obj::Task(t) = self.heap.get_mut(idx) {
            t.in_poll = true;
        }
        // 태스크 poll 중에는 외부 try 핸들러를 격리한다 — 세그먼트 안의
        // 런타임 오류가 바깥 catch로 새어 프레임을 오염시키는 것을 막는다.
        // 세그먼트 자체의 try는 poll 동안 자기 핸들러를 정상 설치·해제한다.
        let saved_handlers = std::mem::take(&mut self.handlers);
        let saved_depth = self.frames.len();
        let r = self.call_cont(c, args);
        // 오류로 중단됐으면 태스크 프레임을 unwind한다 — exec_until이
        // Err를 반환할 때 프레임/스택이 중간 상태로 남기 때문이다.
        if r.is_err() {
            self.unwind_frames_to(saved_depth);
        }
        self.handlers = saved_handlers;
        if let Obj::Task(t) = self.heap.get_mut(idx) {
            t.in_poll = false;
        }
        match r {
            Ok(Value::Suspend(sidx)) => {
                let (on, cont, args) = match self.heap.get(sidx) {
                    Obj::Suspend { on, cont, args } => (*on, *cont, args.clone()),
                    _ => return Err(self.type_err("corrupt suspend marker".into())),
                };
                if let Obj::Task(t) = self.heap.get_mut(idx) {
                    t.waiting_on = Some(WaitTarget::Task(on));
                    t.cont = Some(cont);
                    t.args = args;
                }
            }
            Ok(Value::SuspendChan(sidx)) => {
                let (ch, cont, args) = match self.heap.get(sidx) {
                    Obj::SuspendChan { ch, cont, args } => (*ch, *cont, args.clone()),
                    _ => return Err(self.type_err("corrupt suspend_chan marker".into())),
                };
                if let Obj::Task(t) = self.heap.get_mut(idx) {
                    t.waiting_on = Some(WaitTarget::Chan(ch));
                    t.cont = Some(cont);
                    t.args = args;
                }
            }
            Ok(v) => {
                if let Obj::Task(t) = self.heap.get_mut(idx) {
                    t.result = Some(Ok(v));
                }
            }
            Err(e) => {
                // throw 기원 오류만 원본 Value를 회수 — route_throw가
                // pending_thrown에 남긴다. 런타임 오류는 thrown=None.
                let thrown = if matches!(e, VmError::UncaughtException(_)) {
                    self.pending_thrown.take()
                } else {
                    None
                };
                let m = e.to_string();
                if let Obj::Task(t) = self.heap.get_mut(idx) {
                    t.result = Some(Err(TaskError { message: m, thrown }));
                }
            }
        }
        Ok(true)
    }

    /// 프레임을 `depth`까지 unwind한다 — Return의 스택 절단 규약과 동일
    /// (callee 슬롯 base-1까지 절단, 엔트리는 0까지).
    fn unwind_frames_to(&mut self, depth: usize) {
        while self.frames.len() > depth {
            if let Some(f) = self.frames.pop() {
                let cut = if f.base == 0 { 0 } else { f.base - 1 };
                self.stack.truncate(cut);
            }
        }
        self.handlers.retain(|h| h.frame < self.frames.len());
    }

    /// 프로그램 종료 후 남은 태스크를 round-robin으로 drain한다.
    fn drain_tasks(&mut self) -> VmResult<()> {
        let mut first_err: Option<String> = None;
        loop {
            let tasks = self.tasks.clone();
            let mut pending = false;
            let mut progressed = false;
            for tv in &tasks {
                let Value::Task(idx) = *tv else { continue };
                if self.task_result(idx).is_some() || self.task_in_poll(idx) {
                    continue;
                }
                pending = true;
                if self.poll_task_step(idx)? {
                    progressed = true;
                }
                if let Some(Err(e)) = self.task_result(idx) {
                    if first_err.is_none() {
                        first_err = Some(match e.thrown {
                            Some(d) => {
                                format!("uncaught exception: {}", display_value(&self.heap, &d))
                            }
                            None => e.message,
                        });
                    }
                }
            }
            if !pending {
                break;
            }
            if !progressed {
                return Err(VmError::Custom(self.deadlock_report()));
            }
        }
        match first_err {
            Some(m) => Err(VmError::Custom(format!("task failed: {m}"))),
            None => Ok(()),
        }
    }

    /// 프레임을 push하고 반환될 때까지 실행한다. 실행 중 예외가 이
    /// callee보다 바깥 프레임의 핸들러로 라우팅되면 callee는 폐기
    /// 대상 — Unwind 센티널을 반환해 상위 route_error가 삼키고
    /// 핸들러 프레임을 외부 exec_until이 이어서 구동하게 한다.
    fn exec_call_frame(&mut self, func: u16, upvals: Vec<u32>, args: &[Value]) -> VmResult<Value> {
        self.push_call_frame_owned(func, upvals, args)?;
        let depth = self.frames.len() - 1;
        self.unwind_to = None;
        let r = self.exec_until(depth);
        if self.unwind_to.is_some_and(|f| f < depth) {
            return Err(VmError::Unwind);
        }
        r
    }

    /// call_value 경로: args를 소유 벡터로 받아 새 프레임을 구성한다.
    fn push_call_frame_owned(
        &mut self,
        func: u16,
        upvals: Vec<u32>,
        args: &[Value],
    ) -> VmResult<()> {
        let proto = self.module.function(func);
        if proto.arity as usize != args.len() {
            return Err(VmError::Custom(format!(
                "{}() expects {} argument(s), got {}",
                proto.name,
                proto.arity,
                args.len()
            )));
        }
        if self.frames.len() >= MAX_FRAMES {
            return Err(VmError::StackOverflow(MAX_FRAMES));
        }
        let base = self.stack.len() + 1; // callee 더미 슬롯 하나를 남긴다
        self.stack.push(Value::Nil);
        self.stack.extend_from_slice(args);
        // 슬롯 영역 사전 확보(Call 경로와 동일 규약). 로컬 슬롯은
        // base..base+slot_count-1 — 인자 뒤에 Nil을 채워야 하며,
        // base+reserved-args.len()으로 줄이면 마지막 인자가 잘린다.
        let reserved = proto.slot_count as usize;
        if reserved > args.len() {
            self.stack.resize(base + reserved, Value::Nil);
        }
        self.frames.push(Frame {
            func,
            ip: 0,
            base,
            upvals,
        });
        Ok(())
    }

    fn length_of(&self, v: &Value) -> VmResult<usize> {
        match v {
            Value::Str(idx) => match self.heap.get(*idx) {
                Obj::Str(s) => Ok(s.chars().count()),
                _ => Err(self.type_err("corrupt string object".into())),
            },
            Value::List(idx) => match self.heap.get(*idx) {
                Obj::List(items) => Ok(items.len()),
                _ => Err(self.type_err("corrupt list object".into())),
            },
            Value::Tuple(idx) => match self.heap.get(*idx) {
                Obj::Tuple(items) => Ok(items.len()),
                _ => Err(self.type_err("corrupt tuple object".into())),
            },
            Value::Map(idx) => match self.heap.get(*idx) {
                Obj::Map(pairs) => Ok(pairs.len()),
                _ => Err(self.type_err("corrupt map object".into())),
            },
            Value::Range(lo, hi, incl) => {
                // len() 빌트인은 Builtin::Len에서 Range를 명시 거부한다 —
                // 여기서는 range 인덱싱(r[i]) 내부 용도로만 허용.
                let span = if hi >= lo { (hi - lo) as usize } else { 0 };
                Ok(if *incl && hi >= lo { span + 1 } else { span })
            }
            other => Err(self.type_err(format!("cannot apply len to {}", other.debug_kind()))),
        }
    }

    fn list_items(&mut self, v: Value) -> VmResult<Vec<Value>> {
        match v {
            Value::List(idx) => match self.heap.get(idx) {
                Obj::List(items) => Ok(items.clone()),
                _ => Err(self.type_err("corrupt list object".into())),
            },
            other => Err(self.type_err(format!(
                "cannot apply list operation to {}",
                other.debug_kind()
            ))),
        }
    }

    fn string_of(&self, v: Value) -> VmResult<String> {
        match v {
            Value::Str(idx) => match self.heap.get(idx) {
                Obj::Str(s) => Ok(s.clone()),
                _ => Err(self.type_err("corrupt string object".into())),
            },
            other => Err(self.type_err(format!(
                "cannot apply string operation to {}",
                other.debug_kind()
            ))),
        }
    }

    fn numeric_of(&self, v: Value) -> VmResult<f64> {
        match v {
            Value::Int(i) => Ok(i as f64),
            Value::Float(f) => Ok(f),
            other => Err(self.type_err(format!(
                "cannot apply numeric operation to {}",
                other.debug_kind()
            ))),
        }
    }

    /// 인터프리터 Value::to_int과 동일 — Int/Float(절단)/Char/Bool을
    /// i64로 변환한다. numeric_of(f64)는 Char/Bool을 거부하고 -1.0이
    /// `as usize`에서 0으로 포화되는 등 인덱스 인자 의미론이 어긋난다.
    fn int_of(&self, v: Value) -> VmResult<i64> {
        match v {
            Value::Int(i) => Ok(i),
            Value::Float(f) => Ok(f as i64),
            Value::Char(c) => Ok(c as i64),
            Value::Bool(b) => Ok(if b { 1 } else { 0 }),
            other => Err(self.type_err(format!("cannot convert {} to int", other.debug_kind()))),
        }
    }

    fn binary_add(&mut self) -> VmResult<()> {
        let b = self.stack.pop().ok_or(VmError::StackUnderflow)?;
        let a = self.stack.pop().ok_or(VmError::StackUnderflow)?;
        let v = match (a, b) {
            (Value::Int(x), Value::Int(y)) => Value::Int(
                x.checked_add(y)
                    .ok_or(VmError::Arithmetic("integer overflow"))?,
            ),
            (Value::Str(x), Value::Str(y)) => {
                let s = match (self.heap.get(x), self.heap.get(y)) {
                    (Obj::Str(s1), Obj::Str(s2)) => format!("{s1}{s2}"),
                    _ => return Err(self.type_err("corrupt string object".into())),
                };
                Value::Str(self.heap.alloc(Obj::Str(s)))
            }
            // 인터프리터 add의 (String, other) → 문자열 + display(other)
            // 규약 — "n=" + 5 = "n=5", "x" + [1] = "x[1]" 등.
            (Value::Str(x), y) => {
                let sx = match self.heap.get(x) {
                    Obj::Str(s) => s.clone(),
                    _ => return Err(self.type_err("corrupt string object".into())),
                };
                let dy = display_value(&self.heap, &y);
                Value::Str(self.heap.alloc(Obj::Str(format!("{sx}{dy}"))))
            }
            // (Char, Char) → 2글자 문자열 — 인터프리터 add와 동일.
            (Value::Char(x), Value::Char(y)) => {
                let mut s = String::new();
                s.push(x);
                s.push(y);
                Value::Str(self.heap.alloc(Obj::Str(s)))
            }
            // (List, List) → 새 리스트 연결 — 원소는 깊은 복제해
            // 중첩 컬렉션 별칭이 원본에 새지 않게 한다(값 의미론).
            (Value::List(x), Value::List(y)) => {
                let mut items = match self.heap.get(x) {
                    Obj::List(v) => v.clone(),
                    _ => return Err(self.type_err("corrupt list object".into())),
                };
                let extra = match self.heap.get(y) {
                    Obj::List(v) => v.clone(),
                    _ => return Err(self.type_err("corrupt list object".into())),
                };
                for v in extra {
                    items.push(self.clone_value(v)?);
                }
                Value::List(self.heap.alloc(Obj::List(items)))
            }
            (x, y) => {
                let (fx, fy) = (self.numeric_of(x)?, self.numeric_of(y)?);
                Value::Float(fx + fy)
            }
        };
        self.stack.push(v);
        Ok(())
    }

    fn binary_arith(&mut self, op: Op) -> VmResult<()> {
        let b = self.stack.pop().ok_or(VmError::StackUnderflow)?;
        let a = self.stack.pop().ok_or(VmError::StackUnderflow)?;
        let v = match (a, b) {
            (Value::Int(x), Value::Int(y)) => Value::Int(match op {
                Op::Sub => x
                    .checked_sub(y)
                    .ok_or(VmError::Arithmetic("integer overflow"))?,
                Op::Mul => x
                    .checked_mul(y)
                    .ok_or(VmError::Arithmetic("integer overflow"))?,
                Op::Div => x
                    .checked_div(y)
                    .ok_or(VmError::Arithmetic("division by zero"))?,
                Op::Rem => x
                    .checked_rem(y)
                    .ok_or(VmError::Arithmetic("division by zero"))?,
                _ => unreachable!("binary_arith called with {op:?}"),
            }),
            // 문자열 반복 — 인터프리터 eval_arith의 (Int,String)/(String,Int)
            // → repeat 규약과 동일. 음수 횟수는 인터프리터가 usize 캐스트로
            // 사실상 패닉하는 경로라 명시 오류로 대체한다.
            (Value::Int(n), Value::Str(si)) | (Value::Str(si), Value::Int(n)) if op == Op::Mul => {
                if n < 0 {
                    return Err(VmError::Custom("repeat: negative count".into()));
                }
                let s = match self.heap.get(si) {
                    Obj::Str(s) => s.clone(),
                    _ => return Err(self.type_err("corrupt string object".into())),
                };
                Value::Str(self.heap.alloc(Obj::Str(s.repeat(n as usize))))
            }
            (x, y) => {
                let (fx, fy) = (self.numeric_of(x)?, self.numeric_of(y)?);
                Value::Float(match op {
                    Op::Sub => fx - fy,
                    Op::Mul => fx * fy,
                    Op::Div => fx / fy,
                    Op::Rem => fx % fy,
                    _ => unreachable!(),
                })
            }
        };
        self.stack.push(v);
        Ok(())
    }

    fn binary_compare(&mut self, op: Op) -> VmResult<()> {
        let b = self.stack.pop().ok_or(VmError::StackUnderflow)?;
        let a = self.stack.pop().ok_or(VmError::StackUnderflow)?;
        let ord: std::cmp::Ordering = match (&a, &b) {
            (Value::Int(x), Value::Int(y)) => x.cmp(y),
            (Value::Str(x), Value::Str(y)) => {
                let (Obj::Str(sx), Obj::Str(sy)) = (self.heap.get(*x), self.heap.get(*y)) else {
                    return Err(self.type_err("corrupt string object".into()));
                };
                sx.cmp(sy)
            }
            // char 순서 비교 — 코드포인트 기준(인터프리터 cmp와 동일).
            (Value::Char(x), Value::Char(y)) => x.cmp(y),
            // Bool 순서 비교 — false < true (인터프리터 cmp와 동일).
            (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
            _ => {
                let (fx, fy) = (self.numeric_of(a)?, self.numeric_of(b)?);
                match fx.partial_cmp(&fy) {
                    Some(o) => o,
                    // NaN은 모든 순서 비교에서 false — 인터프리터와 동일.
                    None => {
                        self.stack.push(Value::Bool(false));
                        return Ok(());
                    }
                }
            }
        };
        let result = match op {
            Op::Lt => ord.is_lt(),
            Op::Le => ord.is_le(),
            Op::Gt => ord.is_gt(),
            Op::Ge => ord.is_ge(),
            _ => unreachable!(),
        };
        self.stack.push(Value::Bool(result));
        Ok(())
    }

    fn binary_bitwise(&mut self, op: Op) -> VmResult<()> {
        let b = self.stack.pop().ok_or(VmError::StackUnderflow)?;
        let a = self.stack.pop().ok_or(VmError::StackUnderflow)?;
        let v = match (a, b) {
            (Value::Bool(x), Value::Bool(y)) => match op {
                Op::BitAnd => Value::Bool(x && y),
                Op::BitOr => Value::Bool(x || y),
                Op::BitXor => Value::Bool(x ^ y),
                _ => return Err(self.type_err("shift expects integers".into())),
            },
            (Value::Int(x), Value::Int(y)) => Value::Int(match op {
                Op::BitAnd => x & y,
                Op::BitOr => x | y,
                Op::BitXor => x ^ y,
                Op::Shl => {
                    let amt = u32::try_from(y)
                        .map_err(|_| VmError::Arithmetic("shift amount out of range"))?;
                    x.checked_shl(amt)
                        .ok_or(VmError::Arithmetic("shift overflow"))?
                }
                Op::Shr => {
                    let amt = u32::try_from(y)
                        .map_err(|_| VmError::Arithmetic("shift amount out of range"))?;
                    x.checked_shr(amt)
                        .ok_or(VmError::Arithmetic("shift overflow"))?
                }
                _ => unreachable!(),
            }),
            _ => {
                return Err(self.type_err("bitwise operation expects integers or bools".into()));
            }
        };
        self.stack.push(v);
        Ok(())
    }

    fn unary_neg(&mut self) -> VmResult<()> {
        let v = self.stack.pop().ok_or(VmError::StackUnderflow)?;
        match v {
            Value::Int(i) => {
                self.stack.push(Value::Int(
                    i.checked_neg()
                        .ok_or(VmError::Arithmetic("integer overflow"))?,
                ));
            }
            Value::Float(f) => self.stack.push(Value::Float(-f)),
            other => {
                return Err(
                    self.type_err(format!("cannot apply negation to {}", other.debug_kind()))
                );
            }
        }
        Ok(())
    }

    /// `field_access` — GetField(`a.b`) 경로면 true. 인터프리터의
    /// eval_field/eval_index 구분과 동일하게 enum variant는 필드 문법의
    /// 숫자 문자열 키만 위치 접근으로 해석하고, 인덱스 문법(`e[0]`,
    /// `e["0"]`)은 BadIndexTarget 오류가 된다.
    fn index_get(&self, obj: &Value, key: &Value, field_access: bool) -> VmResult<Value> {
        match (obj, key) {
            // 위치 인덱스는 인터프리터 eval_index와 동일하게 to_int
            // 의미론(Int/Float/Char/Bool)을 적용한다 — `s[true]`→s[1].
            (Value::List(idx), k) => {
                let i = self.int_of(*k)?;
                let Obj::List(items) = self.heap.get(*idx) else {
                    return Err(self.type_err("corrupt list object".into()));
                };
                let i = Self::norm_index(i, items.len())?;
                Ok(items[i])
            }
            (Value::Tuple(idx), Value::Str(key_idx)) if field_access => {
                // `t.0` — 튜플 위치 필드 접근. 필드명은 GetField 경로의
                // Str("0")로 오며 숫자 문자열만 위치 인덱스로 해석한다
                // (인터프리터 eval_field의 Tuple 암·enum `.0`과 동일 규칙).
                // 반드시 일반 `(Value::Tuple, k)` 암보다 앞에 와야 한다 —
                // 그 암은 키 타입 무관하게 int_of를 시도해 Str 키에서
                // 먼저 실패한다.
                let digit = match self.heap.get(*key_idx) {
                    Obj::Str(s) => s.parse::<usize>().ok(),
                    _ => None,
                };
                let Some(i) = digit else {
                    let fname = match self.heap.get(*key_idx) {
                        Obj::Str(s) => s.clone(),
                        _ => "?".to_string(),
                    };
                    return Err(VmError::Custom(format!(
                        "cannot access field `{fname}` on type `tuple`"
                    )));
                };
                let Obj::Tuple(items) = self.heap.get(*idx) else {
                    return Err(self.type_err("corrupt tuple object".into()));
                };
                if i >= items.len() {
                    return Err(VmError::IndexOutOfBounds {
                        idx: i as i64,
                        len: items.len(),
                    });
                }
                Ok(items[i])
            }
            (Value::Tuple(idx), k) => {
                let i = self.int_of(*k)?;
                let Obj::Tuple(items) = self.heap.get(*idx) else {
                    return Err(self.type_err("corrupt tuple object".into()));
                };
                let i = Self::norm_index(i, items.len())?;
                Ok(items[i])
            }
            (Value::Str(idx), k) => {
                let i = self.int_of(*k)?;
                let Obj::Str(s) = self.heap.get(*idx) else {
                    return Err(self.type_err("corrupt string object".into()));
                };
                let chars: Vec<char> = s.chars().collect();
                let i = Self::norm_index(i, chars.len())?;
                Ok(Value::Char(chars[i]))
            }
            (Value::Range(lo, _hi, _incl), k) => {
                let i = self.int_of(*k)?;
                let count = self.length_of(obj)? as i64;
                if i < 0 || i >= count {
                    return Err(VmError::IndexOutOfBounds {
                        idx: i,
                        len: count as usize,
                    });
                }
                Ok(Value::Int(lo + i))
            }
            (Value::Map(idx), k) => {
                let Obj::Map(pairs) = self.heap.get(*idx) else {
                    return Err(self.type_err("corrupt map object".into()));
                };
                // 인터프리터 eval_index와 동일 — 키는 display 문자열로
                // 정규화해 비교한다(Int/Char/Bool 키도 문자열 표현 일치).
                let want = display_value(&self.heap, k);
                pairs
                    .iter()
                    .find(|(k2, _)| display_value(&self.heap, k2) == want)
                    .map(|(_, v)| *v)
                    .ok_or_else(|| VmError::MissingKey(display_value(&self.heap, k)))
            }
            (Value::EnumVariant(idx), Value::Str(key_idx)) if field_access => {
                // `e.0` — GetField 경로의 `.0` 파서 하강은 Str("0") 키로 온다.
                // 숫자 문자열이면 위치 접근으로 해석한다(인터프리터 eval_field).
                let digit = match self.heap.get(*key_idx) {
                    Obj::Str(s) => s.parse::<usize>().ok(),
                    _ => None,
                };
                let Some(i) = digit else {
                    // 인터프리터 eval_field와 동일 메시지.
                    let fname = match self.heap.get(*key_idx) {
                        Obj::Str(s) => s.clone(),
                        _ => "?".to_string(),
                    };
                    return Err(VmError::Custom(format!(
                        "enum variant has no field `{fname}` (use numeric index)"
                    )));
                };
                let Obj::EnumVariant { fields, .. } = self.heap.get(*idx) else {
                    return Err(self.type_err("corrupt enum variant object".into()));
                };
                let i = Self::norm_index(i as i64, fields.len())?;
                Ok(fields[i])
            }
            (Value::Struct(idx), Value::Str(key_idx)) => {
                // `p.x` — 파서의 Field 하강은 Str 키로 온다.
                let key = match self.heap.get(*key_idx) {
                    Obj::Str(s) => s.clone(),
                    _ => return Err(VmError::BadKeyType),
                };
                let Obj::Struct { fields, .. } = self.heap.get(*idx) else {
                    return Err(self.type_err("corrupt struct object".into()));
                };
                fields
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| *v)
                    .ok_or_else(|| VmError::MissingKey(key.clone()))
            }
            _ => Err(VmError::BadIndexTarget {
                kind: obj.debug_kind(),
            }),
        }
    }

    fn index_set(&mut self, obj: &Value, key: &Value, v: Value) -> VmResult<()> {
        match (obj, key) {
            (Value::List(idx), k) => {
                // index_get과 동일 — to_int 의미론으로 Bool/Char/Float
                // 인덱스도 허용한다(인터프리터 index_assign 규약).
                let i = self.int_of(*k)?;
                let Obj::List(items) = self.heap.get_mut(*idx) else {
                    return Err(self.type_err("corrupt list object".into()));
                };
                let len = items.len();
                let pos = if i < 0 { len as i64 + i } else { i };
                match usize::try_from(pos) {
                    Ok(p) if p < len => items[p] = v,
                    _ => {
                        // 인터프리터 index_assign과 동일 — len 위치
                        // append는 없고 전부 index out of bounds.
                        return Err(VmError::IndexOutOfBounds { idx: i, len });
                    }
                }
                Ok(())
            }
            (Value::Map(idx), k) => {
                // 인터프리터 eval_index 대입과 동일 — 키를 display 문자열로
                // 정규화해 저장·조회한다(비문자열 키 타입도 문자열 키와
                // 동일하게 취급).
                let nk = {
                    let s = display_value(&self.heap, k);
                    Value::Str(self.heap.alloc(Obj::Str(s)))
                };
                // 값 동등 비교가 힙을 읽으므로 먼저 키-인덱스를 찾고
                // mutable 재진입을 피한다.
                let hit = {
                    let Obj::Map(pairs) = self.heap.get(*idx) else {
                        return Err(self.type_err("corrupt map object".into()));
                    };
                    pairs
                        .iter()
                        .position(|(k2, _)| values_equal(&self.heap, k2, &nk))
                };
                let Obj::Map(pairs) = self.heap.get_mut(*idx) else {
                    return Err(self.type_err("corrupt map object".into()));
                };
                match hit {
                    Some(p) => pairs[p].1 = v,
                    None => pairs.push((nk, v)),
                }
                Ok(())
            }
            (Value::Struct(idx), Value::Str(key_idx)) => {
                // `p.x = v` — Field 대입은 컴파일 시 Str 키 GetIndex/SetIndex로
                // 내려온다. 인덱스 대입과 동일하게 힙 객체를 직접 갱신한다.
                let key = match self.heap.get(*key_idx) {
                    Obj::Str(s) => s.clone(),
                    _ => return Err(VmError::BadKeyType),
                };
                let pos = {
                    let Obj::Struct { fields, .. } = self.heap.get(*idx) else {
                        return Err(self.type_err("corrupt struct object".into()));
                    };
                    fields.iter().position(|(k, _)| *k == key)
                };
                let Some(p) = pos else {
                    return Err(VmError::MissingKey(key));
                };
                let Obj::Struct { fields, .. } = self.heap.get_mut(*idx) else {
                    return Err(self.type_err("corrupt struct object".into()));
                };
                fields[p].1 = v;
                Ok(())
            }
            _ => Err(VmError::BadIndexTarget {
                kind: obj.debug_kind(),
            }),
        }
    }

    fn norm_index(i: i64, len: usize) -> VmResult<usize> {
        let len = len as i64;
        let pos = if i < 0 { len + i } else { i };
        if pos < 0 || pos >= len {
            return Err(VmError::IndexOutOfBounds {
                idx: i,
                len: len as usize,
            });
        }
        Ok(pos as usize)
    }

    /// 값 의미론 깊은 복제 — 인터프리터는 컬렉션을 포함한 모든 Value가
    /// 고유 소유라 대입/인자/반환 경계에서 독립 사본이 된다. VM의 힙
    /// 객체는 인덱스로 공유되므로 바인딩 경계에서 재귀 복제해 동일
    /// 의미론을 만든다. `heap.alloc` 직접 사용 — GC를 유발하지 않아
    /// 복제 도중 원본/신규 객체가 회수될 일이 없다.
    /// Str(불변)/Closure·Task·Suspend(공유 의도)는 그대로 통과시킨다.
    /// bare `None` 구체화 — 인터프리터 eval_path 규약: Option의
    /// 0-인자 생성자는 값으로 흐를 때 항상 Option::None 변형이다.
    /// VM은 전역에 EnumCtor로 등록하므로 로드 지점에서 변환한다.
    /// Some/Ok/Err와 사용자 0-인자 생성자는 생성자 "값"으로 남는다.
    /// 0-인자 생성자(EnumCtor arity 0)는 로드 시점에 유닛 변형 값으로
    /// 구체화한다 — 인터프리터/LLVM 의미론(`Color::Red`는 variant 값,
    /// `Color::Red()` 호출은 오류). `None`뿐 아니라 사용자 enum의
    /// 0-필드 변형도 동일 규약. arity>0 생성자(Some/Ok/E::A)는
    /// 호출 가능한 ctor 값으로 유지한다.
    fn materialize_none(&mut self, v: Value) -> Value {
        let Value::EnumCtor(idx) = v else {
            return v;
        };
        let Obj::EnumCtor {
            type_name,
            variant_name,
            arity,
        } = self.heap.get(idx)
        else {
            return v;
        };
        if *arity != 0 {
            return v;
        }
        let (type_name, variant_name) = (type_name.clone(), variant_name.clone());
        Value::EnumVariant(self.heap.alloc(Obj::EnumVariant {
            type_name,
            variant_name,
            fields: vec![],
        }))
    }

    fn clone_value(&mut self, v: Value) -> VmResult<Value> {
        match v {
            Value::List(idx) => {
                let items = match self.heap.get(idx) {
                    Obj::List(items) => items.clone(),
                    _ => return Err(self.type_err("corrupt list object".into())),
                };
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.clone_value(it)?);
                }
                Ok(Value::List(self.heap.alloc(Obj::List(out))))
            }
            Value::Map(idx) => {
                let pairs = match self.heap.get(idx) {
                    Obj::Map(pairs) => pairs.clone(),
                    _ => return Err(self.type_err("corrupt map object".into())),
                };
                let mut out = Vec::with_capacity(pairs.len());
                for (k, val) in pairs {
                    out.push((self.clone_value(k)?, self.clone_value(val)?));
                }
                Ok(Value::Map(self.heap.alloc(Obj::Map(out))))
            }
            Value::Tuple(idx) => {
                let items = match self.heap.get(idx) {
                    Obj::Tuple(items) => items.clone(),
                    _ => return Err(self.type_err("corrupt tuple object".into())),
                };
                let mut out = Vec::with_capacity(items.len());
                for it in items {
                    out.push(self.clone_value(it)?);
                }
                Ok(Value::Tuple(self.heap.alloc(Obj::Tuple(out))))
            }
            Value::EnumVariant(idx) => {
                let (type_name, variant_name, fields) = match self.heap.get(idx) {
                    Obj::EnumVariant {
                        type_name,
                        variant_name,
                        fields,
                    } => (type_name.clone(), variant_name.clone(), fields.clone()),
                    _ => return Err(self.type_err("corrupt enum variant".into())),
                };
                let mut out = Vec::with_capacity(fields.len());
                for f in fields {
                    out.push(self.clone_value(f)?);
                }
                Ok(Value::EnumVariant(self.heap.alloc(Obj::EnumVariant {
                    type_name,
                    variant_name,
                    fields: out,
                })))
            }
            Value::Struct(idx) => {
                let (type_name, fields) = match self.heap.get(idx) {
                    Obj::Struct { type_name, fields } => (type_name.clone(), fields.clone()),
                    _ => return Err(self.type_err("corrupt struct object".into())),
                };
                let mut out = Vec::with_capacity(fields.len());
                for (k, f) in fields {
                    out.push((k, self.clone_value(f)?));
                }
                Ok(Value::Struct(self.heap.alloc(Obj::Struct {
                    type_name,
                    fields: out,
                })))
            }
            other => Ok(other),
        }
    }

    fn alloc_gc(&mut self, obj: Obj) -> VmResult<u32> {
        self.alloc_gc_with_roots(obj, &[])
    }

    /// Allocate while temporarily rooting values that have been popped from
    /// the VM stack into constructor locals but are referenced by `obj`.
    fn alloc_gc_with_roots(&mut self, obj: Obj, temporary_roots: &[Value]) -> VmResult<u32> {
        if self.heap.allocs_since_gc >= self.heap.threshold() {
            let mut roots: Vec<Value> = self.stack.clone();
            roots.extend(self.globals.values().copied());
            roots.extend_from_slice(&self.tasks);
            roots.extend_from_slice(temporary_roots);
            let upval_roots: Vec<u32> = self.open_upvals.iter().map(|(_, idx)| *idx).collect();
            self.heap.collect(&roots, &upval_roots);
        }
        Ok(self.heap.alloc(obj))
    }
}

impl Value {
    /// 오류 메시지용 값 종류 이름.
    fn debug_kind(&self) -> &'static str {
        match self {
            // 인터프리터 type_name의 "unit"과 통일 — Nil은 unit 표현.
            Value::Nil => "unit",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Char(_) => "char",
            Value::Str(_) => "string",
            Value::List(_) => "list",
            Value::Map(_) => "map",
            Value::Tuple(_) => "tuple",
            Value::Range(..) => "range",
            Value::Func(_) => "function",
            Value::Closure(_) => "closure",
            Value::Builtin(_) => "builtin",
            Value::EnumCtor(_) => "enum constructor",
            Value::EnumVariant(_) => "enum variant",
            Value::Struct(_) => "struct",
            Value::Task(_) => "task",
            Value::Suspend(_) => "suspend",
            Value::Channel(_) => "channel",
            Value::ChanWait(_) => "chan_wait",
            Value::SuspendChan(_) => "suspend_chan",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ko_bytecode::compile_program;
    use ko_symbol::SymbolTable;
    use ko_udl::LanguageProfile;

    /// KO 소스 → 파싱 → 바이트코드 컴파일 → VM 실행 → 출력 반환.
    fn run_source(src: &str) -> Result<(String, Value), String> {
        let profile = LanguageProfile::english_rust();
        let mut symbols = SymbolTable::new();
        let (tokens, errs) =
            ko_lexer::tokenize(src, ko_source::FileId::new(0), &profile, &mut symbols);
        assert!(errs.is_empty(), "lexer errors: {errs:?}");
        let parser = ko_parser::Parser::with_config(ko_parser::ParserConfig {
            block: ko_parser::BlockKind::Brace,
            recover: false,
        });
        let program = parser
            .parse_program(&tokens, &profile, &mut symbols)
            .map_err(|e| format!("parse error: {e:?}"))?;
        let module = compile_program(&program, &symbols).map_err(|e| e.to_string())?;
        let mut vm = Vm::new(&module);
        let result = vm.run().map_err(|e| e.to_string())?;
        Ok((vm.take_output(), result))
    }

    fn expect_output(src: &str, expected: &str) {
        match run_source(src) {
            Ok((out, _)) => {
                assert_eq!(out, expected, "output mismatch for: {src}");
            }
            Err(e) => panic!("vm run failed for {src}: {e}"),
        }
    }

    #[test]
    fn arithmetic_and_entry() {
        expect_output("fn main() { print(1 + 2 * 3); }", "7");
    }

    #[test]
    fn globals_fn_as_value() {
        // 최상위 함수 참조는 클로저로 포장된다(MakeClosure 경로).
        expect_output(
            "fn inc(x) { return x + 1; }\nfn main() { let f = inc; print(f(41)); }",
            "42",
        );
    }

    #[test]
    fn deep_recursion_no_native_overflow() {
        // 힙 프레임 VM의 핵심 근거: 트리 인터프리터와 달리 깊은 재귀도
        // 네이티브 스택 크래시 없이 실행된다.
        let src = "fn count(n) { if n == 0 { return 0; } return count(n - 1) + 1; }\n\
                   fn main() { print(count(20000)); }";
        expect_output(src, "20000");
    }

    #[test]
    fn stack_overflow_is_error_not_crash() {
        let src = "fn spin(n) { return spin(n + 1); }\nfn main() { return spin(0); }";
        match run_source(src) {
            Ok(_) => panic!("expected stack overflow error"),
            Err(msg) => assert!(
                msg.contains("stack overflow"),
                "expected stack overflow message, got: {msg}"
            ),
        }
    }

    #[test]
    fn while_loop_and_mutation() {
        expect_output(
            "fn main() { let mut i = 0; let mut s = 0; while i < 5 { s = s + i; i = i + 1; } print(s); }",
            "10",
        );
    }

    #[test]
    fn for_range() {
        expect_output(
            "fn main() { let mut s = 0; for i in 1..5 { s = s + i; } print(s); }",
            "10",
        );
    }

    #[test]
    fn if_else_chain() {
        expect_output(
            "fn classify(n) { if n > 0 { return \"pos\"; } else { return \"neg\"; } }\n\
             fn main() { print(classify(3)); print(classify(-1)); }",
            "posneg",
        );
    }

    #[test]
    fn match_literal_arms() {
        expect_output(
            "fn main() { let x = 2; match x { 1 => print(\"one\"); 2 => print(\"two\"); _ => print(\"other\") } }",
            "two",
        );
    }

    #[test]
    fn match_range_pattern() {
        expect_output(
            "fn main() { let x = 7; match x { 1..=5 => print(\"low\"); 6..=10 => print(\"high\"); _ => print(\"other\") } }",
            "high",
        );
    }

    #[test]
    fn match_tuple_pattern() {
        expect_output(
            "fn main() { match (1, 2) { (1, 2) => print(\"pair\"); _ => print(\"no\") } }",
            "pair",
        );
    }

    #[test]
    fn match_tuple_pattern_mismatch() {
        expect_output(
            "fn main() { match (1, 2) { (1, 3) => print(\"pair\"); _ => print(\"no\") } }",
            "no",
        );
    }

    #[test]
    fn match_ident_binding() {
        expect_output(
            "fn main() { let x = 42; match x { 0 => print(\"zero\"); y => { print(\"got\"); print(y); } } }",
            "got42",
        );
    }

    #[test]
    fn closure_capture_and_mutation() {
        expect_output(
            "fn make_counter() { let mut n = 0; let inc = |x| { n = n + x; return n; }; return inc; }\n\
             fn main() { let c = make_counter(); print(c(3)); print(c(4)); }",
            "37",
        );
    }

    #[test]
    fn string_concat_and_builtins() {
        expect_output(
            "fn main() { let s = \"ab\" + \"cd\"; print(s); print(len(s)); }",
            "abcd4",
        );
    }

    #[test]
    fn list_literal_index_assign() {
        expect_output(
            "fn main() { let a = [10, 20, 30]; a[1] = 99; print(a[0]); print(a[1]); print(a[2]); }",
            "109930",
        );
    }

    #[test]
    fn map_literal_get_set() {
        expect_output(
            "fn main() { let m = {\"k\": 1}; print(m[\"k\"]); m[\"k\"] = 5; print(m[\"k\"]); }",
            "15",
        );
    }

    #[test]
    fn map_new_key_append() {
        expect_output(
            "fn main() { let m = {1: 100}; m[2] = 200; print(m[1]); print(m[2]); }",
            "100200",
        );
    }

    #[test]
    fn builtins_sort_reverse_join() {
        // sort/reverse는 리스트 객체를 제자리 변경한다 — s, r은 같은
        // 힙 객체를 참조하므로 이후 조회에도 반영된다(참조 의미론).
        expect_output(
            "fn main() { let a = [3, 1, 2]; let s = sort(a); print(s[0]); print(s[2]); let r = reverse(s); print(r[0]); let t = join(r, \"-\"); print(t); }",
            "1333-2-1",
        );
    }

    #[test]
    fn higher_order_map_filter_reduce() {
        expect_output(
            "fn main() { let a = [1, 2, 3, 4]; let b = map(a, |x| x * 2); print(b[3]); let c = filter(a, |x| x > 2); print(c[0]); print(c[1]); let d = reduce(a, |acc, x| acc + x, 0); print(d); }",
            "83410",
        );
    }

    #[test]
    fn pipe_operator() {
        expect_output("fn main() { print(5 |> |x| x + 1); }", "6");
    }

    #[test]
    fn match_no_arm_throws_clear_error() {
        // 컴파일러는 match 미일치를 Throw로 만든다 — VM 예외 경로 검증.
        // (try/catch는 bytecode 컴파일러가 아직 미지원 — C-3 격차이므로
        // 여기서는 미포획 Throw가 명확한 오류가 되는지만 확인한다.)
        let src = "fn main() { let x = 5; match x { 1 => print(\"one\") } }";
        match run_source(src) {
            Ok(_) => panic!("expected no-matching-arm error"),
            Err(msg) => assert!(
                msg.contains("no matching arm"),
                "expected no-matching-arm message, got: {msg}"
            ),
        }
    }

    #[test]
    fn division_by_zero_is_error() {
        let src = "fn main() { let z = 0; print(5 / z); }";
        match run_source(src) {
            Ok(_) => panic!("expected division by zero error"),
            Err(msg) => assert!(
                msg.contains("division by zero"),
                "expected division by zero, got: {msg}"
            ),
        }
    }

    #[test]
    fn unary_and_comparison() {
        // 단항 마이너스 우선순위 표준화(T2.5): -3 + 1 == (-3) + 1 == -2.
        expect_output(
            "fn main() { print(-3 + 1); print(2 < 3); print(!(1 == 2)); }",
            "-2truetrue",
        );
    }

    #[test]
    fn logical_short_circuit() {
        expect_output(
            "fn side(x) { print(\"side\"); return true; }\n\
             fn main() { if false && side(1) { print(\"t\"); } else { print(\"f\"); } }",
            "f",
        );
    }

    #[test]
    fn tuple_index() {
        expect_output("fn main() { let t = (1, 2, 3); print(t[1]); }", "2");
    }

    #[test]
    fn nested_collection_assign() {
        expect_output(
            "fn main() { let n = [[1, 2], [3, 4]]; n[1][0] = 9; print(n[1][0]); }",
            "9",
        );
    }

    #[test]
    fn string_char_index_and_len() {
        expect_output(
            "fn main() { let s = \"가나다\"; print(s[1]); print(len(s)); }",
            "나3",
        );
    }

    // ---------- method calls (T2.3) ----------

    #[test]
    fn string_method_calls() {
        expect_output(
            "fn main() { let s = \" Hello \"; print(s.trim().len()); print(s.upper().contains(\"HELLO\")); print(s.find(\"e\")); }",
            "5true2",
        );
    }

    #[test]
    fn string_split_join_replace() {
        expect_output(
            "fn main() { let parts = \"a,b,c\".split(\",\"); print(parts.len()); print(parts.join(\"|\")); print(\"xay\".replace(\"a\", \"-\")); }",
            "3a|b|cx-y",
        );
    }

    #[test]
    fn list_method_calls() {
        expect_output(
            "fn main() { let a = [3, 1, 2]; print(a.len()); print(a.first()); print(a.last()); print(a.contains(2)); print(a.index_of(1)); print(a.sort()[0]); }",
            "332true11",
        );
    }

    #[test]
    fn list_higher_order_methods() {
        expect_output(
            "fn main() { let a = [1, 2, 3]; print(a.map(|x| x * 2)[2]); print(a.filter(|x| x > 1).len()); print(a.reduce(|acc, x| acc + x)); }",
            "626",
        );
    }

    #[test]
    fn range_patterns_distinguish_exclusive_and_inclusive_endpoints() {
        expect_output(
            "fn main() { match 3 { 1..3 => print(\"exclusive\"); _ => print(\"fallback\"); } match 3 { 1..=3 => print(\"inclusive\"); _ => print(\"fallback\"); } }",
            "fallbackinclusive",
        );
    }

    #[test]
    fn match_guard_can_read_pattern_binding() {
        expect_output(
            "fn main() { match 2 { n when n > 0 => print(n); _ => print(0); } }",
            "2",
        );
    }

    #[test]
    fn map_method_calls() {
        expect_output(
            "fn main() { let m = {\"a\": 1, \"b\": 2}; print(m.len()); print(m.has(\"a\")); print(m.get(\"b\")); print(m.keys().len()); }",
            "2true22",
        );
    }

    #[test]
    fn unknown_method_is_clear_error() {
        let src = "fn main() { let s = \"x\"; s.frobnicate(); }";
        match run_source(src) {
            Ok(_) => panic!("expected unknown method error"),
            Err(msg) => assert!(
                msg.contains("frobnicate"),
                "expected method name in error, got: {msg}"
            ),
        }
    }

    // ---------- struct runtime (T4) ----------

    #[test]
    fn struct_construction_and_field_access() {
        expect_output(
            "struct Point { x: Int, y: Int }\nfn main() { let p = Point { x: 10, y: 20 }; print(p.x); print(p.y); }",
            "1020",
        );
    }

    #[test]
    fn struct_display_and_equality() {
        expect_output(
            "struct Point { x: Int, y: Int }\nfn main() { let a = Point { x: 1, y: 2 }; let b = Point { x: 1, y: 2 }; print(a); print(a == b); print(a == Point { x: 9, y: 9 }); }",
            "Point { x: 1, y: 2 }truefalse",
        );
    }

    #[test]
    fn struct_field_in_expression() {
        expect_output(
            "struct Point { x: Int, y: Int }\nfn sum(p: Point) -> Int { return p.x + p.y; }\nfn main() { let p = Point { x: 3, y: 4 }; print(sum(p)); }",
            "7",
        );
    }

    #[test]
    fn collection_constructor_roots_temporary_children_during_gc() {
        // String concatenation allocates heap strings without triggering a
        // collection. Cross the threshold, then construct a list whose only
        // reference to its child has just been popped into the constructor's
        // Rust-local Vec.
        let src = "fn main() { let mut i = 0; while i < 400 { let junk = \"a\" + \"b\"; i = i + 1; } let nested = [\"live\" + \"-child\"]; print(nested[0]); }";
        expect_output(src, "live-child");
    }

    #[test]
    fn struct_nested_values_survive_gc() {
        expect_output(
            "struct Wrap { inner: List }\nfn main() { let w = Wrap { inner: [7, 8] }; let mut i = 0; while i < 300 { i = i + 1; let junk = [i, i]; } print(w.inner[0]); print(w.inner[1]); }",
            "78",
        );
    }

    #[test]
    fn struct_missing_field_is_clear_error() {
        let src = "struct Point { x: Int, y: Int }\nfn main() { let p = Point { x: 1, y: 2 }; print(p.z); }";
        match run_source(src) {
            Ok(_) => panic!("expected missing field error"),
            Err(msg) => assert!(
                msg.contains("key not found") || msg.contains("z"),
                "expected field error, got: {msg}"
            ),
        }
    }

    // ---------- enum runtime (T3.1) ----------

    #[test]
    fn enum_unit_variant_creation_and_display() {
        expect_output(
            "enum Color { Red, Green, Blue }\nfn main() { let c = Color::Green; print(c); }",
            "Color::Green",
        );
    }

    #[test]
    fn enum_tuple_variant_creation_and_display() {
        expect_output(
            "enum Color { Rgb(Int, Int, Int) }\nfn main() { print(Color::Rgb(255, 0, 0)); }",
            "Color::Rgb(255, 0, 0)",
        );
    }

    #[test]
    fn enum_match_unit_variants() {
        expect_output(
            "enum Color { Red, Green, Blue }\nfn describe(c: Color) -> Int { match c { Color::Red => { return 1; } Color::Green => { return 2; } Color::Blue => { return 3; } } }\nfn main() -> Int { print(describe(Color::Green)); print(describe(Color::Blue)); }",
            "23",
        );
    }

    #[test]
    fn enum_match_variant_with_binding() {
        expect_output(
            "enum Color { Rgb(Int, Int, Int) }\nfn red_value(c: Color) -> Int { match c { Color::Rgb(r, g, b) => { return r + b; } } }\nfn main() -> Int { print(red_value(Color::Rgb(42, 0, 8))); }",
            "50",
        );
    }

    #[test]
    fn enum_field_access_by_index() {
        expect_output(
            "enum Point { XY(Int, Int) }\nfn main() { let p = Point::XY(10, 20); print(p.0 + p.1); }",
            "30",
        );
    }

    #[test]
    fn enum_len_and_get_methods() {
        expect_output(
            "enum Triplet { T(Int, Int, Int) }\nenum Dir { North, South }\nfn main() { let t = Triplet::T(1, 2, 3); print(t.len()); print(t.get(1)); print(Dir::North.len()); }",
            "320",
        );
    }

    #[test]
    fn enum_constructor_wrong_arity_is_error() {
        let src = "enum Color { Rgb(Int, Int, Int) }\nfn main() { let c = Color::Rgb(1); }";
        match run_source(src) {
            Ok(_) => panic!("expected arity error"),
            Err(msg) => assert!(
                msg.contains("expects 3 field(s)"),
                "expected arity error, got: {msg}"
            ),
        }
    }

    #[test]
    fn enum_pattern_mismatch_falls_to_wildcard() {
        expect_output(
            "enum Color { Red, Green }\nfn main() { let c = Color::Red; match c { Color::Green => print(\"g\"); _ => print(\"other\") } }",
            "other",
        );
    }

    #[test]
    fn enum_variant_survives_gc() {
        // 열거형 값이 GC 사이클을 거쳐도 살아 있어야 한다(필드 추적 검증).
        let src = "enum Box { Item(Int, Int, Int) }\nfn main() { let b = Box::Item(7, 8, 9); let mut i = 0; while i < 300 { i = i + 1; let junk = [i, i, i]; } print(b.0); print(b.2); }";
        expect_output(src, "79");
    }

    // ---------- try/catch/throw (T2.2) ----------

    #[test]
    fn try_catch_thrown_value_binds() {
        expect_output(
            "fn risky() -> Int { throw 42; }\nfn main() -> Int { try { risky(); print(\"no\"); } catch e { print(e); } }",
            "42",
        );
    }

    #[test]
    fn try_catch_runtime_error_is_caught() {
        expect_output(
            "fn main() -> Int { try { let z = 0; let x = 1 / z; print(\"no\"); } catch e { print(\"caught\"); } }",
            "caught",
        );
    }

    #[test]
    fn try_value_is_body_value_when_no_throw() {
        expect_output(
            "fn main() -> Int { let v = try { 7 } catch e { 0 }; print(v); }",
            "7",
        );
    }

    #[test]
    fn try_catch_without_binding() {
        expect_output(
            "fn main() -> Int { try { throw 9; print(\"no\"); } catch { print(\"ok\"); } }",
            "ok",
        );
    }

    #[test]
    fn throw_through_function_boundary_is_caught() {
        expect_output(
            "fn a() -> Int { throw 5; }\nfn b() -> Int { return a() + 1; }\nfn main() -> Int { try { b(); } catch e { print(e); } }",
            "5",
        );
    }

    #[test]
    fn return_inside_try_leaves_handler_clean() {
        // try 본문 안의 조기 반환 후 다른 try가 정상 동작해야 한다 —
        // Return이 stale 핸들러를 남기면 이후 Throw가 잘못 붙잡힌다.
        expect_output(
            "fn f() -> Int { try { return 1; } catch e { return 2; } }\nfn main() -> Int { print(f()); try { throw 7; } catch e { print(e); } }",
            "17",
        );
    }

    #[test]
    fn break_inside_try_in_loop_closes_handler() {
        // 루프 본문 안 try에서 break — 핸들러 정리 후 두 번째 반복·이후
        // 코드의 try가 정상 동작해야 한다.
        expect_output(
            "fn main() -> Int { let i = 0; while i < 3 { i = i + 1; try { if i == 2 { break; } } catch e { print(\"bad\"); } } print(i); try { throw 3; } catch e { print(e); } }",
            "23",
        );
    }

    #[test]
    fn uncaught_throw_is_clear_error() {
        let src = "fn main() -> Int { throw \"boom\"; }";
        match run_source(src) {
            Ok(_) => panic!("expected uncaught throw error"),
            Err(msg) => assert!(msg.contains("boom"), "expected boom, got: {msg}"),
        }
    }

    #[test]
    fn async_await_chain() {
        // desugar + Task/Suspend + 스케줄러 — 인터프리터와 동일 의미론.
        expect_output(
            "async fn a() -> Int { return 20; }
async fn b() -> Int { let x = await a(); let y = await a(); return x + y; }
fn main() -> Int { print(await b()); }",
            "40",
        );
    }

    #[test]
    fn async_state_carry_and_recursion() {
        expect_output(
            "async fn g() -> Int { return 1; }
async fn f() -> Int { let base = 100; let x = await g(); let y = x + base; let z = await g(); return y + z + base; }
fn main() -> Int { print(await f()); }",
            "202",
        );
        expect_output(
            "async fn cd(n: Int) -> Int { if n == 0 { return 0; } let r = await cd(n - 1); return r + 1; }
fn main() -> Int { print(await cd(5)); }",
            "5",
        );
    }

    #[test]
    fn async_unawaited_tasks_drain() {
        // await되지 않은 태스크도 run() 종료 시 drain된다.
        expect_output(
            "async fn bg() -> Int { print(\"bg\"); return 5; }
fn main() -> Int { bg(); print(\"main\"); }",
            "mainbg",
        );
    }

    #[test]
    fn async_task_error_surfaces() {
        let src = "async fn f() -> Int { throw \"boom\"; return 0; }
fn main() -> Int { return await f(); }";
        match run_source(src) {
            Ok(_) => panic!("expected task error"),
            Err(msg) => assert!(msg.contains("boom"), "expected boom, got: {msg}"),
        }
    }
}

/// `__ko_async_<fn>_<n>` 세그먼트명을 원래 함수명으로 — 데드락 진단용.
fn clean_segment_name(n: &str) -> String {
    match n.strip_prefix("__ko_async_") {
        Some(rest) => rest
            .trim_end_matches(|c: char| c.is_ascii_digit() || c == '_')
            .to_string(),
        None => n.to_string(),
    }
}
