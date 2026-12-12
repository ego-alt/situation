//! What's happening this minute, beside the news: air-raid sirens in Israel (Tzeva Adom) and
//! Ukraine (Vadym Klymenko's alert map, via ubilling), countries whose internet has dropped
//! (Georgia Tech's IODA), where GPS is being jammed (gpsjam.org, from aircraft reports) and
//! military aircraft in the air (adsb.lol). Read on its own loop, faster than the news, kept
//! in memory only (a restart reads it all again within a minute) and served as one answer,
//! already placed on the map; the jamming, which changes once a day, as another.

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};
use std::time::{Duration as StdDuration, Instant};

use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Utc};
use serde_json::{Value, json};

use crate::failure::{Failure, Fields, bad, s};
use crate::http;
use crate::model::Time;
use crate::projection::project;

/// How often each source is read.
const SIRENS_EVERY: StdDuration = StdDuration::from_secs(30);
const AIRCRAFT_EVERY: StdDuration = StdDuration::from_secs(60);
const OUTAGES_EVERY: StdDuration = StdDuration::from_secs(10 * 60);
const JAMMING_EVERY: StdDuration = StdDuration::from_secs(3 * 60 * 60);
const PLACES_EVERY: StdDuration = StdDuration::from_secs(24 * 60 * 60);

/// A siren is shown this long after it sounded, fading.
fn siren_span() -> Duration {
    Duration::minutes(60)
}
/// A Ukrainian region on alert longer than this is on alert as a rule (the occupied ones, since 2022): shown fainter.
fn standing() -> Duration {
    Duration::days(2)
}
/// An outage: reachability at least this much under its usual level, in an alert newer than OUTAGE_SPAN.
const OUTAGE_DROP: f64 = 0.10;
fn outage_span() -> Duration {
    Duration::hours(12)
}
/// A jamming cell: enough aircraft through it to judge, and this share of them reporting bad positions.
const JAM_MIN_AIRCRAFT: u32 = 10;
const JAM_HIGH: f64 = 0.10;
const JAM_MEDIUM: f64 = 0.02;

// ---------- the state ----------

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

/// The jamming map: { day, cells: [{ level, points }] }, or None before the first read.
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
        let mut due: HashMap<&'static str, Instant> = HashMap::new();
        loop {
            let now = Utc::now();
            let mut run = |name: &'static str, every: StdDuration, f: &dyn Fn(Time) -> Result<(), Failure>| {
                if due.get(name).is_none_or(|t| Instant::now() >= *t) {
                    note(name, f(now), now);
                    due.insert(name, Instant::now() + every);
                }
            };
            run("places", PLACES_EVERY, &|_| load_places());
            run("sirens", SIRENS_EVERY, &read_israel);
            run("ukraine", SIRENS_EVERY, &read_ukraine);
            run("aircraft", AIRCRAFT_EVERY, &read_aircraft);
            run("outages", OUTAGES_EVERY, &read_outages);
            run("jamming", JAMMING_EVERY, &|_| read_jamming());
            std::thread::sleep(StdDuration::from_secs(5));
        }
    });
}

fn xy(lon: f64, lat: f64) -> [f64; 2] {
    let (x, y) = project(lon, lat);
    [x, y]
}

// ---------- Israel ----------

/// Tzeva Adom's places: Hebrew name → (English name, lon, lat).
type Places = HashMap<String, (String, f64, f64)>;
static PLACES: LazyLock<RwLock<Places>> = LazyLock::new(Default::default);

fn load_places() -> Result<(), Failure> {
    let v = http::get("https://www.tzevaadom.co.il/static/cities.json", &[])?.json()?;
    let mut places = HashMap::new();
    for (he, c) in v.at("cities")?.as_object().ok_or_else(|| bad("cities isn't an object"))? {
        if let (Some(lat), Some(lng)) = (c.get("lat").and_then(Value::as_f64), c.get("lng").and_then(Value::as_f64)) {
            let en = s(c, "en");
            places.insert(he.clone(), (if en.is_empty() { he.clone() } else { en.to_string() }, lng, lat));
        }
    }
    if places.is_empty() {
        return Err(bad("no places"));
    }
    *PLACES.write().unwrap() = places;
    Ok(())
}

/// What a Tzeva Adom alert is for, by its threat number.
fn threat(n: i64) -> &'static str {
    match n {
        0 => "Rockets and missiles",
        5 => "Hostile aircraft",
        2 => "Infiltration",
        3 => "Earthquake",
        4 => "Tsunami",
        _ => "Alert",
    }
}

