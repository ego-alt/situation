//! What the language model said of which articles tell one story, in split and in merge: kept,
//! so it's asked once, and read at every regrouping.

use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::json;

use crate::engine::model::Time;
use crate::support::db::{self, t};
use crate::support::llm::Model;

/// One answer: the articles asked about, by id, as the stories they tell.
pub type Answer = Vec<Vec<i64>>;

/// The answers this model has given to a rubric, oldest first; none without a model.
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

    #[test]
    fn another_models_answers_are_not_used() {
        let conn = crate::support::db::open(std::path::Path::new(":memory:")).unwrap();
        let model = |name: &str| Model { url: String::new(), key: String::new(), name: name.into() };
        let answer = vec![vec![1, 2], vec![3]];
        save(&conn, &model("a"), "split or merge?", &answer, chrono::Utc::now()).unwrap();
        assert_eq!(load(&conn, Some(&model("a")), "split or merge?").unwrap(), [answer]);
        assert!(load(&conn, Some(&model("b")), "split or merge?").unwrap().is_empty());
        assert!(load(&conn, None, "split or merge?").unwrap().is_empty());
    }
}
