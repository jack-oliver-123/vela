use super::model::{endpoint_url, validate_provider_for_send, Provider, WireApi};
use anyhow::{anyhow, bail, ensure, Context, Result};
use genai::{
    adapter::AdapterKind,
    chat::{ChatMessage, ChatOptions, ChatRequest, ChatStreamEvent, ContentPart, Tool, ToolName},
    resolver::{AuthData, Endpoint, ProviderConfig},
    ModelIden, ModelSpec, ServiceTarget,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub enum StreamEvent {
    Chunk(String),
    Reasoning(String),
    Done {
        input: u64,
        cached: u64,
        output: u64,
        cache_creation: Option<u64>,
        tools: Vec<genai::chat::ToolCall>,
        thought_signatures: Vec<String>,
        custom_thought_blocks: Vec<Value>,
    },
}

pub struct ProviderRequest<'a> {
    pub provider: &'a Provider,
    pub model_id: &'a str,
    pub api_key: Option<&'a str>,
    pub system: &'a str,
    pub tools_json: &'a str,
    pub messages: &'a [ChatMessage],
    pub reasoning_effort: Option<&'a str>,
    pub max_tokens: Option<u64>,
    pub no_tools: bool,
}

fn sanitize_error(text: &str, key: Option<&str>) -> String {
    let mut text = text.to_owned();
    if let Some(key) = key {
        if !key.is_empty() {
            text = text.replace(key, "[REDACTED]");
        }
    }
    text.chars().take(400).collect()
}

fn wire_adapter(wire: WireApi) -> AdapterKind {
    match wire {
        WireApi::OpenAiChat => AdapterKind::OpenAI,
        WireApi::OpenAiResponses => AdapterKind::OpenAIResp,
        WireApi::AnthropicMessages => AdapterKind::Anthropic,
    }
}

fn auth_headers(provider: &Provider, api_key: Option<&str>) -> Result<HashMap<String, String>> {
    let mut headers = HashMap::new();
    for (name, value) in &provider.extra_headers {
        let value = value
            .as_str()
            .with_context(|| format!("请求头 {name} 必须是字符串"))?;
        headers.insert(name.clone(), value.to_owned());
    }
    let wire = provider.wire().context("提供商协议无效")?;
    let default_credential = match wire {
        WireApi::AnthropicMessages => "x-api-key",
        _ => "authorization",
    };
    let custom_auth = provider
        .auth_header
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    if custom_auth.is_some_and(|name| !name.eq_ignore_ascii_case(default_credential)) {
        headers.remove(default_credential);
        headers.retain(|name, _| !name.eq_ignore_ascii_case(default_credential));
    }
    if let Some(key) = api_key {
        if key.is_empty() {
            return Ok(headers);
        }
        let name = custom_auth.unwrap_or(default_credential);
        let value = if name.eq_ignore_ascii_case("authorization") {
            format!("Bearer {key}")
        } else {
            key.to_owned()
        };
        headers.insert(name.to_owned(), value);
    }
    if wire == WireApi::AnthropicMessages {
        headers
            .entry("anthropic-version".into())
            .or_insert_with(|| "2023-06-01".into());
    }
    Ok(headers)
}

fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn with_query(url: &str, extra_query: &HashMap<String, String>) -> Result<String> {
    let (base, mut pairs) = reqwest_like_url(url)?;
    for (name, value) in extra_query {
        pairs.push((percent_encode(name), percent_encode(value)));
    }
    if pairs.is_empty() {
        return Ok(base);
    }
    let query = pairs
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    Ok(format!("{base}?{query}"))
}

fn genai_base_url(
    base_url: &str,
    wire: WireApi,
    extra_query: &HashMap<String, String>,
) -> Result<String> {
    let base = base_url.trim_end_matches('/');
    let url = match wire {
        WireApi::OpenAiChat | WireApi::OpenAiResponses => format!("{base}/"),
        WireApi::AnthropicMessages => {
            if base.ends_with("/v1") {
                format!("{base}/")
            } else {
                format!("{base}/v1/")
            }
        }
    };
    with_query(&url, extra_query)
}

fn request_url(
    base_url: &str,
    wire: WireApi,
    extra_query: &HashMap<String, String>,
) -> Result<String> {
    let url = endpoint_url(base_url, wire);
    if extra_query.is_empty() {
        return Ok(url);
    }
    with_query(&url, extra_query)
}

