//! Dispatch's sections other than the papers: the print, the poem,
//! the bird and the dates, and what each has run (the shown table).
//!
//! Each `take` gives what the issue keeps of its section, or None to go without it; it notes
//! how its sources answered in `report` and what it ran in `shown`, written with the issue.

mod bird;
mod dates;
mod poem;
mod print;

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;
use anyhow::Result;
use chrono::{Datelike, Duration, FixedOffset, NaiveDate};
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};
use crate::support::db::Report;
use crate::support::http;
use crate::support::failure::{Failure, Fields, bad, int, s, text, truthy};
use crate::server::page::iso;
use crate::support::common;
use crate::support::random::Random;
use crate::sources::outlets::clean;
use crate::sources::endpoints::{CLEVELAND_ART, ESPN_UFC, IFSC_CALENDAR, WIKIDATA, WIKIMEDIA_COMMONS, WIKIPEDIA_SUMMARY, WIKIPEDIA_ZH};
pub use bird::bird;
pub use dates::{dates, holidays_until};
pub use poem::poem;
pub use print::print;

/// Those of `keys` the section hasn't run (all again, once it has run every one), in the
/// edition's own order: the first that will do is the issue's.
fn order(conn: &Connection, section: &str, keys: &[String], edition: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT \"key\" FROM shown WHERE section = ?")?;
    let ran: HashSet<String> = stmt.query_map([section], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut left: Vec<String> = keys.iter().filter(|k| !ran.contains(*k)).cloned().collect();
    left.sort();
    if !keys.is_empty() && left.is_empty() {
        conn.execute("DELETE FROM shown WHERE section = ?", [section])?;
        left = keys.to_vec();
        left.sort();
    }
    Random::from_str(&format!("{section}:{edition}")).shuffle(&mut left);
    Ok(left)
}

fn mark(conn: &Connection, section: &str, key: &str, edition: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO shown (section, \"key\", edition) VALUES (?, ?, ?) ON CONFLICT(section, \"key\") DO UPDATE SET edition = excluded.edition",
        params![section, key, edition],
    )?;
    Ok(())
}

/// What `make` makes of the first of `keys`, in the edition's order, that it makes something
/// of, trying `tries` at most; each tried is noted, run or passed over.
fn first(
    conn: &Connection,
    section: &str,
    keys: &[String],
    edition: &str,
    tries: usize,
    mut make: impl FnMut(&str) -> Result<Option<Value>>,
) -> Result<Option<Value>> {
    for key in order(conn, section, keys, edition)?.into_iter().take(tries) {
        let made = make(&key)?;
        mark(conn, section, &key, edition)?;
        if made.is_some() {
            return Ok(made);
        }
    }
    Ok(None)
}

/// A section's source failing: noted, and the issue goes without it; any other error stops it.
fn caught(e: anyhow::Error) -> Result<String> {
    crate::support::failure::of(&e).ok_or(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::dates::{breaks, due};

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn a_section_runs_everything_once_before_anything_again() {
        let conn = crate::support::db::open(std::path::Path::new(":memory:")).unwrap();
        let all = keys(&["a", "b", "c", "d", "e"]);
        assert_eq!(order(&conn, "poem", &all, "2026-12-11").unwrap(), order(&conn, "poem", &all, "2026-12-11").unwrap());
        let mut ran = vec![];
        for n in 0..5 {
            let edition = format!("2026-12-{:02}", 10 + n);
            let next = order(&conn, "poem", &all, &edition).unwrap();
            assert_eq!(next.len(), 5 - n, "only what hasn't run is left");
            mark(&conn, "poem", &next[0], &edition).unwrap();
            ran.push(next[0].clone());
        }
        ran.sort();
        assert_eq!(ran, all);
        assert_eq!(order(&conn, "poem", &all, "2026-12-20").unwrap().len(), 5, "then all of them again");
        assert_eq!(order(&conn, "bird", &all, "2026-12-20").unwrap().len(), 5, "each section has its own memory");
    }

    #[test]
    fn a_run_of_holidays_is_one_break() {
        crate::support::paths::for_tests();
        let christmas = breaks(day("2026-12-20"), day("2026-12-31"));
        assert_eq!(christmas.len(), 1);
        assert_eq!((s(&christmas[0], "title"), s(&christmas[0], "day"), s(&christmas[0], "until")), ("Christmas Day", "2026-12-25", "2026-12-26"));
        let easter = breaks(day("2026-04-01"), day("2026-04-10"));
        assert_eq!(easter.len(), 1, "Good Friday to the day after Easter Monday, over the weekend");
        assert_eq!((s(&easter[0], "day"), s(&easter[0], "until")), ("2026-04-03", "2026-04-07"));
    }

    #[test]
    fn a_date_is_said_two_weeks_a_week_and_a_day_ahead_and_while_it_is_on() {
        let christmas = json!({"day": "2026-12-25", "until": "2026-12-26"});
        let said: Vec<String> = (0..30)
            .map(|n| day("2026-12-01") + Duration::days(n))
            .filter(|d| due(&christmas, *d))
            .map(|d| d.format("%d").to_string())
            .collect();
        assert_eq!(said, ["11", "18", "24", "25", "26"]);
    }
}
