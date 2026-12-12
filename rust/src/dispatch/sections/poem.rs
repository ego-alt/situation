//! The poem: a traditional poem or a passage from 古文觀止 with its dictionary notes,
//! from data/poems.json and data/passages.json, each run once before any runs again.

use std::sync::LazyLock;

use anyhow::Result;
use rusqlite::Connection;
use serde_json::Value;

use crate::support::failure::s;

use super::first;

static POEMS: LazyLock<indexmap::IndexMap<String, Value>> = LazyLock::new(|| {
    let mut by = indexmap::IndexMap::new();
    for file in ["poems.json", "passages.json"] {
        let text = std::fs::read_to_string(crate::support::paths::root().join("data").join(file)).unwrap_or_else(|_| "[]".into());
        for p in serde_json::from_str::<Vec<Value>>(&text).unwrap_or_default() {
            let first = p["lines"].get(0).and_then(Value::as_str).unwrap_or("");
            by.insert(format!("{}:{}:{}:{first}", s(&p, "book"), s(&p, "author"), s(&p, "title")), p);
        }
    }
    by
});

pub fn poem(conn: &Connection, edition: &str) -> Result<Option<Value>> {
    let keys: Vec<String> = POEMS.keys().cloned().collect();
    first(conn, "poem", &keys, edition, 1, |k| Ok(POEMS.get(k).cloned()))
}
