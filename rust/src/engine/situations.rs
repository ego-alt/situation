//! Stage 3 of the pipeline: running stories, events that are part of one thing. Two things link
//! events: a topic, words whose use suddenly bursts that many events share, and merge's
//! follow-ups, an event and what it led to. Events linked either way, however indirectly, are
//! one running story.
//!
//! Where words are iterated, it's in sorted order, which only decides ties (which of two
//! equally used words is a story's main word, say).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use chrono::{Duration, NaiveDate};
use indexmap::IndexMap;
use regex::Regex;

use crate::geo;
use crate::engine::model::{Item, Time};
use crate::engine::text::{STOPWORDS, countries, names, tokens};
use crate::geo::{ALIASES, alternates, place_names, places};
use crate::ml::embed;
use crate::support::common;
use crate::support::common::Counter;

pub const DAY_HOURS: i64 = 24;
pub const BASELINE_DAYS: i64 = 14;
const MIN_BASELINE_DAYS: usize = 7;
const MIN_ARTICLES: usize = 12;
const MIN_OUTLETS: usize = 6;
const MIN_LIFT: f64 = 3.0;
const COMMON_NAME: f64 = 15.0;
const TOGETHER: f64 = 0.4;
const OWN: f64 = 0.5;
const JOIN: f64 = 0.5;
const MIN_EVENTS: usize = 3;
const MIN_SHARED: usize = 2;
const DOMINANT: f64 = 0.7;
const NEAR: f32 = 0.45;

pub fn day() -> Duration {
    Duration::hours(DAY_HOURS)
}

static NOT_NAME: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    let mut s: HashSet<&str> = STOPWORDS.iter().copied().collect();
    s.extend(["since", "ahead", "during", "until", "against", "despite", "via", "per"]);
    s
});
const CALENDAR: &[&str] = &[
    "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", "tonight", "today", "yesterday",
    "weekend", "morning", "evening", "night", "week", "month",
];

pub fn outlets<'a>(group: impl IntoIterator<Item = &'a Item>) -> usize {
    group.into_iter().map(|a| a.source.as_str()).collect::<HashSet<_>>().len()
}

/// When each outlet reported, soonest first: of its reports, the one `pick` prefers.
pub fn reported(group: &[Item], pick: fn(Time, Time) -> Time) -> Vec<Time> {
    let mut by_outlet: HashMap<&str, Time> = HashMap::new();
    for a in group {
        by_outlet.entry(a.source.as_str()).and_modify(|at| *at = pick(*at, a.published)).or_insert(a.published);
    }
    let mut times: Vec<Time> = by_outlet.into_values().collect();
    times.sort();
    times
}

/// The terms an article uses: its title and the start of its summary.
pub fn words(title: &str, summary: &str) -> BTreeSet<String> {
    let mut w: BTreeSet<String> = tokens(title).into_keys().collect();
    w.extend(tokens(&common::first_words(summary, 40)).into_keys());
    w
}

/// How many articles used each term, and over how many days.
pub fn baseline<'a>(articles: impl IntoIterator<Item = (&'a str, &'a str, NaiveDate)>) -> (HashMap<String, f64>, usize) {
    let mut counts: HashMap<String, f64> = HashMap::new();
    let mut days = HashSet::new();
    for (title, summary, day) in articles {
        for t in words(title, summary) {
            *counts.entry(t).or_insert(0.0) += 1.0;
        }
        days.insert(day);
    }
    (counts, days.len())
}

/// {term: indexes of the day's articles using it} for each bursting term, in first-use order.
fn bursting(day: &[Item], usual: &HashMap<String, f64>, days: usize) -> IndexMap<String, BTreeSet<usize>> {
    let usual_rate = |t: &str| usual.get(t).copied().unwrap_or(0.0) / days as f64;
    let common: HashSet<String> =
        names(day.iter().map(|a| (a.title.as_str(), a.summary()))).into_iter().filter(|t| usual_rate(t) >= COMMON_NAME).collect();
    let mut used: IndexMap<String, BTreeSet<usize>> = IndexMap::new();
    let mut carried: HashMap<String, HashSet<&str>> = HashMap::new();
    for (k, a) in day.iter().enumerate() {
        for t in words(&a.title, a.summary()) {
            carried.entry(t.clone()).or_default().insert(a.source.as_str());
            used.entry(t).or_default().insert(k);
        }
    }
    used.into_iter()
        .filter(|(t, arts)| {
            arts.len() >= MIN_ARTICLES
                && carried[t].len() >= MIN_OUTLETS
                && !common::is_digit(t)
                && !CALENDAR.contains(&t.as_str())
                && !common.contains(t.trim_matches(|c| "'’".contains(c)))
                && (arts.len() as f64 + 1.0) / (usual_rate(t) + 1.0) >= MIN_LIFT
        })
        .collect()
}

