//! Where a story happens: an offline lookup of countries (names, demonyms,
//! capitals, big cities, leaders) in headlines and summaries, the cities and regions
//! inside them (the gazetteer), time zones and country cards.

mod countries;
mod facts;
mod places;

pub mod projection;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use indexmap::IndexMap;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use crate::engine::model::{Item, Place, Spot};
use crate::geo::projection::project;
use crate::support::common::{self, Counter};
use crate::{ml::learn, support::paths};
pub use countries::{ACTOR_WORDS, ALIASES, Country, DEMONYMS, TABLE, Table, alternates, get, locate, mentions, place_names, places};
pub use facts::{country, from_iso3, short_name, timezone, warm};
pub use places::{GAZETTEER, Gazetteer, Option_, spots, surnames};