fn read_israel(now: Time) -> Result<(), Failure> {
    // Alerts sound in groups ("Sderot, Netivot..."); the history has the last ones, each place with its time.
    let history = http::get("https://api.tzevaadom.co.il/alerts-history", &[])?.json()?;
    let sirens = israel_sirens(&history, &PLACES.read().unwrap(), now)?;
    STATE.write().unwrap().sirens = sirens;
    Ok(())
}

fn israel_sirens(history: &Value, places: &Places, now: Time) -> Result<Vec<Value>, Failure> {
    let since = (now - siren_span()).timestamp();
    let mut out = vec![];
    for group in history.as_array().ok_or_else(|| bad("history isn't a list"))? {
        for alert in group.at("alerts")?.as_array().ok_or_else(|| bad("alerts isn't a list"))? {
            let time = alert.at("time")?.as_i64().ok_or_else(|| bad("time isn't a number"))?;
            if time < since || alert.get("isDrill").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            let kind = threat(alert.get("threat").and_then(Value::as_i64).unwrap_or(-1));
            for city in alert.at("cities")?.as_array().into_iter().flatten().filter_map(Value::as_str) {
                if let Some((name, lon, lat)) = places.get(city) {
                    let at = Utc.timestamp_opt(time, 0).single().unwrap_or(now);
                    out.push(json!({"name": name, "kind": kind, "at": at.to_rfc3339(), "xy": xy(*lon, *lat)}));
                }
            }
        }
    }
    Ok(out)
}

// ---------- Ukraine ----------

/// The alert map's regions (in Ukrainian) and the map's (static/map/regions/UA.json). Kyiv city
/// and Kyiv region are both "Kyiv" on the map: the page tells them apart by size.
const OBLASTS: &[(&str, &str)] = &[
    ("Вінницька область", "Vinnytsia"),
    ("Волинська область", "Volyn"),
    ("Дніпропетровська область", "Dnipropetrovsk"),
    ("Донецька область", "Donetsk"),
    ("Житомирська область", "Zhytomyr"),
    ("Закарпатська область", "Zakarpattia"),
    ("Запорізька область", "Zaporizhzhia"),
    ("Івано-Франківська область", "Ivano-Frankivsk"),
    ("Київська область", "Kyiv region"),
    ("Кіровоградська область", "Kirovohrad"),
    ("Луганська область", "Luhansk"),
    ("Львівська область", "Lviv"),
    ("Миколаївська область", "Mykolaiv"),
    ("Одеська область", "Odessa"),
    ("Полтавська область", "Poltava"),
    ("Рівненська область", "Rivne"),
    ("Сумська область", "Sumy"),
    ("Тернопільська область", "Ternopil"),
    ("Харківська область", "Kharkiv"),
    ("Херсонська область", "Kherson"),
    ("Хмельницька область", "Khmelnytskyi"),
    ("Черкаська область", "Cherkasy"),
    ("Чернівецька область", "Chernivtsi"),
    ("Чернігівська область", "Chernihiv"),
    ("м. Київ", "Kyiv city"),
    ("Севастополь", "Sevastopol"),
];

fn read_ukraine(now: Time) -> Result<(), Failure> {
    let v = http::get("https://ubilling.net.ua/aerialalerts/", &[])?.json()?;
    let alerts = ukraine_alerts(&v, now)?;
    STATE.write().unwrap().ukraine = alerts;
    Ok(())
}

fn ukraine_alerts(v: &Value, now: Time) -> Result<Vec<Value>, Failure> {
    let states = v.at("states")?.as_object().ok_or_else(|| bad("states isn't an object"))?;
    let mut out = vec![];
    for (ua, name) in OBLASTS {
        let Some(st) = states.get(*ua) else { continue };
        if !st.get("alertnow").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        // Kyiv's time, as the map gives it
        let since = NaiveDateTime::parse_from_str(s(st, "changed"), "%Y-%m-%d %H:%M:%S")
            .ok()
            .and_then(chrono_tz_kyiv);
        let long = since.is_some_and(|t| now - t > standing());
        out.push(json!({"region": name, "since": since.map(|t| t.to_rfc3339()), "standing": long}));
    }
    Ok(out)
}

