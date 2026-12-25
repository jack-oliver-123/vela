use super::model::{ModelInfo, WireApi};
use serde_json::Value;

const PRESET_MODELS: &str = include_str!("preset_models.json");

pub const PRESET_IDS: &[&str] = &[
    "openai",
    "anthropic",
    "deepseek",
    "kimi",
    "qwen",
    "glm",
    "openrouter",
    "siliconflow",
    "ollama",
];

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    pub base_url: &'static str,
    pub wire_api: WireApi,
    pub models_key: Option<&'static str>,
    pub models: Vec<ModelInfo>,
    pub send_reasoning: bool,
}

fn snapshot_models(key: &str) -> Vec<ModelInfo> {
    let root: Value = serde_json::from_str(PRESET_MODELS).unwrap_or_default();
    root["models"][key]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item["id"].as_str()?.to_owned();
                    Some(ModelInfo {
                        id,
                        context_window: item["context"].as_u64(),
                        max_output_tokens: item["output"].as_u64(),
                        price_input: item["input"].as_f64(),
                        price_output: item["output_cost"].as_f64(),
                        price_cache_read: item["cache_read"].as_f64(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn presets() -> Vec<Preset> {
    let ollama = vec![
        ModelInfo {
            id: "qwen3:8b".into(),
            context_window: Some(32_768),
            max_output_tokens: Some(8_192),
            price_input: None,
            price_output: None,
            price_cache_read: None,
        },
        ModelInfo {
            id: "llama3.2".into(),
            context_window: Some(128_000),
            max_output_tokens: Some(8_192),
            price_input: None,
            price_output: None,
            price_cache_read: None,
        },
    ];
    vec![
        Preset {
            id: "openai",
            name: "OpenAI",
            base_url: "https://api.openai.com/v1/",
            wire_api: WireApi::OpenAiResponses,
            models_key: Some("openai"),
            models: snapshot_models("openai"),
            send_reasoning: false,
        },
        Preset {
            id: "anthropic",
            name: "Anthropic",
            base_url: "https://api.anthropic.com/v1/",
            wire_api: WireApi::AnthropicMessages,
            models_key: Some("anthropic"),
            models: snapshot_models("anthropic"),
            send_reasoning: false,
        },
        Preset {
            id: "deepseek",
            name: "DeepSeek",
            base_url: "https://api.deepseek.com/v1/",
            wire_api: WireApi::OpenAiChat,
            models_key: Some("deepseek"),
            models: snapshot_models("deepseek"),
            send_reasoning: true,
        },
        Preset {
            id: "kimi",
            name: "Kimi (Moonshot)",
            base_url: "https://api.moonshot.cn/v1/",
            wire_api: WireApi::OpenAiChat,
            models_key: Some("kimi"),
            models: snapshot_models("kimi"),
            send_reasoning: true,
        },
        Preset {
            id: "qwen",
            name: "Qwen (DashScope)",
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1/",
            wire_api: WireApi::OpenAiChat,
            models_key: Some("qwen"),
            models: snapshot_models("qwen"),
            send_reasoning: false,
        },
        Preset {
            id: "glm",
            name: "GLM (Zhipu)",
            base_url: "https://open.bigmodel.cn/api/paas/v4/",
            wire_api: WireApi::OpenAiChat,
            models_key: Some("glm"),
            models: snapshot_models("glm"),
            send_reasoning: false,
        },
        Preset {
            id: "openrouter",
            name: "OpenRouter",
            base_url: "https://openrouter.ai/api/v1/",
            wire_api: WireApi::OpenAiChat,
            models_key: Some("openrouter"),
            models: snapshot_models("openrouter"),
            send_reasoning: false,
        },
        Preset {
            id: "siliconflow",
            name: "SiliconFlow",
            base_url: "https://api.siliconflow.cn/v1/",
            wire_api: WireApi::OpenAiChat,
            models_key: Some("siliconflow"),
            models: snapshot_models("siliconflow"),
            send_reasoning: false,
        },
        Preset {
            id: "ollama",
            name: "Ollama (Local)",
            base_url: "http://127.0.0.1:11434/v1/",
            wire_api: WireApi::OpenAiChat,
            models_key: None,
            models: ollama,
            send_reasoning: false,
        },
    ]
}

pub fn preset(id: &str) -> Option<Preset> {
    presets().into_iter().find(|item| item.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_has_models_and_valid_wire_api() {
        let all = presets();
        assert_eq!(all.len(), PRESET_IDS.len());
        for item in all {
            assert!(!item.models.is_empty(), "{} has no models", item.id);
            assert!(item.base_url.ends_with('/'));
            assert!(item.wire_api.as_str().len() > 3);
        }
    }
}
