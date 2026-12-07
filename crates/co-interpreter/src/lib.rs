//! Co lang Tree-walking Interpreter
//!
//! A production-ready interpreter for Co lang that executes AST directly.

use co_ast::{Expr, Program};
use co_symbol::SymbolId;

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
    symbols: co_symbol::SymbolTable,
    /// (localized name, canonical builtin name) pairs, e.g.
    /// ("출력", "print") ??applied after builtins are registered.
    builtin_aliases: Vec<(String, String)>,
    /// Bare assignment declares undeclared variables (Python-style).
    auto_declare: bool,
}

impl Interpreter {
    pub fn new() -> Self {
        Self {
            symbols: co_symbol::SymbolTable::new(),
            builtin_aliases: Vec::new(),
            auto_declare: false,
        }
    }

    /// Create an interpreter that shares the parser's symbol table, so AST
    /// SymbolIds resolve to the same names at runtime.
    pub fn with_symbols(symbols: co_symbol::SymbolTable) -> Self {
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

    pub fn symbols(&self) -> &co_symbol::SymbolTable {
        &self.symbols
    }

    pub fn symbols_mut(&mut self) -> &mut co_symbol::SymbolTable {
        &mut self.symbols
    }

    pub fn run(&mut self, program: &Program) -> Result<Value, RuntimeError> {
        let mut env = self.create_environment();
        self.exec_program(program, &mut env)?;
        self.invoke_entry(&mut env)
    }

    /// `exec_program` 이후 주어진 env에서 엔트리 함수를 호출한다.
    /// `run()`과 동일한 엔트리 의미론(async main → Task await, sync
    /// main의 Task 결과 await, drain_tasks, Return/Throw 회수)을
    /// 공유한다 — co-driver 호스트가 캡처 빌트인이 설치된 env로
    /// 동일 경로를 타도록 공개한다.
    pub fn invoke_entry(&mut self, env: &mut Environment) -> Result<Value, RuntimeError> {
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
                                env,
                            ) {
                                Ok(Value::Task(t)) => evaluator.await_task(&t, env),
                                other => other,
                            };
                            // await되지 않은 태스크도 종료 전 drain —
                            // round-robin으로 남은 작업을 전부 실행한다.
                            if outcome.is_ok() {
                                evaluator.drain_tasks(env)?;
                            }
                            return outcome;
                        }
                        let result = evaluator.eval_expr(&body_clone, env);
                        // 엔트리 본문의 return도 함수 경계와 동일하게 회수
                        //한다 — 이전 flow_to_value 무음 접기가 사라진 뒤
                        // 정상 종료 프로그램이 전부 오류로 빠지는 것을 막음.
                        let outcome = match result {
                            Ok(Value::Task(t)) => evaluator.await_task(&t, env),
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
                            evaluator.drain_tasks(env)?;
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
    /// invoking any entry point. Used by the REPL and `co test`.
    pub fn exec_program(
        &mut self,
        program: &Program,
        env: &mut Environment,
    ) -> Result<(), RuntimeError> {
        // async fn이 있으면 세그먼트 체인으로 desugar한다(없으면 clone 비용만).
        let desugared = co_ast::async_desugar::desugar_program(program, &mut self.symbols);
        // break/continue가 루프 없이 함수 경계를 넘는지 정적 검사 —
        // VM/LLVM의 컴파일 타임 거부와 동등하게 실행 전에 실패시킨다.
        control_flow_check::validate_program(&desugared)?;
        // trait를 먼저 실행 — 디폴트 메서드 테이블이 채워진 뒤 impl이
        // 합성할 수 있도록 선언 순서와 무관하게 한다.
        for item in &desugared.items {
            if matches!(item, co_ast::Item::Trait(_)) {
                self.exec_item(item, env)?;
            }
        }
        // 함수/enum/impl 등 비평가 아이템을 전역보다 먼저 등록 —
        // `static H = later_fn()`처럼 전역 초기화가 뒤에 선언된 함수를
        // 참조하는 프로그램이 VM/LLVM에서는 동작하므로 동일하게 한다.
        // const/static은 원본 순서를 유지해 전방 전역 참조는 계속 거부.
        for item in &desugared.items {
            if matches!(item, co_ast::Item::Const(_) | co_ast::Item::Static(_)) {
                continue;
            }
            if matches!(item, co_ast::Item::Trait(_)) {
                continue;
            }
            self.exec_item(item, env)?;
        }
        for item in &desugared.items {
            if matches!(item, co_ast::Item::Const(_) | co_ast::Item::Static(_)) {
                self.exec_item(item, env)?;
            }
        }
        Ok(())
    }

    /// Evaluate a bare expression in the given environment.
    pub fn eval_expr(
        &mut self,
        expr: &co_ast::Expr,
        env: &mut Environment,
    ) -> Result<Value, RuntimeError> {
        let evaluator = Evaluator::with_auto_declare(&self.symbols, self.auto_declare);
        evaluator.eval_expr(expr, env)
    }

    /// Execute a single statement (REPL-style). `let`/`val` bindings persist
    /// in the given environment.
    pub fn exec_stmt(
        &mut self,
        stmt: &co_ast::Stmt,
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

    fn exec_item(&self, item: &co_ast::Item, env: &mut Environment) -> Result<(), RuntimeError> {
        use co_ast::Item;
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
                    if let co_ast::TraitItem::Function { name, sig } = ti {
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
                                    if self.symbols.resolve(f2.name) == mname)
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
        // 파일 IO — 순수 std::fs 함수라 env 불필요.
        env.insert_builtin(
            self.symbols.intern("read_file"),
            b("read_file", 1, Self::builtin_read_file),
        );
        env.insert_builtin(
            self.symbols.intern("write_file"),
            b("write_file", 2, Self::builtin_write_file),
        );
        env.insert_builtin(
            self.symbols.intern("file_exists"),
            b("file_exists", 1, Self::builtin_file_exists),
        );
        // 파일 IO 2차 — append/remove/size도 순수 std::fs.
        env.insert_builtin(
            self.symbols.intern("append_file"),
            b("append_file", 2, Self::builtin_append_file),
        );
        env.insert_builtin(
            self.symbols.intern("remove_file"),
            b("remove_file", 1, Self::builtin_remove_file),
        );
        env.insert_builtin(
            self.symbols.intern("file_size"),
            b("file_size", 1, Self::builtin_file_size),
        );
        // 파일 IO 3차 — read_lines/write_lines/copy_file/is_dir/is_file.
        env.insert_builtin(
            self.symbols.intern("read_lines"),
            b("read_lines", 1, Self::builtin_read_lines),
        );
        env.insert_builtin(
            self.symbols.intern("write_lines"),
            b("write_lines", 2, Self::builtin_write_lines),
        );
        env.insert_builtin(
            self.symbols.intern("copy_file"),
            b("copy_file", 2, Self::builtin_copy_file),
        );
        env.insert_builtin(
            self.symbols.intern("is_dir"),
            b("is_dir", 1, Self::builtin_is_dir),
        );
        env.insert_builtin(
            self.symbols.intern("is_file"),
            b("is_file", 1, Self::builtin_is_file),
        );
        // 파일 IO 4차 — list_dir/make_dir/remove_dir/rename_file.
        env.insert_builtin(
            self.symbols.intern("list_dir"),
            b("list_dir", 1, Self::builtin_list_dir),
        );
        env.insert_builtin(
            self.symbols.intern("make_dir"),
            b("make_dir", 1, Self::builtin_make_dir),
        );
        env.insert_builtin(
            self.symbols.intern("remove_dir"),
            b("remove_dir", 1, Self::builtin_remove_dir),
        );
        env.insert_builtin(
            self.symbols.intern("rename_file"),
            b("rename_file", 2, Self::builtin_rename_file),
        );
        // 파일 확장 5차 — 경로 유틸 + 현재 디렉터리 + 심볼릭 링크 판정.
        env.insert_builtin(
            self.symbols.intern("current_dir"),
            b("current_dir", 0, Self::builtin_current_dir),
        );
        env.insert_builtin(
            self.symbols.intern("path_join"),
            b("path_join", 2, Self::builtin_path_join),
        );
        env.insert_builtin(
            self.symbols.intern("base_name"),
            b("base_name", 1, Self::builtin_base_name),
        );
        env.insert_builtin(
            self.symbols.intern("dir_name"),
            b("dir_name", 1, Self::builtin_dir_name),
        );
        env.insert_builtin(
            self.symbols.intern("is_link"),
            b("is_link", 1, Self::builtin_is_link),
        );
        // 맵 유틸 — items/get_or/merge. co-vm Builtin과 동일 순서.
        env.insert_builtin(
            self.symbols.intern("items"),
            b("items", 1, Self::builtin_map_items),
        );
        env.insert_builtin(
            self.symbols.intern("get_or"),
            b("get_or", 3, Self::builtin_map_get_or),
        );
        env.insert_builtin(
            self.symbols.intern("merge"),
            b("merge", 2, Self::builtin_map_merge),
        );
        // 수학 확장 3차 — is_prime/next_prime/digits. co-vm Builtin과
        // 동일 순서.
        env.insert_builtin(
            self.symbols.intern("is_prime"),
            b("is_prime", 1, Self::builtin_is_prime),
        );
        env.insert_builtin(
            self.symbols.intern("next_prime"),
            b("next_prime", 1, Self::builtin_next_prime),
        );
        env.insert_builtin(
            self.symbols.intern("digits"),
            b("digits", 1, Self::builtin_digits),
        );
        // 문자열 확장 3차 — count/pad_start/title.
        env.insert_builtin(
            self.symbols.intern("count"),
            b("count", 2, Self::builtin_str_count),
        );
        env.insert_builtin(
            self.symbols.intern("pad_start"),
            b("pad_start", 2, Self::builtin_pad_start),
        );
        env.insert_builtin(
            self.symbols.intern("title"),
            b("title", 1, Self::builtin_title),
        );
        // 수학 확장 4차 — is_nan/is_inf/round_to/cbrt. co-vm Builtin과
        // 동일 순서.
        env.insert_builtin(
            self.symbols.intern("is_nan"),
            b("is_nan", 1, Self::builtin_is_nan),
        );
        env.insert_builtin(
            self.symbols.intern("is_inf"),
            b("is_inf", 1, Self::builtin_is_inf),
        );
        env.insert_builtin(
            self.symbols.intern("round_to"),
            b("round_to", 2, Self::builtin_round_to),
        );
        env.insert_builtin(
            self.symbols.intern("cbrt"),
            b("cbrt", 1, Self::builtin_cbrt),
        );
        // 문자열 확장 4차 — partition/rpartition (before, sep, after)
        // 3-튜플. co-vm Builtin과 동일 순서.
        env.insert_builtin(
            self.symbols.intern("partition"),
            b("partition", 2, Self::builtin_partition),
        );
        env.insert_builtin(
            self.symbols.intern("rpartition"),
            b("rpartition", 2, Self::builtin_rpartition),
        );
        // 수학 확장 5차 — fmod/copysign/exp2/expm1/log1p. 전부 f64 도메인,
        // Float 반환. co-vm Builtin과 동일 순서.
        env.insert_builtin(
            self.symbols.intern("fmod"),
            b("fmod", 2, Self::builtin_fmod),
        );
        env.insert_builtin(
            self.symbols.intern("copysign"),
            b("copysign", 2, Self::builtin_copysign),
        );
        env.insert_builtin(
            self.symbols.intern("exp2"),
            b("exp2", 1, Self::builtin_exp2),
        );
        env.insert_builtin(
            self.symbols.intern("expm1"),
            b("expm1", 1, Self::builtin_expm1),
        );
        env.insert_builtin(
            self.symbols.intern("log1p"),
            b("log1p", 1, Self::builtin_log1p),
        );
        // 문자열 확장 5차 — strip_prefix/strip_suffix(미매치 시 원문
        // 반환, 항상 total)와 is_alpha/is_digit/is_alnum/is_space
        // (비어있지 않은 문자열의 전체 문자 술어, 빈 문자열은 false).
        env.insert_builtin(
            self.symbols.intern("strip_prefix"),
            b("strip_prefix", 2, Self::builtin_strip_prefix),
        );
        env.insert_builtin(
            self.symbols.intern("strip_suffix"),
            b("strip_suffix", 2, Self::builtin_strip_suffix),
        );
        env.insert_builtin(
            self.symbols.intern("is_alpha"),
            b("is_alpha", 1, Self::builtin_is_alpha),
        );
        env.insert_builtin(
            self.symbols.intern("is_digit"),
            b("is_digit", 1, Self::builtin_is_digit),
        );
        env.insert_builtin(
            self.symbols.intern("is_alnum"),
            b("is_alnum", 1, Self::builtin_is_alnum),
        );
        env.insert_builtin(
            self.symbols.intern("is_space"),
            b("is_space", 1, Self::builtin_is_space),
        );
        // 수학 확장 6차 — popcount/clz/ctz는 i64 비트(to_int 도메인),
        // fma는 f64 3인자. co-vm Builtin과 동일 순서.
        env.insert_builtin(
            self.symbols.intern("popcount"),
            b("popcount", 1, Self::builtin_popcount),
        );
        env.insert_builtin(self.symbols.intern("clz"), b("clz", 1, Self::builtin_clz));
        env.insert_builtin(self.symbols.intern("ctz"), b("ctz", 1, Self::builtin_ctz));
        env.insert_builtin(self.symbols.intern("fma"), b("fma", 3, Self::builtin_fma));
        env.insert_builtin(
            self.symbols.intern("trim_start"),
            b("trim_start", 1, Self::builtin_trim_start),
        );
        env.insert_builtin(
            self.symbols.intern("trim_end"),
            b("trim_end", 1, Self::builtin_trim_end),
        );
        env.insert_builtin(
            self.symbols.intern("chomp"),
            b("chomp", 1, Self::builtin_chomp),
        );
        env.insert_builtin(
            self.symbols.intern("swapcase"),
            b("swapcase", 1, Self::builtin_swapcase),
        );
        // 수학 확장 7차 — fract/recip/log(x,base)는 f64 도메인,
        // div_euclid/rem_euclid는 to_int 도메인 i64.
        env.insert_builtin(
            self.symbols.intern("fract"),
            b("fract", 1, Self::builtin_fract),
        );
        env.insert_builtin(
            self.symbols.intern("recip"),
            b("recip", 1, Self::builtin_recip),
        );
        env.insert_builtin(self.symbols.intern("log"), b("log", 2, Self::builtin_log));
        env.insert_builtin(
            self.symbols.intern("div_euclid"),
            b("div_euclid", 2, Self::builtin_div_euclid),
        );
        env.insert_builtin(
            self.symbols.intern("rem_euclid"),
            b("rem_euclid", 2, Self::builtin_rem_euclid),
        );
        // 문자열 확장 7차 — is_upper/is_lower/is_ascii/expandtabs.
        env.insert_builtin(
            self.symbols.intern("is_upper"),
            b("is_upper", 1, Self::builtin_is_upper),
        );
        env.insert_builtin(
            self.symbols.intern("is_lower"),
            b("is_lower", 1, Self::builtin_is_lower),
        );
        env.insert_builtin(
            self.symbols.intern("is_ascii"),
            b("is_ascii", 1, Self::builtin_is_ascii),
        );
        env.insert_builtin(
            self.symbols.intern("expandtabs"),
            b("expandtabs", 2, Self::builtin_expandtabs),
        );
        // 문자열 확장 8차 — 케이스 변환 4종 + 공통 접두/접미사.
        // ASCII 한정(upper/title/swapcase와 동일 parity 규약).
        env.insert_builtin(
            self.symbols.intern("snake_case"),
            b("snake_case", 1, Self::builtin_snake_case),
        );
        env.insert_builtin(
            self.symbols.intern("camel_case"),
            b("camel_case", 1, Self::builtin_camel_case),
        );
        env.insert_builtin(
            self.symbols.intern("pascal_case"),
            b("pascal_case", 1, Self::builtin_pascal_case),
        );
        env.insert_builtin(
            self.symbols.intern("kebab_case"),
            b("kebab_case", 1, Self::builtin_kebab_case),
        );
        env.insert_builtin(
            self.symbols.intern("common_prefix"),
            b("common_prefix", 2, Self::builtin_common_prefix),
        );
        env.insert_builtin(
            self.symbols.intern("common_suffix"),
            b("common_suffix", 2, Self::builtin_common_suffix),
        );
        // 수학 확장 8차 — round_ties_even/next_up/next_down은 f64 단항,
        // is_finite/signbit는 to_float 도메인 bool.
        env.insert_builtin(
            self.symbols.intern("round_ties_even"),
            b("round_ties_even", 1, Self::builtin_round_ties_even),
        );
        env.insert_builtin(
            self.symbols.intern("is_finite"),
            b("is_finite", 1, Self::builtin_is_finite),
        );
        env.insert_builtin(
            self.symbols.intern("signbit"),
            b("signbit", 1, Self::builtin_signbit),
        );
        env.insert_builtin(
            self.symbols.intern("next_up"),
            b("next_up", 1, Self::builtin_next_up),
        );
        env.insert_builtin(
            self.symbols.intern("next_down"),
            b("next_down", 1, Self::builtin_next_down),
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
        // 수학 확장(P2 stdlib) — f64→f64 단항/이항. 반환은 항상 Float
        // (sqrt/pow와 동일 규약). co-vm Builtin/bytecode BUILTIN_NAMES와
        // 동일 순서로 등록한다.
        env.insert_builtin(
            self.symbols.intern("floor"),
            b("floor", 1, Self::builtin_floor),
        );
        env.insert_builtin(
            self.symbols.intern("ceil"),
            b("ceil", 1, Self::builtin_ceil),
        );
        env.insert_builtin(
            self.symbols.intern("round"),
            b("round", 1, Self::builtin_round),
        );
        env.insert_builtin(
            self.symbols.intern("trunc"),
            b("trunc", 1, Self::builtin_trunc),
        );
        env.insert_builtin(self.symbols.intern("exp"), b("exp", 1, Self::builtin_exp));
        env.insert_builtin(self.symbols.intern("ln"), b("ln", 1, Self::builtin_ln));
        env.insert_builtin(
            self.symbols.intern("log2"),
            b("log2", 1, Self::builtin_log2),
        );
        env.insert_builtin(
            self.symbols.intern("log10"),
            b("log10", 1, Self::builtin_log10),
        );
        env.insert_builtin(self.symbols.intern("sin"), b("sin", 1, Self::builtin_sin));
        env.insert_builtin(self.symbols.intern("cos"), b("cos", 1, Self::builtin_cos));
        env.insert_builtin(self.symbols.intern("tan"), b("tan", 1, Self::builtin_tan));
        env.insert_builtin(
            self.symbols.intern("asin"),
            b("asin", 1, Self::builtin_asin),
        );
        env.insert_builtin(
            self.symbols.intern("acos"),
            b("acos", 1, Self::builtin_acos),
        );
        env.insert_builtin(
            self.symbols.intern("atan"),
            b("atan", 1, Self::builtin_atan),
        );
        env.insert_builtin(
            self.symbols.intern("sinh"),
            b("sinh", 1, Self::builtin_sinh),
        );
        env.insert_builtin(
            self.symbols.intern("cosh"),
            b("cosh", 1, Self::builtin_cosh),
        );
        env.insert_builtin(
            self.symbols.intern("tanh"),
            b("tanh", 1, Self::builtin_tanh),
        );
        env.insert_builtin(
            self.symbols.intern("asinh"),
            b("asinh", 1, Self::builtin_asinh),
        );
        env.insert_builtin(
            self.symbols.intern("acosh"),
            b("acosh", 1, Self::builtin_acosh),
        );
        env.insert_builtin(
            self.symbols.intern("atanh"),
            b("atanh", 1, Self::builtin_atanh),
        );
        env.insert_builtin(
            self.symbols.intern("atan2"),
            b("atan2", 2, Self::builtin_atan2),
        );
        env.insert_builtin(
            self.symbols.intern("hypot"),
            b("hypot", 2, Self::builtin_hypot),
        );
        // 수학 확장 2차 — gcd/lcm은 Int(to_int 도메인), clamp/sign/
        // radians/degrees는 Float(to_float 도메인 — math_unary와 동일).
        env.insert_builtin(self.symbols.intern("gcd"), b("gcd", 2, Self::builtin_gcd));
        env.insert_builtin(self.symbols.intern("lcm"), b("lcm", 2, Self::builtin_lcm));
        env.insert_builtin(
            self.symbols.intern("clamp"),
            b("clamp", 3, Self::builtin_clamp),
        );
        env.insert_builtin(
            self.symbols.intern("sign"),
            b("sign", 1, Self::builtin_sign),
        );
        env.insert_builtin(
            self.symbols.intern("radians"),
            b("radians", 1, Self::builtin_radians),
        );
        env.insert_builtin(
            self.symbols.intern("degrees"),
            b("degrees", 1, Self::builtin_degrees),
        );
        // 문자열 2차 — lines/words는 리스트 반환, pad/center/capitalize는
        // 문자열 반환. co-vm Builtin discriminant 99~103과 동일 순서.
        env.insert_builtin(
            self.symbols.intern("lines"),
            b("lines", 1, Self::builtin_lines),
        );
        env.insert_builtin(
            self.symbols.intern("words"),
            b("words", 1, Self::builtin_words),
        );
        env.insert_builtin(self.symbols.intern("pad"), b("pad", 2, Self::builtin_pad));
        env.insert_builtin(
            self.symbols.intern("center"),
            b("center", 2, Self::builtin_center),
        );
        env.insert_builtin(
            self.symbols.intern("capitalize"),
            b("capitalize", 1, Self::builtin_capitalize),
        );
        // 문자열 함수형 래퍼(P2 stdlib) — `s.upper()` 메서드와 동일
        // 의미론을 함수 호출 `upper(s)`로도 제공한다. co-vm Builtin과
        // 동일 id 순서.
        env.insert_builtin(
            self.symbols.intern("upper"),
            b("upper", 1, Self::builtin_upper),
        );
        env.insert_builtin(
            self.symbols.intern("lower"),
            b("lower", 1, Self::builtin_lower),
        );
        env.insert_builtin(
            self.symbols.intern("trim"),
            b("trim", 1, Self::builtin_trim),
        );
        env.insert_builtin(
            self.symbols.intern("replace"),
            b("replace", 3, Self::builtin_replace),
        );
        env.insert_builtin(
            self.symbols.intern("find"),
            b("find", 2, Self::builtin_find),
        );
        env.insert_builtin(
            self.symbols.intern("index_of"),
            b("index_of", 2, Self::builtin_find),
        );
        env.insert_builtin(
            self.symbols.intern("starts_with"),
            b("starts_with", 2, Self::builtin_starts_with),
        );
        env.insert_builtin(
            self.symbols.intern("ends_with"),
            b("ends_with", 2, Self::builtin_ends_with),
        );
        env.insert_builtin(self.symbols.intern("sub"), b("sub", 3, Self::builtin_sub));
        env.insert_builtin(
            self.symbols.intern("slice"),
            b("slice", 3, Self::builtin_sub),
        );
        env.insert_builtin(
            self.symbols.intern("chars"),
            b("chars", 1, Self::builtin_chars),
        );
        env.insert_builtin(
            self.symbols.intern("repeat"),
            b("repeat", 2, Self::builtin_repeat),
        );
        // 문자열 배치1 — char_at/substring(=sub 별칭, (start,end) 배타적).
        // char_at은 리스트 음수 인덱스와 동일 규칙(i<0 → len+i), 범위 밖 오류.
        env.insert_builtin(
            self.symbols.intern("char_at"),
            b("char_at", 2, Self::builtin_char_at),
        );
        env.insert_builtin(
            self.symbols.intern("substring"),
            b("substring", 3, Self::builtin_sub),
        );
        // 컬렉션 배치2 — concat(리스트+리스트/문자열+문자열),
        // mean(빈 리스트 오류), remove_at(음수 인덱스 허용, 원본 불변).
        env.insert_builtin(
            self.symbols.intern("concat"),
            b("concat", 2, Self::builtin_concat),
        );
        env.insert_builtin(
            self.symbols.intern("mean"),
            b("mean", 1, Self::builtin_mean),
        );
        env.insert_builtin(
            self.symbols.intern("remove_at"),
            b("remove_at", 2, Self::builtin_remove_at),
        );
        // 수학 배치3 — random(Float [0,1))/randint(Int [0,n)).
        // xorshift64* — 시드는 프로세스 시작 시각 나노초. interp builtin
        // arity는 정확 일치라 0/1 인자 가변 대신 두 함수로 분리.
        env.insert_builtin(
            self.symbols.intern("random"),
            b("random", 0, Self::builtin_random),
        );
        env.insert_builtin(
            self.symbols.intern("randint"),
            b("randint", 1, Self::builtin_randint),
        );
        env.insert_builtin(
            self.symbols.intern("to_int"),
            b("to_int", 1, Self::builtin_str_to_int),
        );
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
        // 컬렉션 확장(P2 stdlib) — sum/product/flatten/enumerate/unique는
        // 순수 함수지만 iter_to_vec/self 컨텍스트가 필요해 같은
        // needs_env 경로로 보낸다. any/all은 술어 호출로 env가 필요.
        for (n, ar) in [
            ("sum", 1u8),
            ("product", 1),
            ("flatten", 1),
            ("enumerate", 1),
            ("unique", 1),
            ("any", 2),
            ("all", 2),
            // 컬렉션 2차 — zip/take/drop/chunk도 iter_to_vec 필요.
            ("zip", 2),
            ("take", 2),
            ("drop", 2),
            ("chunk", 2),
            // 컬렉션 3차 — flat_map/take_while/drop_while은 콜러블
            // 호출, intersect/union/difference는 iter_to_vec 필요.
            ("flat_map", 2),
            ("take_while", 2),
            ("drop_while", 2),
            ("intersect", 2),
            ("union", 2),
            ("difference", 2),
            // 컬렉션 4차 — intersperse는 순수, 나머지는 콜러블
            // 호출 또는 키 비교가 필요해 같은 needs_env 경로.
            ("intersperse", 2),
            ("find_index", 2),
            ("count_if", 2),
            ("min_by", 2),
            ("max_by", 2),
            ("sort_by", 2),
            // 컬렉션 5차 — scan/detect는 콜러블 호출, windows/rotate는
            // iter_to_vec, minimum/maximum은 원소 비교가 필요.
            ("scan", 3),
            ("detect", 2),
            ("windows", 2),
            ("rotate", 2),
            ("minimum", 1),
            ("maximum", 1),
            ("group_by", 2),
            ("partition_if", 2),
            ("chunks_exact", 2),
        ] {
            env.insert_builtin(self.symbols.intern(n), b(n, ar, Self::builtin_needs_env));
        }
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
        // GUI builtins share the co-gui table. `call_value` dispatches them
        // by name before the function pointer runs, so one placeholder
        // function is enough to make them callable values.
        for name in co_gui::builtin_names() {
            let arity = co_gui::arity(name).unwrap_or(1) as u8;
            env.insert_builtin(self.symbols.intern(name), b(name, arity, Self::builtin_gui));
        }
        // async 태스크 프로토콜 — desugar된 코드만 참조한다.
        env.insert_builtin(
            self.symbols.intern("__co_istask"),
            b("__co_istask", 1, Self::builtin_istask),
        );
        env.insert_builtin(
            self.symbols.intern("__co_suspend"),
            b("__co_suspend", 3, Self::builtin_suspend),
        );
        // 전역 태스크 레지스트리 — await 스케줄러가 순회한다.
        env.insert_builtin(
            self.symbols.intern("__co_task_registry"),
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

    fn builtin_gui(_args: Vec<Value>) -> Result<Value, RuntimeError> {
        Err(RuntimeError::InvalidOperation(
            "GUI builtin must be dispatched by name".into(),
        ))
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

    /// `read_file(path)` — 파일 전체를 문자열로 읽는다. 실패는
    /// RuntimeError::Io — try/catch가 잡을 수 있는 런타임 오류다.
    fn builtin_read_file(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = match args.first() {
            Some(Value::String(s)) => s.as_str(),
            Some(v) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "string".to_string(),
                    found: v.type_name().to_string(),
                })
            }
            None => {
                return Err(RuntimeError::WrongArity {
                    expected: 1,
                    got: 0,
                })
            }
        };
        std::fs::read_to_string(path)
            .map(Value::String)
            .map_err(|e| RuntimeError::Io(format!("cannot read file '{path}': {e}")))
    }

    /// `write_file(path, content)` — 파일을 덮어쓴다. 성공 시 Unit.
    fn builtin_write_file(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = Self::file_str_arg(args.first(), 0)?;
        let content = Self::file_str_arg(args.get(1), 1)?;
        std::fs::write(path, content)
            .map_err(|e| RuntimeError::Io(format!("cannot write file '{path}': {e}")))?;
        Ok(Value::Unit)
    }

    /// 파일 IO 공통 — 인자가 String인지 검사해 &str을 돌려준다.
    fn file_str_arg(v: Option<&Value>, idx: usize) -> Result<&str, RuntimeError> {
        match v {
            Some(Value::String(s)) => Ok(s.as_str()),
            Some(v) => Err(RuntimeError::TypeMismatch {
                expected: "string".to_string(),
                found: v.type_name().to_string(),
            }),
            None => Err(RuntimeError::WrongArity {
                expected: idx + 1,
                got: idx,
            }),
        }
    }

    /// `file_exists(path)` — 경로 존재 여부 Bool.
    fn builtin_file_exists(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = match args.first() {
            Some(Value::String(s)) => s.as_str(),
            Some(v) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "string".to_string(),
                    found: v.type_name().to_string(),
                })
            }
            None => {
                return Err(RuntimeError::WrongArity {
                    expected: 1,
                    got: 0,
                })
            }
        };
        Ok(Value::Bool(std::path::Path::new(path).exists()))
    }

