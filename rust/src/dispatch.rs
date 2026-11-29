//! Dispatch, read-only (dispatch.issue, forecast.view): an issue as it came out, its place
//! among the others, how its sources last answered, and its forecast question as you've
//! answered it. Making issues up and asking questions are phase 4.

use anyhow::Result;
use chrono::{Duration, NaiveDate};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use crate::db::{self, t};
use crate::model::Time;
use crate::page::iso;

/// The places issues are made from: SourceStatus key → name, in dispatch.SECTIONS' order.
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
    NaiveDate::parse_from_str(edition, "%Y-%m-%d").ok().map(crate::situations::midnight)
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

// ---------- the forecast, as read ----------

fn reported() -> Duration {
    Duration::days(1)
}

struct Question {
    edition: String,
    state: String,
    slug: Option<String>,
    title: Option<String>,
    rule: Option<String>,
    source: Option<String>,
    subject: Option<String>,
    closes: Option<Time>,
    crowd: Option<f64>,
    volume: Option<f64>,
    news: Option<String>,
}

const QUESTION: &str = "SELECT edition, state, slug, title, rule, source, subject, closes, crowd, volume, news FROM questions";

fn question_row(r: &rusqlite::Row) -> rusqlite::Result<Question> {
    Ok(Question {
        edition: r.get(0)?,
        state: r.get(1)?,
        slug: r.get(2)?,
        title: r.get(3)?,
        rule: r.get(4)?,
        source: r.get(5)?,
        subject: r.get(6)?,
        closes: db::opt_time(r.get(7)?),
        crowd: r.get(8)?,
        volume: r.get(9)?,
        news: r.get(10)?,
    })
}

fn brier(chance: f64, state: &str) -> f64 {
    (chance - if state == "yes" { 1.0 } else { 0.0 }).powf(2.0)
}

fn question_json(q: &Question, guess: Option<(i64, f64)>, now: Time) -> Value {
    let live = q.state == "open" && q.closes.is_some_and(|c| now < c);
    let mut out = json!({
        "edition": q.edition,
        "state": if q.state == "open" && !live { "closed" } else { q.state.as_str() },
        "title": q.title, "rule": q.rule, "source": q.source, "subject": q.subject,
        "closes": iso(q.closes), "volume": q.volume,
        "news": q.news.as_deref().and_then(|n| serde_json::from_str::<Value>(n).ok()).filter(|v| !v.is_null()).unwrap_or(json!([])),
        "link": format!("https://polymarket.com/event/{}", q.slug.as_deref().unwrap_or("None")),
        "yours": guess.map(|g| g.0),
    });
    let o = out.as_object_mut().unwrap();
    if guess.is_some() || !live {
        let crowd = guess.map(|g| g.1).or(q.crowd).unwrap_or(0.0);
        o.insert("crowd".into(), json!((crowd * 100.0).round_ties_even() as i64));
    }
    if let Some((chance, crowd)) = guess
        && (q.state == "yes" || q.state == "no")
    {
        o.insert(
            "score".into(),
            json!({"yours": crate::py::round(brier(chance as f64 / 100.0, &q.state), 3),
                   "crowd": crate::py::round(brier(crowd, &q.state), 3)}),
        );
    }
    out
}

/// An issue's forecast: its question and the results it reports. None until it's out.
pub fn view(conn: &Connection, edition: Option<&str>, user: &str, now: Time) -> Result<Value> {
    let Some(edition) = edition else { return Ok(Value::Null) };
    let Some(out_at) = out(edition) else { return Ok(Value::Null) };
    if out_at > now {
        return Ok(Value::Null);
    }
    let q: Option<Question> = conn.query_row(&format!("{QUESTION} WHERE edition = ?"), [edition], question_row).optional()?;
    let mut stmt = conn.prepare("SELECT edition, chance, crowd FROM guesses WHERE user = ?")?;
    let guesses: std::collections::HashMap<String, (i64, f64)> =
        stmt.query_map([user], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect::<rusqlite::Result<_>>()?;
    let mut stmt = conn.prepare(&format!("{QUESTION} WHERE edition < ? AND settled >= ? AND settled < ? ORDER BY edition DESC"))?;
    let report: Vec<Question> =
        stmt.query_map(params![edition, t(out_at - reported()), t(out_at)], question_row)?.collect::<rusqlite::Result<_>>()?;
    let issue_exists: bool = conn.query_row("SELECT count(*) FROM issues WHERE edition = ?", [edition], |r| r.get::<_, i64>(0))? > 0;
    let pending = edition == latest(now) && issue_exists && q.is_none();
    Ok(json!({
        "question": q.as_ref().filter(|q| q.state != "none").map(|q| question_json(q, guesses.get(&q.edition).copied(), now)),
        "asked": q.is_some(),
        "pending": pending,
        "results": report.iter().map(|p| question_json(p, guesses.get(&p.edition).copied(), now)).collect::<Vec<_>>(),
    }))
}
