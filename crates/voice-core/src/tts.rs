//! Pluggable text-to-speech.

use async_trait::async_trait;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use crate::backend::{resolve_key, truncate};
use crate::playback::AudioPayload;
use crate::profile::{Profile, TtsProviderKind};
use crate::secrets::{Secret, SecretResolver};
use crate::wav::decode_wav;
use crate::{Error, Result};

#[async_trait]
pub trait TextToSpeech: Send + Sync {
    async fn synthesize(&self, text: &str, cancel: &CancellationToken) -> Result<AudioPayload>;
}

async fn fetch_bytes(rb: reqwest::RequestBuilder, cancel: &CancellationToken) -> Result<Vec<u8>> {
    let resp = tokio::select! {
        _ = cancel.cancelled() => return Err(Error::Cancelled),
        r = rb.send() => r?,
    };
    let status = resp.status();
    let bytes = tokio::select! {
        _ = cancel.cancelled() => return Err(Error::Cancelled),
        b = resp.bytes() => b?,
    };
    if !status.is_success() {
        return Err(Error::Status {
            status: status.as_u16(),
            body: truncate(&String::from_utf8_lossy(&bytes), 300),
        });
    }
    Ok(bytes.to_vec())
}

fn pcm_from_le(bytes: &[u8]) -> Vec<i16> {
    bytes
        .chunks_exact(2)
        .map(|c| i16::from_le_bytes([c[0], c[1]]))
        .collect()
}

/// OpenAI `POST {base}/audio/speech` with `response_format: pcm` (24 kHz PCM16) for gapless playback.
pub struct OpenAiTts {
    pub client: reqwest::Client,
    pub base_url: String,
    pub api_key: Option<Secret>,
    pub model: String,
    pub voice: String,
}

#[async_trait]
impl TextToSpeech for OpenAiTts {
    async fn synthesize(&self, text: &str, cancel: &CancellationToken) -> Result<AudioPayload> {
        let body = serde_json::json!({"model": self.model, "voice": self.voice, "input": text, "response_format": "pcm"});
        let mut rb = self
            .client
            .post(format!(
                "{}/audio/speech",
                self.base_url.trim_end_matches('/')
            ))
            .json(&body);
        if let Some(k) = &self.api_key {
            rb = rb.bearer_auth(k.expose());
        }
        let bytes = fetch_bytes(rb, cancel).await?;
        Ok(AudioPayload::Pcm16 {
            sample_rate: 24_000,
            samples: pcm_from_le(&bytes),
        })
    }
}

/// ElevenLabs `POST /v1/text-to-speech/{voice_id}?output_format=pcm_22050`.
pub struct ElevenLabsTts {
    pub client: reqwest::Client,
    pub base_url: String,
    pub api_key: Option<Secret>,
    pub voice_id: String,
    pub model_id: String,
}

#[async_trait]
impl TextToSpeech for ElevenLabsTts {
    async fn synthesize(&self, text: &str, cancel: &CancellationToken) -> Result<AudioPayload> {
        let body = serde_json::json!({"text": text, "model_id": self.model_id});
        let url = format!(
            "{}/v1/text-to-speech/{}?output_format=pcm_22050",
            self.base_url.trim_end_matches('/'),
            self.voice_id
        );
        let mut rb = self.client.post(url).json(&body);
        if let Some(k) = &self.api_key {
            rb = rb.header("xi-api-key", k.expose());
        }
        let bytes = fetch_bytes(rb, cancel).await?;
        Ok(AudioPayload::Pcm16 {
            sample_rate: 22_050,
            samples: pcm_from_le(&bytes),
        })
    }
}

/// Piper HTTP server (`python -m piper.http_server`): `POST /` with JSON `{text, voice}` returns WAV.
pub struct PiperHttpTts {
    pub client: reqwest::Client,
    pub base_url: String,
    pub voice: String,
}

#[async_trait]
impl TextToSpeech for PiperHttpTts {
    async fn synthesize(&self, text: &str, cancel: &CancellationToken) -> Result<AudioPayload> {
        let mut body = serde_json::json!({"text": text});
        if !self.voice.is_empty() {
            body["voice"] = serde_json::json!(self.voice);
        }
        let rb = self
            .client
            .post(format!("{}/", self.base_url.trim_end_matches('/')))
            .json(&body);
        let bytes = fetch_bytes(rb, cancel).await?;
        match decode_wav(&bytes) {
            Some((samples, sample_rate)) => Ok(AudioPayload::Pcm16 {
                sample_rate,
                samples,
            }),
            None => Ok(AudioPayload::Encoded {
                mime: "audio/wav".into(),
                bytes,
            }),
        }
    }
}

/// Android `TextToSpeech` fallback: the shell speaks the text itself.
pub struct PlatformTts {
    pub voice_id: String,
}

#[async_trait]
impl TextToSpeech for PlatformTts {
    async fn synthesize(&self, text: &str, _cancel: &CancellationToken) -> Result<AudioPayload> {
        Ok(AudioPayload::PlatformTts {
            text: text.to_string(),
            voice_id: self.voice_id.clone(),
        })
    }
}

pub fn tts_for(
    profile: &Profile,
    secrets: &dyn SecretResolver,
    client: reqwest::Client,
) -> Result<Arc<dyn TextToSpeech>> {
    let key_ref = profile
        .tts_key_ref
        .clone()
        .unwrap_or_else(|| profile.api_key_ref.clone());
    let voice = profile.voice_id.clone();
    Ok(match profile.tts_provider {
        TtsProviderKind::Android => Arc::new(PlatformTts { voice_id: voice }),
        TtsProviderKind::OpenAi => Arc::new(OpenAiTts {
            client,
            base_url: profile
                .tts_base_url
                .clone()
                .unwrap_or_else(|| "https://api.openai.com/v1".into()),
            api_key: resolve_key(&key_ref, secrets)?,
            model: "gpt-4o-mini-tts".into(),
            voice: if voice.is_empty() {
                "alloy".into()
            } else {
                voice
            },
        }),
        TtsProviderKind::ElevenLabs => Arc::new(ElevenLabsTts {
            client,
            base_url: profile
                .tts_base_url
                .clone()
                .unwrap_or_else(|| "https://api.elevenlabs.io".into()),
            api_key: resolve_key(profile.tts_key_ref.as_deref().unwrap_or(""), secrets)?,
            voice_id: if voice.is_empty() {
                return Err(Error::Invalid("elevenlabs needs voice_id".into()));
            } else {
                voice
            },
            model_id: "eleven_flash_v2_5".into(),
        }),
        TtsProviderKind::PiperHttp => Arc::new(PiperHttpTts {
            client,
            base_url: profile
                .tts_base_url
                .clone()
                .ok_or_else(|| Error::Invalid("piper_http needs tts_base_url".into()))?,
            voice,
        }),
    })
}
