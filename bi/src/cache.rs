//! Every paid answer, kept for 30 days by the exact request that bought it.
//!
//! A rerun of the same mandate asks the same questions, so it reads them all from here and spends
//! nothing. Only a successful answer is kept: an error is never cached, so the next run retries it.

use anyhow::{Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const TTL_DAYS: u64 = 30;

/// How many answers came from here and how many were bought, since the counters were last read.
static HITS: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);

/// `~/.vaulty/bi/cache/`, or `$BI_HOME/cache/` when a test points `BI_HOME` somewhere else.
pub fn dir() -> Result<PathBuf> {
    Ok(crate::run::home()?.join("cache"))
}

/// The key is a hash of everything that changes the answer: the method, the URL, the query in
/// sorted order, and a hash of the body. serde_json keeps object keys sorted, so a body built in a
/// different order still hashes the same.
pub fn key(method: &str, url: &str, query: &[(&str, String)], body: Option<&Value>) -> String {
    let mut sorted: Vec<String> = query.iter().map(|(name, value)| format!("{name}={value}")).collect();
    sorted.sort();
    let body_hash = body.map(|body| hex(&Sha256::digest(body.to_string().as_bytes()))).unwrap_or_default();
    let request = format!("{}\n{url}\n{}\n{body_hash}", method.to_uppercase(), sorted.join("&"));
    hex(&Sha256::digest(request.as_bytes()))
}

pub fn get(hash: &str) -> Option<Value> {
    let path = dir().ok()?.join(format!("{hash}.json"));
    let entry: Value = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
    let created = entry.get("created_unix")?.as_u64()?;
    let ttl = entry.get("ttl_days").and_then(Value::as_u64).unwrap_or(TTL_DAYS);
    if crate::run::unix_now() > created + ttl * 86_400 {
        return None;
    }
    HITS.fetch_add(1, Ordering::Relaxed);
    entry.get("payload").cloned()
}

/// Written to a temporary file and renamed into place, so a run killed mid-write never leaves a
/// half-written answer behind for the next run to trust.
pub fn set(hash: &str, payload: Value) -> Result<()> {
    CALLS.fetch_add(1, Ordering::Relaxed);
    let dir = dir()?;
    fs::create_dir_all(&dir).with_context(|| format!("Could not create {}", dir.display()))?;
    let entry = json!({
        "ttl_days": TTL_DAYS,
        "created_at": crate::run::now(),
        "created_unix": crate::run::unix_now(),
        "payload": payload,
    });
    let path = dir.join(format!("{hash}.json"));
    let temporary = dir.join(format!("{hash}.{}.tmp", std::process::id()));
    fs::write(&temporary, serde_json::to_vec(&entry)?)?;
    fs::rename(&temporary, &path).with_context(|| format!("Could not write {}", path.display()))?;
    Ok(())
}

/// The answer from the cache, or else from `fetch`, which is then cached.
pub fn through(hash: &str, fetch: impl FnOnce() -> Result<Value>) -> Result<Value> {
    if let Some(payload) = get(hash) {
        return Ok(payload);
    }
    let payload = fetch()?;
    set(hash, payload.clone())?;
    Ok(payload)
}

/// (answers read from the cache, answers bought) since the last time this was asked.
pub fn take_counts() -> (usize, usize) {
    (HITS.swap(0, Ordering::Relaxed), CALLS.swap(0, Ordering::Relaxed))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_ignores_query_order_but_not_values() {
        let one = key("get", "https://x/a", &[("b", "2".into()), ("a", "1".into())], None);
        let two = key("GET", "https://x/a", &[("a", "1".into()), ("b", "2".into())], None);
        let other = key("GET", "https://x/a", &[("a", "1".into()), ("b", "3".into())], None);
        assert_eq!(one, two);
        assert_ne!(one, other);
    }

    #[test]
    fn the_key_ignores_body_key_order() {
        let one: Value = serde_json::from_str(r#"{"q":"x","n":10}"#).unwrap();
        let two: Value = serde_json::from_str(r#"{"n":10,"q":"x"}"#).unwrap();
        assert_eq!(key("POST", "u", &[], Some(&one)), key("POST", "u", &[], Some(&two)));
        assert_ne!(key("POST", "u", &[], Some(&one)), key("POST", "u", &[], None));
    }
}
