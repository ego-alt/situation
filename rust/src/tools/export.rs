//! What the Python tools need from the engine, written out so they need no engine of their own:
//!
//!   situation export news <out.json.gz>
//!       every article labelled news or not (the ground truth's windows, the test set; and
//!       news-train.json.gz, for training only), with the news model's inputs as the app
//!       computes them: the rules' evidence and verdict, the outlet and url tokens, the meaning
//!       vector.
//!       tools/fit_news.py fits the model on it.
//!   situation export week <db> [--week 2026-W44] <out.json>
//!       a week's two windows from a copy of the database, each with its articles bundled
//!       loosely alike (so no story spans two bundles), for tools/label_week.py to ask Claude.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use anyhow::{Context, Result, bail};
use chrono::{Datelike, Duration, NaiveDate, TimeZone, Utc};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};

use crate::engine::news;
use crate::engine::model::Item;
use crate::ml::embed;
use crate::reader::labels::read_snapshot;
use crate::sources::outlets::by_key;
use crate::support::cli::arg;
use crate::tools::groundtruth;
use crate::tools::groundtruth::{piece, read_gz};

pub fn run(args: &[String]) -> Result<()> {
    match args.get(2).map(String::as_str) {
        Some("news") => news_command(args.get(3).context("situation export news <out.json.gz>")?),
        Some("week") => week_command(args),
        _ => bail!("situation export <news|week> ..."),
    }
}

// ---------- the news model's data ----------

fn row(a: &Item, set: &str, not_news: bool, vector: &[f32]) -> Value {
    json!({
        "url": a.url, "source": a.source, "set": set, "piece": piece(&a.title), "not_news": not_news,
        "rules_drop": !news::is_news(a), "video": news::video_page(&a.title, &a.url),
        "evidence": news::evidence(a), "tokens": news::url_tokens(a), "vector": vector,
    })
}

fn news_command(out: &str) -> Result<()> {
    let dir = groundtruth::directory();
    let mut articles: Vec<(Item, String, bool)> = vec![];
    for w in groundtruth::windows(&dir, groundtruth::KEEP_WEEKS)? {
        for a in &w.snapshot.items {
            let google = by_key(&a.source).is_some_and(|s| s.via_google);
            if let Some(&is_news) = w.news.get(&a.url)
                && !(google && crate::ingest::fetch::topic_page(&a.title))
            {
                articles.push((a.clone(), w.name.clone(), !is_news));
            }
        }
    }
    let test = articles.len();
    let train = dir.join("news-train.json.gz");
    if train.exists() {
        let store = read_gz(&train)?;
        for (n, a) in store["articles"].as_object().into_iter().flatten().map(|(_, a)| a).enumerate() {
            let item = Item {
                id: n as i64,
                source: a["source"].as_str().unwrap_or("").into(),
                outlet: a["source"].as_str().unwrap_or("").into(),
                title: a["title"].as_str().unwrap_or("").into(),
                summary: a["summary"].as_str().map(str::to_string),
                url: a["url"].as_str().unwrap_or("").into(),
                position: None,
                published: Utc::now(),
            };
            // video pages aren't news: the rule, not the labeller
            let is_news = a["news"].as_bool().unwrap_or(false) && !news::video_page(&item.title, &item.url);
            articles.push((item, "extra".into(), !is_news));
        }
    }
    let texts: Vec<String> = articles.iter().map(|(a, _, _)| news::meaning_text(a)).collect();
    let vectors = embed::encode(&texts).context("no embedding model: fetch it as the Dockerfile does")?;
    let rows: Vec<Value> = articles.iter().zip(&vectors).map(|((a, set, not_news), v)| row(a, set, *not_news, v)).collect();
    let body = json!({ "evidence": news::evidence_names(), "articles": rows });
    let mut gz = flate2::write::GzEncoder::new(std::fs::File::create(out)?, flate2::Compression::default());
    gz.write_all(serde_json::to_string(&body)?.as_bytes())?;
    gz.finish()?;
    println!("wrote {out}: {test} test articles from the ground truth, {} for training only", articles.len() - test);
    Ok(())
}

// ---------- a week to label ----------

const WINDOW_HOURS: i64 = 48;
/// Windows end Wednesday and Sunday at 03:00 UTC.
const ENDS: [(chrono::Weekday, u32); 2] = [(chrono::Weekday::Wed, 3), (chrono::Weekday::Sun, 3)];
const BUNDLE: f64 = 0.15; // word likeness that puts two articles in one bundle
const MEANING: f32 = 0.55; // ...or meaning likeness
const MAX_BUNDLE: usize = 80; // bigger bundles are cut again, a little stricter

fn last_full_week() -> String {
    let d = (Utc::now() - Duration::days(7)).date_naive().iso_week();
    format!("{}-W{:02}", d.year(), d.week())
}

