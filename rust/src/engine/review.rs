//! The language model's split: is a story one event, or several the rules (cluster, local) ran
//! together? A story is asked about whole, its answer kept, and every
//! regrouping cuts its groups as the answers say. The parts of a cut story are asked about the
//! next round, like any story that has changed. With no answers the rules' groups stand.

use std::cmp::Reverse;
use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use crate::engine::model::{Item, Time};
use crate::engine::text::{Terms, cosine, tfidf};
use crate::support::common;
use crate::support::db::{self, t};
use crate::support::failure::Failure;
use crate::support::llm::Model;

const SUMMARY_WORDS: usize = 35;

pub const RUBRIC: &str = r#"These news articles were put together because they share names, places or words. Sort them into the stories they tell.

A story is one thing a reader follows from start to finish: what led up to it, the event itself, and all that came of it (a rising toll, arrests, reactions, breaches, calls for more, tributes, effects on markets). All of that is one story, however long it runs and however many turns it takes. Never split it into stages, angles or places.

Two stories are different when each would have happened without the other. Sharing a war, a country, a leader or a topic doesn't make them one, nor does an article that mentions both: put that under the one its headline is mostly about.

Examples:
- "Quake kills 40 in Nepal", "Nepal quake toll passes 100", "India sends rescue teams to Nepal": one story.
- "Strikes kill 9 hours before truce", "Truce begins", "Both sides report breaches", "Leaders urge a longer truce": one story.
- "Quake kills 40 in Nepal", "Quake shakes Chile, no damage reported": two stories.
- "Singer dies at 80", "Stars pay tribute to singer", "A life in pictures": one story.
- "Singer dies at 80", "Remembering singer, president says he has no plan for war": two stories.
- "President and Modi agree trade deal", "President sacks finance minister": two stories.

First settle what the separate stories are, then place each article. Answer only by calling record_events, once, with every article in exactly one of them."#;

/// One answer: the articles asked about, by id, as the events they report.
pub type Answer = Vec<Vec<i64>>;

fn tool() -> Value {
    json!({
        "name": "record_events",
        "description": "Record how the articles split into events.",
        "input_schema": {
            "type": "object",
            "properties": {"events": {"type": "array", "items": {
                "type": "object",
                "properties": {
                    "event": {"type": "string", "description": "What happened, in a few words."},
                    "articles": {"type": "array", "items": {"type": "integer"}, "description": "The numbers of all the articles that report it."},
                },
                "required": ["event", "articles"],
            }}},
            "required": ["events"],
        },
    })
}

fn prompt(articles: &[&Item]) -> String {
    let lines: Vec<String> = articles
        .iter()
        .enumerate()
        .map(|(n, a)| {
            let summary = common::first_words(a.summary(), SUMMARY_WORDS);
            let head = format!("[{}] {} · {}\n{}", n + 1, a.source.as_str(), a.published.format("%a %d %b %H:%M UTC"), a.title);
            if summary.is_empty() { head } else { format!("{head}\n{summary}") }
        })
        .collect();
    format!("Articles:\n\n{}", lines.join("\n\n"))
}

/// The answer as article ids, if it has no article twice and has any two together: the rules
/// found them alike, so all of them apart is the model giving up. One it leaves out is in the
/// story when there's only one, and otherwise placed by likeness (sorted).
fn read(input: &Value, articles: &[&Item]) -> Option<Answer> {
    let id = |n: &Value| Some(articles.get(usize::try_from(n.as_u64()?).ok()?.checked_sub(1)?)?.id);
    let events = input["events"].as_array()?.iter();
    let mut events: Answer = events.map(|e| e["articles"].as_array()?.iter().map(id).collect()).collect::<Option<_>>()?;
    events.retain(|e| !e.is_empty());
    if events.len() < 2 {
        return Some(vec![articles.iter().map(|a| a.id).collect()]);
    }
    let got = events.concat();
    let twice = got.iter().collect::<HashSet<_>>().len() < got.len();
    let apart = articles.len() > 2 && events.iter().all(|e| e.len() == 1);
    (!twice && !apart).then_some(events)
}

/// Ask the model to sort a story's articles into events: taken as one event if the answer
/// doesn't add up.
pub fn ask(model: &Model, story: &[Item]) -> Result<Answer, Failure> {
    let mut articles: Vec<&Item> = story.iter().collect();
    articles.sort_by_key(|a| (a.published, a.id));
    let answer = model.ask(RUBRIC, &tool(), &prompt(&articles))?.and_then(|input| read(&input, &articles));
    Ok(answer.unwrap_or_else(|| vec![articles.iter().map(|a| a.id).collect()]))
}

/// Whether the model has said these articles are one event.
pub fn settled(ids: &[i64], answers: &[Answer]) -> bool {
    answers.iter().any(|a| a.len() == 1 && ids.iter().all(|i| a[0].contains(i)))
}

