//! How important a story is, and which tier that puts it in.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use crate::geo;
use crate::engine::text;
use crate::engine::model::{Item, Place, Time};
use crate::engine::text::{cosine, document, tfidf, tokens};
use crate::ml::learn;
use crate::sources::outlets::by_key;
use crate::support::common;
use crate::support::common::Counter;

pub const MAJOR: &str = "major";
pub const HEADLINE: &str = "headline";
pub const BACKGROUND: &str = "background";

const HOME_REGIONS: &[&str] = &["HK", "TW", "CN", "GB"];
const ITN_BONUS: f64 = 2.0;
const ITN_FLASH_OUTLETS: i64 = 4;
const REFERENCE_OUTLETS: f64 = 13.0;
const WIRES: &[&str] = &["ap", "reuters"];
const COPY: f64 = 0.85;

/// An outlet threshold scaled to the newsrooms publishing today.
pub fn need(outlets: i64, active: Option<usize>) -> i64 {
    match active {
        None | Some(0) => outlets,
        Some(a) => 2.max(common::round_int(outlets as f64 * a as f64 / REFERENCE_OUTLETS)),
    }
}

/// Outlets whose article here is a wire's, word for word.
pub(crate) fn copies(articles: &[Item]) -> HashSet<String> {
    let terms: Vec<(&str, bool, HashSet<String>)> = articles
        .iter()
        .map(|a| (a.outlet(), WIRES.contains(&a.source.as_str()), tokens(&a.title).into_keys().collect()))
        .collect();
    let wire: Vec<&HashSet<String>> = terms.iter().filter(|(_, w, t)| *w && t.len() >= 5).map(|(_, _, t)| t).collect();
    terms
        .iter()
        .filter(|(_, is_wire, t)| {
            !is_wire
                && t.len() >= 5
                && wire.iter().any(|w| t.intersection(w).count() as f64 / t.union(w).count() as f64 >= COPY)
        })
        .map(|(o, _, _)| o.to_string())
        .collect()
}

static SOFT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(football|soccer|premier league|champions league|la liga|serie a|bundesliga|fifa|uefa|",
        r"world cup|olympics?|paralympics?|tennis|wimbledon|grand slam|cricket|rugby|golf|nba|nfl|mlb|nhl|",
        r"formula (?:one|1)|f1|grand prix|boxing|ufc|marathon|transfer window|striker|midfielder|goalkeeper|",
        r"coach|playoffs?|ronaldo|messi|celebrity|celebrities|actor|actress|singer|rapper|pop star|album|",
        r"box office|oscars?|grammys?|emmys?|bafta|eurovision|fashion week|red carpet|k-pop|reality (?:tv|show))\b"
    ))
    .unwrap()
});

/// Most of a story's headlines are about sport or entertainment.
pub fn is_soft<'a>(titles: impl IntoIterator<Item = &'a str>) -> bool {
    let (mut hits, mut n) = (0, 0);
    for t in titles {
        n += 1;
        hits += SOFT.is_match(t) as usize;
    }
    hits * 2 >= n && hits > 0
}

const FRESH_HOURS: f64 = 8.0;
const HALF_LIFE_HOURS: f64 = 12.0;
const OLD_FLOOR: f64 = 0.25;
const DEVELOPING_HOURS: f64 = 6.0;
const DEVELOPING_OUTLETS: usize = 3;
const DEVELOPING_FLOOR: f64 = 0.75;

static NOT_A_HEADLINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)\b(live|watch|replay|in pictures|photos?|video|what to know|what we know|explainer|opinion|",
        r"analysis|podcast|newsletter|quiz)\b|\?\n?\z"
    ))
    .unwrap()
});
static EMOJI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\x{1F000}-\x{1FAFF}\x{2600}-\x{27BF}\x{FE0F}]+").unwrap());
static LEAD_IN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(live|breaking|watch|replay)\s*[:|-]\s*").unwrap());
static THE_LATEST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s*[-–—|:]\s*the latest\s*\n?\z").unwrap());
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

