//! Runtime values for the Co lang interpreter.

use co_ast::Expr;
use co_symbol::SymbolId;
use indexmap::IndexMap;
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Debug)]
pub enum Value {
    Unit,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    Char(char),
    List(Vec<Value>),
    Tuple(Vec<Value>),
    // IndexMap — 삽입 순서 보존. VM( Vec<(k,v)> )과 LLVM(%co.map
    // entries)도 삽입 순회라 4백엔드 순회 순서가 일치한다.
    Map(IndexMap<String, Value>),
    Struct {
        name: SymbolId,
        fields: HashMap<String, Value>,
    },
    Function {
        name: Option<SymbolId>,
        params: Vec<SymbolId>,
        body: Box<Expr>,
        captured_env: Option<crate::env::SharedEnv>,
        /// `async fn` — 호출 시 본문을 즉시 실행하지 않고 Task를 반환한다.
        is_async: bool,
    },
    Closure {
        params: Vec<SymbolId>,
        body: Box<Expr>,
        captured_env: crate::env::SharedEnv,
    },
    BuiltinFunction {
        name: &'static str,
        arity: u8,
        func: fn(Vec<Value>) -> Result<Value, crate::error::RuntimeError>,
    },
    Range {
        current: i64,
        end: i64,
        inclusive: bool,
        exhausted: bool,
    },
    /// enum 변형 값 — `Color::Green` 또는 `Color::Rgb(1, 2, 3)`.
    EnumVariant {
        type_name: SymbolId,
        variant_name: SymbolId,
        fields: Vec<Value>,
    },
    /// enum 변형 생성자 — 환경에 등록되어 `Color::Green` 호출을 처리한다.
    EnumConstructor {
        type_name: SymbolId,
        variant_name: SymbolId,
        arity: usize,
    },
    /// Option 값: Some(T) 또는 None.
    Option(Option<Box<Value>>),
    /// Result 값: Ok(T) 또는 Err(E).
    Result(Result<Box<Value>, Box<Value>>),
    /// `async fn` 호출이 반환하는 태스크 핸들. `await`가 이를 평가하면
    /// 스케줄러가 완료까지 구동한다.
    Task(TaskHandle),
    /// 태스크가 await 지점에서 suspend할 때 세그먼트 함수가 반환하는
    /// 마커 — `on` 태스크 완료 시 `args` 마지막 슬롯을 결과로 치환해
    /// `cont`를 재호출한다.
    Suspend {
        on: TaskHandle,
        cont: Box<Value>,
        args: Vec<Value>,
    },
    /// 채널 핸들 — `channel()` 생성값. `send`/`recv`/`try_recv`/
    /// `close`/`is_closed`의 대상.
    Channel(ChannelHandle),
    /// `recv`가 빈 채널에서 반환하는 awaitable 마커 — `await`나
    /// 태스크 suspend 프로토콜이 채널이 준비될 때까지 기다리게 한다.
    /// 채널이 준비되면 깨어난 지점에서 `recv` 의미론(큐 선두 pop,
    /// 닫힘+빈 큐면 None)을 적용한다.
    ChanWait(ChannelHandle),
    /// 채널 대기 suspend 마커 — `Suspend`의 채널 판. 채널 큐가
    /// 비어있지 않거나 닫히면 깨어나 `args` 마지막 슬롯에 수신값
    /// (또는 None)을 넣고 `cont`를 재호출한다.
    SuspendChan {
        ch: ChannelHandle,
        cont: Box<Value>,
        args: Vec<Value>,
    },
    /// 전역 태스크 레지스트리 — env 루트의 예약 이름 아래 보관된다.
    TaskRegistry(std::rc::Rc<std::cell::RefCell<TaskRegistry>>),
}

/// 채널 내부 상태 — unbounded MPMC 큐 + 닫힘 플래그.
/// `send`는 절대 블록하지 않고 `recv`만 블록한다(설계 §7.1).
#[derive(Debug)]
pub struct ChannelInner {
    pub queue: VecDeque<Value>,
    pub closed: bool,
    /// 데드락 진단 표시용 식별자.
    pub id: u64,
}

pub type ChannelHandle = std::rc::Rc<std::cell::RefCell<ChannelInner>>;

/// 태스크의 대기 대상 — 자식 태스크 완료 또는 채널 준비.
#[derive(Debug, Clone)]
pub enum WaitTarget {
    Task(TaskHandle),
    Chan(ChannelHandle),
}

/// 실행 중인 비동기 태스크 한 개.
#[derive(Debug, Default)]
pub struct TaskInner {
    /// 다음에 호출할 세그먼트 함수 값.
    pub cont: Option<Value>,
    /// `cont`에 전달할 인자 — 마지막 슬롯은 await 결과 자리다.
    pub args: Vec<Value>,
    /// 현재 대기 대상 — 자식 태스크 또는 채널(상호 배타).
    pub waiting_on: Option<WaitTarget>,
    /// 완료 결과 — Err는 메시지 + throw로 표면화된 원본 값(가능 시).
    pub result: Option<TaskResult>,
    /// poll 진행 중 플래그 — 중첩 await의 재진입 방지.
    pub in_poll: bool,
    /// 레지스트리 등록 순번 — 데드락 진단의 태스크 식별자.
    pub id: u64,
    /// cancel() 요청 — 다음 poll 경계에서 태스크를 에러로 종료한다.
    pub cancelled: bool,
}

