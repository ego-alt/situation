//! The forecast: one question about the world in each issue of Dispatch, from
//! Polymarket (only read: nothing is traded). Chosen as the issue comes out, checked hourly for
//! a result, answered on the page; scores are worked out from the questions and your guesses.
//!
//! A question's state moves only along MOVES, in `move_to`: none is final; open becomes
//! closed when trading stops; open or closed becomes yes, no or void when Polymarket settles it.

use std::collections::HashSet;
use std::sync::LazyLock;

use anyhow::Result;
use chrono::Duration;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::db::{self, t};
use crate::dispatch::{latest, out};
use crate::http;
use crate::pyjson::{Failure, Py, fail, float_or_zero, py_str, s, truthy};
use crate::model::Time;
use crate::page::iso;
use crate::random::Random;
use crate::sources::by_key;
use crate::text::{Terms, cosine, tfidf, tokens};

const EVENTS: &str = "https://gamma-api.polymarket.com/events";
const MARKET: &str = "https://gamma-api.polymarket.com/markets/";
const CROWD: (f64, f64) = (0.2, 0.8);
const MIN_VOLUME: f64 = 5000.0;
const TIE: f64 = 0.1;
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

const CATEGORIES: [&str; 15] = ["politics", "elections", "world", "geopolitics", "economy", "fed", "finance", "business",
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

/// From when an issue comes out until AHEAD of it: its question closes in here.
fn window(edition: &str) -> Option<(Time, Time)> {
    let start = out(edition)?;
    Some((start, start + ahead()))
}

// ---------- Polymarket ----------

/// Every question an issue out at `start` could ask, from every category read (read_events,
/// then eligible). Each event is judged as its page comes in and only its candidate kept: the
/// pages come to a hundred MB of JSON. As with Python's dict of events, one read again takes
/// the place of the first, in the first's position.
fn candidates(start: Time, end: Time) -> Result<Vec<Pick>, Failure> {
    let mut seen: indexmap::IndexMap<String, Option<Pick>> = indexmap::IndexMap::new();
    for slug in CATEGORIES {
        for offset in (0..2000).step_by(100) {
            let params = [
                ("tag_slug", slug.to_string()), ("closed", "false".into()), ("end_date_min", iso_str(start)),
                ("end_date_max", iso_str(end)), ("limit", "100".into()), ("offset", offset.to_string()),
            ];
            // read as only the fields the choosing looks at: a page is up to 15 MB of JSON
            let body = http::get(EVENTS, &params)?.body;
            let batch: Vec<SlimEvent> = serde_json::from_slice(&body).map_err(|e| fail("JSONDecodeError", e.to_string()))?;
            drop(body);
            let n = batch.len();
            for e in batch.into_iter().map(SlimEvent::into_value) {
                seen.insert(py_str(e.at("id")?), eligible(&e, start, end)?);
            }
            if n < 100 {
                break;
            }
        }
    }
    Ok(seen.into_values().flatten().collect())
}

/// An event as eligible() reads it, the rest of Polymarket's record left unread.
#[derive(serde::Deserialize)]
struct SlimEvent {
    id: Option<Value>,
    title: Option<Value>,
    slug: Option<Value>,
    #[serde(rename = "resolutionSource")]
    resolution_source: Option<Value>,
    description: Option<Value>,
    tags: Option<Vec<SlimTag>>,
    markets: Option<Vec<SlimMarket>>,
}

#[derive(serde::Deserialize)]
struct SlimTag {
    slug: Option<Value>,
}

#[derive(serde::Deserialize)]
#[allow(non_snake_case)]
struct SlimMarket {
    id: Option<Value>,
    question: Option<Value>,
    outcomes: Option<Value>,
    outcomePrices: Option<Value>,
    closed: Option<Value>,
    createdAt: Option<Value>,
    startDate: Option<Value>,
    endDate: Option<Value>,
    volumeNum: Option<Value>,
    volume1wk: Option<Value>,
    resolutionSource: Option<Value>,
    description: Option<Value>,
}

fn object(fields: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(fields.into_iter().filter_map(|(k, v)| v.map(|v| (k.to_string(), v))).collect())
}

impl SlimEvent {
    fn into_value(self) -> Value {
        let tags = self.tags.map(|t| Value::Array(t.into_iter().map(|t| object(vec![("slug", t.slug)])).collect()));
        let markets = self.markets.map(|ms| {
            Value::Array(
                ms.into_iter()
                    .map(|m| {
                        object(vec![
                            ("id", m.id), ("question", m.question), ("outcomes", m.outcomes), ("outcomePrices", m.outcomePrices),
                            ("closed", m.closed), ("createdAt", m.createdAt), ("startDate", m.startDate), ("endDate", m.endDate),
                            ("volumeNum", m.volumeNum), ("volume1wk", m.volume1wk), ("resolutionSource", m.resolutionSource),
                            ("description", m.description),
                        ])
                    })
                    .collect(),
            )
        });
        object(vec![
            ("id", self.id), ("title", self.title), ("slug", self.slug), ("resolutionSource", self.resolution_source),
            ("description", self.description), ("tags", tags), ("markets", markets),
        ])
    }
}

fn iso_str(at: Time) -> String {
    iso(Some(at)).as_str().unwrap_or("").to_string()
}

fn read_market(market: &str) -> Result<Value, Failure> {
    http::get(&format!("{MARKET}{market}"), &[])?.json()
}

fn time_of(text: Option<&str>) -> Option<Time> {
    let text = text.filter(|t| !t.is_empty())?;
    crate::py::fromisoformat(&text.replace(' ', "T"))
}

/// The price of Yes: the crowd's chance.
fn yes(market: &Value) -> Result<Option<f64>, Failure> {
    let raw = market.get("outcomePrices").filter(|v| truthy(v)).and_then(Value::as_str).unwrap_or("[]");
    let prices: Vec<Value> = serde_json::from_str(raw).map_err(|e| fail("JSONDecodeError", e.to_string()))?;
    match prices.first() {
        None => Ok(None),
        Some(Value::String(p)) => crate::py::strip(p).parse().map(Some).map_err(|_| fail("ValueError", p.clone())),
        Some(v) => v.as_f64().map(Some).ok_or_else(|| fail("TypeError", "price")),
    }
}

/// What a settled market came to: yes, no or void; None until settled.
fn outcome(market: &Value) -> Result<Option<&'static str>, Failure> {
    if !market.get("closed").is_some_and(truthy) || market.get("umaResolutionStatus").and_then(Value::as_str) != Some("resolved") {
        return Ok(None);
    }
    Ok(yes(market)?.map(|y| if y > 0.99 { "yes" } else if y < 0.01 { "no" } else { "void" }))
}

