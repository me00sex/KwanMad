//! KO Lang Tree-walking Interpreter
//!
//! A production-ready interpreter for KO Lang that executes AST directly.

use ko_ast::{Expr, Program};
use ko_symbol::SymbolId;

pub mod control;
pub mod control_flow_check;
pub mod env;
pub mod error;
pub mod eval;
pub mod value;

pub use crate::control::ControlFlow;
pub use crate::env::{DebugHook, Environment};
pub use crate::error::RuntimeError;
pub use crate::eval::Evaluator;
pub use crate::value::Value;

#[derive(Default)]
pub struct Interpreter {
    symbols: ko_symbol::SymbolTable,
    /// (localized name, canonical builtin name) pairs, e.g.
    /// ("출력", "print") ??applied after builtins are registered.
    builtin_aliases: Vec<(String, String)>,
    /// Bare assignment declares undeclared variables (Python-style).
    auto_declare: bool,
}

impl Interpreter {
    pub fn new() -> Self {
        Self {
            symbols: ko_symbol::SymbolTable::new(),
            builtin_aliases: Vec::new(),
            auto_declare: false,
        }
    }

    /// Create an interpreter that shares the parser's symbol table, so AST
    /// SymbolIds resolve to the same names at runtime.
    pub fn with_symbols(symbols: ko_symbol::SymbolTable) -> Self {
        Self {
            symbols,
            builtin_aliases: Vec::new(),
            auto_declare: false,
        }
    }

    /// Register a localized name that resolves to an existing builtin,
    /// e.g. Korean `출력` ??canonical `print`.
    pub fn add_builtin_alias(&mut self, localized: &str, canonical: &str) {
        self.builtin_aliases
            .push((localized.to_string(), canonical.to_string()));
    }

    /// Allow assignment (`x = v`) to declare a new binding when the name is
    /// not yet defined ??Python-style profiles use bare assignment for
    /// first declaration.
    pub fn set_auto_declare(&mut self, on: bool) {
        self.auto_declare = on;
    }

    pub fn symbols(&self) -> &ko_symbol::SymbolTable {
        &self.symbols
    }

    pub fn symbols_mut(&mut self) -> &mut ko_symbol::SymbolTable {
        &mut self.symbols
    }

    pub fn run(&mut self, program: &Program) -> Result<Value, RuntimeError> {
        let mut env = self.create_environment();
        self.exec_program(program, &mut env)?;

        // Entry point candidates, matching the LLVM backend
        // (main / 메인 / メイン).
        const ENTRY_NAMES: [&str; 3] = ["main", "메인", "メイン"];
        for entry in ENTRY_NAMES {
            let main_name = self.symbols.intern(entry);
            if let Some(value) = env.get(&main_name) {
                if let Value::Function {
                    params,
                    body,
                    is_async,
                    ..
                } = &value
                {
                    if params.is_empty() {
                        let body_clone = body.clone();
                        let is_async = *is_async;
                        drop(value);
                        let evaluator =
                            Evaluator::with_auto_declare(&self.symbols, self.auto_declare);
                        // async main은 call_value 경유로 Task를 만들어
                        // await_task로 구동한다 — 본문 직접 평가는
                        // Suspend 마커를 값으로 흘려보내기 때문.
                        if is_async {
                            let outcome = match evaluator.call_value(
                                Value::Function {
                                    name: None,
                                    params: vec![],
                                    body: body_clone,
                                    captured_env: None,
                                    is_async: true,
                                },
                                vec![],
                                &mut env,
                            ) {
                                Ok(Value::Task(t)) => evaluator.await_task(&t, &mut env),
                                other => other,
                            };
                            // await되지 않은 태스크도 종료 전 drain —
                            // round-robin으로 남은 작업을 전부 실행한다.
                            if outcome.is_ok() {
                                evaluator.drain_tasks(&mut env)?;
                            }
                            return outcome;
                        }
                        let result = evaluator.eval_expr(&body_clone, &mut env);
                        // 엔트리 본문의 return도 함수 경계와 동일하게 회수
                        //한다 — 이전 flow_to_value 무음 접기가 사라진 뒤
                        // 정상 종료 프로그램이 전부 오류로 빠지는 것을 막음.
                        let outcome = match result {
                            Ok(Value::Task(t)) => evaluator.await_task(&t, &mut env),
                            Ok(v) => Ok(v),
                            Err(RuntimeError::Control(ControlFlow::Return(Some(v)))) => Ok(v),
                            Err(RuntimeError::Control(ControlFlow::Return(None))) => {
                                Ok(Value::Unit)
                            }
                            // 최상위까지 도달한 throw(직접 throw 또는 catch
                            // 패턴 불일치 재전파)는 uncaught thrown value로 표면화.
                            Err(RuntimeError::Control(ControlFlow::Throw(tv))) => {
                                Err(RuntimeError::ThrownError(tv.display_in(&self.symbols)))
                            }
                            Err(e) => Err(e),
                        };
                        if outcome.is_ok() {
                            evaluator.drain_tasks(&mut env)?;
                        }
                        return outcome;
                    }
                }
            }
        }

        Ok(Value::Unit)
    }

