//! Expression / statement evaluator.

use co_ast::{BinOp, Block, Expr, Lit, LitKind, Pat, Path, Stmt, StmtOrBlock, UnOp};
use co_symbol::SymbolTable;

use crate::control::ControlFlow;
use crate::env::Environment;
use crate::error::RuntimeError;
use crate::value::Value;
use crate::Interpreter;

/// 인터프리터 호출 깊이 상한 — 네이티브 스택 고갈(프로세스 크래시) 전에
/// `RuntimeError::StackOverflow`로 graceful 실패시키기 위한 안전 한도.
/// VM의 프레임 한도(100000)보다 훨씬 낮다 — Rust 재귀 평가기의 스택
/// 소비량 때문. `co-runtime` 스레드의 2GiB 스택 기준 ~4096이 안전 여유.
const MAX_CALL_DEPTH: u32 = 8192;

/// `for x in it`의 이터레이터 — 컬렉션은 iter_to_vec 스냅샷,
/// 채널은 블로킹 수신 순회. Expr::For/Stmt::For가 공유한다.
enum ForIter {
    Vec(std::vec::IntoIter<Value>),
    Chan(crate::value::ChannelHandle),
}

pub struct Evaluator<'a> {
    pub symbols: &'a SymbolTable,
    /// Bare assignment (`x = v`) declares undeclared names (Python-style).
    pub auto_declare: bool,
}

impl<'a> Evaluator<'a> {
    pub fn new(symbols: &'a SymbolTable) -> Self {
        Self {
            symbols,
            auto_declare: false,
        }
    }

    pub fn with_auto_declare(symbols: &'a SymbolTable, auto_declare: bool) -> Self {
        Self {
            symbols,
            auto_declare,
        }
    }

