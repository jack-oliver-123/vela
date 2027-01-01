use super::{
    model::{ModelInfo, ModelSelection, ProviderInput},
    transport::{self, ProviderRequest, StreamEvent},
    *,
};
use genai::chat::ChatMessage;
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone)]
struct Captured {
    path: String,
    headers: Vec<String>,
    body: Value,
}

fn serve(
    mut responder: impl FnMut(&Captured) -> String + Send + 'static,
) -> (String, Arc<Mutex<Vec<Captured>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let captures = Arc::new(Mutex::new(Vec::new()));
    let sink = captures.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let mut request_line = String::new();
            let mut headers = Vec::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if request_line.is_empty() {
                    request_line = line.trim().to_owned();
                } else if line.trim().is_empty() {
                    break;
                } else {
                    headers.push(line.trim().to_owned());
                }
            }
            let len = headers
                .iter()
                .find(|h| h.to_ascii_lowercase().starts_with("content-length:"))
                .and_then(|h| h.split_once(':').map(|(_, value)| value))
                .and_then(|value| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let mut body = vec![0; len];
            if len > 0 {
                use std::io::Read;
                let _ = reader.read_exact(&mut body);
            }
            let path = request_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("")
                .to_owned();
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let captured = Captured {
                path,
                headers,
                body,
            };
            let response = responder(&captured);
            sink.lock().unwrap().push(captured);
            let content_type = if request_line.starts_with("GET ") {
                "application/json"
            } else {
                "text/event-stream"
            };
            let payload = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            );
            let _ = stream.write_all(payload.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}/v1/"), captures)
}

fn sse(lines: &[&str]) -> String {
    lines
        .iter()
        .map(|line| format!("data: {line}\n\n"))
        .collect::<String>()
        + "data: [DONE]\n\n"
}

/// Anthropic Messages names every frame with an SSE `event:` line; genai
/// dispatches on that field rather than the JSON `type`.
fn sse_events(events: &[(&str, &str)]) -> String {
    events
        .iter()
        .map(|(name, data)| format!("event: {name}\ndata: {data}\n\n"))
        .collect::<String>()
}

#[test]
fn probe_models_discovers_openai_and_anthropic_models() {
    let (base, captures) = serve(|_| r#"{"data":[{"id":"model-a"},{"id":"model-b"}]}"#.into());
    let openai = provider(base.clone(), "openai_chat");
    assert_eq!(
        transport::probe_models(&openai, Some("secret-key")).unwrap(),
        vec!["model-a", "model-b"]
    );
    let anthropic = provider(base, "anthropic_messages");
    assert_eq!(
        transport::probe_models(&anthropic, Some("anthropic-key")).unwrap(),
        vec!["model-a", "model-b"]
    );
    let captured = captures.lock().unwrap();
    assert_eq!(captured[0].path, "/v1/models");
    assert!(captured[0].headers.iter().any(|header| header
        .to_ascii_lowercase()
        .contains("authorization: bearer secret-key")));
    assert_eq!(captured[1].path, "/v1/models");
    assert!(captured[1].headers.iter().any(|header| header
        .to_ascii_lowercase()
        .contains("x-api-key: anthropic-key")));
}

fn provider(base_url: String, wire: &str) -> Provider {
    Provider {
        id: "testprov".into(),
        name: "Test".into(),
        base_url,
        wire_api: wire.into(),
        preset: None,
        api_key_configured: true,
        auth_header: None,
        extra_headers: Default::default(),
        extra_query: Default::default(),
        extra_body: Value::Null,
        send_reasoning: false,
        models: vec![ModelInfo {
            id: "test-model".into(),
            context_window: Some(32_000),
            max_output_tokens: Some(1024),
            price_input: Some(1.0),
            price_output: Some(2.0),
            price_cache_read: None,
        }],
        status: "verified".into(),
        reason: String::new(),
    }
}

#[test]
fn openai_chat_streams_reasoning_and_multiple_tool_calls() {
    let (base, captures) = serve(|_| {
        sse(&[
            r#"{"choices":[{"delta":{"reasoning_content":"思考中"}}]}"#,
            r#"{"choices":[{"delta":{"content":"你好"}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"glob","arguments":"{\"pat"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"tern\":\"*\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"id":"call_2","function":{"name":"grep","arguments":"{\"query\":\"hello\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":20,"completion_tokens":8,"prompt_tokens_details":{"cached_tokens":5}}}"#,
        ])
    });
    let provider = provider(base, "openai_chat");
    let request = ProviderRequest {
        provider: &provider,
        model_id: "test-model",
        api_key: Some("secret-key"),
        system: "You are Vela",
        tools_json: r#"[{"name":"glob","description":"Find files","inputSchema":{"type":"object","properties":{"pattern":{"type":"string"}}}},{"name":"grep","description":"Search","inputSchema":{"type":"object","properties":{"query":{"type":"string"}}}}]"#,
        messages: &[ChatMessage::user("hi")],
        reasoning_effort: None,
        max_tokens: Some(1024),
        no_tools: false,
    };
    let mut texts = Vec::new();
    let mut reasoning = Vec::new();
    let mut tools = Vec::new();
    let mut usage = None;
    transport::stream(
        &request,
        |event| {
            match event {
                StreamEvent::Chunk(text) => texts.push(text),
                StreamEvent::Reasoning(text) => reasoning.push(text),
                StreamEvent::Done {
                    tools: calls,
                    input,
                    cached,
                    output,
                    ..
                } => {
                    tools = calls;
                    usage = Some((input, cached, output));
                }
            }
            Ok(())
        },
        || false,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(texts.concat(), "你好");
    assert_eq!(reasoning.concat(), "思考中");
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0].fn_name, "glob");
    assert_eq!(tools[0].fn_arguments, json!({"pattern": "*"}));
    assert_eq!(tools[1].fn_arguments, json!({"query": "hello"}));
    assert_eq!(usage, Some((20, 5, 8)));
    let captured = captures.lock().unwrap();
    assert_eq!(captured[0].path, "/v1/chat/completions");
    assert!(captured[0].headers.iter().any(|h| h
        .to_ascii_lowercase()
        .contains("authorization: bearer secret-key")));
    assert_eq!(
        captured[0].body["stream_options"]["include_usage"],
        json!(true)
    );
    assert_eq!(captured[0].body["tools"].as_array().unwrap().len(), 2);
    assert_eq!(captured[0].body["max_tokens"], json!(1024));
}