/// The groups cut as the answers (oldest first) say, biggest first. `terms` are what the
/// groups' reports are compared by.
pub fn apply(groups: Vec<Vec<Item>>, answers: &[Answer], terms: fn(&Item) -> Terms) -> Vec<Vec<Item>> {
    let mut out: Vec<Vec<Item>> = groups.into_iter().flat_map(|g| cut(g, answers, 0, terms)).collect();
    out.sort_by_key(|g| Reverse(g.len()));
    out
}

/// A group cut by the answer that knows most of it (at least half), and its parts by the
/// answers since that one, or by one about exactly them.
fn cut(group: Vec<Item>, answers: &[Answer], since: usize, terms: fn(&Item) -> Terms) -> Vec<Vec<Item>> {
    if group.len() < 2 {
        return vec![group];
    }
    let ids: HashSet<i64> = group.iter().map(|a| a.id).collect();
    let best = answers
        .iter()
        .enumerate()
        .filter_map(|(n, a)| {
            let shared = a.iter().flatten().filter(|i| ids.contains(i)).count();
            let exact = shared == ids.len() && shared == a.iter().map(Vec::len).sum::<usize>();
            ((n >= since && shared * 2 >= ids.len()) || exact).then_some((shared, n))
        })
        .max();
    let Some((_, n)) = best else { return vec![group] };
    let parts = sorted(group, &answers[n], terms);
    if parts.len() < 2 {
        return parts;
    }
    parts.into_iter().flat_map(|p| cut(p, answers, since.max(n + 1), terms)).collect()
}

/// The group's articles by the answer's events; one it doesn't have goes to the most alike.
fn sorted(group: Vec<Item>, answer: &Answer, terms: fn(&Item) -> Terms) -> Vec<Vec<Item>> {
    let known: Vec<Option<usize>> = group.iter().map(|a| answer.iter().position(|e| e.contains(&a.id))).collect();
    let present: Vec<usize> = (0..answer.len()).filter(|e| known.contains(&Some(*e))).collect();
    if present.len() < 2 {
        return vec![group];
    }
    let vectors = tfidf(&group.iter().map(terms).collect::<Vec<_>>());
    let likeness = |i: usize, e: usize| {
        let members: Vec<usize> = (0..group.len()).filter(|&j| known[j] == Some(e)).collect();
        members.iter().map(|&j| cosine(&vectors[i], &vectors[j])).sum::<f64>() / members.len() as f64
    };
    let home: Vec<usize> = (0..group.len())
        .map(|i| known[i].unwrap_or_else(|| common::max_by(present.iter().copied(), |&e| likeness(i, e)).expect("two events")))
        .collect();
    let mut parts: Vec<Vec<Item>> = vec![vec![]; answer.len()];
    for (a, e) in group.into_iter().zip(home) {
        parts[e].push(a);
    }
    parts.retain(|p| !p.is_empty());
    parts
}

/// The answers this model has given to a rubric (this one's, or merge's), oldest first; none without a model.
pub fn load(conn: &Connection, model: Option<&Model>, rubric: &str) -> Result<Vec<Answer>> {
    let Some(model) = model else { return Ok(vec![]) };
    let mut stmt = conn.prepare("SELECT events FROM reviews WHERE asker = ? ORDER BY id")?;
    let rows = stmt.query_map([model.asker(rubric)], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.iter().map(|e| serde_json::from_str(e)).collect::<serde_json::Result<_>>()?)
}

