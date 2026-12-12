//! Your judgements on /label: which of two stories matters more, and would you want one on
//! your page today. Each is asked about a saved snapshot of the articles (instance/snapshots/,
//! one every SNAPSHOT_EVERY), so `situation train` can score the ranking on exactly what you
//! judged and fit the rank model.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use anyhow::{Result, bail};
use chrono::{Duration, NaiveDateTime, Timelike};
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};

use crate::engine::pipeline;
use crate::engine::cluster::cluster;
use crate::engine::model::{Item, Time};
use crate::engine::news::news_only;
use crate::engine::score::{Assessment, assess, match_itn};
use crate::geo::locate;
use crate::server::page::iso;
use crate::sources::outlets::by_key;
use crate::support::db;
use crate::support::db::t;
use crate::support::random::Random;

const MIX_RANK: f64 = 0.7;
const RANK_RATIO: f64 = 2.0;
const RANK_POOL: usize = 40;
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{4}$").unwrap());

fn snapshot_every() -> Duration {
    Duration::hours(6)
}

pub fn snapshots_dir() -> PathBuf {
    let dir = std::env::var_os("SNAPSHOTS_DIR").map(PathBuf::from).unwrap_or_else(|| crate::support::paths::instance().join("snapshots"));
    std::fs::create_dir_all(&dir).ok();
    dir
}

fn names() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(snapshots_dir())
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".json.gz").map(str::to_string))
        .collect();
    out.sort();
    out
}

pub(crate) fn taken_at(name: &str) -> Option<Time> {
    NaiveDateTime::parse_from_str(name, "%Y-%m-%dT%H%M").ok().map(|n| n.and_utc())
}

/// The articles the app is grouping now, as the fetcher returns them.
fn save_snapshot(conn: &Connection, now: Time) -> Result<String> {
    let items: Vec<Value> = pipeline::in_window(conn, now)?
        .iter()
        .map(|a| json!({"source": a.source, "title": a.title, "url": a.url, "summary": a.summary, "position": a.position,
                        "published": iso(a.published.or(a.fetched))}))
        .collect();
    let itn = pipeline::latest_itn(conn)?;
    let name = now.format("%Y-%m-%dT%H%M").to_string();
    let data = json!({"taken": iso(Some(now)), "items": items, "itn": {"items": itn.items, "ongoing": itn.ongoing}});
    let file = std::fs::File::create(snapshots_dir().join(format!("{name}.json.gz")))?;
    let mut gz = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    gz.write_all(serde_json::to_string(&data)?.as_bytes())?;
    gz.finish()?;
    Ok(name)
}

/// The newest snapshot, or a new one if that is over SNAPSHOT_EVERY old.
fn current_snapshot(conn: &Connection, now: Time) -> Result<String> {
    snapshot_within(conn, now, snapshot_every())
}

/// The newest snapshot if it's younger than `age`, else a new one.
pub fn snapshot_within(conn: &Connection, now: Time, age: Duration) -> Result<String> {
    if let Some(last) = names().pop()
        && let Some(at) = taken_at(&last)
        && now - at < age
    {
        return Ok(last);
    }
    save_snapshot(conn, now)
}

pub struct Snapshot {
    pub items: Vec<Item>,
    pub itn: Vec<String>,
    pub taken: Time,
}

/// A snapshot's items deduplicated, with their outlets and times, as the pipeline sees them.
pub fn read_snapshot(data: &Value) -> Result<Snapshot> {
    let taken = crate::support::db::iso_time(data["taken"].as_str().unwrap_or("")).ok_or_else(|| anyhow::anyhow!("no time taken"))?;
    let mut seen = HashSet::new();
    let mut items = vec![];
    for (n, i) in data["items"].as_array().into_iter().flatten().enumerate() {
        let url = i["url"].as_str().unwrap_or("").to_string();
        let Some(src) = by_key(i["source"].as_str().unwrap_or("")) else { continue };
        if !seen.insert(url.clone()) {
            continue;
        }
        items.push(Item {
            id: n as i64,
            source: src.key.into(),
            outlet: src.outlet.into(),
            title: i["title"].as_str().unwrap_or("").into(),
            summary: i["summary"].as_str().map(str::to_string),
            url,
            position: i["position"].as_i64(),
            published: i["published"].as_str().and_then(crate::support::db::iso_time).unwrap_or(taken),
        });
    }
    let itn = data["itn"]["items"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect();
    Ok(Snapshot { items, itn, taken })
}

pub fn load_snapshot(name: &str) -> Result<Snapshot> {
    if !NAME.is_match(name) {
        bail!("not a snapshot name");
    }
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(snapshots_dir().join(format!("{name}.json.gz")))?).read_to_string(&mut text)?;
    read_snapshot(&serde_json::from_str(&text)?)
}

