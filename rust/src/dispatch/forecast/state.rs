//! The question's life and its only writers: asked, open, closed, settled (or void), and your answer.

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
use super::{STEP, window};
use super::choose::{choose, eligible};
use super::coverage::coverage;
use super::polymarket::{candidates, outcome, read_market, yes};

// ---------- the only writers ----------

fn moves(from: &str) -> &'static [&'static str] {
    match from {
        "open" => &["closed", "yes", "no", "void"],
        "closed" => &["yes", "no", "void"],
        _ => &[],
    }
}

pub(super) fn move_to(conn: &Connection, edition: &str, from: &str, state: &str, now: Time) -> Result<()> {
    if !moves(from).contains(&state) {
        return Err(bad(format!("a question can't go from {from} to {state}")).into());
    }
    conn.execute("UPDATE questions SET state = ? WHERE edition = ?", params![state, edition])?;
    if moves(state).is_empty() {
        conn.execute("UPDATE questions SET settled = ? WHERE edition = ?", params![t(now), edition])?;
    }
    Ok(())
}

/// Choose an issue's question, once. With nothing eligible it's 'none', and stays so.
pub(super) fn ask(conn: &Connection, edition: &str, now: Time, rng: &mut Random) -> Result<()> {
    let exists: bool = conn.query_row("SELECT count(*) FROM questions WHERE edition = ?", [edition], |r| r.get::<_, i64>(0))? > 0;
    if exists {
        return Ok(());
    }
    let (start, end) = window(edition).ok_or_else(|| bad(edition.to_string()))?;
    let mut stmt = conn.prepare("SELECT questions.event FROM questions")?;
    let asked: HashSet<String> = stmt.query_map([], |r| r.get::<_, Option<String>>(0))?.filter_map(|e| e.ok().flatten()).filter(|e| !e.is_empty()).collect();
    let pick = choose(candidates(start, end)?, &asked, rng);
    match pick {
        None => {
            conn.execute("INSERT INTO questions (edition, state, asked) VALUES (?, 'none', ?)", params![edition, t(now)])?;
        }
        Some(p) => {
            let news = coverage(conn, &p.question, start, 3)?;
            conn.execute(
                "INSERT INTO questions (edition, state, asked, market, event, slug, title, rule, source, subject, closes, crowd, volume, news) \
                 VALUES (?, 'open', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![edition, t(now), p.market, p.event, p.slug, p.title, p.rule, p.source, p.subject, p.closes.map(t), p.crowd,
                        p.volume, db::json_text(&news)],
            )?;
        }
    }
    Ok(())
}

/// Check each open or closed question with Polymarket.
pub(super) fn settle(conn: &Connection, now: Time) -> Result<usize> {
    let mut stmt = conn.prepare("SELECT edition, state, market, closes FROM questions WHERE questions.state IN (?, ?)")?;
    let open: Vec<(String, String, Option<String>, Option<String>)> =
        stmt.query_map(["open", "closed"], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut changed = 0;
    for (edition, state, market, closes) in open {
        let Some(market) = market else { continue };
        let m = read_market(&market)?;
        let closes = db::opt_time(closes);
        let to = match outcome(&m)? {
            Some(o) => Some(o),
            None if state == "open" && (m.get("closed").is_some_and(truthy) || closes.is_some_and(|c| now >= c)) => Some("closed"),
            None => None,
        };
        if let Some(to) = to {
            move_to(conn, &edition, &state, to, now)?;
            changed += 1;
        }
    }
    Ok(changed)
}

/// Save your chance of Yes, with the crowd's at this moment. Allowed while it's open.
pub fn answer(conn: &Connection, edition: &str, user: &str, chance: i64, now: Time) -> Result<(), Answer> {
    let q: Option<(String, Option<String>, Option<String>)> = conn
        .query_row("SELECT state, market, closes FROM questions WHERE edition = ?", [edition], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(|e| Answer::Unreachable(e.into()))?;
    let Some((state, market, closes)) = q else { return Err(Answer::Refused("This question has closed.".into())) };
    if !(state == "open" && db::opt_time(closes).is_some_and(|c| now < c)) {
        return Err(Answer::Refused("This question has closed.".into()));
    }
    if !(0..=100).contains(&chance) || chance % STEP != 0 {
        return Err(Answer::Refused(format!("A chance is 0 to 100, in steps of {STEP}.")));
    }
    let Some(market) = market else { return Err(Answer::Refused("This question has closed.".into())) };
    let m = read_market(&market).map_err(|e| Answer::Unreachable(e.into()))?;
    let crowd = match yes(&m) {
        Ok(Some(c)) if !m.get("closed").is_some_and(truthy) => c,
        Ok(_) => return Err(Answer::Refused("This question has closed.".into())),
        Err(e) => return Err(Answer::Unreachable(e.into())),
    };
    conn.execute(
        "INSERT INTO guesses (edition, user, chance, crowd, at) VALUES (?, ?, ?, ?, ?) \
         ON CONFLICT(edition, user) DO UPDATE SET chance = excluded.chance, crowd = excluded.crowd, at = excluded.at",
        params![edition, user, chance, crowd, t(now)],
    )
    .map_err(|e| Answer::Unreachable(e.into()))?;
    Ok(())
}

/// Why an answer wasn't saved: a 400 with its reason, or Polymarket (or the database) not answering.
pub enum Answer {
    Refused(String),
    Unreachable(anyhow::Error),
}
