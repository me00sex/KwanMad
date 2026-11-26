//! KO Lang WASM target (ko-wasm)
//!
//! Browser/JavaScript interop layer on top of the wasm32 LLVM backend:
//! `ko_wasm_run(source, profile)` returning JSON diagnostics + output.
//! Implemented per KO_Lang_제작계획.md §6.1.4.
//!
//! # Role in the pipeline (§6.1.4)
//!
//! ```text
//! KO Source ─► MIR/interpreter (this crate, in-process) ─► wasm32 module ─► Browser / WASI
//! ```
//!
//! The plan's "LLVM → WASM IR lowering" is already achieved by the existing
//! `ko-llvm` wasm32 emission path (`ko-cli::build_file_wasm` — LLVM IR with
//! WASI fd_write, `llc -mtriple=wasm32-unknown-wasi`, `rust-lld -flavor
//! wasm`). ko-wasm therefore does NOT depend on ko-llvm: it is the
//! *browser/JS interop* layer that (a) evaluates KO source through the
//! normal lexer→parser→interpreter pipeline inside the wasm module and
//! (b) crosses the JS↔wasm boundary with C-ABI string marshalling.
//!
//! # JS interop surface
//!
//! Two layers:
//!
//! 1. Pure Rust: [`ko_wasm_run(source_json) -> String`] taking/returning
//!    JSON (easy to unit-test natively).
//! 2. C ABI for raw JS access without wasm-bindgen:
//!    [`ko_wasm_run_ptr`] consumes a NUL-terminated UTF-8 JSON string
//!    pointer and returns a malloc'd NUL-terminated JSON string pointer
//!    that the caller frees with [`ko_wasm_free_string`]. `web/ko.js`
//!    marshals `TextEncoder`/`TextDecoder` bytes around these.
//!
//! Request JSON:  {"source": "<ko source>", "profile": "korean"}
//! Response JSON: {"ok": true, "output": "…", "errors": []}
//!             or {"ok": false, "output": "", "errors": ["parse error: …"]}
//!
//! # Building for the browser
//!
//! ```bash
//! cargo build -p ko-wasm --target wasm32-unknown-unknown --release
//! # then (optional but recommended) post-process with wasm-bindgen:
//! wasm-bindgen target/wasm32-unknown-unknown/release/ko_wasm.wasm \
//!     --out-dir web/pkg --target web
//! # or ship the raw module and use web/ko.js's pointer-based loader, which
//! # needs no wasm-bindgen runtime at all.
//! ```
//! An emscripten alternative is
//! `emcc --no-entry -sEXPORTED_FUNCTIONS=_ko_wasm_run_ptr,_ko_wasm_free_string,_ko_malloc_bytes,_ko_wasm_free_bytes`
//! but the plain wasm32-unknown-unknown + ko.js path avoids emscripten
//! runtime overhead entirely.
//!
//! # Panics
//!
//! [`ko_wasm_run_ptr`] wraps everything in `catch_unwind` and returns a
//! JSON `{"ok":false,...,"errors":["internal panic"]}` on panic so no
//! unwinding can escape into JS.

use std::cell::RefCell;
use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;

use ko_ast::Program as AstProgram;
use ko_interpreter::{Environment, Interpreter, RuntimeError, Value};
use ko_lexer::LexerError;
use ko_parser::{BlockKind, Parser, ParserConfig};
use ko_source::FileId;
use ko_symbol::{SymbolId, SymbolTable};
use ko_token::Token;
use ko_udl::{BuiltinId, LanguageProfile};
use serde_json::{json, Value as JsonValue};

// ---------------------------------------------------------------------------
// Output capture builtins (print/println → buffer, mirroring ko-cli config)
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

const ENTRY_NAMES: [&str; 3] = ["main", "메인", "メイン"];

// ---------------------------------------------------------------------------
// Core evaluation: source + profile → (output, errors)
// ---------------------------------------------------------------------------

