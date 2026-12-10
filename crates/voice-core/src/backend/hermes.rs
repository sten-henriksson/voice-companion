use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use super::*;

/// Hermes Agent API server (`hermes gateway` with the `api_server` platform).
///
/// * Chat: `POST /v1/chat/completions` (streaming). Session continuity uses the
///   `X-Hermes-Session-Id` header; the server returns the id of a newly created session in the
///   same response header.
/// * History sync: `GET /api/sessions` and `GET /api/sessions/{id}/messages`.
#[derive(Debug, Clone)]
pub struct HermesBackend {
    cfg: HttpConfig,
}

pub const SESSION_HEADER: &str = "X-Hermes-Session-Id";

impl HermesBackend {
    pub fn new(cfg: HttpConfig) -> Self {
        HermesBackend { cfg }
    }

    fn auth(&self, rb: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.cfg.api_key {
            Some(k) => rb.bearer_auth(k.expose()),
            None => rb,
        }
    }
}

fn ts_ms(v: &serde_json::Value) -> i64 {
    // Hermes stores unix seconds as floats.
    match v {
        serde_json::Value::Number(n) => {
            let f = n.as_f64().unwrap_or(0.0);
            if f > 1e12 {
                f as i64
            } else {
                (f * 1000.0) as i64
            }
        }
        _ => 0,
    }
}

#[async_trait]
impl AgentBackend for HermesBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Hermes
    }

    async fn stream_chat(
        &self,
        req: &ChatRequest,
        sink: &UnboundedSender<String>,
        cancel: &CancellationToken,
    ) -> Result<ChatOutcome> {
        let user = last_user(&req.messages)?;
        let model = if self.cfg.model.is_empty() {
            "hermes-agent"
        } else {
            &self.cfg.model
        };
        let body = json!({
            "model": model,
            "stream": true,
            "messages": openai_messages(self.cfg.system_prompt.as_deref(), std::slice::from_ref(user)),
        });
        let mut rb = self
            .cfg
            .client
            .post(format!("{}/v1/chat/completions", self.cfg.base_url))
            .json(&body);
        if let Some(id) = &req.remote_session_id {
            rb = rb.header(SESSION_HEADER, id);
        }
        let (text, headers) = openai_stream(self.auth(rb), sink, cancel).await?;
        let sid = headers
            .get(SESSION_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
            .or_else(|| req.remote_session_id.clone());
        Ok(ChatOutcome {
            text,
            remote_session_id: sid,
        })
    }

    async fn list_remote_sessions(&self) -> Result<Vec<RemoteSession>> {
        let v = get_json(
            self.auth(
                self.cfg
                    .client
                    .get(format!("{}/api/sessions?limit=100", self.cfg.base_url)),
            ),
        )
        .await?;
        let data = v
            .get("data")
            .and_then(|d| d.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(data
            .iter()
            .filter_map(|s| {
                let id = s.get("id")?.as_str()?.to_string();
                let title = s
                    .get("title")
                    .and_then(|t| t.as_str())
                    .filter(|t| !t.is_empty())
                    .or_else(|| s.get("preview").and_then(|t| t.as_str()))
                    .unwrap_or("")
                    .to_string();
                let updated = s
                    .get("last_active")
                    .or_else(|| s.get("started_at"))
                    .map(ts_ms)
                    .unwrap_or(0);
                Some(RemoteSession {
                    id,
                    title,
                    updated_at_ms: updated,
                })
            })
            .collect())
    }

    async fn fetch_remote_messages(&self, remote_id: &str) -> Result<Vec<(Role, String, i64)>> {
        let url = format!(
            "{}/api/sessions/{}/messages",
            self.cfg.base_url,
            urlencode(remote_id)
        );
        let v = get_json(self.auth(self.cfg.client.get(url))).await?;
        let data = v
            .get("data")
            .and_then(|d| d.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(data
            .iter()
            .filter_map(|m| {
                let role = match m.get("role")?.as_str()? {
                    "user" => Role::User,
                    "assistant" => Role::Assistant,
                    _ => return None, // tool / system rows are not spoken history
                };
                let content = m.get("content")?.as_str()?.to_string();
                if content.trim().is_empty() {
                    return None;
                }
                Some((role, content, m.get("timestamp").map(ts_ms).unwrap_or(0)))
            })
            .collect())
    }
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}
