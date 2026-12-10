mod common;

use common::*;
use serde_json::json;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::unbounded_channel;
use tokio_util::sync::CancellationToken;
use voice_core::backend::{backend_for, default_client, AgentBackend, ChatMessage, ChatRequest};
use voice_core::profile::{BackendKind, Profile};
use voice_core::secrets::{MemorySecrets, Secret};
use voice_core::store::Role;
use voice_core::Error;

fn profile(kind: BackendKind, url: &str) -> (Profile, MemorySecrets) {
    let mut p = Profile::new("t", kind);
    p.base_url = url.to_string();
    p.api_key_ref = "test_alias".into();
    let s = MemorySecrets::new();
    s.set("test_alias", Secret::new("sk-test-123"));
    (p, s)
}

fn history() -> ChatRequest {
    ChatRequest {
        messages: vec![
            ChatMessage::new(Role::User, "first question"),
            ChatMessage::new(Role::Assistant, "first answer"),
            ChatMessage::new(Role::User, "second question"),
        ],
        remote_session_id: None,
    }
}

async fn collect(
    b: &dyn AgentBackend,
    req: &ChatRequest,
) -> (
    voice_core::Result<voice_core::backend::ChatOutcome>,
    Vec<String>,
) {
    let (tx, mut rx) = unbounded_channel();
    let r = b.stream_chat(req, &tx, &CancellationToken::new()).await;
    drop(tx);
    let mut deltas = Vec::new();
    while let Some(d) = rx.recv().await {
        deltas.push(d);
    }
    (r, deltas)
}

#[tokio::test]
async fn openai_compat_streams_full_history() {
    let srv =
        MockServer::start(|_| Resp::sse(&openai_sse(&["Hello", " there.", " Bye."]), 5)).await;
    let (mut p, s) = profile(BackendKind::OpenAiCompat, &format!("{}/v1", srv.url));
    p.system_prompt = Some("Be brief.".into());
    let b = backend_for(&p, &s, default_client()).unwrap();
    let (r, deltas) = collect(b.as_ref(), &history()).await;
    let out = r.unwrap();
    assert_eq!(out.text, "Hello there. Bye.");
    assert_eq!(deltas, ["Hello", " there.", " Bye."]);
    assert_eq!(out.remote_session_id, None);
    let req = &srv.reqs()[0];
    assert_eq!(req.path, "/v1/chat/completions");
    assert_eq!(req.header("authorization"), Some("Bearer sk-test-123"));
    let body = req.json();
    assert_eq!(body["stream"], true);
    assert_eq!(body["model"], "gpt-4o-mini");
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 4, "system + full history");
    assert_eq!(msgs[0], json!({"role":"system","content":"Be brief."}));
    assert_eq!(msgs[3]["content"], "second question");
}

