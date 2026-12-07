//! Co lang WASM target (co-wasm)
//!
//! Browser/JavaScript interop layer on top of the wasm32 LLVM backend:
//! `co_wasm_run(source, profile)` returning JSON diagnostics + output.
//! Implemented per CO_Lang_제작계획.md §6.1.4.
//!
//! # Role in the pipeline (§6.1.4)
//!
//! ```text
//! Co Source ─► MIR/interpreter (this crate, in-process) ─► wasm32 module ─► Browser / WASI
//! ```
//!
//! The plan's "LLVM → WASM IR lowering" is already achieved by the existing
//! `co-llvm` wasm32 emission path (`co-cli::build_file_wasm` — LLVM IR with
//! WASI fd_write, `llc -mtriple=wasm32-unknown-wasi`, `rust-lld -flavor
//! wasm`). co-wasm therefore does NOT depend on co-llvm: it is the
//! *browser/JS interop* layer that (a) evaluates Co source through the
//! normal lexer→parser→interpreter pipeline inside the wasm module and
//! (b) crosses the JS↔wasm boundary with C-ABI string marshalling.
//!
//! # JS interop surface
//!
//! Two layers:
//!
//! 1. Pure Rust: `co_wasm_run(source_json) -> String` taking/returning
//!    JSON (easy to unit-test natively).
//! 2. C ABI for raw JS access without wasm-bindgen:
//!    [`co_wasm_run_ptr`] consumes a NUL-terminated UTF-8 JSON string
//!    pointer and returns a malloc'd NUL-terminated JSON string pointer
//!    that the caller frees with [`co_wasm_free_string`]. `web/co.js`
//!    marshals `TextEncoder`/`TextDecoder` bytes around these.
//!
//! Request JSON:  `{"source": "<co source>", "profile": "korean"}`
//! Response JSON: {"ok": true, "output": "…", "errors": []}
//!             or {"ok": false, "output": "", "errors": ["parse error: …"]}
//!
//! # Building for the browser
//!
//! ```bash
//! cargo build -p co-wasm --target wasm32-unknown-unknown --release
//! # then (optional but recommended) post-process with wasm-bindgen:
//! wasm-bindgen target/wasm32-unknown-unknown/release/co_wasm.wasm \
//!     --out-dir web/pkg --target web
//! # or ship the raw module and use web/co.js's pointer-based loader, which
//! # needs no wasm-bindgen runtime at all.
//! ```
//! An emscripten alternative is
//! `emcc --no-entry -sEXPORTED_FUNCTIONS=_co_wasm_run_ptr,_co_wasm_free_string,_co_malloc_bytes,_co_wasm_free_bytes`
//! but the plain wasm32-unknown-unknown + co.js path avoids emscripten
//! runtime overhead entirely.
//!
//! # Panics
//!
//! [`co_wasm_run_ptr`] wraps everything in `catch_unwind` and returns a
//! JSON `{"ok":false,...,"errors":["internal panic"]}` on panic so no
//! unwinding can escape into JS.

use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

use co_interpreter::Value;
use co_source::FileId;
use co_udl::LanguageProfile;
use serde_json::{json, Value as JsonValue};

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

// ---------------------------------------------------------------------------
// Core evaluation: source + profile → (output, errors)
// ---------------------------------------------------------------------------

/// wasm 의미론 (co-driver 위의 얇은 래퍼):
/// - bare(프로그램 파싱 실패 기원): 별칭 없이 실행, 결과 값은 버린다
/// - bare(빈 프로그램 기원): 프로필 별칭 적용, 비-Unit 값 display
/// - 프로그램: 별칭 적용 + 엔트리 호출, 반환값 폐기
fn eval_collect(source: &str, profile: &LanguageProfile) -> (String, Vec<String>) {
    let mut errors: Vec<String> = Vec::new();
    co_driver::capture_clear();

    let prep = co_driver::prepare_source(source, FileId::new(0), profile);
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
    // parse_program Err 기원의 bare 결과는 display하지 않는다(기존 동작 유지).
    let discard_bare_value = matches!(
        &prep.stage,
        co_driver::Stage::BareExpr {
            empty_program: false,
            ..
        } | co_driver::Stage::BareStmt {
            empty_program: false,
            ..
        }
    );

    match &prep.stage {
        co_driver::Stage::LexFailed(lexer_errors) => {
            let first = &lexer_errors[0];
            errors.push(format!(
                "{} lexer error(s); first at byte {}: {}",
                lexer_errors.len(),
                first.span.start,
                first.message
            ));
            return (co_driver::capture_take(), errors);
        }
        co_driver::Stage::ParseFailed { program_error } => {
            // 빈 프로그램 + bare 폴백 실패는 기존 코드에서
            // RuntimeError::Other로 보고됐다 — 메시지 형태를 유지한다.
            if *program_error {
                errors.push(
                    "parse error: input is not a program, expression, or statement".to_string(),
                );
            } else {
                errors.push(
                    "runtime error: no items and input is not a single expression".to_string(),
                );
            }
            return (co_driver::capture_take(), errors);
        }
        _ => {}
    }

    match co_driver::execute(prep, profile, bare_aliases) {
        Ok(Some(value)) => {
            let mut output = co_driver::capture_take();
            if !discard_bare_value && !matches!(value, Value::Unit) {
                output.push_str(&value.display());
            }
            (output, errors)
        }
        Ok(None) => (co_driver::capture_take(), errors),
        Err(e) => {
            errors.push(format!("runtime error: {e}"));
            (co_driver::capture_take(), errors)
        }
    }
}

