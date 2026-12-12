//! Choosing the day's question: a market on the world (not sport, crypto or a price), open
//! long enough, traded enough and not a foregone conclusion, not asked before.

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
use super::to_answer;
use super::coverage::about;
use super::polymarket::{candidates, time_of, yes};
use super::state::ask;

const CROWD: (f64, f64) = (0.2, 0.8);

const MIN_VOLUME: f64 = 5000.0;

const TIE: f64 = 0.1;

pub(super) const CATEGORIES: [&str; 15] = ["politics", "elections", "world", "geopolitics", "economy", "fed", "finance", "business",
                                "tech", "ai", "science", "climate", "weather", "commodities", "oil"];

const SUBJECTS: [(&str, &[&str]); 7] = [
    ("elections", &["elections", "global-elections", "us-election", "midterms", "primaries"]),
    ("commodities", &["commodities", "oil", "gold", "silver", "natural-gas"]),
    ("economics", &["economy", "fed", "fed-rates", "finance", "business", "inflation", "gdp", "jobs", "tariffs", "stocks", "earnings", "macro-indicators"]),
    ("science & tech", &["tech", "ai", "science", "space"]),
    ("climate", &["climate", "climate-science", "weather", "hurricanes"]),
    ("geopolitics", &["geopolitics", "world", "foreign-affairs", "international-affairs"]),
    ("politics", &["politics"]),
];

const BLOCK_TAGS: [&str; 28] = ["sports", "esports", "crypto", "crypto-prices", "bitcoin", "ethereum", "solana", "memecoins",
    "pop-culture", "culture", "entertainment", "games", "awards", "movies", "music", "celebrities",
    "mentions", "tweet-markets", "elon-tweets", "up-or-down", "combos", "parlays", "midterm-combos",
    "stocks", "equities", "hit-price", "finance-updown", "esports"];

static BLOCK_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(die[sd]?|death|dead|kill\w*|assassinat\w*|attack\w*|strikes?|struck|bomb\w*|shoot\w*|invade[sd]?|",
        r"invasion|missiles?|drones?|casualt\w*|hostages?|war|ceasefire|ukmto|incidents?|",
        r"up or down|temperature|precipitation|tweets?|posts|truth social|say|mentions?|combo)\b"
    ))
    .unwrap()
});

// ---------- choosing ----------

fn subject_of(tags: &HashSet<String>) -> Option<&'static str> {
    SUBJECTS.iter().find(|(_, slugs)| slugs.iter().any(|s| tags.contains(*s))).map(|(n, _)| *n)
}

fn askable_market(m: &Value, start: Time, end: Time) -> Result<bool, Failure> {
    let made = time_of(m.get("createdAt").and_then(Value::as_str).filter(|x| !x.is_empty()).or(m.get("startDate").and_then(Value::as_str)));
    let ends = time_of(m.get("endDate").and_then(Value::as_str));
    let outcomes: Value = serde_json::from_str(m.get("outcomes").filter(|v| truthy(v)).and_then(Value::as_str).unwrap_or("[]"))
        .map_err(|e| bad(e.to_string()))?;
    if outcomes != json!(["Yes", "No"]) || m.get("closed").is_some_and(truthy) || BLOCK_WORDS.is_match(s(m, "question")) || yes(m)?.is_none() {
        return Ok(false);
    }
    let (Some(made), Some(ends)) = (made, ends) else { return Ok(false) };
    let volume = float_or_zero(m.get("volumeNum"))?;
    Ok(made <= start && start + to_answer() <= ends && ends <= end && volume >= MIN_VOLUME)
}

pub(super) struct Pick {
    pub(super) market: String,
    pub(super) event: String,
    pub(super) slug: Option<String>,
    /// as Polymarket asks it; `title` adds its country when it leaves it out
    pub(super) question: String,
    pub(super) title: String,
    pub(super) rule: String,
    pub(super) source: Option<String>,
    pub(super) subject: &'static str,
    pub(super) closes: Option<Time>,
    pub(super) crowd: f64,
    pub(super) volume: f64,
}

