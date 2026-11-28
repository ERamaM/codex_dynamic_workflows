use serde_json::Value;
use std::time::Duration;
use tokio::{sync::mpsc, time::Instant};
use wf_core::{ActivityKind, AgentEvent, TokenUsage, ToolStatus};

const DELTA_LIMIT: usize = 4096;
const FLUSH_BYTES: usize = 512;
const FLUSH_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(super) struct Deltas(Option<Delta>);

struct Delta {
    kind: ActivityKind,
    item_id: String,
    text: String,
    deadline: Instant,
}

impl Deltas {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.0.as_ref().map(|delta| delta.deadline)
    }

    pub(super) async fn push(
        &mut self,
        method: &str,
        params: &Value,
        events: &mpsc::Sender<AgentEvent>,
    ) {
        let kind = match method {
            "item/agentMessage/delta" => ActivityKind::Message,
            "item/plan/delta" => ActivityKind::Plan,
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                ActivityKind::Reasoning
            }
            _ => return,
        };
        let (Some(item_id), Some(mut text)) = (params["itemId"].as_str(), params["delta"].as_str())
        else {
            return;
        };
        if self
            .0
            .as_ref()
            .is_some_and(|delta| delta.kind != kind || delta.item_id != item_id)
        {
            self.flush(events).await;
        }
        while !text.is_empty() {
            let delta = self.0.get_or_insert_with(|| Delta {
                kind,
                item_id: item_id.into(),
                text: String::new(),
                deadline: Instant::now() + FLUSH_INTERVAL,
            });
            let end = text.floor_char_boundary((DELTA_LIMIT - delta.text.len()).min(text.len()));
            delta.text.push_str(&text[..end]);
            text = &text[end..];
            if !text.is_empty() || delta.text.len() >= FLUSH_BYTES {
                self.flush(events).await;
            }
        }
    }

    pub(super) async fn flush(&mut self, events: &mpsc::Sender<AgentEvent>) {
        if let Some(delta) = self.0.take() {
            let _ = events
                .send(AgentEvent::ActivityDelta {
                    kind: delta.kind,
                    item_id: delta.item_id,
                    delta: delta.text,
                })
                .await;
        }
    }
}

pub(super) fn usage(params: &Value) -> Option<TokenUsage> {
    let total = &params["tokenUsage"]["total"];
    Some(TokenUsage {
        input: total["inputTokens"].as_u64()?,
        output: total["outputTokens"].as_u64()?,
        cached_input: total["cachedInputTokens"].as_u64().unwrap_or(0),
        cache_write_input: total["cacheWriteInputTokens"].as_u64().unwrap_or(0),
        reasoning_output: total["reasoningOutputTokens"].as_u64().unwrap_or(0),
    })
}

pub(super) fn tool(method: &str, item: &Value) -> Option<AgentEvent> {
    let kind = item["type"].as_str()?;
    let raw_name = match kind {
        "commandExecution" => item["command"].as_str().unwrap_or("command execution"),
        "fileChange" => "file change",
        "webSearch" => "web search",
        "mcpToolCall" | "collabAgentToolCall" | "dynamicToolCall" => {
            item["tool"].as_str().unwrap_or("tool call")
        }
        _ => return None,
    };
    let name = match kind {
        "webSearch" => item["query"]
            .as_str()
            .filter(|query| !query.is_empty())
            .map_or_else(|| raw_name.into(), |query| format!("{raw_name}: {query}")),
        "mcpToolCall" => item["server"]
            .as_str()
            .filter(|server| !server.is_empty())
            .map_or_else(|| raw_name.into(), |server| format!("{server}.{raw_name}")),
        _ => raw_name.to_owned(),
    };
    let status = if method == "item/started" {
        ToolStatus::InProgress
    } else if matches!(
        item["status"].as_str(),
        Some("failed" | "declined" | "cancelled")
    ) || item["exitCode"].as_i64().is_some_and(|code| code != 0)
    {
        ToolStatus::Failed
    } else {
        ToolStatus::Completed
    };
    let detail = crate::events::tool_detail_from(
        item["exitCode"].as_i64(),
        item["aggregatedOutput"]
            .as_str()
            .or_else(|| item["error"]["message"].as_str()),
        item.get("changes"),
    );
    Some(AgentEvent::ToolCall {
        name: name[..name.floor_char_boundary(name.len().min(1024))].into(),
        status,
        detail,
    })
}