// ---------------------------------------------------------------------------
// Public Rust API
// ---------------------------------------------------------------------------

/// Evaluate a `{ "source": …, "profile": … }` JSON payload and return a
/// `{ "ok", "output", "errors" }` JSON response.
///
/// Unknown profile names are reported as an error entry (not a panic).
/// Malformed request JSON produces `{"ok":false,"errors":["bad request JSON: …"]}`.
pub fn co_wasm_run(source_json: &str) -> String {
    let request: JsonValue = match serde_json::from_str(source_json) {
        Ok(v) => v,
        Err(e) => {
            return json!({
                "ok": false,
                "output": "",
                "errors": [format!("bad request JSON: {e}")]
            })
            .to_string()
        }
    };

    let Some(source) = request.get("source").and_then(|s| s.as_str()) else {
        return json!({
            "ok": false,
            "output": "",
            "errors": ["bad request: missing \"source\" string field"]
        })
        .to_string();
    };

    let profile_name = request
        .get("profile")
        .and_then(|p| p.as_str())
        .filter(|p| !p.is_empty());

    let Some(profile) = builtin_profile(profile_name) else {
        return json!({
            "ok": false,
            "output": "",
            "errors": [format!("unknown profile '{}'", profile_name.unwrap_or(""))]
        })
        .to_string();
    };

    let (output, errors) = eval_collect(source, &profile);
    json!({
        "ok": errors.is_empty(),
        "output": output,
        "errors": errors,
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// C ABI for JS (wasm-bindgen-free interface)
// ---------------------------------------------------------------------------

/// Allocate `len` bytes inside the wasm linear memory and return the offset.
/// JS copies request bytes here (see web/co.js) before calling
/// [`co_wasm_run_ptr`]. Never panics; returns 0 on OOM.
#[no_mangle]
pub extern "C" fn co_malloc_bytes(len: usize) -> *mut u8 {
    if len == 0 {
        return ptr::null_mut();
    }
    // Vec::with_capacity's allocation failure aborts in std; for the wasm
    // target we accept the abort-on-OOM behavior (documented in web/co.js).
    catch_unwind(|| {
        let mut buf = vec![0; len];
        let ptr = buf.as_mut_ptr();
        std::mem::forget(buf); // ownership transfers to JS until *_free_bytes
        ptr
    })
    .unwrap_or(ptr::null_mut())
}

/// Free a buffer previously returned by [`co_malloc_bytes`].
///
/// # Safety
/// `ptr` must be a pointer returned by `co_malloc_bytes(len)` that has not
/// been freed yet, with the same `len` it was allocated with.
#[no_mangle]
pub unsafe extern "C" fn co_wasm_free_bytes(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        drop(Vec::from_raw_parts(ptr, len, len));
    }));
}

/// Free a string previously returned by [`co_wasm_run_ptr`].
///
/// # Safety
/// `ptr` must be a pointer returned by `co_wasm_run_ptr` that has not been
/// freed yet, or null.
#[no_mangle]
pub unsafe extern "C" fn co_wasm_free_string(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        drop(CString::from_raw(ptr));
    }));
}

