//! Headlines a reader swiped away: hidden from them from then on, and kept as what they
//! weren't interested in: the story as it was shown, its articles, and the snapshot the page
//! was made from then, so `situation train` can score it exactly as it was ranked against
//! the stories they kept.

use anyhow::Result;
use chrono::Duration;
use rusqlite::{Connection, params};
use serde_json::Value;

use crate::engine::model::Time;
use crate::support::db;
use crate::support::db::t;

/// How far back a reader's dismissals are sent with the page: longer than any story is shown.
fn shown_for() -> Duration {
    Duration::days(3)
}

/// A swipe's snapshot is at most this old, so the story swiped is in it.
fn snapshot_age() -> Duration {
    Duration::hours(2)
}

/// Hide `story` (as the published page shows it) from `user`. Again is no change.
pub fn dismiss(conn: &Connection, user: &str, story: &Value, now: Time) -> Result<()> {
    let id = story["id"].as_i64().ok_or_else(|| anyhow::anyhow!("a story without an id"))?;
    let snapshot = crate::reader::labels::snapshot_within(conn, now, snapshot_age())?;
    let mut stmt = conn.prepare("SELECT articles.url FROM story_articles JOIN articles ON articles.id = story_articles.article_id WHERE story_articles.story_id = ?")?;
    let urls: Vec<String> = stmt.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    conn.execute(
        "INSERT INTO dismissed (user, story_id, at, story, snapshot, urls) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT(user, story_id) DO NOTHING",
        params![user, id, t(now), db::json_text(story), snapshot, db::json_text(&serde_json::json!(urls))],
    )?;
    Ok(())
}

/// Show it again (the Undo).
pub fn restore(conn: &Connection, user: &str, id: i64) -> Result<()> {
    conn.execute("DELETE FROM dismissed WHERE user = ? AND story_id = ?", params![user, id])?;
    Ok(())
}

/// The stories `user` has dismissed lately, for the page to leave out.
pub fn recent(conn: &Connection, user: &str, now: Time) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare("SELECT story_id FROM dismissed WHERE user = ? AND at >= ? ORDER BY story_id")?;
    let ids = stmt.query_map(params![user, t(now - shown_for())], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// The story with `id` on the published page, if it's there.
pub fn on_page(page: &str, id: i64) -> Option<Value> {
    let page: Value = serde_json::from_str(page).ok()?;
    page["stories"].as_array()?.iter().find(|s| s["id"].as_i64() == Some(id)).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_dismissal_is_kept_per_reader_and_can_be_undone() {
        crate::support::paths::for_tests();
        let conn = db::open(std::path::Path::new(":memory:")).unwrap();
        let now = db::now_utc();
        let page = r#"{"stories": [{"id": 7, "headline": "Punch dies"}, {"id": 8, "headline": "Eisenkot sworn in"}]}"#;
        let story = on_page(page, 7).unwrap();
        assert_eq!(story, json!({"id": 7, "headline": "Punch dies"}));
        assert!(on_page(page, 9).is_none());
        dismiss(&conn, "al", &story, now).unwrap();
        dismiss(&conn, "al", &story, now).unwrap();
        assert_eq!(recent(&conn, "al", now).unwrap(), vec![7]);
        let (snapshot, urls): (Option<String>, String) =
            conn.query_row("SELECT snapshot, urls FROM dismissed WHERE user = 'al'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert!(snapshot.is_some_and(|s| crate::reader::labels::taken_at(&s).is_some()), "kept with the snapshot it can be scored on");
        assert_eq!(urls, "[]");
        assert!(recent(&conn, "bo", now).unwrap().is_empty());
        assert!(recent(&conn, "al", now + Duration::days(4)).unwrap().is_empty(), "old ones aren't sent, but are kept");
        restore(&conn, "al", 7).unwrap();
        assert!(recent(&conn, "al", now).unwrap().is_empty());
    }
}
