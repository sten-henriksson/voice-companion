//! Secret handling. Profiles only store an `api_key_ref` (an Android Keystore alias);
//! the platform resolves the reference to the actual key at request time.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, RwLock};

/// A secret string whose `Debug`/`Display` never reveal the value.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Self {
        Secret(s.into())
    }
    /// Explicit access to the raw value; only call this when building a request.
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}
impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// Resolves an `api_key_ref` to a secret. On Android this is backed by the Keystore.
pub trait SecretResolver: Send + Sync {
    fn resolve(&self, key_ref: &str) -> Option<Secret>;
}

/// In-memory resolver; the Android shell pushes decrypted keys into it at session start.
#[derive(Default, Clone)]
pub struct MemorySecrets {
    inner: Arc<RwLock<HashMap<String, Secret>>>,
}

impl MemorySecrets {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn set(&self, key_ref: &str, value: Secret) {
        self.inner
            .write()
            .unwrap()
            .insert(key_ref.to_string(), value);
    }
    pub fn remove(&self, key_ref: &str) {
        self.inner.write().unwrap().remove(key_ref);
    }
}

impl SecretResolver for MemorySecrets {
    fn resolve(&self, key_ref: &str) -> Option<Secret> {
        self.inner.read().unwrap().get(key_ref).cloned()
    }
}

/// Removes query strings from any URLs inside `s` (e.g. `?key=...`).
pub fn redact_url_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    let mut in_query = false;
    while let Some(c) = chars.next() {
        if in_query {
            if c.is_whitespace() || c == ')' || c == '"' {
                in_query = false;
                out.push(c);
            }
            continue;
        }
        if c == '?' && out.contains("://") {
            in_query = true;
            out.push_str("?<redacted>");
            continue;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_debug_is_redacted() {
        let s = Secret::new("sk-very-secret");
        assert_eq!(format!("{s:?}"), "Secret(***)");
        assert_eq!(format!("{s}"), "***");
        assert_eq!(s.expose(), "sk-very-secret");
    }

    #[test]
    fn memory_resolver_roundtrip() {
        let m = MemorySecrets::new();
        assert!(m.resolve("a").is_none());
        m.set("a", Secret::new("x"));
        assert_eq!(m.resolve("a").unwrap().expose(), "x");
        m.remove("a");
        assert!(m.resolve("a").is_none());
    }

    #[test]
    fn url_query_redaction() {
        let r = redact_url_query("error sending request for url (https://h/v1?key=abc123) more");
        assert!(!r.contains("abc123"));
        assert!(r.contains("?<redacted>) more"));
    }
}
