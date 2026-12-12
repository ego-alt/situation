//! What the news says about the question: the articles of its week that name what it names.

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

// ---------- the reading ----------

static NOT_NAMES: LazyLock<HashSet<String>> = LazyLock::new(|| {
    tokens("x January February March April May June July August September October November December Monday Tuesday Wednesday Thursday Friday Saturday Sunday")
        .into_keys()
        .collect()
});

fn names(terms: &Terms) -> HashSet<String> {
    terms.iter().filter(|(t, n)| **n >= 2 && !NOT_NAMES.contains(*t)).map(|(t, _)| t.clone()).collect()
}

/// A term without the apostrophe a possessive leaves on it ("China's" is `china’`).
fn bare(term: &str) -> &str {
    term.trim_matches(['\'', '’'])
}

/// Which of the week's headlines are about the question: each names every distinctive name in it
/// (one in at most 1% of the week's headlines, so not "President" or "China") and shares
/// another word with it too. Sharing one name was too loose: a Swiss Federal Council question drew
/// "European Security Council", one on Brazil's GDP drew Singapore's. None beats a wrong one.
pub(super) fn about(question: &Terms, docs: &[Terms]) -> Vec<bool> {
    let words: Vec<HashSet<&str>> = docs.iter().map(|d| d.keys().map(|k| bare(k)).collect()).collect();
    let mut df: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for w in &words {
        for k in w {
            *df.entry(k).or_insert(0) += 1;
        }
    }
    let cap = docs.len() / 100;
    let asked: HashSet<&str> = question.keys().map(|k| bare(k)).collect();
    let named = names(question);
    let distinctive: HashSet<&str> = named.iter().map(|n| bare(n)).filter(|n| df.get(n).is_none_or(|c| *c <= cap)).collect();
    words
        .iter()
        .map(|w| !distinctive.is_empty() && distinctive.iter().all(|n| w.contains(n)) && w.intersection(&asked).count() >= 2)
        .collect()
}

/// The articles from the week before `start` that are about the question, most alike first.
pub(super) fn coverage(conn: &Connection, title: &str, start: Time, limit: usize) -> Result<Value> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM articles WHERE articles.fetched >= ? AND articles.fetched < ?",
        crate::engine::pipeline::ARTICLE_COLUMNS
    ))?;
    let articles = stmt.query_map(params![t(start - Duration::days(7)), t(start)], crate::engine::pipeline::article_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    let question = tokens(title);
    let docs: Vec<Terms> = articles.iter().map(|a| tokens(&a.title)).collect();
    let mut all = vec![question.clone()];
    all.extend(docs.iter().cloned());
    let vectors = tfidf(&all);
    let mut alike: Vec<(f64, &crate::engine::pipeline::Article)> = vectors[1..]
        .iter()
        .zip(&articles)
        .zip(about(&question, &docs))
        .filter(|(_, keep)| *keep)
        .map(|((v, a), _)| (cosine(&vectors[0], v), a))
        .collect();
    alike.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = vec![];
    let mut seen = HashSet::new();
    for (_, a) in alike {
        if out.len() < limit && seen.insert(a.title.to_lowercase()) {
            out.push(json!({
                "title": a.title, "outlet": by_key(&a.source).map_or(a.outlet.as_str(), |s| s.name),
                "url": a.url, "when": iso(a.published.or(a.fetched)),
            }));
        }
    }
    Ok(json!(out))
}
