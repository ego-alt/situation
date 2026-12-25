//! One fetch: store new articles (articles.rs), regroup the last two days (regroup.rs),
//! tier, and write the stories back (stories.rs); Wikipedia's "In the news" beside it
//! (itn.rs). Here, the round itself and what the page reads of it.
//!
//! Stories are read into memory, regrouped, and written back in one fixed order, so new
//! stories' ids are the same from run to run: the events first, then the stories that
//! left the window deleted, then each running story in turn.

mod articles;
mod itn;
mod regroup;
mod stories;

use std::collections::HashMap;

use anyhow::Result;
use chrono::Duration;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use crate::engine::model::Time;
use crate::engine::tier::Tier;
use crate::sources::outlets::FEEDS;
use crate::support::db;
use crate::support::db::t;

pub use articles::{ARTICLE_COLUMNS, Article, FeedItem, article_row, store};
pub use itn::{Itn, latest_itn, save_itn};
pub use regroup::regroup;
pub use stories::{Story, load_stories};

pub fn window() -> Duration {
    Duration::hours(48)
}

pub fn shown_span() -> Duration {
    Duration::hours(24)
}

/// How many LOCAL and ROUTINE stories the page shows; every FLASH and PRIORITY.
const MOST: usize = 8;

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
    let silent: Vec<&str> = FEEDS
        .iter()
        .filter(|s| {
            rows.get(s.key).is_some_and(|(tried, ok)| tried.is_some() && ok.is_none_or(|ok| now - ok > silent_after()))
        })
        .map(|s| s.name)
        .collect();
    Ok(json!({"ok": FEEDS.len() - silent.len(), "total": FEEDS.len(), "silent": silent}))
}

/// The last time a news feed returned items.
pub fn last_fetch_ok(conn: &Connection) -> Result<Option<Time>> {
    let keys: Vec<String> = FEEDS.iter().map(|s| format!("'{}'", s.key)).collect();
    let v: Option<String> = conn.query_row(
        &format!("SELECT max(source_status.last_ok) FROM source_status WHERE source_status.\"key\" IN ({})", keys.join(", ")),
        [],
        |r| r.get(0),
    )?;
    Ok(db::opt_time(v))
}

const TODAY: &str = "stories.closed IS 0 AND stories.newest >= ?";

/// Today's stories as the page has them, tier by tier: the most carried first, then the newest.
pub fn on_screen(conn: &Connection, now: Time) -> Result<Vec<Story>> {
    let mut today = load_stories(
        conn,
        &format!("WHERE {TODAY} AND stories.tier != ? AND stories.run_id IS NULL ORDER BY stories.outlets DESC, stories.newest DESC"),
        params![t(now - shown_span()), Tier::None],
    )?;
    today.sort_by_key(|s| s.tier);
    let mut seen: HashMap<Tier, usize> = HashMap::new();
    today.retain(|s| {
        let n = seen.entry(s.tier).or_default();
        *n += 1;
        *n <= MOST || matches!(s.tier, Tier::Flash | Tier::Priority)
    });
    Ok(today)
}

/// The world's events today that two outlets bear out, to be judged, the most carried first.
pub fn to_judge(conn: &Connection, now: Time) -> Result<Vec<Story>> {
    load_stories(
        conn,
        &format!("WHERE {TODAY} AND stories.running = 0 AND stories.outlets > 1 AND stories.tier != ? ORDER BY stories.outlets DESC, stories.id"),
        params![t(now - shown_span()), Tier::Local],
    )
}

/// Forget the articles, the "In the news" copies and the closed stories older than KEEP.
pub fn prune(conn: &Connection, now: Time) -> Result<()> {
    let cutoff = t(now - keep());
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM articles WHERE fetched < ?", [&cutoff])?;
    tx.execute("DELETE FROM reviews WHERE at < ?", [t(now - window())])?;
    tx.execute("DELETE FROM verdicts WHERE at < ?", [t(now - window())])?;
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
    /// on the page
    pub shown: usize,
}

/// One round: store, keep "In the news", regroup.
pub fn run(conn: &Connection, items: &[FeedItem], itn: &Itn, now: Time) -> Result<RunResult> {
    let added = store(conn, items)?;
    save_itn(conn, itn, now)?;
    let stories = regroup(conn, now)?;
    Ok(RunResult { fetched: items.len(), new: added, stories: stories.len(), shown: on_screen(conn, now)?.len() })
}