// ---------- choosing ----------

fn subject_of(tags: &HashSet<String>) -> Option<&'static str> {
    SUBJECTS.iter().find(|(_, slugs)| slugs.iter().any(|s| tags.contains(*s))).map(|(n, _)| *n)
}

fn askable_market(m: &Value, start: Time, end: Time) -> Result<bool, Failure> {
    let made = time_of(m.get("createdAt").and_then(Value::as_str).filter(|x| !x.is_empty()).or(m.get("startDate").and_then(Value::as_str)));
    let ends = time_of(m.get("endDate").and_then(Value::as_str));
    let outcomes: Value = serde_json::from_str(m.get("outcomes").filter(|v| truthy(v)).and_then(Value::as_str).unwrap_or("[]"))
        .map_err(|e| fail("JSONDecodeError", e.to_string()))?;
    if outcomes != json!(["Yes", "No"]) || m.get("closed").is_some_and(truthy) || BLOCK_WORDS.is_match(s(m, "question")) || yes(m)?.is_none() {
        return Ok(false);
    }
    let (Some(made), Some(ends)) = (made, ends) else { return Ok(false) };
    let volume = float_or_zero(m.get("volumeNum"))?;
    Ok(made <= start && start + to_answer() <= ends && ends <= end && volume >= MIN_VOLUME)
}

struct Pick {
    market: String,
    event: String,
    slug: Option<String>,
    /// as Polymarket asks it; `title` adds its country when it leaves it out
    question: String,
    title: String,
    rule: String,
    source: Option<String>,
    subject: &'static str,
    closes: Option<Time>,
    crowd: f64,
    volume: f64,
}

