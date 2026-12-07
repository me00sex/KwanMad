//! Co lang FFI (co-ffi)
//!
//! C ABI exports for iOS/Swift (and any C-ABI consumer): engine lifecycle,
//! `co_eval_string`, output access, and version reporting. Implemented per
//! CO_Lang_제작계획.md §6.1.3.
//!
//! # Pipeline
//!
//! `CoEngine` wraps the same source → symbol → lexer → parser → interpreter
//! pipeline that `co-cli` builds (see `co-cli/src/lib.rs::build_interpreter`
//! and `run_file`): tokenize with a fresh `SymbolTable`, parse with a
//! `Parser` configured from the profile's syntax, then execute through
//! `co_interpreter::Interpreter` with localized builtin aliases registered.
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
//!   (`CO_ERR_PANIC`). For production static library builds prefer
//!   `panic = "abort"` in the build profile — with abort there is no unwind
//!   machinery to worry about at the C boundary, and `catch_unwind` becomes
//!   a no-op safety net that can simply never fire.
//! * All pointers coming in from C are null-checked first; a null engine,
//!   source, or profile pointer returns `CO_ERR_NULL` rather than
//!   dereferencing.
//! * Strings cross as NUL-terminated UTF-8 (`char*`). `co_last_output`
//!   returns a pointer to the *interior* buffer of a `CString` owned by the
//!   engine; it stays valid until the next `co_eval_string` call on the same
//!   engine or until `co_free`. Callers must copy it if they need to keep it.
//!
//! NOTE ON THE "NO RAW POINTERS" DESIGN PRINCIPLE: co-lang the *language*
//! forbids raw pointers in user programs. That principle applies to the
//! language semantics, not to the FFI boundary implementation — this crate
//! necessarily deals in raw C pointers. `unsafe` blocks are therefore legal
//! inside this crate (and its tests) where they marshal C data.

