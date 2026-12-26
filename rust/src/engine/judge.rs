//! The language model as duty editor: which tier each event of the world's news belongs in
//! (tier.rs), whatever its coverage, and the country it happened in. An event is judged once,
//! and again only when articles join it; its verdict is kept, and every regrouping reads it.
//! Hong Kong's (local.rs) are kept here too.

use std::cmp::Reverse;

use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use crate::engine::model::{Item, Time};
use crate::engine::tier::Tier;
use crate::geo::country_place;
use crate::support::common;
use crate::support::db::{self, t};
use crate::support::failure::Failure;
use crate::support::llm::Model;

/// One event to a call: each is read whole.
pub const AT_ONCE: usize = 1;
const ARTICLES: usize = 20;
const SUMMARY_WORDS: usize = 35;

pub const RUBRIC: &str = "You sort the news for one reader who wants to know what is happening in the world. Sort the story these articles tell by how far it reaches, whatever its subject, as a whole and not by its latest report, and never by how many outlets carry it or how loudly.

- flash: grave, and it has happened. A war begins or ends, a coup, a government or national leader falls, a major escalation, a market crash, an attack or disaster so grave that a whole country stops for it. A threat or a warning is never flash.
- priority: it reaches well beyond the place, company or people it happened to.
  - always, however small or temporary today's step is: war and peace (fighting, strikes, truces, troops and weapons, threats of force between countries); who governs a country or a world body; national laws and policies and the court rulings on them; disputes, sanctions and deals between countries; terror attacks; deadly floods, landslides, earthquakes and crashes
  - business, technology, courts and science too, when a great many people feel it or it sets the course for others: a giant company banned, broken up, charged or collapsing; a landmark ruling; a breach of a great many people's data; an outage across countries; a new power or danger in AI; a real breakthrough in medicine or science
- routine: real news that stays with one company, industry, city, court or community. Share sales, results and products; ordinary trials; weather and travel; budgets and forecasts; trade rules for one kind of goods; remarks and opinions; a study or a mission going to plan; a local accident, freak accident or crime; a famous person's death.
- none: not news. Ceremonies, traditions, profiles, a royal or celebrity's daily life, sport and entertainment.

Also say where it happened: the two-letter code (ISO 3166-1) of the country it took place in, where the meeting was held, the attack landed or the law applies, not of those who comment on it. Hong Kong is HK, Taiwan TW, the Palestinian territories PS, Kosovo XK. \"none\" when it belongs to no one country.

Write nothing yourself: answer only by calling judge, once.";
pub(super) const ANSWERS: [Tier; 4] = [Tier::Flash, Tier::Priority, Tier::Routine, Tier::None];

/// What the model said of an event: the articles it read, the tier, and the country, if it's in one.
#[derive(Clone, Debug, PartialEq)]
pub struct Verdict {
    pub articles: Vec<i64>,
    pub tier: Tier,
    pub iso: Option<String>,
}

fn tool() -> Value {
    json!({
        "name": "judge",
        "description": "Record the judgement.",
        "input_schema": {
            "type": "object",
            "properties": {"new": {"type": "string"}, "tier": {"type": "string", "enum": ANSWERS.map(Tier::name)},
                           "country": {"type": "string", "description": "ISO 3166-1 alpha-2 code, or \"none\"."}},
            "required": ["new", "tier", "country"],
        },
    })
}

/// The newest of its articles.
fn prompt(event: &[Item]) -> String {
    let mut newest: Vec<&Item> = event.iter().collect();
    newest.sort_by_key(|a| Reverse((a.published, a.id)));
    let articles: Vec<String> =
        newest.iter().take(ARTICLES).map(|a| format!("{}\n{}", a.title, common::first_words(a.summary(), SUMMARY_WORDS))).collect();
    format!("Articles:\n\n{}", articles.join("\n\n"))
}

fn read(input: &Value, event: &[Item]) -> Option<Verdict> {
    Some(Verdict {
        articles: event.iter().map(|a| a.id).collect(),
        tier: Tier::named(input["tier"].as_str()?)?,
        iso: input["country"].as_str().and_then(country_place).map(|p| p.iso),
    })
}

/// Ask the model to judge events, a call each; one whose answer can't be read is left out.
pub fn ask(model: &Model, events: &[Vec<Item>]) -> Result<Vec<Verdict>, Failure> {
    let answers = events.iter().map(|event| Ok(model.ask(RUBRIC, &tool(), &prompt(event))?.and_then(|input| read(&input, event))));
    Ok(answers.collect::<Result<Vec<_>, Failure>>()?.into_iter().flatten().collect())
}

