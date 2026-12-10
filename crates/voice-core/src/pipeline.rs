//! The voice pipeline: audio → VAD → STT → agent stream → sentence chunker → TTS → playback,
//! driven by the [`StateMachine`] with instant barge-in.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc::unbounded_channel;
use tokio_util::sync::CancellationToken;

use crate::backend::{backend_for, AgentBackend, ChatMessage, ChatRequest};
use crate::chunker::SentenceChunker;
use crate::playback::{AudioChunk, PlaybackQueue};
use crate::profile::Profile;
use crate::secrets::SecretResolver;
use crate::state::{StateMachine, Transition, Trigger, VoiceState};
use crate::store::{Role, Store};
use crate::stt::{stt_for, SpeechToText};
use crate::tts::{tts_for, TextToSpeech};
use crate::vad::{Endpointer, VadConfig, VadEvent};
use crate::{Error, Result};

/// Events for the UI / platform shell.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    State {
        state: VoiceState,
        turn: u64,
    },
    /// The user's recognized words.
    Transcript {
        turn: u64,
        text: String,
    },
    /// Raw assistant text delta (live transcript).
    AssistantDelta {
        turn: u64,
        text: String,
    },
    /// A sentence was queued for speech.
    Sentence {
        turn: u64,
        text: String,
    },
    /// New audio was queued; the platform player should pull from the queue.
    AudioReady {
        turn: u64,
    },
    /// Turn finished (or was interrupted by barge-in).
    TurnComplete {
        turn: u64,
        session_id: String,
        interrupted: bool,
    },
    /// Barge-in: the platform must stop playback immediately.
    FlushAudio,
    Error {
        message: String,
    },
}

#[derive(Debug, Clone)]
pub struct PipelineConfig {
    pub vad: VadConfig,
    /// Detect the user's voice while the assistant thinks/speaks and barge in automatically
    /// (needs acoustic echo cancellation on the capture path).
    pub voice_barge_in: bool,
    /// How many history messages to send to stateless backends.
    pub history_limit: usize,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        PipelineConfig {
            vad: VadConfig::default(),
            voice_barge_in: true,
            history_limit: 40,
        }
    }
}

struct Components {
    profile: Profile,
    backend: Arc<dyn AgentBackend>,
    stt: Arc<dyn SpeechToText>,
    tts: Arc<dyn TextToSpeech>,
}

struct Inner {
    store: Arc<Store>,
    cfg: PipelineConfig,
    rt: tokio::runtime::Handle,
    sm: Mutex<StateMachine>,
    queue: Arc<PlaybackQueue>,
    events: Mutex<mpsc::Sender<Event>>,
    endpointer: Mutex<Endpointer>,
    comps: Mutex<Arc<Components>>,
    session_id: Mutex<Option<String>>,
    /// Cancels the in-flight turn (STT + LLM + TTS).
    turn_cancel: Mutex<CancellationToken>,
    /// Turn whose reply stream has completed (waiting for playback to drain).
    reply_finished: Mutex<Option<u64>>,
    /// The platform player has played everything it pulled.
    player_idle: AtomicBool,
}

/// A running voice session. Cheap to clone.
#[derive(Clone)]
pub struct VoiceSession {
    inner: Arc<Inner>,
}

/// Receiving side for [`Event`]s.
pub struct EventReceiver(Mutex<mpsc::Receiver<Event>>);

impl EventReceiver {
    pub fn recv_timeout(&self, t: Duration) -> Option<Event> {
        self.0.lock().unwrap().recv_timeout(t).ok()
    }
    pub fn try_recv(&self) -> Option<Event> {
        self.0.lock().unwrap().try_recv().ok()
    }
}

