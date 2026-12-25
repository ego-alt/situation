//! The tiers, which one an event of the world's news has from the language model's verdict
//! (judge.rs), and the headline it goes by.

use std::collections::HashMap;
use std::sync::LazyLock;

use chrono::Duration;
use rusqlite::types::{FromSql, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use regex::Regex;

use crate::geo;
use crate::engine::text;
use crate::engine::model::{Item, Time};
use crate::engine::situations::outlets;
use crate::engine::text::{cosine, document, tfidf};
use crate::support::common;
use crate::support::common::Counter;

/// The page's sections, in order: what it would cost the reader to miss an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Flash,
    Priority,
    /// Hong Kong's own news, by where it comes from.
    Local,
    Routine,
    /// Not shown.
    None,
}

const TIERS: [Tier; 5] = [Tier::Flash, Tier::Priority, Tier::Local, Tier::Routine, Tier::None];

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Tier::Flash => "flash",
            Tier::Priority => "priority",
            Tier::Local => "local",
            Tier::Routine => "routine",
            Tier::None => "none",
        }
    }

    pub fn named(name: &str) -> Option<Tier> {
        TIERS.into_iter().find(|t| t.name() == name)
    }
}

impl ToSql for Tier {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.name().into())
    }
}

/// A name the tiers no longer have is none.
impl FromSql for Tier {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Tier> {
        Ok(Tier::named(value.as_str()?).unwrap_or(Tier::None))
    }
}

const CONFIRMED: usize = 2;
/// With no verdict, an event this many outlets carry is taken as serious.
const UNJUDGED: usize = 4;

fn half_day() -> Duration {
    Duration::hours(12)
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
        if outlets(arts) < 2 {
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

/// The tier of an event of the world's news: two outlets must have it, and it's flash for the
/// half day after the second did.
pub fn world(articles: &[Item], verdict: Option<Tier>, now: Time) -> Tier {
    let mut first: HashMap<&str, Time> = HashMap::new();
    for a in articles {
        first.entry(a.outlet()).and_modify(|at| *at = a.published.min(*at)).or_insert(a.published);
    }
    let mut starts: Vec<Time> = first.into_values().collect();
    starts.sort();
    if starts.len() < CONFIRMED {
        return Tier::None;
    }
    match verdict {
        Some(Tier::Flash) if now - starts[CONFIRMED - 1] >= half_day() => Tier::Priority,
        Some(tier) => tier,
        None if starts.len() >= UNJUDGED => Tier::Priority,
        None => Tier::None,
    }
}

/// A story's headline from its articles (most typical first): one of the last half day's, once
/// two outlets are in it.
pub fn headline(articles: &[Item], now: Time) -> String {
    let mut recent: Vec<&Item> = articles.iter().filter(|a| now - a.published <= half_day()).collect();
    if outlets(recent.iter().copied()) < HEADLINE_OUTLETS {
        recent = articles.iter().collect();
    }
    pick_headline(&recent, main_country(articles).as_deref())
}
