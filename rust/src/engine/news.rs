//! Stage 1 of the pipeline: is an article news? The cheap evidence from the
//! feed (headline, url, how the piece is built) and the learned model over it.

use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;

use crate::engine::model::Item;
use crate::ml::{embed, learn};
use crate::support::common;
use crate::support::html::unescape;

fn re(p: &str) -> Regex {
    Regex::new(p).unwrap()
}

static HEADLINE: LazyLock<Regex> = LazyLock::new(|| re(concat!(
    r"(?i)\b(opinion|analysis|comment|commentary|editorial|editorial cartoon|letters?(?: to the editor)?|column|",
    r"explainer|explained|what to know|what we know|what you need to know|q&a|fact ?check|",
    r"podcast|newsletter|quiz|crossword|in pictures|photos? of the (?:day|week)|gallery|",
    r"the week in|year in review|a look back|timeline|scores?, news (?:&|and) stats|evening news|morning brief(?:ing)?|",
    r"first thing|today in history|horoscope)\b|\?\s*\n?\z")));

static PATH: LazyLock<Regex> = LazyLock::new(|| re(concat!(
    r"(?i)/(opinions?|commentisfree|comment|commentary|editorials?|columns?|columnists?|letters|analysis|",
    r"explainers?|features?|long-?reads?|magazines?|lifestyle|travel|food|culture|style|books|",
    r"videos?|tv-shows|programs?|programmes|podcasts?|in-pictures|pictures|gallery|galleries|photos?|",
    r"interactive|newsletters?|quizzes|crosswords|puzzles|obituaries)(/|\z)")));

static RESULTS: LazyLock<Regex> = LazyLock::new(|| re(concat!(
    r"(?i)\b(?:election|primary|midterm|referendum|race)s?\b.*\bresults?(?:\s+20\d\d)?\s*\n?\z|",
    r"^20\d\d\b.*\bresults?\s*\n?\z")));

static NEWSLETTER_PATH: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)(^|[/-])newsletters?([/-]|\z)"));
static NEWSLETTER_HEADLINE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^\W*firstft\b|^[^｜|]{2,12}[｜|][^／｜|]+[／｜|]|今日要聞|摘要》|^【重溫】"));

static VIDEO_PATH: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)/(videos?|tv-shows|programs?|programmes|audio)/|/replay-"));
static VIDEO_HEADLINE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^\W*(video|watch|replay|live video)\b\s*[:|-]|^footage shows\b"));

pub fn headline_says_not_news(title: &str) -> bool {
    common::split(title).len() < 3 || HEADLINE.is_match(title)
}

pub fn url_says_not_news(url: &str) -> bool {
    PATH.is_match(crate::support::http::url_path(url))
}

pub fn results_page(title: &str) -> bool {
    RESULTS.is_match(title.trim())
}

/// A round-up of the day, several stories in one, a newsletter's or a programme's: never news,
/// whoever decides, the world's or Hong Kong's.
pub fn newsletter(a: &Item) -> bool {
    NEWSLETTER_HEADLINE.is_match(&a.title) || NEWSLETTER_PATH.is_match(crate::support::http::url_path(&a.url))
}

pub fn is_news(a: &Item) -> bool {
    !(headline_says_not_news(&a.title) || url_says_not_news(&a.url) || results_page(&a.title) || newsletter(a))
}

pub fn video_page(title: &str, url: &str) -> bool {
    VIDEO_PATH.is_match(crate::support::http::url_path(url)) || VIDEO_HEADLINE.is_match(title)
}

// ---------- formats ----------

struct Format {
    name: &'static str,
    in_title: Regex,
    in_summary: Option<Regex>,
}