impl VoiceSession {
    /// Creates a session for `profile`, building backend/STT/TTS from it.
    pub fn new(
        rt: tokio::runtime::Handle,
        store: Arc<Store>,
        profile: Profile,
        secrets: &dyn SecretResolver,
        client: reqwest::Client,
        cfg: PipelineConfig,
    ) -> Result<(VoiceSession, EventReceiver)> {
        let backend = backend_for(&profile, secrets, client.clone())?;
        let stt = stt_for(&profile, secrets, client.clone())?;
        let tts = tts_for(&profile, secrets, client)?;
        Ok(Self::with_components(
            rt, store, profile, backend, stt, tts, cfg,
        ))
    }

    /// Creates a session with explicit components (tests, custom providers).
    pub fn with_components(
        rt: tokio::runtime::Handle,
        store: Arc<Store>,
        profile: Profile,
        backend: Arc<dyn AgentBackend>,
        stt: Arc<dyn SpeechToText>,
        tts: Arc<dyn TextToSpeech>,
        cfg: PipelineConfig,
    ) -> (VoiceSession, EventReceiver) {
        let (tx, rx) = mpsc::channel();
        let session_id = profile
            .default_session_id
            .clone()
            .filter(|id| store.get_session(id).ok().flatten().is_some());
        let inner = Inner {
            store,
            endpointer: Mutex::new(Endpointer::new(cfg.vad.clone())),
            cfg,
            rt,
            sm: Mutex::new(StateMachine::new()),
            queue: Arc::new(PlaybackQueue::new()),
            events: Mutex::new(tx),
            comps: Mutex::new(Arc::new(Components {
                profile,
                backend,
                stt,
                tts,
            })),
            session_id: Mutex::new(session_id),
            turn_cancel: Mutex::new(CancellationToken::new()),
            reply_finished: Mutex::new(None),
            player_idle: AtomicBool::new(true),
        };
        (
            VoiceSession {
                inner: Arc::new(inner),
            },
            EventReceiver(Mutex::new(rx)),
        )
    }

    pub fn queue(&self) -> Arc<PlaybackQueue> {
        self.inner.queue.clone()
    }
    pub fn state(&self) -> VoiceState {
        self.inner.sm.lock().unwrap().state()
    }
    pub fn turn(&self) -> u64 {
        self.inner.sm.lock().unwrap().turn()
    }
    pub fn profile(&self) -> Profile {
        self.inner.comps.lock().unwrap().profile.clone()
    }
    pub fn session_id(&self) -> Option<String> {
        self.inner.session_id.lock().unwrap().clone()
    }
    pub fn hands_free(&self) -> bool {
        self.inner.sm.lock().unwrap().hands_free()
    }

    /// Switches profile (stops any running turn) and resets the current chat session.
    pub fn switch_profile(
        &self,
        profile: Profile,
        secrets: &dyn SecretResolver,
        client: reqwest::Client,
    ) -> Result<()> {
        let backend = backend_for(&profile, secrets, client.clone())?;
        let stt = stt_for(&profile, secrets, client.clone())?;
        let tts = tts_for(&profile, secrets, client)?;
        self.stop();
        *self.inner.session_id.lock().unwrap() = profile.default_session_id.clone();
        *self.inner.comps.lock().unwrap() = Arc::new(Components {
            profile,
            backend,
            stt,
            tts,
        });
        Ok(())
    }

    /// Rebuilds backend/STT/TTS with a new HTTP client (network handoff) without touching the
    /// conversation. The in-flight turn, if any, is left to fail or finish on its own.
    pub fn refresh_components(
        &self,
        secrets: &dyn SecretResolver,
        client: reqwest::Client,
    ) -> Result<()> {
        let profile = self.profile();
        let backend = backend_for(&profile, secrets, client.clone())?;
        let stt = stt_for(&profile, secrets, client.clone())?;
        let tts = tts_for(&profile, secrets, client)?;
        *self.inner.comps.lock().unwrap() = Arc::new(Components {
            profile,
            backend,
            stt,
            tts,
        });
        Ok(())
    }

    /// Starts a fresh conversation on the next turn.
    pub fn new_chat(&self) {
        *self.inner.session_id.lock().unwrap() = None;
    }

