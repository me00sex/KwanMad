//! KO Lang JNI Bridge (ko-jni)
//!
//! JNI function exports for Android: evaluates KO source from Java/Kotlin
//! callers and returns the result as a Java string. Implemented per
//! KO_Lang_제작계획.md §6.1.2.
//!
//! # Zero-dependency JNI
//!
//! This crate intentionally does NOT depend on the `jni` crate. It talks to
//! the JVM through the raw JNI function table the standard way C does it:
//!
//! ```text
//! JNIEnv* env ──► struct JNIEnv_ { const struct JNINativeInterface *functions; }
//! functions ───► JNINativeInterface { void* reserved0..3; GetVersion; ... }
//! ```
//!
//! `env` points to a `JNIEnv_` struct whose FIRST field is a pointer to the
//! function table (`JNINativeInterface`). Every JNI function lives at a
//! fixed index in that table. We read the table pointer by dereferencing
//! `env` once, then index into it as an array of function pointers.
//!
//! # TABLE ASSUMPTION (documented, per §6.1.2 review note)
//!
//! The indices below are the canonical JDK 8 `JNINativeInterface` layout,
//! which is part of the stable JNI ABI (frozen since JDK 1.1; JDK 9/11/17
//! keep the same order and append only at the end):
//!
//!   * index 0..3   — reserved0..reserved3
//!   * index 4      — GetVersion
//!   * ...
//!   * index 167    — NewStringUTF
//!   * index 168    — GetStringUTFLength
//!   * index 169    — GetStringUTFChars
//!   * index 170    — ReleaseStringUTFChars
//!
//! (Counting: 4 reserved + GetVersion(4) + DefineClass(5) + FindClass(6) +
//! 3 reflection fns (7-9) + GetSuperclass/IsAssignableFrom/ToReflectedField
//! (10-12) + Throw/ThrowNew/ExceptionOccurred/ExceptionDescribe/
//! ExceptionClear/FatalError (13-18) + Push/PopLocalFrame/NewGlobalRef/
//! DeleteGlobalRef/DeleteLocalRef/IsSameObject/NewLocalRef/
//! EnsureLocalCapacity (19-26) + AllocObject/NewObject/NewObjectV/NewObjectA
//! (27-30) + GetObjectClass/IsInstanceOf/GetMethodID (31-33) + 30
//! Call*Method variants (34-63) + 30 CallNonvirtual* variants (64-93) +
//! GetFieldID (94) + 9 Get*Field (95-103) + 9 Set*Field (104-112) +
//! GetStaticMethodID (113) + 30 CallStatic*Method (114-143) +
//! GetStaticFieldID (144) + 9 GetStatic*Field (145-153) + 9 SetStatic*Field
//! (154-162) = NewString(163), GetStringLength(164), GetStringChars(165),
//! ReleaseStringChars(166), NewStringUTF(167), GetStringUTFLength(168),
//! GetStringUTFChars(169), ReleaseStringUTFChars(170).)
//!
//! # Known limitations (what would need the real `jni` crate)
//!
//! * `GetStringUTFChars` returns *modified UTF-8*: code points outside the
//!   BMP (e.g. emoji) arrive as surrogate pairs rather than 4-byte UTF-8.
//!   Output produced here is plain UTF-8, so astral-plane text would be
//!   mangled round-trip. BMP text (Korean, Japanese, Latin…) is identical
//!   in both encodings and is handled correctly.
//! * We do not check `ExceptionCheck`/`ExceptionOccurred` after JNI calls;
//!   a real implementation should clear or rethrow pending exceptions.
//! * There is no support for attaching threads (`AttachCurrentThread`) —
//!   the exported functions must be called on a Java thread.
//!
//! # Java/Kotlin surface
//!
//! ```kotlin
//! package dev.kolang
//!
//! object KoEngine {
//!     init { System.loadLibrary("ko_jni") }
//!     // (env, class, jstring, jstring) -> jstring
//!     external fun nativeEvalString(source: String, profile: String?): String
//!     // (env, class) -> jstring
//!     external fun nativeVersion(): String
//! }
//! ```
//!
//! # Safety contract
//!
//! * No panics cross the JNI boundary: both exports are wrapped in
//!   `catch_unwind` and return an "error: internal panic" Java string on
//!   panic. Prefer `panic = "abort"` for release .so builds (then
//!   `catch_unwind` can simply never fire).
//! * Every env/table/function pointer is null-checked before use; failures
//!   degrade to returning an error string (or null for NewStringUTF).

use std::cell::RefCell;
use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