/// A wall-clock time in Kyiv as UTC: UTC+3 from the last Sunday of March to the last of
/// October, UTC+2 otherwise (an hour out only on the two nights the clocks change).
fn chrono_tz_kyiv(t: NaiveDateTime) -> Option<DateTime<Utc>> {
    use chrono::Datelike;
    let last_sunday = |month: u32| -> Option<chrono::NaiveDate> {
        let last = chrono::NaiveDate::from_ymd_opt(t.year(), month + 1, 1)?.pred_opt()?;
        Some(last - Duration::days(last.weekday().num_days_from_sunday() as i64))
    };
    let summer = t.date() >= last_sunday(3)? && t.date() < last_sunday(10)?;
    Some(Utc.from_utc_datetime(&(t - Duration::hours(if summer { 3 } else { 2 }))))
}

// ---------- the internet ----------

const IODA: &str = "https://api.ioda.inetintel.cc.gatech.edu/v2/outages/alerts";

fn read_outages(now: Time) -> Result<(), Failure> {
    let from = (now - outage_span()).timestamp().to_string();
    let until = now.timestamp().to_string();
    let v = http::get_with(IODA, &[("from", from), ("until", until), ("entityType", "country".into())], 45)?.json()?;
    let outages = outages(&v, now)?;
    STATE.write().unwrap().outages = outages;
    Ok(())
}

