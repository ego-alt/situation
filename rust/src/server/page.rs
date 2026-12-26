//! The page's data: today's stories with their sources and places, the long-running
//! situations, the disaster signals and how the feeds are doing. Made up after each fetch and
//! kept as the JSON text it's served as.

use std::collections::HashMap;

use anyhow::Result;
use chrono::{Duration, NaiveDateTime};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};

use crate::geo;
use crate::engine::{momentum, ongoing, pipeline};
use crate::engine::local;
use crate::engine::model::{Item, Time};
use crate::engine::pipeline::{Article, Story};
use crate::engine::tier::{Tier, clean_title, is_headline};
use crate::engine::text::tokens;
use crate::geo::projection::project;
use crate::ingest::signals;
use crate::sources::by_key;
use crate::support::{db, failure};
use crate::support::db::t;

/// The stories a country's card counts, those from before the tiers had these names too.
const SERIOUS: &str = "stories.tier NOT IN ('background', 'none', 'routine', 'local')";
const DEVELOPMENTS: usize = 5;
const SPOTS: usize = 8;
const OPENING_CHARS: usize = 300;

/// A moment as the page sends it: ISO 8601 with "+00:00", microseconds when it has them.
pub fn iso(at: Option<Time>) -> Value {
    match at {
        None => Value::Null,
        Some(t) if t.timestamp_subsec_micros() == 0 => json!(t.format("%Y-%m-%dT%H:%M:%S+00:00").to_string()),
        Some(t) => json!(t.format("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string()),
    }
}

fn spot(s: &crate::engine::model::Spot, extra: &[(&str, Value)]) -> Value {
    let (x, y) = project(s.lon, s.lat);
    let mut m = Map::new();
    m.insert("name".into(), json!(s.name));
    m.insert("iso".into(), json!(s.iso));
    m.insert("kind".into(), json!(s.kind));
    m.insert("x".into(), json!(x));
    m.insert("y".into(), json!(y));
    m.insert("lat".into(), json!(s.lat));
    m.insert("lon".into(), json!(s.lon));
    for (k, v) in extra {
        m.insert((*k).into(), v.clone());
    }
    Value::Object(m)
}

/// The page as it stands at `now`.
pub fn build(conn: &Connection, now: Time) -> Result<Value> {
    let shown = pipeline::on_screen(conn, now)?;
    let itn = pipeline::latest_itn(conn)?;
    let ids: Vec<i64> = shown.iter().flat_map(|s| s.articles.iter().copied()).collect();
    let articles = pipeline::articles_by_id(conn, &ids)?;
    let mut stories = vec![];
    for s in &shown {
        stories.push(story(conn, s, &articles, now)?);
    }
    let ongoing: Vec<Value> = ongoing::wars(conn, &itn.ongoing, now)?
        .iter()
        .map(|w| {
            let track: Vec<Value> = w.track.iter().map(|tr| spot(&tr.spot, &[("n", json!(tr.n)), ("last", iso(Some(tr.last)))])).collect();
            json!({"topic": w.topic, "isos": w.isos, "track": track})
        })
        .collect();
    let count = |tier: Tier| shown.iter().filter(|s| s.tier == tier).count();
    Ok(json!({
        "fetched": iso(pipeline::last_fetch_ok(conn)?),
        "stories": stories,
        "ongoing": ongoing,
        "itn": itn.items,
        "signals": signals_json(conn, now, &shown, &articles)?,
        "sources": pipeline::source_health(conn, now)?,
        "counts": {
            "flash": count(Tier::Flash), "priority": count(Tier::Priority), "local": count(Tier::Local), "routine": count(Tier::Routine),
        },
    }))
}

/// Make the page up and keep it, as its JSON text.
pub fn publish(conn: &Connection, now: Time) -> Result<String> {
    let body = serde_json::to_string(&build(conn, now)?)?;
    conn.execute(
        "INSERT INTO pages (id, made, body) VALUES (1, ?, ?) ON CONFLICT(id) DO UPDATE SET made = excluded.made, body = excluded.body",
        params![t(now), body],
    )?;
    Ok(body)
}

/// The page as last made up (now, the first time).
pub fn published(conn: &Connection, now: Time) -> Result<String> {
    let body: Option<String> = conn.query_row("SELECT body FROM pages WHERE id = 1", [], |r| r.get(0)).optional()?;
    match body {
        Some(b) => Ok(b),
        None => publish(conn, now),
    }
}

/// A country's card: its capital, leader and time zone, and when it was last in the news here.
pub fn country(conn: &Connection, iso_code: &str, now: Time) -> Result<Option<Value>> {
    let Some(mut card) = geo::country(iso_code) else { return Ok(None) };
    let code = card["iso"].as_str().unwrap_or(iso_code).to_string();
    let n: i64 = conn.query_row(
        &format!("SELECT count(*) FROM stories WHERE stories.iso = ? AND {SERIOUS} AND stories.newest >= ?"),
        params![code, t(now - Duration::days(30))],
        |r| r.get(0),
    )?;
    let last: Option<(String, Option<String>, i64)> = conn
        .query_row(
            &format!("SELECT headline, newest, id FROM stories WHERE stories.iso = ? AND {SERIOUS} ORDER BY stories.newest DESC LIMIT 1"),
            [&code],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    card.insert("stories_30d".into(), json!(n));
    card.insert(
        "last".into(),
        last.map_or(Value::Null, |(h, at, id)| json!({"headline": h, "at": iso(db::opt_time(at)), "id": id})),
    );
    Ok(Some(Value::Object(card)))
}

fn story(conn: &Connection, s: &Story, articles: &HashMap<i64, Article>, now: Time) -> Result<Value> {
    let mut arts: Vec<&Article> = s.articles.iter().filter_map(|id| articles.get(id)).collect();
    let min = NaiveDateTime::MIN.and_utc();
    arts.sort_by_key(|a| std::cmp::Reverse(a.published.or(a.fetched).unwrap_or(min)));
    let mut seen = std::collections::HashSet::new();
    let mut sources = vec![];
    for a in &arts {
        if !seen.insert(a.source.clone()) {
            continue;
        }
        let src = by_key(&a.source);
        let revised = match (a.updated, a.published) {
            (Some(u), Some(p)) if (u - p).num_microseconds().unwrap() as f64 / 1e6 > 600.0 => Some(u),
            _ => None,
        };
        let outlet = src.map_or(a.source.clone(), |src| src.name.to_string());
        sources.push(json!({"outlet": outlet, "title": clean_title(&a.title), "url": a.url,
                            "published": iso(a.published.or(a.fetched)), "updated": iso(revised)}));
    }
    let spots = story_spots(s, &arts);
    let (x, y) = match (s.lat, s.lon) {
        (Some(lat), Some(lon)) => {
            let (x, y) = project(lon, lat);
            (json!(x), json!(y))
        }
        _ => (json!(s.x), json!(s.y)),
    };
    let zone = {
        let here = spots.iter().find(|p| p["iso"].as_str() == s.iso.as_deref());
        match here {
            Some(p) => geo::timezone(s.iso.as_deref(), Some((p["lat"].as_f64().unwrap(), p["lon"].as_f64().unwrap()))),
            None => geo::timezone(s.iso.as_deref(), None),
        }
    };
    let reports = s.reports(articles);
    let mut out = json!({
        "id": s.id, "headline": s.headline, "tier": s.tier.name(), "impact": s.impact().name(), "outlets": s.outlets,
        "joined": momentum::joined(&reports, now), "breaking": momentum::breaking(s.impact(), &reports, now),
        "itn": s.itn, "iso": s.iso, "place": s.place, "x": x, "y": y,
        "newest": iso(s.newest), "first_seen": iso(s.first_seen), "sources": sources,
        "spots": spots, "zone": zone, "also": another(s, &sources),
    });
    if s.tier == Tier::Local {
        out["opening"] = opening(&arts);
    }
    if s.running {
        let events = pipeline::load_stories(
            conn,
            "WHERE stories.run_id = ? ORDER BY stories.outlets DESC, stories.newest DESC",
            [s.id],
        )?;
        let shown: Vec<Value> = events
            .iter()
            .filter(|e| is_headline(&e.headline))
            .take(DEVELOPMENTS)
            .map(|e| json!({"id": e.id, "headline": e.headline, "outlets": e.outlets, "newest": iso(e.newest)}))
            .collect();
        let o = out.as_object_mut().unwrap();
        o.insert("running".into(), json!(true));
        o.insert("events".into(), json!(events.len()));
        o.insert("developments".into(), json!(shown));
    }
    Ok(out)
}

/// The cities and regions a story's articles name, most named first.
fn story_spots(s: &Story, arts: &[&Article]) -> Vec<Value> {
    // the articles in the story's own order (the page's newest-first order is for its sources)
    let mut counts: indexmap::IndexMap<(String, String), (crate::engine::model::Spot, usize)> = indexmap::IndexMap::new();
    let ordered: Vec<&&Article> = s.articles.iter().filter_map(|id| arts.iter().find(|a| a.id == *id)).collect();
    for a in &ordered {
        for sp in a.spots.as_deref().unwrap_or(&[]) {
            counts.entry((sp.name.clone(), sp.iso.clone())).or_insert((sp.clone(), 0)).1 += 1;
        }
    }
    let texts: Vec<String> = ordered.iter().map(|a| format!("{}. {}", a.title, a.summary.as_deref().unwrap_or(""))).collect();
    let people = geo::surnames(texts.iter().map(String::as_str));
    let mut ranked: Vec<(crate::engine::model::Spot, usize)> = counts
        .into_iter()
        .filter(|((name, iso_code), (_, n))| (Some(iso_code.as_str()) == s.iso.as_deref() || *n >= 2) && !people.contains(name))
        .map(|(_, v)| v)
        .collect();
    ranked.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    ranked.truncate(SPOTS);
    ranked.iter().map(|(sp, n)| spot(sp, &[("n", json!(n))])).collect()
}

/// A title that moves the story on: shares some of the headline's words, not most, and if it
/// names countries, none more plainly than the story's (the grouping lets in reports of other events).
pub(crate) fn develops(title: &str, headline: &str, iso: Option<&str>) -> bool {
    let named = geo::places(title);
    let here = iso.and_then(|iso| named.get(iso)).copied().unwrap_or(0.0);
    if iso.is_some() && named.values().any(|&n| n > here) {
        return false;
    }
    let share = shared(title, headline);
    0.0 < share && share < 0.5
}

/// How much of the shorter title's words the other has, 0 to 1.
fn shared(title: &str, headline: &str) -> f64 {
    let (a, b) = (tokens(title), tokens(headline));
    let both = a.keys().filter(|w| b.contains_key(*w)).count();
    both as f64 / a.len().min(b.len()).max(1) as f64
}

/// The line under a story's headline: another newsroom's, the newest that moves the story on,
/// or else the one that repeats the least (in Chinese, whose words aren't told apart, the newest).
fn another(s: &Story, sources: &[Value]) -> Value {
    let title = |src| failure::s(src, "title");
    let others: Vec<&Value> = sources.iter().filter(|src| title(src) != s.headline && is_headline(title(src))).collect();
    let repeats = |src| match shared(title(src), &s.headline) {
        0.0 => 1.0,   // about something else
        n => n,
    };
    others
        .iter()
        .find(|src| develops(title(src), &s.headline, s.iso.as_deref()))
        .or_else(|| others.iter().min_by(|a, b| repeats(a).total_cmp(&repeats(b))))
        .map_or(Value::Null, |src| json!({"title": src["title"], "outlet": src["outlet"], "at": src["published"], "url": src["url"]}))
}

/// How a Hong Kong story begins, in the report it goes by.
fn opening(arts: &[&Article]) -> Value {
    let reports: Vec<Item> = arts.iter().map(|a| a.as_item()).collect();
    let text: String = local::lead(&reports).map_or("", |a| a.summary()).chars().take(OPENING_CHARS).collect();
    json!((!text.is_empty()).then_some(text))
}

fn signals_json(conn: &Connection, now: Time, shown: &[Story], articles: &HashMap<i64, Article>) -> Result<Vec<Value>> {
    let mut out = vec![];
    for g in signals::current(conn, now)? {
        let story = shown.iter().find(|s| {
            s.iso == g.iso && {
                let mut text = vec![s.headline.clone()];
                text.extend(s.articles.iter().filter_map(|id| articles.get(id)).map(|a| a.title.clone()));
                signals::about(&g, &text.join(" "))
            }
        });
        let first = story.and_then(|s| s.articles.iter().filter_map(|id| articles.get(id)?.published).min());
        let lead = match first {
            Some(f) if g.kind == "EQ" || g.kind == "VO" => {
                let minutes = (f - g.started).num_microseconds().unwrap() as f64 / 1e6 / 60.0;
                Some(minutes.round_ties_even() as i64)
            }
            _ => None,
        };
        let (x, y) = project(g.lon, g.lat);
        out.push(json!({
            "id": g.id, "source": g.source, "kind": g.kind, "level": g.level, "title": g.title,
            "place": g.place, "iso": g.iso, "x": x, "y": y, "magnitude": g.magnitude,
            "started": iso(Some(g.started)), "ended": iso(Some(g.ended)), "url": g.url,
            "story_id": story.and_then(|s| s.id), "lead": lead.filter(|l| *l > 0),
        }));
    }
    Ok(out)
}