#[test]
fn custom_headers_and_query_override_default_auth() {
    let (base, captures) = serve(|_| {
        sse(&[
            r#"{"choices":[{"delta":{"content":"ok"}}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
        ])
    });
    let mut provider = provider(base, "openai_chat");
    provider.auth_header = Some("api-key".into());
    provider
        .extra_query
        .insert("api-version".into(), json!("2024-10-21"));
    provider
        .extra_headers
        .insert("X-Org".into(), json!("team-a"));
    provider.extra_body = json!({"enable_thinking": false});
    let request = ProviderRequest {
        provider: &provider,
        model_id: "test-model",
        api_key: Some("azure-secret"),
        system: "You are Vela",
        tools_json: "[]",
        messages: &[ChatMessage::user("hi")],
        reasoning_effort: None,
        max_tokens: None,
        no_tools: true,
    };
    transport::stream(&request, |_| Ok(()), || false, || Ok(())).unwrap();
    let captured = captures.lock().unwrap();
    assert_eq!(
        captured[0].path,
        "/v1/chat/completions?api-version=2024-10-21"
    );
    assert!(captured[0]
        .headers
        .iter()
        .any(|h| h.to_ascii_lowercase().contains("api-key: azure-secret")));
    assert!(!captured[0]
        .headers
        .iter()
        .any(|h| h.to_ascii_lowercase().contains("authorization:")));
    assert!(captured[0]
        .headers
        .iter()
        .any(|h| h.to_ascii_lowercase().contains("x-org: team-a")));
    assert_eq!(captured[0].body["enable_thinking"], json!(false));
}

#[test]
fn provider_crud_default_model_and_history_roundtrip() {
    let home = std::env::temp_dir().join(format!("vela-provider-crud-{}", &crate::id()[..8]));
    let _ = std::fs::remove_dir_all(&home);
    let core = crate::Core::open(home.clone()).unwrap();
    let created = core
        .save_provider(ProviderInput {
            name: "Local".into(),
            base_url: "http://127.0.0.1:9999/v1".into(),
            wire_api: "openai_chat".into(),
            preset: None,
            api_key: None,
            auth_header: None,
            extra_headers: Default::default(),
            extra_query: Default::default(),
            extra_body: Value::Null,
            send_reasoning: false,
            models: vec![ModelInfo {
                id: "local-model".into(),
                context_window: Some(8192),
                max_output_tokens: Some(512),
                price_input: None,
                price_output: None,
                price_cache_read: None,
            }],
        })
        .unwrap();
    assert_eq!(core.providers().unwrap().len(), 1);
    assert_eq!(
        core.default_model().unwrap(),
        Some(ModelSelection {
            provider_id: created.id.clone(),
            model_id: "local-model".into()
        })
    );
    core.delete_provider(&created.id).unwrap();
    assert!(core.providers().unwrap().is_empty());
    assert!(core.default_model().unwrap().is_none());
    drop(core);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn reasoning_echo_rules_follow_wire_protocol() {
    let base = "http://127.0.0.1:9999/v1/";
    assert!(requires_reasoning_echo("https://api.deepseek.com/v1/"));
    assert!(!requires_reasoning_echo("https://api.openai.com/v1/"));
    assert_eq!(normalize_base_url(base, WireApi::OpenAiChat).unwrap(), base);
    assert!(validate_extra_json(
        &Default::default(),
        &Default::default(),
        &json!({"enable_thinking": false})
    )
    .is_ok());
}

#[test]
fn anthropic_messages_streams_text_and_tool_with_x_api_key() {
    let (base, captures) = serve(|_| {
        sse_events(&[
            (
                "message_start",
                r#"{"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":"claude","content":[],"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":11,"output_tokens":1}}}"#,
            ),
            (
                "content_block_start",
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Claude 回复"}}"#,
            ),
            (
                "content_block_stop",
                r#"{"type":"content_block_stop","index":0}"#,
            ),
            (
                "content_block_start",
                r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_1","name":"glob","input":{}}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"pattern\":\"*\"}"}}"#,
            ),
            (
                "content_block_stop",
                r#"{"type":"content_block_stop","index":1}"#,
            ),
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"output_tokens":7}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ])
    });
    let provider = provider(base, "anthropic_messages");
    let request = ProviderRequest {
        provider: &provider,
        model_id: "claude-test",
        api_key: Some("anthropic-secret"),
        system: "You are Vela",
        tools_json: r#"[{"name":"glob","description":"Find files","inputSchema":{"type":"object","properties":{"pattern":{"type":"string"}}}}]"#,
        messages: &[ChatMessage::user("hi")],
        reasoning_effort: None,
        max_tokens: Some(1024),
        no_tools: false,
    };
    let mut texts = Vec::new();
    let mut tools = Vec::new();
    transport::stream(
        &request,
        |event| {
            match event {
                StreamEvent::Chunk(text) => texts.push(text),
                StreamEvent::Done { tools: calls, .. } => tools = calls,
                StreamEvent::Reasoning(_) => {}
            }
            Ok(())
        },
        || false,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(texts.concat(), "Claude 回复");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].fn_name, "glob");
    let captured = captures.lock().unwrap();
    assert_eq!(captured[0].path, "/v1/messages");
    assert!(captured[0].headers.iter().any(|h| h
        .to_ascii_lowercase()
        .contains("x-api-key: anthropic-secret")));
    assert!(!captured[0]
        .headers
        .iter()
        .any(|h| h.to_ascii_lowercase().contains("x-api-key: bearer")));
    assert!(captured[0].headers.iter().any(|h| h
        .to_ascii_lowercase()
        .contains("anthropic-version: 2023-06-01")));
}

