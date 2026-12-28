//! Regrouping: the window's articles into events and running stories, matched to the open
//! ones they continue so a story keeps its id, and tiered; the rest closed.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use chrono::{Duration, NaiveDate, Timelike};
use indexmap::IndexMap;
use rusqlite::{Connection, params};

use crate::engine::situations;
use crate::engine::answers::{Answer, FollowUp};
use crate::engine::cluster;
use crate::engine::{answers, judge, local, merge, split};
use crate::engine::model::{Item, Time};
use crate::engine::news::{is_news, news_only};
use crate::engine::situations::Topic;
use crate::engine::text::{Terms, main_country};
use crate::engine::tier::{Tier, clean_title, headline, is_feature, match_itn, world};
use crate::sources::is_local;
use crate::support::common::{self, Counter};
use crate::support::{db, llm};
use crate::support::db::t;

use super::articles::{Article, in_window};
use super::itn::latest_itn;
use super::shown_span;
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

/// The story a group continues (it has at least half of its articles), if any.
fn carry_over(group: &[Item], old: &IndexMap<i64, Story>, holding: &HashMap<i64, Vec<i64>>, claimed: &mut HashSet<i64>) -> Option<Story> {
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
            old.get(&sid).cloned()
        }
        _ => None,
    }
}

/// A story and its articles, new or carried over.
fn write_story(conn: &Connection, s: &mut Story) -> Result<()> {
    if s.id.is_none() { insert_story(conn, s)? } else { update_story(conn, s)? }
    write_articles(conn, s)
}

fn ids(group: &[Item]) -> Vec<i64> {
    group.iter().map(|i| i.id).collect()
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

/// Take out of their running stories the closed events an open one has taken over: an event
/// that regroups under a new id is closed, and would show its headline twice. Those closed by
/// leaving the window stay, as their running story's history.
fn unlink_taken_over(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "UPDATE stories SET run_id = NULL WHERE closed = 1 AND run_id IS NOT NULL AND id IN (
           SELECT old.story_id FROM story_articles old
           JOIN story_articles new ON new.article_id = old.article_id AND new.story_id != old.story_id
           JOIN stories open ON open.id = new.story_id AND open.closed = 0 AND open.running = 0)",
    )?;
    Ok(())
}

/// The rules' groups as the model has read them: split, then merged. A merged story that grows is
/// read like any other, so its split holds too.
fn as_read(groups: Vec<Vec<Item>>, splits: &[Answer], merges: &[Answer], terms: fn(&Item) -> Terms) -> Vec<Vec<Item>> {
    let single = split::apply(groups, splits, terms);
    split::apply(merge::apply(single, merges), splits, terms)
}

/// Regroup the window's articles into stories, carrying each over from the last round where
/// it continues one; returns every story it made, the events first, then the running stories.
///
/// Written in one fixed order, so new stories' ids are the same from run to run: the events,
/// the stories that left the window closed or deleted, then each running story in turn.
pub fn regroup(conn: &Connection, now: Time) -> Result<Vec<Story>> {
    let tx = conn.unchecked_transaction()?;
    let articles = in_window(&tx, now)?;
    let (own, every): (Vec<Item>, Vec<Item>) = articles.iter().map(Article::as_item).partition(|a| is_local(&a.source));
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
    let model = llm::model();
    let splits = answers::load(&tx, model.as_ref(), split::RUBRIC)?;
    let merges = answers::load(&tx, model.as_ref(), merge::RUBRIC)?;
    let follow_ups = answers::follow_ups(&tx, model.as_ref(), merge::RUBRIC)?;
    let groups = as_read(cluster::groups(&items), &splits, &merges, cluster::terms);
    let matched = match_itn(&groups, &latest_itn(&tx)?.items);
    let (mut old, holding) = open(&tx, false)?;
    let mut claimed = HashSet::new();
    let mut events: Vec<Story> = vec![];
    let verdicts = judge::load(&tx, model.as_ref(), judge::RUBRIC)?;
    for (k, group) in groups.iter().enumerate() {
        let mut story = carry_over(group, &old, &holding, &mut claimed).unwrap_or_else(|| Story::new(false, now));
        let verdict = judge::verdict(&ids(group), &verdicts);
        let country = verdict.map_or_else(|| main_country(group), |v| v.iso.clone());
        let tier = world(group, verdict.map(|v| v.tier), now);
        story.fill(group, headline(group, country.as_deref(), now), tier, country.as_deref());
        story.itn = matched.get(&k).cloned();
        story.run_id = None;
        events.push(story);
    }
    let today: Vec<Item> = own.into_iter().filter(|a| a.published >= now - shown_span() && !is_feature(&a.title)).collect();
    let verdicts = judge::load(&tx, model.as_ref(), local::RUBRIC)?;
    let world = groups.len();
    let mut every = groups;
    for group in as_read(local::groups(&today), &splits, &merges, local::pairs) {
        let mut story = carry_over(&group, &old, &holding, &mut claimed).unwrap_or_else(|| Story::new(false, now));
        story.fill(&group, clean_title(&local::lead(&group).unwrap().title), Tier::Local, Some("HK"));
        story.reach = judge::verdict(&ids(&group), &verdicts).map(|v| v.tier);
        events.push(story);
        every.push(group);
    }
    for s in &mut events {
        write_story(&tx, s)?;
    }
    old.retain(|id, _| !claimed.contains(id));
    retire(&tx, old.into_values())?;
    unlink_taken_over(&tx)?;
    let runs = regroup_running(&tx, &every, world, &mut events, &topics, &follow_ups, now)?;
    for s in events.iter().filter(|s| s.run_id.is_some()) {
        update_story(&tx, s)?;
    }
    tx.commit()?;
    events.extend(runs);
    Ok(events)
}