/// The US agencies whose figures a question can be about without naming the country.
const US_AGENCIES: &[&str] = &["Bureau of Labor Statistics", "Bureau of Economic Analysis", "Federal Reserve", "FOMC"];

/// The question as asked, with its country added when it doesn't name one and its event's title
/// or the agency its rule cites does: Polymarket's American questions often leave it out
/// ("Will annual inflation be 3.7% in November?" is about the US).
pub(super) fn placed(question: &str, event: &str, rule: &str) -> String {
    let named = |text: &str| crate::geo::mentions(text).into_iter().find(|(_, kind)| *kind != "leader").map(|(iso, _)| iso);
    if named(question).is_some() {
        return question.to_string();
    }
    let iso = named(event).or_else(|| US_AGENCIES.iter().any(|a| rule.contains(a)).then(|| "US".to_string()));
    match iso.as_deref().and_then(crate::geo::short_name) {
        Some(country) => format!("{question} ({country})"),
        None => question.to_string(),
    }
}

/// The question one event could ask: its market nearest 50%, if any will do.
pub(super) fn eligible(e: &Value, start: Time, end: Time) -> Result<Option<Pick>, Failure> {
    {
        let tags: HashSet<String> = e.get("tags").and_then(Value::as_array).map(|a| a.iter().map(|t| s(t, "slug").to_lowercase()).collect()).unwrap_or_default();
        let subject = subject_of(&tags);
        let mut markets = vec![];
        for m in e.get("markets").and_then(Value::as_array).into_iter().flatten() {
            if askable_market(m, start, end)? {
                markets.push(m);
            }
        }
        if subject.is_none() || BLOCK_TAGS.iter().any(|b| tags.contains(*b)) || BLOCK_WORDS.is_match(s(e, "title")) || markets.is_empty() {
            return Ok(None);
        }
        let mut best = markets[0];
        let mut gap = (yes(best)?.unwrap() - 0.5).abs();
        for m in &markets[1..] {
            let g = (yes(m)?.unwrap() - 0.5).abs();
            if g < gap {
                best = m;
                gap = g;
            }
        }
        let m = best;
        let crowd = yes(m)?.unwrap();
        if !(CROWD.0 <= crowd && crowd <= CROWD.1) {
            return Ok(None);
        }
        let source = [s(m, "resolutionSource"), s(e, "resolutionSource")].into_iter().find(|x| !x.is_empty()).unwrap_or("");
        let rule = [s(m, "description"), s(e, "description")].into_iter().find(|x| !x.is_empty()).unwrap_or("");
        Ok(Some(Pick {
            market: text(m.at("id")?),
            event: text(e.at("id")?),
            slug: e.get("slug").and_then(Value::as_str).map(str::to_string),
            question: s(m, "question").to_string(),
            title: placed(s(m, "question"), s(e, "title"), rule),
            rule: rule.trim().to_string(),
            source: source.starts_with("https://").then(|| source.to_string()),
            subject: subject.unwrap(),
            closes: time_of(m.at("endDate")?.as_str()),
            crowd,
            volume: float_or_zero(m.get("volume1wk"))?,
        }))
    }
}

/// The most traded in the past week, never an event asked before; a tie within TIE drawn at random.
pub(super) fn choose(candidates: Vec<Pick>, asked: &HashSet<String>, rng: &mut Random) -> Option<Pick> {
    let mut fresh: Vec<Pick> = candidates.into_iter().filter(|c| !asked.contains(&c.event)).collect();
    fresh.sort_by(|a, b| b.volume.partial_cmp(&a.volume).unwrap_or(std::cmp::Ordering::Equal));
    let top = fresh.first()?.volume;
    let tied: Vec<usize> = (0..fresh.len()).filter(|&i| fresh[i].volume >= (1.0 - TIE) * top).collect();
    let i = *rng.choice(&tied);
    Some(fresh.swap_remove(i))
}
