//! P3-2: Option and Result type support tests.
//!
//! Verifies constructors, pattern matching, methods, type checking.

use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

fn co() -> &'static str {
    env!("CARGO_BIN_EXE_co")
}

static NEXT_ID: AtomicU32 = AtomicU32::new(0);

fn temp_co_file(name: &str, source: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join("co-option-result-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let id = NEXT_ID.fetch_add(1, Ordering::SeqCst);
    let path = dir.join(format!("{}_{}_{}.dokdo", std::process::id(), id, name));
    std::fs::write(&path, source).unwrap();
    path
}

fn run_co(source: &str) -> (bool, String) {
    let path = temp_co_file("run", source);
    let out = Command::new(co())
        .args(["run", path.to_str().unwrap()])
        .output()
        .expect("failed to run co");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let _ = std::fs::remove_file(&path);
    (out.status.success(), text)
}

fn check_co(source: &str) -> (bool, String) {
    let path = temp_co_file("check", source);
    let out = Command::new(co())
        .args(["check", path.to_str().unwrap()])
        .output()
        .expect("failed to run co check");
    let text = String::from_utf8_lossy(&out.stderr).to_string();
    let _ = std::fs::remove_file(&path);
    (out.status.success(), text)
}

// ---------- Constructor + pattern matching tests ----------

#[test]
fn option_some_pattern_match() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Some(42);
            match x {
                Some(v) => print(v),
                None => print(0),
            }
            return 0;
        }",
    );
    assert!(ok, "match Some(v) should work: {out}");
    assert!(out.contains("42"), "expected 42 from Some match: {out}");
}

#[test]
fn option_none_pattern_match() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x: Option<Int> = None;
            match x {
                Some(v) => print(v),
                None => print(-1),
            }
            return 0;
        }",
    );
    assert!(ok, "match None should work: {out}");
    assert!(out.contains("-1"), "expected -1 from None match: {out}");
}

#[test]
fn result_ok_pattern_match() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Ok(100);
            match x {
                Ok(v) => print(v),
                Err(e) => print(e),
            }
            return 0;
        }",
    );
    assert!(ok, "match Ok(v) should work: {out}");
    assert!(out.contains("100"), "expected 100 from Ok match: {out}");
}

#[test]
fn result_err_pattern_match() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Err(\"oops\");
            match x {
                Ok(v) => print(v),
                Err(e) => print(e),
            }
            return 0;
        }",
    );
    assert!(ok, "match Err(e) should work: {out}");
    assert!(out.contains("oops"), "expected oops from Err match: {out}");
}

// ---------- Option method tests ----------

#[test]
fn option_unwrap_some() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Some(42);
            print(x.unwrap());
            return 0;
        }",
    );
    assert!(ok, "Some.unwrap() should work: {out}");
    assert!(out.contains("42"), "expected 42: {out}");
}

#[test]
fn option_unwrap_or_some() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Some(42);
            print(x.unwrap_or(0));
            return 0;
        }",
    );
    assert!(ok, "Some.unwrap_or() should work: {out}");
    assert!(out.contains("42"), "expected 42: {out}");
}

#[test]
fn option_unwrap_or_none() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x: Option<Int> = None;
            print(x.unwrap_or(99));
            return 0;
        }",
    );
    assert!(ok, "None.unwrap_or() should work: {out}");
    assert!(out.contains("99"), "expected 99: {out}");
}

#[test]
fn option_is_some_is_none() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Some(1);
            let y: Option<Int> = None;
            print(x.is_some());
            print(x.is_none());
            print(y.is_some());
            print(y.is_none());
            return 0;
        }",
    );
    assert!(ok, "is_some/is_none should work: {out}");
    assert!(out.contains("true"), "expected true: {out}");
    assert!(out.contains("false"), "expected false: {out}");
}

#[test]
fn option_map_some() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Some(5);
            let y = x.map(|v| v * 2);
            match y {
                Some(v) => print(v),
                None => print(-1),
            }
            return 0;
        }",
    );
    assert!(ok, "Some.map() should work: {out}");
    assert!(out.contains("10"), "expected 10 from mapped Some: {out}");
}

#[test]
fn option_map_none() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x: Option<Int> = None;
            let y = x.map(|v| v * 2);
            match y {
                Some(v) => print(v),
                None => print(-1),
            }
            return 0;
        }",
    );
    assert!(ok, "None.map() should work: {out}");
    assert!(out.contains("-1"), "expected -1 from mapped None: {out}");
}

#[test]
fn option_or_some() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Some(1);
            let y = x.or(Some(2));
            match y {
                Some(v) => print(v),
                None => print(-1),
            }
            return 0;
        }",
    );
    assert!(ok, "Some.or() should work: {out}");
    assert!(out.contains("1"), "expected 1 (prefer Some): {out}");
}