use ko_ast::Program as AstProgram;
use ko_interpreter::{Environment, Interpreter, RuntimeError, Value};
use ko_lexer::LexerError;
use ko_parser::{BlockKind, Parser, ParserConfig};
use ko_source::FileId;
use ko_symbol::{SymbolId, SymbolTable};
use ko_token::Token;
use ko_udl::{BuiltinId, LanguageProfile};

// ---------------------------------------------------------------------------
// Opaque JNI types (hand-rolled, no jni crate)
// ---------------------------------------------------------------------------

/// Opaque `JNIEnv`. In C it is `struct JNIEnv_ { const JNINativeInterface*
/// functions; }`; the first field is the function table pointer.
#[repr(C)]
pub struct JNIEnv {
    _private: [u8; 0],
}

/// Opaque `jobject`.
#[repr(C)]
pub struct _jobject {
    _private: [u8; 0],
}

// JNI type names deliberately match jni.h (jclass, jstring, jboolean…),
// hence the non-camel-case allows.
#[allow(non_camel_case_types)]
pub type jclass = *mut _jobject;
#[allow(non_camel_case_types)]
pub type jstring = *mut _jobject;
/// `jboolean` in JNI is an unsigned 8-bit integer (JNI_TRUE = 1).
#[allow(non_camel_case_types)]
pub type jboolean = u8;

/// JNI function-table index of `NewStringUTF` (JDK 8 `JNINativeInterface`).
const IDX_NEW_STRING_UTF: usize = 167;
/// JNI function-table index of `GetStringUTFLength` (declared for the
/// documented table layout; the exports below only need 167/169/170).
#[allow(dead_code)]
const IDX_GET_STRING_UTF_LENGTH: usize = 168;
/// JNI function-table index of `GetStringUTFChars`.
const IDX_GET_STRING_UTF_CHARS: usize = 169;
/// JNI function-table index of `ReleaseStringUTFChars`.
const IDX_RELEASE_STRING_UTF_CHARS: usize = 170;

type NewStringUTFFn = unsafe extern "system" fn(*mut JNIEnv, *const c_char) -> jstring;
/// Declared alongside the index above to document the slot's signature.
#[allow(dead_code)]
type GetStringUTFLengthFn = unsafe extern "system" fn(*mut JNIEnv, jstring) -> i32;
type GetStringUTFCharsFn =
    unsafe extern "system" fn(*mut JNIEnv, jstring, *mut jboolean) -> *const c_char;
type ReleaseStringUTFCharsFn = unsafe extern "system" fn(*mut JNIEnv, jstring, *const c_char);

/// Read the JNI function table from `env` and return the function pointer at
/// `index`. Returns null when `env` is null, the table is null, or the slot
/// is null.
///
/// SAFETY: `env` must be a JNIEnv pointer handed to us by the JVM, or null.
unsafe fn vtable_fn(env: *mut JNIEnv, index: usize) -> *const std::ffi::c_void {
    if env.is_null() {
        return std::ptr::null();
    }
    // Deref env once: the first field of JNIEnv_ is the function table ptr.
    let table: *const *const std::ffi::c_void = *(env as *const *const *const std::ffi::c_void);
    if table.is_null() {
        return std::ptr::null();
    }
    let slot = table.add(index);
    if slot.is_null() {
        return std::ptr::null();
    }
    *slot
}

/// Copy a Java string to an owned Rust string via GetStringUTFChars /
/// ReleaseStringUTFChars (table indices 169 / 170).
///
/// SAFETY: `env` must be a valid JNIEnv pointer or null; `jstr` must be a
/// jstring owned by the calling frame or null.
unsafe fn read_java_string(env: *mut JNIEnv, jstr: jstring) -> Option<String> {
    if env.is_null() || jstr.is_null() {
        return None;
    }
    let get_chars: GetStringUTFCharsFn = match non_null_fn(env, IDX_GET_STRING_UTF_CHARS) {
        Some(f) => f,
        None => return None,
    };
    let mut is_copy: jboolean = 0;
    let raw = get_chars(env, jstr, &mut is_copy);
    if raw.is_null() {
        return None;
    }
    let owned = CStr::from_ptr(raw).to_string_lossy().into_owned();
    if let Some(release) = non_null_fn::<ReleaseStringUTFCharsFn>(env, IDX_RELEASE_STRING_UTF_CHARS)
    {
        release(env, jstr, raw);
    }
    Some(owned)
}

