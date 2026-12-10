use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::*;

/// OpenAI Chat Completions streaming (OpenAI, Ollama `/v1`, OpenRouter, LM Studio, vLLM ...).
/// `base_url` includes the API prefix, e.g. `https://api.openai.com/v1` or `http://host:11434/v1`.
#[derive(Debug, Clone)]
pub struct OpenAiCompatBackend {
    cfg: HttpConfig,
}

impl OpenAiCompatBackend {
    pub fn new(cfg: HttpConfig) -> Self {
        OpenAiCompatBackend { cfg }
    }
}

#[async_trait]
impl AgentBackend for OpenAiCompatBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::OpenAiCompat
    }

    async fn stream_chat(
        &self,
        req: &ChatRequest,
        sink: &UnboundedSender<String>,
        cancel: &CancellationToken,
    ) -> Result<ChatOutcome> {
        let body = json!({
            "model": self.cfg.model,
            "stream": true,
            "messages": openai_messages(self.cfg.system_prompt.as_deref(), &req.messages),
        });
        let mut rb = self
            .cfg
            .client
            .post(format!("{}/chat/completions", self.cfg.base_url))
            .json(&body);
        if let Some(k) = &self.cfg.api_key {
            rb = rb.bearer_auth(k.expose());
        }
        let (text, _) = openai_stream(rb, sink, cancel).await?;
        Ok(ChatOutcome {
            text,
            remote_session_id: None,
        })
    }
}