fn reqwest_like_url(raw: &str) -> Result<(String, Vec<(String, String)>)> {
    let (base, query) = raw.split_once('?').unwrap_or((raw, ""));
    let mut pairs = Vec::new();
    for part in query.split('&').filter(|part| !part.is_empty()) {
        let (name, value) = part.split_once('=').unwrap_or((part, ""));
        pairs.push((name.to_owned(), value.to_owned()));
    }
    Ok((base.to_owned(), pairs))
}

fn tools(tools_json: &str) -> Result<Vec<Tool>> {
    let specs: Value = serde_json::from_str(tools_json)?;
    let array = specs.as_array().context("工具目录格式无效")?;
    let mut tools = Vec::with_capacity(array.len());
    for spec in array {
        tools.push(Tool {
            name: ToolName::Custom(spec["name"].as_str().context("工具缺少名称")?.to_owned()),
            description: spec["description"].as_str().map(str::to_owned),
            schema: Some(spec["inputSchema"].clone()),
            custom_format: None,
            strict: None,
            config: None,
            cache_control: None,
            eager_input_streaming: None,
        });
    }
    Ok(tools)
}

fn reasoning_effort(raw: &str) -> Option<genai::chat::ReasoningEffort> {
    match raw {
        "low" => Some(genai::chat::ReasoningEffort::Low),
        "medium" => Some(genai::chat::ReasoningEffort::Medium),
        "high" => Some(genai::chat::ReasoningEffort::High),
        _ => None,
    }
}

pub(super) fn probe_client_with_timeouts(
    connect: Duration,
    total: Duration,
) -> Result<genai::Client> {
    genai::Client::builder()
        .with_web_config(
            genai::WebConfig::default()
                .with_connect_timeout(connect)
                .with_timeout(total),
        )
        .build()
        .context("无法创建 HTTP 客户端")
}

fn probe_client() -> Result<genai::Client> {
    probe_client_with_timeouts(Duration::from_secs(10), Duration::from_secs(30))
}

pub fn probe_models(provider: &Provider, api_key: Option<&str>) -> Result<Vec<String>> {
    probe_models_with_client(&probe_client()?, provider, api_key)
}

pub(super) fn probe_models_with_client(
    client: &genai::Client,
    provider: &Provider,
    api_key: Option<&str>,
) -> Result<Vec<String>> {
    validate_provider_for_send(provider, api_key)?;
    let wire = provider.wire().context("提供商协议无效")?;
    if provider.auth_header.is_some()
        || !provider.extra_headers.is_empty()
        || !provider.extra_query.is_empty()
    {
        bail!("自定义鉴权或附加参数下跳过模型列表探测");
    }
    let endpoint = genai_base_url(&provider.base_url, wire, &HashMap::new())?;
    let auth = match api_key.filter(|key| !key.is_empty()) {
        Some(key) => AuthData::Key(key.to_owned()),
        None => AuthData::None,
    };
    let config = ProviderConfig::from_endpoint(Endpoint::from_owned(endpoint)).with_auth(auth);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("无法创建异步运行时")?;
    let models = runtime
        .block_on(client.all_model_names(wire_adapter(wire), config))
        .map_err(|error| anyhow!("{}", sanitize_error(&format!("{error}"), api_key)))?;
    Ok(models)
}

fn extra_query_map(provider: &Provider) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    for (name, value) in &provider.extra_query {
        map.insert(
            name.clone(),
            value.as_str().context("Query 参数必须是字符串")?.to_owned(),
        );
    }
    Ok(map)
}

pub fn ping(provider: &Provider, model_id: &str, api_key: Option<&str>) -> Result<()> {
    ping_with_client(&probe_client()?, provider, model_id, api_key)
}

pub(super) fn ping_with_client(
    client: &genai::Client,
    provider: &Provider,
    model_id: &str,
    api_key: Option<&str>,
) -> Result<()> {
    let spec = build_spec(provider, model_id, api_key)?;
    let headers = auth_headers(provider, api_key)?;
    let mut options = ChatOptions::default()
        .with_max_tokens(1)
        .with_capture_usage(true);
    if !headers.is_empty() {
        options = options.with_extra_headers(headers);
    }
    if provider.extra_body.is_object() {
        options = options.with_extra_body(provider.extra_body.clone());
    }
    let request = ChatRequest::new(vec![ChatMessage::user("ping")]);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("无法创建异步运行时")?;
    let response = runtime
        .block_on(client.exec_chat(spec, request, Some(&options)))
        .map_err(|error| anyhow!("{}", sanitize_error(&format!("{error}"), api_key)))?;
    ensure!(!response.content.is_empty(), "模型未返回有效响应");
    Ok(())
}

