//! Each test snapshot (parity/snapshots/) through the whole pipeline, written out as
//! parity/reference/ holds it: rust/tests/parity.rs checks the pipeline still gives exactly
//! that. A deliberate change writes them again. And where the memory goes.

use std::path::PathBuf;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use crate::geo;
use crate::engine::{news, ongoing, pipeline, score};
use crate::ml::{embed, learn};
use crate::server::page;
use crate::sources::outlets;
use crate::support::{db, paths};
use crate::support::cli::arg;

/// One snapshot through the pipeline, written as parity/reference/ holds them.
pub fn snapshot(args: &[String]) -> Result<()> {
    let snapshot = PathBuf::from(args.get(2).context("parity <snapshot.json>")?);
    let tmp = std::env::temp_dir().join(format!("situation-parity-{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    paths::init(paths::app_folder(), tmp.clone(), Some(arg(args, "--models").map(PathBuf::from).unwrap_or_else(|| tmp.join("models"))));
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
        let outlet = outlets::by_key(&source).map(|s| s.outlet.to_string()).unwrap_or_else(|| source.clone());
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
    let result = pipeline::run(&conn, &items, &itn, now)?;
    let body: Value = serde_json::from_str(&page::publish(&conn, now)?)?;
    let out = json!({
        "snapshot": snapshot.file_name().unwrap().to_string_lossy(),
        "now": data["taken"],
        "run": {"fetched": result.fetched, "new": result.new, "stories": result.stories, "shown": result.cleared},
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

/// Where the memory goes: the peak resident size after loading each part, then a
/// regrouping and the page on the instance's database.
pub fn memory(args: &[String]) -> Result<()> {
    // where the memory goes: peak resident size after loading each part
    paths::from_env(args);
    let peak = || {
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
        u.ru_maxrss as f64 / if cfg!(target_os = "macos") { 1048576.0 } else { 1024.0 }
    };
    println!("start {:.1} MB", peak());
    println!("embedding {} {:.1} MB", embed::available(), peak());
    let _ = embed::encode(&["Russia strikes Kyiv power plants".to_string()]);
    println!("encoded one {:.1} MB", peak());
    let _ = geo::mentions("France and Germany");
    println!("countries {:.1} MB", peak());
    let _ = geo::spots("Protests in Lyon and Limoges");
    println!("gazetteer {:.1} MB", peak());
    let _ = learn::load("news");
    println!("news model {:.1} MB", peak());
    let conn = db::open(&paths::instance().join("situation.db"))?;
    pipeline::regroup(&conn, db::now_utc(), None)?;
    println!("regroup {:.1} MB", peak());
    page::publish(&conn, db::now_utc())?;
    println!("publish {:.1} MB", peak());
    Ok(())
}
