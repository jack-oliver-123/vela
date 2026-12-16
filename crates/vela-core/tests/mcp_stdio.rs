#![cfg(windows)]

use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};
use vela_core::{bridge::Endpoint, mcp_pipe::Server, Core};

#[test]
fn stdio_write_requires_explicit_flag_and_reaches_desktop_endpoint() -> Result<()> {
    let home = tempfile::tempdir()?;
    let core = Core::open(home.path().into())?;
    let _server = Server::start(home.path(), Endpoint::Local(core).into())?;
    for enabled in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_vela-mcp"));
        command.arg("serve");
        if enabled {
            command.arg("--allow-write");
        }
        let mut child = command
            .env("VELA_HOME", home.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap());
        let mut exchange = |request: Value| -> Result<Value> {
            writeln!(input, "{request}")?;
            if request.get("id").is_none() {
                return Ok(Value::Null);
            }
            let mut line = String::new();
            ensure!(output.read_line(&mut line)? > 0, "stdio 提前关闭");
            Ok(serde_json::from_str(&line)?)
        };
        let init = exchange(
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"自动化","version":"1"}
            }}),
        )?;
        assert!(init["result"].is_object(), "{init}");
        exchange(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        let list = exchange(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))?;
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), if enabled { 7 } else { 6 });
        assert!(tools[..6]
            .iter()
            .all(|tool| tool["annotations"]["readOnlyHint"] == true));
        let call = exchange(
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
                "name":"prompt_send","arguments":{"task":"missing","text":"首轮"}
            }}),
        )?;
        if enabled {
            assert_eq!(tools[6]["name"], "prompt_send");
            for hint in ["readOnlyHint", "destructiveHint", "idempotentHint"] {
                assert_eq!(tools[6]["annotations"][hint], false);
            }
            assert!(call["result"].to_string().contains("任务不存在"), "{call}");
        } else {
            assert!(call["error"].to_string().contains("未注册工具"), "{call}");
        }
        drop(input);
        assert!(child.wait()?.success());
    }
    Ok(())
}
