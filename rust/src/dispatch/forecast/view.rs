//! An issue's forecast as the page shows it: the question, your chance and the crowd's, and
//! the scores of the ones settled since.

use std::collections::HashSet;
use std::sync::LazyLock;
use anyhow::Result;
use chrono::Duration;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use crate::support::db::{self, t};
use crate::dispatch::{latest, out};
use crate::support::http;
use crate::support::failure::{Failure, Fields, bad, float_or_zero, s, text, truthy};
use crate::engine::model::Time;
use crate::server::page::iso;
use crate::support::random::Random;
use crate::sources::outlets::by_key;
use crate::engine::text::{Terms, cosine, tfidf, tokens};
use crate::sources::endpoints::{POLYMARKET_EVENTS, POLYMARKET_MARKET};
use super::polymarket::yes;

// ---------- the forecast, as read ----------

pub(super) fn reported() -> Duration {
    Duration::days(1)
}

pub(super) struct Question {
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
        "link": q.slug.as_deref().map(|slug| format!("https://polymarket.com/event/{slug}")),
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
            json!({"yours": crate::support::common::round(brier(chance as f64 / 100.0, &q.state), 3),
                   "crowd": crate::support::common::round(brier(crowd, &q.state), 3)}),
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
