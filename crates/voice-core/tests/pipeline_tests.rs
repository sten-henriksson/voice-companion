use async_trait::async_trait;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;
use voice_core::backend::{AgentBackend, ChatOutcome, ChatRequest};
use voice_core::pipeline::{Event, EventReceiver, PipelineConfig, VoiceSession};
use voice_core::playback::AudioPayload;
use voice_core::profile::{BackendKind, Profile};
use voice_core::state::VoiceState;
use voice_core::store::{Role, Store};
use voice_core::stt::SpeechToText;
use voice_core::tts::{PlatformTts, TextToSpeech};
use voice_core::{Error, Result};

struct FakeBackend {
    pieces: Vec<String>,
    delay: Duration,
    remote_id: Option<String>,
    seen: Mutex<Vec<ChatRequest>>,
}

#[async_trait]
impl AgentBackend for FakeBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::OpenAiCompat
    }
    async fn stream_chat(
        &self,
        req: &ChatRequest,
        sink: &UnboundedSender<String>,
        cancel: &CancellationToken,
    ) -> Result<ChatOutcome> {
        self.seen.lock().unwrap().push(req.clone());
        let mut text = String::new();
        for p in &self.pieces {
            tokio::select! {
                _ = cancel.cancelled() => return Err(Error::Cancelled),
                _ = tokio::time::sleep(self.delay) => {}
            }
            text.push_str(p);
            let _ = sink.send(p.clone());
        }
        Ok(ChatOutcome {
            text,
            remote_session_id: self.remote_id.clone(),
        })
    }
}

struct FakeStt {
    text: String,
    calls: AtomicUsize,
    fail: bool,
}

#[async_trait]
impl SpeechToText for FakeStt {
    async fn transcribe(&self, pcm: &[i16], _rate: u32, _c: &CancellationToken) -> Result<String> {
        assert!(!pcm.is_empty());
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Err(Error::Status {
                status: 500,
                body: "stt down".into(),
            });
        }
        Ok(self.text.clone())
    }
}

/// TTS that takes a little time, like a network call.
struct SlowTts;

#[async_trait]
impl TextToSpeech for SlowTts {
    async fn synthesize(&self, text: &str, cancel: &CancellationToken) -> Result<AudioPayload> {
        tokio::select! {
            _ = cancel.cancelled() => return Err(Error::Cancelled),
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
        Ok(AudioPayload::Pcm16 {
            sample_rate: 16000,
            samples: vec![0; text.len() * 10],
        })
    }
}

struct Rig {
    _rt: tokio::runtime::Runtime,
    session: VoiceSession,
    rx: EventReceiver,
    store: Arc<Store>,
    profile: Profile,
    backend: Arc<FakeBackend>,
    stt: Arc<FakeStt>,
}

fn rig(pieces: &[&str], delay_ms: u64, tts: Arc<dyn TextToSpeech>, stt_fail: bool) -> Rig {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let profile = Profile::new("test", BackendKind::OpenAiCompat);
    store.upsert_profile(&profile).unwrap();
    let backend = Arc::new(FakeBackend {
        pieces: pieces.iter().map(|s| s.to_string()).collect(),
        delay: Duration::from_millis(delay_ms),
        remote_id: None,
        seen: Mutex::new(Vec::new()),
    });
    let stt = Arc::new(FakeStt {
        text: "what time is it".into(),
        calls: AtomicUsize::new(0),
        fail: stt_fail,
    });
    let (session, rx) = VoiceSession::with_components(
        rt.handle().clone(),
        store.clone(),
        profile.clone(),
        backend.clone(),
        stt.clone(),
        tts,
        PipelineConfig::default(),
    );
    Rig {
        _rt: rt,
        session,
        rx,
        store,
        profile,
        backend,
        stt,
    }
}

/// Simulated platform player: pulls chunks, "plays" each for `play_ms`, reports idle.
fn spawn_player(
    s: VoiceSession,
    play_ms: u64,
    stop: Arc<std::sync::atomic::AtomicBool>,
) -> std::thread::JoinHandle<usize> {
    std::thread::spawn(move || {
        let mut played = 0;
        while !stop.load(Ordering::SeqCst) {
            if s.next_audio(Duration::from_millis(20)).is_some() {
                std::thread::sleep(Duration::from_millis(play_ms));
                played += 1;
                if s.queue().is_empty() {
                    s.playback_idle();
                }
            }
        }
        played
    })
}

fn wait_for(
    rx: &EventReceiver,
    log: &mut Vec<Event>,
    timeout: Duration,
    pred: impl Fn(&Event) -> bool,
) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if let Some(e) = rx.recv_timeout(Duration::from_millis(20)) {
            let hit = pred(&e);
            log.push(e);
            if hit {
                return true;
            }
        }
    }
    false
}

