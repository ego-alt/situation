//! The language model's reading of how each event relates to those before it: the same
//! happening, which the rules (cluster, local) kept apart for want of words in common, or one it
//! follows from, a reaction, a response or a consequence, or a reaction to one of those. Each
//! event worth a place on the page is asked about once, beside only the earlier events it could
//! relate to (`candidates`), and gives one answer. It is kept, and every regrouping joins the
//! same (`apply`) and links the running stories (`links`, situations.rs). Asked again only when
//! articles join it, and then the newest answer stands.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};

use crate::engine::answers::{Answer, Reading};
use crate::engine::model::{Item, Time};
use crate::engine::text::countries;
use crate::engine::{cluster, local, split};
use crate::support::failure::Failure;
use crate::support::llm::{self, Model};

/// A word one group in this many uses, or fewer, is one few use.
const RARE: usize = 10;

/// How many such words two groups must share.
const SHARED: usize = 2;

/// How many of an event's headlines the model reads.
const HEADLINES: usize = 3;

pub const RUBRIC: &str = "A new news event, and earlier events that may bear on it, each with when it broke and up to three outlets' headlines for it. Say how the new event relates to them.

Same: it reports the same happening as an earlier event, so either headline could stand for the other.

Follows: it answers an earlier event or comes of it: a reaction, a protest, a response, a consequence, a further attempt at the same thing, or a reaction to one of those. Name the event it answers most directly. A government condemning a strike follows the strike; it isn't the same happening.

Neither: it only shares a subject, a place or a person with them. Two crashes, two elections or two court cases are separate events.

If unsure, say neither.";

/// An event as the model reads it: its line, and its articles by id.
pub type Told = (String, Vec<i64>);

fn tool() -> Value {
    json!({
        "name": "relate",
        "description": "Record how the new event relates to the earlier ones.",
        "input_schema": {
            "type": "object",
            "properties": {
                "relation": {"type": "string", "enum": ["same", "follows", "neither"]},
                "to": {"type": "integer", "description": "The earlier event it is the same as or follows, or 0 for neither."},
            },
            "required": ["relation", "to"],
        },
    })
}

/// When an event broke: its first report.
pub fn broke(reports: &[Item]) -> Option<Time> {
    reports.iter().map(|a| a.published).min()
}

/// An event as the model reads it: when it broke, then its headline and others' for it, each
/// outlet's once and none twice.
pub fn line(headline: &str, reports: &[Item]) -> String {
    let (mut outlets, mut said) = (HashSet::new(), vec![headline.to_string()]);
    for a in reports {
        if said.len() < HEADLINES && outlets.insert(&a.source) && !said.iter().any(|h| h.eq_ignore_ascii_case(&a.title)) {
            said.push(a.title.clone());
        }
    }
    let when = broke(reports).map(|at| at.format("%m-%d %H:%M ").to_string()).unwrap_or_default();
    format!("{when}{}", said.join(" / "))
}

fn prompt(event: &Told, earlier: &[&Told]) -> String {
    let lines: Vec<String> = earlier.iter().enumerate().map(|(n, (line, _))| format!("[{}] {line}", n + 1)).collect();
    format!("New: {}\n\nEarlier:\n{}", event.0, lines.join("\n"))
}

/// How a new event relates to the earlier ones, by its place among them.
#[derive(Debug, PartialEq)]
pub enum Relation {
    Same(usize),
    Follows(usize),
    Neither,
}

fn read(input: &Value, earlier: usize) -> Relation {
    let to = llm::index(&input["to"]).filter(|&n| n < earlier);
    match (input["relation"].as_str(), to) {
        (Some("same"), Some(n)) => Relation::Same(n),
        (Some("follows"), Some(n)) => Relation::Follows(n),
        _ => Relation::Neither,
    }
}

/// Ask how an event relates to the earlier ones it could; None if the model doesn't say.
pub fn ask(model: &Model, event: &Told, earlier: &[&Told]) -> Result<Option<Relation>, Failure> {
    Ok(model.ask(RUBRIC, &tool(), &prompt(event, earlier))?.map(|input| read(&input, earlier.len())))
}

/// The relation, given what the splits say: one the same as an event they have it apart from
/// follows it.
pub fn given(relation: Relation, event: &Told, earlier: &[&Told], splits: &[Answer]) -> Relation {
    match relation {
        Relation::Same(n) if split::parted(&earlier[n].1, &event.1, splits) => Relation::Follows(n),
        other => other,
    }
}

