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

pub fn normalize_base_url(raw: &str, wire: WireApi) -> anyhow::Result<String> {
    let value = raw.trim().trim_end_matches('/');
    anyhow::ensure!(!value.is_empty(), "接口地址不能为空");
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
    if wire == WireApi::AnthropicMessages && !value.ends_with("/v1") {
        return Ok(format!("{value}/v1/"));
    }
    Ok(format!("{value}/"))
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
    let secret_key = |name: &str| -> bool {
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
    };
    for (name, value) in extra_headers {
        anyhow::ensure!(
            !secret_key(name),
            "密钥类请求头 {name} 请通过鉴权头 + API Key 配置"
        );
        anyhow::ensure!(
            !name.trim().is_empty() && !name.contains(['\r', '\n', ':']),
            "自定义请求头名称无效"
        );
        anyhow::ensure!(value.is_string(), "自定义请求头 {name} 必须是字符串");
    }
    for (name, value) in extra_query {
        anyhow::ensure!(
            !secret_key(name),
            "密钥类参数 {name} 请放在 API Key 栏，不要写入附加 Query"
        );
        anyhow::ensure!(value.is_string(), "附加 Query 参数 {name} 必须是字符串");
    }
    anyhow::ensure!(
        extra_body.is_null() || extra_body.is_object(),
        "附加请求体必须是 JSON 对象"
    );
    if let Some(object) = extra_body.as_object() {
        for (name, _) in object {
            anyhow::ensure!(
                !RESERVED_BODY_KEYS.contains(&name.as_str()),
                "附加请求体不得覆盖核心字段 {name}"
            );
            anyhow::ensure!(!secret_key(name), "密钥类参数 {name} 请放在 API Key 栏");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