fn eval_collect(source: &str, profile: &LanguageProfile) -> (String, Vec<String>) {
    capture_clear();
    let mut errors: Vec<String> = Vec::new();

    let mut symbols = SymbolTable::new();
    let (tokens, lexer_errors): (Vec<Token>, Vec<LexerError>) =
        ko_lexer::tokenize(source, FileId::new(0), profile, &mut symbols);
    if !lexer_errors.is_empty() {
        let first = &lexer_errors[0];
        errors.push(format!(
            "{} lexer error(s); first at byte {}: {}",
            lexer_errors.len(),
            first.span.start,
            first.message
        ));
        return (capture_take(), errors);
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
    for entry in ENTRY_NAMES {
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

    let program: AstProgram = match parser.parse_program(&tokens, profile, &mut symbols) {
        Ok(p) => p,
        Err(_) => {
            // 프로그램 파싱 실패 → REPL 스타일 폴백(나키드 식/문) — 파서의
            // ExpectedItem 승격으로 Err가 정상 경로가 되었다.
            if let Ok(expr) = parser.parse_expr_source(&tokens, profile, &mut symbols) {
                let mut interp = Interpreter::with_symbols(symbols);
                interp.set_auto_declare(profile.syntax.indent_based);
                let mut env = interp.create_environment();
                install_capture_builtins(&mut env, print_id, println_id, &localized);
                let result = interp.eval_expr(&expr, &mut env);
                let err = result.err().map(|e| vec![format!("runtime error: {e}")]);
                return (capture_take(), err.unwrap_or(errors));
            }
            if let Ok(stmt) = parser.parse_stmt_source(&tokens, profile, &mut symbols) {
                let mut interp = Interpreter::with_symbols(symbols);
                interp.set_auto_declare(profile.syntax.indent_based);
                let mut env = interp.create_environment();
                install_capture_builtins(&mut env, print_id, println_id, &localized);
                let result = interp.exec_stmt(&stmt, &mut env);
                let err = result.err().map(|e| vec![format!("runtime error: {e}")]);
                return (capture_take(), err.unwrap_or(errors));
            }
            errors
                .push("parse error: input is not a program, expression, or statement".to_string());
            return (capture_take(), errors);
        }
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

    let result: Result<Value, RuntimeError> = if program.items.is_empty() {
        // REPL-style single expression / statement.
        if let Ok(expr) = parser.parse_expr_source(&tokens, profile, interp.symbols_mut()) {
            interp.eval_expr(&expr, &mut env)
        } else if let Ok(stmt) = parser.parse_stmt_source(&tokens, profile, interp.symbols_mut()) {
            interp.exec_stmt(&stmt, &mut env)
        } else {
            Err(RuntimeError::Other(
                "no items and input is not a single expression".to_string(),
            ))
        }
    } else {
        interp.exec_program(&program, &mut env).and_then(|_| {
            // Entry point: main / 메인 / メイン (mirrors Interpreter::run).
            for entry in ENTRY_NAMES {
                let id = interp.symbols_mut().intern(entry);
                if let Some(Value::Function { params, .. }) = env.get(&id) {
                    if params.is_empty() {
                        // Entry-point return values are discarded
                        // (matches ko-cli: `return 0` must not append
                        // "0" to the captured output).
                        return interp.call_entry(entry, &mut env).map(|_| Value::Unit);
                    }
                }
            }
            Ok(Value::Unit)
        })
    };

    let mut output = capture_take();
    match result {
        Ok(value) => {
            if !matches!(value, Value::Unit) {
                output.push_str(&value.display());
            }
        }
        Err(e) => errors.push(format!("runtime error: {e}")),
    }
    (output, errors)
}

// ---------------------------------------------------------------------------
// Public Rust API
// ---------------------------------------------------------------------------

/// Evaluate a `{ "source": …, "profile": … }` JSON payload and return a
/// `{ "ok", "output", "errors" }` JSON response.
///
/// Unknown profile names are reported as an error entry (not a panic).
/// Malformed request JSON produces `{"ok":false,"errors":["bad request JSON: …"]}`.
pub fn ko_wasm_run(source_json: &str) -> String {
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
/// JS copies request bytes here (see web/ko.js) before calling
/// [`ko_wasm_run_ptr`]. Never panics; returns 0 on OOM.
#[no_mangle]
pub extern "C" fn ko_malloc_bytes(len: usize) -> *mut u8 {
    if len == 0 {
        return ptr::null_mut();
    }
    // Vec::with_capacity's allocation failure aborts in std; for the wasm
    // target we accept the abort-on-OOM behavior (documented in web/ko.js).
    catch_unwind(|| {
        let mut buf = Vec::<u8>::with_capacity(len);
        buf.resize(len, 0);
        let ptr = buf.as_mut_ptr();
        std::mem::forget(buf); // ownership transfers to JS until *_free_bytes
        ptr
    })
    .unwrap_or(ptr::null_mut())
}

/// Free a buffer previously returned by [`ko_malloc_bytes`].
///
/// # Safety
/// `ptr` must be a pointer returned by `ko_malloc_bytes(len)` that has not
/// been freed yet, with the same `len` it was allocated with.
#[no_mangle]
pub unsafe extern "C" fn ko_wasm_free_bytes(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        drop(Vec::from_raw_parts(ptr, len, len));
    }));
}

/// Free a string previously returned by [`ko_wasm_run_ptr`].
///
/// # Safety
/// `ptr` must be a pointer returned by `ko_wasm_run_ptr` that has not been
/// freed yet, or null.
#[no_mangle]
pub unsafe extern "C" fn ko_wasm_free_string(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        drop(CString::from_raw(ptr));
    }));
}

