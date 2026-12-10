use voice_core::profile::{BackendKind, Profile};
use voice_core::store::{Role, Store};

fn tmpdb(name: &str) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("voice-core-{name}-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

#[test]
fn profile_crud_and_active() {
    let s = Store::open_in_memory().unwrap();
    assert!(s.active_profile().unwrap().is_none());
    let mut a = Profile::new("Home OpenClaw", BackendKind::OpenClaw);
    a.api_key_ref = "vc_key_home".into();
    let b = Profile::new("Ollama", BackendKind::OpenAiCompat);
    s.upsert_profile(&a).unwrap();
    s.upsert_profile(&b).unwrap();
    assert_eq!(
        s.list_profiles()
            .unwrap()
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["Home OpenClaw", "Ollama"]
    );
    // First profile is active by default.
    assert_eq!(s.active_profile().unwrap().unwrap().id, a.id);
    s.set_active_profile(&b.id).unwrap();
    assert_eq!(s.active_profile().unwrap().unwrap().id, b.id);
    assert!(s.set_active_profile("missing").is_err());

    // Update keeps the list position.
    a.name = "Gateway".into();
    a.voice_id = "nova".into();
    s.upsert_profile(&a).unwrap();
    let got = s.get_profile(&a.id).unwrap().unwrap();
    assert_eq!(got, a);
    assert_eq!(s.list_profiles().unwrap()[0].name, "Gateway");

    // Invalid profiles are rejected.
    let mut bad = Profile::new("x", BackendKind::Hermes);
    bad.base_url = "nope".into();
    assert!(s.upsert_profile(&bad).is_err());

    assert!(s.delete_profile(&b.id).unwrap());
    assert!(!s.delete_profile(&b.id).unwrap());
    assert_eq!(
        s.active_profile().unwrap().unwrap().id,
        a.id,
        "active falls back after delete"
    );
}

#[test]
fn sessions_and_messages_persist_across_reopen() {
    let path = tmpdb("persist");
    let pid;
    let sid;
    {
        let s = Store::open(&path).unwrap();
        let p = Profile::new("P", BackendKind::OpenAiCompat);
        pid = p.id.clone();
        s.upsert_profile(&p).unwrap();
        let sess = s.create_session(&pid, "", None).unwrap();
        sid = sess.id.clone();
        s.append_message(
            &sid,
            Role::User,
            "What's the weather like in Malmö today?",
            false,
        )
        .unwrap();
        s.append_message(&sid, Role::Assistant, "Sunny.", false)
            .unwrap();
        s.append_message(&sid, Role::User, "And tomorrow?", false)
            .unwrap();
        s.append_message(&sid, Role::Assistant, "Rain, prob", true)
            .unwrap();
    }
    let s = Store::open(&path).unwrap();
    let msgs = s.messages(&sid, None).unwrap();
    assert_eq!(msgs.len(), 4);
    assert_eq!(msgs[0].role, Role::User);
    assert!(msgs[3].interrupted);
    // Limit keeps the newest, still chronological.
    let last2 = s.messages(&sid, Some(2)).unwrap();
    assert_eq!(
        last2.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
        ["And tomorrow?", "Rain, prob"]
    );
    // Auto title from the first user message.
    assert_eq!(
        s.get_session(&sid).unwrap().unwrap().title,
        "What's the weather like in Malmö today?"
    );
    assert_eq!(
        s.search_messages(&pid, "WEATHER").unwrap().len(),
        1,
        "ASCII case-insensitive"
    );
    assert_eq!(s.search_messages(&pid, "Malmö").unwrap().len(), 1);
    assert_eq!(s.search_messages(&pid, "100%").unwrap().len(), 0);
    drop(s);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn session_ordering_rename_delete_and_cascade() {
    let s = Store::open_in_memory().unwrap();
    let p = Profile::new("P", BackendKind::OpenAiCompat);
    s.upsert_profile(&p).unwrap();
    let a = s.create_session(&p.id, "a", None).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let b = s.create_session(&p.id, "b", None).unwrap();
    assert_eq!(s.list_sessions(&p.id).unwrap()[0].id, b.id);
    std::thread::sleep(std::time::Duration::from_millis(5));
    s.append_message(&a.id, Role::User, "bump", false).unwrap();
    assert_eq!(
        s.list_sessions(&p.id).unwrap()[0].id,
        a.id,
        "most recently used first"
    );
    s.rename_session(&b.id, "renamed").unwrap();
    assert_eq!(s.get_session(&b.id).unwrap().unwrap().title, "renamed");
    assert!(s.rename_session("missing", "x").is_err());
    assert!(s.append_message("missing", Role::User, "x", false).is_err());
    assert!(s.delete_session(&b.id).unwrap());
    assert_eq!(s.list_sessions(&p.id).unwrap().len(), 1);
    // Deleting the profile cascades to sessions + messages.
    s.delete_profile(&p.id).unwrap();
    assert!(s.get_session(&a.id).unwrap().is_none());
    assert!(s.messages(&a.id, None).unwrap().is_empty());
}

#[test]
fn remote_session_cache() {
    let s = Store::open_in_memory().unwrap();
    let p = Profile::new("Hermes", BackendKind::Hermes);
    s.upsert_profile(&p).unwrap();
    let a = s
        .upsert_remote_session(&p.id, "api_1", "First", 1_000)
        .unwrap();
    let again = s.upsert_remote_session(&p.id, "api_1", "", 2_000).unwrap();
    assert_eq!(a.id, again.id);
    assert_eq!(
        again.title, "First",
        "empty remote title keeps the cached one"
    );
    assert_eq!(again.updated_at, 2_000);
    assert_eq!(s.list_sessions(&p.id).unwrap().len(), 1);
    s.replace_messages(
        &a.id,
        &[
            (Role::User, "hi".into(), 1),
            (Role::Assistant, "hello".into(), 2),
        ],
    )
    .unwrap();
    s.replace_messages(
        &a.id,
        &[
            (Role::User, "hi".into(), 1),
            (Role::Assistant, "hello".into(), 2),
            (Role::User, "more".into(), 3),
        ],
    )
    .unwrap();
    assert_eq!(s.messages(&a.id, None).unwrap().len(), 3);
    let local = s.create_session(&p.id, "", None).unwrap();
    s.set_session_remote_id(&local.id, "api_2").unwrap();
    assert_eq!(
        s.find_session_by_remote(&p.id, "api_2")
            .unwrap()
            .unwrap()
            .id,
        local.id
    );
}

#[test]
fn settings_roundtrip() {
    let s = Store::open_in_memory().unwrap();
    assert!(s.get_setting("k").unwrap().is_none());
    s.set_setting("k", "1").unwrap();
    s.set_setting("k", "2").unwrap();
    assert_eq!(s.get_setting("k").unwrap().as_deref(), Some("2"));
}