pub fn clean_title(title: &str) -> String {
    let t = EMOJI.replace_all(title, "");
    let t = LEAD_IN.replace(&t, "");
    let t = THE_LATEST.replace(&t, "");
    let t = SPACES.replace_all(&t, " ");
    t.trim_matches(|c| " -–—|:".contains(c)).to_string()
}

const HEADLINE_HOURS: f64 = 12.0;
const HEADLINE_OUTLETS: usize = 2;

/// A title that states news (not a live blog, gallery, explainer or question).
pub fn is_headline(title: &str) -> bool {
    common::split(title).len() >= 3 && !NOT_A_HEADLINE.is_match(title)
}

pub fn pick_headline(articles: &[&Item], place: Option<&str>) -> String {
    let fits = |a: &Item| {
        let named = geo::places(&a.title);
        place.is_none() || named.is_empty() || named.contains_key(place.unwrap())
    };
    for a in articles.iter().take(8) {
        if is_headline(&a.title) && fits(a) {
            return clean_title(&a.title);
        }
    }
    for a in articles.iter().take(8) {
        if is_headline(&a.title) {
            return clean_title(&a.title);
        }
    }
    clean_title(&articles[0].title)
}

fn main_country(articles: &[Item]) -> Option<String> {
    let wheres: Vec<Counter> = articles.iter().map(|a| text::place_weights(&a.title, a.summary())).collect();
    let total = common::sum(&wheres);
    common::most_common(&total).map(|(k, _)| k.to_string())
}

/// {group index: ITN item} for groups an ITN item describes.
pub fn match_itn(groups: &[Vec<Item>], itn_items: &[String], threshold: f64) -> HashMap<usize, String> {
    let mut matches = HashMap::new();
    if itn_items.is_empty() || groups.is_empty() {
        return matches;
    }
    let mut owners = vec![];
    let mut docs = vec![];
    for (i, arts) in groups.iter().enumerate() {
        if arts.iter().map(|a| a.outlet()).collect::<HashSet<_>>().len() < 2 {
            continue;
        }
        for a in arts.iter().take(15) {
            owners.push(i);
            docs.push(document(&a.title, a.summary()));
        }
    }
    let n_docs = docs.len();
    docs.extend(itn_items.iter().map(|item| document(item, "")));
    let vectors = tfidf(&docs);
    let (article_v, itn_v) = vectors.split_at(n_docs);
    for (k, item) in itn_items.iter().enumerate() {
        // the most alike; of equals, the later owner
        let best = common::max_by(article_v.iter().enumerate().map(|(j, v)| (cosine(&itn_v[k], v), owners[j])), |&(c, o)| (c, o));
        if let Some((likeness, owner)) = best
            && likeness >= threshold
            && !matches.contains_key(&owner)
        {
            matches.insert(owner, item.clone());
        }
    }
    matches
}

/// The parts of a story's score.
#[derive(Clone, Debug)]
pub struct Parts {
    pub breadth: f64,
    pub leads: usize,
    pub itn: bool,
    pub home: bool,
    pub freshness: f64,
}

pub struct Assessment {
    pub headline: String,
    pub outlets: usize,
    pub leads: usize,
    pub itn: Option<String>,
    pub score: f64,
    pub tier: &'static str,
    pub newest: Time,
    pub parts: Parts,
}

fn hours(now: Time, t: Time) -> f64 {
    (0.0f64).max((now - t).num_microseconds().unwrap() as f64 / 1e6 / 3600.0)
}

