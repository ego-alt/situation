//! Situation: an open-source intelligence wall for the home stack, in Rust.
//!
//!   situation serve                  the web server (and, in phase 3, the fetch loop)
//!   situation parity <snapshot.json> [--models DIR] [--out FILE]
//!                                    one test snapshot through the pipeline, written as
//!                                    parity/dump.py writes the Python app's, to compare

#![allow(clippy::type_complexity)]

mod cluster;
mod db;
mod dispatch;
mod embed;
mod geo;
mod learn;
mod model;
mod news;
mod ongoing;
mod page;
mod paths;
mod pipeline;
mod projection;
mod py;
mod score;
mod signals;
mod situations;
mod sources;
mod text;
mod web;

use std::path::PathBuf;

use anyhow::{Context, Result};
use serde_json::{Value, json};

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn root() -> PathBuf {
    std::env::var_os("SITUATION_ROOT").map(PathBuf::from).unwrap_or_else(|| {
        // the repo when run from rust/, else the folder the binary is in
        let here = std::env::current_dir().unwrap();
        if here.join("static").is_dir() { here } else { here.parent().map(PathBuf::from).unwrap_or(here) }
    })
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("parity") => parity(&args),
        Some("parity-db") => parity_db(&args),
        Some("check") => {
            let root = root();
            let instance = std::env::var_os("SITUATION_INSTANCE").map(PathBuf::from).unwrap_or_else(|| root.join("instance"));
            paths::init(root, instance, arg(&args, "--models").map(PathBuf::from));
            println!("embedding model at {}: {}", paths::embed().display(), if embed::available() { "loaded" } else { "MISSING" });
            for name in ["news", "rank", "place", "meaning"] {
                println!("model {name}: {}", if learn::load(name).is_some() { "saved" } else { "none (hand rules)" });
            }
            Ok(())
        }
        Some("serve") | None => {
            let root = root();
            let instance = std::env::var_os("SITUATION_INSTANCE").map(PathBuf::from).unwrap_or_else(|| root.join("instance"));
            paths::init(root, instance, arg(&args, "--models").map(PathBuf::from));
            web::serve(arg(&args, "--port").and_then(|p| p.parse().ok()).unwrap_or(8000))
        }
        Some(other) => anyhow::bail!("unknown command {other}: serve, parity or check"),
    }
}

