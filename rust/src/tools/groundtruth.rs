//! The ground truth: which news articles report one event, labelled by Claude a week at a
//! time (tools/label_week.py) into instance/groundtruth/<week>.json.gz (or GROUNDTRUTH_DIR).
//! Each week holds two 48-hour windows of articles; for each, which are news (stage 1's
//! truth) and their partition into events, each with where it happens (stage 2's).

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::engine::model::Item;
use crate::sources::outlets::by_key;
use crate::support::db::iso_time;

/// A window's articles.
pub struct Snapshot {
    pub items: Vec<Item>,
}

/// A snapshot's items deduplicated, with their outlets and times, as the pipeline sees them.
pub fn read_snapshot(data: &Value) -> Result<Snapshot> {
    let taken = iso_time(data["taken"].as_str().unwrap_or("")).ok_or_else(|| anyhow::anyhow!("no time taken"))?;
    let mut seen = HashSet::new();
    let mut items = vec![];
    for (n, i) in data["items"].as_array().into_iter().flatten().enumerate() {
        let url = i["url"].as_str().unwrap_or("").to_string();
        let Some(src) = by_key(i["source"].as_str().unwrap_or("")) else { continue };
        if !seen.insert(url.clone()) {
            continue;
        }
        items.push(Item {
            id: n as i64,
            source: src.key.into(),
            outlet: src.outlet.into(),
            title: i["title"].as_str().unwrap_or("").into(),
            summary: i["summary"].as_str().map(str::to_string),
            url,
            position: i["position"].as_i64(),
            published: i["published"].as_str().and_then(iso_time).unwrap_or(taken),
        });
    }
    Ok(Snapshot { items })
}

/// Evaluation uses at most the newest this many weeks.
pub const KEEP_WEEKS: usize = 12;

pub struct Window {
    pub week: String,
    pub name: String,
    pub snapshot: Snapshot,
    /// stage 1: url → news or not
    pub news: HashMap<String, bool>,
    /// stage 2: a news article's url → its event
    pub truth: HashMap<String, String>,
    /// event → where it happens (an ISO code, "none", or not said)
    pub places: HashMap<String, Option<String>>,
}

impl Window {
    /// The news articles: what grouping works on.
    pub fn items(&self) -> Vec<&Item> {
        self.snapshot.items.iter().filter(|a| self.news.get(&a.url) == Some(&true) && self.truth.contains_key(&a.url)).collect()
    }
}

pub fn directory() -> PathBuf {
    std::env::var_os("GROUNDTRUTH_DIR").map(PathBuf::from).unwrap_or_else(|| crate::support::paths::instance().join("groundtruth"))
}

/// The weeks stored, oldest first ("2026-W43").
pub fn weeks(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.contains("-W") && n.ends_with(".json.gz"))
        .map(|n| n.trim_end_matches(".json.gz").to_string())
        .collect();
    out.sort();
    out
}

pub fn read_gz(path: &Path) -> Result<Value> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).with_context(|| path.display().to_string())?).read_to_string(&mut text)?;
    Ok(serde_json::from_str(&text)?)
}

pub fn load(dir: &Path, week: &str) -> Result<Vec<Window>> {
    let data = read_gz(&dir.join(format!("{week}.json.gz")))?;
    let mut names: Vec<&String> = data["windows"].as_object().context("windows")?.keys().collect();
    names.sort();
    let mut out = vec![];
    for name in names {
        let snapshot = read_snapshot(&data["windows"][name])?;
        let mut news: HashMap<String, bool> = match data["news"][name].as_object() {
            Some(m) => m.iter().map(|(u, v)| (u.clone(), v.as_bool().unwrap_or(false))).collect(),
            None => snapshot.items.iter().map(|a| (a.url.clone(), true)).collect(),   // weeks before stage 1's truth
        };
        for a in &snapshot.items {
            if news.contains_key(&a.url) && crate::engine::news::video_page(&a.title, &a.url) {
                news.insert(a.url.clone(), false);   // the rule, not the labeller
            }
        }
        let events = data["events"][name].as_array().cloned().unwrap_or_default();
        let mut truth = HashMap::new();
        let mut places = HashMap::new();
        for (k, e) in events.iter().enumerate() {
            let id = format!("{name}/{k}");
            for u in e["urls"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if news.get(u) == Some(&true) {
                    truth.insert(u.to_string(), id.clone());
                }
            }
            places.insert(id, e["place"].as_str().map(str::to_string));
        }
        out.push(Window { week: week.to_string(), name: name.clone(), snapshot, news, truth, places });
    }
    Ok(out)
}

/// Every window of the newest `newest` weeks, oldest first.
pub fn windows(dir: &Path, newest: usize) -> Result<Vec<Window>> {
    let weeks = weeks(dir);
    let from = weeks.len().saturating_sub(newest);
    let mut out = vec![];
    for w in &weeks[from..] {
        out.extend(load(dir, w)?);
    }
    Ok(out)
}

/// What a window's partition looks like, to check before trusting it: how many events, how
/// many carry to headline size, how much the biggest dominate, how many are single articles.
pub fn describe(w: &Window) -> String {
    let mut sizes: HashMap<&str, usize> = HashMap::new();
    let mut outlets: HashMap<&str, HashSet<&str>> = HashMap::new();
    let mut title: HashMap<&str, &str> = HashMap::new();
    for a in w.items() {
        let e = w.truth[&a.url].as_str();
        *sizes.entry(e).or_default() += 1;
        outlets.entry(e).or_default().insert(&a.outlet);
        title.entry(e).or_insert(&a.title);
    }
    let mut order: Vec<&str> = sizes.keys().copied().collect();
    order.sort_by(|a, b| sizes[b].cmp(&sizes[a]).then(a.cmp(b)));
    let n = sizes.values().sum::<usize>().max(1) as f64;
    let events = sizes.len().max(1) as f64;
    let not_news = w.news.values().filter(|v| !**v).count() as f64 / w.news.len().max(1) as f64;
    let top5 = order.iter().take(5).map(|e| sizes[e]).sum::<usize>() as f64 / n;
    let single = sizes.values().filter(|s| **s == 1).count() as f64 / events;
    let headline = outlets.values().filter(|o| o.len() >= crate::tools::metrics::HEADLINE_OUTLETS).count();
    let mut out = format!(
        "{} {}: {} articles, {:.0}% not news; {} news articles in {} events, {headline} headline-size; the biggest five hold {:.0}%, {:.0}% are single articles",
        w.week, w.name, w.snapshot.items.len(), 100.0 * not_news, n as usize, sizes.len(), 100.0 * top5, 100.0 * single
    );
    for e in order.iter().take(5) {
        out += &format!("\n    {:3} articles, {:2} outlets  {}", sizes[e], outlets[e].len(), title[e].chars().take(80).collect::<String>());
    }
    if top5 > 0.15 {
        out += "\n    ! the biggest events dominate: check they're single events, not situations";
    }
    out
}

/// The same piece under any url (two feeds of one outlet, a re-filed story): its headline,
/// lowercased, without punctuation. What may never be on both sides of a train/test split.
pub fn piece(title: &str) -> String {
    title.to_lowercase().chars().map(|c| if c.is_alphanumeric() || c == '_' || c.is_whitespace() { c } else { ' ' }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}
