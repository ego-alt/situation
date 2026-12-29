//! The language model's reading of what each event follows from: a reaction, a response or a
//! consequence of another, or a reaction to one of those. Each event the page would show is
//! asked about once, beside the window's others; the answer is kept, and every regrouping links
//! the running stories from it (situations.rs). Asked again only when articles join it, and then
//! the newest answer stands.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};

use crate::engine::answers::Reading;
use crate::engine::merge::Told;
use crate::engine::model::Item;
use crate::engine::text::countries;
use crate::engine::{cluster, local};
use crate::support::failure::Failure;
use crate::support::llm::{self, Model};

/// A word one group in this many uses, or fewer, is one few use.
const RARE: usize = 10;

pub const RUBRIC: &str = "These are the last two days' news events that matter, oldest first, each with when it broke. For each new event, say which listed event it follows from, if any.

An event follows from another when it answers it or comes of it: a reaction, a protest, a response, a consequence, a further attempt at the same thing, or a reaction to one of those. Name the event it answers most directly. Events that only share a subject, a place or a person don't follow from each other: two crashes, two elections or two court cases are separate events.

Most events follow from none. If unsure, say none. Call follows once, with every new event.";

fn tool() -> Value {
    json!({
        "name": "follows",
        "description": "Record what each new event follows from.",
        "input_schema": {
            "type": "object",
            "properties": {"events": {"type": "array", "items": {
                "type": "object",
                "properties": {
                    "event": {"type": "integer"},
                    "follows": {"type": "integer", "description": "The event it follows from, or 0 for none."},
                },
                "required": ["event", "follows"],
            }}},
            "required": ["events"],
        },
    })
}

fn prompt(events: &[Told], new: &[usize]) -> String {
    let lines: Vec<String> = events.iter().enumerate().map(|(n, (line, _))| format!("[{}] {line}", n + 1)).collect();
    let new: Vec<String> = new.iter().map(|n| (n + 1).to_string()).collect();
    format!("{}\n\nNew: {}.", lines.join("\n"), new.join(", "))
}

/// The new events asked about, and each that follows another as that one's articles, then its own.
fn read(input: &Value, events: &[Told], new: &[usize]) -> Reading {
    let asked: HashSet<usize> = new.iter().copied().collect();
    let mut follow_ups = vec![];
    for answer in input["events"].as_array().into_iter().flatten() {
        let (Some(event), Some(follows)) = (llm::index(&answer["event"]), llm::index(&answer["follows"])) else { continue };
        if asked.contains(&event) && event != follows && follows < events.len() {
            follow_ups.push(vec![events[follows].1.clone(), events[event].1.clone()]);
        }
    }
    (new.iter().map(|&n| events[n].1.clone()).collect(), follow_ups)
}

/// Ask what each of the new events follows from; None if the model doesn't say.
pub fn ask(model: &Model, events: &[Told], new: &[usize]) -> Result<Option<Reading>, Failure> {
    Ok(model.ask(RUBRIC, &tool(), &prompt(events, new))?.map(|input| read(&input, events, new)))
}

/// Whether most of a story's articles are among these.
fn mostly(ids: &[i64], among: &HashSet<i64>) -> bool {
    ids.iter().filter(|i| among.contains(i)).count() * 2 >= ids.len()
}

/// Whether the model has been asked about this event as it stands.
pub fn settled(ids: &[i64], readings: &[Reading]) -> bool {
    readings.iter().flat_map(|(asked, _)| asked).any(|event| mostly(ids, &event.iter().copied().collect()))
}

/// The groups linked now, each pair the one followed then its follower, each story in the
/// group where most of it is. A group's newest answer stands. No answer links two that name no
/// country in common, as what follows an event names its place, nor two that name none and
/// share no word few others use.
pub fn links(groups: &[Vec<Item>], readings: &[Reading]) -> Vec<Vec<usize>> {
    let ids: Vec<HashSet<i64>> = groups.iter().map(|g| g.iter().map(|a| a.id).collect()).collect();
    let place = |story: &Vec<i64>| ids.iter().position(|g| mostly(story, g));
    let mut decided: HashMap<usize, Option<usize>> = HashMap::new();
    for (asked, follow_ups) in readings.iter().rev() {
        let parents: HashMap<usize, usize> =
            follow_ups.iter().filter_map(|f| Some((place(f.get(1)?)?, place(f.first()?)?))).collect();
        for k in asked.iter().filter_map(place) {
            decided.entry(k).or_insert(parents.get(&k).copied());
        }
    }
    let words = OnceCell::new();
    let near = |a: usize, b: usize| {
        let (ca, cb) = (countries(&groups[a]), countries(&groups[b]));
        if !ca.is_empty() || !cb.is_empty() {
            return ca.keys().any(|iso| cb.contains_key(iso));
        }
        let (by_group, rare) = words.get_or_init(|| rare_words(groups));
        by_group[a].intersection(&by_group[b]).any(|w| rare.contains(w))
    };
    let linked: BTreeSet<(usize, usize)> =
        decided.into_iter().filter_map(|(child, parent)| parent.filter(|&p| p != child && near(p, child)).map(|p| (p, child))).collect();
    linked.into_iter().map(|(p, c)| vec![p, c]).collect()
}