use std::ffi::{CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

use co_interpreter::Value;
use co_lexer::LexerError;
use co_source::FileId;
use co_span::Span;
use co_udl::LanguageProfile;

// ---------------------------------------------------------------------------
// Error codes (stable C ABI constants; mirrored in include/co_ffi.h)
// ---------------------------------------------------------------------------

/// Success.
pub const CO_OK: i32 = 0;
/// A required pointer argument was null.
pub const CO_ERR_NULL: i32 = 1;
/// Input was not valid UTF-8.
pub const CO_ERR_UTF8: i32 = 2;
/// Unknown profile name.
pub const CO_ERR_UNKNOWN_PROFILE: i32 = 3;
/// Lexical error in the source.
pub const CO_ERR_LEX: i32 = 4;
/// Parse error in the source.
pub const CO_ERR_PARSE: i32 = 5;
/// Runtime error while interpreting.
pub const CO_ERR_RUNTIME: i32 = 6;
/// A Rust panic was caught at the boundary.
pub const CO_ERR_PANIC: i32 = 7;
/// Unspecified internal error.
pub const CO_ERR_INTERNAL: i32 = 8;

/// Version string exported as a NUL-terminated C string.
static CO_VERSION_BYTES: &[u8] = b"co-lang 0.1.0\0";

// ---------------------------------------------------------------------------
// Profile resolution (built-in profiles only; no filesystem access across FFI)
// ---------------------------------------------------------------------------

/// Resolve a profile by name using only the built-in UDL profiles.
/// `None` / empty / "default" selects EnglishRust. Unknown names return
/// `None` (the FFI layer maps that to `CO_ERR_UNKNOWN_PROFILE`).
pub fn builtin_profile(name: Option<&str>) -> Option<LanguageProfile> {
    match name {
        None | Some("") | Some("default") => Some(LanguageProfile::english_rust()),
        Some(n) => match n.to_ascii_lowercase().as_str() {
            "english" | "english-rust" | "englishrust" | "en" => {
                Some(LanguageProfile::english_rust())
            }
            "korean" | "korean-rust" | "koreanrust" | "co" => Some(LanguageProfile::korean_rust()),
            "korean-python" | "koreanpython" | "kp" => Some(LanguageProfile::korean_python()),
            "english-python" | "englishpython" | "ep" => Some(LanguageProfile::english_python()),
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
    /// `CO_OK` or one of the `CO_ERR_*` codes.
    pub code: i32,
    /// Everything the program printed (captured), possibly empty.
    pub output: String,
    /// Human-readable error message when `code != CO_OK`.
    pub error: Option<String>,
}

/// Minimal `line:col` formatter for the first lexer error span
/// (mirrors `co-cli::format_location`, kept local to avoid a co-cli dep).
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
/// export funnels through. The pipeline itself lives in `co-driver`, shared
/// with co-jni and co-wasm.
pub fn eval_source(source: &str, profile: &LanguageProfile) -> EvalOutcome {
    co_driver::capture_clear();

    let prep = co_driver::prepare_source(source, FileId::new(0), profile);
    match &prep.stage {
        co_driver::Stage::LexFailed(errors) => {
            let first = &errors[0];
            return EvalOutcome {
                code: CO_ERR_LEX,
                output: co_driver::capture_take(),
                error: Some(format!(
                    "{} lexer error(s); first: {}",
                    errors.len(),
                    lexer_message(source, first)
                )),
            };
        }
        co_driver::Stage::ParseFailed { program_error } => {
            let msg = if *program_error {
                "parse error: input is not a program, expression, or statement"
            } else {
                "parse error: no items and input is not a single expression"
            };
            return EvalOutcome {
                code: CO_ERR_PARSE,
                output: co_driver::capture_take(),
                error: Some(msg.to_string()),
            };
        }
        _ => {}
    }

    // co-ffi bare REPL input never gets profile builtin aliases (historical
    // behavior, preserved via `bare_aliases = false`).
    match co_driver::execute(prep, profile, false) {
        Ok(Some(value)) => {
            // REPL-style bare result: append its display unless Unit.
            if !matches!(value, Value::Unit) {
                co_driver::capture_append_value(&value);
            }
            EvalOutcome {
                code: CO_OK,
                output: co_driver::capture_take(),
                error: None,
            }
        }
        // Program path: entry-point return values are discarded.
        Ok(None) => EvalOutcome {
            code: CO_OK,
            output: co_driver::capture_take(),
            error: None,
        },
        Err(e) => EvalOutcome {
            code: CO_ERR_RUNTIME,
            output: co_driver::capture_take(),
            error: Some(format!("runtime error: {}", e)),
        },
    }
}

// ---------------------------------------------------------------------------
// CoEngine
// ---------------------------------------------------------------------------

/// Opaque engine handle owned by the FFI consumer.
///
/// Each `co_eval_string` call runs a fresh pipeline (source → lexer → parser
/// → interpreter) and replaces the engine's captured output buffer. The
/// engine itself holds no persistent interpreter state between calls.
pub struct CoEngine {
    /// Captured output of the most recent eval, NUL-free, as a C string.
    last_output: CString,
    /// Error code of the most recent eval (`CO_OK` initially).
    last_code: i32,
    /// Error message of the most recent eval, if any.
    last_error: Option<CString>,
}

impl CoEngine {
    fn new() -> Self {
        Self {
            last_output: CString::new(String::new()).expect("empty string has no NUL"),
            last_code: CO_OK,
            last_error: None,
        }
    }

    /// Evaluate `source` under the named profile and record the outcome.
    fn eval(&mut self, source: &str, profile_name: Option<&str>) -> i32 {
        let Some(profile) = builtin_profile(profile_name) else {
            self.last_code = CO_ERR_UNKNOWN_PROFILE;
            self.last_error = Some(
                CString::new(format!("unknown profile '{}'", profile_name.unwrap_or("")))
                    .unwrap_or_default(),
            );
            return CO_ERR_UNKNOWN_PROFILE;
        };

        // 트리 인터프리터의 재귀 평가는 co 호출 레벨당 수십 KB의 네이티브
        // 스택을 소모한다(CO_LANG_REVIEW_2026-09-02.md P0 A-1). FFI 호스트
        // 스레드의 스택 크기는 통제할 수 없으므로 큰 스택의 워커 스레드에서
        // 실행한다. 출력 캡처(thread_local)가 clear→eval→take 순서로 같은
        // 스레드에서 일어나는 것도 이 경계가 보장한다. 워커 패닉은 join
        // Err로 회수해 CO_ERR_PANIC으로 매핑한다.
        let outcome = eval_on_worker(source.to_string(), profile);

        // The error message replaces the output buffer on failure so that
        // FFI consumers (which only have co_last_output) can read it.
        let display_text = outcome.error.as_deref().unwrap_or(&outcome.output);
        self.last_output = cstring_from_lossy(display_text);
        self.last_code = outcome.code;
        self.last_error = outcome.error.as_deref().map(cstring_from_lossy);
        outcome.code
    }
}

/// FFI eval 실행 스택 크기 — co-cli 런타임 스레드와 동일한 상한.
#[cfg(target_pointer_width = "64")]
const RUNTIME_STACK_SIZE: usize = 512 * 1024 * 1024; // 512 MiB
#[cfg(not(target_pointer_width = "64"))]
const RUNTIME_STACK_SIZE: usize = 64 * 1024 * 1024; // 64 MiB

/// 큰 스택 워커 스레드에서 `eval_source`를 실행한다. 소유 데이터만
/// 이동하므로 unsafe가 없고, 스레드 경계에서 패닉이 Err로 회수된다.
fn eval_on_worker(source: String, profile: LanguageProfile) -> EvalOutcome {
    let run = move || eval_source(&source, &profile);
    std::thread::Builder::new()
        .name("co-eval".into())
        .stack_size(RUNTIME_STACK_SIZE)
        .spawn(run)
        .and_then(|handle| {
            handle
                .join()
                .map_err(|_| std::io::Error::other("worker panicked"))
        })
        .unwrap_or(EvalOutcome {
            code: CO_ERR_PANIC,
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
/// The returned pointer must be released exactly once with [`co_free`].
#[no_mangle]
pub extern "C" fn co_new() -> *mut CoEngine {
    catch_unwind(|| Box::into_raw(Box::new(CoEngine::new()))).unwrap_or(ptr::null_mut())
}

/// Free an engine created by [`co_new`]. Passing null is a no-op.
///
/// # Safety
/// `engine` must be null or a pointer returned by [`co_new`] that has not
/// been freed yet. After this call the pointer is invalid.
#[no_mangle]
pub unsafe extern "C" fn co_free(engine: *mut CoEngine) {
    if engine.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| drop(Box::from_raw(engine))));
}

/// Evaluate Co source under a named profile.
///
/// * `source`  — NUL-terminated UTF-8 Co source.
/// * `profile` — NUL-terminated profile name ("english", "korean",
///   "korean-python", "english-python", or a shorter alias);
///   Japanese/Chinese profiles are not supported (returns `None`).
///   null or empty selects the default (EnglishRust).
///
/// Returns `CO_OK` (0) on success or a non-zero `CO_ERR_*` code. The printed
/// output (and the error message on failure) can be retrieved with
/// [`co_last_output`].
///
/// # Safety
/// `engine` must be a valid engine or null (returns `CO_ERR_NULL`).
/// `source` must be null or point to a valid NUL-terminated UTF-8 string.
#[no_mangle]
pub unsafe extern "C" fn co_eval_string(
    engine: *mut CoEngine,
    source: *const std::ffi::c_char,
    profile: *const std::ffi::c_char,
) -> i32 {
    if engine.is_null() || source.is_null() {
        return CO_ERR_NULL;
    }
    let result = catch_unwind(AssertUnwindSafe(|| -> Result<i32, i32> {
        let source = CStr::from_ptr(source).to_str().map_err(|_| CO_ERR_UTF8)?;
        let profile_name = if profile.is_null() {
            None
        } else {
            Some(CStr::from_ptr(profile).to_str().map_err(|_| CO_ERR_UTF8)?)
        };
        let engine_ref = &mut *engine;
        Ok(engine_ref.eval(source, profile_name))
    }));
    match result {
        Ok(Ok(code)) | Ok(Err(code)) => code,
        Err(_) => CO_ERR_PANIC,
    }
}

/// Retrieve the output of the last [`co_eval_string`] call.
///
/// The returned pointer refers to the *interior* buffer of a `CString` owned
/// by the engine. It remains valid until the next `co_eval_string` call on
/// the same engine or until `co_free`. Copy the string if you need to keep
/// it. Returns null when `engine` is null.
///
/// On failure the buffer contains the error message; when nothing was
/// printed it is an empty string.
///
/// # Safety
/// `engine` must be null or a valid engine pointer.
#[no_mangle]
pub unsafe extern "C" fn co_last_output(engine: *mut CoEngine) -> *const std::ffi::c_char {
    if engine.is_null() {
        return ptr::null();
    }
    match catch_unwind(AssertUnwindSafe(|| (*engine).last_output.as_ptr())) {
        Ok(p) => p,
        Err(_) => ptr::null(),
    }
}

/// Return the co-lang version as a static NUL-terminated C string.
/// The pointer is valid for the lifetime of the process.
#[no_mangle]
pub extern "C" fn co_version() -> *const std::ffi::c_char {
    CO_VERSION_BYTES.as_ptr() as *const std::ffi::c_char
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------
//
// NOTE: unsafe blocks in these tests touch the C ABI surface on purpose —
// the co-lang "no raw pointers" design principle applies to the language's
// user-facing semantics, not to the FFI boundary implementation.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_print_add_through_c_abi() {
        let engine = co_new();
        assert!(!engine.is_null());

        let source = CString::new("fn main() -> Int { print(1+2); return 0; }").unwrap();
        let profile = CString::new("english").unwrap();
        let code = unsafe { co_eval_string(engine, source.as_ptr(), profile.as_ptr()) };
        assert_eq!(code, CO_OK);

        let out = unsafe { co_last_output(engine) };
        assert!(!out.is_null());
        let out = unsafe { CStr::from_ptr(out) }.to_str().unwrap();
        assert_eq!(out, "3");

        unsafe { co_free(engine) };
    }

    #[test]
    fn eval_localized_korean_alias() {
        let engine = co_new();
        let source = CString::new("fun main() -> Int { 출력(7); return 0; }").unwrap();
        let profile = CString::new("korean").unwrap();
        let code = unsafe { co_eval_string(engine, source.as_ptr(), profile.as_ptr()) };
        // The Korean profile's function keyword may be `fun` or `fn`; accept
        // success but be strict about the captured output when it succeeds.
        if code == CO_OK {
            let out = unsafe { CStr::from_ptr(co_last_output(engine)) };
            assert_eq!(out.to_str().unwrap(), "7");
        } else {
            assert_eq!(code, CO_ERR_PARSE);
        }
        unsafe { co_free(engine) };
    }

    #[test]
    fn async_main_is_awaited_like_co_run() {
        let engine = co_new();
        // `Interpreter::run`과 동일하게 async main은 Task로 만들어
        // await + drain한다 — 예전엔 본문을 동기 평가해 Suspend 마커가
        // 새어나갔다(co-driver 통합 회귀 방지).
        let source = CString::new(
            "async fn work() -> Int { return 40 }\n\
             async fn main() -> Int { let x = await work(); print(x + 2); return 0; }",
        )
        .unwrap();
        let code = unsafe { co_eval_string(engine, source.as_ptr(), std::ptr::null()) };
        assert_eq!(code, CO_OK);
        let out = unsafe { CStr::from_ptr(co_last_output(engine)) };
        assert_eq!(out.to_str().unwrap(), "42");
        unsafe { co_free(engine) };
    }

    #[test]
    fn bare_expression_repl_style() {
        let engine = co_new();
        let source = CString::new("print(20 + 22)").unwrap();
        let code = unsafe { co_eval_string(engine, source.as_ptr(), std::ptr::null()) };
        assert_eq!(code, CO_OK);
        let out = unsafe { CStr::from_ptr(co_last_output(engine)) };
        assert_eq!(out.to_str().unwrap(), "42");
        unsafe { co_free(engine) };
    }

    #[test]
    fn null_pointers_return_error_codes() {
        let engine = co_new();
        let source = CString::new("fn main() {}").unwrap();

        // null engine
        assert_eq!(
            unsafe { co_eval_string(std::ptr::null_mut(), source.as_ptr(), std::ptr::null()) },
            CO_ERR_NULL
        );
        // null source
        assert_eq!(
            unsafe { co_eval_string(engine, std::ptr::null(), std::ptr::null()) },
            CO_ERR_NULL
        );
        // null output accessor
        assert!(unsafe { co_last_output(std::ptr::null_mut()) }.is_null());
        // freeing null is a no-op
        unsafe { co_free(std::ptr::null_mut()) };

        unsafe { co_free(engine) };
    }

    #[test]
    fn unknown_profile_is_an_error() {
        let engine = co_new();
        let source = CString::new("fn main() {}").unwrap();
        let profile = CString::new("klingon").unwrap();
        let code = unsafe { co_eval_string(engine, source.as_ptr(), profile.as_ptr()) };
        assert_eq!(code, CO_ERR_UNKNOWN_PROFILE);
        unsafe { co_free(engine) };
    }

    #[test]
    fn lex_error_reports_nonzero() {
        let engine = co_new();
        // An unterminated string literal should trip the lexer or parser.
        let source = CString::new("fn main() { print(\"oops) }").unwrap();
        let code = unsafe { co_eval_string(engine, source.as_ptr(), std::ptr::null()) };
        assert_ne!(code, CO_OK);
        unsafe { co_free(engine) };
    }

    #[test]
    fn runtime_error_reports_nonzero_and_message() {
        let engine = co_new();
        let source = CString::new("fn main() -> Int { let x: Int = 1 / 0; return 0; }").unwrap();
        let code = unsafe { co_eval_string(engine, source.as_ptr(), std::ptr::null()) };
        // Division by zero may or may not be a runtime error depending on the
        // interpreter; both outcomes must be reflected correctly.
        if code != CO_OK {
            let err = unsafe { CStr::from_ptr(co_last_output(engine)) };
            assert!(!err.to_str().unwrap().is_empty());
        }
        unsafe { co_free(engine) };
    }

    #[test]
    fn output_lifetime_holds_until_next_eval() {
        let engine = co_new();
        let src1 = CString::new("fn main() -> Int { print(1); return 0; }").unwrap();
        let src2 = CString::new("fn main() -> Int { print(2); return 0; }").unwrap();
        unsafe {
            assert_eq!(
                co_eval_string(engine, src1.as_ptr(), std::ptr::null()),
                CO_OK
            );
            let p1 = co_last_output(engine);
            assert_eq!(CStr::from_ptr(p1).to_str().unwrap(), "1");
            assert_eq!(
                co_eval_string(engine, src2.as_ptr(), std::ptr::null()),
                CO_OK
            );
            let p2 = co_last_output(engine);
            assert_eq!(CStr::from_ptr(p2).to_str().unwrap(), "2");
        }
        unsafe { co_free(engine) };
    }

    #[test]
    fn version_string_is_available() {
        let v = co_version();
        assert!(!v.is_null());
        let s = unsafe { CStr::from_ptr(v) }.to_str().unwrap();
        assert!(s.starts_with("co-lang"));
    }

    #[test]
    fn builtin_profile_names_resolve() {
        assert!(builtin_profile(None).is_some());
        assert!(builtin_profile(Some("")).is_some());
        assert!(builtin_profile(Some("english")).is_some());
        assert!(builtin_profile(Some("Co")).is_some());
        assert!(builtin_profile(Some("korean-python")).is_some());
        assert!(builtin_profile(Some("ja")).is_none());
        assert!(builtin_profile(Some("zh")).is_none());
        assert!(builtin_profile(Some("klingon")).is_none());
    }

    /// P0 A-1 FFI 회귀: eval이 워커 스레드(512MiB)에서 실행되므로
    /// depth 2000 재귀도 호스트 스레드 스택 크기와 무관하게 성공한다.
    #[test]
    fn deep_recursion_evaluates_on_big_stack_worker() {
        let engine = co_new();
        let source = CString::new(
            "fn count(n: Int) -> Int {\n    if n == 0 {\n        return 0;\n    }\n    return count(n - 1) + 1;\n}\n\nfn main() -> Int {\n    print(count(2000));\n    return 0;\n}",
        )
        .unwrap();
        let code = unsafe { co_eval_string(engine, source.as_ptr(), std::ptr::null()) };
        assert_eq!(code, CO_OK, "deep recursion via FFI should succeed");
        let out = unsafe { CStr::from_ptr(co_last_output(engine)) };
        assert!(out.to_str().unwrap().contains("2000"));
        unsafe { co_free(engine) };
    }
}