/// What's kept of an answer: the event, joined with the one it is the same as, and what it
/// follows, if any. Same only joins: what the joined event follows is the earlier one's to say.
pub fn reading(event: &Told, earlier: &[&Told], relation: &Relation) -> (Answer, Option<Answer>) {
    match *relation {
        Relation::Same(n) => (vec![earlier[n].1.iter().chain(&event.1).copied().collect()], None),
        Relation::Follows(n) => (vec![event.1.clone()], Some(vec![earlier[n].1.clone()])),
        Relation::Neither => (vec![event.1.clone()], Some(vec![])),
    }
}

/// For each group, oldest first, the earlier ones it could relate to: those that name a country
/// it names, or share words few others use.
pub fn candidates(groups: &[Vec<Item>]) -> Vec<Vec<usize>> {
    let named: Vec<_> = groups.iter().map(|g| countries(g)).collect();
    let (by_group, rare) = rare_words(groups);
    let near = |a: usize, b: usize| {
        named[a].keys().any(|iso| named[b].contains_key(iso))
            || by_group[a].intersection(&by_group[b]).filter(|w| rare.contains(*w)).count() >= SHARED
    };
    (0..groups.len()).map(|k| (0..k).filter(|&j| near(j, k)).collect()).collect()
}

/// Whether most of a story's articles are among these.
fn mostly(ids: &[i64], among: &HashSet<i64>) -> bool {
    ids.iter().filter(|i| among.contains(i)).count() * 2 >= ids.len()
}

/// Whether the model has said what this event follows, if anything, as it stands: not only what
/// it is the same as, nor of one it was a small part of.
pub fn settled(ids: &[i64], readings: &[Reading]) -> bool {
    let now: HashSet<i64> = ids.iter().copied().collect();
    readings.iter().flat_map(|(asked, _)| asked).any(|event| mostly(ids, &event.iter().copied().collect()) && mostly(event, &now))
}

/// The groups joined as the answers say, each where its biggest was, however far one has grown
/// since; never two that `splits` have apart.
pub fn apply(mut groups: Vec<Vec<Item>>, answers: &[Answer], splits: &[Answer]) -> Vec<Vec<Item>> {
    for event in answers.iter().flatten().filter(|s| s.len() > 1) {
        let ids: HashSet<i64> = event.iter().copied().collect();
        let mut home: Option<(usize, Vec<i64>)> = None;
        for n in 0..groups.len() {
            let these: Vec<i64> = groups[n].iter().map(|a| a.id).collect();
            if these.is_empty() || !(mostly(&these, &ids) || mostly(event, &these.iter().copied().collect())) {
                continue;
            }
            match &home {
                None => home = Some((n, these)),
                Some((h, first)) if !split::parted(first, &these, splits) => {
                    let more = std::mem::take(&mut groups[n]);
                    groups[*h].extend(more);
                }
                Some(_) => {}
            }
        }
    }
    groups.retain(|g| !g.is_empty());
    groups
}

