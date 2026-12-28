//! The language model's merge: which of the day's stories are one story told twice, that the
//! rules (cluster, local) kept apart for want of words in common, and which are follow-ups of
//! another, kept as stories of their own. It reads every headline in one call, once split has
//! cut them into single stories.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::engine::answers::{Answer, FollowUp};
use crate::engine::model::Item;
use crate::support::failure::Failure;
use crate::support::llm::{self, Model};

pub const RUBRIC: &str = "These are today's news stories, one headline each. Some are the same story told twice, and some follow on from another: find both.

Two are the same story when they report the same happening, so that either headline could stand for the other: the same crash, crime, warning, law, visit or match. A topic, a place, a person or a kind of event in common isn't enough: two burglaries, two car crashes, two remarks on the economy or two attacks in one war are different stories. A reaction to an event, or what led up to it, is never the same story as the event.

A story is a follow-up of another when it reports what that one event led to: a reaction to it, a response, a consequence or its next step, such as a government condemning a strike or a court ruling on an arrest. It stays a story of its own. Stories on one subject (chips, an election, a war) aren't follow-ups unless one answers the other.

Call same once, with a group for each story told more than once, and follow_ups for each event that others follow on from: the event's number, and its follow-ups'. Most stories are told once and follow nothing. If unsure, leave them apart.";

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

/// Each follow-up as the groups its stories are in now, where most of each is: those still
/// two groups or more.
pub fn among(groups: &[Vec<Item>], follow_ups: &[FollowUp]) -> Vec<Vec<usize>> {
    let ids: Vec<HashSet<i64>> = groups.iter().map(|g| g.iter().map(|a| a.id).collect()).collect();
    let mut out = vec![];
    for follow_up in follow_ups {
        let mut found: Vec<usize> = vec![];
        for k in follow_up.iter().filter_map(|story| ids.iter().position(|g| mostly(story.iter().copied(), g))) {
            if !found.contains(&k) {
                found.push(k);
            }
        }
        if found.len() > 1 {
            out.push(found);
        }
    }
    out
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
        let follow_ups = [vec![vec![1, 2], vec![3]], vec![vec![4], vec![3]], vec![vec![6], vec![8]], vec![vec![1], vec![2, 9]]];
        assert_eq!(among(&groups, &follow_ups), [vec![0, 1], vec![2, 1]]);
    }

    #[test]
    fn stories_told_twice_are_joined_and_stay_joined_as_they_grow() {
        let answers = [vec![vec![1, 2, 4], vec![3]]];
        assert_eq!(ids(&apply(vec![group(&[1, 2, 7]), group(&[3]), group(&[4])], &answers)), [vec![1, 2, 7, 4], vec![3]]);
        assert_eq!(ids(&apply(vec![group(&[4, 5, 6]), group(&[1, 2])], &answers)), [vec![4, 5, 6], vec![1, 2]], "mostly other reports");
        assert!(settled(&[3, 8], &answers) && !settled(&[8], &answers));
    }
}
