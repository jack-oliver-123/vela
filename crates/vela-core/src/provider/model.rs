use anyhow::Context;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireApi {
    OpenAiChat,
    OpenAiResponses,
    AnthropicMessages,
}

impl WireApi {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiChat => "openai_chat",
            Self::OpenAiResponses => "openai_responses",
            Self::AnthropicMessages => "anthropic_messages",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "openai_chat" => Some(Self::OpenAiChat),
            "openai_responses" => Some(Self::OpenAiResponses),
            "anthropic_messages" => Some(Self::AnthropicMessages),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_input: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_output: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_cache_read: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub wire_api: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub api_key_configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_header: Option<String>,
    #[serde(default)]
    pub extra_headers: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub extra_query: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub extra_body: serde_json::Value,
    pub send_reasoning: bool,
    pub models: Vec<ModelInfo>,
    pub status: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInput {
    pub name: String,
    pub base_url: String,
    pub wire_api: String,
    #[serde(default)]
    pub preset: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub auth_header: Option<String>,
    #[serde(default)]
    pub extra_headers: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub extra_query: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub extra_body: serde_json::Value,
    #[serde(default)]
    pub send_reasoning: bool,
    #[serde(default)]
    pub models: Vec<ModelInfo>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    pub provider_id: String,
    pub model_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTestResult {
    pub status: String,
    pub latency_ms: u64,
    pub models: Vec<String>,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSecret {
    pub provider_id: String,
    pub api_key: Option<String>,
}

impl Provider {
    pub fn wire(&self) -> Option<WireApi> {
        WireApi::parse(&self.wire_api)
    }

    pub fn find_model(&self, model_id: &str) -> Option<&ModelInfo> {
        self.models.iter().find(|model| model.id == model_id)
    }
}

pub fn requires_reasoning_echo(base_url: &str) -> bool {
    let lower = base_url.to_ascii_lowercase();
    lower.contains("api.deepseek.com")
        || lower.contains("api.moonshot.cn")
        || lower.contains("api.moonshot.ai")
}

fn is_loopback_authority(authority: &str) -> bool {
    let host = authority
        .rsplit_once(':')
        .map(|(host, _)| host)
        .unwrap_or(authority)
        .trim_start_matches('[')
        .trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host.eq_ignore_ascii_case("::1")
        || (host.starts_with("127.")
            && host
                .split('.')
                .skip(1)
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())))
}

pub fn normalize_base_url(raw: &str, wire: WireApi) -> anyhow::Result<String> {
    let value = raw.trim().trim_end_matches('/');
    anyhow::ensure!(!value.is_empty(), "接口地址不能为空");
    anyhow::ensure!(
        !value
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace()),
        "接口地址不能包含空白或控制字符"
    );
    let full_suffix = match wire {
        WireApi::OpenAiChat => "/chat/completions",
        WireApi::OpenAiResponses => "/responses",
        WireApi::AnthropicMessages => "/v1/messages",
    };
    let value = value.strip_suffix(full_suffix).unwrap_or(value);
    let value = match wire {
        WireApi::OpenAiResponses => value.strip_suffix("/chat/completions").unwrap_or(value),
        WireApi::AnthropicMessages => value
            .strip_suffix("/chat/completions")
            .or_else(|| value.strip_suffix("/responses"))
            .unwrap_or(value),
        WireApi::OpenAiChat => value
            .strip_suffix("/responses")
            .or_else(|| value.strip_suffix("/messages"))
            .unwrap_or(value),
    };
    let value = value
        .strip_suffix("/v1/messages")
        .or_else(|| value.strip_suffix("/messages"))
        .unwrap_or(value);
    anyhow::ensure!(
        value.starts_with("https://") || value.starts_with("http://"),
        "接口地址必须以 http:// 或 https:// 开头"
    );
    anyhow::ensure!(
        !value.contains(['?', '#']),
        "接口地址不能包含 Query 或 Fragment，附加参数请单独配置"
    );
    let authority = value
        .split_once("://")
        .and_then(|(_, rest)| rest.split('/').next())
        .unwrap_or_default();
    anyhow::ensure!(!authority.contains('@'), "接口地址不能包含用户名或密码");
    anyhow::ensure!(
        !authority.is_empty()
            && authority.chars().all(|ch| {
                ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | ':' | '[' | ']')
            }),
        "接口地址主机名无效"
    );
    if let Some((_, port)) = authority.rsplit_once(':') {
        anyhow::ensure!(
            !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()),
            "接口地址端口无效"
        );
    }
    if wire == WireApi::AnthropicMessages && !value.ends_with("/v1") {
        return Ok(format!("{value}/v1/"));
    }
    Ok(format!("{value}/"))
}

