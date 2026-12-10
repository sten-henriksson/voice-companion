//! # voice-core
//!
//! Backend-agnostic core of the voice-companion Android app:
//!
//! * [`profile`] – connection profiles (backend, STT/TTS, voice) with secret *references* only.
//! * [`store`] – local SQLite store for profiles, sessions and messages (offline history).
//! * [`backend`] – the pluggable [`backend::AgentBackend`] trait and adapters for OpenClaw,
//!   Hermes, OpenAI-compatible servers, Anthropic and Gemini.
//! * [`chunker`] – streaming sentence chunker that turns LLM tokens into speakable sentences.
//! * [`vad`] – energy / zero-crossing voice activity detection and silence trimming.
//! * [`stt`] / [`tts`] – pluggable speech-to-text and text-to-speech providers.
//! * [`playback`] – gapless audio queue with instant flush for barge-in.
//! * [`state`] – the voice state machine (`Idle → Listening → Transcribing → Thinking → Speaking`).
//! * [`pipeline`] – the orchestrator tying it all together with barge-in cancellation.
//! * `ffi` – JNI bridge for Android (feature `android`).

pub mod api;
pub mod backend;
pub mod chunker;
pub mod error;
pub mod pipeline;
pub mod playback;
pub mod profile;
pub mod secrets;
pub mod sse;
pub mod state;
pub mod store;
pub mod stt;
pub mod tts;
pub mod vad;
pub mod wav;

#[cfg(feature = "android")]
pub mod ffi;

pub use error::{Error, Result};
