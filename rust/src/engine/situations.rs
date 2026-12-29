//! Stage 3 of the pipeline: running stories, events that are part of one thing. The model says
//! what each event follows from (follows.rs); events linked so, however indirectly, are one
//! running story, named for the phrase most of its events use.
//!
//! Where words are iterated, it's in sorted order, which only decides ties.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::LazyLock;

use chrono::NaiveDate;
use indexmap::IndexMap;
use regex::Regex;

use crate::engine::model::{Item, Time};
use crate::engine::text::{STOPWORDS, countries, tokens};
use crate::geo;
use crate::geo::{ALIASES, alternates, place_names, places};
use crate::support::common;
use crate::support::common::Counter;

const MIN_EVENTS: usize = 3;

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

static PLACE_WORDS: LazyLock<HashSet<String>> =
    LazyLock::new(|| place_names().into_iter().flat_map(|n| tokens(n).into_keys()).collect());

fn is_place(term: &str) -> bool {
    !places(&common::title(term.trim_matches(|c| "'’".contains(c)))).is_empty()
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

pub struct Found {
    pub name: String,
    pub events: Vec<usize>,
}

/// The running stories among a window's events (`groups`, each with its headline), biggest
/// first: those `links` join, however indirectly, each a list of events.
pub fn find(groups: &[Vec<Item>], headlines: &[String], links: &[Vec<usize>]) -> Vec<Found> {
    let pairs = links.iter().flat_map(|events| events.windows(2).map(|p| (p[0], p[1])));
    let mut found: Vec<Found> = common::linked(groups.len(), pairs)
        .into_iter()
        .filter(|events| events.len() > 1)
        .map(|events| Found { name: story_name(groups, headlines, &events), events })
        .collect();
    found.sort_by_key(|f| Reverse(outlets(f.events.iter().flat_map(|&k| &groups[k]))));
    found
}

/// The phrase most of a story's events use for it, or else its most carried event's headline.
fn story_name(groups: &[Vec<Item>], headlines: &[String], events: &[usize]) -> String {
    let mut used: Counter = Counter::new();
    for &k in events {
        let words: BTreeSet<String> = groups[k].iter().flat_map(|a| tokens(&a.title).into_keys()).collect();
        for w in words.into_iter().filter(|w| plain(w)) {
            *used.entry(w).or_insert(0.0) += 1.0;
        }
    }
    let total = common::sum(&events.iter().map(|&k| countries(&groups[k])).collect::<Vec<_>>());
    let iso = common::most_common(&total).map(|(iso, _)| iso.to_string());
    let titles: Vec<Vec<&str>> = events.iter().map(|&k| groups[k].iter().map(|a| a.title.as_str()).collect()).collect();
    common::most_common(&used)
        .and_then(|(main, _)| name(&titles, main, iso.as_deref()))
        .unwrap_or_else(|| headlines[*common::max_by(events, |&&k| outlets(&groups[k])).unwrap()].clone())
}

/// A word that can name a story: not a place, a day or a number.
fn plain(word: &str) -> bool {
    !common::is_digit(word) && !CALENDAR.contains(&word) && !PLACE_WORDS.contains(word) && !is_place(word)
}

/// The start of a UTC day.
pub fn midnight(d: NaiveDate) -> Time {
    d.and_hms_opt(0, 0, 0).unwrap().and_utc()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: i64, outlets: &[&str], title: &str) -> Vec<Item> {
        let at = chrono::DateTime::from_timestamp(1_792_000_000, 0).unwrap();
        let item = |(n, s): (usize, &&str)| Item { id: id * 10 + n as i64, source: s.to_string(), title: title.into(), summary: None, url: String::new(), published: at };
        outlets.iter().enumerate().map(item).collect()
    }

    #[test]
    fn events_linked_however_indirectly_are_one_story_named_for_its_most_carried() {
        let groups = [event(0, &["ap"], ""), event(1, &["ap", "bbc", "cnn"], ""), event(2, &["ap", "bbc"], ""), event(3, &["ap"], ""), event(4, &["ap"], ""), event(5, &["ap"], "")];
        let headlines: Vec<String> = (0..groups.len()).map(|k| format!("event {k}")).collect();
        let found = find(&groups, &headlines, &[vec![1, 0], vec![2, 0], vec![3, 4]]);
        let stories: Vec<(&str, &[usize])> = found.iter().map(|f| (f.name.as_str(), f.events.as_slice())).collect();
        assert_eq!(stories, [("event 1", &[0, 1, 2][..]), ("event 3", &[3, 4][..])]);
    }

    #[test]
    fn a_story_is_named_for_the_phrase_most_of_its_events_use() {
        let groups = [
            event(0, &["ap", "bbc"], "Trump defends US strikes on Cuba"),
            event(1, &["ap"], "Protests in Europe against US strikes on Cuba"),
            event(2, &["ap"], "Australia does not support US strikes on Cuba"),
        ];
        let headlines: Vec<String> = (0..groups.len()).map(|k| format!("event {k}")).collect();
        assert_eq!(find(&groups, &headlines, &[vec![0, 1], vec![0, 2]])[0].name, "US strikes on Cuba");
    }
}
