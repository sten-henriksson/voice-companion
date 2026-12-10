//! JSON command facade used by the platform bridge (JNI) — and testable on the host.
//!
//! Every command is a JSON object `{"cmd": "...", ...}`; every reply is
//! `{"ok": true, "result": ...}` or `{"ok": false, "error": "..."}`.

use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::backend::{backend_for, default_client};
use crate::pipeline::{EventReceiver, PipelineConfig, VoiceSession};
use crate::playback::AudioPayload;
use crate::profile::{BackendKind, Profile};
use crate::secrets::{MemorySecrets, Secret};
use crate::store::Store;
use crate::{Error, Result};

pub struct Core {
    rt: tokio::runtime::Runtime,
    store: Arc<Store>,
    secrets: MemorySecrets,
    client: Mutex<reqwest::Client>,
    cfg: PipelineConfig,
    session: Mutex<Option<VoiceSession>>,
    events: Mutex<Option<Arc<EventReceiver>>>,
}

/// One audio chunk for the platform: JSON header + raw data
/// (PCM16 little-endian for `pcm16`, encoded bytes for `encoded`, empty for `platform_tts`).
pub struct AudioFrame {
    pub header: String,
    pub data: Vec<u8>,
}

impl Core {
    pub fn open(db_path: impl AsRef<Path>) -> Result<Core> {
        Self::with_store(Store::open(db_path)?)
    }

    pub fn open_in_memory() -> Result<Core> {
        Self::with_store(Store::open_in_memory()?)
    }

