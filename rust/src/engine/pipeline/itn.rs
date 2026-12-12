//! Wikipedia's "In the news": the items a fetch read, kept with when each was first seen.

use std::collections::HashMap;

use anyhow::Result;
use chrono::Duration;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;

use crate::engine::model::Time;
use crate::support::db;
use crate::support::db::t;

pub(super) fn itn_fresh() -> Duration {
    Duration::hours(24)
}

pub struct Itn {
    pub items: Vec<String>,
    pub ongoing: Vec<String>,
}

pub fn latest_itn(conn: &Connection) -> Result<Itn> {
    let row: Option<(String, String)> = conn
        .query_row("SELECT items, ongoing FROM itn_snapshots ORDER BY fetched DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let strings = |s: &str| -> Vec<String> { serde_json::from_str(s).unwrap_or_default() };
    Ok(match row {
        Some((items, ongoing)) => Itn { items: strings(&items), ongoing: strings(&ongoing) },
        None => Itn { items: vec![], ongoing: vec![] },
    })
}

/// When each "In the news" item first appeared.
pub(super) fn itn_first_seen(conn: &Connection) -> Result<HashMap<String, Time>> {
    let mut stmt = conn.prepare("SELECT items, fetched FROM itn_snapshots ORDER BY fetched")?;
    let mut seen = HashMap::new();
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))? {
        let (items, fetched) = row?;
        let Some(at) = db::opt_time(fetched) else { continue };
        for item in serde_json::from_str::<Vec<String>>(&items).unwrap_or_default() {
            seen.entry(item).or_insert(at);
        }
    }
    Ok(seen)
}

/// Keep a copy of "In the news" when it changes.
pub fn save_itn(conn: &Connection, itn: &Itn, now: Time) -> Result<()> {
    if itn.items.is_empty() {
        return Ok(());
    }
    let last = latest_itn(conn)?;
    if last.items != itn.items || last.ongoing != itn.ongoing {
        conn.execute(
            "INSERT INTO itn_snapshots (fetched, items, ongoing) VALUES (?, ?, ?)",
            params![t(now), db::json_text(&json!(itn.items)), db::json_text(&json!(itn.ongoing))],
        )?;
    }
    Ok(())
}