/// Create a Java string from Rust UTF-8 via NewStringUTF (table index 167).
/// Returns null when the JVM/environment is unusable.
///
/// SAFETY: `env` must be a valid JNIEnv pointer or null.
unsafe fn new_java_string(env: *mut JNIEnv, s: &str) -> jstring {
    let f: NewStringUTFFn = match non_null_fn::<NewStringUTFFn>(env, IDX_NEW_STRING_UTF) {
        Some(f) => f,
        None => return std::ptr::null_mut(),
    };
    let c = CString::new(s.replace('\0', " ")).unwrap_or_default();
    f(env, c.as_ptr())
}

/// Fetch the function pointer at `index` and view it as the concrete JNI
/// function type `T`. Returns None when env/table/slot is null.
///
/// SAFETY: `T` must always be one of the `unsafe extern "system" fn(...)`
/// aliases above (8-byte function pointer, same layout as the table slot).
/// `transmute_copy` is used because `T` is generic; the size contract is
/// upheld by every call site in this file.
unsafe fn non_null_fn<T>(env: *mut JNIEnv, index: usize) -> Option<T> {
    let raw = vtable_fn(env, index);
    if raw.is_null() {
        return None;
    }
    Some(std::mem::transmute_copy::<*const std::ffi::c_void, T>(&raw))
}

// ---------------------------------------------------------------------------
// Evaluation pipeline (mirrors ko-cli's build: lexer → parser → interpreter)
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

// Entry-point function names on the JVM side (main / 메인 / メイン).
const ENTRY_MAIN: &str = "main";
const ENTRY_MAIN_KO: &str = "메인";
const ENTRY_MAIN_JA: &str = "メイン";

fn builtin_profile(name: Option<&str>) -> Option<LanguageProfile> {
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

fn install_capture_builtins(
    env: &mut Environment,
    print_id: SymbolId,
    println_id: SymbolId,
    localized: &[(SymbolId, bool)],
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

/// Pure (JVM-free) evaluation: source + profile name → output-or-error text.
/// This is the exact body behind `nativeEvalString`, exposed for unit tests.
///
/// 트리 인터프리터의 재귀 평가는 ko 호출 레벨당 수십 KB의 네이티브 스택을
/// 소모한다(KO_LANG_REVIEW_2026-09-02.md P0 A-1). JVM 스레드의 스택 크기는
/// 통제할 수 없으므로 전체 eval 파이프라인을 큰 스택의 워커 스레드에서
/// 실행한다. 출력 캡처(thread_local)가 같은 스레드에서 clear→eval→take
/// 되는 것도 이 경계가 보장한다. JNI 환경 포인터는 워커로 넘기지 않는다 —
/// Java 문자열은 JNI 스레드에서 소유 String으로 읽은 뒤 전달된다.
pub fn eval_payload(source: &str, profile_name: Option<&str>) -> String {
    let source = source.to_string();
    let profile_name = profile_name.map(str::to_string);
    let run = move || eval_payload_inner(&source, profile_name.as_deref());
    std::thread::Builder::new()
        .name("ko-eval".into())
        .stack_size(RUNTIME_STACK_SIZE)
        .spawn(run)
        .and_then(|handle| {
            handle
                .join()
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::Other, "worker panicked"))
        })
        .unwrap_or_else(|_| "error: internal panic while evaluating source".to_string())
}

/// JNI eval 실행 스택 크기 — ko-cli 런타임 스레드와 동일한 상한.
#[cfg(target_pointer_width = "64")]
const RUNTIME_STACK_SIZE: usize = 512 * 1024 * 1024; // 512 MiB
#[cfg(not(target_pointer_width = "64"))]
const RUNTIME_STACK_SIZE: usize = 64 * 1024 * 1024; // 64 MiB

