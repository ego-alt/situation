//! The wars Wikipedia's "In the news" lists as "Ongoing", and where each is being fought: the
//! places the week's reports of it name.

use std::collections::{BTreeSet, HashSet};
use std::sync::LazyLock;

use anyhow::Result;
use chrono::Duration;
use indexmap::IndexMap;
use regex::Regex;
use rusqlite::{Connection, params};

use crate::engine::model::{Spot, Time};
use crate::geo::places;
use crate::support::db::{self, t};

fn track_span() -> Duration {
    Duration::days(7)
}
const TRACK_SPOTS: usize = 40;

static CONFLICT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(wars?|strikes?|struck|attacks?|attacked|drones?|missiles?|rockets?|shell(?:s|ing|ed)|bomb\w*|air ?strikes?",
        r"|troops|soldiers|army|military|forces|front ?lines?|offensives?|counteroffensive|ceasefire|truce",
        r"|peace (?:talks|deal|plan|process)|killed|dead|deaths|casualties|wounded|invasion|invaded|occupied",
        r"|occupation|captured|seized|hostages?|prisoners?|militants?|rebels?|insurgents?|fighting|clashes",
        r"|battles?|siege|blockade|nuclear|navy|naval|warships?|shipping)\b"
    ))
    .unwrap()
});

/// The countries a text names, if it uses the words of conflict (else none).
fn fought(text: &str) -> HashSet<String> {
    if CONFLICT.is_match(text) { places(text).into_keys().collect() } else { HashSet::new() }
}

pub struct TrackSpot {
    pub spot: Spot,
    pub n: usize,
    pub last: Time,
}

/// A report of the week's from the wars' countries: the countries it names, if in the words of
/// conflict, and the places there.
struct Report {
    named: HashSet<String>,
    at: Time,
    spots: Vec<Spot>,
}

/// The week's places in a war's countries, most reported first.
fn track(reports: &[Report], isos: &BTreeSet<String>) -> Vec<TrackSpot> {
    let mut found: IndexMap<(String, String), TrackSpot> = IndexMap::new();
    for r in reports.iter().filter(|r| r.named.iter().any(|i| isos.contains(i))) {
        for s in &r.spots {
            if isos.contains(&s.iso) {
                let e = found.entry((s.name.clone(), s.iso.clone())).or_insert(TrackSpot { spot: s.clone(), n: 0, last: r.at });
                e.n += 1;
                e.last = e.last.max(r.at);
            }
        }
    }
    let mut out: Vec<TrackSpot> = found.into_values().collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.n));
    out.truncate(TRACK_SPOTS);
    out
}

pub struct War {
    pub topic: String,
    pub isos: BTreeSet<String>,
    pub track: Vec<TrackSpot>,
}

/// Each "Ongoing" topic, with its week's track.
pub fn wars(conn: &Connection, topics: &[String], now: Time) -> Result<Vec<War>> {
    let topics: Vec<(&String, BTreeSet<String>)> =
        topics.iter().map(|topic| (topic, places(&topic.replace("Russo-Ukrainian", "Russian Ukrainian")).into_keys().collect())).collect();
    let mut stmt = conn.prepare(
        "SELECT articles.title, articles.summary, articles.published, articles.spots FROM articles \
         WHERE articles.published >= ? AND articles.spots != '[]'",
    )?;
    let mut week = vec![];
    let rows = stmt.query_map(params![t(now - track_span())], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, String>(3)?))
    })?;
    for row in rows {
        let (title, summary, published, spots) = row?;
        let mut spots: Vec<Spot> = serde_json::from_str(&spots)?;
        spots.retain(|s| topics.iter().any(|(_, isos)| isos.contains(&s.iso)));
        if let Some(at) = db::opt_time(published).filter(|_| !spots.is_empty()) {
            week.push(Report { named: fought(&format!("{title}. {}", summary.unwrap_or_default())), at, spots });
        }
    }
    Ok(topics.into_iter().map(|(topic, isos)| War { topic: topic.clone(), track: track(&week, &isos), isos }).collect())
}