#[test]
fn openai_responses_streams_output_text_and_tool_calls() {
    let (base, captures) = serve(|_| {
        sse(&[
            r#"{"type":"response.created","response":{"id":"resp_1","object":"response","created_at":1,"status":"in_progress","model":"gpt-test","output":[]}}"#,
            r#"{"type":"response.output_text.delta","item_id":"msg_1","output_index":0,"content_index":0,"delta":"Responses 回复"}"#,
            r#"{"type":"response.output_item.done","output_index":1,"item":{"type":"function_call","id":"fc_1","call_id":"call_resp_1","name":"grep","arguments":"{\"query\":\"needle\"}"}}"#,
            r#"{"type":"response.completed","response":{"id":"resp_1","object":"response","created_at":1,"status":"completed","model":"gpt-test","output":[{"type":"function_call","id":"fc_1","call_id":"call_resp_1","name":"grep","arguments":"{\"query\":\"needle\"}"}],"usage":{"input_tokens":14,"output_tokens":6,"total_tokens":20,"input_tokens_details":{"cached_tokens":4}}}}"#,
        ])
    });
    let provider = provider(base, "openai_responses");
    let request = ProviderRequest {
        provider: &provider,
        model_id: "gpt-test",
        api_key: Some("sk-resp"),
        system: "You are Vela",
        tools_json: r#"[{"name":"grep","description":"Search","inputSchema":{"type":"object","properties":{"query":{"type":"string"}}}}]"#,
        messages: &[ChatMessage::user("hi")],
        reasoning_effort: None,
        max_tokens: Some(2048),
        no_tools: false,
    };
    let mut texts = Vec::new();
    let mut tools = Vec::new();
    transport::stream(
        &request,
        |event| {
            match event {
                StreamEvent::Chunk(text) => texts.push(text),
                StreamEvent::Done { tools: calls, .. } => tools = calls,
                StreamEvent::Reasoning(_) => {}
            }
            Ok(())
        },
        || false,
        || Ok(()),
    )
    .unwrap();
    assert_eq!(texts.concat(), "Responses 回复");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].fn_name, "grep");
    assert_eq!(tools[0].fn_arguments, json!({"query": "needle"}));
    let captured = captures.lock().unwrap();
    assert_eq!(captured[0].path, "/v1/responses");
}

