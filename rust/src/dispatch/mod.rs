//! Dispatch: the daily issue, out each morning at 8 in Hong Kong, made up of
//! its sections when it comes out (publish) and shown unchanged from then on; today's and
//! the six before it are kept. Its question is the forecast's (dispatch/forecast/).

pub mod forecast;
pub mod papers;
pub mod sections;

use anyhow::Result;
use chrono::{Duration, NaiveDate};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use crate::engine::model::Time;
use crate::server::page::iso;
use crate::support::db;
use crate::support::db::t;

/// The places issues are made from: SourceStatus key → name, in the order of the page.
const SOURCES: &[(&str, &str)] = &[
    ("papers:nature", "Nature"),
    ("papers:science", "Science"),
    ("papers:neuron", "Neuron"),
    ("papers:currentbiology", "Current Biology"),
    ("papers:pnas", "PNAS"),
    ("papers:plosbiology", "PLOS Biology"),
    ("print:cma", "the Cleveland Museum of Art"),
    ("bird:wiki", "Wikipedia"),
    ("dates:climbing", "the climbing calendar"),
    ("dates:ufc", "the UFC’s schedule"),
];

/// When an issue comes out: its day at midnight UTC (8am in Hong Kong).
pub fn out(edition: &str) -> Option<Time> {
    NaiveDate::parse_from_str(edition, "%Y-%m-%d").ok().map(crate::engine::situations::midnight)
}

/// The issue out by `now`.
pub fn latest(now: Time) -> String {
    db::date(now.date_naive())
}

fn sources(conn: &Connection) -> Result<Map<String, Value>> {
    let mut answered: Option<Time> = None;
    let mut failing = vec![];
    for (key, name) in SOURCES {
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row("SELECT last_ok, error FROM source_status WHERE \"key\" = ?", [key], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if let Some((ok, error)) = row {
            if let Some(ok) = db::opt_time(ok) {
                answered = Some(answered.map_or(ok, |a| a.max(ok)));
            }
            if error.is_some_and(|e| !e.is_empty()) {
                failing.push(*name);
            }
        }
    }
    let mut m = Map::new();
    m.insert("sources".into(), json!({"total": SOURCES.len(), "failing": failing}));
    m.insert("fetched".into(), iso(answered));
    Ok(m)
}

/// One issue, as it came out (the newest by default), and its place among the others.
pub fn issue(conn: &Connection, which: Option<&str>) -> Result<Map<String, Value>> {
    let mut stmt = conn.prepare("SELECT edition FROM issues ORDER BY edition")?;
    let editions: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let which = match which {
        Some(w) if editions.iter().any(|e| e == w) => Some(w.to_string()),
        _ => editions.last().cloned(),
    };
    let mut base = Map::new();
    base.insert("editions".into(), json!(editions));
    base.extend(sources(conn)?);
    let Some(which) = which else {
        base.insert("edition".into(), Value::Null);
        base.insert("sections".into(), json!({}));
        return Ok(base);
    };
    let (out_at, sections): (String, String) =
        conn.query_row("SELECT out, sections FROM issues WHERE edition = ?", [&which], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let out_at = db::parse_time(&out_at).unwrap_or_else(db::now_utc);
    let at = editions.iter().position(|e| *e == which).unwrap();
    base.insert(
        "edition".into(),
        json!({
            "id": which,
            "number": chrono::Datelike::ordinal(&out_at.date_naive()),
            "out": iso(Some(out_at)),
            "prev": if at > 0 { Some(&editions[at - 1]) } else { None },
            "next": editions.get(at + 1),
        }),
    );
    base.insert("sections".into(), serde_json::from_str(&sections).unwrap_or(json!({})));
    Ok(base)
}

/// Make up today's issue, if it isn't yet, and drop those older than a week; returns its
/// edition when it was made. The front page waits for the journals to have answered since
/// the issue came out; any other section that doesn't answer is missed this once.
pub fn publish(conn: &Connection, now: Time) -> Result<Option<String>> {
    let edition = latest(now);
    let made: i64 = conn.query_row("SELECT count(*) FROM issues WHERE edition = ?", [&edition], |r| r.get(0))?;
    if made > 0 {
        return Ok(None);
    }
    let at = out(&edition).unwrap();
    if !crate::dispatch::papers::read_since(conn, at)? {
        crate::dispatch::papers::fetch(conn, now)?;
        if !crate::dispatch::papers::read_since(conn, at)? {
            return Ok(None);
        }
    }
    let day = now.date_naive();
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM issues WHERE issues.edition < ?", [db::date(day - Duration::days(6))])?;
    let mut report = vec![];
    let mut sections = Map::new();
    sections.insert("papers".into(), crate::dispatch::papers::take(&tx, &edition, day)?);
    let taken = [
        ("print", crate::dispatch::sections::print(&tx, &edition, &mut report)?),
        ("poem", crate::dispatch::sections::poem(&tx, &edition)?),
        ("bird", crate::dispatch::sections::bird(&tx, &edition, &mut report)?),
        ("dates", Some(crate::dispatch::sections::dates(day, &mut report)?)),
    ];
    for (name, v) in taken {
        if let Some(v) = v {
            sections.insert(name.into(), v);
        }
    }
    tx.execute(
        "INSERT INTO issues (edition, out, sections) VALUES (?, ?, ?)",
        params![edition, t(at), db::json_text(&Value::Object(sections))],
    )?;
    tx.commit()?;
    db::record(conn, &report, now)?;
    Ok(Some(edition))
}
