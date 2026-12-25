//! The small models learned from labelled news, read from instance/models/<name>.json. Fitting
//! them is `situation train` (tools/train.rs), and the news model's tools/fit_news.py.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

use serde_json::Value;

use crate::engine::model::Item;
use crate::geo::mentions;
use crate::support::paths;

const LOOK_AGAIN: f64 = 60.0; // seconds between looks at a saved model's file

type Cached = (Instant, Option<SystemTime>, Option<Value>);
static CACHE: Mutex<Option<HashMap<String, Cached>>> = Mutex::new(None);
thread_local! {
    /// In tests: the models in use on this thread instead of the saved ones (one not in it: the hand rules).
    static USING: std::cell::RefCell<Option<HashMap<String, Value>>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with exactly these models in use, whatever is saved: `HashMap::new()` for the hand rules.
#[cfg(test)]
pub fn using<T>(models: HashMap<String, Value>, f: impl FnOnce() -> T) -> T {
    let before = USING.with(|u| u.borrow_mut().replace(models));
    let out = f();
    USING.with(|u| *u.borrow_mut() = before);
    out
}

/// The saved model of that name, or None (the hand rules apply).
pub fn load(name: &str) -> Option<Value> {
    if let Some(found) = USING.with(|u| u.borrow().as_ref().map(|models| models.get(name).cloned())) {
        return found;
    }
    if std::env::var("LEARNED").is_ok_and(|v| v == "0") {
        return None;
    }
    let path = paths::models().join(format!("{name}.json"));
    let mut guard = CACHE.lock().unwrap();
    let cache = guard.get_or_insert_with(HashMap::new);
    let now = Instant::now();
    if let Some((at, _, model)) = cache.get(name)
        && now.duration_since(*at).as_secs_f64() < LOOK_AGAIN
    {
        return model.clone();
    }
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let model = match (mtime, cache.get(name)) {
        (None, _) => None,
        (Some(m), Some((_, Some(old), model))) if *old == m => model.clone(),
        (Some(_), _) => std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()),
    };
    cache.insert(name.to_string(), (now, mtime, model.clone()));
    model
}

pub fn floats(v: &Value) -> Vec<f64> {
    v.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default()
}

pub const NOWHERE: &str = "none";
pub const PLACE_FEATURES: [&str; 8] = ["headlines", "headlines_as_place", "summaries", "share", "as_actor", "as_leader", "first", "nowhere"];

/// The countries a story names (at most eight), then "nowhere in particular", and each
/// one's features (learn.place_candidates).
pub fn place_candidates(articles: &[Item]) -> (Vec<String>, Vec<Vec<f64>>) {
    #[derive(Default)]
    struct Stats {
        mentions: f64,
        weighted: f64,
        title: f64,
        summary: f64,
        title_place: f64,
        actor: f64,
        leader: f64,
    }
    let n = articles.len().max(1) as f64;
    let mut stats: indexmap::IndexMap<String, Stats> = indexmap::IndexMap::new();
    for a in articles {
        for (field, text) in [("title", a.title.as_str()), ("summary", a.summary())] {
            let mut seen = std::collections::HashSet::new();
            for (iso, kind) in mentions(text) {
                let s = stats.entry(iso.clone()).or_default();
                s.mentions += 1.0;
                let weight = match kind {
                    "actor" => 0.4,
                    "ambiguous" => 0.3,
                    _ => 1.0,
                };
                s.weighted += if field == "title" { 3.0 } else { 1.0 } * weight;
                match kind {
                    "actor" => s.actor += 1.0,
                    "leader" => s.leader += 1.0,
                    _ => {}
                }
                if seen.insert(iso) {
                    if field == "title" {
                        s.title += 1.0;
                        if !matches!(kind, "actor" | "leader" | "ambiguous") {
                            s.title_place += 1.0;
                        }
                    } else {
                        s.summary += 1.0;
                    }
                }
            }
        }
    }
    let first = articles.first().and_then(|a| mentions(&a.title).into_iter().next()).map(|(iso, _)| iso);
    let total = (stats.values().map(|s| s.weighted)).sum::<f64>();
    let total = if total == 0.0 { 1.0 } else { total };
    let mut isos: Vec<String> = stats.keys().cloned().collect();
    isos.sort_by(|a, b| stats[b].weighted.partial_cmp(&stats[a].weighted).unwrap());
    isos.truncate(8);
    let mut rows: Vec<Vec<f64>> = isos
        .iter()
        .map(|i| {
            let s = &stats[i];
            vec![s.title / n, s.title_place / n, s.summary / n, s.weighted / total, s.actor / s.mentions,
                 s.leader / s.mentions, if first.as_deref() == Some(i.as_str()) { 1.0 } else { 0.0 }, 0.0]
        })
        .collect();
    let mut nowhere = vec![0.0; PLACE_FEATURES.len() - 1];
    nowhere.push(1.0);
    rows.push(nowhere);
    isos.push(NOWHERE.to_string());
    (isos, rows)
}

pub fn choose_place(model: &Value, articles: &[Item]) -> Option<String> {
    let w = floats(&model["weights"]);
    let (isos, x) = place_candidates(articles);
    let scores: Vec<f64> = x.iter().map(|row| row.iter().zip(&w).map(|(a, b)| a * b).sum()).collect();
    // argmax: the first of the largest
    let best = crate::support::common::max_by(0..scores.len(), |&i| scores[i]).unwrap();
    (isos[best] != NOWHERE).then(|| isos[best].clone())
}