#[test]
#[cfg(windows)]
fn agent_turn_converses_through_http_provider_end_to_end() {
    let (base, captures) = serve(|captured| {
        if captured.body.to_string().contains("call-echo-1") {
            sse(&[
                r#"{"choices":[{"delta":{"content":"最终回复已收到"}}]}"#,
                r#"{"choices":[],"usage":{"prompt_tokens":30,"completion_tokens":5}}"#,
            ])
        } else {
            sse(&[
                r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call-echo-1","function":{"name":"glob","arguments":"{\"pattern\":\"*.md\"}"}}]}}]}"#,
                r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
                r#"{"choices":[],"usage":{"prompt_tokens":20,"completion_tokens":4}}"#,
            ])
        }
    });
    let repo = crate::tests::repo();
    std::fs::write(repo.path().join("hello.md"), "hi").unwrap();
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let provider = core
        .save_provider(ProviderInput {
            name: "Mock Provider".into(),
            base_url: base,
            wire_api: "openai_chat".into(),
            preset: None,
            api_key: Some("e2e-secret-key".into()),
            auth_header: None,
            extra_headers: Default::default(),
            extra_query: Default::default(),
            extra_body: Value::Null,
            send_reasoning: false,
            models: vec![ModelInfo {
                id: "e2e-model".into(),
                context_window: Some(32_000),
                max_output_tokens: Some(1024),
                price_input: None,
                price_output: None,
                price_cache_read: None,
            }],
        })
        .unwrap();
    assert_eq!(core.providers().unwrap().len(), 1);
    let task = core
        .create_with_engine(
            &repo_id(&core, &repo),
            "HTTP 对话",
            false,
            Some(crate::kernel::ENGINE_ID),
        )
        .unwrap();
    let projected = core.task(&task).unwrap();
    assert_eq!(projected.provider_id.as_deref(), Some(provider.id.as_str()));
    assert_eq!(projected.model_id.as_deref(), Some("e2e-model"));
    assert_eq!(
        core.task_model(&task).unwrap(),
        Some(ModelSelection {
            provider_id: provider.id.clone(),
            model_id: "e2e-model".into()
        })
    );
    core.prompt(&task, "请列出 md 文件").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let current = core.task(&task).unwrap();
        if current.state == "READY_FOR_REVIEW" {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "任务未完成：{}",
            current.state
        );
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
    let events = core.events(&task, 0).unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.kind == "tool.call" && event.data["name"] == "glob"),
        "{events:?}"
    );
    assert!(events
        .iter()
        .any(|event| event.kind == "tool.result" && event.data["status"] == "completed"));
    assert!(events.iter().any(|event| {
        event.data["role"] == "agent" && event.data["chunk"].as_str() == Some("最终回复已收到")
    }));
    let captured = captures.lock().unwrap();
    assert_eq!(captured.len(), 2);
    assert!(captured[0].headers.iter().any(|h| h
        .to_ascii_lowercase()
        .contains("authorization: bearer e2e-secret-key")));
    assert!(captured[0].body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["content"]
            .as_str()
            .unwrap_or_default()
            .contains("请列出 md 文件")));
    drop(captured);
    core.delete_provider(&provider.id).unwrap();
}

#[cfg(windows)]
fn repo_id(core: &crate::Core, repo: &tempfile::TempDir) -> String {
    core.register(repo.path()).unwrap()
}

#[test]
fn query_values_are_percent_encoded() {
    let (base, captures) = serve(|_| {
        sse(&[
            r#"{"choices":[{"delta":{"content":"ok"}}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
        ])
    });
    let mut provider = provider(base, "openai_chat");
    provider
        .extra_query
        .insert("api-version".into(), json!("2024-10-21&x=1"));
    let request = ProviderRequest {
        provider: &provider,
        model_id: "test-model",
        api_key: Some("secret-key"),
        system: "You are Vela",
        tools_json: "[]",
        messages: &[ChatMessage::user("hi")],
        reasoning_effort: None,
        max_tokens: None,
        no_tools: true,
    };
    transport::stream(&request, |_| Ok(()), || false, || Ok(())).unwrap();
    let captures = captures.lock().unwrap();
    assert_eq!(
        captures[0].path,
        "/v1/chat/completions?api-version=2024-10-21%26x%3D1"
    );
}

#[test]
fn probe_models_and_ping_respect_timeouts() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming().take(2).flatten() {
            held.push(stream);
        }
        thread::sleep(Duration::from_secs(2));
    });
    let base = format!("http://{addr}/v1/");
    let client = transport::probe_client_with_timeouts(
        Duration::from_millis(200),
        Duration::from_millis(600),
    )
    .unwrap();
    let provider = provider(base, "openai_chat");
    let started = Instant::now();
    assert!(transport::probe_models_with_client(&client, &provider, Some("key")).is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(transport::ping_with_client(&client, &provider, "test-model", Some("key")).is_err());
    assert!(started.elapsed() < Duration::from_secs(10));
    server.join().unwrap();
}

