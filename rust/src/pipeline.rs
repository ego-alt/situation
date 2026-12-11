//! One fetch: store new articles, regroup the last two days, score, tier.
//!
//! Stories are read into memory, regrouped, and written back in the order SQLAlchemy's
//! flushes write them, so new stories get the same ids: the new events inserted first,
//! then the stories that left the window deleted, then each new running story in turn.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use chrono::{Duration, NaiveDate, Timelike};
use indexmap::IndexMap;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::cluster::cluster;
use crate::db::{self, t};
use crate::geo::{locate, spots};
use crate::model::{Item, Place, Spot, Time};
use crate::news::{is_news, news_only};
use crate::score::{BACKGROUND, HEADLINE, MAJOR, assess, match_itn, need, rank_features, weights};
use crate::situations::{self, Topic};
use crate::sources::SOURCES;
use crate::py;

pub fn window() -> Duration {
    Duration::hours(48)
}
fn itn_fresh() -> Duration {
    Duration::hours(24)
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

/// A feed item as the fetcher gives it.
pub struct FeedItem {
    pub url: String,
    pub source: String,
    pub outlet: String,
    pub title: String,
    pub summary: Option<String>,
    pub published: Option<Time>,
    pub updated: Option<Time>,
    pub position: Option<i64>,
}

/// Insert new articles; for ones seen before, refresh their position and when last updated.
pub fn store(conn: &Connection, items: &[FeedItem]) -> Result<usize> {
    let tx = conn.unchecked_transaction()?;
    let mut added = 0;
    for item in items {
        let known: Option<(i64, Option<String>)> =
            tx.prepare_cached("SELECT id, updated FROM articles WHERE url = ?")?.query_row([&item.url], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        match known {
            None => {
                let s = article_spots(&item.title, item.summary.as_deref());
                tx.execute(
                    "INSERT INTO articles (url, source, outlet, title, summary, published, position, fetched, spots, updated) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![
                        item.url, item.source, if item.outlet.is_empty() { &item.source } else { &item.outlet },
                        item.title, item.summary, item.published.map(t), item.position, t(db::now_utc()),
                        db::json_text(&serde_json::to_value(&s)?), item.updated.map(t)
                    ],
                )?;
                added += 1;
            }
            Some((id, updated)) => {
                tx.prepare_cached("UPDATE articles SET position = ? WHERE id = ?")?.execute(params![item.position, id])?;
                if let Some(u) = item.updated
                    && db::opt_time(updated).is_none_or(|old| u > old)
                {
                    tx.execute("UPDATE articles SET updated = ? WHERE id = ?", params![t(u), id])?;
                }
            }
        }
    }
    tx.commit()?;
    Ok(added)
}

/// The cities and regions an article names, worked out once when it's stored.
pub fn article_spots(title: &str, summary: Option<&str>) -> Vec<Spot> {
    spots(&format!("{title}. {}", summary.unwrap_or("")))
}

/// An article row, as the page and the situations read it.
#[derive(Clone, Debug)]
pub struct Article {
    pub id: i64,
    pub url: String,
    pub source: String,
    pub outlet: String,
    pub title: String,
    pub summary: Option<String>,
    pub published: Option<Time>,
    pub updated: Option<Time>,
    pub position: Option<i64>,
    pub fetched: Option<Time>,
    pub spots: Option<Vec<Spot>>,
}

pub const ARTICLE_COLUMNS: &str =
    "articles.id, articles.url, articles.source, articles.outlet, articles.title, articles.summary, articles.published, \
     articles.updated, articles.position, articles.fetched, articles.spots";

pub fn article_row(r: &rusqlite::Row) -> rusqlite::Result<Article> {
    let spots: Option<String> = r.get(10)?;
    Ok(Article {
        id: r.get(0)?,
        url: r.get(1)?,
        source: r.get(2)?,
        outlet: r.get(3)?,
        title: r.get(4)?,
        summary: r.get(5)?,
        published: db::opt_time(r.get(6)?),
        updated: db::opt_time(r.get(7)?),
        position: r.get(8)?,
        fetched: db::opt_time(r.get(9)?),
        spots: spots.and_then(|s| serde_json::from_str(&s).ok()),
    })
}

impl Article {
    pub fn as_item(&self) -> Item {
        Item {
            id: self.id,
            source: self.source.clone(),
            outlet: self.outlet.clone(),
            title: self.title.clone(),
            summary: self.summary.clone(),
            url: self.url.clone(),
            position: self.position,
            published: self.published.or(self.fetched).unwrap_or_else(db::now_utc),
        }
    }
}

/// The articles being grouped: out in the last two days (or fetched, when undated).
pub fn in_window(conn: &Connection, now: Time) -> Result<Vec<Article>> {
    let since = t(now - window());
    let sql = format!(
        "SELECT {ARTICLE_COLUMNS} FROM articles WHERE articles.published >= ? OR articles.published IS NULL AND articles.fetched >= ?"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![since, since], article_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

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
    fn new(running: bool, now: Time) -> Story {
        Story {
            id: None, headline: String::new(), tier: BACKGROUND, score: 0.0, outlets: 0, leads: 0, itn: None, iso: None,
            place: None, lat: None, lon: None, x: None, y: None, first_seen: Some(now), newest: None, closed: false,
            shown: false, running, run_id: None, articles: vec![],
        }
    }
    /// Its headline, tier and score from a regrouping (the only place a tier is set).
    fn rank(&mut self, headline: String, tier: &'static str, score: f64) {
        self.headline = headline;
        self.tier = tier;
        self.score = score;
        self.shown = self.shown || tier != BACKGROUND;
    }
    fn set_place(&mut self, place: Option<&Place>) {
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

/// Each story's article ids, as the Python app reads a story's articles back: by the
/// story_articles key, so article id order (SQLAlchemy reloads a story once a regrouping
/// has let go of it, and the page and the situations see that order, not the group's).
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

fn insert_story(conn: &Connection, s: &mut Story) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO stories (headline, tier, score, outlets, leads, itn, iso, place, lat, lon, x, y, first_seen, newest, \
         closed, running, run_id, shown) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?
    .execute(params![s.headline, s.tier, s.score, s.outlets, s.leads, s.itn, s.iso, s.place, s.lat, s.lon, s.x, s.y,
                s.first_seen.map(t), s.newest.map(t), s.closed, s.running, s.run_id, s.shown])?;
    s.id = Some(conn.last_insert_rowid());
    Ok(())
}

fn update_story(conn: &Connection, s: &Story) -> Result<()> {
    conn.prepare_cached(
        "UPDATE stories SET headline = ?, tier = ?, score = ?, outlets = ?, leads = ?, itn = ?, iso = ?, place = ?, lat = ?, \
         lon = ?, x = ?, y = ?, first_seen = ?, newest = ?, closed = ?, running = ?, run_id = ?, shown = ? WHERE id = ?",
    )?
    .execute(params![s.headline, s.tier, s.score, s.outlets, s.leads, s.itn, s.iso, s.place, s.lat, s.lon, s.x, s.y,
                s.first_seen.map(t), s.newest.map(t), s.closed, s.running, s.run_id, s.shown, s.id])?;
    Ok(())
}

fn write_articles(conn: &Connection, s: &Story) -> Result<()> {
    conn.prepare_cached("DELETE FROM story_articles WHERE story_id = ?")?.execute([s.id])?;
    let mut stmt = conn.prepare_cached("INSERT OR IGNORE INTO story_articles (story_id, article_id) VALUES (?, ?)")?;
    for a in &s.articles {
        stmt.execute(params![s.id, a])?;
    }
    Ok(())
}

fn delete_story(conn: &Connection, s: &Story) -> Result<()> {
    conn.prepare_cached("DELETE FROM story_articles WHERE story_id = ?")?.execute([s.id])?;
    conn.prepare_cached("DELETE FROM stories WHERE id = ?")?.execute([s.id])?;
    Ok(())
}

/// Open stories by id, and which of them hold each article.
type Open = (IndexMap<i64, Story>, HashMap<i64, Vec<i64>>);

/// The open events, or the open running stories.
fn open(conn: &Connection, running: bool) -> Result<Open> {
    let stories = load_stories(conn, "WHERE stories.closed = 0 AND stories.running = ?", [running])?;
    let mut holding: HashMap<i64, Vec<i64>> = HashMap::new();
    for s in &stories {
        for a in &s.articles {
            holding.entry(*a).or_default().push(s.id.unwrap());
        }
    }
    Ok((stories.into_iter().map(|s| (s.id.unwrap(), s)).collect(), holding))
}

/// Which story a group continues (it has at least half of its articles), if any.
fn carry_over(group: &[Item], holding: &HashMap<i64, Vec<i64>>, claimed: &mut HashSet<i64>) -> Option<i64> {
    let mut shared: IndexMap<i64, usize> = IndexMap::new();
    for a in group {
        for sid in holding.get(&a.id).map(Vec::as_slice).unwrap_or(&[]) {
            if !claimed.contains(sid) {
                *shared.entry(*sid).or_insert(0) += 1;
            }
        }
    }
    let best = py::max_by(shared.iter(), |(sid, n)| (**n, **sid)).map(|(s, n)| (*s, *n));
    match best {
        Some((sid, n)) if n * 2 >= group.len() => {
            claimed.insert(sid);
            Some(sid)
        }
        _ => None,
    }
}

/// The stories no longer in the window: closed if they were ever shown (they were on the
/// page, so they keep their ids), else deleted.
fn retire(conn: &Connection, gone: impl Iterator<Item = Story>) -> Result<()> {
    for mut s in gone {
        if s.shown {
            s.closed = true;
            update_story(conn, &s)?;
        } else {
            delete_story(conn, &s)?;
        }
    }
    Ok(())
}

pub struct Itn {
    pub items: Vec<String>,
    pub ongoing: Vec<String>,
}

/// Regroup the window's articles into stories, carrying each over from the last round where
/// it continues one; returns every story it made, the events first, then the running stories.
///
/// Written in the order SQLAlchemy's flush writes them, so new stories get the same ids: the
/// new events inserted, the rest updated, the stories that left the window closed or deleted,
/// then each running story in turn.
pub fn regroup(conn: &Connection, now: Time, itn: Option<&Itn>) -> Result<Vec<Story>> {
    let tx = conn.unchecked_transaction()?;
    let mut articles = in_window(&tx, now)?;
    for a in &mut articles {
        if a.spots.is_none() {
            let s = article_spots(&a.title, a.summary.as_deref());
            tx.execute("UPDATE articles SET spots = ? WHERE id = ?", params![db::json_text(&serde_json::to_value(&s)?), a.id])?;
            a.spots = Some(s);
        }
    }
    let every: Vec<Item> = articles.iter().map(Article::as_item).collect();
    let mut items = news_only(&every);
    let day_start = now - situations::day();
    let day: Vec<Item> = every.iter().filter(|a| a.published >= day_start).cloned().collect();
    let usual = usual_words(&tx, now)?;
    let topics = situations::topics(&day, &usual.0, usual.1);
    if !topics.is_empty() {
        let kept: HashSet<i64> = items.iter().map(|a| a.id).collect();
        let extra: Vec<Item> = every
            .iter()
            .filter(|a| {
                !kept.contains(&a.id)
                    && is_news(a)
                    && topics.iter().any(|tp| situations::matches(&situations::words(&a.title, a.summary()), tp))
            })
            .cloned()
            .collect();
        items.extend(extra);
    }
    let latest;
    let itn = match itn {
        Some(i) => i,
        None => {
            latest = latest_itn(&tx)?;
            &latest
        }
    };
    let groups: Vec<Vec<Item>> = cluster(&items).into_iter().map(|g| g.into_iter().map(|i| items[i].clone()).collect()).collect();
    let matched = match_itn(&groups, &itn.items, 0.2);
    let first_seen = itn_first_seen(&tx)?;
    let today = now - shown_span();
    let active = items.iter().filter(|i| i.published >= today).map(|i| i.outlet()).collect::<HashSet<_>>().len();
    let (mut old, holding) = open(&tx, false)?;
    let mut claimed = HashSet::new();
    let mut events: Vec<Story> = vec![];
    for (k, group) in groups.iter().enumerate() {
        let mut story = match carry_over(group, &holding, &mut claimed) {
            Some(sid) => old[&sid].clone(),
            None => Story::new(false, now),
        };
        let place = locate(group);
        let item = matched.get(&k);
        let fresh = item.is_some_and(|i| now - first_seen.get(i).copied().unwrap_or(now) <= itn_fresh());
        let a = assess(group, place.as_ref(), item.map(String::as_str), now, fresh, Some(active));
        story.rank(a.headline, a.tier, a.score);
        story.outlets = a.outlets as i64;
        story.leads = a.leads as i64;
        story.itn = a.itn;
        story.newest = Some(a.newest);
        story.set_place(place.as_ref());
        story.articles = group.iter().map(|i| i.id).collect();
        story.run_id = None;
        events.push(story);
    }
    let carried: Vec<bool> = events.iter().map(|s| s.id.is_some()).collect();
    for s in events.iter_mut().filter(|s| s.id.is_none()) {
        insert_story(&tx, s)?;
    }
    for (s, &was) in events.iter().zip(&carried) {
        if was {
            update_story(&tx, s)?;
        }
        write_articles(&tx, s)?;
    }
    old.retain(|id, _| !claimed.contains(id));
    retire(&tx, old.into_values())?;
    let runs = regroup_running(&tx, &groups, &mut events, &topics, now, active)?;
    for s in events.iter().filter(|s| s.run_id.is_some()) {
        update_story(&tx, s)?;
    }
    tx.commit()?;
    events.extend(runs);
    Ok(events)
}

fn regroup_running(
    conn: &Connection,
    groups: &[Vec<Item>],
    events: &mut [Story],
    topics: &[Topic],
    now: Time,
    active: usize,
) -> Result<Vec<Story>> {
    let (mut old, holding) = open(conn, true)?;
    let mut claimed = HashSet::new();
    let mut out = vec![];
    for f in situations::find(groups, topics) {
        let union: Vec<Item> = f.events.iter().flat_map(|&k| groups[k].iter().cloned()).collect();
        let mut story = match carry_over(&union, &holding, &mut claimed) {
            Some(sid) => old[&sid].clone(),
            None => Story::new(true, now),
        };
        let place = locate(&union);
        let a = assess(&union, place.as_ref(), None, now, true, Some(active));
        let event_groups: Vec<&Vec<Item>> = f.events.iter().map(|&k| &groups[k]).collect();
        let (tier, score) = running_tier(&a, &event_groups, now, active);
        story.rank(f.name.clone(), tier, score);
        story.outlets = a.outlets as i64;
        story.leads = a.leads as i64;
        story.itn = None;
        story.newest = Some(a.newest);
        story.set_place(place.as_ref());
        story.articles = union.iter().map(|i| i.id).collect();
        if story.id.is_none() { insert_story(conn, &mut story)? } else { update_story(conn, &story)? }
        write_articles(conn, &story)?;
        for &k in &f.events {
            events[k].run_id = story.id;
        }
        out.push(story);
    }
    old.retain(|id, _| !claimed.contains(id));
    retire(conn, old.into_values())?;
    Ok(out)
}

const RUNNING_FLASH_OUTLETS: i64 = 8;
const RUNNING_FLASH_DEVELOPMENTS: usize = 3;
fn recent() -> Duration {
    Duration::hours(12)
}

/// A running story's tier and score: as fresh as its newest developments.
fn running_tier(a: &crate::score::Assessment, events: &[&Vec<Item>], now: Time, active: usize) -> (&'static str, f64) {
    let moving = events
        .iter()
        .filter(|g| situations::outlets(g.iter()) >= 2 && now - g.iter().map(|x| x.published).max().unwrap() <= recent())
        .count();
    let mut parts = a.parts.clone();
    if moving > 0 {
        parts.freshness = 1.0;
    }
    let score = py::round(py::fsum(weights().iter().zip(rank_features(&parts)).map(|(w, x)| w * x)), 2);
    let mut tier = a.tier;
    if tier != BACKGROUND && moving >= RUNNING_FLASH_DEVELOPMENTS && a.outlets as i64 >= need(RUNNING_FLASH_OUTLETS, Some(active)) {
        tier = MAJOR;
    } else if tier == BACKGROUND && moving >= RUNNING_FLASH_DEVELOPMENTS {
        tier = HEADLINE;
    }
    (tier, score)
}

type Usual = Arc<(HashMap<String, f64>, usize)>;

/// What usual_words has worked out: each whole day's counts (a day that's over doesn't
/// change), and the fortnight's, by the hour it ends (pipeline._days and _usual).
struct UsualCache {
    days: std::collections::BTreeMap<NaiveDate, Usual>,
    usual: Option<(Time, Usual)>,
}

static USUAL: Mutex<UsualCache> = Mutex::new(UsualCache { days: std::collections::BTreeMap::new(), usual: None });

/// How the fortnight before the last day used each word (situations.baseline), worked out
/// once an hour: the whole days in it counted once each, the part days at its ends afresh.
fn usual_words(conn: &Connection, now: Time) -> Result<Usual> {
    let end = now - situations::day();
    let end = end.with_minute(0).and_then(|e| e.with_second(0)).and_then(|e| e.with_nanosecond(0)).unwrap();
    let mut cache = USUAL.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((at, usual)) = &cache.usual
        && *at == end
    {
        return Ok(usual.clone());
    }
    let start = end - Duration::days(situations::BASELINE_DAYS);
    let mut total: HashMap<String, f64> = HashMap::new();
    let mut days = 0;
    let mut whole = HashSet::new();
    let mut d = start.date_naive();
    while d <= end.date_naive() {
        let midnight = situations::midnight(d);
        let (lo, hi) = (start.max(midnight), end.min(midnight + Duration::days(1)));
        let part = if lo == midnight && hi == midnight + Duration::days(1) {
            whole.insert(d);
            match cache.days.get(&d) {
                Some(c) => Some(c.clone()),
                None => {
                    let c = Arc::new(counted(conn, lo, hi)?);
                    cache.days.insert(d, c.clone());
                    Some(c)
                }
            }
        } else if lo < hi {
            Some(Arc::new(counted(conn, lo, hi)?))
        } else {
            None
        };
        if let Some(part) = part {
            for (k, v) in &part.0 {
                *total.entry(k.clone()).or_insert(0.0) += v;
            }
            days += part.1;
        }
        d += Duration::days(1);
    }
    cache.days.retain(|d, _| whole.contains(d));
    let usual = Arc::new((total, days));
    cache.usual = Some((end, usual.clone()));
    Ok(usual)
}

/// situations.baseline over the articles out from `start` to `end`.
fn counted(conn: &Connection, start: Time, end: Time) -> Result<(HashMap<String, f64>, usize)> {
    let mut stmt = conn.prepare(
        "SELECT articles.title, articles.summary, articles.published FROM articles \
         WHERE articles.published >= ? AND articles.published < ?",
    )?;
    let rows: Vec<(String, Option<String>, Option<String>)> =
        stmt.query_map(params![t(start), t(end)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    let texts: Vec<(String, String, NaiveDate)> = rows
        .into_iter()
        .filter_map(|(ti, s, p)| Some((ti, s.unwrap_or_default(), db::opt_time(p)?.date_naive())))
        .collect();
    Ok(situations::baseline(texts.iter().map(|(a, b, c)| (a.as_str(), b.as_str(), *c))))
}

pub fn latest_itn(conn: &Connection) -> Result<Itn> {
    let row: Option<(String, String)> = conn
        .query_row("SELECT items, ongoing FROM itn_snapshots ORDER BY fetched DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let strings = |s: &str| -> Vec<String> { serde_json::from_str(s).unwrap_or_default() };
    Ok(match row {
        Some((items, ongoing)) => Itn { items: strings(&items), ongoing: strings(&ongoing) },
        None => Itn { items: vec![], ongoing: vec![] },
    })
}

/// When each "In the news" item first appeared.
fn itn_first_seen(conn: &Connection) -> Result<HashMap<String, Time>> {
    let mut stmt = conn.prepare("SELECT items, fetched FROM itn_snapshots ORDER BY fetched")?;
    let mut seen = HashMap::new();
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))? {
        let (items, fetched) = row?;
        let Some(at) = db::opt_time(fetched) else { continue };
        for item in serde_json::from_str::<Vec<String>>(&items).unwrap_or_default() {
            seen.entry(item).or_insert(at);
        }
    }
    Ok(seen)
}

/// Keep a copy of "In the news" when it changes.
pub fn save_itn(conn: &Connection, itn: &Itn, now: Time) -> Result<()> {
    if itn.items.is_empty() {
        return Ok(());
    }
    let last = latest_itn(conn)?;
    if last.items != itn.items || last.ongoing != itn.ongoing {
        conn.execute(
            "INSERT INTO itn_snapshots (fetched, items, ongoing) VALUES (?, ?, ?)",
            params![t(now), db::json_text(&json!(itn.items)), db::json_text(&json!(itn.ongoing))],
        )?;
    }
    Ok(())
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
