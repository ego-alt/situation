//! What's happening this minute, beside the news: sirens (Israel and Ukraine), countries
//! whose internet has dropped (outages), where GPS is jammed (jamming) and military aircraft
//! in the air (aircraft). Each source is read on its own schedule by one loop, faster than
//! the news; what they give is kept in memory only (a restart reads it all again within a
//! minute), already placed on the map, and served as one answer (/api/live), the jamming,
//! which changes once a day, as another (/api/live/jamming).

mod aircraft;
mod jamming;
mod outages;
mod sirens;

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde_json::{Value, json};

use crate::engine::model::Time;
use crate::geo::projection::project;
use crate::sources::endpoints::{ADSB_MILITARY, GPSJAM_MANIFEST, IODA_ALERTS, TZEVA_ADOM_ALERTS, TZEVA_ADOM_PLACES, UKRAINE_ALERTS};
use crate::support::failure::Failure;

type Read = fn(Time) -> Result<(), Failure>;

/// What the loop reads, how often, and what reads it; each noted by its source's key, as
/// the page's status shows them.
const SCHEDULE: &[(&str, Duration, Read)] = &[
    (TZEVA_ADOM_PLACES.key, Duration::from_secs(24 * 60 * 60), sirens::read_places),
    (TZEVA_ADOM_ALERTS.key, Duration::from_secs(30), sirens::read_israel),
    (UKRAINE_ALERTS.key, Duration::from_secs(30), sirens::read_ukraine),
    (ADSB_MILITARY.key, Duration::from_secs(60), aircraft::read),
    (IODA_ALERTS.key, Duration::from_secs(10 * 60), outages::read),
    (GPSJAM_MANIFEST.key, Duration::from_secs(3 * 60 * 60), jamming::read),
];
/// How often the loop looks for what's due.
const TICK: Duration = Duration::from_secs(5);

#[derive(Default)]
struct State {
    sirens: Vec<Value>,
    ukraine: Vec<Value>,
    outages: Vec<Value>,
    aircraft: Vec<Value>,
    jamming: Option<Value>,
    /// source → (when it last answered, its failure if the last read failed)
    status: HashMap<&'static str, (Option<Time>, Option<String>)>,
}

static STATE: LazyLock<RwLock<State>> = LazyLock::new(Default::default);

/// Everything but the jamming, for the page; it says what each source last did.
pub fn now() -> Value {
    let st = STATE.read().unwrap();
    let status: serde_json::Map<String, Value> = st
        .status
        .iter()
        .map(|(k, (at, err))| ((*k).to_string(), json!({"at": at.map(|t| t.to_rfc3339()), "error": err})))
        .collect();
    json!({
        "sirens": st.sirens,
        "ukraine": st.ukraine,
        "outages": st.outages,
        "aircraft": st.aircraft,
        "jam_day": st.jamming.as_ref().and_then(|j| j.get("day").cloned()),
        "status": status,
    })
}

/// The jamming map: { day, cells: [{ level, share, points }] }, or None before the first read.
pub fn jamming() -> Option<Value> {
    STATE.read().unwrap().jamming.clone()
}

fn note(source: &'static str, result: Result<(), Failure>, now: Time) {
    let mut st = STATE.write().unwrap();
    let entry = st.status.entry(source).or_insert((None, None));
    match result {
        Ok(()) => *entry = (Some(now), None),
        Err(e) => {
            eprintln!("live: {source}: {e}");
            entry.1 = Some(e.short());
        }
    }
}

/// The loop, on a thread of its own: each source when it's due. A failure is noted and that
/// source tried again when next due; what it last gave stays shown.
pub fn start() {
    std::thread::spawn(|| {
        let mut due = [None::<Instant>; SCHEDULE.len()];
        loop {
            for (i, (key, every, read)) in SCHEDULE.iter().enumerate() {
                if due[i].is_none_or(|t| Instant::now() >= t) {
                    let now = Utc::now();
                    note(key, read(now), now);
                    due[i] = Some(Instant::now() + *every);
                }
            }
            std::thread::sleep(TICK);
        }
    });
}

/// A place on the map, as the page draws it.
fn xy(lon: f64, lat: f64) -> [f64; 2] {
    let (x, y) = project(lon, lat);
    [x, y]
}