fn eval_payload_inner(source: &str, profile_name: Option<&str>) -> String {
    let Some(profile) = builtin_profile(profile_name) else {
        return format!("error: unknown profile '{}'", profile_name.unwrap_or(""));
    };

    capture_clear();
    let mut symbols = SymbolTable::new();
    let (tokens, lexer_errors): (Vec<Token>, Vec<LexerError>) =
        ko_lexer::tokenize(source, FileId::new(0), &profile, &mut symbols);
    if !lexer_errors.is_empty() {
        let first = &lexer_errors[0];
        return format!(
            "error: {} lexer error(s); first at byte {}: {}",
            lexer_errors.len(),
            first.span.start,
            first.message
        );
    }

    let parser = Parser::with_config(ParserConfig {
        block: if profile.syntax.indent_based {
            BlockKind::Indent
        } else {
            BlockKind::Brace
        },
        recover: true,
    });

    let print_id = symbols.intern("print");
    let println_id = symbols.intern("println");
    for entry in [ENTRY_MAIN, ENTRY_MAIN_KO, ENTRY_MAIN_JA] {
        symbols.intern(entry);
    }
    let mut localized: Vec<(SymbolId, bool)> = Vec::new();
    for (text, builtin) in &profile.natural.functions {
        match builtin {
            BuiltinId::Print => localized.push((symbols.intern(text), false)),
            BuiltinId::Println => localized.push((symbols.intern(text), true)),
            _ => {}
        }
    }

    let program: AstProgram = match parser.parse_program(&tokens, &profile, &mut symbols) {
        Ok(p) => p,
        Err(_) => {
            // 프로그램 파싱 실패 → REPL 스타일 폴백(나키드 식/문) — 파서의
            // ExpectedItem 승격으로 Err가 정상 경로가 되었다.
            let mut interp = Interpreter::with_symbols(symbols);
            interp.set_auto_declare(profile.syntax.indent_based);
            let mut env = interp.create_environment();
            install_capture_builtins(&mut env, print_id, println_id, &localized);
            if let Ok(expr) = parser.parse_expr_source(&tokens, &profile, interp.symbols_mut()) {
                return match interp.eval_expr(&expr, &mut env) {
                    Ok(v) if !matches!(v, Value::Unit) => {
                        CAPTURED.with(|c| c.borrow_mut().push_str(&v.display()));
                        capture_take()
                    }
                    Ok(_) => capture_take(),
                    Err(e) => format!("error: runtime error: {}", e),
                };
            }
            if let Ok(stmt) = parser.parse_stmt_source(&tokens, &profile, interp.symbols_mut()) {
                return match interp.exec_stmt(&stmt, &mut env) {
                    Ok(_) => capture_take(),
                    Err(e) => format!("error: runtime error: {}", e),
                };
            }
            return "error: parse error: input is not a program, expression, or statement"
                .to_string();
        }
    };

    let run_with = |interp: &mut Interpreter,
                    env: &mut Environment|
     -> Result<Value, RuntimeError> {
        if program.items.is_empty() {
            // REPL-style input: a bare expression or a single statement.
            // Re-parse against a fresh table is unnecessary — the parser only
            // interns; reusing `interp.symbols_mut()` keeps ids consistent.
            if let Ok(expr) = parser.parse_expr_source(&tokens, &profile, interp.symbols_mut()) {
                return interp.eval_expr(&expr, env);
            }
            if let Ok(stmt) = parser.parse_stmt_source(&tokens, &profile, interp.symbols_mut()) {
                return interp.exec_stmt(&stmt, env);
            }
            return Err(RuntimeError::Other(
                "no items and input is not a single expression".to_string(),
            ));
        }
        interp.exec_program(&program, env)?;
        for entry in [ENTRY_MAIN, ENTRY_MAIN_KO, ENTRY_MAIN_JA] {
            let id = interp.symbols_mut().intern(entry);
            if let Some(Value::Function { params, .. }) = env.get(&id) {
                if params.is_empty() {
                    // Entry-point return values are discarded (matches
                    // ko-cli: `return 0` must not append "0" to output).
                    return interp.call_entry(entry, env).map(|_| Value::Unit);
                }
            }
        }
        Ok(Value::Unit)
    };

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
    install_capture_builtins(&mut env, print_id, println_id, &localized);

    match run_with(&mut interp, &mut env) {
        Ok(value) => {
            if !matches!(value, Value::Unit) {
                CAPTURED.with(|c| c.borrow_mut().push_str(&value.display()));
            }
            capture_take()
        }
        Err(e) => format!("error: runtime error: {e}"),
    }
}

/// Map an eval outcome to the final JNI payload string.
/// Pure helper, unit-testable without a JVM.
pub fn map_payload_to_java(payload: &str) -> String {
    if payload.is_empty() {
        "error: empty result".to_string()
    } else {
        payload.to_string()
    }
}

// ---------------------------------------------------------------------------
// JNI exports
// ---------------------------------------------------------------------------

