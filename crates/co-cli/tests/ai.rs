//! MCP server and AI context integration tests.

use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

fn co() -> &'static str {
    env!("CARGO_BIN_EXE_co")
}

fn mcp(messages: &[Value]) -> Vec<Value> {
    let mut child = Command::new(co())
        .arg("ai")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn co ai");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        for message in messages {
            writeln!(stdin, "{message}").expect("write MCP message");
        }
    }
    let output = child.wait_with_output().expect("wait co ai");
    assert!(
        output.status.success(),
        "co ai failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("utf8 stdout")
        .lines()
        .map(|line| serde_json::from_str(line).expect("JSON-RPC line"))
        .collect()
}

fn response(responses: &[Value], id: i64) -> &Value {
    responses
        .iter()
        .find(|response| response.get("id").and_then(Value::as_i64) == Some(id))
        .unwrap_or_else(|| panic!("missing response id {id}: {responses:?}"))
}

#[test]
fn ai_server_exposes_check_format_and_run() {
    let responses = mcp(&[
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "1"}
            }
        }),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "co_check",
                "arguments": {
                    "source": "fn add(a: Int, b: Int) -> Int { return a + b }\nfn main() { println(add(2, 3)) }\n"
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "co_format",
                "arguments": {
                    "source": "fn main()->Int{return 0;}\n"
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "co_run",
                "arguments": {
                    "source": "fn main() { println(6 * 7) }\n",
                    "timeout_ms": 30000
                }
            }
        }),
    ]);

    let init = response(&responses, 1);
    assert_eq!(init["result"]["serverInfo"]["name"], "co-ai");
    assert_eq!(init["result"]["protocolVersion"], "2024-11-05");

    let tools = response(&responses, 2);
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for expected in [
        "co_check",
        "co_lint",
        "co_format",
        "co_ast",
        "co_run",
        "co_capabilities",
    ] {
        assert!(names.contains(&expected), "missing {expected}: {names:?}");
    }

    let check = response(&responses, 3);
    assert_eq!(check["result"]["isError"], false, "{check}");
    assert_eq!(check["result"]["structuredContent"]["ok"], true, "{check}");
    assert_eq!(
        check["result"]["structuredContent"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .len(),
        0,
        "{check}"
    );

    let formatted = response(&responses, 4);
    let source = formatted["result"]["structuredContent"]["source"]
        .as_str()
        .expect("formatted source");
    assert!(source.contains("fn main()"), "{source}");
    assert!(!source.contains("->Int"), "{source}");

    let run = response(&responses, 5);
    assert_eq!(run["result"]["isError"], false, "{run}");
    assert_eq!(run["result"]["structuredContent"]["exit_code"], 0, "{run}");
    assert_eq!(
        run["result"]["structuredContent"]["stdout"]
            .as_str()
            .expect("stdout"),
        "42\n",
        "{run}"
    );
}

#[test]
fn ai_check_reports_type_errors_without_crashing() {
    let responses = mcp(&[
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2024-11-05", "capabilities": {}}
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "co_check",
                "arguments": {
                    "source": "fn main() {\n    let s: String = 42\n}\n"
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "co_check", "arguments": {}}
        }),
    ]);

    let check = response(&responses, 2);
    assert_eq!(check["result"]["isError"], true, "{check}");
    assert_eq!(check["result"]["structuredContent"]["ok"], false, "{check}");
    let diagnostics = check["result"]["structuredContent"]["diagnostics"]
        .as_array()
        .expect("diagnostics");
    assert!(
        diagnostics.iter().any(|message| message
            .as_str()
            .is_some_and(|text| text.contains("type mismatch"))),
        "{check}"
    );

    let missing = response(&responses, 3);
    assert_eq!(missing["result"]["isError"], true, "{missing}");
    assert!(missing["result"]["structuredContent"]["error"]
        .as_str()
        .is_some_and(|text| text.contains("source") || text.contains("path")));
}

#[test]
fn ai_context_and_tools_commands_are_agent_ready() {
    let context = Command::new(co())
        .args(["ai", "context"])
        .output()
        .expect("run co ai context");
    assert!(context.status.success());
    let context = String::from_utf8(context.stdout).expect("utf8 context");
    assert!(context.contains("\"mcpServers\""), "{context}");
    assert!(context.contains("co_check"), "{context}");

    let tools = Command::new(co())
        .args(["ai", "tools"])
        .output()
        .expect("run co ai tools");
    assert!(tools.status.success());
    let tools: Value =
        serde_json::from_slice(&tools.stdout).expect("tools catalog must be valid JSON");
    assert!(tools.as_array().is_some_and(|tools| tools.len() >= 6));
}

#[test]
fn ai_ast_capabilities_and_failures_are_structured() {
    let responses = mcp(&[
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"protocolVersion": "2024-11-05", "capabilities": {}}
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "co_ast",
                "arguments": {"source": "fn main() { return 0 }\n"}
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "co_capabilities", "arguments": {}}
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "co_run",
                "arguments": {
                    "source": "fn main() { while true { } }\n",
                    "timeout_ms": 10
                }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "co_check",
                "arguments": {"source": "fn main() {}\n", "profile": "no-such-profile"}
            }
        }),
        json!({"jsonrpc": "2.0", "id": 6, "method": "no/such/method"}),
    ]);

    let ast = response(&responses, 2);
    assert_eq!(ast["result"]["isError"], false, "{ast}");
    assert!(
        ast["result"]["structuredContent"]["stdout"]
            .as_str()
            .is_some_and(|stdout| stdout.contains("main")),
        "{ast}"
    );

    let caps = response(&responses, 3);
    let widgets = caps["result"]["structuredContent"]["gui"]["widgets"]
        .as_array()
        .expect("widgets");
    assert!(!widgets.is_empty(), "{caps}");

    let timeout = response(&responses, 4);
    assert_eq!(timeout["result"]["isError"], true, "{timeout}");
    assert_eq!(
        timeout["result"]["structuredContent"]["timed_out"], true,
        "{timeout}"
    );

    let bad_profile = response(&responses, 5);
    assert_eq!(bad_profile["result"]["isError"], true, "{bad_profile}");
    assert!(bad_profile["result"]["structuredContent"]["error"]
        .as_str()
        .is_some_and(|text| text.contains("profile not found")));

    let missing_method = response(&responses, 6);
    assert_eq!(missing_method["error"]["code"], -32601, "{missing_method}");
}
