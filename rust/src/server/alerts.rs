//! The little that can't wait, sent to people's phones through the dashboard (its
//! `/notify/send`): a flash story the moment it's breaking, a Hong Kong story most of the city's
//! newsrooms take up at once, and the Observatory's gravest warnings. Each goes once; the
//! dashboard's Settings lists what went. Everything else waits on the page.

use std::sync::LazyLock;

use anyhow::Result;
use chrono::Duration;
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use crate::engine::model::Time;
use crate::support::db::t;
use crate::support::http;

/// How many of Hong Kong's newsrooms must take a story up within three hours.
const LOCAL_AT_ONCE: u64 = 8;

/// The Observatory issuing a No. 8 signal or higher, or the black rainstorm warning.
static GRAVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^發出.*(八號|九號|十號|黑色暴雨)").unwrap());

pub struct Alert {
    /// What it's kept under, so it goes once.
    pub key: String,
    /// What else it tells: a running story's developments, sent already as stories of their own.
    pub covers: Vec<String>,
    pub title: String,
    pub body: String,
    /// The page it opens, under Situation's own path.
    pub url: String,
    pub tag: String,
}

/// What's worth a notification now: on the page as just published, and among the
/// Observatory's warnings as (link, title).
pub fn due(page: &Value, warnings: &[(String, String)]) -> Vec<Alert> {
    let mut alerts = vec![];
    for s in page["stories"].as_array().into_iter().flatten() {
        let (tier, joined) = (s["tier"].as_str().unwrap_or(""), s["joined"].as_u64().unwrap_or(0));
        let world = tier == "flash" && s["breaking"] == true;
        let local = tier == "local" && joined >= LOCAL_AT_ONCE;
        let Some(id) = s["id"].as_i64().filter(|_| world || local) else { continue };
        let place = s["place"].as_str().filter(|p| !p.is_empty()).unwrap_or(if local { "Hong Kong" } else { "" });
        let outlets = format!("{} {}", s["outlets"], if local { "newsrooms" } else { "outlets" });
        let body = if place.is_empty() { outlets } else { format!("{place} · {outlets}") };
        let covers = s["developments"].as_array().into_iter().flatten().filter_map(|d| d["id"].as_i64()).map(|d| format!("story:{d}")).collect();
        alerts.push(Alert {
            key: format!("story:{id}"),
            covers,
            title: s["headline"].as_str().unwrap_or("").to_string(),
            body,
            url: format!("#story-{id}"),
            tag: format!("situation-story-{id}"),
        });
    }
    for (link, title) in warnings {
        if GRAVE.is_match(title) && !title.contains("取消") {
            alerts.push(Alert {
                key: format!("hko:{link}"),
                covers: vec![],
                title: title.trim_start_matches("發出").to_string(),
                body: "香港天文台".into(),
                url: String::new(),
                tag: "situation-hko".into(),
            });
        }
    }
    alerts
}

/// The row that says alerts have been looked for before.
const START: &str = "start";

/// After a round: sends what's due and hasn't gone. The first time ever it only takes note,
/// so what was already on the page doesn't all arrive at once. When the dashboard doesn't take
/// one, the rest wait for the next round.
pub fn notify(conn: &Connection, now: Time, page: &Value) -> Result<()> {
    notify_with(conn, now, page, send)
}

