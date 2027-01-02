//! The shapes the pipeline passes around: an article as an item (Article::as_item), a
//! place, a spot. Times are UTC throughout.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// What a story is, as split and relate both tell the language model.
pub const STORY: &str = "A story is one thing a reader follows from start to finish: what led up to it, the event itself and all that came of it. Two stories are different when each would have happened without the other, even if they share a war, a country, a person or a subject.";

pub type Time = DateTime<Utc>;

/// An article as the pipeline reads it (Article::as_item): `published` is when it
/// went out, or when it was fetched when the feed didn't say.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: i64,
    /// Its outlet's key (sources.rs).
    pub source: String,
    pub title: String,
    pub summary: Option<String>,
    pub url: String,
    pub published: Time,
}

impl Item {
    pub fn summary(&self) -> &str {
        self.summary.as_deref().unwrap_or("")
    }
}

/// Where a story happens.
#[derive(Clone, Debug)]
pub struct Place {
    pub iso: String,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

/// A city or region an article names (geo.spots), as stored in articles.spots.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Spot {
    pub name: String,
    pub iso: String,
    pub kind: String,
    pub lat: f64,
    pub lon: f64,
}
