//! Fetching: the outlets' feeds and Wikipedia's "In the news".

use std::sync::LazyLock;

use regex::Regex;

use crate::engine::pipeline::{FeedItem, Itn};
use crate::ingest::feed;
use crate::sources::{FEEDS, Feed, Format, WIKIPEDIA_ITN};
use crate::support::{common, http};
use crate::support::db::Report;
use crate::support::failure::Fields;
use crate::support::html::unescape;
use crate::support::http::Failure;

/// The links each feed carries that aren't articles (its video clips), compiled once.
static SKIPS: LazyLock<Vec<(&str, Regex)>> =
    LazyLock::new(|| FEEDS.iter().filter(|s| !s.skip.is_empty()).map(|s| (s.key, Regex::new(s.skip).unwrap())).collect());

static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());

/// The time a one-page feed puts after each title: "(18:35 HKT 25/12/2026)".
static STAMP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\([^()]*\d{4}\)$").unwrap());

/// The editor RTHK names at the end of a report: "編輯：陳大文".
static CREDIT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*編輯：\S*$").unwrap());

/// Plain text: tags out, entities read, whitespace squeezed, at most `limit` characters.
pub fn text(raw: Option<&str>, limit: usize) -> String {
    let t = unescape(&TAG.replace_all(raw.unwrap_or(""), " "));
    common::squash(&t).chars().take(limit).collect()
}

/// The link if it's an ordinary web address (a feed could carry a javascript: one).
pub fn web_link(url: Option<&str>) -> Option<String> {
    let u = (url.unwrap_or("")).trim();
    let head: String = u.chars().take(8).collect::<String>().to_ascii_lowercase();
    (head.starts_with("http://") || head.starts_with("https://")).then(|| u.to_string())
}

/// A topic or section page in Google's feed, not an article. Chinese has no spaces to count
/// words by, and its headlines use the bar.
pub fn topic_page(title: &str) -> bool {
    if title.contains(common::is_chinese) {
        return title.chars().count() < 8;
    }
    common::split(title).len() < 4 || title.contains(" | ")
}

/// A feed's items, in the feed's own order. Fails when the feed can't be read.
pub fn fetch_source(source: &Feed) -> Result<Vec<FeedItem>, Failure> {
    let body = http::get(source.url, &[])?.body;
    let skip = SKIPS.iter().find(|(k, _)| *k == source.key).map(|(_, r)| r);
    let mut items = vec![];
    let entries = if source.format == Format::Hk01 { feed::parse_hk01(&body) } else { feed::parse(&body) };
    for e in entries {
        let mut title = text(e.title.as_deref(), 300);
        let Some(mut url) = web_link(e.link.as_deref()) else { continue };
        if title.is_empty() || skip.as_ref().is_some_and(|r| r.is_match(&url)) {
            continue;
        }
        if source.one_page {
            title = STAMP.replace(&title, "").into_owned();
            url = format!("{url}#{}", e.published.map_or(0, |at| at.timestamp()));
        }
        let mut summary = CREDIT.replace(&text(e.summary.as_deref(), 400), "").into_owned();
        if source.via_google() {
            summary = String::new();
            if let Some(name) = e.source.as_deref().filter(|n| !n.is_empty()) {
                let tail = format!(" - {name}");
                if let Some(stem) = title.strip_suffix(&tail) {
                    title = stem.trim_end_matches(common::is_space).to_string();
                }
            }
            if topic_page(&title) {
                continue;
            }
        }
        items.push(FeedItem {
            url,
            source: source.key.to_string(),
            title,
            summary: Some(summary),
            published: e.published,
            updated: e.updated,
        });
    }
    Ok(items)
}

/// What one source gave, or why not: "HTTP 503", or the error's name.
fn attempt(source: &Feed) -> Read {
    match fetch_source(source) {
        Ok(items) => (items, None),
        Err(e) => (vec![], Some(e.short())),
    }
}

/// What one feed gave, and its error if it gave nothing.
type Read = (Vec<FeedItem>, Option<String>);

/// Every feed's items, read by eight workers; an article carried by two feeds
/// once. Also how each feed did.
pub fn fetch_all() -> (Vec<FeedItem>, Report) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<std::sync::Mutex<Option<Read>>> = FEEDS.iter().map(|_| Default::default()).collect();
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(source) = FEEDS.get(i) else { break };
                    *results[i].lock().unwrap() = Some(attempt(source));
                }
            });
        }
    });
    let mut report = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for (s, r) in FEEDS.iter().zip(results) {
        let (items, err) = r.into_inner().unwrap().unwrap();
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
        .filter(|i| i.chars().count() > 25)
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
        let v = http::get(WIKIPEDIA_ITN.url, &[])?.json()?;
        let html = v.at("parse")?.at("text")?;
        Ok(parse_itn(html.as_str().ok_or_else(|| crate::support::failure::bad("text"))?))
    };
    read().unwrap_or(Itn { items: vec![], ongoing: vec![] })
}