/// 明文 HTTP 只在本机回环地址允许携带密钥，避免 API Key 经局域网/公网泄露。
pub fn validate_plain_http_credentials(
    base_url: &str,
    has_credentials: bool,
) -> anyhow::Result<()> {
    if has_credentials && base_url.starts_with("http://") {
        let authority = base_url
            .split_once("://")
            .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
            .unwrap_or_default();
        anyhow::ensure!(
            is_loopback_authority(authority),
            "明文 HTTP 地址仅允许本机回环携带 API Key，远程地址请使用 HTTPS"
        );
    }
    Ok(())
}

fn validate_header_token(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

pub fn validate_auth_header(name: Option<&str>) -> anyhow::Result<()> {
    if let Some(name) = name.map(str::trim).filter(|name| !name.is_empty()) {
        anyhow::ensure!(validate_header_token(name), "自定义鉴权头名称无效");
    }
    Ok(())
}

/// 保存与 WSL 同步入口共用同一套字段校验，避免未经校验的提供商配置落库。
pub(crate) fn validate_provider_fields(
    name: &str,
    base_url: &str,
    wire_api: &str,
    auth_header: Option<&str>,
    extra_headers: &serde_json::Map<String, serde_json::Value>,
    extra_query: &serde_json::Map<String, serde_json::Value>,
    extra_body: &serde_json::Value,
) -> anyhow::Result<(WireApi, String)> {
    let wire = WireApi::parse(wire_api).context("不支持的提供商协议")?;
    anyhow::ensure!(!name.trim().is_empty(), "提供商名称不能为空");
    let base_url = normalize_base_url(base_url, wire)?;
    validate_auth_header(auth_header)?;
    validate_extra_json(extra_headers, extra_query, extra_body)?;
    Ok((wire, base_url))
}

pub fn endpoint_url(base_url: &str, wire: WireApi) -> String {
    let base = base_url.trim_end_matches('/');
    match wire {
        WireApi::OpenAiChat => format!("{base}/chat/completions"),
        WireApi::OpenAiResponses => format!("{base}/responses"),
        WireApi::AnthropicMessages => {
            if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            }
        }
    }
}

pub fn models_url(base_url: &str, wire: WireApi) -> String {
    let base = endpoint_url(base_url, wire);
    let base = base
        .strip_suffix("/chat/completions")
        .or_else(|| base.strip_suffix("/responses"))
        .or_else(|| base.strip_suffix("/v1/messages"))
        .unwrap_or(&base);
    format!("{base}/models")
}