/// One snapshot through the pipeline, as parity/dump.py runs the Python app's.
fn parity(args: &[String]) -> Result<()> {
    let snapshot = PathBuf::from(args.get(2).context("parity <snapshot.json>")?);
    let tmp = std::env::temp_dir().join(format!("situation-parity-{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    paths::init(root(), tmp.clone(), Some(arg(args, "--models").map(PathBuf::from).unwrap_or_else(|| tmp.join("models"))));
    let data: Value = serde_json::from_str(&std::fs::read_to_string(&snapshot)?)?;
    let taken = data["taken"].as_str().context("taken")?;
    let now = chrono::DateTime::parse_from_rfc3339(taken).context("taken")?.to_utc();
    let mut seen = std::collections::HashSet::new();
    let mut items = vec![];
    for i in data["items"].as_array().context("items")? {
        let url = i["url"].as_str().unwrap_or("").to_string();
        if !seen.insert(url.clone()) {
            continue;
        }
        let source = i["source"].as_str().unwrap_or("").to_string();
        let outlet = sources::by_key(&source).map(|s| s.outlet.to_string()).unwrap_or_else(|| source.clone());
        items.push(pipeline::FeedItem {
            url,
            outlet,
            source,
            title: i["title"].as_str().unwrap_or("").to_string(),
            summary: i["summary"].as_str().map(str::to_string),
            published: i["published"].as_str().and_then(|p| chrono::DateTime::parse_from_rfc3339(p).ok()).map(|d| d.to_utc()),
            updated: None,
            position: i["position"].as_i64(),
        });
    }
    let strings = |v: &Value| -> Vec<String> { v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default() };
    let itn = pipeline::Itn { items: strings(&data["itn"]["items"]), ongoing: strings(&data["itn"]["ongoing"]) };
    let conn = db::open(&tmp.join("ref.db"))?;
    let (result, _) = pipeline::run(&conn, &items, &itn, now)?;
    let body: Value = serde_json::from_str(&page::publish(&conn, now)?)?;
    let out = json!({
        "snapshot": snapshot.file_name().unwrap().to_string_lossy(),
        "now": data["taken"],
        "run": {"fetched": result.fetched, "new": result.new, "stories": result.stories, "shown": result.shown},
        "articles": dump_articles(&conn)?,
        "stories": dump_stories(&conn)?,
        "page": body,
    });
    let text = serde_json::to_string_pretty(&out)?;
    match arg(args, "--out") {
        Some(path) => std::fs::write(path, text)?,
        None => println!("{text}"),
    }
    std::fs::remove_dir_all(&tmp).ok();
    Ok(())
}

/// One regrouping and the page on a copy of a real database, as parity/dump.py --db does.
fn parity_db(args: &[String]) -> Result<()> {
    let path = PathBuf::from(args.get(2).context("parity-db <copy of situation.db> --now <ISO>")?);
    let now = chrono::DateTime::parse_from_rfc3339(&arg(args, "--now").context("--now")?)?.to_utc();
    let instance = path.parent().map(PathBuf::from).unwrap_or_default();
    paths::init(root(), instance.clone(), Some(arg(args, "--models").map(PathBuf::from).unwrap_or_else(|| instance.join("no-models"))));
    let conn = db::open(&path)?;
    pipeline::regroup(&conn, now, None)?;
    pipeline::tally(&conn, now)?;
    let body: Value = serde_json::from_str(&page::publish(&conn, now)?)?;
    let out = json!({"now": now.to_rfc3339(), "stories": dump_stories(&conn)?, "page": body});
    std::fs::write(arg(args, "--out").context("--out")?, serde_json::to_string_pretty(&out)?)?;
    Ok(())
}

fn dump_articles(conn: &rusqlite::Connection) -> Result<Vec<Value>> {
    let mut stmt = conn.prepare(&format!("SELECT {} FROM articles ORDER BY articles.url", pipeline::ARTICLE_COLUMNS))?;
    let rows = stmt.query_map([], pipeline::article_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .iter()
        .map(|a| {
            let item = a.as_item();
            json!({
                "url": a.url,
                "is_news": news::is_news(&item),
                "formats": news::formats(&a.title, a.summary.as_deref().unwrap_or(""), &a.url),
                "clean_title": score::clean_title(&a.title),
                "is_headline": score::is_headline(&a.title),
                "mentions": geo::mentions(&a.title).into_iter().map(|(i, k)| json!([i, k])).collect::<Vec<_>>(),
                "spots": a.spots,
            })
        })
        .collect())
}

fn dump_stories(conn: &rusqlite::Connection) -> Result<Vec<Value>> {
    let stories = pipeline::load_stories(conn, "ORDER BY stories.id", [])?;
    let ids: Vec<i64> = stories.iter().flat_map(|s| s.articles.iter().copied()).collect();
    let arts = ongoing::articles_by_id(conn, &ids)?;
    let urls = |s: &pipeline::Story| {
        let mut u: Vec<String> = s.articles.iter().filter_map(|id| arts.get(id)).map(|a| a.url.clone()).collect();
        u.sort();
        u
    };
    let by_id: std::collections::HashMap<i64, &pipeline::Story> = stories.iter().map(|s| (s.id.unwrap(), s)).collect();
    let mut out: Vec<(bool, Vec<String>, Value)> = stories
        .iter()
        .map(|s| {
            let u = urls(s);
            let run = s.run_id.and_then(|r| by_id.get(&r)).map(|p| urls(p).into_iter().take(1).collect::<Vec<_>>());
            let v = json!({
                "urls": u, "headline": s.headline, "tier": s.tier, "score": s.score, "outlets": s.outlets,
                "leads": s.leads, "itn": s.itn, "iso": s.iso, "place": s.place, "lat": s.lat, "lon": s.lon,
                "x": s.x, "y": s.y, "closed": s.closed, "shown": s.shown, "running": s.running, "run": run,
            });
            (s.running, u, v)
        })
        .collect();
    out.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    Ok(out.into_iter().map(|(_, _, v)| v).collect())
}