#[test]
fn truncated_stream_without_done_is_rejected() {
    let (base, _captures) =
        serve(|_| r#"data: {"choices":[{"delta":{"content":"partial"}}]}"#.to_owned() + "\n\n");
    let provider = provider(base, "openai_chat");
    let request = ProviderRequest {
        provider: &provider,
        model_id: "test-model",
        api_key: Some("secret-key"),
        system: "You are Vela",
        tools_json: "[]",
        messages: &[ChatMessage::user("hi")],
        reasoning_effort: None,
        max_tokens: None,
        no_tools: true,
    };
    let mut done = false;
    let result = transport::stream(
        &request,
        |event| {
            if matches!(event, StreamEvent::Done { .. }) {
                done = true;
            }
            Ok(())
        },
        || false,
        || Ok(()),
    );
    assert!(result.is_err(), "缺少 Done 帧不能按成功返回");
    assert!(!done);
}

#[test]
fn sync_providers_from_host_validates_and_keeps_cache_consistent() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let mut initial = provider("https://api.example.com/v1/".into(), "openai_chat");
    initial.id = "syncprov1".into();
    core.sync_providers_from_host(
        vec![initial.clone()],
        vec![ProviderSecret {
            provider_id: "syncprov1".into(),
            api_key: Some("first-key".into()),
        }],
        None,
    )
    .unwrap();
    assert_eq!(
        core.provider_api_key("syncprov1").unwrap().as_deref(),
        Some("first-key")
    );

    let mut bad = initial.clone();
    bad.base_url = "https://api.example.com/v1?api_key=leak".into();
    assert!(core
        .sync_providers_from_host(vec![bad], vec![], None)
        .is_err());
    assert_eq!(core.providers().unwrap().len(), 1);
    assert_eq!(
        core.provider_api_key("syncprov1").unwrap().as_deref(),
        Some("first-key")
    );

    let mut bad = initial.clone();
    bad.extra_headers
        .insert("X-Org".into(), json!("Bearer leaked"));
    assert!(core
        .sync_providers_from_host(vec![bad], vec![], None)
        .is_err());
    assert_eq!(core.providers().unwrap().len(), 1);

    let mut updated = initial.clone();
    updated.base_url = "https://api.updated.example.com/v1/".into();
    assert!(core
        .sync_providers_from_host(
            vec![updated.clone(), updated],
            vec![ProviderSecret {
                provider_id: "syncprov1".into(),
                api_key: Some("second-key".into()),
            }],
            None,
        )
        .is_err());
    assert_eq!(
        core.provider("syncprov1").unwrap().base_url,
        "https://api.example.com/v1/"
    );
    assert_eq!(
        core.provider_api_key("syncprov1").unwrap().as_deref(),
        Some("first-key")
    );

    let mut valid = initial;
    valid.base_url = "https://api.updated.example.com/v1/".into();
    core.sync_providers_from_host(
        vec![valid],
        vec![ProviderSecret {
            provider_id: "syncprov1".into(),
            api_key: Some("second-key".into()),
        }],
        Some(ModelSelection {
            provider_id: "syncprov1".into(),
            model_id: "test-model".into(),
        }),
    )
    .unwrap();
    assert_eq!(
        core.provider("syncprov1").unwrap().base_url,
        "https://api.updated.example.com/v1/"
    );
    assert_eq!(
        core.provider_api_key("syncprov1").unwrap().as_deref(),
        Some("second-key")
    );
    assert_eq!(
        core.default_model().unwrap().unwrap().provider_id,
        "syncprov1"
    );
}

#[test]
fn save_provider_rejects_plaintext_http_with_api_key() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let mut input = ProviderInput {
        name: "LAN".into(),
        base_url: "http://192.168.1.8:11434/v1".into(),
        wire_api: "openai_chat".into(),
        preset: None,
        api_key: Some("leak".into()),
        auth_header: None,
        extra_headers: Default::default(),
        extra_query: Default::default(),
        extra_body: Value::Null,
        send_reasoning: false,
        models: vec![],
    };
    assert!(core.save_provider(input.clone()).is_err());
    input.api_key = None;
    assert!(core.save_provider(input).is_ok());
}

#[test]
fn save_provider_rejects_remote_plain_http_extra() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let mut input = ProviderInput {
        name: "LAN".into(),
        base_url: "http://192.168.1.8:11434/v1".into(),
        wire_api: "openai_chat".into(),
        preset: None,
        api_key: None,
        auth_header: None,
        extra_headers: Default::default(),
        extra_query: Default::default(),
        extra_body: Value::Null,
        send_reasoning: false,
        models: vec![],
    };
    // api_key 留空、凭据藏进 Cookie 头：拒绝。
    input
        .extra_headers
        .insert("Cookie".into(), json!("session=abc123"));
    assert!(core.save_provider(input.clone()).is_err());
    // 任意自定义头（含裸值）与任意 Query 参数：拒绝，不靠嗅探。
    input.extra_headers.clear();
    input
        .extra_headers
        .insert("X-Custom".into(), json!("bare-value"));
    assert!(core.save_provider(input.clone()).is_err());
    input.extra_headers.clear();
    input
        .extra_query
        .insert("api-version".into(), json!("2024-10-21"));
    assert!(core.save_provider(input.clone()).is_err());
    // extra_body 字符串参数拒绝，非字符串参数允许。
    input.extra_query.clear();
    input.extra_body = json!({"reasoning_effort": "high"});
    assert!(core.save_provider(input.clone()).is_err());
    input.extra_body = json!({"enable_thinking": false});
    assert!(core.save_provider(input.clone()).is_ok());
    // 回环 http + 非密钥 extra 允许。
    input.base_url = "http://127.0.0.1:11434/v1".into();
    input
        .extra_headers
        .insert("X-Custom".into(), json!("plain-value"));
    input.extra_body = json!({"reasoning_effort": "high"});
    assert!(core.save_provider(input).is_ok());
}

