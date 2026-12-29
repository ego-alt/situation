//! Regrouping: the window's articles into events and running stories, matched to the open
//! ones they continue so a story keeps its id, and tiered; the rest closed.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use indexmap::IndexMap;
use rusqlite::Connection;

use crate::engine::situations;
use crate::engine::answers::{Answer, Reading};
use crate::engine::cluster;
use crate::engine::{answers, follows, judge, local, merge, split};
use crate::engine::model::{Item, Time};
use crate::engine::news::news_only;
use crate::engine::text::{Terms, main_country};
use crate::engine::tier::{Tier, clean_title, headline, is_feature, match_itn, world};
use crate::sources::is_local;
use crate::support::common::{self, Counter};
use crate::support::llm;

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
    let items = news_only(&every);
    let model = llm::model();
    let splits = answers::load(&tx, model.as_ref(), split::RUBRIC)?;
    let merges = answers::load(&tx, model.as_ref(), merge::RUBRIC)?;
    let readings = answers::readings(&tx, model.as_ref(), follows::RUBRIC)?;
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
    let runs = regroup_running(&tx, &every, &mut events, &readings, now)?;
    for s in events.iter().filter(|s| s.run_id.is_some()) {
        update_story(&tx, s)?;
    }
    tx.commit()?;
    events.extend(runs);
    Ok(events)
}

/// Regroup the running stories (situations::find) and mark their events, `groups` the events'.
fn regroup_running(conn: &Connection, groups: &[Vec<Item>], events: &mut [Story], readings: &[Reading], now: Time) -> Result<Vec<Story>> {
    let headlines: Vec<String> = events.iter().map(|e| e.headline.clone()).collect();
    let found = situations::find(groups, &headlines, &follows::links(groups, readings));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::db;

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

