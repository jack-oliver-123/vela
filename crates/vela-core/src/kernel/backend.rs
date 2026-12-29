use super::{history::KernelItem, ModelConfig, TurnBudget};
use crate::provider::transport::{ProviderRequest, StreamEvent};
use crate::provider::{self, Provider};
use anyhow::{anyhow, bail, ensure, Context, Result};
use genai::chat::ToolCall;
use serde_json::Value;
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default, Debug)]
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
                let effort = self::resolve_effort(options.dynamic);
                // transport::stream 只按空闲间隔判超时，这里用工作线程 +
                // 截止时间为 Provider 分支贯通总超时（摘要 60s 上限）。
                let deadline = Instant::now() + options.timeout;
                let aborted = Arc::new(AtomicBool::new(false));
                let _abort = AbortOnDrop(aborted.clone());
                let (sender, receiver) = mpsc::channel::<WorkerEvent>();
                let worker_provider = provider.clone();
                let worker_model_id = model_id.clone();
                let worker_api_key = api_key.clone();
                let worker_system = system;
                let worker_tools = options.tools.to_owned();
                let worker_control = control.clone();
                let worker_aborted = aborted.clone();
                thread::spawn(move || {
                    let selection = self::resolve_selection(&worker_provider, &worker_model_id);
                    let worker_request = ProviderRequest {
                        provider: &worker_provider,
                        model_id: &worker_model_id,
                        api_key: worker_api_key.as_deref(),
                        system: &worker_system,
                        tools_json: &worker_tools,
                        messages: &messages,
                        reasoning_effort: effort.as_deref(),
                        max_tokens: selection.max_output_tokens,
                        no_tools: options.no_tools,
                    };
                    let result = provider::transport::stream(
                        &worker_request,
                        |event| {
                            ensure!(!worker_control.cancelled(), "模型已取消");
                            sender
                                .send(WorkerEvent::Event(event))
                                .map_err(|_| anyhow!("模型已取消"))?;
                            Ok(())
                        },
                        || worker_control.cancelled() || worker_aborted.load(Ordering::Acquire),
                        || Ok(()),
                    );
                    let _ = match result {
                        Ok(()) => sender.send(WorkerEvent::Done),
                        Err(error) => sender.send(WorkerEvent::Failed(error.to_string())),
                    };
                });
                let mut reply = Reply::default();
                let mut input = 0u64;
                let mut cached = 0u64;
                let mut usage_seen = false;
                let mut reasoning_chunks = String::new();
                let mut text_chunks = String::new();
                let mut signatures = Vec::new();
                let mut custom_blocks = Vec::new();
                let mut final_tools = Vec::new();
                loop {
                    ensure!(!control.cancelled(), "模型已取消");
                    ensure!(Instant::now() < deadline, "模型响应超时");
                    let wait = deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(50));
                    let message = match receiver.recv_timeout(wait) {
                        Ok(message) => message,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            ensure!(Instant::now() < deadline, "模型响应超时");
                            (options.idle)()?;
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            bail!("模型请求失败：后台任务已退出")
                        }
                    };
                    match message {
                        WorkerEvent::Event(StreamEvent::Chunk(text)) => {
                            text_chunks.push_str(&text);
                            (options.chunk)(&text)?;
                        }
                        WorkerEvent::Event(StreamEvent::Reasoning(text)) => {
                            reasoning_chunks.push_str(&text);
                            (options.reasoning)(&text)?;
                        }
                        WorkerEvent::Event(StreamEvent::Done {
                            input: i,
                            cached: c,
                            output,
                            cache_creation,
                            tools: calls,
                            thought_signatures: sigs,
                            custom_thought_blocks: custom,
                        }) => {
                            input = i;
                            cached = c;
                            signatures = sigs;
                            custom_blocks = custom;
                            final_tools = calls;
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
                        WorkerEvent::Done => break,
                        WorkerEvent::Failed(error) => bail!("{}", error),
                    }
                }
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

enum WorkerEvent {
    Event(StreamEvent),
    Done,
    Failed(String),
}

struct AbortOnDrop(Arc<AtomicBool>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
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
