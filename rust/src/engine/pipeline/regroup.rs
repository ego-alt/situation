//! Regrouping: the window's articles into events and running stories, matched to the open
//! ones they continue so a story keeps its id, scored and tiered; the rest closed.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use chrono::{Duration, NaiveDate, Timelike};
use indexmap::IndexMap;
use rusqlite::{Connection, params};

use crate::engine::situations;
use crate::engine::cluster::cluster;
use crate::engine::review;
use crate::engine::model::{Item, Time};
use crate::engine::news::{is_news, news_only};
use crate::engine::score::{BACKGROUND, HEADLINE, MAJOR, assess, match_itn, need, rank_features, weights};
use crate::engine::situations::Topic;
use crate::geo::locate;
use crate::support::{common, db, llm};
use crate::support::db::t;

use super::shown_span;
use super::articles::{Article, article_spots, in_window};
use super::itn::{Itn, itn_first_seen, itn_fresh, latest_itn};
use super::stories::{Story, delete_story, insert_story, load_stories, update_story, write_articles};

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
    let best = common::max_by(shared.iter(), |(sid, n)| (**n, **sid)).map(|(s, n)| (*s, *n));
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

/// Regroup the window's articles into stories, carrying each over from the last round where
/// it continues one; returns every story it made, the events first, then the running stories.
///
/// Written in one fixed order, so new stories' ids are the same from run to run: the new
/// events inserted, the rest updated, the stories that left the window closed or deleted,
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
    let groups = review::apply(groups, &review::load(&tx, llm::model().as_ref())?);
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
fn running_tier(a: &crate::engine::score::Assessment, events: &[&Vec<Item>], now: Time, active: usize) -> (&'static str, f64) {
    let moving = events
        .iter()
        .filter(|g| situations::outlets(g.iter()) >= 2 && now - g.iter().map(|x| x.published).max().unwrap() <= recent())
        .count();
    let mut parts = a.parts.clone();
    if moving > 0 {
        parts.freshness = 1.0;
    }
    let score = common::round((weights().iter().zip(rank_features(&parts)).map(|(w, x)| w * x)).sum::<f64>(), 2);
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