#[test]
fn legacy_remote_plain_http_extra_blocked_at_send() {
    // 存量配置绕过保存校验直接构造：发送/探测前必须拦截，不发网络请求。
    let mut legacy = provider("http://192.168.1.8:11434/v1/".into(), "openai_chat");
    legacy.api_key_configured = false;
    legacy
        .extra_headers
        .insert("Cookie".into(), json!("session=abc123"));
    let request = ProviderRequest {
        provider: &legacy,
        model_id: "test-model",
        api_key: None,
        system: "You are Vela",
        tools_json: "[]",
        messages: &[ChatMessage::user("hi")],
        reasoning_effort: None,
        max_tokens: None,
        no_tools: true,
    };
    let error = transport::stream(&request, |_| Ok(()), || false, || Ok(())).unwrap_err();
    assert!(format!("{error:#}").contains("明文 HTTP"), "{error:#}");
    assert!(transport::probe_models(&legacy, None).is_err());
    assert!(transport::ping(&legacy, "test-model", None).is_err());
}

#[cfg(windows)]
#[test]
fn delete_provider_and_clear_api_key_remove_keyring_credentials() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let created = core
        .save_provider(ProviderInput {
            name: "Keyring".into(),
            base_url: "https://api.example.com/v1".into(),
            wire_api: "openai_chat".into(),
            preset: None,
            api_key: Some("first-key".into()),
            auth_header: None,
            extra_headers: Default::default(),
            extra_query: Default::default(),
            extra_body: Value::Null,
            send_reasoning: false,
            models: vec![],
        })
        .unwrap();
    assert_eq!(
        super::keyring::get_api_key(&created.id).unwrap().as_deref(),
        Some("first-key")
    );
    core.set_provider_api_key(&created.id, "").unwrap();
    assert!(!core.provider(&created.id).unwrap().api_key_configured);
    assert_eq!(super::keyring::get_api_key(&created.id).unwrap(), None);
    core.set_provider_api_key(&created.id, "second-key")
        .unwrap();
    assert_eq!(
        super::keyring::get_api_key(&created.id).unwrap().as_deref(),
        Some("second-key")
    );
    core.delete_provider(&created.id).unwrap();
    assert_eq!(super::keyring::get_api_key(&created.id).unwrap(), None);
}

fn provider_with_configured_key(core: &crate::Core, name: &str) -> Provider {
    let created = core
        .save_provider(ProviderInput {
            name: name.into(),
            base_url: "https://api.example.com/v1".into(),
            wire_api: "openai_chat".into(),
            preset: None,
            api_key: None,
            auth_header: None,
            extra_headers: Default::default(),
            extra_query: Default::default(),
            extra_body: Value::Null,
            send_reasoning: false,
            models: vec![],
        })
        .unwrap();
    // 只置 DB 标记模拟已配置密钥，不触碰真实凭据库；失败路径靠注入闭包。
    core.db()
        .unwrap()
        .execute(
            "UPDATE providers SET api_key_configured=1 WHERE id=?1",
            [&created.id],
        )
        .unwrap();
    created
}

#[test]
fn delete_provider_keyring_failure_is_recorded_and_retryable() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let created = provider_with_configured_key(&core, "DeleteRetry");

    let error = core
        .delete_provider_with(&created.id, |_| anyhow::bail!("凭据库被锁"))
        .unwrap_err();
    assert!(format!("{error:#}").contains("待清理"), "{error:#}");
    assert!(core.provider(&created.id).is_err());
    assert_eq!(
        core.pending_provider_keyring_deletions().unwrap(),
        vec![created.id.clone()]
    );

    // 再次删除走重试清理，而不是报「提供商不存在」堵死孤儿条目。
    assert!(core
        .delete_provider_with(&created.id, |_| anyhow::bail!("凭据库被锁"))
        .is_err());
    core.delete_provider_with(&created.id, |_| Ok(())).unwrap();
    assert!(core
        .pending_provider_keyring_deletions()
        .unwrap()
        .is_empty());
    // 清理完成后恢复普通语义。
    assert!(core.delete_provider_with(&created.id, |_| Ok(())).is_err());
}

#[test]
fn clear_api_key_keyring_failure_revokes_locally_and_retry_clears() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let created = provider_with_configured_key(&core, "ClearRetry");

    let error = core
        .set_provider_api_key_with(
            &created.id,
            "",
            |_, _| anyhow::bail!("清空不应写入凭据库"),
            |_| anyhow::bail!("凭据库被锁"),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("待清理"), "{error:#}");
    // DB 已落撤销：本地不再读旧密钥，推送快照也会是无密钥。
    assert!(!core.provider(&created.id).unwrap().api_key_configured);
    assert_eq!(core.provider_api_key(&created.id).unwrap(), None);
    assert_eq!(
        core.pending_provider_keyring_deletions().unwrap(),
        vec![created.id.clone()]
    );

    // 再次清空即重试清理。
    core.set_provider_api_key_with(&created.id, "", |_, _| Ok(()), |_| Ok(()))
        .unwrap();
    assert!(core
        .pending_provider_keyring_deletions()
        .unwrap()
        .is_empty());
}

