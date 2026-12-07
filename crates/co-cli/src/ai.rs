//! AI-oriented coding support.
//!
//! `co ai` runs a Model Context Protocol (MCP) stdio server so agents can
//! parse/check/format/lint/run Co lang code through structured tools. The
//! server reuses the CLI's own loaders and diagnostics, so agent feedback is
//! identical to `co check` / `co run` rather than a second implementation.
//!
//! Protocol: newline-delimited JSON-RPC 2.0 (MCP stdio transport). Only the
//! tools/resources/prompts capabilities needed by coding agents are exposed;
//! unknown requests get JSON-RPC `-32601` and unknown notifications are
//! ignored as required by JSON-RPC.

use crate::{diagnose_program, load_program, resolve_profile, TempDir};
use co_udl::LanguageProfile;
use serde_json::{json, Value};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const PROTOCOL_VERSION: &str = "2024-11-05";
const MAX_TIMEOUT_MS: u64 = 120_000;

/// Run the MCP server over stdin/stdout until EOF or an `exit` notification.
pub fn run_stdio(
    default_profile: LanguageProfile,
    default_profile_name: Option<String>,
) -> io::Result<()> {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut line = String::new();

    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        let request: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(err) => {
                write_message(
                    &mut out,
                    &json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": {"code": -32700, "message": format!("parse error: {err}")}
                    }),
                )?;
                continue;
            }
        };
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        if method == "exit" {
            break;
        }
        // Notifications have no id. Except for exit, they never produce a
        // response. `notifications/initialized` is the only one we need to
        // acknowledge, and acknowledgement is silence.
        let Some(id) = request.get("id").cloned() else {
            continue;
        };
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let response = match method {
            "initialize" => initialize_response(&params),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tool_catalog()})),
            "tools/call" => Ok(call_tool(
                &params,
                &default_profile,
                default_profile_name.as_deref(),
            )),
            "resources/list" => Ok(json!({"resources": []})),
            "prompts/list" => Ok(json!({"prompts": []})),
            "logging/setLevel" => Ok(json!({})),
            other => Err((-32601, format!("method not found: {other}"))),
        };
        let message = match response {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        };
        write_message(&mut out, &message)?;
    }
    Ok(())
}

/// Markdown context for an agent's system prompt or repository instructions.
pub fn context_markdown() -> String {
    let tools = tool_catalog();
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str))
        .collect();
    let names = names.join(", ");
    format!(
        r#"# Co lang AI coding support

`co ai`는 Model Context Protocol(MCP) stdio 서버다. 에이전트는 도구 호출로
Co lang 소스를 파싱·검사·포맷·린트·실행할 수 있으며, 결과는 `co check` /
`co run`과 동일한 파서·타입체커·백엔드를 사용한다.

## MCP 설정

```json
{{
  "mcpServers": {{
    "co-lang": {{
      "command": "co",
      "args": ["ai"]
    }}
  }}
}}
```

서버는 줄 단위 JSON-RPC 2.0을 사용한다. `initialize`, `tools/list`,
`tools/call`, `resources/list`, `prompts/list`, `ping`, `exit`를 지원한다.

## 도구

{names}

## 권장 작업 순서

1. `co_check`로 파싱·시맨틱·타입 오류를 확인한다.
2. `co_lint`로 미사용 바인딩·도달 불가 코드·패턴 누락을 확인한다.
3. 수정 후 `co_format`으로 프로필에 맞는 canonical 소스를 얻는다.
4. `co_run`으로 tree/bytecode/llvm 백엔드에서 실제 출력과 종료 코드를 본다.
5. 네이티브 산출물이 필요하면 CLI의 `co build --backend c|llvm|wasm`을 쓴다.

모든 도구는 `source`(메모리 소스) 또는 `path`(기존 파일) 중 하나를 받는다.
`source`는 임시 `.dokdo` 파일로 기록되므로 `use` 모듈 해석이 필요한 프로젝트는
`path`를 사용한다. `profile`을 생략하면 `english-rust`가 기본값이다.

## 언어 사실

- 파일 확장자: `.dokdo`
- 실행: `co run <file> --backend tree|bytecode|llvm`
- GUI: `gui_*` 빌트인은 Windows Win32에서 tree/bytecode만 지원
- 프로필: `english-rust`(기본), `korean-rust`, `english-python`,
  `korean-python`, `spanish-kotlin`, 그리고 `profiles/*.dokdoprofile`
  (일본어/중국어 프로필은 지원되지 않으며 오류로 거부된다)
- 진단은 `{{path}}: {{kind}} error: {{message}}` 형식이며 `co_check`는 이를
  JSON `diagnostics` 배열로 반환한다

## 도구 카탈로그

```bash
co ai tools
```
"#
    )
}

