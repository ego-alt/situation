//! The forecast: one question about the world in each issue of Dispatch, from
//! Polymarket (only read: nothing is traded). Chosen as the issue comes out, checked hourly for
//! a result, answered on the page; scores are worked out from the questions and your guesses.
//!
//! A question's state moves only along MOVES, in `move_to`: none is final; open becomes
//! closed when trading stops; open or closed becomes yes, no or void when Polymarket settles it.

mod choose;
mod coverage;
mod polymarket;
mod state;
mod view;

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
pub use state::{Answer, answer};
pub use view::view;
use state::{ask, settle};
use view::Question;

pub const STEP: i64 = 5;

fn every() -> Duration {
    Duration::hours(1)
}

fn to_answer() -> Duration {
    Duration::days(1)
}

fn ahead() -> Duration {
    Duration::days(7)
}

/// From when an issue comes out until AHEAD of it: its question closes in here.
fn window(edition: &str) -> Option<(Time, Time)> {
    let start = out(edition)?;
    Some((start, start + ahead()))
}

// ---------- the job ----------

/// Whether an issue's question can still be asked: it's today's, it's out, and it hasn't been.
pub fn askable(conn: &Connection, edition: &str, now: Time) -> Result<bool> {
    let count = |sql: &str| -> Result<i64> { Ok(conn.query_row(sql, [edition], |r| r.get(0))?) };
    Ok(edition == latest(now) && count("SELECT count(*) FROM issues WHERE edition = ?")? > 0
        && count("SELECT count(*) FROM questions WHERE edition = ?")? == 0)
}

pub fn due(conn: &Connection, now: Time) -> Result<bool> {
    if askable(conn, &latest(now), now)? {
        return Ok(true);
    }
    let last: Option<Option<String>> =
        conn.query_row("SELECT last_try FROM source_status WHERE \"key\" = 'forecast'", [], |r| r.get(0)).optional()?;
    Ok(match last.flatten().and_then(|l| db::parse_time(&l)) {
        Some(l) => now - l >= every(),
        None => true,
    })
}

