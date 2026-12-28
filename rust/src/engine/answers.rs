//! What the language model said of which articles tell one story, in split and in merge: kept,
//! so it's asked once, and read at every regrouping. Merge also says which stories follow on
//! from another, kept beside its stories in the same row.

use anyhow::Result;
use rusqlite::{Connection, params};
use serde_json::json;

use crate::engine::model::Time;
use crate::support::db::{self, t};
use crate::support::llm::Model;

/// One answer: the articles asked about, by id, as the stories they tell.
pub type Answer = Vec<Vec<i64>>;

/// One event and the stories that follow on from it, the event first, each by its articles.
pub type FollowUp = Vec<Vec<i64>>;

/// The answers this model has given to a rubric, oldest first; none without a model.
pub fn load(conn: &Connection, model: Option<&Model>, rubric: &str) -> Result<Vec<Answer>> {
    column(conn, model, rubric, "events")
}

/// Every follow-up in the answers this model has given to a rubric, oldest first.
pub fn follow_ups(conn: &Connection, model: Option<&Model>, rubric: &str) -> Result<Vec<FollowUp>> {
    Ok(column::<Vec<FollowUp>>(conn, model, rubric, "follow_ups")?.into_iter().flatten().collect())
}

fn column<T: serde::de::DeserializeOwned>(conn: &Connection, model: Option<&Model>, rubric: &str, name: &str) -> Result<Vec<T>> {
    let Some(model) = model else { return Ok(vec![]) };
    let sql = format!("SELECT {name} FROM reviews WHERE asker = ? AND {name} IS NOT NULL ORDER BY id");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([model.asker(rubric)], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.iter().map(|e| serde_json::from_str(e)).collect::<serde_json::Result<_>>()?)
}

/// Keep an answer, and with merge's, the follow-ups it named.
pub fn save(conn: &Connection, model: &Model, rubric: &str, answer: &Answer, follow_ups: Option<&[FollowUp]>, now: Time) -> Result<()> {
    conn.execute(
        "INSERT INTO reviews (asker, events, follow_ups, at) VALUES (?, ?, ?, ?)",
        params![model.asker(rubric), db::json_text(&json!(answer)), follow_ups.map(|f| db::json_text(&json!(f))), t(now)],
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
    fn follow_ups_are_kept_with_their_answer_and_read_together() {
        let conn = crate::support::db::open(std::path::Path::new(":memory:")).unwrap();
        let model = Model { url: String::new(), key: String::new(), name: "a".into() };
        let now = chrono::Utc::now();
        save(&conn, &model, "merge?", &vec![vec![1], vec![2], vec![3]], Some(&[vec![vec![1], vec![2]]]), now).unwrap();
        save(&conn, &model, "merge?", &vec![vec![4], vec![5]], Some(&[]), now).unwrap();
        save(&conn, &model, "merge?", &vec![vec![6], vec![7]], Some(&[vec![vec![6], vec![7]]]), now).unwrap();
        assert_eq!(load(&conn, Some(&model), "merge?").unwrap().len(), 3);
        assert_eq!(follow_ups(&conn, Some(&model), "merge?").unwrap(), [vec![vec![1], vec![2]], vec![vec![6], vec![7]]]);
    }
}