struct Judged {
    headline: String,
    score: f64,
    story: Value,
}

/// A snapshot's stories as the pipeline groups and scores them, each with its articles.
/// Without the history of when an "In the news" item first appeared, every match is fresh.
pub fn assessed(snap: &Snapshot) -> Vec<(Vec<Item>, Assessment)> {
    let items = news_only(&snap.items);
    let groups: Vec<Vec<Item>> = cluster(&items).into_iter().map(|g| g.into_iter().map(|i| items[i].clone()).collect()).collect();
    let matched = match_itn(&groups, &snap.itn, 0.2);
    let since = snap.taken - pipeline::shown_span();
    let active = items.iter().filter(|i| i.published >= since).map(|i| i.outlet().to_string()).collect::<HashSet<_>>().len();
    groups
        .into_iter()
        .enumerate()
        .map(|(k, g)| {
            let a = assess(&g, locate(&g).as_ref(), matched.get(&k).map(String::as_str), snap.taken, true, Some(active));
            (g, a)
        })
        .collect()
}

type Pool = std::sync::Arc<Vec<Judged>>;

/// A snapshot's stories near the bar, best first (one snapshot kept at a time).
fn prepared(name: &str) -> Result<Pool> {
    static CACHE: LazyLock<Mutex<Option<(String, Pool)>>> = LazyLock::new(Default::default);
    if let Some((n, s)) = CACHE.lock().unwrap().as_ref()
        && n == name
    {
        return Ok(s.clone());
    }
    let mut stories: Vec<Judged> = assessed(&load_snapshot(name)?)
        .into_iter()
        .filter(|(_, a)| a.outlets >= 2)
        .map(|(g, a)| Judged { headline: a.headline.clone(), score: a.score, story: story(&g, &a.headline) })
        .collect();
    stories.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    stories.truncate(RANK_POOL);
    let stories = std::sync::Arc::new(stories);
    *CACHE.lock().unwrap() = Some((name.to_string(), stories.clone()));
    Ok(stories)
}

fn story(group: &[Item], headline: &str) -> Value {
    let name = |a: &Item| by_key(&a.source).map_or(a.outlet.clone(), |s| s.name.to_string());
    let mut outlets: Vec<String> = group.iter().map(name).collect::<HashSet<_>>().into_iter().collect();
    outlets.sort();
    let mut newest: Vec<&Item> = group.iter().collect();
    newest.sort_by_key(|a| std::cmp::Reverse(a.published));
    json!({"headline": headline, "urls": group.iter().map(|a| a.url.clone()).collect::<Vec<_>>(), "outlets": outlets,
           "titles": newest.iter().take(4).map(|a| a.title.clone()).collect::<Vec<_>>()})
}