#[test]
fn cleanup_pending_keeps_failures_and_skips_reconfigured() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let failing = provider_with_configured_key(&core, "CleanupFail");
    let reconfigured = provider_with_configured_key(&core, "CleanupSkip");
    for provider in [&failing, &reconfigured] {
        assert!(core
            .set_provider_api_key_with(
                &provider.id,
                "",
                |_, _| Ok(()),
                |_| anyhow::bail!("凭据库被锁"),
            )
            .is_err());
    }
    // 模拟已重新配置新密钥但登记未摘：清理不得误删新密钥。
    core.db()
        .unwrap()
        .execute(
            "UPDATE providers SET api_key_configured=1 WHERE id=?1",
            [&reconfigured.id],
        )
        .unwrap();

    let attempted = Arc::new(Mutex::new(Vec::new()));
    let sink = attempted.clone();
    assert!(core
        .cleanup_pending_provider_keyring_deletions_with(move |id| {
            sink.lock().unwrap().push(id.to_owned());
            anyhow::bail!("凭据库被锁")
        })
        .is_err());
    assert_eq!(*attempted.lock().unwrap(), vec![failing.id.clone()]);
    assert_eq!(
        core.pending_provider_keyring_deletions().unwrap(),
        vec![failing.id.clone()]
    );

    core.cleanup_pending_provider_keyring_deletions_with(|_| Ok(()))
        .unwrap();
    assert!(core
        .pending_provider_keyring_deletions()
        .unwrap()
        .is_empty());
}

#[test]
fn set_api_key_after_concurrent_delete_compensates_keyring() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let created = provider_with_configured_key(&core, "ConcurrentDelete");

    // 注入的写入闭包里并发删行，模拟 UPDATE 命中 0 行。
    let deleter_core = core.clone();
    let compensated = Arc::new(Mutex::new(Vec::new()));
    let sink = compensated.clone();
    let error = core
        .set_provider_api_key_with(
            &created.id,
            "new-key",
            move |id, _| {
                deleter_core
                    .db()
                    .unwrap()
                    .execute("DELETE FROM providers WHERE id=?1", [id])
                    .unwrap();
                Ok(())
            },
            move |id| {
                sink.lock().unwrap().push(id.to_owned());
                Ok(())
            },
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("提供商不存在"), "{error:#}");
    assert_eq!(*compensated.lock().unwrap(), vec![created.id.clone()]);
    assert!(core
        .pending_provider_keyring_deletions()
        .unwrap()
        .is_empty());

    // 补偿删除也失败时登记待清理，不留无记录孤儿。
    let second = provider_with_configured_key(&core, "ConcurrentDelete2");
    let deleter_core = core.clone();
    assert!(core
        .set_provider_api_key_with(
            &second.id,
            "new-key",
            move |id, _| {
                deleter_core
                    .db()
                    .unwrap()
                    .execute("DELETE FROM providers WHERE id=?1", [id])
                    .unwrap();
                Ok(())
            },
            |_| anyhow::bail!("凭据库被锁"),
        )
        .is_err());
    assert_eq!(
        core.pending_provider_keyring_deletions().unwrap(),
        vec![second.id.clone()]
    );
}

#[test]
fn provider_sync_pending_roundtrip() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    assert!(!core.provider_sync_pending().unwrap());
    core.set_provider_sync_pending(true).unwrap();
    assert!(core.provider_sync_pending().unwrap());
    core.set_provider_sync_pending(false).unwrap();
    assert!(!core.provider_sync_pending().unwrap());
}

#[test]
fn push_providers_serialized_old_snapshot_cannot_overwrite_revocation() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let created = core
        .save_provider(ProviderInput {
            name: "PushRace".into(),
            base_url: "https://api.example.com/v1".into(),
            wire_api: "openai_chat".into(),
            preset: None,
            api_key: None,
            auth_header: None,
            extra_headers: Default::default(),
            extra_query: Default::default(),
            extra_body: Value::Null,
            send_reasoning: false,
            models: vec![],
        })
        .unwrap();
    core.set_provider_sync_pending(true).unwrap();

    // 第一次推送（模拟列表重试）读到含该提供商的快照后在 RPC 里阻塞；
    // 期间删除提供商（撤销），第二次推送必须排队等锁、之后读到新
    // 状态覆盖，不能让旧快照最后落到 WSL 并误清待重试标记。
    let records: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let first_core = core.clone();
    let first_records = records.clone();
    let first = thread::spawn(move || {
        first_core.push_providers_to_host(move |providers, _secrets, _default| {
            first_records
                .lock()
                .unwrap()
                .push(providers.iter().map(|p| p.id.clone()).collect());
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            Ok(())
        })
    });
    entered_rx.recv().unwrap();

    core.delete_provider(&created.id).unwrap();

    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let (second_entered_tx, second_entered_rx) = std::sync::mpsc::channel::<()>();
    let second_core = core.clone();
    let second_records = records.clone();
    let second = thread::spawn(move || {
        started_tx.send(()).unwrap();
        second_core.push_providers_to_host(move |providers, _secrets, _default| {
            second_entered_tx.send(()).unwrap();
            second_records
                .lock()
                .unwrap()
                .push(providers.iter().map(|p| p.id.clone()).collect());
            Ok(())
        })
    });
    started_rx.recv().unwrap();
    // 第二次推送在锁外等待：尚未读快照、尚未进入推送闭包。
    thread::sleep(Duration::from_millis(100));
    assert!(second_entered_rx.try_recv().is_err());

    release_tx.send(()).unwrap();
    first.join().unwrap().unwrap();
    second.join().unwrap().unwrap();

    assert_eq!(
        *records.lock().unwrap(),
        vec![vec![created.id.clone()], Vec::<String>::new()]
    );
    assert!(!core.provider_sync_pending().unwrap());
}

