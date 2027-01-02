//! What the language model said of the news's events, kept so it's asked once and read at every
//! regrouping: the events in a story (split), and the earlier event one comes of (relate).

use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::json;

use crate::engine::model::Time;
use crate::support::db::{self, t};
use crate::support::llm::Model;

/// One answer: the articles asked about, by id, as the stories they tell.
pub type Answer = Vec<Vec<i64>>;

/// One reading of relate's: the event asked about, and the earlier one it comes of, or nothing.
pub type Reading = (Vec<i64>, Vec<i64>);

/// The splits this model has given by a rubric, oldest first; none without a model.
pub fn splits(conn: &Connection, model: Option<&Model>, rubric: &str) -> Result<Vec<Answer>> {
    load(conn, model, rubric, "events")
}

/// This model's readings by a rubric, oldest first; none without a model.
pub fn readings(conn: &Connection, model: Option<&Model>, rubric: &str) -> Result<Vec<Reading>> {
    load(conn, model, rubric, "json_array(json(events), json(follow_ups))")
}

fn load<T: serde::de::DeserializeOwned>(conn: &Connection, model: Option<&Model>, rubric: &str, answer: &str) -> Result<Vec<T>> {
    let Some(model) = model else { return Ok(vec![]) };
    let mut stmt = conn.prepare(&format!("SELECT {answer} FROM reviews WHERE asker = ? ORDER BY id"))?;
    let rows = stmt.query_map([model.asker(rubric)], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.iter().map(|e| serde_json::from_str(e)).collect::<serde_json::Result<_>>()?)
}

pub fn save_split(conn: &Connection, model: &Model, rubric: &str, answer: &Answer, now: Time) -> Result<()> {
    save(conn, model, rubric, db::json_text(&json!(answer)), None, now)
}

pub fn save_reading(conn: &Connection, model: &Model, rubric: &str, (event, of): &Reading, now: Time) -> Result<()> {
    save(conn, model, rubric, db::json_text(&json!(event)), Some(db::json_text(&json!(of))), now)
}

fn save(conn: &Connection, model: &Model, rubric: &str, events: String, of: Option<String>, now: Time) -> Result<()> {
    conn.execute("INSERT INTO reviews (asker, events, follow_ups, at) VALUES (?, ?, ?, ?)", params![model.asker(rubric), events, of, t(now)])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str) -> Model {
        Model { url: String::new(), key: String::new(), name: name.into() }
    }

    #[test]
    fn another_models_answers_are_not_used() {
        let conn = db::open(std::path::Path::new(":memory:")).unwrap();
        let answer = vec![vec![1, 2], vec![3]];
        save_split(&conn, &model("a"), "split?", &answer, chrono::Utc::now()).unwrap();
        assert_eq!(splits(&conn, Some(&model("a")), "split?").unwrap(), [answer]);
        assert!(splits(&conn, Some(&model("b")), "split?").unwrap().is_empty());
        assert!(splits(&conn, None, "split?").unwrap().is_empty());
    }

    #[test]
    fn what_an_event_comes_of_is_kept_with_it() {
        let conn = db::open(std::path::Path::new(":memory:")).unwrap();
        let kept: [Reading; 2] = [(vec![2], vec![1]), (vec![3, 4], vec![])];
        for reading in &kept {
            save_reading(&conn, &model("a"), "relate?", reading, chrono::Utc::now()).unwrap();
        }
        assert_eq!(readings(&conn, Some(&model("a")), "relate?").unwrap(), kept);
    }
}