fn build_spec(provider: &Provider, model_id: &str, api_key: Option<&str>) -> Result<ModelSpec> {
    // ping 与 stream 共用此入口：存量远程明文 HTTP + extra / 疑似凭据
    // extra 在组装请求前拦截，不发出任何明文凭据。
    validate_provider_for_send(provider, api_key)?;
    let wire = provider.wire().context("提供商协议无效")?;
    let headers = auth_headers(provider, api_key)?;
    let extra_query = extra_query_map(provider)?;
    let url = request_url(&provider.base_url, wire, &extra_query)?;
    let genai_url = genai_base_url(&provider.base_url, wire, &extra_query)?;
    let custom_auth = provider.auth_header.is_some()
        || !provider.extra_headers.is_empty()
        || (api_key.is_none_or(str::is_empty) && wire != WireApi::AnthropicMessages);
    let auth = if custom_auth {
        AuthData::RequestOverride {
            url,
            headers: headers.into(),
        }
    } else {
        AuthData::Key(api_key.unwrap_or("vela-local").to_owned())
    };
    let target = ServiceTarget {
        endpoint: Endpoint::from_owned(genai_url),
        auth,
        model: ModelIden::new(wire_adapter(wire), model_id.to_owned()),
    };
    Ok(ModelSpec::Target(target))
}