static FORMATS: LazyLock<Vec<Format>> = LazyLock::new(|| {
    vec![
        Format {
            name: "roundup",
            in_title: re(concat!(
                r"\b(morning bid|first thing|europe today|quick take|highlights|press review|the latest|briefing|",
                r"newsletter|week ahead|busy week|catch up|top stories)\b|",
                r"\band other\b.*\b(news|developments|stories)\b|^\d+ (things|stories)\b")),
            in_summary: Some(re(concat!(
                r"\b(in (tonight's|today's|this) (programme|edition|episode)|hello from|newsletter pen|",
                r"we have selected|top stories|catch up with)\b|(^|\. )plus,"))),
        },
        Format {
            name: "explainer",
            in_title: re(concat!(
                r"^(how|why|what|inside|takeaways|a look|here's|explainer)\b|\bhow\b.*\bworks\b|\bquestions\b|",
                r"\banswered\b|\bwhat (to|you) (know|need)|\bthis is how\b|\bpredictions\b|\bhere's\b|explained")),
            in_summary: None,
        },
        Format {
            name: "voice",
            in_title: re(concat!(
                r"\b(experts?|analysts?|observers?|economists?) (says?|warns?|believes?)\b|",
                r"^(insight|analysis|opinion|comment|view|perspective|the big take)\b|",
                r"\|\s*[a-z]+ [a-z]+\s*\n?\z|: big take\b")),
            in_summary: Some(re(r",? writes\b|\bwrites the\b|\bour (correspondent|reporter)\b.*\b(has more|reports)\b")),
        },
        Format {
            name: "gallery",
            in_title: re(r"\bin (photos|pictures)\b|\bphotos? (show|of)\b|\btop photos\b|\bpictures? of the\b"),
            in_summary: None,
        },
    ]
});

static ADVERTORIAL: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)/(brand-studio|advertorial|presented|sponsored|partner-content|branded)/"));

static SHAPES: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    vec![
        ("headline_the", re(r"^the\b")),
        ("headline_colon", re(r"\w.*: \w")),
        ("headline_quote", re(r#"^\W*[‘“'"]"#)),
        ("headline_question", re(r"\?\s*\n?\z")),
    ]
});

const DAYS: &str = "(monday|tuesday|wednesday|thursday|friday|saturday|sunday)";

static LEDES: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    vec![
        ("lede_when", re(&format!(r"\b(on|this|last|late|early) {DAYS}\b|\b(yesterday|today|tonight|on \w+ \d{{1,2}})\b"))),
        ("lede_said", re(r"\b(said|says|announced|confirmed|told|according to|reported)\b")),
        ("lede_scene", re(concat!(
            r"^(when|before|after|as|it was|it took|on a|in the|for (years|decades|months))\b|",
            r"\bhad (already|long|never|been)\b"))),
        ("lede_person", re(r"\b(i|my|we|you|your)\b")),
    ]
});

/// Yes/no signals of a piece's format, from its headline, summary and url, in a fixed order
/// (the news model's evidence is these, by position).
pub fn formats(title: &str, summary: &str, url: &str) -> IndexMap<&'static str, bool> {
    let t = common::squash(&unescape(title).to_lowercase());
    let s = common::squash(&unescape(summary));
    let opening = common::first_words(&s, 30).to_lowercase();
    let mut out = IndexMap::new();
    out.insert("video", video_page(title, url));
    out.insert("advertorial", ADVERTORIAL.is_match(url));
    for f in FORMATS.iter() {
        out.insert(f.name, f.in_title.is_match(&t) || f.in_summary.as_ref().is_some_and(|r| r.is_match(&opening)));
    }
    for (name, p) in SHAPES.iter() {
        out.insert(*name, p.is_match(&t));
    }
    out.insert("no_summary", s.is_empty());
    for (name, p) in LEDES.iter() {
        out.insert(*name, p.is_match(&opening));
    }
    out
}

pub fn evidence_names() -> Vec<&'static str> {
    let mut names = vec!["headline", "url"];
    names.extend(formats("", "", "").into_keys());
    names
}

