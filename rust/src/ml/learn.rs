//! The model learned from labelled news (is it news?), read from instance/models/news.json.
//! tools/fit_news.py fits it.

use std::sync::Mutex;
use std::time::{Instant, SystemTime};

use serde_json::Value;

use crate::support::paths;

const LOOK_AGAIN: f64 = 60.0; // seconds between looks at a saved model's file

type Cached = (Instant, Option<SystemTime>, Option<Value>);
static CACHE: Mutex<Option<Cached>> = Mutex::new(None);
thread_local! {
    /// In tests: what's in use on this thread instead of the saved model (None in it: the hand rules).
    static USING: std::cell::RefCell<Option<Option<Value>>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with this model in use, whatever is saved: None for the hand rules.
#[cfg(test)]
pub fn using<T>(model: Option<Value>, f: impl FnOnce() -> T) -> T {
    let before = USING.with(|u| u.borrow_mut().replace(model));
    let out = f();
    USING.with(|u| *u.borrow_mut() = before);
    out
}

/// The saved model, or None (the hand rules apply).
pub fn load() -> Option<Value> {
    if let Some(found) = USING.with(|u| u.borrow().clone()) {
        return found;
    }
    if std::env::var("LEARNED").is_ok_and(|v| v == "0") {
        return None;
    }
    let path = paths::models().join("news.json");
    let mut cache = CACHE.lock().unwrap();
    let now = Instant::now();
    if let Some((at, _, model)) = &*cache
        && now.duration_since(*at).as_secs_f64() < LOOK_AGAIN
    {
        return model.clone();
    }
    let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
    let model = match (mtime, &*cache) {
        (None, _) => None,
        (Some(m), Some((_, Some(old), model))) if *old == m => model.clone(),
        (Some(_), _) => std::fs::read_to_string(&path).ok().and_then(|s| serde_json::from_str(&s).ok()),
    };
    *cache = Some((now, mtime, model.clone()));
    model
}

pub fn floats(v: &Value) -> Vec<f64> {
    v.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect()).unwrap_or_default()
}
