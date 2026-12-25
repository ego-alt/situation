//! Wikipedia's "In the news": the items a fetch read.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;

use crate::engine::model::Time;
use crate::support::db;
use crate::support::db::t;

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