    pub fn select_session(&self, id: &str) -> Result<()> {
        let s = self
            .inner
            .store
            .get_session(id)?
            .ok_or_else(|| Error::NotFound(format!("session {id}")))?;
        if s.profile_id != self.profile().id {
            return Err(Error::Invalid("session belongs to another profile".into()));
        }
        *self.inner.session_id.lock().unwrap() = Some(s.id);
        Ok(())
    }

    pub fn set_hands_free(&self, on: bool) {
        self.inner.sm.lock().unwrap().set_hands_free(on);
    }

    fn emit(&self, e: Event) {
        let _ = self.inner.events.lock().unwrap().send(e);
    }

    /// Applies a trigger; on cancel, aborts the in-flight turn and flushes audio.
    fn fire(&self, t: Trigger) -> Option<Transition> {
        let tr = self.inner.sm.lock().unwrap().handle(t)?;
        if tr.cancel_turn {
            self.abort_turn();
        }
        if tr.to == VoiceState::Idle || (tr.to == VoiceState::Listening && !tr.cancel_turn) {
            self.inner.endpointer.lock().unwrap().reset();
        }
        self.emit(Event::State {
            state: tr.to,
            turn: tr.turn,
        });
        Some(tr)
    }

    fn abort_turn(&self) {
        // Silence first: drop queued audio and tell the player, then abort the producers.
        self.inner.queue.flush();
        *self.inner.reply_finished.lock().unwrap() = None;
        self.emit(Event::FlushAudio);
        let old = std::mem::replace(
            &mut *self.inner.turn_cancel.lock().unwrap(),
            CancellationToken::new(),
        );
        old.cancel();
    }

    /// Push-to-talk pressed / hands-free start / headset button. Barges in if busy.
    pub fn start_listening(&self) -> bool {
        self.fire(Trigger::StartListening).is_some()
    }

    /// Tap-to-interrupt.
    pub fn barge_in(&self) -> bool {
        self.fire(Trigger::BargeIn).is_some()
    }

    /// Stops everything and returns to idle.
    pub fn stop(&self) {
        if self.fire(Trigger::Stop).is_none() {
            self.inner.endpointer.lock().unwrap().reset();
        }
    }

    /// Feeds captured microphone PCM (16-bit mono at `cfg.vad.sample_rate`).
    pub fn push_audio(&self, pcm: &[i16]) {
        let state = self.state();
        let busy = matches!(
            state,
            VoiceState::Transcribing | VoiceState::Thinking | VoiceState::Speaking
        );
        if state == VoiceState::Idle || (busy && !self.inner.cfg.voice_barge_in) {
            return;
        }
        let events = self.inner.endpointer.lock().unwrap().push(pcm);
        for ev in events {
            match ev {
                VadEvent::SpeechStart => {
                    if matches!(
                        self.state(),
                        VoiceState::Transcribing | VoiceState::Thinking | VoiceState::Speaking
                    ) {
                        self.fire(Trigger::BargeIn);
                    }
                }
                VadEvent::SpeechEnd(utt) => self.utterance(utt),
            }
        }
    }

    /// Push-to-talk released: end the utterance now.
    pub fn end_of_speech(&self) {
        if self.state() != VoiceState::Listening {
            return;
        }
        let utt = self.inner.endpointer.lock().unwrap().flush();
        match utt {
            Some(u) => self.utterance(u),
            None => {
                // Nothing said: go back to rest.
                if self.fire(Trigger::SpeechEnded).is_some() {
                    self.fire(Trigger::Transcribed { non_empty: false });
                }
            }
        }
    }

