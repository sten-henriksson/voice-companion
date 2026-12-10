//! Connection profiles.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

use crate::Error;

macro_rules! string_enum {
    ($(#[$m:meta])* $name:ident { $($variant:ident => $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name { $(#[serde(rename = $s)] $variant),+ }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];
            pub fn as_str(&self) -> &'static str {
                match self { $($name::$variant => $s),+ }
            }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.as_str()) }
        }
        impl FromStr for $name {
            type Err = Error;
            fn from_str(s: &str) -> Result<Self, Error> {
                match s { $($s => Ok($name::$variant),)+ other => Err(Error::Invalid(format!("unknown {}: {other}", stringify!($name)))) }
            }
        }
    };
}

string_enum!(
    /// Which agent backend a profile talks to.
    BackendKind {
        OpenClaw => "openclaw",
        Hermes => "hermes",
        OpenAiCompat => "openai_compat",
        Anthropic => "anthropic",
        Gemini => "gemini",
    }
);

impl BackendKind {
    /// Stateful backends keep the conversation on the server; we send only the newest
    /// user turn plus a session id and cache server sessions locally.
    pub fn is_stateful(&self) -> bool {
        matches!(self, BackendKind::OpenClaw | BackendKind::Hermes)
    }

    pub fn default_base_url(&self) -> &'static str {
        match self {
            BackendKind::OpenClaw => "http://127.0.0.1:18789",
            BackendKind::Hermes => "http://127.0.0.1:8642",
            BackendKind::OpenAiCompat => "https://api.openai.com/v1",
            BackendKind::Anthropic => "https://api.anthropic.com",
            BackendKind::Gemini => "https://generativelanguage.googleapis.com",
        }
    }
}

string_enum!(
    /// Speech-to-text provider.
    SttProviderKind {
        OpenAiWhisper => "openai_whisper",
        WhisperHttp => "whisper_http",
        OnDevice => "on_device",
    }
);

string_enum!(
    /// Text-to-speech provider.
    TtsProviderKind {
        OpenAi => "openai",
        ElevenLabs => "elevenlabs",
        PiperHttp => "piper_http",
        Android => "android",
    }
);

/// A connection profile. `api_key_ref` is an Android Keystore alias, never the key itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub backend_kind: BackendKind,
    pub base_url: String,
    /// Keystore alias for the backend credential (may be empty for no-auth backends).
    #[serde(default)]
    pub api_key_ref: String,
    /// Model / agent target. For OpenClaw e.g. `openclaw/default`; for OpenAI e.g. `gpt-4o-mini`.
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    pub stt_provider: SttProviderKind,
    #[serde(default)]
    pub stt_base_url: Option<String>,
    #[serde(default)]
    pub stt_key_ref: Option<String>,
    pub tts_provider: TtsProviderKind,
    #[serde(default)]
    pub tts_base_url: Option<String>,
    #[serde(default)]
    pub tts_key_ref: Option<String>,
    #[serde(default)]
    pub voice_id: String,
    #[serde(default)]
    pub default_session_id: Option<String>,
}

impl Profile {
    /// Creates a profile with sensible defaults for `kind`.
    pub fn new(name: impl Into<String>, kind: BackendKind) -> Self {
        Profile {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            backend_kind: kind,
            base_url: kind.default_base_url().to_string(),
            api_key_ref: String::new(),
            model: match kind {
                BackendKind::OpenClaw => "openclaw/default".into(),
                BackendKind::Hermes => "hermes-agent".into(),
                BackendKind::OpenAiCompat => "gpt-4o-mini".into(),
                BackendKind::Anthropic => "claude-sonnet-5-5".into(),
                BackendKind::Gemini => "gemini-2.5-flash".into(),
            },
            system_prompt: None,
            stt_provider: SttProviderKind::OnDevice,
            stt_base_url: None,
            stt_key_ref: None,
            tts_provider: TtsProviderKind::Android,
            tts_base_url: None,
            tts_key_ref: None,
            voice_id: String::new(),
            default_session_id: None,
        }
    }

    pub fn validate(&self) -> crate::Result<()> {
        if self.id.trim().is_empty() {
            return Err(Error::Invalid("profile id is empty".into()));
        }
        if self.name.trim().is_empty() {
            return Err(Error::Invalid("profile name is empty".into()));
        }
        if !(self.base_url.starts_with("http://") || self.base_url.starts_with("https://")) {
            return Err(Error::Invalid(
                "base_url must start with http:// or https://".into(),
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_roundtrip() {
        for k in BackendKind::ALL {
            assert_eq!(k.as_str().parse::<BackendKind>().unwrap(), *k);
        }
        for k in SttProviderKind::ALL {
            assert_eq!(k.as_str().parse::<SttProviderKind>().unwrap(), *k);
        }
        for k in TtsProviderKind::ALL {
            assert_eq!(k.as_str().parse::<TtsProviderKind>().unwrap(), *k);
        }
        assert!("nope".parse::<BackendKind>().is_err());
    }

    #[test]
    fn statefulness() {
        assert!(BackendKind::OpenClaw.is_stateful());
        assert!(BackendKind::Hermes.is_stateful());
        assert!(!BackendKind::OpenAiCompat.is_stateful());
        assert!(!BackendKind::Anthropic.is_stateful());
    }

    #[test]
    fn validate_profile() {
        let mut p = Profile::new("Home", BackendKind::OpenClaw);
        p.validate().unwrap();
        p.base_url = "ftp://x".into();
        assert!(p.validate().is_err());
    }

    #[test]
    fn json_serde_uses_snake_case() {
        let p = Profile::new("x", BackendKind::OpenAiCompat);
        let j = serde_json::to_value(&p).unwrap();
        assert_eq!(j["backend_kind"], "openai_compat");
        assert_eq!(j["tts_provider"], "android");
        let back: Profile = serde_json::from_value(j).unwrap();
        assert_eq!(back, p);
    }
}
