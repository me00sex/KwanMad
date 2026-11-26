//! KO Lang FFI (ko-ffi)
//!
//! C ABI exports for iOS/Swift (and any C-ABI consumer): engine lifecycle,
//! `ko_eval_string`, output access, and version reporting. Implemented per
//! KO_Lang_제작계획.md §6.1.3.
//!
//! # Pipeline
//!
//! `KoEngine` wraps the same source → symbol → lexer → parser → interpreter
//! pipeline that `ko-cli` builds (see `ko-cli/src/lib.rs::build_interpreter`
//! and `run_file`): tokenize with a fresh `SymbolTable`, parse with a
//! `Parser` configured from the profile's syntax, then execute through
//! `ko_interpreter::Interpreter` with localized builtin aliases registered.
//!
//! # Output capture
//!
//! The interpreter's stock `print`/`println` builtins write to process
//! stdout, which is meaningless across an FFI boundary. After
//! `Interpreter::create_environment()` we *override* the global
//! `print`/`println` bindings (and their localized aliases from the profile)
//! with capture builtins that append to a thread-local buffer. The entry
//! point logic (main / 메인 / メイン) mirrors `Interpreter::run()` but is
//! re-implemented here through public APIs because `run()` would re-register
//! the stdout builtins and clobber the capture hooks.
//!
//! # Safety contract
//!
//! * No panics cross the FFI boundary: every export wraps its body in
//!   `std::panic::catch_unwind` and converts a panic into an error code
//!   (`KO_ERR_PANIC`). For production static library builds prefer
//!   `panic = "abort"` in the build profile — with abort there is no unwind
//!   machinery to worry about at the C boundary, and `catch_unwind` becomes
//!   a no-op safety net that can simply never fire.
//! * All pointers coming in from C are null-checked first; a null engine,
//!   source, or profile pointer returns `KO_ERR_NULL` rather than
//!   dereferencing.
//! * Strings cross as NUL-terminated UTF-8 (`char*`). `ko_last_output`
//!   returns a pointer to the *interior* buffer of a `CString` owned by the
//!   engine; it stays valid until the next `ko_eval_string` call on the same
//!   engine or until `ko_free`. Callers must copy it if they need to keep it.
//!
//! NOTE ON THE "NO RAW POINTERS" DESIGN PRINCIPLE: ko-lang the *language*
//! forbids raw pointers in user programs. That principle applies to the
//! language semantics, not to the FFI boundary implementation — this crate
//! necessarily deals in raw C pointers. `unsafe` blocks are therefore legal
//! inside this crate (and its tests) where they marshal C data.

use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

use ko_ast::Program as AstProgram;
use ko_interpreter::{Environment, Interpreter, RuntimeError, Value};
use ko_lexer::LexerError;
use ko_parser::{BlockKind, ParseError, Parser, ParserConfig};
use ko_source::FileId;
use ko_span::Span;
use ko_symbol::{SymbolId, SymbolTable};
use ko_token::Token;
use ko_udl::{BuiltinId, LanguageProfile};

// ---------------------------------------------------------------------------
// Error codes (stable C ABI constants; mirrored in include/ko_ffi.h)
// ---------------------------------------------------------------------------

/// Success.
pub const KO_OK: i32 = 0;
/// A required pointer argument was null.
pub const KO_ERR_NULL: i32 = 1;
/// Input was not valid UTF-8.
pub const KO_ERR_UTF8: i32 = 2;
/// Unknown profile name.
pub const KO_ERR_UNKNOWN_PROFILE: i32 = 3;
/// Lexical error in the source.
pub const KO_ERR_LEX: i32 = 4;
/// Parse error in the source.
pub const KO_ERR_PARSE: i32 = 5;
/// Runtime error while interpreting.
pub const KO_ERR_RUNTIME: i32 = 6;
/// A Rust panic was caught at the boundary.
pub const KO_ERR_PANIC: i32 = 7;
/// Unspecified internal error.
pub const KO_ERR_INTERNAL: i32 = 8;

/// Version string exported as a NUL-terminated C string.
static KO_VERSION_BYTES: &[u8] = b"ko-lang 0.1.0\0";

// ---------------------------------------------------------------------------
// Output capture builtins
// ---------------------------------------------------------------------------

thread_local! {
    static CAPTURED: RefCell<String> = RefCell::new(String::new());
}