    /// Create an environment with builtins (and localized aliases) registered.
    pub fn create_environment(&mut self) -> Environment {
        let mut env = Environment::new();
        self.register_builtins(&mut env);
        env
    }

    /// Execute top-level items (function/const registration) without
    /// invoking any entry point. Used by the REPL and `ko test`.
    pub fn exec_program(
        &mut self,
        program: &Program,
        env: &mut Environment,
    ) -> Result<(), RuntimeError> {
        // async fn이 있으면 세그먼트 체인으로 desugar한다(없으면 clone 비용만).
        let desugared = ko_ast::async_desugar::desugar_program(program, &mut self.symbols);
        // break/continue가 루프 없이 함수 경계를 넘는지 정적 검사 —
        // VM/LLVM의 컴파일 타임 거부와 동등하게 실행 전에 실패시킨다.
        control_flow_check::validate_program(&desugared)?;
        // trait를 먼저 실행 — 디폴트 메서드 테이블이 채워진 뒤 impl이
        // 합성할 수 있도록 선언 순서와 무관하게 한다.
        for item in &desugared.items {
            if matches!(item, ko_ast::Item::Trait(_)) {
                self.exec_item(item, env)?;
            }
        }
        // 함수/enum/impl 등 비평가 아이템을 전역보다 먼저 등록 —
        // `static H = later_fn()`처럼 전역 초기화가 뒤에 선언된 함수를
        // 참조하는 프로그램이 VM/LLVM에서는 동작하므로 동일하게 한다.
        // const/static은 원본 순서를 유지해 전방 전역 참조는 계속 거부.
        for item in &desugared.items {
            if matches!(item, ko_ast::Item::Const(_) | ko_ast::Item::Static(_)) {
                continue;
            }
            if matches!(item, ko_ast::Item::Trait(_)) {
                continue;
            }
            self.exec_item(item, env)?;
        }
        for item in &desugared.items {
            if matches!(item, ko_ast::Item::Const(_) | ko_ast::Item::Static(_)) {
                self.exec_item(item, env)?;
            }
        }
        Ok(())
    }

    /// Evaluate a bare expression in the given environment.
    pub fn eval_expr(
        &mut self,
        expr: &ko_ast::Expr,
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        let evaluator = Evaluator::with_auto_declare(&self.symbols, self.auto_declare);
        evaluator.eval_expr(expr, env)
    }

    /// Execute a single statement (REPL-style). `let`/`val` bindings persist
    /// in the given environment.
    pub fn exec_stmt(
        &mut self,
        stmt: &ko_ast::Stmt,
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        let evaluator = Evaluator::with_auto_declare(&self.symbols, self.auto_declare);
        match evaluator.eval_stmt(stmt, env)? {
            ControlFlow::Return(v) => Ok(v.unwrap_or(Value::Unit)),
            _ => Ok(Value::Unit),
        }
    }

    /// Call a zero-argument function previously registered in `env`.
    pub fn call_entry(&mut self, name: &str, env: &mut Environment) -> Result<Value, RuntimeError> {
        let entry_name = self.symbols.intern(name);
        if let Some(value) = env.get(&entry_name) {
            if let Value::Function { params, body, .. } = &value {
                if params.is_empty() {
                    let body_clone = body.clone();
                    drop(value);
                    let evaluator = Evaluator::with_auto_declare(&self.symbols, self.auto_declare);
                    // 엔트리 본문 return 회수 — run() 경로와 동일(C2).
                    return match evaluator.eval_expr(&body_clone, env) {
                        Ok(v) => Ok(v),
                        Err(RuntimeError::Control(ControlFlow::Return(Some(v)))) => Ok(v),
                        Err(RuntimeError::Control(ControlFlow::Return(None))) => Ok(Value::Unit),
                        // throw는 ControlFlow::Throw로 표면화 — eval 경계의
                        // ThrownError 변환과 동일하게 display 문자열로 담는다.
                        Err(RuntimeError::Control(ControlFlow::Throw(v))) => {
                            Err(RuntimeError::ThrownError(v.display_in(&self.symbols)))
                        }
                        Err(e) => Err(e),
                    };
                }
                return Err(RuntimeError::Other(format!(
                    "'{}' takes parameters; tests must be zero-arg",
                    name
                )));
            }
        }
        Err(RuntimeError::Other(format!(
            "function '{}' not found",
            name
        )))
    }