pub fn stream(
    request: &ProviderRequest<'_>,
    mut on_event: impl FnMut(StreamEvent) -> Result<()>,
    cancelled: impl Fn() -> bool,
    mut idle: impl FnMut() -> Result<()>,
) -> Result<()> {
    let provider = request.provider;
    let wire = provider.wire().context("提供商协议无效")?;
    let spec = build_spec(provider, request.model_id, request.api_key)?;
    let headers = auth_headers(provider, request.api_key)?;
    let extra_query = extra_query_map(provider)?;
    let _url = genai_base_url(&provider.base_url, wire, &extra_query)?;
    let client = genai::Client::new().context("无法创建 HTTP 客户端")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("无法创建异步运行时")?;
    let tool_specs = if request.no_tools {
        Vec::new()
    } else {
        tools(request.tools_json)?
    };
    let messages = request.messages.to_vec();
    let chat_request = ChatRequest {
        system: Some(request.system.to_owned()),
        messages,
        tools: (!tool_specs.is_empty()).then_some(tool_specs),
        previous_response_id: None,
        store: Some(false),
    };
    let mut options = ChatOptions::default()
        .with_capture_usage(true)
        .with_capture_content(true)
        .with_capture_tool_calls(true)
        .with_capture_reasoning_content(true)
        .with_stream_read_timeout(Duration::from_secs(120))
        .with_stream_header_timeout(Duration::from_secs(60));
    if let Some(max) = request.max_tokens {
        options = options.with_max_tokens(max as u32);
    }
    if let Some(effort) = request.reasoning_effort.and_then(reasoning_effort) {
        options = options.with_reasoning_effort(effort);
    }
    if wire == WireApi::AnthropicMessages {
        options = options.with_cache_control(genai::chat::CacheControl::Ephemeral);
    }
    if wire == WireApi::OpenAiResponses {
        options = options.with_capture_reasoning_content(true);
    }
    if provider.extra_body.is_object() {
        let mut merged = provider.extra_body.clone();
        if wire == WireApi::OpenAiChat {
            let body = merged.as_object_mut().context("extra_body 必须是对象")?;
            body.entry("stream_options")
                .or_insert_with(|| json!({"include_usage": true}));
        }
        options = options.with_extra_body(merged);
    } else if wire == WireApi::OpenAiChat {
        options = options.with_extra_body(json!({"stream_options": {"include_usage": true}}));
    }
    if !headers.is_empty() {
        options = options.with_extra_headers(headers.clone());
    }

    let mut last_error = String::new();
    for attempt in 0..=2u32 {
        if cancelled() {
            bail!("模型已取消");
        }
        let mut started = false;
        let result: Result<()> = runtime.block_on(async {
            use futures_util::StreamExt;
            let stream = match client
                .exec_chat_stream(spec.clone(), chat_request.clone(), Some(&options))
                .await
            {
                Ok(stream) => stream,
                Err(error) => {
                    return Err(anyhow!(
                        "{}",
                        sanitize_error(&format!("{error}"), request.api_key)
                    ));
                }
            };
            let mut source = stream.stream;
            let mut last_activity = Instant::now();
            let mut done = false;
            loop {
                if cancelled() {
                    bail!("模型已取消");
                }
                match tokio::time::timeout(Duration::from_secs(1), source.next()).await {
                    Ok(Some(Ok(ChatStreamEvent::Chunk(chunk)))) if !chunk.content.is_empty() => {
                        last_activity = Instant::now();
                        started = true;
                        on_event(StreamEvent::Chunk(chunk.content))?;
                    }
                    Ok(Some(Ok(ChatStreamEvent::ReasoningChunk(chunk))))
                        if !chunk.content.is_empty() =>
                    {
                        last_activity = Instant::now();
                        started = true;
                        on_event(StreamEvent::Reasoning(chunk.content))?;
                    }
                    Ok(Some(Ok(ChatStreamEvent::ToolCallChunk(_)))) => {
                        last_activity = Instant::now();
                        started = true;
                    }
                    Ok(Some(Ok(ChatStreamEvent::End(end)))) => {
                        done = true;
                        let usage = end.captured_usage;
                        let mut signatures = Vec::new();
                        let mut custom_blocks = Vec::new();
                        if let Some(content) = end.captured_content.as_ref() {
                            for part in content.parts() {
                                match part {
                                    ContentPart::ThoughtSignature(signature) => {
                                        signatures.push(signature.clone());
                                    }
                                    ContentPart::Custom(custom)
                                        if custom.typ() == Some("redacted_thinking") =>
                                    {
                                        custom_blocks.push(custom.data.clone());
                                    }
                                    _ => {}
                                }
                            }
                        }
                        let (input, cached, output) = usage
                            .as_ref()
                            .map(|usage| {
                                (
                                    usage.prompt_tokens.unwrap_or_default().max(0) as u64,
                                    usage
                                        .prompt_tokens_details
                                        .as_ref()
                                        .and_then(|details| details.cached_tokens)
                                        .unwrap_or_default()
                                        .max(0) as u64,
                                    usage.completion_tokens.unwrap_or_default().max(0) as u64,
                                )
                            })
                            .unwrap_or_default();
                        let cache_creation = usage.as_ref().and_then(|usage| {
                            usage
                                .prompt_tokens_details
                                .as_ref()
                                .and_then(|details| details.cache_creation_tokens)
                                .map(|count| count.max(0) as u64)
                        });
                        on_event(StreamEvent::Done {
                            input,
                            cached,
                            output,
                            cache_creation,
                            tools: end
                                .captured_content
                                .as_ref()
                                .map(|content| content.tool_calls().into_iter().cloned().collect())
                                .unwrap_or_default(),
                            thought_signatures: signatures,
                            custom_thought_blocks: custom_blocks,
                        })?;
                        break;
                    }
                    Ok(Some(Ok(_))) => {
                        last_activity = Instant::now();
                    }
                    Ok(Some(Err(error))) => {
                        return Err(anyhow!(
                            "{}",
                            sanitize_error(&format!("{error}"), request.api_key)
                        ));
                    }
                    Ok(None) => break,
                    Err(_) => {
                        if last_activity.elapsed() >= Duration::from_secs(120) {
                            bail!("模型响应超时（120 秒无新数据）");
                        }
                        idle()?;
                    }
                }
            }
            ensure!(done, "模型响应流提前结束，未收到完整结束帧");
            Ok(())
        });
        if cancelled() {
            bail!("模型已取消");
        }
        match result {
            Ok(()) => {
                idle()?;
                return Ok(());
            }
            Err(error) => {
                last_error = error.to_string();
                if attempt < 2 && !started && retryable(&last_error) {
                    let backoff = if last_error.contains("429") {
                        1 << (attempt + 1)
                    } else {
                        1 << attempt
                    };
                    std::thread::sleep(
                        Duration::from_secs(backoff as u64).min(Duration::from_secs(15)),
                    );
                    continue;
                }
                bail!("{}", last_error);
            }
        }
    }
    bail!("模型请求失败：{}", last_error)
}

fn retryable(message: &str) -> bool {
    message.contains("429")
        || message.contains("500")
        || message.contains("502")
        || message.contains("503")
        || message.contains("504")
        || message.to_ascii_lowercase().contains("timed out")
        || message.to_ascii_lowercase().contains("connection")
}