    /// `append_file(path, content)` — 기존 내용 뒤에 덧붙인다. 성공 시 Unit.
    fn builtin_append_file(args: Vec<Value>) -> Result<Value, RuntimeError> {
        use std::io::Write;
        let path = Self::file_str_arg(args.first(), 0)?;
        let content = Self::file_str_arg(args.get(1), 1)?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut f| f.write_all(content.as_bytes()))
            .map_err(|e| RuntimeError::Io(format!("cannot append file '{path}': {e}")))?;
        Ok(Value::Unit)
    }

    /// `remove_file(path)` — 파일 삭제. 성공 시 Unit, 실패는 Io 오류.
    fn builtin_remove_file(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = match args.first() {
            Some(Value::String(s)) => s.as_str(),
            Some(v) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "string".to_string(),
                    found: v.type_name().to_string(),
                })
            }
            None => {
                return Err(RuntimeError::WrongArity {
                    expected: 1,
                    got: 0,
                })
            }
        };
        std::fs::remove_file(path)
            .map_err(|e| RuntimeError::Io(format!("cannot remove file '{path}': {e}")))?;
        Ok(Value::Unit)
    }

    /// `file_size(path)` — 바이트 크기 Int. 실패는 Io 오류.
    fn builtin_file_size(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = match args.first() {
            Some(Value::String(s)) => s.as_str(),
            Some(v) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "string".to_string(),
                    found: v.type_name().to_string(),
                })
            }
            None => {
                return Err(RuntimeError::WrongArity {
                    expected: 1,
                    got: 0,
                })
            }
        };
        let md = std::fs::metadata(path)
            .map_err(|e| RuntimeError::Io(format!("cannot stat file '{path}': {e}")))?;
        Ok(Value::Int(md.len() as i64))
    }

    /// `read_lines(path)` — 파일을 줄 단위 문자열 리스트로 읽는다.
    /// \n과 \r\n 모두 처리, 마지막 개행은 빈 원소를 만들지 않는다.
    fn builtin_read_lines(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = match args.first() {
            Some(Value::String(s)) => s.as_str(),
            Some(v) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "string".to_string(),
                    found: v.type_name().to_string(),
                })
            }
            None => {
                return Err(RuntimeError::WrongArity {
                    expected: 1,
                    got: 0,
                })
            }
        };
        let text = std::fs::read_to_string(path)
            .map_err(|e| RuntimeError::Io(format!("cannot read file '{path}': {e}")))?;
        Ok(Value::List(
            text.lines().map(|l| Value::String(l.to_string())).collect(),
        ))
    }

    /// `write_lines(path, lines)` — 문자열 리스트를 각 줄 + '\n'으로
    /// 쓴다(마지막 줄에도 trailing newline). 빈 리스트는 빈 파일.
    /// lines는 List of String만 허용.
    fn builtin_write_lines(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = Self::file_str_arg(args.first(), 0)?;
        let lines = match args.get(1) {
            Some(Value::List(l)) => l,
            Some(v) => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "list of strings".to_string(),
                    found: v.type_name().to_string(),
                })
            }
            None => {
                return Err(RuntimeError::WrongArity {
                    expected: 2,
                    got: 1,
                })
            }
        };
        let mut text = String::new();
        for (i, v) in lines.iter().enumerate() {
            match v {
                Value::String(s) => {
                    text.push_str(s);
                    text.push('\n');
                }
                other => {
                    return Err(RuntimeError::TypeMismatch {
                        expected: format!("string at index {i}"),
                        found: other.type_name().to_string(),
                    })
                }
            }
        }
        std::fs::write(path, text)
            .map_err(|e| RuntimeError::Io(format!("cannot write file '{path}': {e}")))?;
        Ok(Value::Unit)
    }

    /// `copy_file(src, dst)` — 파일 복사. 성공 시 Unit, 실패는 Io 오류.
    fn builtin_copy_file(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let src = Self::file_str_arg(args.first(), 0)?;
        let dst = Self::file_str_arg(args.get(1), 1)?;
        std::fs::copy(src, dst)
            .map_err(|e| RuntimeError::Io(format!("cannot copy '{src}' to '{dst}': {e}")))?;
        Ok(Value::Unit)
    }

    /// `is_dir(path)` / `is_file(path)` — 메타데이터 기준 판정.
    /// 경로가 없거나 접근 불가면 false(file_exists와 달리 오류 없음).
    fn path_kind_arg(args: &[Value]) -> Result<&str, RuntimeError> {
        match args.first() {
            Some(Value::String(s)) => Ok(s.as_str()),
            Some(v) => Err(RuntimeError::TypeMismatch {
                expected: "string".to_string(),
                found: v.type_name().to_string(),
            }),
            None => Err(RuntimeError::WrongArity {
                expected: 1,
                got: 0,
            }),
        }
    }

    fn builtin_is_dir(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = Self::path_kind_arg(&args)?;
        Ok(Value::Bool(
            std::fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false),
        ))
    }

    fn builtin_is_file(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = Self::path_kind_arg(&args)?;
        Ok(Value::Bool(
            std::fs::metadata(path)
                .map(|m| m.is_file())
                .unwrap_or(false),
        ))
    }

    /// `list_dir(path)` — 디렉터리 엔트리 이름 목록(정렬됨).
    /// 이름만 반환하고 디렉터리 자체는 포함하지 않는다.
    /// read_dir 순서는 OS 의존이라 정렬해 백엔드 parity를 보장한다.
    fn builtin_list_dir(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = Self::path_kind_arg(&args)?;
        let mut names: Vec<String> = std::fs::read_dir(path)
            .map_err(|e| RuntimeError::Io(format!("cannot list directory '{path}': {e}")))?
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .collect();
        names.sort();
        Ok(Value::List(names.into_iter().map(Value::String).collect()))
    }

    /// `make_dir(path)` — 디렉터리 생성. 이미 있으면 Io 오류
    /// (std::fs::create_dir 의미론 — 재귀 생성은 만들지 않는다).
    fn builtin_make_dir(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = Self::path_kind_arg(&args)?;
        std::fs::create_dir(path)
            .map_err(|e| RuntimeError::Io(format!("cannot create directory '{path}': {e}")))?;
        Ok(Value::Unit)
    }

    /// `remove_dir(path)` — 빈 디렉터리 삭제. 비어있지 않거나
    /// 파일이면 Io 오류(std::fs::remove_dir 의미론).
    fn builtin_remove_dir(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let path = Self::path_kind_arg(&args)?;
        std::fs::remove_dir(path)
            .map_err(|e| RuntimeError::Io(format!("cannot remove directory '{path}': {e}")))?;
        Ok(Value::Unit)
    }

    /// `rename_file(old, new)` — 파일/디렉터리 이름 변경·이동.
    /// 대상이 이미 있으면 OS 의미론대로 실패(Io 오류).
    fn builtin_rename_file(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let from = Self::file_str_arg(args.first(), 0)?;
        let to = Self::file_str_arg(args.get(1), 1)?;
        std::fs::rename(from, to)
            .map_err(|e| RuntimeError::Io(format!("cannot rename '{from}' to '{to}': {e}")))?;
        Ok(Value::Unit)
    }

    // ---- 파일 확장 5차 ----

    /// current_dir() — 프로세스 작업 디렉터리 절대 경로. 0인자.
    fn builtin_current_dir(_args: Vec<Value>) -> Result<Value, RuntimeError> {
        let p = std::env::current_dir()
            .map_err(|e| RuntimeError::Io(format!("cannot get current directory: {e}")))?;
        Ok(Value::String(p.to_string_lossy().into_owned()))
    }

    /// path_join(a, b) — std::path::Path::join 의미론. b가 루트를 가지면
    /// a를 대체하고, 반환 구분자는 플랫폼 것(MAIN_SEPARATOR).
    fn builtin_path_join(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let a = Self::file_str_arg(args.first(), 0)?;
        let b = Self::file_str_arg(args.get(1), 1)?;
        let p = std::path::Path::new(a).join(b);
        Ok(Value::String(p.to_string_lossy().into_owned()))
    }

    /// base_name(p) — 마지막 경로 구성요소(file_name). 루트·`..` 등
    /// file_name이 없는 경로는 빈 문자열.
    fn builtin_base_name(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let p = Self::path_kind_arg(&args)?;
        let name = std::path::Path::new(p)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Value::String(name))
    }

    /// dir_name(p) — 부모 디렉터리(parent). 부모가 없으면 빈 문자열.
    fn builtin_dir_name(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let p = Self::path_kind_arg(&args)?;
        let dir = std::path::Path::new(p)
            .parent()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok(Value::String(dir))
    }

    /// is_link(p) — 심볼릭 링크 여부. symlink_metadata(링크 자체를
    /// 따라가지 않음). 경로가 없으면 false(is_dir/is_file과 동일 규약).
    fn builtin_is_link(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let p = Self::path_kind_arg(&args)?;
        Ok(Value::Bool(
            std::fs::symlink_metadata(p)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false),
        ))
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
        // →true vs if Some(0)→else). VM truthy()/LLVM co:truthy와 통일.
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

    /// 단항 수학 빌트인 공통 — int/float 인자를 f64로 받아 f를 적용.
    fn math_unary<F: Fn(f64) -> f64>(args: Vec<Value>, f: F) -> Result<Value, RuntimeError> {
        let v = &args[0];
        let x = match v {
            Value::Int(i) => *i as f64,
            Value::Float(fl) => *fl,
            _ => {
                return Err(RuntimeError::TypeMismatch {
                    expected: "int or float".to_string(),
                    found: v.type_name().to_string(),
                })
            }
        };
        Ok(Value::Float(f(x)))
    }

    fn builtin_floor(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::floor)
    }
    fn builtin_ceil(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::ceil)
    }
    fn builtin_round(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::round)
    }
    fn builtin_trunc(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::trunc)
    }
    fn builtin_exp(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::exp)
    }
    fn builtin_ln(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::ln)
    }
    fn builtin_log2(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::log2)
    }
    fn builtin_log10(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::log10)
    }
    fn builtin_sin(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::sin)
    }
    fn builtin_cos(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::cos)
    }
    fn builtin_tan(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::tan)
    }
    fn builtin_asin(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::asin)
    }
    fn builtin_acos(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::acos)
    }
    fn builtin_atan(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::atan)
    }
    fn builtin_sinh(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::sinh)
    }
    fn builtin_cosh(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::cosh)
    }
    fn builtin_tanh(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::tanh)
    }
    fn builtin_asinh(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::asinh)
    }
    fn builtin_acosh(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::acosh)
    }
    fn builtin_atanh(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::atanh)
    }

    /// 이항 수학 빌트인 — 두 인자를 f64로 받아 f(a,b)를 적용.
    /// atan2는 관례상 atan2(y, x) 순서(첫 인자가 y).
    fn math_binary<F: Fn(f64, f64) -> f64>(args: Vec<Value>, f: F) -> Result<Value, RuntimeError> {
        let a = args[0].to_float()?;
        let b = args[1].to_float()?;
        Ok(Value::Float(f(a, b)))
    }

    fn builtin_atan2(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_binary(args, f64::atan2)
    }
    fn builtin_hypot(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_binary(args, f64::hypot)
    }

    /// gcd/lcm 공통 — 유클리드 호제. u128 중간값으로 i64::MIN의
    /// 절댓값(2^63)도 정확히 다룬다. 반환은 항상 비음수.
    fn gcd_u128(a: i64, b: i64) -> u128 {
        let (mut x, mut y) = (a.unsigned_abs() as u128, b.unsigned_abs() as u128);
        while y != 0 {
            let t = x % y;
            x = y;
            y = t;
        }
        x
    }

    /// gcd(a, b) — to_int 도메인(int/float/char/bool). 결과가 i64를
    /// 넘는 유일한 경우(i64::MIN 둘)는 포화 — 실용상 도달 불가.
    fn builtin_gcd(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let g = Self::gcd_u128(args[0].to_int()?, args[1].to_int()?);
        Ok(Value::Int(g.min(i64::MAX as u128) as i64))
    }

    /// lcm(a, b) — |a|/gcd*|b| (항상 비음수). 어느 한쪽이 0이면 0.
    /// 오버플로는 sum/product와 동일하게 명시 오류.
    fn builtin_lcm(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let (a, b) = (args[0].to_int()?, args[1].to_int()?);
        let g = Self::gcd_u128(a, b);
        if g == 0 {
            return Ok(Value::Int(0));
        }
        let v = (a.unsigned_abs() as u128 / g) * (b.unsigned_abs() as u128);
        if v > i64::MAX as u128 {
            return Err(RuntimeError::Other("integer overflow".to_string()));
        }
        Ok(Value::Int(v as i64))
    }

    /// clamp(x, lo, hi) — min(max(x, lo), hi). f64::max/min은 NaN을
    /// 건너뛰는 IEEE maxNum/minNum 의미론(C fmax/fmin, LLVM maxnum과 동일).
    fn builtin_clamp(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let (x, lo, hi) = (
            args[0].to_float()?,
            args[1].to_float()?,
            args[2].to_float()?,
        );
        Ok(Value::Float(x.max(lo).min(hi)))
    }

    /// sign(x) — -1.0/0.0/1.0, NaN은 NaN 그대로(f64::signum 규약).
    fn builtin_sign(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::signum)
    }

    fn builtin_radians(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, |x| x.to_radians())
    }
    fn builtin_degrees(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, |x| x.to_degrees())
    }

    /// 문자열 함수형 래퍼 공통 — 첫 인자가 String이어야 한다.
    fn str_recv(v: &Value) -> Result<&String, RuntimeError> {
        match v {
            Value::String(s) => Ok(s),
            other => Err(RuntimeError::TypeMismatch {
                expected: "string".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }

    /// 비문자열 보조 인자 — 메서드판 display_in과 달리 symbols 없이
    /// display()로 변환한다(스칼라에선 동일 결과).
    fn str_arg(v: &Value) -> String {
        match v {
            Value::String(s) => s.clone(),
            other => other.display(),
        }
    }

    fn builtin_upper(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::String(Self::str_recv(&args[0])?.to_uppercase()))
    }
    fn builtin_lower(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::String(Self::str_recv(&args[0])?.to_lowercase()))
    }
    fn builtin_trim(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::String(Self::str_recv(&args[0])?.trim().to_string()))
    }
    fn builtin_replace(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let from = Self::str_arg(&args[1]);
        let to = Self::str_arg(&args[2]);
        Ok(Value::String(s.replace(from.as_str(), to.as_str())))
    }
    fn builtin_find(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let sub = Self::str_arg(&args[1]);
        // 메서드판과 동일 — len이 문자 수이므로 문자 인덱스로 통일.
        let idx = match s.find(sub.as_str()) {
            Some(b) => s[..b].chars().count() as i64,
            None => -1,
        };
        Ok(Value::Int(idx))
    }
    fn builtin_starts_with(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        Ok(Value::Bool(s.starts_with(Self::str_arg(&args[1]).as_str())))
    }
    fn builtin_ends_with(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        Ok(Value::Bool(s.ends_with(Self::str_arg(&args[1]).as_str())))
    }
    fn builtin_sub(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let start = args[1].to_int()? as usize;
        let end = args[2].to_int()? as usize;
        let chars: Vec<char> = s.chars().collect();
        if start > end || end > chars.len() {
            return Err(RuntimeError::IndexOutOfBounds {
                index: start as isize,
                size: chars.len(),
            });
        }
        Ok(Value::String(chars[start..end].iter().collect()))
    }
    fn builtin_chars(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::List(
            Self::str_recv(&args[0])?.chars().map(Value::Char).collect(),
        ))
    }
    /// `char_at(s, i)` — i번째 char 1문자열. i<0이면 len+i(리스트 규칙),
    /// 범위 밖은 IndexOutOfBounds. char 기반(멀티바이트 안전).
    fn builtin_char_at(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let chars: Vec<char> = s.chars().collect();
        let mut i = args[1].to_int()?;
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
    /// `concat(a, b)` — List+List는 연결 리스트, String+String은 연결 문자열.
    /// 원본은 불변(append와 동일 클론 규약). 혼합은 TypeMismatch.
    fn builtin_concat(args: Vec<Value>) -> Result<Value, RuntimeError> {
        match (&args[0], &args[1]) {
            (Value::List(a), Value::List(b)) => {
                let mut n = a.clone();
                n.extend(b.iter().cloned());
                Ok(Value::List(n))
            }
            (Value::String(a), Value::String(b)) => Ok(Value::String(format!("{a}{b}"))),
            _ => Err(RuntimeError::TypeMismatch {
                expected: "list+list or string+string".to_string(),
                found: format!("{}, {}", args[0].type_name(), args[1].type_name()),
            }),
        }
    }
    /// xorshift64* 상태 — 0이면 시작 시각 나노초로 시드한다(스레드 안전:
    /// Cell 대신 원자적 스왑 없이 단순 정적 초기화를 재계산). 다른 백엔드와
    /// 값은 비결정적으로 달라진다(범위·분포 동작만 parity 계약).
    fn rng_next() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static STATE: AtomicU64 = AtomicU64::new(0);
        let mut s = STATE.load(Ordering::Relaxed);
        if s == 0 {
            s = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos() as u64 ^ d.as_secs().wrapping_mul(0x9E3779B97F4A7C15))
                .unwrap_or(0x9E3779B97F4A7C15);
            if s == 0 {
                s = 0x9E3779B97F4A7C15;
            }
        }
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        STATE.store(s, Ordering::Relaxed);
        s
    }
    /// `random()` — Float [0,1). xorshift64* 상위 53비트 스케일.
    fn builtin_random(_args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::rng_next();
        Ok(Value::Float((s >> 11) as f64 / 9_007_199_254_740_992.0))
    }
    /// `randint(n)` — Int [0,n). s % n은 모듈로 편향이 있지만
    /// 장난감 언어 범위에서 수용(주석 명시 — 완전 균등은 거부 구간 재추출 필요).
    fn builtin_randint(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let n = args[0].to_int()?;
        if n <= 0 {
            return Err(RuntimeError::InvalidOperation(
                "randint: expected positive bound".to_string(),
            ));
        }
        Ok(Value::Int((Self::rng_next() % n.unsigned_abs()) as i64))
    }
    /// `mean(xs)` — Int/Float 리스트 평균(Float 반환). 빈 리스트는 오류
    /// (통계적 mean은 정의되지 않음 — 0 폴백 금지).
    fn builtin_mean(args: Vec<Value>) -> Result<Value, RuntimeError> {
        match &args[0] {
            Value::List(l) => {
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
            other => Err(RuntimeError::TypeMismatch {
                expected: "list".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }
    /// `remove_at(xs, i)` — i번째 원소가 빠진 새 리스트(원본 불변).
    /// i<0이면 len+i(char_at과 동일 규칙), 범위 밖은 IndexOutOfBounds.
    fn builtin_remove_at(args: Vec<Value>) -> Result<Value, RuntimeError> {
        match &args[0] {
            Value::List(l) => {
                let mut i = args[1].to_int()?;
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
            other => Err(RuntimeError::TypeMismatch {
                expected: "list".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }
    fn builtin_repeat(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let n = args[1].to_int()?;
        if n < 0 {
            return Err(RuntimeError::InvalidOperation(
                "repeat: negative count".to_string(),
            ));
        }
        Ok(Value::String(s.repeat(n as usize)))
    }
    /// `lines(s)` — Rust `str::lines` 의미론: \n/\r\n 분할, 끝 빈 줄 없음.
    fn builtin_lines(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::List(
            Self::str_recv(&args[0])?
                .lines()
                .map(|l| Value::String(l.to_string()))
                .collect(),
        ))
    }
    /// `words(s)` — 공백 연속을 하나로 보는 split_whitespace.
    fn builtin_words(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::List(
            Self::str_recv(&args[0])?
                .split_whitespace()
                .map(|w| Value::String(w.to_string()))
                .collect(),
        ))
    }
    /// `pad(s, width)` — width는 문자 수 기준, 부족분을 공백으로 우측 패딩.
    /// width <= len 또는 음수면 원문 그대로.
    fn builtin_pad(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let width = args[1].to_int()?;
        let len = s.chars().count() as i64;
        if width <= len {
            return Ok(Value::String(s.clone()));
        }
        Ok(Value::String(format!(
            "{}{}",
            s,
            " ".repeat((width - len) as usize)
        )))
    }
    /// `center(s, width)` — 좌우 대칭 패딩, 홀수 여분은 우측에 둔다.
    fn builtin_center(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let width = args[1].to_int()?;
        let len = s.chars().count() as i64;
        if width <= len {
            return Ok(Value::String(s.clone()));
        }
        let total = (width - len) as usize;
        let left = total / 2;
        Ok(Value::String(format!(
            "{}{}{}",
            " ".repeat(left),
            s,
            " ".repeat(total - left)
        )))
    }
    /// `capitalize(s)` — 첫 문자만 대문자, 나머지는 원문 유지.
    fn builtin_capitalize(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let mut chars = s.chars();
        let Some(first) = chars.next() else {
            return Ok(Value::String(String::new()));
        };
        Ok(Value::String(format!(
            "{}{}",
            first.to_uppercase(),
            chars.as_str()
        )))
    }
    fn builtin_str_to_int(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let t = s.trim();
        t.parse::<i64>()
            .map(Value::Int)
            .map_err(|_| RuntimeError::InvalidConversion {
                from: s.clone(),
                to: "Int".to_string(),
            })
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

    /// `__co_istask(v)` — v가 Task 핸들이거나 채널 대기 마커(ChanWait)면
    /// true. desugar된 async 코드의 await 분기 조건으로만 쓰인다.
    fn builtin_istask(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Bool(matches!(
            args.first(),
            Some(Value::Task(_) | Value::ChanWait(_))
        )))
    }

    /// `__co_suspend(awaitable, cont_fn, [args])` — 세그먼트 함수가 await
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
            Some(Value::List(items)) => items.to_vec(),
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
                "__co_suspend expects a task or channel wait as first argument".to_string(),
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

    /// sort_by/min_by/max_by 공통 — 키 리스트의 동종 판정.
    /// 반환 모드: 0=int, 1=num(int/float 혼합), 2=str, 3=char —
    /// LLVM co:list_sort_mode과 동일 인코딩. 혼합 키는 sort와 같은
    /// TypeMismatch.
    pub(crate) fn sort_key_mode(keys: &[Value]) -> Result<i64, RuntimeError> {
        let all_int = keys.iter().all(|v| matches!(v, Value::Int(_)));
        let all_num = keys
            .iter()
            .all(|v| matches!(v, Value::Int(_) | Value::Float(_)));
        let all_str = keys.iter().all(|v| matches!(v, Value::String(_)));
        let all_char = keys.iter().all(|v| matches!(v, Value::Char(_)));
        if all_int {
            Ok(0)
        } else if all_num {
            Ok(1)
        } else if all_str {
            Ok(2)
        } else if all_char {
            Ok(3)
        } else {
            Err(RuntimeError::TypeMismatch {
                expected: "comparable elements (int/float/string/char)".to_string(),
                found: "mixed".to_string(),
            })
        }
    }

    /// sort_key_mode가 보장한 동종 키 두 개의 Ordering.
    /// num 모드는 f64 partial_cmp — NaN은 Equal(sort와 동일).
    pub(crate) fn cmp_sort_keys(a: &Value, b: &Value, mode: i64) -> std::cmp::Ordering {
        match mode {
            0 => match (a, b) {
                (Value::Int(x), Value::Int(y)) => x.cmp(y),
                _ => std::cmp::Ordering::Equal,
            },
            1 => {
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
            }
            2 => match (a, b) {
                (Value::String(x), Value::String(y)) => x.cmp(y),
                _ => std::cmp::Ordering::Equal,
            },
            _ => match (a, b) {
                (Value::Char(x), Value::Char(y)) => x.cmp(y),
                _ => std::cmp::Ordering::Equal,
            },
        }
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

    /// `items(m)` — 맵을 (키, 값) 튜플 리스트로. `for (k,v) in m`의
    /// 열거 순서(iter_to_vec)와 동일하게 삽입 순서를 유지한다.
    fn builtin_map_items(args: Vec<Value>) -> Result<Value, RuntimeError> {
        match &args[0] {
            Value::Map(m) => Ok(Value::List(
                m.iter()
                    .map(|(k, v)| Value::Tuple(vec![Value::String(k.clone()), v.clone()]))
                    .collect(),
            )),
            other => Err(RuntimeError::TypeMismatch {
                expected: "map".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }

    /// `get_or(m, k, def)` — 키가 없으면 오류 대신 def를 반환한다.
    /// 키 정규화는 get/contains와 동일하게 display 문자열.
    fn builtin_map_get_or(args: Vec<Value>) -> Result<Value, RuntimeError> {
        match &args[0] {
            Value::Map(m) => {
                let key = args[1].display();
                Ok(m.get(&key).cloned().unwrap_or_else(|| args[2].clone()))
            }
            other => Err(RuntimeError::TypeMismatch {
                expected: "map".to_string(),
                found: other.type_name().to_string(),
            }),
        }
    }

    /// `merge(m1, m2)` — 새 맵을 반환한다(m1/m2 불변). 키 충돌 시
    /// m2 값이 우선하고, 기존 키의 위치는 m1 순서를 유지한다
    /// (IndexMap insert 의미론과 동일).
    fn builtin_map_merge(args: Vec<Value>) -> Result<Value, RuntimeError> {
        match (&args[0], &args[1]) {
            (Value::Map(m1), Value::Map(m2)) => {
                let mut out = m1.clone();
                for (k, v) in m2 {
                    out.insert(k.clone(), v.clone());
                }
                Ok(Value::Map(out))
            }
            (a, _) if !matches!(a, Value::Map(_)) => Err(RuntimeError::TypeMismatch {
                expected: "map".to_string(),
                found: a.type_name().to_string(),
            }),
            (_, b) => Err(RuntimeError::TypeMismatch {
                expected: "map".to_string(),
                found: b.type_name().to_string(),
            }),
        }
    }

    /// is_prime(n) — n<2는 false. 결정론적 밀러-라빈(u64 범위)으로
    /// 충분히 빠르다. to_int 도메인(int/float/char/bool).
    fn builtin_is_prime(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let n = args[0].to_int()?;
        Ok(Value::Bool(Self::is_prime_u64(n)))
    }

    /// next_prime(n) — n보다 큰 가장 작은 소수(엄격 부등호).
    /// next_prime(1)=2, next_prime(2)=3.
    fn builtin_next_prime(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let n = args[0].to_int()?;
        let mut c = n.saturating_add(1).max(2);
        loop {
            if Self::is_prime_u64(c) {
                return Ok(Value::Int(c));
            }
            c = c
                .checked_add(1)
                .ok_or_else(|| RuntimeError::Other("no prime greater than i64::MAX".to_string()))?;
        }
    }

    /// digits(n) — |n|의 십진 자릿수 리스트(큰 자리부터).
    /// digits(0)=[0], digits(-45)=[4,5].
    fn builtin_digits(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let n = args[0].to_int()?.unsigned_abs();
        if n == 0 {
            return Ok(Value::List(vec![Value::Int(0)]));
        }
        let mut ds = Vec::new();
        let mut v = n;
        while v > 0 {
            ds.push(Value::Int((v % 10) as i64));
            v /= 10;
        }
        ds.reverse();
        Ok(Value::List(ds))
    }

    /// u64 밀러-라빈 — <2^64 전 구간 결정론적(known base set).
    fn is_prime_u64(n: i64) -> bool {
        if n < 2 {
            return false;
        }
        let n = n as u64;
        for p in [2u64, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37] {
            if n == p {
                return true;
            }
            if n.is_multiple_of(p) {
                return false;
            }
        }
        // n-1 = d * 2^s
        let mut d = n - 1;
        let mut s = 0u32;
        while d & 1 == 0 {
            d >>= 1;
            s += 1;
        }
        // 결정론적 base 집합 (n < 2^64)
        'witness: for a in [2u64, 325, 9375, 28178, 450775, 9780504, 1795265022] {
            if a % n == 0 {
                continue;
            }
            let mut x = Self::pow_mod_u64(a % n, d, n);
            if x == 1 || x == n - 1 {
                continue;
            }
            for _ in 1..s {
                x = Self::mul_mod_u64(x, x, n);
                if x == n - 1 {
                    continue 'witness;
                }
            }
            return false;
        }
        true
    }

    fn pow_mod_u64(mut b: u64, mut e: u64, m: u64) -> u64 {
        let mut r = 1u64;
        while e > 0 {
            if e & 1 == 1 {
                r = Self::mul_mod_u64(r, b, m);
            }
            b = Self::mul_mod_u64(b, b, m);
            e >>= 1;
        }
        r
    }

    /// (a*b) mod m — u128 중간값으로 오버플로 없이.
    fn mul_mod_u64(a: u64, b: u64, m: u64) -> u64 {
        ((a as u128 * b as u128) % m as u128) as u64
    }

    /// count(haystack, needle) — 비중첩 부분문자열 출현 횟수.
    /// 빈 needle는 0.
    fn builtin_str_count(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let (h, n) = (Self::str_recv(&args[0])?, Self::str_recv(&args[1])?);
        if n.is_empty() {
            return Ok(Value::Int(0));
        }
        Ok(Value::Int(h.matches(n.as_str()).count() as i64))
    }

    /// pad_start(s, width) — 왼쪽 공백 패딩(pad의 좌측 판).
    /// width <= 문자 수면 원문 그대로.
    fn builtin_pad_start(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let width = args[1].to_int()?;
        let len = s.chars().count() as i64;
        if width <= len {
            return Ok(Value::String(s.clone()));
        }
        Ok(Value::String(format!(
            "{}{}",
            " ".repeat((width - len) as usize),
            s
        )))
    }

    /// title(s) — 각 단어의 첫 글자만 대문자(공백 경계 기준).
    fn builtin_title(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let mut out = String::with_capacity(s.len());
        let mut word_start = true;
        for c in s.chars() {
            if c.is_whitespace() {
                word_start = true;
                out.push(c);
            } else if word_start {
                out.extend(c.to_uppercase());
                word_start = false;
            } else {
                out.push(c);
            }
        }
        Ok(Value::String(out))
    }

    // ---- 수학 확장 4차 ----

    /// is_nan(x) — f64::is_nan. to_float 도메인(int/float).
    fn builtin_is_nan(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Bool(args[0].to_float()?.is_nan()))
    }

    /// is_inf(x) — f64::is_infinite. to_float 도메인.
    fn builtin_is_inf(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Bool(args[0].to_float()?.is_infinite()))
    }

    /// round_to(x, n) — n번째 소수 자리 반올림. n은 to_int 도메인,
    /// ±300으로 클램프(10^k가 f64 범위를 넘지 않게). 반환은 Float.
    fn builtin_round_to(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let x = args[0].to_float()?;
        let n = args[1].to_int()?.clamp(-300, 300);
        let p = 10f64.powf(n as f64);
        Ok(Value::Float((x * p).round() / p))
    }

    /// cbrt(x) — 세제곱근(음수도 실수 해). f64::cbrt.
    fn builtin_cbrt(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::cbrt)
    }

    // ---- 문자열 확장 4차 — partition/rpartition ----

    /// partition(s, sep) — 첫 매치 위치에서 (before, sep, after)
    /// 3-튜플. 미스매치 시 (s, "", ""). 빈 sep는 오류(split과 동일).
    fn builtin_partition(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::partition_impl(&args[0], &args[1], false)
    }

    /// rpartition(s, sep) — 마지막 매치 위치에서 (before, sep, after).
    /// 미스매치 시 ("", "", s).
    fn builtin_rpartition(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::partition_impl(&args[0], &args[1], true)
    }

    fn partition_impl(s: &Value, sep: &Value, last: bool) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(s)?;
        let sep = Self::str_recv(sep)?;
        if sep.is_empty() {
            return Err(RuntimeError::InvalidOperation(
                "partition: empty separator".to_string(),
            ));
        }
        let found = if last {
            s.rfind(sep.as_str())
        } else {
            s.find(sep.as_str())
        };
        match found {
            Some(i) => Ok(Value::Tuple(vec![
                Value::String(s[..i].to_string()),
                Value::String(sep.clone()),
                Value::String(s[i + sep.len()..].to_string()),
            ])),
            None => {
                let (b, m, a) = if last {
                    (String::new(), String::new(), s.clone())
                } else {
                    (s.clone(), String::new(), String::new())
                };
                Ok(Value::Tuple(vec![
                    Value::String(b),
                    Value::String(m),
                    Value::String(a),
                ]))
            }
        }
    }

    // ---- 수학 확장 5차 ----

    /// fmod(x, y) — C fmod 의미론(피제수 부호 유지). f64 `%` 연산자와 동일.
    fn builtin_fmod(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_binary(args, |a, b| a % b)
    }

    /// copysign(x, y) — x의 크기에 y의 부호를 붙인 값.
    fn builtin_copysign(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_binary(args, f64::copysign)
    }

    /// exp2(x) — 2^x. f64::exp2.
    fn builtin_exp2(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::exp2)
    }

    /// expm1(x) — e^x - 1 (정밀도 보존용). f64::exp_m1.
    fn builtin_expm1(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::exp_m1)
    }

    /// log1p(x) — ln(1+x) (정밀도 보존용). f64::ln_1p.
    fn builtin_log1p(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::ln_1p)
    }

    // ---- 문자열 확장 5차 ----

    /// strip_prefix(s, prefix) — prefix로 시작하면 제거, 아니면 원문.
    /// 빈 prefix는 제거할 것이 없어 원문 반환.
    fn builtin_strip_prefix(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let p = Self::str_recv(&args[1])?;
        Ok(Value::String(
            s.strip_prefix(p.as_str()).unwrap_or(s.as_str()).to_string(),
        ))
    }

    /// strip_suffix(s, suffix) — suffix로 끝나면 제거, 아니면 원문.
    fn builtin_strip_suffix(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let p = Self::str_recv(&args[1])?;
        Ok(Value::String(
            s.strip_suffix(p.as_str()).unwrap_or(s.as_str()).to_string(),
        ))
    }

    /// is_alpha(s) — 비어있지 않고 모든 문자가 알파벳이면 true.
    fn builtin_is_alpha(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        Ok(Value::Bool(
            !s.is_empty() && s.chars().all(|c| c.is_alphabetic()),
        ))
    }

    /// is_digit(s) — 비어있지 않고 모든 문자가 ASCII 숫자(0-9)면 true.
    fn builtin_is_digit(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        Ok(Value::Bool(
            !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()),
        ))
    }

    /// is_alnum(s) — 비어있지 않고 모든 문자가 영숫자면 true.
    fn builtin_is_alnum(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        Ok(Value::Bool(
            !s.is_empty() && s.chars().all(|c| c.is_alphanumeric()),
        ))
    }

    /// is_space(s) — 비어있지 않고 모든 문자가 공백이면 true.
    fn builtin_is_space(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        Ok(Value::Bool(
            !s.is_empty() && s.chars().all(|c| c.is_whitespace()),
        ))
    }

    // ---- 문자열 확장 6차 ----

    /// trim_start(s) — 선행 공백만 제거(trim의 좌측 판).
    fn builtin_trim_start(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        Ok(Value::String(s.trim_start().to_string()))
    }

    /// trim_end(s) — 후행 공백만 제거(trim의 우측 판).
    fn builtin_trim_end(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        Ok(Value::String(s.trim_end().to_string()))
    }

    /// chomp(s) — 끝의 단일 레코드 구분자 제거: "\\r\\n"은 한 단위로,
    /// "\\n" 또는 마지막 "\\r" 하나만 제거(Ruby chomp 규약).
    fn builtin_chomp(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let t = if let Some(x) = s.strip_suffix("\r\n") {
            x
        } else {
            s.strip_suffix('\n')
                .or_else(|| s.strip_suffix('\r'))
                .unwrap_or(s.as_str())
        };
        Ok(Value::String(t.to_string()))
    }

    /// swapcase(s) — 알파벳 대소문자 반전. 비ASCII는 해당 문자의
    /// 유니코드 매핑을 따른다.
    fn builtin_swapcase(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        Ok(Value::String(
            s.chars()
                .flat_map(|c| {
                    if c.is_uppercase() {
                        c.to_lowercase().collect::<Vec<_>>()
                    } else {
                        c.to_uppercase().collect::<Vec<_>>()
                    }
                })
                .collect(),
        ))
    }

    // ---- 수학 확장 6차 ----

    /// popcount(n) — i64의 두 번째 보수 u64 비트 중 1의 개수(0..64).
    /// to_int 도메인 — float/char/bool도 정수 변환 후 비트 해석.
    fn builtin_popcount(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Int(args[0].to_int()?.count_ones() as i64))
    }

    /// clz(n) — u64 표현의 선행 0 비트 수. clz(0)=64.
    fn builtin_clz(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Int((args[0].to_int()? as u64).leading_zeros() as i64))
    }

    /// ctz(n) — u64 표현의 후행 0 비트 수. ctz(0)=64.
    fn builtin_ctz(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Int(
            (args[0].to_int()? as u64).trailing_zeros() as i64
        ))
    }

    /// fma(x, y, z) — x*y+z 융합 곱셈-덧셈(중간 반올림 없음, f64).
    fn builtin_fma(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let (x, y, z) = (
            args[0].to_float()?,
            args[1].to_float()?,
            args[2].to_float()?,
        );
        Ok(Value::Float(f64::mul_add(x, y, z)))
    }

    // ---- 수학 확장 7차 ----

    /// fract(x) — 소수부(x - trunc(x)). f64 도메인.
    fn builtin_fract(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::fract)
    }

    /// recip(x) — 1/x. recip(0)=inf (IEEE, f64::recip과 동일).
    fn builtin_recip(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::recip)
    }

    /// log(x, base) — 임의 밑 로그 f64::log(base). x<=0 또는 base<=0이면
    /// NaN(IEEE 규약 — ln과 달리 도메인 오류를 내지 않는다).
    fn builtin_log(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_binary(args, |x, b| x.log(b))
    }

    /// div_euclid/rem_euclid 공통 — to_int 도메인 i64 유클리드 나눗셈.
    /// b==0은 일반 나눗셈과 같은 DivisionByZero, i64::MIN/-1 오버플로는
    /// checked_*의 None → integer overflow.
    fn euclid_int(args: Vec<Value>, f: fn(i64, i64) -> Option<i64>) -> Result<Value, RuntimeError> {
        let (a, b) = (args[0].to_int()?, args[1].to_int()?);
        if b == 0 {
            return Err(RuntimeError::DivisionByZero);
        }
        f(a, b)
            .map(Value::Int)
            .ok_or_else(|| RuntimeError::Other("integer overflow".to_string()))
    }

    /// div_euclid(a, b) — a.div_euclid(b): b의 부호를 따르는 최소 비음수
    /// 나머지를 갖는 몫.
    fn builtin_div_euclid(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::euclid_int(args, i64::checked_div_euclid)
    }

    /// rem_euclid(a, b) — a.rem_euclid(b): 항상 [0, |b|) 범위.
    fn builtin_rem_euclid(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::euclid_int(args, i64::checked_rem_euclid)
    }

    // ---- 수학 확장 8차 ----

    /// round_ties_even(x) — 뱅커 반올림(rint 규약). f64 도메인.
    fn builtin_round_ties_even(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::round_ties_even)
    }

    /// next_up(x)/next_down(x) — 인접 f64. next_up(inf)=inf,
    /// next_down(-inf)=-inf (IEEE nextafter 규약).
    fn builtin_next_up(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::next_up)
    }
    fn builtin_next_down(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Self::math_unary(args, f64::next_down)
    }

    /// is_finite(x) — 유한 f64인가. to_float 도메인(int는 항상 true).
    fn builtin_is_finite(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Bool(args[0].to_float()?.is_finite()))
    }

    /// signbit(x) — 부호 비트(-0.0과 음수 NaN도 true). to_float 도메인.
    fn builtin_signbit(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Bool(args[0].to_float()?.is_sign_negative()))
    }

    // ---- 문자열 확장 8차 ----

    /// case_words(s) — heck식 ASCII 단어 분할. 경계 규칙:
    /// 1) 비영숫자(ASCII alnum 외)는 구분자,
    /// 2) 소문자/숫자 → 대문자 전이,
    /// 3) 대문자 런 뒤 소문자가 오면 그 대문자에서 분할("HTTPServer"
    ///    → "HTTP","Server" — "ABc"는 "A","Bc").
    ///
    /// 비ASCII 문자는 구분자로 취급한다(ASCII parity 규약).
    fn case_words(s: &str) -> Vec<String> {
        let chars: Vec<char> = s.chars().collect();
        let mut words = Vec::new();
        let mut cur = String::new();
        let mut prev: Option<char> = None;
        for (i, &c) in chars.iter().enumerate() {
            if !c.is_ascii_alphanumeric() {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
                prev = None;
                continue;
            }
            let next_is_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            let boundary = match prev {
                Some(p) => {
                    c.is_ascii_uppercase()
                        && (p.is_ascii_lowercase()
                            || p.is_ascii_digit()
                            || (p.is_ascii_uppercase() && next_is_lower))
                }
                None => false,
            };
            if boundary {
                words.push(std::mem::take(&mut cur));
            }
            cur.push(c);
            prev = Some(c);
        }
        if !cur.is_empty() {
            words.push(cur);
        }
        words
    }

    /// case_cap(w) — 첫 글자 대문자 + 나머지 소문자(ASCII).
    fn case_cap(w: &str) -> String {
        let mut it = w.chars();
        match it.next() {
            Some(f) => {
                let mut out = String::with_capacity(w.len());
                out.push(f.to_ascii_uppercase());
                out.extend(it.as_str().chars().map(|c| c.to_ascii_lowercase()));
                out
            }
            None => String::new(),
        }
    }

    /// 케이스 변환 공통 — mode 0=snake('_') 1=camel 2=pascal 3=kebab('-').
    /// 단어는 소문자로 정규화 후 결합한다.
    fn case_join(s: &str, mode: u8) -> String {
        let words = Self::case_words(s);
        match mode {
            1 => {
                let mut out = String::new();
                for (i, w) in words.iter().enumerate() {
                    if i == 0 {
                        out.push_str(&w.to_ascii_lowercase());
                    } else {
                        out.push_str(&Self::case_cap(w));
                    }
                }
                out
            }
            2 => words.iter().map(|w| Self::case_cap(w)).collect(),
            0 | 3 => {
                let sep = if mode == 0 { '_' } else { '-' };
                words
                    .iter()
                    .map(|w| w.to_ascii_lowercase())
                    .collect::<Vec<_>>()
                    .join(&sep.to_string())
            }
            _ => String::new(),
        }
    }

    fn builtin_snake_case(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::String(Self::case_join(Self::str_recv(&args[0])?, 0)))
    }
    fn builtin_camel_case(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::String(Self::case_join(Self::str_recv(&args[0])?, 1)))
    }
    fn builtin_pascal_case(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::String(Self::case_join(Self::str_recv(&args[0])?, 2)))
    }
    fn builtin_kebab_case(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::String(Self::case_join(Self::str_recv(&args[0])?, 3)))
    }

    /// common_prefix(a, b) — 공통 접두사(문자 단위, UTF-8 안전).
    fn builtin_common_prefix(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let a = Self::str_recv(&args[0])?;
        let b = Self::str_recv(&args[1])?;
        let n = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
        Ok(Value::String(a.chars().take(n).collect()))
    }

    /// common_suffix(a, b) — 공통 접미사(문자 단위).
    fn builtin_common_suffix(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let a: Vec<char> = Self::str_recv(&args[0])?.chars().collect();
        let b: Vec<char> = Self::str_recv(&args[1])?.chars().collect();
        let n = a
            .iter()
            .rev()
            .zip(b.iter().rev())
            .take_while(|(x, y)| x == y)
            .count();
        Ok(Value::String(a[a.len() - n..].iter().collect()))
    }

    // ---- 문자열 확장 7차 ----

    /// is_upper(s)/is_lower(s) — 비어있지 않고, 케이스 있는 문자가
    /// 하나 이상 있으며 그 전부가 해당 케이스(Python isupper/islower
    /// 규약 — 숫자·기호·비케이스 문자는 무시). 인터프리터는 유니코드
    /// is_uppercase/is_lowercase — LLVM/C는 ASCII 한정(upper/title과
    /// 동일 parity 한계).
    fn case_check(s: &str, want_upper: bool) -> bool {
        let mut has_cased = false;
        for c in s.chars() {
            if c.is_uppercase() {
                has_cased = true;
                if !want_upper {
                    return false;
                }
            } else if c.is_lowercase() {
                has_cased = true;
                if want_upper {
                    return false;
                }
            }
        }
        has_cased
    }

    fn builtin_is_upper(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Bool(Self::case_check(
            Self::str_recv(&args[0])?,
            true,
        )))
    }

    fn builtin_is_lower(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Bool(Self::case_check(
            Self::str_recv(&args[0])?,
            false,
        )))
    }

    /// is_ascii(s) — 모든 바이트가 ASCII(<128). 빈 문자열은 true.
    fn builtin_is_ascii(args: Vec<Value>) -> Result<Value, RuntimeError> {
        Ok(Value::Bool(Self::str_recv(&args[0])?.is_ascii()))
    }

    /// expandtabs(s, n) — 탭을 다음 탭 정지 위치까지의 공백으로 확장.
    /// 열 진행은 바이트 단위(LLVM/C 백엔드와 동일 규약 — 멀티바이트는
    /// 바이트 수만큼 전진). 삽입되는 것은 ASCII 공백뿐이라 UTF-8이
    /// 깨지지 않는다(0x09는 멀티바이트 시퀀스에 나타나지 않음).
    /// n은 to_int 도메인, n<1은 오류.
    fn builtin_expandtabs(args: Vec<Value>) -> Result<Value, RuntimeError> {
        let s = Self::str_recv(&args[0])?;
        let n = args[1].to_int()?;
        if n < 1 {
            return Err(RuntimeError::Other(
                "expandtabs: tab size must be positive".to_string(),
            ));
        }
        let n = n as usize;
        let mut out = Vec::with_capacity(s.len());
        let mut col = 0usize;
        for &b in s.as_bytes() {
            if b == b'\t' {
                let spaces = n - (col % n);
                out.extend(std::iter::repeat_n(b' ', spaces));
                col += spaces;
            } else {
                out.push(b);
                col += 1;
            }
        }
        // 원본이 유효 UTF-8이고 ASCII 공백만 삽입했으므로 항상 성공.
        Ok(Value::String(String::from_utf8(out).unwrap()))
    }
}