    fn exec_item(&self, item: &ko_ast::Item, env: &mut Environment) -> Result<(), RuntimeError> {
        use ko_ast::Item;
        match item {
            Item::Function(f) => {
                let name = f.name;
                let params: Vec<SymbolId> = f.params.iter().map(|p| p.name).collect();
                let body_expr = Expr::Block(f.body.clone());
                let func = Value::Function {
                    name: Some(name),
                    params,
                    body: Box::new(body_expr),
                    captured_env: None,
                    is_async: f.is_async,
                };
                env.insert(name, func);
            }
            Item::Const(c) => {
                let evaluator = Evaluator::with_auto_declare(&self.symbols, self.auto_declare);
                let value = evaluator.eval_expr(&c.value, env)?;
                env.insert(c.name, value);
            }
            Item::Static(s) => {
                if let Some(ref value) = s.value {
                    let evaluator = Evaluator::with_auto_declare(&self.symbols, self.auto_declare);
                    let value = evaluator.eval_expr(value, env)?;
                    env.insert(s.name, value);
                } else {
                    env.insert(s.name, Value::Unit);
                }
            }
            Item::Enum(e) => {
                // 열거형 타입을 맵으로 등록한다: Color = { Green: ctor, Red: ctor, ... }
                //这样 Color::Green은 eval_path의 두 세그먼트 경로로 해결된다.
                let mut variant_map = indexmap::IndexMap::new();
                for variant in &e.variants {
                    let ctor = Value::EnumConstructor {
                        type_name: e.name,
                        variant_name: variant.name,
                        arity: variant.fields.len(),
                    };
                    let key = self.symbols.resolve(variant.name).to_string();
                    variant_map.insert(key, ctor);
                }
                env.insert(e.name, Value::Map(variant_map));
            }
            // Item::Struct는 런타임 등록이 필요 없다 — 구조체 리터럴이
            // 이름·필드를 모두 갖고 있어 StructLiteral 평가 시 바로 만들어
            // 진다(선언 검사는 typecheck 몫).
            Item::Trait(t) => {
                // 디폴트 메서드 바디가 있는 trait 함수만 등록 —
                // 시그니처 전용은 impl이 반드시 제공해야 하므로 제외.
                let tname = self.symbols.resolve(t.name).to_string();
                let mut defs = Vec::new();
                for ti in &t.items {
                    if let ko_ast::TraitItem::Function { name, sig } = ti {
                        if sig.body.stmts.is_empty() {
                            continue;
                        }
                        let params: Vec<SymbolId> = sig.params.iter().map(|p| p.name).collect();
                        defs.push((
                            self.symbols.resolve(*name).to_string(),
                            Value::Function {
                                name: Some(*name),
                                params,
                                body: Box::new(Expr::Block(sig.body.clone())),
                                captured_env: None,
                                is_async: sig.is_async,
                            },
                        ));
                    }
                }
                env.insert_trait_defaults(tname, defs);
            }
            Item::Impl(i) => {
                // 사용자 정의 메서드 — (타입명, 메서드명) 키로 등록해
                // lookup_method의 폴백 디스패치가 찾을 수 있게 한다.
                // `self`는 첫 파라미터로 일반 바인딩된다.
                let type_name = self.symbols.resolve(i.type_name).to_string();
                for m in &i.items {
                    if let Item::Function(f) = m {
                        let params: Vec<SymbolId> = f.params.iter().map(|p| p.name).collect();
                        let func = Value::Function {
                            name: Some(f.name),
                            params,
                            body: Box::new(Expr::Block(f.body.clone())),
                            captured_env: None,
                            is_async: f.is_async,
                        };
                        let method = self.symbols.resolve(f.name).to_string();
                        env.insert_method(type_name.clone(), method, func);
                    }
                }
                // trait impl의 디폴트 메서드 합성 — impl이 제공하지 않은
                // 디폴트를 (타입명, 메서드명)으로 등록해 기존 디스패치가
                // 찾게 한다(HIR lower_impl의 합성과 동일 규약).
                if let Some(tn) = i.trait_name {
                    let tname = self.symbols.resolve(tn).to_string();
                    if let Some(defs) = env.get_trait_defaults(&tname) {
                        for (mname, func) in defs {
                            let overridden = i.items.iter().any(|it| {
                                matches!(it, Item::Function(f2)
                                    if self.symbols.resolve(f2.name).to_string() == mname)
                            });
                            if !overridden {
                                env.insert_method(type_name.clone(), mname, func);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn register_builtins(&mut self, env: &mut Environment) {
        let b = |name, arity, func| Value::BuiltinFunction { name, arity, func };
        env.insert_builtin(
            self.symbols.intern("print"),
            b("print", 1, Self::builtin_print),
        );
        env.insert_builtin(
            self.symbols.intern("println"),
            b("println", 1, Self::builtin_println),
        );
        env.insert_builtin(
            self.symbols.intern("input"),
            b("input", 0, Self::builtin_input),
        );
        env.insert_builtin(self.symbols.intern("len"), b("len", 1, Self::builtin_len));
        env.insert_builtin(
            self.symbols.intern("range"),
            b("range", 2, Self::builtin_range),
        );
        env.insert_builtin(self.symbols.intern("int"), b("int", 1, Self::builtin_int));
        env.insert_builtin(
            self.symbols.intern("float"),
            b("float", 1, Self::builtin_float),
        );
        env.insert_builtin(self.symbols.intern("str"), b("str", 1, Self::builtin_str));
        env.insert_builtin(
            self.symbols.intern("bool"),
            b("bool", 1, Self::builtin_bool),
        );
        env.insert_builtin(self.symbols.intern("abs"), b("abs", 1, Self::builtin_abs));
        env.insert_builtin(self.symbols.intern("min"), b("min", 2, Self::builtin_min));
        env.insert_builtin(self.symbols.intern("max"), b("max", 2, Self::builtin_max));
        env.insert_builtin(
            self.symbols.intern("sqrt"),
            b("sqrt", 1, Self::builtin_sqrt),
        );
        env.insert_builtin(self.symbols.intern("pow"), b("pow", 2, Self::builtin_pow));
        env.insert_builtin(
            self.symbols.intern("char"),
            b("char", 1, Self::builtin_char),
        );
        env.insert_builtin(
            self.symbols.intern("push"),
            b("push", 2, Self::builtin_push),
        );
        env.insert_builtin(self.symbols.intern("pop"), b("pop", 1, Self::builtin_pop));
        env.insert_builtin(self.symbols.intern("get"), b("get", 2, Self::builtin_get));
        env.insert_builtin(
            self.symbols.intern("contains"),
            b("contains", 2, Self::builtin_contains),
        );
        env.insert_builtin(
            self.symbols.intern("assert"),
            b("assert", 1, Self::builtin_assert),
        );
        // UDL [functions]가 선언하는 컬렉션 빌트인 실구현(P2 stdlib) —
        // 이전에는 프로파일이 split/join/sort/...을 정식 빌트인으로
        // 선언했지만 인터프리터에 구현이 없어 UndefinedVariable이 났다(C9).
        env.insert_builtin(
            self.symbols.intern("split"),
            b("split", 2, Self::builtin_split),
        );
        env.insert_builtin(
            self.symbols.intern("join"),
            b("join", 2, Self::builtin_join),
        );
        env.insert_builtin(
            self.symbols.intern("sort"),
            b("sort", 1, Self::builtin_sort),
        );
        env.insert_builtin(
            self.symbols.intern("reverse"),
            b("reverse", 1, Self::builtin_reverse),
        );
        env.insert_builtin(
            self.symbols.intern("append"),
            b("append", 2, Self::builtin_append),
        );
        // map/filter/reduce는 env가 필요한 상위함수 — Call 경로에서
        // 가로채므로 여기서는 이름 해석용 자리만 만든다(호출되면
        // try_higher_order_builtin이 먼저 처리된다).
        env.insert_builtin(
            self.symbols.intern("map"),
            b("map", 2, Self::builtin_needs_env),
        );
        env.insert_builtin(
            self.symbols.intern("filter"),
            b("filter", 2, Self::builtin_needs_env),
        );
        env.insert_builtin(
            self.symbols.intern("reduce"),
            b("reduce", 3, Self::builtin_needs_env),
        );
        // spawn은 가변 인자 — arity는 호출부에서 검사한다.
        env.insert_builtin(
            self.symbols.intern("spawn"),
            b("spawn", 1, Self::builtin_needs_env),
        );
        env.insert_builtin(
            self.symbols.intern("cancel"),
            b("cancel", 1, Self::builtin_needs_env),
        );
        env.insert_builtin(
            self.symbols.intern("is_done"),
            b("is_done", 1, Self::builtin_needs_env),
        );
        env.insert_builtin(
            self.symbols.intern("select"),
            b("select", 1, Self::builtin_needs_env),
        );
        // async 태스크 프로토콜 — desugar된 코드만 참조한다.
        env.insert_builtin(
            self.symbols.intern("__ko_istask"),
            b("__ko_istask", 1, Self::builtin_istask),
        );
        env.insert_builtin(
            self.symbols.intern("__ko_suspend"),
            b("__ko_suspend", 3, Self::builtin_suspend),
        );
        // 전역 태스크 레지스트리 — await 스케줄러가 순회한다.
        env.insert_builtin(
            self.symbols.intern("__ko_task_registry"),
            Value::TaskRegistry(std::rc::Rc::new(std::cell::RefCell::new(
                crate::value::TaskRegistry::default(),
            ))),
        );
        // 채널 빌트인 — unbounded MPMC, recv만 블록(설계 §7.2).
        env.insert_builtin(
            self.symbols.intern("channel"),
            b("channel", 0, Self::builtin_channel),
        );
        env.insert_builtin(
            self.symbols.intern("send"),
            b("send", 2, Self::builtin_send),
        );
        env.insert_builtin(
            self.symbols.intern("recv"),
            b("recv", 1, Self::builtin_recv),
        );
        env.insert_builtin(
            self.symbols.intern("try_recv"),
            b("try_recv", 1, Self::builtin_try_recv),
        );
        env.insert_builtin(
            self.symbols.intern("close"),
            b("close", 1, Self::builtin_close),
        );
        env.insert_builtin(
            self.symbols.intern("is_closed"),
            b("is_closed", 1, Self::builtin_is_closed),
        );
        // stream(f) — 채널+producer 태스크 래퍼. call_value가 필요해
        // eval의 상위함수 디스패치에서 처리한다(spawn과 동일 경로).
        env.insert_builtin(
            self.symbols.intern("stream"),
            b("stream", 1, Self::builtin_needs_env),
        );

        // Option/Result 생성자 — Some(x), None, Ok(x), Err(x) 호환.
        // These are registered as enum constructors so call_value dispatches
        // them to EnumVariant creation, matching pattern matching semantics.
        let opt_some = self.symbols.intern("Some");
        let none = self.symbols.intern("None");
        let ok = self.symbols.intern("Ok");
        let err = self.symbols.intern("Err");
        let option_type = self.symbols.intern("Option");
        let result_type = self.symbols.intern("Result");
        env.insert(
            opt_some,
            Value::EnumConstructor {
                type_name: option_type,
                variant_name: opt_some,
                arity: 1,
            },
        );
        env.insert(
            none,
            Value::EnumConstructor {
                type_name: option_type,
                variant_name: none,
                arity: 0,
            },
        );
        env.insert(
            ok,
            Value::EnumConstructor {
                type_name: result_type,
                variant_name: ok,
                arity: 1,
            },
        );
        env.insert(
            err,
            Value::EnumConstructor {
                type_name: result_type,
                variant_name: err,
                arity: 1,
            },
        );

        // Localized builtin names (출력 ??print, 表示 ??print, ...) share the
        // canonical implementation via the alias table.
        for (localized, canonical) in &self.builtin_aliases {
            if let Some(existing) = env.get(&self.symbols.intern(canonical)) {
                env.insert_builtin(self.symbols.intern(localized), existing);
            }
        }
    }

    fn builtin_print(args: Vec<Value>) -> Result<Value, RuntimeError> {
        for arg in &args {
            print!("{}", arg.display());
        }
        Ok(Value::Unit)
    }

    /// `assert(cond)` — raises a runtime error when the condition is falsy.
    fn builtin_assert(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let cond = args.first().ok_or(RuntimeError::WrongArity {
            expected: 1,
            got: args.len(),
        })?;
        if cond.is_truthy() {
            Ok(Value::Unit)
        } else {
            Err(RuntimeError::Other(format!(
                "assertion failed: {}",
                cond.display()
            )))
        }
    }

    fn builtin_println(args: Vec<Value>) -> Result<Value, RuntimeError> {
        for arg in &args {
            print!("{}", arg.display());
        }
        println!();
        Ok(Value::Unit)
    }

    fn builtin_input(_args: Vec<Value>) -> Result<Value, RuntimeError> {
        let mut input = String::new();
        std::io::stdin()
            .read_line(&mut input)
            .map_err(|e| RuntimeError::Io(e.to_string()))?;
        if input.ends_with('\n') {
            input.pop();
        }
        if input.ends_with('\r') {
            input.pop();
        }
        Ok(Value::String(input))
    }

    fn builtin_len(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let v = &args[0];
        match v {
            Value::String(s) => Ok(Value::Int(s.chars().count() as i64)),
            Value::List(l) => Ok(Value::Int(l.len() as i64)),
            Value::Map(m) => Ok(Value::Int(m.len() as i64)),
            Value::Tuple(t) => Ok(Value::Int(t.len() as i64)),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "string, list, map, or tuple".to_string(),
                found: v.type_name().to_string(),
            }),
        }
    }

    fn builtin_range(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let start = args[0].to_int()?;
        let end = args[1].to_int()?;
        let list: Vec<Value> = (start..end).map(Value::Int).collect();
        Ok(Value::List(list))
    }

    fn builtin_int(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let v = &args[0];
        match v {
            Value::Int(i) => Ok(Value::Int(*i)),
            Value::Float(f) => Ok(Value::Int(*f as i64)),
            Value::String(s) => {
                let s = s.trim();
                if let Ok(i) = s.parse::<i64>() {
                    Ok(Value::Int(i))
                } else if let Ok(f) = s.parse::<f64>() {
                    Ok(Value::Int(f as i64))
                } else {
                    Err(RuntimeError::InvalidConversion {
                        from: "string".to_string(),
                        to: "int".to_string(),
                    })
                }
            }
            Value::Bool(b) => Ok(Value::Int(if *b { 1 } else { 0 })),
            Value::Char(c) => Ok(Value::Int(*c as i64)),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "int, float, string, bool, or char".to_string(),
                found: v.type_name().to_string(),
            }),
        }
    }

    fn builtin_float(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let v = &args[0];
        match v {
            Value::Float(f) => Ok(Value::Float(*f)),
            Value::Int(i) => Ok(Value::Float(*i as f64)),
            Value::String(s) => {
                let s = s.trim();
                s.parse::<f64>()
                    .map(Value::Float)
                    .map_err(|_| RuntimeError::InvalidConversion {
                        from: "string".to_string(),
                        to: "float".to_string(),
                    })
            }
            Value::Bool(b) => Ok(Value::Float(if *b { 1.0 } else { 0.0 })),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "float, int, string, or bool".to_string(),
                found: v.type_name().to_string(),
            }),
        }
    }

    fn builtin_str(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let v = &args[0];
        Ok(Value::String(v.display()))
    }

    fn builtin_bool(args: Vec<Value>) -> Result<Value, RuntimeError> {
        // is_truthy와 동일 의미론 — 이전 부분 테이블은 Option/Result/
        // Range/빈 Struct 등을 `_ => true`로 잘못 처리했다(bool(Some(0))
        // →true vs if Some(0)→else). VM truthy()/LLVM ko:truthy와 통일.
        Ok(Value::Bool(args[0].is_truthy()))
    }

    fn builtin_char(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let v = &args[0];
        match v {
            Value::Char(c) => Ok(Value::Char(*c)),
            Value::Int(i) => {
                let c =
                    char::from_u32(*i as u32).ok_or_else(|| RuntimeError::InvalidConversion {
                        from: "int".to_string(),
                        to: "char".to_string(),
                    })?;
                Ok(Value::Char(c))
            }
            Value::String(s) => {
                let mut chars = s.chars();
                let c = chars
                    .next()
                    .ok_or_else(|| RuntimeError::InvalidConversion {
                        from: "string".to_string(),
                        to: "char".to_string(),
                    })?;
                if chars.next().is_some() {
                    return Err(RuntimeError::InvalidConversion {
                        from: "string".to_string(),
                        to: "char".to_string(),
                    });
                }
                Ok(Value::Char(c))
            }
            _ => Err(RuntimeError::TypeMismatch {
                expected: "char, int, or string".to_string(),
                found: v.type_name().to_string(),
            }),
        }
    }

    fn builtin_abs(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let v = &args[0];
        match v {
            Value::Int(i) => Ok(Value::Int(i.abs())),
            Value::Float(f) => Ok(Value::Float(f.abs())),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "int or float".to_string(),
                found: v.type_name().to_string(),
            }),
        }
    }

    fn builtin_min(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let a = &args[0];
        let b = &args[1];
        match (a, b) {
            (Value::Int(x), Value::Int(y)) => Ok(Value::Int(*x.min(y))),
            (Value::Float(x), Value::Float(y)) => Ok(Value::Float(x.min(*y))),
            (Value::Int(x), Value::Float(y)) => Ok(Value::Float((*x as f64).min(*y))),
            (Value::Float(x), Value::Int(y)) => Ok(Value::Float(x.min(*y as f64))),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "int or float".to_string(),
                found: format!("{} and {}", a.type_name(), b.type_name()),
            }),
        }
    }

    fn builtin_max(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let a = &args[0];
        let b = &args[1];
        match (a, b) {
            (Value::Int(x), Value::Int(y)) => Ok(Value::Int(*x.max(y))),
            (Value::Float(x), Value::Float(y)) => Ok(Value::Float(x.max(*y))),
            (Value::Int(x), Value::Float(y)) => Ok(Value::Float((*x as f64).max(*y))),
            (Value::Float(x), Value::Int(y)) => Ok(Value::Float(x.max(*y as f64))),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "int or float".to_string(),
                found: format!("{} and {}", a.type_name(), b.type_name()),
            }),
        }
    }

    fn builtin_sqrt(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let v = &args[0];
        match v {
            Value::Int(i) => Ok(Value::Float((*i as f64).sqrt())),
            Value::Float(f) => Ok(Value::Float(f.sqrt())),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "int or float".to_string(),
                found: v.type_name().to_string(),
            }),
        }
    }

    fn builtin_pow(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let base = args[0].to_float()?;
        let exp = args[1].to_float()?;
        Ok(Value::Float(base.powf(exp)))
    }

    fn builtin_push(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let list = &args[0];
        let elem = &args[1];
        match list {
            Value::List(l) => {
                let mut l = l.clone();
                l.push(elem.clone());
                // 갱신된 리스트를 반환한다 — 이전 구현은 사본에 push만 하고
                // 폐기해 push가 전혀 효과가 없는 no-op이었다(C1). 언어가
                // 참조 의미론을 갖지 않는 한 값 반환 인터페이스가 정답이며
                // `xs = push(xs, x)` 형태로 사용한다(계획서 사용법 문서화).
                Ok(Value::List(l))
            }
            _ => Err(RuntimeError::TypeMismatch {
                expected: "list".to_string(),
                found: list.type_name().to_string(),
            }),
        }
    }

    fn builtin_pop(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let list = &args[0];
        match list {
            Value::List(l) => {
                let mut l = l.clone();
                // 마지막 원소를 반환 — no-op이던 이전 구현과 달리 실제
                // 제거 결과를 돌려준다. 원본 갱신이 필요하면
                // `xs = xs[..len-1]` 스타일로 후속 대입을 사용한다.
                l.pop()
                    .ok_or(RuntimeError::IndexOutOfBounds { index: -1, size: 0 })
            }
            _ => Err(RuntimeError::TypeMismatch {
                expected: "list".to_string(),
                found: list.type_name().to_string(),
            }),
        }
    }

    // ---------- 컬렉션 빌트인 (P2 stdlib, C9) ----------

    fn builtin_split(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = &args[0];
        let sep = &args[1];
        match (s, sep) {
            (Value::String(s), Value::String(sep)) => {
                if sep.is_empty() {
                    return Err(RuntimeError::InvalidOperation(
                        "split: empty separator".to_string(),
                    ));
                }
                Ok(Value::List(
                    s.split(sep.as_str())
                        .map(|p| Value::String(p.to_string()))
                        .collect(),
                ))
            }
            _ => Err(RuntimeError::TypeMismatch {
                expected: "string, string".to_string(),
                found: format!("{}, {}", s.type_name(), sep.type_name()),
            }),
        }
    }

    fn builtin_join(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let list = &args[0];
        let sep = &args[1];
        match (list, sep) {
            (Value::List(l), Value::String(sep)) => Ok(Value::String(
                l.iter().map(|v| v.display()).collect::<Vec<_>>().join(sep),
            )),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "list, string".to_string(),
                found: format!("{}, {}", list.type_name(), sep.type_name()),
            }),
        }
    }

    fn builtin_sort(args: Vec<Value>) -> Result<Value, RuntimeError> {
        match &args[0] {
            Value::List(l) => {
                let sorted = Self::sort_values_impl(l.clone())?;
                Ok(sorted)
            }
            other => Err(RuntimeError::TypeMismatch {
                expected: "list".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }

    fn builtin_reverse(args: Vec<Value>) -> Result<Value, RuntimeError> {
        match &args[0] {
            Value::List(l) => {
                let mut r = l.clone();
                r.reverse();
                Ok(Value::List(r))
            }
            Value::String(s) => Ok(Value::String(s.chars().rev().collect())),
            other => Err(RuntimeError::TypeMismatch {
                expected: "list or string".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }

    /// 함수형 append — 항상 새 리스트를 반환(원본 불변). 제자리 변형은
    /// `push(xs, v)` 특별 경로 또는 `xs.push(v)` 메서드를 사용한다.
    fn builtin_append(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let list = &args[0];
        let elem = &args[1];
        match list {
            Value::List(l) => {
                let mut n = l.clone();
                n.push(elem.clone());
                Ok(Value::List(n))
            }
            other => Err(RuntimeError::TypeMismatch {
                expected: "list".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }

    /// map/filter/reduce용 자리표 — 실제 처리는 Call 경로의
    /// try_higher_order_builtin이 담당한다(콜러블 호출에 env 필요).
    fn builtin_needs_env(_args: Vec<Value>) -> Result<Value, RuntimeError> {
        Err(RuntimeError::InvalidOperation(
            "this builtin must be called directly (interpreter call path handles it)".to_string(),
        ))
    }

    /// `__ko_istask(v)` — v가 Task 핸들이거나 채널 대기 마커(ChanWait)면
    /// true. desugar된 async 코드의 await 분기 조건으로만 쓰인다.
    fn builtin_istask(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Bool(matches!(
            args.first(),
            Some(Value::Task(_) | Value::ChanWait(_))
        )))
    }

    /// `__ko_suspend(awaitable, cont_fn, [args])` — 세그먼트 함수가 await
    /// 지점에서 반환하는 마커. `on` 태스크 완료 시 `args` 마지막 슬롯을
    /// 결과로 치환해 `cont_fn`을 재호출한다. 채널 대기 마커(ChanWait)는
    /// `SuspendChan`으로 변환해 채널 게이트로 기다린다.
    fn builtin_suspend(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let mut it = args.into_iter();
        let first = it.next().ok_or(RuntimeError::WrongArity {
            expected: 3,
            got: 0,
        })?;
        let cont = it.next().ok_or(RuntimeError::WrongArity {
            expected: 3,
            got: 1,
        })?;
        let call_args = match it.next() {
            Some(Value::List(items)) => items.iter().map(|v| v.clone()).collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        match first {
            Value::Task(on) => Ok(Value::Suspend {
                on,
                cont: Box::new(cont),
                args: call_args,
            }),
            Value::ChanWait(ch) => Ok(Value::SuspendChan {
                ch,
                cont: Box::new(cont),
                args: call_args,
            }),
            _ => Err(RuntimeError::InvalidOperation(
                "__ko_suspend expects a task or channel wait as first argument".to_string(),
            )),
        }
    }

    /// `channel()` — 새 unbounded MPMC 채널 생성.
    fn builtin_channel(_args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Channel(std::rc::Rc::new(std::cell::RefCell::new(
            crate::value::ChannelInner::new(),
        ))))
    }

    /// `send(ch, v)` — 큐에 추가. 닫힌 채널에는 오류(설계 §7.7-4).
    fn builtin_send(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let (ch, v) = match args.as_slice() {
            [Value::Channel(c), v] => (c.clone(), v.clone()),
            [other, _] => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "channel".to_string(),
                    found: other.type_name().to_string(),
                })
            }
            _ => {
                return Err(RuntimeError::WrongArity {
                    expected: 2,
                    got: args.len(),
                })
            }
        };
        let mut c = ch.borrow_mut();
        if c.closed {
            return Err(RuntimeError::InvalidOperation(
                "cannot send on a closed channel".to_string(),
            ));
        }
        c.queue.push_back(v);
        Ok(Value::Unit)
    }

    /// `recv(ch)` — 값 수신. 큐가 비어있고 열려있으면 awaitable 마커
    /// `ChanWait`를 반환해 `await`/태스크 suspend가 블록하게 한다.
    /// 닫힌 빈 채널은 `None`, 비어있지 않으면 선두 값을 즉시 반환한다.
    fn builtin_recv(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let ch = match args.first() {
            Some(Value::Channel(c)) => c.clone(),
            Some(other) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "channel".to_string(),
                    found: other.type_name().to_string(),
                })
            }
            None => {
                return Err(RuntimeError::WrongArity {
                    expected: 1,
                    got: 0,
                })
            }
        };
        {
            let mut c = ch.borrow_mut();
            if let Some(v) = c.queue.pop_front() {
                return Ok(v);
            }
            if c.closed {
                return Ok(Value::Option(None));
            }
        }
        Ok(Value::ChanWait(ch))
    }

    /// `try_recv(ch)` — 비어있으면 `None`, 아니면 `Some(v)` — 즉시 반환.
    fn builtin_try_recv(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let ch = match args.first() {
            Some(Value::Channel(c)) => c.clone(),
            Some(other) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "channel".to_string(),
                    found: other.type_name().to_string(),
                })
            }
            None => {
                return Err(RuntimeError::WrongArity {
                    expected: 1,
                    got: 0,
                })
            }
        };
        let mut c = ch.borrow_mut();
        match c.queue.pop_front() {
            Some(v) => Ok(Value::Option(Some(Box::new(v)))),
            None => Ok(Value::Option(None)),
        }
    }

    /// `close(ch)` — 채널 닫기. 이후 send는 오류, recv는 잔여 소진 후 None.
    fn builtin_close(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let ch = match args.first() {
            Some(Value::Channel(c)) => c.clone(),
            Some(other) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "channel".to_string(),
                    found: other.type_name().to_string(),
                })
            }
            None => {
                return Err(RuntimeError::WrongArity {
                    expected: 1,
                    got: 0,
                })
            }
        };
        ch.borrow_mut().closed = true;
        Ok(Value::Unit)
    }

    /// `is_closed(ch)` — 닫힘 여부.
    fn builtin_is_closed(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let ch = match args.first() {
            Some(Value::Channel(c)) => c.clone(),
            Some(other) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "channel".to_string(),
                    found: other.type_name().to_string(),
                })
            }
            None => {
                return Err(RuntimeError::WrongArity {
                    expected: 1,
                    got: 0,
                })
            }
        };
        let closed = ch.borrow().closed;
        Ok(Value::Bool(closed))
    }

    /// sort_values 공유 구현 — eval.rs의 메서드 디스패치와 동일 규칙.
    fn sort_values_impl(l: Vec<Value>) -> Result<Value, RuntimeError> {
        let all_int = l.iter().all(|v| matches!(v, Value::Int(_)));
        let all_str = l.iter().all(|v| matches!(v, Value::String(_)));
        let all_char = l.iter().all(|v| matches!(v, Value::Char(_)));
        let all_num = l
            .iter()
            .all(|v| matches!(v, Value::Int(_) | Value::Float(_)));
        let mut sorted = l;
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

    fn builtin_get(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let container = &args[0];
        let index = args[1].clone();
        match container {
            Value::List(l) => {
                let idx = index.to_int()? as isize;
                let len = l.len() as isize;
                let actual = if idx < 0 { len + idx } else { idx };
                if actual < 0 || actual >= len {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: idx,
                        size: l.len(),
                    });
                }
                Ok(l[actual as usize].clone())
            }
            Value::String(s) => {
                let idx = index.to_int()? as isize;
                let len = s.chars().count() as isize;
                let actual = if idx < 0 { len + idx } else { idx };
                if actual < 0 || actual >= len {
                    return Err(RuntimeError::IndexOutOfBounds {
                        index: idx,
                        size: s.len(),
                    });
                }
                let c = s.chars().nth(actual as usize).unwrap();
                Ok(Value::Char(c))
            }
            Value::Map(m) => {
                let key = index.display();
                m.get(&key)
                    .cloned()
                    .ok_or_else(|| RuntimeError::KeyNotFound { key })
            }
            _ => Err(RuntimeError::TypeMismatch {
                expected: "list, string, or map".to_string(),
                found: container.type_name().to_string(),
            }),
        }
    }

    fn builtin_contains(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let container = &args[0];
        let elem = &args[1];
        match container {
            Value::List(l) => Ok(Value::Bool(l.contains(elem))),
            Value::String(s) => {
                if let Value::Char(c) = elem {
                    Ok(Value::Bool(s.contains(*c)))
                } else if let Value::String(ref sub) = elem {
                    Ok(Value::Bool(s.contains(sub.as_str())))
                } else {
                    Err(RuntimeError::TypeMismatch {
                        expected: "string or char".to_string(),
                        found: elem.type_name().to_string(),
                    })
                }
            }
            Value::Map(m) => {
                let key = elem.display();
                Ok(Value::Bool(m.contains_key(&key)))
            }
            _ => Err(RuntimeError::TypeMismatch {
                expected: "list, string, or map".to_string(),
                found: container.type_name().to_string(),
            }),
        }
    }
}
