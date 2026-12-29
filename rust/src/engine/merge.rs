//! The language model's merge: which of the day's stories are one story told twice, that the
//! rules (cluster, local) kept apart for want of words in common, and which are follow-ups of
//! another, kept as stories of their own. It reads every headline in one call, once split has
//! cut them into single stories.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};

use crate::engine::answers::{Answer, FollowUp, Reading};
use crate::engine::model::Item;
use crate::engine::text::countries;
use crate::engine::{cluster, local};
use crate::support::failure::Failure;
use crate::support::llm::{self, Model};

/// A word one group in this many uses, or fewer, is one few use.
const RARE: usize = 10;

pub const RUBRIC: &str = "These are today's news stories, one headline each. Find those told more than once, and those that follow on from another.

The same story reports the same happening, so either headline could stand for the other. A topic, place, person or kind of event in common isn't enough: two crashes, two attacks in one war, or two governments condemning one strike are two stories.

A follow-up reports what one event led to: a reaction, a response or a consequence, such as a government condemning a strike. It is never the same story as the event, and stories on one subject aren't follow-ups unless one answers the other.

Call same once: a group for each story told more than once, and a follow-up for each event that others follow on from. Most stories are neither. If unsure, leave them apart.";

/// A story as the model reads it: its headline, and its articles by id.
pub type Told = (String, Vec<i64>);

fn tool() -> Value {
    json!({
        "name": "same",
        "description": "Record the stories told more than once, and the follow-ups.",
        "input_schema": {
            "type": "object",
            "properties": {"groups": {"type": "array", "items": {
                "type": "object",
                "properties": {
                    "event": {"type": "string", "description": "The one event, in a few words."},
                    "stories": {"type": "array", "items": {"type": "integer"}},
                },
                "required": ["event", "stories"],
            }},
            "follow_ups": {"type": "array", "items": {
                "type": "object",
                "properties": {
                    "event": {"type": "integer", "description": "The story the others follow on from."},
                    "stories": {"type": "array", "items": {"type": "integer"}, "description": "Its follow-ups."},
                },
                "required": ["event", "stories"],
            }}},
            "required": ["groups"],
        },
    })
}

/// The stories the model listed, by number, each once in a list: after `first`'s, when the
/// list has one.
fn numbers(lists: &Value, first: Option<&str>) -> Vec<Vec<usize>> {
    let listed = |list: &Value| {
        let mut seen = HashSet::new();
        let first = first.and_then(|key| llm::index(&list[key]));
        first.into_iter().chain(list["stories"].as_array().into_iter().flatten().filter_map(llm::index)).filter(|&n| seen.insert(n)).collect()
    };
    lists.as_array().into_iter().flatten().map(listed).collect()
}

/// Every story's articles, those of one story together (a story is only joined once), and
/// each follow-up as its stories' articles, two stories at least. A story the model put in a
/// follow-up too is never joined: what it grouped it with joins the follow-up instead, as the
/// model often groups a reaction with its event as well.
fn read(input: &Value, stories: &[Told]) -> (Answer, Vec<FollowUp>) {
    let mut follow_ups = numbers(&input["follow_ups"], Some("event"));
    let mut groups = vec![];
    for group in numbers(&input["groups"], None) {
        match follow_ups.iter_mut().find(|f| group.iter().any(|n| f.contains(n))) {
            Some(follow_up) => {
                let more: Vec<usize> = group.into_iter().filter(|n| !follow_up.contains(n)).collect();
                follow_up.extend(more);
            }
            None => groups.push(group),
        }
    }
    let mut left: Vec<Option<&Vec<i64>>> = stories.iter().map(|(_, articles)| Some(articles)).collect();
    let mut same: Answer = groups.into_iter().map(|g| g.into_iter().filter_map(|n| left.get_mut(n)?.take()).flatten().copied().collect()).collect();
    same.extend(left.into_iter().flatten().cloned());
    same.retain(|articles| !articles.is_empty());
    let told = |f: Vec<usize>| -> FollowUp { f.into_iter().filter_map(|n| stories.get(n).map(|(_, a)| a.clone())).collect() };
    (same, follow_ups.into_iter().map(told).filter(|f| f.len() > 1).collect())
}

/// Ask the model which stories are one, and which are follow-ups of another; None if it doesn't say.
pub fn ask(model: &Model, stories: &[Told]) -> Result<Option<(Answer, Vec<FollowUp>)>, Failure> {
    let lines: Vec<String> = stories.iter().enumerate().map(|(n, (headline, _))| format!("[{}] {headline}", n + 1)).collect();
    Ok(model.ask(RUBRIC, &tool(), &lines.join("\n"))?.map(|input| read(&input, stories)))
}