/// 태스크 완료 결과 — throw된 값은 catch가 받을 수 있도록 보존한다.
#[derive(Debug, Clone)]
pub enum TaskResult {
    Ok(Value),
    Err {
        message: String,
        thrown: Option<Value>,
    },
}

impl TaskResult {
    pub fn is_ok(&self) -> bool {
        matches!(self, TaskResult::Ok(_))
    }
}

pub type TaskHandle = std::rc::Rc<std::cell::RefCell<TaskInner>>;

#[derive(Debug, Default)]
pub struct TaskRegistry {
    pub tasks: Vec<TaskHandle>,
}

/// 채널 id 발급기 — 데드락 진단 표시용(태스크 id와 별도 계수).
static NEXT_CHAN_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl ChannelInner {
    pub fn new() -> Self {
        Self {
            queue: VecDeque::new(),
            closed: false,
            id: NEXT_CHAN_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        }
    }
}

impl Default for ChannelInner {
    fn default() -> Self {
        Self::new()
    }
}

impl Value {
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Unit => "unit",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::String(_) => "string",
            Value::Char(_) => "char",
            Value::List(_) => "list",
            Value::Tuple(_) => "tuple",
            Value::Map(_) => "map",
            Value::Struct { .. } => "struct",
            Value::Function { .. } => "function",
            Value::Closure { .. } => "closure",
            Value::BuiltinFunction { .. } => "builtin",
            Value::Range { .. } => "range",
            Value::EnumVariant { type_name, .. } => {
                static FALLBACK: &str = "enum";
                let _ = type_name;
                FALLBACK
            }
            Value::EnumConstructor { .. } => "enum_constructor",
            Value::Option(_) => "option",
            Value::Result(_) => "result",
            Value::Task(_) => "task",
            Value::Suspend { .. } => "suspend",
            Value::Channel(_) => "channel",
            Value::ChanWait(_) => "chan_wait",
            Value::SuspendChan { .. } => "suspend_chan",
            Value::TaskRegistry(_) => "task_registry",
        }
    }

    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Unit => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::String(s) => !s.is_empty(),
            Value::Char(_) => true,
            Value::List(l) => !l.is_empty(),
            Value::Tuple(t) => !t.is_empty(),
            Value::Map(m) => !m.is_empty(),
            Value::Struct { fields, .. } => !fields.is_empty(),
            Value::Function { .. } | Value::Closure { .. } | Value::BuiltinFunction { .. } => true,
            Value::Range { exhausted, .. } => !exhausted,
            Value::EnumVariant { .. } => true,
            Value::EnumConstructor { .. } => true,
            Value::Option(o) => match o {
                Some(v) => v.is_truthy(),
                None => false,
            },
            Value::Result(r) => match r {
                Ok(v) => v.is_truthy(),
                Err(_) => true, // Err is truthy (treated as exception)
            },
            Value::Task(_)
            | Value::Suspend { .. }
            | Value::Channel(_)
            | Value::ChanWait(_)
            | Value::SuspendChan { .. }
            | Value::TaskRegistry(_) => true,
        }
    }

    pub fn to_int(&self) -> Result<i64, crate::error::RuntimeError> {
        match self {
            Value::Int(i) => Ok(*i),
            Value::Float(f) => Ok(*f as i64),
            Value::Char(c) => Ok(*c as i64),
            Value::Bool(b) => Ok(if *b { 1 } else { 0 }),
            _ => Err(crate::error::RuntimeError::TypeMismatch {
                expected: "numeric".to_string(),
                found: self.type_name().to_string(),
            }),
        }
    }

    pub fn to_float(&self) -> Result<f64, crate::error::RuntimeError> {
        match self {
            Value::Float(f) => Ok(*f),
            Value::Int(i) => Ok(*i as f64),
            _ => Err(crate::error::RuntimeError::TypeMismatch {
                expected: "numeric".to_string(),
                found: self.type_name().to_string(),
            }),
        }
    }

    pub fn display(&self) -> String {
        self.display_inner(None)
    }

    /// 심볼 테이블을 아는 표시 — enum/struct/function 이름을 해석해
    /// `Color::Rgb(1, 2)` 형태로 출력한다(display()는 id 숫자 fallback).
    pub fn display_in(&self, symbols: &co_symbol::SymbolTable) -> String {
        self.display_inner(Some(symbols))
    }

    fn sym_name(&self, id: SymbolId, symbols: Option<&co_symbol::SymbolTable>) -> String {
        match symbols {
            Some(s) => s.resolve(id).to_string(),
            None => id.0.to_string(),
        }
    }

    fn display_inner(&self, symbols: Option<&co_symbol::SymbolTable>) -> String {
        match self {
            Value::Unit => "()".to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => f.to_string(),
            Value::String(s) => s.clone(),
            Value::Char(c) => c.to_string(),
            Value::List(items) => {
                let mut s = String::from("[");
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        s.push_str(", ");
                    }
                    s.push_str(&item.display_inner(symbols));
                }
                s.push(']');
                s
            }
            Value::Tuple(items) => {
                let mut s = String::from("(");
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        s.push_str(", ");
                    }
                    s.push_str(&item.display_inner(symbols));
                }
                if items.len() == 1 {
                    s.push(',');
                }
                s.push(')');
                s
            }
            Value::Map(m) => {
                let mut s = String::from("{");
                let mut first = true;
                for (k, v) in m {
                    if !first {
                        s.push_str(", ");
                    }
                    first = false;
                    s.push_str(k);
                    s.push_str(": ");
                    s.push_str(&v.display_inner(symbols));
                }
                s.push('}');
                s
            }
            Value::EnumVariant {
                type_name,
                variant_name,
                fields,
            } => {
                let tn = self.sym_name(*type_name, symbols);
                let vn = self.sym_name(*variant_name, symbols);
                if fields.is_empty() {
                    format!("{}::{}", tn, vn)
                } else {
                    let fs: Vec<String> = fields.iter().map(|f| f.display_inner(symbols)).collect();
                    format!("{}::{}({})", tn, vn, fs.join(", "))
                }
            }
            Value::EnumConstructor {
                type_name,
                variant_name,
                ..
            } => {
                format!(
                    "{}::{}",
                    self.sym_name(*type_name, symbols),
                    self.sym_name(*variant_name, symbols)
                )
            }
            Value::Struct { name, fields } => {
                // `struct(Point) { x: 10, y: 20 }` 형식 — 필드 정렬은
                // HashMap 순서라 비결정적이므로 이름 순으로 정렬해 안정 출력.
                let mut keys: Vec<&String> = fields.keys().collect();
                keys.sort();
                let fs: Vec<String> = keys
                    .iter()
                    .map(|k| format!("{}: {}", k, fields[*k].display_inner(symbols)))
                    .collect();
                format!("{} {{ {} }}", self.sym_name(*name, symbols), fs.join(", "))
            }
            Value::Function { name, .. } => {
                if let Some(n) = name {
                    format!("fn({})", self.sym_name(*n, symbols))
                } else {
                    "fn(<anonymous>)".to_string()
                }
            }
            Value::Closure { .. } => "closure".to_string(),
            Value::BuiltinFunction { name, .. } => format!("builtin({})", name),
            Value::Range {
                current,
                end,
                inclusive,
                ..
            } => {
                if *inclusive {
                    format!("{}..={}", current, end)
                } else {
                    format!("{}..{}", current, end)
                }
            }
            Value::Option(Some(v)) => format!("Some({})", v.display_inner(symbols)),
            Value::Option(None) => "None".to_string(),
            Value::Result(Ok(v)) => format!("Ok({})", v.display_inner(symbols)),
            Value::Result(Err(e)) => format!("Err({})", e.display_inner(symbols)),
            Value::Task(_) => "task".to_string(),
            Value::Suspend { .. } => "suspend".to_string(),
            Value::Channel(c) => format!("channel#{}", c.borrow().id),
            Value::ChanWait(_) => "chan_wait".to_string(),
            Value::SuspendChan { .. } => "suspend_chan".to_string(),
            Value::TaskRegistry(_) => "task_registry".to_string(),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Unit, Value::Unit) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a == b,
            (Value::Int(a), Value::Float(b)) => (*a as f64) == *b,
            (Value::Float(a), Value::Int(b)) => *a == (*b as f64),
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Char(a), Value::Char(b)) => a == b,
            (Value::List(a), Value::List(b)) => a == b,
            (Value::Tuple(a), Value::Tuple(b)) => a == b,
            (Value::Map(a), Value::Map(b)) => a == b,
            (
                Value::Struct {
                    name: n1,
                    fields: f1,
                },
                Value::Struct {
                    name: n2,
                    fields: f2,
                },
            ) => {
                // VM values_equal과 동일: 타입명 + 필드 집합(순서 무관) 재귀 동등.
                n1 == n2 && f1 == f2
            }
            (
                Value::EnumVariant {
                    type_name: t1,
                    variant_name: v1,
                    fields: f1,
                },
                Value::EnumVariant {
                    type_name: t2,
                    variant_name: v2,
                    fields: f2,
                },
            ) => t1 == t2 && v1 == v2 && f1 == f2,
            (Value::Option(a), Value::Option(b)) => a == b,
            (Value::Result(Ok(a)), Value::Result(Ok(b))) => a == b,
            (Value::Result(Err(a)), Value::Result(Err(b))) => a == b,
            // 채널은 참조 동일성 — 같은 Rc면 같은 채널.
            (Value::Channel(a), Value::Channel(b)) => std::rc::Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}