/// The US agencies whose figures a question can be about without naming the country.
const US_AGENCIES: &[&str] = &["Bureau of Labor Statistics", "Bureau of Economic Analysis", "Federal Reserve", "FOMC"];

/// The question as asked, with its country added when it doesn't name one and its event's title
/// or the agency its rule cites does: Polymarket's American questions often leave it out
/// ("Will annual inflation be 3.7% in November?" is about the US).
fn placed(question: &str, event: &str, rule: &str) -> String {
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
fn eligible(e: &Value, start: Time, end: Time) -> Result<Option<Pick>, Failure> {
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
            market: py_str(m.at("id")?),
            event: py_str(e.at("id")?),
            slug: e.get("slug").and_then(Value::as_str).map(str::to_string),
            question: s(m, "question").to_string(),
            title: placed(s(m, "question"), s(e, "title"), rule),
            rule: crate::py::strip(rule).to_string(),
            source: source.starts_with("https://").then(|| source.to_string()),
            subject: subject.unwrap(),
            closes: time_of(m.at("endDate")?.as_str()),
            crowd,
            volume: float_or_zero(m.get("volume1wk"))?,
        }))
    }
}

/// The most traded in the past week, never an event asked before; a tie within TIE drawn at random.
fn choose(candidates: Vec<Pick>, asked: &HashSet<String>, rng: &mut Random) -> Option<Pick> {
    let mut fresh: Vec<Pick> = candidates.into_iter().filter(|c| !asked.contains(&c.event)).collect();
    fresh.sort_by(|a, b| b.volume.partial_cmp(&a.volume).unwrap_or(std::cmp::Ordering::Equal));
    let top = fresh.first()?.volume;
    let tied: Vec<usize> = (0..fresh.len()).filter(|&i| fresh[i].volume >= (1.0 - TIE) * top).collect();
    let i = *rng.choice(&tied);
    Some(fresh.swap_remove(i))
}

// ---------- the reading ----------

static NOT_NAMES: LazyLock<HashSet<String>> = LazyLock::new(|| {
    tokens("x January February March April May June July August September October November December Monday Tuesday Wednesday Thursday Friday Saturday Sunday")
        .into_keys()
        .collect()
});

fn names(terms: &Terms) -> HashSet<String> {
    terms.iter().filter(|(t, n)| **n >= 2 && !NOT_NAMES.contains(*t)).map(|(t, _)| t.clone()).collect()
}

/// A term without the apostrophe a possessive leaves on it ("China's" is `china’`).
fn bare(term: &str) -> &str {
    term.trim_matches(['\'', '’'])
}

/// Which of the week's headlines are about the question: each names every distinctive name in it
/// (one in at most 1% of the week's headlines, so not "President" or "China") and shares
/// another word with it too. Sharing one name was too loose: a Swiss Federal Council question drew
/// "European Security Council", one on Brazil's GDP drew Singapore's. None beats a wrong one.
fn about(question: &Terms, docs: &[Terms]) -> Vec<bool> {
    let words: Vec<HashSet<&str>> = docs.iter().map(|d| d.keys().map(|k| bare(k)).collect()).collect();
    let mut df: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for w in &words {
        for k in w {
            *df.entry(k).or_insert(0) += 1;
        }
    }
    let cap = docs.len() / 100;
    let asked: HashSet<&str> = question.keys().map(|k| bare(k)).collect();
    let named = names(question);
    let distinctive: HashSet<&str> = named.iter().map(|n| bare(n)).filter(|n| df.get(n).is_none_or(|c| *c <= cap)).collect();
    words
        .iter()
        .map(|w| !distinctive.is_empty() && distinctive.iter().all(|n| w.contains(n)) && w.intersection(&asked).count() >= 2)
        .collect()
}

