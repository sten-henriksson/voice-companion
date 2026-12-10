//! Pluggable agent backends.

mod anthropic;
mod gemini;
mod hermes;
mod openai_compat;
mod openclaw;

pub use anthropic::AnthropicBackend;
pub use gemini::GeminiBackend;
pub use hermes::HermesBackend;
pub use openai_compat::OpenAiCompatBackend;
pub use openclaw::OpenClawBackend;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::profile::{BackendKind, Profile};
use crate::secrets::{Secret, SecretResolver};
use crate::sse::{SseEvent, SseParser};
use crate::store::Role;
use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

impl ChatMessage {
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        ChatMessage {
            role,
            content: content.into(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChatRequest {
    /// Full local history including the newest user turn. Stateful backends only send the last one.
    pub messages: Vec<ChatMessage>,
    /// Server-side session id (stateful backends). `None` starts a new server session.
    pub remote_session_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatOutcome {
    pub text: String,
    /// Session id reported/used by a stateful server; store it on the local session.
    pub remote_session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteSession {
    pub id: String,
    pub title: String,
    pub updated_at_ms: i64,
}

/// A chat backend that streams text deltas.
#[async_trait]
pub trait AgentBackend: Send + Sync {
    fn kind(&self) -> BackendKind;

    /// Streams the reply. Each text delta is sent to `sink` as it arrives. Must return
    /// [`Error::Cancelled`] promptly once `cancel` fires (barge-in).
    async fn stream_chat(
        &self,
        req: &ChatRequest,
        sink: &UnboundedSender<String>,
        cancel: &CancellationToken,
    ) -> Result<ChatOutcome>;

    /// Lists server-side sessions (stateful backends only).
    async fn list_remote_sessions(&self) -> Result<Vec<RemoteSession>> {
        Ok(Vec::new())
    }

    /// Fetches the messages of a server-side session (stateful backends only).
    async fn fetch_remote_messages(&self, _remote_id: &str) -> Result<Vec<(Role, String, i64)>> {
        Ok(Vec::new())
    }
}

/// Builds the backend for a profile.
pub fn backend_for(
    profile: &Profile,
    secrets: &dyn SecretResolver,
    client: reqwest::Client,
) -> Result<Arc<dyn AgentBackend>> {
    let key = resolve_key(&profile.api_key_ref, secrets)?;
    let cfg = HttpConfig {
        client,
        base_url: profile.base_url.trim_end_matches('/').to_string(),
        api_key: key,
        model: profile.model.clone(),
        system_prompt: profile.system_prompt.clone(),
    };
    Ok(match profile.backend_kind {
        BackendKind::OpenClaw => Arc::new(OpenClawBackend::new(cfg)),
        BackendKind::Hermes => Arc::new(HermesBackend::new(cfg)),
        BackendKind::OpenAiCompat => Arc::new(OpenAiCompatBackend::new(cfg)),
        BackendKind::Anthropic => Arc::new(AnthropicBackend::new(cfg)),
        BackendKind::Gemini => Arc::new(GeminiBackend::new(cfg)),
    })
}

/// Empty `key_ref` means "no auth"; a set but unresolvable ref is an error.
pub fn resolve_key(key_ref: &str, secrets: &dyn SecretResolver) -> Result<Option<Secret>> {
    if key_ref.is_empty() {
        return Ok(None);
    }
    secrets
        .resolve(key_ref)
        .map(Some)
        .ok_or_else(|| Error::MissingSecret(key_ref.to_string()))
}

/// Settings shared by the HTTP adapters.
#[derive(Clone)]
pub struct HttpConfig {
    pub client: reqwest::Client,
    pub base_url: String,
    pub api_key: Option<Secret>,
    pub model: String,
    pub system_prompt: Option<String>,
}

impl std::fmt::Debug for HttpConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpConfig")
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key)
            .field("model", &self.model)
            .finish()
    }
}

/// Default HTTP client: connect timeout, keep-alive, no overall timeout (streams are long).
pub fn default_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .tcp_keepalive(Duration::from_secs(30))
        .pool_idle_timeout(Duration::from_secs(60))
        .read_timeout(Duration::from_secs(120))
        .build()
        .expect("http client")
}

/// What an SSE handler wants after an event.
pub(crate) enum Step {
    Continue,
    Done,
}

/// Sends a request and drives its SSE response, calling `on_event` per event. Honors `cancel`.
/// Returns the response headers.
pub(crate) async fn run_sse<F>(
    rb: reqwest::RequestBuilder,
    cancel: &CancellationToken,
    mut on_event: F,
) -> Result<reqwest::header::HeaderMap>
where
    F: FnMut(SseEvent) -> Result<Step> + Send,
{
    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(Error::Cancelled),
        r = rb.header("Accept", "text/event-stream").send() => r?,
    };
    let status = resp.status();
    if !status.is_success() {
        let body = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            b = resp.text() => b.unwrap_or_default(),
        };
        return Err(Error::Status {
            status: status.as_u16(),
            body: truncate(&body, 500),
        });
    }
    let headers = resp.headers().clone();
    let mut stream = resp.bytes_stream();
    let mut parser = SseParser::new();
    loop {
        let next = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            n = stream.next() => n,
        };
        let ended = next.is_none();
        let events = match next {
            Some(Ok(bytes)) => parser.feed(&bytes),
            Some(Err(e)) => return Err(e.into()),
            None => parser.finish(),
        };
        for ev in events {
            if let Step::Done = on_event(ev)? {
                return Ok(headers);
            }
        }
        if ended {
            return Ok(headers);
        }
    }
}

