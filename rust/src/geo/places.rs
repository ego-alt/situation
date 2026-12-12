//! Places inside countries: the cities and regions of data/gazetteer.json named in a text
//! (spots), and the surnames that look like places but aren't.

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
use super::countries::{ACTOR_WORDS, CAPITALS, CITIES, TABLE, alternates, get, places};

// ---------- places inside countries: cities and regions ----------

const JOINERS: &[&str] = &["de", "da", "do", "del", "la", "le", "el", "al", "of", "on", "upon", "sur", "am", "an", "der"];

const BIG_CITY: f64 = 1_000_000.0;

const REGION_WORDS: &[&str] = &["region", "oblast", "province", "state", "county", "prefecture", "governorate", "department"];

/// One place a name can be.
pub struct Option_ {
    pub iso: &'static str,
    pub lat: f64,
    pub lon: f64,
    pub population: f64,
    pub kind: &'static str,
}

/// GeoNames' cities and regions by name (data/gazetteer.json, 50,000 rows): each name's
/// places side by side in one array, in the file's order, the names and codes borrowed
/// from the file built into the binary. About 4 MB, where a map of owned rows took 22.
pub struct Gazetteer {
    places: Vec<Option_>,
    names: HashMap<&'static str, (u32, u32)>,
}

impl Gazetteer {
    pub fn get(&self, name: &str) -> Option<&[Option_]> {
        self.names.get(name).map(|&(at, n)| &self.places[at as usize..(at + n) as usize])
    }
    pub fn contains(&self, name: &str) -> bool {
        self.names.contains_key(name)
    }
}

#[derive(Deserialize)]
struct Row<'a>(#[serde(borrow)] Cow<'a, str>, #[serde(borrow)] Cow<'a, str>, f64, f64, f64, #[serde(borrow)] Cow<'a, str>);

/// A string that lives as long as the program: borrowed from the file, or kept for good.
fn forever(s: Cow<'static, str>) -> &'static str {
    match s {
        Cow::Borrowed(b) => b,
        Cow::Owned(o) => Box::leak(o.into_boxed_str()),
    }
}

pub static GAZETTEER: LazyLock<Gazetteer> = LazyLock::new(|| {
    let mut rows: Vec<Row<'static>> = serde_json::from_str(include_str!("../../../data/gazetteer.json")).expect("gazetteer.json");
    let mut codes: HashMap<Cow<'static, str>, &'static str> = HashMap::new();
    let mut code = |c: Cow<'static, str>| *codes.entry(c.clone()).or_insert_with(|| forever(c));
    // grouped by name; a stable sort keeps each name's places in file order
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let mut places = Vec::with_capacity(rows.len());
    let mut names = HashMap::with_capacity(rows.len());
    for Row(name, iso, lat, lon, population, kind) in rows {
        let at = places.len() as u32;
        places.push(Option_ { iso: code(iso), lat, lon, population, kind: code(kind) });
        let e = names.entry(forever(name)).or_insert((at, 0));
        e.1 += 1;
    }
    Gazetteer { places, names }
});

static RUN: LazyLock<Regex> = LazyLock::new(|| {
    let mut joiners: Vec<&str> = JOINERS.to_vec();
    joiners.sort();
    Regex::new(&format!(r"[A-ZÀ-Þ][\w'’.-]*(?:\s+(?:(?:{})\s+)?[A-ZÀ-Þ][\w'’.-]*)*", joiners.join("|"))).unwrap()
});

fn clean_word(w: &str) -> &str {
    let w = w.trim_end_matches('.');
    let w = w.strip_suffix("'s").unwrap_or(w);
    w.strip_suffix("’s").unwrap_or(w)
}

/// (phrase, next word) for each run of capitalised words that is a place.
fn phrases(text: &str) -> Vec<(String, String)> {
    let names = &*GAZETTEER;
    let mut out = vec![];
    for m in RUN.find_iter(text) {
        let mut words: Vec<&str> = common::split(m.as_str()).into_iter().map(clean_word).collect();
        let tail: String = text[m.end()..].chars().take(30).collect();
        let mut after = common::split(&tail)
            .first()
            .map(|w| w.to_lowercase().trim_matches(|c| ".,;:".contains(c)).to_string())
            .unwrap_or_default();
        if words.len() > 1 && REGION_WORDS.contains(&words[words.len() - 1].to_lowercase().as_str()) {
            after = words.pop().unwrap().to_lowercase();
        }
        let mut phrase = words.join(" ");
        if (words[0] == "St" || words[0] == "Ste") && !names.contains(&phrase) {
            phrase = phrase.replacen("St ", "Saint ", 1).replacen("Ste ", "Sainte ", 1);
        }
        if names.contains(&phrase) {
            out.push((phrase, after));
        }
    }
    out
}

pub(super) static CAPITAL_NAMES: LazyLock<HashSet<String>> = LazyLock::new(|| {
    CAPITALS.iter().chain(CITIES).flat_map(|(_, v)| alternates(Some(v))).collect()
});

/// The cities and regions a piece of text names.
pub fn spots(text: &str) -> Vec<Spot> {
    let lookup = &TABLE.lookup;
    let named: HashSet<String> = places(text).into_keys().collect();
    let names = &*GAZETTEER;
    let mut found = vec![];
    let mut seen = HashSet::new();
    for (phrase, after) in phrases(text) {
        if ACTOR_WORDS.contains(&phrase.as_str()) || (lookup.contains_key(&phrase) && !CAPITAL_NAMES.contains(&phrase)) {
            continue;
        }
        let options = names.get(&phrase).unwrap();
        let here: Vec<usize> = (0..options.len()).filter(|&i| named.contains(options[i].iso)).collect();
        let best = if !here.is_empty() {
            let prefer = if REGION_WORDS.contains(&after.as_str()) { "region" } else { "city" };
            common::max_by(here, |&i| (options[i].kind == prefer, options[i].population)).unwrap()
        } else {
            let best = common::max_by(0..options.len(), |&i| options[i].population).unwrap();
            let rival = (0..options.len()).filter(|&i| i != best).map(|i| options[i].population).fold(None, |m: Option<f64>, p| Some(m.map_or(p, |m| m.max(p))));
            if options[best].population < BIG_CITY || rival.is_some_and(|r| r * 5.0 > options[best].population) {
                continue;
            }
            best
        };
        let o = &options[best];
        if seen.insert((phrase.clone(), o.iso)) {
            found.push(Spot { name: phrase, iso: o.iso.to_string(), kind: o.kind.to_string(), lat: o.lat, lon: o.lon });
        }
    }
    found
}

/// Small places that are someone's surname in these texts ("Mike Rogers").
pub fn surnames<'a>(texts: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
    let names = &*GAZETTEER;
    let mut found = HashSet::new();
    for text in texts {
        for m in RUN.find_iter(text) {
            let words: Vec<&str> = common::split(m.as_str()).into_iter().map(clean_word).collect();
            let last = words[words.len() - 1];
            if words.len() < 2 || names.contains(&words.join(" ")) || !names.contains(last) {
                continue;
            }
            if words.iter().any(|w| JOINERS.contains(&w.to_lowercase().as_str())) {
                continue;
            }
            let options = names.get(last).unwrap();
            if options.iter().all(|o| o.kind == "city") && options.iter().map(|o| o.population).fold(f64::MIN, f64::max) < BIG_CITY {
                found.insert(last.to_string());
            }
        }
    }
    found
}