fn notify_with(conn: &Connection, now: Time, page: &Value, send: impl Fn(&Alert) -> bool) -> Result<()> {
    let mut read = conn.prepare("SELECT url, title FROM articles WHERE source = 'hko' AND fetched >= ?")?;
    let warnings = read.query_map([t(now - Duration::hours(1))], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let known = |key: &str| conn.query_row("SELECT 1 FROM notified WHERE key = ?", [key], |_| Ok(())).is_ok();
    let keep = |key: &str| conn.execute("INSERT OR IGNORE INTO notified (key, at) VALUES (?, ?)", params![key, t(now)]);
    let first = !known(START);
    for alert in due(page, &warnings).into_iter().filter(|a| !known(&a.key)) {
        if !first && !alert.covers.iter().any(|k| known(k)) && !send(&alert) {
            break;
        }
        for key in std::iter::once(&alert.key).chain(&alert.covers) {
            keep(key)?;
        }
    }
    keep(START)?;
    conn.execute("DELETE FROM notified WHERE at < ? AND key != ?", params![t(now - Duration::days(30)), START])?;
    Ok(())
}

/// Through the dashboard, which knows whose phones to reach. Whether it took it.
fn send(alert: &Alert) -> bool {
    let root = std::env::var("APPLICATION_ROOT").unwrap_or_else(|_| "/situation".into());
    let body = json!({"app": "situation", "title": alert.title, "body": alert.body,
                      "url": format!("{}/{}", root.trim_end_matches('/'), alert.url), "tag": alert.tag});
    match http::dashboard("/notify/send", &body, 5) {
        Some(Ok(_)) => true,
        Some(Err(e)) => {
            eprintln!("alerts: the dashboard didn't take \"{}\": {}", alert.title, e.short());
            false
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::support::db;

    fn page(stories: Value) -> Value {
        json!({"stories": stories})
    }

    #[test]
    fn only_a_breaking_flash_a_city_wide_local_story_and_grave_warnings_are_due() {
        let stories = page(json!([
            {"id": 1, "tier": "flash", "breaking": true, "joined": 4, "outlets": 4, "place": "Cuba", "headline": "US strikes Cuba"},
            {"id": 2, "tier": "flash", "breaking": false, "joined": 1, "outlets": 9, "place": "Gaza", "headline": "Old news"},
            {"id": 3, "tier": "priority", "breaking": true, "joined": 6, "outlets": 6, "place": "Serbia", "headline": "Polls close"},
            {"id": 4, "tier": "local", "breaking": false, "joined": 8, "outlets": 9, "place": "", "headline": "大埔大火"},
            {"id": 5, "tier": "local", "breaking": false, "joined": 6, "outlets": 6, "place": "", "headline": "除夕延長通關"},
        ]));
        let warnings = [
            ("https://hko/#1".to_string(), "發出八號東北烈風或暴風信號".to_string()),
            ("https://hko/#2".to_string(), "發出紅色火災危險警告".to_string()),
            ("https://hko/#3".to_string(), "取消八號東北烈風或暴風信號".to_string()),
            ("https://hko/#4".to_string(), "發出黑色暴雨警告信號".to_string()),
        ];
        let due = due(&stories, &warnings);
        let keys: Vec<_> = due.iter().map(|a| a.key.as_str()).collect();
        assert_eq!(keys, ["story:1", "story:4", "hko:https://hko/#1", "hko:https://hko/#4"]);
        assert_eq!((due[0].body.as_str(), due[0].url.as_str()), ("Cuba · 4 outlets", "#story-1"));
        assert_eq!(due[1].body, "Hong Kong · 9 newsrooms");
        assert_eq!(due[2].title, "八號東北烈風或暴風信號");
    }

    #[test]
    fn each_goes_once_and_the_first_round_only_takes_note() {
        let conn = db::open(std::path::Path::new(":memory:")).unwrap();
        let now = chrono::DateTime::from_timestamp(1_798_000_000, 0).unwrap();
        let flash = |id: i64| json!({"id": id, "tier": "flash", "breaking": true, "joined": 3, "outlets": 3, "place": "", "headline": "h"});
        let sent = RefCell::new(vec![]);
        let send = |a: &Alert| {
            sent.borrow_mut().push(a.key.clone());
            true
        };
        notify_with(&conn, now, &page(json!([flash(1)])), send).unwrap();
        assert!(sent.borrow().is_empty());
        notify_with(&conn, now, &page(json!([flash(1), flash(2)])), send).unwrap();
        notify_with(&conn, now, &page(json!([flash(1), flash(2)])), send).unwrap();
        assert_eq!(*sent.borrow(), ["story:2"]);
        notify_with(&conn, now, &page(json!([flash(3)])), |_| false).unwrap();
        notify_with(&conn, now, &page(json!([flash(3)])), send).unwrap();
        assert_eq!(*sent.borrow(), ["story:2", "story:3"]);
        let mut thread = flash(4);
        thread["developments"] = json!([{"id": 3}, {"id": 5}]);
        notify_with(&conn, now, &page(json!([thread])), send).unwrap();
        notify_with(&conn, now, &page(json!([flash(5)])), send).unwrap();
        assert_eq!(*sent.borrow(), ["story:2", "story:3"], "a thread of one sent already, and its developments, go quietly");
    }
}
