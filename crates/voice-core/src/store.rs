//! Local SQLite store: profiles, sessions and messages (offline chat history).

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::profile::Profile;
use crate::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
    pub fn parse(s: &str) -> Result<Role> {
        match s {
            "system" => Ok(Role::System),
            "user" => Ok(Role::User),
            "assistant" => Ok(Role::Assistant),
            o => Err(Error::Invalid(format!("unknown role {o}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub profile_id: String,
    /// Server-side session id for stateful backends (OpenClaw session key / Hermes session id).
    pub remote_id: Option<String>,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub session_id: String,
    pub role: Role,
    pub content: String,
    pub created_at: i64,
    /// Set when the reply was cut short by barge-in.
    pub interrupted: bool,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

const SCHEMA: &str = r#"
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    data TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    remote_id TEXT,
    title TEXT NOT NULL DEFAULT '',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS sessions_remote ON sessions(profile_id, remote_id) WHERE remote_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS sessions_profile ON sessions(profile_id, updated_at DESC);
CREATE TABLE IF NOT EXISTS messages (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    interrupted INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS messages_session ON messages(session_id, seq);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

/// Thread-safe SQLite store.
pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    pub fn open(path: impl AsRef<Path>) -> Result<Store> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Store> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Store> {
        conn.execute_batch(SCHEMA)?;
        Ok(Store {
            conn: Mutex::new(conn),
        })
    }

    // ---------------------------------------------------------------- profiles

    pub fn upsert_profile(&self, p: &Profile) -> Result<()> {
        p.validate()?;
        let data = serde_json::to_string(p)?;
        let c = self.conn.lock().unwrap();
        let pos: i64 = c.query_row(
            "SELECT COALESCE(MAX(position)+1,0) FROM profiles",
            [],
            |r| r.get(0),
        )?;
        c.execute(
            "INSERT INTO profiles(id,name,data,position,updated_at) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(id) DO UPDATE SET name=excluded.name, data=excluded.data, updated_at=excluded.updated_at",
            params![p.id, p.name, data, pos, now_ms()],
        )?;
        Ok(())
    }

    pub fn get_profile(&self, id: &str) -> Result<Option<Profile>> {
        let c = self.conn.lock().unwrap();
        let data: Option<String> = c
            .query_row("SELECT data FROM profiles WHERE id=?1", [id], |r| r.get(0))
            .optional()?;
        data.map(|d| serde_json::from_str(&d).map_err(Error::from))
            .transpose()
    }

    pub fn list_profiles(&self) -> Result<Vec<Profile>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare("SELECT data FROM profiles ORDER BY position, name")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for d in rows {
            out.push(serde_json::from_str(&d?)?);
        }
        Ok(out)
    }

    /// Deletes a profile and (via cascade) all its sessions and messages.
    pub fn delete_profile(&self, id: &str) -> Result<bool> {
        let c = self.conn.lock().unwrap();
        let n = c.execute("DELETE FROM profiles WHERE id=?1", [id])?;
        c.execute(
            "DELETE FROM settings WHERE key='active_profile' AND value=?1",
            [id],
        )?;
        Ok(n > 0)
    }

    pub fn set_active_profile(&self, id: &str) -> Result<()> {
        if self.get_profile(id)?.is_none() {
            return Err(Error::NotFound(format!("profile {id}")));
        }
        self.set_setting("active_profile", id)
    }

    pub fn active_profile(&self) -> Result<Option<Profile>> {
        match self.get_setting("active_profile")? {
            Some(id) => self.get_profile(&id),
            None => Ok(self.list_profiles()?.into_iter().next()),
        }
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    // ---------------------------------------------------------------- sessions

    pub fn create_session(
        &self,
        profile_id: &str,
        title: &str,
        remote_id: Option<&str>,
    ) -> Result<Session> {
        let now = now_ms();
        let s = Session {
            id: uuid::Uuid::new_v4().to_string(),
            profile_id: profile_id.to_string(),
            remote_id: remote_id.map(str::to_string),
            title: title.to_string(),
            created_at: now,
            updated_at: now,
        };
        self.conn.lock().unwrap().execute(
            "INSERT INTO sessions(id,profile_id,remote_id,title,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6)",
            params![s.id, s.profile_id, s.remote_id, s.title, s.created_at, s.updated_at],
        )?;
        Ok(s)
    }

    /// Inserts or updates a cached server session (stateful backends). Returns the local session.
    pub fn upsert_remote_session(
        &self,
        profile_id: &str,
        remote_id: &str,
        title: &str,
        updated_at: i64,
    ) -> Result<Session> {
        if let Some(mut s) = self.find_session_by_remote(profile_id, remote_id)? {
            let c = self.conn.lock().unwrap();
            let title = if title.is_empty() {
                s.title.clone()
            } else {
                title.to_string()
            };
            let updated = updated_at.max(s.updated_at);
            c.execute(
                "UPDATE sessions SET title=?2, updated_at=?3 WHERE id=?1",
                params![s.id, title, updated],
            )?;
            s.title = title;
            s.updated_at = updated;
            return Ok(s);
        }
        let s = self.create_session(profile_id, title, Some(remote_id))?;
        if updated_at > 0 {
            self.conn.lock().unwrap().execute(
                "UPDATE sessions SET created_at=?2, updated_at=?2 WHERE id=?1",
                params![s.id, updated_at],
            )?;
            return Ok(Session {
                created_at: updated_at,
                updated_at,
                ..s
            });
        }
        Ok(s)
    }

    pub fn find_session_by_remote(
        &self,
        profile_id: &str,
        remote_id: &str,
    ) -> Result<Option<Session>> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            "SELECT id,profile_id,remote_id,title,created_at,updated_at FROM sessions WHERE profile_id=?1 AND remote_id=?2",
            params![profile_id, remote_id],
            row_to_session,
        )
        .optional()?)
    }

    pub fn set_session_remote_id(&self, session_id: &str, remote_id: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "UPDATE sessions SET remote_id=?2 WHERE id=?1",
            params![session_id, remote_id],
        )?;
        Ok(())
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            "SELECT id,profile_id,remote_id,title,created_at,updated_at FROM sessions WHERE id=?1",
            [id],
            row_to_session,
        )
        .optional()?)
    }

    /// Sessions of a profile, most recently used first.
    pub fn list_sessions(&self, profile_id: &str) -> Result<Vec<Session>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT id,profile_id,remote_id,title,created_at,updated_at FROM sessions WHERE profile_id=?1 ORDER BY updated_at DESC, created_at DESC",
        )?;
        let rows = st.query_map([profile_id], row_to_session)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn rename_session(&self, id: &str, title: &str) -> Result<()> {
        let n = self.conn.lock().unwrap().execute(
            "UPDATE sessions SET title=?2 WHERE id=?1",
            params![id, title],
        )?;
        if n == 0 {
            return Err(Error::NotFound(format!("session {id}")));
        }
        Ok(())
    }

    pub fn delete_session(&self, id: &str) -> Result<bool> {
        Ok(self
            .conn
            .lock()
            .unwrap()
            .execute("DELETE FROM sessions WHERE id=?1", [id])?
            > 0)
    }

    // ---------------------------------------------------------------- messages

    pub fn append_message(
        &self,
        session_id: &str,
        role: Role,
        content: &str,
        interrupted: bool,
    ) -> Result<Message> {
        let m = Message {
            id: uuid::Uuid::new_v4().to_string(),
            session_id: session_id.to_string(),
            role,
            content: content.to_string(),
            created_at: now_ms(),
            interrupted,
        };
        let mut c = self.conn.lock().unwrap();
        let tx = c.transaction()?;
        let n = tx.execute(
            "UPDATE sessions SET updated_at=?2 WHERE id=?1",
            params![session_id, m.created_at],
        )?;
        if n == 0 {
            return Err(Error::NotFound(format!("session {session_id}")));
        }
        tx.execute(
            "INSERT INTO messages(id,session_id,role,content,created_at,interrupted) VALUES(?1,?2,?3,?4,?5,?6)",
            params![m.id, m.session_id, m.role.as_str(), m.content, m.created_at, m.interrupted],
        )?;
        // Auto-title an untitled session from its first user message.
        if role == Role::User {
            let title: String = content.chars().take(48).collect();
            tx.execute(
                "UPDATE sessions SET title=?2 WHERE id=?1 AND title=''",
                params![session_id, title.trim()],
            )?;
        }
        tx.commit()?;
        Ok(m)
    }

    /// Replaces the cached messages of a session (used when syncing from a stateful server).
    pub fn replace_messages(&self, session_id: &str, msgs: &[(Role, String, i64)]) -> Result<()> {
        let mut c = self.conn.lock().unwrap();
        let tx = c.transaction()?;
        tx.execute("DELETE FROM messages WHERE session_id=?1", [session_id])?;
        for (role, content, ts) in msgs {
            tx.execute(
                "INSERT INTO messages(id,session_id,role,content,created_at,interrupted) VALUES(?1,?2,?3,?4,?5,0)",
                params![uuid::Uuid::new_v4().to_string(), session_id, role.as_str(), content, ts],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Messages of a session in chronological order. `limit` keeps the newest N.
    pub fn messages(&self, session_id: &str, limit: Option<usize>) -> Result<Vec<Message>> {
        let c = self.conn.lock().unwrap();
        let lim = limit.map(|l| l as i64).unwrap_or(-1);
        let mut st = c.prepare(
            "SELECT id,session_id,role,content,created_at,interrupted FROM
               (SELECT * FROM messages WHERE session_id=?1 ORDER BY seq DESC LIMIT ?2) ORDER BY seq ASC",
        )?;
        let rows = st.query_map(params![session_id, lim], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, session_id, role, content, created_at, interrupted) = row?;
            out.push(Message {
                id,
                session_id,
                role: Role::parse(&role)?,
                content,
                created_at,
                interrupted,
            });
        }
        Ok(out)
    }

    pub fn search_messages(&self, profile_id: &str, needle: &str) -> Result<Vec<Message>> {
        let c = self.conn.lock().unwrap();
        let pat = format!(
            "%{}%",
            needle
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let mut st = c.prepare(
            "SELECT m.id,m.session_id,m.role,m.content,m.created_at,m.interrupted FROM messages m
             JOIN sessions s ON s.id=m.session_id WHERE s.profile_id=?1 AND m.content LIKE ?2 ESCAPE '\\' ORDER BY m.seq",
        )?;
        let rows = st.query_map(params![profile_id, pat], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, bool>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, session_id, role, content, created_at, interrupted) = row?;
            out.push(Message {
                id,
                session_id,
                role: Role::parse(&role)?,
                content,
                created_at,
                interrupted,
            });
        }
        Ok(out)
    }
}

fn row_to_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get(0)?,
        profile_id: r.get(1)?,
        remote_id: r.get(2)?,
        title: r.get(3)?,
        created_at: r.get(4)?,
        updated_at: r.get(5)?,
    })
}
