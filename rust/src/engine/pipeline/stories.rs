//! Stories as the database keeps them: read whole, and written back one way each.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use anyhow::Result;
use chrono::{Duration, NaiveDate, Timelike};
use indexmap::IndexMap;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use crate::engine::cluster::cluster;
use crate::support::db::{self, t};
use crate::geo::{locate, spots};
use crate::engine::model::{Item, Place, Spot, Time};
use crate::engine::news::{is_news, news_only};
use crate::engine::score::{BACKGROUND, HEADLINE, MAJOR, assess, match_itn, need, rank_features, weights};
use crate::engine::situations::{self, Topic};
use crate::sources::outlets::SOURCES;
use crate::support::common;

/// A story as read from and written to the stories table.
#[derive(Clone, Debug)]
pub struct Story {
    pub id: Option<i64>,
    pub headline: String,
    pub tier: &'static str,
    pub score: f64,
    pub outlets: i64,
    pub leads: i64,
    pub itn: Option<String>,
    pub iso: Option<String>,
    pub place: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub first_seen: Option<Time>,
    pub newest: Option<Time>,
    pub closed: bool,
    pub shown: bool,
    pub running: bool,
    pub run_id: Option<i64>,
    /// its articles' ids, most typical first
    pub articles: Vec<i64>,
}

pub const STORY_COLUMNS: &str = "stories.id, stories.headline, stories.tier, stories.score, stories.outlets, stories.leads, \
    stories.itn, stories.iso, stories.place, stories.lat, stories.lon, stories.x, stories.y, stories.first_seen, \
    stories.newest, stories.closed, stories.shown, stories.running, stories.run_id";

pub fn tier_of(s: &str) -> &'static str {
    match s {
        "major" => MAJOR,
        "headline" => HEADLINE,
        _ => BACKGROUND,
    }
}

pub fn story_row(r: &rusqlite::Row) -> rusqlite::Result<Story> {
    Ok(Story {
        id: Some(r.get(0)?),
        headline: r.get(1)?,
        tier: tier_of(&r.get::<_, String>(2)?),
        score: r.get(3)?,
        outlets: r.get(4)?,
        leads: r.get(5)?,
        itn: r.get(6)?,
        iso: r.get(7)?,
        place: r.get(8)?,
        lat: r.get(9)?,
        lon: r.get(10)?,
        x: r.get(11)?,
        y: r.get(12)?,
        first_seen: db::opt_time(r.get(13)?),
        newest: db::opt_time(r.get(14)?),
        closed: r.get(15)?,
        shown: r.get(16)?,
        running: r.get(17)?,
        run_id: r.get(18)?,
        articles: vec![],
    })
}

impl Story {
    pub(super) fn new(running: bool, now: Time) -> Story {
        Story {
            id: None, headline: String::new(), tier: BACKGROUND, score: 0.0, outlets: 0, leads: 0, itn: None, iso: None,
            place: None, lat: None, lon: None, x: None, y: None, first_seen: Some(now), newest: None, closed: false,
            shown: false, running, run_id: None, articles: vec![],
        }
    }
    /// Its headline, tier and score from a regrouping (the only place a tier is set).
    pub(super) fn rank(&mut self, headline: String, tier: &'static str, score: f64) {
        self.headline = headline;
        self.tier = tier;
        self.score = score;
        self.shown = self.shown || tier != BACKGROUND;
    }
    pub(super) fn set_place(&mut self, place: Option<&Place>) {
        if let Some(p) = place {
            self.iso = Some(p.iso.clone());
            self.place = Some(p.name.clone());
            self.lat = Some(p.lat);
            self.lon = Some(p.lon);
            self.x = Some(p.x);
            self.y = Some(p.y);
        }
    }
}

/// Each story's article ids, in article id order (the story_articles key), the order the
/// page and the situations see a story's articles in once a regrouping has let go of it.
pub fn story_article_ids(conn: &Connection, story_ids: &[i64]) -> Result<HashMap<i64, Vec<i64>>> {
    let mut out: HashMap<i64, Vec<i64>> = HashMap::new();
    if story_ids.is_empty() {
        return Ok(out);
    }
    let marks = vec!["?"; story_ids.len()].join(",");
    let mut stmt =
        conn.prepare(&format!("SELECT story_id, article_id FROM story_articles WHERE story_id IN ({marks}) ORDER BY story_id, article_id"))?;
    let rows = stmt.query_map(rusqlite::params_from_iter(story_ids), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
    for row in rows {
        let (s, a) = row?;
        out.entry(s).or_default().push(a);
    }
    Ok(out)
}

pub fn load_stories(conn: &Connection, sql_where: &str, p: impl rusqlite::Params) -> Result<Vec<Story>> {
    let mut stmt = conn.prepare(&format!("SELECT {STORY_COLUMNS} FROM stories {sql_where}"))?;
    let mut stories = stmt.query_map(p, story_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    let ids: Vec<i64> = stories.iter().filter_map(|s| s.id).collect();
    let arts = story_article_ids(conn, &ids)?;
    for s in &mut stories {
        s.articles = arts.get(&s.id.unwrap()).cloned().unwrap_or_default();
    }
    Ok(stories)
}

// ---------- the writes a regrouping makes ----------

pub(super) fn insert_story(conn: &Connection, s: &mut Story) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO stories (headline, tier, score, outlets, leads, itn, iso, place, lat, lon, x, y, first_seen, newest, \
         closed, running, run_id, shown) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?
    .execute(params![s.headline, s.tier, s.score, s.outlets, s.leads, s.itn, s.iso, s.place, s.lat, s.lon, s.x, s.y,
                s.first_seen.map(t), s.newest.map(t), s.closed, s.running, s.run_id, s.shown])?;
    s.id = Some(conn.last_insert_rowid());
    Ok(())
}

pub(super) fn update_story(conn: &Connection, s: &Story) -> Result<()> {
    conn.prepare_cached(
        "UPDATE stories SET headline = ?, tier = ?, score = ?, outlets = ?, leads = ?, itn = ?, iso = ?, place = ?, lat = ?, \
         lon = ?, x = ?, y = ?, first_seen = ?, newest = ?, closed = ?, running = ?, run_id = ?, shown = ? WHERE id = ?",
    )?
    .execute(params![s.headline, s.tier, s.score, s.outlets, s.leads, s.itn, s.iso, s.place, s.lat, s.lon, s.x, s.y,
                s.first_seen.map(t), s.newest.map(t), s.closed, s.running, s.run_id, s.shown, s.id])?;
    Ok(())
}

pub(super) fn write_articles(conn: &Connection, s: &Story) -> Result<()> {
    conn.prepare_cached("DELETE FROM story_articles WHERE story_id = ?")?.execute([s.id])?;
    let mut stmt = conn.prepare_cached("INSERT OR IGNORE INTO story_articles (story_id, article_id) VALUES (?, ?)")?;
    for a in &s.articles {
        stmt.execute(params![s.id, a])?;
    }
    Ok(())
}

pub(super) fn delete_story(conn: &Connection, s: &Story) -> Result<()> {
    conn.prepare_cached("DELETE FROM story_articles WHERE story_id = ?")?.execute([s.id])?;
    conn.prepare_cached("DELETE FROM stories WHERE id = ?")?.execute([s.id])?;
    Ok(())
}