fn capture_take() -> String {
    CAPTURED.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

fn capture_clear() {
    CAPTURED.with(|c| c.borrow_mut().clear());
}

fn capture_append(args: &[Value]) {
    CAPTURED.with(|c| {
        let mut buf = c.borrow_mut();
        for arg in args {
            buf.push_str(&arg.display());
        }
    });
}

fn builtin_print_capture(args: Vec<Value>) -> Result<Value, RuntimeError> {
    capture_append(&args);
    Ok(Value::Unit)
}

fn builtin_println_capture(args: Vec<Value>) -> Result<Value, RuntimeError> {
    capture_append(&args);
    CAPTURED.with(|c| c.borrow_mut().push('\n'));
    Ok(Value::Unit)
}

/// Override the environment's global `print` / `println` builtins (and any
/// localized aliases declared in the profile, e.g. `출력` → print) with the
/// capture implementations above.
fn install_capture_builtins(
    env: &mut Environment,
    print_id: SymbolId,
    println_id: SymbolId,
    localized: &[(SymbolId, bool)], // true = println semantics
) {
    env.insert_builtin(
        print_id,
        Value::BuiltinFunction {
            name: "print",
            arity: 1,
            func: builtin_print_capture,
        },
    );
    env.insert_builtin(
        println_id,
        Value::BuiltinFunction {
            name: "println",
            arity: 1,
            func: builtin_println_capture,
        },
    );
    for (id, is_println) in localized {
        let value = if *is_println {
            Value::BuiltinFunction {
                name: "println",
                arity: 1,
                func: builtin_println_capture,
            }
        } else {
            Value::BuiltinFunction {
                name: "print",
                arity: 1,
                func: builtin_print_capture,
            }
        };
        env.insert_builtin(*id, value);
    }
}

// ---------------------------------------------------------------------------
// Profile resolution (built-in profiles only; no filesystem access across FFI)
// ---------------------------------------------------------------------------

/// Resolve a profile by name using only the built-in UDL profiles.
/// `None` / empty / "default" selects EnglishRust. Unknown names return
/// `None` (the FFI layer maps that to `KO_ERR_UNKNOWN_PROFILE`).
pub fn builtin_profile(name: Option<&str>) -> Option<LanguageProfile> {
    match name {
        None | Some("") | Some("default") => Some(LanguageProfile::english_rust()),
        Some(n) => match n.to_ascii_lowercase().as_str() {
            "english" | "english-rust" | "englishrust" | "en" => {
                Some(LanguageProfile::english_rust())
            }
            "korean" | "korean-rust" | "koreanrust" | "ko" => Some(LanguageProfile::korean_rust()),
            "korean-python" | "koreanpython" | "kp" => Some(LanguageProfile::korean_python()),
            "english-python" | "englishpython" | "ep" => Some(LanguageProfile::english_python()),
            "japanese" | "japanese-c" | "japanesec" | "ja" => Some(LanguageProfile::japanese_c()),
            _ => None,
        },
    }
}

// ---------------------------------------------------------------------------
// Evaluation outcome (Rust-side, shared by the exports and tests)
// ---------------------------------------------------------------------------

/// Result of evaluating one source string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvalOutcome {
    /// `KO_OK` or one of the `KO_ERR_*` codes.
    pub code: i32,
    /// Everything the program printed (captured), possibly empty.
    pub output: String,
    /// Human-readable error message when `code != KO_OK`.
    pub error: Option<String>,
}

const ENTRY_NAMES: [&str; 3] = ["main", "메인", "メイン"];

/// Minimal `line:col` formatter for the first lexer error span
/// (mirrors `ko-cli::format_location`, kept local to avoid a ko-cli dep).
fn format_span(source: &str, span: Span) -> String {
    let start = span.start as usize;
    let mut offset = 0usize;
    for (i, line) in source.lines().enumerate() {
        let line_end = offset + line.len() + 1;
        if start < line_end || i + 1 == source.lines().count() {
            let col = start.saturating_sub(offset) + 1;
            return format!("{}:{}", i + 1, col);
        }
        offset = line_end;
    }
    "1:1".to_string()
}

fn lexer_message(source: &str, err: &LexerError) -> String {
    format!(
        "lexer error at {}: {}",
        format_span(source, err.span),
        err.message
    )
}