/// Bursting words that mostly appear in the same articles, as sets.
fn together(burst: &IndexMap<String, BTreeSet<usize>>) -> Vec<BTreeSet<String>> {
    let terms: Vec<&String> = burst.keys().collect();
    let pairs = (0..terms.len()).flat_map(|i| (i + 1..terms.len()).map(move |j| (i, j)));
    let mostly = pairs.filter(|&(i, j)| {
        let (a, b) = (&burst[i], &burst[j]);
        a.intersection(b).count() as f64 >= TOGETHER * a.len().min(b.len()) as f64
    });
    common::linked(terms.len(), mostly).into_iter().map(|set| set.into_iter().map(|i| terms[i].clone()).collect()).collect()
}

static PLACE_WORDS: LazyLock<HashSet<String>> =
    LazyLock::new(|| place_names().into_iter().flat_map(|n| tokens(n).into_keys()).collect());

/// The articles' mean meaning vector, unit length; None without the model.
fn meaning<'a>(texts: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<Vec<f32>> {
    let texts: Vec<String> = texts.into_iter().map(|(t, s)| embed::text(t, s)).collect();
    if texts.is_empty() {
        return None;
    }
    let v = embed::encode(&texts)?;
    let mut mean = vec![0f32; v[0].len()];
    for row in &v {
        for (m, x) in mean.iter_mut().zip(row) {
            *m += x;
        }
    }
    let n = v.len() as f32;
    for m in &mut mean {
        *m /= n;
    }
    Some(embed::unit(mean))
}

fn is_place(term: &str) -> bool {
    !places(&common::title(term.trim_matches(|c| "'’".contains(c)))).is_empty()
}

fn home(mine: &Counter, home: Option<&str>) -> Option<String> {
    let Some((top, n)) = common::most_common(mine) else {
        return home.map(str::to_string);
    };
    let at_home = home.and_then(|h| mine.get(h)).copied().unwrap_or(0.0);
    if at_home * 2.0 >= n { home.map(str::to_string) } else { Some(top.to_string()) }
}