    fn utterance(&self, pcm: Vec<i16>) {
        if self.fire(Trigger::SpeechEnded).is_none() {
            return;
        }
        let this = self.clone();
        let cancel = self.inner.turn_cancel.lock().unwrap().clone();
        let rate = self.inner.cfg.vad.sample_rate;
        self.inner.rt.spawn(async move {
            let stt = this.inner.comps.lock().unwrap().stt.clone();
            match stt.transcribe(&pcm, rate, &cancel).await {
                Ok(text) => {
                    if !cancel.is_cancelled() {
                        this.accept_transcript(text, cancel).await;
                    }
                }
                Err(Error::Cancelled) => {}
                Err(e) => this.fail(e),
            }
        });
    }

    /// Text from an on-device recognizer (Android `SpeechRecognizer`).
    pub fn submit_transcript(&self, text: &str) {
        let st = self.state();
        if matches!(st, VoiceState::Thinking | VoiceState::Speaking) {
            self.fire(Trigger::BargeIn);
        }
        if self.state() == VoiceState::Idle {
            self.fire(Trigger::StartListening);
        }
        if self.state() == VoiceState::Listening && self.fire(Trigger::SpeechEnded).is_none() {
            return;
        }
        let this = self.clone();
        let cancel = self.inner.turn_cancel.lock().unwrap().clone();
        let text = text.to_string();
        self.inner
            .rt
            .spawn(async move { this.accept_transcript(text, cancel).await });
    }

    /// Types a message instead of speaking it.
    pub fn send_text(&self, text: &str) {
        self.submit_transcript(text)
    }

    fn fail(&self, e: Error) {
        self.emit(Event::Error {
            message: e.to_string(),
        });
        self.fire(Trigger::Error);
    }

    async fn accept_transcript(&self, text: String, cancel: CancellationToken) {
        let text = text.trim().to_string();
        let Some(tr) = self.fire(Trigger::Transcribed {
            non_empty: !text.is_empty(),
        }) else {
            return;
        };
        if text.is_empty() {
            return;
        }
        let turn = tr.turn;
        self.emit(Event::Transcript {
            turn,
            text: text.clone(),
        });
        if let Err(e) = self.run_reply(turn, text, cancel).await {
            match e {
                Error::Cancelled => {}
                e => {
                    if self.turn() == turn {
                        self.fail(e)
                    }
                }
            }
        }
    }

    fn ensure_session(&self, profile: &Profile, first_text: &str) -> Result<crate::store::Session> {
        let mut sid = self.inner.session_id.lock().unwrap();
        if let Some(id) = sid.as_ref() {
            if let Some(s) = self.inner.store.get_session(id)? {
                return Ok(s);
            }
        }
        let title: String = first_text.chars().take(48).collect();
        let s = self
            .inner
            .store
            .create_session(&profile.id, title.trim(), None)?;
        *sid = Some(s.id.clone());
        Ok(s)
    }

