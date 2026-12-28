//! The language model's merge: which of the day's stories are one story told twice, that the
//! rules (cluster, local) kept apart for want of words in common, and which follow on from
//! another, kept as stories of their own and linked into a thread. It reads every headline in
//! one call, once split has cut them into single stories.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Value, json};

use crate::engine::answers::Answer;
use crate::engine::model::Item;
use crate::support::failure::Failure;
use crate::support::llm::{self, Model};

pub const RUBRIC: &str = "These are today's news stories, one headline each. Some are the same story told twice, and some follow on from another: find both.

Two are the same story when they report the same happening, so that either headline could stand for the other: the same crash, crime, warning, law, visit or match. A topic, a place, a person or a kind of event in common isn't enough: two burglaries, two car crashes, two remarks on the economy or two attacks in one war are different stories. A reaction to an event, or what led up to it, is never the same story as the event.

A story follows another when it reports what that one event led to: a reaction to it, a response, a consequence or its next step, such as a government condemning a strike or a court ruling on an arrest. It stays a story of its own, in a thread with the event. Stories on one subject (chips, an election, a war) aren't a thread unless one answers the other.

Call same once, with a group for each story told more than once and a thread for each event that others follow, the event first. Most stories are told once and follow nothing. If unsure, leave them apart.";

/// What the threads are kept under, beside the groups: they change with the rubric.
pub fn follows() -> String {
    format!("{RUBRIC}\n\nthreads")
}

/// A story as the model reads it: its headline, and its articles by id.
pub type Told = (String, Vec<i64>);

fn tool() -> Value {
    json!({
        "name": "same",
        "description": "Record the stories told more than once.",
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
            "threads": {"type": "array", "items": {
                "type": "object",
                "properties": {
                    "event": {"type": "string", "description": "The event the others follow, in a few words."},
                    "stories": {"type": "array", "items": {"type": "integer"}, "description": "The event first, then those that follow it."},
                },
                "required": ["event", "stories"],
            }}},
            "required": ["groups"],
        },
    })
}

/// The stories the model listed, by number, each once in a list.
fn numbers(lists: &Value) -> Vec<Vec<usize>> {
    let listed = |list: &Value| {
        let mut seen = HashSet::new();
        list["stories"].as_array().into_iter().flatten().filter_map(llm::index).filter(|&n| seen.insert(n)).collect()
    };
    lists.as_array().into_iter().flatten().map(listed).collect()
}

/// Every story's articles, those of one story together (a story is only joined once), and
/// each thread as its stories' articles, two stories at least. A story the model also put in a
/// thread stays apart: its group is part of the thread instead.
fn read(input: &Value, stories: &[Told]) -> (Answer, Vec<Answer>) {
    let mut threads = numbers(&input["threads"]);
    let mut groups = vec![];
    for group in numbers(&input["groups"]) {
        match threads.iter_mut().find(|t| group.iter().any(|n| t.contains(n))) {
            Some(thread) => {
                let more: Vec<usize> = group.into_iter().filter(|n| !thread.contains(n)).collect();
                thread.extend(more);
            }
            None => groups.push(group),
        }
    }
    let mut left: Vec<Option<&Vec<i64>>> = stories.iter().map(|(_, articles)| Some(articles)).collect();
    let mut same: Answer = groups.into_iter().map(|g| g.into_iter().filter_map(|n| left.get_mut(n)?.take()).flatten().copied().collect()).collect();
    same.extend(left.into_iter().flatten().cloned());
    same.retain(|articles| !articles.is_empty());
    let told = |thread: Vec<usize>| -> Answer { thread.into_iter().filter_map(|n| stories.get(n).map(|(_, a)| a.clone())).collect() };
    (same, threads.into_iter().map(told).filter(|t| t.len() > 1).collect())
}

/// Ask the model which stories are one, and which follow another; None if it doesn't say.
pub fn ask(model: &Model, stories: &[Told]) -> Result<Option<(Answer, Vec<Answer>)>, Failure> {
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

/// The threads among the groups, each as the groups it links: two at least, every thread
/// the model has seen through them joined into one. A story is found where most of it is now.
pub fn threads(groups: &[Vec<Item>], answers: &[Answer]) -> Vec<Vec<usize>> {
    let ids: Vec<HashSet<i64>> = groups.iter().map(|g| g.iter().map(|a| a.id).collect()).collect();
    let mut root: Vec<usize> = (0..groups.len()).collect();
    fn top(root: &mut [usize], mut k: usize) -> usize {
        while root[k] != k {
            root[k] = root[root[k]];
            k = root[k];
        }
        k
    }
    for thread in answers {
        let found: Vec<usize> = thread.iter().filter_map(|story| ids.iter().position(|g| mostly(story.iter().copied(), g))).collect();
        for pair in found.windows(2) {
            let (a, b) = (top(&mut root, pair[0]), top(&mut root, pair[1]));
            root[a.max(b)] = a.min(b);
        }
    }
    let mut linked: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for k in 0..groups.len() {
        let r = top(&mut root, k);
        linked.entry(r).or_default().push(k);
    }
    linked.into_values().filter(|t| t.len() > 1).collect()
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
        let item = |&id: &i64| Item { id, source: "ap".into(), title: String::new(), summary: None, url: String::new(), published: at };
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
    fn a_thread_is_its_stories_each_once_and_two_at_least() {
        let stories: Vec<Told> = [vec![1, 2], vec![3], vec![4]].map(|a| (String::new(), a)).to_vec();
        let said = json!({"groups": [], "threads": [{"event": "a", "stories": [1, 3, 3, 9]}, {"event": "b", "stories": [2]}]});
        assert_eq!(read(&said, &stories).1, [vec![vec![1, 2], vec![4]]]);
    }

    #[test]
    fn a_story_in_a_thread_is_never_joined_its_group_joins_the_thread() {
        let stories: Vec<Told> = [vec![1], vec![2], vec![3], vec![4]].map(|a| (String::new(), a)).to_vec();
        let said = json!({"groups": [{"event": "a", "stories": [1, 3]}, {"event": "b", "stories": [2, 4]}], "threads": [{"event": "a", "stories": [3, 2]}]});
        let (same, threads) = read(&said, &stories);
        assert_eq!(same, [vec![1], vec![2], vec![3], vec![4]]);
        assert_eq!(threads, [vec![vec![3], vec![2], vec![1], vec![4]]]);
    }

    #[test]
    fn threads_link_the_groups_they_are_in_now_and_join_when_they_share_one() {
        let groups = [group(&[1, 2, 9]), group(&[3]), group(&[4, 5]), group(&[6]), group(&[7])];
        let answers = [vec![vec![1, 2], vec![3]], vec![vec![4], vec![3]], vec![vec![6], vec![8]]];
        assert_eq!(threads(&groups, &answers), [vec![0, 1, 2]]);
    }

    #[test]
    fn stories_told_twice_are_joined_and_stay_joined_as_they_grow() {
        let answers = [vec![vec![1, 2, 4], vec![3]]];
        assert_eq!(ids(&apply(vec![group(&[1, 2, 7]), group(&[3]), group(&[4])], &answers)), [vec![1, 2, 7, 4], vec![3]]);
        assert_eq!(ids(&apply(vec![group(&[4, 5, 6]), group(&[1, 2])], &answers)), [vec![4, 5, 6], vec![1, 2]], "mostly other reports");
        assert!(settled(&[3, 8], &answers) && !settled(&[8], &answers));
    }
}