    fn with_store(store: Store) -> Result<Core> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("voice-core")
            .enable_all()
            .build()
            .map_err(|e| Error::Invalid(format!("runtime: {e}")))?;
        let client = {
            let _g = rt.enter();
            default_client()
        };
        Ok(Core {
            rt,
            store: Arc::new(store),
            secrets: MemorySecrets::new(),
            client: Mutex::new(client),
            cfg: PipelineConfig::default(),
            session: Mutex::new(None),
            events: Mutex::new(None),
        })
    }

    pub fn store(&self) -> &Arc<Store> {
        &self.store
    }

    /// Executes a JSON command; never panics on bad input.
    pub fn call(&self, cmd_json: &str) -> String {
        let reply = match serde_json::from_str::<Value>(cmd_json) {
            Ok(v) => self.dispatch(&v),
            Err(e) => Err(Error::Invalid(format!("bad command json: {e}"))),
        };
        match reply {
            Ok(result) => json!({"ok": true, "result": result}).to_string(),
            Err(e) => json!({"ok": false, "error": e.to_string()}).to_string(),
        }
    }

    fn client(&self) -> reqwest::Client {
        self.client.lock().unwrap().clone()
    }

    fn session(&self) -> Result<VoiceSession> {
        self.session
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::Invalid("no voice session; call start_session".into()))
    }

    fn dispatch(&self, v: &Value) -> Result<Value> {
        let cmd = v
            .get("cmd")
            .and_then(|c| c.as_str())
            .ok_or_else(|| Error::Invalid("missing cmd".into()))?;
        let s = |k: &str| -> Result<String> {
            v.get(k)
                .and_then(|x| x.as_str())
                .map(str::to_string)
                .ok_or_else(|| Error::Invalid(format!("missing '{k}'")))
        };
        match cmd {
            "list_profiles" => Ok(serde_json::to_value(self.store.list_profiles()?)?),
            "get_profile" => Ok(serde_json::to_value(self.store.get_profile(&s("id")?)?)?),
            "active_profile" => Ok(serde_json::to_value(self.store.active_profile()?)?),
            "new_profile" => {
                let kind: BackendKind = s("backend_kind")?.parse()?;
                Ok(serde_json::to_value(Profile::new(v.get("name").and_then(|n| n.as_str()).unwrap_or(""), kind))?)
            }
            "upsert_profile" => {
                let p: Profile = serde_json::from_value(v.get("profile").cloned().unwrap_or(Value::Null))?;
                self.store.upsert_profile(&p)?;
                // Re-apply to the running session if it is the same profile.
                let running = self.session.lock().unwrap().clone();
                if let Some(sess) = running {
                    if sess.profile().id == p.id {
                        sess.switch_profile(p.clone(), &self.secrets, self.client())?;
                    }
                }
                Ok(serde_json::to_value(p)?)
            }
            "delete_profile" => Ok(json!(self.store.delete_profile(&s("id")?)?)),
            "set_active_profile" => {
                let id = s("id")?;
                self.store.set_active_profile(&id)?;
                let running = self.session.lock().unwrap().clone();
                if let Some(sess) = running {
                    let p = self.store.get_profile(&id)?.ok_or_else(|| Error::NotFound(id.clone()))?;
                    sess.switch_profile(p, &self.secrets, self.client())?;
                }
                Ok(json!(true))
            }
            "backend_kinds" => Ok(json!(BackendKind::ALL
                .iter()
                .map(|k| json!({"id": k.as_str(), "stateful": k.is_stateful(), "default_base_url": k.default_base_url()}))
                .collect::<Vec<_>>())),
            "set_secret" => {
                self.secrets.set(&s("key_ref")?, Secret::new(s("value")?));
                Ok(json!(true))
            }
            "remove_secret" => {
                self.secrets.remove(&s("key_ref")?);
                Ok(json!(true))
            }
            "start_session" => {
                let profile = match v.get("profile_id").and_then(|p| p.as_str()) {
                    Some(id) => self.store.get_profile(id)?.ok_or_else(|| Error::NotFound(format!("profile {id}")))?,
                    None => self.store.active_profile()?.ok_or_else(|| Error::NotFound("no profiles".into()))?,
                };
                if let Some(old) = self.session.lock().unwrap().take() {
                    old.stop();
                }
                let (sess, rx) =
                    VoiceSession::new(self.rt.handle().clone(), self.store.clone(), profile, &self.secrets, self.client(), self.cfg.clone())?;
                *self.events.lock().unwrap() = Some(Arc::new(rx));
                *self.session.lock().unwrap() = Some(sess);
                self.state_json()
            }
            "state" => self.state_json(),
            "start_listening" => Ok(json!(self.session()?.start_listening())),
            "end_of_speech" => {
                self.session()?.end_of_speech();
                Ok(json!(true))
            }
            "barge_in" => Ok(json!(self.session()?.barge_in())),
            "stop" => {
                self.session()?.stop();
                Ok(json!(true))
            }
            "set_hands_free" => {
                self.session()?.set_hands_free(v.get("on").and_then(|b| b.as_bool()).unwrap_or(false));
                Ok(json!(true))
            }
            "submit_transcript" => {
                self.session()?.submit_transcript(&s("text")?);
                Ok(json!(true))
            }
            "send_text" => {
                self.session()?.send_text(&s("text")?);
                Ok(json!(true))
            }
            "playback_idle" => {
                self.session()?.playback_idle();
                Ok(json!(true))
            }
            "new_chat" => {
                self.session()?.new_chat();
                Ok(json!(true))
            }
            "select_session" => {
                self.session()?.select_session(&s("id")?)?;
                Ok(json!(true))
            }
            "list_sessions" => {
                let pid = match v.get("profile_id").and_then(|p| p.as_str()) {
                    Some(p) => p.to_string(),
                    None => self.store.active_profile()?.map(|p| p.id).ok_or_else(|| Error::NotFound("no profiles".into()))?,
                };
                Ok(serde_json::to_value(self.store.list_sessions(&pid)?)?)
            }
            "messages" => {
                let limit = v.get("limit").and_then(|l| l.as_u64()).map(|l| l as usize);
                Ok(serde_json::to_value(self.store.messages(&s("session_id")?, limit)?)?)
            }
            "rename_session" => {
                self.store.rename_session(&s("id")?, &s("title")?)?;
                Ok(json!(true))
            }
            "delete_session" => Ok(json!(self.store.delete_session(&s("id")?)?)),
            "sync_sessions" => self.sync_sessions(),
            "network_changed" => {
                // Drop pooled connections bound to the old network.
                let fresh = {
                    let _g = self.rt.enter();
                    default_client()
                };
                *self.client.lock().unwrap() = fresh;
                let running = self.session.lock().unwrap().clone();
                if let Some(sess) = running {
                    sess.refresh_components(&self.secrets, self.client())?;
                }
                Ok(json!(true))
            }
            "sync_messages" => self.sync_messages(&s("session_id")?),
            other => Err(Error::Invalid(format!("unknown cmd '{other}'"))),
        }
    }

    fn state_json(&self) -> Result<Value> {
        let sess = self.session.lock().unwrap().clone();
        Ok(match sess {
            Some(s) => json!({
                "state": s.state(),
                "turn": s.turn(),
                "hands_free": s.hands_free(),
                "session_id": s.session_id(),
                "profile_id": s.profile().id,
            }),
            None => {
                json!({"state": "idle", "turn": 0, "hands_free": false, "session_id": null, "profile_id": null})
            }
        })
    }

    /// Stateful backends: pull the server's session list into the local cache.
    fn sync_sessions(&self) -> Result<Value> {
        let profile = self
            .store
            .active_profile()?
            .ok_or_else(|| Error::NotFound("no profiles".into()))?;
        if !profile.backend_kind.is_stateful() {
            return Ok(json!(0));
        }
        let backend = backend_for(&profile, &self.secrets, self.client())?;
        let remote = self.rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(20), backend.list_remote_sessions()).await
        });
        let remote = remote.map_err(|_| Error::Http("sync timed out".into()))??;
        for r in &remote {
            self.store
                .upsert_remote_session(&profile.id, &r.id, &r.title, r.updated_at_ms)?;
        }
        Ok(json!(remote.len()))
    }

    fn sync_messages(&self, session_id: &str) -> Result<Value> {
        let sess = self
            .store
            .get_session(session_id)?
            .ok_or_else(|| Error::NotFound(format!("session {session_id}")))?;
        let profile = self
            .store
            .get_profile(&sess.profile_id)?
            .ok_or_else(|| Error::NotFound("profile".into()))?;
        let Some(remote_id) = sess
            .remote_id
            .filter(|_| profile.backend_kind.is_stateful())
        else {
            return Ok(json!(0));
        };
        let backend = backend_for(&profile, &self.secrets, self.client())?;
        let msgs = self
            .rt
            .block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(20),
                    backend.fetch_remote_messages(&remote_id),
                )
                .await
            })
            .map_err(|_| Error::Http("sync timed out".into()))??;
        // Servers without a history API (OpenClaw HTTP) return nothing: keep the local cache.
        if !msgs.is_empty() {
            self.store.replace_messages(session_id, &msgs)?;
        }
        Ok(json!(msgs.len()))
    }

    /// Feeds microphone PCM to the active session.
    pub fn push_audio(&self, pcm: &[i16]) {
        if let Ok(s) = self.session() {
            s.push_audio(pcm);
        }
    }

    /// Next UI event as JSON, waiting up to `timeout_ms`.
    pub fn poll_event(&self, timeout_ms: u64) -> Option<String> {
        let rx = self.events.lock().unwrap().clone();
        match rx {
            Some(rx) => rx
                .recv_timeout(Duration::from_millis(timeout_ms))
                .and_then(|e| serde_json::to_string(&e).ok()),
            None => {
                std::thread::sleep(Duration::from_millis(timeout_ms.min(100)));
                None
            }
        }
    }

    /// Next audio chunk for the player, waiting up to `timeout_ms`.
    pub fn next_audio(&self, timeout_ms: u64) -> Option<AudioFrame> {
        let s = self.session().ok()?;
        let c = s.next_audio(Duration::from_millis(timeout_ms))?;
        let base = json!({"turn": c.turn, "seq": c.seq, "text": c.text});
        let (extra, data) = match c.payload {
            AudioPayload::Pcm16 {
                sample_rate,
                samples,
            } => {
                let mut d = Vec::with_capacity(samples.len() * 2);
                for x in samples {
                    d.extend_from_slice(&x.to_le_bytes());
                }
                (json!({"kind": "pcm16", "sample_rate": sample_rate}), d)
            }
            AudioPayload::Encoded { mime, bytes } => {
                (json!({"kind": "encoded", "mime": mime}), bytes)
            }
            AudioPayload::PlatformTts { text, voice_id } => (
                json!({"kind": "platform_tts", "speak": text, "voice_id": voice_id}),
                vec![],
            ),
        };
        let mut header = base;
        if let (Some(h), Some(e)) = (header.as_object_mut(), extra.as_object()) {
            h.extend(e.clone());
        }
        Some(AudioFrame {
            header: header.to_string(),
            data,
        })
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        if let Some(s) = self.session.lock().unwrap().take() {
            s.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(c: &Core, v: Value) -> Value {
        serde_json::from_str(&c.call(&v.to_string())).unwrap()
    }

    #[test]
    fn profile_commands() {
        let c = Core::open_in_memory().unwrap();
        let p = call(
            &c,
            json!({"cmd": "new_profile", "backend_kind": "hermes", "name": "Hermes home"}),
        );
        assert_eq!(p["ok"], true);
        let mut prof = p["result"].clone();
        prof["api_key_ref"] = json!("vc_hermes");
        assert_eq!(
            call(&c, json!({"cmd": "upsert_profile", "profile": prof}))["ok"],
            true
        );
        let list = call(&c, json!({"cmd": "list_profiles"}));
        assert_eq!(list["result"].as_array().unwrap().len(), 1);
        assert_eq!(
            call(&c, json!({"cmd": "active_profile"}))["result"]["name"],
            "Hermes home"
        );
        assert_eq!(
            call(&c, json!({"cmd": "backend_kinds"}))["result"]
                .as_array()
                .unwrap()
                .len(),
            5
        );
    }

    #[test]
    fn errors_are_json() {
        let c = Core::open_in_memory().unwrap();
        assert_eq!(call(&c, json!({"cmd": "nope"}))["ok"], false);
        let r: Value = serde_json::from_str(&c.call("not json")).unwrap();
        assert_eq!(r["ok"], false);
        assert!(call(&c, json!({"cmd": "start_listening"}))["error"]
            .as_str()
            .unwrap()
            .contains("start_session"));
        // Missing secret for a profile with a key ref.
        let mut p = call(
            &c,
            json!({"cmd": "new_profile", "backend_kind": "openai_compat"}),
        )["result"]
            .clone();
        p["name"] = json!("x");
        p["api_key_ref"] = json!("absent");
        call(&c, json!({"cmd": "upsert_profile", "profile": p}));
        let r = call(&c, json!({"cmd": "start_session"}));
        assert!(r["error"].as_str().unwrap().contains("absent"));
    }

    #[test]
    fn session_text_turn_with_platform_tts() {
        let c = Core::open_in_memory().unwrap();
        // Unreachable backend: the turn fails with an error event, but the plumbing works.
        let mut p = call(
            &c,
            json!({"cmd": "new_profile", "backend_kind": "openai_compat", "name": "dead"}),
        )["result"]
            .clone();
        p["base_url"] = json!("http://127.0.0.1:9");
        call(&c, json!({"cmd": "upsert_profile", "profile": p}));
        assert_eq!(
            call(&c, json!({"cmd": "start_session"}))["result"]["state"],
            "idle"
        );
        call(&c, json!({"cmd": "send_text", "text": "hello"}));
        let mut saw_error = false;
        for _ in 0..100 {
            if let Some(e) = c.poll_event(50) {
                if e.contains("\"type\":\"error\"") {
                    saw_error = true;
                    break;
                }
            }
        }
        assert!(saw_error);
        let sessions = call(&c, json!({"cmd": "list_sessions"}))["result"].clone();
        let sid = sessions[0]["id"].as_str().unwrap().to_string();
        let msgs = call(&c, json!({"cmd": "messages", "session_id": sid}))["result"].clone();
        assert_eq!(msgs[0]["content"], "hello");
        assert_eq!(call(&c, json!({"cmd": "state"}))["result"]["state"], "idle");
        assert_eq!(call(&c, json!({"cmd": "network_changed"}))["ok"], true);
        assert_eq!(
            call(&c, json!({"cmd": "state"}))["result"]["session_id"],
            json!(sid)
        );
    }
}