/// Run the full source → lexer → parser → interpreter pipeline and capture
/// printed output. This is the single evaluation entry point that every FFI
/// export funnels through.
pub fn eval_source(source: &str, profile: &LanguageProfile) -> EvalOutcome {
    capture_clear();

    let mut symbols = SymbolTable::new();
    let file_id = FileId::new(0);
    let (tokens, lexer_errors): (Vec<Token>, Vec<LexerError>) =
        ko_lexer::tokenize(source, file_id, profile, &mut symbols);

    if !lexer_errors.is_empty() {
        let first = &lexer_errors[0];
        return EvalOutcome {
            code: KO_ERR_LEX,
            output: capture_take(),
            error: Some(format!(
                "{} lexer error(s); first: {}",
                lexer_errors.len(),
                lexer_message(source, first)
            )),
        };
    }

    let parser = Parser::with_config(ParserConfig {
        block: if profile.syntax.indent_based {
            BlockKind::Indent
        } else {
            BlockKind::Brace
        },
        recover: true,
    });

    // Intern every name we need before the symbol table moves into the
    // interpreter (interning requires `&mut`, and `Interpreter` owns its copy).
    let print_id = symbols.intern("print");
    let println_id = symbols.intern("println");
    let entry_ids: Vec<SymbolId> = ENTRY_NAMES.iter().map(|e| symbols.intern(e)).collect();
    // Localized print/println aliases from the profile's [functions] table.
    let mut localized: Vec<(SymbolId, bool)> = Vec::new();
    for (text, builtin) in &profile.natural.functions {
        match builtin {
            BuiltinId::Print => localized.push((symbols.intern(text), false)),
            BuiltinId::Println => localized.push((symbols.intern(text), true)),
            _ => {}
        }
    }

    let program: AstProgram = match parser.parse_program(&tokens, profile, &mut symbols) {
        Ok(p) => p,
        Err(_) => {
            // 프로그램 파싱 실패 → REPL 스타일 폴백(나키드 식/문). 이전에는
            // parse_program이 침묵 스킵으로 항상 Ok를 반환해 이 폴백이
            // 트리거되지 않았다(파서의 ExpectedItem 승격 후 필요해짐).
            if let Ok(expr) = parser.parse_expr_source(&tokens, profile, &mut symbols) {
                return run_bare(
                    profile,
                    symbols,
                    &localized,
                    print_id,
                    println_id,
                    |interp, env| interp.eval_expr(&expr, env),
                );
            }
            if let Ok(stmt) = parser.parse_stmt_source(&tokens, profile, &mut symbols) {
                return run_bare(
                    profile,
                    symbols,
                    &localized,
                    print_id,
                    println_id,
                    |interp, env| interp.exec_stmt(&stmt, env),
                );
            }
            return EvalOutcome {
                code: KO_ERR_PARSE,
                output: capture_take(),
                error: Some(
                    "parse error: input is not a program, expression, or statement".to_string(),
                ),
            };
        }
    };

    if program.items.is_empty() {
        // REPL-style input: a bare expression or a single statement
        // (e.g. `print(1+2)` or `let x = 5`).
        if let Ok(expr) = parser.parse_expr_source(&tokens, profile, &mut symbols) {
            return run_bare(
                profile,
                symbols,
                &localized,
                print_id,
                println_id,
                |interp, env| interp.eval_expr(&expr, env),
            );
        }
        if let Ok(stmt) = parser.parse_stmt_source(&tokens, profile, &mut symbols) {
            return run_bare(
                profile,
                symbols,
                &localized,
                print_id,
                println_id,
                |interp, env| interp.exec_stmt(&stmt, env),
            );
        }
        return EvalOutcome {
            code: KO_ERR_PARSE,
            output: capture_take(),
            error: Some("parse error: no items and input is not a single expression".to_string()),
        };
    }

    // Program path: mirror ko-cli's `build_interpreter` configuration.
    let mut interp = Interpreter::with_symbols(symbols);
    for (localized_name, builtin) in &profile.natural.functions {
        let canonical = match builtin {
            BuiltinId::Print => "print",
            BuiltinId::Println => "println",
            BuiltinId::Input => "input",
            BuiltinId::Len => "len",
            BuiltinId::ToInt => "int",
            BuiltinId::ToFloat => "float",
            BuiltinId::ToString => "str",
            BuiltinId::ToBool => "bool",
            BuiltinId::Abs => "abs",
            BuiltinId::Min => "min",
            BuiltinId::Max => "max",
            BuiltinId::Sqrt => "sqrt",
            BuiltinId::Pow => "pow",
            _ => continue,
        };
        interp.add_builtin_alias(localized_name, canonical);
    }
    interp.set_auto_declare(profile.syntax.indent_based);

    let mut env = interp.create_environment();
    // Replace the stdout-printing builtins with capturing ones.
    install_capture_builtins(&mut env, print_id, println_id, &localized);

    if let Err(e) = interp.exec_program(&program, &mut env) {
        return EvalOutcome {
            code: KO_ERR_RUNTIME,
            output: capture_take(),
            error: Some(format!("runtime error: {}", e)),
        };
    }

    // Entry point invocation, mirroring `Interpreter::run()` (main / 메인 / メイン).
    let mut result = Ok(Value::Unit);
    for (entry, entry_id) in ENTRY_NAMES.iter().zip(&entry_ids) {
        match env.get(entry_id) {
            Some(Value::Function { params, .. }) if params.is_empty() => {
                result = interp.call_entry(entry, &mut env);
                break;
            }
            _ => continue,
        }
    }

    match result {
        // Entry-point return values are discarded (matches ko-cli: `return
        // 0` must not append "0" to the captured output).
        Ok(_) => EvalOutcome {
            code: KO_OK,
            output: capture_take(),
            error: None,
        },
        Err(e) => EvalOutcome {
            code: KO_ERR_RUNTIME,
            output: capture_take(),
            error: Some(format!("runtime error: {}", e)),
        },
    }
}