/// GET a JSON document with cancellation.
pub(crate) async fn get_json(rb: reqwest::RequestBuilder) -> Result<serde_json::Value> {
    let resp = rb.send().await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        return Err(Error::Status {
            status: status.as_u16(),
            body: truncate(&body, 500),
        });
    }
    Ok(serde_json::from_str(&body)?)
}

pub(crate) fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n).collect::<String>() + "…"
    }
}

/// OpenAI-style `messages` array, optionally with a leading system prompt.
pub(crate) fn openai_messages(
    system: Option<&str>,
    msgs: &[ChatMessage],
) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    if let Some(s) = system.filter(|s| !s.trim().is_empty()) {
        out.push(serde_json::json!({"role": "system", "content": s}));
    }
    for m in msgs {
        out.push(serde_json::json!({"role": m.role.as_str(), "content": m.content}));
    }
    out
}

/// Parses an OpenAI chat-completions SSE event; returns the text delta.
pub(crate) fn openai_delta(ev: &SseEvent) -> Result<Option<String>> {
    let data = ev.data.trim();
    if data.is_empty() {
        return Ok(None);
    }
    let v: serde_json::Value =
        serde_json::from_str(data).map_err(|e| Error::Protocol(format!("bad SSE json: {e}")))?;
    if let Some(err) = v.get("error") {
        let msg = err
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("unknown error");
        return Err(Error::Protocol(format!("backend error: {msg}")));
    }
    Ok(v.pointer("/choices/0/delta/content")
        .and_then(|c| c.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string))
}

/// Shared OpenAI-compatible streaming call (used by OpenAI, OpenClaw and Hermes adapters).
pub(crate) async fn openai_stream(
    rb: reqwest::RequestBuilder,
    sink: &UnboundedSender<String>,
    cancel: &CancellationToken,
) -> Result<(String, reqwest::header::HeaderMap)> {
    let mut text = String::new();
    let headers = run_sse(rb, cancel, |ev| {
        if ev.data.trim() == "[DONE]" {
            return Ok(Step::Done);
        }
        if let Some(d) = openai_delta(&ev)? {
            text.push_str(&d);
            let _ = sink.send(d);
        }
        Ok(Step::Continue)
    })
    .await?;
    Ok((text, headers))
}

pub(crate) fn last_user(msgs: &[ChatMessage]) -> Result<&ChatMessage> {
    msgs.iter()
        .rev()
        .find(|m| m.role == Role::User)
        .ok_or_else(|| Error::Invalid("no user message".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;

    #[test]
    fn openai_delta_parsing() {
        let ev = SseEvent {
            data: r#"{"choices":[{"delta":{"content":"Hi"}}]}"#.into(),
            ..Default::default()
        };
        assert_eq!(openai_delta(&ev).unwrap().as_deref(), Some("Hi"));
        let ev = SseEvent {
            data: r#"{"choices":[{"delta":{"role":"assistant"}}]}"#.into(),
            ..Default::default()
        };
        assert_eq!(openai_delta(&ev).unwrap(), None);
        let ev = SseEvent {
            data: r#"{"error":{"message":"boom"}}"#.into(),
            ..Default::default()
        };
        assert!(openai_delta(&ev).is_err());
    }

    #[test]
    fn key_resolution() {
        let s = MemorySecrets::new();
        assert!(resolve_key("", &s).unwrap().is_none());
        assert!(matches!(
            resolve_key("alias", &s),
            Err(Error::MissingSecret(_))
        ));
        s.set("alias", Secret::new("k"));
        assert_eq!(resolve_key("alias", &s).unwrap().unwrap().expose(), "k");
    }

    #[test]
    fn config_debug_hides_key() {
        let cfg = HttpConfig {
            client: reqwest::Client::new(),
            base_url: "http://x".into(),
            api_key: Some(Secret::new("sk-123")),
            model: "m".into(),
            system_prompt: None,
        };
        assert!(!format!("{cfg:?}").contains("sk-123"));
    }
}
