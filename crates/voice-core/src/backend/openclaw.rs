use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::*;

/// OpenClaw Gateway via its OpenAI-compatible `POST /v1/chat/completions` endpoint
/// (`gateway.http.endpoints.chatCompletions.enabled = true`).
///
/// * `base_url` is the gateway root, e.g. `http://gateway.tailnet:18789`.
/// * `model` is an agent target: `openclaw/default`, `openclaw/<agentId>`.
/// * The conversation lives on the gateway: we send only the newest user turn and route it
///   with `x-openclaw-session-key`, which we mint once per local session.
#[derive(Debug, Clone)]
pub struct OpenClawBackend {
    cfg: HttpConfig,
}

/// Prefix of the session keys this app mints (must avoid reserved `subagent:`/`cron:`/`acp:`).
pub const SESSION_KEY_PREFIX: &str = "voice-companion-";

impl OpenClawBackend {
    pub fn new(cfg: HttpConfig) -> Self {
        OpenClawBackend { cfg }
    }

    fn model(&self) -> &str {
        if self.cfg.model.is_empty() {
            "openclaw/default"
        } else {
            &self.cfg.model
        }
    }
}

#[async_trait]
impl AgentBackend for OpenClawBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::OpenClaw
    }

    async fn stream_chat(
        &self,
        req: &ChatRequest,
        sink: &UnboundedSender<String>,
        cancel: &CancellationToken,
    ) -> Result<ChatOutcome> {
        let session_key = req
            .remote_session_id
            .clone()
            .unwrap_or_else(|| format!("{SESSION_KEY_PREFIX}{}", uuid::Uuid::new_v4()));
        let user = last_user(&req.messages)?;
        let body = json!({
            "model": self.model(),
            "stream": true,
            "messages": openai_messages(self.cfg.system_prompt.as_deref(), std::slice::from_ref(user)),
        });
        let mut rb = self
            .cfg
            .client
            .post(format!("{}/v1/chat/completions", self.cfg.base_url))
            .header("x-openclaw-session-key", &session_key)
            .header("x-openclaw-message-channel", "voice")
            .json(&body);
        if let Some(k) = &self.cfg.api_key {
            rb = rb.bearer_auth(k.expose());
        }
        let (text, _) = openai_stream(rb, sink, cancel).await?;
        Ok(ChatOutcome {
            text,
            remote_session_id: Some(session_key),
        })
    }
}