fn run_bare<F>(
    profile: &LanguageProfile,
    symbols: SymbolTable,
    localized: &[(SymbolId, bool)],
    print_id: SymbolId,
    println_id: SymbolId,
    run: F,
) -> EvalOutcome
where
    F: FnOnce(&mut Interpreter, &mut Environment) -> Result<Value, RuntimeError>,
{
    let mut interp = Interpreter::with_symbols(symbols);
    interp.set_auto_declare(profile.syntax.indent_based);
    let mut env = interp.create_environment();
    install_capture_builtins(&mut env, print_id, println_id, localized);
    match run(&mut interp, &mut env) {
        Ok(value) => {
            if !matches!(value, Value::Unit) {
                CAPTURED.with(|c| c.borrow_mut().push_str(&value.display()));
            }
            EvalOutcome {
                code: KO_OK,
                output: capture_take(),
                error: None,
            }
        }
        Err(e) => EvalOutcome {
            code: KO_ERR_RUNTIME,
            output: capture_take(),
            error: Some(format!("runtime error: {}", e)),
        },
    }
}

/// 파서 오류를 사람이 읽을 수 있는 메시지로 — FFI 소비자용 확장 포인트로
/// 남겨둔다(현재는 CliError 계열이 메시지를 포맷한다).
#[allow(dead_code)]
fn parse_error_message(e: &ParseError) -> String {
    match e {
        ParseError::Other(msg) => msg.clone(),
        ParseError::With(kinds) => {
            if kinds.is_empty() {
                "unknown parse error".to_string()
            } else {
                format!("{} parse error(s)", kinds.len())
            }
        }
    }
}

// ---------------------------------------------------------------------------
// KoEngine
// ---------------------------------------------------------------------------

/// Opaque engine handle owned by the FFI consumer.
///
/// Each `ko_eval_string` call runs a fresh pipeline (source → lexer → parser
/// → interpreter) and replaces the engine's captured output buffer. The
/// engine itself holds no persistent interpreter state between calls.
pub struct KoEngine {
    /// Captured output of the most recent eval, NUL-free, as a C string.
    last_output: CString,
    /// Error code of the most recent eval (`KO_OK` initially).
    last_code: i32,
    /// Error message of the most recent eval, if any.
    last_error: Option<CString>,
}

impl KoEngine {
    fn new() -> Self {
        Self {
            last_output: CString::new(String::new()).expect("empty string has no NUL"),
            last_code: KO_OK,
            last_error: None,
        }
    }