/// Ask the question of the issue just out, if it hasn't been, and look for results.
pub fn run(conn: &Connection, now: Time, rng: &mut Random) -> Result<()> {
    let mut attempt = || -> Result<()> {
        if askable(conn, &latest(now), now)? {
            ask(conn, &latest(now), now, rng)?;
        }
        let tx = conn.unchecked_transaction()?;
        settle(&tx, now)?;
        tx.commit()?;
        Ok(())
    };
    let error = match attempt() {
        Ok(()) => None,
        Err(e) => Some(crate::support::failure::of(&e).ok_or(e)?),
    };
    conn.execute(
        "INSERT INTO source_status (\"key\", last_try, items) VALUES ('forecast', ?, 0) ON CONFLICT(\"key\") DO UPDATE SET last_try = excluded.last_try",
        [t(now)],
    )?;
    conn.execute("UPDATE source_status SET error = ? WHERE \"key\" = 'forecast'", [&error])?;
    if error.is_none() {
        conn.execute("UPDATE source_status SET last_ok = ? WHERE \"key\" = 'forecast'", [t(now)])?;
    }
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::*;
    use super::choose::{Pick, choose, placed};
    use super::coverage::{about};
    use super::polymarket::{yes};
    use super::state::{move_to};
    use super::view::{reported};

    /// A week of headlines: the ones named, then enough filler that a name in a few is distinctive.
    fn week(headlines: &[&str]) -> Vec<Terms> {
        let filler = (0..400).map(|i| format!("Markets steady as traders weigh outlook {i}"));
        headlines.iter().map(|h| h.to_string()).chain(filler).map(|h| tokens(&h)).collect()
    }

    fn kept(question: &str, headlines: &[&str]) -> Vec<String> {
        let docs = week(headlines);
        about(&tokens(question), &docs).iter().zip(headlines).filter(|(k, _)| **k).map(|(_, h)| h.to_string()).collect()
    }

    #[test]
    fn a_shared_title_word_is_not_enough() {
        let q = "Will Thomas Aeschi win the Swiss Federal Council by-election?";
        assert!(kept(q, &["A European Security Council destroys European unity", "Neutral Swiss vote on arms exports"]).is_empty());
        let q = "Will Brazil's Q3 2026 GDP growth rate (QoQ) be between -0.3% and -0.1%?";
        assert!(kept(q, &["Singapore upgrades 2026 GDP growth forecast; economy expanded 6.1% in Q3"]).is_empty());
    }

    fn pick(event: &str, volume: f64) -> Pick {
        Pick {
            market: event.into(), event: event.into(), slug: None, question: event.into(), title: event.into(), rule: String::new(),
            source: None, subject: "elections", closes: None, crowd: 0.5, volume,
        }
    }

    #[test]
    fn the_most_traded_new_event_wins_and_near_ties_are_drawn() {
        let asked: HashSet<String> = ["old".to_string()].into();
        let mut rng = Random::from_str("t");
        let won = choose(vec![pick("old", 900.0), pick("big", 500.0), pick("small", 100.0)], &asked, &mut rng).unwrap();
        assert_eq!(won.event, "big", "never an event asked before");
        let drawn: HashSet<String> = (0..60).map(|_| choose(vec![pick("a", 100.0), pick("b", 95.0), pick("c", 80.0)], &asked, &mut rng).unwrap().event).collect();
        assert_eq!(drawn, ["a".to_string(), "b".to_string()].into(), "within 10% is a tie; further isn't");
        assert!(choose(vec![pick("old", 1.0)], &asked, &mut rng).is_none());
    }

    #[test]
    fn a_question_moves_only_forward() {
        let conn = crate::support::db::open(std::path::Path::new(":memory:")).unwrap();
        conn.execute("INSERT INTO questions (edition, state, asked) VALUES ('2026-12-11', 'open', '2026-12-11 00:00:00')", []).unwrap();
        let now = db::now_utc();
        assert!(move_to(&conn, "2026-12-11", "open", "closed", now).is_ok());
        assert!(move_to(&conn, "2026-12-11", "closed", "open", now).is_err());
        assert!(move_to(&conn, "2026-12-11", "closed", "yes", now).is_ok());
        assert!(move_to(&conn, "2026-12-11", "yes", "no", now).is_err(), "a result is final");
        let settled: Option<String> = conn.query_row("SELECT settled FROM questions WHERE edition = '2026-12-11'", [], |r| r.get(0)).unwrap();
        assert!(settled.is_some());
    }

    #[test]
    fn a_question_without_its_country_gets_it() {
        let bls = "inflation over the 12-month period, as reported by the Bureau of Labor Statistics.";
        assert_eq!(placed("Will annual inflation be 3.7% in November?", "November Inflation US - Annual", bls), "Will annual inflation be 3.7% in November? (United States)");
        assert_eq!(placed("Will Core PCE YoY be 3.2% in October?", "Core PCE YoY - October 2026", "the Bureau of Economic Analysis"), "Will Core PCE YoY be 3.2% in October? (United States)");
        let chile = "Will the Central Bank of Chile make no change at the December meeting?";
        assert_eq!(placed(chile, "Central Bank of Chile decision in December", ""), chile);
        let quakes = "Will there be more than 13 earthquakes of 5.5 or above magnitude worldwide?";
        assert_eq!(placed(quakes, "How many 5.5+ earthquakes worldwide", "the United States Geological Survey"), quakes);
    }

    #[test]
    fn one_name_alone_is_not_enough() {
        let q = "Will November 2026 CPI MoM be -0.1%?";
        assert!(kept(q, &["Shuttered Crystal Jade central kitchen under MOM investigation"]).is_empty());
    }

    #[test]
    fn headlines_about_it_are_kept_possessives_and_all() {
        let q = "Will 14+ ships transit the Strait of Hormuz week of November 30?";
        let h = ["Iran says its mines struck three more ships in the Strait of Hormuz", "Flames rise from a ship in Hamburg"];
        assert_eq!(kept(q, &h), vec![h[0]]);
        let q = "Will Chile's central bank cut its rate?";
        let h = ["Chile's central bank holds its rate at 4.5%"];
        assert_eq!(kept(q, &h), vec![h[0]]);
    }
}
