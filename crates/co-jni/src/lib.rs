//! Co lang JNI Bridge (co-jni)
//!
//! JNI function exports for Android: evaluates Co source from Java/Kotlin
//! callers and returns the result as a Java string. Implemented per
//! CO_Lang_제작계획.md §6.1.2.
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
//! package dev.colang
//!
//! object CoEngine {
//!     init { System.loadLibrary("co_jni") }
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

use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};

use co_interpreter::Value;
use co_source::FileId;
use co_udl::LanguageProfile;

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
/// JNI function-table index of `GetStringUTFLength` (JDK 8 `JNINativeInterface`).
/// Test-only: the exports below only need 167/169/170, but the layout test
/// verifies this slot against the documented JDK 8 table.
#[cfg(test)]
const IDX_GET_STRING_UTF_LENGTH: usize = 168;
/// JNI function-table index of `GetStringUTFChars`.
const IDX_GET_STRING_UTF_CHARS: usize = 169;
/// JNI function-table index of `ReleaseStringUTFChars`.
const IDX_RELEASE_STRING_UTF_CHARS: usize = 170;

type NewStringUTFFn = unsafe extern "system" fn(*mut JNIEnv, *const c_char) -> jstring;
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
    let get_chars: GetStringUTFCharsFn = non_null_fn(env, IDX_GET_STRING_UTF_CHARS)?;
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
// Evaluation pipeline (mirrors co-cli's build: lexer → parser → interpreter)
// ---------------------------------------------------------------------------

fn builtin_profile(name: Option<&str>) -> Option<LanguageProfile> {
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

/// Pure (JVM-free) evaluation: source + profile name → output-or-error text.
/// This is the exact body behind `nativeEvalString`, exposed for unit tests.
///
/// 트리 인터프리터의 재귀 평가는 co 호출 레벨당 수십 KB의 네이티브 스택을
/// 소모한다(CO_LANG_REVIEW_2026-09-02.md P0 A-1). JVM 스레드의 스택 크기는
/// 통제할 수 없으므로 전체 eval 파이프라인을 큰 스택의 워커 스레드에서
/// 실행한다. 출력 캡처(thread_local)가 같은 스레드에서 clear→eval→take
/// 되는 것도 이 경계가 보장한다. JNI 환경 포인터는 워커로 넘기지 않는다 —
/// Java 문자열은 JNI 스레드에서 소유 String으로 읽은 뒤 전달된다.
pub fn eval_payload(source: &str, profile_name: Option<&str>) -> String {
    let source = source.to_string();
    let profile_name = profile_name.map(str::to_string);
    let run = move || eval_payload_inner(&source, profile_name.as_deref());
    std::thread::Builder::new()
        .name("co-eval".into())
        .stack_size(RUNTIME_STACK_SIZE)
        .spawn(run)
        .and_then(|handle| {
            handle
                .join()
                .map_err(|_| std::io::Error::other("worker panicked"))
        })
        .unwrap_or_else(|_| "error: internal panic while evaluating source".to_string())
}

/// JNI eval 실행 스택 크기 — co-cli 런타임 스레드와 동일한 상한.
#[cfg(target_pointer_width = "64")]
const RUNTIME_STACK_SIZE: usize = 512 * 1024 * 1024; // 512 MiB
#[cfg(not(target_pointer_width = "64"))]
const RUNTIME_STACK_SIZE: usize = 64 * 1024 * 1024; // 64 MiB

fn eval_payload_inner(source: &str, profile_name: Option<&str>) -> String {
    let Some(profile) = builtin_profile(profile_name) else {
        return format!("error: unknown profile '{}'", profile_name.unwrap_or(""));
    };

    co_driver::capture_clear();
    let prep = co_driver::prepare_source(source, FileId::new(0), &profile);

    // JNI 의미론 (co-driver 위의 얇은 래퍼, 기존 동작 유지):
    // - bare(프로그램 파싱 실패 기원): 별칭 없음. expr은 비-Unit 값을
    //   display하고 stmt는 값을 버린다.
    // - bare(빈 프로그램 기원) + 프로그램: 프로필 별칭 적용, 비-Unit 값 display.
    let bare_aliases = matches!(
        &prep.stage,
        co_driver::Stage::BareExpr {
            empty_program: true,
            ..
        } | co_driver::Stage::BareStmt {
            empty_program: true,
            ..
        }
    );
    let show_bare_value = match &prep.stage {
        co_driver::Stage::BareExpr { .. } => true,
        co_driver::Stage::BareStmt { empty_program, .. } => *empty_program,
        _ => false,
    };

    match &prep.stage {
        co_driver::Stage::LexFailed(lexer_errors) => {
            let first = &lexer_errors[0];
            return format!(
                "error: {} lexer error(s); first at byte {}: {}",
                lexer_errors.len(),
                first.span.start,
                first.message
            );
        }
        co_driver::Stage::ParseFailed { program_error } => {
            return if *program_error {
                "error: parse error: input is not a program, expression, or statement".to_string()
            } else {
                // 빈 프로그램 + bare 폴백 실패 — 기존에는 RuntimeError::Other로 보고됐다.
                "error: runtime error: no items and input is not a single expression".to_string()
            };
        }
        _ => {}
    }

    match co_driver::execute(prep, &profile, bare_aliases) {
        Ok(Some(value)) => {
            if show_bare_value && !matches!(value, Value::Unit) {
                co_driver::capture_append_value(&value);
            }
            co_driver::capture_take()
        }
        Ok(None) => co_driver::capture_take(),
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

/// `dev.colang.CoEngine.nativeEvalString(String source, String? profile) -> String`
///
/// Evaluates Co source and returns the captured program output as a Java
/// string; on any failure returns an "error: ..." string instead. Each call
/// runs a fresh pipeline (no persistent engine state on the Java side yet).
///
/// # Safety
/// Must be called by the JVM with real JNIEnv/jstring arguments on a
/// Java thread.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn Java_dev_colang_CoEngine_nativeEvalString(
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
    .unwrap_or_else(|_| "error: internal panic in co-jni".to_string());

    let payload = map_payload_to_java(&payload);
    unsafe { new_java_string(env, &payload) }
}

/// `dev.colang.CoEngine.nativeVersion() -> String`
///
/// # Safety
/// Must be called by the JVM with a real JNIEnv on a Java thread.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn Java_dev_colang_CoEngine_nativeVersion(
    env: *mut JNIEnv,
    _class: jclass,
) -> jstring {
    let version = catch_unwind(|| "co-lang 0.1.0".to_string())
        .unwrap_or_else(|_| "error: internal panic in co-jni".to_string());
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
        assert!(builtin_profile(Some("Co")).is_some());
        assert!(builtin_profile(Some("Ja")).is_none());
        assert!(builtin_profile(Some("Zh")).is_none());
        assert!(builtin_profile(None).is_some());
        assert!(builtin_profile(Some("")).is_some());
    }
}