/// JSON catalog of MCP tools, suitable for `co ai tools`.
pub fn tools_json() -> Value {
    Value::Array(tool_catalog())
}

fn initialize_response(params: &Value) -> Result<Value, (i64, String)> {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(PROTOCOL_VERSION);
    // MCP clients negotiate by echoing a revision they support. We implement
    // the tool surface required by all of these revisions.
    let version = match requested {
        "2024-11-05" | "2025-03-26" | "2025-06-18" => requested,
        _ => PROTOCOL_VERSION,
    };
    Ok(json!({
        "protocolVersion": version,
        "capabilities": {
            "tools": {"listChanged": false},
            "logging": {}
        },
        "serverInfo": {
            "name": "co-ai",
            "version": env!("CARGO_PKG_VERSION")
        },
        "instructions": "Co lang coding tools: co_check, co_lint, co_format, co_ast, co_run, co_capabilities."
    }))
}

fn write_message(out: &mut impl Write, value: &Value) -> io::Result<()> {
    let text = serde_json::to_string(value)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    out.write_all(text.as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

fn tool_catalog() -> Vec<Value> {
    vec![
        json!({
            "name": "co_check",
            "description": "Parse and semantically/type check Co lang source without running it. Returns JSON with ok, diagnostics, and item count. Parse failures are reported as diagnostics, not tool errors.",
            "inputSchema": source_schema("check")
        }),
        json!({
            "name": "co_lint",
            "description": "Run AST lints (unused variables/imports, unreachable code, shadowing, missing return, inexhaustive patterns, unsafe FFI). Returns JSON diagnostics with rule ids, severity, byte spans, and messages.",
            "inputSchema": source_schema("lint")
        }),
        json!({
            "name": "co_format",
            "description": "Format Co lang source using the active language profile. Returns the canonical source in JSON field `source`; does not modify files.",
            "inputSchema": source_schema("format")
        }),
        json!({
            "name": "co_ast",
            "description": "Dump the canonical AST of a Co lang file. `normalize=true` renames user identifiers by first appearance for cross-UDL comparison.",
            "inputSchema": {
                "type": "object",
                "properties": merge_properties(source_schema("ast"), &[
                    ("normalize", json!({"type": "boolean", "default": false, "description": "Canonicalize identifiers (u1, u2, ...)"}))
                ]),
                "additionalProperties": false
            }
        }),
        json!({
            "name": "co_run",
            "description": "Run a Co lang program and capture stdout, stderr, exit code, and timeout. Non-zero exits and timeouts set isError=true while keeping the captured output. The subprocess inherits the server's working directory.",
            "inputSchema": {
                "type": "object",
                "properties": merge_properties(source_schema("run"), &[
                    ("backend", json!({
                        "type": "string",
                        "enum": ["tree", "bytecode", "llvm"],
                        "default": "tree",
                        "description": "Execution backend"
                    })),
                    ("release", json!({"type": "boolean", "default": false, "description": "LLVM -O2 optimized run"})),
                    ("timeout_ms", json!({
                        "type": "integer",
                        "minimum": 1,
                        "maximum": MAX_TIMEOUT_MS,
                        "default": 30000,
                        "description": "Kill the program after this many milliseconds"
                    }))
                ]),
                "additionalProperties": false
            }
        }),
        json!({
            "name": "co_capabilities",
            "description": "Return the installed Co lang profile names, execution backends, GUI widgets/builtins, and command surface. Use this before guessing toolchain support.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
    ]
}

fn source_schema(kind: &str) -> Value {
    json!({
        "type": "object",
        "properties": {
            "source": {"type": "string", "description": "Co lang source text to write to a temporary file"},
            "path": {"type": "string", "description": "Existing .dokdo file to use instead of source (needed for module imports)"},
            "filename": {"type": "string", "description": "Optional filename for source, e.g. main.dokdo"},
            "profile": {"type": "string", "description": "Language profile name or .dokdoprofile path (default english-rust)"}
        },
        "anyOf": [
            {"required": ["source"]},
            {"required": ["path"]}
        ],
        "additionalProperties": false,
        "x-tool-kind": kind
    })
}

fn merge_properties(base: Value, extra: &[(&str, Value)]) -> Value {
    let mut properties = base
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (name, schema) in extra {
        properties.insert((*name).to_string(), schema.clone());
    }
    let mut merged = base;
    if let Some(object) = merged.as_object_mut() {
        object.insert("properties".to_string(), Value::Object(properties));
    }
    merged
}

struct SourceFile {
    // Keeping the directory alive removes the temporary source on drop.
    _dir: Option<TempDir>,
    path: PathBuf,
}

impl SourceFile {
    fn display_path(&self) -> String {
        self.path.display().to_string()
    }
}

fn sanitize_filename(name: &str) -> String {
    let file = Path::new(name)
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("input.dokdo");
    if file.ends_with(".dokdo") {
        file.to_string()
    } else {
        format!("{file}.dokdo")
    }
}

fn call_tool(
    params: &Value,
    default_profile: &LanguageProfile,
    default_profile_name: Option<&str>,
) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params.get("arguments").unwrap_or(&Value::Null);
    let result = match name {
        "co_check" => check_tool(args, default_profile),
        "co_lint" => lint_tool(args, default_profile),
        "co_format" => format_tool(args, default_profile),
        "co_ast" => ast_tool(args, default_profile_name),
        "co_run" => run_tool(args, default_profile, default_profile_name),
        "co_capabilities" => Ok((capabilities(), false)),
        other => Err(format!("unknown tool: {other}")),
    };
    match result {
        Ok((value, is_error)) => tool_result(value, is_error),
        Err(message) => tool_result(json!({"error": message}), true),
    }
}

fn tool_result(value: Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
    json!({
        "content": [{"type": "text", "text": text}],
        "structuredContent": value,
        "isError": is_error
    })
}

fn check_tool(args: &Value, default_profile: &LanguageProfile) -> Result<(Value, bool), String> {
    let (source, profile, _) = source_from_args_with(args, default_profile)?;
    match load_program(&source.path, &profile) {
        Ok((program, symbols)) => {
            let diagnostics = diagnose_program(&source.path, &program, &symbols, &profile);
            let payload = json!({
                "ok": diagnostics.messages.is_empty(),
                "semantic_failed": diagnostics.semantic_failed,
                "items": program.items.len(),
                "path": source.display_path(),
                "diagnostics": diagnostics.messages
            });
            Ok((payload, !diagnostics.messages.is_empty()))
        }
        Err(err) => Ok((
            json!({
                "ok": false,
                "items": 0,
                "path": source.display_path(),
                "diagnostics": [err.to_string()]
            }),
            true,
        )),
    }
}

fn lint_tool(args: &Value, default_profile: &LanguageProfile) -> Result<(Value, bool), String> {
    let (source, profile, _) = source_from_args_with(args, default_profile)?;
    let (program, symbols) = load_program(&source.path, &profile).map_err(|err| err.to_string())?;
    let mut linter = co_lint::Linter::new();
    let diagnostics = linter.run(&program, &symbols);
    let diagnostics: Vec<Value> = diagnostics
        .iter()
        .map(|diag| {
            json!({
                "rule": diag.id,
                "severity": severity_name(diag.severity),
                "message": diag.message,
                "start": diag.span.start,
                "end": diag.span.end
            })
        })
        .collect();
    let ok = diagnostics.is_empty();
    Ok((
        json!({
            "ok": ok,
            "path": source.display_path(),
            "diagnostics": diagnostics
        }),
        false,
    ))
}

fn format_tool(args: &Value, default_profile: &LanguageProfile) -> Result<(Value, bool), String> {
    let (source, profile, _) = source_from_args_with(args, default_profile)?;
    let (program, symbols) = load_program(&source.path, &profile).map_err(|err| err.to_string())?;
    let formatter = co_fmt::Formatter::from_profile(&profile, &symbols);
    Ok((
        json!({
            "path": source.display_path(),
            "source": formatter.format(&program)
        }),
        false,
    ))
}

fn ast_tool(args: &Value, default_profile_name: Option<&str>) -> Result<(Value, bool), String> {
    let profile_name = args
        .get("profile")
        .and_then(Value::as_str)
        .or(default_profile_name);
    if let Some(profile) = profile_name {
        validate_profile_arg(profile)?;
    }
    let source = source_only_from_args(args)?;
    let normalize = args
        .get("normalize")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut command = Vec::new();
    if let Some(profile) = profile_name {
        command.push(String::from("-p"));
        command.push(profile.to_string());
    }
    command.push(String::from("ast"));
    command.push(source.path.display().to_string());
    if normalize {
        command.push(String::from("--normalize"));
    }
    let output = run_co_command(&command, Duration::from_secs(30))?;
    let failed = output.exit_code != Some(0) || output.timed_out;
    Ok((output.into_value(), failed))
}

fn run_tool(
    args: &Value,
    default_profile: &LanguageProfile,
    default_profile_name: Option<&str>,
) -> Result<(Value, bool), String> {
    let (source, _profile, profile_name) = source_from_args_with(args, default_profile)?;
    let profile_name = profile_name.as_deref().or(default_profile_name);
    let backend = args
        .get("backend")
        .and_then(Value::as_str)
        .unwrap_or("tree");
    if !matches!(backend, "tree" | "bytecode" | "llvm") {
        return Err(format!(
            "unknown backend `{backend}` (expected tree, bytecode, or llvm)"
        ));
    }
    let release = args
        .get("release")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let timeout_ms = args
        .get("timeout_ms")
        .and_then(Value::as_u64)
        .unwrap_or(30_000)
        .clamp(1, MAX_TIMEOUT_MS);

    let mut command = vec![
        String::from("run"),
        source.path.display().to_string(),
        String::from("--backend"),
        backend.to_string(),
    ];
    if let Some(profile) = profile_name {
        command.insert(0, profile.to_string());
        command.insert(0, String::from("-p"));
    }
    if release {
        command.push(String::from("--release"));
    }
    let output = run_co_command(&command, Duration::from_millis(timeout_ms))?;
    let failed = output.timed_out || output.exit_code != Some(0);
    Ok((output.into_value(), failed))
}

fn source_from_args_with(
    args: &Value,
    default_profile: &LanguageProfile,
) -> Result<(SourceFile, LanguageProfile, Option<String>), String> {
    let profile_name = args
        .get("profile")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some(name) = profile_name.as_deref() {
        validate_profile_arg(name)?;
    }
    let profile = match profile_name.as_deref() {
        Some(name) => resolve_profile(Some(name)).map_err(|e| format!("{}", e))?,
        None => default_profile.clone(),
    };
    let source = source_only_from_args(args)?;
    Ok((source, profile, profile_name))
}

fn source_only_from_args(args: &Value) -> Result<SourceFile, String> {
    let named_source = args.get("filename").and_then(Value::as_str).or_else(|| {
        args.get("path")
            .and_then(Value::as_str)
            .filter(|_| args.get("source").is_some())
    });

    if let Some(source) = args.get("source").and_then(Value::as_str) {
        let dir = TempDir::create("ai").map_err(|err| err.to_string())?;
        let filename = sanitize_filename(named_source.unwrap_or("input.dokdo"));
        let path = dir.path.join(filename);
        fs::write(&path, source)
            .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        return Ok(SourceFile {
            _dir: Some(dir),
            path,
        });
    }

    if let Some(path) = args.get("path").and_then(Value::as_str) {
        let path = PathBuf::from(path);
        if !path.is_file() {
            return Err(format!("not a file: {}", path.display()));
        }
        return Ok(SourceFile { _dir: None, path });
    }

    Err("tool requires either `source` or `path`".to_string())
}

fn validate_profile_arg(name: &str) -> Result<(), String> {
    const BUILTINS: &[&str] = &[
        "english",
        "english-rust",
        "englishrust",
        "en",
        "rust",
        "korean",
        "korean-rust",
        "koreanrust",
        "co",
        "korean-python",
        "koreanpython",
        "kp",
        "english-python",
        "englishpython",
        "ep",
        "haskell",
        "python",
        "py",
        "spanish",
        "spanish-kotlin",
        "es",
        "",
    ];
    let lower = name.to_lowercase();
    if BUILTINS.contains(&lower.as_str()) {
        return Ok(());
    }
    const UNSUPPORTED: &[&str] = &[
        "japanese",
        "japanese-c",
        "japanesec",
        "ja",
        "ja-jp",
        "chinese",
        "zh",
        "zh-cn",
        "zh-hans",
        "zh-hant",
        "chinese-c",
    ];
    if UNSUPPORTED.contains(&lower.as_str()) {
        return Err(format!(
            "profile '{name}' is not supported: Japanese and Chinese are not available in Co lang"
        ));
    }
    let candidate = if name.ends_with(".dokdoprofile") || name.contains('/') || name.contains('\\')
    {
        PathBuf::from(name)
    } else {
        PathBuf::from("profiles").join(format!("{name}.dokdoprofile"))
    };
    if candidate.is_file() {
        Ok(())
    } else {
        Err(format!("profile not found: {name}"))
    }
}

struct ProcessOutput {
    path: String,
    stdout: String,
    stderr: String,
    exit_code: Option<i32>,
    timed_out: bool,
}

impl ProcessOutput {
    fn into_value(self) -> Value {
        json!({
            "path": self.path,
            "stdout": self.stdout,
            "stderr": self.stderr,
            "exit_code": self.exit_code,
            "timed_out": self.timed_out
        })
    }
}

fn run_co_command(args: &[String], timeout: Duration) -> Result<ProcessOutput, String> {
    let exe =
        std::env::current_exe().map_err(|err| format!("cannot resolve co executable: {err}"))?;
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("cannot spawn co: {err}"))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (out_tx, out_rx) = mpsc::channel();
    let (err_tx, err_rx) = mpsc::channel();
    if let Some(mut pipe) = stdout {
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = io::copy(&mut pipe, &mut buffer);
            let _ = out_tx.send(buffer);
        });
    }
    if let Some(mut pipe) = stderr {
        std::thread::spawn(move || {
            let mut buffer = Vec::new();
            let _ = io::copy(&mut pipe, &mut buffer);
            let _ = err_tx.send(buffer);
        });
    }

    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => {
                timed_out = true;
                let _ = child.kill();
                break child.wait().ok();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("waiting for co failed: {err}"));
            }
        }
    };
    // The pipes close when the child exits; on timeout kill() closes them too.
    let stdout = out_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap_or_default();
    let stderr = err_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap_or_default();

    Ok(ProcessOutput {
        path: args_to_string(args),
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        exit_code: status.and_then(|status| status.code()),
        timed_out,
    })
}

