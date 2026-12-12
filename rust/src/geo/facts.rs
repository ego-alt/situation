//! What's known of each country beyond its names: its time zones (data/zone1970.tab), its
//! card's facts (data/country_facts.json) and its everyday short name.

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
use super::countries::{CAPITALS, LEADERS, TABLE, alternates, get};
use super::places::{CAPITAL_NAMES, GAZETTEER};

// ---------- local time and country facts ----------

fn dms(text: &str, degrees: usize) -> f64 {
    let sign = if text.starts_with('-') { -1.0 } else { 1.0 };
    let digits = &text[1..];
    let (whole, rest) = digits.split_at(degrees);
    let minutes = &rest[..2];
    let seconds = if rest.len() > 2 { &rest[2..4.min(rest.len())] } else { "0" };
    let p = |s: &str| s.parse::<i64>().unwrap() as f64;
    sign * (p(whole) + p(minutes) / 60.0 + p(seconds) / 3600.0)
}

/// A time zone's principal place (tzdata's zone1970.tab).
struct Zone {
    lat: f64,
    lon: f64,
    name: String,
}

static ZONES: LazyLock<HashMap<String, Vec<Zone>>> = LazyLock::new(|| {
    let mut zones: HashMap<String, Vec<Zone>> = HashMap::new();
    let coords = Regex::new(r"^([+-]\d+)([+-]\d+)").unwrap();
    for line in include_str!("../../data/zone1970.tab").lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        let m = coords.captures(parts[1]).unwrap();
        let (lat, lon) = (dms(&m[1], 2), dms(&m[2], 3));
        for code in parts[0].split(',') {
            zones.entry(code.to_string()).or_default().push(Zone { lat, lon, name: parts[2].to_string() });
        }
    }
    zones
});

const CAPITAL_ZONES: &[(&str, &str)] = &[("BR", "America/Sao_Paulo"), ("KZ", "Asia/Almaty")];

pub fn timezone(iso: Option<&str>, at: Option<(f64, f64)>) -> Option<String> {
    let iso = iso.unwrap_or("");
    let options = ZONES.get(iso)?;
    if options.len() == 1 {
        return Some(options[0].name.clone());
    }
    let (lat, lon) = match at {
        Some(p) => p,
        None => {
            if let Some(z) = get(CAPITAL_ZONES, iso) {
                return Some(z.to_string());
            }
            capital_at(iso)
        }
    };
    let distance = |z: &Zone| {
        (z.lat - lat).powf(2.0) + ((z.lon - lon) * lat.to_radians().cos()).powf(2.0)
    };
    // min(): the first of the nearest
    let mut best = &options[0];
    for z in &options[1..] {
        if distance(z) < distance(best) {
            best = z;
        }
    }
    Some(best.name.clone())
}

fn capital_at(iso: &str) -> (f64, f64) {
    for capital in alternates(get(CAPITALS, iso)) {
        for o in GAZETTEER.get(&capital).unwrap_or(&[]) {
            if o.iso == iso && o.kind == "city" {
                return (o.lat, o.lon);
            }
        }
    }
    let c = &TABLE.countries[iso];
    (c.lat, c.lon)
}

pub fn from_iso3(iso3: Option<&str>) -> Option<String> {
    let iso3 = iso3?;
    TABLE.countries.iter().find(|(_, c)| c.iso3.as_deref() == Some(iso3)).map(|(k, _)| k.clone())
}

/// Read the tables now, so the first country card or news round after starting doesn't wait on them.
pub fn warm() {
    LazyLock::force(&TABLE);
    LazyLock::force(&GAZETTEER);
    LazyLock::force(&CAPITAL_NAMES);
    LazyLock::force(&ZONES);
    LazyLock::force(&FACTS);
}

static FACTS: LazyLock<Map<String, Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../data/country_facts.json")).unwrap_or_default()
});

/// A country's everyday name, by its ISO code: the shortest it goes by ("United States").
pub fn short_name(iso: &str) -> Option<&'static str> {
    let c = TABLE.countries.get(iso)?;
    std::iter::once(&c.name).chain(&c.names).map(String::as_str).min_by_key(|n| n.chars().count())
}

/// What a country card says.
pub fn country(iso: &str) -> Option<Map<String, Value>> {
    let c = TABLE.countries.get(iso)?;
    let first = |table: &[(&'static str, &'static str)]| alternates(get(table, iso)).into_iter().next();
    let flag = paths::static_dir().join("flags").join(format!("{iso}.svg")).exists();
    let mut card = Map::new();
    card.insert("iso".into(), json!(iso));
    card.insert("name".into(), json!(c.name));
    card.insert("region".into(), json!(c.subregion.as_ref().filter(|s| !s.is_empty()).or(c.continent.as_ref())));
    card.insert("capital".into(), json!(first(CAPITALS)));
    card.insert("leader".into(), json!(first(LEADERS)));
    card.insert("zone".into(), json!(timezone(Some(iso), None)));
    card.insert("flag".into(), json!(flag));
    if let Some(Value::Object(facts)) = FACTS.get(iso) {
        for (k, v) in facts {
            card.insert(k.clone(), v.clone());
        }
    }
    Some(card)
}
