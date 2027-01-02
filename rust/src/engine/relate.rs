//! Which earlier event each one belongs with, by the language model: the same thing told in other
//! words, or what it came of. Each event worth a place on the page is asked about once, beside
//! only the earlier ones it could belong with (`candidates`), and again only once it's mostly
//! other reports. Events so linked are one running story (situations.rs).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use serde_json::{Value, json};

use crate::engine::answers::Reading;
use crate::engine::model::{Item, STORY, Time};
use crate::engine::text::countries;
use crate::engine::{cluster, local};
use crate::support::failure::Failure;
use crate::support::llm::{self, Model};

/// A word one group in this many uses, or fewer, is one few use.
const RARE: usize = 10;

/// How many such words two groups must share.
const SHARED: usize = 2;

/// How many of an event's headlines the model reads.
const HEADLINES: usize = 3;

pub static RUBRIC: LazyLock<String> = LazyLock::new(|| {
    format!(
        "Here are a new event in the news and earlier ones, each with when it broke and its headlines. Is it a new story, or the same story as an earlier one?\n\n{STORY}\n\n\
         Most are new stories: answer 0. Name an earlier event only if the new one would not have happened without it, or if both report the same thing."
    )
});

/// An event as the model reads it: its line, and its articles by id.
pub type Told = (String, Vec<i64>);

fn tool() -> Value {
    json!({
        "name": "relate",
        "description": "Record which earlier event is the same story.",
        "input_schema": {
            "type": "object",
            "properties": {"earlier": {"type": "integer", "description": "The earlier event's number, or 0 for none."}},
            "required": ["earlier"],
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

/// Ask which of the earlier events a new one comes of, by its place among them.
pub fn ask(model: &Model, event: &Told, earlier: &[&Told]) -> Result<Option<usize>, Failure> {
    let said = model.ask(&RUBRIC, &tool(), &prompt(event, earlier))?;
    Ok(said.and_then(|input| llm::index(&input["earlier"])).filter(|&n| n < earlier.len()))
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

/// Whether the model has been asked about this event as it stands.
pub fn settled(ids: &[i64], readings: &[Reading]) -> bool {
    let now: HashSet<i64> = ids.iter().copied().collect();
    readings.iter().any(|(event, _)| mostly(ids, &event.iter().copied().collect()) && mostly(event, &now))
}

/// The groups linked now, each pair the earlier then the one that came of it, each event in the
/// group where most of it is. A group's newest answer stands.
pub fn links(groups: &[Vec<Item>], readings: &[Reading]) -> Vec<(usize, usize)> {
    let ids: Vec<HashSet<i64>> = groups.iter().map(|g| g.iter().map(|a| a.id).collect()).collect();
    let place = |event: &Vec<i64>| ids.iter().position(|g| !event.is_empty() && mostly(event, g));
    let mut earlier: BTreeMap<usize, Option<usize>> = BTreeMap::new();
    for (event, of) in readings.iter().rev() {
        if let Some(k) = place(event) {
            earlier.entry(k).or_insert_with(|| place(of));
        }
    }
    earlier.into_iter().filter_map(|(k, of)| Some((of.filter(|&of| of != k)?, k))).collect()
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

    #[test]
    fn an_event_reads_as_its_headline_and_other_outlets() {
        let report = |source: &str, title: &str| Item { source: source.into(), ..titled(1, title).remove(0) };
        let reports = [report("ap", "Fico meets Putin"), report("ap", "Fico in Moscow"), report("dw", "fico meets putin"), report("ft", "Putin hosts Fico"), report("bbc", "More")];
        assert_eq!(line("Fico meets Putin", &reports), "10-14 17:46 Fico meets Putin / Putin hosts Fico / More");
    }

    #[test]
    fn an_event_is_asked_once_until_it_is_mostly_others() {
        let readings: Vec<Reading> = vec![(vec![1, 2], vec![])];
        assert!(settled(&[1, 2], &readings) && settled(&[1, 2, 3, 4], &readings));
        assert!(!settled(&[1, 3, 4, 5], &readings) && !settled(&[9], &readings));
        assert!(!settled(&[1], &[(vec![1, 2, 3], vec![])]), "a small part of the event asked about");
    }

    #[test]
    fn a_groups_newest_answer_stands() {
        let groups = [titled(1, "US strikes Cuba"), titled(2, "Protests in Havana against US strikes on Cuba"), titled(3, "Cuba cuts ties with US")];
        let (protests, ties): (Reading, Reading) = ((vec![2], vec![1]), (vec![3], vec![1]));
        assert_eq!(links(&groups, &[protests.clone(), ties.clone()]), [(0, 1), (0, 2)]);
        assert_eq!(links(&groups, &[protests, ties, (vec![3], vec![])]), [(0, 1)]);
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