/// Whether most of a story's articles are among these.
fn mostly(ids: impl ExactSizeIterator<Item = i64>, among: &HashSet<i64>) -> bool {
    let all = ids.len();
    ids.filter(|i| among.contains(i)).count() * 2 >= all
}

/// Whether the model has read this story beside the others.
pub fn settled(ids: &[i64], answers: &[Answer]) -> bool {
    answers.iter().any(|a| mostly(ids.iter().copied(), &a.iter().flatten().copied().collect()))
}

/// The groups follow-ups link now, two at a time, each story in the group where most of it is.
/// Merge reads a pair of stories again at every new headline, so a pair is linked only when most
/// of the readings that had them both linked them: one bad answer doesn't link them for good.
/// Nor does any answer link two that name no country in common, as what follows on from an
/// event names its place, or two that name none and share no word few others use.
pub fn among(groups: &[Vec<Item>], readings: &[Reading]) -> Vec<Vec<usize>> {
    let ids: Vec<HashSet<i64>> = groups.iter().map(|g| g.iter().map(|a| a.id).collect()).collect();
    let place = |story: &Vec<i64>| ids.iter().position(|g| mostly(story.iter().copied(), g));
    let mut seen: Vec<BTreeSet<usize>> = vec![];
    let mut linked: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for (read, follow_ups) in readings {
        let mut pairs = BTreeSet::new();
        for follow_up in follow_ups {
            let mut at = follow_up.iter().filter_map(place);
            let Some(event) = at.next() else { continue };
            pairs.extend(at.filter(|&k| k != event).map(|k| (event.min(k), event.max(k))));
        }
        for pair in pairs {
            *linked.entry(pair).or_default() += 1;
        }
        seen.push(read.iter().filter_map(place).collect());
    }
    let words = std::cell::OnceCell::new();
    let near = |a: usize, b: usize| {
        let (ca, cb) = (countries(&groups[a]), countries(&groups[b]));
        if !ca.is_empty() || !cb.is_empty() {
            return ca.keys().any(|iso| cb.contains_key(iso));
        }
        let (by_group, rare) = words.get_or_init(|| rare_words(groups));
        by_group[a].intersection(&by_group[b]).any(|w| rare.contains(w))
    };
    linked
        .into_iter()
        .filter(|&((a, b), n)| 2 * n > seen.iter().filter(|s| s.contains(&a) && s.contains(&b)).count() && near(a, b))
        .map(|((a, b), _)| vec![a, b])
        .collect()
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

/// The groups joined as the answers say, each where its biggest was.
pub fn apply(mut groups: Vec<Vec<Item>>, answers: &[Answer]) -> Vec<Vec<Item>> {
    for story in answers.iter().flatten().filter(|s| s.len() > 1) {
        let ids: HashSet<i64> = story.iter().copied().collect();
        let mut home: Option<usize> = None;
        for n in 0..groups.len() {
            if groups[n].is_empty() || !mostly(groups[n].iter().map(|a| a.id), &ids) {
                continue;
            }
            match home {
                None => home = Some(n),
                Some(h) => {
                    let more = std::mem::take(&mut groups[n]);
                    groups[h].extend(more);
                }
            }
        }
    }
    groups.retain(|g| !g.is_empty());
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(ids: &[i64]) -> Vec<Item> {
        let at = chrono::DateTime::from_timestamp(1_792_000_000, 0).unwrap();
        let item = |&id: &i64| Item { id, source: "ap".into(), title: "Cuba".into(), summary: None, url: String::new(), published: at };
        ids.iter().map(item).collect()
    }

    fn ids(groups: &[Vec<Item>]) -> Vec<Vec<i64>> {
        groups.iter().map(|g| g.iter().map(|a| a.id).collect()).collect()
    }

    #[test]
    fn the_answer_is_read_once_for_each_story() {
        let stories: Vec<Told> = [vec![1, 2], vec![3], vec![4]].map(|a| (String::new(), a)).to_vec();
        let said = json!({"groups": [{"event": "a", "stories": [1, 3, 9]}, {"event": "b", "stories": [3]}]});
        assert_eq!(read(&said, &stories).0, [vec![1, 2, 4], vec![3]]);
        assert_eq!(read(&json!({"groups": []}), &stories), (vec![vec![1, 2], vec![3], vec![4]], vec![]));
    }

    #[test]
    fn a_follow_up_is_its_stories_each_once_and_two_at_least() {
        let stories: Vec<Told> = [vec![1, 2], vec![3], vec![4]].map(|a| (String::new(), a)).to_vec();
        let said = json!({"groups": [], "follow_ups": [{"event": 1, "stories": [3, 3, 1, 9]}, {"event": 2, "stories": []}]});
        assert_eq!(read(&said, &stories).1, [vec![vec![1, 2], vec![4]]]);
    }

    #[test]
    fn a_story_in_a_follow_up_is_never_joined_its_group_joins_the_follow_up() {
        let stories: Vec<Told> = [vec![1], vec![2], vec![3], vec![4]].map(|a| (String::new(), a)).to_vec();
        let said = json!({"groups": [{"event": "a", "stories": [1, 3]}, {"event": "b", "stories": [2, 4]}], "follow_ups": [{"event": 3, "stories": [2]}]});
        let (same, follow_ups) = read(&said, &stories);
        assert_eq!(same, [vec![1], vec![2], vec![3], vec![4]]);
        assert_eq!(follow_ups, [vec![vec![3], vec![2], vec![1], vec![4]]]);
    }

    #[test]
    fn follow_ups_are_found_in_the_groups_their_stories_are_in_now() {
        let groups = [group(&[1, 2, 9]), group(&[3]), group(&[4, 5]), group(&[6]), group(&[7])];
        let read = vec![vec![1, 2], vec![3], vec![4], vec![6], vec![8], vec![9]];
        let follow_ups = vec![vec![vec![1, 2], vec![3]], vec![vec![4], vec![3]], vec![vec![6], vec![8]], vec![vec![1], vec![2, 9]]];
        assert_eq!(among(&groups, &[(read, follow_ups)]), [vec![0, 1], vec![1, 2]]);
    }

    #[test]
    fn stories_that_name_no_country_in_common_are_never_follow_ups() {
        let titled = |id: i64, title: &str| {
            let mut g = group(&[id]);
            g[0].title = title.into();
            g
        };
        let groups = [
            titled(1, "Ousted Bangladesh PM Hasina arrives at India border ahead of risky return home"),
            titled(2, "Student movement-backed Saicic wins Serbian presidency, vows to be president for all"),
            titled(3, "US military launches precision strike against Cuba"),
            titled(4, "South Africa condemns US military strikes against Cuba, foreign ministry says"),
        ];
        let read = vec![vec![1], vec![2], vec![3], vec![4]];
        let said = vec![vec![vec![1], vec![2]], vec![vec![3], vec![4]]];
        assert_eq!(among(&groups, &[(read, said)]), [vec![2, 3]]);
    }

    #[test]
    fn stories_that_name_no_country_are_follow_ups_only_with_a_word_few_others_use() {
        let mut groups: Vec<Vec<Item>> = [
            "渣打銀行個別市場網上及手機銀行服務曾受阻 稱大部分已陸續恢復",
            "livi App轉數快服務恢復正常 未發現未經授權資金轉帳 銀行稱",
            "九龍灣麗晶花園有單位電暖爐起火 3人吸入濃煙不適送院",
        ]
        .iter()
        .zip(1..)
        .map(|(title, id)| {
            let mut g = group(&[id]);
            g[0].title = (*title).into();
            g
        })
        .collect();
        groups.extend((10..40).map(|id| group(&[id])));
        let read = vec![vec![1], vec![2], vec![3]];
        let said = vec![vec![vec![1], vec![2], vec![3]]];
        assert_eq!(among(&groups, &[(read, said)]), [vec![0, 1]]);
    }

    #[test]
    fn a_pair_is_linked_only_while_most_readings_of_it_link_it() {
        let groups = [group(&[1]), group(&[2]), group(&[3])];
        let read = || vec![vec![1], vec![2], vec![3]];
        let once: Reading = (read(), vec![vec![vec![1], vec![2]], vec![vec![3], vec![2]]]);
        let apart: Reading = (read(), vec![vec![vec![3], vec![2]]]);
        assert_eq!(among(&groups, std::slice::from_ref(&once)), [vec![0, 1], vec![1, 2]]);
        assert_eq!(among(&groups, &[once.clone(), apart.clone()]), [vec![1, 2]]);
        assert_eq!(among(&groups, &[once, apart, (vec![vec![1]], vec![])]), [vec![1, 2]], "a reading without both says nothing");
    }

    #[test]
    fn stories_told_twice_are_joined_and_stay_joined_as_they_grow() {
        let answers = [vec![vec![1, 2, 4], vec![3]]];
        assert_eq!(ids(&apply(vec![group(&[1, 2, 7]), group(&[3]), group(&[4])], &answers)), [vec![1, 2, 7, 4], vec![3]]);
        assert_eq!(ids(&apply(vec![group(&[4, 5, 6]), group(&[1, 2])], &answers)), [vec![4, 5, 6], vec![1, 2]], "mostly other reports");
        assert!(settled(&[3, 8], &answers) && !settled(&[8], &answers));
    }
}
