//! Articles: the feeds' items stored as they come (once each), the places they name, and
//! the ones in the window a regrouping looks at.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use anyhow::Result;
use chrono::{Duration, NaiveDate, Timelike};
use indexmap::IndexMap;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use crate::engine::cluster::cluster;
use crate::support::db::{self, t};
use crate::geo::{locate, spots};
use crate::engine::model::{Item, Place, Spot, Time};
use crate::engine::news::{is_news, news_only};
use crate::engine::score::{BACKGROUND, HEADLINE, MAJOR, assess, match_itn, need, rank_features, weights};
use crate::engine::situations::{self, Topic};
use crate::sources::outlets::SOURCES;
use crate::support::common;
use super::window;

/// A feed item as the fetcher gives it.
pub struct FeedItem {
    pub url: String,
    pub source: String,
    pub outlet: String,
    pub title: String,
    pub summary: Option<String>,
    pub published: Option<Time>,
    pub updated: Option<Time>,
    pub position: Option<i64>,
}

/// Insert new articles; for ones seen before, refresh their position and when last updated.
pub fn store(conn: &Connection, items: &[FeedItem]) -> Result<usize> {
    let tx = conn.unchecked_transaction()?;
    let mut added = 0;
    for item in items {
        let known: Option<(i64, Option<String>)> =
            tx.prepare_cached("SELECT id, updated FROM articles WHERE url = ?")?.query_row([&item.url], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        match known {
            None => {
                let s = article_spots(&item.title, item.summary.as_deref());
                tx.execute(
                    "INSERT INTO articles (url, source, outlet, title, summary, published, position, fetched, spots, updated) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![
                        item.url, item.source, if item.outlet.is_empty() { &item.source } else { &item.outlet },
                        item.title, item.summary, item.published.map(t), item.position, t(db::now_utc()),
                        db::json_text(&serde_json::to_value(&s)?), item.updated.map(t)
                    ],
                )?;
                added += 1;
            }
            Some((id, updated)) => {
                tx.prepare_cached("UPDATE articles SET position = ? WHERE id = ?")?.execute(params![item.position, id])?;
                if let Some(u) = item.updated
                    && db::opt_time(updated).is_none_or(|old| u > old)
                {
                    tx.execute("UPDATE articles SET updated = ? WHERE id = ?", params![t(u), id])?;
                }
            }
        }
    }
    tx.commit()?;
    Ok(added)
}

/// The cities and regions an article names, worked out once when it's stored.
pub fn article_spots(title: &str, summary: Option<&str>) -> Vec<Spot> {
    spots(&format!("{title}. {}", summary.unwrap_or("")))
}

/// An article row, as the page and the situations read it.
#[derive(Clone, Debug)]
pub struct Article {
    pub id: i64,
    pub url: String,
    pub source: String,
    pub outlet: String,
    pub title: String,
    pub summary: Option<String>,
    pub published: Option<Time>,
    pub updated: Option<Time>,
    pub position: Option<i64>,
    pub fetched: Option<Time>,
    pub spots: Option<Vec<Spot>>,
}

pub const ARTICLE_COLUMNS: &str =
    "articles.id, articles.url, articles.source, articles.outlet, articles.title, articles.summary, articles.published, \
     articles.updated, articles.position, articles.fetched, articles.spots";

pub fn article_row(r: &rusqlite::Row) -> rusqlite::Result<Article> {
    let spots: Option<String> = r.get(10)?;
    Ok(Article {
        id: r.get(0)?,
        url: r.get(1)?,
        source: r.get(2)?,
        outlet: r.get(3)?,
        title: r.get(4)?,
        summary: r.get(5)?,
        published: db::opt_time(r.get(6)?),
        updated: db::opt_time(r.get(7)?),
        position: r.get(8)?,
        fetched: db::opt_time(r.get(9)?),
        spots: spots.and_then(|s| serde_json::from_str(&s).ok()),
    })
}

impl Article {
    pub fn as_item(&self) -> Item {
        Item {
            id: self.id,
            source: self.source.clone(),
            outlet: self.outlet.clone(),
            title: self.title.clone(),
            summary: self.summary.clone(),
            url: self.url.clone(),
            position: self.position,
            published: self.published.or(self.fetched).unwrap_or_else(db::now_utc),
        }
    }
}

/// The articles being grouped: out in the last two days (or fetched, when undated).
pub fn in_window(conn: &Connection, now: Time) -> Result<Vec<Article>> {
    let since = t(now - window());
    let sql = format!(
        "SELECT {ARTICLE_COLUMNS} FROM articles WHERE articles.published >= ? OR articles.published IS NULL AND articles.fetched >= ?"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![since, since], article_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}
