//! The long-running situations: the wars Wikipedia's "In the news" lists as "Ongoing".

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use anyhow::Result;
use chrono::Duration;
use indexmap::IndexMap;
use regex::Regex;
use rusqlite::{Connection, params};

use crate::engine::situations;
use crate::engine::model::{Spot, Time};
use crate::engine::pipeline::{Article, Story, shown_span};
use crate::engine::score::is_soft;
use crate::engine::situations::NEAR;
use crate::geo::places;
use crate::ml::embed;
use crate::support::db;
use crate::support::db::t;

fn track_span() -> Duration {
    Duration::days(7)
}
const TRACK_SPOTS: usize = 40;
const QUOTED: usize = 4;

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

fn text(title: &str, summary: Option<&str>) -> String {
    format!("{title}. {}", summary.unwrap_or(""))
}

/// The countries a text names, if it uses the words of conflict (else none).
fn fought(text: &str) -> HashSet<String> {
    if CONFLICT.is_match(text) { places(text).into_keys().collect() } else { HashSet::new() }
}

/// A story is about a situation (the war, not just a place in it).
fn about_situation(story: &Story, articles: &[&Article], isos: &BTreeSet<String>) -> bool {
    let has = |s: &HashSet<String>| s.iter().any(|i| isos.contains(i));
    if articles.is_empty()
        || is_soft(articles.iter().map(|a| a.title.as_str()))
        || !has(&places(&story.headline).into_keys().collect())
    {
        return false;
    }
    if has(&fought(&story.headline)) {
        return true;
    }
    articles.iter().filter(|a| has(&fought(&text(&a.title, a.summary.as_deref())))).count() * 2 > articles.len()
}

fn near(articles: &[&Article], core: Option<&Vec<f32>>) -> bool {
    let Some(core) = core else { return true };
    situations::meaning(articles.iter().map(|a| (a.title.as_str(), a.summary.as_deref().unwrap_or(""))))
        .is_some_and(|v| embed::dot(&v, core) >= NEAR)
}

pub struct TrackSpot {
    pub spot: Spot,
    pub n: usize,
    pub last: Time,
}

/// A report of the week's in the words of conflict, and the countries it names.
struct Report {
    named: HashSet<String>,
    title: String,
    summary: Option<String>,
    at: Time,
    spots: Option<Vec<Spot>>,
}

/// The week's places in a situation's countries, most reported first.
fn track(reports: &[&Report], isos: &BTreeSet<String>) -> Vec<TrackSpot> {
    let mut found: IndexMap<(String, String), TrackSpot> = IndexMap::new();
    for r in reports {
        for s in r.spots.as_deref().unwrap_or(&[]) {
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

pub struct Followed {
    pub topic: String,
    pub isos: Vec<String>,
    pub stories: Vec<Story>,
    pub singles: usize,
    pub track: Vec<TrackSpot>,
}

/// Each "Ongoing" topic, with today's stories about it and its week's track.
pub fn follow(conn: &Connection, topics: &[String], now: Time) -> Result<Vec<Followed>> {
    if topics.is_empty() {
        return Ok(vec![]);
    }
    let mut stmt = conn.prepare(
        "SELECT articles.title, articles.summary, articles.published, articles.spots FROM articles WHERE articles.published >= ?",
    )?;
    let mut week = vec![];
    let rows = stmt.query_map(params![t(now - track_span())], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?))
    })?;
    for row in rows {
        let (title, summary, published, spots) = row?;
        let named = fought(&text(&title, summary.as_deref()));
        if let Some(at) = db::opt_time(published).filter(|_| !named.is_empty()) {
            week.push(Report { named, title, summary, at, spots: spots.and_then(|s| serde_json::from_str(&s).ok()) });
        }
    }
    let today = crate::engine::pipeline::load_stories(
        conn,
        "WHERE stories.closed IS 0 AND stories.newest >= ? ORDER BY stories.id",
        params![t(now - shown_span())],
    )?;
    let ids: Vec<i64> = today.iter().flat_map(|s| s.articles.iter().copied()).collect();
    let articles = articles_by_id(conn, &ids)?;
    let mut out = vec![];
    for topic in topics {
        let isos: BTreeSet<String> = places(&topic.replace("Russo-Ukrainian", "Russian Ukrainian")).into_keys().collect();
        let reports: Vec<&Report> = week.iter().filter(|r| r.named.iter().any(|i| isos.contains(i))).collect();
        let core = situations::meaning(reports.iter().map(|r| (r.title.as_str(), r.summary.as_deref().unwrap_or(""))));
        let here: Vec<&Story> = today
            .iter()
            .filter(|s| {
                let arts: Vec<&Article> = s.articles.iter().filter_map(|id| articles.get(id)).collect();
                about_situation(s, &arts, &isos) && near(&arts, core.as_ref())
            })
            .collect();
        let mut shared: Vec<&Story> = here.iter().copied().filter(|s| s.outlets >= 2).collect();
        shared.sort_by(|a, b| b.outlets.cmp(&a.outlets).then(b.score.partial_cmp(&a.score).unwrap()));
        out.push(Followed {
            topic: topic.clone(),
            isos: isos.iter().cloned().collect(),
            stories: shared.iter().take(QUOTED).map(|s| (*s).clone()).collect(),
            singles: here.len() - shared.len(),
            track: track(&reports, &isos),
        });
    }
    Ok(out)
}

pub fn articles_by_id(conn: &Connection, ids: &[i64]) -> Result<HashMap<i64, Article>> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(",");
        let mut stmt = conn.prepare(&format!("SELECT {} FROM articles WHERE articles.id IN ({marks})", crate::engine::pipeline::ARTICLE_COLUMNS))?;
        for a in stmt.query_map(rusqlite::params_from_iter(chunk), crate::engine::pipeline::article_row)? {
            let a = a?;
            out.insert(a.id, a);
        }
    }
    Ok(out)
}
