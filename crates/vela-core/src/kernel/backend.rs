use super::{history::KernelItem, ModelConfig, TurnBudget};
use crate::provider::transport::{ProviderRequest, StreamEvent};
use crate::provider::{self, Provider};
use anyhow::{ensure, Context, Result};
use genai::chat::ToolCall;
use serde_json::Value;
use std::{path::Path, sync::Arc, time::Duration};

#[derive(Default)]
pub(in crate::kernel) struct Reply {
    pub text: String,
    pub tools: Vec<ToolCall>,
    pub usage: TurnBudget,
    pub reasoning: Option<String>,
    pub thought_signatures: Vec<String>,
    pub custom_thought_blocks: Vec<Value>,
}

pub(in crate::kernel) enum Backend {
    Jsonl {
        config: ModelConfig,
        control: Arc<super::model::Control>,
    },
    Provider {
        provider: Box<Provider>,
        model_id: String,
        api_key: Option<String>,
        control: Arc<super::model::Control>,
    },
}

pub struct GenerateOptions<'a> {
    pub cwd: &'a Path,
    pub system: &'a str,
    pub tools: &'a str,
    pub agents: &'a str,
    pub items: &'a [KernelItem],
    pub dynamic: Option<&'a str>,
    pub chunk: &'a mut dyn FnMut(&str) -> Result<()>,
    pub reasoning: &'a mut dyn FnMut(&str) -> Result<()>,
    pub idle: &'a mut dyn FnMut() -> Result<()>,
    pub timeout: Duration,
    pub no_tools: bool,
}

impl Backend {
    pub fn generate(&self, options: GenerateOptions<'_>) -> Result<Reply> {
        match self {
            Self::Jsonl { config, control } => {
                let mut messages = vec![
                    super::Message {
                        role: "system".into(),
                        content: options.system.to_owned(),
                    },
                    super::Message {
                        role: "system".into(),
                        content: options.tools.to_owned(),
                    },
                    super::Message {
                        role: "system".into(),
                        content: options.agents.to_owned(),
                    },
                ];
                let mut items = super::history::legacy_messages(options.items);
                if let Some(dynamic) = options.dynamic.filter(|text| !text.is_empty()) {
                    match items
                        .iter_mut()
                        .rev()
                        .find(|message| message.role == "user")
                    {
                        Some(last) => {
                            last.content.push_str("\n\n");
                            last.content.push_str(dynamic);
                        }
                        None => items.push(super::Message {
                            role: "user".into(),
                            content: dynamic.to_owned(),
                        }),
                    }
                }
                messages.append(&mut items);
                let reply = control.generate_with_timeout(
                    config,
                    options.cwd,
                    &messages,
                    options.chunk,
                    options.idle,
                    options.timeout,
                )?;
                let tools = reply
                    .tool
                    .map(|(name, arguments)| {
                        vec![ToolCall {
                            call_id: format!("jsonl-{}", &crate::id()[..8]),
                            fn_name: name,
                            fn_arguments: arguments,
                            thought_signatures: None,
                        }]
                    })
                    .unwrap_or_default();
                Ok(Reply {
                    text: reply.text,
                    tools,
                    usage: reply.usage,
                    ..Default::default()
                })
            }
            Self::Provider {
                provider,
                model_id,
                api_key,
                control,
            } => {
                let wire = provider.wire().context("提供商协议无效")?;
                let send_reasoning = provider.send_reasoning
                    || provider::requires_reasoning_echo(&provider.base_url);
                let system = if options.agents.trim().is_empty() {
                    options.system.to_owned()
                } else {
                    format!("{}\n\n{}", options.system, options.agents)
                };
                let mut items = options.items.to_vec();
                if let Some(dynamic) = options.dynamic.filter(|text| !text.is_empty()) {
                    if let Some(crate::kernel::history::KernelItem::User { text }) =
                        items.iter_mut().rev().find(|item| {
                            matches!(item, crate::kernel::history::KernelItem::User { .. })
                        })
                    {
                        text.push_str("\n\n");
                        text.push_str(dynamic);
                    }
                }
                let messages = super::history::build_chat_messages(&items, wire, send_reasoning);
                let selection = self::resolve_selection(provider, model_id);
                let effort = self::resolve_effort(options.dynamic);
                let request = ProviderRequest {
                    provider,
                    model_id,
                    api_key: api_key.as_deref(),
                    system: &system,
                    tools_json: options.tools,
                    messages: &messages,
                    reasoning_effort: effort.as_deref(),
                    max_tokens: selection.max_output_tokens,
                    no_tools: options.no_tools,
                };
                let mut reply = Reply::default();
                let mut input = 0u64;
                let mut cached = 0u64;
                let mut usage_seen = false;
                let mut reasoning_chunks = String::new();
                let mut text_chunks = String::new();
                let mut signatures = Vec::new();
                let mut custom_blocks = Vec::new();
                let mut final_tools = Vec::new();
                let result = provider::transport::stream(
                    &request,
                    |event| {
                        ensure!(!control.cancelled(), "模型已取消");
                        match event {
                            StreamEvent::Chunk(text) => {
                                text_chunks.push_str(&text);
                                (options.chunk)(&text)?;
                            }
                            StreamEvent::Reasoning(text) => {
                                reasoning_chunks.push_str(&text);
                                (options.reasoning)(&text)?;
                            }
                            StreamEvent::Done {
                                input: i,
                                cached: c,
                                output,
                                cache_creation,
                                tools: calls,
                                thought_signatures: sigs,
                                custom_thought_blocks: custom,
                            } => {
                                input = i;
                                cached = c;
                                signatures.clear();
                                custom_blocks.clear();
                                final_tools = calls;
                                signatures.extend(sigs);
                                custom_blocks.extend(custom);
                                reply.usage = TurnBudget {
                                    input: i,
                                    cached: c,
                                    output,
                                    measured: true,
                                    cache_creation,
                                    ..Default::default()
                                };
                                usage_seen = true;
                            }
                        }
                        Ok(())
                    },
                    || control.cancelled(),
                    || (options.idle)(),
                );
                result?;
                (options.idle)()?;
                ensure!(!usage_seen || input >= cached, "模型用量无效");
                reply.text = text_chunks;
                reply.tools = final_tools;
                if !reasoning_chunks.is_empty() {
                    reply.reasoning = Some(reasoning_chunks);
                }
                reply.thought_signatures = signatures;
                reply.custom_thought_blocks = custom_blocks;
                Ok(reply)
            }
        }
    }
}

fn resolve_selection(provider: &Provider, model_id: &str) -> crate::provider::ModelInfo {
    provider
        .find_model(model_id)
        .cloned()
        .unwrap_or(crate::provider::ModelInfo {
            id: model_id.to_owned(),
            context_window: None,
            max_output_tokens: None,
            price_input: None,
            price_output: None,
            price_cache_read: None,
        })
}

fn resolve_effort(dynamic: Option<&str>) -> Option<String> {
    let raw = dynamic?;
    let marker = "reasoning_effort:";
    let value = raw
        .lines()
        .find_map(|line| line.strip_prefix(marker))?
        .trim();
    match value {
        "low" | "medium" | "high" => Some(value.to_owned()),
        _ => None,
    }
}
