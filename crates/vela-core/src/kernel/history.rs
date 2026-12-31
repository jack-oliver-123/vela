use crate::Core;
use anyhow::Result;
use genai::chat::{ChatMessage, ContentPart, MessageContent, ToolCall, ToolResponse};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KernelItem {
    User {
        text: String,
    },
    Assistant {
        text: String,
        reasoning: Option<String>,
        thought_signatures: Vec<String>,
        custom_thought_blocks: Vec<Value>,
        tool_calls: Vec<ToolCall>,
    },
    Tool {
        call_id: String,
        fn_name: Option<String>,
        content: String,
    },
}

impl KernelItem {
    pub fn estimated_tokens(&self) -> u64 {
        let text = match self {
            Self::User { text }
            | Self::Assistant { text, .. }
            | Self::Tool { content: text, .. } => text.as_str(),
        };
        super::estimate_tokens(text)
    }
}

pub fn append_items(core: &Core, task: &str, items: &[KernelItem]) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    let mut db = core.db()?;
    let tx = db.transaction()?;
    let next: i64 = tx.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM kernel_items WHERE task_id=?1",
        [task],
        |row| row.get(0),
    )?;
    for (index, item) in items.iter().enumerate() {
        tx.execute(
            "INSERT INTO kernel_items(task_id,seq,payload_json,created_at) VALUES(?1,?2,?3,?4)",
            rusqlite::params![
                task,
                next + index as i64,
                serde_json::to_string(item)?,
                crate::now()
            ],
        )?;
    }
    tx.commit()?;
    Ok(())
}

pub fn load_items(core: &Core, task: &str) -> Result<Vec<KernelItem>> {
    let db = core.db()?;
    let mut stmt =
        db.prepare("SELECT payload_json FROM kernel_items WHERE task_id=?1 ORDER BY seq")?;
    let rows = stmt.query_map([task], |row| row.get::<_, String>(0))?;
    let mut items = Vec::new();
    for row in rows {
        items.push(serde_json::from_str(&row?)?);
    }
    Ok(items)
}

pub fn truncate_after_compact(core: &Core, task: &str) -> Result<()> {
    core.db()?
        .execute("DELETE FROM kernel_items WHERE task_id=?1", [task])?;
    Ok(())
}

fn to_chat_messages(
    items: &[KernelItem],
    wire: crate::provider::WireApi,
    send_reasoning: bool,
) -> Vec<ChatMessage> {
    use crate::provider::WireApi;
    let echo_reasoning =
        send_reasoning || matches!(wire, WireApi::AnthropicMessages | WireApi::OpenAiResponses);
    let mut messages = Vec::new();
    for item in items {
        match item {
            KernelItem::User { text } => messages.push(ChatMessage::user(text.clone())),
            KernelItem::Assistant {
                text,
                reasoning,
                thought_signatures,
                custom_thought_blocks,
                tool_calls,
            } => {
                let mut parts: Vec<ContentPart> = Vec::new();
                if echo_reasoning {
                    if wire == WireApi::AnthropicMessages {
                        if thought_signatures.len() == 1 {
                            if let Some(thinking) = reasoning.as_ref() {
                                parts.push(ContentPart::ThoughtSignature(
                                    thought_signatures[0].clone(),
                                ));
                                parts.push(ContentPart::ReasoningContent(thinking.clone()));
                            }
                        }
                        for block in custom_thought_blocks {
                            parts.push(ContentPart::Custom(genai::chat::CustomPart {
                                model_iden: None,
                                data: block.clone(),
                            }));
                        }
                    } else {
                        for signature in thought_signatures {
                            parts.push(ContentPart::ThoughtSignature(signature.clone()));
                        }
                        if let Some(reasoning) = reasoning.as_ref() {
                            parts.push(ContentPart::ReasoningContent(reasoning.clone()));
                        }
                    }
                }
                if !text.is_empty() {
                    parts.push(ContentPart::Text(text.clone()));
                }
                for call in tool_calls {
                    parts.push(ContentPart::ToolCall(call.clone()));
                }
                if !parts.is_empty() {
                    messages.push(ChatMessage::assistant(MessageContent::from_parts(parts)));
                }
            }
            KernelItem::Tool {
                call_id,
                fn_name,
                content,
            } => {
                let response = ToolResponse {
                    call_id: call_id.clone(),
                    fn_name: fn_name.clone(),
                    content: content.clone(),
                };
                messages.push(ChatMessage::tool(MessageContent::from_parts(vec![
                    ContentPart::ToolResponse(response),
                ])));
            }
        }
    }
    messages
}

pub fn legacy_messages(items: &[KernelItem]) -> Vec<super::Message> {
    items
        .iter()
        .map(|item| match item {
            KernelItem::User { text } => super::Message {
                role: "user".into(),
                content: text.clone(),
            },
            KernelItem::Assistant {
                text, tool_calls, ..
            } => {
                if let Some(call) = tool_calls.first() {
                    super::Message {
                        role: "assistant".into(),
                        content: serde_json::json!({
                            "text": text,
                            "name": call.fn_name,
                            "arguments": call.fn_arguments,
                        })
                        .to_string(),
                    }
                } else {
                    super::Message {
                        role: "assistant".into(),
                        content: text.clone(),
                    }
                }
            }
            KernelItem::Tool { content, .. } => super::Message {
                role: "tool".into(),
                content: content.clone(),
            },
        })
        .collect()
}

pub fn build_chat_messages(
    items: &[KernelItem],
    wire: crate::provider::WireApi,
    send_reasoning: bool,
) -> Vec<ChatMessage> {
    to_chat_messages(items, wire, send_reasoning)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::WireApi;
    use genai::chat::ToolCall;

    #[test]
    fn anthropic_echoes_signed_thinking_for_tool_continuation() {
        let call = ToolCall {
            call_id: "call-1".into(),
            fn_name: "glob".into(),
            fn_arguments: serde_json::json!({"pattern": "*"}),
            thought_signatures: None,
        };
        let items = vec![
            KernelItem::User { text: "hi".into() },
            KernelItem::Assistant {
                text: "checking".into(),
                reasoning: Some("think".into()),
                thought_signatures: vec!["sig".into()],
                custom_thought_blocks: Vec::new(),
                tool_calls: vec![call],
            },
        ];
        let messages = build_chat_messages(&items, WireApi::AnthropicMessages, false);
        let parts = messages[1].content.parts();
        assert!(parts
            .iter()
            .any(|part| matches!(part, ContentPart::ThoughtSignature(sig) if sig == "sig")));
        assert!(parts
            .iter()
            .any(|part| matches!(part, ContentPart::ReasoningContent(text) if text == "think")));
        assert!(parts
            .iter()
            .any(|part| matches!(part, ContentPart::ToolCall(_))));
    }

    #[test]
    fn anthropic_drops_mismatched_thinking_blocks() {
        let items = vec![KernelItem::Assistant {
            text: "ok".into(),
            reasoning: Some("first".into()),
            thought_signatures: vec!["sig-1".into(), "sig-2".into()],
            custom_thought_blocks: Vec::new(),
            tool_calls: Vec::new(),
        }];
        let messages = build_chat_messages(&items, WireApi::AnthropicMessages, false);
        let parts = messages[0].content.parts();
        assert!(!parts.iter().any(|part| matches!(
            part,
            ContentPart::ThoughtSignature(_) | ContentPart::ReasoningContent(_)
        )));
        assert!(parts
            .iter()
            .any(|part| matches!(part, ContentPart::Text(text) if text == "ok")));
    }
}