/// Convert one interpreter value into the co-gui ABI. Unsupported shapes are
/// rejected rather than silently dropped, so a bad call fails at the boundary.
fn gui_value_from(value: Value) -> Result<co_gui::GuiValue, RuntimeError> {
    Ok(match value {
        Value::Unit => co_gui::GuiValue::Nil,
        Value::Bool(v) => co_gui::GuiValue::Bool(v),
        Value::Int(v) => co_gui::GuiValue::Int(v),
        Value::Float(v) => co_gui::GuiValue::Float(v),
        Value::String(v) => co_gui::GuiValue::Str(v),
        Value::Char(v) => co_gui::GuiValue::Str(v.to_string()),
        Value::List(items) => co_gui::GuiValue::List(
            items
                .into_iter()
                .map(gui_value_from)
                .collect::<Result<_, _>>()?,
        ),
        Value::Map(map) => co_gui::GuiValue::Map(
            map.into_iter()
                .map(|(k, v)| Ok((k, gui_value_from(v)?)))
                .collect::<Result<_, RuntimeError>>()?,
        ),
        other => {
            return Err(RuntimeError::InvalidOperation(format!(
                "GUI calls cannot take a value of type `{}`",
                other.type_name()
            )))
        }
    })
}

/// Convert a co-gui result into an interpreter value.
fn gui_value_to(value: co_gui::GuiValue) -> Value {
    match value {
        co_gui::GuiValue::Nil => Value::Unit,
        co_gui::GuiValue::Bool(v) => Value::Bool(v),
        co_gui::GuiValue::Int(v) => Value::Int(v),
        co_gui::GuiValue::Float(v) => Value::Float(v),
        co_gui::GuiValue::Str(v) => Value::String(v),
        co_gui::GuiValue::List(items) => Value::List(items.into_iter().map(gui_value_to).collect()),
        co_gui::GuiValue::Map(entries) => Value::Map(
            entries
                .into_iter()
                .map(|(k, v)| (k, gui_value_to(v)))
                .collect(),
        ),
    }
}

/// Convert interpreter values to the value-only GUI ABI, dispatch, and convert
/// the result back. GUI calls are synchronous and never re-enter evaluation,
/// so this bridge needs no environment.
pub(crate) fn call_gui(name: &str, args: Vec<Value>) -> Result<Value, RuntimeError> {
    let gui_args = args
        .into_iter()
        .map(gui_value_from)
        .collect::<Result<Vec<_>, _>>()?;
    let result = co_gui::dispatch(name, &gui_args)
        .map_err(|e| RuntimeError::InvalidOperation(format!("{name}: {e}")))?;
    Ok(gui_value_to(result))
}