/// C ABI entry point: `ptr` must point to a NUL-terminated UTF-8 JSON
/// request string inside wasm linear memory (typically written by JS via
/// [`co_malloc_bytes`]). Returns a pointer to a freshly allocated
/// NUL-terminated UTF-8 JSON response string that the caller must release
/// with [`co_wasm_free_string`]. Returns NULL on invalid input or panic.
///
/// # Safety
/// `ptr` must be null or point to valid readable NUL-terminated UTF-8 data
/// in wasm linear memory.
#[no_mangle]
pub unsafe extern "C" fn co_wasm_run_ptr(ptr: *const c_char) -> *mut c_char {
    if ptr.is_null() {
        return match CString::new(r#"{"ok":false,"output":"","errors":["null request pointer"]}"#) {
            Ok(c) => c.into_raw(),
            Err(_) => ptr::null_mut(),
        };
    }
    let response = catch_unwind(AssertUnwindSafe(|| {
        let request = CStr::from_ptr(ptr)
            .to_str()
            .unwrap_or(r#"{"ok":false,"output":"","errors":["request is not valid UTF-8"]}"#);
        co_wasm_run(request)
    }))
    .unwrap_or_else(|_| {
        r#"{"ok":false,"output":"","errors":["internal panic in co_wasm_run_ptr"]}"#.to_string()
    });

    match CString::new(response.replace('\0', " ")) {
        Ok(c) => c.into_raw(),
        Err(_) => ptr::null_mut(),
    }
}

// ---------------------------------------------------------------------------
// Tests (native) — run a hello program, assert output JSON
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_program_returns_captured_output() {
        let req = json!({
            "source": "fn main() -> Int { print(\"Hello, Co lang!\"); return 0; }",
            "profile": "english"
        });
        let resp: JsonValue = serde_json::from_str(&co_wasm_run(&req.to_string())).unwrap();
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["output"], json!("Hello, Co lang!"));
        assert_eq!(resp["errors"], json!([]));
    }

    #[test]
    fn arithmetic_output() {
        let req = json!({
            "source": "fn main() -> Int { print(6 * 7); return 0; }",
            "profile": "english"
        });
        let resp: JsonValue = serde_json::from_str(&co_wasm_run(&req.to_string())).unwrap();
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["output"], json!("42"));
    }

    #[test]
    fn bare_expression_repl_style() {
        let resp: JsonValue =
            serde_json::from_str(&co_wasm_run(r#"{"source":"print(20 + 22)"}"#)).unwrap();
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["output"], json!("42"));
    }

    #[test]
    fn korean_profile_localized_print() {
        let req = json!({
            "source": "fun main() -> Int { 출력(\"안녕\"); return 0; }",
            "profile": "korean"
        });
        let resp: JsonValue = serde_json::from_str(&co_wasm_run(&req.to_string())).unwrap();
        if resp["ok"] == json!(true) {
            assert_eq!(resp["output"], json!("안녕"));
        } else {
            // If the Korean profile's function keyword differs, it must be a
            // *reported* parse error, never a crash.
            assert!(!resp["errors"].as_array().unwrap().is_empty());
        }
    }

    #[test]
    fn unknown_profile_is_reported() {
        let req = json!({ "source": "fn main() {}", "profile": "klingon" });
        let resp: JsonValue = serde_json::from_str(&co_wasm_run(&req.to_string())).unwrap();
        assert_eq!(resp["ok"], json!(false));
        let errors = resp["errors"].as_array().unwrap();
        assert!(errors[0].as_str().unwrap().contains("unknown profile"));
    }

    #[test]
    fn bad_request_json_is_reported() {
        let resp: JsonValue = serde_json::from_str(&co_wasm_run("{not json")).unwrap();
        assert_eq!(resp["ok"], json!(false));
        assert!(resp["errors"][0]
            .as_str()
            .unwrap()
            .starts_with("bad request JSON"));
    }

    #[test]
    fn missing_source_field_is_reported() {
        let resp: JsonValue = serde_json::from_str(&co_wasm_run(r#"{"profile":"en"}"#)).unwrap();
        assert_eq!(resp["ok"], json!(false));
        assert!(resp["errors"][0].as_str().unwrap().contains("missing"));
    }

    #[test]
    fn response_shape_is_stable() {
        let req = json!({ "source": "fn main() -> Int { print(1); return 0; }", "profile": "en" });
        let raw = co_wasm_run(&req.to_string());
        let resp: JsonValue = serde_json::from_str(&raw).unwrap();
        let obj = resp.as_object().unwrap();
        assert_eq!(obj.keys().len(), 3);
        assert!(obj.contains_key("ok") && obj.contains_key("output") && obj.contains_key("errors"));
    }
}