/// Countries whose internet is down: by routing (BGP) or by addresses answering probes
/// (the network telescope's count swings too much to go on), the latest alert of either still
/// below normal by OUTAGE_DROP or more; the bigger drop kept.
fn outages(v: &Value, now: Time) -> Result<Vec<Value>, Failure> {
    let mut latest: HashMap<(String, String), &Value> = HashMap::new();
    for a in v.at("data")?.as_array().ok_or_else(|| bad("data isn't a list"))? {
        let source = s(a, "datasource");
        if source != "bgp" && source != "ping-slash24" {
            continue;
        }
        let code = s(a.at("entity")?, "code").to_string();
        let time = a.get("time").and_then(Value::as_i64).unwrap_or(0);
        let key = (code, source.to_string());
        if latest.get(&key).is_none_or(|b| b.get("time").and_then(Value::as_i64).unwrap_or(0) < time) {
            latest.insert(key, a);
        }
    }
    let mut by_country: HashMap<String, Value> = HashMap::new();
    for ((code, source), a) in latest {
        let (value, usual) = (a.get("value").and_then(Value::as_f64).unwrap_or(0.0), a.get("historyValue").and_then(Value::as_f64).unwrap_or(0.0));
        if s(a, "level") == "normal" || usual <= 0.0 {
            continue;
        }
        let drop = 1.0 - value / usual;
        let time = a.get("time").and_then(Value::as_i64).unwrap_or(0);
        if drop < OUTAGE_DROP || now.timestamp() - time > outage_span().num_seconds() {
            continue;
        }
        let since = Utc.timestamp_opt(time, 0).single().map(|t| t.to_rfc3339());
        let name = s(a.at("entity")?, "name").to_string();
        let better = by_country.get(&code).is_none_or(|b| b["drop"].as_f64().unwrap_or(0.0) < drop);
        if better {
            by_country.insert(code.clone(), json!({"iso": code, "name": name, "drop": (drop * 100.0).round() / 100.0, "by": source, "since": since}));
        }
    }
    let mut out: Vec<Value> = by_country.into_values().collect();
    out.sort_by(|a, b| b["drop"].as_f64().partial_cmp(&a["drop"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    Ok(out)
}

// ---------- GPS jamming ----------

/// gpsjam.org's latest day: H3 cells (resolution 4) with how many aircraft reported good and bad
/// positions through them; the cells with enough bad ones, as outlines on the map.
fn read_jamming() -> Result<(), Failure> {
    let manifest = http::get("https://gpsjam.org/data/manifest.csv", &[])?.text();
    let day = manifest
        .lines()
        .filter_map(|l| l.split(',').next())
        .filter(|d| d.len() == 10 && d.as_bytes()[4] == b'-')
        .max()
        .ok_or_else(|| bad("no days in the manifest"))?
        .to_string();
    if STATE.read().unwrap().jamming.as_ref().is_some_and(|j| j["day"] == day) {
        return Ok(());
    }
    let csv = http::get_with(&format!("https://gpsjam.org/data/{day}-h3_4.csv"), &[], 60)?.text();
    let cells = jam_cells(&csv)?;
    STATE.write().unwrap().jamming = Some(json!({"day": day, "cells": cells}));
    Ok(())
}

fn jam_cells(csv: &str) -> Result<Vec<Value>, Failure> {
    let mut lines = csv.lines();
    let header: Vec<&str> = lines.next().ok_or_else(|| bad("empty"))?.split(',').collect();
    let col = |name: &str| header.iter().position(|h| *h == name).ok_or_else(|| bad(format!("no {name} column")));
    let (hex, good, badc) = (col("hex")?, col("count_good_aircraft")?, col("count_bad_aircraft")?);
    let mut out = vec![];
    for line in lines {
        let f: Vec<&str> = line.split(',').collect();
        let (Some(h), Some(g), Some(b)) = (f.get(hex), f.get(good).and_then(|x| x.parse::<u32>().ok()), f.get(badc).and_then(|x| x.parse::<u32>().ok())) else {
            continue;
        };
        if g + b < JAM_MIN_AIRCRAFT {
            continue;
        }
        let share = b as f64 / (g + b) as f64;
        let level = if share > JAM_HIGH { "high" } else if share > JAM_MEDIUM { "medium" } else { continue };
        let Ok(cell) = h.parse::<h3o::CellIndex>() else { continue };
        let ring: Vec<(f64, f64)> = cell.boundary().iter().map(|ll| (ll.lng(), ll.lat())).collect();
        // a cell across the date line would stretch over the whole map
        let (lo, hi) = ring.iter().fold((f64::MAX, f64::MIN), |(lo, hi), (lng, _)| (lo.min(*lng), hi.max(*lng)));
        if hi - lo > 180.0 {
            continue;
        }
        let points: Vec<[f64; 2]> = ring.iter().map(|(lng, lat)| xy(*lng, *lat)).collect();
        out.push(json!({"level": level, "share": (share * 100.0).round() / 100.0, "points": points}));
    }
    Ok(out)
}

// ---------- military aircraft ----------

/// A military type's role, by its ICAO type code: the ones that say most (spy planes, tankers,
/// bombers) first.
fn role(t: &str) -> &'static str {
    match t {
        "R135" | "E3TF" | "E3CF" | "E6" | "E737" | "P8" | "P3" | "Q4" | "U2" | "E2" | "E7" | "GLEX" | "RC12" | "MQ9" | "R9" | "WC135" | "EP3" | "E8" => "surveillance",
        "K35R" | "K35E" | "KC2" | "KC46" | "MRTT" | "A332" | "K46" | "KC10" | "DC10" | "KC30" => "tanker",
        "B52" | "B1" | "B2" | "TU95" | "T160" | "TU22" => "bomber",
        "C17" | "C5M" | "C130" | "C30J" | "A400" | "C27J" | "C295" | "CN35" | "IL76" | "KC390" | "C2" | "Y20" | "AN12" | "AN26" => "transport",
        t if t.starts_with('F') || t.starts_with("EUFI") || t.starts_with("RFAL") || t.starts_with("SU") || t.starts_with("MIG") || t == "TOR" => "fighter",
        t if t.starts_with('H') || t.starts_with("EC") || t.starts_with("AS") || t.starts_with("NH") || t.starts_with("V22") || t.starts_with("CH") || t.starts_with("UH") || t.starts_with("A1") => "helicopter",
        _ => "other",
    }
}

fn read_aircraft(_now: Time) -> Result<(), Failure> {
    let v = http::get("https://api.adsb.lol/v2/mil", &[])?.json()?;
    let planes = aircraft(&v)?;
    STATE.write().unwrap().aircraft = planes;
    Ok(())
}

/// The military aircraft with a position from the last two minutes, in the air.
fn aircraft(v: &Value) -> Result<Vec<Value>, Failure> {
    let mut out = vec![];
    for a in v.at("ac")?.as_array().ok_or_else(|| bad("ac isn't a list"))? {
        let (Some(lat), Some(lon)) = (a.get("lat").and_then(Value::as_f64), a.get("lon").and_then(Value::as_f64)) else { continue };
        if a.get("seen_pos").and_then(Value::as_f64).unwrap_or(0.0) > 120.0 || a.get("alt_baro").and_then(Value::as_str) == Some("ground") {
            continue;
        }
        let t = s(a, "t");
        let heading = a.get("track").or_else(|| a.get("true_heading")).and_then(Value::as_f64);
        out.push(json!({
            "id": s(a, "hex"),
            "call": s(a, "flight").trim(),
            "type": t,
            "role": role(t),
            "alt": a.get("alt_baro").and_then(Value::as_f64).map(|f| f.round()),
            "speed": a.get("gs").and_then(Value::as_f64).map(|f| f.round()),
            "heading": heading.map(|h| h.round()),
            "xy": xy(lon, lat),
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Time {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn a_siren_in_the_last_hour_is_placed_and_a_drill_is_not() {
        let now = at("2026-12-12T10:00:00Z");
        let places = HashMap::from([("שדרות".to_string(), ("Sderot".to_string(), 34.6, 31.52))]);
        let history = json!([{"alerts": [
            {"time": now.timestamp() - 300, "cities": ["שדרות", "unknown"], "threat": 0, "isDrill": false},
            {"time": now.timestamp() - 200, "cities": ["שדרות"], "threat": 5, "isDrill": true},
            {"time": now.timestamp() - 7200, "cities": ["שדרות"], "threat": 0, "isDrill": false},
        ]}]);
        let sirens = israel_sirens(&history, &places, now).unwrap();
        assert_eq!(sirens.len(), 1);
        assert_eq!((sirens[0]["name"].as_str(), sirens[0]["kind"].as_str()), (Some("Sderot"), Some("Rockets and missiles")));
    }

    #[test]
    fn an_alert_since_2022_is_standing_and_a_new_one_is_not() {
        let now = at("2026-12-12T10:00:00Z");
        let v = json!({"states": {
            "Луганська область": {"alertnow": true, "changed": "2022-04-04 19:45:39"},
            "Харківська область": {"alertnow": true, "changed": "2026-12-12 11:30:00"},
            "Львівська область": {"alertnow": false, "changed": "2026-12-12 11:00:00"},
        }});
        let alerts = ukraine_alerts(&v, now).unwrap();
        let by: HashMap<&str, &Value> = alerts.iter().map(|a| (a["region"].as_str().unwrap(), a)).collect();
        assert_eq!(by.len(), 2);
        assert_eq!(by["Luhansk"]["standing"], true);
        assert_eq!(by["Kharkiv"]["standing"], false);
        assert_eq!(by["Kharkiv"]["since"], "2026-12-12T09:30:00+00:00", "Kyiv is UTC+2 in December");
    }

    #[test]
    fn an_outage_is_a_real_drop_by_routing_or_probes_not_the_telescope() {
        let now = at("2026-12-12T10:00:00Z");
        let t = now.timestamp() - 3600;
        let alert = |code: &str, source: &str, value: f64, usual: f64, level: &str| {
            json!({"datasource": source, "entity": {"code": code, "name": code}, "time": t, "level": level, "value": value, "historyValue": usual})
        };
        let v = json!({"data": [
            alert("PY", "ping-slash24", 79.0, 100.0, "critical"),
            alert("IL", "merit-nt", 16.0, 100.0, "critical"),
            alert("CL", "bgp", 99.0, 100.0, "critical"),
            alert("TN", "bgp", 40.0, 100.0, "normal"),
        ]});
        let out = outages(&v, now).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!((out[0]["iso"].as_str(), out[0]["drop"].as_f64()), (Some("PY"), Some(0.21)));
    }

    #[test]
    fn a_jammed_cell_needs_enough_aircraft() {
        let csv = "hex,count_good_aircraft,count_bad_aircraft\n841f05bffffffff,10,5\n841f05bffffffff,1,4\n841f05bffffffff,100,1\n";
        let cells = jam_cells(csv).unwrap();
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0]["level"], "high");
        assert_eq!(cells[0]["points"].as_array().unwrap().len(), 6);
    }

    #[test]
    fn aircraft_in_the_air_with_a_recent_position_and_their_roles() {
        let v = json!({"ac": [
            {"hex": "ae01", "flight": "JAKE11 ", "t": "R135", "lat": 50.0, "lon": 20.0, "alt_baro": 31000.0, "gs": 420.0, "track": 95.0, "seen_pos": 3.0},
            {"hex": "ae02", "t": "C17", "lat": 61.0, "lon": -149.0, "alt_baro": "ground", "seen_pos": 1.0},
            {"hex": "ae03", "t": "K35R", "lat": 40.0, "lon": 10.0, "alt_baro": 25000.0, "seen_pos": 500.0},
            {"hex": "ae04", "t": "C17"},
        ]});
        let planes = aircraft(&v).unwrap();
        assert_eq!(planes.len(), 1);
        assert_eq!((planes[0]["call"].as_str(), planes[0]["role"].as_str()), (Some("JAKE11"), Some("surveillance")));
        assert_eq!(role("K35R"), "tanker");
        assert_eq!(role("F16"), "fighter");
    }
}
