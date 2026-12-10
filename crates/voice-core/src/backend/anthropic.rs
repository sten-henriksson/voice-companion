use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::*;

/// Anthropic Messages API (`POST /v1/messages`, streaming).
#[derive(Debug, Clone)]
pub struct AnthropicBackend {
    cfg: HttpConfig,
    pub max_tokens: u32,
}

impl AnthropicBackend {
    pub fn new(cfg: HttpConfig) -> Self {
        AnthropicBackend {
            cfg,
            max_tokens: 1024,
        }
    }
}

#[async_trait]
impl AgentBackend for AnthropicBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Anthropic
    }

    async fn stream_chat(
        &self,
        req: &ChatRequest,
        sink: &UnboundedSender<String>,
        cancel: &CancellationToken,
    ) -> Result<ChatOutcome> {
        let mut system: Vec<String> = self.cfg.system_prompt.iter().cloned().collect();
        let mut messages = Vec::new();
        for m in &req.messages {
            match m.role {
                Role::System => system.push(m.content.clone()),
                _ => messages.push(json!({"role": m.role.as_str(), "content": m.content})),
            }
        }
        let mut body = json!({
            "model": self.cfg.model,
            "max_tokens": self.max_tokens,
            "stream": true,
            "messages": messages,
        });
        if !system.is_empty() {
            body["system"] = json!(system.join("\n\n"));
        }
        let mut rb = self
            .cfg
            .client
            .post(format!("{}/v1/messages", self.cfg.base_url))
            .header("anthropic-version", "2023-06-01")
            .json(&body);
        if let Some(k) = &self.cfg.api_key {
            rb = rb.header("x-api-key", k.expose());
        }
        let mut text = String::new();
        run_sse(rb, cancel, |ev| {
            let kind = ev.event.as_deref().unwrap_or("");
            if kind == "message_stop" {
                return Ok(Step::Done);
            }
            if ev.data.trim().is_empty() {
                return Ok(Step::Continue);
            }
            let v: serde_json::Value =
                serde_json::from_str(&ev.data).map_err(|e| Error::Protocol(e.to_string()))?;
            match v.get("type").and_then(|t| t.as_str()).unwrap_or(kind) {
                "content_block_delta" => {
                    if let Some(t) = v.pointer("/delta/text").and_then(|t| t.as_str()) {
                        text.push_str(t);
                        let _ = sink.send(t.to_string());
                    }
                }
                "error" => {
                    let msg = v
                        .pointer("/error/message")
                        .and_then(|m| m.as_str())
                        .unwrap_or("unknown error");
                    return Err(Error::Protocol(format!("backend error: {msg}")));
                }
                "message_stop" => return Ok(Step::Done),
                _ => {}
            }
            Ok(Step::Continue)
        })
        .await?;
        Ok(ChatOutcome {
            text,
            remote_session_id: None,
        })
    }
}
