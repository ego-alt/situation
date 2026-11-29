//! The shapes the pipeline passes around: an article as an item (Article.as_item), a
//! place, a spot. Times are aware UTC throughout, as in the Python app.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub type Time = DateTime<Utc>;

/// An article as the pipeline reads it (models.Article.as_item): `published` is when it
/// went out, or when it was fetched when the feed didn't say.
#[derive(Clone, Debug)]
pub struct Item {
    pub id: i64,
    pub source: String,
    pub outlet: String,
    pub title: String,
    pub summary: Option<String>,
    pub url: String,
    pub position: Option<i64>,
    pub published: Time,
}

impl Item {
    pub fn summary(&self) -> &str {
        self.summary.as_deref().unwrap_or("")
    }
    /// sources.outlet: the newsroom (its feed's key unless the newsroom has several).
    pub fn outlet(&self) -> &str {
        if self.outlet.is_empty() { &self.source } else { &self.outlet }
    }
}

/// Where a story happens (geo.locate).
#[derive(Clone, Debug)]
pub struct Place {
    pub iso: String,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
    pub x: f64,
    pub y: f64,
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