fn args_to_string(args: &[String]) -> String {
    let mut out = String::from("co");
    for arg in args {
        out.push(' ');
        if arg.contains(char::is_whitespace) {
            out.push('"');
            out.push_str(&arg.replace('"', "\\\""));
            out.push('"');
        } else {
            out.push_str(arg);
        }
    }
    out
}

fn severity_name(severity: co_lint::Severity) -> &'static str {
    match severity {
        co_lint::Severity::Error => "error",
        co_lint::Severity::Warning => "warning",
    }
}

fn capabilities() -> Value {
    let widgets: Vec<Value> = co_gui::WIDGETS
        .iter()
        .map(|name| json!({"widget": name}))
        .collect();
    let gui_builtins: Vec<Value> = co_gui::BUILTINS
        .iter()
        .map(|(name, arity, doc)| json!({"name": name, "arity": arity, "doc": doc}))
        .collect();
    json!({
        "name": "Co lang",
        "file_extension": ".dokdo",
        "profiles": [
            "english-rust", "korean-rust", "english-python",
            "korean-python", "spanish-kotlin"
        ],
        "profile_aliases": ["english", "korean", "python", "haskell", "rust", "co", "en", "py"],
        "backends": [
            {"name": "tree", "status": "full", "gui": true},
            {"name": "bytecode", "status": "full", "gui": true},
            {"name": "llvm", "status": "partial", "gui": false},
            {"name": "c", "status": "partial", "gui": false},
            {"name": "wasm", "status": "partial", "gui": false}
        ],
        "gui": {
            "platforms": ["windows"],
            "widgets": widgets,
            "builtins": gui_builtins
        },
        "commands": ["run", "check", "ast", "fmt", "lint", "test", "build", "ai", "lsp", "debug"]
    })
}
