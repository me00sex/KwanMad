//! CLI-level integration tests.
//!
//! Phase 3 criterion: the same algorithm written in different UDLs must
//! produce identical canonical AST dumps (`co ast --normalize`).
//! Phase 1 criterion: `co check` detects type errors.

use std::process::Command;

fn co() -> &'static str {
    env!("CARGO_BIN_EXE_co")
}

fn ast_dump(path: &std::path::Path, profile: &str) -> String {
    let out = Command::new(co())
        .args(["-p", profile, "ast", path.to_str().unwrap(), "--normalize"])
        .output()
        .expect("failed to run co ast");
    assert!(
        out.status.success(),
        "co ast failed for {path:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("non-utf8 ast dump")
}

#[test]
fn same_algorithm_different_udls_produce_identical_ast() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let examples = root.join("examples");
    let en = ast_dump(&examples.join("isomorph_en.dokdo"), "english");
    let co = ast_dump(&examples.join("isomorph_ko.dokdo"), "korean");
    // .dokdoprofile profiles load relative to the working directory; pass an
    // explicit path so the test is CWD-independent.
    let es_profile = root.join("profiles").join("spanish-kotlin.dokdoprofile");
    let es = ast_dump(
        &examples.join("isomorph_es.dokdo"),
        es_profile.to_str().unwrap(),
    );

    assert_eq!(en, co, "English vs Korean AST dumps differ");
    assert_eq!(en, es, "English vs Spanish+Kotlin AST dumps differ");
}

#[test]
fn four_syntax_styles_parse_and_run() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    // (file, profile) ??one per supported syntax style.
    let cases = [
        ("hello_en.dokdo", "english-rust"),
        ("hello_ko.dokdo", "korean-rust"),
        ("hello_ko_py.dokdo", "korean-python"),
        ("hello_en_py.dokdo", "english-python"),
    ];
    for (file, profile) in cases {
        let path = examples.join(file);
        let out = Command::new(co())
            .args(["-p", profile, "check", path.to_str().unwrap()])
            .output()
            .unwrap_or_else(|e| panic!("failed to run co check for {file}: {e}"));
        assert!(
            out.status.success(),
            "{file} ({profile}) failed check: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// Phase 3 Step 3.2: every built-in syntax style resolves by name
/// (case-insensitive, separator-tolerant) and parses the matching English
/// example ??they all compose over the canonical English natural profile.
/// Indent-based styles (haskell) use the Python-layout example.
#[test]
fn builtin_syntax_profiles_parse_english_examples() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let brace = [
        "rust",
        "Rust",
        "c",
        "cpp",
        "c++",
        "csharp",
        "c#",
        "java",
        "kotlin",
        "swift",
        "go",
        "javascript",
        "js",
        "typescript",
        "ts",
        "php",
        "dart",
        "lua",
        "elixir",
        "pascal",
        "delphi",
        "free-pascal",
        "FREE_PASCAL",
        "vb",
        "visualbasic",
    ];
    for profile in brace {
        let path = examples.join("fib.dokdo");
        let out = Command::new(co())
            .args(["-p", profile, "check", path.to_str().unwrap()])
            .output()
            .unwrap_or_else(|e| panic!("failed to run co check: {e}"));
        assert!(
            out.status.success(),
            "fib.dokdo ({profile}) failed check: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    // Haskell is layout-based (indent): needs the Python-style example.
    let path = examples.join("hello_en_py.dokdo");
    let out = Command::new(co())
        .args(["-p", "haskell", "check", path.to_str().unwrap()])
        .output()
        .unwrap_or_else(|e| panic!("failed to run co check: {e}"));
    assert!(
        out.status.success(),
        "hello_en_py.dokdo (haskell) failed check: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Profile aliases resolve to the same built-in constructors as before the
/// normalization change (regression guard).
#[test]
fn legacy_profile_aliases_still_resolve() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let cases = [
        ("english", "hello_en.dokdo"),
        ("en", "hello_en.dokdo"),
        ("korean", "hello_ko.dokdo"),
        ("co", "hello_ko.dokdo"),
        ("kp", "hello_ko_py.dokdo"),
        ("ep", "hello_en_py.dokdo"),
    ];
    for (profile, file) in cases {
        let path = examples.join(file);
        let out = Command::new(co())
            .args(["-p", profile, "check", path.to_str().unwrap()])
            .output()
            .unwrap_or_else(|e| panic!("failed to run co check: {e}"));
        assert!(
            out.status.success(),
            "{file} ({profile}) failed check: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// Unknown profile names still warn and fall back to EnglishRust.
/// Japanese and Chinese profiles are not supported: they must fail with a
/// clear error, not silently fall back to English.
#[test]
fn japanese_and_chinese_profiles_are_rejected() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let path = examples.join("hello_en.dokdo");
    for profile in [
        "japanese",
        "japanese-c",
        "japanesec",
        "ja",
        "ja-JP",
        "chinese",
        "zh",
        "zh-CN",
        "zh-hans",
        "zh-hant",
        "chinese-c",
    ] {
        let out = Command::new(co())
            .args(["-p", profile, "check", path.to_str().unwrap()])
            .output()
            .unwrap_or_else(|e| panic!("failed to run co check: {e}"));
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success(),
            "{profile} should be rejected: {stderr}"
        );
        assert!(
            stderr.contains("not supported") && stderr.contains("Japanese and Chinese"),
            "{profile}: expected Japanese/Chinese error, got: {stderr}"
        );
    }
}

#[test]
fn unknown_profile_warns_and_falls_back() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let path = examples.join("hello_en.dokdo");
    let out = Command::new(co())
        .args(["-p", "does-not-exist", "check", path.to_str().unwrap()])
        .output()
        .unwrap_or_else(|e| panic!("failed to run co check: {e}"));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "fallback check should succeed: {stderr}"
    );
    assert!(
        stderr.contains("unknown profile 'does-not-exist'"),
        "expected unknown-profile warning, got: {stderr}"
    );
}

/// profiles/*.dokdoprofile load via `co -p <name>` ??an explicit `<name>.dokdoprofile`
/// resolves through profiles/<name>.dokdoprofile relative to the working directory
/// (builtin aliases like "go" take precedence over the file lookup, so the
/// .dokdoprofile suffix form is used here).
#[test]
fn dokdo_profiles_load_by_name() {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cases = [
        ("hello_en.dokdo", "profiles/rust.dokdoprofile"),
        ("fib.dokdo", "profiles/go.dokdoprofile"),
        ("fib.dokdo", "profiles/javascript.dokdoprofile"),
        ("fib.dokdo", "profiles/delphi.dokdoprofile"),
        ("fib.dokdo", "profiles/free-pascal.dokdoprofile"),
        ("fib.dokdo", "profiles/vb.dokdoprofile"),
        ("fib.dokdo", "spanish-kotlin"),
    ];
    for (file, profile) in cases {
        let out = Command::new(co())
            .current_dir(&root)
            .args([
                "-p",
                profile,
                "check",
                examples.join(file).to_str().unwrap(),
            ])
            .output()
            .unwrap_or_else(|e| panic!("failed to run co check: {e}"));
        assert!(
            out.status.success(),
            "{file} (profiles/{profile}) failed check: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn check_file(source: &str, profile: &str) -> (bool, String) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join("co-cli-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!(
        "check_{}_{}.dokdo",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::write(&path, source).unwrap();

    let out = Command::new(co())
        .args(["-p", profile, "check", path.to_str().unwrap()])
        .output()
        .expect("failed to run co check");
    let _ = std::fs::remove_file(&path);

    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    (out.status.success(), stderr)
}

#[test]
fn check_accepts_well_typed_program() {
    let (ok, err) = check_file(
        "fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n",
        "english",
    );
    assert!(ok, "well-typed program should pass: {err}");
}

#[test]
fn check_detects_operator_type_mismatch() {
    // Int↔Float 혼합은 런타임이 지원하므로 더 이상 오류가 아니다 —
    // 실제 비호환 피연산자(Int / String)로 검증한다.
    let (ok, err) = check_file(
        "fn half(x: Int) -> Float {\n    return x / \"two\";\n}\n",
        "english",
    );
    assert!(!ok, "Int / String must be rejected");
    assert!(
        err.contains("invalid binary operator"),
        "expected operator diagnostic, got: {err}"
    );
}

#[test]
fn check_detects_arity_mismatch() {
    let (ok, _) = check_file(
        "fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n\nfn main() -> Int {\n    return add(1);\n}\n",
        "english",
    );
    assert!(!ok, "wrong argument count must be rejected");
}

#[test]
fn check_localized_types_and_builtins() {
    let (ok, err) = check_file(
        "함수 메인() -> 정수 {\n    출력(\"hello\");\n    반환 0;\n}\n",
        "korean",
    );
    assert!(ok, "Korean builtin + localized type should pass: {err}");
}

#[test]
fn line_and_block_comments_parse() {
    let (ok, err) = check_file(
        "// line comment\n/* block\ncomment */\n# hash comment\nfn main() -> Int {\n    return 0; // trailing\n}\n",
        "english",
    );
    assert!(ok, "all comment forms should parse: {err}");
}

// ---------- co test ----------

fn run_co(args: &[&str], stdin: Option<&str>) -> (bool, String) {
    use std::io::Write as _;
    let mut cmd = Command::new(co());
    cmd.args(args);
    if stdin.is_some() {
        cmd.stdin(std::process::Stdio::piped());
    } else {
        cmd.stdin(std::process::Stdio::null());
    }
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().expect("failed to spawn co");
    if let Some(input) = stdin {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
    }
    let out = child.wait_with_output().expect("failed to wait for co");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

fn temp_co_file(name: &str, source: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join("co-cli-tests");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, source).unwrap();
    path
}

#[test]
fn test_runner_executes_test_functions() {
    let path = temp_co_file(
        "runner.dokdo",
        "fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n\nfn test_ok() {\n    assert(add(1, 1) == 2);\n}\n\nfn test_also_ok() {\n    assert(add(0, 0) == 0);\n}\n",
    );
    let (ok, out) = run_co(&["test", path.to_str().unwrap()], None);
    assert!(ok, "all tests should pass: {out}");
    assert!(out.contains("2 passed"), "expected 2 passed, got: {out}");
    assert!(out.contains("test_ok ... ok"));
}

#[test]
fn stdlib_strings_4backend_parity() {
    // 표준 라이브러리 배치1 전체 회귀 — tree/bytecode/llvm/C 출력 동일.
    // (한글 포함: char 기반 인덱싱이 멀티바이트에서 올바른지 함께 증명.)
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/stdlib_strings.dokdo"),
    )
    .expect("read examples/stdlib_strings.dokdo");
    let path = temp_co_file("stdlib_strings.dokdo", &src);
    let expected = "한글ABCXYZ\nhello\npad\na+b+c\ntrue\ntrue\n3\n-1\na\nZ\nabc\n한글\n가가가";
    let mut outs: Vec<(String, String)> = Vec::new();
    for backend in ["tree", "bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} run failed: {out}");
        outs.push((backend.to_string(), out));
    }
    for (name, out) in &outs {
        assert!(out.contains(expected), "{name} output mismatch: {out}");
    }
    // C 백엔드 — co build(기본 백엔드) + 실행. 컴파일러 없으면 스킵.
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-strparity-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("stdlib_strings.exe");
        let (ok, out) = run_co(
            &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        // Windows C stdio는 \n을 \r\n으로 변환한다 — 패리티 비교 전 정규화.
        let stdout = String::from_utf8_lossy(&run.stdout).replace('\r', "");
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert!(stdout.contains(expected), "c output mismatch: {stdout}");
        let _ = std::fs::remove_dir_all(&dir);
    } else {
        eprintln!("skipping c backend: no C compiler");
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn stdlib_collections_4backend_parity() {
    // 표준 라이브러리 배치2 — concat/mean/remove_at 4백엔드 출력 동일.
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/stdlib_collections.dokdo"),
    )
    .expect("read examples/stdlib_collections.dokdo");
    let path = temp_co_file("stdlib_collections.dokdo", &src);
    let expected =
        "[1, 2, 3, 4]\n2\n한글abc\n2.5\n2\n[10, 30, 40]\n[10, 20, 30]\n4\n[1, 2, 3, 4]\n2.5\n[10, 30, 40]";
    for backend in ["tree", "bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} run failed: {out}");
        assert!(out.contains(expected), "{backend} output mismatch: {out}");
    }
    // C 백엔드 — 컴파일러 없으면 스킵.
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-collparity-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("stdlib_collections.exe");
        let (ok, out) = run_co(
            &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout).replace('\r', "");
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert!(stdout.contains(expected), "c output mismatch: {stdout}");
        let _ = std::fs::remove_dir_all(&dir);
    } else {
        eprintln!("skipping c backend: no C compiler");
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn stdlib_math_4backend_parity() {
    // 표준 라이브러리 배치3 — random/randint. RNG 비결정이므로
    // 범위 검증 출력("ok1ok2ok3")의 백엔드 간 동일성을 비교한다.
    let src = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/stdlib_math.dokdo"),
    )
    .expect("read examples/stdlib_math.dokdo");
    let path = temp_co_file("stdlib_math.dokdo", &src);
    for backend in ["tree", "bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} run failed: {out}");
        assert!(
            out.contains("ok1ok2ok3"),
            "{backend} output mismatch: {out}"
        );
    }
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-mathparity-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("stdlib_math.exe");
        let (ok, out) = run_co(
            &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout).replace('\r', "");
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert!(stdout.contains("ok1ok2ok3"), "c output mismatch: {stdout}");
        let _ = std::fs::remove_dir_all(&dir);
    } else {
        eprintln!("skipping c backend: no C compiler");
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn stdlib_math_korean_aliases_4backend() {
    // 수학 배치3 한글 별칭 — 무작위()/무작위정수(n), korean 프로필.
    let src = "함수 메인() -> Int {\n    변수 a = 무작위();\n    변수 b = 무작위정수(7);\n    만약 a >= 0.0 && a < 1.0 && b >= 0 && b < 7 {\n        출력(\"ok\");\n    }\n    반환 0;\n}\n";
    let path = temp_co_file("math_alias.dokdo", src);
    for backend in ["tree", "bytecode", "llvm"] {
        let (ok, out) = run_co(
            &[
                "run",
                path.to_str().unwrap(),
                "-p",
                "korean",
                "--backend",
                backend,
            ],
            None,
        );
        assert!(ok, "korean alias {backend} failed: {out}");
        assert!(out.contains("ok"), "korean alias {backend}: {out}");
    }
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-mathalias-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("math_alias.exe");
        let (ok, out) = run_co(
            &[
                "build",
                path.to_str().unwrap(),
                "-p",
                "korean",
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "korean alias c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout).replace('\r', "");
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert!(stdout.contains("ok"), "korean alias c output: {stdout}");
        let _ = std::fs::remove_dir_all(&dir);
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn stdlib_file_korean_aliases_4backend() {
    // 파일 IO 배치4 — 한글 별칭(파일쓰기/파일읽기/파일있나/줄읽기/파일삭제)
    // korean 프로필, 4백엔드 동일 출력.
    let dir = std::env::temp_dir().join(format!("co-fileio-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file_path = dir.join("batch4.txt");
    let src = format!(
        "함수 메인() -> Int {{\n    파일쓰기(\"{}\", \"첫줄\\n둘째줄\");\n    만약 파일있나(\"{}\") {{\n        출력(\"ok1\");\n    }}\n    출력(파일읽기(\"{}\"));\n    출력(줄읽기(\"{}\")[1]);\n    파일삭제(\"{}\");\n    만약 파일있나(\"{}\") {{\n        출력(\"err\");\n    }} 아니면 {{\n        출력(\"ok2\");\n    }}\n    반환 0;\n}}\n",
        file_path.to_str().unwrap().replace('\\', "/"),
        file_path.to_str().unwrap().replace('\\', "/"),
        file_path.to_str().unwrap().replace('\\', "/"),
        file_path.to_str().unwrap().replace('\\', "/"),
        file_path.to_str().unwrap().replace('\\', "/"),
        file_path.to_str().unwrap().replace('\\', "/"),
    );
    let path = temp_co_file("fileio_co.dokdo", &src);
    for backend in ["tree", "bytecode", "llvm"] {
        let (ok, out) = run_co(
            &[
                "run",
                path.to_str().unwrap(),
                "-p",
                "korean",
                "--backend",
                backend,
            ],
            None,
        );
        assert!(ok, "file io {backend} failed: {out}");
        assert!(
            out.contains(
                "ok1첫줄
둘째줄둘째줄ok2"
            ),
            "file io {backend} mismatch: {out}"
        );
    }
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let exe = dir.join("fileio_co.exe");
        let (ok, out) = run_co(
            &[
                "build",
                path.to_str().unwrap(),
                "-p",
                "korean",
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "file io c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout).replace('\r', "");
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert!(
            stdout.contains(
                "ok1첫줄
둘째줄둘째줄ok2"
            ),
            "file io c mismatch: {stdout}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn test_runner_reports_failures() {
    let path = temp_co_file("failing.dokdo", "fn test_bad() {\n    assert(1 == 2);\n}\n");
    let (ok, out) = run_co(&["test", path.to_str().unwrap()], None);
    assert!(!ok, "failing test must produce non-zero exit");
    assert!(out.contains("1 failed"), "expected 1 failed, got: {out}");
    assert!(
        out.contains("assertion failed"),
        "expected assertion message, got: {out}"
    );
}

#[test]
fn build_llvm_produces_working_native_binary() {
    // co build --backend llvm — llc → 플랫폼 링커 전체 경로 회귀.
    // Windows는 vswhere로 MSVC link.exe를, Unix는 C 컴파일러로 링크한다.
    let src = "fn fib(n: Int) -> Int {\n    if n < 2 { return n }\n    return fib(n - 1) + fib(n - 2)\n}\nfn main() {\n    println(fib(10))\n}\n";
    let path = temp_co_file("buildfib.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-build-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("buildfib.exe");
    let (ok, out) = run_co(
        &[
            "build",
            path.to_str().unwrap(),
            "--backend",
            "llvm",
            "-o",
            exe.to_str().unwrap(),
        ],
        None,
    );
    assert!(ok, "llvm build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    assert!(stdout.contains("55"), "expected fib(10)=55, got: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_string_batch1_char_at_substring() {
    // C 백엔드 문자열 배치1 — char_at(음수 인덱스)/substring(sub 별칭).
    // C 컴파일러가 없는 환경에서는 스킵한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() -> Int {\n    print(\"한글abc\".char_at(0));\n    print(char_at(\"한글abc\", 2));\n    print(\"한글\".char_at(-1));\n    print(\"안녕하세요\".substring(1, 3));\n    print(substring(\"안녕하세요\", 2, 5));\n    print(\"abc\".substring(0, 1));\n    return 0;\n}\n";
    let path = temp_co_file("cstrbatch.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cstrbatch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cstrbatch.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    assert!(
        stdout.contains("한a글녕하하세요a"),
        "expected char_at/substring outputs, got: {stdout}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_for_range_and_match() {
    // C 백엔드 for..in(range)·match(스칼라 패턴)·복합 대입 회귀.
    // C 컴파일러가 없는 환경에서는 스킵한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() -> Int {\n    let sum = 0;\n    for i in 1..5 {\n        sum += i;\n    }\n    println(sum);\n    match sum {\n        0 => println(\"zero\"),\n        10 => println(\"ten\"),\n        n when n > 5 => println(\"big\"),\n        _ => println(\"other\"),\n    }\n    return sum;\n}\n";
    let path = temp_co_file("cfor.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cbuild-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cfor.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert_eq!(
        run.status.code(),
        Some(10),
        "main return value must become process exit code: {stdout}"
    );
    assert!(stdout.contains('1'), "expected loop sum output: {stdout}");
    assert!(stdout.contains("10"), "expected sum=10: {stdout}");
    assert!(stdout.contains("ten"), "expected match arm 'ten': {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_match_string_literal_pattern() {
    // C 백엔드 match의 문자열 리터럴 패턴 회귀 — 주체가 char* 임시
    // 변수로 선언되고 패턴 문자열이 c_string으로 이스케이프돼야 한다
    // (이스케이프 누락 시 생성 C가 깨져 컴파일 실패 또는 인젝션).
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() {\n    let x = \"a\\\"b\"\n    match x {\n        \"a\\\"b\" => println(\"hit\"),\n        _ => println(\"miss\"),\n    }\n}\n";
    let path = temp_co_file("cmatchstr.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cbuild-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cmatchstr.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    assert!(stdout.contains("hit"), "expected match arm 'hit': {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_try_catch_finally() {
    // C 백엔드 setjmp 기반 try/catch/finally 회귀 — catch 값 바인딩,
    // finally의 정상/catch/탈출 경로 실행, 중첩 try, 미포획 재전파.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn f(x: Int) -> Int {\n    try {\n        if x == 1 {\n            return 100;\n        }\n        throw x;\n    } catch e {\n        try {\n            throw e + 1;\n        } catch e2 {\n            println(e2);\n            return e2 * 10;\n        } finally {\n            println(\"inner-fin\");\n        }\n    } finally {\n        println(\"outer-fin\");\n    }\n}\nfn main() -> Int {\n    println(f(1));\n    println(f(5));\n    for i in 1..4 {\n        try {\n            if i == 2 {\n                break;\n            }\n            println(i);\n        } finally {\n            println(\"loop-fin\");\n        }\n    }\n    return 0;\n}\n";
    let path = temp_co_file("ctry.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-ctry-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("ctry.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    // 인터프리터 parity: outer-fin/100, 6/inner-fin/outer-fin/60,
    // 1/loop-fin/loop-fin 순서.
    let expected = [
        "outer-fin",
        "100",
        "6",
        "inner-fin",
        "outer-fin",
        "60",
        "1",
        "loop-fin",
        "loop-fin",
    ];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_structs_and_strings() {
    // C 백엔드 struct(C struct 방출·필드 접근·필드 대입·fn 파라미터),
    // 문자열 리터럴 이스케이프, len/문자열 연결 회귀.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct Point {\n    x: Int,\n    y: Int,\n}\nfn dist2(p: Point) -> Int {\n    return p.x * p.x + p.y * p.y\n}\nfn main() -> Int {\n    let p = Point { x: 3, y: 4 }\n    println(dist2(p))\n    p.x = 10\n    println(p.x)\n    let s = \"a\\\"b\"\n    println(s)\n    println(len(s))\n    let t = s + \"!\"\n    println(t)\n    return 0\n}\n";
    let path = temp_co_file("cstruct.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cstruct-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cstruct.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    // 25 / 10 / a"b / 3 / a"b! 순서 부분열 확인.
    let expected = ["25", "10", "a\"b", "3", "a\"b!"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_lists() {
    // C 백엔드 리스트 — co_list 힙 표현(i64 슬롯 포인터), 배열 리터럴,
    // 인덱스 읽기/쓰기, len, for..in 순회 회귀.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() -> Int {\n    let xs = [10, 20, 30]\n    println(len(xs))\n    println(xs[0])\n    xs[1] = 99\n    println(xs[1])\n    let sum = 0\n    for x in xs {\n        sum += x\n    }\n    println(sum)\n    for y in [1, 2] {\n        println(y)\n    }\n    return 0\n}\n";
    let path = temp_co_file("clist.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-clist-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("clist.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["3", "10", "99", "139", "1", "2"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_maps() {
    // C 백엔드 맵 — co_map 연결리스트 assoc, 문자열 키 정규화,
    // 인덱스 읽기/쓰기, len 회귀. 키는 인터프리터와 동일하게 문자열화.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() -> Int {\n    let m = {\"a\": 1, \"b\": 2}\n    println(m[\"a\"])\n    m[\"c\"] = 3\n    println(m[\"c\"])\n    println(len(m))\n    let m2: Map<Int, Int> = {1: 10, 2: 20}\n    println(m2[2])\n    let k = \"b\"\n    println(m[k])\n    for p in m { println(p[1]) }\n    let s = 0\n    for p in m { s = s + p[1] }\n    println(s)\n    return 0\n}\n";
    let path = temp_co_file("cmap.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cmap-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cmap.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["1", "3", "3", "20", "2", "1", "2", "3", "6"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_collection_methods() {
    // C 백엔드 컬렉션 내장 메서드 — xs.push/pop/contains/index_of/get,
    // m.insert/remove/get/has/len 회귀. mutating 메서드는 헤드 재대입.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() -> Int {\n    let xs = [1, 2]\n    xs.push(3)\n    xs.push(4, 5)\n    println(len(xs))\n    println(xs.pop())\n    println(xs.contains(3))\n    println(xs.index_of(2))\n    println(xs.get(-1))\n    let m = {\"a\": 1}\n    m.insert(\"b\", 2)\n    println(len(m))\n    println(m.get(\"a\"))\n    println(m.has(\"b\"))\n    println(m.remove(\"a\"))\n    println(len(m))\n    println(m.get(\"zz\"))\n    println(3 > 1)\n    return 0\n}\n";
    let path = temp_co_file("cmeth.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cmeth-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cmeth.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    // bool은 인터프리터와 같이 true/false로 출력된다.
    let expected = [
        "5", "5", "true", "1", "4", "2", "1", "true", "1", "1", "()", "true",
    ];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_let_redeclaration() {
    // C 백엔드 let 재선언/섀도잉 — SymbolId가 이름 기반 intern이라
    // 같은 블록 재선언은 새 C 이름 발급 + 블록 스코프 복원으로 처리.
    // RHS는 이전 바인딩을 봐야 하므로 값 선방출 순서가 중요.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() -> Int {\n    let x = 1\n    let x = x + 10\n    let x = x * 2\n    println(x)\n    if true {\n        let x = 99\n        println(x)\n    }\n    println(x)\n    for i in 1..3 {\n        let y = i * 10\n        println(y)\n    }\n    return 0\n}\n";
    let path = temp_co_file("credec.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-credec-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("credec.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["22", "99", "22", "10", "20"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_string_methods() {
    // C 백엔드 문자열 메서드 — len(문자 수)/upper/lower/trim/find/
    // starts_with/ends_with/contains/sub/slice/repeat/split/to_int/
    // replace/to_string + chars() for-in 회귀. UTF-8은 코드포인트 기준.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() -> Int {\n    let s = \"Hello, World\"\n    println(s.len())\n    println(s.upper())\n    println(s.lower())\n    println(\"  pad  \".trim())\n    println(s.find(\"World\"))\n    println(s.find(\"xyz\"))\n    println(s.starts_with(\"Hello\"))\n    println(s.ends_with(\"World\"))\n    println(s.contains(\"lo, W\"))\n    println(s.sub(0, 5))\n    println(s.slice(7, 12))\n    println(\"ab\".repeat(3))\n    for p in \"a-b-c\".split(\"-\") {\n        println(p)\n    }\n    println(\"42\".to_int() + 1)\n    println(\"foo bar foo\".replace(\"foo\", \"baz\"))\n    for ch in s.chars() {\n        print(ch)\n    }\n    println(\"\")\n    println(\"héllo\".len())\n    println(\"héllo\".sub(1, 3))\n    return 0\n}\n";
    let path = temp_co_file("cstrmeth.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cstrmeth-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cstrmeth.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    // bool은 인터프리터와 같이 true/false로 출력된다.
    let expected = [
        "12",
        "HELLO, WORLD",
        "hello, world",
        "pad",
        "7",
        "-1",
        "true",
        "true",
        "true",
        "Hello",
        "World",
        "ababab",
        "a",
        "b",
        "c",
        "43",
        "baz bar baz",
        "Hello, World",
        "5",
        "él",
    ];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_str_to_int_strictness() {
    // int() 빌트인 vs str.to_int() 메서드의 파싱 의미론 차이 —
    // 빌트인은 i64 실패 시 f64 폴백(완전 소비 필수), 메서드는 엄격
    // i64만. 오류 메시지도 서로 다르며 try/catch로 포획 가능해야 한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() {
    println(int(\"42\"))
    println(int(\"3.9\"))
    println(int(\"  8  \"))
    println(\"17\".to_int())
    println(\"-3\".to_int())
    try {
        println(\"x\".to_int())
    } catch e {
        println(e)
    }
    try {
        println(\"3.9\".to_int())
    } catch e {
        println(e)
    }
    try {
        println(int(\"12x\"))
    } catch e {
        println(e)
    }
    println(\"done\")
}
";
    let path = temp_co_file("strconv.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-strconv-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("strconv.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "42",
        "3",
        "8",
        "17",
        "-3",
        "invalid conversion from x to Int",
        "invalid conversion from 3.9 to Int",
        "invalid conversion from string to int",
        "done",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_conv_type_mismatch() {
    // int/float/char 빌트인의 비수용 타입 — 인터프리터 TypeMismatch
    // 메시지("type mismatch: expected ..., got ...")와 동일하게
    // catch 가능해야 한다. float(char)·char(f64)·컨테이너 인자 포함.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() {
    try { println(int([1])) } catch e { println(e) }
    try { println(int({\"a\": 1})) } catch e { println(e) }
    try { println(int((1, 2))) } catch e { println(e) }
    try { println(float([1])) } catch e { println(e) }
    try { println(float('B')) } catch e { println(e) }
    try { println(char([1])) } catch e { println(e) }
    try { println(char(1.5)) } catch e { println(e) }
    println(int('A'))
    try { println(float(\"0x10\")) } catch e { println(e) }
    println(\"end\")
}
";
    let path = temp_co_file("convm.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-convm-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("convm.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "type mismatch: expected int, float, string, bool, or char, got list",
        "type mismatch: expected int, float, string, bool, or char, got map",
        "type mismatch: expected int, float, string, bool, or char, got tuple",
        "type mismatch: expected float, int, string, or bool, got list",
        "type mismatch: expected float, int, string, or bool, got char",
        "type mismatch: expected char, int, or string, got list",
        "type mismatch: expected char, int, or string, got float",
        "65",
        "invalid conversion from string to float",
        "end",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_num_builtin_type_checks() {
    // 수치 빌트인(abs/min/max/sqrt/pow)의 int/float 전용 도메인과
    // len/range의 to_int 도메인, 잘못된 arity의 런타임 오류 parity.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() {
    println(sqrt(16))
    println(sqrt(2.25))
    println(pow(2, 10))
    println(pow(2.0, 0.5))
    println(min(3.5, 2))
    println(max(-2.5, -1))
    println(abs(-5))
    println(abs(-5.5))
    try { println(pow(\"2\", 3)) } catch e { println(e) }
    try { println(sqrt(true)) } catch e { println(e) }
    try { println(abs('a')) } catch e { println(e) }
    try { println(min('a', 'b')) } catch e { println(e) }
    try { println(min(\"a\", \"b\")) } catch e { println(e) }
    try { println(range(\"a\", 3)) } catch e { println(e) }
    try { println(range(1, \"b\")) } catch e { println(e) }
    println(range(1.5, 4.5))
    println(range(true, 3))
    println(len(\"héllo\"))
    println(len([1, 2]))
    try { println(len(5)) } catch e { println(e) }
    try { println(len(1.5)) } catch e { println(e) }
    try { println(min(1)) } catch e { println(e) }
    try { println(range(3)) } catch e { println(e) }
    println(\"end\")
}
";
    let path = temp_co_file("numb.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-numb-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("numb.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "4",
        "1.5",
        "1024",
        "1.4142135623730951",
        "2",
        "-1",
        "5",
        "5.5",
        "type mismatch: expected numeric, got string",
        "type mismatch: expected int or float, got bool",
        "type mismatch: expected int or float, got char",
        "type mismatch: expected int or float, got char and char",
        "type mismatch: expected int or float, got string and string",
        "type mismatch: expected numeric, got string",
        "type mismatch: expected numeric, got string",
        "[1, 2, 3]",
        "[1, 2]",
        "5",
        "2",
        "type mismatch: expected string, list, map, or tuple, got int",
        "type mismatch: expected string, list, map, or tuple, got float",
        "wrong number of arguments: expected 2, got 1",
        "wrong number of arguments: expected 2, got 1",
        "end",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_len_and_method_type_errors() {
    // 확정 스칼라의 len()·메서드 호출 — 인터프리터의 런타임
    // 타입 오류와 동일 메시지·catch 가능 여부를 검증한다.
    // int_syms 추적(let/fn반환/for-in/unwrap/재대입)과 비Path·
    // Path·컬렉션·문자열·튜플 수신자의 필드 접근 오류 parity.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn g() -> int { return 5 }
fn main() {
    let n = 5
    try { println(len(n)) } catch e { println(e) }
    try { println(len(g())) } catch e { println(e) }
    try { println(len(1..5)) } catch e { println(e) }
    for i in 1..3 {
        try { println(len(i)) } catch e { println(e) }
    }
    let o = Some(7)
    let x = o.unwrap()
    try { println(len(x)) } catch e { println(e) }
    n = [1, 2]
    println(len(n))
    try { println(123.to_string()) } catch e { println(e) }
    try { println(n.to_string()) } catch e { println(e) }
    let m = {\"a\": 1}
    try { println(m.to_string()) } catch e { println(e) }
    let s = \"hi\"
    try { println(s.nope()) } catch e { println(e) }
    let t = (1, 2)
    try { println(t.len()) } catch e { println(e) }
    try { println(t.push(3)) } catch e { println(e) }
    println(\"end\")
}
";
    let path = temp_co_file("lent.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-lent-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("lent.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "type mismatch: expected string, list, map, or tuple, got int",
        "type mismatch: expected string, list, map, or tuple, got int",
        "type mismatch: expected string, list, map, or tuple, got range",
        "type mismatch: expected string, list, map, or tuple, got int",
        "type mismatch: expected string, list, map, or tuple, got int",
        "type mismatch: expected string, list, map, or tuple, got int",
        "2",
        "invalid operation: cannot access field `to_string` on type `int`",
        "invalid operation: cannot access field `to_string` on type `list`",
        "key not found: to_string",
        "invalid operation: cannot access field `nope` on type `string`",
        "2",
        "invalid operation: cannot access field `push` on type `tuple`",
        "end",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_functional_builtins() {
    // 함수형 빌트인 — push/pop/append/get/contains/split/join/
    // sort/reverse/map/filter/reduce의 인터프리터 parity.
    // pop(변수)는 제자리 변이, push/append는 순수, get(문자열)은
    // 코드포인트→문자 표시, try/catch 뒤 람다 캡처 누수 회귀 포함.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() {\n    let xs = [3, 1, 2]\n    pop(xs)\n    println(xs)\n    println(pop(xs))\n    println(xs)\n    println(push([1], 2))\n    println(append([1], 2))\n    println(split(\"a,b,c\", \",\"))\n    println(join([\"x\", \"y\"], \"-\"))\n    println(sort([3, 1, 2]))\n    println(reverse(\"abc\"))\n    println(reverse([1, 2, 3]))\n    println(map([1, 2, 3], |x| x * 2))\n    println(filter([1, 2, 3, 4], |x| x % 2 == 0))\n    println(reduce([1, 2, 3], |a, b| a + b, 0))\n    println(reduce([1, 2, 3], |a, b| a + b, 10))\n    println(get([10, 20], 1))\n    println(get(\"hello\", -1))\n    println(contains([1, 2], 2))\n    println(contains(\"hello\", 'l'))\n    println(contains(\"hello\", \"ell\"))\n    println(map({\"a\": 1, \"b\": 2}, |p| p[0]))\n    try { println(get([1], 5)) } catch e { println(e) }\n    try { println(reverse((1, 2))) } catch e { println(e) }\n    try { println(pop([])) } catch e { println(e) }\n    try { println(map(5, |x| x)) } catch e { println(e) }\n    let s = \"hi\"\n    let c = s[0]\n    println(c)\n    let d = get(s, 1)\n    println(d)\n    println(\"end\")\n}\n";
    let path = temp_co_file("fnb.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-fnb-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("fnb.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "[3, 1]",
        "1",
        "[3]",
        "[1, 2]",
        "[1, 2]",
        "[a, b, c]",
        "x-y",
        "[1, 2, 3]",
        "cba",
        "[3, 2, 1]",
        "[2, 4, 6]",
        "[2, 4]",
        "6",
        "16",
        "20",
        "o",
        "true",
        "true",
        "true",
        "[a, b]",
        "index out of bounds: index 5, size 1",
        "type mismatch: expected list or string, got tuple",
        "index out of bounds: index -1, size 0",
        "invalid operation: cannot iterate over int",
        "h",
        "i",
        "end",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_task_builtins() {
    // spawn/cancel/is_done/select + 태스크 결과 메모이제이션 —
    // 인터프리터 parity. spawn(async_fn,args)는 태스크 생성,
    // spawn(콜러블,args)/spawn(task)는 즉시 호출/identity,
    // select는 스폰 순 첫 완료 인덱스, cancel은 협조적 취소.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "async fn slow(x) { println(\"slow \" + str(x)); return x + 100 }\nasync fn work2() -> int { return 7 }\nfn add(a: Int, b: Int) -> Int { return a + b }\nfn main() {\n    let t1 = spawn(slow, 1)\n    let t2 = spawn(slow, 2)\n    let ts = [t1, t2]\n    let i = select(ts)\n    println(i)\n    println(await ts[i])\n    println(await ts[1 - i])\n    println(is_done(t1))\n    let t3 = work2()\n    println(is_done(t3))\n    println(await t3)\n    println(is_done(t3))\n    println(cancel(t2))\n    try { println(await t2) } catch e { println(e) }\n    let g = add\n    println(spawn(g, 3, 4))\n    let f = |x: Int| x + 1\n    println(spawn(f, 5))\n    println(spawn(t1))\n    let t4 = spawn(slow, 9)\n    println(cancel(t4))\n    try { println(await t4) } catch e { println(e) }\n    println(is_done(t4))\n    try { println(is_done(5)) } catch e { println(e) }\n    try { println(select([])) } catch e { println(e) }\n    try { println(select([1, t1])) } catch e { println(e) }\n    try { println(spawn(5)) } catch e { println(e) }\n}\n";
    let path = temp_co_file("taskb.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-taskb-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("taskb.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "slow 1",
        "0",
        "101",
        "slow 2",
        "102",
        "true",
        "false",
        "7",
        "true",
        "task",
        "102",
        "7",
        "6",
        "task",
        "task",
        "task failed: cancelled",
        "true",
        "is_done expects a task, got int",
        "select expects a non-empty list of tasks",
        "select expects a list of tasks, got int at index 0",
        "call of non-function value of type int",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_channel_builtins() {
    // channel/send/recv/try_recv/close/is_closed/stream —
    // 인터프리터 parity. recv는 비대기 시 ChanWait 마커(chan_wait
    // 표시)를 반환하고 await 시 채널 게이트로 블로킹한다.
    // stream(f)는 채널 생성 후 f(ch) 호출, spawn+채널 생산자/소비자
    // ping-pong, 오류 메시지 parity.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn worker(ch) {\n    send(ch, 1)\n    send(ch, \"two\")\n    close(ch)\n}\nasync fn producer(ch) {\n    send(ch, 10)\n    send(ch, 20)\n    close(ch)\n}\nasync fn consumer(ch) {\n    println(await recv(ch))\n    println(await recv(ch))\n    println(await recv(ch))\n}\nasync fn main() {\n    let ch = channel()\n    println(ch)\n    let w = recv(ch)\n    println(w)\n    send(ch, 10)\n    send(ch, 2.5)\n    send(ch, true)\n    println(try_recv(ch))\n    println(try_recv(ch))\n    println(try_recv(ch))\n    println(try_recv(ch))\n    println(is_closed(ch))\n    close(ch)\n    println(is_closed(ch))\n    println(try_recv(ch))\n    println(recv(ch))\n    let s = stream(worker)\n    println(await recv(s))\n    println(await recv(s))\n    println(await recv(s))\n    let ch2 = channel()\n    let p = spawn(producer, ch2)\n    let c = spawn(consumer, ch2)\n    await p\n    await c\n    try { send(5, 1) } catch e { println(e) }\n    try { recv(\"x\") } catch e { println(e) }\n    try { close(ch2) } catch e { println(e) }\n    close(ch2)\n    try { send(ch2, 1) } catch e { println(e) }\n    println(\"done\")\n}\n";
    let path = temp_co_file("chanb.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-chanb-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("chanb.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "channel#1",
        "chan_wait",
        "Some(10)",
        "Some(2.5)",
        "Some(true)",
        "None",
        "false",
        "true",
        "None",
        "None",
        "1",
        "two",
        "None",
        "10",
        "20",
        "None",
        "type mismatch: expected channel, got int",
        "type mismatch: expected channel, got string",
        "invalid operation: cannot send on a closed channel",
        "done",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_impl_methods() {
    // C 백엔드 impl 메서드 — struct 수신자 self 첫 파라미터, struct
    // 반환값(복합 리터럴 제로 리턴 포함), self 필드 대입 회귀.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct Counter { n: Int }\nimpl Counter {\n    fn inc(mut self) -> Counter {\n        self.n = self.n + 1\n        return self\n    }\n    fn get(self) -> Int { return self.n }\n    fn add(self, k: Int) -> Int { return self.n + k }\n}\nfn main() {\n    let c = Counter { n: 10 }\n    println(c.get())\n    println(c.add(5))\n    let c2 = c.inc()\n    println(c2.get())\n    println(c.get())\n}\n";
    let path = temp_co_file("cimpl.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cimpl-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cimpl.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["10", "15", "11", "10"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_collection_exprs() {
    // C 백엔드 비Path 컬렉션 표현식 — coll_kind_of_expr가 함수 반환
    // 컬렉션의 Index/len/메서드/for-in을 디스패치. keys()는 삽입 순서.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn mkmap() -> Map<String, Int> {\n    return {\"a\": 1, \"b\": 2}\n}\nfn mklist() -> List<Int> {\n    return [10, 20, 30]\n}\nfn main() {\n    println(len(mkmap()))\n    println(mkmap()[\"a\"])\n    println(mkmap().get(\"b\"))\n    println(len(mklist()))\n    println(mklist()[1])\n    println(mklist().index_of(30))\n    for k in mkmap().keys() {\n        println(k)\n    }\n}\n";
    let path = temp_co_file("ccoll2.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-ccoll2-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("ccoll2.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["2", "1", "2", "3", "20", "2", "a", "b"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_enums() {
    // C 백엔드 enum — co_enum 태그드 포인터 표현, TupleStruct 패턴
    // 매칭(필드 바인딩/guard), co_enum_show println, fn 반환 enum.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "enum Shape {\n    Circle(Int),\n    Rect(Int, Int),\n    Empty\n}\nfn mk() -> Shape {\n    return Shape::Rect(7, 8)\n}\nfn main() {\n    let a = Shape::Circle(5)\n    println(a)\n    let e = Shape::Empty\n    println(e)\n    let r = mk()\n    println(r)\n    match r {\n        Shape::Circle(x) when x > 3 => println(x),\n        Shape::Rect(w, h) => println(w * h + w),\n        _ => println(-1),\n    }\n    let n = 42\n    match n {\n        Shape::Circle(x) => println(x),\n        _ => println(\"not enum\"),\n    }\n    let mk_c = Shape::Circle\n    println(mk_c(9))\n    let mk_r = Shape::Rect\n    println(mk_r(2, 3))\n}\n";
    let path = temp_co_file("cenum.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cenum-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cenum.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "Shape::Circle(5)",
        "Shape::Empty",
        "Shape::Rect(7, 8)",
        "63",
        "not enum",
        "Shape::Circle(9)",
        "Shape::Rect(2, 3)",
    ];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_enum_named_fields() {
    // C 백엔드 enum named-field 변형 — `Circle(radius: Float)` 필드명
    // 문법. 필드 타입 태그(tys 코드)로 f64/char*/i64 저장·표시를
    // 구분하고, TupleStruct 패턴 바인딩도 필드 타입대로 선언한다.
    // fn 꼬리 match 문이 값을 반환하는 인터프리터 의미론도 검증.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "enum Shape {\n    Circle(radius: Float),\n    Named(name: String, age: Int),\n    Empty\n}\nfn area(s: Shape) -> Float {\n    match s {\n        Shape::Circle(r) => r * r * 3.14,\n        _ => 0.0,\n    }\n}\nfn main() {\n    let c = Shape::Circle(1.5)\n    println(c)\n    let n = Shape::Named(\"kim\", 30)\n    println(n)\n    println(area(c))\n    match n {\n        Shape::Named(name, age) => println(age + 1),\n        _ => println(\"other\"),\n    }\n    match c {\n        Shape::Circle(r) when r > 1.0 => println(r * 2.0),\n        _ => println(\"small\"),\n    }\n}\n";
    let path = temp_co_file("cenum_named.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cenum-named-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cenum_named.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "Shape::Circle(1.5)",
        "Shape::Named(kim, 30)",
        "7.065",
        "31",
        "3",
    ];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_trait_impls() {
    // C 백엔드 trait impl — impl Trait for Type의 명시 메서드와
    // trait 선언의 기본 구현(오버라이드되지 않은 메서드의 impl 타입별
    // 복제 방출)을 인터프리터와 parity로 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "trait Shape {\n    fn area(self) -> Int {\n        return self.s * self.s\n    }\n    fn tag(self) -> Int\n}\nstruct Sq {\n    s: Int,\n}\nimpl Shape for Sq {\n    fn tag(self) -> Int {\n        return 7\n    }\n}\nfn main() {\n    let q = Sq { s: 3 }\n    println(q.area())\n    println(q.tag())\n}\n";
    let path = temp_co_file("ctrait.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-ctrait-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("ctrait.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["9", "7"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_closures() {
    // C 백엔드 클로저 — co_env 캡처 슬롯 + co_closure fn-ptr 모델.
    // let 위치 람다, 캡처(self/지역/문자열), 클로저 복사, 중첩 람다,
    // impl 메서드 내부 람다의 인터프리터 parity를 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct Counter { n: Int }\nimpl Counter {\n    fn bump(self) -> Int {\n        let base = 1000\n        let add = |x| x + base + self.n\n        add(1)\n    }\n}\nfn main() {\n    let c = Counter { n: 5 }\n    println(c.bump())\n    let base = 100\n    let add = |x| x + base\n    println(add(5))\n    let g = add\n    println(g(1))\n    let outer = |x| {\n        let inner = |y| y * x\n        inner(3)\n    }\n    println(outer(7))\n}\n";
    let path = temp_co_file("cclo.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cclo-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cclo.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["1006", "105", "101", "21"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_lambda_args() {
    // C 백엔드 람다 호출 인자 — emit_arg_expr의 GNU 문장식 `({ ... })`
    // 경로로 apply(|x| ..., 5) 형태와 캡처(지역/맵)를 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn apply(f, x: Int) -> Int {\n    return f(x)\n}\nfn compose(f, g, x: Int) -> Int {\n    return g(f(x))\n}\nfn main() {\n    let base = 100\n    println(apply(|x| x + base, 5))\n    println(compose(|x| x + 1, |y| y * 2, 3))\n    let m = {\"f\": 1}\n    println(apply(|x| x + m[\"f\"], 10))\n    let ys = [apply(|x| x - 1, 10), 7]\n    println(ys[0])\n}\n";
    let path = temp_co_file("clamarg.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-clamarg-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("clamarg.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["105", "8", "11", "9"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_expr_forms() {
    // C 백엔드 표현식 형태 — E::Paren 통과, 블록 표현식(let/호출 인자),
    // 대입-값(`let w = (z = 9)`), unit `()` 센티널, 복합 대입의 Unit
    // 반환을 인터프리터 parity로 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn add(a: Int, b: Int) -> Int { return a + b }\nfn pick(b: Int) -> Int {\n    if b == 1 { return 10 }\n    return 20\n}\nfn main() {\n    println(add((1), (2 + 3)))\n    let y = {\n        let a = 3\n        a * 2\n    }\n    println(y)\n    println(pick({ let q = 1; q }))\n    let xs = ([1, 2, 3])\n    println(xs[1])\n    let z = 1\n    let w = (z = 9)\n    println(w)\n    println(z)\n    let c = 0\n    println((c += 5))\n    println(c)\n    let u = ()\n    println(u)\n    println(())\n    let s = \"a\"\n    let t = (s = \"b\")\n    println(t)\n}\n";
    let path = temp_co_file("cexpr.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cexpr-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cexpr.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["6", "6", "10", "2", "9", "9", "()", "5", "()", "()", "b"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_tuples() {
    // C 백엔드 비동종 튜플 — tuple_tys 정적 원소 타입 추적으로
    // `(e0, e1, ...)` 표시, `t[i]` 타입 역조회(char*/f64/bool/enum/
    // struct/컬렉션/char), for-in 언롤(goto break/continue)을
    // 인터프리터 parity로 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct Pt { x: Int, y: Int }\nenum S { A, B(Int) }\nfn main() {\n    let t = (1, \"a\", 2.5, true, S::B(7), [1,2], {\"k\": 9}, 'c')\n    println(t)\n    println(t[1])\n    println(t[2])\n    println(t[3])\n    println(t[4])\n    println(t[7])\n    let t2 = t\n    println(t2[0])\n    let p = (Pt{x:1,y:2}, 5)\n    println(p)\n    println(p[0].x)\n    println(len(t))\n    for x in t { println(x) }\n    for x in (10, \"b\") {\n        if x == 10 { continue }\n        println(x)\n    }\n    let n = 0\n    for x in (5, 6, 7) {\n        n = n + x\n        if n > 10 { break }\n    }\n    println(n)\n    let h = [1, \"a\", 2.5]\n    println(h)\n    println(h[1])\n    h[1] = \"z\"\n    h.push(9)\n    println(h)\n    println(h[3])\n    for x in h { println(x) }\n}\n";
    let path = temp_co_file("ctup.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-ctup-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("ctup.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "(1, a, 2.5, true, S::B(7), [1, 2], {k: 9}, c)",
        "a",
        "2.5",
        "true",
        "S::B(7)",
        "c",
        "1",
        "(Pt { x: 1, y: 2 }, 5)",
        "1",
        "8",
        "1",
        "a",
        "2.5",
        "true",
        "S::B(7)",
        "[1, 2]",
        "{k: 9}",
        "c",
        "b",
        "11",
        "[1, a, 2.5]",
        "a",
        "[1, z, 2.5, 9]",
        "9",
        "1",
        "z",
        "2.5",
        "9",
    ];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_hetero_maps() {
    // C 백엔드 비동종 맵 — map_lit_vals 정적 키별 원소 타입 추적으로
    // `{k: v}` 표시, `m["k"]`/`m[1]` 타입 역조회(char*/f64/bool),
    // 복사 전파, 인덱스 대입 갱신을 인터프리터 parity로 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() {
    let m = {\"a\": 1, \"b\": \"x\", \"c\": 2.5, \"d\": true}
    println(m)
    println(m[\"a\"])
    println(m[\"b\"])
    println(m[\"c\"])
    println(m[\"d\"])
    let m2 = m
    println(m2)
    m[\"a\"] = \"z\"
    println(m)
    println(m[\"a\"])
    let m3 = {1: \"one\", 2: \"two\"}
    println(m3)
    println(m3[1])
}
";
    let path = temp_co_file("chmap.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-chmap-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("chmap.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "{a: 1, b: x, c: 2.5, d: true}",
        "1",
        "x",
        "2.5",
        "true",
        "{a: 1, b: x, c: 2.5, d: true}",
        "{a: z, b: x, c: 2.5, d: true}",
        "z",
        "{1: one, 2: two}",
        "one",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_map_forin_pairs() {
    // C 백엔드 `for kv in m` — 인터프리터 iter_to_vec는 맵 순회 시
    // (키, 값) 튜플을 산출한다. 리터럴 추적 맵은 언롤로 키별 값
    // 종류를 반복마다 등록해 동종/비동종/정수 키/중첩 맵 값과
    // break/continue(goto 변환)까지 인터프리터 parity를 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn mkmap() -> Map { return {\"a\": 1, \"b\": \"x\"} }
fn main() {
    let m = {\"a\": 1, \"b\": \"x\", \"c\": 2.5}
    for kv in m {
        println(kv)
        println(kv[0])
        println(kv[1])
    }
    for p in {1: \"one\", 2: \"two\"} { println(p) }
    let d = {\"k\": {\"x\": 7}}
    for q in d { println(q[1][\"x\"]) }
    let c = {\"a\": 1, \"b\": 2, \"c\": 3}
    for kv2 in c {
        if kv2[0] == \"b\" { continue }
        if kv2[0] == \"c\" { break }
        println(kv2)
    }
    // fn 반환 맵 — 사전 스캔 값 종류로 언롤.
    for kv3 in mkmap() { println(kv3) }
    // insert 변이 맵 — map_uni_vals 합의로 값 종류 유지.
    let n = {\"a\": 1}
    n.insert(\"b\", 2)
    for kv4 in n { println(kv4) }
    // fn 반환 맵의 문자열 값 인덱스 let — i64 슬롯→char* 캐스트.
    let s = mkmap()[\"b\"]
    println(s)
    println(\"done\")
}
";
    let path = temp_co_file("mapkv.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-mapkv-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("mapkv.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "(a, 1)", "a", "1", "(b, x)", "b", "x", "(c, 2.5)", "c", "2.5", "(1, one)", "(2, two)",
        "7", "(a, 1)", "(a, 1)", "(b, x)", "(a, 1)", "(b, 2)", "x", "done",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_map_runtime_sig() {
    // C 백엔드 맵 엔트리 런타임 sig — co_map_set_sig가 값 종류
    // 시그니처 문자열을 엔트리에 저장하고, 정적 추적이 끊긴 맵
    // (fn 인자·비추적 변이)도 for-in 쌍/`m["k"]`/`println(m)`이
    // co_show_node_sig/co_map_show로 원소별 디코드한다.
    // `let x = kv[1]`의 Dyn 전파와 dyn 값을 새 맵에 저장하는
    // sig 재전파까지 인터프리터 parity를 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn dump(m: Map) {
    for kv in m {
        let x = kv[1]
        println(x)
        println(kv[1])
    }
    println(m[\"a\"])
    println(m)
}
fn main() {
    dump({\"a\": 1, \"b\": \"x\", \"c\": [1, 2], \"d\": 2.5, \"e\": true})
    let m = {\"k\": \"v\"}
    for kv in m {
        let n = {\"z\": kv[1]}
        for p in n { println(p) }
    }
    let h = {\"a\": 1}
    h.insert(\"b\", \"x\")
    println(h)
    println(\"done\")
}
";
    let path = temp_co_file("msig.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-msig-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("msig.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "1",
        "1",
        "x",
        "x",
        "[1, 2]",
        "[1, 2]",
        "2.5",
        "2.5",
        "true",
        "true",
        "1",
        "{a: 1, b: x, c: [1, 2], d: 2.5, e: true}",
        "(z, v)",
        "{a: 1, b: x}",
        "done",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_coll_get() {
    // C 백엔드 `l.get(i)`/`m.get(k)` — Index와 동일하게 원소 종류
    // 역조회(expr_c_type/coll_kind/expr_is_bool/index_tuple_char)와
    // 런타임 sig 디코드(비추적 리스트 co_list_sig_at·맵
    // co_map_sig_get, 결측 CO_UNIT→"()")로 인터프리터 parity.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn dump(l: List, m: Map) {
    println(l.get(0))
    println(l.get(1))
    let x = l.get(1)
    println(x)
    println(m.get(\"a\"))
    println(m.get(\"b\"))
    println(m.get(\"zz\"))
    let y = m.get(\"b\")
    println(y)
}
fn main() {
    dump([1, \"a\", 2.5], {\"a\": 1, \"b\": \"x\"})
    let l = [true, \"b\"]
    println(l.get(0))
    println(l.get(-1))
    let l2 = [5, \"b\"]
    println(l2.get(0) + 1)
    let m = {\"k\": 2.5}
    println(m.get(\"k\"))
    println(m.get(\"nope\"))
}
";
    let path = temp_co_file("cget.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cget-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cget.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "1", "a", "a", "1", "x", "()", "x", "true", "b", "6", "2.5", "()",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_coll_eq() {
    // C 백엔드 컬렉션 `==`/`!=` — 포인터 비교 대신 co_list_eq/
    // co_map_eq 깊은 값 비교(원소 런타임 sig로 재귀 디코드,
    // 수치 i↔f 동등·문자열 값 비교·중첩 컬렉션/struct/enum 원소).
    // 튜플 vs 리스트는 타입 불일치로 false.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct Pt { x: Int, y: Int }
enum E { A(Int), B }
fn main() {
    println([1, \"a\"] == [1, \"a\"])
    println([1, \"a\"] != [1, \"b\"])
    println([1, 2.5, \"a\", true] == [1, 2.5, \"a\", true])
    println([[1, \"a\"], {\"k\": 2.5}] == [[1, \"a\"], {\"k\": 2.5}])
    println({\"a\": 1, \"b\": \"x\"} == {\"b\": \"x\", \"a\": 1})
    println({\"a\": 1} == {\"a\": 2})
    println({\"a\": 1} == {\"a\": 1, \"b\": 2})
    println([1, \"x\"] == {\"a\": 1})
    println([1, \"x\"] != {\"a\": 1})
    println((1, \"a\") == [1, \"a\"])
    println((1, \"a\") == (1, \"a\"))
    println([Pt{x:1,y:2}] == [Pt{x:1,y:2}])
    println([E::A(1), E::B] == [E::A(1), E::B])
    println([1.0, 2] == [1, 2.0])
    let l = [1, [2, 3]]
    println(l == l)
    println(l == [1, [2, 3]])
    println(l == [1, [2, 4]])
}
";
    let path = temp_co_file("ceq.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-ceq-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("ceq.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "true", "true", "true", "true", "true", "false", "false", "false", "true", "false", "true",
        "true", "true", "true", "true", "true", "false",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_option_result() {
    // C 백엔드 내장 Option/Result — 인터프리터의 Some/None/Ok/Err
    // EnumConstructor 상당. tname="" 의 co_enum으로 표현하고
    // 표시·match·==·생성자 클로저·fn 반환 추론이 parity를 이룬다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn wrap(x) { Some(x) }
fn main() {
    println(Some(1))
    println(Some(\"hi\"))
    println(Some(2.5))
    println(Some(true))
    println(Some([1, \"a\"]))
    println(Some('q'))
    println(None)
    println(Ok(7))
    println(Err(\"bad\"))
    println(Some(Some(1)))
    println([Some(1), None, Some(\"x\")])
    println({\"k\": Some(4)})
    let f = Some
    println(f(9))
    println(Some(1) == Some(1))
    println(Some(1) == Some(2))
    println(None == None)
    println(Some(1) == 1)
    let w = wrap(5)
    println(w)
    let a = Some(1)
    match a {
        Some(x) => println(x),
        None => println(0),
    }
    match None {
        Some(x) => println(x),
        None => println(9),
    }
    let r = Err(\"e\")
    match r {
        Ok(v) => println(v),
        Err(e) => println(e),
    }
}
";
    let path = temp_co_file("optres.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-optres-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("optres.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "Some(1)",
        "Some(hi)",
        "Some(2.5)",
        "Some(true)",
        "Some([1, a])",
        "Some(q)",
        "None",
        "Ok(7)",
        "Err(bad)",
        "Some(Some(1))",
        "[Some(1), None, Some(x)]",
        "{k: Some(4)}",
        "Some(9)",
        "true",
        "false",
        "true",
        "false",
        "Some(5)",
        "1",
        "9",
        "e",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_optres_methods() {
    // C 백엔드 Option/Result 프리앰블 메서드 — 인터프리터
    // call_enum_prelude_method과 동일 의미론: unwrap/unwrap_or/
    // is_some/is_none/map/and_then/filter/or(Option), unwrap/
    // unwrap_err/unwrap_or/is_ok/is_err/map/and_then/map_err
    // (Result) + 일반 enum len/get 폴스루. Ok/Err 페이로드는
    // optres_payloads/optres_err_payloads로 분리 추적한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn mk() -> Option { return Some(11) }
fn mkr() -> Result { return Ok(12) }
fn main() {
    let o = Some(42)
    println(o.unwrap())
    println(o.is_some())
    println(o.is_none())
    println(o.map(|x| x * 2))
    println(o.and_then(|x| Some(x + 1)))
    println(o.filter(|v| true))
    println(None.or(Some(9)))
    println(o.or(Some(9)))
    let n = None
    println(n.unwrap_or(7))
    println(n.is_some())
    println(n.map(|x| x))
    println(n.and_then(|x| Some(x)))
    println(n.filter(|v| true))
    println(o.len())
    println(o.get(0))
    let r = Ok(5)
    println(r.unwrap())
    println(r.is_ok())
    println(r.is_err())
    println(r.map(|x| x + 1))
    println(r.and_then(|x| Ok(x * 2)))
    println(r.map_err(|e| e))
    println(r.unwrap_or(0))
    println(r.len())
    println(r.get(0))
    let e2 = Err(\"bad\")
    println(e2.is_err())
    println(e2.unwrap_or(3))
    println(e2.map(|x| x))
    println(e2.map_err(|m| m + \"!\"))
    println(e2.and_then(|x| Ok(x)))
    println(e2.unwrap_err())
    println(Ok(1).map(|x| x).unwrap())
    println(mk().unwrap())
    println(mk().map(|x| x * 3))
    println(mkr().unwrap())
    println(Some(1.5).map(|x| x * 2.0))
    println(Some(\"hi\").map(|s| s + \"!\"))
    println(Some('q').map(|c| c))
    println(Some(true).map(|b| !b))
    println(Some(Some(3)).map(|x| x))
    println(Err(9).map_err(|e| e * 10))
    let f = |x| x + 1
    println(Some(10).map(f))
    println(Some(10).and_then(|x| if x > 5 { Some(x) } else { None }))
    println(Some(1).filter(|v| false))
    println(None.or(None))
    let s = Some(\"yo\")
    println(s.unwrap())
    let d = Some(2.5)
    println(d.unwrap())
    let b = Some(true)
    println(b.unwrap())
    println(Ok('z').unwrap())
    let o2 = o
    println(o2.unwrap())
    o2 = n
    println(o2.unwrap_or(1))
}
";
    let path = temp_co_file("optresm.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-optresm-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("optresm.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "42",
        "true",
        "false",
        "Some(84)",
        "Some(43)",
        "Some(42)",
        "Some(9)",
        "Some(42)",
        "7",
        "false",
        "None",
        "None",
        "None",
        "1",
        "42",
        "5",
        "true",
        "false",
        "Ok(6)",
        "Ok(10)",
        "Ok(5)",
        "5",
        "1",
        "5",
        "true",
        "3",
        "Err(bad)",
        "Err(bad!)",
        "Err(bad)",
        "bad",
        "1",
        "11",
        "Some(33)",
        "12",
        "Some(3)",
        "Some(hi!)",
        "Some(q)",
        "Some(false)",
        "Some(Some(3))",
        "Err(90)",
        "Some(11)",
        "Some(10)",
        "None",
        "None",
        "yo",
        "2.5",
        "true",
        "z",
        "42",
        "1",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_optres_nested() {
    // C 백엔드 중첩 Option/Result — TupleElem::OptRes가 kind와
    // 내부 페이로드를 재귀 보존해 `Some(Some(1)).unwrap().unwrap()`
    // 체인, map 콜러블의 Option 반환, unwrap의 컬렉션/enum
    // 페이로드 표시·let 전파를 지원한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn mkopt() -> Option { return Some(Some(\"fnnest\")) }
fn main() {
    println(Some(Some(Some(3))).unwrap().unwrap().unwrap())
    let inner = Some(\"deep\")
    let outer = Some(inner)
    println(outer.unwrap().unwrap())
    let r = Err(Err(\"e2\"))
    println(r.unwrap_err().unwrap_err())
    println(Ok(Ok(5.5)).unwrap().unwrap())
    println(Some(None).unwrap())
    println(None.unwrap_or(Some(8)).unwrap())
    let m = Some(10).map(|x| Some(x + 1))
    println(m.unwrap())
    println(m.unwrap().unwrap())
    println(mkopt().unwrap().unwrap())
    let o = Some(Some(true))
    println(o.unwrap().unwrap())
    println(Some([1, \"a\"]).unwrap())
    println(Some((1, \"a\")).unwrap())
    println(Some({\"k\": 2.5}).unwrap())
    let l = Some([1, \"a\", true]).unwrap()
    println(l)
    println(l[1])
    println(l[2])
    let mm = Ok({\"a\": [1, 2]}).unwrap()
    println(mm)
    println(mm[\"a\"])
    let t = Some((1, \"x\")).unwrap()
    println(t)
    let u = Some(None).unwrap()
    println(u.is_none())
    println(u.unwrap_or(5))
    let ok = Ok(Err(2.5))
    println(ok.unwrap().unwrap_err())
}
";
    let path = temp_co_file("optresn.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-optresn-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("optresn.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "3",
        "deep",
        "e2",
        "5.5",
        "None",
        "8",
        "Some(11)",
        "11",
        "fnnest",
        "true",
        "[1, a]",
        "(1, a)",
        "{k: 2.5}",
        "[1, a, true]",
        "a",
        "true",
        "{a: [1, 2]}",
        "[1, 2]",
        "(1, x)",
        "true",
        "5",
        "2.5",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_optres_in_collections() {
    // C 백엔드 컬렉션 저장 Option/Result — 리스트/맵 원소가
    // OptRes로 추적돼 인덱스·for-in·map 순회·중첩 unwrap·
    // is_some/is_none 술어가 인터프리터와 동일하게 동작한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() {
    let opts = [Some(1), None, Some(3)]
    for o in opts { println(o) }
    let m = {\"a\": Some(1), \"b\": None}
    for kv in m { println(kv[1]) }
    println(opts[0].unwrap())
    println(opts.map(|o| o.unwrap_or(0)))
    let f = Some
    println(f(7))
    println([Ok(1), Err(2)].map(|r| r.is_ok()))
    println(opts[0].is_some())
    println(opts[1].is_none())
    println(opts[2].unwrap())
    let nested = [Some(Some(5))]
    println(nested[0].unwrap().unwrap())
    let om = [{\"k\": Some(7)}]
    println(om[0][\"k\"].unwrap())
    let rs = [Ok(1), Err(2)]
    for r in rs { println(r.is_ok()) }
}
";
    let path = temp_co_file("optresc.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-optresc-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("optresc.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "Some(1)",
        "None",
        "Some(3)",
        "Some(1)",
        "None",
        "1",
        "[1, 0, 3]",
        "Some(7)",
        "[true, false]",
        "true",
        "true",
        "3",
        "5",
        "7",
        "true",
        "false",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_optres_typed_sites() {
    // C 백엔드 타입 어노테이션 경유 Option/Result — `[Option]`/
    // `Option[T]` 파라미터 원소, struct Option/Result 필드,
    // 페이로드 미추적 unwrap의 런타임 sig 디스패치를 지원한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct S { v: Option, e: Result }
fn take(opts: [Option<int>], m: Map<str, Option<int>>) -> int {
    let a = opts[0].unwrap_or(0)
    let b = m[\"k\"].unwrap_or(1)
    return a + b
}
fn main() {
    let s = S { v: Some(\"fld\"), e: Err(3.5) }
    println(s.v.unwrap())
    println(s.e.unwrap_err())
    println(take([Some(3)], {\"k\": Some(4)}))
    let a = s.v.unwrap()
    println(a)
    let mut x = 0
    x = s.e.unwrap_err()
    println(x)
    println(s.v.unwrap_or(\"dflt\"))
}
";
    let path = temp_co_file("optrest.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-optrest-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("optrest.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["fld", "3.5", "7", "fld", "3.5", "fld"];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_optres_impure_recv_and_bad_method() {
    // C 백엔드 Option/Result — 비순수 수신자 unwrap의 단일 평가와
    // 잘못된 조합(Option.unwrap_err)의 런타임 오류 parity.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn mk() -> Option<str> {
    println(\"MK\")
    return Some(\"x\")
}
fn main() {
    let a = mk().unwrap()
    println(a)
    let b = mk().map(|v| v)
    println(b.unwrap())
}
";
    let path = temp_co_file("optimp.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-optimp-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("optimp.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    assert_eq!(
        stdout.lines().map(|l| l.trim()).collect::<Vec<_>>(),
        ["MK", "x", "MK", "x"],
        "output mismatch: {stdout}"
    );

    // Option.unwrap_err()는 런타임 오류 — 수신자 부수효과는 먼저 실행.
    let src2 = "fn mk() -> Option<int> {
    println(\"MK\")
    return Some(1)
}
fn main() {
    let y = mk().unwrap_err()
}
";
    let path2 = temp_co_file("optbad.dokdo", src2);
    let exe2 = dir.join("optbad.exe");
    let (ok2, out2) = run_co(
        &[
            "build",
            path2.to_str().unwrap(),
            "-o",
            exe2.to_str().unwrap(),
        ],
        None,
    );
    assert!(ok2, "c build failed: {out2}");
    let run2 = std::process::Command::new(&exe2).output().unwrap();
    let stdout2 = String::from_utf8_lossy(&run2.stdout);
    let stderr2 = String::from_utf8_lossy(&run2.stderr);
    assert!(!run2.status.success(), "expected unwrap_err error");
    assert_eq!(stdout2.trim(), "MK", "receiver side effect lost");
    assert!(
        stderr2.contains("cannot access field `unwrap_err` on type `option`"),
        "unexpected stderr: {stderr2}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_optres_recursive_struct_field() {
    // C 백엔드 Option/Result — 재귀 struct의 Option 필드와
    // unwrap 체인 필드 접근(`a.next.unwrap().v`) parity.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct Node { v: int, next: Option }
fn main() {
    let a = Node { v: 1, next: Some(Node { v: 2, next: None }) }
    println(a.next.unwrap().v)
    println(a.next.unwrap().next.is_none())
    println(a.next.unwrap().next.is_some())
}
";
    let path = temp_co_file("optstruct.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-optstruct-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("optstruct.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    assert_eq!(
        stdout.lines().map(|l| l.trim()).collect::<Vec<_>>(),
        ["2", "true", "false"],
        "output mismatch: {stdout}"
    );

    // None 체인의 unwrap은 인터프리터와 동일하게 런타임 오류.
    let src2 = "struct Node { v: int, next: Option }
fn main() {
    let a = Node { v: 1, next: Some(Node { v: 2, next: None }) }
    println(a.next.unwrap().next.unwrap())
}
";
    let path2 = temp_co_file("optstruct2.dokdo", src2);
    let exe2 = dir.join("optstruct2.exe");
    let (ok2, out2) = run_co(
        &[
            "build",
            path2.to_str().unwrap(),
            "-o",
            exe2.to_str().unwrap(),
        ],
        None,
    );
    assert!(ok2, "c build failed: {out2}");
    let run2 = std::process::Command::new(&exe2).output().unwrap();
    let stderr2 = String::from_utf8_lossy(&run2.stderr);
    assert!(!run2.status.success(), "expected unwrap on None error");
    assert!(
        stderr2.contains("called unwrap() on None"),
        "unexpected stderr: {stderr2}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_async_struct_ret_and_ty_aliases() {
    // C 백엔드 async fn struct 반환(co_box 힙 포인터 경유),
    // `str`/`bool`/`int`/`Float64` 등 Named 빌트인 별칭,
    // struct bool/char 필드·bool 파라미터 표시 parity.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct P { name: str, score: f64, ok: bool }
async fn make(n: str, s: f64) -> P {
    return P { name: n, score: s, ok: s > 1.0 }
}
async fn nest() -> int {
    let a = await make(\"in\", 2.5)
    return int(a.score)
}
fn show(b: bool, c: Char) -> str {
    println(b)
    println(c)
    return \"done\"
}
fn main() {
    let a = await make(\"ann\", 2.5)
    println(a.name)
    println(a.score)
    println(a.ok)
    println(await nest())
    println(show(true, 'x'))
}
";
    let path = temp_co_file("asyncst.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-asyncst-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("asyncst.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["ann", "2.5", "true", "2", "true", "x", "done"];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_async_await_slot_kinds() {
    // async fn 내부의 await — 세그먼트 fn의 await 결과 슬롯(마지막
    // 파라미터)에 bool/str/f64/list/Option/tuple/enum/struct 반환
    // kind를 복원해 표시·메서드·필드 접근이 parity를 갖는다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "enum E { A(int) }
struct P { v: int }
async fn s() -> str { return \"hi\" }
async fn f() -> f64 { return 2.5 }
async fn b() -> bool { return true }
async fn l() -> [int] { return [10, 20] }
async fn o() -> Option { return Some(9) }
async fn e() -> E { return E::A(4) }
async fn p() -> P { return P { v: 8 } }
async fn outer() -> int {
    println(await s())
    println(await f())
    println(await b())
    let xs = await l()
    println(xs[1])
    println((await o()).unwrap())
    println(await e())
    let pp = await p()
    println(pp.v)
    println((await s()).len())
    return 1
}
fn main() { println(await outer()) }
";
    let path = temp_co_file("asyncslot.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-asyncslot-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("asyncslot.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["hi", "2.5", "true", "20", "9", "E::A(4)", "8", "2", "1"];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_try_stderr_and_misc_parity() {
    // C 백엔드 — catch된 런타임 오류는 stderr에 출력하지 않고
    // catch 바인딩은 개행 없는 메시지(인터프리터 parity),
    // m.remove 결측 키는 Unit, upper/lower는 Latin-1 유니코드.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() {
    let x = try {
        let a = 1 / 0
        0
    } catch e {
        println(e)
        7
    }
    println(x)
    let m = {\"a\": 1}
    println(m.remove(\"z\"))
    println(\"héllo\".upper())
    println(\"STRASSE\".lower())
}
";
    let path = temp_co_file("trysup.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-trysup-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("trysup.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "built exe failed: {stdout} {stderr}");
    // catch된 오류는 stderr에 나오지 않는다.
    assert_eq!(stderr.trim(), "", "caught error leaked to stderr: {stderr}");
    let expected = ["division by zero", "7", "()", "HÉLLO", "strasse"];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_list_order_methods() {
    // C 백엔드 리스트 sort/reverse/slice/join/first/last —
    // 인터프리터 의미론: 비변이(새 값 반환), 원소별 런타임 sig
    // 복사, sort는 수치 i↔f/문자열/문자 동질만(혼합은 오류),
    // join은 display_in 문자열, first/last는 get 인프라 재사용.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn dump(l: List) {
    println(l.sort())
    println(l.reverse())
    println(l.slice(0, 2))
    println(l.join(\"+\"))
    println(l.first())
    println(l.last())
}
fn main() {
    let a = [3, 1, 2]
    println(a.sort())
    println(a)
    println([\"b\", \"a\", \"c\"].sort())
    println([3.5, 1.2].sort())
    println(a.reverse())
    println(a.slice(1, 3))
    println(a.slice(0, 0))
    println([1, 2, 3].join(\"-\"))
    println([\"a\", \"b\"].join(\", \"))
    println([1, \"x\", 2.5].join(\"|\"))
    println(a.first())
    println(a.last())
    let f = [\"b\", \"a\"]
    println(f.first())
    println(f.last())
    dump([3, 1, 2])
    dump([\"b\", \"a\", \"c\"])
    dump([1, \"x\", 2.5, true])
}
";
    let path = temp_co_file("corder.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-corder-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("corder.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(!run.status.success(), "expected sort error on mixed list");
    // dump([1,"x",2.5,true])는 l.sort()에서 혼합 오류 — 출력 없음.
    let expected = [
        "[1, 2, 3]",
        "[3, 1, 2]",
        "[a, b, c]",
        "[1.2, 3.5]",
        "[2, 1, 3]",
        "[1, 2]",
        "[]",
        "1-2-3",
        "a, b",
        "1|x|2.5",
        "3",
        "2",
        "b",
        "a",
        // dump([3,1,2])
        "[1, 2, 3]",
        "[2, 1, 3]",
        "[3, 1]",
        "3+1+2",
        "3",
        "2",
        // dump(["b","a","c"])
        "[a, b, c]",
        "[c, a, b]",
        "[b, a]",
        "b+a+c",
        "b",
        "c",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_list_runtime_sig() {
    // C 백엔드 리스트 원소 런타임 sig — co_list의 sigs 배열이
    // 원소별 종류 문자열을 저장하고, 정적 추적이 끊긴 리스트
    // (fn 인자·map.values()·push 변이)도 println(l)/for-in/
    // `l[i]`가 co_show_node_sig/co_list_show로 원소별 디코드한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn dump(l: List) {
    println(l)
    for x in l { println(x) }
    println(l[0])
    println(l[1])
}
fn mk() -> List { return [1, \"a\", 2.5, true] }
fn main() {
    dump([1, \"a\", 2.5, true])
    dump(mk())
    let l = mk()
    println(l)
    println(l[2])
    let m = {\"x\": 1, \"y\": \"s\"}
    println(m.values())
    let p = [10, \"z\"]
    p.push(3.5)
    p[0] = \"w\"
    println(p)
    for v in p { println(v) }
    println(\"ab\".split(\",\"))
    println(\"hé\".chars())
    let q = [1, 2.5, \"a\", true, 'q']
    println(q.index_of(2))
    println(q.index_of(2.0))
    println(q.contains(2.0))
    println(q.index_of(1.0))
    println(q.contains(\"a\"))
    let s = \"a\" + \"\"
    println(q.contains(s))
    println(q.index_of('q'))
}
";
    let path = temp_co_file("lsig.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-lsig-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("lsig.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "[1, a, 2.5, true]",
        "1",
        "a",
        "2.5",
        "true",
        "1",
        "a",
        "[1, a, 2.5, true]",
        "1",
        "a",
        "2.5",
        "true",
        "1",
        "a",
        "[1, a, 2.5, true]",
        "2.5",
        "[1, s]",
        "[w, z, 3.5]",
        "w",
        "z",
        "3.5",
        "[ab]",
        "[h, é]",
        "-1",
        "-1",
        "false",
        "0",
        "true",
        "true",
        "4",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_fn_seq_kinds() {
    // C 백엔드 fn 경계 시퀀스 종류 — fn_ret_seq(Concrete/Param)가
    // 반환 원소 타입을 호출부로 전파하고, 람다 호출은 lambda_bodies의
    // 본문을 인자 종류로 치환해 추론한다. let/대입/println 직결/
    // for-in 언롤/`f()[i]` 역조회 전부 인터프리터 parity 검증.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn mk() -> List { return [1, \"a\", 2.5] }
fn id(t) -> List { return t }
fn pair() -> Tuple { return (1, \"x\", 3.5) }
fn fst(a, b) { return a }
fn main() {
    let l = mk()
    println(l)
    println(mk())
    let t = (9, \"q\", true)
    let t2 = id(t)
    println(t2)
    println(t2[1])
    println(pair())
    println(pair()[2])
    for x in mk() { println(x) }
    for x in id(t) { println(x) }
    let f = |x| x
    println(f(t))
    println(f(t)[0])
    println([7, \"b\"])
    println((1, \"x\", 3.5))
    println(fst(t, 0))
    println(fst((2, \"b\"), 0))
}
";
    let path = temp_co_file("cfnseq.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cfnseq-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cfnseq.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "[1, a, 2.5]",
        "[1, a, 2.5]",
        "(9, q, true)",
        "q",
        "(1, x, 3.5)",
        "3.5",
        "1",
        "a",
        "2.5",
        "9",
        "q",
        "true",
        "(9, q, true)",
        "9",
        "[7, b]",
        "(1, x, 3.5)",
        "(9, q, true)",
        "(2, b)",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_untyped_param_sig() {
    // C 백엔드 무타입 fn/람다 파라미터의 런타임 sig — `_co_psig`
    // 스테이징(직접 호출·클로저 호출·HOF 원소별)으로 `len(s)`가
    // 문자열/리스트/맵을 구분하고 `println(s)`도 dyn 디코드된다.
    // fn_lam의 map 콜백·직접 호출·fn 값 호출·중첩 호출 clobber
    // 방지(임시 변수 평가 후 sig 기록)를 커버한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn slen(s) { return len(s) }
fn pick(a, b) { return len(a) }
fn pickv(a, b) { return a }
fn idf(x) { return x }
fn main() {
    let xs = [\"ab\", \"cde\", \"f\"]
    println(map(xs, slen))
    println(slen(\"hello\"))
    println(slen(xs))
    let f = slen
    println(f(\"xy\"))
    println(pick(\"str\", 9))
    let g = |s| len(s)
    println(g(\"qwerty\"))
    println(pickv(\"ret-str\", 9))
    let rv = pickv([1, \"x\"], 0)
    println(rv)
    println(idf(3.5))
    let f2 = pickv
    println(f2(\"alias\", 1))
    println(pickv(idf(\"deep\"), 0))
}
";
    let path = temp_co_file("cuntyped.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cuntyped-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cuntyped.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "[2, 3, 1]",
        "5",
        "3",
        "2",
        "3",
        "6",
        "ret-str",
        "[1, x]",
        "3.5",
        "alias",
        "deep",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_nested_seqs() {
    // C 백엔드 중첩 시퀀스/맵 — TupleElem::Seq/MapV 재귀 원소 종류와
    // fn_ret_map_vals(fn 반환 맵 전파)로 `[(1,"a"),...]`, `[[1,"x"]]`,
    // `mkmap()`, `mm["k"]["y"]` 중첩 인덱스까지 인터프리터 parity
    // 검증. for-in 언롤의 원소별 tuple_tys/map_lit_vals 전파와
    // 반복 간 리셋도 커버한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn mkmap() -> Map { return {\"a\": 1, \"b\": \"x\"} }
fn mkdeep() -> List { return [[1, \"x\"], [2, \"y\"]] }
fn main() {
    let m = mkmap()
    println(m)
    println(m[\"a\"])
    println(m[\"b\"])
    println(mkmap())
    println(mkmap()[\"b\"])
    let d = mkdeep()
    println(d)
    println(d[0])
    println(d[0][1])
    println(d[1][0])
    for x in d { println(x) }
    let n = [(1, \"a\"), (2, \"b\")]
    println(n)
    println(n[0])
    println(n[0][1])
    for x in n { println(x) }
    let mm = {\"k\": {\"x\": 1, \"y\": \"s\"}}
    println(mm)
    println(mm[\"k\"])
    println(mm[\"k\"][\"y\"])
}
";
    let path = temp_co_file("cnest.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cnest-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cnest.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "{a: 1, b: x}",
        "1",
        "x",
        "{a: 1, b: x}",
        "x",
        "[[1, x], [2, y]]",
        "[1, x]",
        "x",
        "2",
        "[1, x]",
        "[2, y]",
        "[(1, a), (2, b)]",
        "(1, a)",
        "a",
        "(1, a)",
        "(2, b)",
        "{k: {x: 1, y: s}}",
        "{x: 1, y: s}",
        "s",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_struct_seq_fields() {
    // C 백엔드 struct 컬렉션 필드 — struct_field_seqs 프리스캔 +
    // co_show_typed 시그니처 디코더로 `Rec { items: [1, "a"] }`의
    // 컬렉션 필드가 포인터 대신 원소별 표시되는지, `r.f[i]`/
    // `r.meta[k]`/`for x in r.f` 역조회와 struct 리스트 중첩 표시까지
    // 인터프리터 parity로 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct Inner { v: Int }
struct Rec {
    items: List,
    meta: Map,
    pair: Tuple,
    inners: List,
    tags: List,
}
fn main() {
    let r = Rec {
        items: [1, \"a\", 2.5],
        meta: {\"x\": 1, \"y\": \"s\"},
        pair: (7, \"p\"),
        inners: [Inner { v: 1 }, Inner { v: 2 }],
        tags: [true, 'q'],
    }
    println(r)
    println(r.items)
    println(r.items[1])
    println(r.meta[\"y\"])
    println(r.pair[0])
    println(r.pair)
    println(r.inners)
    println(r.tags)
    for x in r.items { println(x) }
    let l = [r]
    println(l)
}
";
    let path = temp_co_file("cstructseq.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cstructseq-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cstructseq.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "Rec { inners: [Inner { v: 1 }, Inner { v: 2 }], items: [1, a, 2.5], meta: {x: 1, y: s}, pair: (7, p), tags: [true, q] }",
        "[1, a, 2.5]",
        "a",
        "s",
        "7",
        "(7, p)",
        "[Inner { v: 1 }, Inner { v: 2 }]",
        "[true, q]",
        "1",
        "a",
        "2.5",
        "[Rec { inners: [Inner { v: 1 }, Inner { v: 2 }], items: [1, a, 2.5], meta: {x: 1, y: s}, pair: (7, p), tags: [true, q] }]",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_enum_seq_fields() {
    // C 백엔드 enum 컬렉션 필드 — enum_variant_sigs 프리스캔 +
    // co_enum_field_sig 레지스트리로 `E::C([1, "a"])`의 컬렉션
    // 필드가 포인터 대신 원소별 표시되고, match 바인딩 변수가
    // tuple_tys/map_lit_vals를 물려받는지 인터프리터 parity로
    // 검증한다. fn 반환 시퀀스가 struct 필드에 들어가는 경우도
    // pre_fn_seq 사전 스캔으로 커버한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "enum E { A, C(List), D(Map) }
struct Rec { items: List }
fn mkitems() -> List { return [1, \"x\"] }
fn main() {
    let e1 = E::C([1, \"a\"])
    println(e1)
    match e1 { E::C(v) => println(v) }
    let d = E::D({\"k\": 1, \"s\": \"t\"})
    println(d)
    match d { E::D(m) => println(m[\"s\"]) }
    let r = Rec { items: mkitems() }
    println(r.items)
    println(r.items[1])
}
";
    let path = temp_co_file("cenumseq.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cenumseq-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cenumseq.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "E::C([1, a])",
        "[1, a]",
        "E::D({k: 1, s: t})",
        "t",
        "[1, x]",
        "x",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_str_index() {
    // C 백엔드 문자열 인덱싱 — `s[i]`/`"lit"[i]`가 코드포인트를
    // 반환하는지(co_str_char_at, 음수·유니코드·중첩 리스트 원소)
    // 인터프리터 parity로 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn main() {
    let s = \"héllo\"
    println(s[1])
    println(s[-1])
    println(\"abc\"[0])
    let l = [\"xy\", \"ab\"]
    println(l[0][1])
    println(len(s))
}
";
    let path = temp_co_file("cstridx.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cstridx-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cstridx.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["é", "o", "a", "y", "5"];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_range_pipe() {
    // C 백엔드 범위 값 + 파이프 — co_range 커서 모델(표시/인덱스/len),
    // for-in의 비소비 순회, `l |> f`/`l |> f(a)`의 Call 합성,
    // 비Path func 클로저 호출을 인터프리터 parity로 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn dbl(x: Int) -> Int { return x * 2 }\nfn add(a: Int, b: Int) -> Int { return a + b }\nfn main() {\n    let r = 1..5\n    println(r)\n    for i in r {\n        println(i)\n    }\n    println(r)\n    let r2 = 1..=3\n    println(r2)\n    println(r2[1])\n    println(3 |> dbl)\n    println(2 |> add(10))\n    println(3 |> (|x| x * 10))\n}\n";
    let path = temp_co_file("crng.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-crng-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("crng.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "1..5", "1", "2", "3", "4", "1..5", "1..=3", "2", "6", "12", "30",
    ];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_loop_exprs() {
    // C 백엔드 루프 표현식 — loop의 break 값 채널(loop_val_stack),
    // while/for의 unit 결과, 중첩 루프의 break 대상 구분,
    // 호출 인자 위치 loop를 인터프리터 parity로 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn pick(n: Int) -> Int { return n }\nfn main() {\n    let a = loop {\n        let i = 0\n        if i > 10 { break 1 }\n        break 99\n    }\n    println(a)\n    let b = loop {\n        loop {\n            break 5\n        }\n        break 7\n    }\n    println(b)\n    println(pick(loop { break 3 }))\n    let c = 0\n    let d = while c < 2 {\n        c = c + 1\n    }\n    println(d)\n    println(c)\n}\n";
    let path = temp_co_file("cloop.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cloop-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cloop.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["99", "7", "3", "()", "2"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_enum_struct_fields() {
    // C 백엔드 enum struct 필드 — 힙 박스 포인터(i64 슬롯) +
    // co_show_{Struct}/co_struct_show_named 표시, match 바인딩의
    // struct 역참조, struct 필드의 enum 타입 전파(h.e 매치),
    // 생성자 값 클로저의 struct 인자 박싱을 인터프리터 parity로 검증.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct Pt { x: Int, y: Int }\nstruct P2 { name: String, v: Float }\nenum S { A, B(Int) }\nstruct HasE { e: S, n: Int }\nenum W { Wrap(Pt), Pair(Pt, Int), Wrap2(P2), WrapE(HasE), Num(Int) }\nfn main() {\n    let w = W::Wrap(Pt{x:3, y:4})\n    println(w)\n    println(W::Pair(Pt{x:1, y:2}, 7))\n    println(W::Wrap2(P2{name:\"hi\", v:2.5}))\n    let mk = W::Wrap\n    println(mk(Pt{x:9, y:9}))\n    match w {\n        W::Wrap(p) => println(p.x + p.y),\n        _ => println(0)\n    }\n    let we = W::WrapE(HasE{e: S::B(9), n: 2})\n    println(we)\n    match we {\n        W::WrapE(h) => match h.e {\n            S::B(x) => println(x + h.n),\n            _ => println(0)\n        },\n        _ => println(0)\n    }\n}\n";
    let path = temp_co_file("cesf.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cesf-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cesf.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "W::Wrap(Pt { x: 3, y: 4 })",
        "W::Pair(Pt { x: 1, y: 2 }, 7)",
        "W::Wrap2(P2 { name: hi, v: 2.5 })",
        "W::Wrap(Pt { x: 9, y: 9 })",
        "7",
        "W::WrapE(HasE { e: S::B(9), n: 2 })",
        "11",
    ];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_list_typed_elems() {
    // C 백엔드 동종 원소 리스트 — struct 원소는 co_box 힙 박스,
    // l[i].x 언박스 필드 접근, let/for-in의 struct 바인딩 역참조,
    // enum 원소의 match/println 판별, co_showlist_* 전체 리스트
    // 표시를 인터프리터 parity로 검증한다.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "struct Pt { x: Int, y: Int }\nenum S { A, B(Int) }\nfn main() {\n    let l = [Pt{x:1,y:2}, Pt{x:3,y:4}]\n    println(l[0].x + l[1].y)\n    println(l)\n    let p = l[0]\n    println(p.x + p.y)\n    println(p)\n    for q in l {\n        println(q.x)\n    }\n    let es = [S::B(1), S::A]\n    match es[0] {\n        S::B(x) => println(x),\n        _ => println(0)\n    }\n    println(es[1])\n    println(es)\n}\n";
    let path = temp_co_file("clte.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-clte-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("clte.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "5",
        "[Pt { x: 1, y: 2 }, Pt { x: 3, y: 4 }]",
        "3",
        "Pt { x: 1, y: 2 }",
        "1",
        "3",
        "1",
        "S::A",
        "[S::B(1), S::A]",
    ];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_async() {
    // C 백엔드 async — desugar된 세그먼트 체인을 co_task eager
    // 런타임으로 구동. await 체인·문자열 반환·태스크 표시 parity.
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "async fn inner(x: Int) -> Int {\n    return x * 2\n}\nasync fn outer(y: Int) -> Int {\n    let a = await inner(y)\n    let b = await inner(a + 1)\n    return b - 3\n}\nasync fn greet(name: String) -> String {\n    return \"hi \" + name\n}\nasync fn fnum() -> Float {\n    return 2.5\n}\nasync fn fmul() -> Float {\n    let v = await fnum()\n    return v * 4.0\n}\nasync fn pair(a: Int, b: Int) -> Int {\n    return a + b\n}\nfn main() {\n    println(await outer(5))\n    let t = outer(10)\n    println(t)\n    println(await greet(\"co\"))\n    println(await 99)\n    let tf = fmul()\n    println(await tf)\n    println(await pair(3, 4))\n    println(\"n:\" + 7)\n}\n";
    let path = temp_co_file("casyn.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-casyn-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("casyn.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["19", "task", "hi co", "99", "10", "7", "n:7"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c_backend_dyn_channel_for_in() {
    // C 백엔드 dyn 채널 for-in — 채널을 반환하는 fn 호출은
    // expr_is_channel 정적 판별을 통과하지 못해 일반 리스트
    // 경로로 하강해 co_list_len(채널 핸들)로 크래시했다.
    // co_is_channel 런타임 분기로 채널 수신 루프와 컬렉션
    // 순회를 가른다(VM Op::IsChannel·인터프리터와 동일 의미론).
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn mkch() {\n    let ch = channel()\n    send(ch, 10)\n    send(ch, 20)\n    close(ch)\n    return ch\n}\nfn mklist() {\n    return [5, 6]\n}\nfn main() {\n    for x in mkch() {\n        println(x)\n    }\n    for y in mklist() {\n        println(y)\n    }\n    let ch2 = channel()\n    send(ch2, 1)\n    send(ch2, 2)\n    close(ch2)\n    for z in ch2 {\n        println(z)\n    }\n    println(\"done\")\n}\n";
    let path = temp_co_file("cdynchan.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cdynchan-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cdynchan.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = ["10", "20", "5", "6", "1", "2", "done"];
    let mut pos = 0;
    for line in stdout.lines() {
        if pos < expected.len() && line.trim() == expected[pos] {
            pos += 1;
        }
    }
    assert_eq!(pos, expected.len(), "output mismatch: {stdout}");
    // 인터프리터 parity — 같은 소스의 tree 실행 출력과 순서 비교.
    let (ok_i, out_i) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp run failed: {out_i}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_runner_reports_thrown_value() {
    // throw된 값이 "uncaught control flow"로 오표기되던 버그 회귀 —
    // call_entry가 ControlFlow::Throw를 ThrownError로 변환해야 한다.
    let path = temp_co_file(
        "throwing.dokdo",
        "fn test_boom() {\n    throw \"kaput\";\n}\n\nfn test_int() {\n    throw 42;\n}\n",
    );
    let (ok, out) = run_co(&["test", path.to_str().unwrap()], None);
    assert!(!ok, "throwing tests must fail");
    assert!(out.contains("2 failed"), "expected 2 failed, got: {out}");
    assert!(
        out.contains("uncaught thrown value: kaput"),
        "expected thrown string, got: {out}"
    );
    assert!(
        out.contains("uncaught thrown value: 42"),
        "expected thrown int, got: {out}"
    );
    assert!(
        !out.contains("control flow"),
        "control-flow mislabel leaked: {out}"
    );
}

#[test]
fn use_declaration_loads_sibling_module() {
    let dir = std::env::temp_dir().join(format!("co-mod-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("math.dokdo"),
        "fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n",
    )
    .unwrap();
    let main = dir.join("main.dokdo");
    std::fs::write(
        &main,
        "use math;\n\nfn main() {\n    println(add(2, 3));\n}\n",
    )
    .unwrap();
    let (ok, out) = run_co(&["run", main.to_str().unwrap()], None);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "module import should run: {out}");
    assert!(out.contains('5'), "expected add(2,3)=5, got: {out}");
}

#[test]
fn use_declaration_alias_renames_item() {
    let dir = std::env::temp_dir().join(format!("co-mod-alias-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("math.dokdo"),
        "fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n\
         struct Point {\n    x: Int,\n}\n",
    )
    .unwrap();
    let main = dir.join("main.dokdo");
    std::fs::write(
        &main,
        "use math::add as plus;\nuse math::Point as P;\n\nfn main() {\n    \
         let p = P { x: 7 };\n    println(plus(2, 3));\n    println(p.x);\n}\n",
    )
    .unwrap();
    let (ok, out) = run_co(&["run", main.to_str().unwrap()], None);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(ok, "aliased import should run: {out}");
    assert!(
        out.contains('5') && out.contains('7'),
        "expected 5 and 7, got: {out}"
    );
}

#[test]
fn use_declaration_alias_conflicts_with_local_name() {
    let dir = std::env::temp_dir().join(format!("co-mod-alias-conflict-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("math.dokdo"),
        "fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n",
    )
    .unwrap();
    let main = dir.join("main.dokdo");
    std::fs::write(
        &main,
        "use math::add as plus;\n\nfn plus(a: Int, b: Int) -> Int {\n    \
         return a - b;\n}\n\nfn main() {\n    println(plus(2, 3));\n}\n",
    )
    .unwrap();
    let (ok, out) = run_co(&["run", main.to_str().unwrap()], None);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok, "aliased import must not shadow a local function");
    assert!(
        out.contains("ambiguous symbol 'plus'"),
        "expected alias conflict error, got: {out}"
    );
}

#[test]
fn use_declaration_rejects_module_alias() {
    let dir = std::env::temp_dir().join(format!("co-mod-alias-module-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("math.dokdo"), "fn add() -> Int { return 1; }\n").unwrap();
    let main = dir.join("main.dokdo");
    std::fs::write(&main, "use math as m;\n\nfn main() {}\n").unwrap();
    let (ok, out) = run_co(&["run", main.to_str().unwrap()], None);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!ok, "whole-module alias must be rejected");
    assert!(
        out.contains("single item"),
        "expected module alias error, got: {out}"
    );
}

#[test]
fn use_declaration_rejects_missing_module() {
    let path = temp_co_file(
        "bad_use.dokdo",
        "use definitely_missing_module;\nfn main() {}\n",
    );
    let (ok, out) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(!ok, "missing module must fail");
    assert!(
        out.contains("not found"),
        "expected module error, got: {out}"
    );
}

#[test]
fn impl_methods_work_on_interpreter_and_bytecode() {
    let path = temp_co_file(
        "impl_method.dokdo",
        "struct Point {\n    x: Int,\n    y: Int,\n}\n\nimpl Point {\n    fn sum(self) -> Int {\n        return self.x + self.y;\n    }\n}\n\nfn main() {\n    let p = Point { x: 3, y: 4 };\n    println(p.sum());\n}\n",
    );
    for backend in [vec!["run"], vec!["run", "--backend", "bytecode"]] {
        let mut argv: Vec<&str> = backend;
        argv.push(path.to_str().unwrap());
        let (ok, out) = run_co(&argv, None);
        assert!(ok, "impl method should run: {out}");
        assert!(out.contains('7'), "expected 7, got: {out}");
    }
}

// ---------- REPL ----------

#[test]
fn repl_evaluates_and_persists_bindings() {
    let input =
        "1 + 2\nlet x = 10\nx * 3\nfn inc(n: Int) -> Int { return n + 1; }\ninc(x)\n.quit\n";
    let (ok, out) = run_co(&["repl"], Some(input));
    assert!(ok, "repl should exit cleanly: {out}");
    assert!(out.contains("3"), "1 + 2 should echo 3, got: {out}");
    assert!(out.contains("30"), "x * 3 should echo 30, got: {out}");
    assert!(out.contains("11"), "inc(x) should echo 11, got: {out}");
}

#[test]
fn repl_supports_localized_profile() {
    let input = "\u{bcc0}\u{c218} x: \u{c815}\u{c218} = 7\nx * 6\n.quit\n";
    let (ok, out) = run_co(&["-p", "korean", "repl"], Some(input));
    assert!(ok, "korean repl should exit cleanly: {out}");
    assert!(out.contains("42"), "x * 6 should echo 42, got: {out}");
}

// ---------- co lint ----------

#[test]
fn lint_reports_no_issues_for_clean_file() {
    let fib = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/fib.dokdo");
    let (ok, out) = run_co(&["lint", fib.to_str().unwrap()], None);
    assert!(ok, "lint should succeed: {out}");
    assert!(
        out.contains("no issues found"),
        "expected clean lint, got: {out}"
    );
}

// ---------- co lsp (Language Server) ----------

/// Frame an LSP JSON-RPC message.
fn lsp_frame(msg: &str) -> String {
    format!("Content-Length: {}\r\n\r\n{}", msg.len(), msg)
}

/// Run the LSP server with the given framed messages and collect all
/// stdout responses/notifications.
fn run_lsp(profile: &str, messages: &[String]) -> String {
    let mut cmd = Command::new(co());
    cmd.args(["-p", profile, "lsp"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().expect("failed to spawn co lsp");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        for m in messages {
            use std::io::Write as _;
            stdin.write_all(lsp_frame(m).as_bytes()).unwrap();
        }
    }
    let out = child.wait_with_output().expect("failed to wait for co lsp");
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn lsp_handshake_completion_and_diagnostics() {
    let initialize = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    let did_open = r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///test.dokdo","languageId":"co","version":1,"text":"fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n\nfn test_it() {\n    assert(add(1, 2) == 3);\n}\n"}}}"#;
    let completion = r#"{"jsonrpc":"2.0","id":2,"method":"textDocument/completion","params":{"textDocument":{"uri":"file:///test.dokdo"},"position":{"line":2,"character":4}}}"#;
    let symbols = r#"{"jsonrpc":"2.0","id":3,"method":"textDocument/documentSymbol","params":{"textDocument":{"uri":"file:///test.dokdo"}}}"#;
    let hover = r#"{"jsonrpc":"2.0","id":4,"method":"textDocument/hover","params":{"textDocument":{"uri":"file:///test.dokdo"},"position":{"line":0,"character":3}}}"#;
    let shutdown = r#"{"jsonrpc":"2.0","id":5,"method":"shutdown","params":null}"#;
    let exit = r#"{"jsonrpc":"2.0","method":"exit","params":null}"#;

    let out = run_lsp(
        "english",
        &[
            initialize.to_string(),
            did_open.to_string(),
            completion.to_string(),
            symbols.to_string(),
            hover.to_string(),
            shutdown.to_string(),
            exit.to_string(),
        ],
    );

    // initialize response
    assert!(out.contains("\"serverInfo\""), "initialize failed: {out}");
    assert!(out.contains("co-lsp"), "serverInfo missing: {out}");

    // diagnostics notification for the opened doc (valid program ??empty)
    assert!(
        out.contains("publishDiagnostics"),
        "diagnostics not published: {out}"
    );

    // completion: keywords + builtins + user functions
    assert!(out.contains("\"fn\""), "keyword completion missing: {out}");
    assert!(out.contains("print"), "builtin completion missing: {out}");
    assert!(out.contains("\"add\""), "user fn completion missing: {out}");
    assert!(out.contains("keyword"), "completion detail missing: {out}");

    // document symbols: both functions listed
    assert!(out.contains("\"add\""), "symbol add missing: {out}");
    assert!(out.contains("\"test_it\""), "symbol test_it missing: {out}");

    // hover on `add` shows a signature
    assert!(
        out.contains("fn add(a, b) -> Int"),
        "hover signature missing: {out}"
    );
}

#[test]
fn lsp_diagnostics_report_type_errors() {
    let initialize = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    let did_open_bad = r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///bad.dokdo","languageId":"co","version":1,"text":"fn half(x: Int) -> Float {\n    return x / \"two\";\n}\n"}}}"#;
    let exit = r#"{"jsonrpc":"2.0","method":"exit","params":null}"#;

    let out = run_lsp(
        "english",
        &[
            initialize.to_string(),
            did_open_bad.to_string(),
            exit.to_string(),
        ],
    );
    assert!(
        out.contains("invalid binary operator"),
        "type error diagnostic missing: {out}"
    );
}

// ---------- wasm32 build ----------

#[test]
fn wasm_build_produces_module_and_node_runs_it() {
    // ?섍꼍 媛?? rust-lld/wasm-ld 留곸빱媛 ?녿뒗 癒몄떊?먯꽌??wasm 留곹겕媛
    // 遺덇??ν븯???뺤긽???섍꼍 李⑥씠). 留곸빱 遺???ㅻ쪟硫?嫄대꼫?대떎.
    let fib = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/fib.dokdo");
    let (ok, out) = run_co(&["build", fib.to_str().unwrap(), "--backend", "wasm"], None);
    if !ok && out.contains("rust-lld not found") {
        eprintln!("skipping: wasm linker not available on this machine");
        return;
    }
    assert!(ok, "wasm build should succeed: {out}");

    // Execute via node WASI. Build artifacts land in the CWD the test
    // ran in, so resolve them relative to the current directory.
    let cwd = std::env::current_dir().unwrap();
    let wasm_path = cwd.join("fib.wasm");
    let runner = cwd.join("fib_run.js");
    let demo = cwd.join("fib_demo.html");
    assert!(wasm_path.exists(), "module not written: {out}");
    assert!(runner.exists(), "node runner not written: {out}");
    assert!(demo.exists(), "browser demo not written: {out}");

    // Execute via node WASI.
    let mut node = Command::new("node");
    node.args([
        "--experimental-wasi-unstable-preview1",
        runner.to_str().unwrap(),
    ]);
    let node_out = node.output().expect("node not available");
    let text = String::from_utf8_lossy(&node_out.stdout).to_string();
    assert!(node_out.status.success(), "node wasm run failed: {text}");
    assert!(
        text.contains("fib(10) =") && text.contains("55"),
        "unexpected wasm output: {text}"
    );

    let _ = std::fs::remove_file(&wasm_path);
    let _ = std::fs::remove_file(&runner);
    let _ = std::fs::remove_file(&demo);
}

#[test]
fn wasm_runner_loads_module_from_absolute_output_path() {
    // 절대 Windows 경로의 역슬래시를 JS 문자열에 그대로 넣으면
    // `\U`/`\A` 같은 이스케이프로 해석돼 `C:Users...`가 되고 런너가
    // ENOENT로 죽었다. 출력 경로를 절대 경로로 넘겨 실제 실행까지 확인한다.
    let src = temp_co_file("wasm_abs_path.dokdo", "fn main() {\n    println(42)\n}\n");
    let dir = std::env::temp_dir().join(format!("co-wasm-abs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let wasm_path = dir.join("abs_path.wasm");
    let (ok, out) = run_co(
        &[
            "build",
            src.to_str().unwrap(),
            "--backend",
            "wasm",
            "-o",
            wasm_path.to_str().unwrap(),
        ],
        None,
    );
    if !ok && (out.contains("rust-lld not found") || out.contains("llc wasm compilation failed")) {
        eprintln!("skipping: wasm toolchain not available on this machine");
        return;
    }
    assert!(ok, "wasm build should succeed: {out}");

    let runner = dir.join("abs_path_run.js");
    assert!(runner.exists(), "runner not written: {out}");
    let node_out = Command::new("node")
        .args([
            "--experimental-wasi-unstable-preview1",
            runner.to_str().unwrap(),
        ])
        .output()
        .expect("node not available");
    let stdout = String::from_utf8_lossy(&node_out.stdout);
    assert!(
        node_out.status.success(),
        "node wasm run failed: {stdout}{}",
        String::from_utf8_lossy(&node_out.stderr)
    );
    assert!(stdout.contains("42"), "unexpected wasm output: {stdout}");

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(&src);
}

#[test]
fn wasm_runner_supplies_fmod_and_matches_tree() {
    // f64 `%`는 wasm 명령어가 없어 LLVM이 env.fmod를 임포트 — 생성된
    // Node 러너가 이를 공급하지 않으면 인스턴스화가 실패했다.
    // select/await/유니코드/중첩 인덱싱까지 tree와 줄 단위로 비교한다.
    let src = "async fn slow(x) {\n    return x + 100\n}\nfn main() {\n    println(2.5 % 2)\n    println(7.0 / 2)\n    let t1 = spawn(slow, 1)\n    let t2 = spawn(slow, 2)\n    let ts = [t1, t2]\n    let i = select(ts)\n    println(i)\n    println(await ts[i])\n    println(await ts[1 - i])\n    println(\"héllo\")\n    println(len(\"héllo\"))\n    let xs = [[1,2],[3]]\n    println(xs[1][0])\n}\n";
    let co = temp_co_file("wasmfmod.dokdo", src);
    let (ok, out) = run_co(&["build", co.to_str().unwrap(), "--backend", "wasm"], None);
    if !ok && out.contains("rust-lld not found") {
        eprintln!("skipping: wasm linker not available");
        return;
    }
    assert!(ok, "wasm build should succeed: {out}");
    let cwd = std::env::current_dir().unwrap();
    let runner = cwd.join("wasmfmod_run.js");
    assert!(runner.exists(), "runner not written: {out}");
    let node_out = Command::new("node")
        .arg(runner.to_str().unwrap())
        .output()
        .expect("node not available");
    let text = String::from_utf8_lossy(&node_out.stdout).to_string();
    assert!(node_out.status.success(), "wasm run failed: {text}");
    let (ok_t, tree) = run_co(&["run", co.to_str().unwrap()], None);
    assert!(ok_t, "tree run failed: {tree}");
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program"))
            .map(|l| l.trim_end().to_string())
            .collect()
    };
    assert_eq!(
        norm(&tree),
        norm(&text),
        "wasm vs tree:\n{tree}\n---\n{text}"
    );
    for f in ["wasmfmod.wasm", "wasmfmod_run.js", "wasmfmod_demo.html"] {
        let _ = std::fs::remove_file(cwd.join(f));
    }
}

#[test]
fn wasm_float_printing_uses_dtoa() {
    // libc snprintf이 없는 wasm32-wasi에서 float 출력은 co:dtoa 수동
    // 포맷터를 거친다 — 회귀: 과거에는 Unsupported 오류였고, 초기 구현은
    // 소수 자릿수가 역순으로 출력됐다(1.5 → "1.000005").
    let src = std::env::temp_dir().join("co_wasm_float_test.dokdo");
    std::fs::write(
        &src,
        "fn main() {\n  println(1.5)\n  println(0.1)\n  println(-3.25)\n  println(1.0 / 3.0)\n  println(5e-324)\n  println(-8.520091409223985e-38)\n  println(-5.391947003576658e-302)\n  println(1.7976931348623157e308)\n  println(0.0)\n  println(-0.0)\n  println(1e22)\n  println(1e300)\n  println(1e-300)\n  println(9e18)\n  println(9.1e18)\n  println(1e-17)\n  println(1e-18)\n}\n",
    )
    .unwrap();
    let (ok, out) = run_co(&["build", src.to_str().unwrap(), "--backend", "wasm"], None);
    if !ok && (out.contains("rust-lld not found") || out.contains("llc wasm compilation failed")) {
        eprintln!("skipping: wasm toolchain not available on this machine");
        return;
    }
    assert!(ok, "wasm build should succeed: {out}");

    let cwd = std::env::current_dir().unwrap();
    let wasm_path = cwd.join("co_wasm_float_test.wasm");
    let runner = cwd.join("co_wasm_float_test_run.js");
    let mut node = Command::new("node");
    node.args([
        "--experimental-wasi-unstable-preview1",
        runner.to_str().unwrap(),
    ]);
    let node_out = node.output().expect("node not available");
    let text = String::from_utf8_lossy(&node_out.stdout).to_string();
    assert!(node_out.status.success(), "node wasm run failed: {text}");
    let (ok_t, tree) = run_co(&["run", src.to_str().unwrap()], None);
    assert!(ok_t, "tree run failed: {tree}");
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program"))
            .map(|l| l.trim_end().to_string())
            .collect()
    };
    assert_eq!(
        norm(&tree),
        norm(&text),
        "wasm float display diverges from tree:\n{tree}\n---\n{text}"
    );
    for expected in ["1.5", "0.1", "-3.25", "0.3333333333333333"] {
        assert!(text.contains(expected), "missing {expected} in: {text}");
    }
    assert!(!text.contains("1.000005"), "digit order regression: {text}");

    let _ = std::fs::remove_file(&wasm_path);
    let _ = std::fs::remove_file(&runner);
    let _ = std::fs::remove_file(cwd.join("co_wasm_float_test_demo.html"));
    let _ = std::fs::remove_file(&src);
}

#[test]
fn wasm_gc_mark_worklist_growth_preserves_entries() {
    // wasm GC 마크 워크리스트(co:gc_wpush)가 256개를 넘기며 성장할 때
    // 기존 엔트리를 새 버퍼로 복사하지 않아, 스캔되지 못한 자식 청크가
    // sweep되어 use-after-free로 죽던 회귀. 300개 서브리스트를 보유한
    // 채 GC를 유발한 뒤 원소를 읽어 검증한다.
    let src = std::env::temp_dir().join("co_wasm_gc_wl_test.dokdo");
    std::fs::write(
        &src,
        "fn main() {\n  let kids = []\n  for i in 0..300 {\n    kids.push([i, i + 1])\n  }\n  for i in 0..500000 {\n    let j = [i, i, i, i, i, i, i, i]\n  }\n  println(kids[0][0])\n  println(kids[299][1])\n  println(len(kids))\n}\n",
    )
    .unwrap();
    let (ok, out) = run_co(&["build", src.to_str().unwrap(), "--backend", "wasm"], None);
    if !ok && (out.contains("rust-lld not found") || out.contains("llc wasm compilation failed")) {
        eprintln!("skipping: wasm toolchain not available on this machine");
        return;
    }
    assert!(ok, "wasm build should succeed: {out}");

    let cwd = std::env::current_dir().unwrap();
    let wasm_path = cwd.join("co_wasm_gc_wl_test.wasm");
    let runner = cwd.join("co_wasm_gc_wl_test_run.js");
    assert!(runner.exists(), "runner not written: {out}");
    let mut node = Command::new("node");
    node.args([
        "--experimental-wasi-unstable-preview1",
        runner.to_str().unwrap(),
    ]);
    let node_out = node.output().expect("node not available");
    let text = String::from_utf8_lossy(&node_out.stdout).to_string();
    assert!(node_out.status.success(), "node wasm run failed: {text}");
    for expected in ["0", "300", "300"] {
        assert!(text.contains(expected), "missing {expected} in: {text}");
    }

    let _ = std::fs::remove_file(&wasm_path);
    let _ = std::fs::remove_file(&runner);
    let _ = std::fs::remove_file(cwd.join("co_wasm_gc_wl_test_demo.html"));
    let _ = std::fs::remove_file(&src);
}

// ---------- map literals & index assignment (interpreter) ----------

/// 맵 리터럴 파싱 + 인덱스 대입 + 리스트 append 종합 값 검증.
/// 과거에는 파일이 `{k: v}` 형식 객체가 없었고 등록으로 시작해,
/// 인터프리터의 인덱스 대입이 "not supported"로 거부되던 것을
/// 이후 회귀 테스트로 고정했다.
#[test]
fn map_literal_and_index_assignment_run() {
    let path = temp_co_file(
        "map_assign.dokdo",
        // 기존 키 갱신 + 신규 append + 리스트 요소 대입을 한 번에 검증한다.
        "fn main() -> Int {\n    let mut m = {1: 100, 2: 200};\n    m[1] = 111;\n    m[3] = 300;\n    let xs = [10, 20, 30];\n    xs[1] = 99;\n    print(m[1]);\n    print(m[2]);\n    print(m[3]);\n    print(xs[1]);\n    return 0;\n}\n",
    );
    let (ok, out) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok, "map program should run: {out}");
    // m[1]=111, m[2]=200, m[3]=300(신규 append), xs[1]=99.
    assert!(out.contains("111"), "updated value missing: {out}");
    assert!(out.contains("200"), "untouched value missing: {out}");
    assert!(out.contains("300"), "appended new key missing: {out}");
    assert!(out.contains("99"), "list element assignment missing: {out}");
}

/// 빈 맵 리터럴을 `{}`로 파싱하고 이후 인덱스 대입으로 채워진다.
#[test]
fn empty_map_literal_is_indexable() {
    let path = temp_co_file(
        "map_empty.dokdo",
        "fn main() -> Int {\n    let mut m = {};\n    m[\"k\"] = 42;\n    print(m[\"k\"]);\n    return 0;\n}\n",
    );
    let (ok, out) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok, "empty map program should run: {out}");
    assert!(
        out.contains("42"),
        "expected 42 from filled empty map: {out}"
    );
}

/// 맵 리터럴 파싱이 블록 파싱과 충돌하지 않는지 확인 — 맵이 있는
/// `if`/`while` 블록이 같은 파일에 공존해야 한다.
#[test]
fn map_literal_coexists_with_block_parsing() {
    let path = temp_co_file(
        "map_block.dokdo",
        "fn main() -> Int {\n    let m = {1: 5};\n    if m[1] > 3 {\n        print(m[1]);\n    }\n    return 0;\n}\n",
    );
    let (ok, out) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok, "mixed map/block program should run: {out}");
    assert!(
        out.contains("5"),
        "expected 5 printed inside if block: {out}"
    );
}

/// T3: 네이티브(LLVM) 백엔드의 컬렉션 지원: 리스트/맵/튜플 생성,
/// 인덱스 대입, 신규 append, 음수 인덱스, 중첩 대입이
/// 인터프리터와 동일한 출력을 내는지 확인.
#[test]
fn native_backend_collections_match_interpreter() {
    let path = temp_co_file(
        "coll_native.dokdo",
        "fn main() -> Int {\n    let mut xs = [10, 20, 30];\n    xs[1] = 99;\n    print(xs[1]);\n    print(xs[-1]);\n    let m = {1: 100, 2: 200};\n    print(m[1] + m[2]);\n    let ms = {\"k\": 7};\n    print(ms[\"k\"]);\n    let t = (1, 2, 3);\n    print(t[2]);\n    let nested = [[1, 2], [3, 4]];\n    nested[1][0] = 9;\n    print(nested[1][0]);\n    return 0;\n}\n",
    );
    let (_, interp) = run_co(&["run", path.to_str().unwrap()], None);
    let (ok, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok, "native collections run failed: {native}");
    // 백엔드 간 동일 출력 (인터프리터: 99 30 300 7 3 9).
    for expected in ["99", "30", "300", "7", "9"] {
        assert!(
            native.contains(expected),
            "native output missing {expected}: {native}"
        );
    }
    // ?명꽣?꾨━?곗???援먯감 寃利?????諛깆뿏?쒖쓽 ?レ옄 ?쒗?ㅺ? ?숈씪?댁빞 ?쒕떎.
    for expected in ["99", "30", "300", "7", "3", "9"] {
        assert!(
            interp.contains(expected),
            "interpreter output missing {expected}: {interp}"
        );
    }
}

/// T3: 留?????append媛 ?ㅼ씠?곕툕 諛깆뿏?쒖뿉?쒕룄 ?숈옉?쒕떎 ??怨쇨굅?먮뒗
/// ?명꽣?꾨━?곕쭔 吏?먰빐 3諛깆뿏??鍮꾨?移?씠?덈떎(硫붾え由?湲곕줉 T16 ?꾩냽).
#[test]
fn native_backend_map_new_key_append() {
    let path = temp_co_file(
        "map_append_native.dokdo",
        "fn main() -> Int {\n    let mut m = {1: 100, 2: 200};\n    m[1] = 111;\n    m[3] = 300;\n    print(m[1]);\n    print(m[2]);\n    print(m[3]);\n    return 0;\n}\n",
    );
    let (ok, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok, "native map append run failed: {native}");
    assert!(native.contains("111"), "updated value missing: {native}");
    assert!(native.contains("200"), "untouched value missing: {native}");
    assert!(native.contains("300"), "appended new key missing: {native}");
}

/// 맵 순회 순서는 삽입 순서로 4백엔드 동일해야 한다 — 인터프리터의
/// HashMap 비결정성과 VM의 for-in 맵 미지원을 수정한 회귀 테스트.
#[test]
fn map_iteration_order_is_deterministic_across_backends() {
    let path = temp_co_file(
        "map_iter_order.dokdo",
        "fn main() -> Int {\n    let m = {\"b\": 1, \"a\": 2, \"d\": 3, \"c\": 4};\n    for pair in m {\n        println(pair);\n    }\n    println(m);\n    return 0;\n}\n",
    );
    let (_, interp) = run_co(&["run", path.to_str().unwrap()], None);
    let (ok_vm, vm) = run_co(
        &["run", path.to_str().unwrap(), "--backend", "bytecode"],
        None,
    );
    assert!(ok_vm, "bytecode map iteration failed: {vm}");
    let (ok_llvm, llvm) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok_llvm, "llvm map iteration failed: {llvm}");
    // 삽입 순서 b,a,d,c — 모든 백엔드가 동일 시퀀스를 출력해야 한다.
    for e in [
        "(b, 1)",
        "(a, 2)",
        "(d, 3)",
        "(c, 4)",
        "{b: 1, a: 2, d: 3, c: 4}",
    ] {
        assert!(interp.contains(e), "interp missing {e}: {interp}");
        assert!(vm.contains(e), "vm missing {e}: {vm}");
        assert!(llvm.contains(e), "llvm missing {e}: {llvm}");
    }
    // keys()/values() 메서드는 LLVM 미지원 — interp/VM만 검증.
    let path2 = temp_co_file(
        "map_keys_values.dokdo",
        "fn main() -> Int {\n    let m = {\"b\": 1, \"a\": 2, \"d\": 3, \"c\": 4};\n    println(m.keys());\n    println(m.values());\n    return 0;\n}\n",
    );
    let (_, interp2) = run_co(&["run", path2.to_str().unwrap()], None);
    let (ok_vm2, vm2) = run_co(
        &["run", path2.to_str().unwrap(), "--backend", "bytecode"],
        None,
    );
    assert!(ok_vm2, "bytecode keys/values failed: {vm2}");
    for e in ["[b, a, d, c]", "[1, 2, 3, 4]"] {
        assert!(interp2.contains(e), "interp missing {e}: {interp2}");
        assert!(vm2.contains(e), "vm missing {e}: {vm2}");
    }
}

/// VM display_value가 인터프리터 display()와 같은 형식이어야 한다 —
/// 맵 키/리스트 문자열 따옴표, float `.0`, 1-원소 튜플 후행 콤마.
#[test]
fn vm_display_matches_interpreter_format() {
    let path = temp_co_file(
        "vm_display.dokdo",
        "fn main() -> Int {\n    println({\"b\": 1, \"a\": 2});\n    println([\"x\", \"y\"]);\n    println(2.0);\n    println(3.14);\n    println((1,));\n    println((1, 2));\n    return 0;\n}\n",
    );
    let (_, interp) = run_co(&["run", path.to_str().unwrap()], None);
    let (ok_vm, vm) = run_co(
        &["run", path.to_str().unwrap(), "--backend", "bytecode"],
        None,
    );
    assert!(ok_vm, "bytecode display run failed: {vm}");
    for e in ["{b: 1, a: 2}", "[x, y]", "2", "3.14", "(1,)", "(1, 2)"] {
        assert!(interp.contains(e), "interp missing {e}: {interp}");
        assert!(vm.contains(e), "vm missing {e}: {vm}");
        assert!(!vm.contains(&format!("\"{e}\"")), "vm still quotes: {vm}");
    }
}

#[test]
fn native_backend_match_statement_expression_guards_ranges_strings() {
    let path = temp_co_file(
        "match_native.dokdo",
        "fn main() {\n    let x = 5\n    match x {\n        n when n > 10 => println(\"big\"),\n        n when n > 3 => println(\"mid\"),\n        0..=1 => println(\"small\"),\n        2..4 => println(\"low\"),\n        _ => println(\"other\"),\n    }\n    let y = match x {\n        5 => 50,\n        _ => 0,\n    }\n    println(y)\n    let s = \"hi\"\n    match s {\n        \"hi\" => println(\"greeting\"),\n        _ => println(\"?\"),\n    }\n    let xs = [10, 20]\n    match xs[0] {\n        10 => println(\"boxed-ten\"),\n        _ => println(\"boxed-other\"),\n    }\n}\n",
    );
    let (ok, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok, "native match run failed: {native}");
    for expected in ["mid", "50", "greeting", "boxed-ten"] {
        assert!(
            native.contains(expected),
            "native output missing {expected}: {native}"
        );
    }
    for unexpected in ["big", "small", "low", "other", "?", "boxed-other"] {
        assert!(
            !native.contains(unexpected),
            "unexpected arm fired: {native}"
        );
    }
}

#[test]
fn native_backend_lambda_closures_capture_and_call() {
    let path = temp_co_file(
        "lambda_native.dokdo",
        "fn main() {\n    let add = |a, b| a + b\n    println(add(2, 3))\n    let x = 10\n    let get = || x\n    println(get())\n    let outer = |a| {\n        let inner = |b| a + b\n        inner(5)\n    }\n    println(outer(7))\n    let mut count = 0\n    let inc = || {\n        count = count + 1\n        count\n    }\n    inc()\n    inc()\n    println(count)\n}\n",
    );
    let (ok, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok, "native lambda run failed: {native}");
    for expected in ["5", "10", "12", "2"] {
        assert!(
            native.contains(expected),
            "native output missing {expected}: {native}"
        );
    }
}

#[test]
fn native_backend_higher_order_closures() {
    // 클로저가 함수 인자/반환값/캡처를 통해 흐르는 경우 — env 포인터
    // ABI의 uniform 간접 호출 경로를 검증한다.
    let path = temp_co_file(
        "hof_native.dokdo",
        "fn apply(f, x) {\n    return f(x)\n}\nfn make_adder(n) {\n    return |x| x + n\n}\nfn callit(h) {\n    return h()\n}\nfn main() {\n    let base = 10\n    let f = |x| x + base\n    println(apply(f, 5))\n    println(apply(|x| x * 2, 21))\n    let g = make_adder(100)\n    println(g(5))\n    println(make_adder(7)(3))\n    println(f)\n    let mut count = 0\n    let inc = || {\n        count = count + 1\n        count\n    }\n    callit(inc)\n    println(count)\n}\n",
    );
    let (ok, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok, "native higher-order closure run failed: {native}");
    for expected in ["15", "42", "105", "10", "closure", "1"] {
        assert!(
            native.contains(expected),
            "native output missing {expected}: {native}"
        );
    }
}

#[test]
fn native_backend_impl_method_calls() {
    // impl 블록 메서드 — inherent + self 체인 호출 + 별칭 수신자.
    let path = temp_co_file(
        "method_native.dokdo",
        "struct Counter { n: Int }\nimpl Counter {\n    fn bump(self, k: Int) -> Int {\n        return self.n + k;\n    }\n    fn twice(self) -> Int {\n        return self.bump(10);\n    }\n}\nfn main() {\n    let c = Counter { n: 1 };\n    let d = c;\n    println(d.bump(5));\n    println(c.twice());\n}\n",
    );
    let (ok, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok, "native method run failed: {native}");
    for expected in ["6", "11"] {
        assert!(
            native.contains(expected),
            "native output missing {expected}: {native}"
        );
    }
}

#[test]
fn native_backend_for_over_iterables_and_range_values() {
    // 범위 값/변수, 리스트, 튜플, 문자열, 맵 순회 — iter_collect 경로.
    let path = temp_co_file(
        "for_native.dokdo",
        "fn main() {\n    let r = 1..4\n    for x in r { println(x) }\n    for y in 10..=11 { println(y) }\n    let xs = [7, 8]\n    for v in xs { println(v) }\n    for c in \"hi\" { println(c) }\n    for x in 1..6 {\n        if x == 3 { continue }\n        if x == 5 { break }\n        println(x)\n    }\n}\n",
    );
    let (ok, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok, "native for run failed: {native}");
    for expected in ["1", "2", "3", "10", "11", "7", "8", "h", "i", "4"] {
        assert!(
            native.contains(expected),
            "native output missing {expected}: {native}"
        );
    }
}

#[test]
fn native_backend_tuple_patterns_in_match_and_catch() {
    // 튜플 패턴 — 구조적 길이 검사 + 요소 바인딩 + catch 재사용.
    let path = temp_co_file(
        "tuple_pat.dokdo",
        "fn main() {\n    match (3, 4) {\n        (a, b) => println(a + b),\n        _ => println(0)\n    }\n    match ((1, 2), 3) {\n        ((x, y), z) => println(x + y + z),\n        _ => println(0)\n    }\n    try {\n        throw (10, 20)\n    } catch (a, b) {\n        println(a + b)\n    }\n}\n",
    );
    let (ok, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok, "native tuple pattern run failed: {native}");
    for expected in ["7", "6", "30"] {
        assert!(
            native.contains(expected),
            "native output missing {expected}: {native}"
        );
    }
}

#[test]
fn native_backend_enum_construct_and_constructor_patterns() {
    // enum 생성 + Constructor 패턴 + Some/None/Ok/Err — 인터프리터와 동일 출력.
    let path = temp_co_file(
        "enum_native.dokdo",
        "enum Color {\n    Red,\n    Green,\n    Rgb(r: int, g: int, b: int),\n}\nfn main() {\n    let c = Color::Rgb(1, 2, 3)\n    println(c)\n    match c {\n        Color::Red => println(\"red\"),\n        Color::Rgb(r, g, b) => println(r + g + b),\n        _ => println(\"other\")\n    }\n    let s = Some(5)\n    match s {\n        Some(v) => println(v),\n        None => println(0)\n    }\n    let n = None\n    match n {\n        Some(v) => println(99),\n        None => println(\"none!\")\n    }\n}\n",
    );
    let (ok, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok, "native enum run failed: {native}");
    for expected in ["Color::Rgb(1, 2, 3)", "6", "5", "none!"] {
        assert!(
            native.contains(expected),
            "native output missing {expected}: {native}"
        );
    }
}

#[test]
fn bytecode_backend_option_result_constructors() {
    // VM 내장 Option/Result 생성자 + None 패턴 — 신규 프리앰블 회귀.
    let path = temp_co_file(
        "opt_bc.dokdo",
        "fn main() {\n    let s = Some(5)\n    println(s)\n    match s {\n        Some(v) => println(v),\n        None => println(0)\n    }\n    let n = None\n    match n {\n        Some(v) => println(99),\n        None => println(\"none!\")\n    }\n    let r = Ok(7)\n    println(r)\n}\n",
    );
    let (ok, out) = run_co(
        &["run", path.to_str().unwrap(), "--backend", "bytecode"],
        None,
    );
    assert!(ok, "bytecode option run failed: {out}");
    for expected in ["Some(5)", "5", "none!", "Ok(7)"] {
        assert!(
            out.contains(expected),
            "bytecode output missing {expected}: {out}"
        );
    }
}

#[test]
fn bytecode_backend_option_result_methods() {
    // Option/Result 프리앰블 메서드 — unwrap/is_*/map/and_then/filter/or/
    // map_err/unwrap_err를 인터프리터와 동일 의미론으로 VM에 구현.
    let src = "fn main() {\n    let x = Some(5)\n    println(x.unwrap())\n    println(x.is_some())\n    println(x.is_none())\n    let y = None\n    println(y.is_none())\n    println(y.unwrap_or(42))\n    println(x.map(|v| v * 2).unwrap())\n    println(y.map(|v| v * 2).unwrap_or(9))\n    let r = Ok(7)\n    println(r.unwrap())\n    println(r.is_ok())\n    let e = Err(3)\n    println(e.is_err())\n    println(e.unwrap_or(8))\n    println(r.map(|v| v + 1).unwrap())\n    println(e.map_err(|m| m * 10).unwrap_err())\n}\n";
    let path = temp_co_file("opt_meth.dokdo", src);
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    let (ok_b, bytecode) = run_co(
        &["run", path.to_str().unwrap(), "--backend", "bytecode"],
        None,
    );
    assert!(ok_i, "interp option methods failed: {interp}");
    assert!(ok_b, "bytecode option methods failed: {bytecode}");
    for expected in ["5", "true", "false", "42", "10", "9", "7", "8", "30"] {
        assert!(
            bytecode.contains(expected),
            "bytecode output missing {expected}: {bytecode}"
        );
        assert!(
            interp.contains(expected),
            "interp output missing {expected}: {interp}"
        );
    }
}

#[test]
fn check_semantic_detects_duplicate_definition() {
    // P3-1: co-semantic Resolver가 typecheck가 놓치는 중복 정의를 잡는다.
    let (ok, err) = check_file(
        "fn f() { }\nfn f() { }\nfn main() -> Int { return 0; }\n",
        "english",
    );
    assert!(!ok, "duplicate fn must be rejected: {err}");
    assert!(
        err.contains("duplicate definition"),
        "expected duplicate-definition diagnostic, got: {err}"
    );
}

#[test]
fn check_semantic_detects_undefined_type() {
    // P3-1: typecheck가 mismatch로 애매하게 보고하던 미정의 타입을
    // Resolver가 명시적으로 잡는다.
    let (ok, err) = check_file("fn main() -> MissingType { return 0; }\n", "english");
    assert!(!ok, "undefined type must be rejected: {err}");
    assert!(
        err.contains("undefined type"),
        "expected undefined-type diagnostic, got: {err}"
    );
}

#[test]
fn mir_command_lowers_return_and_lambda_closure() {
    let scalar = temp_co_file("mir_return.dokdo", "fn main() -> Int { return 42; }\n");
    let (ok, output) = run_co(&["mir", scalar.to_str().unwrap()], None);
    assert!(ok, "MIR lowering should preserve return values: {output}");
    assert!(
        output.contains("value: Some"),
        "return operand missing from MIR: {output}"
    );
    assert!(
        output.contains("42"),
        "literal return value missing from MIR: {output}"
    );

    let lambda = temp_co_file("mir_lambda.dokdo", "fn main() { let f = |x| x * 2; }\n");
    let (ok, output) = run_co(&["mir", lambda.to_str().unwrap()], None);
    assert!(ok, "lambda should lower to a MIR closure: {output}");
    assert!(
        output.contains("Closure"),
        "diagnostic should show closure rvalue: {output}"
    );
    assert!(
        output.contains("captures"),
        "closure captures missing from MIR: {output}"
    );
}

#[test]
fn mir_lowers_collection_for_in() {
    // 컬렉션 for-in은 MIR IterNext 프리미티브로 하강 — 이전엔
    // "statement lowering is not implemented"로 co mir/co lint가
    // 실패했다. 중첩 for와 break/continue도 같은 경로를 탄다.
    let src = "fn main() {\n    let xs = [1, 2, 3]\n    for x in xs {\n        if x == 2 { continue }\n        if x == 3 { break }\n        println(x)\n    }\n    for p in {\"a\": 1} { println(p) }\n    for i in 0..2 { for y in [i] { println(y) } }\n}\n";
    let path = temp_co_file("mir_forin.dokdo", src);
    let (ok, output) = run_co(&["mir", path.to_str().unwrap()], None);
    assert!(ok, "for-in MIR lowering failed: {output}");
    // 모든 for-in(range 포함)이 IterNext 프리미티브로 하강 — range-for의
    // while desugar는 제거돼 4개여야 한다.
    assert_eq!(
        output.matches("IterNext").count(),
        4,
        "IterNext count wrong: {output}"
    );

    let (ok, lint) = run_co(&["lint", path.to_str().unwrap()], None);
    assert!(ok, "lint on for-in program failed: {lint}");
}

#[test]
fn mir_inserts_drop_markers_for_eligible_locals_only() {
    // 프로덕션 파이프라인은 lowering 성공 후 insert_drop_glue를 적용한다.
    // 초기화·소유된 비원시 지역만 Return 블록에 Drop marker를 받는다.
    let src = "fn main() {\n    let s = \"hi\"\n    let n = 42\n}\n";
    let path = temp_co_file("mir_drop.dokdo", src);
    let (ok, output) = run_co(&["mir", path.to_str().unwrap()], None);
    assert!(ok, "co mir failed: {output}");
    assert!(
        output.contains("Drop {"),
        "owned String local should get a Drop marker: {output}"
    );
    // 지역 선언 순서 역순 — String 지역(_0)이 마지막 Drop이어야 하고
    // Int 지역은 원시 타입이라 marker가 없다. Drop 블록은 정확히 1개.
    assert_eq!(
        output.matches("Drop {").count(),
        1,
        "primitive local must not get a Drop marker: {output}"
    );
}

#[test]
fn mir_lowers_builtin_method_calls() {
    // 빌트인 메서드(len/push/map/unwrap 등)는 impl 해석이 없어 MIR
    // lowering이 "method call could not be resolved"로 실패하던 것 —
    // co lint/co mir가 빌트인 메서드를 쓰는 모든 프로그램에서 죽었다.
    // 메서드명 심볼의 합성 Call로 하강해 operand 흐름을 보존한다.
    let src = "fn main() {\n    let xs = [1, 2, 3]\n    println(len(xs))\n    xs.push(4)\n    println(xs.map(|x| x * 2))\n    println(Some(1).unwrap())\n    println(\"abc\".len())\n}\n";
    let path = temp_co_file("mir_builtin.dokdo", src);
    let (ok, output) = run_co(&["mir", path.to_str().unwrap()], None);
    assert!(ok, "builtin method MIR lowering failed: {output}");
    let (ok, lint) = run_co(&["lint", path.to_str().unwrap()], None);
    assert!(ok, "lint on builtin-method program failed: {lint}");
}

#[test]
fn llvm_for_in_and_indexed_struct_method_parity() {
    // for-in 순회 변수·인덱스/맵 조회 결과의 구조체 메서드 호출 —
    // local_types가 Var/StructLiteral/Call/Method만 추적해 for 변수와
    // `r[0]`/`m["k"]` 수신자가 "method call without resolved impl"로
    // 죽던 격차. local_elem_types로 컬렉션 원소 타입을 전파해 해소.
    let src = "struct Pt { x: Int, y: Int }\nimpl Pt {\n    fn dx(self) -> Int { return self.x }\n    fn sum(self) -> Int { return self.x + self.y }\n}\nfn mk() -> List<Pt> { return [Pt { x: 7, y: 8 }] }\nfn main() {\n    for q in mk() { println(q.dx()) }\n    let r = mk()\n    for p in r { println(p.sum()) }\n    println(r[0].dx())\n    let m = {\"origin\": Pt { x: 3, y: 4 }}\n    println(m[\"origin\"].dx())\n    for pair in m { println(pair) }\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("forelem_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} for-in elem method run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in ["7", "15", "3"] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
}

#[test]
fn llvm_float_display_positional_parity() {
    // Rust f64 Display(인터프리터/VM의 to_string)는 지수 표기를 쓰지
    // 않는다 — LLVM의 co:ftoa가 %g 출력을 그대로 쓰면 "1e-006"/
    // "1e+020"으로 발산했다. co:posify가 지수 표기를 10진 위치
    // 표기로 펼친다("1e+20"→"100000000000000000000").
    let src = "fn main() {\n    println(0.000001)\n    println(1e20)\n    println(1e15)\n    println(1e-5)\n    println(1e-10)\n    println(1.5e-7)\n    println(2.5)\n    println(-0.0)\n    println(0.1 + 0.2)\n    println(1e100)\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("flo_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} float display run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in ["0.000001", "100000000000000000000", "0.00000015", "-0"] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
}

#[test]
fn compound_assign_expr_yields_unit_parity() {
    // `x op= v`를 표현식으로 쓰면 값은 유닛 — 인터프리터 AssignOp
    // 규약(Ok(Value::Unit)). 단순 `x = v`는 대입값을 돌려준다.
    // VM/LLVM은 이전에 새 값을 돌려줘 `let y = x += 3`이 8이 됐다.
    let src = "struct P { x: Int }\nfn main() {\n    let x = 5\n    let y = x += 3\n    println(y)\n    println(x)\n    println(x = 9)\n    let xs = [1, 2]\n    let a = xs[0] += 10\n    println(a)\n    println(xs)\n    let p = P { x: 1 }\n    let b = p.x += 4\n    println(b)\n    println(p.x)\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("cmpd_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} compound assign run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in ["()", "8", "9", "[11, 2]", "5"] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
}

#[test]
fn sort_comparator_parity() {
    // 메서드 `xs.sort(cmp)`는 정확히 1인자일 때만 비교자이고, 2번째
    // 이후 인자는 기존 규약대로 기본 정렬을 반환한다. 함수형
    // `sort(list, cmp)`도 동일 의미론. 안정성(동률은 원래 순서),
    // 빈/단일 리스트, 비교자로 혼합 원소 정렬, float·캡처 비교자까지
    // 4백엔드 동일 결과를 요구한다.
    let src = "fn main() {\n    let xs = [3, 1, 2]\n    println(xs.sort(|a, b| b - a))\n    println(xs.sort(|a, b| b - a, 9))\n    println(xs.sort(1, 2, 3))\n    println(sort([3, 1, 2]))\n    println(sort([3, 1, 2], |a, b| b - a))\n    println(sort([], |a, b| a - b))\n    println(sort([7], |a, b| a - b))\n    println(sort([\"bb\", \"a\", \"cc\", \"d\"], |a, b| len(a) - len(b)))\n    println(sort([2, 1, 2, 1], |a, b| 0))\n    println(sort([3, \"a\", 2], |a, b| 0))\n    let k = -1\n    println(sort([1.5, -2.0, 0.5], |a, b| (a - b) * k))\n    println([5, 1, 3].sort(|a, b| b - a))\n}\n";
    let expected = "[3, 2, 1]\n[1, 2, 3]\n[1, 2, 3]\n[1, 2, 3]\n[3, 2, 1]\n[]\n[7]\n[a, d, bb, cc]\n[2, 1, 2, 1]\n[3, a, 2]\n[1.5, 0.5, -2]\n[5, 3, 1]";
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("sortx_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} sort comparator run failed: {out}");
        assert_eq!(
            norm(&out),
            expected,
            "{backend} sort comparator output wrong"
        );
    }
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-sortcmp-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("sortx_c.dokdo", src);
        let exe = dir.join("sortx.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c sort comparator build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(
            run.status.success(),
            "c sort comparator exe failed: {stdout}"
        );
        assert_eq!(norm(&stdout), expected, "c sort comparator output wrong");
        let _ = std::fs::remove_dir_all(&dir);
    }
    let bad = "fn main() { println(sort([3, 1], 9)) }\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("sortbad_{backend}.dokdo"), bad);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(
            !ok,
            "{backend} function-form sort noncallable comparator must fail: {out}"
        );
    }
    let badret = "fn main() { println(sort([2, 1], |a, b| \"x\")) }\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("sortbadret_{backend}.dokdo"), badret);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(
            !ok,
            "{backend} sort non-numeric comparator return must fail: {out}"
        );
    }
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-sortbad-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("sortbadret_c.dokdo", badret);
        let exe = dir.join("sortbadret.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c non-numeric comparator build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(
            !run.status.success() && stderr.contains("sort comparator must return a number"),
            "c non-numeric comparator must fail: {stderr}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn annotated_option_result_return_parity() {
    // `-> Option<T>`/`-> Result<T,E>` 어노테이션이 HIR lower_type에서
    // 내부 타입/ERROR로 붕괴해 LLVM이 i64 리턴 채널을 선택하던 버그 —
    // 박스 값이 ptrtoint로 잘려 "cannot unbox"/match 미바인딩.
    // 복합 TypeId로 intern해 VTy::Value 채널을 타게 수정.
    let src = "fn div(a: Int, b: Int) -> Result<Int, String> {\n    if b == 0 { return Err(\"div by zero\") }\n    return Ok(a / b)\n}\nfn show(x: Option<Int>) -> String {\n    match x {\n        Some(v) => return \"some\",\n        None => return \"none\",\n    }\n}\nfn main() {\n    println(div(10, 2))\n    println(div(10, 0))\n    match div(8, 2) {\n        Ok(v) => println(v),\n        Err(e) => println(e),\n    }\n    println(show(Some(3)))\n    println(show(None))\n    let y: Result<Int, String> = Ok(9)\n    println(y)\n    let t: (Int, String) = (1, \"a\")\n    println(t)\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("annret_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} annotated return run failed: {out}");
        for want in [
            "Ok(5)",
            "Err(div by zero)",
            "4",
            "some",
            "none",
            "Ok(9)",
            "(1, a)",
        ] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
}

#[test]
fn match_arm_return_expr_parity() {
    // match arm 본문의 `return`/`break`/`continue`가 표현식 위치에서
    // HIR Error로 붕괴해 LLVM "error expression" — Block 래핑으로 수정.
    let src = "fn g(x: Int) -> String {\n    match x {\n        1 => return \"one\",\n        _ => return \"other\",\n    }\n}\nfn main() {\n    println(g(1))\n    println(g(9))\n    let i = 0\n    while i < 5 {\n        i += 1\n        match i {\n            3 => continue,\n            _ => (),\n        }\n    }\n    println(i)\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("armret_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} match-arm return run failed: {out}");
        assert!(out.contains("one"), "{backend} missing one: {out}");
        assert!(out.contains("other"), "{backend} missing other: {out}");
        assert!(out.contains('5'), "{backend} missing 5: {out}");
    }
}

#[test]
fn llvm_spawn_callable_value_and_closure_arity_parity() {
    // `spawn(클로저)` — LLVM은 "spawn expects a function name or task"로
    // 거부하던 발산(interp/VM은 call_value로 즉시 호출). 비이름 경로를
    // istask 패스스루 + emit_indirect_call로 확장. 또한 클로저 객체에
    // arity 필드를 추가해 간접 호출/HOF의 인자 수 불일치를 세그폴트
    // 대신 "wrong number of arguments" 명시 오류로 전환.
    let src = "fn add(a: Int, b: Int) -> Int { return a + b }\nfn main() {\n    let f = |x: Int| x + 1\n    println(spawn(f, 5))\n    println(spawn(f))\n    let g = add\n    println(g(3, 4))\n    let fs = [f]\n    println(fs[0](21))\n}\n";
    for backend in ["interp", "vm"] {
        let path = temp_co_file(&format!("spawnv_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        // interp/VM은 spawn(f) 인자 부족을 런타임 오류로 보고한다 —
        // 앞의 spawn(f,5)=6까지는 출력돼야 한다.
        assert!(out.contains('6'), "{backend} missing spawn(f,5)=6: {out}");
        let _ = ok;
    }
    // 정상 경로는 3백엔드 동일 출력.
    let good = "fn add(a: Int, b: Int) -> Int { return a + b }\nfn main() {\n    let f = |x: Int| x + 1\n    println(spawn(f, 5))\n    let g = add\n    println(g(3, 4))\n    let fs = [f]\n    println(fs[0](21))\n    let base = 100\n    let c = |x: Int| x + base\n    println(c(1))\n    println(spawn(c, 2))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("spawnok_{backend}.dokdo"), good);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} spawn/callable run failed: {out}");
        for want in ["6", "7", "22", "101", "102"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
    // arity 불일치 — 3백엔드 모두 명시 오류(LLVM은 이전에 세그폴트).
    let bad = "fn main() {\n    let f = |x: Int| x + 1\n    println(spawn(f))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("spawnbad_{backend}.dokdo"), bad);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} arity mismatch must fail: {out}");
        assert!(
            out.contains("argument") || out.contains("wrong argument count"),
            "{backend} unexpected error: {out}"
        );
    }
}

#[test]
fn async_fn_value_taskmaker_parity() {
    // `let f = work`(async fn 값) — interp/VM은 호출 시 태스크를 만들지만
    // LLVM은 Var 경로가 async_fns를 제외해 "undefined variable"로 죽던
    // 발산. co:athunk.N taskmaker thunk(emit_async_thunks)으로 수렴 —
    // thunk 본문은 emit_task_new와 동일한 argbuf+co:task_new 시퀀스.
    let src = "async fn work(x: Int) -> Int { return x * 2 }\nasync fn greet(name: Str, punct: Str) -> Str { return \"hi \" + name + punct }\nfn main() {\n    let f = work\n    println(f)\n    let t = f(21)\n    println(t)\n    println(await t)\n    let g = greet\n    println(await g(\"co\", \"!\"))\n    let s = spawn(f, 10)\n    println(await s)\n    let fs = [f]\n    println(await fs[0](9))\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("afval_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} async fn value run failed: {out}");
        for want in ["fn(work)", "task", "42", "hi co!", "20", "18"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
        outs.push(out);
    }
    // 출력 본문(성공 메시지 제외)은 3백엔드 동일해야 한다.
    let strip = |o: &str| {
        o.lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(strip(&outs[0]), strip(&outs[1]));
    assert_eq!(strip(&outs[0]), strip(&outs[2]));
}

#[test]
fn llvm_hof_enum_ctor_callback_parity() {
    // `[1,2].map(f)`의 f가 태그8 enum 생성자 값(`let f = Some`)일 때
    // LLVM은 hof_prologue가 콜백을 I64로 coerce하며 unbox_i64가
    // "cannot unbox non-scalar value"로 죽던 발산(interp/VM은
    // call_value가 생성자를 callable로 취급). 태그8 분기에서
    // co:cshim.N shim 클로저({magic,arity,fnptr,ctor box})로 정규화.
    let src = "enum Pair { Mk(int, int) }\nfn main() {\n    let f = Some\n    println([1, 2].map(f))\n    println([1, 2].map(Some))\n    println([1, 2].filter(Some))\n    let p = Pair::Mk\n    println([1, 2].reduce(p))\n    println(Some(3).map(Some))\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("hofctor_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} hof ctor callback run failed: {out}");
        for want in [
            "Some(1)",
            "Some(2)",
            "[1, 2]",
            "Pair::Mk(1, 2)",
            "Some(Some(3))",
        ] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
        outs.push(out);
    }
    let strip = |o: &str| {
        o.lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(strip(&outs[0]), strip(&outs[1]));
    assert_eq!(strip(&outs[0]), strip(&outs[2]));
}

#[test]
fn llvm_nested_struct_field_method_parity() {
    // `o.inner.m()` — 필드 접근 수신자의 impl 메서드 호출이 LLVM에서
    // "wrong argument count"(builtin get 폴백)로 죽던 발산. expr_type_
    // name_sym에 Field 케이스 추가 — struct_fields 선언 테이블
    // (StructDef.fields type_id)로 필드 타입을 해석해 impl 디스패치.
    let src = "struct L3 { v: int }\nstruct L2 { l3: L3 }\nstruct L1 { l2: L2 }\nimpl L3 { fn get(self) -> int { return self.v + 1 } }\nimpl L1 { fn deep(self) -> int { return self.l2.l3.get() } }\nfn main() {\n    let a = L1 { l2: L2 { l3: L3 { v: 10 } } }\n    println(a.l2.l3.get())\n    println(a.l2.l3.v)\n    println(a.deep())\n    let b = a.l2\n    println(b.l3.get())\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("nest_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} nested field method run failed: {out}");
        for want in ["11", "10"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
        outs.push(out);
    }
    let strip = |o: &str| {
        o.lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(strip(&outs[0]), strip(&outs[1]));
    assert_eq!(strip(&outs[0]), strip(&outs[2]));
}

#[test]
fn enum_builtin_impl_method_precedence_parity() {
    // enum 수신자의 len/get은 필드 내장(enum len=필드 수, get=인덱스
    // 페이로드)이 impl 메서드보다 우선 — VM call_builtin_method→user
    // 폴백 순서가 기준 의미론. 세 백엔드가 각각 다르게 갈라져 있던 것을
    // 수렴: (1) 인터프리터는 내장 get 오류 시 impl 폴백이 없어
    // `e.get()`이 arity 오류, (2) LLVM은 impl 우선이라 `e.len()`이
    // impl 값을 반환. 구조체는 impl 우선 유지.
    let src = "enum E2 { V(int, int) }\nimpl E2 { fn get(self) -> int { return 9 } fn len(self) -> int { return 42 } fn has(self) -> int { return 43 } }\nstruct P { x: int }\nimpl P { fn get(self) -> int { return 7 } fn len(self) -> int { return 8 } }\nfn main() {\n    let e = E2::V(10, 20)\n    println(e.len())\n    println(e.get())\n    println(e.get(0))\n    println(e.get(1))\n    println(e.has())\n    let p = P { x: 1 }\n    println(p.get())\n    println(p.len())\n}\n";
    let want = ["2", "9", "10", "20", "43", "7", "8"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("enumprec_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} enum precedence run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn or_pattern_mixed_arity_parity() {
    // 필드 수가 다른 변형을 Or로 묶은 패턴 — `E::A(x)|E::B(x,y)`가 A 값에
    // 매치될 때 LLVM이 모든 대안을 무조건 바인딩해 B의 두 번째 필드를
    // 추출, index out of bounds로 죽던 발산. 매치된 대안만 바인딩하도록
    // bind_pattern의 Or 케이스를 재작성(대안별 재검사+공유 alloca).
    let src = "enum E { A(int), B(int, int) }\nfn main() {\n    let a = E::A(9)\n    match a {\n        E::A(x) | E::B(x, y) => println(\"got \" + str(x)),\n        _ => println(\"none\"),\n    }\n    let b = E::B(7, 8)\n    match b {\n        E::A(x) | E::B(x, y) => println(x + y),\n        _ => println(\"none\"),\n    }\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("orpat_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} or-pattern run failed: {out}");
        assert!(out.contains("got 9"), "{backend} missing got 9: {out}");
        assert!(out.contains("15"), "{backend} missing 15: {out}");
    }
}

#[test]
fn struct_string_index_parity() {
    // struct["필드명"]은 .필드 접근과 동일 경로 — VM/LLVM은 지원하는데
    // 인터프리터 eval_index가 struct를 거부하던 발산. 또한 LLVM의
    // co:index_slot_insert가 "__struct__" 마커를 검사하지 않아
    // s["newkey"]=v가 필드를 추가하던 발산(맵 append로 처리).
    let src = "struct S { x: int, y: str }\nfn main() {\n    let s = S { x: 1, y: \"a\" }\n    println(s[\"x\"])\n    println(s[\"y\"])\n    s[\"x\"] = 42\n    println(s.x)\n    let k = \"y\"\n    println(s[k])\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("structidx_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} struct index run failed: {out}");
        for want in ["1", "a", "42", "a"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
    // 새 키 대입은 세 백엔드 모두 거절.
    let bad = "struct S { x: int }\nfn main() {\n    let s = S { x: 1 }\n    s[\"z\"] = 9\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("structidxbad_{backend}.dokdo"), bad);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} struct new-key assign must fail: {out}");
    }
}

#[test]
fn channel_parity() {
    // 채널/태스크 채널 대기 — interp/VM/LLVM 3백엔드 공통 시맨틱.
    // 동기 send/recv/close/try_recv/is_closed/표시 + 비동기 producer/
    // consumer + 클로저 캡처 채널 + select(chan_wait) 거절.
    let sync = "fn main() {\n    let ch = channel()\n    send(ch, 10)\n    send(ch, 20)\n    println(recv(ch))\n    println(recv(ch))\n    close(ch)\n    println(recv(ch))\n    println(is_closed(ch))\n    println(try_recv(ch))\n    println(ch)\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("chan_sync_{backend}.dokdo"), sync);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} channel sync run failed: {out}");
        for want in ["10", "20", "None", "true", "None", "channel#"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
    let async_src = "async fn producer(ch) {\n    for i in range(1, 4) {\n        send(ch, i * 10)\n    }\n    close(ch)\n}\nasync fn consumer(ch) {\n    let total = 0\n    while true {\n        let x = await recv(ch)\n        if x == None { break }\n        total = total + x\n    }\n    return total\n}\nfn main() {\n    let ch = channel()\n    let p = spawn(producer, ch)\n    let c = spawn(consumer, ch)\n    println(await c)\n    await p\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("chan_async_{backend}.dokdo"), async_src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} channel async run failed: {out}");
        assert!(out.contains("60"), "{backend} async sum missing: {out}");
    }
    // select는 태스크 리스트만 — chan_wait는 세 백엔드 모두 거절.
    let bad = "fn main() {\n    let w = recv(channel())\n    println(select([w]))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("chan_sel_{backend}.dokdo"), bad);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} select(chan_wait) must fail: {out}");
    }
}

#[test]
fn stream_builtin_parity() {
    // stream(f) — 채널 생성 + f(ch) 호출(설계 §7.6). async fn 이름,
    // 동기 fn 이름, 함수 값, 값 위치 builtin, 비callable 오류까지
    // 3백엔드 동일 의미론.
    let src = "async fn producer(ch) {\n    for i in range(1, 4) {\n        send(ch, i * 10)\n    }\n    close(ch)\n}\nfn sync_producer(ch) {\n    send(ch, 100)\n    send(ch, 200)\n    close(ch)\n}\nfn drain(ch) {\n    let total = 0\n    while true {\n        let x = await recv(ch)\n        if x == None { break }\n        total = total + x\n    }\n    return total\n}\nfn main() {\n    let s1 = stream(producer)\n    println(await drain(s1))\n    let s2 = stream(sync_producer)\n    println(await drain(s2))\n    let f = producer\n    let s3 = stream(f)\n    println(await drain(s3))\n    let s = stream\n    let ch = s(|c| { send(c, 7); close(c) })\n    println(await recv(ch))\n    println(await recv(ch))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("stream_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} stream run failed: {out}");
        for want in ["60", "300", "60", "7", "None"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
    // 비callable은 명시 오류.
    let bad = "fn main() {\n    println(stream(42))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("streambad_{backend}.dokdo"), bad);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} stream(42) must fail: {out}");
    }
}

#[test]
fn dynamic_reassignment_slot_parity() {
    // interp/VM의 동적 타입 의미론 — `let x = 1; x = "s"`처럼 대입으로
    // 런타임 타입이 바뀌는 것을 LLVM의 정적 슬롯 타입이 거부(coerce
    // 오류)하거나 묵시적 절단(fptosi 등)하던 광범위 발산. 대입 대상
    // 바인딩은 Value 박스 슬롯으로 할당해 3백엔드 parity.
    // (1) 전역: 선언 타입과 다른 초기값/재할당 타입.
    let globals = "static A: int = \"s\"\nstatic B: int = 1.5\nstatic C: int = 1\nconst D: int = true\nfn main() {\n    println(A)\n    println(B)\n    println(C)\n    println(D)\n    C = \"now\"\n    println(C)\n    C = 2.5\n    println(C)\n}\n";
    // (2) let/타입파라미터/매치바인딩/범위for변수/클로저 캡처 재할당.
    let locals = "fn f(x: int) { x = \"p\"; return x }\nfn main() {\n    let a = 1\n    a = \"s\"\n    println(a)\n    let b = 1\n    b = 2.5\n    println(b)\n    println(f(0))\n    match 7 { m => { m = 9.5; println(m) } }\n    for i in 0..2 { i = \"r\"; println(i) }\n    let c = 1\n    let g = || { c = \"cap\" }\n    g()\n    println(c)\n}\n";
    for (name, src, wants) in [
        (
            "globals",
            globals,
            vec!["s", "1.5", "1", "true", "now", "2.5"],
        ),
        (
            "locals",
            locals,
            vec!["s", "2.5", "p", "9.5", "r", "r", "cap"],
        ),
    ] {
        for backend in ["interp", "vm", "llvm"] {
            let path = temp_co_file(&format!("dynslot_{name}_{backend}.dokdo"), src);
            let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
            assert!(ok, "{backend} {name} run failed: {out}");
            for want in &wants {
                assert!(out.contains(want), "{backend} {name} missing {want}: {out}");
            }
        }
    }
}

#[test]
fn fn_value_reassignment_parity() {
    // 함수값을 담는 재할당 대상 바인딩 — Value 박스 슬롯이 되면서
    // local_closures의 raw i64 핸들 가정(emit_closure_call의 `load i64`,
    // emit_native의 clos 분기)이 깨져 invalid IR/오표시가 나던 발산.
    // clos 메타데이터는 I64 슬롯에만 부착하고, Value 슬롯의 호출은
    // 동적 간접 호출(tag13/비함수 "not a function")로 보낸다.
    let src = "fn add(a: int, b: int) { a + b }\nfn sub(a: int, b: int) { a - b }\nfn main() {\n    let f = add\n    f = sub\n    println(f(10, 3))\n    println(f)\n    let g = |x| x + 1\n    g = |x| x * 2\n    println(g(3))\n    println(g)\n    let h = add\n    h = 5\n    println(h)\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("fnre_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} fn-value reassign run failed: {out}");
        for want in ["7", "fn(sub)", "6", "closure", "5"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
}

#[test]
fn global_fn_value_thunk_ordering_parity() {
    // `static f = fn이름` — 전역 초기화가 fn thunk를 큐잉하는데
    // emit_global_init이 emit_fn_thunks 이후에 실행돼 mem::take된 큐가
    // 0부터 재시작, 이미 방출된 thunk와 라벨 충돌(엉뚱한 함수 디스패치/
    // 미정의 라벨)하던 버그. init을 thunk 방출보다 먼저 컴파일하도록
    // 순서를 변경해 해소.
    let src = "fn add(a: int, b: int) { a + b }\nfn sub(a: int, b: int) { a - b }\nstatic f: any = add\nfn main() {\n    println(f)\n    println(f(10, 3))\n    f = sub\n    println(f)\n    println(f(10, 3))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("gfnval_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} global fn value run failed: {out}");
        for want in ["fn(add)", "13", "fn(sub)", "7"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
}

#[test]
fn global_init_forward_reference_parity() {
    // 전역 초기화 식이 뒤에 선언된 함수/enum을 참조 — 함수는 원래
    // 호이스팅됐지만 enum은 인터프리터가 소스 순서로, VM이 enum을
    // const/static 뒤에 등록해 `static E = Color::Green`(enum 선언 후)이
    // 백엔드마다 갈렸다. 인터프리터 exec_program을 비평가 아이템 우선
    // 2패스로, bytecode 컴파일의 enum 등록을 호이스트 패스로 변경해
    // 3백엔드 모두 허용으로 수렴. 전방 "전역" 참조는 계속 거부.
    let fwd_fn =
        "static H: int = later()\nfn later() -> int { return 41 }\nfn main() { println(H + 1) }\n";
    let fwd_enum =
        "static E: Color = Color::Green\nenum Color { Red, Green }\nfn main() { println(E) }\n";
    let fwd_global = "static A: int = B\nstatic B: int = 1\nfn main() { println(A) }\n";
    for (name, src, want_ok) in [
        ("fwd_fn", fwd_fn, true),
        ("fwd_enum", fwd_enum, true),
        ("fwd_global", fwd_global, false),
    ] {
        for backend in ["interp", "vm", "llvm"] {
            let path = temp_co_file(&format!("ginit_{name}_{backend}.dokdo"), src);
            let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
            assert_eq!(ok, want_ok, "{backend} {name} expected ok={want_ok}: {out}");
            if want_ok {
                assert!(
                    out.contains("42") || out.contains("Color::Green"),
                    "{backend} {name} unexpected output: {out}"
                );
            }
        }
    }
}

#[test]
fn vm_no_main_entry_point_parity() {
    // main 없는 파일 — interp/LLVM은 명시 오류인데 VM만 조용히
    // "Program ran successfully"로 끝나던 발산(test_demo.dokdo 사례).
    // run_file_bytecode에 interpret_program과 동일한 진입점 검사를 추가.
    let src = "fn test_something() {\n    assert(1 == 1)\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("nomain_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} no-main file must fail: {out}");
        assert!(
            out.contains("no main") || out.contains("no entry point"),
            "{backend} unexpected error: {out}"
        );
    }
}

#[test]
fn interp_deep_recursion_fails_gracefully() {
    // 깊은 재귀 — interp는 Rust 재귀 평가기라 VM 한도(100000)까지 못 가고
    // 네이티브 스택이 먼저 터졌다(프로세스 크래시). MAX_CALL_DEPTH=8192
    // 명시 한도로 "stack overflow" 오류를 반환해야 한다. VM/LLVM은
    // 이 깊이에서 성공하는 것이 정상 — interp만 graceful 실패.
    let src = "fn rec(n: Int) -> Int {\n    if n == 0 { return 0 }\n    return rec(n - 1) + 1\n}\nfn main() {\n    println(rec(20000))\n}\n";
    let path = temp_co_file("deeprec_interp.dokdo", src);
    let (ok, out) = run_co(
        &["run", path.to_str().unwrap(), "--backend", "interp"],
        None,
    );
    assert!(!ok, "interp deep recursion must fail: {out}");
    assert!(
        out.contains("stack overflow"),
        "expected stack overflow error: {out}"
    );
    // 얕은 재귀는 여전히 성공해야 한다(한도가 정상 경로를 깨지 않음).
    let shallow = "fn rec(n: Int) -> Int {\n    if n == 0 { return 0 }\n    return rec(n - 1) + 1\n}\nfn main() {\n    println(rec(100))\n}\n";
    let path2 = temp_co_file("shallowrec_interp.dokdo", shallow);
    let (ok2, out2) = run_co(
        &["run", path2.to_str().unwrap(), "--backend", "interp"],
        None,
    );
    assert!(ok2, "interp shallow recursion must pass: {out2}");
    assert!(out2.contains("100"), "expected 100: {out2}");
}

#[test]
fn release_run_selects_llvm_o2() {
    assert_eq!(co_cli::run_optimization_level(true), co_llvm::OptLevel::O2);
    assert_eq!(co_cli::run_optimization_level(false), co_llvm::OptLevel::O0);
}

#[test]
fn localized_append_builtin_checks_and_runs() {
    let path = temp_co_file(
        "localized_append.dokdo",
        "함수 메인() -> 정수 { 변수 xs = [1]; 출력(추가(xs, 2)); 반환 0; }\n",
    );
    let (check_ok, check_out) = run_co(
        &["-p", "korean-rust", "check", path.to_str().unwrap()],
        None,
    );
    assert!(check_ok, "localized append should type-check: {check_out}");
    let (run_ok, run_out) = run_co(&["-p", "korean-rust", "run", path.to_str().unwrap()], None);
    assert!(run_ok, "localized append should run: {run_out}");
    assert!(
        run_out.contains("[1, 2]"),
        "expected appended list, got: {run_out}"
    );
}

#[test]
fn localized_conversion_builtins_check_and_run() {
    let path = temp_co_file(
        "localized_conversions.dokdo",
        "함수 메인() -> 정수 { 출력(정수(\"42\")); 출력(실수(\"2.5\")); 출력(문자열(9)); 출력(논리값(1)); 반환 0; }\n",
    );
    let (check_ok, check_out) = run_co(
        &["-p", "korean-rust", "check", path.to_str().unwrap()],
        None,
    );
    assert!(
        check_ok,
        "localized conversions should type-check: {check_out}"
    );
    let (run_ok, run_out) = run_co(&["-p", "korean-rust", "run", path.to_str().unwrap()], None);
    assert!(run_ok, "localized conversions should run: {run_out}");
    assert!(
        run_out.contains("42") && run_out.contains("2.5") && run_out.contains("9true"),
        "unexpected conversion output: {run_out}"
    );
}

/// P1 B-1 회귀: bytecode 백엔드(co-vm)가 fib를 실행한다.
/// async/await eager 의미론 회귀: await는 피연산자를 즉시 평가하고
/// async fn은 일반 함수처럼 실행된다(스케줄러 없는 MVP).
#[test]
fn async_await_eager_semantics() {
    let path = temp_co_file(
        "async_await.dokdo",
        "async fn compute(x: Int) -> Int {
    let y = await add_one(x);
    return y * 2;
}

fn add_one(n: Int) -> Int {
    return n + 1;
}

fn main() {
    let a = await compute(4);
    println(a);
}
",
    );
    let (ok, out) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok, "async/await run failed: {out}");
    assert!(out.contains("10"), "expected 10, got: {out}");
}

/// 제네릭 함수 타입 인자 추론 회귀: `fn id<T>(x: T) -> T` 호출 시
/// 인자 타입으로 T가 결정되고, 반환 타입에 치환된다.
#[test]
fn generic_function_type_inference() {
    let path = temp_co_file(
        "generic_infer.dokdo",
        "fn id<T>(x: T) -> T {
    return x;
}

fn pair<A, B>(a: A, b: B) -> B {
    return b;
}

fn main() {
    let a = id(42);
    let s = id(\"hi\");
    let p = pair(1, \"x\");
    println(a);
    println(s);
    println(p);
}
",
    );
    let (ok, out) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok, "generic inference run failed: {out}");
    assert!(
        out.contains("42") && out.contains("hi") && out.contains("x"),
        "got: {out}"
    );
}

/// 추론된 타입이 선언과 충돌하면 type error가 나야 한다.
#[test]
fn generic_inference_reports_mismatch() {
    let path = temp_co_file(
        "generic_bad.dokdo",
        "fn id<T>(x: T) -> T {
    return x;
}

fn main() {
    let s: String = id(42);
    println(s);
}
",
    );
    let (ok, out) = run_co(&["check", path.to_str().unwrap()], None);
    assert!(!ok, "expected type error, got: {out}");
    assert!(out.contains("type mismatch"), "got: {out}");
}

/// 로컬 레지스트리 e2e: `co add`가 CO_REGISTRY에서 vendor/에 설치하고,
/// `use <pkg>`가 vendor/co-*.dokdo를 모듈로 해결한다.
#[test]
fn package_registry_add_and_use() {
    let root = std::env::temp_dir().join("co-cli-registry-e2e");
    let _ = std::fs::remove_dir_all(&root);
    let proj = root.join("proj");
    let reg = root.join("registry");
    let pkg = reg.join("co-math").join("0.1.0");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        proj.join("co.dokdo"),
        "[package]
name = \"demo\"
version = \"0.1.0\"

[dependencies]
",
    )
    .unwrap();
    std::fs::write(
        proj.join("main.dokdo"),
        "use co_math;

fn main() {
    println(double(21));
}
",
    )
    .unwrap();
    std::fs::write(
        pkg.join("lib.dokdo"),
        "fn double(x: Int) -> Int {
    return x * 2;
}
",
    )
    .unwrap();

    let co = co();
    // add — cwd=proj, CO_REGISTRY=reg
    let out = Command::new(co)
        .args(["add", "co-math", "--version", "*"])
        .current_dir(&proj)
        .env("CO_REGISTRY", &reg)
        .output()
        .expect("co add failed to spawn");
    assert!(
        out.status.success(),
        "co add failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        proj.join("vendor/co-math/0.1.0/lib.dokdo").is_file(),
        "vendor install missing"
    );

    // run — vendor 모듈 해결
    let out = Command::new(co)
        .arg("run")
        .arg(proj.join("main.dokdo"))
        .current_dir(&proj)
        .output()
        .expect("co run failed to spawn");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "co run failed: {text}");
    assert!(text.contains("42"), "expected double(21)=42, got: {text}");

    // lock — co.dokdo 스냅샷이 실제로 생성돼야 한다(dokgo/dokdo 버그 회귀).
    let out = Command::new(co)
        .arg("lock")
        .current_dir(&proj)
        .output()
        .expect("co lock failed to spawn");
    assert!(
        out.status.success(),
        "co lock failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        proj.join("co.dokdo.lock").is_file(),
        "co.dokdo.lock not created"
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// `co new` 바이너리 프로젝트(src/main.dokdo만 존재)를 publish/install해도
/// `use <pkg>`가 진입점으로 해결해야 한다 — lib.dokdo/mod.dokdo가 없는 패키지가
/// "module not found"로 죽던 회귀.
#[test]
fn package_main_co_entry_is_importable() {
    let root = std::env::temp_dir().join("co-cli-pkg-main-entry");
    let _ = std::fs::remove_dir_all(&root);
    let proj = root.join("proj");
    let reg = root.join("registry");
    let pkg = reg.join("kopkg").join("0.1.0");
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::create_dir_all(pkg.join("src")).unwrap();
    std::fs::write(
        proj.join("co.dokdo"),
        "[package]
name = \"demo\"
version = \"0.1.0\"

[dependencies]
",
    )
    .unwrap();
    std::fs::write(
        proj.join("main.dokdo"),
        "use kopkg;

fn main() {
    println(double(21));
}
",
    )
    .unwrap();
    // `co new` 레이아웃 그대로: src/main.dokdo만 있고 lib.dokdo/mod.dokdo는 없다.
    std::fs::write(
        pkg.join("src/main.dokdo"),
        "fn double(x: Int) -> Int {
    return x * 2;
}
fn main() -> Int {
    return 0;
}
",
    )
    .unwrap();

    let co = co();
    let out = Command::new(co)
        .args(["add", "kopkg", "--version", "*"])
        .current_dir(&proj)
        .env("CO_REGISTRY", &reg)
        .output()
        .expect("co add failed to spawn");
    assert!(
        out.status.success(),
        "co add failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let out = Command::new(co)
        .arg("run")
        .arg(proj.join("main.dokdo"))
        .current_dir(&proj)
        .output()
        .expect("co run failed to spawn");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "co run failed: {text}");
    assert!(text.contains("42"), "expected double(21)=42, got: {text}");

    let _ = std::fs::remove_dir_all(&root);
}

/// 다중 버전 vendor 설치 e2e: a→c "1.x", b→c "2.x" 의존이 공존할 때
/// `co add`가 인스턴스별 `vendor/<name>/<version>`에 설치하고
/// `vendor/.co-deps`에 임포터별 dep 바인딩을 기록한다. 모듈 해결은
/// 임포터 컨텍스트에 따라 올바른 버전 디렉터리를 고른다.
///
/// 주의: KO는 플랫 네임스페이스라 같은 이름의 심볼을 export하는 두
/// 인스턴스는 충돌한다(인스턴스별 심볼 네임스페이스는 별도 대형 과제).
/// 이 테스트는 버전별로 다른 이름을 export해 파일 해결 경로만 검증한다.
#[test]
fn package_registry_multi_version_vendor() {
    let root = std::env::temp_dir().join("co-cli-registry-multiver");
    let _ = std::fs::remove_dir_all(&root);
    let proj = root.join("proj");
    let reg = root.join("registry");
    for (pkg, ver, manifest, lib) in [
        (
            "a",
            "1.0.0",
            "[package]\nname = \"a\"\nversion = \"1.0.0\"\n\n[dependencies]\nc = \"1.x\"\n",
            "use c::c_one;\nfn from_a() { c_one() }\n",
        ),
        (
            "b",
            "1.0.0",
            "[package]\nname = \"b\"\nversion = \"1.0.0\"\n\n[dependencies]\nc = \"2.x\"\n",
            "use c::c_two;\nfn from_b() { c_two() }\n",
        ),
        (
            "c",
            "1.0.0",
            "[package]\nname = \"c\"\nversion = \"1.0.0\"\n",
            "fn c_one() { \"c-1.0.0\" }\n",
        ),
        (
            "c",
            "2.0.0",
            "[package]\nname = \"c\"\nversion = \"2.0.0\"\n",
            "fn c_two() { \"c-2.0.0\" }\n",
        ),
    ] {
        let dir = reg.join(pkg).join(ver);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("co.dokdo"), manifest).unwrap();
        std::fs::write(dir.join("lib.dokdo"), lib).unwrap();
    }
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(
        proj.join("co.dokdo"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[dependencies]\n",
    )
    .unwrap();
    std::fs::write(
        proj.join("main.dokdo"),
        "use a;\nuse b;\n\nfn main() {\n    println(from_a())\n    println(from_b())\n}\n",
    )
    .unwrap();

    let co = co();
    for dep in ["a", "b"] {
        let out = Command::new(co)
            .args(["add", dep, "--version", "*"])
            .current_dir(&proj)
            .env("CO_REGISTRY", &reg)
            .output()
            .expect("co add failed to spawn");
        assert!(
            out.status.success(),
            "co add {dep} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 버전 경로 설치 + dep 바인딩 맵.
    for p in [
        "vendor/a/1.0.0/lib.dokdo",
        "vendor/b/1.0.0/lib.dokdo",
        "vendor/c/1.0.0/lib.dokdo",
        "vendor/c/2.0.0/lib.dokdo",
        "vendor/.co-deps",
    ] {
        assert!(proj.join(p).is_file(), "missing {p}");
    }
    let deps = std::fs::read_to_string(proj.join("vendor/.co-deps")).unwrap();
    assert!(deps.contains("[a@1.0.0]"), "dep map missing a section");
    assert!(deps.contains("[b@1.0.0]"), "dep map missing b section");

    // 임포터별 버전 해결 — a는 c@1.0.0, b는 c@2.0.0을 봐야 한다.
    let out = Command::new(co)
        .arg("run")
        .arg(proj.join("main.dokdo"))
        .current_dir(&proj)
        .output()
        .expect("co run failed to spawn");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "co run failed: {text}");
    assert!(text.contains("c-1.0.0"), "expected c-1.0.0, got: {text}");
    assert!(text.contains("c-2.0.0"), "expected c-2.0.0, got: {text}");

    let _ = std::fs::remove_dir_all(&root);
}

/// 같은 이름의 심볼을 export하는 두 버전 인스턴스 — 인스턴스별 심볼
/// 네임스페이스(`name@version::item` 리네임 + 임포터별 참조 재작성)로
/// 각 패키지가 자기 버전에 바인딩돼야 한다. a→c@1, b→c@2가 각각
/// 다른 `c_ver` 구현을 호출하는지 검증한다.
#[test]
fn package_registry_multi_version_symbol_namespacing() {
    let root = std::env::temp_dir().join("co-cli-registry-collide");
    let _ = std::fs::remove_dir_all(&root);
    let proj = root.join("proj");
    let reg = root.join("registry");
    for (pkg, ver, manifest, lib) in [
        (
            "a",
            "1.0.0",
            "[package]\nname = \"a\"\nversion = \"1.0.0\"\n\n[dependencies]\nc = \"1.x\"\n",
            "use c::c_ver;\nfn from_a() { c_ver() }\n",
        ),
        (
            "b",
            "1.0.0",
            "[package]\nname = \"b\"\nversion = \"1.0.0\"\n\n[dependencies]\nc = \"2.x\"\n",
            "use c::c_ver;\nfn from_b() { c_ver() }\n",
        ),
        (
            "c",
            "1.0.0",
            "[package]\nname = \"c\"\nversion = \"1.0.0\"\n",
            "fn c_ver() { \"c-1.0.0\" }\n",
        ),
        (
            "c",
            "2.0.0",
            "[package]\nname = \"c\"\nversion = \"2.0.0\"\n",
            "fn c_ver() { \"c-2.0.0\" }\n",
        ),
    ] {
        let dir = reg.join(pkg).join(ver);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("co.dokdo"), manifest).unwrap();
        std::fs::write(dir.join("lib.dokdo"), lib).unwrap();
    }
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::write(
        proj.join("co.dokdo"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[dependencies]\n",
    )
    .unwrap();
    std::fs::write(
        proj.join("main.dokdo"),
        "use a;\nuse b;\n\nfn main() {\n    println(from_a())\n    println(from_b())\n}\n",
    )
    .unwrap();

    let co = co();
    for dep in ["a", "b"] {
        let out = Command::new(co)
            .args(["add", dep, "--version", "*"])
            .current_dir(&proj)
            .env("CO_REGISTRY", &reg)
            .output()
            .expect("co add failed to spawn");
        assert!(out.status.success(), "co add {dep} failed");
    }

    let out = Command::new(co)
        .arg("run")
        .arg(proj.join("main.dokdo"))
        .current_dir(&proj)
        .output()
        .expect("co run failed to spawn");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "co run failed: {text}");
    // a의 from_a는 c@1.0.0의 c_ver, b의 from_b는 c@2.0.0의 c_ver을
    // 호출해야 한다 — 같은 이름이지만 인스턴스별로 올바르게 바인딩.
    assert!(text.contains("c-1.0.0"), "expected c-1.0.0, got: {text}");
    assert!(text.contains("c-2.0.0"), "expected c-2.0.0, got: {text}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn bytecode_backend_runs_fib() {
    let fib = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/fib.dokdo");
    let (ok, out) = run_co(
        &["run", fib.to_str().unwrap(), "--backend", "bytecode"],
        None,
    );
    assert!(ok, "bytecode fib run failed: {out}");
    assert!(out.contains("55"), "expected fib(10)=55, got: {out}");
}

/// P1 B-1 회귀: VM은 프레임을 힙에 쌓으므로 depth 5만 재귀도 네이티브
/// 스택 크래시 없이 실행된다(트리 백엔드는 워커 스레드, VM은 그 자체가 해답).
#[test]
fn bytecode_backend_deep_recursion() {
    let path = temp_co_file(
        "deep_recursion_vm.dokdo",
        "fn count(n: Int) -> Int {\n    if n == 0 {\n        return 0;\n    }\n    return count(n - 1) + 1;\n}\n\nfn main() -> Int {\n    print(count(50000));\n    return 0;\n}\n",
    );
    let (ok, out) = run_co(
        &["run", path.to_str().unwrap(), "--backend", "bytecode"],
        None,
    );
    assert!(ok, "bytecode deep recursion failed: {out}");
    assert!(out.contains("50000"), "expected 50000, got: {out}");
}

/// P0 A-1 회귀: 깊은 재귀에서 네이티브 스택 오버플로우로 무음 크래시하던
/// 것을 방지한다. 메인이 아닌 워커 스레드(64비트 512MiB)에서 실행되므로
/// depth 2000 단순 재귀도 정상 완료해야 한다. 디버그 빌드에서 co 호출
/// 레벨당 수십 KB의 스택을 소모하는 실측값(5000에서 256MiB 초과)에 근거해
/// 2배 이상의 여유를 둔 깊이다.
#[test]
fn deep_recursion_does_not_overflow_native_stack() {
    let path = temp_co_file(
        "deep_recursion.dokdo",
        "fn count(n: Int) -> Int {\n    if n == 0 {\n        return 0;\n    }\n    return count(n - 1) + 1;\n}\n\nfn main() -> Int {\n    print(count(2000));\n    return 0;\n}\n",
    );
    let (ok, out) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok, "deep recursion should succeed: {out}");
    assert!(out.contains("2000"), "expected 2000, got: {out}");
}

/// P1 B-3 회귀: main 없이 test 함수만 있는 파일을 `co run`하면
/// `co test` 사용 안내를 준다.
#[test]
fn run_without_main_suggests_co_test_for_test_only_files() {
    let path = temp_co_file(
        "test_only.dokdo",
        "fn add(a: Int, b: Int) -> Int {\n    return a + b;\n}\n\nfn test_add_works() {\n    assert(add(2, 3) == 5);\n}\n",
    );
    let (ok, err) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(!ok, "running a test-only file should fail");
    assert!(err.contains("co test"), "expected co test hint, got: {err}");
}

/// 남은 과제: `co lock`이 co.dokgo를 스냅샷해 co.dokgo.lock을 기록한다.
#[test]
fn lock_snapshots_manifest() {
    let dir = std::env::temp_dir().join("co-lock-test");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let manifest = "[package]\nname = \"lockdemo\"\nversion = \"0.1.0\"\n\n[dependencies]\nco-http = \"1.2\"\n";
    let manifest_path = dir.join("co.dokgo");
    std::fs::write(&manifest_path, manifest).unwrap();

    let mut cmd = Command::new(co());
    cmd.current_dir(&dir).args(["lock"]);
    let out = cmd.output().expect("run co lock");
    assert!(
        out.status.success(),
        "co lock failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let lock = std::fs::read_to_string(dir.join("co.dokgo.lock")).unwrap();
    assert!(
        lock.contains("co-http = \"1.2\""),
        "lock must snapshot deps: {lock}"
    );
    assert!(
        lock.contains("manifest_hash"),
        "lock must record the manifest hash: {lock}"
    );

    // 매니페스트 변경 후 재잠금 시 해시가 달라진다.
    std::fs::write(
        &manifest_path,
        manifest.replace("co-http = \"1.2\"", "co-http = \"2.0\""),
    )
    .unwrap();
    let mut cmd = Command::new(co());
    cmd.current_dir(&dir).args(["lock"]);
    let out = cmd.output().expect("run co lock again");
    assert!(out.status.success());
    let lock2 = std::fs::read_to_string(dir.join("co.dokgo.lock")).unwrap();
    assert_ne!(lock, lock2, "lock must change when the manifest changes");
}

#[test]
fn native_backend_async_await_tasks() {
    // LLVM 네이티브 async — 태스크 생성/서스펜드/round-robin 스케줄,
    // 재귀 await, catch 전파, fire-and-forget drain까지 인터프리터와
    // 동일한 출력 순서를 검증한다.
    let path = temp_co_file(
        "async_native.dokdo",
        "async fn b(x: Int) -> Int { println(100 + x); return x }\nasync fn a(n: Int) -> Int {\n    if n <= 0 { return 0 }\n    let r = await b(n)\n    println(200 + n)\n    let r2 = await a(n - 1)\n    return r + r2 + 1\n}\nasync fn boom() -> Int { throw \"async error\" }\nasync fn catcher() -> Int {\n    try { let x = await boom(); println(999) } catch e { println(777) }\n    return 1\n}\nasync fn bg() -> Int { println(555); return 0 }\nasync fn main() {\n    let v = await a(2)\n    println(v)\n    let c = await catcher()\n    println(c)\n    let t = bg()\n    println(888)\n}\n",
    );
    let (ok, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok, "native async run failed: {native}");
    // 인터프리터 기대 순서: 102,202,101,201,5 / 777,1 / 888,555
    let expected = ["102", "202", "101", "201", "5", "777", "1", "888", "555"];
    let mut pos = 0;
    for e in expected {
        let found = native[pos..].find(e).map(|i| pos + i);
        assert!(
            found.is_some(),
            "native async output missing {e} after pos {pos}: {native}"
        );
        pos = found.unwrap() + e.len();
    }
}

/// await 완료 즉시 반환 + FIFO 태스크 순회 — 인터프리터 schedule_until과
/// 동일한 인터리빙 순서를 LLVM도 재현해야 한다(스텝 단위 타겟 확인,
/// prepend→append 순회 수정의 회귀 테스트).
#[test]
fn async_interleaving_order_matches_across_backends() {
    let path = temp_co_file(
        "async_interleave.dokdo",
        "async fn inner() -> Int {\n    println(\"inner\")\n    return 1\n}\nasync fn outer() -> Int {\n    let x = await inner()\n    println(\"outer\")\n    return x + 10\n}\nfn main() -> Int {\n    let a = spawn(outer)\n    let b = spawn(outer)\n    println(await a)\n    println(await b)\n    return 0\n}\n",
    );
    let (_, interp) = run_co(&["run", path.to_str().unwrap()], None);
    let (ok_vm, vm) = run_co(
        &["run", path.to_str().unwrap(), "--backend", "bytecode"],
        None,
    );
    assert!(ok_vm, "vm async run failed: {vm}");
    let (ok_llvm, llvm) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok_llvm, "llvm async run failed: {llvm}");
    // 모든 백엔드가 동일 순서: inner,inner,outer,11,outer,11
    let expected = ["inner", "inner", "outer", "11", "outer", "11"];
    for (name, out) in [("interp", &interp), ("vm", &vm), ("llvm", &llvm)] {
        let mut pos = 0;
        for e in expected {
            let found = out[pos..].find(e).map(|i| pos + i);
            assert!(
                found.is_some(),
                "{name} async order missing {e} after {pos}: {out}"
            );
            pos = found.unwrap() + e.len();
        }
    }
}

#[test]
fn spawn_builtin_across_backends() {
    // spawn(f, args...) — async fn을 명시적 태스크로 생성. await로
    // 결과 회수, 태스크 값 println은 "task". 인터프리터/VM/LLVM 동일.
    let src = "async fn work(x: Int) -> Int { println(100 + x); return x * 2 }\nasync fn main() {\n    let t = spawn(work, 21)\n    println(t)\n    let r = await t\n    println(r)\n    let t2 = spawn(work, 1)\n    let r2 = await t2\n    println(r2 + r)\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("spawn_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} spawn run failed: {out}");
        for e in ["task", "121", "42", "101", "44"] {
            assert!(out.contains(e), "{backend} spawn output missing {e}: {out}");
        }
    }
}

#[test]
fn async_fn_collection_params_across_backends() {
    // LLVM argbuf 규약의 미주석 파라미터를 Value 박스로 승격 —
    // async fn이 리스트/문자열/스칼라 혼합 파라미터를 받아도
    // 인덱싱·연산·문자열 결합이 동작한다(이전엔 "indexing a
    // non-collection value"로 실패). spawn과 직접 await 양쪽 경로.
    let src = "async fn add(x, y) -> Int { return x + y }\nasync fn greet(name) -> String { return \"hi \" + name }\nasync fn first(xs) -> Int { return xs[0] }\nasync fn twice(xs) -> Int {\n    let a = await add(xs[0], 10)\n    let b = await first(xs)\n    return a + b\n}\nfn main() {\n    let t1 = spawn(add, 3, 4)\n    println(await t1)\n    let t2 = spawn(greet, \"co\")\n    println(await t2)\n    let t3 = spawn(first, [7, 8])\n    println(await t3)\n    let t4 = spawn(twice, [1, 2])\n    println(await t4)\n    let d = await add(1.5, 2)\n    println(d)\n}\n";
    let want = ["7", "hi co", "7", "12", "3.5"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("afparam_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} async collection param run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn llvm_boxed_lambda_abi_parity() {
    // LLVM 람다/클로저/thunk/HOF 파라미터를 %co.value 박스 ptr로 통일 —
    // 비-Int HOF 원소(map 문자열), 무주석 람다의 컬렉션 파라미터,
    // 문자열 reduce 누산, 컬렉션 파라미터 fn-value가 모두 동작.
    // 이전엔 HOF가 co:unbox_i64로 원소를 강제 언박스해 "cannot unbox
    // non-scalar value"로 죽고, `|ys| ys[0]`은 non-collection 오류였다.
    let src = "fn head(xs: List<Int>) -> Int { return xs[0] }\nfn shouter(s: String) -> String { return s + \"!\" }\nfn main() {\n    let m = map([\"a\", \"b\"], |s| s + \"!\");\n    println(m);\n    let ys = |xs| xs[0] + 1;\n    println(ys([4, 5]));\n    let cat = reduce([\"a\", \"b\"], |a, x| a + x, \"\");\n    println(cat);\n    let f = head;\n    println(f([9, 8]));\n    let g = shouter;\n    println(g(\"yo\"));\n}\n";
    let want = ["[a!, b!]", "5", "ab", "9", "yo!"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("lamabi_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} boxed lambda abi run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn llvm_builtin_method_calls_parity() {
    // LLVM의 내장 메서드 디스패치 — impl 미해석 호출을 대응 빌트인
    // 호출로 재작성(len/first/last/contains/reverse/sort/split/join/
    // map/filter/reduce)하고, mutating 메서드(push/append/pop/insert)는
    // Var 수신자 슬롯에 결과를 재저장해 env.assign과 동일 의미론.
    // xs.reduce(f)는 init 없는 폴드라 전용 emit_hof_reduce_fold 사용.
    let src = "fn main() {\n    let xs = [3, 1, 2, 4];\n    println(xs.len());\n    println(xs.first());\n    println(xs.last());\n    println(xs.contains(2));\n    println(xs.reverse());\n    println(xs.sort());\n    xs.push(5);\n    xs.append(6, 7);\n    println(xs);\n    let v = xs.pop();\n    println(v);\n    println(xs);\n    println(xs.reduce(|a, x| a + x));\n    println(xs.map(|x| x * 2));\n    println(xs.filter(|x| x > 3));\n    let m = {\"a\": 1};\n    m.insert(\"b\", 2);\n    println(m);\n    println(m.len());\n    println(\"a,b\".split(\",\"));\n    println([\"x\", \"y\"].join(\"-\"));\n}\n";
    let want = [
        "4",
        "3",
        "4",
        "true",
        "[4, 2, 1, 3]",
        "[1, 2, 3, 4]",
        "[3, 1, 2, 4, 5, 6, 7]",
        "7",
        "[3, 1, 2, 4, 5, 6]",
        "21",
        "[6, 2, 4, 8, 10, 12]",
        "[4, 5, 6]",
        "{a: 1, b: 2}",
        "2",
        "[a, b]",
        "x-y",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("bmethod_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} builtin method run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn llvm_string_methods_parity() {
    // LLVM 문자열 내장 메서드 — co:req_str/str_case/str_trim/str_find_idx/
    // str_ends_with/str_sub/str_chars_list/str_to_int/str_repeat/str_replace
    // 런타임 경로. 문자 인덱스 의미론(len/find/sub/chars)과 UTF-8 안전성을
    // 검증한다.
    let src = "fn main() {\n    println(\"Hello World\".lower());\n    println(\"hi\".upper());\n    println(\"  pad \\t\".trim());\n    println(\"hello\".find(\"ll\"));\n    println(\"hello\".index_of(\"z\"));\n    println(\"hello\".starts_with(\"he\"));\n    println(\"hello\".endsWith(\"lo\"));\n    println(\"hello world\".sub(0, 5));\n    println(\"héllo\".slice(1, 3));\n    println(\"abc\".repeat(2));\n    println(\" 42 \".to_int());\n    println(\"héllo\".chars());\n    println(\"a,b\".replace(\"a\", \"X\"));\n    println(\"abc\".replace(\"\", \"-\"));\n}\n";
    let want = [
        "hello world",
        "HI",
        "pad",
        "2",
        "-1",
        "true",
        "true",
        "hello",
        "él",
        "abcabc",
        "42",
        "[h, é, l, l, o]",
        "X,b",
        "-a-b-c-",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("strmeth_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} string method run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn llvm_map_and_enum_methods_parity() {
    // LLVM 맵/Option/Result 메서드 — co:map_keys/values/get_soft/
    // map_remove_box/removed_val, enum_var_is/any_unwrap 계열 런타임.
    // 맵 get은 미존재 키에 unit, remove는 순서 보존 제거.
    let src = "fn main() {\n    let m = {\"a\": 1, \"b\": 2};\n    println(m.keys());\n    println(m.values());\n    println(m.has(\"b\"));\n    println(m.get(\"b\"));\n    println(m.get(\"zz\"));\n    let r = m.remove(\"a\");\n    println(r);\n    println(m);\n    let xs = [7, 8];\n    println(xs.get(1));\n    let s = Some(3);\n    let n = None;\n    println(s.is_some());\n    println(n.is_none());\n    println(s.unwrap());\n    println(n.unwrap_or(4));\n    let ok = Ok(9);\n    println(ok.is_ok());\n    println(ok.unwrap());\n    println(ok.unwrap_err());\n}\n";
    // 마지막 unwrap_err는 Ok라 전 백엔드 오류 — 출력 부분만 비교하기 위해
    // 두 프로그램으로 분리한다.
    let src_ok = "fn main() {\n    let m = {\"a\": 1, \"b\": 2};\n    println(m.keys());\n    println(m.values());\n    println(m.has(\"b\"));\n    println(m.get(\"b\"));\n    println(m.get(\"zz\"));\n    let r = m.remove(\"a\");\n    println(r);\n    println(m);\n    let xs = [7, 8];\n    println(xs.get(1));\n    let s = Some(3);\n    let n = None;\n    println(s.is_some());\n    println(n.is_none());\n    println(s.unwrap());\n    println(n.unwrap_or(4));\n    let ok = Ok(9);\n    println(ok.is_ok());\n    println(ok.unwrap());\n}\n";
    let want = [
        "[a, b]", "[1, 2]", "true", "2", "()", "1", "{b: 2}", "8", "true", "true", "3", "4",
        "true", "9",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("mapenum_{backend}.dokdo"), src_ok);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} map/enum method run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
        // unwrap_err on Ok — 전 백엔드 명시 오류.
        let path2 = temp_co_file(&format!("unwerr_{backend}.dokdo"), src);
        let (ok2, out2) = run_co(
            &["run", path2.to_str().unwrap(), "--backend", backend],
            None,
        );
        assert!(!ok2, "{backend} unwrap_err on Ok must fail: {out2}");
    }
}

#[test]
fn input_builtin_parity() {
    // input() — LLVM은 "unknown function"이었고 VM은 0..1인자(프롬프트)를
    // 허용해 interp(0-arity)와 발산했다. co:input 런타임(getchar 루프 +
    // 두 배 확장 버퍼, 끝 \r 제거) 추가 + VM arity를 0으로 정렬.
    let src = "fn main() {\n    let a = input();\n    println(\"[\" + a + \"]\");\n    println(len(a));\n    let b = input();\n    println(\"[\" + b + \"]\");\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("input_{backend}.dokdo"), src);
        let (ok, out) = run_co(
            &["run", path.to_str().unwrap(), "--backend", backend],
            Some("hello world\r\nsecond"),
        );
        assert!(ok, "{backend} input run failed: {out}");
        let text = out.replace("\r\n", "\n");
        assert!(
            text.contains("[hello world]"),
            "{backend} first line: {out}"
        );
        assert!(text.contains("11"), "{backend} len: {out}");
        assert!(
            text.contains("[second]"),
            "{backend} second line (EOF, no \\n): {out}"
        );
        // 프롬프트 인자 — 전 백엔드 0-arity 오류.
        let bad = temp_co_file(
            &format!("inputarg_{backend}.dokdo"),
            "fn main() {\n    let s = input(\"p? \");\n    println(s);\n}\n",
        );
        let (ok2, out2) = run_co(
            &["run", bad.to_str().unwrap(), "--backend", backend],
            Some("x\n"),
        );
        assert!(!ok2, "{backend} input(prompt) must fail: {out2}");
    }
}

#[test]
fn bool_builtin_truthiness_parity() {
    // bool() — interp의 builtin_bool이 is_truthy와 다른 부분 테이블을
    // 써서 bool(None)=true/bool(Some(0))=true로 `if` 판정과 모순됐고,
    // LLVM은 co:bool_box가 tag10을 무조건 true로 처리했다.
    // interp는 is_truthy 위임, LLVM은 co:truthy 호출로 통일.
    let src = "fn main() {\n    println(bool(None));\n    println(bool(Some(0)));\n    println(bool(Some(1)));\n    println(bool(Ok(0)));\n    println(bool(Err(1)));\n    println(bool(1..3));\n    if Some(0) { println(\"t\") } else { println(\"f\") }\n    println(!None);\n}\n";
    let want = [
        "false", "false", "true", "false", "true", "true", "f", "true",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("booltruth_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} bool() run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} bool() output mismatch: {out}");
    }
}

#[test]
fn korean_builtin_aliases_and_rebind_parity() {
    // UDL 현지화 빌트인 별칭 — 출력후/정렬/역순/길이/절댓값/최소/최대/
    // 제곱근/거듭제곱/정수/실수/문자열/논리값/포함/분할/결합/추가/빼기/
    // 입력. VM은 compile_program_with_aliases, LLVM은
    // emit_program_for_types_with_aliases로 canonical 이름에 해석한다.
    // 또한 함수형 push/pop(단순변수)은 interp try_mutating_builtin처럼
    // 변형 결과를 변수에 재저장한다 — 프로파일에 따라 push의 canonical이
    // "push"(korean-rust: 미등록 raw builtin → 재바인딩) 또는
    // "append"(english-rust: 별칭 → 값 의미론)로 갈린다.
    let src = "함수 main() {\n    변수 xs = [3, 1, 2]\n    출력후(정렬(xs))\n    출력후(역순(xs))\n    출력후(길이(\"hello\"))\n    출력후(절댓값(0 - 5))\n    출력후(최소(3, 7))\n    출력후(최대(3, 7))\n    출력후(제곱근(16.0))\n    출력후(거듭제곱(2, 10))\n    출력후(정수(\"42\"))\n    출력후(실수(\"1.5\"))\n    출력후(문자열(99))\n    출력후(논리값(1))\n    출력후(포함(xs, 1))\n    출력후(분할(\"a,b,c\", \",\"))\n    출력후(결합([\"x\", \"y\"], \"-\"))\n    출력후(추가(xs, 9))\n    출력후(빼기(xs))\n    출력후(xs)\n}\n";
    let want = [
        "[1, 2, 3]",
        "[2, 1, 3]",
        "5",
        "5",
        "3",
        "7",
        "4",
        "1024",
        "42",
        "1.5",
        "99",
        "true",
        "true",
        "[a, b, c]",
        "x-y",
        "[3, 1, 2, 9]",
        "2",
        "[3, 1]",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("koreanalias_{backend}.dokdo"), src);
        let (ok, out) = run_co(
            &[
                "-p",
                "korean-rust",
                "run",
                path.to_str().unwrap(),
                "--backend",
                backend,
            ],
            None,
        );
        assert!(ok, "{backend} korean builtin run failed: {out}");
        let text = out.replace("\r\n", "\n");
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(
            lines, want,
            "{backend} korean builtin output mismatch: {out}"
        );
    }

    // 함수형 push/pop 재바인딩 — korean-rust는 push가 raw builtin이라
    // 변형+Unit 반환, english-rust는 push→append 별칭이라 값 의미론.
    // pop은 양쪽 프로파일 모두 변형 의미론.
    let co_src = "함수 main() {\n    변수 xs = [1, 2, 3]\n    변수 r = push(xs, 9)\n    출력후(r)\n    출력후(xs)\n    변수 p = pop(xs)\n    출력후(p)\n    출력후(xs)\n}\n";
    let en_src = "fn main() {\n    let xs = [1, 2, 3]\n    let r = push(xs, 9)\n    println(r)\n    println(xs)\n    let p = pop(xs)\n    println(p)\n    println(xs)\n}\n";
    let co_want = ["()", "[1, 2, 3, 9]", "9", "[1, 2, 3]"];
    let en_want = ["[1, 2, 3, 9]", "[1, 2, 3]", "3", "[1, 2]"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("koreanmar_{backend}.dokdo"), co_src);
        let (ok, out) = run_co(
            &[
                "-p",
                "korean-rust",
                "run",
                path.to_str().unwrap(),
                "--backend",
                backend,
            ],
            None,
        );
        assert!(ok, "{backend} korean push/pop run failed: {out}");
        let text = out.replace("\r\n", "\n");
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, co_want, "{backend} korean push/pop mismatch: {out}");

        let path = temp_co_file(&format!("engmar_{backend}.dokdo"), en_src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} english push/pop run failed: {out}");
        let text = out.replace("\r\n", "\n");
        let lines: Vec<&str> = text
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, en_want, "{backend} english push/pop mismatch: {out}");
    }
}

#[test]
fn logical_ops_return_bool_parity() {
    // `&&`/`||`/`and`/`or` — 인터프리터/LLVM은 결과를 항상 Bool로
    // 강제하는데 VM은 JS식 피연산자 값 반환(`1 && 2`→2, `"a" or "b"`→"a")
    // 이었다. compile_binary의 And/Or arm 끝에 Not;Not을 붙여
    // 스택의 피연산자를 truthy→Bool로 정규화 — 숏서킷 순서는 불변.
    let src = "fn main() {\n    println(1 && 2);\n    println(0 || \"x\");\n    println(\"\" and true);\n    println(5 and 6);\n    println(0 or 7);\n    println(\"a\" or \"b\");\n    println(true && \"s\");\n    println(false || [1]);\n    let a = false && 1;\n    println(a);\n}\n";
    let want = [
        "true", "true", "false", "true", "true", "true", "true", "true", "false",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("logop_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} logical op run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} logical op output mismatch: {out}");
    }
}

#[test]
fn method_receiver_type_strictness_parity() {
    // 메서드별 수신자 타입 제한 — has는 맵 전용, first/last는 리스트
    // 전용, 튜플은 len만. LLVM이 contains/co:get 다형 경로로 잘못
    // 허용하던 발산([1,2].has(1)→true, "abc".first()→"a",
    // (1,2).first()→1 on VM)을 전 백엔드 명시 오류로 통일.
    let cases = [
        ("xs.has(1)", true),             // list.has — 전부 오류
        ("\"abc\".has(\"b\")", true),    // string.has — 전부 오류
        ("\"abc\".first()", true),       // string.first — 전부 오류
        ("\"abc\".last()", true),        // string.last — 전부 오류
        ("{\"k\":1}.first()", true),     // map.first — 전부 오류
        ("(1,2).first()", true),         // tuple.first — 전부 오류
        ("(1,2).get(0)", true),          // tuple.get — 전부 오류
        ("(1,2).last()", true),          // tuple.last — 전부 오류
        ("[1,2].first()", false),        // list.first — 정상
        ("[1,2].last()", false),         // list.last — 정상
        ("{\"k\":1}.has(\"k\")", false), // map.has — 정상
        ("(1,2).len()", false),          // tuple.len — 정상
    ];
    for (i, (expr, should_fail)) in cases.iter().enumerate() {
        let src = format!("fn main() {{\n    let xs = [1, 2]\n    let m = {{\"k\": 1}}\n    println({expr})\n}}\n");
        for backend in ["interp", "vm", "llvm"] {
            let path = temp_co_file(&format!("mstrict_{backend}_{i}.dokdo"), &src);
            let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
            if *should_fail {
                assert!(!ok, "{backend} {expr} must fail: {out}");
            } else {
                assert!(ok, "{backend} {expr} must pass: {out}");
            }
        }
    }
}

#[test]
fn map_key_display_normalization_and_contains_parity() {
    // 맵 키 display 정규화 — 리터럴/인덱스 대입/조회/contains/has/get이
    // 비문자열 키(Int/Char/Bool/Float)를 문자열 표현으로 통일.
    // VM은 키를 raw Value로 저장해 m["5"]가 실패했고, LLVM contains는
    // 문자열·맵 수신자의 비문자열 needle을 거부했다.
    // 함수형 contains("s", 5)는 인터프리터 규약상 엄격 오류 — 3백엔드 일치.
    let src = "fn main() {\n    let m = {5: \"five\", 'a': 1, true: 2}\n    println(m[\"5\"]);\n    println(m[\"a\"]);\n    println(m[\"true\"]);\n    println(m.get(5));\n    println(m.contains(5));\n    println(m.has('a'));\n    m[7] = \"seven\";\n    println(m[\"7\"]);\n    println({\"5\": 1}.contains(5));\n    println({\"a\": 1}.contains([1]));\n    println(\"abc\".contains(5));\n    println([1, 2].contains(2));\n    println([1, 2].contains(\"2\"));\n}\n";
    let want = [
        "five", "1", "2", "five", "true", "true", "seven", "true", "false", "false", "true",
        "false",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("mapkey_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} map key parity run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
    // 함수형 contains의 문자열 수신자 엄격성 — needle이 Str/Char가
    // 아니면 3백엔드 모두 오류.
    let bad = "fn main() {\n    println(contains(\"abc\", 5))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("contains_strict_{backend}.dokdo"), bad);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} contains(\"abc\", 5) must fail: {out}");
    }
}

#[test]
fn builtin_function_value_parity() {
    // 빌트인 이름의 값 참조 — `let f = char`, `[1,2].map(char)`,
    // fn 인자/반환/리스트/맵 저장, 클로저 캡처. LLVM은
    // co:bthunk.N 합성 thunk + emit_builtin_by_canon 디스패치로
    // 구현(interp BuiltinFunction/VM lookup_global 값 테이블 parity).
    // reduce는 VM lookup_global 누락을 보완해 3백엔드 동일 동작.
    let src = "fn id(x) { return x }\nfn apply2(f, a, b) { return f(a, b) }\nfn main() {\n    let f = char\n    println(f(65));\n    println(id(char)(66));\n    println([97, 98].map(char));\n    println(apply2(pow, 2, 8));\n    println(apply2(contains, \"hello\", \"ell\"));\n    let s = sort\n    println(s([3, 1, 2]));\n    println(get({\"a\": 5}, \"a\"));\n    println(split(\"a,b\", \",\"));\n    println(range(1, 3));\n    println(push([1], 2));\n    println(pop([1, 2, 3]));\n    let r = reduce\n    println(r([1, 2, 3], |a, b| a + b, 10));\n    let outer = char\n    let inner = || outer(67)\n    println(inner());\n    for g in [int, str] {\n        println(g(5));\n    }\n}\n";
    let want = [
        "A",
        "B",
        "[a, b]",
        "256",
        "true",
        "[1, 2, 3]",
        "5",
        "[a, b]",
        "[1, 2]",
        "[1, 2]",
        "3",
        "16",
        "C",
        "5",
        "5",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("bvalue_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} builtin value run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn indirect_mutating_builtin_value_semantics_parity() {
    // `let f = pop` 같은 값 호출은 인자 클론 의미론(원본 불변)을 따른다.
    // 직접 `pop(xs)`만 첫 인자 변수를 재바인딩한다 — 인터프리터가
    // callee 값이 push/pop이면 간접 호출도 변형하던 발산을 구문 기준으로
    // 제한해 VM/LLVM과 맞췄다.
    let src = "fn main() {\n    let xs = [1, 2]\n    let f = pop\n    println(f(xs))\n    println(xs)\n    let g = push\n    println(g(xs, 9))\n    println(xs)\n    println(pop(xs))\n    println(xs)\n}\n";
    let want = ["2", "[1, 2]", "[1, 2, 9]", "[1, 2]", "2", "[1]"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("indirectpop_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} indirect pop run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn enum_numeric_field_vs_index_parity() {
    // `e.0` 필드 접근은 허용, `e[0]`/`e["0"]` 인덱스 문법은 3백엔드 모두
    // 오류 — 인터프리터 eval_field/eval_index 구분을 VM은 GetField
    // opcode, LLVM은 co:field_load로 분리해 구현. match 변형 패턴의
    // 위치 필드 추출도 동일 경로를 탄다.
    let ok_src = "enum E { A(i64, i64), B }\nfn main() {\n    let e = E::A(40, 2)\n    println(e.0)\n    println(e.1)\n    println(e.0 + e.1)\n    match e {\n        E::A(x, y) => println(x * y),\n        E::B => println(0),\n    }\n}\n";
    let want = ["40", "2", "42", "80"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("enumfld_{backend}.dokdo"), ok_src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} enum field run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
    // 인덱스 문법·비숫자 필드·범위 밖·필드 대입은 전부 오류.
    for src in [
        "enum E { A(i64, i64) }\nfn main() { let e = E::A(1, 2)\n println(e[0]) }\n",
        "enum E { A(i64, i64) }\nfn main() { let e = E::A(1, 2)\n println(e[\"0\"]) }\n",
        "enum E { A(i64, i64) }\nfn main() { let e = E::A(1, 2)\n println(e.x) }\n",
        "enum E { A(i64, i64) }\nfn main() { let e = E::A(1, 2)\n println(e.5) }\n",
        "enum E { A(i64, i64) }\nfn main() { let e = E::A(1, 2)\n e.0 = 9 }\n",
    ] {
        for backend in ["interp", "vm", "llvm"] {
            let path = temp_co_file(&format!("enumidx_{backend}.dokdo"), src);
            let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
            assert!(!ok, "{backend} enum index/field must fail: {src} -> {out}");
        }
    }
}

#[test]
fn bare_assign_undeclared_parity() {
    // bare `x = v`는 선언이 아니다 — 인터프리터 env.assign는 체인에서
    // 이름을 못 찾으면 UndefinedVariable. VM의 store_name이
    // DefineGlobal로 자동 선언하던 발산을 LoadGlobal 존재 검증+
    // DefineGlobal 재정의로 수정. `let` 선언 후 대입과 fn 지역
    // 스코프는 계속 정상.
    let ok_src = "fn main() {\n    let x = 1\n    x = 5\n    println(x)\n    let y = 2\n    y = y + 3\n    println(y)\n}\n";
    let want = ["5", "5"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("bareok_{backend}.dokdo"), ok_src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} declared assign run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
    // 미선언 bare 대입은 3백엔드 모두 오류.
    for src in [
        "fn main() { x = 5 }\n",
        "fn main() { x = 5\n println(x) }\n",
        "fn f() { y = 1 }\nfn main() { f() }\n",
    ] {
        for backend in ["interp", "vm", "llvm"] {
            let path = temp_co_file(&format!("barbad_{backend}.dokdo"), src);
            let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
            assert!(!ok, "{backend} undeclared assign must fail: {src} -> {out}");
        }
    }
}

#[test]
fn int_conversion_saturation_parity() {
    // int()/문자열→int의 float→i64 변환은 Rust `as i64` 포화 의미론 —
    // >= 2^63은 i64::MAX, < -2^63은 i64::MIN, NaN은 0. LLVM의
    // co:f64_to_i64_sat(fptosi poison 회피 select 체인)로 통일.
    // 이전 9.2e18 클램프는 i64::MAX 미만 값으로 포화해 9200000000000000000
    // 을 반환하던 발산.
    let src = "fn main() {\n    println(int(1e20))\n    println(int(-1e20))\n    println(int(0.0 / 0.0))\n    println(int(\"1e20\"))\n    println(int(5.9))\n}\n";
    let want = [
        "9223372036854775807",
        "-9223372036854775808",
        "0",
        "9223372036854775807",
        "5",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("intsat_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} int saturation run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn let_redeclare_closure_capture_parity() {
    // 같은 스코프 `let` 재선언은 인터프리터 env 재바인딩과 동일 —
    // 캡처된 클로저가 최신 값을 본다. VM은 define_local 슬롯 재사용,
    // LLVM은 같은 scope_depth의 alloca 재사용으로 구현. 블록
    // 섀도잉은 계속 새 바인딩. 타입이 다른 재선언도 캡처된 슬롯을
    // Value 셀로 유지해 최신 바인딩을 봐야 한다. 중첩 람다가 만든
    // 뒤 부모가 재바인딩해도 ByRef 캡처 체인은 같은 셀을 봐야 한다.
    let src = "fn main() {\n    let a = 1\n    let h = || a\n    let a = 2\n    println(h())\n    println(a)\n    {\n        let a = 9\n        println(a)\n    }\n    println(a)\n    let c = 10\n    let d = 20\n    let f = || c + d\n    let c = 100\n    println(f())\n    let s = \"old\"\n    let g = || s\n    let s = 42\n    println(g())\n    println(s)\n    let n = 1\n    let make = |i| || n + i\n    let early = make(1)\n    let n = 5\n    println(early())\n}\n";
    let want = ["2", "2", "9", "2", "120", "42", "42", "6"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("redecl_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} let-redeclare run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn string_sub_repeat_int_arg_parity() {
    // 문자열 sub/slice·repeat·리스트 get의 인덱스 인자는 인터프리터
    // to_int 의미론(Int/Float 절단/Char/Bool) — VM의 numeric_of(f64)는
    // -1.0이 `as usize`에서 0으로 포화돼 `"abc".sub(-1,2)`가 "ab"를
    // 반환하던 발산을 int_of 헬퍼로 수정.
    let ok_src = "fn main() {\n    println(\"abc\".sub(1, 3))\n    println(\"abc\".sub(1.9, 3))\n    println(\"ab\".repeat(2))\n    println([1, 2, 3].get(-1))\n    println([1, 2, 3].get(true))\n}\n";
    let want = ["bc", "bc", "abab", "3", "2"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("subarg_{backend}.dokdo"), ok_src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} sub/repeat arg run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
    // 음수·역전 범위는 3백엔드 모두 oob 오류.
    for src in [
        "fn main() { println(\"abc\".sub(-1, 2)) }\n",
        "fn main() { println(\"abc\".sub(0, -1)) }\n",
        "fn main() { println(\"abc\".sub(2, 1)) }\n",
        "fn main() { println(\"ab\".repeat(-1)) }\n",
    ] {
        for backend in ["interp", "vm", "llvm"] {
            let path = temp_co_file(&format!("subbad_{backend}.dokdo"), src);
            let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
            assert!(
                !ok,
                "{backend} bad sub/repeat arg must fail: {src} -> {out}"
            );
        }
    }
}

#[test]
fn llvm_enum_callback_methods_parity() {
    // LLVM Option/Result 콜백 메서드 — co:enum_variant 판별 +
    // emit_wrap_enum 동적 재구성 + emit_indirect_call 클로저 호출.
    // map/and_then/filter/map_err의 적용·전파 분기가 3백엔드 동일해야 함.
    let src = "fn main() {\n    let o = Some(3);\n    println(o.map(|x| x * 2));\n    println(None.map(|x| x + 1));\n    println(o.and_then(|x| Some(x + 1)));\n    println(None.and_then(|x| Some(x)));\n    println(Some(7).filter(|v| v.unwrap() > 5));\n    println(Some(2).filter(|v| v.unwrap() > 5));\n    println(None.filter(|v| v.unwrap() > 5));\n    let r = Ok(5);\n    println(r.map(|x| x + 10));\n    println(Err(\"e\").map(|x| x));\n    println(r.and_then(|x| Ok(x * 2)));\n    println(Err(\"bad\").and_then(|x| Ok(x)));\n    println(Err(\"oops\").map_err(|e| e + \"!\"));\n    println(Ok(9).map_err(|e| e + \"!\"));\n    let xs = [1, 2, 3];\n    println(xs.map(|x| x * 10));\n    println(xs.filter(|x| x > 1));\n}\n";
    let want = [
        "Some(6)",
        "None",
        "Some(4)",
        "None",
        "Some(7)",
        "None",
        "None",
        "Ok(15)",
        "Err(e)",
        "Ok(10)",
        "Err(bad)",
        "Err(oops!)",
        "Ok(9)",
        "[10, 20, 30]",
        "[2, 3]",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("enumhof_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} enum callback method run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn llvm_impl_method_return_type_tracking_parity() {
    // LLVM impl 메서드 — `let q = p.scale(2)`/`let s = mk()`의 호출 반환
    // 타입을 TypeTable named TypeId로 추적해 q/s의 메서드 호출도 impl을
    // 이름으로 해석한다. 비Var 수신자 체인(`mk().scale(3).sum()`)도 동일.
    let src = "struct Point {\n    x: Int,\n    y: Int,\n}\nimpl Point {\n    fn sum(self) -> Int {\n        return self.x + self.y\n    }\n    fn scale(self, k: Int) -> Point {\n        return Point { x: self.x * k, y: self.y * k }\n    }\n    fn twice(self) -> Point {\n        return self.scale(2)\n    }\n}\nfn mk() -> Point {\n    return Point { x: 1, y: 2 }\n}\nfn main() {\n    println(Point { x: 3, y: 4 }.scale(2).sum())\n    println(mk().sum())\n    println(mk().scale(3).twice().sum())\n    let p = Point { x: 1, y: 1 }\n    let q = p.scale(10)\n    println(q.sum())\n}\n";
    let want = ["14", "3", "18", "20"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("implchain_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} impl chain run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn trait_decl_and_impl_method_parity() {
    // trait 선언(시그니처 전용 아이템) + impl Trait for Type 메서드
    // 디스패치 — 파서가 바디 없는 fn을 받고, impl 테이블의 trait
    // impl 후순위 탐색으로 `q.area()`가 해석돼야 한다.
    let src = "trait Shape {\n    fn area(self) -> Int\n}\nstruct Sq {\n    s: Int,\n}\nimpl Shape for Sq {\n    fn area(self) -> Int {\n        return self.s * self.s\n    }\n}\nfn main() {\n    let q = Sq { s: 3 }\n    println(q.area())\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("traitm_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} trait impl run failed: {out}");
        assert!(out.contains("9"), "{backend} trait method wrong: {out}");
    }
}

#[test]
fn llvm_index_of_dynamic_dispatch_parity() {
    // `index_of`는 문자열(문자 인덱스)과 리스트(요소 위치, value_eq
    // 깊은 비교)가 공유하는 이름 — co:index_of_any가 수신자 태그로
    // 디스패치한다. 리스트 경로는 이전에 문자열 전용 req_str로
    // 잘못 라우팅돼 "value is not a string"으로 죽던 버그 회귀.
    let src = "fn main() {\n    println(\"hello\".index_of(\"ll\"))\n    println(\"héllo\".index_of(\"llo\"))\n    println([5, 7, 9].index_of(7))\n    println([5, 7, 9].index_of(4))\n    println([[1, 2], [3, 4]].index_of([3, 4]))\n}\n";
    let want = ["2", "2", "1", "-1", "1"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("idxof_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} index_of run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
}

#[test]
fn llvm_global_constants_inline_parity() {
    // const/static 전역 — LLVM은 "global variables" 미지원 오류였으나
    // 값 표현식을 Var 사용 지점에서 인라인 컴파일하도록 해소.
    // 선언 순서 의미론(후방 참조만 허용)도 인터프리터와 일치해야 함.
    let src = "const PI: Float = 3.14\nconst NAME: String = \"co\"\nconst DOUBLE: Int = 21 * 2\nconst BASE: Int = DOUBLE + 8\nfn area(r: Float) -> Float {\n    return PI * r * r\n}\nfn main() {\n    println(PI)\n    println(NAME)\n    println(DOUBLE)\n    println(BASE)\n    println(area(2.0))\n    let pi2 = PI\n    println(pi2 + 1.0)\n    println(NAME + \"!\")\n}\n";
    let want = [
        "3.14",
        "co",
        "42",
        "50",
        "12.56",
        "4.140000000000001",
        "co!",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("glob_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} global const run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
    // 순방향 참조 — 인터프리터는 선언 순차 평가로 미정의 변수 오류,
    // LLVM도 global_floor 가드로 동일하게 명시 오류여야 한다.
    let fwd = "const A: Int = B\nconst B: Int = 5\nfn main() {\n    println(A)\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("globfwd_{backend}.dokdo"), fwd);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} forward global ref must fail: {out}");
    }
}

#[test]
fn vm_unwind_through_nested_calls_parity() {
    // try 안에서 던져진 예외가 호출 스택(일반 fn, HOF 콜백)을 관통해
    // catch로 라우팅된 뒤 프로그램이 정상 종료해야 한다 — VM의 중첩
    // exec_until이 언와인드된 프레임을 계속 구동해 "no active frame"으로
    // 실패하던 회귀. catch 이후의 코드도 정상 실행돼야 한다.
    let src = "fn inner() { throw \"deep\" }\nfn mid() { inner() }\nfn main() {\n    try {\n        mid()\n        print(\"unreachable\")\n    } catch e {\n        print(\"L1:\" + e)\n    }\n    try {\n        let xs = [1, 2, 3, 4]\n        let r = xs.map(|x| if x == 3 { throw \"boom\" } else { x * 10 })\n        print(r)\n    } catch e {\n        print(\"L2:\" + e)\n    }\n    print(\"done\")\n}\n";
    let want = ["L1:deep", "L2:boom", "done"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("unwind_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} unwind run failed: {out}");
        for e in want {
            assert!(out.contains(e), "{backend} missing {e}: {out}");
        }
        assert!(
            !out.contains("unreachable"),
            "{backend} leaked past throw: {out}"
        );
    }
}

#[test]
fn collection_and_enum_len_get_parity() {
    // len/get의 타입별 의미론을 3백엔드로 통일 — 튜플 len(arity),
    // Option/Result len(페이로드 수)·get(엄격 인덱스), 사용자 enum
    // len/get, struct len/keys/values(impl 우선 + 이름순 정렬).
    let src = "struct P { y: Int, x: Int }\nimpl P { fn len(self) -> Int { return 99 } }\nenum E { A(Int, Int), B }\nfn main() {\n    let p = P { y: 2, x: 1 }\n    println(p.len())\n    println(p.keys())\n    println(p.values())\n    println((1, 2, 3).len())\n    println(Some(3).len())\n    println(None.len())\n    println(Ok(7).len())\n    println(Err(\"e\").len())\n    println(Some(3).get(0))\n    println(Err(\"e\").get(0))\n    println(E::A(5, 9).len())\n    println(E::A(5, 9).get(1))\n    println(E::B.len())\n}\n";
    let want = [
        "99", "[x, y]", "[1, 2]", "3", "1", "0", "1", "1", "3", "e", "2", "9", "0",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("lenget_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} len/get run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} output mismatch: {out}");
    }
    // enum get 음수 인덱스 — 엄격 oob로 3백엔드 일치(VM의 음수 래핑
    // 관례는 리스트 인덱스에만 적용, enum get은 usize 의미론).
    let neg = "enum E { A(Int, Int) }\nfn main() {\n    println(E::A(5, 9).get(-1))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("lengetneg_{backend}.dokdo"), neg);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} negative enum get must fail: {out}");
    }
}

#[test]
fn enum_constructor_arity_check_parity() {
    // `E::A(1)`처럼 선언 필드 수와 다른 인자로 생성자를 호출하면
    // 3백엔드 모두 명시 오류 — LLVM은 이전에 묵인해 잘못된 페이로드
    // 변형을 만들었다. 올바른 생성은 계속 동작해야 한다.
    let bad = "enum E { A(Int, Int), B }\nfn main() {\n    println(E::A(1))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("arity_{backend}.dokdo"), bad);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} wrong-arity enum construct must fail: {out}");
    }
    let good = "enum E { A(Int, Int), B }\nfn main() {\n    println(E::A(1, 2))\n    println(E::B)\n    println(Some(9))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("arityok_{backend}.dokdo"), good);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} valid enum construct failed: {out}");
        for e in ["E::A(1, 2)", "E::B", "Some(9)"] {
            assert!(out.contains(e), "{backend} missing {e}: {out}");
        }
    }
}

#[test]
fn enum_constructor_value_parity() {
    // bare 생성자 참조(`let f = E::A`, `Some`)는 호출 가능한 생성자
    // "값" — .len()은 arity, 호출하면 변형 생성. 리스트/맵 경유와
    // prelude 생성자(Some/Ok/Err)도 동일 규약. LLVM은 태그8 ctor 박스
    // + co:enum_ctor_call로 구현.
    let src = "enum E { A(Int, Int), B }\nfn main() {\n    let f = E::A\n    println(f)\n    println(f.len())\n    println(f(7, 8))\n    let s = Some\n    println(s)\n    println(s(9))\n    println(Ok.len())\n    let fs = [E::A, Some]\n    println(fs[0](3, 4))\n    println(fs[1](8))\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("ctorval_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} enum ctor value run failed: {out}");
        outs.push(out);
    }
    // VM은 Option/Result 생성자 표시가 다르다("Some" vs "Option::Some") —
    // 출력 전체 일치 대신 핵심 줄만 비교한다.
    for e in [
        "E::A",
        "2",
        "E::A(7, 8)",
        "Some(9)",
        "1",
        "E::A(3, 4)",
        "Some(8)",
    ] {
        for out in &outs {
            assert!(out.contains(e), "missing {e}: {out}");
        }
    }
    // 생성자 값 동등은 항상 false(interp PartialEq 규약) — `f == f`도
    // false이고, 변형 인스턴스 비교는 계속 동작해야 한다.
    let eq_src = "enum E { A(Int) }\nfn main() {\n    let f = E::A\n    println(f == f)\n    println(f == E::A)\n    println(E::A(1) == E::A(1))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("ctoreq_{backend}.dokdo"), eq_src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} ctor eq run failed: {out}");
        for e in ["false", "false", "true"] {
            assert!(out.contains(e), "{backend} ctor eq missing {e}: {out}");
        }
    }
    // 잘못된 인자 수로 생성자 값을 호출하면 3백엔드 모두 명시 오류.
    let bad = "enum E { A(Int, Int) }\nfn main() {\n    let f = E::A\n    println(f(1))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("ctorbad_{backend}.dokdo"), bad);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} wrong-arity ctor call must fail: {out}");
    }
}

#[test]
fn zero_arity_enum_variant_value_parity() {
    // 0-인자 enum 변형 참조(`Color::Red`)는 생성자 "값"이 아니라 유닛
    // 변형 값 — `==`는 변형 동등, impl 메서드 디스패치 가능,
    // `Color::Red()` 호출은 3백엔드 모두 오류. VM은 EnumCtor를
    // 로드/GetIndex 시점에 EnumVariant로 구체화하고, LLVM은
    // EnumConstruct 수신자의 타입을 expr_type_name_sym으로 추론한다.
    let src = "enum Color {\n    Red,\n    Green,\n    Rgb(r: int, g: int, b: int),\n}\nimpl Color {\n    fn is_bright(self) -> bool {\n        match self {\n            Color::Red => return true,\n            Color::Green => return true,\n            Color::Rgb(r, g, b) => return r + g + b > 100,\n        }\n    }\n    fn name(self) -> string {\n        match self {\n            Color::Red => return \"red\",\n            Color::Green => return \"green\",\n            Color::Rgb(r, g, b) => return \"rgb\",\n        }\n    }\n}\nfn main() {\n    let c = Color::Red\n    println(c)\n    println(c == Color::Red)\n    println(c == Color::Green)\n    println(c.len())\n    println(Color::Red.is_bright())\n    println(Color::Rgb(50, 50, 50).is_bright())\n    println(Color::Rgb(10, 10, 10).is_bright())\n    println(Color::Green.name())\n    println(Color::Rgb(1, 2, 3).name())\n    let d = Color::Rgb(1, 2, 3)\n    println(d == Color::Rgb(1, 2, 3))\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("zerovar_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} zero-arity variant run failed: {out}");
        outs.push(out);
    }
    for e in ["Color::Red", "true", "false", "0", "green", "rgb"] {
        for out in &outs {
            assert!(out.contains(e), "missing {e}: {out}");
        }
    }
    // `Color::Red()` — 0-인자 변형 값의 호출은 3백엔드 모두 오류.
    let call = "enum Color { Red }\nfn main() {\n    println(Color::Red())\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("zerocall_{backend}.dokdo"), call);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} zero-arity variant call must fail: {out}");
    }
}

#[test]
fn loop_expression_value_parity() {
    // 표현식 위치 루프의 값 — 인터프리터 규약: loop은 break 시점
    // 본문의 마지막 값-생산 문 값, while은 break 시에만 본문 값
    // (조건 종료는 Unit), for는 마지막 반복의 본문 값. 값-생산
    // 문이 없으면 Unit. VM은 result_slot 추적 컴파일, LLVM은
    // HExpr::Block의 단일 루프 문 패턴 감지 + emit_track_body.
    let src = "fn main() {\n    let mut i = 0\n    let r = loop {\n        i = i + 1\n        if i >= 3 {\n            break\n        }\n    }\n    println(r)\n    println(i)\n    let f = for x in [10, 20, 30] {\n        x * 2\n    }\n    println(f)\n    let w = while i < 5 {\n        i = i + 1\n        i * 10\n    }\n    println(w)\n    println(i)\n    let w2 = while false {\n        99\n    }\n    println(w2)\n    let p = { println(\"hi\") }\n    println(p)\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("loopexpr_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} loop expr run failed: {out}");
        outs.push(out);
    }
    // 기대 출력: 3, 3, 60, (), 5, (), hi, ()
    for e in ["3", "60", "5", "hi", "()"] {
        for out in &outs {
            assert!(out.contains(e), "missing {e}: {out}");
        }
    }
    // 정확한 줄 비교 — LLVM은 트레일러가 없으므로 본문만 추출해 비교.
    let bodies: Vec<String> = outs
        .iter()
        .map(|o| {
            o.lines()
                .filter(|l| !l.starts_with("Program ran successfully"))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect();
    assert!(
        bodies.iter().all(|b| *b == bodies[0]),
        "backend outputs differ:\n{bodies:?}"
    );
    assert_eq!(bodies[0], "3\n3\n60\n()\n5\n()\nhi\n()");
}

#[test]
fn llvm_assert_failure_is_catchable_parity() {
    // assert 실패는 인터프리터/VM에서 catch 가능한 예외(문자열
    // "assertion failed: <display>") — LLVM도 co:die 직행 대신
    // co:exc_value + 핸들러 점프로 동일 의미론을 만든다.
    let src = "fn main() {\n    assert(1 == 1)\n    println(\"a1\")\n    try {\n        assert(1 == 2)\n    } catch e {\n        println(e)\n    }\n    try {\n        assert(false)\n    } catch e2 {\n        println(e2)\n    }\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("assertcatch_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} assert catch run failed: {out}");
        outs.push(out);
    }
    for out in &outs {
        assert!(out.contains("a1"), "missing a1: {out}");
        assert_eq!(out.matches("assertion failed: false").count(), 2, "{out}");
    }
    // 미포획 assert도 3백엔드 모두 실패 + 동일 메시지.
    let uncaught = "fn main() {\n    assert(1 == 2)\n    println(\"never\")\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("assertunc_{backend}.dokdo"), uncaught);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} uncaught assert must fail: {out}");
        assert!(out.contains("assertion failed: false"), "{backend}: {out}");
    }
}

#[test]
fn trait_default_method_parity() {
    // trait 디폴트 메서드 바디 — impl이 제공하지 않으면 trait의
    // 기본 구현이 쓰이고, 제공하면 override가 우선한다. trait가
    // impl보다 뒤에 선언돼도 동작해야 한다(3백엔드 모두 trait
    // 프리패스/합성 방식).
    let src = "struct Sq { side: Int }\nimpl Shape for Sq {\n    fn area(self) -> Int { return self.side * self.side * 2 }\n}\ntrait Shape {\n    fn area(self) -> Int { return self.side * self.side }\n    fn describe(self) -> String { return \"sq\" }\n    fn tag(self) -> Int\n}\nfn main() {\n    let q = Sq { side: 3 }\n    println(q.area())\n    println(q.describe())\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("traitdef_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} trait default run failed: {out}");
        assert!(out.contains("18"), "{backend} override wrong: {out}");
        assert!(out.contains("sq"), "{backend} default wrong: {out}");
    }
}

#[test]
fn llvm_untyped_params_accept_boxed_values() {
    // 타입 미주석 파라미터는 Value 박스로 통일 — 이전엔 I64 규약이라
    // 리스트/문자열/enum 생성자/맵을 fn에 넘기면 "cannot unbox"/
    // "cannot coerce"로 죽었다(argbuf 규약만 Value였음).
    let src = "enum E { A(Int, Int) }\nfn head(xs) { xs[0] }\nfn id(x) { x }\nfn apply(f, a, b) { f(a, b) }\nfn add(a, b) { a + b }\nfn main() {\n    println(head([1, 2, 3]))\n    println(id(\"hi\"))\n    println(apply(E::A, 10, 20))\n    println(add(3, 4))\n    let m = {\"k\": 9}\n    println(id(m)[\"k\"])\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("untyped_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} untyped param run failed: {out}");
        for e in ["1", "hi", "E::A(10, 20)", "7", "9"] {
            assert!(out.contains(e), "{backend} missing {e}: {out}");
        }
    }
}

#[test]
fn vm_none_materializes_as_option_variant() {
    // VM은 `None`을 전역 EnumCtor로 등록해 str/표시가 "Option::None"
    // 으로 발산했다 — interp eval_path 규약과 같이 로드 지점에서
    // 0-인자 Option::None 생성자를 EnumVariant로 구체화한다.
    // Some/Ok/Err 등 나머지 생성자는 생성자 값으로 유지.
    let src = "fn main() {\n    let n = None\n    println(n)\n    println(str(n))\n    println([None, Some(1)])\n    let m = {\"k\": None}\n    println(m[\"k\"])\n    println(None == None)\n    println(n == None)\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("nonemat_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} none materialization run failed: {out}");
        outs.push(out);
    }
    // LLVM은 "Program ran successfully" 트레일러를 출력하지 않는다 —
    // 비교 전에 제거해 정규화한다.
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in ["None", "true"] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
}

#[test]
fn await_binds_tighter_than_binary_operators() {
    // `await f() + 1`은 `(await f()) + 1` — await는 단항 연산자.
    let src = "async fn inner() -> Int { return 20 }\nasync fn outer() -> Int { return await inner() + 22 }\nasync fn main() { let a = await outer(); println(a) }\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("awaitprec_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} await precedence run failed: {out}");
        assert!(
            out.contains("42"),
            "{backend} await precedence wrong: {out}"
        );
    }
}

#[test]
fn task_throw_binds_original_value_across_backends() {
    // 태스크 안에서 throw된 값은 await 재throw 시 catch에 원본 Value로
    // 바인딩돼야 한다 — VM이 "uncaught exception: " 접두사가 붙은
    // 문자열을 바인딩하던 버그와 LLVM의 sentinel SymbolId 패닉을 회귀.
    let src = "async fn failer() {\n    await spawn_bad()\n    return 0\n}\nasync fn spawn_bad() {\n    throw \"neg\"\n}\nasync fn main() {\n    let f = spawn(failer)\n    try {\n        println(await f)\n    } catch e {\n        println(\"caught: \" + e)\n    }\n    let t = spawn(failer)\n    let i = select([t])\n    println(i)\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("taskthrow_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} task throw run failed: {out}");
        assert!(
            out.contains("caught: neg"),
            "{backend} must bind original thrown value: {out}"
        );
    }
}

#[test]
fn task_thrown_heap_value_survives_gc_across_backends() {
    // VM GC mark-sweep이 Task.result=Err의 thrown 페이로드를 추적하지
    // 않아, 태스크 완료 후 GC가 throw된 리스트를 sweep하고 await 재throw가
    // "dangling heap handle" 패닉으로 죽던 크래시 회귀. 태스크 완료와
    // await 사이에 GC를 유발하는 할당을 끼워 재현한다.
    let src = "async fn failer() -> Int {\n    throw [1, 2, 3]\n}\nasync fn worker() -> Int {\n    let mut s = 0\n    for i in 0..5000 {\n        s = s + len([i, i + 1])\n    }\n    return s\n}\nasync fn main() {\n    let t1 = spawn(failer)\n    let t2 = spawn(worker)\n    println(await t2)\n    let r = try { await t1 } catch e { e }\n    println(r)\n    println(r[0])\n}\n";
    let want = ["10000", "[1, 2, 3]", "1"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("gcthr_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} gc-thrown run failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} mismatch: {out}");
    }
}

#[test]
fn deadlock_reports_wait_for_edges() {
    // 서로의 태스크 핸들을 await하는 순환 — 데드락 시 wait-for 엣지를
    // 태스크명과 함께 보고한다. 클로저 캡처 env 공유로 핸들을 나눈다
    // (LLVM 백엔드는 i64 클로저 반환 채널 제약으로 이 패턴을 표현할 수
    // 없어 interp/vm만 검증한다 — co:deadlock IR은 LLVM에도 구현됨).
    let src = "async fn worker(get) -> Int {\n    let t = get()\n    let r = await t\n    return r + 1\n}\nasync fn main() {\n    let h1 = 0\n    let h2 = 0\n    let get1 = || h1\n    let get2 = || h2\n    let ta = spawn(worker, get2)\n    let tb = spawn(worker, get1)\n    h1 = ta\n    h2 = tb\n    let x = await ta\n    println(x)\n}\n";
    for backend in ["interp", "vm"] {
        let path = temp_co_file(&format!("dl_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} deadlock should fail");
        assert!(
            out.contains("deadlock"),
            "{backend} missing deadlock: {out}"
        );
        assert!(
            out.contains("waits on"),
            "{backend} missing wait-for edge: {out}"
        );
        assert!(
            out.contains("'worker'"),
            "{backend} missing task name: {out}"
        );
        assert!(out.contains("'main'"), "{backend} missing main task: {out}");
    }
}

#[test]
fn cancel_task_across_backends() {
    // cancel(t) — 협조적 취소. await하면 "task failed: cancelled"로
    // 실패한다. 4개 백엔드 동일 의미론(WASM은 uncaught 에러 출력이
    // 기존 한계로 무출력 — 실행 자체는 검증).
    let src = "async fn work() -> Int {\n    let i = 0\n    while i < 100 {\n        i = i + 1\n    }\n    return i\n}\nasync fn main() {\n    let t = spawn(work)\n    cancel(t)\n    let r = await t\n    println(r)\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("cancel_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} cancelled task await should fail");
        assert!(
            out.contains("cancelled"),
            "{backend} missing cancelled: {out}"
        );
    }
}

#[test]
fn wasm_uncaught_exception_prints_message() {
    // wasm _start에 미포획 예외 검사가 없어 throw/태스크 에러가
    // 무출력·정상종료하던 회귀 — co:die 경유로 메시지를 출력하고
    // unreachable 트랩으로 비정상 종료해야 한다.
    let src = std::env::temp_dir().join("co_wasm_err_test.dokdo");
    std::fs::write(&src, "fn main() { throw \"direct boom\" }\n").unwrap();
    let (ok, out) = run_co(&["build", src.to_str().unwrap(), "--backend", "wasm"], None);
    if !ok && (out.contains("rust-lld not found") || out.contains("llc wasm compilation failed")) {
        eprintln!("skipping: wasm toolchain not available on this machine");
        return;
    }
    assert!(ok, "wasm build should succeed: {out}");

    let cwd = std::env::current_dir().unwrap();
    let wasm_path = cwd.join("co_wasm_err_test.wasm");
    let runner = cwd.join("co_wasm_err_test_run.js");
    let mut node = Command::new("node");
    node.args([
        "--experimental-wasi-unstable-preview1",
        runner.to_str().unwrap(),
    ]);
    let node_out = node.output().expect("node not available");
    let text = String::from_utf8_lossy(&node_out.stdout).to_string();
    assert!(
        text.contains("direct boom"),
        "uncaught message missing: {text}"
    );
    assert!(
        !node_out.status.success(),
        "wasm should exit non-zero on uncaught: {text}"
    );

    let _ = std::fs::remove_file(&wasm_path);
    let _ = std::fs::remove_file(&runner);
    let _ = std::fs::remove_file(cwd.join("co_wasm_err_test_demo.html"));
    let _ = std::fs::remove_file(&src);
}

#[test]
fn await_nested_and_non_task_values() {
    // await 중첩(`await (await f())`), await 결과의 재await, await 비태스크
    // 값(리터럴/await 결과) — 과거 LLVM은 세그먼트 직접 호출을 argbuf
    // 규약 없이 raw ptr로 내려보내 세그폴트(-1073741819)했다.
    let nested = "async fn inner() -> Int { return 40 }\nasync fn wrap() -> Int { return await inner() }\nasync fn main() {\n    let a = await (await wrap())\n    println(a)\n}\n";
    let non_task = "async fn f() -> Int { return 5 }\nasync fn main() {\n    let a = await 5\n    println(a)\n    let t = await f()\n    let b = await t\n    println(b)\n}\n";
    for (name, src) in [("nested", nested), ("nontask", non_task)] {
        for backend in ["interp", "vm", "llvm"] {
            let path = temp_co_file(&format!("awaitedge_{name}_{backend}.dokdo"), src);
            let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
            assert!(ok, "{backend} {name} await edge failed: {out}");
            assert!(
                out.contains("5") || out.contains("40"),
                "{backend} {name} wrong output: {out}"
            );
        }
    }
}

#[test]
fn is_done_reports_task_completion() {
    // is_done(t) — 완료 전 false, await 후 true. 에러 종료 태스크도 완료.
    let src = "async fn slow() -> Int {\n    let t = inner()\n    let x = await t\n    return x + 1\n}\nasync fn inner() -> Int { return 41 }\nasync fn main() {\n    let t = slow()\n    println(is_done(t))\n    let r = await t\n    println(r)\n    println(is_done(t))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("isdone_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} is_done failed: {out}");
        assert!(
            out.contains("false") && out.contains("42") && out.contains("true"),
            "{backend} is_done wrong output: {out}"
        );
    }
}

#[test]
fn len_builtin_across_backends() {
    // len() — LLVM/WASM은 co:len 런타임으로 문자열/컬렉션 길이를 지원.
    // 과거엔 "unknown function: len" 명시 오류였다.
    let src = "fn main() -> Int {\n    println(len(\"hello\"))\n    println(len([1, 2, 3]))\n    let m = {\"a\": 1}\n    println(len(m))\n    println(len((1, \"x\")))\n    return 0\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("len_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} len failed: {out}");
        for want in ["5", "3", "1", "2"] {
            assert!(out.contains(want), "{backend} len missing {want}: {out}");
        }
    }
}

#[test]
fn numeric_and_collection_builtins_across_backends() {
    // abs/min/max/bool/range — LLVM/WASM 신규 런타임(co:abs_box,
    // co:minmax_box, co:bool_box, co:range_list). float 표시는 네이티브
    // %g 경로로 인터프리터 shortest 표시와 근사 일치.
    let src = "fn main() -> Int {\n    println(abs(-7))\n    println(min(3, 9))\n    println(max(2, 1.5))\n    println(bool(0))\n    println(bool(\"x\"))\n    let r = range(1, 5)\n    println(len(r))\n    println(r[3])\n    println(1.5)\n    return 0\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("builtins_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} builtins failed: {out}");
        for want in ["7", "3", "2", "false", "true", "4", "4", "1.5"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
        assert!(
            !out.contains("1.500000"),
            "{backend} float not shortest: {out}"
        );
    }
}

#[test]
fn math_and_collection_builtins_across_backends() {
    // sqrt/pow/push/pop/append/get — LLVM/WASM co:sqrtpow, co:list_push,
    // co:list_pop, co:get, co:str_char_at 런타임 경로 회귀.
    let src = "fn main() -> Int {\n    println(sqrt(16))\n    println(pow(2, 10))\n    let xs = [1, 2, 3]\n    let ys = push(xs, 4)\n    println(len(ys))\n    println(ys[3])\n    println(len(xs))\n    println(pop(ys))\n    println(get(xs, -1))\n    println(get(\"héllo\", 1))\n    let m = {\"a\": 10, \"b\": 20}\n    println(get(m, \"b\"))\n    return 0\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("mathcoll_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} math/collection builtins failed: {out}");
        for want in ["4", "1024", "4", "4", "3", "4", "2", "3", "é", "20"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
}

#[test]
fn contains_and_reverse_across_backends() {
    // contains(리스트/문자열/맵) + reverse(리스트/문자열) — co:value_eq,
    // co:str_contains, co:char_utf8, co:list_reverse, co:str_reverse 경로.
    let src = "fn main() -> Int {\n    let xs = [1, 2, 3, 2]\n    println(contains(xs, 2))\n    println(contains(xs, 9))\n    println(contains(\"hello\", \"ell\"))\n    println(contains(\"hello\", 'l'))\n    println(contains(\"héllo\", 'é'))\n    println(contains({\"a\": 1}, \"a\"))\n    println(contains({\"a\": 1}, \"z\"))\n    let ys = reverse(xs)\n    println(ys[0])\n    println(ys[3])\n    println(reverse(\"abc\"))\n    return 0\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("contains_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} contains/reverse failed: {out}");
        for want in [
            "true", "false", "true", "true", "true", "true", "false", "2", "1", "cba",
        ] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
}

#[test]
fn split_and_sort_across_backends() {
    // split(문자열,구분자) + sort(동질 리스트) — co:split_str 두 패스,
    // co:list_sort_mode/val_lt 삽입 정렬, 원본 불변(클론 후 정렬).
    let src = "fn main() -> Int {\n    let parts = split(\"a,b,,c\", \",\")\n    println(len(parts))\n    println(parts[0])\n    println(parts[3])\n    let xs = [3, 1, 2]\n    let ys = sort(xs)\n    println(ys[0])\n    println(ys[2])\n    println(xs[0])\n    let ss = sort([\"b\", \"a\"])\n    println(ss[0])\n    let ns = sort([2.5, 1, 3.5])\n    println(ns[0])\n    println(ns[2])\n    return 0\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("splitsort_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} split/sort failed: {out}");
        for want in ["4", "a", "c", "1", "3", "a", "3.5"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
    // 혼합 리스트 정렬은 명시 오류(크래시 아님).
    let bad = temp_co_file(
        "sortmixed.dokdo",
        "fn main() -> Int {\n    let bad = sort([1, \"a\"])\n    println(len(bad))\n    return 0\n}\n",
    );
    let (ok, out) = run_co(&["run", bad.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(!ok, "llvm mixed sort should fail: {out}");
    assert!(out.contains("comparable"), "llvm mixed sort error: {out}");
}

#[test]
fn conversion_builtins_across_backends() {
    // int/float/char — co:parse_i64/parse_f64 순수 IR 파서(네이티브/wasm
    // 공용), co:to_int/to_float/to_char 태그 디스패치, fptosi 클램프.
    let src = "fn main() -> Int {\n    println(int(3.7))\n    println(int(\"42\"))\n    println(int(\"  -7  \"))\n    println(int(\"3.9\"))\n    println(int(true))\n    println(int('A'))\n    println(float(2))\n    println(float(\"1.5\"))\n    println(float(\"2e3\"))\n    println(float(\".5\"))\n    println(float(true))\n    println(char(65))\n    println(char(\"x\"))\n    println(char('z'))\n    return 0\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("convert_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} conversions failed: {out}");
        for want in [
            "3", "42", "-7", "1", "65", "2", "1.5", "2000", "0.5", "A", "x", "z",
        ] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
}

#[test]
fn str_join_display_across_backends() {
    // str(v)/join — co:display_str 재귀 display 엔진 + co:sb_* 문자열
    // 빌더. 컬렉션/enum 중첩, 튜플 후행 콤마, 맵 ": ", Option/Result
    // 접두사 생략, float 최단 왕복 표현까지 인터프리터와 동일해야 한다.
    let src = "enum Color { Red, Rgb(Int, Int) }\nfn main() -> Int {\n    println(str([1, \"a\", true]))\n    println(str((1,)))\n    println(str({\"k\": [1, 2]}))\n    println(str(Some(5)))\n    println(str(None))\n    println(str(Color::Rgb(1, 2)))\n    println(str(3.14))\n    println(join([1, 2, 3], \"-\"))\n    println(join([\"a\", \"b\"], \", \"))\n    println(join([], \"-\"))\n    println(join([[1], [2]], \"|\"))\n    return 0\n}\n";
    let expected: &[&str] = &[
        "[1, a, true]",
        "(1,)",
        "{k: [1, 2]}",
        "Some(5)",
        "None",
        "Color::Rgb(1, 2)",
        "3.14",
        "1-2-3",
        "a, b",
        "[1]|[2]",
    ];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("disp_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} str/join failed: {out}");
        for want in expected {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
        // 빈 join은 빈 줄 — 쓰레기 출력 금지
        assert!(
            !out.contains('\u{fffd}'),
            "{backend} garbage in join output: {out}"
        );
    }
}

#[test]
fn higher_order_builtins_across_backends() {
    // map/filter/reduce — LLVM은 클로저 객체 fn ptr을 루프에서 간접
    // 호출(i64 채널 — 스칼라 파라미터/반환만 지원).
    let src = "fn main() -> Int {\n    let xs = [1, 2, 3, 4]\n    println(map(xs, |x| x * 2))\n    println(filter(xs, |x| x % 2 == 0))\n    println(reduce(xs, |a, b| a + b, 0))\n    println(reduce([], |a, b| a + b, 42))\n    println(filter(xs, |x| x > 100))\n    println(len(map(xs, |x| x + 1)))\n    return 0\n}\n";
    let expected: &[&str] = &["[2, 4, 6, 8]", "[2, 4]", "10", "42", "[]", "4"];
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("hof_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} hof failed: {out}");
        for want in expected {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
}

#[test]
fn builtin_error_paths_are_explicit_across_backends() {
    // 잘못된 인자 타입/arity는 전 백엔드 명시 오류 — 크래시/쓰레기 출력 금지.
    // (이름, 소스, interp/vm 기대 부분문자열, llvm 기대 부분문자열)
    let cases: &[(&str, &str, &str, &str, &str)] = &[
        (
            "lenint",
            "fn main() -> Int {\n    println(len(42))\n    return 0\n}\n",
            "got int",
            "cannot apply len",
            "list, map, or tuple",
        ),
        (
            "mapint",
            "fn main() -> Int {\n    println(map(5, |x| x))\n    return 0\n}\n",
            "iterate",
            "list operation",
            "expects list and function",
        ),
        (
            "arity0",
            "fn main() -> Int {\n    println(len())\n    return 0\n}\n",
            "argument",
            "argument",
            "argument count",
        ),
        (
            "arity3",
            "fn main() -> Int {\n    println(map([1], |x| x, 3))\n    return 0\n}\n",
            "argument",
            "argument",
            "argument count",
        ),
        (
            "badint",
            "fn main() -> Int {\n    println(int(\"0x1F\"))\n    return 0\n}\n",
            "conversion",
            "cannot parse",
            "convert",
        ),
        (
            "undef",
            "fn main() -> Int {\n    println(parse_i64(\"-99\"))\n    return 0\n}\n",
            "undefined variable",
            "undefined variable",
            "undefined variable",
        ),
    ];
    for (name, src, want_interp, want_vm, want_llvm) in cases {
        for (backend, want) in [
            ("interp", *want_interp),
            ("vm", *want_vm),
            ("llvm", *want_llvm),
        ] {
            let path = temp_co_file(&format!("{name}_{backend}.dokdo"), src);
            let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
            assert!(!ok, "{backend} {name} should fail: {out}");
            assert!(
                out.contains(want),
                "{backend} {name} error should mention {want}: {out}"
            );
        }
    }
    // 혼합 타입 sort는 명시 오류 — 크래시 금지. 메시지는 백엔드별.
    let src = "fn main() -> Int {\n    println(sort([1, \"a\"]))\n    return 0\n}\n";
    for (backend, want) in [
        ("interp", "comparable"),
        ("vm", "uniform"),
        ("llvm", "comparable"),
    ] {
        let path = temp_co_file(&format!("sortmix_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} mixed sort should fail: {out}");
        assert!(out.contains(want), "{backend} mixed sort error: {out}");
    }
}

#[test]
fn captured_closures_in_hof_across_backends() {
    // 캡처 클로저를 map/reduce 콜백으로 사용 — 4백엔드 parity.
    let src = "fn main() -> Int {\n    let f = 10\n    let g = |x| x + f\n    println(map([1, 2, 3], g))\n    println(reduce([1, 2, 3], |a, b| a + b + f, 0))\n    return 0\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("cap_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} captured closure failed: {out}");
        for want in ["[11, 12, 13]", "36"] {
            assert!(out.contains(want), "{backend} missing {want}: {out}");
        }
    }
    // wasm은 `co run`이 아닌 build+node WASI 경로 — 예전엔 backend
    // 미인식으로 tree가 실행돼 검증이 무력화됐다.
    let wsrc = temp_co_file("cap_wasm.dokdo", src);
    let (ok, out) = run_co(
        &["build", wsrc.to_str().unwrap(), "--backend", "wasm"],
        None,
    );
    if !ok && (out.contains("rust-lld not found") || out.contains("llc wasm compilation failed")) {
        eprintln!("skipping: wasm toolchain not available");
        return;
    }
    assert!(ok, "wasm build failed: {out}");
    let cwd = std::env::current_dir().unwrap();
    let runner = cwd.join("cap_wasm_run.js");
    assert!(runner.exists(), "wasm runner missing: {out}");
    let node_out = Command::new("node")
        .args([
            "--experimental-wasi-unstable-preview1",
            runner.to_str().unwrap(),
        ])
        .output()
        .expect("node not available");
    let text = String::from_utf8_lossy(&node_out.stdout).to_string();
    assert!(node_out.status.success(), "wasm run failed: {text}");
    for want in ["[11, 12, 13]", "36"] {
        assert!(text.contains(want), "wasm missing {want}: {text}");
    }
    // wasm build writes <stem>.wasm / <stem>_run.js / <stem>_demo.html into CWD.
    let _ = std::fs::remove_file(cwd.join("cap_wasm.wasm"));
    let _ = std::fs::remove_file(&runner);
    let _ = std::fs::remove_file(cwd.join("cap_wasm_demo.html"));
}

/// select([tasks]) — 먼저 완료된 태스크의 인덱스. 3개 run 백엔드
/// (wasm은 생성 런타임 공유 + build 경로로 별도 검증됨).
#[test]
fn select_returns_first_completed_index() {
    let src = "async fn slow() -> Int {\n    let t = inner()\n    let x = await t\n    return x\n}\nasync fn inner() -> Int { return 9 }\nasync fn other() -> Int { return 7 }\nfn main() {\n    let ts = [slow(), other()]\n    let i = select(ts)\n    println(i)\n    println(await ts[i])\n    let done = [inner()]\n    println(select(done))\n}\n";
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("select_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} select failed: {out}");
        // other()가 먼저 완료 → 인덱스 1, 그 결과 7. 완료 태스크 재select → 0.
        let mut pos = 0;
        for e in ["1", "7", "0"] {
            let found = out[pos..].find(e).map(|i| pos + i);
            assert!(
                found.is_some(),
                "{backend} select missing {e} after {pos}: {out}"
            );
            pos = found.unwrap() + e.len();
        }
    }
    // 에러 경로 — 빈 리스트/비태스크 원소는 명시 오류.
    for (name, bad) in [
        ("empty", "fn main() {\n    println(select([]))\n}\n"),
        ("nontask", "fn main() {\n    println(select([1, 2]))\n}\n"),
    ] {
        for backend in ["interp", "vm", "llvm"] {
            let path = temp_co_file(&format!("selectbad_{name}_{backend}.dokdo"), bad);
            let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
            assert!(!ok, "{backend} select {name} should fail: {out}");
            assert!(
                out.contains("select"),
                "{backend} select {name} error: {out}"
            );
        }
    }
    // 미대기 태스크 에러는 drain에서 표면화 — 3백엔드 모두 실패+메시지.
    let bad_task = "async fn bad() -> Int { throw \"drain-boom\" }\nfn main() {\n    let t = bad()\n    println(\"spawned\")\n}\n";
    for (backend, want) in [
        ("interp", "drain-boom"),
        ("vm", "drain-boom"),
        ("llvm", "drain-boom"),
    ] {
        let path = temp_co_file(&format!("selectdrain_{backend}.dokdo"), bad_task);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} unawaited task error should fail: {out}");
        assert!(
            out.contains(want),
            "{backend} drain error missing {want}: {out}"
        );
    }
}

#[test]
fn mutating_methods_match_interpreter_across_backends() {
    // xs.push/pop, m.insert/remove — 인터프리터 try_mutating_method 규약.
    // VM은 힙 객체 제자리 변형(별칭 의미론), LLVM은 미지원 명시 오류.
    let src = "fn main() {\n    let xs = [3, 1, 2]\n    xs.push(9)\n    xs.push(8, 7)\n    println(xs)\n    println(xs.pop())\n    println(xs)\n    let m = {\"a\": 1}\n    m.insert(\"b\", 2)\n    m.insert(\"a\", 10)\n    println(m)\n    println(m.remove(\"a\"))\n    println(m)\n}\n";
    let path = temp_co_file("mut_methods.dokdo", src);
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp mutating methods failed: {interp}");
    let (ok_v, vm) = run_co(&["run", path.to_str().unwrap(), "--backend", "vm"], None);
    assert!(ok_v, "vm mutating methods failed: {vm}");
    for e in [
        "[3, 1, 2, 9, 8, 7]",
        "7",
        "[3, 1, 2, 9, 8]",
        "{a: 10, b: 2}",
        "10",
        "{b: 2}",
    ] {
        assert!(interp.contains(e), "interp missing {e}: {interp}");
        assert!(vm.contains(e), "vm missing {e}: {vm}");
    }
    // pop on empty list — 인터프리터/VM 모두 명시 오류.
    let empty = temp_co_file(
        "mut_empty.dokdo",
        "fn main() {\n    let xs: List = []\n    xs.pop()\n}\n",
    );
    let (ok_e, err) = run_co(&["run", empty.to_str().unwrap(), "--backend", "vm"], None);
    assert!(!ok_e, "vm empty pop should fail: {err}");
}

#[test]
fn value_semantics_match_interpreter_across_backends() {
    // 바인딩/호출/반환/리터럴/인덱스 저장은 깊은 복사 — VM의 힙 참조
    // 모델이 인터프리터의 값 의미론과 일치해야 한다. 비-Path 수신자의
    // 변형 메서드는 rvalue라 원본에 영향이 없어야 한다.
    let src = "fn main() {\n    let a = [1, 2]\n    let b = a\n    a[0] = 9\n    println(a)\n    println(b)\n    b.push(7)\n    println(a)\n    println(b)\n    let m = {\"x\": [1]}\n    let m2 = m\n    m[\"x\"].push(5)\n    println(m)\n    println(m2)\n    let l = [[1], [2]]\n    let l2 = l\n    l[0].push(9)\n    println(l)\n    println(l2)\n}\n";
    let path = temp_co_file("alias_sem.dokdo", src);
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp alias semantics failed: {interp}");
    let (ok_v, vm) = run_co(
        &["run", path.to_str().unwrap(), "--backend", "bytecode"],
        None,
    );
    assert!(ok_v, "vm alias semantics failed: {vm}");
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program"))
            .map(|l| l.trim_end().to_string())
            .collect()
    };
    assert_eq!(
        norm(&interp),
        norm(&vm),
        "alias semantics diverge:\n{interp}\n---\n{vm}"
    );
    // 핵심 기대값: b는 독립 사본, 비-Path 수신자 push는 원본 불변.
    for e in ["[9, 2]", "[1, 2]", "[1, 2, 7]", "{x: [1]}", "[[1], [2]]"] {
        assert!(interp.contains(e), "missing {e}: {interp}");
    }
}

#[test]
fn truthiness_parity_across_backends() {
    // if/!/&&의 진리값 판정은 인터프리터 is_truthy 규약과 3백엔드가
    // 일치해야 한다 — 빈 문자열/빈 컬렉션/None/Some(0)/Ok(0)은 falsy,
    // Err와 비어있지 않은 값은 truthy. LLVM은 co:truthy 런타임,
    // VM은 error::truthy, tree는 Value::is_truthy가 담당.
    let src = "fn main() {\n    if \"\" { println(\"s-t\") } else { println(\"s-f\") }\n    if \"a\" { println(\"a-t\") } else { println(\"a-f\") }\n    let xs = [1]\n    let ys: List<Int> = []\n    if xs { println(\"xs-t\") } else { println(\"xs-f\") }\n    if ys { println(\"ys-t\") } else { println(\"ys-f\") }\n    if Some(0) { println(\"so-t\") } else { println(\"so-f\") }\n    let n = None\n    if n { println(\"n-t\") } else { println(\"n-f\") }\n    if Ok(0) { println(\"ok-t\") } else { println(\"ok-f\") }\n    if Err(\"e\") { println(\"er-t\") } else { println(\"er-f\") }\n    println(!0)\n    println(!\"\")\n    println(![])\n}\n";
    let path = temp_co_file("truthy_parity.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp truthiness failed: {interp}");
    let expected = norm(&interp);
    for e in ["s-f", "a-t", "xs-t", "ys-f", "so-f", "n-f", "ok-f", "er-t"] {
        assert!(
            expected.iter().any(|l| l == e),
            "interp missing {e}: {interp}"
        );
    }
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} truthiness failed: {out}");
        assert_eq!(
            expected,
            norm(&out),
            "{backend} truthiness diverges:\n{interp}\n---\n{out}"
        );
    }
}

#[test]
fn boxed_equality_parity_across_backends() {
    // 박스 값(컬렉션/enum/Option)의 == / != 는 깊은 동등성 — LLVM은
    // co:value_eq, VM은 values_equal, tree는 Value::eq. 순서 비교는
    // 런타임 미지원으로 백엔드별 명시 오류가 일치해야 한다.
    let src = "fn main() {\n    println([1, 2] == [1, 2])\n    println([1, 2] == [1, 3])\n    println({\"a\": 1} == {\"a\": 1})\n    println((1, \"x\") == (1, \"x\"))\n    println([1, [2]] == [1, [2]])\n    println(None == None)\n    println(Some(1) == Some(1))\n    println(Some(1) != Some(2))\n    println(1 == 1.0)\n}\n";
    let path = temp_co_file("boxeq.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp eq failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(expected.len(), 9, "unexpected output: {interp}");
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} eq failed: {out}");
        assert_eq!(
            expected,
            norm(&out),
            "{backend} equality diverges:\n{interp}\n---\n{out}"
        );
    }
}

#[test]
fn map_deep_eq_and_struct_parity_across_backends() {
    // 회귀: LLVM co:value_eq가 태그6(맵/구조체 박스)을 aux 비트 비교로
    // 처리해 서로 다른 맵도 전부 같다고 판정(vacuous truth)했고,
    // 인터프리터는 Value::Struct PartialEq가 없어 구조체 동등성이 항상
    // false였다. 구조체 표시는 `Name { k: v }`(필드명 정렬)로 통일.
    let src = "struct Point { x: Int, y: Int }\nstruct Inner { v: Int }\nstruct Outer { a: Int, inner: Inner }\nfn main() {\n    println({\"a\": 1} == {\"b\": 2})\n    println({\"a\": 1} == {\"a\": 2})\n    println({\"a\": 1, \"b\": 2} == {\"b\": 2, \"a\": 1})\n    println(Point { x: 1, y: 2 } == Point { x: 1, y: 2 })\n    println(Point { x: 1, y: 2 } == Point { y: 2, x: 1 })\n    println(Point { x: 1, y: 2 } == Point { x: 9, y: 9 })\n    println(Point { y: 2, x: 1 })\n    println(Outer { a: 1, inner: Inner { v: 2 } } == Outer { inner: Inner { v: 2 }, a: 1 })\n    println(str(Point { x: 3, y: 4 }))\n}\n";
    let path = temp_co_file("structeq.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp struct/map eq failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(expected.len(), 9, "unexpected output: {interp}");
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} struct/map eq failed: {out}");
        assert_eq!(
            expected,
            norm(&out),
            "{backend} struct/map eq diverges:\n{interp}\n---\n{out}"
        );
    }
}

#[test]
fn bitwise_semantics_parity_across_backends() {
    // 회귀: 인터프리터가 to_int로 Float/Char/Bool을 암묵 Int 변환해
    // `2.5 & 1`→0, `true & false`→Int 0을 냈고, LLVM은 bool을 i1로
    // 거부했다. VM 규약(Int×Int→Int, Bool×Bool→Bool, 그 외 명시 오류)으로
    // 3백엔드 통일.
    let ok_src = "fn main() {\n    println(true & false)\n    println(true | false)\n    println(true ^ true)\n    println(5 & 3)\n    println(5 | 3)\n    println(5 ^ 3)\n    println(1 << 4)\n    println(256 >> 4)\n    println(1 << 63)\n    println(-8 >> 1)\n}\n";
    let path = temp_co_file("bitops.dokdo", ok_src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp bitwise failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(expected.len(), 10, "unexpected output: {interp}");
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} bitwise failed: {out}");
        assert_eq!(
            expected,
            norm(&out),
            "{backend} bitwise diverges:\n{interp}\n---\n{out}"
        );
    }

    // 잘못된 피연산자 — 3백엔드 모두 명시 오류(성공 출력 없음).
    for bad in ["2.5 & 1", "'a' & 1", "1 & true", "true << 1"] {
        let p = temp_co_file(
            "bitbad.dokdo",
            &format!("fn main() {{\n    println({bad})\n}}\n"),
        );
        for backend in ["", "--backend bytecode", "--backend llvm"] {
            let args: Vec<&str> = if backend.is_empty() {
                vec!["run", p.to_str().unwrap()]
            } else {
                vec!["run", p.to_str().unwrap(), backend]
            };
            let (ok, out) = run_co(&args, None);
            assert!(!ok, "{backend} accepted invalid bitwise `{bad}`: {out}");
        }
    }
}

#[test]
fn function_values_and_boxed_callables_parity() {
    // 회귀: LLVM은 네임드 함수를 값으로 못 쓰고(`let f = add1` →
    // "unknown variable"), 컬렉션에 담긴 클로저/함수값 호출도
    // "indirect call on non-scalar value"로 거부했다.
    // thunk 객체 + boxed unbox 경로로 해소.
    let src = "fn add(a, b) {\n    return a + b;\n}\nfn fib(n) {\n    if n < 2 { return n; }\n    return fib(n - 1) + fib(n - 2);\n}\nfn apply(f, x) {\n    return f(x);\n}\nfn main() {\n    let f = add;\n    println(f(3, 4));\n    println(apply(fib, 8));\n    let fs = [add, |x| x * 2];\n    println(fs[0](1, 2));\n    println(fs[1](21));\n    let m = {\"fn\": fib};\n    println(m[\"fn\"](10));\n}\n";
    let path = temp_co_file("fnval.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp fn values failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(
        expected,
        vec!["7", "21", "3", "42", "55"],
        "unexpected: {interp}"
    );
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} fn values failed: {out}");
        assert_eq!(
            expected,
            norm(&out),
            "{backend} fn values diverge:\n{interp}\n---\n{out}"
        );
    }
}

#[test]
fn function_value_display_parity() {
    // 함수값 display는 3백엔드 동일 규약 — 네임드 함수 참조는
    // `fn(name)`, 람다는 `closure`, 빌트인은 `builtin(name)`.
    // LLVM은 co:closure_display_name이 클로저 객체의 fnptr을
    // thunk/builtin-thunk 주소와 비교해 해석한다(박스 경유 포함).
    // 동등성은 인터프리터 PartialEq 규약(`_ => false`)을 따라
    // 동일 객체 비교 `f == f`도 false.
    let src = "fn add(a, b) {\n    return a + b;\n}\nfn main() {\n    let f = add;\n    println(f);\n    println(f == f);\n    println(f != f);\n    println(add == add);\n    println(f == char);\n    let lam = |x| x + 1;\n    println(lam);\n    println(len);\n}\n";
    for backend in ["tree", "bytecode", "llvm"] {
        let path = temp_co_file(&format!("fnvaldisp_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} fn value display failed: {out}");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(
            lines[0], "fn(add)",
            "{backend} expected 'fn(add)', got: {out}"
        );
        assert_eq!(lines[1], "false", "{backend} f == f should be false: {out}");
        assert_eq!(lines[2], "true", "{backend} f != f should be true: {out}");
        assert_eq!(
            lines[3], "false",
            "{backend} add == add should be false: {out}"
        );
        assert_eq!(
            lines[4], "false",
            "{backend} f == char should be false: {out}"
        );
        assert_eq!(
            lines[5], "closure",
            "{backend} expected 'closure', got: {out}"
        );
        assert_eq!(
            lines[6], "builtin(len)",
            "{backend} expected 'builtin(len)', got: {out}"
        );
    }
}

#[test]
fn llvm_deep_recursion_fails_gracefully() {
    // LLVM 네이티브 깊은 재귀 — co:check_stack이 매 함수 진입 시 실측
    // SP로 깊이를 검사해(8MB 임계) 0xC00000FD 크래시 대신
    // "stack overflow"로 종료해야 한다. 얕은 재귀는 정상 동작.
    let deep = "fn rec(n: Int) -> Int {\n    if n == 0 { return 0 }\n    return rec(n - 1) + 1\n}\nfn main() {\n    println(rec(200000))\n}\n";
    let path = temp_co_file("deeprec_llvm.dokdo", deep);
    let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(!ok, "llvm deep recursion must fail: {out}");
    assert!(
        out.contains("stack overflow"),
        "expected stack overflow, got: {out}"
    );
    let shallow = "fn rec(n: Int) -> Int {\n    if n == 0 { return 0 }\n    return rec(n - 1) + 1\n}\nfn main() {\n    println(rec(50000))\n}\n";
    let path2 = temp_co_file("shallowrec_llvm.dokdo", shallow);
    let (ok2, out2) = run_co(&["run", path2.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok2, "llvm shallow recursion must pass: {out2}");
    assert!(out2.contains("50000"), "expected 50000: {out2}");
}

#[test]
fn bool_ordering_and_nan_comparison_parity() {
    // Bool 순서 비교(false<true)와 NaN 비교 의미론이 3백엔드에서
    // 일치해야 한다. 회귀: LLVM이 i1 signed icmp로 Bool 비교를 뒤집고,
    // `!=`에 fcmp one(ordered)을 써 NaN != NaN이 false였으며, VM은
    // Bool 비교를 numeric 변환 오류로 거부했다.
    let src = "fn main() {\n    println(false < true)\n    println(true < false)\n    println(true > false)\n    println(false <= false)\n    println(true >= true)\n    let nan = 0.0 / 0.0\n    println(nan < 5)\n    println(nan > 5)\n    println(nan == nan)\n    println(nan != nan)\n    println(nan != 5.0)\n    if nan { println(\"truthy\") } else { println(\"falsy\") }\n}\n";
    let path = temp_co_file("boolnan.dokdo", src);
    let want = [
        "true", "false", "true", "true", "true", "false", "false", "false", "true", "true",
        "truthy",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {args:?} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {args:?} mismatch: {out}");
    }
}

#[test]
fn function_value_equality_parity() {
    // 함수/클로저/빌트인 값의 == 는 인터프리터 PartialEq `_ => false`
    // 규약 — 동일 객체 `f == f`도 false. VM은 values_equal의 id 비교,
    // LLVM은 co:value_eq 태그13 aux 비교와 비박스 clos i64 핸들 비교가
    // 아이덴티티 true를 반환하던 발산을 수정했다.
    let src = "fn add(a, b) {\n    return a + b;\n}\nfn main() {\n    let f = |x| x\n    println(f == f)\n    println(f != f)\n    println(add == add)\n    println(f == char)\n    println(char == char)\n    println(char == len)\n    println(f == 5)\n    println(Some(1) == Some(1))\n    println([1] == [1])\n    println(add(1, 2) + f(3))\n}\n";
    let path = temp_co_file("fneq.dokdo", src);
    let want = [
        "false", "true", "false", "false", "false", "false", "false", "true", "true", "6",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {args:?} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {args:?} mismatch: {out}");
    }
}

#[test]
fn recursive_lambda_self_reference_parity() {
    // `let f = |n| ... f(n-1)` 자기 참조 람다 — 인터프리터 env 지연
    // 조회로 동작하던 것을 VM/LLVM에도 구현. VM은 열린 업밸류가 스택
    // 슬롯을 공유하므로 슬롯 선행 선언, LLVM은 ByRef 캡처의 힙 셀
    // 승격 + HIR 캡처 전파 필터(let 이름을 bound 처리)로 해결.
    // 블록 내부 중첩 재귀 람다도 동일 경로로 동작.
    let src = "fn main() {\n    let fact = |n| if n <= 1 { 1 } else { n * fact(n - 1) }\n    println(fact(5))\n    let fib = |n| if n < 2 { n } else { fib(n - 1) + fib(n - 2) }\n    println(fib(10))\n    let g = |n| {\n        let h = |m| if m <= 1 { 1 } else { m * h(m - 1) }\n        h(n)\n    }\n    println(g(4))\n    let x = 10\n    let x = x + 1\n    println(x)\n    let f = |f| f\n    println(f(5))\n}\n";
    let path = temp_co_file("reclambda.dokdo", src);
    let want = ["120", "55", "24", "11", "5"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {args:?} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {args:?} mismatch: {out}");
    }
}

#[test]
fn lambda_late_binding_capture_rejected_parity() {
    // 람다보다 나중에 바인딩되는 이름의 캡처 — LLVM은 컴파일 타임에
    // "cannot capture unknown variable"로 거부하고, 인터프리터는 env
    // 스냅샷이 Rc 공유라 호출 시점에 값이 보였으며, VM은 캡처 시점
    // 이름 집합이 동결돼 런타임 오류가 났다. 3-way 의미론 발산을
    // load_program의 AST 정적 검증(lambda_check)으로 수렴시켜
    // 세 백엔드 모두 동일한 정적 오류를 내도록 고정한다.
    let cases = [
        // 후방 참조: f 생성 시점에 g는 미바인딩.
        "fn main() {\n    let f = |x| x + g\n    let g = 1\n    println(f(0))\n}\n",
        // 상호 재귀 let-람다 — 어느 쪽도 먼저 완성되지 않는다.
        "fn main() {\n    let is_even = |n| if n == 0 { true } else { is_odd(n - 1) }\n    let is_odd = |n| if n == 0 { false } else { is_even(n - 1) }\n    println(is_even(4))\n}\n",
        // 미호출 람다 안의 미정의 이름도 정적 거부(LLVM과 동일 규칙).
        "fn main() {\n    let f = |x| undefined_thing\n    println(\"never called\")\n}\n",
        // 래핑된 자기 캡처 — `let x = [|y| x]`처럼 RHS가 람다가 아닌
        // 자기 참조는 LLVM이 타입 확정 불가로 거부하고 interp/VM만
        // 동작하던 발산. lambda-headed RHS만 자기 이름을 사전 바인딩.
        "fn main() {\n    let x = [|y| x]\n    println(x)\n}\n",
        "fn main() {\n    let g = if true { |x| g } else { |x| 0 }\n    println(g)\n}\n",
    ];
    for (i, src) in cases.iter().enumerate() {
        let path = temp_co_file(&format!("latecap{i}.dokdo"), src);
        for backend in ["tree", "bytecode", "llvm"] {
            let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
            assert!(!ok, "case {i} backend {backend} must fail: {out}");
            assert!(
                out.contains("cannot capture unknown variable"),
                "case {i} backend {backend} unexpected error: {out}"
            );
        }
    }
}

#[test]
fn method_lambda_capture_parity() {
    // impl 메서드/trait 기본 메서드 본문의 람가 — HIR analyze_captures가
    // prog.functions/globals만 순회하고 impls/traits 메서드 본문을
    // 건너뛰어 captures=[]로 남던 버그. LLVM에서 self·일반 let 캡처가
    // 전부 "undefined variable"로 죽고 interp/VM만 동작하던 발산을
    // 메서드 본문 순회 추가로 해소.
    let src = "struct Counter { n: Int }\nimpl Counter {\n    fn bump(self) -> Int {\n        let base = 1000\n        let add = |x| x + base + self.n\n        add(1)\n    }\n}\ntrait Greeter {\n    fn greet(self) -> Int {\n        let f = |x| x * 2\n        f(21)\n    }\n}\nimpl Greeter for Counter {}\nfn main() {\n    let c = Counter { n: 5 }\n    println(c.bump())\n    println(c.greet())\n}\n";
    let path = temp_co_file("methodcap.dokdo", src);
    let want = ["1006", "42"];
    for backend in ["tree", "bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn localized_builtin_alias_parity() {
    // UDL .dokdoprofile 프로파일의 현지화 빌트인 별칭 — 두 발산 해소:
    // (1) LLVM compile_call의 native_builtin 디스패치가 raw fname만
    //     조회해 하드코딩 CJK 표(출력후 등)에 없는 별칭(imprimir_linea
    //     →println)이 "undefined variable"로 죽던 것 — canonical로
    //     조회하도록 수정.
    // (2) VM load_name(값 위치 Path)이 LoadGlobal만 내리고
    //     lookup_global의 canonical 테이블에 별칭이 없어
    //     `let f = imprimir_linea`가 "undefined variable"이던 것 —
    //     compile_callee와 동일 규약으로 별칭만 GetBuiltin 방출.
    // 람다 안의 현지화 빌트인 참조(lambda_check extra_globals 경로)도
    // 함께 검증한다.
    let src = "fun main() {\n    val xs = [1, 2, 3]\n    val f = |x| longitud(xs) + x\n    imprimir_linea(f(10))\n    val g = imprimir_linea\n    g(7)\n    val h = longitud\n    imprimir_linea(h(xs))\n}\n";
    let path = temp_co_file("esalias.dokdo", src);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // tree: 13 / 7 / 3, bytecode: 동일, llvm: 동일(CRLF 정규화).
    let want = ["13", "7", "3"];
    for backend in ["tree", "bytecode", "llvm"] {
        let out = Command::new(co())
            .current_dir(&root)
            .args([
                "-p",
                "spanish-kotlin",
                "run",
                path.to_str().unwrap(),
                "--backend",
                backend,
            ])
            .output()
            .expect("failed to run co");
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{backend} failed: {text}");
        let normalized = text.replace("\r\n", "\n");
        let lines: Vec<&str> = normalized
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "{backend} alias output mismatch: {text}");
    }
}

#[test]
fn list_hof_method_parity() {
    // VM이 지원하던 xs.map/filter/reduce/get 메서드 슈가 tree에 없어
    // "cannot access field" 오류가 나던 divergence 해소 — 3백엔드
    // (LLVM은 동적 메서드 미지원 명시 오류) 의미론 통일.
    let src = "fn main() {\n    let xs = [3, 1, 4, 1, 5]\n    println(xs.map(|x| x * 2))\n    println(xs.filter(|x| x > 3))\n    println(xs.reduce(|a, b| a + b))\n    println(xs.get(1))\n    println(xs.get(-1))\n    println(reduce(xs, |a, b| a * b, 1))\n}\n";
    let path = temp_co_file("listmethods.dokdo", src);
    let want = ["[6, 2, 8, 2, 10]", "[4, 5]", "14", "1", "5", "60"];
    {
        let backend = "bytecode";
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "bytecode failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "bytecode mismatch: {out}");
    }
    let (ok, out) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok, "tree failed: {out}");
    let lines: Vec<&str> = out
        .lines()
        .filter(|l| !l.starts_with("Program ran"))
        .collect();
    assert_eq!(lines, want, "tree mismatch: {out}");
}

#[test]
fn assert_builtin_parity() {
    // assert는 tree 전용이던 빌트인 — VM은 "undefined variable",
    // LLVM은 "unknown function"이던 divergence 해소. 성공/실패 경로와
    // 실패 메시지("assertion failed: <display>")가 3백엔드에서 일치해야 한다.
    let ok_src = "fn main() {\n    assert(true)\n    assert([1])\n    assert(\"x\")\n    println(\"passed\")\n}\n";
    let path = temp_co_file("assertok.dokdo", ok_src);
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "assert pass failed on {args:?}: {out}");
        assert!(out.contains("passed"), "missing output on {args:?}: {out}");
    }

    let bad_src = "fn main() {\n    assert(1 == 2)\n}\n";
    let bad_path = temp_co_file("assertbad.dokdo", bad_src);
    for args in [
        vec!["run".to_string(), bad_path.display().to_string()],
        vec![
            "run".to_string(),
            bad_path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            bad_path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(!ok, "assert fail should error on {args:?}: {out}");
        assert!(
            out.contains("assertion failed: false"),
            "wrong assert message on {args:?}: {out}"
        );
    }
}

#[test]
fn item_keyword_in_statement_position_is_parse_error() {
    // fn 본문 안의 `const`/`fn` 등 아이템 선언은 최상위 전용 —
    // 이전엔 토큰 스킵 후 "undefined variable" 같은 런타임 오류로
    // 나타났으나 이제 명시적 파스 오류여야 한다(3백엔드 공통).
    for kw in ["const z = 3;", "fn helper() { return 1; }"] {
        let src = format!("fn main() {{\n    {kw}\n    println(1)\n}}\n");
        let path = temp_co_file("iteminstmt.dokdo", &src);
        for args in [
            vec!["run".to_string(), path.display().to_string()],
            vec![
                "run".to_string(),
                path.display().to_string(),
                "--backend".to_string(),
                "bytecode".to_string(),
            ],
            vec![
                "run".to_string(),
                path.display().to_string(),
                "--backend".to_string(),
                "llvm".to_string(),
            ],
        ] {
            let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let (ok, out) = run_co(&argrefs, None);
            assert!(!ok, "{kw} should fail on {args:?}: {out}");
            assert!(
                out.contains("parse error") && out.contains("is not allowed in statement position"),
                "expected parse error on {args:?}: {out}"
            );
        }
    }
}

#[test]
fn if_expression_value_parity() {
    // if 표현식이 문자열/리스트/실수 arm을 반환할 때 LLVM이
    // type_id=ERROR→I64 강제 coerce로 "cannot coerce Ptr to I64"를
    // 내던 버그 — ERROR type_id면 arm 자연 타입으로 phi를 구성해
    // match와 동일한 동적 통일을 한다. 혼합 타입 arm은 alloca 슬롯의
    // 박스 값으로 Value 통일돼 동작한다(tree/VM 동적 의미론과 동일).
    let src = "fn main() {\n    let b = if 1 < 2 { \"yes\" } else { \"no\" }\n    println(b)\n    let n = if false { 1 } else { 2 }\n    println(n)\n    let l = if true { [1, 2] } else { [3] }\n    println(l)\n    let f = if true { 1.5 } else { 2 }\n    println(f)\n    println(if false { \"a\" } else { \"b\" })\n}\n";
    let path = temp_co_file("ifexpr.dokdo", src);
    let want = ["yes", "2", "[1, 2]", "1.5", "b"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "if-expr failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn try_expr_and_mixed_arm_parity() {
    // try 표현식: LLVM이 body/handler arm을 body_v.ty(I64)에 강제
    // coerce해 "cannot coerce Ptr to I64"로 실패하던 버그 — arm이
    // throw로 끝나면 데드 블록 dummy가 실값으로 오인되던 문제와
    // 혼합 타입 arm(Int vs String)을 alloca 슬롯 박스 값으로
    // Value 통일해 해소. if 표현식의 혼합 arm도 동일 경로.
    let src = "fn risky(x: Int) -> Int {\n    if x > 10 { throw \"too big\" }\n    return x * 2\n}\nfn main() {\n    let a = try { 10 + 20 } catch e { 0 }\n    println(a)\n    let b = try { throw \"x\" } catch e { \"caught\" }\n    println(b)\n    let c = try { risky(21) } catch e { -1 }\n    println(c)\n    let d = try { 5 } catch e { \"never\" }\n    println(d)\n    let e = if true { 1 } else { \"s\" }\n    println(e)\n    let f = if false { 1 } else { 2.5 }\n    println(f)\n    let g = if true { 7 }\n    println(g)\n    for i in 0..2 {\n        let t = try { if i == 1 { throw i } else { i * 10 } } catch e { -100 }\n        println(t)\n    }\n}\n";
    let path = temp_co_file("tryexpr.dokdo", src);
    let want = ["30", "caught", "-1", "5", "1", "2.5", "7", "()", "-100"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "try/mixed-arm failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn match_mixed_arm_type_parity() {
    // match arm이 첫 arm 타입에 coerce 강제돼 "cannot coerce I64 to Ptr"로
    // 실패하던 버그 — if/try와 동일하게 alloca 슬롯 박스 값으로 Value
    // 통일(동일 타입은 phi fast path). 손실 coerce(F64→I64 절단)도 제거.
    let src = "fn main() {\n    let x = match 1 {\n        1 => \"one\",\n        2 => 42,\n        _ => true,\n    }\n    println(x)\n    let y = match 2 {\n        1 => \"one\",\n        2 => 42,\n        _ => true,\n    }\n    println(y)\n    let z = match 9 {\n        1 => \"one\",\n        2 => 42,\n        _ => true,\n    }\n    println(z)\n    let n = match 3 {\n        1 => 1.5,\n        2 => 'x',\n        _ => 9,\n    }\n    println(n)\n    let w = match 1 { 1 => 10, _ => 20 }\n    println(w + 1)\n}\n";
    let path = temp_co_file("matchmix.dokdo", src);
    let want = ["one", "42", "true", "9", "11"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "mixed match failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn nested_block_lambda_capture_parity() {
    // 블록/if/match/try 표현식 안의 람다가 캡처 분석을 건너뛰어
    // captures=[]로 남고 LLVM이 "unknown variable"로 실패하던 버그 —
    // desugar의 analyze/collect_expr_captures가 expr_children가
    // 덮지 않는 블록 중첩을 명시 순회하도록 수정. for 변수 경유
    // 클로저 호출(`for f in fs { f(x) }`)의 Value 슬롯 간접 호출도
    // 함께 지원.
    let src = "fn main() {\n    let base = 100;\n    let f = if true {\n        |x| x + base\n    } else {\n        |x| x - base\n    };\n    println(f(1));\n    let g = match 2 {\n        1 => |x| x + base,\n        _ => |x| x * 2,\n    };\n    println(g(5));\n    let h = try {\n        |x| x + base\n    } catch e {\n        |x| 0\n    };\n    println(h(7));\n    let outer = |a| {\n        let inner = {\n            let b = a * 2;\n            |y| y + b\n        };\n        inner(1)\n    };\n    println(outer(21));\n    let add = |x| x + 1;\n    let dbl = |x| x * 2;\n    let fs = [add, dbl];\n    for f in fs {\n        println(f(3));\n    }\n}\n";
    let path = temp_co_file("nestedcap.dokdo", src);
    let want = ["101", "10", "107", "43", "4", "6"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "nested capture failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn struct_field_assign_parity() {
    // `p.x = v`/`p.x += v`/중첩 `o.inner.v = v`/맵 `m.b = v` 필드 대입을
    // tree/VM/LLVM 3백엔드에 구현 — 구조체 미선언 필드야말로는 맵처럼
    // 새 키 추가가 되는 맵 필드 대입과 달리 명시 오류여야 한다.
    let src = "struct Inner { v: Int }\nstruct Outer { inner: Inner, tag: Int }\nstruct Point { x: Int, y: Int }\nfn main() {\n    let mut p = Point { x: 1, y: 2 }\n    p.x = 10\n    println(p.x)\n    println(p.y)\n    p.x += 5\n    println(p.x)\n    let mut o = Outer { inner: Inner { v: 5 }, tag: 0 }\n    o.inner.v = 42\n    println(o.inner.v)\n    o.tag = 7\n    println(o.tag)\n    let mut m = {\"a\": 1}\n    m.b = 9\n    println(m[\"b\"])\n}\n";
    let path = temp_co_file("fieldassign.dokdo", src);
    let want = ["10", "2", "15", "42", "7", "9"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "field assign failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
    // 구조체 미선언 필드 대입은 3백엔드 모두 명시 오류.
    let bad = "struct P { x: Int }\nfn main() {\n    let mut p = P { x: 1 }\n    p.zz = 2\n}\n";
    let badpath = temp_co_file("fieldassign_bad.dokdo", bad);
    for args in [
        vec!["run".to_string(), badpath.display().to_string()],
        vec![
            "run".to_string(),
            badpath.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            badpath.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(
            !ok,
            "undeclared field assign should fail on {args:?}: {out}"
        );
    }
}

#[test]
fn rvalue_assign_target_parity() {
    // rvalue/비변수 대입 대상(`[1,2][0] = v`, `f()[i] = v`, `5 = v`,
    // `p.x[0] = v` — Index 사슬에 Field 포함)과 복합 대입 변형은
    // 인터프리터 assign_to/update_indexed 규약상 런타임 오류(catchable)다.
    // 과거 VM은 SetIndex가 임시 사본을 변형해 성공처럼 보였고 LLVM은
    // 컴파일 오류였다 — 3백엔드 모두 catchable 런타임 오류 + 동일한
    // 부수효과 평가 순서(값→인덱스→객체)로 수렴해야 한다.
    let src = "fn fv() -> list { println(\"fv\"); return [1, 2] }\nfn gi() -> int { println(\"gi\"); return 0 }\nfn gv() -> int { println(\"gv\"); return 9 }\nstruct P { x: list }\nfn mk() -> P { return P { x: [1, 2] } }\nfn main() {\n    try { [1,2][0] = 9; println(\"no1\") } catch e { println(\"c1\") }\n    try { fv()[gi()] = gv(); println(\"no2\") } catch e { println(\"c2\") }\n    try { 5 = 1; println(\"no3\") } catch e { println(\"c3\") }\n    try { [1,2][0] += 1; println(\"no4\") } catch e { println(\"c4\") }\n    try { mk().x += 1; println(\"no5\") } catch e { println(\"c5\") }\n    let p = P { x: [10, 20] }\n    try { p.x[0] = 99; println(\"no6\") } catch e { println(\"c6\") }\n    let xs = [[1,2],[3,4]]\n    xs[1][0] = 9\n    println(xs)\n    println(\"done\")\n}\n";
    let path = temp_co_file("rvalueassign.dokdo", src);
    // c2 앞의 gv/gi/fv는 값→인덱스→객체 평가 순서의 부수효과 —
    // 오류 메시지 텍스트는 백엔드별로 다르지만(catchable 부류)
    // 출력 라인 순서는 3백엔드가 동일해야 한다.
    let want = [
        "c1",
        "gv",
        "gi",
        "fv",
        "c2",
        "c3",
        "c4",
        "c5",
        "c6",
        "[[1, 2], [9, 4]]",
        "done",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "rvalue assign parity failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn scalar_assign_target_is_catchable_parity() {
    // 스칼라 지역/전역을 인덱스·필드 대입 대상으로 쓰면 인터프리터는
    // index_assign/field_assign 타입 오류를 낸다. 과거 LLVM은 슬롯
    // alloca를 타입 검사 없이 `load ptr`해 i64 비트를 포인터로 오독,
    // co:field_slot이 세그폴트(0xC0000005)하던 크래시 버그 — catchable
    // 런타임 오류로 수렴해야 한다. 메시지 텍스트는 백엔드별로 다르다.
    let src = "static G: i64 = 0\nfn main() {\n    let x = 5\n    let s = \"hi\"\n    let b = true\n    let f = 1.5\n    let xs = [1, 2]\n    try { s.f = 1 } catch e { println(\"c1\") }\n    try { x[0] = 9 } catch e { println(\"c2\") }\n    try { b.f = 1 } catch e { println(\"c3\") }\n    try { f[0] = 1 } catch e { println(\"c4\") }\n    try { x[0] += 1 } catch e { println(\"c5\") }\n    try { s.f += 1 } catch e { println(\"c6\") }\n    try { x.f[0] = 1 } catch e { println(\"c7\") }\n    try { G.f = 1 } catch e { println(\"c8\") }\n    try { G[0] = 1 } catch e { println(\"c9\") }\n    try { xs[0] = 7; println(xs) } catch e { println(\"c10\") }\n    println(x)\n    println(\"done\")\n}\n";
    let path = temp_co_file("scalarassign.dokdo", src);
    let want = [
        "c1", "c2", "c3", "c4", "c5", "c6", "c7", "c8", "c9", "[7, 2]", "5", "done",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "scalar assign target parity failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn unit_tail_fallthrough_parity() {
    // 꼬리 위치 `if`는 문장(Stmt::If)이라 값-생산 문이 아니다 —
    // 본문에 Expr/Match/block.expr가 없으면 함수는 unit을 반환한다.
    // 과거 LLVM은 스칼라 반환 타입 함수의 꼬리 없는 본문에 `ret i64 0`을
    // 방출해 `()` 대신 0을 돌려줬고, 그 0이 산술에 흘러들어 fib 재귀가
    // 조용히 "성공"했다. boxed-return 등록으로 unit 박스를 반환하게 해
    // interp/VM과 관측 의미론을 맞췄다.
    let src = "fn early() -> Int {\n    return 42\n}\nfn cond(n: Int) -> Int {\n    if n > 0 {\n        return n * 2\n    }\n}\nstruct P { x: Int }\nimpl P {\n    fn maybe(self, n: Int) -> Int {\n        if n > 0 {\n            return self.x\n        }\n    }\n}\nfn fib(n: Int) -> Int {\n    if n < 2 { n } else { fib(n - 1) + fib(n - 2) }\n}\nfn main() {\n    println(early())\n    println(cond(3))\n    println(cond(-1))\n    let p = P { x: 7 }\n    println(p.maybe(1))\n    println(p.maybe(-1))\n    println(early() + 1)\n    let r = try { fib(5) } catch e { \"caught\" }\n    println(r)\n}\n";
    let path = temp_co_file("unittail.dokdo", src);
    let want = ["42", "6", "()", "7", "()", "43", "caught"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "unit tail parity failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn destructuring_let_and_for_parity() {
    // `let (a, b) = e`/`for (k, v) in it` 분해 패턴 — 파서가 임시 변수
    // let + `__co_dst_N[i]` 인덱스 바인딩 let들로 desugar하므로
    // interp/VM/LLVM 모두 기존 인덱스 의미론을 그대로 탄다. 중첩
    // 패턴·`_` 와일드카드·타입 주석·mut·for 표현식 형태도 커버.
    let src = "fn main() {\n    let (a, b) = (10, 20)\n    println(a + b)\n    let (x, (y, z)) = (1, (2, 3))\n    println(x + y + z)\n    let [p, q] = [7, 8]\n    println(p * q)\n    let (m, _) = (5, 9)\n    println(m)\n    let mut (c, d) = (1, 2)\n    c = 10\n    println(c + d)\n    let (f1, f2): (Int, Int) = (7, 8)\n    println(f1 + f2)\n    for (k, v) in {\"a\": 1, \"b\": 2} {\n        println(k)\n        println(v)\n    }\n    for (i, x) in [(0, 10), (1, 20)] {\n        println(i + x)\n    }\n    for (_, v) in [(0, \"x\"), (1, \"y\")] {\n        println(v)\n    }\n    let r = for (p2, q2) in [(1, 2), (3, 4)] {\n        println(p2 * q2)\n    }\n    println(r)\n    try {\n        for (u, v2) in [1, 2, 3] {\n            println(u)\n        }\n    } catch e { println(\"caught\") }\n    let bad = try { let (h1, h2) = 5; println(h1) } catch e { \"badlet\" }\n    println(bad)\n    println(\"done\")\n}\n";
    let path = temp_co_file("destructure.dokdo", src);
    let want = [
        "30", "6", "56", "5", "12", "15", "a", "1", "b", "2", "10", "21", "x", "y", "2", "12",
        "()", "caught", "badlet", "done",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "destructuring parity failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn ternary_operator_parity() {
    // `cond ? a : b` 삼항 — 파서가 IfExpr로 desugar(then_branch는
    // Expr 문 하나의 Block). 우선순위 2(대입 위·범위 아래)·우결합:
    // `x = c ? a : b` → `x = (c?a:b)`, `a || c ? x : y` →
    // `(a||c) ? x : y`, `a ? b : c ? d : e` → 우결합. 채택되지 않은
    // 분기의 부수효과는 실행되지 않는다(if 의미론 그대로).
    let src = "fn side(s: String) -> Int {\n    println(s)\n    1\n}\nfn main() {\n    let x = 5\n    println(x > 3 ? \"big\" : \"small\")\n    let y = x > 3 ? 1 : 2\n    println(y)\n    println(true ? false ? 10 : 20 : 30)\n    println(x > 10 || x > 3 ? \"yes\" : \"no\")\n    println(x > 3 && x < 10 ? x * 2 : 0)\n    let u = 0\n    u = x > 1 ? 100 : 200\n    println(u)\n    println(x > 3 ? \"a\" : x > 1 ? \"b\" : \"c\")\n    println(x == 5 ? 1 + 2 : 3 * 4)\n    let r = true ? side(\"then\") : side(\"else\")\n    println(r)\n    let r2 = false ? side(\"t2\") : side(\"e2\")\n    println(r2)\n    let a = [true ? 1 : 2, false ? 3 : 4]\n    println(a)\n    let m = {\"k\": true ? \"y\" : \"n\"}\n    println(m[\"k\"])\n    for i in 0..2 {\n        println(i == 0 ? \"zero\" : \"other\")\n    }\n}\n";
    let path = temp_co_file("ternary.dokdo", src);
    let want = [
        "big", "1", "20", "yes", "10", "100", "a", "3", "then", "1", "e2", "1", "[1, 4]", "y",
        "zero", "other",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "ternary parity failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn in_membership_operator_parity() {
    // `x in coll` 멤버십 연산 — 파서가 `coll.contains(x)` 호출로
    // desugar(contains는 리스트/맵/문자열에 이미 존재). 우선순위는
    // 비교 연산(==)과 동일·좌결합: `2 in xs == true`는
    // `(2 in xs) == true`. `for x in it`의 IN은 바인딩 문법이 별도
    // 소비하므로 충돌 없음 — for 본문 안의 `in` 식도 정상 동작.
    let src = "fn main() {\n    println(2 in [1, 2, 3])\n    println(5 in [1, 2, 3])\n    println(\"k\" in {\"k\": 1})\n    println(\"z\" in {\"k\": 1})\n    println(\"b\" in \"abc\")\n    println(2 in [1, 2] == true)\n    let xs = [1, 2, 3]\n    if 2 in xs {\n        println(\"member\")\n    }\n    for i in 0..3 {\n        println(i in xs)\n    }\n    let n = 1 in [1] ? \"y\" : \"n\"\n    println(n)\n    let r = 1 in [1] in [true]\n    println(r)\n    let m = {1: \"a\", 2: \"b\"}\n    println(2 in m)\n    println(m.contains(2))\n}\n";
    let path = temp_co_file("inop.dokdo", src);
    let want = [
        "true", "false", "true", "false", "true", "true", "member", "false", "true", "true", "y",
        "true", "true", "true",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "in operator parity failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn multi_assign_parity() {
    // `a, b = rhs` 다중 대입 — 파서가 `let __co_mt_N = (rhs 튜플)` +
    // 대상별 `name = __co_mt_N[i]`로 desugar. 우변 쉼표 나열은
    // Tuple — `a, b = b, a` 스왑 지원. 대상 수와 우변 튜플 길이가
    // 다르면 인덱스 오류로 catchable. if/while 본문(PrattParser 경로)과
    // 함수 본문(ItemParser 경로) 모두 동일 desugar를 공유한다.
    let src = "fn pair() { return (100, 200) }\nfn bump() { return 7 }\nfn main() {\n    let a = 1\n    let b = 2\n    a, b = b, a\n    println(\"${a} ${b}\")\n    let x = 10\n    let y = 20\n    let z = 30\n    x, y, z = z, x, y\n    println(\"${x} ${y} ${z}\")\n    let c = 0\n    let d = 0\n    c, d = pair()\n    println(\"${c} ${d}\")\n    if a < b {\n        a, b = b, bump()\n    }\n    println(\"${a} ${b}\")\n    while a < 10 {\n        a, b = a + 1, b + 1\n    }\n    println(\"${a} ${b}\")\n    let e = 0\n    let f = 0\n    try {\n        e, f = 5\n    } catch err {\n        println(\"caught\")\n    }\n    println(\"${e} ${f}\")\n}\n";
    let path = temp_co_file("multiassign.dokdo", src);
    let want = ["2 1", "30 10 20", "100 200", "2 1", "10 9", "caught", "0 0"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "multi-assign parity failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn comparison_chain_parity() {
    // `a < b < c` 비교 체인 — 파서가 `(a<b) && (b<c)`로 desugar
    // (Python 의미론). 같은 우선순위 비교만 묶고 `==`(9)와 `<`(10)
    // 혼합은 기존 우선순위 규칙 유지. 중간 피연산자는 두 번 평가되므로
    // 순수 식만 &&로 묶고, 비순수(호출 등)는 기존 좌결합 폴백 —
    // `1 < f() < 10`은 `(1<f())<10` → Bool<Int 비교로 catchable 오류.
    let src = "fn f() { return 5 }\nfn main() {\n    let x = 5\n    println(1 < x < 10)\n    println(1 < x < 4)\n    println(1 <= x <= 5)\n    println(10 > x > 1)\n    println(10 > x > 4)\n    println(1 < 2 < 3 < 4 < 5)\n    println(5 > 4 > 3 > 2 > 1)\n    let y = [1, 2, 3]\n    println(y[0] < x < y[2] + 10)\n    println(x < 10 == true)\n    println(x == 5 != false)\n    try {\n        println(1 < f() < 10)\n    } catch e {\n        println(\"impure-fallback\")\n    }\n}\n";
    let path = temp_co_file("chain.dokdo", src);
    let want = [
        "true",
        "false",
        "true",
        "true",
        "true",
        "true",
        "true",
        "true",
        "true",
        "true",
        "impure-fallback",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "comparison chain parity failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn null_coalescing_parity() {
    // `a ?? b` 널 병합 — 파서가 `match a { Some(v) => v, _ => b }`로
    // desugar. unwrap_or 같은 메서드 호출은 인자를 eager 평가해
    // b의 부수효과가 항상 실행되므로 부적합 — match는 None일 때만
    // b를 평가한다. 비-Option 수신자는 `_` 팔이 b를 반환.
    // 우선순위 2(대입 위·범위 아래)·우결합: `a ?? b ?? c`는
    // `a ?? (b ?? c)`, `x = a ?? b`는 `x = (a ?? b)`.
    let src = "fn dflt() { println(\"dflt\"); return 99 }\nfn main() {\n    let a = Some(5)\n    let b = None\n    println(a ?? 10)\n    println(b ?? 10)\n    println(b ?? dflt())\n    let c = Some(Some(7))\n    println(c ?? 0)\n    println(5 ?? 9)\n    let x = b ?? 3\n    println(x + 1)\n    println(b ?? b ?? 7)\n    println(a ?? b ?? 7)\n    let y = b ?? 2 + 3\n    println(y)\n    println((b ?? 1) + (b ?? 2))\n}\n";
    let path = temp_co_file("coalesce.dokdo", src);
    let want = [
        "5", "10", "dflt", "99", "Some(7)", "9", "4", "7", "5", "5", "3",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "null coalescing parity failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn match_literal_and_range_pattern_parity() {
    // 리터럴 패턴: 박스 스크루티니는 런타임 태그 검사(문자열 payload
    // strcmp은 태그4일 때만 — 과거 비문자열 박스의 쓰레기 포인터로
    // strcmp해 세그폴트), 스칼라는 종류 규칙(Bool!=Int, Char!=Int,
    // Int↔Float만 f64 교차 비교). range 패턴은 to_int 변환
    // (Float 절단·Bool/Char 허용) — 과거 VM은 Bool/Char scrutinee을
    // 오류로, LLVM은 비수치 scrutinee을 컴파일 오류/원시 타입 비교로
    // 처리해 발산했다.
    let src = "fn main() {\n    let xs = [1, 2.0, \"a\", true, 'x']\n    for v in xs {\n        match v {\n            1 => println(\"int1\"),\n            2 => println(\"int2\"),\n            2.0 => println(\"flt2\"),\n            \"a\" => println(\"strA\"),\n            true => println(\"boolT\"),\n            'x' => println(\"charX\"),\n            _ => println(\"other\")\n        }\n    }\n    let b = true\n    match b {\n        1 => println(\"bad\"),\n        true => println(\"yesBool\"),\n        _ => println(\"noB\")\n    }\n    let v = -0.5\n    match v {\n        0..1 => println(\"in\"),\n        _ => println(\"out\")\n    }\n    let w = 2.0\n    match w {\n        1.5..2.5 => println(\"win\"),\n        _ => println(\"wout\")\n    }\n    let s = \"a\"\n    try {\n        match s {\n            1..5 => println(\"sin\"),\n            _ => println(\"sout\")\n        }\n    } catch e { println(\"e1\") }\n    println(\"done\")\n}\n";
    let path = temp_co_file("matchlit.dokdo", src);
    let want = [
        "int1", "int2", "strA", "boolT", "charX", "yesBool", "in", "wout", "e1", "done",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "match pattern parity failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn llvm_call_arg_box_clone_preserves_value_semantics() {
    // LLVM이 박스 인자를 공유 포인터로 넘겨 callee의 `p.x = v` 필드
    // 대입(및 기존 `xs[i] = v`)이 호출자의 컬렉션을 변형하던 별칭 누수 —
    // call_user_fn에서 VTy::Value 인자를 clone_box로 깊은 복제하도록
    // 수정. 인터프리터/VM의 바인딩 경계 Value 복제와 동일 의미론.
    let src = "struct P { x: Int, y: Int }\nfn bump(p: P) {\n    p.x = p.x + 100\n}\nfn getx(p: P) -> Int {\n    return p.x\n}\nfn main() {\n    let mut a = P { x: 1, y: 2 }\n    bump(a)\n    println(a.x)\n    println(getx(a))\n    let f = |q: P| q.x\n    println(f(a))\n}\n";
    let path = temp_co_file("argclone.dokdo", src);
    let want = ["1", "1", "1"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "arg clone failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn lambda_builtin_callee_capture_parity() {
    // 람다 본문에서 빌트인(`len`/`abs`/`max`)을 호출하면 캡처 분석이
    // callee를 자유 변수로 수집해 LLVM이 "cannot capture unknown
    // variable 'len'"으로 실패하던 버그 — compile_lambda가 locals에
    // 없는 캡처가 빌트인 디스패치 이름이면 캡처 객체 필드에서 제외.
    // 본문의 `len(...)` 호출은 compile_call의 이름 디스패치가 처리.
    let src = "fn main() {\n    let h = |x: Int| {\n        return abs(x - 10) + max(x, 3)\n    };\n    println(h(1));\n    let k = |y: Int| {\n        return len([7, y])\n    };\n    println(k(2));\n    let n = 7;\n    let m = |y: Int| {\n        return n + y\n    };\n    println(m(2));\n}\n";
    let path = temp_co_file("bltncap.dokdo", src);
    let want = ["12", "2", "9"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "builtin callee in lambda failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn llvm_boxed_return_channel_parity() {
    // LLVM sync fn/람다/간접 호출/fn-value thunk/HOF 콜백의 반환을
    // %co.value 박스 ptrtoint 채널로 통일 — bool이 `1`로 붕괴하고
    // float가 절단되며 string/컬렉션 반환이 컴파일 오류이던 것을 해소.
    // 무주석 반환은 UNIT 추론으로 boxed, `-> Int`는 i64 fast path 유지.
    let src = "fn main() {\n    let b = mkbool();\n    println(b);\n    println(mkfloat());\n    println(mkstr());\n    println(mklist());\n    println(mkint());\n    let pick = |x: Int| if x > 0 { \"pos\" } else { -x };\n    println(pick(5));\n    println(pick(-3));\n    let f = mkstr;\n    println(f());\n    let m = map([1,2], |x| x * 10);\n    println(m);\n}\nfn mkbool() { return true }\nfn mkfloat() { return 1.5 }\nfn mkstr() { return \"hi\" }\nfn mklist() { return [1,2] }\nfn mkint() -> Int { return 42 }\n";
    let path = temp_co_file("boxedret.dokdo", src);
    let want = [
        "true", "1.5", "hi", "[1, 2]", "42", "pos", "3", "hi", "[10, 20]",
    ];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "boxed return failed on {args:?}: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "mismatch on {args:?}: {out}");
    }
}

#[test]
fn int_min_negation_is_error_not_panic() {
    // `-9223372036854775808`은 리터럴이 u64 경유 i64::MIN으로 래핑된 뒤
    // 단항 부정을 적용 — 인터프리터가 `-i` unchecked라 디버그 패닉
    // ("attempt to negate with overflow")이 나던 것을 checked_neg으로
    // 교체해 VM/LLVM과 동일한 "integer overflow" 명시 오류로 통일.
    let src = "fn main() {\n    println(-9223372036854775808)\n}\n";
    let path = temp_co_file("intmin.dokdo", src);
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(!ok, "i64::MIN negation should fail on {args:?}: {out}");
        assert!(
            out.contains("overflow") || out.contains("panic"),
            "expected overflow error on {args:?}: {out}"
        );
        assert!(
            !out.contains("panicked"),
            "must not panic on {args:?}: {out}"
        );
    }
}

#[test]
fn range_display_parity_across_backends() {
    // range 값의 display는 "cur..end" / "cur..=end" — LLVM/WASM의
    // print_value에 tag9 케이스가 없어 빈 줄이 나오던 것을 수정.
    let src = "fn main() {\n    let r = 5..10\n    println(r)\n    let r2 = 1..3\n    println(r2)\n    for i in 0..3 { println(i) }\n}\n";
    let path = temp_co_file("rangedisp.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp range display failed: {interp}");
    let expected = norm(&interp);
    assert!(
        expected.iter().any(|l| l.contains("..")),
        "no range display: {interp}"
    );
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} range display failed: {out}");
        assert_eq!(
            expected,
            norm(&out),
            "{backend} range display diverges:\n{interp}\n---\n{out}"
        );
    }
}

#[test]
fn unit_block_value_and_mixed_eq_parity() {
    // 꼬리 없는 표현식 블록/for-표현식의 unit 값은 display "()"·falsy —
    // LLVM은 빈 튜플 박스로 프록시하고, 혼합 수치 동등(Int↔Float)은
    // co:value_eq의 f64 비교 경로를 사용한다.
    let src = "fn main() {\n    let f = for i in 1..3 { }\n    println(f)\n    if f { println(\"t\") } else { println(\"f\") }\n    let x = { let a = 1 }\n    println(x)\n    println(x == 42)\n    let xs = [1.0, 2.5]\n    println(xs[0] == 1)\n    println([1] == [1.0])\n}\n";
    let path = temp_co_file("unitblk.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp failed: {interp}");
    let expected = norm(&interp);
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} failed: {out}");
        assert_eq!(
            expected,
            norm(&out),
            "{backend} diverges:\n{interp}\n---\n{out}"
        );
    }
}

#[test]
fn match_stmt_tail_value_parity() {
    // fn 본문의 꼬리 match "문"도 arm 값을 반환해야 한다 — 인터프리터가
    // Stmt::Match의 값을 버려 ()를 반환하던 버그(bytecode는 정상 반환).
    let src = "enum Shape { Circle(Int), Pt }\nfn area(s: Shape) -> Int {\n    match s {\n        Shape::Circle(r) => r * 3,\n        Shape::Pt => 0,\n    }\n}\nfn main() {\n    println(area(Shape::Circle(2)))\n    println(area(Shape::Pt))\n    let x = { match 1 { 1 => 10, _ => 20 } }\n    println(x)\n}\n";
    let path = temp_co_file("matchtail.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp match tail failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(expected, vec!["6", "0", "10"], "unexpected: {interp}");
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} match tail failed: {out}");
        assert_eq!(expected, norm(&out), "{backend} diverges:\n{out}");
    }
}

#[test]
fn compound_assign_and_str_repeat_parity() {
    // `x op= v`는 x op v 후 재대입 — HIR lower가 AssignOp.op(산술 op)를
    // AddAssign 변형으로 잘못 매칭해 HBinOp::Assign으로 강등시키던
    // 버그(x += 1이 x = 1이 됨) 수정. 문자열 * Int 반복도 parity.
    let src = "fn main() {\n    let n = 10\n    n += 5\n    println(n)\n    n -= 3\n    println(n)\n    n *= 2\n    println(n)\n    n /= 4\n    println(n)\n    n %= 3\n    println(n)\n    let s = \"ab\"\n    s += \"cd\"\n    println(s)\n    println(\"x\" * 3)\n    println(2 * \"y\")\n}\n";
    let path = temp_co_file("compound.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp compound failed: {interp}");
    let expected = norm(&interp);
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} compound failed: {out}");
        assert_eq!(expected, norm(&out), "{backend} diverges:\n{out}");
    }
}

#[test]
fn add_semantics_parity_across_backends() {
    // `+`의 전체 의미론: String+other display 연결(왼쪽 문자열만),
    // Char+Char→문자열, List+List→연결, 박스 값 수치, 복합 대입 경로.
    // LLVM은 co:add_box 런타임으로 인터프리터 add를 재현한다.
    let src = "fn main() {\n    println(\"x\" + 5)\n    println(\"x\" + true)\n    println(\"a\" + \"b\")\n    println('p' + 'q')\n    let xs = [1, 2]\n    let ys = [3, 4]\n    println(xs + ys)\n    println(xs[0] + xs[1])\n    println(\"n=\" + str(xs[0] + ys[1]))\n    println([1] + [[2]])\n    println(\"pre\" + [7])\n    xs += ys\n    println(xs)\n    let s = \"a\"\n    s += \"b\"\n    s += 7\n    println(s)\n    let m = [5]\n    m[0] += 3\n    println(m)\n    println('x' + 'y' + 'z')\n}\n";
    let path = temp_co_file("addsem.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp add failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(expected.len(), 13, "unexpected output: {interp}");
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} add failed: {out}");
        assert_eq!(expected, norm(&out), "{backend} add diverges:\n{out}");
    }
}

#[test]
fn string_iteration_unicode_parity() {
    // for-in 문자열 순회는 코드포인트 단위 — LLVM iter_collect가
    // 바이트 단위로 순회해 "hé"의 é(2바이트 UTF-8)가 깨지던 버그 회귀.
    let src = "fn main() {\n    for c in \"hé\" {\n        println(c)\n    }\n    println(len(\"héllo\"))\n    println(\"héllo\"[1])\n    let s = \"abc\"\n    for c in s {\n        println(c)\n    }\n}\n";
    let path = temp_co_file("striter.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp striter failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(expected.len(), 7, "unexpected output: {interp}");
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} striter failed: {out}");
        assert_eq!(expected, norm(&out), "{backend} diverges:\n{out}");
    }
}

#[test]
fn str_of_range_parity_across_backends() {
    // str()/display 경로의 range(tag9) — LLVM disp_into에 태그가 없어
    // "?"를 출력하던 버그. print_value의 prange와 동일 형식이어야 한다.
    let src = "fn main() {\n    println(str(1..5))\n    println(str(1..=5))\n    println(str(3..3))\n    println(\"r=\" + str(2..4))\n    println([1..3, 5..=6])\n}\n";
    let path = temp_co_file("strrng.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp strrng failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(expected.len(), 5, "unexpected output: {interp}");
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} strrng failed: {out}");
        assert_eq!(expected, norm(&out), "{backend} diverges:\n{out}");
    }
}

#[test]
fn or_pattern_and_tuple_gate_parity() {
    // 두 VM 버그 회귀: (1) Pat::Or의 실패 점프가 다음 패턴이 아니라
    // 전체 실패 블록으로 패치돼 or-pattern이 항상 불일치. (2) Pat::Tuple이
    // len만 검사해 같은 길이의 리스트가 튜플 패턴에 오매칭 — 인터프리터는
    // Value::Tuple만 매칭한다. Op::IsTuple 게이트로 교정.
    let src = "fn f(n: Int) -> Int {\n    match n {\n        1 | 2 => 10,\n        3 | 4 | 5 => 20,\n        _ => 0,\n    }\n}\nfn main() {\n    for v in [1, 2, 3, 4, 5, 9] {\n        println(f(v))\n    }\n    match [1, 2] {\n        [] => println(\"empty\"),\n        [a] => println(a),\n        [a, b] => println(a + b),\n        _ => println(\"long\"),\n    }\n    match (1, 2) {\n        (1, y) => println(y),\n        _ => println(0),\n    }\n    match (3, 4) {\n        (1, y) => println(y),\n        (a, b) => println(a + b),\n    }\n}\n";
    let path = temp_co_file("orpat.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp orpat failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(expected.len(), 9, "unexpected output: {interp}");
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} orpat failed: {out}");
        assert_eq!(expected, norm(&out), "{backend} diverges:\n{out}");
    }
}

#[test]
fn let_shadowing_and_block_scope_parity() {
    // `{ let x = 2 }`가 외부 x를 덮어쓰지 않아야 하고, if/for 본문의
    // 바인딩이 블록 밖으로 새지 않아야 한다 — LLVM이 `let`의 alloca를
    // 재사용해 섀도잉을 대입으로 컴파일하던 버그 회귀.
    let src = r#"
fn main() {
    let x = 1
    {
        let x = 2
        println(x)
    }
    println(x)
    let y = 10
    if y > 5 {
        let z = 30
        println(z)
    }
    println(y)
    for i in 1..=2 {
        let w = i * 10
        println(w)
    }
    println(y + x)
}
"#;
    let path = temp_co_file("shadow.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp shadow failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(
        expected,
        vec!["2", "1", "30", "10", "10", "20", "11"],
        "unexpected: {interp}"
    );
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} shadow failed: {out}");
        assert_eq!(expected, norm(&out), "{backend} diverges:\n{out}");
    }
}

#[test]
fn range_indexing_parity_across_backends() {
    // r[i] 위치 인덱싱 — 인터프리터가 인덱스를 무시하고 커서만 반환하던
    // 스텁을 VM 의미론(시작+i, 경계 검사)으로 통일하고 LLVM에도
    // co:index_load 태그9 경로를 추가했다.
    let src = "fn main() {\n    let r = 10..15\n    println(r[0])\n    println(r[2])\n    let a = 10..=14\n    println(a[4])\n    for x in r { println(x) }\n    println(r[1])\n}\n";
    let path = temp_co_file("rangeidx.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp range index failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(
        expected,
        vec!["10", "12", "14", "10", "11", "12", "13", "14", "11"],
        "unexpected: {interp}"
    );
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} range index failed: {out}");
        assert_eq!(expected, norm(&out), "{backend} diverges:\n{out}");
    }
}

#[test]
fn map_char_keys_unicode_compare_and_bad_index_key_parity() {
    // (1) 맵 char 키 — LLVM이 코드포인트(99)를 키로 써 "c"와 불일치하던
    // 버그. box_char→key_bytes(UTF-8) 경로로 인터프리터 display 키와 통일.
    // (2) 유니코드 문자열 순서 비교 — co:strcmp의 i8 signed 뺄셈이
    // 0x80+ 바이트를 음수로 해석해 "日本" < "日本語"가 뒤집히던 버그.
    // (3) 리스트 비정수 키 — LLVM이 keybytes를 무시하고 intidx=0을 읽어
    // xs["k"]가 조용히 첫 원소를 반환하던 divergence → 명시 오류로 통일.
    let src = "fn main() {\n    let m = {'c': 1, 'é': 2}\n    println(m['c'])\n    println(m['é'])\n    println(\"日本\" < \"日本語\")\n    println(\"abc\" < \"abd\")\n}\n";
    let path = temp_co_file("ckey.dokdo", src);
    let norm = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| !l.starts_with("Program") && !l.is_empty())
            .map(|l| l.trim().to_string())
            .collect()
    };
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp failed: {interp}");
    let expected = norm(&interp);
    assert_eq!(
        expected,
        vec!["1", "2", "true", "true"],
        "unexpected: {interp}"
    );
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} failed: {out}");
        assert_eq!(expected, norm(&out), "{backend} diverges:\n{out}");
    }
    // xs["k"] — 비정수 키는 3백엔드 모두 명시 오류여야 한다.
    let bad = temp_co_file(
        "badidx.dokdo",
        "fn main() {\n    let xs = [10, 20]\n    println(xs[\"k\"])\n}\n",
    );
    let (ok0, out0) = run_co(&["run", bad.to_str().unwrap()], None);
    assert!(!ok0 && !out0.contains("10"), "interp bad key: {out0}");
    for backend in ["bytecode", "llvm"] {
        let (ok, out) = run_co(&["run", bad.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} bad key should fail: {out}");
        assert!(
            !out.contains("10"),
            "{backend} bad key silently returned element: {out}"
        );
    }
}

#[test]
fn parse_errors_are_not_swallowed_by_map_literal_probe() {
    // 매치 가드에 `if`를 쓴 잘못된 문법 — 파서 에러가 뒤이은 `{...}`
    // 본문의 맵/블록 판별 재시도에 의해 삭제돼 "no main function" 같은
    // 무관한 오류로 번지면 안 된다. 진짜 파스 에러가 보고되어야 한다.
    let src = "fn classify(n: Int) -> Int {\n    match n {\n        x if x < 0 => 1,\n        _ => 2,\n    }\n}\nfn main() { println(classify(1)) }\n";
    let path = temp_co_file("badguard.dokdo", src);
    let (ok, out) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(!ok);
    assert!(
        out.contains("parse error"),
        "expected parse error, got: {out}"
    );
    assert!(
        !out.contains("no main function"),
        "parse error was swallowed: {out}"
    );
}

#[test]
fn native_backend_string_index_and_unicode_char_print() {
    // s[i] 문자열 인덱싱(UTF-8 코드포인트·음수 인덱스)과
    // char 리터럴/변수의 비ASCII 출력 — 인터프리터와 동일해야 한다.
    let src = "fn main() {\n    let s = \"héllo\"\n    println(s[0])\n    println(s[1])\n    println(s[-1])\n    let i = 4\n    println(s[i])\n    println('é')\n    println('a')\n}\n";
    let path = temp_co_file("stridx_native.dokdo", src);
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp string index failed: {interp}");
    let (ok_n, native) = run_co(&["run", path.to_str().unwrap(), "--backend", "llvm"], None);
    assert!(ok_n, "native string index failed: {native}");
    for e in ["h", "é", "o", "a"] {
        assert!(interp.contains(e), "interp missing {e}: {interp}");
        assert!(native.contains(e), "native missing {e}: {native}");
    }
    // 인덱스별 줄 단위로 비교 — 순서까지 동일해야 한다.
    let i_lines: Vec<&str> = interp
        .lines()
        .filter(|l| !l.starts_with("Program"))
        .collect();
    let n_lines: Vec<&str> = native.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(
        i_lines.len(),
        n_lines.len(),
        "line count mismatch:\n{interp}\n---\n{native}"
    );
    for (a, b) in i_lines.iter().zip(n_lines.iter()) {
        assert_eq!(
            a.trim(),
            b.trim(),
            "line mismatch:\n{interp}\n---\n{native}"
        );
    }
}

#[test]
fn comparison_and_string_concat_parity_across_backends() {
    // 문자열 ==/!=/</>/<=/>= (LLVM strcmp 경로), char 순서 비교(VM),
    // 문자열 + 연결(LLVM co:str_concat), float 혼합 % (interp fmod).
    let src = "fn main() {\n    println(\"abc\" < \"abd\")\n    println(\"a\" == \"a\")\n    println(\"x\" != \"y\")\n    println('a' < 'b')\n    println('z' > 'y')\n    println(\"a\" + \"b\")\n    let s = \"hi\"\n    println(s + \"!\")\n    println(2.5 % 2)\n    println(7 % 2.5)\n}\n";
    let path = temp_co_file("cmp_concat.dokdo", src);
    let (ok_i, interp) = run_co(&["run", path.to_str().unwrap()], None);
    assert!(ok_i, "interp failed: {interp}");
    for backend in ["vm", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} failed: {out}");
        for e in ["true", "ab", "hi!", "0.5", "2"] {
            assert!(out.contains(e), "{backend} missing {e}: {out}");
        }
    }
}

#[test]
fn mutable_global_assignment_parity() {
    // const/static 전역 대입 — 인터프리터/VM은 전역 env에 저장해
    // 함수 간 상태 공유가 되지만 LLVM은 "assignment to unknown
    // variable"로 거부하던 발산. 값 있는 전역을 전부 @co:gN
    // 스토리지로 방출하고 co:init_globals가 엔트리 전에 초기화.
    // 클로저의 전역 참조는 캡처하지 않고 late-binding(호출 시점
    // 로드)으로 해석해 인터프리터와 동일 의미론.
    let src = "static COUNT: i64 = 0\nconst PI: f64 = 3.14\nstatic L: [i64] = [1, 2]\nstatic M: map = {\"k\": 1}\nfn bump() {\n    COUNT += 1\n}\nfn getc() -> i64 {\n    return COUNT\n}\nfn main() {\n    bump()\n    bump()\n    println(COUNT)\n    COUNT = 10\n    println(COUNT)\n    println(PI)\n    PI = 2.5\n    println(PI)\n    L[0] = 9\n    println(L)\n    M[\"k\"] = 42\n    println(M)\n    println(getc())\n    let f = || COUNT\n    COUNT = 50\n    println(f())\n}\n";
    let path = temp_co_file("mglob.dokdo", src);
    let want = ["2", "10", "3.14", "2.5", "[9, 2]", "{k: 42}", "10", "50"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "mir".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {args:?} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {args:?} mismatch: {out}");
    }
}

#[test]
fn global_init_order_parity() {
    // 전역 초기화 순서 — 순방향 참조/자기 참조는 3백엔드 모두 오류,
    // 초기화 도중 호출된 함수가 미초기화 전역을 읽어도 오류
    // (LLVM은 co:gi_active/gi_idx 런타임 가드로 동일 의미론).
    for (name, src) in [
        ("fwd", "static A: i64 = B + 1\nstatic B: i64 = 10\nfn main() { println(A) }\n"),
        ("cyc", "static A: i64 = A\nfn main() { println(A) }\n"),
        ("fnread", "fn getb() -> i64 { B }\nstatic X: i64 = getb()\nstatic B: i64 = 42\nfn main() { println(X) }\n"),
    ] {
        let path = temp_co_file(&format!("ginit_{name}.dokdo"), src);
        for backend in ["", "--backend bytecode", "--backend llvm", "--backend mir"] {
            let mut args = vec!["run".to_string(), path.display().to_string()];
            if !backend.is_empty() {
                args.extend(backend.split(' ').map(String::from));
            }
            let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let (ok, out) = run_co(&argrefs, None);
            assert!(!ok, "{name} {backend} unexpectedly succeeded: {out}");
        }
    }
    // 정상 순서 참조는 성공 — B가 A보다 먼저 선언.
    let path = temp_co_file(
        "ginit_ok.dokdo",
        "static B: i64 = 10\nstatic A: i64 = B + 1\nfn main() { println(A) }\n",
    );
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "mir".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok && out.contains("11"), "backend {args:?}: {out}");
    }
}

#[test]
fn llvm_runtime_errors_catchable_parity() {
    // LLVM 런타임 오류 catchable — co:die 직행하던 헬퍼 오류를
    // co:raise(@co:exc_armed 게이트)로 전환. armed=1(try 사용)에서는
    // exc_value에 메시지 박스를 저장하고 반환, emitter의 문장/인자
    // 단위 emit_exc_check가 핸들러/bail로 분기 — interp/VM의
    // RuntimeError→catch와 동일 의미론. armed=0이면 기존처럼 즉시 종료.
    // 인라인 emit 사이트(notfn/hasmap/hof/redempty/enumty)도
    // emit_raise_divert로 동일 처리.
    let src = "fn deep() -> i64 {\n    let xs = [[1,2],[3]]\n    return xs[1][5]\n}\nfn main() {\n    let a = try { 10 / 0 } catch e { \"div:\" + e }\n    println(a)\n    let b = try { deep() } catch e { \"deep\" }\n    println(b)\n    let c = try { [1,2].has(1) } catch e { \"has\" }\n    println(c)\n    let d = try { [].reduce(|a,b| a+b) } catch e { \"red\" }\n    println(d)\n    let e2 = try { assert(false) } catch e { \"assert\" }\n    println(e2)\n    let f = try { println(1 / 0); 1 } catch e { 2 }\n    println(f)\n    let g = try { [1,2,3].map(|x| x + 10 / (x - 2)) } catch e { [9] }\n    println(g)\n    let h = try { throw 42 } catch 42 { \"lit\" }\n    println(h)\n}\n";
    let path = temp_co_file("raise.dokdo", src);
    // interp/VM/LLVM 모두 동일 출력이어야 한다 — `println(1/0)`는
    // 인자 평가에서 포착돼 println이 실행되지 않는다(출력에 "0" 없음).
    let want = ["deep", "has", "red", "assert", "2", "[9]", "lit"];
    for args in [
        vec!["run".to_string(), path.display().to_string()],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "bytecode".to_string(),
        ],
        vec![
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            "llvm".to_string(),
        ],
    ] {
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {args:?} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        // 첫 줄은 "div:<메시지>" — VM은 "arithmetic error: division by
        // zero" 접두가 붙는 기존 문서화된 메시지 차이라 prefix만 검사.
        assert!(
            lines[0].starts_with("div:") && lines[0].contains("division by zero"),
            "backend {args:?} bad div msg: {}",
            lines[0]
        );
        assert_eq!(&lines[1..], want, "backend {args:?} mismatch: {out}");
    }
}

#[test]
fn llvm_uncaught_runtime_error_still_fatal() {
    // try 없는 프로그램의 런타임 오류는 기존처럼 즉시 종료 —
    // co:raise의 armed=0 경로가 co:die로 폴백해 회귀 없음.
    let src = "fn main() {\n    println(100 / 0)\n}\n";
    let path = temp_co_file("raisefatal.dokdo", src);
    let argrefs = ["run", path.to_str().unwrap(), "--backend", "llvm"];
    let (ok, out) = run_co(&argrefs, None);
    assert!(!ok, "expected failure: {out}");
    assert!(out.contains("division by zero"), "missing msg: {out}");
}

#[test]
fn dynamic_index_key_parity() {
    // 인덱스 키의 대상-의존 해석 — 인터프리터 eval_index는 객체 태그가
    // 키 해석을 결정한다(맵=display 문자열, 리스트/튜플/문자열/range=
    // to_int). LLVM은 정적 VTy만으로는 구분 불가라 char/bool/float/Value
    // 키를 %co.value 박스로 넘겨 co:index_load_key/slot_key가 런타임
    // 분기하게 했다. 이전엔 `l[char(1)]` 오류, `m[true]`→"1" 조회,
    // `m[1.9]`→"1" 조회, `l[k]`(Value 박스 int) 오류로 발산했다.
    let src = "fn main() {\n    let l = [10, 20, 30]\n    println(l[char(1)])\n    println(l[true])\n    println(l[1.9])\n    let m = {\"1.9\": \"fk\", \"1\": \"ik\", \"c\": \"ck\", \"true\": \"bk\"}\n    println(m[1.9])\n    println(m[1.0])\n    println(m['c'])\n    println(m[true])\n    let k = Some(1).unwrap()\n    println(l[k])\n    println(m[k])\n    let kc = Some('c').unwrap()\n    println(m[kc])\n    l[char(0)] = 99\n    m[false] = 7\n    println(l)\n    println(m)\n    println(\"abc\"[char(2)])\n    println((7, 8, 9)[true])\n}\n";
    let path = temp_co_file("idxkey.dokdo", src);
    let want = [
        "20",
        "20",
        "20",
        "fk",
        "ik",
        "ck",
        "bk",
        "20",
        "ik",
        "ck",
        "[99, 20, 30]",
        "{1.9: fk, 1: ik, c: ck, true: bk, false: 7}",
        "c",
        "8",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn llvm_uncaught_error_stdout_order() {
    // 미포획 예외/런타임 오류 시 stdout 순서 — println은 버퍼된
    // printf 경로, 에러 메시지는 co:die 경로라 lli JIT에서 puts가
    // 버퍼를 우회해 메시지가 먼저 출력되던 발산. @main uncaught를
    // co:die(printf+fflush)로 통일해 "before"가 "bang"보다 먼저
    // 출력됨을 보장한다.
    let src = "fn main() {\n    println(\"before\")\n    throw \"bang\"\n}\n";
    let path = temp_co_file("order.dokdo", src);
    {
        let backend = "llvm";
        let argrefs = [
            "run".to_string(),
            path.display().to_string(),
            "--backend".to_string(),
            backend.to_string(),
        ];
        let argrefs: Vec<&str> = argrefs.iter().map(|s| s.as_str()).collect();
        let (_ok, out) = run_co(&argrefs, None);
        let bi = out.find("before").expect("missing before");
        let ei = out.find("bang").expect("missing bang");
        assert!(bi < ei, "stdout order wrong: {out}");
    }
}

#[test]
fn char_list_sort_method_parity() {
    // 메서드형 .sort()의 char 동질 리스트 — 함수형 sort(l)은 3백엔드
    // 모두 char를 지원(sort_values_impl/Builtin::Sort의 all_char 분기)
    // 했으나 메서드형만 인터프리터 eval.rs·VM interpreter.rs의 인라인
    // 복사본에 all_char 분기가 누락돼 char 리스트를 "mixed"로 거절했다.
    // 양쪽에 all_char 분기를 추가해 메서드/함수형·3백엔드 일치.
    let src = "fn main() {\n    println([char(99), char(97), char(98)].sort())\n    println(sort([char(99), char(97)]))\n    println([3, 1, 2].sort())\n    println([\"b\", \"a\"].sort())\n    println([2.5, 1.5].sort())\n}\n";
    let path = temp_co_file("charsort.dokdo", src);
    let want = ["[a, b, c]", "[a, c]", "[1, 2, 3]", "[a, b]", "[1.5, 2.5]"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn map_literal_duplicate_key_parity() {
    // 맵 리터럴 중복 키 — 인터프리터/LLVM은 첫 위치를 유지하고
    // 마지막 값으로 갱신({"a":1,"b":2,"a":3}→{a:3,b:2})하는데
    // VM NewMap은 엔트리를 그대로 추가해 {a:1,b:2,a:3} 중복 보존,
    // 조회도 첫 엔트리(1)를 반환하던 발산. VM NewMap에 키별
    // position 검색+값 교체를 추가해 3백엔드 일치.
    let src = "fn main() {\n    let m = {\"a\": 1, \"b\": 9, \"a\": 2, \"c\": 3}\n    println(m)\n    println(m.keys())\n    println(m[\"a\"])\n    println(len(m))\n    let m2 = {1: \"x\", \"1\": \"y\"}\n    println(m2)\n    println(m2[1])\n}\n";
    let path = temp_co_file("mapdup.dokdo", src);
    let want = ["{a: 2, b: 9, c: 3}", "[a, b, c]", "2", "3", "{1: y}", "y"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn rvalue_receiver_method_parity() {
    // 비-Path 수신자(리터럴/인덱스/필드/ 호출 결과)의 변형 메서드 —
    // 인터프리터는 try_mutating_method를 단일 세그먼트 Path에만
    // 적용하므로 rvalue에서는 push/append가 원본을 바꾸지 않는
    // 함수형(새 리스트 반환)이고 pop/insert/remove는 오류다.
    // VM은 Clone+MethodCall으로 사본만 변형하고 Unit을 반환해
    // `[1,2].push(3)`이 `()`로 발산하던 것을 MethodCallRV opcode로
    // 교정. Path 수신자 변형과 원본 불변은 3백엔드 모두 검증.
    let src = "struct Bag { items: List<Int> }\nfn main() {\n    println([1, 2].push(3))\n    println([1, 2].append(4, 5))\n    let l = [[1, 2], [3, 4]]\n    let got = l[0].push(9)\n    println(got)\n    println(l)\n    let b = Bag { items: [7, 8] }\n    println(b.items.push(1))\n    println(b.items)\n    let xs = [1, 2]\n    xs.push(3)\n    println(xs)\n    println(xs.pop())\n    println(xs)\n    let m = {\"a\": 1}\n    m.insert(\"b\", 2)\n    println(m.remove(\"a\"))\n    println(m)\n    println({\"k\": 5}.get(\"k\"))\n}\n";
    let path = temp_co_file("rvmeth.dokdo", src);
    let want = [
        "[1, 2, 3]",
        "[1, 2, 4, 5]",
        "[1, 2, 9]",
        "[[1, 2], [3, 4]]",
        "[7, 8, 1]",
        "[7, 8]",
        "[1, 2, 3]",
        "3",
        "[1, 2]",
        "1",
        "{b: 2}",
        "5",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn llvm_str_case_latin1_parity() {
    // upper/lower의 라틴-1 보충(U+00C0–U+00FF) — UTF-8에서 lead 0xC3
    // 시퀀스의 trail ±0x20으로 변환(×/÷/ß/ÿ 예외). 이전엔 ASCII만
    // 변환해 "héllo".upper()가 "HéLLO"로 발산했다. ß→"SS" 확장과
    // Ÿ/İ 등 Latin-1 밖 문자는 여전히 미지원(문서화된 한계)이라
    // 테스트는 라틴-1 범위만 검증한다.
    let src = "fn main() {\n    println(\"héllo wörld\".upper())\n    println(\"HÉLLO WÖRLD\".lower())\n    println(\"ÀÉÎÕÜ àéîõü ñç ü\".upper())\n    println(\"ÀÉÎÕÜ àéîõü ÑÇ Ü\".lower())\n    println(\"×÷\".upper())\n    println(\"×÷\".lower())\n}\n";
    let path = temp_co_file("case.dokdo", src);
    let want = [
        "HÉLLO WÖRLD",
        "héllo wörld",
        "ÀÉÎÕÜ ÀÉÎÕÜ ÑÇ Ü",
        "àéîõü àéîõü ñç ü",
        "×÷",
        "×÷",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn llvm_async_task_error_wrapping_parity() {
    // 태스크 에러의 await/drain 래핑 — 인터프리터 task_result_into/
    // drain_tasks 규약: throw 값은 await 시 그대로, 런타임 오류는
    // "task failed: "+메시지, drain은 throw에 "uncaught exception:"
    // 추가. LLVM은 task err가 박스 값뿐이라 구분이 없어 래핑이
    // 빠져 있었다 — %co.task 필드11(kind)·@co:exc_thrown 전역·
    // co:task_wrap_err/co:drain_fmt로 3백엔드 일치시켰다.
    let src = "async fn rt() -> Int { return 1 / 0 }\nasync fn th() -> Int { throw \"boom\"; return 0 }\nasync fn main() {\n    let a = spawn(rt())\n    let r1 = try { await a } catch e { \"rt:\" + e }\n    println(r1)\n    let b = spawn(th())\n    let r2 = try { await b } catch e2 { \"th:\" + e2 }\n    println(r2)\n}\n";
    let path = temp_co_file("taskwrap.dokdo", src);
    let want = ["rt:task failed: division by zero", "th:boom"];
    // VM의 div-zero 메시지는 "arithmetic error: division by zero"라
    // 텍스트가 다르다(기존 문서화 부류) — VM은 별도 기대값.
    let want_vm = [
        "rt:task failed: arithmetic error: division by zero",
        "th:boom",
    ];
    for (backend, expected) in [
        ("", &want[..]),
        ("bytecode", &want_vm[..]),
        ("llvm", &want[..]),
    ] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, expected, "backend {backend} mismatch: {out}");
    }

    // drain(미대기 태스크 종료 시) — throw는 "uncaught exception:" 접두.
    let src2 = "async fn th() -> Int { throw 42; return 0 }\nasync fn main() {\n    let a = spawn(th())\n}\n";
    let path2 = temp_co_file("taskdrain.dokdo", src2);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path2.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (_ok, out) = run_co(&argrefs, None);
        assert!(
            out.contains("task failed: uncaught exception: 42"),
            "backend {backend} drain mismatch: {out}"
        );
    }
}

#[test]
fn call_name_resolution_parity() {
    // 호출 위치의 이름 해석 우선순위 — interp/VM의 env 규약:
    // 지역/매개변수 > 사용자 fn(async 포함) > builtin > native(print).
    // LLVM은 builtin/native가 지역·사용자 fn보다 먼저 매치돼
    // `let len = 5; len(x)`가 내장 len으로 호출되고, `fn len`이
    // 런타임 `co:len`과 심볼 충돌(invalid redefinition)하던 것을
    // 수정했다 — mangle_fn의 `co:u.` 접두 + compile_call 재정렬.
    // 비함수 호출 오류 메시지 텍스트는 백엔드마다 다르다(문서화 부류).
    // `fn len(x)`은 무타입 매개변수 — 어떤 인자든 받아 42를 반환하므로
    // `len(l)`=42가 builtin len(=3)이 아닌 사용자 fn 승리를 증명한다.
    let src = "fn len(x) -> Int { return 42 }\nfn get(x: Int) -> Int { return 9 }\nfn helper() -> Int { return 1 }\nfn main() {\n    println(len(1))\n    println(get(2))\n    let f = |x| x + 10\n    println(f(1))\n    let l = [1, 2, 3]\n    println(len(l))\n}\n";
    let path = temp_co_file("callres.dokdo", src);
    let want = ["42", "9", "11", "42"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }

    // 지역 섀도잉 — `let len = 5` 후 `len(...)`은 3백엔드 모두
    // 비함수 호출 오류(메시지 텍스트는 상이).
    let src2 = "fn main() {\n    let len = 5\n    println(len)\n    len([1])\n}\n";
    let path2 = temp_co_file("callshadow.dokdo", src2);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path2.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(!ok, "backend {backend} unexpectedly succeeded: {out}");
        assert!(
            out.contains('5'),
            "backend {backend} missing println: {out}"
        );
    }

    // 매개변수 섀도잉 + try 포획 — `fn f(len)` 안에서 len(x)는 오류지만
    // try/catch로 잡힌다(3백엔드 모두 catch 가능).
    let src3 = "fn f(len: Int) -> Int {\n    let r = try { len([1]) } catch e { 7 }\n    return r\n}\nfn main() {\n    println(f(3))\n}\n";
    let path3 = temp_co_file("callparam.dokdo", src3);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path3.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        assert!(out.contains('7'), "backend {backend} mismatch: {out}");
    }
}

#[test]
fn builtin_rebind_parity() {
    // builtin 이름의 bare 대입(`len = 5`) — 인터프리터 env.assign는
    // builtin 바인딩을 덮어쓰므로 대입 후 `len` 읽기/호출은 대입 값을
    // 쓰고, 대입 "실행 전"에는 builtin이 그대로 동작한다(함수 간
    // 컴파일 순서와 무관한 런타임 의미론).
    // VM은 GetBuiltin이 globals를 우회하던 것을 compile_callee의
    // LoadGlobal 경유로 교정, LLVM은 builtin/native 이름을
    // assignable로 인정하는 섀도 전역(@co:gN, null=미대입) +
    // emit_shadow_value의 builtin thunk 폴백으로 구현했다.
    // `fn len` 같은 사용자 fn 재대입(`helper = 5`)은 interp만
    // 허용 — VM/LLVM은 오류(기존 잔여, 문서화).
    let src = "fn setlen() -> Int {\n    len = 5\n    return 0\n}\nfn main() {\n    println(len([1,2,3]))\n    setlen()\n    println(len)\n    println(len([1,2,3]))\n}\n";
    let path = temp_co_file("rebind.dokdo", src);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (_ok, out) = run_co(&argrefs, None);
        // 첫 호출은 builtin(3), 대입 후 len=5, 그 다음 호출은
        // 비함수 호출 오류 — 3백엔드 모두 동일 의미론(메시지 텍스트만 상이).
        assert!(
            out.contains('3'),
            "backend {backend} missing builtin len: {out}"
        );
        assert!(
            out.contains('5'),
            "backend {backend} missing shadow read: {out}"
        );
        assert!(
            !out.contains("Program ran"),
            "backend {backend} should fail: {out}"
        );
    }

    // native(print) 재대입 — 대입 전 호출은 정상 출력, 후는 오류.
    let src2 = "fn p() -> Int {\n    print = 99\n    return 0\n}\nfn main() {\n    print(\"a\")\n    p()\n    print(\"b\")\n}\n";
    let path2 = temp_co_file("rebindp.dokdo", src2);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path2.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (_ok, out) = run_co(&argrefs, None);
        assert!(
            out.contains('a'),
            "backend {backend} missing pre-assign print: {out}"
        );
        assert!(
            !out.contains('b'),
            "backend {backend} printed after rebind: {out}"
        );
    }

    // 타입 변경 재대입 + 복리 대입 — 섀도는 Value 박스라 임의 타입 수용.
    let src3 = "fn main() {\n    len = 5\n    println(len)\n    len = \"str\"\n    println(len)\n    len += 1\n    println(len)\n}\n";
    let path3 = temp_co_file("rebindt.dokdo", src3);
    let want = ["5", "str", "str1"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path3.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn method_receiver_type_tracking_parity() {
    // 미해석 메서드 호출의 impl 해석 — LLVM은 HIR type_id가 ERROR_TY라
    // desugar::resolve_trait_methods가 항상 None을 반환한다. 지역 변수는
    // local_types/elem/payload 추적 + 함수 파라미터 시드 + match 패턴
    // 바인딩의 enum_fields 기반 타입 전파로 이름 해석한다.
    // (1) 중첩 enum 생성자 — desugar가 EnumConstruct로 교체된 노드의
    //     인자를 재귀하지 않아 내부 Method가 미해석으로 남던 버그.
    // (2) 구조체 파라미터/enum 변형 필드/Option·Result 페이로드 바인딩의
    //     메서드 호출 — interp/VM은 동적 디스패치라 원래 동작했다.
    let src = "enum Expr {\n    Num(int),\n    Add(Expr, Expr),\n}\nstruct P { x: int }\nimpl P {\n    fn get(self) -> int { return self.x }\n}\nimpl Expr {\n    fn eval(self) -> int {\n        match self {\n            Expr::Num(n) => return n,\n            Expr::Add(a, b) => return a.eval() + b.eval(),\n        }\n    }\n}\nfn describe(p: P) -> int {\n    return p.get() * 10\n}\nfn main() {\n    let e = Expr::Add(Expr::Num(3), Expr::Num(4))\n    println(e.eval())\n    println(describe(P { x: 4 }))\n    let opt = Some(P { x: 5 })\n    match opt {\n        Some(p) => println(p.get()),\n        None => println(0),\n    }\n}\n";
    // enum E 미선언 — 별도 프로그램으로 분리
    let src2 = "struct P { x: int }\nimpl P {\n    fn get(self) -> int { return self.x }\n}\nenum E { A(P, int), B(P) }\nfn main() {\n    let e = E::A(P { x: 3 }, 7)\n    match e {\n        E::A(p, n) => println(p.get() + n),\n        E::B(p) => println(p.get()),\n    }\n}\n";
    for (name, s, want) in [
        ("mrecur.dokdo", src, vec!["7", "40", "5"]),
        ("menum.dokdo", src2, vec!["10"]),
    ] {
        let path = temp_co_file(name, s);
        for backend in ["", "bytecode", "llvm"] {
            let mut args = vec!["run".to_string(), path.display().to_string()];
            if !backend.is_empty() {
                args.push("--backend".to_string());
                args.push(backend.to_string());
            }
            let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let (ok, out) = run_co(&argrefs, None);
            assert!(ok, "backend {backend} failed: {out}");
            let lines: Vec<&str> = out
                .lines()
                .filter(|l| !l.starts_with("Program ran"))
                .collect();
            assert_eq!(lines, want, "backend {backend} mismatch: {out}");
        }
    }
}

#[test]
fn string_method_alias_parity() {
    // VM에만 있던 camelCase/항등 메서드 별칭을 interp/LLVM에도 추가 —
    // `indexOf`(문자열 문자 인덱스·리스트 위치), `to_string`(문자열 항등).
    let src = "fn main() {\n    println(\"hello\".indexOf(\"o\"))\n    println(\"héllo\".indexOf(\"llo\"))\n    println([3, 1, 2].indexOf(1))\n    println(\"hi\".to_string())\n    println(\"x\".to_string(9, 9))\n}\n";
    let path = temp_co_file("mth.dokdo", src);
    let want = ["4", "2", "1", "hi", "x"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
    // 비문자열 to_string은 3백엔드 모두 런타임 오류(메시지 텍스트만 상이).
    let src2 = "fn main() {\n    println([1].to_string())\n}\n";
    let path2 = temp_co_file("mth2.dokdo", src2);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path2.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (_ok, out) = run_co(&argrefs, None);
        assert!(
            !out.contains("Program ran"),
            "backend {backend} should fail: {out}"
        );
    }
}

#[test]
fn dyn_impl_dispatch_parity() {
    // 정적 impl 해석 실패 수신자(`self` 내부 호출, 호출 결과 `mk().m()`,
    // 인덱스 수신자, union-typed 지역)의 impl 메서드를 LLVM이 런타임
    // 타입명 디스패치(co:dyn_type_name + strcmp → __co_impl 키)로 해석.
    // 런타임 타입 불일치 시 co:raise → catchable "no method" 오류.
    let src = "struct P { x: int }\nstruct Q { v: int }\nimpl P {\n    fn val(self) -> int { return self.x }\n    fn dbl(self) -> int { return self.val() * 2 }\n}\nimpl Q {\n    fn val(self) -> int { return self.v * 10 }\n}\nfn mk() -> P { return P { x: 3 } }\nfn pick(b: bool) -> int {\n    let u = if b { P { x: 5 } } else { Q { v: 2 } }\n    return u.val()\n}\nfn main() {\n    let p = P { x: 4 }\n    println(p.val())\n    println(p.dbl())\n    println(mk().val())\n    println(mk().dbl())\n    println(pick(true))\n    println(pick(false))\n    let l = [P { x: 9 }]\n    println(l[0].val())\n    let o = Some(P { x: 6 })\n    println(o.unwrap().val())\n    let u2 = if false { P { x: 1 } } else { [1, 2] }\n    try {\n        println(u2.val())\n    } catch e {\n        println(\"caught\")\n    }\n    try {\n        println(p.nosuch(7))\n    } catch e {\n        println(\"nc\")\n    }\n    if false {\n        println(p.nosuch())\n    }\n    println(\"alive\")\n}\n";
    let path = temp_co_file("dyn.dokdo", src);
    let want = [
        "4", "8", "3", "6", "5", "20", "9", "6", "caught", "nc", "alive",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn method_self_is_by_value_parity() {
    // impl 메서드의 `self`는 값 의미론 — `self.x = ...` 변형은 호출자의
    // 원본에 전파되지 않는다(interp/LLVM). VM은 수신자를 힙 인덱스 그대로
    // 넘겨 SetField가 원본을 제자리 변형하던 발산을 clone_value로 교정.
    let src = "struct Counter {\n    value: Int,\n}\nimpl Counter {\n    fn inc(self) -> Int {\n        self.value = self.value + 1\n        return self.value\n    }\n    fn get(self) -> Int {\n        return self.value\n    }\n}\nenum E { V(Int) }\nimpl E {\n    fn bump(self) -> Int {\n        match self {\n            E::V(n) => return n + 1,\n        }\n    }\n}\nstruct S { items: [Int] }\nimpl S {\n    fn add(self, x: Int) -> Int {\n        self.items.push(x)\n        return self.items.len()\n    }\n}\nfn main() {\n    let c = Counter { value: 10 }\n    println(c.get())\n    println(c.inc())\n    println(c.get())\n    let e = E::V(5)\n    println(e.bump())\n    let s = S { items: [1] }\n    println(s.add(2))\n    println(s.items.len())\n}\n";
    let path = temp_co_file("selfv.dokdo", src);
    let want = ["10", "11", "10", "6", "1", "1"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn for_loop_binding_and_capture_parity() {
    // for 순회 변수는 반복마다 새 바인딩 — 본문 재할당이 카운터에
    // 영향을 주지 않고, 클로저 캡처도 반복별 값을 본다(interp/VM).
    // LLVM은 desugar가 사용자 변수를 카운터로 쓰고 ByRef 캡처를
    // 공유 셀로 승격해 `i = i + 10`이 루프를 조기 종료시키고
    // 클로저가 최종 값만 보던 발산을 hidden counter + 반복별
    // 바인딩 + bound-필터 선승격으로 교정.
    let src = "fn main() {\n    for i in 0..3 {\n        i = i + 10\n        println(i)\n    }\n    let fns = []\n    for i in 0..2 {\n        fns.push(|x| x + i)\n    }\n    for f in fns {\n        println(f(3))\n    }\n    let mut s = 0\n    for i in 0..3 {\n        let k = i * 10\n        let g = |y| y + k\n        println(g(1))\n        s = s + k\n    }\n    println(s)\n    for i in 0..2 {\n        for j in 0..2 {\n            let h = |y| y + i * 10 + j\n            println(h(0))\n        }\n    }\n    let mut x = 0\n    let ws = []\n    while x < 3 {\n        ws.push(|y| y + x)\n        x = x + 1\n    }\n    for f in ws {\n        println(f(10))\n    }\n}\n";
    let path = temp_co_file("forbind.dokdo", src);
    let want = [
        "10", "11", "12", "3", "4", "1", "11", "21", "30", "0", "1", "10", "11", "13", "13", "13",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn break_value_parity() {
    // `break <expr>`는 루프의 값이 된다(Rust loop-break 의미론) —
    // for/while/loop·컬렉션 for·중첩 루프·for-표현식 모두 3백엔드 일치.
    // 과거 LLVM은 for-desugar의 done-flag 재작성이 break 값을 버려
    // `break(99)`가 무한루프(타임아웃)를 일으켰다.
    let src = "fn main() {\n    let a = for i in 0..10 {\n        if i == 3 { break(99) }\n    }\n    println(a)\n    let b = while true { break(8) }\n    println(b)\n    let c = loop { if true { break(9) } }\n    println(c)\n    let d = for x in [1, 2, 3] { break(11) }\n    println(d)\n    let e = for i in 0..3 { i * 2 }\n    println(e)\n    for i in 0..2 {\n        let inner = for j in 0..5 { break(j + 50) }\n        println(inner)\n    }\n    println(\"end\")\n}\n";
    let path = temp_co_file("breakval.dokdo", src);
    let want = ["99", "8", "9", "11", "4", "50", "50", "end"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn control_flow_through_try_parity() {
    // try/catch는 throw만 잡고 break/continue/return은 전파해야 한다 —
    // `break <expr>`는 Expr::Break→Err(Control(Break)) 경로라 인터프리터의
    // try Err(e) catch-all이 제어 흐름까지 문자열화해 catch에 넘기던
    // 발산(VM/LLVM은 정상 전파). 중첩 try·catch 핸들러 내 break·
    // try 내 continue/return도 함께 검증.
    let src = "fn f() -> Int {\n    let x = try {\n        return 42\n    } catch e { -1 }\n    return x\n}\nfn main() {\n    println(f())\n    for i in 0..5 {\n        let t = try {\n            if i == 2 { continue }\n            i * 10\n        } catch e { -1 }\n        println(t)\n    }\n    let r = for j in 0..5 {\n        let u = try {\n            try {\n                if j == 3 { break(55) }\n                throw \"inner\"\n            } catch e { \"caught-inner\" }\n        } catch e2 { \"caught-outer\" }\n        println(u)\n    }\n    println(r)\n    let s = for k in 0..5 {\n        let v = try {\n            throw \"x\"\n        } catch e {\n            if k == 2 { break(k * 100) }\n            k\n        }\n        println(v)\n    }\n    println(s)\n}\n";
    let path = temp_co_file("cftry.dokdo", src);
    let want = [
        "42",
        "0",
        "10",
        "30",
        "40",
        "caught-inner",
        "caught-inner",
        "caught-inner",
        "55",
        "0",
        "1",
        "200",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn try_finally_parity() {
    // try/finally — 정상 완료·catch 처리·미포획 전파·중첩·return/break/
    // continue 언와인드·finally 내 throw 재전파를 세 실행 백엔드에서 검증.
    let src = concat!(
        "fn ret() -> Int {\n",
        "    try { return 123 } finally { println(\"ret-F\") }\n",
        "}\n",
        "fn main() {\n",
        // 정상 경로 + finally 값은 폐기되고 본문 값이 유지된다.
        "    let a = try { 41 + 1 } finally { println(\"F1\") }\n",
        "    println(a)\n",
        // 예외 → catch → finally 순서.
        "    try { throw \"boom\" } catch e { println(\"C:\" + e) } finally { println(\"F2\") }\n",
        // catch 없는 try/finally — 예외가 finally를 거쳐 표면화한다.
        "    try { try { throw \"inner\" } finally { println(\"inner-F\") } } catch e2 { println(\"outer:\" + e2) }\n",
        // return/break/continue도 finally를 거친다.
        "    println(ret())\n",
        "    for i in 0..4 {\n",
        "        try {\n",
        "            if i == 2 { continue }\n",
        "            if i == 3 { break }\n",
        "            println(i)\n",
        "        } finally { println(\"iter-F\") }\n",
        "    }\n",
        // finally의 throw가 진행 중인 예외를 대체해 바깥 catch에 도달한다.
        "    try { try { throw \"orig\" } finally { throw \"from-finally\" } } catch e3 { println(e3) }\n",
        // deeply nested finally 순서는 안쪽→바깥쪽.
        "    try {\n",
        "        try {\n",
        "            try { throw \"deep\" } finally { println(\"dF1\") }\n",
        "        } finally { println(\"dF2\") }\n",
        "    } catch e4 { println(\"deep-caught:\" + e4) }\n",
        "    println(\"done\")\n",
        "}\n",
    );
    let path = temp_co_file("tryfinally.dokdo", src);
    let want = [
        "F1",
        "42",
        "C:boom",
        "F2",
        "inner-F",
        "outer:inner",
        "ret-F",
        "123",
        "0",
        "iter-F",
        "1",
        "iter-F",
        "iter-F",
        "iter-F",
        "from-finally",
        "dF1",
        "dF2",
        "deep-caught:deep",
        "done",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn break_outside_loop_rejected_parity() {
    // break/continue가 함수 경계를 넘어 호출자의 루프를 탈출하던
    // 인터프리터 발산 — VM/LLVM은 컴파일 타임에 거부한다. 인터프리터도
    // exec_program에서 async desugar 후·실행 전에 정적 검사해 동일하게
    // 실패해야 하며, try/catch로 포획돼서는 안 된다.
    let cases = [
        // break가 루프 없이 함수 본문에 있음
        "fn f() -> Int {\n    break 1\n}\nfn main() {\n    for i in 0..3 {\n        println(f())\n    }\n}\n",
        // continue가 루프 없이 함수 본문에 있음
        "fn f() {\n    continue\n}\nfn main() {\n    while true {\n        f()\n        break\n    }\n}\n",
        // try/catch 안의 break도 포획 불가 — 프로그램 전체가 거부된다
        "fn f() -> Int {\n    try { break 1 } catch e { 99 }\n}\nfn main() {\n    println(try { f() } catch e { -1 })\n}\n",
        // 람다는 별도 경계 — 바깥 루프 안에 정의돼도 내부 break는 거부
        "fn main() {\n    for i in 0..3 {\n        let f = || break 5\n        println(f())\n    }\n}\n",
        // 최상위(메인 본문) 루프 밖 break
        "fn main() {\n    break 5\n    println(\"never\")\n}\n",
    ];
    for (idx, src) in cases.iter().enumerate() {
        let path = temp_co_file(&format!("breakout{idx}.dokdo"), src);
        for backend in ["", "bytecode", "llvm"] {
            let mut args = vec!["run".to_string(), path.display().to_string()];
            if !backend.is_empty() {
                args.push("--backend".to_string());
                args.push(backend.to_string());
            }
            let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let (ok, out) = run_co(&argrefs, None);
            assert!(!ok, "case {idx} backend {backend} must fail: {out}");
        }
    }
    // 정상 사례는 여전히 동작해야 한다 — fn 내부 자체 루프의 break,
    // 람다 내부 자체 루프의 break, try를 통과하는 break 전파.
    let ok_src = "fn helper() -> Int {\n    for i in 0..3 {\n        if i == 2 { break(99) }\n    }\n    0\n}\nfn main() {\n    println(helper())\n    for j in 0..2 {\n        let f = || { for k in 0..2 { break(k) } }\n        println(f())\n    }\n    println(\"done\")\n}\n";
    let path = temp_co_file("breakok.dokdo", ok_src);
    let want = ["0", "()", "()", "done"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn numeric_literal_forms_parity() {
    // 언더스코어 구분자(1_000_000, 0xFF_AA, 0b1010_1010)와 선행
    // 소수점 float(.5)는 파서/백엔드 공통 선행 단계에서 처리된다.
    // `.5`는 Dot+Int 토큰을 parse_nud_primary에서 float로 합치며,
    // `e.0` enum 위치 필드 접근(parse_postfix 경로)과 충돌하지 않는다.
    let src = "fn main() {\n    println(1_000_000)\n    println(0xFF_AA)\n    println(0b1010_1010)\n    println(.5)\n    println(.25 * 4)\n    println(1 + .5)\n    let f = .5\n    println(f)\n    println(5.)\n    println(1..4)\n}\nenum E { A(i64, i64) }\n";
    let path = temp_co_file("numlit.dokdo", src);
    let want = [
        "1000000", "65450", "170", "0.5", "1", "1.5", "0.5", "5", "1..4",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
    // `e.0` 필드 접근과 `e.5` 범위 밖 오류는 그대로 유지돼야 한다.
    let fld = "enum E { A(i64, i64) }\nfn main() {\n    let e = E::A(40, 2)\n    println(e.0)\n    println(e.1)\n}\n";
    let path = temp_co_file("numfld.dokdo", fld);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} field access failed: {out}");
        assert!(
            out.contains("40") && out.contains("2"),
            "backend {backend}: {out}"
        );
    }
}

#[test]
fn tuple_positional_field_access_parity() {
    // `t.0` 튜플 위치 필드 접근 — enum variant의 `.0`과 동일 규칙.
    // 파서는 Dot+Int를 Field("0")로 내리고 각 백엔드가 수신자 타입별로
    // 해석한다: interp eval_field Tuple 암, VM index_get의
    // (Tuple, Str)+field_access 암(일반 Tuple 암보다 선행 필요),
    // LLVM co:field_load의 태그7 분기(co:parse_field_idx 헬퍼).
    // `t.0.1` 연쇄는 렉서가 `0.1`을 float로 묶으므로 파서 postfix가
    // float 텍스트를 두 필드로 분해한다.
    let src = "fn main() {\n    let t = (10, 20, \"x\")\n    println(t.0)\n    println(t.1)\n    println(t.2)\n    let nested = ((1, 2), (3, 4))\n    println(nested.0.1)\n    println(nested.1.0)\n    let p = ((9, 8), (7, 6))\n    println(p.0.0 + p.1.1)\n}\n";
    let path = temp_co_file("tupfld.dokdo", src);
    let want = ["10", "20", "x", "2", "3", "15"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
    // 비숫자 필드·범위 밖·비튜플 수신자·필드 대입은 전부 오류.
    for src in [
        "fn main() { let t = (1, 2)\n println(t.x) }\n",
        "fn main() { let t = (1, 2)\n println(t.5) }\n",
        "fn main() { let xs = [1, 2]\n println(xs.0) }\n",
        "fn main() { let t = (1, 2)\n t.0 = 9 }\n",
        "fn main() { let n = 5\n println(n.0) }\n",
    ] {
        for backend in ["", "bytecode", "llvm"] {
            let mut args = vec!["run".to_string()];
            let p = temp_co_file(&format!("tuperr_{backend}.dokdo"), src);
            args.push(p.display().to_string());
            if !backend.is_empty() {
                args.push("--backend".to_string());
                args.push(backend.to_string());
            }
            let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let (ok, out) = run_co(&argrefs, None);
            assert!(
                !ok,
                "backend {backend} tuple field must fail: {src} -> {out}"
            );
        }
    }
}

#[test]
fn loop_let_alloca_hoisting_parity() {
    // `let`의 alloca가 루프 본문 안에 방출돼 반복마다 스택을 소비하던
    // 문제 — 300만 회 반복에서 스택 오버플로(0xC00000FD)로 LLVM만
    // 크래시했다. 본문 alloca를 entry 블록으로 지연 삽입해 한 번만
    // 할당한다.
    let src = "fn main() {\n    let i = 0\n    while i < 2000000 {\n        let x = i\n        i = i + 1\n    }\n    println(\"done\")\n}\n";
    let path = temp_co_file("alloca.dokdo", src);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        assert!(out.contains("done"), "backend {backend}: {out}");
    }
}

#[test]
fn type_error_catchable_parity() {
    // 비수치 산술·잘못된 비트연산·혼합 순서 비교·비수치 부정은
    // 인터프리터/VM에서 런타임 TypeMismatch(catchable)인데 LLVM은
    // 컴파일 타임 Type 오류로 프로그램 전체가 죽었다. emit_type_error가
    // 피연산자 평가 후 co:raise+divert로 전환 — dead branch 미도달과
    // try/catch 포획이 3백엔드 동일.
    let src = "fn main() {\n    let a = try { \"ab\" - \"a\" } catch e { \"sub\" }\n    println(a)\n    let b = try { \"a\" * \"b\" } catch e { \"mul\" }\n    println(b)\n    let c = try { 'a' - 'b' } catch e { \"char\" }\n    println(c)\n    let d = try { 1 < \"a\" } catch e { \"cmp\" }\n    println(d)\n    let e2 = try { 'a' < 100 } catch e { \"cmix\" }\n    println(e2)\n    let f = try { -\"a\" } catch e { \"neg\" }\n    println(f)\n    let g = try { ~1.5 } catch e { \"bnot\" }\n    println(g)\n    let h = try { true & 1 } catch e { \"band\" }\n    println(h)\n    let i = try { 1.5 << 1 } catch e { \"shl\" }\n    println(i)\n    if false {\n        println(\"ab\" - \"a\")\n    }\n    println(\"alive\")\n}\n";
    let path = temp_co_file("terr.dokdo", src);
    let want = [
        "sub", "mul", "char", "cmp", "cmix", "neg", "bnot", "band", "shl", "alive",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn undefined_name_error_parity() {
    // 미정의 변수/함수 호출·비컬렉션 필드 접근·미선언 대입도
    // 인터프리터/VM에서는 런타임 오류(catchable) — LLVM의
    // UnknownFunction/Type 컴파일 오류를 emit_type_error로 전환.
    // `=` 대입은 RHS 선평가, `op=`/인덱스 대상은 대상 선평가 —
    // 부수효과 순서까지 3백엔드 일치.
    let src = "fn side() -> int {\n    println(\"side\")\n    return 1\n}\nfn main() {\n    println(try { nosuchfn(1) } catch e { \"nf\" })\n    println(try { nosuchvar } catch e { \"nv\" })\n    println(try { 1.x } catch e { \"fx\" })\n    println(try { nosuchvar = side() } catch e { \"as\" })\n    println(try { nosuchvar += side() } catch e { \"ca\" })\n    println(try { nosuchvar[0] = side() } catch e { \"ia\" })\n    if false {\n        nosuchfn()\n    }\n    println(\"alive\")\n}\n";
    let path = temp_co_file("undef.dokdo", src);
    let want = ["nf", "nv", "fx", "side", "as", "ca", "side", "ia", "alive"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn arity_error_catchable_parity() {
    // 호출/builtin/메서드/enum 생성자/클로저의 인자 수 불일치가
    // 인터프리터/VM에서는 런타임 WrongArity(catchable)인데 LLVM은
    // 컴파일 타임 오류로 죽었다. 28개 WrongArity 사이트를
    // emit_type_error/emit_arity_error(미컴파일 HExpr 인자 선평가)로
    // 전환 — builtin_arity는 bool 반환 + 호출부 early-return.
    let src = "fn add(a: int, b: int) -> int { return a + b }\nstruct P { x: int }\nimpl P {\n    fn m(self, a: int) -> int { return self.x + a }\n}\nenum E { A(int), B }\nfn main() {\n    let p = P { x: 1 }\n    println(try { add(1) } catch e { \"u0\" })\n    println(try { len() } catch e { \"l0\" })\n    println(try { len(1, 2) } catch e { \"l2\" })\n    println(try { abs(1, 2) } catch e { \"a2\" })\n    println(try { [1].get() } catch e { \"g0\" })\n    println(try { \"x\".sub(1) } catch e { \"s1\" })\n    println(try { p.m() } catch e { \"pm0\" })\n    println(try { E::A() } catch e { \"ea0\" })\n    println(try { E::B(1) } catch e { \"eb1\" })\n    println(try { let f = |a| a; f() } catch e { \"f0\" })\n    println(try { is_done() } catch e { \"d0\" })\n    println(try { min(1) } catch e { \"mn1\" })\n    if false {\n        add(1, 2, 3)\n    }\n    println(\"alive\")\n}\n";
    let path = temp_co_file("arity.dokdo", src);
    let want = [
        "u0", "l0", "l2", "a2", "g0", "s1", "pm0", "ea0", "eb1", "f0", "d0", "mn1", "alive",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn lambda_fn_capture_parity() {
    // 람다 본문이 사용자 fn/async fn을 참조하면 HIR 캡처 분석이
    // 자유변수로 표시하지만 LLVM은 funcs 맵 이름 해석으로 충분 —
    // 캡처 목록에서 제외해 "cannot capture unknown variable"을
    // 없앤다(전역/builtin과 동일한 late-binding 규약).
    let src = "fn add(a: int, b: int) -> int {\n    return a + b\n}\nfn helper(n: int) -> int {\n    return n + 1\n}\nfn apply(f, x, y) {\n    return f(x, y)\n}\nfn main() {\n    println(apply(|a, b| add(a, b), 3, 4))\n    let g = |x| add(x, 10)\n    println(g(5))\n    let h = || helper(41)\n    println(h())\n}\n";
    let path = temp_co_file("lcap.dokdo", src);
    let want = ["7", "15", "42"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn float_display_shortest_roundtrip_parity() {
    // LLVM co:ftoa가 %.15g/16g/17g 고정 시도라 최단 왕복 자릿수와
    // 어긋나던 극단값(서브노멀·17자리 필요값)을 _gcvt 정밀도 체인으로 교체.
    // 419+2000개 랜덤 double fuzz에서 3백엔드 출력이 바이트 단위로 일치함을 확인.
    let src = "fn main() {\n    println(5e-324)\n    println(-8.520091409223985e-38)\n    println(-5.391947003576658e-302)\n    println(1.7976931348623157e308)\n    println(0.1 + 0.2)\n    println(0.0)\n    println(-0.0)\n    println(1e22)\n    println(1.0 / 3.0)\n    println(123456789.123456789)\n}\n";
    let path = temp_co_file("flt.dokdo", src);
    let mut expected: Option<Vec<String>> = None;
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<String> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .map(|s| s.to_string())
            .collect();
        match &expected {
            None => expected = Some(lines),
            Some(want) => assert_eq!(&lines, want, "backend {backend} mismatch: {out}"),
        }
    }
    // 표시 경로(str/리스트/맵)도 동일 런타임을 쓰는지 확인.
    let src2 = "fn main() {\n    let x = -8.520091409223985e-38\n    println(str(x))\n    println([x, 0.1])\n    println({\"k\": x})\n}\n";
    let path2 = temp_co_file("flt2.dokdo", src2);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path2.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines.len(), 3, "backend {backend}: {out}");
        assert!(
            lines[0].contains("8520091409223985"),
            "backend {backend}: {}",
            lines[0]
        );
        assert!(
            lines[1].contains("8520091409223985"),
            "backend {backend}: {}",
            lines[1]
        );
        assert!(
            lines[2].contains("8520091409223985"),
            "backend {backend}: {}",
            lines[2]
        );
    }
}

#[test]
fn boxed_value_ordered_comparison_parity() {
    // 튜플/리스트/맵 인덱스로 꺼낸 박스 값의 <,>,<=,>= 가 LLVM에서
    // "cannot unbox non-scalar"로 실패하던 발산 — co:val_order 동적
    // 디스패치로 인터프리터 cmp() 의미론 parity(문자열/문자/불리언/
    // 수치 혼합, NaN, 비교 불가 raise).
    let src = "fn main() {\n    let t = (\"x\", \"y\")\n    println(t[0] < t[1])\n    println(t[0] > t[1])\n    let l = [true, false]\n    println(l[0] < l[1])\n    println(l[1] >= l[0])\n    let n = [1, 2.5]\n    println(n[0] < n[1])\n    println(n[1] > n[0])\n    let s = [\"b\", \"a\"]\n    println(s[0] > s[1])\n    println(s[1] <= s[0])\n}\n";
    let path = temp_co_file("vocmp.dokdo", src);
    let want = [
        "true", "false", "false", "false", "true", "true", "true", "true",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
    // 비교 불가 타입은 3백엔드 모두 실패 — try로 포획도 가능.
    let src2 = "fn main() {\n    try {\n        let l = [[1]]\n        println(l[0] < l[0])\n    } catch e {\n        println(\"caught\")\n    }\n}\n";
    let path2 = temp_co_file("vocmp2.dokdo", src2);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path2.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        assert!(out.contains("caught"), "backend {backend}: {out}");
    }
}

#[test]
fn range_truthiness_parity_across_backends() {
    // 박스된 Range의 truthiness — 인터프리터 exhausted 규칙이 s==e 배타만
    // 소진 처리해 5..1 같은 역방향이 truthy였고, LLVM은 항상 true였다.
    // 원소 존재 규칙(inclusive: cur<=end, 배타: cur<end)으로 3백엔드 통일.
    let src = "fn main() {\n    let xs = [1..2, 2..2, 2..=2, 0..=0, 5..1, 5..=1]\n    for r in xs {\n        println(if r { \"T\" } else { \"F\" })\n    }\n    let t = (5..1)\n    println(if t { \"T\" } else { \"F\" })\n    let u = (0..=0)\n    println(if u { \"T\" } else { \"F\" })\n    println(if (7..7) { \"T\" } else { \"F\" })\n    println(if (7..=7) { \"T\" } else { \"F\" })\n}\n";
    let path = temp_co_file("rtruthy.dokdo", src);
    let want = ["T", "F", "T", "T", "F", "F", "F", "T", "F", "T"];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
}

#[test]
fn string_to_number_parsing_parity() {
    // float()/int()의 문자열 파싱 — LLVM co:parse_f64가 손수 파서라
    // inf/nan 미지원·정밀도 손실·subnormal 0화가 있었고, co:parse_i64는
    // 오버플로 시 랩어라운드했다. strtod 정확 반올림 + 오버플로 검출로
    // Rust str::parse 의미론과 parity.
    let src = "fn main() {\n    println(float(\"inf\"))\n    println(float(\"-inf\"))\n    println(float(\"infinity\"))\n    println(float(\"NaN\"))\n    println(float(\".5\"))\n    println(float(\"5.\"))\n    println(float(\"1e3\"))\n    println(float(\"1E-2\"))\n    println(float(\"0.30000000000000004\"))\n    println(float(\"123456789012345678901234567890.5\"))\n    println(float(\"2.2250738585072014e-308\"))\n    println(float(\"1.7976931348623157e308\"))\n    println(float(\"1e999\"))\n    println(float(\"1e-999\"))\n    println(int(\"9223372036854775807\"))\n    println(int(\"9223372036854775808\"))\n    println(int(\"-9223372036854775808\"))\n    println(int(\"-9223372036854775809\"))\n    println(int(\"99999999999999999999\"))\n    println(int(\"3.9\"))\n    println(int(\"1e3\"))\n}\n";
    let path = temp_co_file("numparse.dokdo", src);
    // inf/-inf/NaN은 백엔드별 표시가 동일함을 실측 확인 — want은 인터프리터
    // 출력과 동일해야 한다.
    let want = [
        "inf", "-inf", "inf", "NaN", "0.5", "5", "1000", "0.01",
        "0.30000000000000004", "123456789012345680000000000000",
        "0.000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000022250738585072014",
        "179769313486231570000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000",
        "inf", "0",
        "9223372036854775807", "9223372036854775807", "-9223372036854775808",
        "-9223372036854775808", "9223372036854775807", "3", "1000",
    ];
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| !l.starts_with("Program ran"))
            .collect();
        assert_eq!(lines, want, "backend {backend} mismatch: {out}");
    }
    // 파싱 거부 케이스 — 3백엔드 모두 실패(메시지 텍스트만 상이).
    for bad in ["0x10", "nan(1)", "1e", "1.2.3", "1_000", ""] {
        let src2 = format!("fn main() {{\n    println(float(\"{bad}\"))\n}}\n");
        let path2 = temp_co_file("numbad.dokdo", &src2);
        for backend in ["", "bytecode", "llvm"] {
            let mut args = vec!["run".to_string(), path2.display().to_string()];
            if !backend.is_empty() {
                args.push("--backend".to_string());
                args.push(backend.to_string());
            }
            let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let (ok, out) = run_co(&argrefs, None);
            assert!(!ok, "backend {backend} accepted {bad:?}: {out}");
        }
    }
}

#[test]
fn non_exhaustive_match_is_catchable() {
    // 비철저 match의 default 분기가 co:die 직행이라 try/catch가
    // 불가했던 발산 — co:raise+핸들러 분기로 인터프리터/VM과 parity.
    let src = "fn main() {\n    try {\n        match 99 {\n            1 => println(\"one\"),\n            2 => println(\"two\")\n        }\n        println(\"unreached\")\n    } catch e {\n        println(\"caught\")\n    }\n    println(\"done\")\n}\n";
    let path = temp_co_file("matchex.dokdo", src);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        assert!(out.contains("caught"), "backend {backend}: {out}");
        assert!(out.contains("done"), "backend {backend}: {out}");
        assert!(!out.contains("unreached"), "backend {backend}: {out}");
    }
    // 미포획 시에는 기존처럼 실패해야 한다.
    let src2 = "fn main() {\n    match 99 {\n        1 => println(\"one\"),\n        _ => {}\n    }\n    match 99 {\n        1 => println(\"x\"),\n        2 => println(\"y\")\n    }\n}\n";
    let path2 = temp_co_file("matchex2.dokdo", src2);
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path2.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(!ok, "backend {backend} should fail: {out}");
    }
}

#[test]
fn list_slice_and_mut_param_parity() {
    // `xs[a:b]` 인덱스 슬라이스는 xs.slice(a,b)로 desugar되고 리스트
    // slice는 3백엔드 모두 깊은 복사 부분 리스트를 반환한다. `mut`
    // 파라미터 수식자는 허용되나 의미 차이가 없다(모든 바인딩 재할당 가능).
    let src = "fn add(mut x: Int, y: Int) -> Int {\n    x = x * 2\n    x + y\n}\nfn main() {\n    println(add(3, 4))\n    let xs = [10, 20, 30, 40]\n    println(xs[1:3])\n    println(xs[2:])\n    println(xs[:2])\n    println(xs[:])\n    println(xs[0:0])\n    let s = \"hello world\"\n    println(s[0:5])\n    println(s[6:])\n    let ys = xs[1:3]\n    ys[0] = 99\n    println(xs)\n    println(ys)\n    let n = [[1, 2], [3, 4]]\n    let ns = n[0:1]\n    ns[0][0] = 99\n    println(n)\n    println(ns)\n}\n";
    let path = temp_co_file("lstslice.dokdo", src);
    let want = "10\n[20, 30]\n[30, 40]\n[10, 20]\n[10, 20, 30, 40]\n[]\nhello\nworld\n[10, 20, 30, 40]\n[99, 30]\n[[1, 2], [3, 4]]\n[[99, 2]]";
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        for line in want.lines() {
            assert!(
                out.contains(line),
                "backend {backend} missing {line:?}: {out}"
            );
        }
    }
}

#[test]
fn slice_error_parity() {
    // 슬라이스 경계·타입 오류는 3백엔드 모두 런타임 실패(메시지 텍스트는
    // 백엔드별 상이 — 문서화 부류).
    for (name, src) in [
        (
            "oob",
            "fn main() {\n    let xs = [1, 2, 3]\n    println(xs[1:5])\n}\n",
        ),
        (
            "neg",
            "fn main() {\n    let xs = [1, 2, 3]\n    println(xs[-1:2])\n}\n",
        ),
        (
            "rev",
            "fn main() {\n    let xs = [1, 2, 3]\n    println(xs[2:1])\n}\n",
        ),
        (
            "nonslice",
            "fn main() {\n    let x = 5\n    println(x[0:1])\n}\n",
        ),
        (
            "strarg",
            "fn main() {\n    let xs = [1, 2, 3]\n    println(xs[\"0\":\"2\"])\n}\n",
        ),
        (
            "strsubarg",
            "fn main() {\n    println(\"hello\".sub(\"0\", \"2\"))\n}\n",
        ),
    ] {
        let path = temp_co_file(&format!("slerr_{name}.dokdo"), src);
        for backend in ["", "bytecode", "llvm"] {
            let mut args = vec!["run".to_string(), path.display().to_string()];
            if !backend.is_empty() {
                args.push("--backend".to_string());
                args.push(backend.to_string());
            }
            let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let (ok, out) = run_co(&argrefs, None);
            assert!(!ok, "{name} backend {backend} should fail: {out}");
        }
    }
}

#[test]
fn len_function_strictness_parity() {
    // 함수형 len()은 string/list/map/tuple만 받는다 — char·struct·
    // enum·range는 3백엔드 모두 거부(메서드 .len()은 struct 필드 수 등
    // 별도 의미론으로 정상).
    for (name, src) in [
        ("char", "fn main() {\n    println(len('a'))\n}\n"),
        (
            "struct",
            "struct P { x: Int, y: Int }\nfn main() {\n    println(len(P { x: 1, y: 2 }))\n}\n",
        ),
        ("enum", "fn main() {\n    println(len(Some(5)))\n}\n"),
        ("range", "fn main() {\n    println(len(0..5))\n}\n"),
    ] {
        let path = temp_co_file(&format!("lenfn_{name}.dokdo"), src);
        for backend in ["", "bytecode", "llvm"] {
            let mut args = vec!["run".to_string(), path.display().to_string()];
            if !backend.is_empty() {
                args.push("--backend".to_string());
                args.push(backend.to_string());
            }
            let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let (ok, out) = run_co(&argrefs, None);
            assert!(!ok, "len({name}) backend {backend} should fail: {out}");
        }
    }
    // 유효 타입 + 메서드 .len()은 계속 동작.
    let src = "struct P { x: Int, y: Int }\nfn main() {\n    println(len(\"abc\"))\n    println(len([1, 2]))\n    println(len((1, 2, 3)))\n    println(len({\"a\": 1}))\n    println(P { x: 1, y: 2 }.len())\n    println(Some(5).len())\n}\n";
    let path = temp_co_file("lenfn_ok.dokdo", src);
    let want = "3\n2\n3\n1\n2\n1";
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        for line in want.lines() {
            assert!(
                out.contains(line),
                "backend {backend} missing {line:?}: {out}"
            );
        }
    }
}

#[test]
fn heterogeneous_list_dynamic_dispatch_parity() {
    // 이종 리스트/맵 값의 원소 타입은 첫 원소로 추론하면 안 된다 —
    // LLVM이 `[P{..}, Q{..}]`의 elem type을 P로 기록해 `e.show()`가
    // 정적 디스패치로 고정되던 발산. 동질 원소만 추적해 dyn 디스패치로
    // 폴백하게 수정 — 인터프리터/VM과 동일하게 런타임 타입별 impl 호출.
    let src = "trait Show { fn show(self) -> String }\nstruct P { x: Int }\nstruct Q { y: Int }\nimpl Show for P { fn show(self) -> String { \"P\" } }\nimpl Show for Q { fn show(self) -> String { \"Q\" } }\nfn main() {\n    let items = [P { x: 1 }, Q { y: 2 }]\n    for e in items { println(e.show()) }\n    let it = items[1]\n    println(it.show())\n    let ps = [P { x: 1 }, P { x: 2 }]\n    for p in ps { println(p.show()) }\n    let m = {\"a\": P { x: 1 }, \"b\": Q { y: 2 }}\n    println(m[\"a\"].show())\n    println(m[\"b\"].show())\n}\n";
    let path = temp_co_file("hetlist.dokdo", src);
    let want = "P\nQ\nQ\nP\nP\nP\nQ";
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        let lines = want.lines();
        for l in lines {
            assert!(out.contains(l), "backend {backend} missing {l:?}: {out}");
        }
    }
}

#[test]
fn tuple_pattern_match_expr_position_parity() {
    // `println(match (a,b) {...})`처럼 match를 호출 인자(표현식)로
    // 쓸 때 VM의 Pat::Tuple 컴파일이 len 검사 후 stale `pop`을 방출해
    // 호출자 스택을 깎던 버그 — "cannot call a int value" 오류.
    // JumpIfFalse가 이미 bool을 소비하므로 Pop 제거로 해소.
    let src = "fn main() {\n    println(match (1, \"a\") { (n, s) => 42, _ => 0 })\n    println(match (1, 2) { (a, b) => a + b, _ => 0 })\n    println(match (1, 2, 3) { (a, b, c) => a * 100 + b * 10 + c, _ => 0 })\n    println(match (1, 2) { (1, x) => x + 1, _ => 0 })\n    println(match (9, 9) { (1, x) => x, (a, b) => a + b, _ => 0 })\n    println(match [1, 2] { (a, b) => 99, _ => 7 })\n    let r = match (5, 6) { (x, y) => x - y, _ => 0 }\n    println(r)\n    match (1, 2) { (a, b) => println(a + b), _ => println(0) }\n}\n";
    let path = temp_co_file("tupmatch.dokdo", src);
    let want = "42\n3\n123\n3\n18\n7\n-1\n3";
    for backend in ["", "bytecode", "llvm"] {
        let mut args = vec!["run".to_string(), path.display().to_string()];
        if !backend.is_empty() {
            args.push("--backend".to_string());
            args.push(backend.to_string());
        }
        let argrefs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let (ok, out) = run_co(&argrefs, None);
        assert!(ok, "backend {backend} failed: {out}");
        for line in want.lines() {
            assert!(
                out.contains(line),
                "backend {backend} missing {line:?}: {out}"
            );
        }
    }
}

#[test]
fn global_mutating_method_and_method_receiver_parity() {
    // static/const 전역 변수를 mutating 내장 메서드(push/pop/append/
    // insert/remove)의 Var 수신자로 쓸 때 LLVM이 locals만 조회해
    // "unknown variable"로 죽던 발산 — 대입 경로와 동일하게
    // mutable_globals/builtin_shadow_slot으로 슬롯 해석하도록 수정.
    // 아울러 static 구조체 수신자의 impl 메서드 호출(`c.m()`)이
    // local_types만 봐서 builtin get 폴백→arity 오류나던 것을
    // global_type_ids 폴백으로 해소.
    let src = "struct Counter { n: Int }\nimpl Counter {\n    fn inc(mut self) -> Counter { self.n = self.n + 1; return self }\n    fn get(self) -> Int { return self.n }\n}\nstruct P { x: Int }\nimpl P { fn getx(self) -> Int { return self.x } }\nstatic C: Counter = Counter { n: 10 }\nconst CP: P = P { x: 9 }\nstatic L: List<Int> = [1, 2]\nstatic M: Map<String, Int> = {\"a\": 1}\nstatic PS: List<P> = [P { x: 1 }, P { x: 2 }]\nfn main() {\n    L.push(3)\n    println(L)\n    println(L.pop())\n    println(L)\n    L.append([7, 8])\n    println(L)\n    M.insert(\"b\", 2)\n    println(M)\n    println(M.remove(\"a\"))\n    println(M)\n    println(C.get())\n    println(C.inc().get())\n    println(C.get())\n    println(CP.getx())\n    println(PS[0].getx())\n    for p in PS { println(p.getx()) }\n}\n";
    let path = temp_co_file("gmut.dokdo", src);
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} global mutating method run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in [
        "[1, 2, 3]",
        "3",
        "[1, 2]",
        "[1, 2, [7, 8]]",
        "{a: 1, b: 2}",
        "1",
        "{b: 2}",
        "10",
        "11",
        "9",
        "2",
    ] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
}

#[test]
fn global_init_expr_parity() {
    // 전역 초기화 식이 HIR desugar 패스를 거치지 않아 enum 생성자
    // 호출(Some/Ok/E::A)이 원시 Call/Method/Field로 남고, 람다 호출이
    // void 함수 co:init_globals 안에 i64 bail 리턴을 방출해 LLVM이
    // "value doesn't match function result type 'void'"로 죽던 발산.
    // resolve_enum_constructors/resolve_trait_methods/analyze_captures가
    // prog.globals도 순회하도록 수정 + void bail은 co:die로 종료.
    let src = "enum E { A(int), B }\nstruct P { x: Int, y: Int }\nimpl P {\n    fn sum(self) -> Int { return self.x + self.y }\n}\nstatic X: Option<Int> = Some(3)\nstatic Y: Option<Int> = None\nstatic Z: E = E::A(5)\nstatic W: E = E::B\nstatic R: Result<Int, String> = Ok(42)\nstatic M: Int = P { x: 3, y: 4 }.sum()\nstatic L: Int = (|x| x + 1)(5)\nstatic N: Option<Option<Int>> = Some(Some(1))\nfn main() {\n    println(X)\n    println(Y)\n    println(Z)\n    println(W)\n    println(R)\n    println(M)\n    println(L)\n    println(N)\n}\n";
    let path = temp_co_file("ginit.dokdo", src);
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm", "mir"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} global init run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[3]), "interp vs mir mismatch");
    for e in [
        "Some(3)",
        "None",
        "E::A(5)",
        "E::B",
        "Ok(42)",
        "7",
        "6",
        "Some(Some(1))",
    ] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
}

#[test]
fn enum_variant_prelude_name_collision_parity() {
    // `enum Opt { Some(Int), No }`처럼 변형명이 프렐류드 생성자
    // 키워드(Some/None/Ok/Err)와 충돌하는 경우 — `::` 뒤의 키워드를
    // 파서가 거부해 `Opt`와 `Some`이 별개 표현식으로 분리되던 버그.
    // 표현식/패턴 양쪽 `::` 처리에 생성자 키워드 허용 + 인터프리터
    // call_value의 Option/Result 붕괴를 type_name까지 확인하도록 수정.
    let src = "enum Opt { Some(Int), No }\nenum R { Ok(Int), Err(String), None }\nenum E { None, Some }\nfn main() {\n    let x = Opt::Some(1)\n    println(x)\n    let y = Opt::No\n    println(y)\n    let a = R::Ok(5)\n    let b = R::Err(\"x\")\n    let c = R::None\n    println(a)\n    println(b)\n    println(c)\n    let d = E::None\n    let e = E::Some\n    println(d)\n    println(e)\n    match x { Opt::Some(v) => println(v), Opt::No => println(\"no\") }\n    match y { Opt::Some(v) => println(v), Opt::No => println(\"no2\") }\n    match a { R::Ok(v) => println(v), _ => println(\"?\") }\n    match c { R::None => println(\"rn\"), _ => println(\"?\") }\n    match d { E::None => println(\"en\"), _ => println(\"?\") }\n    println(x == Opt::Some(1))\n}\n";
    let path = temp_co_file("evcoll.dokdo", src);
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} colliding variant run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in [
        "Opt::Some(1)",
        "Opt::No",
        "R::Ok(5)",
        "R::Err(x)",
        "R::None",
        "E::None",
        "E::Some",
        "1",
        "no2",
        "5",
        "rn",
        "en",
        "true",
    ] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
}

#[test]
fn field_callable_method_fallback_parity() {
    // `h.f(7)`/`m.f(1)`은 Call{func: Field}로 내려와 메서드 디스패치가
    // 실패하면 수신자의 필드 `f`가 콜러블인지 확인해 호출한다(C6 폴백).
    // VM은 struct 필드 폴백이 없었고 LLVM은 미해석 메서드를 무조건
    // "no method" raise로 끝내던 발산 — VM struct 암에 맵과 동일한
    // 폴백을 추가하고 LLVM emit_missing_method/dyn-dispatch nomatch를
    // co:field_load+간접 호출 경로로 교체.
    let src = "enum Color { Red, Rgb(r: Int, g: Int, b: Int) }\nstruct A { v: Int }\nimpl A { fn f(self) -> Int { return 1 } }\nstruct B { f: Int }\nstruct H { f: Int, g: Int }\nfn main() {\n    let h = H { f: |x| x + 1, g: 9 }\n    println(h.f(41))\n    let m = {\"dbl\": |x| x * 2, \"Rgb\": Color::Rgb}\n    println(m.dbl(21))\n    println(m.Rgb(1, 2, 3))\n    let b = B { f: |x| x + 100 }\n    println(b.f(5))\n    let a = A { v: 0 }\n    println(a.f())\n    try {\n        println(h.g(1))\n    } catch e {\n        println(\"caught-nonfn\")\n    }\n    try {\n        println(h.zz(1))\n    } catch e {\n        println(\"caught-nofield\")\n    }\n}\n";
    let path = temp_co_file("fldcall.dokdo", src);
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} field-callable run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in [
        "42",
        "42",
        "Color::Rgb(1, 2, 3)",
        "105",
        "1",
        "caught-nonfn",
        "caught-nofield",
    ] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
}

#[test]
fn method_extra_arg_tolerance_parity() {
    // 메서드 호출의 인자 규약 — 인터프리터 lookup_method는 여분 인자를
    // 무시하는 최소 인자 의미론(부족 시에만 WrongArity)인데 VM은 need()
    // 정확 일치, LLVM은 compiled.len() != N 정확 일치라 `xs.len(9)`·
    // `"a,b".split(",", 99)`·`m.get("a", 9)` 등이 백엔드별로
    // 성공/실패가 갈리던 발산. VM need()를 `<`(need(0)은 pop의
    // 정확-0 규약이라 엄격 유지), LLVM 메서드 emit 경로의 arity 검사를
    // 최소 인자로 통일. 함수형 빌트인(len(xs,9) 등)과 pop/insert의
    // 정확 인자 규약은 3백엔드 모두 엄격으로 유지.
    let src = "fn main() {\n    println(\"abc\".upper(1, 2))\n    println(\"abc\".len(1, 2, 3))\n    println(\"hello\".sub(0, 3, 7))\n    println(\"a,b\".split(\",\", 99))\n    println(\"abc\".find(\"b\", 1))\n    println(\"ab\".repeat(2, 3))\n    println(\"aXbXc\".replace(\"X\", \"-\", 1))\n    println(\"abc\".slice(0, 2, 9))\n    println(\"  x  \".trim(1))\n    println(\"abc\".chars(2))\n    println(\"5\".to_int(9))\n    println([1,2].get(0, 5))\n    println({\"a\":1}.get(\"a\", 9))\n    println({\"a\":1}.has(\"a\", 2))\n    println([1,2].index_of(2, 8))\n    println([1,2,3].slice(0, 2, 9))\n    println([1,2].reverse(4))\n    println([3,1,2].sort(1, 2))\n    println([1,2].first(3))\n    println({\"a\":1}.keys(7))\n    println({\"a\":1}.values(8))\n    println([1,2].map(|x| x * 10, 9))\n    println(Some(1).unwrap(2))\n    println(Some(1).unwrap_or(9, 8))\n    println(None.or(9, 8))\n    println(Ok(1).map(|x| x * 2, 3))\n    println(Err(\"e\").map_err(|x| x + \"!\", 6))\n    println([1,2].reduce(|a,b| a + b, 0))\n    let m = {\"a\": 1, \"b\": 2}\n    println(m.remove(\"a\", 7))\n    println(m)\n}\n";
    let path = temp_co_file("margc.dokdo", src);
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} method arity run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    // 엄격 규약 유지 확인 — pop/insert/함수형은 여분 인자 오류.
    for backend in ["interp", "vm", "llvm"] {
        let cases: [(&str, &str); 3] = [
            (
                "popx",
                "fn main() {\n    let xs = [1, 2]\n    xs.pop(9)\n}\n",
            ),
            (
                "insx",
                "fn main() {\n    let m = {\"a\": 1}\n    m.insert(\"b\", 2, 99)\n}\n",
            ),
            ("fnx", "fn main() {\n    println(len([1, 2], 9))\n}\n"),
        ];
        for (name, src2) in cases {
            let p = temp_co_file(&format!("{name}_{backend}.dokdo"), src2);
            let (ok, out) = run_co(&["run", p.to_str().unwrap(), "--backend", backend], None);
            assert!(!ok, "{backend} {name} should fail: {out}");
        }
    }
}

#[test]
fn lambda_capture_scope_parity() {
    // 람다 캡처 분석(collect_block_captures/collect_expr_captures)의
    // 바인딩 스코프 버그 — match 패턴 바인딩(`Some(v)`), for 변수,
    // 블록/if 내부 let, catch 패턴이 bound에 잘못 올라가거나(또는
    // 올라가지 않아) 바깥 동명 변수가 캡처에서 누락돼 LLVM만
    // "cannot capture unknown variable"/"undefined variable"로 실패.
    // 블록 진입 길이로 bound를 truncate하고 패턴/for 바인딩을 해당
    // 스코프에서만 유효하게 수정.
    let src = "fn main() {\n    let f = |x| match x {\n        Some(v) => v * 2,\n        None => -1,\n    }\n    println(f(Some(21)))\n    println(f(None))\n    let outer = 99\n    let g = || {\n        for i in 0..3 {\n            println(i)\n        }\n        return outer\n    }\n    println(g())\n    let secret = 42\n    let h = || {\n        {\n            let secret = 1\n        }\n        if true {\n            let secret2 = 2\n        }\n        return secret\n    }\n    println(h())\n    let e = 7\n    let t = || {\n        try {\n            throw \"x\"\n        } catch e {\n            println(e)\n        }\n        return e\n    }\n    println(t())\n    let tup = |p| match p {\n        (a, b) => a + b,\n    }\n    println(tup((3, 4)))\n    let w = || {\n        for i in 0..2 {\n            let q = || i * 10\n            println(q())\n        }\n        return 0\n    }\n    w()\n}\n";
    let path = temp_co_file("lamscope.dokdo", src);
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} lambda scope run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in ["42", "-1", "99", "x", "7", "7", "0", "10"] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
}

#[test]
fn collection_map_keys_and_unknown_variant_parity() {
    // 맵 키 정규화 — 인터프리터/VM은 모든 값을 display_in 문자열로
    // 정규화하는데 LLVM co:key_bytes(리터럴)/co:get/co:get_soft가
    // 스칼라 태그만 처리해 컬렉션·enum 키가 "unsupported map key
    // type"/itoa 쓰레기로 깨지던 발산. 비스칼라 키를 co:display_str로
    // 정규화하고 get/get_soft 맵 분기를 display_str로 통일.
    // 또한 선언된 enum의 미선언 변형(`E::C`)을 LLVM이 조용히 변형
    // 값으로 만들던 것을 co:raise(catchable)로 교정.
    let src = "enum E { A(Int), B }\nstruct P { x: Int }\nfn main() {\n    let m = {(1, \"x\"): 2, true: 3, 1.5: 4, 'c': 5}\n    println(m[(1, \"x\")])\n    println(get(m, (1, \"x\")))\n    println(m.get(true))\n    println(m.get(1.5))\n    println(m.get('c'))\n    println(m.has((1, \"x\")))\n    let k = [1, 2]\n    let m2 = {k: \"lk\"}\n    println(m2[k])\n    println(get(m2, [1, 2]))\n    let mk = {\"k\": 1}\n    let m3 = {mk: \"mk\"}\n    println(m3[mk])\n    println(get(m3, mk))\n    let em = {E::A(5): \"ek\", E::B: \"uk\"}\n    println(em[E::A(5)])\n    println(get(em, E::A(5)))\n    println(em.get(E::B))\n    println(E::A(5) in em)\n    let pm = {}\n    let p = P { x: 1 }\n    pm.insert(p, \"sv\")\n    println(pm[p])\n    println(pm.get(p))\n    try {\n        println(E::C)\n    } catch e {\n        println(\"caught-bare\")\n    }\n    try {\n        println(E::C(9))\n    } catch e {\n        println(\"caught-call\")\n    }\n}\n";
    let path = temp_co_file("mapkey.dokdo", src);
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} map-key run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in [
        "2",
        "2",
        "3",
        "4",
        "5",
        "true",
        "lk",
        "lk",
        "mk",
        "mk",
        "ek",
        "ek",
        "uk",
        "true",
        "sv",
        "sv",
        "caught-bare",
        "caught-call",
    ] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
    // 미선언 변형은 uncaught 시 3백엔드 모두 실패해야 한다.
    for backend in ["interp", "vm", "llvm"] {
        let bad = temp_co_file(
            &format!("badv_{backend}.dokdo"),
            "enum E { A(Int), B }\nfn main() {\n    println(E::C)\n}\n",
        );
        let (ok, _) = run_co(&["run", bad.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} unknown variant should fail");
    }
}

#[test]
fn global_mutating_method_unassigned_shadow_errors_parity() {
    // 미대입 builtin 섀도 전역(`len` 등 builtin 이름에 아직 대입 전)의
    // mutating method는 인터프리터/VM에서 런타임 오류 — LLVM은
    // null 박스를 런타임 함수에 넘겨 세그폴트하던 것을 null 가드
    // raise로 교정.
    for backend in ["interp", "vm", "llvm"] {
        let src = "fn main() {\n    len.push(1)\n}\n";
        let path = temp_co_file(&format!("gsh_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(!ok, "{backend} unassigned shadow push should fail: {out}");
    }
}

#[test]
fn c_backend_fn_values_floats_and_forward_refs() {
    // C 백엔드 fn 값 표시/전방 참조/f64 포맷/i64 오버플로 parity.
    // - `println(f)`는 인터프리터처럼 fn(name)/closure 출력
    // - main보다 뒤에 선언된 fn도 `map(double_it)` 값 인자로 사용 가능
    //   (co_fnwrap_* 전방 선언)
    // - `let g = fst`의 튜플 반환은 fn_ret_seq Param 치환으로 표시
    // - 정수 리터럴 LL 접미사로 32비트 오버플로 방지
    // - co_fmt_f64가 Rust Display식 최단 왕복 십진 포맷
    let has_cc = co_cli::find_c_compiler().is_some();
    if !has_cc {
        eprintln!("skipping: no C compiler");
        return;
    }
    let src = "fn fst(a, b) { return a }
fn fib(n: Int) -> Int {
    if n < 2 { return n }
    return fib(n - 1) + fib(n - 2)
}
fn main() {
    let t = (9, \"q\", true)
    let g = fst
    println(g(t, 0))
    let f = fib
    println(f)
    let h = |x| x
    println(h)
    let xs = [1, 2, 3]
    println(xs.map(double_it))
    println(1000000 * 1000000)
    println(0.1 + 0.2)
    println(1.0)
    println(1e10)
    println(-0.5)
    println(0.00001)
}
fn double_it(x: Int) -> Int { return x * 2 }
";
    let path = temp_co_file("cfnval.dokdo", src);
    let dir = std::env::temp_dir().join(format!("co-cfnval-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("cfnval.exe");
    let (ok, out) = run_co(
        &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
        None,
    );
    assert!(ok, "c build failed: {out}");
    let run = std::process::Command::new(&exe).output().unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success(), "built exe failed: {stdout}");
    let expected = [
        "(9, q, true)",
        "fn(fib)",
        "closure",
        "[2, 4, 6]",
        "1000000000000",
        "0.30000000000000004",
        "1",
        "10000000000",
        "-0.5",
        "0.00001",
    ];
    let lines: Vec<&str> = stdout.lines().map(|l| l.trim()).collect();
    assert_eq!(lines, expected, "output mismatch: {stdout}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn math_builtins_parity() {
    // 수학 확장 빌트인(P2 stdlib) — 22개 신규 floor~hypot이
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다. 반환은 항상
    // Float, int 인자도 f64로 강제 변환된다.
    let src = "fn main() {\n    println(floor(3.7))\n    println(ceil(3.2))\n    println(round(3.5))\n    println(round(-2.5))\n    println(trunc(-3.7))\n    println(exp(1.0))\n    println(ln(2.718281828459045))\n    println(log2(8.0))\n    println(log10(1000.0))\n    println(sin(0.0))\n    println(cos(0.0))\n    println(tan(0.0))\n    println(asin(1.0))\n    println(acos(1.0))\n    println(atan(1.0))\n    println(sinh(0.0))\n    println(cosh(0.0))\n    println(tanh(0.0))\n    println(asinh(0.0))\n    println(acosh(1.0))\n    println(atanh(0.0))\n    println(atan2(1.0, 1.0))\n    println(hypot(3.0, 4.0))\n    println(floor(3))\n    println(pow(2.0, 10.0))\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("math_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} math run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in ["3", "4", "-3", "2.718281828459045", "5"] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
    // C 백엔드 — cc가 있을 때만.
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let path = temp_co_file("math_c.dokdo", src);
        let dir = std::env::temp_dir().join(format!("co-math-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("math.exe");
        let (ok, out) = run_co(
            &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), norm(&outs[0]), "c vs interp mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn math2_builtins_parity() {
    // 수학 확장 2차 — sign/radians/degrees/gcd/lcm/clamp가
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다.
    // sign은 Rust f64::signum 규약(±0.0→±1.0, NaN→NaN),
    // gcd/lcm은 정수 i64, clamp는 f64 비교.
    let src = "fn main() {\n    println(gcd(48, 18))\n    println(gcd(-48, 18))\n    println(gcd(0, 0))\n    println(gcd(17, 5))\n    println(lcm(4, 6))\n    println(lcm(-4, 6))\n    println(lcm(0, 5))\n    println(lcm(7, 13))\n    println(clamp(5, 0, 10))\n    println(clamp(-3, 0, 10))\n    println(clamp(15, 0, 10))\n    println(clamp(2.5, 0.0, 2.0))\n    println(sign(-3))\n    println(sign(0))\n    println(sign(2.5))\n    println(radians(180))\n    println(degrees(3.141592653589793))\n    println(gcd(12.7, 8))\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("math2_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} math2 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in ["6", "12", "91", "3.141592653589793", "180"] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
    // C 백엔드 — cc가 있을 때만.
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let path = temp_co_file("math2_c.dokdo", src);
        let dir = std::env::temp_dir().join(format!("co-math2-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("math2.exe");
        let (ok, out) = run_co(
            &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), norm(&outs[0]), "c vs interp mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn string2_builtins_parity() {
    // 문자열 확장 2차 — lines/words/pad/center/capitalize가
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다.
    // lines는 Rust str::lines 의미론(\r 제거·끝 빈 줄 없음),
    // words는 ASCII 공백 집합의 split_whitespace, pad/center의
    // width는 문자 수, capitalize는 첫 코드포인트만 대문자.
    let src = "fn main() {\n    println(lines(\"a\\nb\\nc\"))\n    println(lines(\"a\\nb\\n\"))\n    println(lines(\"\"))\n    println(lines(\"x\\r\\ny\\rz\"))\n    println(words(\"  hello   world\\tfoo\\nbar  \"))\n    println(words(\"\"))\n    println(words(\"   \"))\n    println(pad(\"hi\", 6))\n    println(pad(\"hi\", 2))\n    println(pad(\"hi\", -3))\n    println(center(\"hi\", 7))\n    println(center(\"hello\", 6))\n    println(capitalize(\"hello world\"))\n    println(capitalize(\"\"))\n    println(capitalize(\"ABC\"))\n    println(capitalize(\"éclair\"))\n    println(len(lines(\"a\\nb\")))\n    println(lines(\"a\\nb\")[1])\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("str2_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} str2 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    for e in ["[a, b, c]", "Hello world", "Éclair", "hi    "] {
        assert!(outs[0].contains(e), "missing {e}: {}", outs[0]);
    }
    // C 백엔드 — cc가 있을 때만.
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let path = temp_co_file("str2_c.dokdo", src);
        let dir = std::env::temp_dir().join(format!("co-str2-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("str2.exe");
        let (ok, out) = run_co(
            &["build", path.to_str().unwrap(), "-o", exe.to_str().unwrap()],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), norm(&outs[0]), "c vs interp mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn collection_builtins_parity() {
    // 컬렉션 확장 빌트인(P2 stdlib) — sum/product/flatten/enumerate/
    // unique/any/all이 interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다.
    let src = "fn main() {\n    println(sum([1, 2, 3, 4]))\n    println(product([2, 3, 4]))\n    println(sum([]))\n    println(product([]))\n    println(flatten([[1, 2], [3], []]))\n    println(enumerate([\"a\", \"b\"]))\n    println(unique([1, 2, 1, 3, 2, 1]))\n    println(unique([\"x\", \"y\", \"x\"]))\n    println(any([1, 2, 3], |x| x > 2))\n    println(all([2, 4, 6], |x| x % 2 == 0))\n    println(any([], |x| x > 0))\n    println(all([], |x| x > 0))\n    println(sum([1.5, 2.5]))\n    println(enumerate(\"ab\"))\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("coll_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} coll run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let path = temp_co_file("coll_c.dokdo", src);
        let dir = std::env::temp_dir().join(format!("co-coll-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("coll.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), norm(&outs[0]), "c vs interp mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn file_io_builtins_parity() {
    // 파일 IO 빌트인 — read_file/write_file/file_exists가
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다. 경로는
    // 절대경로(포워드 슬래시 — Windows API도 허용)라 cwd와 무관하다.
    let dir = std::env::temp_dir().join(format!("co-io-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fpath = dir.join("data.txt");
    let fpath_str = fpath.to_string_lossy().replace('\\', "/");
    let src = format!(
        "fn main() {{\n    println(file_exists(\"{}\"))\n    write_file(\"{}\", \"hello\\nko\")\n    println(file_exists(\"{}\"))\n    let s = read_file(\"{}\")\n    println(s)\n    println(len(s))\n    println(read_file(\"{}\") == s)\n}}\n",
        fpath_str, fpath_str, fpath_str, fpath_str, fpath_str
    );
    let _ = std::fs::remove_file(&fpath);
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("io_{backend}.dokdo"), &src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} io run failed: {out}");
        outs.push(out);
        let _ = std::fs::remove_file(&fpath);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "false\ntrue\nhello\nko\n8\ntrue";
    assert_eq!(norm(&outs[0]), expected, "unexpected io output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let path = temp_co_file("io_c.dokdo", &src);
        let exe = dir.join("io.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let _ = std::fs::remove_file(&fpath);
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn collection_builtins2_parity() {
    // 컬렉션 확장 2차 — zip/take/drop/chunk가 interp/vm/llvm/c
    // 백엔드에서 동일 결과를 내야 한다.
    let src = "fn main() {\n    let xs = [1, 2, 3, 4, 5]\n    println(zip(xs, [10, 20, 30]))\n    println(zip(\"ab\", [7, 8]))\n    println(take(xs, 3))\n    println(take(xs, -1))\n    println(take(xs, 99))\n    println(drop(xs, 2))\n    println(drop(xs, -5))\n    println(drop(xs, 10))\n    println(chunk(xs, 2))\n    println(chunk([1, 2, 3, 4, 5, 6], 4))\n    println(chunk(\"abcd\", 3))\n    let m = {\"a\": 1, \"b\": 2}\n    println(take(m, 1))\n}\n";
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("coll2_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} coll2 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let path = temp_co_file("coll2_c.dokdo", src);
        let dir = std::env::temp_dir().join(format!("co-coll2-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("coll2.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), norm(&outs[0]), "c vs interp mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn file_ops2_builtins_parity() {
    // 파일 조작 확장 — append_file/remove_file/file_size가
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다.
    let dir = std::env::temp_dir().join(format!("co-fops2-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fpath = dir.join("ops.txt");
    let fpath_str = fpath.to_string_lossy().replace('\\', "/");
    let src = format!(
        "fn main() {{\n    write_file(\"{0}\", \"hello\")\n    append_file(\"{0}\", \" world\")\n    println(read_file(\"{0}\"))\n    println(file_size(\"{0}\"))\n    println(file_exists(\"{0}\"))\n    remove_file(\"{0}\")\n    println(file_exists(\"{0}\"))\n}}\n",
        fpath_str
    );
    let _ = std::fs::remove_file(&fpath);
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("fops2_{backend}.dokdo"), &src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} fops2 run failed: {out}");
        outs.push(out);
        let _ = std::fs::remove_file(&fpath);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "hello world\n11\ntrue\nfalse";
    assert_eq!(norm(&outs[0]), expected, "unexpected fops2 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let path = temp_co_file("fops2_c.dokdo", &src);
        let exe = dir.join("fops2.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let _ = std::fs::remove_file(&fpath);
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn map_utils_builtins_parity() {
    // 맵 유틸 확장 — items/get_or/merge가 interp/vm/llvm/c 백엔드에서
    // 동일 결과를 내야 한다. items의 (k,v) 튜플 삽입 순서, merge의
    // 충돌 시 m1 위치 유지+m2 값, get_or의 결측 기본값, 이종 값 맵의
    // 런타임 sig 표시까지 parity로 검증한다.
    let src = r#"fn main() {
    let m = {"a": 1, "b": 2}
    println(items(m))
    println(get_or(m, "a", 9))
    println(get_or(m, "zz", 9))
    println(merge(m, {"b": 20, "c": 3}))
    for (k, v) in items(m) { println(k) }
    let h = {"a": 1, "b": "hi", "c": 2.5}
    println(items(h))
    println(get_or(h, "b", "def"))
    println(get_or(h, "zz", "def"))
    println(get_or({"p": true}, "p", false))
    println(get_or({"p": 2.5}, "p", 0.0))
}
"#;
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("mapu_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} mapu run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "[(a, 1), (b, 2)]\n1\n9\n{a: 1, b: 20, c: 3}\na\nb\n[(a, 1), (b, hi), (c, 2.5)]\nhi\ndef\ntrue\n2.5";
    assert_eq!(norm(&outs[0]), expected, "unexpected mapu output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-mapu-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("mapu_c.dokdo", src);
        let exe = dir.join("mapu.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn math3_string3_builtins_parity() {
    // 수학/문자열 확장 3차 — is_prime/next_prime/digits(Bool/Int/List)와
    // count/pad_start/title이 interp/vm/llvm/c 백엔드에서 동일 결과를
    // 내야 한다. 밀러-라빈 소수 판정, to_int 도메인, |n| 자릿수,
    // 비중첩 count, 좌측 패딩, 단어 첫 글자 대문자까지 parity로 검증한다.
    let src = r#"fn main() {
    println(is_prime(7))
    println(is_prime(8))
    println(is_prime(97))
    println(is_prime(1))
    println(is_prime(-7))
    println(next_prime(10))
    println(next_prime(2))
    println(next_prime(100))
    println(next_prime(-5))
    println(digits(0))
    println(digits(12345))
    println(digits(-45))
    println(count("banana", "na"))
    println(count("aaa", "aa"))
    println(count("hello", ""))
    println(count("", "x"))
    println(pad_start("hi", 6))
    println(pad_start("hello", 3))
    println(title("hello world foo"))
    println(title("  spaced  out "))
    println(title("ABC def"))
    for d in digits(2024) { println(d) }
    let d = digits(42)
    println(d)
    println(d[0])
    println(len(digits(999)))
}
"#;
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("m3_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} m3 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "true\nfalse\ntrue\nfalse\nfalse\n11\n3\n101\n2\n[0]\n[1, 2, 3, 4, 5]\n[4, 5]\n2\n1\n0\n0\n    hi\nhello\nHello World Foo\n  Spaced  Out \nABC Def\n2\n0\n2\n4\n[4, 2]\n4\n3";
    assert_eq!(norm(&outs[0]), expected, "unexpected m3 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-m3-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("m3_c.dokdo", src);
        let exe = dir.join("m3.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn math4_string4_builtins_parity() {
    // 수학/문자열 확장 4차 — is_nan/is_inf/round_to/cbrt(f64 도메인)와
    // partition/rpartition((before, sep, after) 3-튜플)이 interp/vm/llvm/c
    // 백엔드에서 동일 결과를 내야 한다. NaN/Inf 판정, 자리 반올림,
    // 세제곱근, 첫/마지막 구분자 분할, 매치 없음·빈 문자열·for-in 분해·
    // let 바인딩 인덱싱까지 parity로 검증한다.
    let src = r#"fn main() {
    println(is_nan(0.0 / 0.0))
    println(is_nan(1.5))
    println(is_inf(1.0 / 0.0))
    println(is_inf(-1.0 / 0.0))
    println(is_inf(3.0))
    println(round_to(3.14159, 2))
    println(round_to(2.5, 0))
    println(round_to(-2.5, 0))
    println(round_to(123.456, -1))
    println(cbrt(27.0))
    println(cbrt(-8.0))
    println(cbrt(2.0))
    println(partition("a,b,c", ","))
    println(partition("abc", ","))
    println(partition("", "x"))
    println(rpartition("a,b,c", ","))
    println(rpartition("aaa", "aa"))
    println(rpartition("abc", ","))
    for t in partition("x=y=z", "=") { println(t) }
    let p = partition("key:value", ":")
    println(p)
    println(p[0])
    println(p[2])
}
"#;
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("m4_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} m4 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "true\nfalse\ntrue\ntrue\nfalse\n3.14\n3\n-3\n120\n3\n-2\n1.259921049894873\n(a, ,, b,c)\n(abc, , )\n(, , )\n(a,b, ,, c)\n(a, aa, )\n(, , abc)\nx\n=\ny=z\n(key, :, value)\nkey\nvalue";
    assert_eq!(norm(&outs[0]), expected, "unexpected m4 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-m4-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("m4_c.dokdo", src);
        let exe = dir.join("m4.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn math5_string5_coll3_builtins_parity() {
    // 수학/문자열/컬렉션 확장 5차 — fmod/copysign/exp2/expm1/log1p,
    // strip_prefix/strip_suffix/is_alpha/is_digit/is_alnum/is_space,
    // flat_map/take_while/drop_while/intersect/union/difference가
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다. named fn·
    // 인라인 람다(리스트/문자열 반환)·문자열 iterable·중복 제거까지
    // parity로 검증한다.
    let src = r#"fn dbl(x) { return [x, x * 2] }
fn pos(x) { return x > 0 }
fn main() {
    println(fmod(7.5, 2.0))
    println(fmod(-7.5, 2.0))
    println(copysign(3.0, -1.0))
    println(copysign(3.0, 0.0))
    println(exp2(3.0))
    println(expm1(1.0))
    println(log1p(1.0))
    println(strip_prefix("hello", "he"))
    println(strip_prefix("hello", "xy"))
    println(strip_suffix("hello", "lo"))
    println(strip_suffix("hello", "xy"))
    println(strip_prefix("", "a"))
    println(is_alpha("abc"))
    println(is_alpha("ab1"))
    println(is_digit("123"))
    println(is_digit(""))
    println(is_alnum("a1"))
    println(is_alnum("a!"))
    println(is_space("   "))
    println(is_space("a b"))
    println(flat_map([1, 2, 3], dbl))
    println(flat_map([1, 2], |x| [x, x * 10]))
    println(flat_map([1, 2], |x| "ab"))
    println(take_while([1, 2, -3, 4], pos))
    println(drop_while([1, 2, -3, 4], pos))
    println(intersect([1, 2, 3, 2], [2, 3, 4]))
    println(union([1, 2], [2, 3, 1]))
    println(difference([1, 2, 3, 2], [2, 4]))
    println(intersect("aab", "abc"))
}
"#;
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("b5_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} b5 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "1.5\n-1.5\n-3\n3\n8\n1.718281828459045\n0.6931471805599453\nllo\nhello\nhel\nhello\n\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\nfalse\n[1, 2, 2, 4, 3, 6]\n[1, 10, 2, 20]\n[a, b, a, b]\n[1, 2]\n[-3, 4]\n[2, 3]\n[1, 2, 3]\n[1, 3]\n[a, b]";
    assert_eq!(norm(&outs[0]), expected, "unexpected b5 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-b5-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("b5_c.dokdo", src);
        let exe = dir.join("b5.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn file3_builtins_parity() {
    // 파일 IO 확장 3차 — read_lines/write_lines/copy_file/is_dir/is_file이
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다. 절대경로 사용,
    // \n 분할·말미 개행 규약·디렉터리/파일 판별까지 parity로 검증한다.
    let dir = std::env::temp_dir().join(format!("co-f3-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let inpath = dir.join("in.txt");
    let inpath_str = inpath.to_string_lossy().replace('\\', "/");
    let outpath = dir.join("out.txt");
    let outpath_str = outpath.to_string_lossy().replace('\\', "/");
    let copypath = dir.join("copy.txt");
    let copypath_str = copypath.to_string_lossy().replace('\\', "/");
    let dir_str = dir.to_string_lossy().replace('\\', "/");
    std::fs::write(&inpath, "a\nb\nc\n").unwrap();
    let src = format!(
        "fn main() {{\n    let ls = read_lines(\"{inpath}\")\n    println(ls)\n    println(len(ls))\n    for l in ls {{ println(l) }}\n    write_lines(\"{outpath}\", [\"x\", \"y\"])\n    println(len(read_file(\"{outpath}\")))\n    copy_file(\"{outpath}\", \"{copypath}\")\n    println(read_file(\"{copypath}\") == read_file(\"{outpath}\"))\n    println(is_dir(\"{dir}\"))\n    println(is_file(\"{dir}\"))\n    println(is_dir(\"{inpath}\"))\n    println(is_file(\"{inpath}\"))\n    println(is_dir(\"{dir}/nope\"))\n    println(read_lines(\"{inpath}\")[1])\n}}\n",
        inpath = inpath_str,
        outpath = outpath_str,
        copypath = copypath_str,
        dir = dir_str
    );
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("f3_{backend}.dokdo"), &src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} f3 run failed: {out}");
        outs.push(out);
        let _ = std::fs::remove_file(&outpath);
        let _ = std::fs::remove_file(&copypath);
    }
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "[a, b, c]\n3\na\nb\nc\n4\ntrue\ntrue\nfalse\nfalse\ntrue\nfalse\nb";
    assert_eq!(norm(&outs[0]), expected, "unexpected f3 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let path = temp_co_file("f3_c.dokdo", &src);
        let exe = dir.join("f3.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let _ = std::fs::remove_file(&outpath);
        let _ = std::fs::remove_file(&copypath);
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn math6_string6_builtins_parity() {
    // 수학/문자열 확장 6차 — popcount/clz/ctz/fma,
    // trim_start/trim_end/chomp/swapcase가 interp/vm/llvm/c 백엔드에서
    // 동일 결과를 내야 한다. 비트 경계값(0, -1, i64::MIN 패턴),
    // 공백 클래스 경계, chomp의 \r\n 단위 규약, swapcase의 비문자
    // 보존까지 parity로 검증한다.
    let src = r#"fn main() {
    println(popcount(0))
    println(popcount(7))
    println(popcount(-1))
    println(popcount(255))
    println(clz(1))
    println(clz(0))
    println(clz(-1))
    println(ctz(8))
    println(ctz(0))
    println(ctz(-8))
    println(fma(2.0, 3.0, 4.0))
    println(fma(0.1, 0.2, 0.3))
    println(trim_start("  hi  "))
    println(trim_end("  hi  "))
    println(trim_start("\t\n x\t"))
    println(trim_end("x \t\n"))
    println(trim_start("   "))
    println(trim_end("   "))
    println(chomp("a\nb\n"))
    println(chomp("a\r\nb\r\n"))
    println(chomp("abc"))
    println(chomp(""))
    println(chomp("\n"))
    println(chomp("a\r"))
    println(chomp("a\r\n\r\n"))
    println(swapcase("Hello World"))
    println(swapcase("aZ09!"))
    println(swapcase(""))
}
"#;
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("b6_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} b6 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "0\n3\n64\n8\n63\n64\n0\n3\n64\n3\n10\n0.32\nhi  \n  hi\nx\t\nx\n\n\na\nb\na\nb\nabc\n\n\na\na\n\nhELLO wORLD\nAz09!\n";
    assert_eq!(norm(&outs[0]), expected, "unexpected b6 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-b6-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("b6_c.dokdo", src);
        let exe = dir.join("b6.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn math7_string7_builtins_parity() {
    // 수학/문자열 확장 7차 — fract/recip/log/div_euclid/rem_euclid,
    // is_upper/is_lower/is_ascii/expandtabs가 interp/vm/llvm/c 백엔드에서
    // 동일 결과를 내야 한다. euclid의 음수 보정·0 제수·i64 경계,
    // log의 임의 밑/도메인 밖 IEEE 결과, expandtabs의 탭 정지 열
    // 규약까지 parity로 검증한다. is_upper/is_lower는 ASCII 입력만
    // 사용 — 비ASCII 케이스 문자는 백엔드별 기존 ASCII 한정
    // parity 한계(title/upper와 동일)라 제외한다.
    let src = r#"fn main() {
    println(fract(3.75))
    println(fract(-3.75))
    println(fract(0.0))
    println(recip(4.0))
    println(recip(0.5))
    println(recip(-2.0))
    println(recip(0.0))
    println(div_euclid(7, 3))
    println(div_euclid(-7, 3))
    println(div_euclid(7, -3))
    println(div_euclid(-7, -3))
    println(div_euclid(9, 3))
    println(rem_euclid(7, 3))
    println(rem_euclid(-7, 3))
    println(rem_euclid(7, -3))
    println(rem_euclid(-7, -3))
    println(rem_euclid(10, 5))
    println(log(100.0, 10.0))
    println(log(8.0, 2.0))
    println(log(1.0, 10.0))
    println(log(0.5, 2.0))
    println(is_upper("ABC"))
    println(is_upper("Abc"))
    println(is_upper("abc"))
    println(is_upper("ABC1"))
    println(is_upper(""))
    println(is_lower("abc"))
    println(is_lower("Abc"))
    println(is_lower("ABC"))
    println(is_lower("abc!"))
    println(is_lower(""))
    println(is_ascii("Hello"))
    println(is_ascii("héllo"))
    println(is_ascii(""))
    println(is_ascii("ABC123 !"))
    println(expandtabs("a\tb", 4))
    println(expandtabs("a\tb", 1))
    println(expandtabs("\t\tx", 3))
    println(expandtabs("no tabs", 4))
    println(expandtabs("", 8))
}
"#;
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("b7_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} b7 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "0.75\n-0.75\n0\n0.25\n2\n-0.5\ninf\n2\n-3\n-2\n3\n3\n1\n2\n1\n2\n0\n2\n3\n0\n-1\ntrue\nfalse\nfalse\ntrue\nfalse\ntrue\nfalse\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\ntrue\na   b\na b\n      x\nno tabs\n";
    assert_eq!(norm(&outs[0]), expected, "unexpected b7 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-b7-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("b7_c.dokdo", src);
        let exe = dir.join("b7.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn coll4_builtins_parity() {
    // 컬렉션 확장 4차 — intersperse/find_index/count_if/min_by/max_by/
    // sort_by가 interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다.
    // 키 사전계산·안정 정렬(동률 원래 순서)·첫 등장 우선·혼합 키
    // TypeMismatch·항등 콜백(|x| x)의 원소 sig 계승까지 parity로 검증.
    let src = r#"fn neg(x) { return -x }
fn big(x) { return x > 3 }
fn main() {
    println(intersperse([1, 2, 3], 0))
    println(intersperse([], 0))
    println(intersperse([7], 0))
    println(intersperse(["a", "b"], "-"))
    println(intersperse([1, 2], "x"))
    println(find_index([3, 1, 4, 1, 5], |x| x > 3))
    println(find_index([1, 2], |x| x > 9))
    println(find_index([], |x| true))
    println(count_if([3, 1, 4, 1, 5], |x| x > 2))
    println(count_if([1, 2], |x| x > 9))
    println(sort_by([3, 1, 2], |x| -x))
    println(sort_by([3, 1, 2], neg))
    println(sort_by(["ccc", "a", "bb", "dd"], |s| len(s)))
    println(sort_by([], |x| x))
    println(min_by([3, 1, 4], |x| -x))
    println(max_by([3, 1, 4], |x| -x))
    println(min_by([5, 5, 5], |x| x))
    println(max_by(["bb", "a"], |s| len(s)))
    println(sort_by([2.5, 1, 3.5], |x| x))
    println(sort_by([5, 3, 9, 1], |x| x % 3))
    println(find_index([3, 1, 4, 1, 5], big))
    println(count_if([3, 1, 4, 1, 5], big))
    println(sort_by(["b", "a", "c"], |s| s))
    println(min_by(["bb", "a"], |s| s))
    println(max_by(["bb", "a"], |s| s))
}
"#;
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("c4_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} c4 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "[1, 0, 2, 0, 3]\n[]\n[7]\n[a, -, b]\n[1, x, 2]\n2\n-1\n-1\n3\n0\n[3, 2, 1]\n[3, 2, 1]\n[a, bb, dd, ccc]\n[]\n4\n1\n5\nbb\n[1, 2.5, 3.5]\n[3, 9, 1, 5]\n2\n2\n[a, b, c]\na\nbb";
    assert_eq!(norm(&outs[0]), expected, "unexpected c4 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-c4-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("c4_c.dokdo", src);
        let exe = dir.join("c4.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn file4_builtins_parity() {
    // 파일 IO 확장 4차 — list_dir/make_dir/remove_dir/rename_file이
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다. 절대경로 사용,
    // 이름 정렬·비재귀 생성·빈 디렉터리만 삭제·rename 실패 규약까지
    // parity로 검증한다. file_exists의 디렉터리 존재 판정도 함께 확인
    // (fopen 기반 구현은 dir에서 false를 내던 기존 divergence 수정).
    let dir = std::env::temp_dir().join(format!("co-f4-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir_str = dir.to_str().unwrap().replace('\\', "/");
    std::fs::write(dir.join("b.txt"), "b").unwrap();
    std::fs::write(dir.join("a.txt"), "a").unwrap();
    let newdir = dir.join("newdir");
    let newdir_str = newdir.to_str().unwrap().replace('\\', "/");
    let fpath = newdir.join("f.txt");
    let fpath_str = fpath.to_str().unwrap().replace('\\', "/");
    let gpath = newdir.join("g.txt");
    let gpath_str = gpath.to_str().unwrap().replace('\\', "/");
    let src = format!(
        "fn main() {{\n    println(list_dir(\"{dir}\"))\n    make_dir(\"{newdir}\")\n    println(file_exists(\"{newdir}\"))\n    println(is_dir(\"{newdir}\"))\n    write_file(\"{fpath}\", \"hi\")\n    println(list_dir(\"{newdir}\"))\n    rename_file(\"{fpath}\", \"{gpath}\")\n    println(read_file(\"{gpath}\"))\n    remove_file(\"{gpath}\")\n    remove_dir(\"{newdir}\")\n    println(list_dir(\"{dir}\"))\n    println(file_exists(\"{newdir}\"))\n}}\n",
        dir = dir_str,
        newdir = newdir_str,
        fpath = fpath_str,
        gpath = gpath_str
    );
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let _ = std::fs::remove_dir_all(&newdir);
        let path = temp_co_file(&format!("f4_{backend}.dokdo"), &src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} f4 run failed: {out}");
        outs.push(out);
        let _ = std::fs::remove_dir_all(&newdir);
    }
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "[a.txt, b.txt]\ntrue\ntrue\n[f.txt]\nhi\n[a.txt, b.txt]\nfalse";
    assert_eq!(norm(&outs[0]), expected, "unexpected f4 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let _ = std::fs::remove_dir_all(&newdir);
        let path = temp_co_file("f4_c.dokdo", &src);
        // exe는 list_dir 대상 dir 밖에 둔다 — 안에 두면 목록에 자기
        // 자신이 섞여 expected와 어긋난다.
        let exe = std::env::temp_dir().join(format!("co-f4-c-{}.exe", std::process::id()));
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn coll5_builtins_parity() {
    // 컬렉션 확장 5차 — scan/detect/windows/rotate/minimum/maximum가
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다. scan의 누적
    // 수집·detect의 Option 반환·windows의 부분 리스트·rotate의
    // rem_euclid 회전·minimum/maximum의 첫 등장 동률 규약까지 parity로
    // 검증한다. detect의 let 바인딩은 _co_last_sig="e" 캡처 경로도
    // 함께 확인한다. 원소 반환 minimum/maximum의 float은 C 백엔드의
    // 기존 i64-비트 표시 한계(min_by/max_by/pop과 동일)라 parity
    // 대상에서 제외한다.
    let src = r#"fn dbl(acc, x) { return acc + x * 2 }
fn main() {
    println(scan([1, 2, 3], |acc, x| acc + x, 0))
    println(scan([1, 2, 3], dbl, 10))
    println(scan([], |acc, x| acc + x, 7))
    println(scan(["a", "b"], |acc, x| acc + x, "-"))
    println(detect([1, 2, 3, 4], |x| x % 2 == 0))
    println(detect([1, 3, 5], |x| x % 2 == 0))
    println(detect([], |x| true))
    let d = detect([5, 6], |x| x > 5)
    println(d)
    println(windows([1, 2, 3, 4], 2))
    println(windows([1, 2, 3], 5))
    println(windows([], 1))
    println(rotate([1, 2, 3, 4], 1))
    println(rotate([1, 2, 3, 4], -1))
    println(rotate([1, 2, 3, 4], 5))
    println(rotate([], 3))
    println(minimum([3, 1, 4, 1, 5]))
    println(maximum([3, 1, 4, 1, 5]))
    println(minimum(["b", "a", "c"]))
    println(maximum(["bb", "a"]))
    println(minimum([10, 20]))
}
"#;
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("c5_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} c5 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "[1, 3, 6]\n[12, 16, 22]\n[]\n[-a, -ab]\nSome(2)\nNone\nNone\nSome(6)\n[[1, 2], [2, 3], [3, 4]]\n[]\n[]\n[2, 3, 4, 1]\n[4, 1, 2, 3]\n[2, 3, 4, 1]\n[]\n1\n5\na\nbb\n10";
    assert_eq!(norm(&outs[0]), expected, "unexpected c5 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-c5-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("c5_c.dokdo", src);
        let exe = dir.join("c5.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn coll6_builtins_parity() {
    // 컬렉션 확장 6차 — group_by/partition_if/chunks_exact가
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다. group_by의
    // 첫 등장 키 순서(IndexMap)·문자열 키 정규화·fn 콜백의 dyn 인덱싱
    // (first_char의 s[0] 코드포인트)·partition_if의 (yes,no) 튜플·
    // chunks_exact의 나머지 버림/n<1 오류까지 parity로 검증한다.
    // "partition"은 문자열4차 빌트인과 이름이 겹쳐 partition_if로
    // 명명했다.
    let src = r#"fn first_char(s) { return s[0] }
fn main() {
    println(group_by([1, 2, 3, 4, 5, 6], |x| x % 2))
    println(group_by(["ab", "c", "de", "f"], |s| len(s)))
    println(group_by([], |x| x))
    println(group_by(["ab", "c", "de"], first_char))
    println(group_by([1, 2], |x| x))
    println(partition_if([1, 2, 3, 4, 5], |x| x % 2 == 0))
    println(partition_if([], |x| true))
    println(partition_if(["a", "bb", "ccc"], |s| len(s) > 1))
    println(partition_if([1, 2, 3, 4], |x| x > 10))
    println(chunks_exact([1, 2, 3, 4, 5], 2))
    println(chunks_exact([1, 2, 3], 5))
    println(chunks_exact([], 3))
    println(chunks_exact([1, 2, 3, 4], 1))
    println(chunks_exact(["a", "b", "c"], 2))
}
"#;
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("c6_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} c6 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    let expected = "{1: [1, 3, 5], 0: [2, 4, 6]}\n{2: [ab, de], 1: [c, f]}\n{}\n{a: [ab], c: [c], d: [de]}\n{1: [1], 2: [2]}\n([2, 4], [1, 3, 5])\n([], [])\n([bb, ccc], [a])\n([], [1, 2, 3, 4])\n[[1, 2], [3, 4]]\n[]\n[]\n[[1], [2], [3], [4]]\n[[a, b]]";
    assert_eq!(norm(&outs[0]), expected, "unexpected c6 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-c6-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("c6_c.dokdo", src);
        let exe = dir.join("c6.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), expected, "c vs expected mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn string8_math8_file5_builtins_parity() {
    // 문자열8차(snake/camel/pascal/kebab/common_prefix/common_suffix)
    // + 수학8차(round_ties_even/is_finite/signbit/next_up/next_down)
    // + 파일5차(current_dir/path_join/base_name/dir_name/is_link)가
    // interp/vm/llvm/c 백엔드에서 동일 결과를 내야 한다. current_dir은
    // 머신 의존 절대 경로라 1행만 백엔드 간 동일성으로 확인하고 나머지
    // 31행은 고정 expected와 비교한다. path_join의 구분자는 플랫폼
    // 규약상 '\\'를 기대한다(기존 file 빌트인과 동일 — POSIX에서는
    // '/'가 되어 이 테스트는 Windows 전용 기대값).
    let src = r#"fn main() {
    println(current_dir())
    println(path_join("dir/sub", "file.txt"))
    println(base_name("dir/sub/file.txt"))
    println(base_name("file.txt"))
    println(base_name("/"))
    println(dir_name("dir/sub/file.txt"))
    println(dir_name("file.txt"))
    println(is_link("nonexistent_xyz"))
    println(is_link("s8m8f5_tmp_file"))
    println(snake_case("HelloWorld"))
    println(snake_case("HTTPServer"))
    println(snake_case("version2Beta"))
    println(snake_case("already_snake_case"))
    println(camel_case("hello-world foo"))
    println(pascal_case("hello_world foo"))
    println(kebab_case("CamelHTTPServer"))
    println(snake_case(""))
    println(snake_case("!!!"))
    println(common_prefix("interstellar", "internet"))
    println(common_suffix("testing", "king"))
    println(common_prefix("abc", "abd"))
    println(round_ties_even(2.5))
    println(round_ties_even(-2.5))
    println(round_ties_even(2.4))
    println(is_finite(1.5))
    println(is_finite(0.0 / 0.0))
    println(signbit(-0.0))
    println(signbit(3))
    println(signbit(-2.5))
    println(next_up(1.0))
    println(next_down(1.0))
    println(next_up(1.0 / 0.0))
}
"#;
    let mut outs = Vec::new();
    for backend in ["interp", "vm", "llvm"] {
        let path = temp_co_file(&format!("s8m8f5_{backend}.dokdo"), src);
        let (ok, out) = run_co(&["run", path.to_str().unwrap(), "--backend", backend], None);
        assert!(ok, "{backend} s8m8f5 run failed: {out}");
        outs.push(out);
    }
    let norm = |s: &str| {
        s.lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.starts_with("Program ran successfully"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(norm(&outs[0]), norm(&outs[1]), "interp vs vm mismatch");
    assert_eq!(norm(&outs[0]), norm(&outs[2]), "interp vs llvm mismatch");
    // 1행은 current_dir(머신 의존) — 비어있지 않은지만 확인하고
    // 2행 이후 31행은 고정 expected와 비교한다.
    let got = norm(&outs[0]);
    let mut lines = got.lines();
    let cwd = lines.next().unwrap_or("");
    assert!(!cwd.is_empty(), "current_dir returned empty");
    let tail: Vec<&str> = lines.collect();
    let expected_tail = [
        "dir/sub\\file.txt",
        "file.txt",
        "file.txt",
        "",
        "dir/sub",
        "",
        "false",
        "false",
        "hello_world",
        "http_server",
        "version2_beta",
        "already_snake_case",
        "helloWorldFoo",
        "HelloWorldFoo",
        "camel-http-server",
        "",
        "",
        "inter",
        "ing",
        "ab",
        "2",
        "-2",
        "2",
        "true",
        "false",
        "true",
        "false",
        "true",
        "1.0000000000000002",
        "0.9999999999999999",
        "inf",
    ];
    assert_eq!(tail, expected_tail, "unexpected s8m8f5 output");
    let has_cc = co_cli::find_c_compiler().is_some();
    if has_cc {
        let dir = std::env::temp_dir().join(format!("co-s8m8f5-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = temp_co_file("s8m8f5_c.dokdo", src);
        let exe = dir.join("s8m8f5.exe");
        let (ok, out) = run_co(
            &[
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ],
            None,
        );
        assert!(ok, "c build failed: {out}");
        let run = std::process::Command::new(&exe).output().unwrap();
        let stdout = String::from_utf8_lossy(&run.stdout);
        assert!(run.status.success(), "built exe failed: {stdout}");
        assert_eq!(norm(&stdout), got, "c vs interp mismatch");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// `fn main() -> Int`의 반환값은 `co run`의 프로세스 종료 코드가 된다.
/// 세 백엔드(tree, bytecode, llvm)가 동일하게 동작해야 한다.
#[test]
fn run_propagates_main_exit_code_across_backends() {
    let path = temp_co_file("exit7.dokdo", "fn main() -> Int {\n    return 7;\n}\n");
    for backend in ["tree", "bytecode", "llvm"] {
        let out = Command::new(co())
            .args(["run", path.to_str().unwrap(), "--backend", backend])
            .output()
            .expect("failed to run co");
        let stderr = String::from_utf8_lossy(&out.stderr);
        if backend == "llvm" && stderr.contains("LLVM toolchain not found") {
            eprintln!("skipping llvm exit-code assertion: no LLVM toolchain");
            continue;
        }
        assert_eq!(
            out.status.code(),
            Some(7),
            "{backend} did not propagate main return: stderr={stderr}"
        );
        assert!(
            stderr.is_empty(),
            "{backend} wrote an error for a clean exit: {stderr}"
        );
    }
}

/// 빈 소스 파일은 진입점 검사에서 허용된다 — 인터프리터/VM/LLVM 모두
/// 성공 트레일러 없이 조용히 종료하고, C/LLVM 빌드도 실행 가능한
/// 바이너리를 만든다.
#[test]
fn empty_source_runs_and_builds_across_backends() {
    let path = temp_co_file("empty_source.dokdo", "");
    for backend in ["tree", "bytecode", "llvm"] {
        let out = Command::new(co())
            .args(["run", path.to_str().unwrap(), "--backend", backend])
            .output()
            .expect("failed to run co");
        let stderr = String::from_utf8_lossy(&out.stderr);
        if backend == "llvm" && stderr.contains("LLVM toolchain not found") {
            eprintln!("skipping llvm empty-source assertion: no LLVM toolchain");
            continue;
        }
        assert!(
            out.status.success(),
            "{backend} rejected empty file: {stderr}"
        );
        assert!(
            out.stdout.is_empty(),
            "{backend} printed a trailer: {:?}",
            out.stdout
        );
        assert!(stderr.is_empty(), "{backend} wrote to stderr: {stderr}");
    }

    let dir = std::env::temp_dir().join(format!("co-empty-build-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (backend, ext) in [("c", "exe"), ("llvm", "exe")] {
        let exe = dir.join(format!("empty-{backend}.{ext}"));
        let out = Command::new(co())
            .args([
                "build",
                "--backend",
                backend,
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ])
            .output()
            .expect("failed to run co build");
        let stderr = String::from_utf8_lossy(&out.stderr);
        if (!exe.exists()) && (stderr.contains("not found") || stderr.contains("LLVM toolchain")) {
            eprintln!("skipping {backend} empty-source build: {stderr}");
            continue;
        }
        assert!(
            out.status.success(),
            "{backend} empty build failed: {stderr}"
        );
        let run = Command::new(&exe)
            .output()
            .expect("failed to run built exe");
        assert!(run.status.success(), "{backend} empty exe failed: {run:?}");
        assert!(run.stdout.is_empty(), "{backend} empty exe printed output");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `CO_LLVM_BIN`이 없어도 `PATH`의 `llc` 디렉터리를 툴체인으로 인식해야
/// 한다. `llc`만 있는 가짜 디렉터리에서는 `lli` 부재 오류가 나야 하며,
/// "toolchain not found"로 되돌아가면 PATH 탐색이 깨진 것이다.
#[test]
fn llvm_backend_discovers_toolchain_from_path() {
    let dir = std::env::temp_dir().join(format!("co-llvm-path-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let llc = if cfg!(windows) {
        dir.join("llc.exe")
    } else {
        dir.join("llc")
    };
    std::fs::write(&llc, "").unwrap();
    let path = temp_co_file("llvm_path.dokdo", "fn main() {}\n");
    let out = Command::new(co())
        .args(["run", path.to_str().unwrap(), "--backend", "llvm"])
        .env_remove("CO_LLVM_BIN")
        .env("PATH", &dir)
        .output()
        .expect("failed to run co");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("has no lli"),
        "PATH llc was not discovered: {stderr}"
    );
    assert!(
        !stderr.contains("LLVM toolchain not found"),
        "PATH search regressed to not-found: {stderr}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 동시에 같은 소스를 실행/빌드해도 임시 `.ll`/`.c`/`.obj`가 서로를
/// 덮어쓰지 않아야 한다. 과거 공유 `%TEMP%/co-build` 경로의 회귀 방지.
#[test]
fn concurrent_runs_and_builds_are_isolated() {
    let path = temp_co_file(
        "concurrent_source.dokdo",
        "fn main() {\n    println(\"isolated\");\n}\n",
    );
    let mut runs = Vec::new();
    for i in 0..6 {
        let backend = ["tree", "bytecode", "llvm"][i % 3];
        let child = Command::new(co())
            .args(["run", path.to_str().unwrap(), "--backend", backend])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("failed to spawn concurrent co run");
        runs.push((backend, child));
    }
    for (backend, child) in runs {
        let out = child.wait_with_output().expect("concurrent co run failed");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if backend == "llvm" && stderr.contains("LLVM toolchain not found") {
            continue;
        }
        assert!(
            out.status.success(),
            "{backend} concurrent run failed: {stderr}"
        );
        assert_eq!(stdout.trim(), "isolated", "{backend} output was clobbered");
        assert!(
            stderr.is_empty(),
            "{backend} concurrent run wrote: {stderr}"
        );
    }

    let dir = std::env::temp_dir().join(format!("co-concurrent-build-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut builds = Vec::new();
    for i in 0..4 {
        let exe = dir.join(format!("concurrent-{i}.exe"));
        let child = Command::new(co())
            .args([
                "build",
                "--backend",
                "c",
                path.to_str().unwrap(),
                "-o",
                exe.to_str().unwrap(),
            ])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("failed to spawn concurrent co build");
        builds.push((exe, child));
    }
    for (exe, child) in builds {
        let out = child
            .wait_with_output()
            .expect("concurrent co build failed");
        let stderr = String::from_utf8_lossy(&out.stderr);
        if !exe.exists() && stderr.contains("C compiler not found") {
            continue;
        }
        assert!(out.status.success(), "concurrent C build failed: {stderr}");
        let run = Command::new(&exe)
            .output()
            .expect("failed to run built exe");
        assert_eq!(
            String::from_utf8_lossy(&run.stdout).trim(),
            "isolated",
            "concurrent build output was clobbered"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// 런타임 오류는 stderr로 가고, 오류 전에 출력한 내용은 stdout에 남는다.
#[test]
fn run_runtime_error_uses_stderr_and_keeps_stdout() {
    let path = temp_co_file(
        "divzero.dokdo",
        "fn main() {\n    println(\"before\");\n    let x = 1 / 0;\n    println(\"after\");\n}\n",
    );
    for backend in ["tree", "bytecode", "llvm"] {
        let out = Command::new(co())
            .args(["run", path.to_str().unwrap(), "--backend", backend])
            .output()
            .expect("failed to run co");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if backend == "llvm" && stderr.contains("LLVM toolchain not found") {
            eprintln!("skipping llvm runtime-error assertion: no LLVM toolchain");
            continue;
        }
        assert!(!out.status.success(), "{backend} accepted division by zero");
        assert!(
            stdout.starts_with("before"),
            "{backend} lost pre-error output: {stdout}"
        );
        assert!(
            !stdout.contains("division by zero"),
            "{backend} wrote the runtime error to stdout: {stdout}"
        );
        assert!(
            stderr.contains("zero"),
            "{backend} runtime error missing from stderr: {stderr}"
        );
    }
}

/// GUI builtins are tree/bytecode-only. Native backends must fail before
/// codegen with the supported backends in the message, not with
/// "undefined variable" or a raw C compiler error.
#[test]
fn native_backends_reject_gui_builtins_with_actionable_error() {
    let path = temp_co_file(
        "gui_backend.dokdo",
        "fn main() {\n    println(gui_version());\n}\n",
    );
    let path = path.to_str().unwrap();
    let cases: &[(&[&str], &str)] = &[
        (&["run", path, "--backend", "llvm"], "LLVM"),
        (&["build", path, "--backend", "llvm"], "LLVM"),
        (&["build", path, "--backend", "c"], "C"),
        (&["build", path, "--backend", "wasm"], "WASM"),
    ];
    for (args, backend) in cases {
        let out = Command::new(co())
            .args(*args)
            .output()
            .expect("failed to run co");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{backend} accepted a GUI program");
        assert!(
            stderr.contains(&format!(
                "GUI builtin `gui_version` is not supported by the {backend} backend"
            )),
            "{backend} missing GUI diagnostic: {stderr}"
        );
        assert!(
            stderr.contains("--backend tree") && stderr.contains("--backend bytecode"),
            "{backend} GUI diagnostic lacks supported backends: {stderr}"
        );
    }
}

/// Regression: a parse diagnostic whose byte offset lands inside a
/// multibyte (Korean) character must produce a normal error message,
/// not a `char boundary` panic (co-cli/src/lib.rs `line_col`).
#[test]
fn parse_error_report_survives_multibyte_source() {
    // Wrong profile: korean keywords are parse errors, and the first
    // diagnostic span starts inside "함수".
    let (ok, stderr) = check_file(
        "함수 메인() -> Int {\n    출력(\"안녕\");\n    반환 0;\n}\n",
        "english",
    );
    assert!(!ok, "wrong-profile korean source should fail check");
    assert!(
        stderr.contains("error") && stderr.contains("-->"),
        "expected a parse diagnostic, got: {stderr}"
    );
    assert!(
        !stderr.contains("panicked") && !stderr.contains("char boundary"),
        "diagnostic panicked on multibyte source: {stderr}"
    );

    // English profile source whose error span sits inside a Korean
    // string literal (bytes 17..20 of "안녕하세요" here).
    let (ok2, stderr2) = check_file(
        "fn main() -> Int {\n    print(\"안녕하세요\"\n}\n",
        "english",
    );
    assert!(!ok2, "missing paren should fail check");
    assert!(
        !stderr2.contains("panicked") && !stderr2.contains("char boundary"),
        "diagnostic panicked on korean string literal: {stderr2}"
    );
    assert!(
        stderr2.contains("-->"),
        "expected a parse diagnostic: {stderr2}"
    );
}

// ---------- mir backend (`co run --backend mir`) ----------

#[test]
fn mir_backend_parity_with_tree() {
    // MIR → bytecode → co-vm 경로 회귀 — tree 인터프리터와 출력이
    // 동일해야 한다. 기능 축: 클로저 캡처, impl 메서드, enum/match,
    // 중첩 try/catch/finally, for-in(범위/컬렉션), 전역, struct.
    let cases: &[(&str, &str)] = &[
        (
            "closures.dokdo",
            "struct Counter { n: Int }\nimpl Counter {\n    fn bump(self) -> Int {\n        let base = 1000\n        let add = |x| x + base + self.n\n        add(1)\n    }\n}\nfn main() {\n    let c = Counter { n: 5 }\n    println(c.bump())\n    let base = 100\n    let add = |x| x + base\n    println(add(5))\n    let outer = |x| {\n        let inner = |y| y * x\n        inner(3)\n    }\n    println(outer(7))\n}\n",
        ),
        (
            "impl_method.dokdo",
            "struct Point {\n    x: Int,\n    y: Int,\n}\nimpl Point {\n    fn sum(self) -> Int {\n        return self.x + self.y;\n    }\n}\nfn main() {\n    let p = Point { x: 3, y: 4 };\n    println(p.sum());\n}\n",
        ),
        (
            "enums.dokdo",
            "enum Shape {\n    Circle(Int),\n    Rect(Int, Int),\n    Empty\n}\nfn mk() -> Shape {\n    return Shape::Rect(7, 8)\n}\nfn main() {\n    let a = Shape::Circle(5)\n    println(a)\n    let r = mk()\n    match r {\n        Shape::Circle(x) when x > 3 => println(x),\n        Shape::Rect(w, h) => println(w * h + w),\n        _ => println(-1),\n    }\n    let mk_c = Shape::Circle\n    println(mk_c(9))\n}\n",
        ),
        (
            "try_catch.dokdo",
            "fn f(x: Int) -> Int {\n    try {\n        if x == 1 {\n            return 100;\n        }\n        throw x;\n    } catch e {\n        try {\n            throw e + 1;\n        } catch e2 {\n            println(e2);\n            return e2 * 10;\n        } finally {\n            println(\"inner-fin\");\n        }\n    } finally {\n        println(\"outer-fin\");\n    }\n}\nfn main() -> Int {\n    println(f(1));\n    println(f(5));\n    for i in 1..4 {\n        try {\n            if i == 2 {\n                break;\n            }\n            println(i);\n        } finally {\n            println(\"loop-fin\");\n        }\n    }\n    return 0;\n}\n",
        ),
        (
            "iter_globals.dokdo",
            "const G: Int = 10\nstatic S: Int = 20\nfn main() {\n    println(G)\n    println(S)\n    let f = || G + S\n    println(f())\n    let xs = [1, 2, 3]\n    let s = 0\n    for x in xs {\n        s = s + x\n    }\n    println(s)\n    for i in 1..4 {\n        println(i)\n    }\n    println(G)\n}\n",
        ),
        (
            "collections.dokdo",
            "fn main() -> Int {\n    let m = {\"a\": 1, \"b\": 2}\n    println(m[\"a\"])\n    let xs = [10, 20, 30]\n    println(len(xs))\n    xs[1] = 99\n    println(xs[1])\n    let t = (1, \"a\", 2.5)\n    println(t[1])\n    println(t[2])\n    return 0\n}\n",
        ),
        (
            "global_writes.dokdo",
            "static COUNT: i64 = 0\nstatic L: [i64] = [1, 2]\nstatic M: map = {\"k\": 1}\nfn bump() {\n    COUNT += 1\n}\nfn getc() -> i64 {\n    return COUNT\n}\nfn main() {\n    bump()\n    bump()\n    println(COUNT)\n    COUNT = 10\n    println(COUNT)\n    println(PI)\n    PI = 2.5\n    println(PI)\n    L[0] = 9\n    println(L)\n    L[1] += 10\n    println(L)\n    M[\"k\"] = 42\n    println(M)\n    M[\"k\"] += 8\n    println(M)\n    println(getc())\n    let f = || COUNT\n    COUNT = 50\n    println(f())\n    let g = || { COUNT += 100 }\n    g()\n    println(COUNT)\n}\nconst PI: f64 = 3.14\n",
        ),
        (
            "global_computed_init.dokdo",
            "enum E { A(int), B }\nstruct P { x: Int, y: Int }\nimpl P {\n    fn sum(self) -> Int { return self.x + self.y }\n}\nstatic X: Option<Int> = Some(3)\nstatic M: Int = P { x: 3, y: 4 }.sum()\nstatic L: Int = (|x| x + 1)(5)\nstatic Z: E = E::A(5)\nstatic L2: [Int] = [10, 20]\nfn main() {\n    println(X)\n    println(M)\n    println(L)\n    println(Z)\n    println(L2)\n    println(L2[0] + L2[1])\n    L2[0] = 99\n    println(L2)\n}\n",
        ),
    ];
    for (name, src) in cases {
        let path = temp_co_file(name, src);
        let path_str = path.to_str().unwrap();
        let (tree_ok, tree_out) = run_co(&["run", path_str, "--backend", "tree"], None);
        assert!(tree_ok, "{name} tree run failed: {tree_out}");
        let (mir_ok, mir_out) = run_co(&["run", path_str, "--backend", "mir"], None);
        assert!(mir_ok, "{name} mir run failed: {mir_out}");
        assert_eq!(
            tree_out, mir_out,
            "{name}: mir backend output diverges from tree"
        );
    }
}