/// Score and tier one story from its articles (most typical first).
pub fn assess(
    articles: &[Item],
    place: Option<&Place>,
    itn_item: Option<&str>,
    now: Time,
    itn_fresh: bool,
    active: Option<usize>,
) -> Assessment {
    let mut per_outlet: IndexMap<String, f64> = IndexMap::new();
    let mut leads: HashSet<String> = HashSet::new();
    for a in articles {
        let source = by_key(&a.source);
        let o = a.outlet().to_string();
        let w = source.map_or(0.5, |s| s.weight);
        let e = per_outlet.entry(o.clone()).or_insert(0.0);
        *e = e.max(w);
        if source.is_some_and(|s| s.ordered) && a.position.is_some_and(|p| p < 3) {
            leads.insert(o);
        }
    }
    let outlets = per_outlet.len();
    for o in copies(articles) {
        per_outlet.shift_remove(&o);
        leads.remove(&o);
    }
    let breadth = common::round((per_outlet.values().copied()).sum::<f64>(), 2);
    let votes = per_outlet.len() as i64;
    let home = place.is_some_and(|p| HOME_REGIONS.contains(&p.iso.as_str()));

    let newest = articles.iter().map(|a| a.published).max().unwrap_or(now);
    let mut first_by_outlet: IndexMap<&str, Time> = IndexMap::new();
    for a in articles {
        let e = first_by_outlet.entry(a.outlet()).or_insert(a.published);
        *e = (*e).min(a.published);
    }
    let mut starts: Vec<Time> = first_by_outlet.values().copied().collect();
    starts.sort();
    let broke = if starts.len() > 1 { starts[1] } else { starts.first().copied().unwrap_or(now) };
    let recent: HashSet<&str> = articles.iter().filter(|a| hours(now, a.published) <= DEVELOPING_HOURS).map(|a| a.outlet()).collect();
    let age = hours(now, broke);
    let mut fade = if age <= FRESH_HOURS { 1.0 } else { OLD_FLOOR.max(0.5f64.powf((age - FRESH_HOURS) / HALF_LIFE_HOURS)) };
    if recent.len() >= DEVELOPING_OUTLETS {
        fade = fade.max(DEVELOPING_FLOOR);
    }
    let quiet = hours(now, newest);
    let silence = if quiet <= 12.0 { 1.0 } else { (0.3f64).max(1.0 - (quiet - 12.0) / 50.0) };
    let freshness = fade.min(silence);

    let parts = Parts { breadth, leads: leads.len(), itn: itn_item.is_some(), home, freshness };
    let score = (weights().iter().zip(rank_features(&parts)).map(|(w, x)| w * x)).sum::<f64>();

    let titles = articles.iter().map(|a| a.title.as_str());
    let tier = if is_soft(titles) {
        BACKGROUND
    } else if (itn_item.is_some() && itn_fresh && votes >= need(ITN_FLASH_OUTLETS, active))
        || (votes >= need(6, active) && leads.len() >= 2)
    {
        MAJOR
    } else if itn_item.is_some()
        || votes >= need(4, active)
        || (votes >= need(3, active) && !leads.is_empty())
        || (home && breadth >= 2.0)
    {
        HEADLINE
    } else {
        BACKGROUND
    };
    let mut recent_articles: Vec<&Item> = articles.iter().filter(|a| hours(now, a.published) <= HEADLINE_HOURS).collect();
    if recent_articles.iter().map(|a| a.outlet()).collect::<HashSet<_>>().len() < HEADLINE_OUTLETS {
        recent_articles = articles.iter().collect();
    }
    Assessment {
        headline: pick_headline(&recent_articles, main_country(articles).as_deref()),
        outlets,
        leads: leads.len(),
        itn: itn_item.map(str::to_string),
        score: common::round(score, 2),
        tier,
        newest,
        parts,
    }
}

/// What each part of the score is worth: the learned "rank" model, else set by hand.
pub fn weights() -> Vec<f64> {
    if let Some(model) = learn::load("rank")
        && let Some(w) = model["weights"].as_object()
    {
        return w.values().filter_map(|v| v.as_f64()).collect();
    }
    vec![1.0, 0.5, ITN_BONUS, 1.0]
}

/// The score's parts, breadth, lead, Wikipedia and home region, each times freshness.
pub fn rank_features(p: &Parts) -> [f64; 4] {
    let f = p.freshness;
    [p.breadth * f, p.leads as f64 * f, (p.itn as u8 as f64) * f, (p.home as u8 as f64) * f]
}
