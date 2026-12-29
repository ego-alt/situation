//! What the language model said of which articles tell one story, in split and in relate: kept,
//! so it's asked once, and read at every regrouping. Relate also says which event one follows,
//! kept in the same row.

use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::json;

use crate::engine::model::Time;
use crate::support::db::{self, t};
use crate::support::llm::Model;

/// One answer: the articles asked about, by id, as the stories they tell.
pub type Answer = Vec<Vec<i64>>;

/// One reading of relate's: the event asked about, and the event it follows, or none.
pub type Reading = (Answer, Answer);

/// The answers this model has given to a rubric, oldest first; none without a model.
pub fn load(conn: &Connection, model: Option<&Model>, rubric: &str) -> Result<Vec<Answer>> {
    column(conn, model, rubric, "events", "events")
}

/// Each of this model's readings that says what an event follows, oldest first.
pub fn readings(conn: &Connection, model: Option<&Model>, rubric: &str) -> Result<Vec<Reading>> {
    column(conn, model, rubric, "json_array(json(events), json(follow_ups))", "follow_ups")
}

fn column<T: serde::de::DeserializeOwned>(conn: &Connection, model: Option<&Model>, rubric: &str, name: &str, present: &str) -> Result<Vec<T>> {
    let Some(model) = model else { return Ok(vec![]) };
    let sql = format!("SELECT {name} FROM reviews WHERE asker = ? AND {present} IS NOT NULL ORDER BY id");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([model.asker(rubric)], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.iter().map(|e| serde_json::from_str(e)).collect::<serde_json::Result<_>>()?)
}

/// Keep an answer, and with relate's, what it follows.
pub fn save(conn: &Connection, model: &Model, rubric: &str, answer: &Answer, follows: Option<&Answer>, now: Time) -> Result<()> {
    conn.execute(
        "INSERT INTO reviews (asker, events, follow_ups, at) VALUES (?, ?, ?, ?)",
        params![model.asker(rubric), db::json_text(&json!(answer)), follows.map(|f| db::json_text(&json!(f))), t(now)],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_models_answers_are_not_used() {
        let conn = crate::support::db::open(std::path::Path::new(":memory:")).unwrap();
        let model = |name: &str| Model { url: String::new(), key: String::new(), name: name.into() };
        let answer = vec![vec![1, 2], vec![3]];
        save(&conn, &model("a"), "split or merge?", &answer, None, chrono::Utc::now()).unwrap();
        assert_eq!(load(&conn, Some(&model("a")), "split or merge?").unwrap(), [answer]);
        assert!(load(&conn, Some(&model("b")), "split or merge?").unwrap().is_empty());
        assert!(load(&conn, None, "split or merge?").unwrap().is_empty());
    }

    #[test]
    fn what_an_event_follows_is_kept_with_it_and_read_together() {
        let conn = crate::support::db::open(std::path::Path::new(":memory:")).unwrap();
        let model = Model { url: String::new(), key: String::new(), name: "a".into() };
        let now = chrono::Utc::now();
        save(&conn, &model, "relate?", &vec![vec![2]], Some(&vec![vec![1]]), now).unwrap();
        save(&conn, &model, "relate?", &vec![vec![3, 4]], Some(&vec![]), now).unwrap();
        assert_eq!(load(&conn, Some(&model), "relate?").unwrap(), [vec![vec![2]], vec![vec![3, 4]]]);
        assert_eq!(readings(&conn, Some(&model), "relate?").unwrap(), [(vec![vec![2]], vec![vec![1]]), (vec![vec![3, 4]], vec![])]);
    }
}