fn secret_key(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        "key",
        "token",
        "secret",
        "password",
        "authorization",
        "api-key",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

pub fn validate_extra_json(
    extra_headers: &serde_json::Map<String, serde_json::Value>,
    extra_query: &serde_json::Map<String, serde_json::Value>,
    extra_body: &serde_json::Value,
) -> anyhow::Result<()> {
    const RESERVED_BODY_KEYS: &[&str] = &[
        "model",
        "messages",
        "input",
        "tools",
        "stream",
        "system",
        "tool_choice",
        "store",
        "include",
    ];
    let secret_value = |value: &str| -> bool {
        let lower = value.trim().to_ascii_lowercase();
        lower.starts_with("bearer ")
            || lower.starts_with("basic ")
            || lower.starts_with("token ")
            || lower.starts_with("sk-")
    };
    let safe_value = |value: &str, label: &str| -> anyhow::Result<()> {
        anyhow::ensure!(
            !value.chars().any(|ch| ch.is_control()),
            "{label} 不能包含控制字符"
        );
        anyhow::ensure!(
            !secret_value(value),
            "{label} 不得包含密钥值，请放在 API Key 栏"
        );
        Ok(())
    };
    for (name, value) in extra_headers {
        anyhow::ensure!(
            !secret_key(name),
            "密钥类请求头 {name} 请通过鉴权头 + API Key 配置"
        );
        anyhow::ensure!(validate_header_token(name), "自定义请求头名称无效");
        anyhow::ensure!(value.is_string(), "自定义请求头 {name} 必须是字符串");
        safe_value(
            value.as_str().unwrap_or_default(),
            &format!("自定义请求头 {name}"),
        )?;
    }
    for (name, value) in extra_query {
        anyhow::ensure!(
            !secret_key(name),
            "密钥类参数 {name} 请放在 API Key 栏，不要写入附加 Query"
        );
        anyhow::ensure!(
            !name.is_empty()
                && name.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                }),
            "附加 Query 参数名称 {name} 无效"
        );
        anyhow::ensure!(value.is_string(), "附加 Query 参数 {name} 必须是字符串");
        safe_value(
            value.as_str().unwrap_or_default(),
            &format!("附加 Query 参数 {name}"),
        )?;
    }
    anyhow::ensure!(
        extra_body.is_null() || extra_body.is_object(),
        "附加请求体必须是 JSON 对象"
    );
    fn validate_body(value: &serde_json::Value, path: &str) -> anyhow::Result<()> {
        match value {
            serde_json::Value::Object(object) => {
                for (name, child) in object {
                    anyhow::ensure!(
                        !secret_key(name),
                        "密钥类参数 {path}{name} 请放在 API Key 栏"
                    );
                    validate_body(child, &format!("{path}{name}."))?;
                }
            }
            serde_json::Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    validate_body(child, &format!("{path}[{index}]."))?;
                }
            }
            serde_json::Value::String(text) => {
                anyhow::ensure!(
                    !text.chars().any(|ch| ch.is_control()),
                    "附加请求体 {path} 不能包含控制字符"
                );
                anyhow::ensure!(
                    !(text.trim().to_ascii_lowercase().starts_with("bearer ")
                        || text.trim().to_ascii_lowercase().starts_with("sk-")),
                    "附加请求体 {path} 不得包含密钥值，请放在 API Key 栏"
                );
            }
            _ => {}
        }
        Ok(())
    }
    if let Some(object) = extra_body.as_object() {
        for (name, _) in object {
            anyhow::ensure!(
                !RESERVED_BODY_KEYS.contains(&name.as_str()),
                "附加请求体不得覆盖核心字段 {name}"
            );
        }
        validate_body(extra_body, "")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn normalizes_base_urls_without_double_v1_or_suffix() {
        assert_eq!(
            normalize_base_url("https://api.openai.com/v1/", WireApi::OpenAiChat).unwrap(),
            "https://api.openai.com/v1/"
        );
        assert_eq!(
            normalize_base_url("https://api.anthropic.com/", WireApi::AnthropicMessages).unwrap(),
            "https://api.anthropic.com/v1/"
        );
        assert_eq!(
            normalize_base_url(
                "https://example.com/v1/chat/completions",
                WireApi::OpenAiChat
            )
            .unwrap(),
            "https://example.com/v1/"
        );
        assert_eq!(
            endpoint_url("https://api.anthropic.com/v1/", WireApi::AnthropicMessages),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            models_url("https://api.openai.com/v1/", WireApi::OpenAiResponses),
            "https://api.openai.com/v1/models"
        );
    }

    #[test]
    fn rejects_secret_leakage_in_extra_fields() {
        let mut query = serde_json::Map::new();
        query.insert("api_key".into(), serde_json::json!("bad"));
        assert!(
            validate_extra_json(&serde_json::Map::new(), &query, &serde_json::json!({})).is_err()
        );
        assert!(validate_extra_json(
            &serde_json::Map::new(),
            &serde_json::Map::new(),
            &serde_json::json!({"messages": []})
        )
        .is_err());
        assert!(validate_extra_json(
            &serde_json::Map::new(),
            &serde_json::Map::new(),
            &serde_json::json!({"enable_thinking": false})
        )
        .is_ok());
        let mut headers = serde_json::Map::new();
        headers.insert("Authorization".into(), serde_json::json!("Bearer leaked"));
        assert!(
            validate_extra_json(&headers, &serde_json::Map::new(), &serde_json::Value::Null)
                .is_err()
        );
        let mut headers = serde_json::Map::new();
        headers.insert("X-Org".into(), serde_json::json!(1));
        assert!(
            validate_extra_json(&headers, &serde_json::Map::new(), &serde_json::Value::Null)
                .is_err()
        );
        assert!(validate_extra_json(
            &serde_json::Map::new(),
            &serde_json::Map::new(),
            &serde_json::json!("not-an-object")
        )
        .is_err());
    }

    #[test]
    fn rejects_malformed_base_urls_and_userinfo() {
        for raw in [
            "https://user:secret123@api.example.com/v1",
            "https://api.example.com/v1?api_key=leak",
            "https://api.example.com/v1#frag",
            "https://api.example.com/v1\r\nX-Injected: 1",
            "https://api.example.com/v1 /extra",
            "https://api.example.com:notaport/v1",
            "ftp://api.example.com/v1",
        ] {
            assert!(
                normalize_base_url(raw, WireApi::OpenAiChat).is_err(),
                "应拒绝非法地址：{raw:?}"
            );
        }
        assert_eq!(
            normalize_base_url("http://127.0.0.1:11434/v1/", WireApi::OpenAiChat).unwrap(),
            "http://127.0.0.1:11434/v1/"
        );
        assert!(validate_plain_http_credentials("http://127.0.0.1:11434/v1/", true).is_ok());
        assert!(validate_plain_http_credentials("https://api.example.com/v1/", true).is_ok());
        assert!(validate_plain_http_credentials("http://192.168.1.8:11434/v1/", false).is_ok());
        assert!(validate_plain_http_credentials("http://192.168.1.8:11434/v1/", true).is_err());
    }

    #[test]
    fn validates_auth_header_and_extra_values() {
        assert!(validate_auth_header(Some("x-api-key")).is_ok());
        assert!(validate_auth_header(Some("api-key")).is_ok());
        assert!(validate_auth_header(None).is_ok());
        for name in ["X-Bad: evil", "X-Bad\r\nInjected: 1", "X Bad"] {
            assert!(validate_auth_header(Some(name)).is_err(), "应拒绝 {name:?}");
        }
        let mut headers = serde_json::Map::new();
        headers.insert("X-Org".into(), serde_json::json!("Bearer sk-leaked"));
        assert!(validate_extra_json(&headers, &Default::default(), &Value::Null).is_err());
        let mut headers = serde_json::Map::new();
        headers.insert("X-org\r\nEvil".into(), serde_json::json!("1"));
        assert!(validate_extra_json(&headers, &Default::default(), &Value::Null).is_err());
        let mut query = serde_json::Map::new();
        query.insert("version".into(), serde_json::json!("sk-leaked"));
        assert!(validate_extra_json(&Default::default(), &query, &Value::Null).is_err());
        assert!(validate_extra_json(
            &Default::default(),
            &Default::default(),
            &json!({"nested": {"api_key": "leak"}})
        )
        .is_err());
        assert!(validate_extra_json(
            &Default::default(),
            &Default::default(),
            &json!({"nested": [{"token": "leak"}]})
        )
        .is_err());
        assert!(validate_extra_json(
            &Default::default(),
            &Default::default(),
            &json!({"nested": {"enable_thinking": false}, "items": ["ok"]})
        )
        .is_ok());
    }
}