fn week_command(args: &[String]) -> Result<()> {
    let db = args.get(3).context("situation export week <db> [--week W] <out.json>")?;
    let out = args.last().filter(|o| o.ends_with(".json")).context("the last argument: where to write, a .json file")?;
    let week = arg(args, "--week").unwrap_or_else(last_full_week);
    let (year, number) = week.split_once("-W").and_then(|(y, n)| Some((y.parse().ok()?, n.parse().ok()?))).context("a week like 2026-W44")?;
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut windows = serde_json::Map::new();
    for (weekday, hour) in ENDS {
        let day = NaiveDate::from_isoywd_opt(year, number, weekday).context("no such week")?;
        let taken = Utc.from_utc_datetime(&day.and_hms_opt(hour, 0, 0).unwrap());
        let window = window(&conn, taken)?;
        if window["items"].as_array().map_or(0, Vec::len) < 20 {
            continue;
        }
        let snapshot = read_snapshot(&window)?;
        let names: HashMap<&str, &str> = snapshot.items.iter().map(|a| (a.url.as_str(), by_key(&a.source).map_or(a.outlet.as_str(), |s| s.name))).collect();
        let articles: Vec<Value> = snapshot
            .items
            .iter()
            .map(|a| json!({"url": a.url, "outlet": names[a.url.as_str()], "title": a.title, "summary": a.summary, "published": crate::server::page::iso(Some(a.published))}))
            .collect();
        let bundles: Vec<Vec<&str>> = bundles(&snapshot.items, BUNDLE).into_iter().map(|b| b.into_iter().map(|i| snapshot.items[i].url.as_str()).collect()).collect();
        windows.insert(taken.format("%Y-%m-%dT%H%M").to_string(), json!({"window": window, "articles": articles, "bundles": bundles}));
    }
    let countries: Vec<&str> = crate::geo::TABLE.countries.keys().map(String::as_str).collect();
    std::fs::write(out, serde_json::to_string(&json!({"week": week, "windows": windows, "countries": countries}))?)?;
    println!("wrote {out}: {week}, {} windows", windows_len(Path::new(out))?);
    Ok(())
}

fn windows_len(path: &Path) -> Result<usize> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    Ok(v["windows"].as_object().map_or(0, |w| w.len()))
}

/// The 48 hours of articles up to `taken`, and the "In the news" seen last before it, as a
/// snapshot holds them.
fn window(conn: &Connection, taken: chrono::DateTime<Utc>) -> Result<Value> {
    let from = crate::support::db::t(taken - Duration::hours(WINDOW_HOURS));
    let to = crate::support::db::t(taken);
    let mut stmt = conn.prepare(
        "SELECT source, title, url, summary, position, coalesce(published, fetched) FROM articles \
         WHERE coalesce(published, fetched) > ? AND coalesce(published, fetched) <= ?",
    )?;
    let items: Vec<Value> = stmt
        .query_map([&from, &to], |r| {
            let at: String = r.get(5)?;
            Ok(json!({"source": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?, "url": r.get::<_, String>(2)?,
                      "summary": r.get::<_, Option<String>>(3)?, "position": r.get::<_, Option<i64>>(4)?,
                      "published": crate::server::page::iso(crate::support::db::opt_time(Some(at)))}))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let itn: Option<(String, String)> = conn
        .query_row("SELECT items, ongoing FROM itn_snapshots WHERE fetched <= ? ORDER BY fetched DESC LIMIT 1", [&to], |r| Ok((r.get(0)?, r.get(1)?)))
        .ok();
    let itn = match itn {
        Some((items, ongoing)) => json!({"items": serde_json::from_str::<Value>(&items)?, "ongoing": serde_json::from_str::<Value>(&ongoing)?}),
        None => json!({"items": [], "ongoing": []}),
    };
    Ok(json!({"taken": crate::server::page::iso(Some(taken)), "items": items, "itn": itn}))
}

/// Indexes of articles loosely alike, by words or by meaning, so a story never spans two
/// bundles; a bundle too big to ask about at once is cut again, a little stricter.
fn bundles(items: &[Item], threshold: f64) -> Vec<Vec<usize>> {
    use crate::engine::text::{cosine, document, tfidf};
    let vectors = tfidf(&items.iter().map(|a| document(&a.title, a.summary())).collect::<Vec<_>>());
    let meaning = embed::encode(&items.iter().map(|a| embed::text(&a.title, a.summary())).collect::<Vec<_>>());
    let mut parent: Vec<usize> = (0..items.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut index: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, v) in vectors.iter().enumerate() {
        for t in v.keys() {
            index.entry(t).or_default().push(i);
        }
    }
    for (i, v) in vectors.iter().enumerate() {
        let near: HashSet<usize> = v.keys().flat_map(|t| index[t.as_str()].iter().copied()).filter(|&j| j > i).collect();
        for j in near {
            if cosine(v, &vectors[j]) >= threshold {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                parent[a] = b;
            }
        }
    }
    if let Some(m) = &meaning {
        let cut = MEANING + (threshold - BUNDLE) as f32;
        for i in 0..items.len() {
            for j in i + 1..items.len() {
                if embed::dot(&m[i], &m[j]) >= cut {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    parent[a] = b;
                }
            }
        }
    }
    let mut groups: indexmap::IndexMap<usize, Vec<usize>> = indexmap::IndexMap::new();
    for i in 0..items.len() {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut out = vec![];
    for g in groups.into_values() {
        if g.len() > MAX_BUNDLE && threshold < 0.6 {
            let part: Vec<Item> = g.iter().map(|&i| items[i].clone()).collect();
            out.extend(bundles(&part, threshold + 0.05).into_iter().map(|b| b.into_iter().map(|i| g[i]).collect()));
        } else if g.len() >= 2 {
            out.push(g);
        }
    }
    out
}