    async fn run_reply(
        &self,
        turn: u64,
        user_text: String,
        cancel: CancellationToken,
    ) -> Result<()> {
        let comps = self.inner.comps.lock().unwrap().clone();
        let store = self.inner.store.clone();
        let session = self.ensure_session(&comps.profile, &user_text)?;
        store.append_message(&session.id, Role::User, &user_text, false)?;
        let history = store.messages(&session.id, Some(self.inner.cfg.history_limit))?;
        let req = ChatRequest {
            messages: history
                .iter()
                .map(|m| ChatMessage::new(m.role, m.content.clone()))
                .collect(),
            remote_session_id: session.remote_id.clone(),
        };

        let generation = self.inner.queue.generation();
        let (tok_tx, mut tok_rx) = unbounded_channel::<String>();
        let (sent_tx, mut sent_rx) = unbounded_channel::<String>();

        // TTS worker: synthesizes sentences in order and feeds the playback queue.
        let tts_task = {
            let this = self.clone();
            let cancel = cancel.clone();
            let tts = comps.tts.clone();
            tokio::spawn(async move {
                let mut seq = 0u32;
                while let Some(sentence) = sent_rx.recv().await {
                    let payload = tts.synthesize(&sentence, &cancel).await?;
                    if cancel.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    let chunk = AudioChunk {
                        turn,
                        seq,
                        text: sentence,
                        payload,
                    };
                    if !this.inner.queue.push(generation, chunk) {
                        return Err(Error::Cancelled);
                    }
                    if seq == 0 {
                        this.fire(Trigger::FirstAudio);
                    }
                    this.emit(Event::AudioReady { turn });
                    seq += 1;
                }
                Ok::<u32, Error>(seq)
            })
        };

        // Chunker: tokens → sentences.
        let chunk_task = {
            let this = self.clone();
            tokio::spawn(async move {
                let mut chunker = SentenceChunker::new();
                let mut full = String::new();
                while let Some(tok) = tok_rx.recv().await {
                    full.push_str(&tok);
                    this.emit(Event::AssistantDelta {
                        turn,
                        text: tok.clone(),
                    });
                    for s in chunker.push(&tok) {
                        this.emit(Event::Sentence {
                            turn,
                            text: s.clone(),
                        });
                        let _ = sent_tx.send(s);
                    }
                }
                for s in chunker.finish() {
                    this.emit(Event::Sentence {
                        turn,
                        text: s.clone(),
                    });
                    let _ = sent_tx.send(s);
                }
                full
            })
        };

        let result = comps.backend.stream_chat(&req, &tok_tx, &cancel).await;
        drop(tok_tx);
        let streamed = chunk_task.await.unwrap_or_default();

        match result {
            Ok(outcome) => {
                if let Some(rid) = outcome.remote_session_id.as_deref() {
                    if session.remote_id.as_deref() != Some(rid) {
                        store.set_session_remote_id(&session.id, rid)?;
                    }
                }
                let text = if outcome.text.is_empty() {
                    streamed
                } else {
                    outcome.text
                };
                let tts_res = tts_task.await.unwrap_or(Err(Error::Cancelled));
                if cancel.is_cancelled() {
                    store.append_message(&session.id, Role::Assistant, &text, true)?;
                    self.emit(Event::TurnComplete {
                        turn,
                        session_id: session.id,
                        interrupted: true,
                    });
                    return Err(Error::Cancelled);
                }
                let chunks = tts_res?;
                store.append_message(&session.id, Role::Assistant, &text, false)?;
                self.inner.queue.close(generation);
                *self.inner.reply_finished.lock().unwrap() = Some(turn);
                self.emit(Event::TurnComplete {
                    turn,
                    session_id: session.id,
                    interrupted: false,
                });
                if chunks == 0 {
                    // Nothing to speak.
                    self.fire(Trigger::ReplyDone);
                } else {
                    self.maybe_reply_done();
                }
                Ok(())
            }
            Err(e) => {
                tts_task.abort();
                if matches!(e, Error::Cancelled) {
                    if !streamed.is_empty() {
                        store.append_message(&session.id, Role::Assistant, &streamed, true)?;
                    }
                    self.emit(Event::TurnComplete {
                        turn,
                        session_id: session.id,
                        interrupted: true,
                    });
                }
                Err(e)
            }
        }
    }

    /// Pulls the next audio chunk for the platform player (blocks up to `timeout`).
    pub fn next_audio(&self, timeout: Duration) -> Option<AudioChunk> {
        let c = self.inner.queue.pop_timeout(timeout)?;
        self.inner.player_idle.store(false, Ordering::SeqCst);
        Some(c)
    }

    /// The platform player calls this when it finished playing everything it pulled.
    /// Completes the turn once the reply stream has also finished.
    pub fn playback_idle(&self) {
        self.inner.player_idle.store(true, Ordering::SeqCst);
        self.maybe_reply_done();
    }

    fn maybe_reply_done(&self) {
        let mut finished = self.inner.reply_finished.lock().unwrap();
        if *finished == Some(self.turn())
            && self.inner.queue.is_drained()
            && self.inner.player_idle.load(Ordering::SeqCst)
        {
            *finished = None;
            drop(finished);
            self.fire(Trigger::ReplyDone);
        }
    }
}
