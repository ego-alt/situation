//! Reading Polymarket (only read: nothing is traded): the events closing in an issue's week,
//! slimmed to what the forecast uses, and a market's chance and result.

use std::collections::HashSet;
use std::sync::LazyLock;
use anyhow::Result;
use chrono::Duration;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use crate::support::db::{self, t};
use crate::dispatch::{latest, out};
use crate::support::http;
use crate::support::failure::{Failure, Fields, bad, float_or_zero, s, text, truthy};
use crate::engine::model::Time;
use crate::server::page::iso;
use crate::support::random::Random;
use crate::sources::outlets::by_key;
use crate::engine::text::{Terms, cosine, tfidf, tokens};
use crate::sources::endpoints::{POLYMARKET_EVENTS, POLYMARKET_MARKET};
use super::every;
use super::choose::{CATEGORIES, Pick, eligible};
use super::state::ask;

// ---------- Polymarket ----------

/// Every question an issue out at `start` could ask, from every category read (read_events,
/// then eligible). Each event is judged as its page comes in and only its candidate kept: the
/// pages come to a hundred MB of JSON. An event read again replaces the first, in its position.
pub(super) fn candidates(start: Time, end: Time) -> Result<Vec<Pick>, Failure> {
    let mut seen: indexmap::IndexMap<String, Option<Pick>> = indexmap::IndexMap::new();
    for slug in CATEGORIES {
        for offset in (0..2000).step_by(100) {
            let params = [
                ("tag_slug", slug.to_string()), ("closed", "false".into()), ("end_date_min", iso_str(start)),
                ("end_date_max", iso_str(end)), ("limit", "100".into()), ("offset", offset.to_string()),
            ];
            // read as only the fields the choosing looks at: a page is up to 15 MB of JSON
            let body = http::get(POLYMARKET_EVENTS.url, &params)?.body;
            let batch: Vec<SlimEvent> = serde_json::from_slice(&body).map_err(|e| bad(e.to_string()))?;
            drop(body);
            let n = batch.len();
            for e in batch.into_iter().map(SlimEvent::into_value) {
                seen.insert(text(e.at("id")?), eligible(&e, start, end)?);
            }
            if n < 100 {
                break;
            }
        }
    }
    Ok(seen.into_values().flatten().collect())
}

/// An event as eligible() reads it, the rest of Polymarket's record left unread.
#[derive(serde::Deserialize)]
struct SlimEvent {
    id: Option<Value>,
    title: Option<Value>,
    slug: Option<Value>,
    #[serde(rename = "resolutionSource")]
    resolution_source: Option<Value>,
    description: Option<Value>,
    tags: Option<Vec<SlimTag>>,
    markets: Option<Vec<SlimMarket>>,
}

#[derive(serde::Deserialize)]
struct SlimTag {
    slug: Option<Value>,
}

#[derive(serde::Deserialize)]
#[allow(non_snake_case)]
struct SlimMarket {
    id: Option<Value>,
    question: Option<Value>,
    outcomes: Option<Value>,
    outcomePrices: Option<Value>,
    closed: Option<Value>,
    createdAt: Option<Value>,
    startDate: Option<Value>,
    endDate: Option<Value>,
    volumeNum: Option<Value>,
    volume1wk: Option<Value>,
    resolutionSource: Option<Value>,
    description: Option<Value>,
}

fn object(fields: Vec<(&str, Option<Value>)>) -> Value {
    Value::Object(fields.into_iter().filter_map(|(k, v)| v.map(|v| (k.to_string(), v))).collect())
}

impl SlimEvent {
    fn into_value(self) -> Value {
        let tags = self.tags.map(|t| Value::Array(t.into_iter().map(|t| object(vec![("slug", t.slug)])).collect()));
        let markets = self.markets.map(|ms| {
            Value::Array(
                ms.into_iter()
                    .map(|m| {
                        object(vec![
                            ("id", m.id), ("question", m.question), ("outcomes", m.outcomes), ("outcomePrices", m.outcomePrices),
                            ("closed", m.closed), ("createdAt", m.createdAt), ("startDate", m.startDate), ("endDate", m.endDate),
                            ("volumeNum", m.volumeNum), ("volume1wk", m.volume1wk), ("resolutionSource", m.resolutionSource),
                            ("description", m.description),
                        ])
                    })
                    .collect(),
            )
        });
        object(vec![
            ("id", self.id), ("title", self.title), ("slug", self.slug), ("resolutionSource", self.resolution_source),
            ("description", self.description), ("tags", tags), ("markets", markets),
        ])
    }
}

fn iso_str(at: Time) -> String {
    iso(Some(at)).as_str().unwrap_or("").to_string()
}

pub(super) fn read_market(market: &str) -> Result<Value, Failure> {
    http::get(&format!("{}{market}", POLYMARKET_MARKET.url), &[])?.json()
}

pub(super) fn time_of(text: Option<&str>) -> Option<Time> {
    let text = text.filter(|t| !t.is_empty())?;
    crate::support::db::iso_time(&text.replace(' ', "T"))
}

/// The price of Yes: the crowd's chance.
pub(super) fn yes(market: &Value) -> Result<Option<f64>, Failure> {
    let raw = market.get("outcomePrices").filter(|v| truthy(v)).and_then(Value::as_str).unwrap_or("[]");
    let prices: Vec<Value> = serde_json::from_str(raw).map_err(|e| bad(e.to_string()))?;
    match prices.first() {
        None => Ok(None),
        Some(Value::String(p)) => p.trim().parse().map(Some).map_err(|_| bad(p.clone())),
        Some(v) => v.as_f64().map(Some).ok_or_else(|| bad("price")),
    }
}

/// What a settled market came to: yes, no or void; None until settled.
pub(super) fn outcome(market: &Value) -> Result<Option<&'static str>, Failure> {
    if !market.get("closed").is_some_and(truthy) || market.get("umaResolutionStatus").and_then(Value::as_str) != Some("resolved") {
        return Ok(None);
    }
    Ok(yes(market)?.map(|y| if y > 0.99 { "yes" } else if y < 0.01 { "no" } else { "void" }))
}