/// The groups linked now, each pair the one followed then its follower, each event in the
/// group where most of it is. A group's newest answer stands.
pub fn links(groups: &[Vec<Item>], readings: &[Reading]) -> Vec<Vec<usize>> {
    let ids: Vec<HashSet<i64>> = groups.iter().map(|g| g.iter().map(|a| a.id).collect()).collect();
    let place = |event: &Vec<i64>| ids.iter().position(|g| mostly(event, g));
    let mut decided: HashMap<usize, Option<usize>> = HashMap::new();
    for (asked, follows) in readings.iter().rev() {
        if let Some(k) = asked.first().and_then(place) {
            decided.entry(k).or_insert_with(|| follows.first().and_then(place));
        }
    }
    let linked: BTreeSet<(usize, usize)> =
        decided.into_iter().filter_map(|(child, parent)| parent.filter(|&p| p != child).map(|p| (p, child))).collect();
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

    fn group(ids: &[i64]) -> Vec<Item> {
        ids.iter().flat_map(|&id| titled(id, "")).collect()
    }

    fn ids(groups: &[Vec<Item>]) -> Vec<Vec<i64>> {
        groups.iter().map(|g| g.iter().map(|a| a.id).collect()).collect()
    }

    #[test]
    fn an_event_reads_as_its_headline_and_other_outlets() {
        let report = |source: &str, title: &str| Item { source: source.into(), ..titled(1, title).remove(0) };
        let reports = [report("ap", "Fico meets Putin"), report("ap", "Fico in Moscow"), report("dw", "fico meets putin"), report("ft", "Putin hosts Fico"), report("bbc", "More")];
        assert_eq!(line("Fico meets Putin", &reports), "10-14 17:46 Fico meets Putin / Putin hosts Fico / More");
    }

    #[test]
    fn an_answer_names_one_earlier_event_or_none() {
        assert_eq!(read(&json!({"relation": "follows", "to": 2}), 2), Relation::Follows(1));
        assert_eq!(read(&json!({"relation": "same", "to": 1}), 2), Relation::Same(0));
        assert_eq!(read(&json!({"relation": "neither", "to": 0}), 2), Relation::Neither);
        assert_eq!(read(&json!({"relation": "follows", "to": 9}), 2), Relation::Neither);
    }

    #[test]
    fn the_same_is_kept_joined_and_only_the_others_say_what_it_follows() {
        let (a, new): (Told, Told) = ((String::new(), vec![1]), (String::new(), vec![3, 4]));
        assert_eq!(reading(&new, &[&a], &Relation::Same(0)), (vec![vec![1, 3, 4]], None));
        assert_eq!(reading(&new, &[&a], &Relation::Follows(0)), (vec![vec![3, 4]], Some(vec![vec![1]])));
        assert_eq!(reading(&new, &[&a], &Relation::Neither), (vec![vec![3, 4]], Some(vec![])));
    }

    #[test]
    fn events_the_same_are_joined_and_stay_joined_as_they_grow() {
        let answers = [vec![vec![1, 2, 4], vec![3]]];
        assert_eq!(ids(&apply(vec![group(&[1, 2, 7]), group(&[3]), group(&[4])], &answers, &[])), [vec![1, 2, 7, 4], vec![3]]);
        assert_eq!(ids(&apply(vec![group(&[4, 5, 6]), group(&[1])], &answers, &[])), [vec![4, 5, 6], vec![1]], "mostly other reports");
        assert_eq!(ids(&apply(vec![group(&[1, 2, 7, 8, 9]), group(&[4])], &answers, &[])), [vec![1, 2, 7, 8, 9, 4]], "one has outgrown the answer");
    }

    #[test]
    fn events_split_apart_are_not_joined_but_linked() {
        let (answers, splits) = ([vec![vec![1, 2, 3]]], [vec![vec![1, 2], vec![3]]]);
        assert_eq!(ids(&apply(vec![group(&[1, 2]), group(&[3])], &answers, &splits)), [vec![1, 2], vec![3]]);
        let (a, new): (Told, Told) = ((String::new(), vec![1, 2]), (String::new(), vec![3]));
        assert_eq!(given(Relation::Same(0), &new, &[&a], &splits), Relation::Follows(0));
        assert_eq!(given(Relation::Same(0), &new, &[&a], &[]), Relation::Same(0));
    }

    #[test]
    fn an_event_is_asked_once_until_articles_join_it() {
        let answers: Vec<Reading> = vec![(vec![vec![1, 2]], vec![])];
        assert!(settled(&[1, 2], &answers) && settled(&[1, 2, 3, 4], &answers));
        assert!(!settled(&[1, 3, 4, 5], &answers) && !settled(&[9], &answers));
        assert!(!settled(&[1], &[(vec![vec![1, 2, 3]], vec![])]), "a small part of the event asked about");
    }

    #[test]
    fn a_groups_newest_answer_stands() {
        let groups = [titled(1, "US strikes Cuba"), titled(2, "Protests in Havana against US strikes on Cuba"), titled(3, "Cuba cuts ties with US")];
        let (protests, ties): (Reading, Reading) = ((vec![vec![2]], vec![vec![1]]), (vec![vec![3]], vec![vec![1]]));
        let apart: Reading = (vec![vec![3]], vec![]);
        assert_eq!(links(&groups, &[protests.clone(), ties.clone()]), [vec![0, 1], vec![0, 2]]);
        assert_eq!(links(&groups, &[protests, ties, apart]), [vec![0, 1]]);
    }

    #[test]
    fn an_event_is_asked_about_earlier_ones_naming_its_country() {
        let groups = [
            titled(1, "Ousted Bangladesh PM Hasina arrives at India border ahead of risky return home"),
            titled(2, "Student movement-backed Saicic wins Serbian presidency, vows to be president for all"),
            titled(3, "Hundreds rally in Bangladesh for Hasina's planned return"),
        ];
        assert_eq!(candidates(&groups), [vec![], vec![], vec![0]]);
    }

    #[test]
    fn an_event_is_asked_about_earlier_ones_sharing_words_few_others_use() {
        let mut groups = vec![
            titled(1, "渣打銀行個別市場網上及手機銀行服務曾受阻 稱大部分已陸續恢復"),
            titled(2, "livi App轉數快服務恢復正常 未發現未經授權資金轉帳 銀行稱"),
            titled(3, "九龍灣麗晶花園有單位電暖爐起火 3人吸入濃煙不適送院"),
        ];
        groups.extend((10..40).map(|id| titled(id, "")));
        assert_eq!(candidates(&groups)[1..3], [vec![0], vec![]]);
    }
}
