//! What disaster monitors see, often before the news does: GDACS's orange and
//! red alerts (earthquakes, cyclones, eruptions, floods) and USGS's strong earthquakes, the
//! same earthquake from both one signal; and the ones the page shows.

use std::sync::LazyLock;

use anyhow::Result;
use chrono::Duration;
use regex::Regex;
use rusqlite::{Connection, params};

use crate::db::{self, t};
use crate::http;
use crate::pyjson::{Py, fail, py_str, s, truthy};
use crate::model::Time;
use serde_json::Value;

pub struct Signal {
    pub id: String,
    pub source: String,
    pub kind: String,
    pub level: String,
    pub title: String,
    pub place: Option<String>,
    pub iso: Option<String>,
    pub lat: f64,
    pub lon: f64,
    pub magnitude: Option<f64>,
    pub started: Time,
    pub ended: Time,
    pub url: Option<String>,
}

fn shown_span() -> Duration {
    Duration::hours(48)
}

/// The signals to show: happening, or ended within SHOWN; red first, then newest.
pub fn current(conn: &Connection, now: Time) -> Result<Vec<Signal>> {
    let mut stmt = conn.prepare(
        "SELECT id, source, kind, level, title, place, iso, lat, lon, magnitude, started, ended, url FROM signals \
         WHERE signals.ended >= ? AND signals.started <= ?",
    )?;
    let mut rows: Vec<Signal> = stmt
        .query_map(params![t(now - shown_span()), t(now)], |r| {
            Ok(Signal {
                id: r.get(0)?,
                source: r.get(1)?,
                kind: r.get(2)?,
                level: r.get(3)?,
                title: r.get(4)?,
                place: r.get(5)?,
                iso: r.get(6)?,
                lat: r.get(7)?,
                lon: r.get(8)?,
                magnitude: r.get(9)?,
                started: db::opt_time(r.get(10)?).unwrap_or(now),
                ended: db::opt_time(r.get(11)?).unwrap_or(now),
                url: r.get(12)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    rows.sort_by(|a, b| (a.level != "red").cmp(&(b.level != "red")).then(b.started.cmp(&a.started)));
    Ok(rows)
}

static WORDS: LazyLock<[(&str, Regex); 4]> = LazyLock::new(|| {
    [
        ("EQ", Regex::new(r"(?i)earthquake|quake|tremor|tsunami").unwrap()),
        ("TC", Regex::new(r"(?i)cyclone|typhoon|hurricane|storm").unwrap()),
        ("VO", Regex::new(r"(?i)eruption|volcano|erupt").unwrap()),
        ("FL", Regex::new(r"(?i)flood").unwrap()),
    ]
});

/// A story is about this signal: it names its kind.
pub fn about(signal: &Signal, text: &str) -> bool {
    WORDS.iter().find(|(k, _)| *k == signal.kind).is_some_and(|(_, r)| r.is_match(text))
}

// ---------- reading GDACS and USGS (signals.fetch) ----------

const GDACS: &str = "https://www.gdacs.org/gdacsapi/api/events/geteventlist/SEARCH";
const USGS: &str = "https://earthquake.usgs.gov/earthquakes/feed/v1.0/summary/4.5_week.geojson";
const KINDS: [&str; 4] = ["EQ", "TC", "VO", "FL"];
const MIN_MAGNITUDE: f64 = 6.5;
const PAGER: [&str; 3] = ["yellow", "orange", "red"];

fn same_quake() -> (Duration, f64) {
    (Duration::minutes(30), 150.0)
}

/// GDACS's times, which are UTC without saying so.
fn utc(text: &str) -> Option<Time> {
    crate::py::fromisoformat(text)
}

fn title_of(kind: &str, name: &str, magnitude: Option<f64>) -> String {
    match kind {
        "EQ" => match magnitude.filter(|m| *m != 0.0) {
            Some(m) => format!("M{m:.1} earthquake"),
            None => "Earthquake".into(),
        },
        "TC" if !name.is_empty() => format!("Cyclone {}", crate::py::title(name.split('-').next().unwrap_or(""))),
        "TC" => "Tropical cyclone".into(),
        "VO" if !name.is_empty() => format!("{name} eruption"),
        "VO" => "Eruption".into(),
        _ => "Flooding".into(),
    }
}

/// "Philippines, Guam, Japan" as "Philippines and 2 more".
fn places_named(names: Option<&str>) -> Option<String> {
    let named: Vec<&str> = names.unwrap_or("").split(',').map(crate::py::strip).filter(|n| !n.is_empty()).collect();
    match named.len() {
        0 => None,
        1 => Some(named[0].to_string()),
        n => Some(format!("{} and {} more", named[0], n - 1)),
    }
}

fn coords(record: &Value) -> Result<(f64, f64)> {
    let c = record.at("geometry")?.at("coordinates")?;
    Ok((c.idx(0)?.as_f64().unwrap_or(0.0), c.idx(1)?.as_f64().unwrap_or(0.0)))
}

/// One GDACS event as a signal, or None when it doesn't count.
fn gdacs(record: &Value) -> Result<Option<Signal>> {
    let empty = Value::Object(Default::default());
    let p = record.get("properties").unwrap_or(&empty);
    let kind = s(p, "eventtype");
    let level = s(p, "alertlevel").to_lowercase();
    if !KINDS.contains(&kind) || !(level == "orange" || level == "red") || !record.get("geometry").is_some_and(truthy) {
        return Ok(None);
    }
    let (lon, lat) = coords(record)?;
    let magnitude = if kind == "EQ" { p.get("severitydata").filter(|v| truthy(v)).and_then(|d| d.get("severity")).and_then(Value::as_f64) } else { None };
    let mut name = s(p, "eventname").to_string();
    if kind == "VO" {
        name = crate::py::strip(&ERUPTION.replace(s(p, "name"), "")).to_string();
    }
    let affected: Vec<String> = p
        .get("affectedcountries")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|c| c.get("iso2").and_then(Value::as_str).filter(|i| !i.is_empty()).map(str::to_string)).collect())
        .unwrap_or_default();
    let iso = affected.first().cloned().or_else(|| crate::geo::from_iso3(p.get("iso3").and_then(Value::as_str)));
    let url = match p.get("url") {
        Some(Value::Object(o)) => o.get("report").and_then(Value::as_str).map(str::to_string),
        Some(v) if truthy(v) => v.as_str().map(str::to_string),
        _ => None,
    };
    let from = p.at("fromdate")?.as_str().unwrap_or("");
    let started = utc(from).ok_or_else(|| fail("ValueError", from.to_string()))?;
    let to = p.get("todate").and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or(from);
    Ok(Some(Signal {
        id: format!("gdacs:{kind}:{}", p.get("eventid").map_or("None".into(), py_str)),
        source: "GDACS".into(),
        kind: kind.into(),
        level,
        title: title_of(kind, &name, magnitude),
        place: places_named(p.get("country").and_then(Value::as_str)),
        iso,
        lat,
        lon,
        magnitude,
        started,
        ended: utc(to).ok_or_else(|| fail("ValueError", to.to_string()))?,
        url,
    }))
}

static ERUPTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^Eruption\s+").unwrap());

/// One USGS earthquake as a signal, or None when it's below the bar.
fn usgs(record: &Value) -> Result<Option<Signal>> {
    let empty = Value::Object(Default::default());
    let p = record.get("properties").unwrap_or(&empty);
    let magnitude = p.get("mag").and_then(Value::as_f64).unwrap_or(0.0);
    let alert = s(p, "alert").to_lowercase();
    if magnitude < MIN_MAGNITUDE && !PAGER.contains(&alert.as_str()) && !p.get("tsunami").is_some_and(truthy) {
        return Ok(None);
    }
    let (lon, lat) = coords(record)?;
    let ms = p.at("time")?.as_f64().ok_or_else(|| fail("TypeError", "time"))?;
    let at = chrono::DateTime::from_timestamp_micros((ms * 1000.0).round_ties_even() as i64).ok_or_else(|| fail("ValueError", "time"))?;
    let place = p.get("place").and_then(Value::as_str).map(str::to_string);
    let named = crate::geo::places(place.as_deref().unwrap_or(""));
    Ok(Some(Signal {
        id: format!("usgs:{}", record.get("id").map_or("None".into(), py_str)),
        source: "USGS".into(),
        kind: "EQ".into(),
        level: if alert == "orange" || alert == "red" { alert } else { "orange".into() },
        title: title_of("EQ", "", Some(magnitude)),
        place,
        iso: crate::py::most_common(&named).map(|(i, _)| i.to_string()),
        lat,
        lon,
        magnitude: Some(magnitude),
        started: at,
        ended: at,
        url: p.get("url").and_then(Value::as_str).map(str::to_string),
    }))
}

fn km(a: &Signal, b: &Signal) -> f64 {
    let (la1, lo1, la2, lo2) = (a.lat.to_radians(), a.lon.to_radians(), b.lat.to_radians(), b.lon.to_radians());
    let h = ((la2 - la1) / 2.0).sin().powf(2.0) + la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powf(2.0);
    6371.0 * 2.0 * h.sqrt().asin()
}

/// One signal per earthquake: GDACS's grading, USGS's magnitude and its earlier time.
fn merge(found: Vec<Signal>) -> Vec<Signal> {
    let (mut out, us): (Vec<Signal>, Vec<Signal>) = found.into_iter().partition(|s| s.source == "GDACS");
    let n = out.len();
    for s in us {
        let twin = (0..n).find(|&i| {
            let g = &out[i];
            g.kind == "EQ" && (g.started - s.started).abs() <= same_quake().0 && km(g, &s) <= same_quake().1
        });
        match twin {
            Some(i) => {
                let t = &mut out[i];
                t.magnitude = s.magnitude.filter(|m| *m != 0.0).or(t.magnitude);
                t.title = title_of("EQ", "", t.magnitude);
                t.started = t.started.min(s.started);
                t.place = s.place.clone().filter(|p| !p.is_empty()).or(t.place.clone());
            }
            None => out.push(s),
        }
    }
    out
}

/// What each service answered, by its key: read on its own, so a round reads it beside the news.
pub type Reads = Vec<(&'static str, Result<Vec<Signal>>)>;

/// Read both services (no database: a round runs this beside the news feeds).
pub fn read(now: Time) -> Reads {
    let week = [
        ("fromdate", db::date((now - Duration::days(7)).date_naive())),
        ("todate", db::date((now + Duration::days(1)).date_naive())),
        ("alertlevel", "Orange;Red".to_string()),
    ];
    type Read<'a> = Box<dyn Fn() -> Result<Vec<Signal>> + 'a>;
    let reads: [(&'static str, Read); 2] = [
        ("gdacs", Box::new(|| {
            let v = http::get(GDACS, &week)?.json()?;
            let features = v.get("features").and_then(Value::as_array).cloned().unwrap_or_default();
            Ok(features.iter().map(gdacs).collect::<Result<Vec<_>>>()?.into_iter().flatten().collect())
        })),
        ("usgs", Box::new(|| {
            let v = http::get(USGS, &[])?.json()?;
            let features = v.get("features").and_then(Value::as_array).cloned().unwrap_or_default();
            Ok(features.iter().map(usgs).collect::<Result<Vec<_>>>()?.into_iter().flatten().collect())
        })),
    ];
    reads.into_iter().map(|(key, read)| (key, read())).collect()
}

/// Keep what the services answered: how each did, and the signals that count.
pub fn store(conn: &Connection, now: Time, reads: Reads) -> Result<()> {
    let mut found = vec![];
    for (key, read) in reads {
        let k = format!("signals:{key}");
        match read {
            Ok(got) => {
                db::status(conn, &k, now, Some(got.len()), None, true)?;
                // answered, even with nothing to report
                conn.execute("UPDATE source_status SET last_ok = ? WHERE \"key\" = ?", params![t(now), k])?;
                found.extend(got);
            }
            Err(e) => db::status(conn, &k, now, None, Some(http::name_of(&e)), false)?,
        }
    }
    let tx = conn.unchecked_transaction()?;
    for g in merge(found) {
        tx.execute(
            "INSERT INTO signals (id, source, kind, level, title, place, iso, lat, lon, magnitude, started, ended, url, seen) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(id) DO UPDATE SET source = excluded.source, \
             kind = excluded.kind, level = excluded.level, title = excluded.title, place = excluded.place, iso = excluded.iso, \
             lat = excluded.lat, lon = excluded.lon, magnitude = excluded.magnitude, started = excluded.started, \
             ended = excluded.ended, url = excluded.url",
            params![g.id, g.source, g.kind, g.level, g.title, g.place, g.iso, g.lat, g.lon, g.magnitude, t(g.started), t(g.ended),
                    g.url, t(now)],
        )?;
    }
    tx.execute("DELETE FROM signals WHERE ended < ?", [t(now - Duration::days(30))])?;
    tx.commit()?;
    Ok(())
}