/// Regroup the running stories (situations::find) and mark their events. `groups` are the
/// events', the first `world` of them the world's.
fn regroup_running(
    conn: &Connection,
    groups: &[Vec<Item>],
    world: usize,
    events: &mut [Story],
    topics: &[Topic],
    follow_ups: &[FollowUp],
    now: Time,
) -> Result<Vec<Story>> {
    let headlines: Vec<String> = events.iter().map(|e| e.headline.clone()).collect();
    let found = situations::find(groups, world, &headlines, topics, &merge::among(groups, follow_ups));
    let (mut old, holding) = open(conn, true)?;
    let mut claimed = HashSet::new();
    let mut out = vec![];
    for situations::Found { name, events: members } in found {
        let union: Vec<Item> = members.iter().flat_map(|&k| groups[k].iter().cloned()).collect();
        let mut story = carry_over(&union, &old, &holding, &mut claimed).unwrap_or_else(|| Story::new(true, now));
        let gravest = members.iter().map(|&k| events[k].tier).min().unwrap_or(Tier::None);
        let mut countries = Counter::new();
        for iso in members.iter().filter_map(|&k| events[k].iso.clone()) {
            *countries.entry(iso).or_insert(0.0) += 1.0;
        }
        story.fill(&union, name, gravest, common::most_common(&countries).map(|(iso, _)| iso));
        story.reach = members.iter().filter_map(|&k| events[k].reach).min();
        write_story(conn, &mut story)?;
        for &k in &members {
            events[k].run_id = story.id;
        }
        out.push(story);
    }
    old.retain(|id, _| !claimed.contains(id));
    retire(conn, old.into_values())?;
    Ok(out)
}

type Usual = Arc<(HashMap<String, f64>, usize)>;

/// What usual_words has worked out: each whole day's counts (a day that's over doesn't
/// change), and the fortnight's, by the hour it ends.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_taken_over_by_an_open_one_leaves_its_running_story() {
        let conn = db::open(std::path::Path::new(":memory:")).unwrap();
        conn.execute_batch(
            "INSERT INTO articles (id, url, source, title, fetched) VALUES (1, 'a', 'ap', 'x', '2026-12-28'), (2, 'b', 'ap', 'y', '2026-12-28');
             INSERT INTO stories (id, headline, tier, outlets, closed, running, run_id) VALUES
               (10, 'run', 'priority', 2, 0, 1, NULL), (11, 'new', 'priority', 2, 0, 0, 10),
               (12, 'taken over', 'priority', 2, 1, 0, 10), (13, 'aged out', 'priority', 2, 1, 0, 10);
             INSERT INTO story_articles VALUES (11, 1), (12, 1), (13, 2);",
        )
        .unwrap();
        unlink_taken_over(&conn).unwrap();
        let linked: Vec<i64> =
            conn.prepare("SELECT id FROM stories WHERE run_id = 10 ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(linked, [11, 13]);
    }
}