static NAME_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z][\w’'-]*").unwrap());

/// The phrase most of the story's events use for it, as their headlines write it.
fn name(events: &[Vec<&str>], main: &str, iso: Option<&str>) -> Option<String> {
    let mut grams: IndexMap<String, usize> = IndexMap::new();
    let mut forms: HashMap<String, IndexMap<String, usize>> = HashMap::new();
    for titles in events {
        let mut used: BTreeSet<String> = BTreeSet::new();
        for title in titles {
            let w: Vec<&str> = NAME_WORD.find_iter(title).map(|m| m.as_str()).collect();
            for n in [2usize, 3] {
                if w.len() < n {
                    continue;
                }
                for i in 0..=w.len() - n {
                    if NOT_NAME.contains(w[i].to_lowercase().as_str()) || NOT_NAME.contains(w[i + n - 1].to_lowercase().as_str()) {
                        continue;
                    }
                    let g = w[i..i + n].join(" ");
                    let terms = tokens(&g);
                    if terms.contains_key(main) && !terms.keys().all(|t| PLACE_WORDS.contains(t)) {
                        let low = g.to_lowercase();
                        *forms.entry(low.clone()).or_default().entry(g.clone()).or_insert(0) += 1;
                        used.insert(low);
                    }
                }
            }
        }
        for g in used {
            *grams.entry(g).or_insert(0) += 1;
        }
    }
    let (mut phrase, top) = common::max_by(grams.iter(), |(g, c)| (**c, std::cmp::Reverse(g.chars().count()))).map(|(g, c)| (g.clone(), *c))?;
    if top < MIN_EVENTS {
        return None;
    }
    let longer = grams.iter().filter(|(g, c)| g.contains(phrase.as_str()) && **g != phrase && **c as f64 >= 0.8 * top as f64);
    if let Some((g, _)) = common::max_by(longer, |(_, c)| **c) {
        phrase = g.clone();
    }
    let names = country_names(iso);
    let lead = !names.iter().any(|n| phrase.contains(n.to_lowercase().as_str()));
    let mut phrase = common::max_by(&forms[&phrase], |(_, c)| **c).map(|(form, _)| form.clone())?;
    if !names.is_empty() && lead {
        phrase = format!("{} {phrase}", names[0]);
    }
    let mut chars = phrase.chars();
    let first: String = chars.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    Some(first + chars.as_str())
}

/// How a story's country can be named, the shortest common form first.
fn country_names(iso: Option<&str>) -> Vec<String> {
    let Some(iso) = iso else { return vec![] };
    let Some(card) = geo::TABLE.countries.get(iso) else { return vec![] };
    let mut out: Vec<String> =
        alternates(geo::get(ALIASES, iso)).into_iter().filter(|a| common::is_upper(a) && a.chars().count() <= 4).collect();
    out.push(card.name.clone());
    out.extend(alternates(geo::get(geo::DEMONYMS, iso)));
    out
}

pub struct Topic {
    pub words: BTreeSet<String>,
    pub main: String,
    pub own: BTreeSet<String>,
}

/// The day's running-story candidates, from its words alone.
pub fn topics(day: &[Item], usual: &HashMap<String, f64>, days: usize) -> Vec<Topic> {
    if days < MIN_BASELINE_DAYS {
        return vec![];
    }
    let burst = bursting(day, usual, days);
    let mut out = vec![];
    for story in together(&burst) {
        if story.iter().all(|t| PLACE_WORDS.contains(t)) {
            continue;
        }
        let main = common::max_by(story.iter(), |t| burst[*t].len()).unwrap().clone();
        let own: BTreeSet<String> = story
            .iter()
            .filter(|t| **t == main || burst[*t].intersection(&burst[&main]).count() as f64 >= OWN * burst[*t].len() as f64)
            .cloned()
            .collect();
        out.push(Topic { words: story, main, own });
    }
    out
}

/// An article uses two of a story's words, one of them its own, or three of them.
pub fn matches(article_words: &BTreeSet<String>, topic: &Topic) -> bool {
    let shared = article_words.intersection(&topic.words).count();
    shared >= 3 || (shared >= 2 && article_words.intersection(&topic.own).next().is_some())
}

pub struct Found {
    pub name: String,
    pub events: Vec<usize>,
}

/// The running stories among a window's events (`groups`, the first `world` of them the
/// world's, each with its headline), biggest first: those a topic links, which only the world's
/// can share, and those `follow_ups` link, each a list of events. A story is named for the
/// biggest topic in it, or else for its most carried event.
pub fn find(groups: &[Vec<Item>], world: usize, headlines: &[String], found_topics: &[Topic], follow_ups: &[Vec<usize>]) -> Vec<Found> {
    let topical = by_topic(&groups[..world], found_topics);
    let lists = topical.iter().map(|f| &f.events).chain(follow_ups);
    let pairs = lists.flat_map(|events| events.windows(2).map(|p| (p[0], p[1])));
    let mut found: Vec<Found> = common::linked(groups.len(), pairs)
        .into_iter()
        .filter(|events| events.len() > 1)
        .map(|events| {
            let topic = topical.iter().find(|f| f.events.iter().any(|k| events.contains(k)));
            let name = topic.map_or_else(|| headlines[*common::max_by(&events, |&&k| outlets(&groups[k])).unwrap()].clone(), |f| f.name.clone());
            Found { name, events }
        })
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(outlets(f.events.iter().flat_map(|&k| &groups[k]))));
    found
}