#[test]
fn retry_pending_provider_push_respects_marker() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let created = core
        .save_provider(ProviderInput {
            name: "PushRetry".into(),
            base_url: "https://api.example.com/v1".into(),
            wire_api: "openai_chat".into(),
            preset: None,
            api_key: None,
            auth_header: None,
            extra_headers: Default::default(),
            extra_query: Default::default(),
            extra_body: Value::Null,
            send_reasoning: false,
            models: vec![],
        })
        .unwrap();

    // 无待重试标记时不推送。
    let pushed = core
        .retry_pending_provider_push(|_, _, _| anyhow::bail!("不应推送"))
        .unwrap();
    assert!(!pushed);

    // 推送失败登记待重试；重试仍失败保留标记；重试成功清标记。
    assert!(core
        .push_providers_to_host(|_, _, _| anyhow::bail!("WSL 不可达"))
        .is_err());
    assert!(core.provider_sync_pending().unwrap());
    assert!(core
        .retry_pending_provider_push(|_, _, _| anyhow::bail!("WSL 仍不可达"))
        .is_err());
    assert!(core.provider_sync_pending().unwrap());

    let records: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = records.clone();
    let pushed = core
        .retry_pending_provider_push(move |providers, _secrets, _default| {
            sink.lock()
                .unwrap()
                .push(providers.iter().map(|p| p.id.clone()).collect());
            Ok(())
        })
        .unwrap();
    assert!(pushed);
    assert_eq!(*records.lock().unwrap(), vec![vec![created.id.clone()]]);
    assert!(!core.provider_sync_pending().unwrap());
}

#[test]
fn set_api_key_update_error_compensates_or_accepts_effective_key() {
    let home = tempfile::tempdir().unwrap();
    let core = crate::Core::open(home.path().to_path_buf()).unwrap();
    let record_pending = |core: &crate::Core, id: &str| {
        core.db()
            .unwrap()
            .execute(
                "INSERT INTO app_settings(key,value) VALUES('pending_provider_keyring_deletions',?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [format!("[\"{id}\"]")],
            )
            .unwrap();
    };
    // DB 本就标记已配置：新密钥实际已生效，按成功返回且摘掉待清理
    // 登记，不补偿删除新密钥。
    let configured = provider_with_configured_key(&core, "UpdateErrConfigured");
    record_pending(&core, &configured.id);
    // 触发器模拟 UPDATE 报错（新密钥已写入凭据库之后）。
    core.db()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_provider_update BEFORE UPDATE ON providers
             BEGIN SELECT RAISE(ABORT, '模拟 UPDATE 失败'); END;",
        )
        .unwrap();

    let deleted = Arc::new(Mutex::new(Vec::new()));
    let sink = deleted.clone();
    core.set_provider_api_key_with(
        &configured.id,
        "new-key",
        |_, _| Ok(()),
        move |id| {
            sink.lock().unwrap().push(id.to_owned());
            Ok(())
        },
    )
    .unwrap();
    assert!(deleted.lock().unwrap().is_empty());
    assert!(core
        .pending_provider_keyring_deletions()
        .unwrap()
        .is_empty());

    // 此前已清空（未标记）且登记待清理：补偿删除刚写入的条目并报错，
    // 不留给下次列表清理误删；补偿也失败时保留登记待重试。
    let cleared = core
        .save_provider(ProviderInput {
            name: "UpdateErrCleared".into(),
            base_url: "https://api.example.com/v1".into(),
            wire_api: "openai_chat".into(),
            preset: None,
            api_key: None,
            auth_header: None,
            extra_headers: Default::default(),
            extra_query: Default::default(),
            extra_body: Value::Null,
            send_reasoning: false,
            models: vec![],
        })
        .unwrap();
    record_pending(&core, &cleared.id);
    let deleted = Arc::new(Mutex::new(Vec::new()));
    let sink = deleted.clone();
    let error = core
        .set_provider_api_key_with(
            &cleared.id,
            "new-key",
            |_, _| Ok(()),
            move |id| {
                sink.lock().unwrap().push(id.to_owned());
                Ok(())
            },
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("补偿"), "{error:#}");
    assert_eq!(*deleted.lock().unwrap(), vec![cleared.id.clone()]);
    assert!(core
        .pending_provider_keyring_deletions()
        .unwrap()
        .is_empty());

    record_pending(&core, &cleared.id);
    let error = core
        .set_provider_api_key_with(
            &cleared.id,
            "new-key",
            |_, _| Ok(()),
            |_| anyhow::bail!("凭据库被锁"),
        )
        .unwrap_err();
    assert!(format!("{error:#}").contains("待清理"), "{error:#}");
    assert_eq!(
        core.pending_provider_keyring_deletions().unwrap(),
        vec![cleared.id.clone()]
    );

    core.db()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_provider_update;")
        .unwrap();
}
