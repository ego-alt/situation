//! Fetching (fetch.py): the outlets' feeds and Wikipedia's "In the news".

use std::sync::LazyLock;

use regex::Regex;

use crate::http::{self, Failure, Py};
use crate::news::unescape;
use crate::pipeline::{FeedItem, Itn};
use crate::py;
use crate::sources::{ITN_URL, SOURCES, Source};
use crate::feed;

static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());

/// Plain text: tags out, entities read, whitespace squeezed, at most `limit` characters.
pub fn text(raw: Option<&str>, limit: usize) -> String {
    let t = unescape(&TAG.replace_all(raw.unwrap_or(""), " "));
    py::squash(&t).chars().take(limit).collect()
}

/// The link if it's an ordinary web address (a feed could carry a javascript: one).
pub fn web_link(url: Option<&str>) -> Option<String> {
    let u = py::strip(url.unwrap_or(""));
    let head: String = u.chars().take(8).collect::<String>().to_ascii_lowercase();
    (head.starts_with("http://") || head.starts_with("https://")).then(|| u.to_string())
}

/// A topic or section page in Google's feed, not an article.
pub fn topic_page(title: &str) -> bool {
    py::split(title).len() < 4 || title.contains(" | ")
}

/// A feed's items, in the feed's own order. Fails when the feed can't be read.
pub fn fetch_source(source: &Source) -> Result<Vec<FeedItem>, Failure> {
    let body = http::get(source.url, &[])?.body;
    let skip = (!source.skip.is_empty()).then(|| Regex::new(source.skip).unwrap());
    let mut items = vec![];
    for (position, e) in feed::parse(&body).into_iter().enumerate() {
        let mut title = text(e.title.as_deref(), 300);
        let Some(url) = web_link(e.link.as_deref()) else { continue };
        if title.is_empty() || skip.as_ref().is_some_and(|r| r.is_match(&url)) {
            continue;
        }
        let mut summary = text(e.summary.as_deref(), 400);
        if source.via_google {
            summary = String::new();
            if let Some(name) = e.source.as_deref().filter(|n| !n.is_empty()) {
                let tail = format!(" - {name}");
                if let Some(stem) = title.strip_suffix(&tail) {
                    title = stem.trim_end_matches(py::is_space).to_string();
                }
            }
            if topic_page(&title) {
                continue;
            }
        }
        items.push(FeedItem {
            url,
            source: source.key.to_string(),
            outlet: source.outlet.to_string(),
            title,
            summary: Some(summary),
            published: e.published,
            updated: e.updated,
            position: Some(position as i64),
        });
    }
    Ok(items)
}

/// What one source gave, or why not: "HTTP 503", or the error's name.
fn attempt(source: &Source) -> (Vec<FeedItem>, Option<String>) {
    match fetch_source(source) {
        Ok(items) => (items, None),
        Err(e) => (vec![], Some(e.status.map_or(e.name.to_string(), |s| format!("HTTP {s}")))),
    }
}

/// Every feed's items, eight at a time; an article carried by two feeds of one outlet once.
/// Also how each did: (source key, items, error).
pub fn fetch_all() -> (Vec<FeedItem>, Vec<(String, usize, Option<String>)>) {
    let mut results: Vec<Option<(Vec<FeedItem>, Option<String>)>> = (0..SOURCES.len()).map(|_| None).collect();
    for chunk in (0..SOURCES.len()).collect::<Vec<_>>().chunks(8) {
        let got: Vec<(usize, (Vec<FeedItem>, Option<String>))> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk.iter().map(|&i| s.spawn(move || (i, attempt(&SOURCES[i])))).collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for (i, r) in got {
            results[i] = Some(r);
        }
    }
    let mut report = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for (s, r) in SOURCES.iter().zip(results) {
        let (items, err) = r.unwrap();
        report.push((s.key.to_string(), items.len(), err));
        for item in items {
            if seen.insert(item.url.clone()) {
                out.push(item);
            }
        }
    }
    (out, report)
}

static ITEM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<li>(.*?)</li>").unwrap());
static FOOTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<div[^>]*(?:itn-footer|hlist)[^>]*>").unwrap());
static PICTURED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\([^()]*\bpictured\)").unwrap());
static ONGOING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?si)Ongoing:?\s*</b>(.*?)(?:Recent deaths|</div>)").unwrap());
static TIMELINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s+timeline$").unwrap());

/// The "In the news" template: its items, and the ongoing topics.
pub fn parse_itn(page: &str) -> Itn {
    let head = FOOTER.find(page).map_or(page, |m| &page[..m.start()]);
    let items: Vec<String> = ITEM
        .captures_iter(head)
        .map(|c| text(Some(&c[1]), 500))
        .filter(|i| py::len(i) > 25)
        .map(|i| PICTURED.replace_all(&i, "").into_owned())
        .collect();
    let mut ongoing = vec![];
    if let Some(m) = ONGOING.captures(page) {
        ongoing = ITEM
            .captures_iter(&m[1])
            .map(|c| text(Some(&c[1]), 120))
            .filter(|o| !o.is_empty() && o.to_lowercase() != "timeline")
            .map(|o| TIMELINE.replace(&o, "").into_owned())
            .collect();
    }
    Itn { items, ongoing }
}

/// "In the news" now; nothing when Wikipedia doesn't answer.
pub fn fetch_itn() -> Itn {
    let read = || -> Result<Itn, Failure> {
        let v = http::get(ITN_URL, &[])?.json()?;
        let html = v.at("parse")?.at("text")?;
        Ok(parse_itn(html.as_str().ok_or_else(|| http::fail("TypeError", "text"))?))
    };
    read().unwrap_or(Itn { items: vec![], ongoing: vec![] })
}