/// The articles from the week before `start` that are about the question, most alike first.
fn coverage(conn: &Connection, title: &str, start: Time, limit: usize) -> Result<Value> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM articles WHERE articles.fetched >= ? AND articles.fetched < ?",
        crate::pipeline::ARTICLE_COLUMNS
    ))?;
    let articles = stmt.query_map(params![t(start - Duration::days(7)), t(start)], crate::pipeline::article_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    let question = tokens(title);
    let docs: Vec<Terms> = articles.iter().map(|a| tokens(&a.title)).collect();
    let mut all = vec![question.clone()];
    all.extend(docs.iter().cloned());
    let vectors = tfidf(&all);
    let mut alike: Vec<(f64, &crate::pipeline::Article)> = vectors[1..]
        .iter()
        .zip(&articles)
        .zip(about(&question, &docs))
        .filter(|(_, keep)| *keep)
        .map(|((v, a), _)| (cosine(&vectors[0], v), a))
        .collect();
    alike.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = vec![];
    let mut seen = HashSet::new();
    for (_, a) in alike {
        if out.len() < limit && seen.insert(a.title.to_lowercase()) {
            out.push(json!({
                "title": a.title, "outlet": by_key(&a.source).map_or(a.outlet.as_str(), |s| s.name),
                "url": a.url, "when": iso(a.published.or(a.fetched)),
            }));
        }
    }
    Ok(json!(out))
}

// ---------- the only writers ----------

fn moves(from: &str) -> &'static [&'static str] {
    match from {
        "open" => &["closed", "yes", "no", "void"],
        "closed" => &["yes", "no", "void"],
        _ => &[],
    }
}

fn move_to(conn: &Connection, edition: &str, from: &str, state: &str, now: Time) -> Result<()> {
    if !moves(from).contains(&state) {
        return Err(fail("ValueError", format!("a question can't go from {from} to {state}")).into());
    }
    conn.execute("UPDATE questions SET state = ? WHERE edition = ?", params![state, edition])?;
    if moves(state).is_empty() {
        conn.execute("UPDATE questions SET settled = ? WHERE edition = ?", params![t(now), edition])?;
    }
    Ok(())
}

/// Choose an issue's question, once. With nothing eligible it's 'none', and stays so.
fn ask(conn: &Connection, edition: &str, now: Time, rng: &mut Random) -> Result<()> {
    let exists: bool = conn.query_row("SELECT count(*) FROM questions WHERE edition = ?", [edition], |r| r.get::<_, i64>(0))? > 0;
    if exists {
        return Ok(());
    }
    let (start, end) = window(edition).ok_or_else(|| fail("ValueError", edition.to_string()))?;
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
fn settle(conn: &Connection, now: Time) -> Result<usize> {
    let mut stmt = conn.prepare("SELECT edition, state, market, closes FROM questions WHERE questions.state IN (?, ?)")?;
    let open: Vec<(String, String, Option<String>, Option<String>)> =
        stmt.query_map(["open", "closed"], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut changed = 0;
    for (edition, state, market, closes) in open {
        let m = read_market(market.as_deref().unwrap_or("None"))?;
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
    let m = read_market(market.as_deref().unwrap_or("None")).map_err(|e| Answer::Unreachable(e.into()))?;
    let crowd = match yes(&m) {
        Ok(Some(c)) if !m.get("closed").is_some_and(truthy) => c,
        Ok(_) => return Err(Answer::Refused("This question has closed.".into())),
        Err(e) if e.name == "ValueError" => return Err(Answer::Refused(e.detail)),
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
        Err(e) if http::is_request(&e) || e.downcast_ref::<Failure>().is_some_and(|f| matches!(f.name, "ValueError" | "KeyError")) => {
            Some(http::name_of(&e))
        }
        Err(e) => return Err(e),
    };
    conn.execute(
        "INSERT INTO source_status (\"key\", last_try, items) VALUES ('forecast', ?, 0) ON CONFLICT(\"key\") DO UPDATE SET last_try = excluded.last_try",
        [t(now)],
    )?;
    conn.execute("UPDATE source_status SET error = ? WHERE \"key\" = 'forecast'", [error])?;
    if error.is_none() {
        conn.execute("UPDATE source_status SET last_ok = ? WHERE \"key\" = 'forecast'", [t(now)])?;
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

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
        let conn = crate::db::open(std::path::Path::new(":memory:")).unwrap();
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