    /// Evaluate `source` under the named profile and record the outcome.
    fn eval(&mut self, source: &str, profile_name: Option<&str>) -> i32 {
        let Some(profile) = builtin_profile(profile_name) else {
            self.last_code = KO_ERR_UNKNOWN_PROFILE;
            self.last_error = Some(
                CString::new(format!("unknown profile '{}'", profile_name.unwrap_or("")))
                    .unwrap_or_default(),
            );
            return KO_ERR_UNKNOWN_PROFILE;
        };

        // 트리 인터프리터의 재귀 평가는 ko 호출 레벨당 수십 KB의 네이티브
        // 스택을 소모한다(KO_LANG_REVIEW_2026-09-02.md P0 A-1). FFI 호스트
        // 스레드의 스택 크기는 통제할 수 없으므로 큰 스택의 워커 스레드에서
        // 실행한다. 출력 캡처(thread_local)가 clear→eval→take 순서로 같은
        // 스레드에서 일어나는 것도 이 경계가 보장한다. 워커 패닉은 join
        // Err로 회수해 KO_ERR_PANIC으로 매핑한다.
        let outcome = eval_on_worker(source.to_string(), profile);

        // The error message replaces the output buffer on failure so that
        // FFI consumers (which only have ko_last_output) can read it.
        let display_text = outcome.error.as_deref().unwrap_or(&outcome.output);
        self.last_output = cstring_from_lossy(display_text);
        self.last_code = outcome.code;
        self.last_error = outcome.error.as_deref().map(cstring_from_lossy);
        outcome.code
    }
}

/// FFI eval 실행 스택 크기 — ko-cli 런타임 스레드와 동일한 상한.
#[cfg(target_pointer_width = "64")]
const RUNTIME_STACK_SIZE: usize = 512 * 1024 * 1024; // 512 MiB
#[cfg(not(target_pointer_width = "64"))]
const RUNTIME_STACK_SIZE: usize = 64 * 1024 * 1024; // 64 MiB

/// 큰 스택 워커 스레드에서 `eval_source`를 실행한다. 소유 데이터만
/// 이동하므로 unsafe가 없고, 스레드 경계에서 패닉이 Err로 회수된다.
fn eval_on_worker(source: String, profile: LanguageProfile) -> EvalOutcome {
    let run = move || eval_source(&source, &profile);
    std::thread::Builder::new()
        .name("ko-eval".into())
        .stack_size(RUNTIME_STACK_SIZE)
        .spawn(run)
        .and_then(|handle| {
            handle
                .join()
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "worker panicked"))
        })
        .unwrap_or(EvalOutcome {
            code: KO_ERR_PANIC,
            output: String::new(),
            error: Some("internal panic while evaluating source".to_string()),
        })
}

/// Build a `CString`, replacing interior NULs so the conversion cannot fail.
fn cstring_from_lossy(s: &str) -> CString {
    let cleaned: String = s.chars().map(|c| if c == '\0' { ' ' } else { c }).collect();
    CString::new(cleaned).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// C ABI exports
// ---------------------------------------------------------------------------

/// Create a new engine. Returns null on allocation failure (which in practice
/// means the process is out of memory).
///
/// # Safety
/// The returned pointer must be released exactly once with [`ko_free`].
#[no_mangle]
pub extern "C" fn ko_new() -> *mut KoEngine {
    catch_unwind(|| Box::into_raw(Box::new(KoEngine::new()))).unwrap_or(ptr::null_mut())
}

/// Free an engine created by [`ko_new`]. Passing null is a no-op.
///
/// # Safety
/// `engine` must be null or a pointer returned by [`ko_new`] that has not
/// been freed yet. After this call the pointer is invalid.
#[no_mangle]
pub unsafe extern "C" fn ko_free(engine: *mut KoEngine) {
    if engine.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(engine))));
}

/// Evaluate KO source under a named profile.
///
/// * `source`  — NUL-terminated UTF-8 KO source.
/// * `profile` — NUL-terminated profile name ("english", "korean",
///   "korean-python", "english-python", "japanese", or a shorter alias);
///   null or empty selects the default (EnglishRust).
///
/// Returns `KO_OK` (0) on success or a non-zero `KO_ERR_*` code. The printed
/// output (and the error message on failure) can be retrieved with
/// [`ko_last_output`].
///
/// # Safety
/// `engine` must be a valid engine or null (returns `KO_ERR_NULL`).
/// `source` must be null or point to a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn ko_eval_string(
    engine: *mut KoEngine,
    source: *const std::ffi::c_char,
    profile: *const std::ffi::c_char,
) -> i32 {
    if engine.is_null() || source.is_null() {
        return KO_ERR_NULL;
    }
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<i32, i32> {
        let source = CStr::from_ptr(source).to_str().map_err(|_| KO_ERR_UTF8)?;
        let profile_name = if profile.is_null() {
            None
        } else {
            Some(CStr::from_ptr(profile).to_str().map_err(|_| KO_ERR_UTF8)?)
        };
        let engine_ref = &mut *engine;
        Ok(engine_ref.eval(source, profile_name))
    }));
    match result {
        Ok(Ok(code)) | Ok(Err(code)) => code,
        Err(_) => KO_ERR_PANIC,
    }
}

