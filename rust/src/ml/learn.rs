//! The model learned from labelled news (is it news?), read from instance/models/news.json.
//! tools/fit_news.py fits it.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Instant, SystemTime};

use serde_json::Value;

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
