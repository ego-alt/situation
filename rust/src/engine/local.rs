//! Hong Kong's own news, in Chinese: which reports are of one event, by the pairs of
//! characters they share (cluster.rs reads English words), and how much of the city each
//! reaches, by the language model, many events to a call. Most events here have one outlet.

use serde_json::{Value, json};

use crate::engine::cluster::average_linkage;
use crate::engine::judge::{ANSWERS, Verdict};
use crate::engine::model::Item;
use crate::engine::text::{Terms, tfidf};
use crate::engine::tier::Tier;
use crate::support::failure::Failure;
use crate::support::llm::Model;

/// How much of a report's beginning counts beside its title: more only makes reports less alike.
const ALIKE_CHARS: usize = 30;
/// How much of it the model reads.
const SUMMARY_CHARS: usize = 60;
const ALIKE: f64 = 0.15;
/// How many events the model judges in one call.
pub const AT_ONCE: usize = 40;

pub const RUBRIC: &str = "Sort Hong Kong's local news for someone who lives there: how much of the city does each numbered story reach? Not how loudly it's told.

- flash: the whole city stops. Typhoon signal 8 or above, a black rainstorm, a disaster with many dead, the Chief Executive falling.
- priority: a great many people here will feel it, or it sets the city's course. A law, policy, budget or election; a citywide change to housing, transport, health, schools, pay or prices; a landmark or national security ruling; an epidemic; a wide breakdown of trains, power or water; a weather warning in force; several dead.
- routine: it stays with one place, company, school, case or person. An accident, fire, crime or trial; one body's troubles or one firm's leak; a new service, campaign or police operation; holiday crowds; the day's forecast; remarks and appeals.
- none: not a report of news here. Entertainment, sport, food, shopping, travel and health tips, races and lotteries, promotions, podcasts, round-ups, opinion, features; news of elsewhere.

If unsure between two, take the lower. Call sort once, with every story.";

pub fn pairs(a: &Item) -> Terms {
    let text = a.title.chars().chain(a.summary().chars().take(ALIKE_CHARS));
    let kept: Vec<char> = text.filter(|c| c.is_alphanumeric()).collect();
    let mut out = Terms::new();
    for pair in kept.windows(2) {
        *out.entry(pair.iter().collect()).or_insert(0) += 1;
    }
    out
}

/// The reports grouped into events, each event's newest first. They're compared as whole
/// groups: one report like two others doesn't make one event of three car crashes.
pub fn groups(items: &[Item]) -> Vec<Vec<Item>> {
    let vectors = tfidf(&items.iter().map(pairs).collect::<Vec<_>>());
    let newest_first = |event: Vec<usize>| {
        let mut group: Vec<Item> = event.into_iter().map(|i| items[i].clone()).collect();
        group.sort_by_key(|a| std::cmp::Reverse((a.published, a.id)));
        group
    };
    average_linkage(&vectors.iter().collect::<Vec<_>>(), ALIKE).into_iter().map(newest_first).collect()
}

/// The report an event goes by: the newest that says more than its title, else the newest.
pub fn lead(reports: &[Item]) -> Option<&Item> {
    reports.iter().max_by_key(|a| (!a.summary().is_empty(), a.published, a.id))
}

fn tool() -> Value {
    json!({
        "name": "sort",
        "description": "Record each story's tier.",
        "input_schema": {
            "type": "object",
            "properties": {"stories": {"type": "array", "items": {
                "type": "object",
                "properties": {"n": {"type": "integer"}, "tier": {"type": "string", "enum": ANSWERS.map(Tier::name)}},
                "required": ["n", "tier"],
            }}},
            "required": ["stories"],
        },
    })
}

/// Each event on a line: its report's title, and how the report begins.
fn prompt(events: &[Vec<Item>]) -> String {
    let line = |(n, event): (usize, &Vec<Item>)| {
        let report = lead(event)?;
        Some(format!("[{}] {} | {}", n + 1, report.title, report.summary().chars().take(SUMMARY_CHARS).collect::<String>()))
    };
    events.iter().enumerate().filter_map(line).collect::<Vec<_>>().join("\n")
}

/// A verdict on each event it judged; one it left out is asked about again.
fn read(input: &Value, events: &[Vec<Item>]) -> Vec<Verdict> {
    let verdict = |said: &Value| {
        let event = events.get(usize::try_from(said["n"].as_u64()?).ok()?.checked_sub(1)?)?;
        Some(Verdict { articles: event.iter().map(|a| a.id).collect(), tier: Tier::named(said["tier"].as_str()?)?, iso: None })
    };
    input["stories"].as_array().into_iter().flatten().filter_map(verdict).collect()
}

/// Ask the model to judge events, `AT_ONCE` at most.
pub fn ask(model: &Model, events: &[Vec<Item>]) -> Result<Vec<Verdict>, Failure> {
    Ok(model.ask(RUBRIC, &tool(), &prompt(events))?.map_or(vec![], |input| read(&input, events)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_story_the_model_leaves_out_has_no_verdict() {
        let item = |id: i64| Item { id, source: "rthk".into(), title: "消息".into(), summary: None, url: String::new(), published: chrono::Utc::now() };
        let events = [vec![item(1)], vec![item(2), item(3)]];
        let said = read(&json!({"stories": [{"n": 2, "tier": "priority"}, {"n": 3, "tier": "none"}, {"n": 1, "tier": "huge"}]}), &events);
        assert_eq!(said.iter().map(|v| (v.articles.as_slice(), v.tier)).collect::<Vec<_>>(), [([2, 3].as_slice(), Tier::Priority)]);
    }

    fn events(titles: &[(&str, &str)]) -> Vec<Vec<i64>> {
        let items: Vec<Item> = titles
            .iter()
            .enumerate()
            .map(|(n, (source, title))| Item {
                id: n as i64, source: (*source).into(), title: (*title).into(), summary: None, url: String::new(),
                published: chrono::DateTime::from_timestamp(1_792_000_000 + n as i64, 0).unwrap(),
            })
            .collect();
        groups(&items).iter().map(|g| g.iter().map(|a| a.id).collect()).collect()
    }

    #[test]
    fn three_crashes_are_three_events() {
        let titles = [
            ("mingpao", "青朗公路私家車失控撞石壆 五旬男司機陷昏迷送院不治"),
            ("oncc", "中半山的士自炒撞壆 司機輕傷一度被困"),
            ("oncc", "秀茂坪男子捱的士撞 頭傷昏迷送院搶救"),
            ("oncc", "青朗公路私家車自炒撞壆 司機昏迷送院搶救不治"),
            ("now", "秀茂坪老翁被的士撞倒昏迷送院 司機涉危駕被捕"),
            ("rthk-local", "天文台發出霜凍警告"),
        ];
        assert_eq!(events(&titles), [vec![3, 0], vec![1], vec![4, 2], vec![5]]);
    }

    #[test]
    fn two_newsrooms_reports_of_one_event_are_one() {
        let titles = [
            ("mingpao", "寒冷天氣警告生效 明早市區約11度"),
            ("hko", "發出寒冷天氣警告"),
            ("rthk-local", "青衣貨車撞壆司機送院不治"),
            ("yahoo-hk", "平安夜尖沙咀人流管制 港鐵通宵行駛"),
            ("collective", "青衣貨車撞石壆 司機不治"),
            ("mingpao", "立法會通過修訂 明年四月實施"),
        ];
        assert_eq!(events(&titles), [vec![1, 0], vec![4, 2], vec![3], vec![5]]);
    }
}