#[test]
fn option_or_none() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x: Option<Int> = None;
            let y = x.or(Some(2));
            match y {
                Some(v) => print(v),
                None => print(-1),
            }
            return 0;
        }",
    );
    assert!(ok, "None.or() should work: {out}");
    assert!(out.contains("2"), "expected 2 (fallback): {out}");
}

// ---------- Result method tests ----------

#[test]
fn result_unwrap_ok() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Ok(42);
            print(x.unwrap());
            return 0;
        }",
    );
    assert!(ok, "Ok.unwrap() should work: {out}");
    assert!(out.contains("42"), "expected 42: {out}");
}

#[test]
fn result_unwrap_or_ok() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Ok(42);
            print(x.unwrap_or(0));
            return 0;
        }",
    );
    assert!(ok, "Ok.unwrap_or() should work: {out}");
    assert!(out.contains("42"), "expected 42: {out}");
}

#[test]
fn result_unwrap_or_err() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x: Result<Int, String> = Err(\"fail\");
            print(x.unwrap_or(99));
            return 0;
        }",
    );
    assert!(ok, "Err.unwrap_or() should work: {out}");
    assert!(out.contains("99"), "expected 99: {out}");
}

#[test]
fn result_is_ok_is_err() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Ok(1);
            let y: Result<Int, String> = Err(\"nope\");
            print(x.is_ok());
            print(x.is_err());
            print(y.is_ok());
            print(y.is_err());
            return 0;
        }",
    );
    assert!(ok, "is_ok/is_err should work: {out}");
    assert!(out.contains("true"), "expected true: {out}");
    assert!(out.contains("false"), "expected false: {out}");
}

#[test]
fn result_map_ok() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x = Ok(5);
            let y = x.map(|v| v * 2);
            match y {
                Ok(v) => print(v),
                Err(e) => print(e),
            }
            return 0;
        }",
    );
    assert!(ok, "Ok.map() should work: {out}");
    assert!(out.contains("10"), "expected 10 from mapped Ok: {out}");
}

#[test]
fn result_map_err_passthrough() {
    let (ok, out) = run_co(
        "fn main() -> Int {
            let x: Result<Int, String> = Err(\"fail\");
            let y = x.map(|v| v * 2);
            match y {
                Ok(v) => print(v),
                Err(e) => print(e),
            }
            return 0;
        }",
    );
    assert!(ok, "Err.map() should pass through: {out}");
    assert!(out.contains("fail"), "expected fail from mapped Err: {out}");
}

// ---------- Integration with functions ----------

#[test]
fn option_return_from_function() {
    let (ok, out) = run_co(
        "fn find(x: Int) -> Option<Int> {
            if x > 0 {
                return Some(x);
            }
            return None;
        }

        fn main() -> Int {
            let a = find(5);
            let b = find(-1);
            print(a.unwrap());
            print(b.unwrap_or(0));
            return 0;
        }",
    );
    assert!(ok, "Option from function should work: {out}");
    assert!(out.contains("5"), "expected 5: {out}");
    assert!(out.contains("0"), "expected 0: {out}");
}

#[test]
fn result_return_from_function() {
    let (ok, out) = run_co(
        "fn divide(a: Int, b: Int) -> Result<Int, String> {
            if b == 0 {
                return Err(\"division by zero\");
            }
            return Ok(a / b);
        }

        fn main() -> Int {
            let a = divide(10, 2);
            let b = divide(10, 0);
            print(a.unwrap());
            print(b.unwrap_or(-1));
            return 0;
        }",
    );
    assert!(ok, "Result from function should work: {out}");
    assert!(out.contains("5"), "expected 5: {out}");
    assert!(out.contains("-1"), "expected -1: {out}");
}

// ---------- Type checker tests ----------

#[test]
fn typecheck_some_returns_option() {
    let (ok, err) = check_co(
        "fn main() -> Int {
            let x: Option<Int> = Some(42);
            return 0;
        }",
    );
    assert!(ok, "Some should type-check: {err}");
}

#[test]
fn typecheck_none_is_option() {
    let (ok, err) = check_co(
        "fn main() -> Int {
            let x: Option<Int> = None;
            return 0;
        }",
    );
    assert!(ok, "None should type-check: {err}");
}

#[test]
fn typecheck_ok_returns_result() {
    let (ok, err) = check_co(
        "fn main() -> Int {
            let x: Result<Int, String> = Ok(42);
            return 0;
        }",
    );
    assert!(ok, "Ok should type-check: {err}");
}

#[test]
fn typecheck_err_returns_result() {
    let (ok, err) = check_co(
        "fn main() -> Int {
            let x: Result<Int, String> = Err(\"bad\");
            return 0;
        }",
    );
    assert!(ok, "Err should type-check: {err}");
}