/// Each group's words, and those few groups use: a word to English, two characters to Chinese.
fn rare_words(groups: &[Vec<Item>]) -> (Vec<HashSet<String>>, HashSet<String>) {
    let by_group: Vec<HashSet<String>> =
        groups.iter().map(|g| g.iter().flat_map(|a| cluster::terms(a).into_keys().chain(local::pairs(a).into_keys())).collect()).collect();
    let mut used: HashMap<&String, usize> = HashMap::new();
    for w in by_group.iter().flatten() {
        *used.entry(w).or_default() += 1;
    }
    let rare = used.into_iter().filter(|&(_, n)| n * RARE <= groups.len()).map(|(w, _)| w.clone()).collect();
    (by_group, rare)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titled(id: i64, title: &str) -> Vec<Item> {
        let published = chrono::DateTime::from_timestamp(1_792_000_000, 0).unwrap();
        vec![Item { id, source: "ap".into(), title: title.into(), summary: None, url: String::new(), published }]
    }

    fn told(ids: &[i64]) -> Vec<Told> {
        ids.iter().map(|&id| (String::new(), vec![id])).collect()
    }

    #[test]
    fn only_the_new_events_answers_count_and_none_is_none() {
        let events = told(&[1, 2, 3]);
        let said = json!({"events": [{"event": 2, "follows": 1}, {"event": 3, "follows": 0}, {"event": 1, "follows": 3}, {"event": 2, "follows": 9}]});
        assert_eq!(read(&said, &events, &[1, 2]), (vec![vec![2], vec![3]], vec![vec![vec![1], vec![2]]]));
    }

    #[test]
    fn an_event_is_asked_once_until_articles_join_it() {
        let readings: Vec<Reading> = vec![(vec![vec![1, 2]], vec![])];
        assert!(settled(&[1, 2], &readings) && settled(&[1, 2, 3, 4], &readings));
        assert!(!settled(&[1, 3, 4, 5], &readings) && !settled(&[9], &readings));
    }

    #[test]
    fn a_groups_newest_answer_stands() {
        let groups = [titled(1, "US strikes Cuba"), titled(2, "Protests in Havana against US strikes on Cuba"), titled(3, "Cuba cuts ties with US")];
        let linked: Reading = (vec![vec![2], vec![3]], vec![vec![vec![1], vec![2]], vec![vec![1], vec![3]]]);
        let apart: Reading = (vec![vec![3]], vec![]);
        assert_eq!(links(&groups, std::slice::from_ref(&linked)), [vec![0, 1], vec![0, 2]]);
        assert_eq!(links(&groups, &[linked, apart]), [vec![0, 1]]);
    }

    #[test]
    fn stories_that_name_no_country_in_common_are_never_linked() {
        let groups = [
            titled(1, "Ousted Bangladesh PM Hasina arrives at India border ahead of risky return home"),
            titled(2, "Student movement-backed Saicic wins Serbian presidency, vows to be president for all"),
        ];
        assert!(links(&groups, &[(vec![vec![2]], vec![vec![vec![1], vec![2]]])]).is_empty());
    }

    #[test]
    fn stories_that_name_no_country_are_linked_only_by_a_word_few_others_use() {
        let mut groups = vec![
            titled(1, "渣打銀行個別市場網上及手機銀行服務曾受阻 稱大部分已陸續恢復"),
            titled(2, "livi App轉數快服務恢復正常 未發現未經授權資金轉帳 銀行稱"),
            titled(3, "九龍灣麗晶花園有單位電暖爐起火 3人吸入濃煙不適送院"),
        ];
        groups.extend((10..40).map(|id| titled(id, "")));
        let said: Reading = (vec![vec![2], vec![3]], vec![vec![vec![1], vec![2]], vec![vec![1], vec![3]]]);
        assert_eq!(links(&groups, &[said]), [vec![0, 1]]);
    }
}