    pub fn eval_expr(&self, expr: &Expr, env: &mut Environment) -> Result<Value, RuntimeError> {
        match expr {
            Expr::Literal(lit) => self.eval_lit(lit),
            Expr::Path(p) => self.eval_path(p, env),
            Expr::Binary { left, op, right } => {
                if matches!(op, BinOp::And) {
                    let l = self.eval_expr(left, env)?;
                    if !l.is_truthy() {
                        return Ok(Value::Bool(false));
                    }
                    let r = self.eval_expr(right, env)?;
                    return Ok(Value::Bool(r.is_truthy()));
                }
                if matches!(op, BinOp::Or) {
                    let l = self.eval_expr(left, env)?;
                    if l.is_truthy() {
                        return Ok(Value::Bool(true));
                    }
                    let r = self.eval_expr(right, env)?;
                    return Ok(Value::Bool(r.is_truthy()));
                }
                let l = self.eval_expr(left, env)?;
                let r = self.eval_expr(right, env)?;
                self.eval_binop(*op, l, r)
            }
            Expr::Unary { op, operand } => {
                let v = self.eval_expr(operand, env)?;
                self.eval_unop(*op, v)
            }
            Expr::Call { func, args } => {
                // 메서드 호출 형태(`xs.push(3)`)는 Call{func: Field}로
                // 내려온다(파서 parse_postfix) — 수신자 식을 먼저 평가해
                // 내장 메서드 디스패치로 라우팅한다. 실패 시 기존 경로
                // (맵 핸들러·함수 호출)로 폴백한다(C6).
                if let Expr::Field { object, field } = &**func {
                    let method = self.symbols.resolve(*field).to_string();
                    // Path 수신자의 변형 메서드(push/pop/insert/remove)는
                    // 원본 갱신이 우선 — 값 클론 디스패치보다 먼저 가로챈다
                    // (인덱스 대입과 동일한 변형 규칙).
                    if let Expr::Path(p) = &**object {
                        if p.segments.len() == 1 {
                            if let Some(v) =
                                self.try_mutating_method(p.segments[0].name, &method, args, env)?
                            {
                                return Ok(v);
                            }
                        }
                    }
                    let obj = self.eval_expr(object, env)?;
                    let method = self.symbols.resolve(*field).to_string();
                    let mut evaluated = Vec::with_capacity(args.len());
                    for a in args {
                        evaluated.push(self.eval_expr(a, env)?);
                    }
                    match self.lookup_method(obj.type_name(), &method, &obj, evaluated.clone(), env)
                    {
                        Ok(v) => return Ok(v),
                        Err(RuntimeError::UnknownMethod { .. }) => {
                            // 수신자가 콜러블(함수 참조를 담는 맵 등)일 수
                            // 있으므로 기존 의미론으로 폴백 — obj를 다시
                            // 함수 값으로 평가한다.
                            let f = self.eval_expr(func, env)?;
                            // 가변 빌트인(push/pop) 특별 경로 — 이 값 모델은
                            // 인자를 클론으로 전달하므로 일반 함수 호출로는
                            // 원본 리스트를 바꿀 수 없다(C1). 첫 인자가 단순
                            // 변수면 사본을 갱신해 원래 변수에 재기록한다.
                            if let Value::BuiltinFunction { name, .. } = &f {
                                if (*name == "push" || *name == "pop")
                                    && !args.is_empty()
                                    && Self::is_direct_builtin_callee(func, env)
                                {
                                    if let Some(v) = self.try_mutating_builtin(name, args, env)? {
                                        return Ok(v);
                                    }
                                }
                            }
                            return self.call_value(f, evaluated, env);
                        }
                        Err(e) => return Err(e),
                    }
                }
                let f = self.eval_expr(func, env)?;
                // 가변 빌트인(push/pop) 특별 경로 — 이 값 모델은 인자를
                // 클론으로 전달하므로 일반 함수 호출로는 원본 리스트를 바꿀
                // 수 없다(과거 push/pop이 no-op이던 C1 버그). 첫 인자가
                // 단순 변수면 사본을 갱신해 원래 변수에 재기록한다 —
                // 인덱스 대입(`xs[i] = v`)과 동일한 변형 규칙.
                if let Value::BuiltinFunction { name, .. } = &f {
                    if (*name == "push" || *name == "pop")
                        && !args.is_empty()
                        && Self::is_direct_builtin_callee(func, env)
                    {
                        if let Some(v) = self.try_mutating_builtin(name, args, env)? {
                            return Ok(v);
                        }
                    }
                }
                let mut evaluated = Vec::new();
                for a in args {
                    evaluated.push(self.eval_expr(a, env)?);
                }
                // 상위함수 빌트인(map/filter/reduce) — 콜러블 인자를
                // 호출하려면 env가 필요해 일반 빌트인 서명으로는 불가능.
                // Call 경로에서 가로채 처리한다(P2 stdlib).
                if let Value::BuiltinFunction { name, .. } = &f {
                    if matches!(
                        *name,
                        "map"
                            | "filter"
                            | "reduce"
                            | "sum"
                            | "product"
                            | "flatten"
                            | "enumerate"
                            | "unique"
                            | "any"
                            | "all"
                            | "zip"
                            | "take"
                            | "drop"
                            | "chunk"
                            | "flat_map"
                            | "take_while"
                            | "drop_while"
                            | "intersect"
                            | "union"
                            | "difference"
                            | "intersperse"
                            | "find_index"
                            | "count_if"
                            | "min_by"
                            | "max_by"
                            | "sort"
                            | "sort_by"
                            | "scan"
                            | "detect"
                            | "windows"
                            | "rotate"
                            | "minimum"
                            | "maximum"
                            | "group_by"
                            | "partition_if"
                            | "chunks_exact"
                            | "spawn"
                            | "cancel"
                            | "is_done"
                            | "select"
                            | "stream"
                    ) {
                        return self.try_higher_order_builtin(name, &mut evaluated, env);
                    }
                }
                self.call_value(f, evaluated, env)
            }
            Expr::MethodCall {
                object,
                method,
                args,
            } => {
                let obj = self.eval_expr(object, env)?;
                let mut evaluated = Vec::with_capacity(args.len());
                for a in args {
                    evaluated.push(self.eval_expr(a, env)?);
                }
                let name = self.symbols.resolve(*method).to_string();
                self.lookup_method(obj.type_name(), &name, &obj, evaluated, env)
            }
            Expr::Index { object, index } => {
                let obj = self.eval_expr(object, env)?;
                let idx = self.eval_expr(index, env)?;
                self.eval_index(obj, idx)
            }
            Expr::Field { object, field } => {
                let obj = self.eval_expr(object, env)?;
                let field_name = self.symbols.resolve(*field);

                self.eval_field(obj, field_name)
            }
            Expr::Range {
                start,
                end,
                inclusive,
            } => {
                let s_val = if let Some(e) = start {
                    self.eval_expr(e, env)?
                } else {
                    Value::Int(0)
                };
                let e_val = if let Some(e) = end {
                    self.eval_expr(e, env)?
                } else {
                    Value::Int(0)
                };
                let start_i = s_val.to_int()?;
                let end_i = e_val.to_int()?;
                // exhausted = 원소 0개 — VM truthy(lo<hi / lo<=hi)와 동일 규칙.
                // 이전엔 s==e 배타만 소진 처리해 5..1 같은 역방향이 truthy였다.
                Ok(Value::Range {
                    current: start_i,
                    end: end_i,
                    inclusive: *inclusive,
                    exhausted: if *inclusive {
                        start_i > end_i
                    } else {
                        start_i >= end_i
                    },
                })
            }
            Expr::Assign { target, value } => {
                let val = self.eval_expr(value, env)?;
                self.assign_to(target, val.clone(), env)?;
                Ok(val)
            }
            Expr::AssignOp { op, target, value } => {
                let current = self.eval_expr(target, env)?;
                let rhs = self.eval_expr(value, env)?;
                let new_val = self.eval_binop(*op, current, rhs)?;
                self.assign_to(target, new_val, env)?;
                Ok(Value::Unit)
            }
            Expr::Block(b) => {
                let (v, cf) = self.eval_block(b, env)?;
                self.value_or_control(cf, v)
            }
            Expr::If(ie) => {
                let cond = self.eval_expr(&ie.condition, env)?;
                if cond.is_truthy() {
                    let (v, cf) = self.eval_block(&ie.then_branch, env)?;
                    self.value_or_control(cf, v)
                } else if let Some(else_e) = &ie.else_branch {
                    self.eval_expr(else_e, env)
                } else {
                    Ok(Value::Unit)
                }
            }
            Expr::Match(me) => {
                let val = self.eval_expr(&me.expr, env)?;
                self.eval_match(&me.arms, val, env)
            }
            Expr::Loop(le) => {
                // break 값이 있으면 그 값, 없으면 현재 본문 값이 결과다.
                loop {
                    let (v, cf) = self.normalize_body(self.eval_block(&le.body, env))?;
                    match cf {
                        ControlFlow::None => {}
                        ControlFlow::Break(bv) => return Ok(bv.unwrap_or(v)),
                        ControlFlow::Return(_) => return Err(RuntimeError::Control(cf)),
                        ControlFlow::Throw(_) => return Err(RuntimeError::Control(cf)),
                        ControlFlow::Continue => continue,
                    }
                }
            }
            Expr::While(we) => {
                let mut result = Value::Unit;
                loop {
                    let cond = self.eval_expr(&we.condition, env)?;
                    if !cond.is_truthy() {
                        break;
                    }
                    let (v, cf) = self.normalize_body(self.eval_block(&we.body, env))?;
                    match cf {
                        ControlFlow::None => {}
                        ControlFlow::Break(bv) => {
                            result = bv.unwrap_or(v);
                            break;
                        }
                        ControlFlow::Return(_) => return Err(RuntimeError::Control(cf)),
                        ControlFlow::Throw(_) => return Err(RuntimeError::Control(cf)),
                        ControlFlow::Continue => continue,
                    }
                }
                Ok(result)
            }
            Expr::For(fe) => {
                let iterable = self.eval_expr(&fe.iterable, env)?;
                let mut iter = self.make_for_iter(iterable)?;
                let mut result = Value::Unit;
                'outer: loop {
                    let Some(item) = self.for_iter_next(&mut iter, env)? else {
                        break 'outer;
                    };
                    env.push_scope();
                    env.insert(fe.variable, item);
                    let outcome = self.normalize_body(self.eval_block(&fe.body, env));
                    env.pop_scope();
                    let (v, cf) = outcome?;
                    match cf {
                        ControlFlow::None => {
                            result = v;
                        }
                        ControlFlow::Break(bv) => {
                            result = bv.unwrap_or(v);
                            break 'outer;
                        }
                        ControlFlow::Return(_) => return Err(RuntimeError::Control(cf)),
                        ControlFlow::Throw(_) => return Err(RuntimeError::Control(cf)),
                        ControlFlow::Continue => continue 'outer,
                    }
                }
                Ok(result)
            }
            Expr::Break(v) => {
                let val = if let Some(e) = v {
                    Some(self.eval_expr(e, env)?)
                } else {
                    None
                };
                // 식 위치 제어 흐름은 전용 채널로 전파한다 — 루프 본문과
                // 함수 경계에서 회수된다. 이전 `__break:` 문자열은 회수처가
                // 없어 그대로 런타임 크래시로 노출됐다(C2).
                Err(RuntimeError::Control(ControlFlow::Break(val)))
            }
            Expr::Continue => Err(RuntimeError::Control(ControlFlow::Continue)),
            Expr::Return(v) => {
                let val = if let Some(e) = v {
                    Some(self.eval_expr(e, env)?)
                } else {
                    None
                };
                Err(RuntimeError::Control(ControlFlow::Return(val)))
            }
            Expr::CallBlock { call, body } => {
                let _ = self.eval_expr(call, env)?;
                let (v, cf) = self.eval_block(body, env)?;
                self.value_or_control(cf, v)
            }
            Expr::Pipe { left, right } => {
                let l = self.eval_expr(left, env)?;
                if let Expr::Call { func, args } = &**right {
                    let mut new_args = Vec::with_capacity(args.len() + 1);
                    new_args.push(l);
                    for a in args {
                        new_args.push(self.eval_expr(a, env)?);
                    }
                    let f = self.eval_expr(func, env)?;
                    self.call_value(f, new_args, env)
                } else {
                    // 우변이 호출이 아니면(`x |> f`) 단일 인자 호출로 접는다 —
                    // 바이트코드 백엔드(compile.rs Expr::Pipe other 갈래)와
                    // 동일한 규칙.
                    let f = self.eval_expr(right, env)?;
                    self.call_value(f, vec![l], env)
                }
            }
            Expr::Array(items) => {
                let mut v = Vec::with_capacity(items.len());
                for it in items {
                    v.push(self.eval_expr(it, env)?);
                }
                Ok(Value::List(v))
            }
            Expr::Tuple(items) => {
                let mut v = Vec::with_capacity(items.len());
                for it in items {
                    v.push(self.eval_expr(it, env)?);
                }
                Ok(Value::Tuple(v))
            }
            Expr::Map(entries) => {
                let mut map = indexmap::IndexMap::new();
                for (k, v) in entries {
                    let key = self.eval_expr(k, env)?;
                    let val = self.eval_expr(v, env)?;
                    let key_str = match key {
                        Value::String(s) => s,
                        Value::Int(i) => i.to_string(),
                        Value::Float(f) => f.to_string(),
                        Value::Bool(b) => b.to_string(),
                        Value::Char(c) => c.to_string(),
                        other => other.display_in(self.symbols),
                    };
                    map.insert(key_str, val);
                }
                Ok(Value::Map(map))
            }
            Expr::Lambda(lam) => {
                let params: Vec<co_symbol::SymbolId> = lam.params.iter().map(|(s, _)| *s).collect();
                let captured = env.snapshot();
                let body_expr = Expr::Block(lam.body.clone());
                Ok(Value::Closure {
                    params,
                    body: Box::new(body_expr),
                    captured_env: captured,
                })
            }
            Expr::StructLiteral { name, fields, .. } => {
                // 구조체 리터럴 — 필드값을 평가해 이름 기반 필드 맵으로 만든다.
                // 선언된 필드 집합 검사는 typecheck 몫(런타임은 동작 우선).
                let mut map = std::collections::HashMap::new();
                for (k, v) in fields {
                    let key = self.symbols.resolve(*k).to_string();
                    let val = self.eval_expr(v, env)?;
                    map.insert(key, val);
                }
                Ok(Value::Struct {
                    name: *name,
                    fields: map,
                })
            }
            Expr::Await { expr, .. } => {
                let v = self.eval_expr(expr, env)?;
                self.await_value(v, env)
            }
            Expr::Paren(p) => self.eval_expr(p, env),
            // try/catch/finally: 본문 실행 중 Control::Throw가 나면 패턴으로
            // 잡아 핸들러를 실행하고, 아니면 그대로 전파한다(P2 예외 시스템).
            // finally는 정상·catch·예외 전파·Break/Continue/Return 모든
            // 경로에서 실행되며, finally 자체의 급격한 종료(throw/return/
            // break/오류)가 대기 중인 결과를 대체한다.
            Expr::Try {
                body,
                catch_pat,
                handler,
                finally,
                ..
            } => {
                // 1) 본문+catch → outcome (Value, ControlFlow) 또는 Err.
                let outcome: Result<(Value, ControlFlow), RuntimeError> =
                    match self.eval_block(body, env) {
                        Ok((v, ControlFlow::None)) => Ok((v, ControlFlow::None)),
                        Ok((
                            _,
                            cf @ (ControlFlow::Break(_)
                            | ControlFlow::Continue
                            | ControlFlow::Return(_)),
                        )) => {
                            // Break/Continue/Return은 catch가 가로채지 않는다.
                            Ok((Value::Unit, cf))
                        }
                        Ok((_, ControlFlow::Throw(tv))) => match handler {
                            Some(h) => self.try_catch(tv, catch_pat.as_ref(), h, env),
                            None => Ok((Value::Unit, ControlFlow::Throw(tv))),
                        },
                        // 런타임 오류도 잡을 수 있게 한다 — 오류 메시지를 문자열
                        // 값으로 변환해 핸들러에 전달(일반적인 언어 의미론).
                        // Control(Throw)은 값이 유실되지 않도록 특별 처리.
                        Err(RuntimeError::Control(ControlFlow::Throw(tv))) => match handler {
                            Some(h) => self.try_catch(tv, catch_pat.as_ref(), h, env),
                            None => Err(RuntimeError::Control(ControlFlow::Throw(tv))),
                        },
                        Err(RuntimeError::Control(cf)) => Err(RuntimeError::Control(cf)),
                        // DebugBreak는 디버거 정지 신호 — 프로그램 예외가
                        // 아니므로 catch가 문자열로 삼키면 안 된다(try 안
                        // 중단점/예외 중단점이 catch에 먹히는 버그 방지).
                        Err(e @ RuntimeError::DebugBreak(_)) => Err(e),
                        Err(e) => match handler {
                            Some(h) => {
                                let tv = Value::String(e.to_string());
                                self.try_catch(tv, catch_pat.as_ref(), h, env)
                            }
                            None => Err(e),
                        },
                    };
                // 2) finally — 모든 경로에서 실행. 자체가 급격히 끝나면
                //    그 결과가 outcome을 대체한다(파이썬/JVM 의미론).
                if let Some(fb) = finally {
                    match self.eval_block(fb, env) {
                        Ok((_, ControlFlow::None)) => {}
                        Ok((_, cf)) => return self.value_or_control(cf, Value::Unit),
                        Err(e) => return Err(e),
                    }
                }
                // 3) 원래 결과를 값으로 접는다.
                match outcome {
                    Ok((v, cf)) => self.value_or_control(cf, v),
                    Err(e) => Err(e),
                }
            }
            Expr::Throw { value, span } => {
                let tv = self.eval_expr(value, env)?;
                // 예외 중단점(DAP setExceptionBreakpoints) — throw 전파
                // 전에 라이브 env로 훅을 발화시킨다. catch될 throw도
                // 정지한다("raised" 의미론의 근사).
                if let Some(hook) = env.throw_hook.clone() {
                    let off = span.start;
                    let depth = env.call_depth.get();
                    // debug_hook과 동일하게 try_borrow — 조건 평가 등으로
                    // 훅이 이미 borrow 중이면 이번 발화는 건너뛴다.
                    if let Ok(mut f) = hook.0.try_borrow_mut() {
                        if off != 0 && (*f)(off, depth, env) {
                            return Err(RuntimeError::DebugBreak(off));
                        }
                    }
                }
                Err(RuntimeError::Control(ControlFlow::Throw(tv)))
            }
            Expr::Error => Err(RuntimeError::Other(
                "encountered parse error expression".to_string(),
            )),
        }
    }

    /// 디버거 중단점 훅 — 설정돼 있으면 문장 시작 오프셋을 넘겨
    /// 발화 시 `DebugBreak`로 unwind한다.
    fn check_breakpoint(&self, stmt: &Stmt, env: &mut Environment) -> Result<(), RuntimeError> {
        // 훅은 env 내부에 살지만 호출 시 &mut env가 필요하다(조건 평가) —
        // Rc를 먼저 복제해 필드 차용을 끝낸 뒤 넘긴다.
        if let Some(hook) = env.debug_hook.clone() {
            let off = stmt.span().start;
            let depth = env.call_depth.get();
            // 조건부 중단점의 조건 평가가 함수를 호출하면 그 내부 문장에서도
            // 이 훅이 재진입한다 — 이미 borrow 중이면 발화하지 않는다
            // (in_condition 가드와 함께 이중 차용 패닉을 막는다).
            if let Ok(mut f) = hook.0.try_borrow_mut() {
                if off != 0 && (*f)(off, depth, env) {
                    return Err(RuntimeError::DebugBreak(off));
                }
            }
        }
        Ok(())
    }

    pub fn eval_stmt(
        &self,
        stmt: &Stmt,
        env: &mut Environment,
    ) -> Result<ControlFlow, RuntimeError> {
        self.check_breakpoint(stmt, env)?;
        match stmt {
            Stmt::Let(ls) => {
                let v = self.eval_expr(&ls.value, env)?;
                env.insert(ls.name, v);
                Ok(ControlFlow::None)
            }
            Stmt::Expr(e) => {
                self.eval_expr(e, env)?;
                Ok(ControlFlow::None)
            }
            Stmt::Return(ret) => {
                let v = if let Some(expr) = ret {
                    Some(self.eval_expr(expr, env)?)
                } else {
                    None
                };
                Ok(ControlFlow::Return(v))
            }
            Stmt::Break => Ok(ControlFlow::Break(None)),
            Stmt::Continue => Ok(ControlFlow::Continue),
            Stmt::While(w) => {
                loop {
                    let cond = self.eval_expr(&w.condition, env)?;
                    if !cond.is_truthy() {
                        break;
                    }
                    let (_, cf) = self.normalize_body(self.eval_block(&w.body, env))?;
                    match cf {
                        ControlFlow::None => {}
                        ControlFlow::Break(_) => break,
                        ControlFlow::Return(_) => return Ok(cf),
                        ControlFlow::Throw(_) => return Ok(cf),
                        ControlFlow::Continue => continue,
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::For(f) => {
                let iterable = self.eval_expr(&f.iterable, env)?;
                // 채널 이터러블은 블로킹 recv 순회 — 닫힘+소진 시 종료.
                // 그 외는 iter_to_vec로 구체화(기존 경로).
                let mut iter = self.make_for_iter(iterable)?;
                loop {
                    let Some(item) = self.for_iter_next(&mut iter, env)? else {
                        break;
                    };
                    env.push_scope();
                    env.insert(f.variable, item);
                    let outcome = self.normalize_body(self.eval_block(&f.body, env));
                    env.pop_scope();
                    let (_, cf) = outcome?;
                    match cf {
                        ControlFlow::None => {}
                        ControlFlow::Break(_) => break,
                        ControlFlow::Return(_) => return Ok(cf),
                        ControlFlow::Throw(_) => return Ok(cf),
                        ControlFlow::Continue => continue,
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::Loop(l) => {
                loop {
                    let (_, cf) = self.normalize_body(self.eval_block(&l.body, env))?;
                    match cf {
                        ControlFlow::None => {}
                        ControlFlow::Break(_) => break,
                        ControlFlow::Return(_) => return Ok(cf),
                        ControlFlow::Throw(_) => return Ok(cf),
                        ControlFlow::Continue => continue,
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::If(i) => {
                let cond = self.eval_expr(&i.condition, env)?;
                if cond.is_truthy() {
                    let (_, cf) = self.eval_block(&i.then_branch, env)?;
                    if !matches!(cf, ControlFlow::None) {
                        return Ok(cf);
                    }
                } else if let Some(sob) = &i.else_branch {
                    match sob {
                        StmtOrBlock::Block(b) => {
                            let (_, cf) = self.eval_block(b, env)?;
                            if !matches!(cf, ControlFlow::None) {
                                return Ok(cf);
                            }
                        }
                        StmtOrBlock::Stmt(s) => {
                            return self.eval_stmt(s, env);
                        }
                    }
                }
                Ok(ControlFlow::None)
            }
            Stmt::Match(m) => {
                let val = self.eval_expr(&m.expr, env)?;
                self.eval_match(&m.arms, val, env)?;
                Ok(ControlFlow::None)
            }
        }
    }

    pub fn eval_block(
        &self,
        block: &Block,
        env: &mut Environment,
    ) -> Result<(Value, ControlFlow), RuntimeError> {
        env.push_scope();
        // 본문 평가는 inner에 위임 — 이전 구현은 Stmt::Expr/Match 경로의
        // `?`가 오류(특히 `=> return`의 Control::Return) 전파 시
        // pop_scope를 건너뛰어 스코프가 누수됐다. 호출자가 g() 같은
        // fn을 거친 뒤 `let i`가 누수 스코프에 묶여 이후 pop에서
        // "undefined variable"가 되는 버그였다.
        // 단 DebugBreak는 예외 — co-debug의 debug_hook이 unwind 시점의
        // 라이브 환경을 그대로 조회하므로(evaluate/variables) 스코프를
        // 보존해야 한다. 실제 오류/제어 흐름만 pop한다.
        let result = self.eval_block_inner(block, env);
        if !matches!(result, Err(RuntimeError::DebugBreak(_))) {
            env.pop_scope();
        }
        result
    }

    fn eval_block_inner(
        &self,
        block: &Block,
        env: &mut Environment,
    ) -> Result<(Value, ControlFlow), RuntimeError> {
        let mut last = Value::Unit;
        for stmt in &block.stmts {
            // Evaluate expression statements here (once) so their value
            // becomes the block's last value. All other statements go
            // through `eval_stmt`.
            if let Stmt::Expr(e) = stmt {
                self.check_breakpoint(stmt, env)?;
                last = self.eval_expr(e, env)?;
                continue;
            }
            // 꼬리 위치의 match 문도 값을 생산한다 — `fn f() { match s {...} }`
            // 형태가 bytecode/VM에서는 arm 값을 반환하는 것과 동일 의미론.
            // 중간 위치에 와도 이후 Expr 문의 값이 last를 덮어쓰므로
            // 블록 결과에는 영향이 없다.
            if let Stmt::Match(m) = stmt {
                self.check_breakpoint(stmt, env)?;
                let val = self.eval_expr(&m.expr, env)?;
                last = self.eval_match(&m.arms, val, env)?;
                continue;
            }
            match self.eval_stmt(stmt, env)? {
                ControlFlow::None => {}
                cf => return Ok((last, cf)),
            }
        }
        Ok((last, ControlFlow::None))
    }

    /// catch 절 실행 — 패턴 불일치면 예외 값을 Throw로 재전파한다.
    /// `Expr::Try`의 세 throw 경로가 공유한다.
    fn try_catch(
        &self,
        tv: Value,
        catch_pat: Option<&Pat>,
        handler: &Block,
        env: &mut Environment,
    ) -> Result<(Value, ControlFlow), RuntimeError> {
        env.push_scope();
        let matched = match catch_pat {
            Some(pat) => self.match_pattern(pat, &tv, env)?,
            None => true,
        };
        if !matched {
            env.pop_scope();
            return Ok((Value::Unit, ControlFlow::Throw(tv)));
        }
        let out = self.eval_block(handler, env);
        env.pop_scope();
        out
    }

    /// 식 맥락에서는 블록의 제어 흐름을 값으로 접지 않고 전파해야 한다 —
    /// 이전 flow_to_value는 Break/Return을 무음 흡수해 `1 => { break }`
    /// 갈래가 사라지고 루프가 끝없이 도는 원인이었다(C2). 전파된 제어
    /// 흐름은 루프 본문 경계(normalize_body)와 함수 경계(call_value)가
    /// 회수한다.
    fn value_or_control(&self, cf: ControlFlow, v: Value) -> Result<Value, RuntimeError> {
        match cf {
            ControlFlow::None => Ok(v),
            ControlFlow::Throw(tv) => Err(RuntimeError::ThrownError(tv.display_in(self.symbols))),
            other => Err(RuntimeError::Control(other)),
        }
    }

    /// 루프 본문 경계 — 식 위치에서 에러 채널로 전파된 제어 흐름을
    /// ControlFlow로 정규화해 기존 cf 처리와 합친다.
    fn normalize_body(
        &self,
        r: Result<(Value, ControlFlow), RuntimeError>,
    ) -> Result<(Value, ControlFlow), RuntimeError> {
        match r {
            Ok(ok) => Ok(ok),
            Err(RuntimeError::Control(cf)) => Ok((Value::Unit, cf)),
            Err(e) => Err(e),
        }
    }

    fn eval_lit(&self, lit: &Lit) -> Result<Value, RuntimeError> {
        Ok(match &lit.value {
            LitKind::Int(i) => Value::Int(*i),
            LitKind::Float(f) => Value::Float(*f),
            LitKind::Str(s) => Value::String(s.clone()),
            LitKind::Char(c) => Value::Char(*c),
            LitKind::Bool(b) => Value::Bool(*b),
            LitKind::Unit => Value::Unit,
        })
    }

    fn eval_path(&self, path: &Path, env: &Environment) -> Result<Value, RuntimeError> {
        if path.segments.len() == 1 {
            let name = path.segments[0].name;
            let v = env.get(&name).ok_or_else(|| {
                RuntimeError::UndefinedVariable(self.symbols.resolve(name).to_string())
            })?;
            // Bare `None` should produce Option(None), not EnumConstructor.
            // `Some`/`Ok`/`Err` without parens return the constructor for
            // later call_value dispatching.
            if let Value::EnumConstructor {
                variant_name,
                arity: 0,
                ..
            } = &v
            {
                if self.symbols.resolve(*variant_name) == "None" {
                    return Ok(Value::Option(None));
                }
            }
            return Ok(v);
        }
        let name = path.segments.last().unwrap().name;
        env.get(&name)
            .ok_or_else(|| RuntimeError::UndefinedVariable(self.symbols.resolve(name).to_string()))
    }

    fn eval_unop(&self, op: UnOp, v: Value) -> Result<Value, RuntimeError> {
        match op {
            UnOp::Neg => match v {
                // i64::MIN의 부정은 오버플로 — 디버그 패닉 대신 명시 오류
                // (VM의 "integer overflow"와 동일 규약).
                Value::Int(i) => i
                    .checked_neg()
                    .map(Value::Int)
                    .ok_or_else(|| RuntimeError::Other("integer overflow".into())),
                Value::Float(f) => Ok(Value::Float(-f)),
                _ => Err(RuntimeError::TypeMismatch {
                    expected: "numeric".to_string(),
                    found: v.type_name().to_string(),
                }),
            },
            UnOp::Not => Ok(Value::Bool(!v.is_truthy())),
            UnOp::BitNot => match v {
                Value::Int(i) => Ok(Value::Int(!i)),
                _ => Err(RuntimeError::TypeMismatch {
                    expected: "int".to_string(),
                    found: v.type_name().to_string(),
                }),
            },
        }
    }

    fn eval_binop(&self, op: BinOp, l: Value, r: Value) -> Result<Value, RuntimeError> {
        match op {
            BinOp::Add => self.add(l, r),
            BinOp::Sub => self.sub(l, r),
            BinOp::Mul => self.mul(l, r),
            BinOp::Div => self.div(l, r),
            BinOp::Rem => self.rem(l, r),
            BinOp::And | BinOp::Or => unreachable!("handled in eval_expr"),
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                self.bitwise(op, l, r)
            }
            BinOp::Eq => Ok(Value::Bool(l == r)),
            BinOp::Ne => Ok(Value::Bool(l != r)),
            BinOp::Lt => self.cmp(l, r, |o| o == std::cmp::Ordering::Less),
            BinOp::Gt => self.cmp(l, r, |o| o == std::cmp::Ordering::Greater),
            BinOp::Le => self.cmp(l, r, |o| o != std::cmp::Ordering::Greater),
            BinOp::Ge => self.cmp(l, r, |o| o != std::cmp::Ordering::Less),
            BinOp::Range => {
                let s = l.to_int()?;
                let e = r.to_int()?;
                Ok(Value::Range {
                    current: s,
                    end: e,
                    inclusive: false,
                    exhausted: s >= e,
                })
            }
            BinOp::RangeInclusive => {
                let s = l.to_int()?;
                let e = r.to_int()?;
                Ok(Value::Range {
                    current: s,
                    end: e,
                    inclusive: true,
                    exhausted: s > e,
                })
            }
            BinOp::Assign
            | BinOp::AddAssign
            | BinOp::SubAssign
            | BinOp::MulAssign
            | BinOp::DivAssign
            | BinOp::RemAssign => Err(RuntimeError::InvalidOperation(
                "assignment operators must be used as statements".to_string(),
            )),
        }
    }

    fn add(&self, l: Value, r: Value) -> Result<Value, RuntimeError> {
        match (l, r) {
            // checked 연산으로 오버플로를 런타임 오류로 승격한다(C3) —
            // release에서 조용한 랩어라운드, debug에서 패닉 사망을 막는다.
            (Value::Int(a), Value::Int(b)) => a
                .checked_add(b)
                .map(Value::Int)
                .ok_or_else(|| RuntimeError::Other("integer overflow".into())),
            (Value::Float(a), Value::Float(b)) => Ok(Value::Float(a + b)),
            (Value::Int(a), Value::Float(b)) => Ok(Value::Float(a as f64 + b)),
            (Value::Float(a), Value::Int(b)) => Ok(Value::Float(a + b as f64)),
            (Value::String(a), Value::String(b)) => Ok(Value::String(a + &b)),
            (Value::String(a), other) => Ok(Value::String(a + &other.display_in(self.symbols))),
            (Value::Char(a), Value::Char(b)) => {
                let mut s = String::new();
                s.push(a);
                s.push(b);
                Ok(Value::String(s))
            }
            (Value::List(mut a), Value::List(b)) => {
                a.extend(b);
                Ok(Value::List(a))
            }
            _ => Err(RuntimeError::TypeMismatch {
                expected: "addable types".to_string(),
                found: "incompatible".to_string(),
            }),
        }
    }

    /// sum/product의 숫자 누적 — Int↔Float 혼합은 f64 승격,
    /// 비수치는 TypeMismatch("numeric"). `mul`이면 곱셈.
    /// add/mul과 달리 문자열/리스트 등 비수치 결합을 허용하지 않는다.
    fn num_fold(&self, acc: Value, item: Value, mul: bool) -> Result<Value, RuntimeError> {
        match (acc, item) {
            (Value::Int(a), Value::Int(b)) => {
                let r = if mul {
                    a.checked_mul(b)
                } else {
                    a.checked_add(b)
                };
                r.map(Value::Int)
                    .ok_or_else(|| RuntimeError::Other("integer overflow".into()))
            }
            (Value::Int(a), Value::Float(b)) => {
                Ok(Value::Float(if mul { a as f64 * b } else { a as f64 + b }))
            }
            (Value::Float(a), Value::Int(b)) => {
                Ok(Value::Float(if mul { a * b as f64 } else { a + b as f64 }))
            }
            (Value::Float(a), Value::Float(b)) => Ok(Value::Float(if mul { a * b } else { a + b })),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "numeric".to_string(),
                found: "incompatible".to_string(),
            }),
        }
    }

    fn sub(&self, l: Value, r: Value) -> Result<Value, RuntimeError> {
        match (l, r) {
            (Value::Int(a), Value::Int(b)) => a
                .checked_sub(b)
                .map(Value::Int)
                .ok_or_else(|| RuntimeError::Other("integer overflow".into())),
            (Value::Float(a), Value::Float(b)) => Ok(Value::Float(a - b)),
            (Value::Int(a), Value::Float(b)) => Ok(Value::Float(a as f64 - b)),
            (Value::Float(a), Value::Int(b)) => Ok(Value::Float(a - b as f64)),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "numeric".to_string(),
                found: "incompatible".to_string(),
            }),
        }
    }

    fn mul(&self, l: Value, r: Value) -> Result<Value, RuntimeError> {
        match (l, r) {
            (Value::Int(a), Value::Int(b)) => a
                .checked_mul(b)
                .map(Value::Int)
                .ok_or_else(|| RuntimeError::Other("integer overflow".into())),
            (Value::Float(a), Value::Float(b)) => Ok(Value::Float(a * b)),
            (Value::Int(a), Value::Float(b)) => Ok(Value::Float(a as f64 * b)),
            (Value::Float(a), Value::Int(b)) => Ok(Value::Float(a * b as f64)),
            (Value::Int(a), Value::String(b)) => {
                // 음수 횟수는 usize 캐스트 시 capacity overflow 패닉 —
                // VM/LLVM의 "repeat: negative count" 오류와 통일.
                if a < 0 {
                    return Err(RuntimeError::InvalidOperation(
                        "repeat: negative count".to_string(),
                    ));
                }
                Ok(Value::String(b.repeat(a as usize)))
            }
            (Value::String(b), Value::Int(a)) => {
                if a < 0 {
                    return Err(RuntimeError::InvalidOperation(
                        "repeat: negative count".to_string(),
                    ));
                }
                Ok(Value::String(b.repeat(a as usize)))
            }
            _ => Err(RuntimeError::TypeMismatch {
                expected: "numeric".to_string(),
                found: "incompatible".to_string(),
            }),
        }
    }

    fn div(&self, l: Value, r: Value) -> Result<Value, RuntimeError> {
        match (l, r) {
            (Value::Int(_), Value::Int(0)) => Err(RuntimeError::DivisionByZero),
            (Value::Int(a), Value::Int(b)) => Ok(Value::Int(a / b)),
            // float 나눗셈은 IEEE 754 의미론 — 0.0으로 나누면 inf/NaN
            // (VM 백엔드와 동일). 정수 나눗셈의 0 오류는 위에서 유지.
            (Value::Float(a), Value::Float(b)) => Ok(Value::Float(a / b)),
            (Value::Int(a), Value::Float(b)) => Ok(Value::Float(a as f64 / b)),
            (Value::Float(a), Value::Int(b)) => Ok(Value::Float(a / b as f64)),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "numeric".to_string(),
                found: "incompatible".to_string(),
            }),
        }
    }

    fn rem(&self, l: Value, r: Value) -> Result<Value, RuntimeError> {
        match (l, r) {
            (Value::Int(_), Value::Int(0)) => Err(RuntimeError::DivisionByZero),
            (Value::Int(a), Value::Int(b)) => Ok(Value::Int(a % b)),
            // float 나머지는 fmod — VM/LLVM의 frem과 동일 의미론.
            (Value::Float(a), Value::Float(b)) => Ok(Value::Float(a % b)),
            (Value::Int(a), Value::Float(b)) => Ok(Value::Float((a as f64) % b)),
            (Value::Float(a), Value::Int(b)) => Ok(Value::Float(a % b as f64)),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "numeric".to_string(),
                found: "incompatible".to_string(),
            }),
        }
    }

    /// 비트 연산 — VM `binary_bitwise`와 동일 규약: Int×Int→Int,
    /// Bool×Bool→Bool(and/or/xor만, shift는 오류), 그 외 명시 오류.
    /// to_int의 암묵 Float/Char/Bool→Int 변환은 적용하지 않는다 —
    /// `2.5 & 1`이 조용히 `0`이 되던 parity 위반 수정.
    fn bitwise(&self, op: BinOp, l: Value, r: Value) -> Result<Value, RuntimeError> {
        match (&l, &r) {
            (Value::Int(a), Value::Int(b)) => {
                let (a, b) = (*a, *b);
                Ok(Value::Int(match op {
                    BinOp::BitAnd => a & b,
                    BinOp::BitOr => a | b,
                    BinOp::BitXor => a ^ b,
                    // 시프트 폭 검증 — b >= 64 또는 음수는 런타임 오류.
                    BinOp::Shl => {
                        if !(0..64).contains(&b) {
                            return Err(RuntimeError::Other("integer overflow".into()));
                        }
                        a.wrapping_shl(b as u32)
                    }
                    BinOp::Shr => {
                        if !(0..64).contains(&b) {
                            return Err(RuntimeError::Other("integer overflow".into()));
                        }
                        a.wrapping_shr(b as u32)
                    }
                    _ => unreachable!("bitwise op"),
                }))
            }
            (Value::Bool(a), Value::Bool(b)) => match op {
                BinOp::BitAnd => Ok(Value::Bool(*a && *b)),
                BinOp::BitOr => Ok(Value::Bool(*a || *b)),
                BinOp::BitXor => Ok(Value::Bool(*a ^ *b)),
                _ => Err(RuntimeError::Other("shift expects integers".into())),
            },
            _ => Err(RuntimeError::Other(
                "bitwise operation expects integers or bools".into(),
            )),
        }
    }

    fn cmp<F: Fn(std::cmp::Ordering) -> bool>(
        &self,
        l: Value,
        r: Value,
        pred: F,
    ) -> Result<Value, RuntimeError> {
        // NaN은 모든 비교에서 false여야 한다(IEEE 754) — 이전 구현은
        // partial_cmp 폴백 Equal 때문에 `NaN >= 5`가 true였다(C3).
        let ord = match (&l, &r) {
            (Value::Int(a), Value::Int(b)) => a.cmp(b),
            (Value::Float(a), Value::Float(b)) => match a.partial_cmp(b) {
                Some(o) => o,
                None => return Ok(Value::Bool(false)),
            },
            (Value::Int(a), Value::Float(b)) => match (*a as f64).partial_cmp(b) {
                Some(o) => o,
                None => return Ok(Value::Bool(false)),
            },
            (Value::Float(a), Value::Int(b)) => match a.partial_cmp(&(*b as f64)) {
                Some(o) => o,
                None => return Ok(Value::Bool(false)),
            },
            (Value::String(a), Value::String(b)) => a.cmp(b),
            (Value::Char(a), Value::Char(b)) => a.cmp(b),
            (Value::Bool(a), Value::Bool(b)) => a.cmp(b),
            _ => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "comparable".to_string(),
                    found: "incompatible".to_string(),
                })
            }
        };
        Ok(Value::Bool(pred(ord)))
    }

    /// 가변 빌트인(`push`/`pop`)의 원본 변형은 `pop(xs)`처럼 callee가
    /// 빌트인/별칭 등록 이름인 구문에만 적용한다. `let f = pop; f(xs)`
    /// 같은 간접 호출은 VM/LLVM과 동일한 값 의미론(인자 클론)을 따른다 —
    /// 변수 신원이 값에 남지 않으므로 재바인딩할 대상을 알 수 없다.
    fn is_direct_builtin_callee(func: &Expr, env: &Environment) -> bool {
        match func {
            Expr::Path(p) if p.segments.len() == 1 => env.is_builtin_binding(p.segments[0].name),
            _ => false,
        }
    }

    /// push/pop의 제자리 변형 경로. 첫 인자가 단순 변수일 때만 적용되며,
    /// 아니면 None을 반환해 일반 호출 경로(함수형: 새 리스트 반환)로
    /// 떨어진다.
    fn try_mutating_builtin(
        &self,
        name: &'static str,
        args: &[Box<Expr>],
        env: &mut Environment,
    ) -> Result<Option<Value>, RuntimeError> {
        let target = match args.first() {
            Some(e) if matches!(**e, Expr::Path(_)) => {
                // Box<Expr> 디레프로 Path만 선별한다.
                match &**e {
                    Expr::Path(p) if p.segments.len() == 1 => p.segments[0].name,
                    _ => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        let container = env.get(&target).ok_or_else(|| {
            RuntimeError::UndefinedVariable(self.symbols.resolve(target).to_string())
        })?;
        let mut rest = Vec::with_capacity(args.len().saturating_sub(1));
        for a in &args[1..] {
            rest.push(self.eval_expr(a, env)?);
        }
        match (name, container) {
            ("push", Value::List(mut l)) => {
                l.extend(rest);
                env.assign(target, Value::List(l))?;
                Ok(Some(Value::Unit))
            }
            ("push", other) => Err(RuntimeError::TypeMismatch {
                expected: "list".to_string(),
                found: other.type_name().to_string(),
            }),
            ("pop", Value::List(mut l)) => {
                let popped = l
                    .pop()
                    .ok_or(RuntimeError::IndexOutOfBounds { index: -1, size: 0 })?;
                env.assign(target, Value::List(l))?;
                Ok(Some(popped))
            }
            ("pop", other) => Err(RuntimeError::TypeMismatch {
                expected: "list".to_string(),
                found: other.type_name().to_string(),
            }),
            _ => Ok(None),
        }
    }

    /// 대입 대상에 값을 기록한다. 단순 변수(Path)는 env.assign, 인덱스
    /// 대상(`m[k] = v`, `xs[i] = v`, 중첩 `m[a][b] = v`)은 컨테이너를
    /// 조회해 사본을 갱신한 뒤 루트 변수에 재대입한다 — Value가 복제
    /// 저장되므로 원소만 부분 갱신할 수 없다. 과거 구현은 Path만
    /// 지원해 인덱스 대입이 "not supported"로 실패했다.
    fn assign_to(
        &self,
        target: &Expr,
        val: Value,
        env: &mut Environment,
    ) -> Result<(), RuntimeError> {
        match target {
            Expr::Path(p) if p.segments.len() == 1 => {
                let name = p.segments[0].name;
                match env.assign(name, val.clone()) {
                    Ok(()) => Ok(()),
                    // Python식: auto_declare 프로파일에서 나키드 대입이 선언을 겸한다.
                    Err(RuntimeError::UndefinedVariable(_)) if self.auto_declare => {
                        env.insert(name, val);
                        Ok(())
                    }
                    // env.assign은 심볼 테이블이 없어 name.0(원시 id)를
                    // 넣는다 — 여기서 해석된 이름으로 교체한다.
                    Err(RuntimeError::UndefinedVariable(_)) => Err(
                        RuntimeError::UndefinedVariable(self.symbols.resolve(name).to_string()),
                    ),
                    Err(e) => Err(e),
                }
            }
            Expr::Index { .. } => self.update_indexed(target, val, env),
            Expr::Field { .. } => self.update_field(target, val, env),
            _ => Err(RuntimeError::InvalidOperation(
                "assignment to non-variable target not supported".to_string(),
            )),
        }
    }

    /// 필드 대상 대입(`p.x = v`, 중첩 `a.b.c = v`). 인덱스 대입과 같은
    /// copy-update 패턴: 구조체/맵의 필드 사본을 갱신해 루트 변수에 재기록.
    fn update_field(
        &self,
        target: &Expr,
        val: Value,
        env: &mut Environment,
    ) -> Result<(), RuntimeError> {
        let (object, field) = match target {
            Expr::Field { object, field } => (object, field),
            _ => {
                return Err(RuntimeError::InvalidOperation(
                    "expected field target".to_string(),
                ))
            }
        };
        let field_name = self.symbols.resolve(*field).to_string();
        if let Expr::Path(p) = &**object {
            if p.segments.len() == 1 {
                let name = p.segments[0].name;
                let container = env
                    .get(&name)
                    .ok_or_else(|| RuntimeError::UndefinedVariable(name.0.to_string()))?;
                let new_container = self.field_assign(container, &field_name, val)?;
                env.assign(name, new_container)?;
                return Ok(());
            }
        }
        // 중첩 대상: 하위 객체 값을 읽어 갱신한 뒤 상위 대상에 재기록.
        let sub = self.eval_expr(object, env)?;
        let new_sub = self.field_assign(sub, &field_name, val)?;
        self.assign_to(object, new_sub, env)
    }

    /// 구조체 필드/맵 키를 교체한 사본을 반환한다. eval_field가 맵의
    /// 필드 접근을 키 조회로 처리하므로 대입도 같은 규약을 따른다.
    fn field_assign(
        &self,
        container: Value,
        field: &str,
        val: Value,
    ) -> Result<Value, RuntimeError> {
        match container {
            Value::Struct { name, mut fields } => {
                if !fields.contains_key(field) {
                    return Err(RuntimeError::InvalidOperation(format!(
                        "no field `{}`",
                        field
                    )));
                }
                fields.insert(field.to_string(), val);
                Ok(Value::Struct { name, fields })
            }
            Value::Map(mut m) => {
                m.insert(field.to_string(), val);
                Ok(Value::Map(m))
            }
            other => Err(RuntimeError::TypeMismatch {
                expected: "field-assignable (struct or map)".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }

    /// 인덱스 대상 대입의 실제 갱신. `object[index] = val`에서 object가
    /// 변수면 바로 컨테이너를 갱신하고, object가 중첩 인덱스(`m[a][b]`)면
    /// 그 하위 컨테이너의 새 값을 만든 뒤 재귀로 상위에 기록한다.
    fn update_indexed(
        &self,
        target: &Expr,
        val: Value,
        env: &mut Environment,
    ) -> Result<(), RuntimeError> {
        let (object, index) = match target {
            Expr::Index { object, index } => (object, index),
            _ => {
                return Err(RuntimeError::InvalidOperation(
                    "expected index target".to_string(),
                ))
            }
        };
        let idx_val = self.eval_expr(index, env)?;
        if let Expr::Path(p) = &**object {
            if p.segments.len() == 1 {
                let name = p.segments[0].name;
                let container = env
                    .get(&name)
                    .ok_or_else(|| RuntimeError::UndefinedVariable(name.0.to_string()))?;
                let new_container = self.index_assign(container, idx_val, val)?;
                env.assign(name, new_container)?;
                return Ok(());
            }
        }
        // 중첩 대상: 하위 컨테이너 값을 읽어 갱신한 뒤 상위 대상에 재기록.
        let sub_container = self.eval_expr(object, env)?;
        let new_sub = self.index_assign(sub_container, idx_val, val)?;
        self.update_indexed(object, new_sub, env)
    }

    /// 컨테이너 값의 한 원소를 교체한 사본을 반환한다. 맵은 eval_index와
    /// 동일한 키 정규화(String/Int/… → 문자열 키)를 쓰며, 새 키 대입도
    /// 허용한다(맵 append). 리스트는 범위 검사 후 교체, 나머지는 오류.
    fn index_assign(
        &self,
        container: Value,
        idx: Value,
        val: Value,
    ) -> Result<Value, RuntimeError> {
        match container {
            Value::List(mut l) => {
                let i = idx.to_int()? as isize;
                let len = l.len() as isize;
                let actual = if i < 0 { len + i } else { i };
                if actual < 0 || actual >= len {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: i,
                        size: l.len(),
                    });
                }
                l[actual as usize] = val;
                Ok(Value::List(l))
            }
            Value::Map(mut m) => {
                let key = match idx {
                    Value::String(s) => s,
                    other => other.display_in(self.symbols),
                };
                m.insert(key, val);
                Ok(Value::Map(m))
            }
            Value::Struct { name, mut fields } => {
                // VM/LLVM은 struct["필드명"]을 .필드 접근과 동일하게 취급한다
                // — 문자열 키만 허용하고 없는 키는 KeyNotFound. 새 키 대입은
                // 허용하지 않는다(VM index_set의 position 조회와 동일).
                let key = match idx {
                    Value::String(s) => s,
                    _ => {
                        return Err(RuntimeError::InvalidOperation(
                            "cannot index into struct".to_string(),
                        ))
                    }
                };
                if !fields.contains_key(&key) {
                    return Err(RuntimeError::KeyNotFound { key });
                }
                fields.insert(key, val);
                Ok(Value::Struct { name, fields })
            }
            other => Err(RuntimeError::TypeMismatch {
                expected: "index-assignable (list or map)".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }

    fn eval_index(&self, obj: Value, idx: Value) -> Result<Value, RuntimeError> {
        match obj {
            Value::List(l) => {
                let i = idx.to_int()? as isize;
                let len = l.len() as isize;
                let actual = if i < 0 { len + i } else { i };
                if actual < 0 || actual >= len {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: i,
                        size: l.len(),
                    });
                }
                Ok(l[actual as usize].clone())
            }
            Value::String(s) => {
                let i = idx.to_int()? as isize;
                let len = s.chars().count() as isize;
                let actual = if i < 0 { len + i } else { i };
                if actual < 0 || actual >= len {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: i,
                        // 문자 인덱스의 size는 문자 수 — 바이트 길이
                        // (s.len())를 보고하면 VM/C 백엔드와 불일치.
                        size: s.chars().count(),
                    });
                }
                Ok(Value::Char(s.chars().nth(actual as usize).unwrap()))
            }
            Value::Tuple(t) => {
                let i = idx.to_int()? as isize;
                let len = t.len() as isize;
                let actual = if i < 0 { len + i } else { i };
                if actual < 0 || actual >= len {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: i,
                        size: t.len(),
                    });
                }
                Ok(t[actual as usize].clone())
            }
            Value::Map(m) => {
                let key = match idx {
                    Value::String(s) => s,
                    other => other.display_in(self.symbols),
                };
                m.get(&key)
                    .cloned()
                    .ok_or_else(|| RuntimeError::KeyNotFound { key })
            }
            Value::Range {
                current,
                end,
                inclusive,
                ..
            } => {
                // 위치 인덱싱 — `r[i]`는 시작값 + i (VM `Range(lo,hi,incl)`의
                // `lo + i`와 동일 의미론). 이전엔 인덱스를 무시하고 현재
                // 커서만 반환하는 스텁이었다. 범위는 VM과 같이 음수 인덱스를
                // 허용하지 않는다(리스트/문자열의 norm_index와 다름).
                let i = idx.to_int()?;
                let span = if end >= current { end - current } else { 0 };
                let count = span + if inclusive && end >= current { 1 } else { 0 };
                if i < 0 || i >= count {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: i as isize,
                        size: count as usize,
                    });
                }
                Ok(Value::Int(current + i))
            }
            Value::Struct { fields, .. } => {
                // VM/LLVM은 struct["필드명"]을 .필드 접근과 동일하게 취급한다
                // — 문자열 키만 허용, 없는 키는 KeyNotFound.
                let key = match idx {
                    Value::String(s) => s,
                    _ => {
                        return Err(RuntimeError::InvalidOperation(
                            "cannot index into struct".to_string(),
                        ))
                    }
                };
                fields
                    .get(&key)
                    .cloned()
                    .ok_or_else(|| RuntimeError::KeyNotFound { key })
            }
            other => Err(RuntimeError::TypeMismatch {
                expected: "indexable".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }

    fn eval_field(&self, obj: Value, field: &str) -> Result<Value, RuntimeError> {
        match obj {
            Value::Struct { fields, .. } => fields
                .get(field)
                .cloned()
                .ok_or_else(|| RuntimeError::InvalidOperation(format!("no field `{}`", field))),
            Value::Map(m) => {
                let v = m
                    .get(field)
                    .cloned()
                    .ok_or_else(|| RuntimeError::KeyNotFound {
                        key: field.to_string(),
                    })?;
                // 맵에서 꺼낸 값이 EnumConstructor이면 arity 0이면 즉시 변형 생성
                if let Value::EnumConstructor {
                    type_name,
                    variant_name,
                    arity,
                } = &v
                {
                    if *arity == 0 {
                        return Ok(Value::EnumVariant {
                            type_name: *type_name,
                            variant_name: *variant_name,
                            fields: vec![],
                        });
                    }
                }
                Ok(v)
            }
            Value::EnumConstructor {
                type_name,
                variant_name,
                arity,
            } => {
                // enum 생성자에 필드 접근 — arity 0이면 즉시 변형 값을 생성.
                // `Color::Green`은 Field 표현식으로 파싱되므로 생성자를 반환하지
                // 않고 바로 변형 값을 반환한다.
                if arity == 0 {
                    Ok(Value::EnumVariant {
                        type_name,
                        variant_name,
                        fields: vec![],
                    })
                } else {
                    Err(RuntimeError::InvalidOperation(format!(
                        "enum constructor `{}` requires {} argument(s)",
                        field, arity
                    )))
                }
            }
            Value::EnumVariant { fields, .. } => {
                // 숫자 필드 접근: color.0, color.1 등
                if let Ok(idx) = field.parse::<usize>() {
                    fields
                        .get(idx)
                        .cloned()
                        .ok_or_else(|| RuntimeError::IndexOutOfBounds {
                            index: idx as isize,
                            size: fields.len(),
                        })
                } else {
                    Err(RuntimeError::InvalidOperation(format!(
                        "enum variant has no field `{}` (use numeric index)",
                        field
                    )))
                }
            }
            Value::Tuple(items) => {
                // 튜플 위치 필드 접근 `t.0` — enum variant의 `.0`과 동일
                // 규칙(숫자 필드명만 위치 인덱스로 해석).
                if let Ok(idx) = field.parse::<usize>() {
                    items
                        .get(idx)
                        .cloned()
                        .ok_or_else(|| RuntimeError::IndexOutOfBounds {
                            index: idx as isize,
                            size: items.len(),
                        })
                } else {
                    Err(RuntimeError::InvalidOperation(format!(
                        "cannot access field `{}` on type `tuple`",
                        field
                    )))
                }
            }
            other => Err(RuntimeError::InvalidOperation(format!(
                "cannot access field `{}` on type `{}`",
                field,
                other.type_name()
            ))),
        }
    }

    pub(crate) fn call_value(
        &self,
        f: Value,
        args: Vec<Value>,
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        // 인터프리터는 호출당 수십~수백 KB의 네이티브 스택을 재귀 소비하므로
        // VM(100000)과 동일 한도를 두면 스택 오버플로로 프로세스가 죽는다.
        // 명시 한도로 StackOverflow 오류를 반환해 VM의 "call stack overflow"와
        // 동일하게 graceful 실패시킨다. 깊이 4097+는 VM/LLVM만 성공하는 발산.
        if env.call_depth.get() >= MAX_CALL_DEPTH {
            return Err(RuntimeError::StackOverflow);
        }
        match f {
            Value::BuiltinFunction {
                name, func, arity, ..
            } => {
                if args.len() != arity as usize {
                    return Err(RuntimeError::WrongArity {
                        expected: arity as usize,
                        got: args.len(),
                    });
                }
                if co_gui::is_gui_builtin(name) {
                    return crate::call_gui(name, args);
                }
                // 표시가 필요한 내장 함수는 symbols-aware display로 가로챈다 —
                // fn 포인터 내장에는 심볼 테이블이 없어 enum 이름이 숫자로
                // 출력되는 것을 막는다(지역화 별칭도 같은 name을 공유).
                // co-ffi 등 외부가 같은 이름의 캡처 내장을 설치할 수 있으므로
                // 함수 포인터가 기본 내장과 일치할 때만 가로챈다.
                type BuiltinFn = fn(Vec<Value>) -> Result<Value, RuntimeError>;
                match name {
                    "print"
                        if std::ptr::fn_addr_eq(
                            func,
                            crate::Interpreter::builtin_print as BuiltinFn,
                        ) =>
                    {
                        for a in &args {
                            print!("{}", a.display_in(self.symbols));
                        }
                        return Ok(Value::Unit);
                    }
                    "println"
                        if std::ptr::fn_addr_eq(
                            func,
                            crate::Interpreter::builtin_println as BuiltinFn,
                        ) =>
                    {
                        for a in &args {
                            print!("{}", a.display_in(self.symbols));
                        }
                        println!();
                        return Ok(Value::Unit);
                    }
                    "str"
                        if std::ptr::fn_addr_eq(
                            func,
                            crate::Interpreter::builtin_str as BuiltinFn,
                        ) =>
                    {
                        return Ok(Value::String(args[0].display_in(self.symbols)));
                    }
                    // get/contains의 맵 키 정규화도 display_in — fn 포인터
                    // 내장의 display()는 심볼 미해석이라 enum/struct 키가
                    // "0::1" 숫자 id로 깨져 리터럴·인덱스·메서드 경로
                    // (display_in)와 불일치한다. 맵 수신자일 때만 가로채고
                    // 나머지는 기본 내장에 위임한다.
                    "get"
                        if std::ptr::fn_addr_eq(
                            func,
                            crate::Interpreter::builtin_get as BuiltinFn,
                        ) && matches!(args.first(), Some(Value::Map(_))) =>
                    {
                        let Value::Map(m) = &args[0] else {
                            unreachable!()
                        };
                        let key = args[1].display_in(self.symbols);
                        return m
                            .get(&key)
                            .cloned()
                            .ok_or_else(|| RuntimeError::KeyNotFound { key });
                    }
                    "contains"
                        if std::ptr::fn_addr_eq(
                            func,
                            crate::Interpreter::builtin_contains as BuiltinFn,
                        ) && matches!(args.first(), Some(Value::Map(_))) =>
                    {
                        let Value::Map(m) = &args[0] else {
                            unreachable!()
                        };
                        let key = args[1].display_in(self.symbols);
                        return Ok(Value::Bool(m.contains_key(&key)));
                    }
                    _ => {}
                }
                func(args)
            }
            Value::Function {
                name,
                params,
                body,
                captured_env,
                is_async,
            } => {
                if args.len() != params.len() {
                    return Err(RuntimeError::WrongArity {
                        expected: params.len(),
                        got: args.len(),
                    });
                }
                if is_async {
                    // async fn 호출 = 태스크 생성(본문 미실행). 전역
                    // 레지스트리에 등록해 await 스케줄러가 발견한다.
                    let handle =
                        std::rc::Rc::new(std::cell::RefCell::new(crate::value::TaskInner {
                            cont: Some(Value::Function {
                                name,
                                params,
                                body,
                                captured_env,
                                // cont는 poll 대상 — is_async=false여야
                                // call_value가 다시 Task를 만들지 않고 본문을
                                // 실행한다(세그먼트 함수와 동일 규약).
                                is_async: false,
                            }),
                            args,
                            waiting_on: None,
                            result: None,
                            in_poll: false,
                            id: 0,
                            cancelled: false,
                        }));
                    if let Some(reg) = find_task_registry(env) {
                        let mut r = reg.borrow_mut();
                        let id = r.tasks.len() as u64;
                        r.tasks.push(handle.clone());
                        drop(r);
                        handle.borrow_mut().id = id;
                    }
                    return Ok(Value::Task(handle));
                }
                // 렉시컬 스코프: 함수 정의 시점의 전역 환경에서 본문을
                // 평가한다. 이전 구현은 호출자 env에 push_scope해 호출자의
                // 지역 변수가 피호출자 본문에서 보이는 동적 스코핑 버그가
                // 있었다(C4). 클로저 경로와 규칙을 통일 — 재귀는 전역에
                // 등록된 함수 이름으로 해결된다.
                let prev = env.current.clone();
                env.current = env.global.clone();
                env.push_scope();
                for (p, a) in params.iter().zip(args) {
                    env.insert(*p, a);
                }
                env.call_depth.set(env.call_depth.get() + 1);
                let result = self.eval_expr(&body, env);
                env.call_depth.set(env.call_depth.get() - 1);
                env.pop_scope();
                env.current = prev;
                // 식 위치 return이 에러 채널로 전파된 것을 함수 경계에서
                // 값으로 회수한다(C2). break/continue는 함수 경계를
                // 넘지 못한다 — 넘으면 호출자의 루프를 탈출해버리므로
                // VM/LLVM의 "break outside loop" 컴파일 오류에 해당하는
                // 런타임 오류로 차단한다.
                match result {
                    Ok(v) => Ok(v),
                    Err(RuntimeError::Control(ControlFlow::Return(Some(v)))) => Ok(v),
                    Err(RuntimeError::Control(ControlFlow::Return(None))) => Ok(Value::Unit),
                    Err(RuntimeError::Control(ControlFlow::Break(_)))
                    | Err(RuntimeError::Control(ControlFlow::Continue)) => Err(
                        RuntimeError::Other("break/continue outside of a loop".to_string()),
                    ),
                    Err(e) => Err(e),
                }
            }
            Value::Closure {
                params,
                body,
                captured_env,
            } => {
                if args.len() != params.len() {
                    return Err(RuntimeError::WrongArity {
                        expected: params.len(),
                        got: args.len(),
                    });
                }
                let prev = env.current.clone();
                env.current = captured_env;
                env.push_scope();
                for (p, a) in params.iter().zip(args) {
                    env.insert(*p, a);
                }
                env.call_depth.set(env.call_depth.get() + 1);
                let result = self.eval_expr(&body, env);
                env.call_depth.set(env.call_depth.get() - 1);
                env.pop_scope();
                env.current = prev;
                // 클로저 경계도 동일하게 회수 — 두 경로의 스코프·제어흐름
                // 규칙이 완전히 일치한다(C2/C4). break/continue는 함수
                // 경계를 넘지 못한다(위 Func 경로와 동일 규칙).
                match result {
                    Ok(v) => Ok(v),
                    Err(RuntimeError::Control(ControlFlow::Return(Some(v)))) => Ok(v),
                    Err(RuntimeError::Control(ControlFlow::Return(None))) => Ok(Value::Unit),
                    Err(RuntimeError::Control(ControlFlow::Break(_)))
                    | Err(RuntimeError::Control(ControlFlow::Continue)) => Err(
                        RuntimeError::Other("break/continue outside of a loop".to_string()),
                    ),
                    Err(e) => Err(e),
                }
            }
            Value::EnumConstructor {
                type_name,
                variant_name,
                arity,
            } => {
                if args.len() != arity {
                    return Err(RuntimeError::WrongArity {
                        expected: arity,
                        got: args.len(),
                    });
                }
                // Built-in Option/Result constructors produce native
                // Value::Option/Value::Result instead of EnumVariant so
                // that methods like unwrap(), is_some(), map() work.
                // 타입명까지 확인해야 한다 — `enum Opt { Some(Int) }`의
                // `Opt::Some(1)`이 변형명만 보고 Option으로 붕괴하면
                // VM/LLVM의 `Opt::Some(1)` 출력과 발산한다.
                let name = self.symbols.resolve(variant_name);
                let tname = self.symbols.resolve(type_name);
                match (tname, name) {
                    ("Option", "Some") => Ok(Value::Option(Some(Box::new(
                        args.into_iter().next().unwrap(),
                    )))),
                    ("Option", "None") => Ok(Value::Option(None)),
                    ("Result", "Ok") => Ok(Value::Result(Ok(Box::new(
                        args.into_iter().next().unwrap(),
                    )))),
                    ("Result", "Err") => Ok(Value::Result(Err(Box::new(
                        args.into_iter().next().unwrap(),
                    )))),
                    _ => Ok(Value::EnumVariant {
                        type_name,
                        variant_name,
                        fields: args,
                    }),
                }
            }
            other => Err(RuntimeError::NotAFunction(other.type_name().to_string())),
        }
    }

    /// 평가된 이터러블 값을 ForIter로 변환 — 채널이면 블로킹 수신
    /// 순회, 그 외는 iter_to_vec 스냅샷. Expr::For/Stmt::For 공유.
    fn make_for_iter(&self, iterable: Value) -> Result<ForIter, RuntimeError> {
        Ok(match iterable {
            Value::Channel(ch) => ForIter::Chan(ch),
            other => ForIter::Vec(self.iter_to_vec(other)?.into_iter()),
        })
    }

    /// ForIter의 다음 원소 — 소진/채널 닫힘 시 None. 채널 대기는
    /// chan_recv_blocking이 다른 태스크를 구동하며 처리한다.
    fn for_iter_next(
        &self,
        iter: &mut ForIter,
        env: &mut Environment,
    ) -> Result<Option<Value>, RuntimeError> {
        Ok(match iter {
            ForIter::Vec(it) => it.next(),
            ForIter::Chan(ch) => match self.chan_recv_blocking(ch, env)? {
                ChanRecv::Closed => None,
                ChanRecv::Item(v) => Some(v),
            },
        })
    }

    fn iter_to_vec(&self, v: Value) -> Result<Vec<Value>, RuntimeError> {
        match v {
            Value::List(l) => Ok(l),
            Value::String(s) => Ok(s.chars().map(Value::Char).collect()),
            Value::Tuple(t) => Ok(t),
            Value::Map(m) => Ok(m
                .into_iter()
                .map(|(k, v)| Value::Tuple(vec![Value::String(k), v]))
                .collect()),
            Value::Range {
                current,
                end,
                inclusive,
                ..
            } => {
                let mut out = Vec::new();
                if inclusive {
                    for i in current..=end {
                        out.push(Value::Int(i));
                    }
                } else {
                    for i in current..end {
                        out.push(Value::Int(i));
                    }
                }
                Ok(out)
            }
            other => Err(RuntimeError::InvalidOperation(format!(
                "cannot iterate over {}",
                other.type_name()
            ))),
        }
    }

    /// 메서드 디스패처 — 수신자 타입별 내장 메서드 테이블(C6). 3백엔드
    /// 전부 미구현이던 메서드 호출의 인터프리터 구현. 알 수 없는 메서드는
    /// UnknownMethod로 반환해 Call 경로가 필드-콜러블 폴백을 시도한다.
    fn lookup_method(
        &self,
        type_name: &str,
        name: &str,
        obj: &Value,
        args: Vec<Value>,
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        match (obj, name) {
            // ---------- 문자열 ----------
            (Value::String(s), "len") => Ok(Value::Int(s.chars().count() as i64)),
            (Value::String(s), "upper") => Ok(Value::String(s.to_uppercase())),
            (Value::String(s), "lower") => Ok(Value::String(s.to_lowercase())),
            (Value::String(s), "trim") => Ok(Value::String(s.trim().to_string())),
            (Value::String(s), "split") => {
                let sep = args.first().ok_or(RuntimeError::WrongArity {
                    expected: 1,
                    got: args.len(),
                })?;
                let sep = match sep {
                    Value::String(sep) if !sep.is_empty() => sep.clone(),
                    Value::String(_) => {
                        return Err(RuntimeError::InvalidOperation(
                            "split: empty separator".to_string(),
                        ))
                    }
                    other => other.display_in(self.symbols),
                };
                Ok(Value::List(
                    s.split(sep.as_str())
                        .map(|p| Value::String(p.to_string()))
                        .collect(),
                ))
            }
            (Value::String(s), "replace") => {
                if args.len() < 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                let from = args[0].display_in(self.symbols);
                let to = args[1].display_in(self.symbols);
                Ok(Value::String(s.replace(from.as_str(), to.as_str())))
            }
            (Value::String(s), "find")
            | (Value::String(s), "index_of")
            | (Value::String(s), "indexOf") => {
                let sub = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .display_in(self.symbols);
                // len이 문자 수이므로 find도 문자 인덱스로 통일한다.
                let idx = match s.find(sub.as_str()) {
                    Some(b) => s[..b].chars().count() as i64,
                    None => -1,
                };
                Ok(Value::Int(idx))
            }
            (Value::String(s), "starts_with") | (Value::String(s), "startsWith") => {
                let p = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .display_in(self.symbols);
                Ok(Value::Bool(s.starts_with(p.as_str())))
            }
            (Value::String(s), "ends_with") | (Value::String(s), "endsWith") => {
                let p = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .display_in(self.symbols);
                Ok(Value::Bool(s.ends_with(p.as_str())))
            }
            (Value::String(s), "contains") => {
                let p = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .display_in(self.symbols);
                Ok(Value::Bool(s.contains(p.as_str())))
            }
            (Value::String(s), "char_at") | (Value::String(s), "charAt") => {
                let i = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .to_int()?;
                let chars: Vec<char> = s.chars().collect();
                let mut i = i;
                if i < 0 {
                    i += chars.len() as i64;
                }
                if i < 0 || i as usize >= chars.len() {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: i as isize,
                        size: chars.len(),
                    });
                }
                Ok(Value::String(chars[i as usize].to_string()))
            }
            (Value::String(s), "sub")
            | (Value::String(s), "slice")
            | (Value::String(s), "substring") => {
                if args.len() < 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                let start = args[0].to_int()? as usize;
                let end = args[1].to_int()? as usize;
                let chars: Vec<char> = s.chars().collect();
                if start > end || end > chars.len() {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: start as isize,
                        size: chars.len(),
                    });
                }
                Ok(Value::String(chars[start..end].iter().collect()))
            }
            (Value::String(s), "chars") => Ok(Value::List(s.chars().map(Value::Char).collect())),
            (Value::String(s), "to_int") => {
                let t = s.trim();
                t.parse::<i64>()
                    .map(Value::Int)
                    .map_err(|_| RuntimeError::InvalidConversion {
                        from: s.clone(),
                        to: "Int".to_string(),
                    })
            }
            (Value::String(s), "repeat") => {
                let n = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .to_int()?;
                if n < 0 {
                    return Err(RuntimeError::InvalidOperation(
                        "repeat: negative count".to_string(),
                    ));
                }
                Ok(Value::String(s.repeat(n as usize)))
            }
            (Value::String(_), "to_string") => Ok(obj.clone()),
            // ---------- 리스트 ----------
            (Value::List(l), "len") => Ok(Value::Int(l.len() as i64)),
            // 컬렉션 배치2 메서드형 — concat/mean/remove_at. 함수형과 동일
            // 의미론(원본 불변), co-vm과 동일 규약.
            (Value::List(l), "concat") => {
                let other = args.first().ok_or(RuntimeError::WrongArity {
                    expected: 1,
                    got: args.len(),
                })?;
                match other {
                    Value::List(o) => {
                        let mut n = l.clone();
                        n.extend(o.iter().cloned());
                        Ok(Value::List(n))
                    }
                    other => Err(RuntimeError::TypeMismatch {
                        expected: "list".to_string(),
                        found: other.type_name().to_string(),
                    }),
                }
            }
            (Value::List(l), "mean") => {
                if !args.is_empty() {
                    return Err(RuntimeError::WrongArity {
                        expected: 0,
                        got: args.len(),
                    });
                }
                if l.is_empty() {
                    return Err(RuntimeError::InvalidOperation(
                        "mean: empty list".to_string(),
                    ));
                }
                let mut sum = 0.0f64;
                for v in l {
                    sum += match v {
                        Value::Int(i) => *i as f64,
                        Value::Float(f) => *f,
                        other => {
                            return Err(RuntimeError::TypeMismatch {
                                expected: "int or float".to_string(),
                                found: other.type_name().to_string(),
                            })
                        }
                    };
                }
                Ok(Value::Float(sum / l.len() as f64))
            }
            (Value::List(l), "remove_at") => {
                let i = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .to_int()?;
                let mut i = i;
                if i < 0 {
                    i += l.len() as i64;
                }
                if i < 0 || i as usize >= l.len() {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: i as isize,
                        size: l.len(),
                    });
                }
                let mut n = l.clone();
                n.remove(i as usize);
                Ok(Value::List(n))
            }
            (Value::List(l), "contains") => {
                let v = args.first().ok_or(RuntimeError::WrongArity {
                    expected: 1,
                    got: args.len(),
                })?;
                Ok(Value::Bool(l.iter().any(|x| x == v)))
            }
            (Value::List(l), "index_of") | (Value::List(l), "indexOf") => {
                let v = args.first().ok_or(RuntimeError::WrongArity {
                    expected: 1,
                    got: args.len(),
                })?;
                let idx = l
                    .iter()
                    .position(|x| x == v)
                    .map(|i| i as i64)
                    .unwrap_or(-1);
                Ok(Value::Int(idx))
            }
            (Value::List(l), "first") => l.first().cloned().ok_or(RuntimeError::IndexOutOfBounds {
                index: 0,
                size: l.len(),
            }),
            (Value::List(l), "last") => l.last().cloned().ok_or(RuntimeError::IndexOutOfBounds {
                index: -1,
                size: l.len(),
            }),
            (Value::List(l), "slice") => {
                if args.len() < 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                let start = args[0].to_int()? as usize;
                let end = args[1].to_int()? as usize;
                if start > end || end > l.len() {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: start as isize,
                        size: l.len(),
                    });
                }
                Ok(Value::List(l[start..end].to_vec()))
            }
            (Value::List(l), "reverse") => {
                let mut r = l.clone();
                r.reverse();
                Ok(Value::List(r))
            }
            (Value::List(l), "sort") => {
                // xs.sort(cmp) — 정확히 1인자일 때만 비교자로 해석한다
                // (함수형 sort(list, cmp)와 동일 규약, 비-callable은 호출
                // 오류). 2번째 이후 인자는 기존 규약대로 기본 정렬.
                if args.len() == 1 {
                    return self.sort_with_comparator(l.clone(), args[0].clone(), env);
                }
                // 정렬 규칙은 lib.rs의 sort_values_impl과 동일 — 여기서는
                // 단일 출처를 위해 동일 로직을 인라인 유지(크로스모듈 호출
                // 대신). 혼합 계열은 오류.
                let all_int = l.iter().all(|v| matches!(v, Value::Int(_)));
                let all_str = l.iter().all(|v| matches!(v, Value::String(_)));
                let all_num = l
                    .iter()
                    .all(|v| matches!(v, Value::Int(_) | Value::Float(_)));
                let all_char = l.iter().all(|v| matches!(v, Value::Char(_)));
                let mut sorted = l.clone();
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
                    sorted.sort_by(|a, b| match (a, b) {
                        (Value::String(x), Value::String(y)) => x.cmp(y),
                        _ => std::cmp::Ordering::Equal,
                    });
                } else if all_char {
                    // sort_values_impl(lib.rs)과 동일 — char 동질 리스트도
                    // 코드포인트 순으로 정렬한다(이전엔 메서드형만 누락).
                    sorted.sort_by(|a, b| match (a, b) {
                        (Value::Char(x), Value::Char(y)) => x.cmp(y),
                        _ => std::cmp::Ordering::Equal,
                    });
                } else {
                    return Err(RuntimeError::TypeMismatch {
                        expected: "comparable elements (int/float/string/char)".to_string(),
                        found: "mixed".to_string(),
                    });
                }
                Ok(Value::List(sorted))
            }
            (Value::List(l), "join") => {
                let sep = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .display_in(self.symbols);
                Ok(Value::String(
                    l.iter()
                        .map(|v| v.display_in(self.symbols))
                        .collect::<Vec<_>>()
                        .join(&sep),
                ))
            }
            // get — 음수 인덱스 래핑, xs[i]와 동일 규약(VM norm_index와 동일).
            (Value::List(l), "get") => {
                if args.is_empty() {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                let i = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .to_int()? as isize;
                let len = l.len() as isize;
                let actual = if i < 0 { len + i } else { i };
                if actual < 0 || actual >= len {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: i,
                        size: l.len(),
                    });
                }
                Ok(l[actual as usize].clone())
            }
            // 상위함수 메서드 — VM의 list.map/filter/reduce 디스패치와
            // 동일 의미론(콜러블 인자를 call_value로 호출).
            (Value::List(l), "map") => {
                let f = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                let mut out = Vec::with_capacity(l.len());
                for v in l {
                    out.push(self.call_value(f.clone(), vec![v.clone()], env)?);
                }
                Ok(Value::List(out))
            }
            (Value::List(l), "filter") => {
                let f = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                let mut out = Vec::new();
                for v in l {
                    let pred = self.call_value(f.clone(), vec![v.clone()], env)?;
                    if pred.is_truthy() {
                        out.push(v.clone());
                    }
                }
                Ok(Value::List(out))
            }
            // xs.reduce(f) — 초기값 없이 첫 원소를 acc로 접기(VM과 동일;
            // init 있는 형태는 빌트인 reduce(xs, f, init) 사용).
            (Value::List(l), "reduce") => {
                let f = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                let mut it = l.iter();
                let Some(acc0) = it.next() else {
                    return Err(RuntimeError::Other("reduce of empty list".to_string()));
                };
                let mut acc = acc0.clone();
                for v in it {
                    acc = self.call_value(f.clone(), vec![acc, v.clone()], env)?;
                }
                Ok(acc)
            }
            // 비변수 수신자의 push — 새 리스트를 반환(함수형 폴백). Path
            // 수신자는 try_mutating_method가 먼저 가로채 원본을 갱신한다.
            (Value::List(l), "push") | (Value::List(l), "append") => {
                let mut n = l.clone();
                n.extend(args);
                Ok(Value::List(n))
            }
            // ---------- 튜플 ----------
            (Value::Tuple(t), "len") => Ok(Value::Int(t.len() as i64)),
            // ---------- enum 변형 ----------
            (Value::EnumConstructor { arity, .. }, "len") => Ok(Value::Int(*arity as i64)),
            (Value::EnumVariant { fields, .. }, "len") => Ok(Value::Int(fields.len() as i64)),
            (Value::EnumVariant { fields, .. }, "get") => {
                // VM call_method와 동일 규약 — 내장 get이 오류(인자 부족/
                // oob/타입)면 impl 메서드로 폴백한다. impl이 없거나
                // 호출 자체가 실패하면 내장 오류가 표면화된다.
                let builtin = (|| -> Result<Value, RuntimeError> {
                    if args.is_empty() {
                        return Err(RuntimeError::WrongArity {
                            expected: 1,
                            got: args.len(),
                        });
                    }
                    let idx = args
                        .first()
                        .ok_or(RuntimeError::WrongArity {
                            expected: 1,
                            got: args.len(),
                        })?
                        .to_int()? as usize;
                    fields
                        .get(idx)
                        .cloned()
                        .ok_or(RuntimeError::IndexOutOfBounds {
                            index: idx as isize,
                            size: fields.len(),
                        })
                })();
                match builtin {
                    Ok(v) => Ok(v),
                    Err(e) => match self.try_impl_method(obj, "get", args, env) {
                        Some(r) => r,
                        None => Err(e),
                    },
                }
            }
            // ---------- Option ----------
            (Value::Option(Some(v)), "unwrap") => Ok(v.as_ref().clone()),
            (Value::Option(Some(v)), "unwrap_or") => {
                let _ = args.first().ok_or(RuntimeError::WrongArity {
                    expected: 1,
                    got: args.len(),
                })?;
                Ok(v.as_ref().clone())
            }
            (Value::Option(None), "unwrap") => {
                Err(RuntimeError::Other("called unwrap() on None".to_string()))
            }
            (Value::Option(None), "unwrap_or") => {
                let default = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                Ok(default)
            }
            (Value::Option(_), "is_some") => Ok(Value::Bool(matches!(obj, Value::Option(Some(_))))),
            (Value::Option(_), "is_none") => Ok(Value::Bool(matches!(obj, Value::Option(None)))),
            (Value::Option(Some(v)), "map") => {
                let f = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                let result = self.call_value(f, vec![v.as_ref().clone()], env)?;
                Ok(Value::Option(Some(Box::new(result))))
            }
            (Value::Option(None), "map") => Ok(Value::Option(None)),
            (Value::Option(Some(v)), "and_then") => {
                let f = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                self.call_value(f, vec![v.as_ref().clone()], env)
            }
            (Value::Option(None), "and_then") => Ok(Value::Option(None)),
            (Value::Option(Some(_)), "filter") => {
                let f = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                let keep = self.call_value(f, vec![obj.clone()], env)?;
                if keep.is_truthy() {
                    Ok(obj.clone())
                } else {
                    Ok(Value::Option(None))
                }
            }
            (Value::Option(None), "filter") => Ok(Value::Option(None)),
            (Value::Option(Some(_)), "len") | (Value::Option(None), "len") => {
                Ok(Value::Int(if matches!(obj, Value::Option(Some(_))) {
                    1
                } else {
                    0
                }))
            }
            (Value::Option(Some(v)), "get") => {
                if args.is_empty() {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                let idx = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .to_int()? as usize;
                if idx == 0 {
                    Ok(v.as_ref().clone())
                } else {
                    Err(RuntimeError::IndexOutOfBounds {
                        index: idx as isize,
                        size: 1,
                    })
                }
            }
            (Value::Option(None), "get") => {
                if args.is_empty() {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                let idx = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .to_int()? as usize;
                Err(RuntimeError::IndexOutOfBounds {
                    index: idx as isize,
                    size: 0,
                })
            }
            (Value::Option(_), "or") => {
                let other = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                if matches!(obj, Value::Option(Some(_))) {
                    Ok(obj.clone())
                } else {
                    Ok(other)
                }
            }
            // ---------- Result ----------
            (Value::Result(Ok(v)), "unwrap") => Ok(v.as_ref().clone()),
            (Value::Result(Err(e)), "unwrap") => Err(RuntimeError::Other(format!(
                "called unwrap() on Err({})",
                e.display_in(self.symbols)
            ))),
            (Value::Result(Err(e)), "unwrap_err") => Ok(e.as_ref().clone()),
            (Value::Result(Ok(_)), "unwrap_err") => {
                Err(RuntimeError::Other("called unwrap_err() on Ok".to_string()))
            }
            (Value::Result(Ok(v)), "unwrap_or") => {
                let _ = args.first().ok_or(RuntimeError::WrongArity {
                    expected: 1,
                    got: args.len(),
                })?;
                Ok(v.as_ref().clone())
            }
            (Value::Result(Err(_)), "unwrap_or") => {
                let default = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                Ok(default)
            }
            (Value::Result(_), "is_ok") => Ok(Value::Bool(matches!(obj, Value::Result(Ok(_))))),
            (Value::Result(_), "is_err") => Ok(Value::Bool(matches!(obj, Value::Result(Err(_))))),
            (Value::Result(Ok(v)), "map") => {
                let f = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                let result = self.call_value(f, vec![v.as_ref().clone()], env)?;
                Ok(Value::Result(Ok(Box::new(result))))
            }
            (Value::Result(Err(e)), "map") => Ok(Value::Result(Err(e.clone()))),
            (Value::Result(Ok(v)), "and_then") => {
                let f = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                self.call_value(f, vec![v.as_ref().clone()], env)
            }
            (Value::Result(Err(e)), "and_then") => Ok(Value::Result(Err(e.clone()))),
            (Value::Result(Err(e)), "map_err") => {
                let f = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .clone();
                let result = self.call_value(f, vec![e.as_ref().clone()], env)?;
                Ok(Value::Result(Err(Box::new(result))))
            }
            (Value::Result(Ok(v)), "map_err") => Ok(Value::Result(Ok(v.clone()))),
            // Result도 페이로드 1개 — len=1, get(0)은 Ok 값/Err 값을 반환.
            (Value::Result(_), "len") => Ok(Value::Int(1)),
            (Value::Result(Ok(v)), "get") => {
                if args.is_empty() {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                let idx = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .to_int()? as usize;
                if idx == 0 {
                    Ok(v.as_ref().clone())
                } else {
                    Err(RuntimeError::IndexOutOfBounds {
                        index: idx as isize,
                        size: 1,
                    })
                }
            }
            (Value::Result(Err(e)), "get") => {
                if args.is_empty() {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                let idx = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .to_int()? as usize;
                if idx == 0 {
                    Ok(e.as_ref().clone())
                } else {
                    Err(RuntimeError::IndexOutOfBounds {
                        index: idx as isize,
                        size: 1,
                    })
                }
            }
            // ---------- 맵 ----------
            (Value::Map(m), "len") => Ok(Value::Int(m.len() as i64)),
            (Value::Map(m), "keys") => Ok(Value::List(
                m.keys().map(|k| Value::String(k.clone())).collect(),
            )),
            (Value::Map(m), "values") => Ok(Value::List(m.values().cloned().collect())),
            (Value::Map(m), "has") | (Value::Map(m), "contains") => {
                let k = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .display_in(self.symbols);
                Ok(Value::Bool(m.contains_key(&k)))
            }
            (Value::Map(m), "get") => {
                if args.is_empty() {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                let k = args
                    .first()
                    .ok_or(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    })?
                    .display_in(self.symbols);
                Ok(m.get(&k).cloned().unwrap_or(Value::Unit))
            }
            _ => {
                // 사용자 정의 impl 메서드 폴백 — 내장 테이블에 없는
                // (타입, 메서드) 쌍은 impl 블록에서 등록된 함수로 디스패치.
                // 수신자가 첫 인자(`self`)가 된다.
                match self.try_impl_method(obj, name, args, env) {
                    Some(r) => r,
                    None => {
                        // 구조체 내장 — impl 미해석 시에만(impl 우선). 키는
                        // 이름순 정렬로 VM/LLVM과 출력 순서를 맞춘다.
                        if let Value::Struct { fields, .. } = obj {
                            let mut sorted: Vec<(&String, &Value)> = fields.iter().collect();
                            sorted.sort_by(|a, b| a.0.cmp(b.0));
                            match name {
                                "len" => return Ok(Value::Int(fields.len() as i64)),
                                "keys" => {
                                    return Ok(Value::List(
                                        sorted
                                            .iter()
                                            .map(|(k, _)| Value::String((*k).clone()))
                                            .collect(),
                                    ))
                                }
                                "values" => {
                                    return Ok(Value::List(
                                        sorted.iter().map(|(_, v)| (*v).clone()).collect(),
                                    ))
                                }
                                _ => {}
                            }
                        }
                        Err(RuntimeError::UnknownMethod {
                            type_name: type_name.to_string(),
                            method: name.to_string(),
                        })
                    }
                }
            }
        }
    }

    /// impl 블록 메서드 폴백 — 수신자 타입명으로 `Type::method` 함수를
    /// 찾아 self를 첫 인자로 호출한다. 등록된 메서드가 없으면 None,
    /// 호출 결과(오류 포함)는 Some으로 반환한다 — VM call_user_method의
    /// `?` 전파 규약과 동일하게 호출 오류는 builtin 오류를 덮는다.
    fn try_impl_method(
        &self,
        obj: &Value,
        name: &str,
        args: Vec<Value>,
        env: &mut Environment,
    ) -> Option<Result<Value, RuntimeError>> {
        let user_type = match obj {
            Value::Struct { name, .. }
            | Value::EnumVariant {
                type_name: name, ..
            } => Some(self.symbols.resolve(*name).to_string()),
            _ => None,
        }?;
        let f = env.get_method(&user_type, name)?;
        let mut call_args = Vec::with_capacity(args.len() + 1);
        call_args.push(obj.clone());
        call_args.extend(args);
        Some(self.call_value(f, call_args, env))
    }

    /// 상위함수 빌트인(map/filter/reduce) — 콜러블 인자를 env 안에서
    /// 호출한다. 일반 빌트인은 fn(Vec<Value>)라 env가 없어 여기서 가로챈다.
    /// 사용자 비교자 기반 안정 정렬. 비교자는 (a, b)를 받아 음수/0/양수
    /// 숫자를 반환해야 한다. Rust sort_by가 안정이므로 동률은 입력 순서를
    /// 유지한다. 첫 오류는 정렬 완료 후 전파한다(비교 도중 Err를 반환할
    /// 수 없기 때문).
    fn sort_with_comparator(
        &self,
        mut items: Vec<Value>,
        f: Value,
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        let mut err: Option<RuntimeError> = None;
        items.sort_by(|a, b| {
            if err.is_some() {
                return std::cmp::Ordering::Equal;
            }
            match self.call_value(f.clone(), vec![a.clone(), b.clone()], env) {
                Ok(v) => match Self::comparator_sign(&v) {
                    Ok(ord) => ord,
                    Err(e) => {
                        err = Some(e);
                        std::cmp::Ordering::Equal
                    }
                },
                Err(e) => {
                    err = Some(e);
                    std::cmp::Ordering::Equal
                }
            }
        });
        match err {
            Some(e) => Err(e),
            None => Ok(Value::List(items)),
        }
    }

    fn comparator_sign(v: &Value) -> Result<std::cmp::Ordering, RuntimeError> {
        match v {
            Value::Int(i) => Ok(i.cmp(&0)),
            Value::Float(f) => Ok(f.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)),
            other => Err(RuntimeError::TypeMismatch {
                expected: "numeric comparator result".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }

    fn try_higher_order_builtin(
        &self,
        name: &str,
        args: &mut [Value],
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        match name {
            "map" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                let f = args[1].clone();
                let items = args[0].clone();
                let list = self.iter_to_vec(items)?;
                let mut out = Vec::with_capacity(list.len());
                for item in list {
                    out.push(self.call_value(f.clone(), vec![item], env)?);
                }
                Ok(Value::List(out))
            }
            "filter" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                let f = args[1].clone();
                let items = args[0].clone();
                let list = self.iter_to_vec(items)?;
                let mut out = Vec::new();
                for item in list {
                    let keep = self.call_value(f.clone(), vec![item.clone()], env)?;
                    if keep.is_truthy() {
                        out.push(item);
                    }
                }
                Ok(Value::List(out))
            }
            "spawn" => {
                // spawn(f, args...) — 비동기 함수 값을 태스크로 생성해
                // 반환한다(async fn 직접 호출과 동일 — 명시적 spawn
                // 문법). 이미 Task인 값은 그대로 반환하고, 동기 함수는
                // 즉시 실행해 결과를 돌려준다.
                if args.is_empty() {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: 0,
                    });
                }
                if matches!(args[0], Value::Task(_)) {
                    return Ok(args[0].clone());
                }
                let f = args[0].clone();
                let call_args = args[1..].to_vec();
                self.call_value(f, call_args, env)
            }
            "stream" => {
                // stream(f) — 채널을 만들고 f(ch)를 호출한다(async fn
                // 값이면 태스크 생성, 동기 callable이면 즉시 실행 —
                // spawn과 동일한 call_value 경로). 반환값(태스크/결과)은
                // 버리고 채널을 돌려준다 — 소비자는 await recv(ch)로
                // 순회한다(설계 §7.6).
                if args.len() != 1 {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                let ch = Value::Channel(std::rc::Rc::new(std::cell::RefCell::new(
                    crate::value::ChannelInner::new(),
                )));
                self.call_value(args[0].clone(), vec![ch.clone()], env)?;
                Ok(ch)
            }
            "cancel" => {
                // cancel(t) — 태스크에 취소를 요청한다. 실제 종료는 다음
                // poll 경계에서 일어나므로(협조적 취소) 즉시 반환하고
                // 태스크 핸들을 그대로 돌려준다.
                if args.len() != 1 {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                match &args[0] {
                    Value::Task(t) => {
                        t.borrow_mut().cancelled = true;
                        Ok(args[0].clone())
                    }
                    other => Err(RuntimeError::Other(format!(
                        "cancel expects a task, got {}",
                        other.type_name()
                    ))),
                }
            }
            "is_done" => {
                // is_done(t) — 태스크 완료 여부를 non-blocking으로 조회.
                // 에러로 끝난 태스크도 완료로 간주(result 존재 여부).
                if args.len() != 1 {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                match &args[0] {
                    Value::Task(t) => Ok(Value::Bool(t.borrow().result.is_some())),
                    other => Err(RuntimeError::Other(format!(
                        "is_done expects a task, got {}",
                        other.type_name()
                    ))),
                }
            }
            "select" => {
                // select([t1, t2, ...]) — 먼저 완료된 태스크의 인덱스.
                // 비태스크 원소는 명시 오류. 결과/에러는 await로 획득한다.
                if args.len() != 1 {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                let items = self.iter_to_vec(args[0].clone())?;
                let mut targets = Vec::with_capacity(items.len());
                for (i, item) in items.into_iter().enumerate() {
                    match item {
                        Value::Task(t) => targets.push(t),
                        other => {
                            return Err(RuntimeError::Other(format!(
                                "select expects a list of tasks, got {} at index {i}",
                                other.type_name()
                            )))
                        }
                    }
                }
                let idx = self.select_task(&targets, env)?;
                Ok(Value::Int(idx as i64))
            }
            "reduce" => {
                if args.len() != 3 {
                    return Err(RuntimeError::WrongArity {
                        expected: 3,
                        got: args.len(),
                    });
                }
                // reduce(xs, f, init) — f는 두 번째 인자, 초기값은 세 번째.
                let f = args[1].clone();
                let items = args[0].clone();
                let mut acc = args[2].clone();
                let list = self.iter_to_vec(items)?;
                for item in list {
                    acc = self.call_value(f.clone(), vec![acc, item], env)?;
                }
                Ok(acc)
            }
            "sum" | "product" => {
                if args.len() != 1 {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                // sum/product — 숫자만 허용(문자열 연결 등은 TypeMismatch).
                // 빈 리스트는 sum=0, product=1(Int).
                let list = self.iter_to_vec(args[0].clone())?;
                let mul = name == "product";
                let mut acc = Value::Int(if mul { 1 } else { 0 });
                for item in list {
                    acc = self.num_fold(acc, item, mul)?;
                }
                Ok(acc)
            }
            "flatten" => {
                if args.len() != 1 {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                // flatten(xs) — 한 단계만 평탄화. 원소는 List만 허용
                // (문자열/범위 등 다른 iterable은 오류 — char 분해 방지).
                let list = self.iter_to_vec(args[0].clone())?;
                let mut out = Vec::new();
                for item in list {
                    match item {
                        Value::List(inner) => out.extend(inner),
                        other => {
                            return Err(RuntimeError::TypeMismatch {
                                expected: "list of lists".to_string(),
                                found: other.type_name().to_string(),
                            })
                        }
                    }
                }
                Ok(Value::List(out))
            }
            "enumerate" => {
                if args.len() != 1 {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                // enumerate(xs) — (인덱스, 원소) 튜플 리스트.
                let list = self.iter_to_vec(args[0].clone())?;
                Ok(Value::List(
                    list.into_iter()
                        .enumerate()
                        .map(|(i, v)| Value::Tuple(vec![Value::Int(i as i64), v]))
                        .collect(),
                ))
            }
            "unique" => {
                if args.len() != 1 {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                // unique(xs) — 첫 등장 순서를 보존하는 중복 제거.
                // Value PartialEq(숫자 i/f 혼합 동등 포함) 사용.
                let list = self.iter_to_vec(args[0].clone())?;
                let mut out: Vec<Value> = Vec::with_capacity(list.len());
                for item in list {
                    if !out.contains(&item) {
                        out.push(item);
                    }
                }
                Ok(Value::List(out))
            }
            "any" | "all" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // any/all(xs, pred) — pred는 원소 하나를 받아 truthy
                // 판정. 빈 리스트: any=false, all=true.
                let f = args[1].clone();
                let list = self.iter_to_vec(args[0].clone())?;
                let want_any = name == "any";
                for item in list {
                    let hit = self.call_value(f.clone(), vec![item], env)?.is_truthy();
                    if hit == want_any {
                        return Ok(Value::Bool(want_any));
                    }
                }
                Ok(Value::Bool(!want_any))
            }
            "zip" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // zip(xs, ys) — 짧은 쪽 길이의 (a, b) 튜플 리스트.
                let xs = self.iter_to_vec(args[0].clone())?;
                let ys = self.iter_to_vec(args[1].clone())?;
                let n = xs.len().min(ys.len());
                Ok(Value::List(
                    (0..n)
                        .map(|i| Value::Tuple(vec![xs[i].clone(), ys[i].clone()]))
                        .collect(),
                ))
            }
            "take" | "drop" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // take/drop(xs, n) — n은 to_int 도메인(int/float/char/bool).
                // 음수는 take=빈 리스트, drop=전체로 클램프.
                let n = args[1].to_int()?;
                let list = self.iter_to_vec(args[0].clone())?;
                let len = list.len() as i64;
                let out = if name == "take" {
                    let k = n.clamp(0, len) as usize;
                    list[..k].to_vec()
                } else {
                    let k = n.clamp(0, len) as usize;
                    list[k..].to_vec()
                };
                Ok(Value::List(out))
            }
            "chunk" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // chunk(xs, n) — n개씩 나눈 리스트의 리스트. n<=0은 오류.
                let n = args[1].to_int()?;
                if n <= 0 {
                    return Err(RuntimeError::Other(
                        "chunk size must be positive".to_string(),
                    ));
                }
                let list = self.iter_to_vec(args[0].clone())?;
                Ok(Value::List(
                    list.chunks(n as usize)
                        .map(|c| Value::List(c.to_vec()))
                        .collect(),
                ))
            }
            "flat_map" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // flat_map(xs, f) — f(원소)가 iterable을 반환하면 모두
                // 이어붙인 평탄 리스트. f 결과는 iter_to_vec로 변환.
                let f = args[1].clone();
                let list = self.iter_to_vec(args[0].clone())?;
                let mut out = Vec::new();
                for item in list {
                    let mapped = self.call_value(f.clone(), vec![item], env)?;
                    out.extend(self.iter_to_vec(mapped)?);
                }
                Ok(Value::List(out))
            }
            "take_while" | "drop_while" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // take_while/drop_while(xs, pred) — take_while는 pred가
                // 처음 거짓인 원소 직전까지, drop_while는 처음 거짓이
                // 나올 때까지 건너뛴다. 나머지는 순서 유지.
                let f = args[1].clone();
                let list = self.iter_to_vec(args[0].clone())?;
                let want_take = name == "take_while";
                let mut out = Vec::with_capacity(list.len());
                let mut i = 0;
                if want_take {
                    while i < list.len() {
                        let hit = self
                            .call_value(f.clone(), vec![list[i].clone()], env)?
                            .is_truthy();
                        if !hit {
                            break;
                        }
                        out.push(list[i].clone());
                        i += 1;
                    }
                } else {
                    while i < list.len() {
                        let hit = self
                            .call_value(f.clone(), vec![list[i].clone()], env)?
                            .is_truthy();
                        if !hit {
                            break;
                        }
                        i += 1;
                    }
                    out.extend_from_slice(&list[i..]);
                }
                Ok(Value::List(out))
            }
            "intersect" | "union" | "difference" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // 집합 연산 — 결과는 첫 등장 순서 유지 + 중복 제거
                // (Value PartialEq: 숫자 i/f 혼합 동등 포함, unique와 동일).
                let xs = self.iter_to_vec(args[0].clone())?;
                let ys = self.iter_to_vec(args[1].clone())?;
                let mut out: Vec<Value> = Vec::new();
                match name {
                    "intersect" => {
                        for x in xs {
                            if ys.contains(&x) && !out.contains(&x) {
                                out.push(x);
                            }
                        }
                    }
                    "union" => {
                        for x in xs.into_iter().chain(ys) {
                            if !out.contains(&x) {
                                out.push(x);
                            }
                        }
                    }
                    _ => {
                        for x in xs {
                            if !ys.contains(&x) && !out.contains(&x) {
                                out.push(x);
                            }
                        }
                    }
                }
                Ok(Value::List(out))
            }
            "intersperse" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // intersperse(xs, sep) — 원소 사이에 sep를 끼운다.
                // [a,b,c] → [a,sep,b,sep,c]. 빈/단일 원소는 그대로.
                let list = self.iter_to_vec(args[0].clone())?;
                let sep = args[1].clone();
                let mut out = Vec::with_capacity(list.len() * 2);
                for (i, item) in list.into_iter().enumerate() {
                    if i > 0 {
                        out.push(sep.clone());
                    }
                    out.push(item);
                }
                Ok(Value::List(out))
            }
            "find_index" | "count_if" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // find_index(xs, pred) — 처음 pred가 참인 인덱스, 없으면 -1.
                // count_if(xs, pred) — pred가 참인 원소 수.
                let f = args[1].clone();
                let list = self.iter_to_vec(args[0].clone())?;
                if name == "find_index" {
                    for (i, item) in list.into_iter().enumerate() {
                        let hit = self.call_value(f.clone(), vec![item], env)?.is_truthy();
                        if hit {
                            return Ok(Value::Int(i as i64));
                        }
                    }
                    Ok(Value::Int(-1))
                } else {
                    let mut n = 0i64;
                    for item in list {
                        let hit = self.call_value(f.clone(), vec![item], env)?.is_truthy();
                        if hit {
                            n += 1;
                        }
                    }
                    Ok(Value::Int(n))
                }
            }
            "sort" => {
                // sort(xs[, cmp]) — 1인자는 기존 기본 정렬, 2인자는
                // 사용자 비교자(음수/0/양수 부호)를 사용한 안정 정렬.
                match args.len() {
                    1 => return Interpreter::builtin_sort(args.to_vec()),
                    2 => {}
                    n => {
                        return Err(RuntimeError::WrongArity {
                            expected: 1,
                            got: n,
                        })
                    }
                }
                let list = match &args[0] {
                    Value::List(l) => l.clone(),
                    other => {
                        return Err(RuntimeError::TypeMismatch {
                            expected: "list".to_string(),
                            found: other.type_name().to_string(),
                        })
                    }
                };
                self.sort_with_comparator(list, args[1].clone(), env)
            }
            "min_by" | "max_by" | "sort_by" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // 키 함수 f(원소) → 비교 키. 키 비교 규칙은 sort와 동일
                // (동종 int/num/str/char만 — 혼합·NaN은 sort와 같은
                // 의미론). min_by/max_by는 첫 등장 원소가 동률 우선.
                let f = args[1].clone();
                let list = self.iter_to_vec(args[0].clone())?;
                let mut keys = Vec::with_capacity(list.len());
                for item in &list {
                    keys.push(self.call_value(f.clone(), vec![item.clone()], env)?);
                }
                let mode = Interpreter::sort_key_mode(&keys)?;
                if name == "sort_by" {
                    // 안정 정렬 — Rust sort_by가 안정이라 동률 키는
                    // 원래 순서를 유지한다.
                    let mut pairs: Vec<(Value, Value)> = keys.into_iter().zip(list).collect();
                    pairs.sort_by(|a, b| Interpreter::cmp_sort_keys(&a.0, &b.0, mode));
                    return Ok(Value::List(pairs.into_iter().map(|(_, v)| v).collect()));
                }
                if list.is_empty() {
                    return Err(RuntimeError::Other(format!("{name} on empty list")));
                }
                let want_max = name == "max_by";
                let mut best = 0usize;
                for i in 1..keys.len() {
                    let ord = Interpreter::cmp_sort_keys(&keys[i], &keys[best], mode);
                    let take = if want_max {
                        ord == std::cmp::Ordering::Greater
                    } else {
                        ord == std::cmp::Ordering::Less
                    };
                    if take {
                        best = i;
                    }
                }
                Ok(list[best].clone())
            }
            "scan" => {
                if args.len() != 3 {
                    return Err(RuntimeError::WrongArity {
                        expected: 3,
                        got: args.len(),
                    });
                }
                // scan(xs, f, init) — reduce와 같은 인자 순서.
                // 각 단계의 누적값을 모은 리스트를 반환(초기값은 미포함).
                // 빈 리스트는 빈 결과.
                let f = args[1].clone();
                let mut acc = args[2].clone();
                let list = self.iter_to_vec(args[0].clone())?;
                let mut out = Vec::with_capacity(list.len());
                for item in list {
                    acc = self.call_value(f.clone(), vec![acc, item], env)?;
                    out.push(acc.clone());
                }
                Ok(Value::List(out))
            }
            "detect" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // detect(xs, pred) — 처음 pred가 참인 원소를 Some으로,
                // 없으면 None(Option). find_index의 원소 버전 —
                // 문자열 find와 이름 충돌을 피해 detect로 명명.
                let f = args[1].clone();
                let list = self.iter_to_vec(args[0].clone())?;
                for item in list {
                    let hit = self
                        .call_value(f.clone(), vec![item.clone()], env)?
                        .is_truthy();
                    if hit {
                        return Ok(Value::Option(Some(Box::new(item))));
                    }
                }
                Ok(Value::Option(None))
            }
            "windows" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // windows(xs, n) — 길이 n의 연속 부분 리스트(스트라이드 1).
                // n<1 오류, n>len이면 빈 리스트.
                let n = args[1].to_int()?;
                if n < 1 {
                    return Err(RuntimeError::Other(
                        "window size must be positive".to_string(),
                    ));
                }
                let list = self.iter_to_vec(args[0].clone())?;
                let w = n as usize;
                if w > list.len() {
                    return Ok(Value::List(Vec::new()));
                }
                Ok(Value::List(
                    list.windows(w).map(|s| Value::List(s.to_vec())).collect(),
                ))
            }
            "rotate" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // rotate(xs, n) — 왼쪽으로 n칸 회전(음수는 오른쪽).
                // n은 to_int 도메인, len==0이면 그대로.
                let n = args[1].to_int()?;
                let list = self.iter_to_vec(args[0].clone())?;
                let len = list.len();
                if len == 0 {
                    return Ok(Value::List(list));
                }
                let k = n.rem_euclid(len as i64) as usize;
                let mut out = Vec::with_capacity(len);
                out.extend_from_slice(&list[k..]);
                out.extend_from_slice(&list[..k]);
                Ok(Value::List(out))
            }
            "minimum" | "maximum" => {
                if args.len() != 1 {
                    return Err(RuntimeError::WrongArity {
                        expected: 1,
                        got: args.len(),
                    });
                }
                // minimum/maximum(xs) — 원소 자체의 자연 순서 최솟값/최댓값.
                // 비교 규칙은 sort와 동일(동종 int/num/str/char).
                // 동률은 첫 등장 원소. 빈 리스트는 오류.
                let list = self.iter_to_vec(args[0].clone())?;
                if list.is_empty() {
                    return Err(RuntimeError::Other(format!("{name} on empty list")));
                }
                let mode = Interpreter::sort_key_mode(&list)?;
                let want_max = name == "maximum";
                let mut best = 0usize;
                for i in 1..list.len() {
                    let ord = Interpreter::cmp_sort_keys(&list[i], &list[best], mode);
                    let take = if want_max {
                        ord == std::cmp::Ordering::Greater
                    } else {
                        ord == std::cmp::Ordering::Less
                    };
                    if take {
                        best = i;
                    }
                }
                Ok(list[best].clone())
            }
            "group_by" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // group_by(xs, f) — f(elem)을 키로 원소를 그룹핑한 맵.
                // 키는 맵 리터럴과 동일 규칙으로 문자열화하고 첫 등장
                // 순서를 보존한다(IndexMap). 값은 원소 리스트.
                let f = args[1].clone();
                let list = self.iter_to_vec(args[0].clone())?;
                let mut groups: indexmap::IndexMap<String, Vec<Value>> = indexmap::IndexMap::new();
                for item in list {
                    let key = self.call_value(f.clone(), vec![item.clone()], env)?;
                    let key_str = match key {
                        Value::String(s) => s,
                        Value::Int(i) => i.to_string(),
                        Value::Float(fl) => fl.to_string(),
                        Value::Bool(b) => b.to_string(),
                        Value::Char(c) => c.to_string(),
                        other => other.display_in(self.symbols),
                    };
                    groups.entry(key_str).or_default().push(item);
                }
                Ok(Value::Map(
                    groups
                        .into_iter()
                        .map(|(k, v)| (k, Value::List(v)))
                        .collect(),
                ))
            }
            "partition_if" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // partition_if(xs, pred) — (pred가 참인 원소들, 나머지)
                // 튜플. 각 버킷은 원래 순서를 보존한다.
                let f = args[1].clone();
                let list = self.iter_to_vec(args[0].clone())?;
                let mut yes = Vec::new();
                let mut no = Vec::new();
                for item in list {
                    let hit = self
                        .call_value(f.clone(), vec![item.clone()], env)?
                        .is_truthy();
                    if hit {
                        yes.push(item);
                    } else {
                        no.push(item);
                    }
                }
                Ok(Value::Tuple(vec![Value::List(yes), Value::List(no)]))
            }
            "chunks_exact" => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                // chunks_exact(xs, n) — 길이 n 청크 리스트. 나머지
                // 원소는 버린다(Rust chunks_exact 의미론). n<1 오류,
                // len<n이면 빈 리스트.
                let n = args[1].to_int()?;
                if n < 1 {
                    return Err(RuntimeError::Other(
                        "chunk size must be positive".to_string(),
                    ));
                }
                let list = self.iter_to_vec(args[0].clone())?;
                let w = n as usize;
                if w > list.len() {
                    return Ok(Value::List(Vec::new()));
                }
                Ok(Value::List(
                    list.chunks_exact(w)
                        .map(|s| Value::List(s.to_vec()))
                        .collect(),
                ))
            }
            _ => unreachable!("guarded by caller"),
        }
    }

    /// Path 수신자의 변형 메서드 — 원본을 갱신하고 재기록한다(인덱스 대입과
    /// 동일 규칙). 메서드가 변형 계열이 아니면 None(일반 디스패치로 폴백).
    fn try_mutating_method(
        &self,
        target: co_symbol::SymbolId,
        method: &str,
        args: &[Box<Expr>],
        env: &mut Environment,
    ) -> Result<Option<Value>, RuntimeError> {
        let container = match env.get(&target) {
            Some(c) => c,
            None => return Ok(None),
        };
        match (method, container) {
            ("push", Value::List(mut l)) | ("append", Value::List(mut l)) => {
                for a in args {
                    l.push(self.eval_expr(a, env)?);
                }
                env.assign(target, Value::List(l))?;
                Ok(Some(Value::Unit))
            }
            ("pop", Value::List(mut l)) => {
                if !args.is_empty() {
                    return Err(RuntimeError::WrongArity {
                        expected: 0,
                        got: args.len(),
                    });
                }
                let popped = l
                    .pop()
                    .ok_or(RuntimeError::IndexOutOfBounds { index: -1, size: 0 })?;
                env.assign(target, Value::List(l))?;
                Ok(Some(popped))
            }
            ("remove", Value::Map(mut m)) => {
                let k = match args.first() {
                    Some(e) => self.expr_display_key(e, env)?,
                    None => {
                        return Err(RuntimeError::WrongArity {
                            expected: 1,
                            got: args.len(),
                        })
                    }
                };
                // shift_remove — 삽입 순서를 보존하는 제거(deprecated
                // remove와 동일 의미, IndexMap 권장 API).
                let removed = m.shift_remove(&k).unwrap_or(Value::Unit);
                env.assign(target, Value::Map(m))?;
                Ok(Some(removed))
            }
            ("insert", Value::Map(mut m)) => {
                if args.len() != 2 {
                    return Err(RuntimeError::WrongArity {
                        expected: 2,
                        got: args.len(),
                    });
                }
                let k = self.expr_display_key(&args[0], env)?;
                let v = self.eval_expr(&args[1], env)?;
                m.insert(k, v);
                env.assign(target, Value::Map(m))?;
                Ok(Some(Value::Unit))
            }
            _ => Ok(None),
        }
    }

    /// 키 인자를 맵 키 문자열로 정규화 — 리터럴/식을 평가해 display 형식으로
    /// (인터프리터 맵 키 규칙과 동일).
    fn expr_display_key(&self, e: &Expr, env: &mut Environment) -> Result<String, RuntimeError> {
        Ok(self.eval_expr(e, env)?.display_in(self.symbols))
    }

    fn eval_match(
        &self,
        arms: &[co_ast::MatchArm],
        val: Value,
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        for arm in arms {
            env.push_scope();
            let matched = self.match_pattern(&arm.pattern, &val, env);
            match matched {
                Ok(false) => {
                    env.pop_scope();
                    continue;
                }
                Err(error) => {
                    env.pop_scope();
                    return Err(error);
                }
                Ok(true) => {}
            }
            if let Some(guard) = &arm.guard {
                match self.eval_expr(guard, env) {
                    Ok(g) if g.is_truthy() => {}
                    Ok(_) => {
                        env.pop_scope();
                        continue;
                    }
                    Err(error) => {
                        env.pop_scope();
                        return Err(error);
                    }
                }
            }
            let result = self.eval_expr(&arm.body, env);
            env.pop_scope();
            return result;
        }
        Err(RuntimeError::NonExhaustiveMatch)
    }

    fn match_pattern(
        &self,
        pat: &Pat,
        val: &Value,
        env: &mut Environment,
    ) -> Result<bool, RuntimeError> {
        match pat {
            Pat::Wild => Ok(true),
            Pat::Lit(e) => {
                let lit_val = self.eval_expr(e, env)?;
                Ok(lit_val == *val)
            }
            Pat::Ident { name, inner } => {
                // Built-in unit variants (None, Ok, Err with no parens)
                // are registered as EnumConstructor in the environment.
                // A pattern `None` should match an Option::None value, not
                // bind it as a variable.  Look up the name first — if it
                // resolves to a zero-arity EnumConstructor, treat it as a
                // variant pattern instead of a binding.
                if inner.is_none() {
                    if let Some(env_val) = env.get(name) {
                        let n = self.symbols.resolve(*name);
                        if let Value::EnumConstructor { arity: 0, .. } = env_val {
                            // Match against Value::Option and Value::Result
                            if n == "None" {
                                return Ok(matches!(val, Value::Option(None)));
                            }
                            // Match against Value::EnumVariant (user-defined enums)
                            if let Value::EnumVariant {
                                variant_name: vv, ..
                            } = val
                            {
                                return Ok(*name == *vv);
                            }
                            return Ok(false);
                        }
                    }
                }
                if let Some(inner_pat) = inner {
                    if self.match_pattern(inner_pat, val, env)? {
                        env.insert(*name, val.clone());
                        return Ok(true);
                    }
                    return Ok(false);
                }
                env.insert(*name, val.clone());
                Ok(true)
            }
            Pat::Tuple(pats) => {
                if let Value::Tuple(items) = val {
                    if items.len() != pats.len() {
                        return Ok(false);
                    }
                    for (p, v) in pats.iter().zip(items.iter()) {
                        if !self.match_pattern(p, v, env)? {
                            return Ok(false);
                        }
                    }
                    return Ok(true);
                }
                Ok(false)
            }
            Pat::TupleStruct { path, fields } => {
                let variant_name_str = self.symbols.resolve(*path);
                // Built-in Option/Result matching: Some(v) against Option<T>
                // — 값이 Option/Result가 아니면 사용자 enum의 동명 변형
                // 매칭으로 폴백한다(VM/LLVM은 변형명만으로 비교).
                if variant_name_str == "Some" {
                    if let Value::Option(Some(inner)) = val {
                        if fields.len() == 1 {
                            return self.match_pattern(&fields[0], inner, env);
                        }
                        return Ok(false);
                    }
                }
                // Built-in Result matching: Ok(v) against Result<T, E>
                if variant_name_str == "Ok" {
                    if let Value::Result(Ok(inner)) = val {
                        if fields.len() == 1 {
                            return self.match_pattern(&fields[0], inner, env);
                        }
                        return Ok(false);
                    }
                }
                // Built-in Result matching: Err(e) against Result<T, E>
                if variant_name_str == "Err" {
                    if let Value::Result(Err(inner)) = val {
                        if fields.len() == 1 {
                            return self.match_pattern(&fields[0], inner, env);
                        }
                        return Ok(false);
                    }
                }
                // enum 변형 매칭: Color::Rgb(r, g, b) 패턴
                if let Value::EnumVariant {
                    variant_name,
                    fields: variant_fields,
                    ..
                } = val
                {
                    if *path == *variant_name {
                        if variant_fields.len() != fields.len() {
                            return Ok(false);
                        }
                        for (p, v) in fields.iter().zip(variant_fields.iter()) {
                            if !self.match_pattern(p, v, env)? {
                                return Ok(false);
                            }
                        }
                        return Ok(true);
                    }
                }
                // 일반 튜플 매칭으로 폴백
                if let Value::Tuple(items) = val {
                    if items.len() != fields.len() {
                        return Ok(false);
                    }
                    for (p, v) in fields.iter().zip(items.iter()) {
                        if !self.match_pattern(p, v, env)? {
                            return Ok(false);
                        }
                    }
                    return Ok(true);
                }
                Ok(false)
            }
            Pat::Range { lo, hi, inclusive } => {
                let lo_v = self.eval_expr(lo, env)?;
                let hi_v = self.eval_expr(hi, env)?;
                let vi = val.to_int()?;
                let lo_i = lo_v.to_int()?;
                let hi_i = hi_v.to_int()?;
                Ok(vi >= lo_i && if *inclusive { vi <= hi_i } else { vi < hi_i })
            }
            Pat::Or(pats) => {
                for p in pats {
                    if self.match_pattern(p, val, env)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            Pat::Rest => Ok(true),
        }
    }

    /// `await` 대상 처리 — Task면 완료까지 구동하고, Task가 아닌 값은
    /// eager 의미론으로 즉시 반환한다(내부 제어식의 await 호환).
    pub fn await_value(&self, v: Value, env: &mut Environment) -> Result<Value, RuntimeError> {
        match v {
            Value::Task(t) => self.await_task(&t, env),
            Value::ChanWait(ch) => self.await_channel(&ch, env),
            other => Ok(other),
        }
    }

    /// 채널이 준비될 때까지 round-robin으로 다른 태스크를 구동한다 —
    /// `await recv(ch)`의 비세그먼트 경로(동기 fn 내부 await·for-in
    /// 채널 순회 공용). 준비 판정은 poll_task_step의 Chan 게이트와
    /// 동일하다: 큐 선두 pop, 닫힘+빈 큐면 `Closed`.
    fn chan_recv_blocking(
        &self,
        ch: &crate::value::ChannelHandle,
        env: &mut Environment,
    ) -> Result<ChanRecv, RuntimeError> {
        loop {
            {
                let mut c = ch.borrow_mut();
                if let Some(v) = c.queue.pop_front() {
                    return Ok(ChanRecv::Item(v));
                }
                if c.closed {
                    return Ok(ChanRecv::Closed);
                }
            }
            let Some(reg) = find_task_registry(env) else {
                return Err(RuntimeError::Other(
                    "task registry missing from environment".to_string(),
                ));
            };
            let tasks = reg.borrow().tasks.clone();
            let mut progressed = false;
            for t in &tasks {
                {
                    let inner = t.borrow();
                    if inner.result.is_some() || inner.in_poll {
                        continue;
                    }
                }
                if self.poll_task_step(t, env)? {
                    progressed = true;
                }
            }
            if !progressed {
                return Err(RuntimeError::Other(self.deadlock_report(&tasks)));
            }
        }
    }

    fn await_channel(
        &self,
        ch: &crate::value::ChannelHandle,
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        match self.chan_recv_blocking(ch, env)? {
            ChanRecv::Item(v) => Ok(v),
            ChanRecv::Closed => Ok(Value::Option(None)),
        }
    }

    /// 태스크를 완료까지 구동한다 — round-robin 스케줄러.
    ///
    /// 레지스트리의 모든 미완료 태스크를 한 바퀴씩 poll한다. 한 태스크가
    /// `waiting_on` 자식을 기다리는 동안 다른 runnable 태스크가 실행되므로
    /// await 체인이 아닌 독립 태스크들도 진짜로 인터리빙된다. `await`는
    /// "대상 태스크의 result가 나올 때까지 스케줄러를 돌리는" 것으로
    /// 구현된다 — 대상이 아니어도 다른 태스크는 공평하게 진행한다.
    pub fn await_task(
        &self,
        handle: &crate::value::TaskHandle,
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        self.schedule_until(handle, env)
    }

    /// 대상 태스크가 완료될 때까지 레지스트리 전체를 round-robin으로
    /// poll한다. 한 바퀴에 runnable 태스크가 하나도 없으면 데드락.
    fn schedule_until(
        &self,
        target: &crate::value::TaskHandle,
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        loop {
            if let Some(res) = target.borrow().result.clone() {
                return task_result_into(res);
            }
            let Some(reg) = find_task_registry(env) else {
                return Err(RuntimeError::Other(
                    "task registry missing from environment".to_string(),
                ));
            };
            // 스냅샷 — poll 중 생성된 태스크는 다음 바퀴에 편입된다.
            let tasks = reg.borrow().tasks.clone();
            let mut progressed = false;
            for t in &tasks {
                if target.borrow().result.is_some() {
                    break;
                }
                {
                    let inner = t.borrow();
                    if inner.result.is_some() || inner.in_poll {
                        continue;
                    }
                }
                if self.poll_task_step(t, env)? {
                    progressed = true;
                }
            }
            if target.borrow().result.is_some() {
                continue;
            }
            if !progressed {
                return Err(RuntimeError::Other(self.deadlock_report(&tasks)));
            }
        }
    }

    /// `select(tasks)` — 여러 태스크 중 먼저 완료된 것의 인덱스를 반환.
    /// schedule_until과 동일한 round-robin 스케줄링이지만 완료 조건이
    /// "타겟 목록 중 아무거나"다. 반환된 인덱스로 `await ts[i]`를 호출하면
    /// 그 태스크의 결과(에러 포함)를 얻는다 — select 자체는 인덱스만
    /// 돌려주므로 에러 전파는 await 경로가 담당한다.
    pub fn select_task(
        &self,
        targets: &[crate::value::TaskHandle],
        env: &mut Environment,
    ) -> Result<usize, RuntimeError> {
        if targets.is_empty() {
            return Err(RuntimeError::Other(
                "select expects a non-empty list of tasks".to_string(),
            ));
        }
        // 완료 판정 — 리스트 순서상 가장 앞선 완료 태스크.
        let first_done = |targets: &[crate::value::TaskHandle]| {
            targets.iter().position(|t| t.borrow().result.is_some())
        };
        loop {
            if let Some(i) = first_done(targets) {
                return Ok(i);
            }
            let Some(reg) = find_task_registry(env) else {
                return Err(RuntimeError::Other(
                    "task registry missing from environment".to_string(),
                ));
            };
            // 스냅샷 — poll 중 생성된 태스크는 다음 바퀴에 편입된다.
            let tasks = reg.borrow().tasks.clone();
            let mut progressed = false;
            for t in &tasks {
                if first_done(targets).is_some() {
                    break;
                }
                {
                    let inner = t.borrow();
                    if inner.result.is_some() || inner.in_poll {
                        continue;
                    }
                }
                if self.poll_task_step(t, env)? {
                    progressed = true;
                }
                // 태스크 스텝 직후마다 타겟 완료를 확인한다(await와 동일 —
                // 패스 단위가 아니라 스텝 단위 조기 반환).
                if first_done(targets).is_some() {
                    break;
                }
            }
            if first_done(targets).is_some() {
                continue;
            }
            if !progressed {
                return Err(RuntimeError::Other(self.deadlock_report(&tasks)));
            }
        }
    }

    /// 태스크 한 개의 poll 한 단계 — 최대 한 번의 cont 호출.
    /// `waiting_on` 자식이 미완료면 이번 턴은 건너뛴다(자식이 자기 턴에
    /// 진행). 반환값은 "이번에 실제로 poll이 실행됐는가".
    fn poll_task_step(
        &self,
        t: &crate::value::TaskHandle,
        env: &mut Environment,
    ) -> Result<bool, RuntimeError> {
        // 협조적 취소 — 대기 중이든 실행 준비 중이든 다음 poll 경계에서
        // 즉시 에러 결과로 종료한다(자식 태스크는 계속 실행된다).
        if t.borrow().cancelled {
            let mut inner = t.borrow_mut();
            inner.result = Some(crate::value::TaskResult::Err {
                message: "cancelled".to_string(),
                thrown: None,
            });
            inner.waiting_on = None;
            return Ok(true);
        }
        // 대기 대상 확인 → 태스크는 자식 결과 주입, 채널은 수신
        // 의미론(큐 선두 pop / 닫힘+빈 큐 → None)을 여기서 적용한다.
        let waiting = t.borrow().waiting_on.clone();
        if let Some(w) = waiting {
            match w {
                crate::value::WaitTarget::Task(wt) => {
                    let child_result = wt.borrow().result.clone();
                    match child_result {
                        None => return Ok(false), // 자식이 아직 실행 중 — 다음 턴에
                        Some(e @ crate::value::TaskResult::Err { .. }) => {
                            t.borrow_mut().result = Some(e);
                            t.borrow_mut().waiting_on = None;
                            return Ok(true);
                        }
                        Some(crate::value::TaskResult::Ok(v)) => {
                            let mut inner = t.borrow_mut();
                            inner.waiting_on = None;
                            if let Some(last) = inner.args.last_mut() {
                                *last = v;
                            }
                        }
                    }
                }
                crate::value::WaitTarget::Chan(ch) => {
                    // 채널 게이트 — 큐가 비어있고 열려있으면 대기 유지.
                    // 준비되면(값 도착 또는 닫힘) 수신을 여기서 수행해
                    // args 마지막 슬롯에 주입한다 — wake는 "게이트
                    // 통과"일 뿐이며 실제 pop은 이 지점에서 정확히
                    // 한 번 일어난다.
                    let received = {
                        let mut c = ch.borrow_mut();
                        if let Some(v) = c.queue.pop_front() {
                            Some(v)
                        } else if c.closed {
                            Some(Value::Option(None))
                        } else {
                            None
                        }
                    };
                    let Some(v) = received else {
                        return Ok(false); // 아직 빈 채널 — 다음 턴에
                    };
                    let mut inner = t.borrow_mut();
                    inner.waiting_on = None;
                    if let Some(last) = inner.args.last_mut() {
                        *last = v;
                    }
                }
            }
        }

        let (cont, args) = {
            let mut inner = t.borrow_mut();
            (inner.cont.take(), std::mem::take(&mut inner.args))
        };
        let Some(c) = cont else {
            // cont도 result도 없는 비정상 상태 — 명시적 오류로 기록.
            t.borrow_mut().result = Some(crate::value::TaskResult::Err {
                message: "task has no continuation and no result".to_string(),
                thrown: None,
            });
            return Ok(true);
        };
        t.borrow_mut().in_poll = true;
        let r = self.call_value(c, args, env);
        t.borrow_mut().in_poll = false;
        match r {
            Ok(Value::Suspend { on, cont, args }) => {
                let mut inner = t.borrow_mut();
                inner.waiting_on = Some(crate::value::WaitTarget::Task(on));
                inner.cont = Some(*cont);
                inner.args = args;
            }
            Ok(Value::SuspendChan { ch, cont, args }) => {
                let mut inner = t.borrow_mut();
                inner.waiting_on = Some(crate::value::WaitTarget::Chan(ch));
                inner.cont = Some(*cont);
                inner.args = args;
            }
            Ok(v) => {
                t.borrow_mut().result = Some(crate::value::TaskResult::Ok(v));
            }
            Err(e) => {
                t.borrow_mut().result = Some(task_error_into(e));
            }
        }
        Ok(true)
    }

    /// 데드락 시 wait-for 관계를 나열한다 — 어느 태스크가 누구를
    /// 기다리는지 보여 순환 의존을 바로 파악할 수 있게 한다.
    fn deadlock_report(&self, tasks: &[crate::value::TaskHandle]) -> String {
        let mut lines = vec!["deadlock: no runnable tasks — wait-for edges:".to_string()];
        for t in tasks {
            let (done, waiting) = {
                let i = t.borrow();
                (i.result.is_some(), i.waiting_on.clone())
            };
            if done {
                continue;
            }
            match waiting {
                Some(crate::value::WaitTarget::Task(w)) => lines.push(format!(
                    "  {} waits on {}",
                    self.task_label(t),
                    self.task_label(&w)
                )),
                Some(crate::value::WaitTarget::Chan(ch)) => lines.push(format!(
                    "  {} waits on channel#{}",
                    self.task_label(t),
                    ch.borrow().id
                )),
                None => lines.push(format!(
                    "  {} has no wait target (scheduler await or internal state)",
                    self.task_label(t)
                )),
            }
        }
        lines.join("\n")
    }

    /// 태스크 표시명 — `task#<id> '<cont 이름>'`. 완료 태스크는 `<done>`.
    fn task_label(&self, t: &crate::value::TaskHandle) -> String {
        let inner = t.borrow();
        if inner.result.is_some() {
            return format!("task#{} <done>", inner.id);
        }
        let raw = match inner.cont.as_ref() {
            Some(Value::Function { name: Some(n), .. }) => self.symbols.resolve(*n).to_string(),
            Some(Value::BuiltinFunction { name, .. }) => (*name).to_string(),
            Some(Value::Closure { .. }) => "closure".to_string(),
            _ => "task".to_string(),
        };
        format!("task#{} '{}'", inner.id, clean_segment_name(&raw))
    }

    /// 프로그램 종료 후 남은 태스크를 전부 drain한다 — await되지 않은
    /// (spawn된 것과 동일한) 태스크들이 여기서 실행된다. 첫 에러를 반환.
    pub fn drain_tasks(&self, env: &mut Environment) -> Result<(), RuntimeError> {
        let Some(reg) = find_task_registry(env) else {
            return Ok(());
        };
        let mut first_err: Option<String> = None;
        loop {
            let tasks = reg.borrow().tasks.clone();
            let mut pending = false;
            let mut progressed = false;
            for t in &tasks {
                {
                    let inner = t.borrow();
                    if inner.result.is_some() || inner.in_poll {
                        continue;
                    }
                }
                pending = true;
                if self.poll_task_step(t, env)? {
                    progressed = true;
                }
                if let Some(crate::value::TaskResult::Err { message, thrown }) =
                    t.borrow().result.clone()
                {
                    if first_err.is_none() {
                        // throw된 값은 ControlFlow::Throw로 보존되므로
                        // message(제어흐름 오류 문자열) 대신 실제 던져진
                        // 값을 보고한다 — bytecode VM의 drain과 동일 의미론.
                        first_err = Some(match thrown {
                            Some(tv) => {
                                format!("uncaught exception: {}", tv.display_in(self.symbols))
                            }
                            None => message,
                        });
                    }
                }
            }
            if !pending {
                break;
            }
            if !progressed {
                return Err(RuntimeError::Other(self.deadlock_report(&tasks)));
            }
        }
        match first_err {
            Some(m) => Err(RuntimeError::Other(format!("task failed: {m}"))),
            None => Ok(()),
        }
    }
}

/// 채널 블로킹 수신 결과 — for-in 채널 순회가 닫힘(`Closed`)과
/// 송신된 `None` 값(`Item(Option(None))`)을 구분할 수 있게 한다.
enum ChanRecv {
    Item(Value),
    Closed,
}

/// 전역 환경에서 TaskRegistry 값을 찾는다 — 등록은 환경당 정확히 한 개이며
/// 심볼 이름 조회 없이 변형 검사로 해결한다(Evaluator는 불변 심볼 테이블만
/// 가지므로 intern을 호출할 수 없다).
fn find_task_registry(
    env: &Environment,
) -> Option<std::rc::Rc<std::cell::RefCell<crate::value::TaskRegistry>>> {
    env.global.raw().values.values().find_map(|v| match v {
        Value::TaskRegistry(r) => Some(r.clone()),
        _ => None,
    })
}

/// `__co_async_<fn>_<n>` 세그먼트명을 원래 함수명으로 되돌린다 —
/// 데드락 진단 표시용.
fn clean_segment_name(n: &str) -> String {
    match n.strip_prefix("__co_async_") {
        Some(rest) => rest
            .trim_end_matches(|c: char| c.is_ascii_digit() || c == '_')
            .to_string(),
        None => n.to_string(),
    }
}

/// TaskResult → 호출자에게 반환할 Result. throw된 값은 ControlFlow::Throw로
/// 재표면화해 try/catch가 원본 값을 받게 한다.
fn task_result_into(res: crate::value::TaskResult) -> Result<Value, RuntimeError> {
    match res {
        crate::value::TaskResult::Ok(v) => Ok(v),
        crate::value::TaskResult::Err { message, thrown } => match thrown {
            Some(tv) => Err(RuntimeError::Control(ControlFlow::Throw(tv))),
            None => Err(RuntimeError::Other(format!("task failed: {message}"))),
        },
    }
}

/// poll 중 발생한 오류 → TaskResult. ControlFlow::Throw는 값을 보존한다.
fn task_error_into(e: RuntimeError) -> crate::value::TaskResult {
    let thrown = match &e {
        RuntimeError::Control(ControlFlow::Throw(tv)) => Some(tv.clone()),
        _ => None,
    };
    crate::value::TaskResult::Err {
        message: e.to_string(),
        thrown,
    }
}