/// The running stories topics make, biggest first.
fn by_topic(groups: &[Vec<Item>], found_topics: &[Topic]) -> Vec<Found> {
    if groups.is_empty() || found_topics.is_empty() {
        return vec![];
    }
    let event_words: Vec<Vec<BTreeSet<String>>> = groups.iter().map(|g| g.iter().map(|a| words(&a.title, a.summary())).collect()).collect();
    let mut found = vec![];
    for topic in found_topics {
        let main = &topic.main;
        let mut members: Vec<usize> = (0..groups.len())
            .filter(|&k| {
                let ws = &event_words[k];
                ws.iter().filter(|w| matches(w, topic)).count() as f64 > JOIN * ws.len() as f64
            })
            .collect();
        let core_texts: Vec<(&str, &str)> = members
            .iter()
            .flat_map(|&k| groups[k].iter().zip(&event_words[k]).filter(|(_, ws)| ws.contains(main)).map(|(a, _)| (a.title.as_str(), a.summary())))
            .collect();
        if let Some(core) = meaning(core_texts) {
            members.retain(|&k| {
                meaning(groups[k].iter().map(|a| (a.title.as_str(), a.summary()))).is_some_and(|v| embed::dot(&v, &core) >= NEAR)
            });
        }
        if members.len() < MIN_EVENTS {
            continue;
        }
        let named: IndexMap<usize, Counter> = members.iter().map(|&k| (k, countries(&groups[k]))).collect();
        let total = common::sum(named.values());
        let home_iso = common::most_common(&total).map(|(k, _)| k.to_string());
        let mut by_country: IndexMap<Option<String>, Vec<usize>> = IndexMap::new();
        for &k in &members {
            by_country.entry(home(&named[&k], home_iso.as_deref())).or_default().push(k);
        }
        for (iso, events) in by_country {
            let mut used = Counter::new();
            for &k in &events {
                for ws in &event_words[k] {
                    for t in ws.intersection(&topic.words) {
                        if !is_place(t) {
                            *used.entry(t.clone()).or_insert(0.0) += 1.0;
                        }
                    }
                }
            }
            let arts: usize = events.iter().map(|&k| groups[k].len()).sum();
            let at_main = used.get(main).copied().unwrap_or(0.0);
            let word = if at_main >= 0.3 * arts as f64 || used.is_empty() {
                main.clone()
            } else {
                common::most_common(&used).unwrap().0.to_string()
            };
            let shared = events.iter().filter(|&&k| outlets(&groups[k]) >= 2).count();
            if events.len() < MIN_EVENTS || shared < MIN_SHARED {
                continue;
            }
            let sizes: Vec<usize> = events.iter().map(|&k| groups[k].len()).collect();
            if *sizes.iter().max().unwrap() as f64 > DOMINANT * sizes.iter().sum::<usize>() as f64 {
                continue;
            }
            let titles: Vec<Vec<&str>> = events.iter().map(|&k| groups[k].iter().map(|a| a.title.as_str()).collect()).collect();
            let Some(name) = name(&titles, &word, iso.as_deref()) else { continue };
            found.push(Found { name, events });
        }
    }
    let size = |f: &Found| outlets(f.events.iter().flat_map(|&k| &groups[k]));
    found.sort_by_key(|f| std::cmp::Reverse(size(f)));
    found
}

/// The start of a UTC day.
pub fn midnight(d: NaiveDate) -> Time {
    d.and_hms_opt(0, 0, 0).unwrap().and_utc()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: i64, outlets: &[&str]) -> Vec<Item> {
        let at = chrono::DateTime::from_timestamp(1_792_000_000, 0).unwrap();
        let item = |(n, s): (usize, &&str)| Item { id: id * 10 + n as i64, source: s.to_string(), title: String::new(), summary: None, url: String::new(), published: at };
        outlets.iter().enumerate().map(item).collect()
    }

    #[test]
    fn events_linked_however_indirectly_are_one_story_named_for_its_most_carried() {
        let groups = [event(0, &["ap"]), event(1, &["ap", "bbc", "cnn"]), event(2, &["ap", "bbc"]), event(3, &["ap"]), event(4, &["ap"]), event(5, &["ap"])];
        let headlines: Vec<String> = (0..groups.len()).map(|k| format!("event {k}")).collect();
        let follow_ups = [vec![1, 0], vec![2, 0], vec![3, 4]];
        let found = find(&groups, groups.len(), &headlines, &[], &follow_ups);
        let stories: Vec<(&str, &[usize])> = found.iter().map(|f| (f.name.as_str(), f.events.as_slice())).collect();
        assert_eq!(stories, [("event 1", &[0, 1, 2][..]), ("event 3", &[3, 4][..])]);
    }
}