pub fn save(conn: &Connection, model: &Model, rubric: &str, answer: &Answer, now: Time) -> Result<()> {
    conn.execute("INSERT INTO reviews (asker, events, at) VALUES (?, ?, ?)", params![model.asker(rubric), db::json_text(&json!(answer)), t(now)])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::cluster::terms;

    fn item(id: i64, title: &str) -> Item {
        Item {
            id, source: "bbc".into(), title: title.into(), summary: None, url: format!("https://example.com/{id}"),
            published: chrono::DateTime::from_timestamp(1_792_000_000 + id, 0).unwrap(),
        }
    }

    fn floods() -> Vec<Item> {
        vec![
            item(1, "Dozens killed in second deadly mudslide in Peru in a week"),
            item(2, "At least 23 dead in new Peru mudslide"),
            item(3, "Dozens of miners trapped in Bolivia after flash floods"),
            item(4, "Peru mudslide death toll rises to 31"),
            item(5, "Bolivia: rescuers reach trapped miners after floods"),
        ]
    }

    fn ids(groups: &[Vec<Item>]) -> Vec<Vec<i64>> {
        groups.iter().map(|g| g.iter().map(|a| a.id).collect()).collect()
    }

    /// An answer as the model gives it.
    fn said(events: Value) -> Value {
        let events: Vec<Value> = events.as_array().unwrap().iter().map(|e| json!({"event": "what happened", "articles": e})).collect();
        json!({"events": events})
    }

    #[test]
    fn without_an_answer_the_rules_stand() {
        assert_eq!(ids(&apply(vec![floods()], &[], terms)), [vec![1, 2, 3, 4, 5]]);
        assert_eq!(ids(&apply(vec![floods()], &[vec![vec![8], vec![9]]], terms)), [vec![1, 2, 3, 4, 5]]);
    }

    #[test]
    fn a_later_report_joins_the_event_it_resembles() {
        let answers = [vec![vec![1, 2], vec![3]]];
        assert_eq!(ids(&apply(vec![floods()], &answers, terms)), [vec![1, 2, 4], vec![3, 5]]);
    }

    #[test]
    fn parts_are_cut_by_later_answers_not_earlier_ones() {
        let (first, then) = (vec![vec![1, 2, 4], vec![3, 5]], vec![vec![1, 2], vec![4]]);
        assert_eq!(ids(&apply(vec![floods()], &[first.clone(), then.clone()], terms)), [vec![1, 2], vec![3, 5], vec![4]]);
        let stale = vec![vec![1], vec![2, 4, 9]];
        assert_eq!(ids(&apply(vec![floods()], &[stale, first], terms)), [vec![1, 2, 4], vec![3, 5]]);
    }

    #[test]
    fn a_story_is_settled_once_said_to_be_one_event() {
        let answers = [vec![vec![1, 2, 4], vec![3, 5]], vec![vec![1, 2, 4]]];
        assert!(settled(&[1, 2], &answers));
        assert!(!settled(&[3, 5], &answers));
        assert!(!settled(&[1, 2, 6], &answers));
    }

    #[test]
    fn an_answer_has_no_article_twice_and_some_together() {
        let items = floods();
        let articles: Vec<&Item> = items[..3].iter().collect();
        assert_eq!(read(&said(json!([[1, 2], [3]])), &articles), Some(vec![vec![1, 2], vec![3]]));
        assert_eq!(read(&said(json!([[1, 2]])), &articles), Some(vec![vec![1, 2, 3]]), "one story has them all");
        assert_eq!(read(&said(json!([[1, 2], [4]])), &items.iter().collect::<Vec<_>>()), Some(vec![vec![1, 2], vec![4]]), "the rest are placed by likeness");
        for bad in [json!([[1, 2], [2, 3]]), json!([[0, 1, 2, 3]]), json!([[1], [2], [3]])] {
            assert_eq!(read(&said(bad.clone()), &articles), None, "{bad}");
        }
        assert_eq!(read(&json!({"events": "all"}), &articles), None);
    }

    /// A model that gives these answers in turn, then closes; None is an error status.
    fn fake(answers: Vec<Option<Value>>) -> Model {
        use std::io::{Read, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for answer in answers {
                let (mut to, _) = server.accept().unwrap();
                let (mut got, mut buf) = (vec![], [0; 4096]);
                loop {
                    let n = to.read(&mut buf).unwrap();
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_lowercase();
                    let Some(head) = text.find("\r\n\r\n") else { continue };
                    let length: usize = text.split("content-length: ").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
                    if got.len() >= head + 4 + length {
                        break;
                    }
                }
                let status = if answer.is_some() { "200 OK" } else { "503 Service Unavailable" };
                let body = json!({"content": [{"type": "tool_use", "name": "record_events", "input": answer.map(said)}]}).to_string();
                write!(to, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        Model { url, key: "key".into(), name: "fake".into() }
    }

    #[test]
    fn a_bad_answer_is_taken_as_one_event() {
        let (good, bad) = (Some(json!([[1, 2, 4], [3, 5]])), Some(json!([[1, 2], [2, 3]])));
        assert_eq!(ask(&fake(vec![good]), &floods()).unwrap(), [vec![1, 2, 4], vec![3, 5]]);
        assert_eq!(ask(&fake(vec![bad]), &floods()).unwrap(), [vec![1, 2, 3, 4, 5]]);
        assert!(ask(&fake(vec![None]), &floods()).is_err());
    }

    #[test]
    fn another_models_answers_are_not_used() {
        let conn = crate::support::db::open(std::path::Path::new(":memory:")).unwrap();
        let model = |name: &str| Model { url: String::new(), key: String::new(), name: name.into() };
        let answer = vec![vec![1, 2], vec![3]];
        save(&conn, &model("a"), RUBRIC, &answer, chrono::Utc::now()).unwrap();
        assert_eq!(load(&conn, Some(&model("a")), RUBRIC).unwrap(), [answer]);
        assert!(load(&conn, Some(&model("b")), RUBRIC).unwrap().is_empty());
        assert!(load(&conn, None, RUBRIC).unwrap().is_empty());
    }
}
