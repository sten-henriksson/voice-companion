# Voice Companion

An open-source (MIT) Android voice assistant for **OpenClaw**, **Hermes** and any
OpenAI-compatible, Anthropic or Gemini backend. A Rust core does the heavy lifting (streaming,
history, VAD, sentence chunking, barge-in); a thin Kotlin/Jetpack Compose shell does audio I/O
and UI.

```
 mic ─► VAD/endpointer ─► STT ─► AgentBackend (SSE stream) ─► sentence chunker ─► TTS ─► playback queue ─► speaker
          ▲                                                                                     │
          └──────────── barge-in: user speaks / taps / headset button → abort + flush ◄────────┘
```

## Features

- **Backends** (`crates/voice-core/src/backend`): `openclaw` (Gateway `POST /v1/chat/completions`,
  agent target `openclaw/<agentId>`, `x-openclaw-session-key` session routing), `hermes`
  (API server, `X-Hermes-Session-Id`, `/api/sessions` history sync), `openai_compat`
  (OpenAI / Ollama / OpenRouter / LM Studio / vLLM SSE), `anthropic`, `gemini`.
- **Profiles + offline history**: profiles, sessions and messages in a local SQLite DB.
  Stateful backends (OpenClaw, Hermes) keep the conversation on the server — the app sends only
  the newest turn and caches sessions locally; stateless backends get the local history.
- **Secrets**: profiles store only an `api_key_ref` (Android Keystore alias). Keys are AES-GCM
  encrypted with a non-exportable Keystore key, handed to the core in memory, and redacted from
  every `Debug`/error string. Gemini keys go in a header, never the URL.
- **Voice pipeline**: state machine `Idle → Listening → Transcribing → Thinking → Speaking` with
  hands-free looping, energy + zero-crossing VAD with adaptive noise floor, pre-roll and silence
  trimming, streaming sentence chunker (strips Markdown, code blocks, links, tables; knows
  abbreviations, initials, decimals), ordered TTS worker, gapless playback queue, and **instant
  barge-in** (queue flushed synchronously, LLM/STT/TTS requests cancelled, partial reply stored
  as interrupted).
- **STT**: on-device Android `SpeechRecognizer`, OpenAI Whisper, or any OpenAI-compatible
  `/audio/transcriptions` server (faster-whisper / speaches / LocalAI).
- **TTS**: Android TextToSpeech, OpenAI (`pcm`), ElevenLabs (`pcm_22050`), Piper HTTP (WAV).
- **Android shell**: foreground `AudioSessionService` (microphone + mediaPlayback) that survives
  screen lock; `VOICE_COMMUNICATION` capture with AEC/NS for voice barge-in; Bluetooth headset
  routing and MediaSession buttons (tap = talk / interrupt); synthesized start/stop chimes;
  transient-exclusive audio focus; network handoff detection that rebuilds the HTTP client.
- **UI** (Compose): animated voice orb, live transcript, hold-to-talk, hands-free toggle, tap to
  interrupt, type-instead box, quick profile switcher, profile editor, chat history with
  server sync.

## Layout

| Path | What |
| --- | --- |
| `crates/voice-core` | Rust core (`rlib` + `cdylib`); JNI bridge behind feature `android` |
| `crates/voice-core/src/api.rs` | JSON command API (`{"cmd": "start_session"}` …) used by the bridge |
| `android/` | Kotlin shell, package `org.voicecompanion` |
| `scripts/build-android-podman.sh` | Builds `libvoice_core.so` with cargo-ndk and the APK inside Podman |

## Build & test

### Rust core (host)

```sh
cargo test -p voice-core          # unit + mock-server integration tests
cargo clippy --all-targets --features android
```

### Android APK (Podman, no local SDK needed)

```sh
scripts/build-android-podman.sh   # cargo ndk → jniLibs, then ./gradlew testDebugUnitTest assembleDebug
adb install android/app/build/outputs/apk/debug/app-debug.apk
```

The script uses `localhost/openclaw-android-build:latest` (Debian 12, JDK 17, Android
cmdline-tools; override with `IMAGE=`) and a Podman volume (`CACHE_VOLUME`, default
`voice-companion-android-cache`) for the SDK packages (platform 35, build-tools 35.0.0,
NDK 27.2.12479018), a rustup toolchain with the Android targets, cargo-ndk, Gradle and Maven
caches. The first run downloads those; later runs are incremental. `ABIS` (default
`arm64-v8a x86_64`) and `GRADLE_TASKS` are configurable.

## Setting up a backend

| Backend | Base URL | Model / target | Notes |
| --- | --- | --- | --- |
| OpenClaw | `http://<gateway>:18789` | `openclaw/default` | enable `gateway.http.endpoints.chatCompletions`; token = gateway token. Keep it on LAN/tailnet. |
| Hermes | `http://<host>:8642` | `hermes-agent` | Hermes `api_server` platform; key = `API_SERVER_KEY` |
| OpenAI-compatible | `https://api.openai.com/v1`, `http://<host>:11434/v1` (Ollama) | any | base URL includes `/v1` |
| Anthropic | `https://api.anthropic.com` | e.g. `claude-sonnet-5-5` | |
| Gemini | `https://generativelanguage.googleapis.com` | e.g. `gemini-2.5-flash` | |

Cleartext HTTP is allowed for self-hosted gateways on a private network; use HTTPS (or a
tailnet) for anything reachable from the internet.

## License

MIT — see [LICENSE](LICENSE).
