//! One fetch: store new articles, regroup the last two days, score, tier.
//!
//! Stories are read into memory, regrouped, and written back in one fixed order, so new
//! stories' ids are the same from run to run: the new events inserted first, then the
//! stories that left the window deleted, then each new running story in turn.

mod articles;
mod itn;
mod regroup;
mod stories;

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
pub use articles::{ARTICLE_COLUMNS, Article, FeedItem, article_row, article_spots, in_window, store};
pub use itn::{Itn, latest_itn, save_itn};
pub use regroup::regroup;
pub use stories::{STORY_COLUMNS, Story, load_stories, story_article_ids, story_row, tier_of};

pub fn window() -> Duration {
    Duration::hours(48)
}

pub fn shown_span() -> Duration {
    Duration::hours(24)
}

pub const MAX_SHOWN: usize = 10;

fn silent_after() -> Duration {
    Duration::hours(6)
}

fn keep() -> Duration {
    Duration::days(30)
}


/// {"ok", "total", "silent": [names]}: news feeds with nothing for 6 hours.
pub fn source_health(conn: &Connection, now: Time) -> Result<Value> {
    let mut stmt = conn.prepare("SELECT \"key\", last_try, last_ok FROM source_status")?;
    let rows: HashMap<String, (Option<Time>, Option<Time>)> = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, (db::opt_time(r.get(1)?), db::opt_time(r.get(2)?)))))?
        .collect::<rusqlite::Result<_>>()?;
    let silent: Vec<&str> = SOURCES
        .iter()
        .filter(|s| {
            rows.get(s.key).is_some_and(|(tried, ok)| tried.is_some() && ok.is_none_or(|ok| now - ok > silent_after()))
        })
        .map(|s| s.name)
        .collect();
    Ok(json!({"ok": SOURCES.len() - silent.len(), "total": SOURCES.len(), "silent": silent}))
}

/// The last time a news feed returned items.
pub fn last_fetch_ok(conn: &Connection) -> Result<Option<Time>> {
    let keys: Vec<String> = SOURCES.iter().map(|s| format!("'{}'", s.key)).collect();
    let v: Option<String> = conn.query_row(
        &format!("SELECT max(source_status.last_ok) FROM source_status WHERE source_status.\"key\" IN ({})", keys.join(", ")),
        [],
        |r| r.get(0),
    )?;
    Ok(db::opt_time(v))
}

/// Today's stories at Headline or above, best first, capped at MAX_SHOWN; and how many cleared.
pub fn on_screen(conn: &Connection, now: Time) -> Result<(Vec<Story>, usize)> {
    let cleared = load_stories(
        conn,
        "WHERE stories.tier != ? AND stories.closed IS 0 AND stories.newest >= ? AND stories.run_id IS NULL ORDER BY stories.score DESC",
        params![BACKGROUND, t(now - shown_span())],
    )?;
    let n = cleared.len();
    Ok((cleared.into_iter().take(MAX_SHOWN).collect(), n))
}

/// Remember the most stories shown at once today.
pub fn tally(conn: &Connection, now: Time) -> Result<()> {
    let (shown, cleared) = on_screen(conn, now)?;
    let day = db::date(now.date_naive());
    let old: Option<(i64, i64, i64)> = conn
        .query_row("SELECT major, headline, cleared FROM day_tallies WHERE day = ?", [&day], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    let (m, h, c) = old.unwrap_or((0, 0, 0));
    let major = shown.iter().filter(|s| s.tier == MAJOR).count() as i64;
    let headline = shown.iter().filter(|s| s.tier != MAJOR).count() as i64;
    conn.execute(
        "INSERT INTO day_tallies (day, major, headline, cleared) VALUES (?, ?, ?, ?) \
         ON CONFLICT(day) DO UPDATE SET major = excluded.major, headline = excluded.headline, cleared = excluded.cleared",
        params![day, m.max(major), h.max(headline), c.max(cleared as i64)],
    )?;
    Ok(())
}

/// Forget the articles, the "In the news" copies and the closed stories older than KEEP.
pub fn prune(conn: &Connection, now: Time) -> Result<()> {
    let cutoff = t(now - keep());
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM articles WHERE fetched < ?", [&cutoff])?;
    tx.execute("DELETE FROM itn_snapshots WHERE fetched < ?", [&cutoff])?;
    tx.execute("DELETE FROM stories WHERE closed = 1 AND newest < ?", [&cutoff])?;
    tx.execute(
        "DELETE FROM story_articles WHERE article_id NOT IN (SELECT id FROM articles) OR story_id NOT IN (SELECT id FROM stories)",
        [],
    )?;
    tx.commit()?;
    Ok(())
}

pub struct RunResult {
    pub fetched: usize,
    pub new: usize,
    pub stories: usize,
    /// at Headline or above (the page shows the best MAX_SHOWN of them)
    pub cleared: usize,
}

/// One round: store, keep "In the news", regroup, tally.
pub fn run(conn: &Connection, items: &[FeedItem], itn: &Itn, now: Time) -> Result<RunResult> {
    let added = store(conn, items)?;
    save_itn(conn, itn, now)?;
    let stories = regroup(conn, now, if itn.items.is_empty() { None } else { Some(itn) })?;
    tally(conn, now)?;
    Ok(RunResult { fetched: items.len(), new: added, stories: stories.len(), cleared: stories.iter().filter(|s| s.tier != BACKGROUND).count() })
}