fn states(log: &[Event]) -> Vec<VoiceState> {
    log.iter()
        .filter_map(|e| {
            if let Event::State { state, .. } = e {
                Some(*state)
            } else {
                None
            }
        })
        .collect()
}

fn tone(ms: u32) -> Vec<i16> {
    (0..16 * ms as usize)
        .map(|i| ((i as f32 * 200.0 * 2.0 * std::f32::consts::PI / 16000.0).sin() * 9000.0) as i16)
        .collect()
}

fn utterance_audio() -> Vec<i16> {
    let mut a = vec![0i16; 16 * 300];
    a.extend(tone(500));
    a.extend(vec![0i16; 16 * 1000]);
    a
}

#[test]
fn full_voice_turn_push_to_talk() {
    let r = rig(
        &["It is ", "noon. ", "Have a **great** day!"],
        5,
        Arc::new(SlowTts),
        false,
    );
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let player = spawn_player(r.session.clone(), 5, stop.clone());
    assert!(r.session.start_listening());
    for c in utterance_audio().chunks(320) {
        r.session.push_audio(c);
    }
    let mut log = Vec::new();
    assert!(
        wait_for(&r.rx, &mut log, Duration::from_secs(5), |e| matches!(
            e,
            Event::State {
                state: VoiceState::Idle,
                ..
            }
        )),
        "{log:?}"
    );
    stop.store(true, Ordering::SeqCst);
    assert_eq!(player.join().unwrap(), 2);
    assert_eq!(
        states(&log),
        [
            VoiceState::Listening,
            VoiceState::Transcribing,
            VoiceState::Thinking,
            VoiceState::Speaking,
            VoiceState::Idle
        ]
    );
    let sentences: Vec<_> = log
        .iter()
        .filter_map(|e| {
            if let Event::Sentence { text, .. } = e {
                Some(text.as_str())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(sentences, ["It is noon.", "Have a great day!"]);
    assert!(log
        .iter()
        .any(|e| matches!(e, Event::Transcript { text, .. } if text == "what time is it")));
    assert!(log.iter().any(|e| matches!(
        e,
        Event::TurnComplete {
            interrupted: false,
            ..
        }
    )));
    // History persisted.
    let sid = r.session.session_id().unwrap();
    let msgs = r.store.messages(&sid, None).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(
        (msgs[0].role, msgs[0].content.as_str()),
        (Role::User, "what time is it")
    );
    assert_eq!(msgs[1].content, "It is noon. Have a **great** day!");
    assert!(!msgs[1].interrupted);
    assert_eq!(r.stt.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn second_turn_sends_history_and_hands_free_keeps_listening() {
    let r = rig(
        &["Sure."],
        1,
        Arc::new(PlatformTts {
            voice_id: "en-us".into(),
        }),
        false,
    );
    r.session.set_hands_free(true);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let player = spawn_player(r.session.clone(), 1, stop.clone());
    let mut log = Vec::new();
    r.session.send_text("one");
    assert!(wait_for(
        &r.rx,
        &mut log,
        Duration::from_secs(5),
        |e| matches!(
            e,
            Event::State {
                state: VoiceState::Listening,
                turn: 1
            }
        )
    ));
    r.session.send_text("two");
    assert!(wait_for(
        &r.rx,
        &mut log,
        Duration::from_secs(5),
        |e| matches!(
            e,
            Event::State {
                state: VoiceState::Listening,
                turn: 2
            }
        )
    ));
    stop.store(true, Ordering::SeqCst);
    player.join().unwrap();
    let seen = r.backend.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[1]
            .messages
            .iter()
            .map(|m| m.content.as_str())
            .collect::<Vec<_>>(),
        ["one", "Sure.", "two"]
    );
    assert_eq!(r.store.list_sessions(&r.profile.id).unwrap().len(), 1);
}

#[test]
fn tap_barge_in_aborts_stream_and_flushes_audio() {
    // 20 sentences, 80 ms apart => ~1.6 s if not interrupted.
    let pieces: Vec<String> = (0..20).map(|i| format!("Sentence number {i}. ")).collect();
    let refs: Vec<&str> = pieces.iter().map(|s| s.as_str()).collect();
    let r = rig(&refs, 80, Arc::new(SlowTts), false);
    // No player: audio piles up in the queue.
    let mut log = Vec::new();
    r.session.send_text("tell me a long story");
    assert!(wait_for(
        &r.rx,
        &mut log,
        Duration::from_secs(5),
        |e| matches!(
            e,
            Event::State {
                state: VoiceState::Speaking,
                ..
            }
        )
    ));
    assert!(wait_for(
        &r.rx,
        &mut log,
        Duration::from_secs(5),
        |e| matches!(e, Event::AudioReady { .. })
    ));
    let t = Instant::now();
    assert!(r.session.barge_in());
    assert_eq!(r.session.state(), VoiceState::Listening);
    assert!(r.session.queue().is_empty(), "queue flushed synchronously");
    assert!(
        wait_for(&r.rx, &mut log, Duration::from_secs(2), |e| matches!(
            e,
            Event::TurnComplete {
                interrupted: true,
                ..
            }
        )),
        "{log:?}"
    );
    assert!(
        t.elapsed() < Duration::from_millis(500),
        "barge-in took {:?}",
        t.elapsed()
    );
    assert!(
        log.iter().any(|e| matches!(e, Event::FlushAudio)),
        "{log:?}"
    );
    // Nothing from the old turn shows up afterwards.
    std::thread::sleep(Duration::from_millis(400));
    let mut late = Vec::new();
    while let Some(e) = r.rx.try_recv() {
        late.push(e);
    }
    assert!(
        !late
            .iter()
            .any(|e| matches!(e, Event::AudioReady { .. } | Event::Sentence { .. })),
        "{late:?}"
    );
    assert!(r.session.queue().is_empty());
    assert_eq!(r.session.state(), VoiceState::Listening);
    let msgs = r
        .store
        .messages(&r.session.session_id().unwrap(), None)
        .unwrap();
    assert_eq!(msgs.len(), 2);
    assert!(msgs[1].interrupted);
    assert!(msgs[1].content.starts_with("Sentence number 0."));
    assert!(msgs[1].content.len() < pieces.concat().len());
}

#[test]
fn voice_barge_in_while_speaking_starts_new_turn() {
    let pieces: Vec<String> = (0..30).map(|i| format!("Part {i}. ")).collect();
    let refs: Vec<&str> = pieces.iter().map(|s| s.as_str()).collect();
    let r = rig(&refs, 60, Arc::new(SlowTts), false);
    r.session.set_hands_free(true);
    let mut log = Vec::new();
    r.session.send_text("go");
    assert!(wait_for(
        &r.rx,
        &mut log,
        Duration::from_secs(5),
        |e| matches!(
            e,
            Event::State {
                state: VoiceState::Speaking,
                ..
            }
        )
    ));
    let turn_before = r.session.turn();
    for c in utterance_audio().chunks(320) {
        r.session.push_audio(c);
    }
    // Voice detected -> barge-in -> utterance ends -> new transcript turn.
    assert!(
        wait_for(
            &r.rx,
            &mut log,
            Duration::from_secs(5),
            |e| matches!(e, Event::Transcript { text, .. } if text == "what time is it")
        ),
        "{log:?}"
    );
    assert!(log.iter().any(|e| matches!(e, Event::FlushAudio)));
    assert!(
        r.session.turn() >= turn_before + 2,
        "barge-in bump + new turn"
    );
    assert!(
        log.iter().any(|e| matches!(
            e,
            Event::TurnComplete {
                interrupted: true,
                ..
            }
        )) || wait_for(&r.rx, &mut log, Duration::from_secs(2), |e| matches!(
            e,
            Event::TurnComplete {
                interrupted: true,
                ..
            }
        ))
    );
    r.session.stop();
    assert_eq!(r.session.state(), VoiceState::Idle);
}

#[test]
fn stt_failure_reports_error_and_returns_idle() {
    let r = rig(&["x."], 1, Arc::new(SlowTts), true);
    r.session.start_listening();
    for c in utterance_audio().chunks(320) {
        r.session.push_audio(c);
    }
    let mut log = Vec::new();
    assert!(wait_for(
        &r.rx,
        &mut log,
        Duration::from_secs(5),
        |e| matches!(e, Event::Error { .. })
    ));
    assert!(wait_for(
        &r.rx,
        &mut log,
        Duration::from_secs(2),
        |e| matches!(
            e,
            Event::State {
                state: VoiceState::Idle,
                ..
            }
        )
    ));
    assert!(r.backend.seen.lock().unwrap().is_empty());
}

#[test]
fn push_to_talk_release_without_speech_returns_idle() {
    let r = rig(&["x."], 1, Arc::new(SlowTts), false);
    r.session.start_listening();
    r.session.push_audio(&vec![0i16; 16 * 300]);
    r.session.end_of_speech();
    assert_eq!(r.session.state(), VoiceState::Idle);
    assert_eq!(r.stt.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn audio_is_ignored_when_idle() {
    let r = rig(&["x."], 1, Arc::new(SlowTts), false);
    for c in utterance_audio().chunks(320) {
        r.session.push_audio(c);
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(r.session.state(), VoiceState::Idle);
    assert_eq!(r.stt.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn stateful_remote_session_id_is_stored_and_reused() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    let profile = Profile::new("claw", BackendKind::OpenClaw);
    store.upsert_profile(&profile).unwrap();
    let backend = Arc::new(FakeBackend {
        pieces: vec!["Ok.".into()],
        delay: Duration::from_millis(1),
        remote_id: Some("srv-1".into()),
        seen: Mutex::new(vec![]),
    });
    let stt = Arc::new(FakeStt {
        text: String::new(),
        calls: AtomicUsize::new(0),
        fail: false,
    });
    let (s, rx) = VoiceSession::with_components(
        rt.handle().clone(),
        store.clone(),
        profile,
        backend.clone(),
        stt,
        Arc::new(PlatformTts {
            voice_id: String::new(),
        }),
        PipelineConfig::default(),
    );
    let mut log = Vec::new();
    s.send_text("a");
    assert!(wait_for(
        &rx,
        &mut log,
        Duration::from_secs(5),
        |e| matches!(e, Event::TurnComplete { .. })
    ));
    assert!(s.next_audio(Duration::from_millis(100)).is_some());
    s.playback_idle();
    assert!(wait_for(
        &rx,
        &mut log,
        Duration::from_secs(5),
        |e| matches!(
            e,
            Event::State {
                state: VoiceState::Idle,
                ..
            }
        )
    ));
    let sess = store
        .get_session(&s.session_id().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(sess.remote_id.as_deref(), Some("srv-1"));
    s.send_text("b");
    assert!(wait_for(
        &rx,
        &mut log,
        Duration::from_secs(5),
        |e| matches!(e, Event::TurnComplete { turn: 2, .. })
    ));
    assert_eq!(
        backend.seen.lock().unwrap()[1].remote_session_id.as_deref(),
        Some("srv-1")
    );
}