/// The rules and the format signals, in the order of evidence_names().
pub fn evidence(a: &Item) -> Vec<f64> {
    let mut e = vec![headline_says_not_news(&a.title) as u8 as f64, url_says_not_news(&a.url) as u8 as f64];
    e.extend(formats(&a.title, a.summary(), &a.url).values().map(|&b| b as u8 as f64));
    e
}

// ---------- the learned model ----------

static PROMO: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)(Get our|Sign up for|Follow our)\b.{0,80}?\bpodcast\s*|Continue reading\.*"));
static SEGMENT: LazyLock<Regex> = LazyLock::new(|| re(r"[/\-_.]"));
static ID: LazyLock<Regex> = LazyLock::new(|| re(r"\d{3}"));

/// Feed text without HTML entities, newsletter promos and extra spaces.
pub fn clean(text: &str) -> String {
    common::squash(&PROMO.replace_all(&unescape(text), " "))
}

pub fn summary(a: &Item, words: usize) -> String {
    common::first_words(&clean(a.summary()), words)
}

/// The outlet and the url's first three path segments (no ids or slugs).
pub fn url_tokens(a: &Item) -> Vec<String> {
    let path = crate::support::http::url_path(&a.url).to_lowercase();
    let mut out = vec![format!("outlet:{}", a.source)];
    out.extend(
        SEGMENT
            .split(&path)
            .filter(|s| !s.is_empty() && s.chars().count() < 25 && !ID.is_match(s))
            .take(3)
            .map(|s| format!("path:{s}")),
    );
    out
}

pub fn meaning_text(a: &Item) -> String {
    format!("{}. {}", clean(&a.title), summary(a, 40))
}

/// Each article's chance of not being news, or None when the model can't be applied.
pub fn chances(articles: &[Item], model: &Value) -> Option<Vec<f64>> {
    let names: Vec<String> = model["evidence"].as_array()?.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
    if names != evidence_names() {
        return None;
    }
    let vectors = embed::encode(&articles.iter().map(meaning_text).collect::<Vec<_>>())?;
    let index: std::collections::HashMap<&str, usize> =
        model["tokens"].as_array()?.iter().enumerate().filter_map(|(i, t)| Some((t.as_str()?, i))).collect();
    let mean = learn::floats(&model["mean"]);
    let components: Vec<Vec<f64>> = model["components"].as_array()?.iter().map(learn::floats).collect();
    let weights = learn::floats(&model["weights"]);
    let bias = model["bias"].as_f64()?;
    Some(
        articles
            .iter()
            .zip(&vectors)
            .map(|(a, v)| {
                let mut x = evidence(a);
                let centred: Vec<f64> = v.iter().zip(&mean).map(|(&vi, m)| vi as f64 - m).collect();
                x.extend(components.iter().map(|c| (centred.iter().zip(c).map(|(a, b)| a * b)).sum::<f64>()));
                let mut flags = vec![0.0; index.len()];
                for t in url_tokens(a) {
                    if let Some(&i) = index.get(t.as_str()) {
                        flags[i] = 1.0;
                    }
                }
                x.extend(flags);
                let z = (x.iter().zip(&weights).map(|(a, b)| a * b)).sum::<f64>() + bias;
                1.0 / (1.0 + (-z).exp())
            })
            .collect(),
    )
}

/// The articles that are news: by the learned model when it's saved, else the rules.
pub fn news_only(items: &[Item]) -> Vec<Item> {
    let model = learn::load();
    let p = match &model {
        Some(m) if !items.is_empty() => chances(items, m),
        _ => None,
    };
    match (p, model) {
        (Some(p), Some(m)) => {
            let threshold = m["threshold"].as_f64().unwrap_or(0.5);
            items.iter().zip(p).filter(|(a, c)| *c < threshold && !results_page(&a.title) && !newsletter(a)).map(|(a, _)| a.clone()).collect()
        }
        _ => items.iter().filter(|a| is_news(a)).cloned().collect(),
    }
}
