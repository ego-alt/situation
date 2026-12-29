//! The language model's merge: which of the day's stories are one story told twice, that the
//! rules (cluster, local) kept apart for want of words in common. It reads every headline in one
//! call, once split has cut them into single stories. It names follow-ups too, a reaction or a
//! response to another: those are never joined, and only that, as what links them into a running
//! story is follows.rs's to say. Without them, it joins every story on one subject.

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::engine::answers::Answer;
use crate::engine::model::Item;
use crate::support::failure::Failure;
use crate::support::llm::{self, Model};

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

/// Every story's articles, those of one story together: a story is only joined once, and one
/// the model put in a follow-up never.
fn read(input: &Value, stories: &[Told]) -> Answer {
    let following: HashSet<usize> = numbers(&input["follow_ups"], Some("event")).into_iter().flatten().collect();
    let groups = numbers(&input["groups"], None).into_iter().map(|g| g.into_iter().filter(|n| !following.contains(n)));
    let mut left: Vec<Option<&Vec<i64>>> = stories.iter().map(|(_, articles)| Some(articles)).collect();
    let mut same: Answer = groups.into_iter().map(|g| g.into_iter().filter_map(|n| left.get_mut(n)?.take()).flatten().copied().collect()).collect();
    same.extend(left.into_iter().flatten().cloned());
    same.retain(|articles| !articles.is_empty());
    same
}

/// Ask the model which stories are one; None if it doesn't say.
pub fn ask(model: &Model, stories: &[Told]) -> Result<Option<Answer>, Failure> {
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
        assert_eq!(read(&said, &stories), [vec![1, 2, 4], vec![3]]);
        assert_eq!(read(&json!({"groups": []}), &stories), [vec![1, 2], vec![3], vec![4]]);
    }

    #[test]
    fn a_story_in_a_follow_up_is_never_joined() {
        let stories: Vec<Told> = [vec![1], vec![2], vec![3], vec![4]].map(|a| (String::new(), a)).to_vec();
        let said = json!({"groups": [{"event": "a", "stories": [1, 2, 3]}], "follow_ups": [{"event": 4, "stories": [3]}]});
        assert_eq!(read(&said, &stories), [vec![1, 2], vec![3], vec![4]]);
    }

    #[test]
    fn stories_told_twice_are_joined_and_stay_joined_as_they_grow() {
        let answers = [vec![vec![1, 2, 4], vec![3]]];
        assert_eq!(ids(&apply(vec![group(&[1, 2, 7]), group(&[3]), group(&[4])], &answers)), [vec![1, 2, 7, 4], vec![3]]);
        assert_eq!(ids(&apply(vec![group(&[4, 5, 6]), group(&[1, 2])], &answers)), [vec![4, 5, 6], vec![1, 2]], "mostly other reports");
        assert!(settled(&[3, 8], &answers) && !settled(&[8], &answers));
    }
}