fn labelled(conn: &Connection, kind: &str, yours: bool) -> Result<Vec<(Value, Value)>> {
    let sql = if yours { "SELECT a, b FROM labels WHERE kind = ? AND source = 'you'" } else { "SELECT a, b FROM labels WHERE kind = ?" };
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([kind], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    Ok(rows.filter_map(|r| r.ok()).map(|(a, b)| (serde_json::from_str(&a).unwrap_or_default(), serde_json::from_str(&b).unwrap_or_default())).collect())
}

fn rank_question(conn: &Connection, name: &str, rng: &mut Random) -> Result<Option<Value>> {
    let stories = prepared(name)?;
    let asked: HashSet<(String, String)> = labelled(conn, "rank", false)?
        .into_iter()
        .map(|(a, b)| {
            let (x, y) = (a["headline"].as_str().unwrap_or("").to_string(), b["headline"].as_str().unwrap_or("").to_string());
            if x <= y { (x, y) } else { (y, x) }
        })
        .collect();
    let mut pairs = vec![];
    for (n, s) in stories.iter().enumerate() {
        for t in &stories[n + 1..] {
            let key = if s.headline <= t.headline { (s.headline.clone(), t.headline.clone()) } else { (t.headline.clone(), s.headline.clone()) };
            if s.score <= RANK_RATIO * t.score && !asked.contains(&key) {
                pairs.push((s, t));
            }
        }
    }
    if pairs.is_empty() {
        return Ok(None);
    }
    let (mut s, mut t) = *rng.choice(&pairs);
    if rng.random() < 0.5 {
        std::mem::swap(&mut s, &mut t);
    }
    Ok(Some(json!({"kind": "rank", "snapshot": name, "a": s.story, "b": t.story})))
}

fn show_question(conn: &Connection, name: &str, rng: &mut Random) -> Result<Option<Value>> {
    let asked: HashSet<String> = labelled(conn, "show", true)?.into_iter().filter_map(|(a, _)| a["headline"].as_str().map(str::to_string)).collect();
    let stories = prepared(name)?;
    let left: Vec<&Judged> = stories.iter().filter(|s| !asked.contains(&s.headline)).collect();
    if left.is_empty() {
        return Ok(None);
    }
    Ok(Some(json!({"kind": "show", "snapshot": name, "story": rng.choice(&left).story})))
}

/// A ranking or a "would you show it?", in the MIX proportions.
pub fn next_question(conn: &Connection, now: Time, rng: &mut Random) -> Result<Value> {
    let name = current_snapshot(conn, now)?;
    let rank_first = rng.random() < MIX_RANK;
    let order: [bool; 2] = if rank_first { [true, false] } else { [false, true] };
    for rank in order {
        let q = if rank { rank_question(conn, &name, rng)? } else { show_question(conn, &name, rng)? };
        if let Some(q) = q {
            return Ok(q);
        }
    }
    Ok(Value::Null)
}

fn kept(x: &Map<String, Value>) -> Value {
    Value::Object(["headline", "urls", "outlets"].iter().filter_map(|k| x.get(*k).map(|v| (k.to_string(), v.clone()))).collect())
}

/// Store an answer to a question from next_question; Err(reason) for one that isn't.
pub fn record(conn: &Connection, answer: &Value, now: Time) -> Result<(), String> {
    let kind = answer["kind"].as_str().unwrap_or("");
    let value = answer["answer"].as_str().unwrap_or("");
    let ok = match kind {
        "rank" => ["a", "b", "equal"].contains(&value),
        "show" => ["yes", "no", "borderline"].contains(&value),
        _ => false,
    };
    if !ok {
        return Err("unknown question or answer".into());
    }
    let snapshot = answer["snapshot"].as_str().unwrap_or("");
    load_snapshot(snapshot).map_err(|e| if NAME.is_match(snapshot) { "not a snapshot name".to_string() } else { e.to_string() })?;
    let (a, b) = if kind == "show" {
        let Some(story) = answer["story"].as_object().filter(|s| s.get("headline").is_some_and(crate::support::failure::truthy) && s.get("urls").is_some_and(Value::is_array))
        else {
            return Err("incomplete question".into());
        };
        (kept(story), json!({}))
    } else {
        let (Some(a), Some(b)) = (answer["a"].as_object(), answer["b"].as_object()) else { return Err("incomplete question".into()) };
        if ![a, b].iter().all(|x| x.contains_key("headline") && x.contains_key("urls")) {
            return Err("incomplete question".into());
        }
        (kept(a), kept(b))
    };
    conn.execute(
        "INSERT INTO labels (kind, snapshot, a, b, answer, at, source) VALUES (?, ?, ?, ?, ?, ?, 'you')",
        params![kind, snapshot, db::json_text(&a), db::json_text(&b), value, t(now)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn counts(conn: &Connection, now: Time) -> Result<Value> {
    let today = now.with_hour(0).and_then(|n| n.with_minute(0)).and_then(|n| n.with_second(0)).and_then(|n| n.with_nanosecond(0)).unwrap();
    let today_n: i64 = conn.query_row("SELECT count(*) FROM labels WHERE source = 'you' AND at >= ?", [t(today)], |r| r.get(0))?;
    let total: i64 = conn.query_row("SELECT count(*) FROM labels WHERE source = 'you'", [], |r| r.get(0))?;
    Ok(json!({"today": today_n, "total": total}))
}

/// Drop snapshots over 30 days old that nothing was judged on.
/// Snapshots go after 30 days, or 90 when a swipe was made on one; one your answers on
/// /label were asked about is kept.
pub fn prune_snapshots(conn: &Connection, now: Time) -> Result<()> {
    let referenced = |sql: &str| -> Result<HashSet<String>> {
        let mut stmt = conn.prepare(sql)?;
        Ok(stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    };
    let judged = referenced("SELECT DISTINCT labels.snapshot FROM labels")?;
    let swiped = referenced("SELECT DISTINCT dismissed.snapshot FROM dismissed WHERE dismissed.snapshot IS NOT NULL")?;
    for name in names() {
        let keep = if swiped.contains(&name) { Duration::days(90) } else { Duration::days(30) };
        if !judged.contains(&name) && NAME.is_match(&name) && taken_at(&name).is_some_and(|at| at < now - keep) {
            std::fs::remove_file(snapshots_dir().join(format!("{name}.json.gz"))).ok();
        }
    }
    Ok(())
}
