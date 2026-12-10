//! Pluggable speech-to-text.

use async_trait::async_trait;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use crate::backend::{resolve_key, truncate};
use crate::profile::{Profile, SttProviderKind};
use crate::secrets::{Secret, SecretResolver};
use crate::wav::encode_wav;
use crate::{Error, Result};

#[async_trait]
pub trait SpeechToText: Send + Sync {
    /// Transcribes 16-bit mono PCM. Returns an empty string when nothing was said.
    async fn transcribe(
        &self,
        pcm: &[i16],
        sample_rate: u32,
        cancel: &CancellationToken,
    ) -> Result<String>;
}

/// OpenAI-compatible `POST {base}/audio/transcriptions` (OpenAI Whisper, faster-whisper-server /
/// speaches, LocalAI, Groq ...).
pub struct WhisperHttpStt {
    pub client: reqwest::Client,
    pub base_url: String,
    pub api_key: Option<Secret>,
    pub model: String,
    pub language: Option<String>,
}

#[async_trait]
impl SpeechToText for WhisperHttpStt {
    async fn transcribe(
        &self,
        pcm: &[i16],
        sample_rate: u32,
        cancel: &CancellationToken,
    ) -> Result<String> {
        if pcm.is_empty() {
            return Ok(String::new());
        }
        let part = reqwest::multipart::Part::bytes(encode_wav(pcm, sample_rate))
            .file_name("speech.wav")
            .mime_str("audio/wav")
            .map_err(|e| Error::Http(e.to_string()))?;
        let mut form = reqwest::multipart::Form::new()
            .part("file", part)
            .text("model", self.model.clone())
            .text("response_format", "json");
        if let Some(l) = &self.language {
            form = form.text("language", l.clone());
        }
        let mut rb = self
            .client
            .post(format!(
                "{}/audio/transcriptions",
                self.base_url.trim_end_matches('/')
            ))
            .multipart(form);
        if let Some(k) = &self.api_key {
            rb = rb.bearer_auth(k.expose());
        }
        let resp = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            r = rb.send() => r?,
        };
        let status = resp.status();
        let body = tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            b = resp.text() => b?,
        };
        if !status.is_success() {
            return Err(Error::Status {
                status: status.as_u16(),
                body: truncate(&body, 300),
            });
        }
        let v: serde_json::Value =
            serde_json::from_str(&body).unwrap_or(serde_json::Value::String(body.clone()));
        let text = match &v {
            serde_json::Value::String(s) => s.clone(),
            _ => v
                .get("text")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string(),
        };
        Ok(text.trim().to_string())
    }
}

/// Placeholder for on-device recognition: the Android shell runs `SpeechRecognizer` itself and
/// submits the text with `submit_transcript`, so audio never reaches this provider.
pub struct OnDeviceStt;

#[async_trait]
impl SpeechToText for OnDeviceStt {
    async fn transcribe(
        &self,
        _pcm: &[i16],
        _sample_rate: u32,
        _cancel: &CancellationToken,
    ) -> Result<String> {
        Err(Error::Invalid(
            "on-device STT runs in the platform shell; submit the transcript instead".into(),
        ))
    }
}

pub fn stt_for(
    profile: &Profile,
    secrets: &dyn SecretResolver,
    client: reqwest::Client,
) -> Result<Arc<dyn SpeechToText>> {
    let key_ref = profile
        .stt_key_ref
        .clone()
        .unwrap_or_else(|| profile.api_key_ref.clone());
    Ok(match profile.stt_provider {
        SttProviderKind::OnDevice => Arc::new(OnDeviceStt),
        SttProviderKind::OpenAiWhisper => Arc::new(WhisperHttpStt {
            client,
            base_url: profile
                .stt_base_url
                .clone()
                .unwrap_or_else(|| "https://api.openai.com/v1".into()),
            api_key: resolve_key(&key_ref, secrets)?,
            model: "whisper-1".into(),
            language: None,
        }),
        SttProviderKind::WhisperHttp => Arc::new(WhisperHttpStt {
            client,
            base_url: profile
                .stt_base_url
                .clone()
                .ok_or_else(|| Error::Invalid("whisper_http needs stt_base_url".into()))?,
            api_key: resolve_key(profile.stt_key_ref.as_deref().unwrap_or(""), secrets)?,
            model: "whisper-1".into(),
            language: None,
        }),
    })
}
