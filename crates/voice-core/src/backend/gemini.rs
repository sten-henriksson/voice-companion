use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::*;

/// Google Gemini `streamGenerateContent?alt=sse`. The key goes in the `x-goog-api-key`
/// header (never in the URL, so it cannot leak into logs).
#[derive(Debug, Clone)]
pub struct GeminiBackend {
    cfg: HttpConfig,
}

impl GeminiBackend {
    pub fn new(cfg: HttpConfig) -> Self {
        GeminiBackend { cfg }
    }
}

#[async_trait]
impl AgentBackend for GeminiBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Gemini
    }

    async fn stream_chat(
        &self,
        req: &ChatRequest,
        sink: &UnboundedSender<String>,
        cancel: &CancellationToken,
    ) -> Result<ChatOutcome> {
        let mut system: Vec<String> = self.cfg.system_prompt.iter().cloned().collect();
        let mut contents = Vec::new();
        for m in &req.messages {
            match m.role {
                Role::System => system.push(m.content.clone()),
                Role::User => {
                    contents.push(json!({"role": "user", "parts": [{"text": m.content}]}))
                }
                Role::Assistant => {
                    contents.push(json!({"role": "model", "parts": [{"text": m.content}]}))
                }
            }
        }
        let mut body = json!({ "contents": contents });
        if !system.is_empty() {
            body["systemInstruction"] = json!({"parts": [{"text": system.join("\n\n")}]});
        }
        let url = format!(
            "{}/v1beta/models/{}:streamGenerateContent?alt=sse",
            self.cfg.base_url, self.cfg.model
        );
        let mut rb = self.cfg.client.post(url).json(&body);
        if let Some(k) = &self.cfg.api_key {
            rb = rb.header("x-goog-api-key", k.expose());
        }
        let mut text = String::new();
        run_sse(rb, cancel, |ev| {
            if ev.data.trim().is_empty() {
                return Ok(Step::Continue);
            }
            let v: serde_json::Value =
                serde_json::from_str(&ev.data).map_err(|e| Error::Protocol(e.to_string()))?;
            if let Some(err) = v.get("error") {
                let msg = err
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("unknown error");
                return Err(Error::Protocol(format!("backend error: {msg}")));
            }
            if let Some(parts) = v
                .pointer("/candidates/0/content/parts")
                .and_then(|p| p.as_array())
            {
                for p in parts {
                    if p.get("thought").and_then(|t| t.as_bool()) == Some(true) {
                        continue;
                    }
                    if let Some(t) = p.get("text").and_then(|t| t.as_str()) {
                        text.push_str(t);
                        let _ = sink.send(t.to_string());
                    }
                }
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