#[tokio::test]
async fn openclaw_sends_only_latest_turn_with_session_key() {
    let srv = MockServer::start(|_| Resp::sse(&openai_sse(&["Agent ", "reply."]), 0)).await;
    let (mut p, s) = profile(BackendKind::OpenClaw, &srv.url);
    p.model = "openclaw/main".into();
    let b = backend_for(&p, &s, default_client()).unwrap();
    let (r, _) = collect(b.as_ref(), &history()).await;
    let out = r.unwrap();
    let key = out.remote_session_id.clone().unwrap();
    assert!(key.starts_with("voice-companion-"));
    // Second turn reuses the key.
    let mut req2 = history();
    req2.remote_session_id = Some(key.clone());
    collect(b.as_ref(), &req2).await.0.unwrap();
    let reqs = srv.reqs();
    assert_eq!(reqs[0].path, "/v1/chat/completions");
    assert_eq!(reqs[0].header("x-openclaw-session-key"), Some(key.as_str()));
    assert_eq!(reqs[1].header("x-openclaw-session-key"), Some(key.as_str()));
    assert_eq!(reqs[0].header("authorization"), Some("Bearer sk-test-123"));
    let body = reqs[0].json();
    assert_eq!(body["model"], "openclaw/main");
    let msgs = body["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1, "stateful: only the newest user turn");
    assert_eq!(msgs[0]["content"], "second question");
}

#[tokio::test]
async fn hermes_session_header_and_history_sync() {
    let srv = MockServer::start(|req| match req.path.as_str() {
        "/v1/chat/completions" => Resp::sse(&openai_sse(&["Hi from Hermes."]), 0)
            .with_header("X-Hermes-Session-Id", "api_42"),
        "/api/sessions?limit=100" => Resp::json(json!({"object":"list","data":[
            {"id":"api_42","title":"","preview":"weather chat","last_active":1765400000.5},
            {"id":"api_7","title":"Groceries","started_at":1765300000}
        ]})),
        "/api/sessions/api_42/messages" => Resp::json(json!({"data":[
            {"role":"user","content":"hi","timestamp":1765400000},
            {"role":"tool","content":"{...}","timestamp":1765400001},
            {"role":"assistant","content":"hello","timestamp":1765400002},
            {"role":"assistant","content":"","timestamp":1765400003}
        ]})),
        _ => Resp::status(404, "nope"),
    })
    .await;
    let (p, s) = profile(BackendKind::Hermes, &srv.url);
    let b = backend_for(&p, &s, default_client()).unwrap();
    let out = collect(b.as_ref(), &history()).await.0.unwrap();
    assert_eq!(out.remote_session_id.as_deref(), Some("api_42"));
    let first = &srv.reqs()[0];
    assert!(
        first.header("x-hermes-session-id").is_none(),
        "new session: no header"
    );
    assert_eq!(first.json()["messages"].as_array().unwrap().len(), 1);

    let mut req2 = history();
    req2.remote_session_id = Some("api_42".into());
    collect(b.as_ref(), &req2).await.0.unwrap();
    assert_eq!(srv.reqs()[1].header("x-hermes-session-id"), Some("api_42"));

    let sessions = b.list_remote_sessions().await.unwrap();
    assert_eq!(sessions.len(), 2);
    assert_eq!(sessions[0].title, "weather chat");
    assert_eq!(sessions[0].updated_at_ms, 1_765_400_000_500);
    assert_eq!(sessions[1].title, "Groceries");
    let msgs = b.fetch_remote_messages("api_42").await.unwrap();
    assert_eq!(
        msgs.iter().map(|m| (m.0, m.1.as_str())).collect::<Vec<_>>(),
        [(Role::User, "hi"), (Role::Assistant, "hello")]
    );
    assert!(srv
        .reqs()
        .iter()
        .all(|r| r.header("authorization") == Some("Bearer sk-test-123")));
}

#[tokio::test]
async fn anthropic_streaming() {
    let events = vec![
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{}}\n\n".to_string(),
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hej \"}}\n\n".into(),
        "event: ping\ndata: {\"type\":\"ping\"}\n\n".into(),
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"du.\"}}\n\n".into(),
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n".into(),
    ];
    let srv = MockServer::start(move |_| Resp::sse(&events, 0)).await;
    let (mut p, s) = profile(BackendKind::Anthropic, &srv.url);
    p.system_prompt = Some("sys".into());
    let b = backend_for(&p, &s, default_client()).unwrap();
    let out = collect(b.as_ref(), &history()).await.0.unwrap();
    assert_eq!(out.text, "Hej du.");
    let req = &srv.reqs()[0];
    assert_eq!(req.path, "/v1/messages");
    assert_eq!(req.header("x-api-key"), Some("sk-test-123"));
    assert_eq!(req.header("anthropic-version"), Some("2023-06-01"));
    let body = req.json();
    assert_eq!(body["system"], "sys");
    assert_eq!(body["messages"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn anthropic_error_event() {
    let events = vec!["event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n".to_string()];
    let srv = MockServer::start(move |_| Resp::sse(&events, 0)).await;
    let (p, s) = profile(BackendKind::Anthropic, &srv.url);
    let b = backend_for(&p, &s, default_client()).unwrap();
    let err = collect(b.as_ref(), &history()).await.0.unwrap_err();
    assert!(err.to_string().contains("Overloaded"), "{err}");
}

#[tokio::test]
async fn gemini_streaming_key_in_header_not_url() {
    let events = vec![
        format!(
            "data: {}\n\n",
            json!({"candidates":[{"content":{"role":"model","parts":[{"text":"thinking","thought":true},{"text":"Gemini "}]}}]})
        ),
        format!(
            "data: {}\n\n",
            json!({"candidates":[{"content":{"role":"model","parts":[{"text":"says hi."}]}}]})
        ),
    ];
    let srv = MockServer::start(move |_| Resp::sse(&events, 0)).await;
    let (p, s) = profile(BackendKind::Gemini, &srv.url);
    let b = backend_for(&p, &s, default_client()).unwrap();
    let out = collect(b.as_ref(), &history()).await.0.unwrap();
    assert_eq!(out.text, "Gemini says hi.");
    let req = &srv.reqs()[0];
    assert_eq!(
        req.path,
        "/v1beta/models/gemini-2.5-flash:streamGenerateContent?alt=sse"
    );
    assert!(!req.path.contains("sk-test"));
    assert_eq!(req.header("x-goog-api-key"), Some("sk-test-123"));
    let body = req.json();
    assert_eq!(body["contents"][1]["role"], "model");
}

#[tokio::test]
async fn http_error_status_is_reported_without_secret() {
    let srv =
        MockServer::start(|_| Resp::status(401, "{\"error\":{\"message\":\"bad key\"}}")).await;
    let (p, s) = profile(BackendKind::OpenAiCompat, &srv.url);
    let b = backend_for(&p, &s, default_client()).unwrap();
    let err = collect(b.as_ref(), &history()).await.0.unwrap_err();
    match &err {
        Error::Status { status, body } => {
            assert_eq!(*status, 401);
            assert!(body.contains("bad key"));
        }
        e => panic!("unexpected {e:?}"),
    }
    assert!(!err.to_string().contains("sk-test-123"));
}

#[tokio::test]
async fn missing_secret_is_an_error() {
    let mut p = Profile::new("t", BackendKind::OpenAiCompat);
    p.api_key_ref = "absent".into();
    let err = backend_for(&p, &MemorySecrets::new(), default_client())
        .err()
        .unwrap();
    assert!(matches!(err, Error::MissingSecret(ref r) if r == "absent"));
}

#[tokio::test]
async fn cancellation_aborts_stream_promptly() {
    // 50 deltas, 100 ms apart = 5 s if not cancelled.
    let pieces: Vec<String> = (0..50).map(|i| format!("w{i} ")).collect();
    let refs: Vec<&str> = pieces.iter().map(|s| s.as_str()).collect();
    let events = openai_sse(&refs);
    let srv = MockServer::start(move |_| Resp::sse(&events, 100)).await;
    let (p, s) = profile(BackendKind::OpenAiCompat, &srv.url);
    let b = backend_for(&p, &s, default_client()).unwrap();
    let cancel = CancellationToken::new();
    let (tx, mut rx) = unbounded_channel();
    let c2 = cancel.clone();
    let started = Instant::now();
    let h = tokio::spawn(async move { b.stream_chat(&history(), &tx, &c2).await });
    // Cancel after the first delta (barge-in).
    let first = tokio::time::timeout(Duration::from_secs(3), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first, "w0 ");
    let t_cancel = Instant::now();
    cancel.cancel();
    let r = tokio::time::timeout(Duration::from_secs(1), h)
        .await
        .expect("must stop quickly")
        .unwrap();
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(
        t_cancel.elapsed() < Duration::from_millis(150),
        "cancel latency {:?}",
        t_cancel.elapsed()
    );
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn no_auth_profiles_send_no_authorization() {
    let srv = MockServer::start(|_| Resp::sse(&openai_sse(&["ok."]), 0)).await;
    let mut p = Profile::new("ollama", BackendKind::OpenAiCompat);
    p.base_url = srv.url.clone();
    let b = backend_for(&p, &MemorySecrets::new(), default_client()).unwrap();
    collect(b.as_ref(), &history()).await.0.unwrap();
    assert!(srv.reqs()[0].header("authorization").is_none());
}
