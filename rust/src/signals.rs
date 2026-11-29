//! What disaster monitors see (signals.py): the page's part, reading what's stored.
//! Fetching GDACS and USGS is phase 3.

use std::sync::LazyLock;

use anyhow::Result;
use chrono::Duration;
use regex::Regex;
use rusqlite::{Connection, params};

use crate::db::{self, t};
use crate::model::Time;

pub struct Signal {
    pub id: String,
    pub source: String,
    pub kind: String,
    pub level: String,
    pub title: String,
    pub place: Option<String>,
    pub iso: Option<String>,
    pub lat: f64,
    pub lon: f64,
    pub magnitude: Option<f64>,
    pub started: Time,
    pub ended: Time,
    pub url: Option<String>,
}

fn shown_span() -> Duration {
    Duration::hours(48)
}

/// The signals to show: happening, or ended within SHOWN; red first, then newest.
pub fn current(conn: &Connection, now: Time) -> Result<Vec<Signal>> {
    let mut stmt = conn.prepare(
        "SELECT id, source, kind, level, title, place, iso, lat, lon, magnitude, started, ended, url FROM signals \
         WHERE signals.ended >= ? AND signals.started <= ?",
    )?;
    let mut rows: Vec<Signal> = stmt
        .query_map(params![t(now - shown_span()), t(now)], |r| {
            Ok(Signal {
                id: r.get(0)?,
                source: r.get(1)?,
                kind: r.get(2)?,
                level: r.get(3)?,
                title: r.get(4)?,
                place: r.get(5)?,
                iso: r.get(6)?,
                lat: r.get(7)?,
                lon: r.get(8)?,
                magnitude: r.get(9)?,
                started: db::opt_time(r.get(10)?).unwrap_or(now),
                ended: db::opt_time(r.get(11)?).unwrap_or(now),
                url: r.get(12)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    rows.sort_by(|a, b| (a.level != "red").cmp(&(b.level != "red")).then(b.started.cmp(&a.started)));
    Ok(rows)
}

static WORDS: LazyLock<[(&str, Regex); 4]> = LazyLock::new(|| {
    [
        ("EQ", Regex::new(r"(?i)earthquake|quake|tremor|tsunami").unwrap()),
        ("TC", Regex::new(r"(?i)cyclone|typhoon|hurricane|storm").unwrap()),
        ("VO", Regex::new(r"(?i)eruption|volcano|erupt").unwrap()),
        ("FL", Regex::new(r"(?i)flood").unwrap()),
    ]
});

/// A story is about this signal: it names its kind.
pub fn about(signal: &Signal, text: &str) -> bool {
    WORDS.iter().find(|(k, _)| *k == signal.kind).is_some_and(|(_, r)| r.is_match(text))
}