/// `dev.kolang.KoEngine.nativeEvalString(String source, String? profile) -> String`
///
/// Evaluates KO source and returns the captured program output as a Java
/// string; on any failure returns an "error: ..." string instead. Each call
/// runs a fresh pipeline (no persistent engine state on the Java side yet).
///
/// SAFETY: must be called by the JVM with real JNIEnv/jstring arguments on a
/// Java thread.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn Java_dev_kolang_KoEngine_nativeEvalString(
    env: *mut JNIEnv,
    _class: jclass,
    jsource: jstring,
    jprofile: jstring,
) -> jstring {
    let payload = catch_unwind(AssertUnwindSafe(|| {
        let source = match read_java_string(env, jsource) {
            Some(s) => s,
            None => "error: null or unreadable source string".to_string(),
        };
        let profile = match read_java_string(env, jprofile) {
            Some(s) if s.is_empty() => None,
            Some(s) => Some(s),
            None => None, // null profile → default
        };
        eval_payload(&source, profile.as_deref())
    }))
    .unwrap_or_else(|_| "error: internal panic in ko-jni".to_string());

    let payload = map_payload_to_java(&payload);
    unsafe { new_java_string(env, &payload) }
}

/// `dev.kolang.KoEngine.nativeVersion() -> String`
///
/// SAFETY: must be called by the JVM with a real JNIEnv on a Java thread.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn Java_dev_kolang_KoEngine_nativeVersion(
    env: *mut JNIEnv,
    _class: jclass,
) -> jstring {
    let version = catch_unwind(|| "ko-lang 0.1.0".to_string())
        .unwrap_or_else(|_| "error: internal panic in ko-jni".to_string());
    unsafe { new_java_string(env, &version) }
}

// ---------------------------------------------------------------------------
// Tests — pure helpers only (a fake JNIEnv cannot be constructed honestly)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vtable_fn_is_null_safe() {
        // SAFETY: passing null is explicitly supported and must yield null.
        assert!(unsafe { vtable_fn(std::ptr::null_mut(), IDX_GET_STRING_UTF_CHARS) }.is_null());
    }

    #[test]
    fn read_java_string_handles_null() {
        // SAFETY: null env / null jstring must produce None, not a crash.
        assert!(unsafe { read_java_string(std::ptr::null_mut(), std::ptr::null_mut()) }.is_none());
    }

    #[test]
    fn new_java_string_handles_null_env() {
        // SAFETY: null env must produce a null jstring, not a crash.
        assert!(unsafe { new_java_string(std::ptr::null_mut(), "hello") }.is_null());
    }

    #[test]
    fn table_index_constants_match_jdk8_layout() {
        assert_eq!(IDX_NEW_STRING_UTF, 167);
        assert_eq!(IDX_GET_STRING_UTF_LENGTH, 168);
        assert_eq!(IDX_GET_STRING_UTF_CHARS, 169);
        assert_eq!(IDX_RELEASE_STRING_UTF_CHARS, 170);
    }

    #[test]
    fn eval_payload_prints_sum() {
        let out = eval_payload(
            "fn main() -> Int { print(1+2); return 0; }",
            Some("english"),
        );
        assert_eq!(out, "3");
    }

    #[test]
    fn eval_payload_bare_expression() {
        let out = eval_payload("print(20 + 22)", None);
        assert_eq!(out, "42");
    }

    #[test]
    fn eval_payload_unknown_profile_maps_to_error_marker() {
        let out = eval_payload("fn main() {}", Some("klingon"));
        assert!(out.starts_with("error: unknown profile"));
    }

    #[test]
    fn eval_payload_lexer_error_maps_to_error_marker() {
        let out = eval_payload("fn main() { print(\"unterminated) }", Some("english"));
        assert!(out.starts_with("error:"), "got: {out}");
    }

    #[test]
    fn map_payload_error_mapping() {
        assert_eq!(map_payload_to_java(""), "error: empty result");
        assert_eq!(map_payload_to_java("3"), "3");
    }

    /// P0 A-1 JNI 회귀: eval이 워커 스레드(512MiB)에서 실행되므로
    /// depth 2000 재귀도 JVM 스레드 스택 크기와 무관하게 성공한다.
    #[test]
    fn eval_payload_deep_recursion_on_big_stack_worker() {
        let src = "fn count(n: Int) -> Int {\n    if n == 0 {\n        return 0;\n    }\n    return count(n - 1) + 1;\n}\n\nfn main() -> Int {\n    print(count(2000));\n    return 0;\n}";
        let out = eval_payload(src, Some("english"));
        assert_eq!(out, "2000", "deep recursion via JNI payload: {out}");
    }

    #[test]
    fn profile_names_resolve_case_insensitively() {
        assert!(builtin_profile(Some("KO")).is_some());
        assert!(builtin_profile(Some("Ja")).is_some());
        assert!(builtin_profile(None).is_some());
        assert!(builtin_profile(Some("")).is_some());
    }
}