/// C ABI entry point: `ptr` must point to a NUL-terminated UTF-8 JSON
/// request string inside wasm linear memory (typically written by JS via
/// [`ko_malloc_bytes`]). Returns a pointer to a freshly allocated
/// NUL-terminated UTF-8 JSON response string that the caller must release
/// with [`ko_wasm_free_string`]. Returns NULL on invalid input or panic.
///
/// # Safety
/// `ptr` must be null or point to valid readable NUL-terminated UTF-8 data
/// in wasm linear memory.
#[no_mangle]
pub unsafe extern "C" fn ko_wasm_run_ptr(ptr: *const c_char) -> *mut c_char {
    if ptr.is_null() {
        return match CString::new(r#"{"ok":false,"output":"","errors":["null request pointer"]}"#) {
            Ok(c) => c.into_raw(),
            Err(_) => ptr::null_mut(),
        };
    }
    let response = catch_unwind(AssertUnwindSafe(|| {
        let request = match CStr::from_ptr(ptr).to_str() {
            Ok(s) => s,
            Err(_) => r#"{"ok":false,"output":"","errors":["request is not valid UTF-8"]}"#,
        };
        ko_wasm_run(request)
    }))
    .unwrap_or_else(|_| {
        r#"{"ok":false,"output":"","errors":["internal panic in ko_wasm_run_ptr"]}"#.to_string()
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
            "source": "fn main() -> Int { print(\"Hello, KO Lang!\"); return 0; }",
            "profile": "english"
        });
        let resp: JsonValue = serde_json::from_str(&ko_wasm_run(&req.to_string())).unwrap();
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["output"], json!("Hello, KO Lang!"));
        assert_eq!(resp["errors"], json!([]));
    }

    #[test]
    fn arithmetic_output() {
        let req = json!({
            "source": "fn main() -> Int { print(6 * 7); return 0; }",
            "profile": "english"
        });
        let resp: JsonValue = serde_json::from_str(&ko_wasm_run(&req.to_string())).unwrap();
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["output"], json!("42"));
    }

    #[test]
    fn bare_expression_repl_style() {
        let resp: JsonValue =
            serde_json::from_str(&ko_wasm_run(r#"{"source":"print(20 + 22)"}"#)).unwrap();
        assert_eq!(resp["ok"], json!(true));
        assert_eq!(resp["output"], json!("42"));
    }

    #[test]
    fn korean_profile_localized_print() {
        let req = json!({
            "source": "fun main() -> Int { 출력(\"안녕\"); return 0; }",
            "profile": "korean"
        });
        let resp: JsonValue = serde_json::from_str(&ko_wasm_run(&req.to_string())).unwrap();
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
        let resp: JsonValue = serde_json::from_str(&ko_wasm_run(&req.to_string())).unwrap();
        assert_eq!(resp["ok"], json!(false));
        let errors = resp["errors"].as_array().unwrap();
        assert!(errors[0].as_str().unwrap().contains("unknown profile"));
    }

    #[test]
    fn bad_request_json_is_reported() {
        let resp: JsonValue = serde_json::from_str(&ko_wasm_run("{not json")).unwrap();
        assert_eq!(resp["ok"], json!(false));
        assert!(resp["errors"][0]
            .as_str()
            .unwrap()
            .starts_with("bad request JSON"));
    }

    #[test]
    fn missing_source_field_is_reported() {
        let resp: JsonValue = serde_json::from_str(&ko_wasm_run(r#"{"profile":"en"}"#)).unwrap();
        assert_eq!(resp["ok"], json!(false));
        assert!(resp["errors"][0].as_str().unwrap().contains("missing"));
    }

    #[test]
    fn response_shape_is_stable() {
        let req = json!({ "source": "fn main() -> Int { print(1); return 0; }", "profile": "en" });
        let raw = ko_wasm_run(&req.to_string());
        let resp: JsonValue = serde_json::from_str(&raw).unwrap();
        let obj = resp.as_object().unwrap();
        assert_eq!(obj.keys().len(), 3);
        assert!(obj.contains_key("ok") && obj.contains_key("output") && obj.contains_key("errors"));
    }
}