fn shared(ids: &[i64], verdict: &Verdict) -> usize {
    ids.iter().filter(|i| verdict.articles.contains(i)).count()
}

/// Whether an event has been judged as it stands: nothing has joined it since, and most of
/// what was judged is still in it.
pub fn settled(ids: &[i64], verdicts: &[Verdict]) -> bool {
    verdicts.iter().any(|v| shared(ids, v) == ids.len() && ids.len() * 2 >= v.articles.len())
}

/// The verdict on an event: the closest that covers half of it, the latest of equals.
pub fn verdict<'a>(ids: &[i64], verdicts: &'a [Verdict]) -> Option<&'a Verdict> {
    let likeness = |v: &Verdict| {
        let both = shared(ids, v);
        (both * 2 >= ids.len() && both > 0).then(|| both as f64 / (ids.len() + v.articles.len() - both) as f64)
    };
    common::max_by(verdicts.iter().enumerate().filter_map(|(n, v)| Some((likeness(v)?, n, v))), |&(alike, n, _)| (alike, n)).map(|(_, _, v)| v)
}

/// The verdicts this model has given by a rubric, oldest first; none without a model.
pub fn load(conn: &Connection, model: Option<&Model>, rubric: &str) -> Result<Vec<Verdict>> {
    let Some(model) = model else { return Ok(vec![]) };
    let mut stmt = conn.prepare("SELECT articles, tier, iso FROM verdicts WHERE asker = ? ORDER BY id")?;
    let rows = stmt.query_map([model.asker(rubric)], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)))?;
    rows.map(|row| {
        let (articles, tier, iso) = row?;
        Ok(Verdict { articles: serde_json::from_str(&articles)?, tier, iso })
    })
    .collect()
}

pub fn save(conn: &Connection, model: &Model, rubric: &str, v: &Verdict, now: Time) -> Result<()> {
    conn.execute(
        "INSERT INTO verdicts (asker, articles, tier, iso, at) VALUES (?, ?, ?, ?, ?)",
        params![model.asker(rubric), db::json_text(&json!(v.articles)), v.tier, v.iso, t(now)],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict_on(articles: &[i64], tier: Tier) -> Verdict {
        Verdict { articles: articles.to_vec(), tier, iso: Some("FR".into()) }
    }

    #[test]
    fn an_event_is_judged_again_when_articles_join_it() {
        let verdicts = [verdict_on(&[1, 2, 3], Tier::Priority)];
        assert!(settled(&[1, 2, 3], &verdicts));
        assert!(settled(&[2, 3], &verdicts), "one left the window");
        assert!(!settled(&[1, 2, 3, 4], &verdicts));
        assert!(!settled(&[3], &verdicts), "cut from the rest");
    }

    #[test]
    fn a_story_in_no_one_country_has_none() {
        let iso = |code: &str| read(&json!({"tier": "priority", "country": code}), &[]).unwrap().iso;
        assert_eq!(iso("PK").as_deref(), Some("PK"));
        assert_eq!(iso("none"), None);
    }

    #[test]
    fn until_then_its_last_verdict_stands() {
        let verdicts = [verdict_on(&[1, 2, 3, 4], Tier::Flash), verdict_on(&[1, 2], Tier::None), verdict_on(&[1, 2], Tier::Routine)];
        let tier = |ids: &[i64]| verdict(ids, &verdicts).map(|v| v.tier);
        assert_eq!(tier(&[1, 2, 5]), Some(Tier::Routine), "the closest, then the latest");
        assert_eq!(tier(&[3, 4]), Some(Tier::Flash));
        assert_eq!(tier(&[4, 6, 7]), None);
    }

    #[test]
    fn another_models_verdicts_are_not_used() {
        let conn = db::open(std::path::Path::new(":memory:")).unwrap();
        let model = |name: &str| Model { url: String::new(), key: String::new(), name: name.into() };
        save(&conn, &model("a"), RUBRIC, &verdict_on(&[1, 2], Tier::Priority), chrono::Utc::now()).unwrap();
        assert_eq!(load(&conn, Some(&model("a")), RUBRIC).unwrap(), [verdict_on(&[1, 2], Tier::Priority)]);
        assert!(load(&conn, Some(&model("a")), "another").unwrap().is_empty());
        assert!(load(&conn, Some(&model("b")), RUBRIC).unwrap().is_empty());
        assert!(load(&conn, None, RUBRIC).unwrap().is_empty());
    }
}