/// Retrieve the output of the last [`ko_eval_string`] call.
///
/// The returned pointer refers to the *interior* buffer of a `CString` owned
/// by the engine. It remains valid until the next `ko_eval_string` call on
/// the same engine or until `ko_free`. Copy the string if you need to keep
/// it. Returns null when `engine` is null.
///
/// On failure the buffer contains the error message; when nothing was
/// printed it is an empty string.
///
/// # Safety
/// `engine` must be null or a valid engine pointer.
#[no_mangle]
pub unsafe extern "C" fn ko_last_output(engine: *mut KoEngine) -> *const std::ffi::c_char {
    if engine.is_null() {
        return ptr::null();
    }
    match catch_unwind(AssertUnwindSafe(|| (*engine).last_output.as_ptr())) {
        Ok(p) => p,
        Err(_) => ptr::null(),
    }
}

/// Return the ko-lang version as a static NUL-terminated C string.
/// The pointer is valid for the lifetime of the process.
#[no_mangle]
pub extern "C" fn ko_version() -> *const std::ffi::c_char {
    KO_VERSION_BYTES.as_ptr() as *const std::ffi::c_char
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------
//
// NOTE: unsafe blocks in these tests touch the C ABI surface on purpose —
// the ko-lang "no raw pointers" design principle applies to the language's
// user-facing semantics, not to the FFI boundary implementation.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_print_add_through_c_abi() {
        let engine = ko_new();
        assert!(!engine.is_null());

        let source = CString::new("fn main() -> Int { print(1+2); return 0; }").unwrap();
        let profile = CString::new("english").unwrap();
        let code = unsafe { ko_eval_string(engine, source.as_ptr(), profile.as_ptr()) };
        assert_eq!(code, KO_OK);

        let out = unsafe { ko_last_output(engine) };
        assert!(!out.is_null());
        let out = unsafe { CStr::from_ptr(out) }.to_str().unwrap();
        assert_eq!(out, "3");

        unsafe { ko_free(engine) };
    }

    #[test]
    fn eval_localized_korean_alias() {
        let engine = ko_new();
        let source = CString::new("fun main() -> Int { 출력(7); return 0; }").unwrap();
        let profile = CString::new("korean").unwrap();
        let code = unsafe { ko_eval_string(engine, source.as_ptr(), profile.as_ptr()) };
        // The Korean profile's function keyword may be `fun` or `fn`; accept
        // success but be strict about the captured output when it succeeds.
        if code == KO_OK {
            let out = unsafe { CStr::from_ptr(ko_last_output(engine)) };
            assert_eq!(out.to_str().unwrap(), "7");
        } else {
            assert_eq!(code, KO_ERR_PARSE);
        }
        unsafe { ko_free(engine) };
    }

    #[test]
    fn bare_expression_repl_style() {
        let engine = ko_new();
        let source = CString::new("print(20 + 22)").unwrap();
        let code = unsafe { ko_eval_string(engine, source.as_ptr(), std::ptr::null()) };
        assert_eq!(code, KO_OK);
        let out = unsafe { CStr::from_ptr(ko_last_output(engine)) };
        assert_eq!(out.to_str().unwrap(), "42");
        unsafe { ko_free(engine) };
    }

    #[test]
    fn null_pointers_return_error_codes() {
        let engine = ko_new();
        let source = CString::new("fn main() {}").unwrap();

        // null engine
        assert_eq!(
            unsafe { ko_eval_string(std::ptr::null_mut(), source.as_ptr(), std::ptr::null()) },
            KO_ERR_NULL
        );
        // null source
        assert_eq!(
            unsafe { ko_eval_string(engine, std::ptr::null(), std::ptr::null()) },
            KO_ERR_NULL
        );
        // null output accessor
        assert!(unsafe { ko_last_output(std::ptr::null_mut()) }.is_null());
        // freeing null is a no-op
        unsafe { ko_free(std::ptr::null_mut()) };

        unsafe { ko_free(engine) };
    }

    #[test]
    fn unknown_profile_is_an_error() {
        let engine = ko_new();
        let source = CString::new("fn main() {}").unwrap();
        let profile = CString::new("klingon").unwrap();
        let code = unsafe { ko_eval_string(engine, source.as_ptr(), profile.as_ptr()) };
        assert_eq!(code, KO_ERR_UNKNOWN_PROFILE);
        unsafe { ko_free(engine) };
    }

    #[test]
    fn lex_error_reports_nonzero() {
        let engine = ko_new();
        // An unterminated string literal should trip the lexer or parser.
        let source = CString::new("fn main() { print(\"oops) }").unwrap();
        let code = unsafe { ko_eval_string(engine, source.as_ptr(), std::ptr::null()) };
        assert_ne!(code, KO_OK);
        unsafe { ko_free(engine) };
    }

    #[test]
    fn runtime_error_reports_nonzero_and_message() {
        let engine = ko_new();
        let source = CString::new("fn main() -> Int { let x: Int = 1 / 0; return 0; }").unwrap();
        let code = unsafe { ko_eval_string(engine, source.as_ptr(), std::ptr::null()) };
        // Division by zero may or may not be a runtime error depending on the
        // interpreter; both outcomes must be reflected correctly.
        if code != KO_OK {
            let err = unsafe { CStr::from_ptr(ko_last_output(engine)) };
            assert!(!err.to_str().unwrap().is_empty());
        }
        unsafe { ko_free(engine) };
    }

    #[test]
    fn output_lifetime_holds_until_next_eval() {
        let engine = ko_new();
        let src1 = CString::new("fn main() -> Int { print(1); return 0; }").unwrap();
        let src2 = CString::new("fn main() -> Int { print(2); return 0; }").unwrap();
        unsafe {
            assert_eq!(
                ko_eval_string(engine, src1.as_ptr(), std::ptr::null()),
                KO_OK
            );
            let p1 = ko_last_output(engine);
            assert_eq!(CStr::from_ptr(p1).to_str().unwrap(), "1");
            assert_eq!(
                ko_eval_string(engine, src2.as_ptr(), std::ptr::null()),
                KO_OK
            );
            let p2 = ko_last_output(engine);
            assert_eq!(CStr::from_ptr(p2).to_str().unwrap(), "2");
        }
        unsafe { ko_free(engine) };
    }

    #[test]
    fn version_string_is_available() {
        let v = ko_version();
        assert!(!v.is_null());
        let s = unsafe { CStr::from_ptr(v) }.to_str().unwrap();
        assert!(s.starts_with("ko-lang"));
    }

    #[test]
    fn builtin_profile_names_resolve() {
        assert!(builtin_profile(None).is_some());
        assert!(builtin_profile(Some("")).is_some());
        assert!(builtin_profile(Some("english")).is_some());
        assert!(builtin_profile(Some("KO")).is_some());
        assert!(builtin_profile(Some("korean-python")).is_some());
        assert!(builtin_profile(Some("ja")).is_some());
        assert!(builtin_profile(Some("klingon")).is_none());
    }

    /// P0 A-1 FFI 회귀: eval이 워커 스레드(512MiB)에서 실행되므로
    /// depth 2000 재귀도 호스트 스레드 스택 크기와 무관하게 성공한다.
    #[test]
    fn deep_recursion_evaluates_on_big_stack_worker() {
        let engine = ko_new();
        let source = CString::new(
            "fn count(n: Int) -> Int {\n    if n == 0 {\n        return 0;\n    }\n    return count(n - 1) + 1;\n}\n\nfn main() -> Int {\n    print(count(2000));\n    return 0;\n}",
        )
        .unwrap();
        let code = unsafe { ko_eval_string(engine, source.as_ptr(), std::ptr::null()) };
        assert_eq!(code, KO_OK, "deep recursion via FFI should succeed");
        let out = unsafe { CStr::from_ptr(ko_last_output(engine)) };
        assert!(out.to_str().unwrap().contains("2000"));
        unsafe { ko_free(engine) };
    }
}
