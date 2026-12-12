//! Air-raid and rocket sirens: Israel's from Tzeva Adom (each place that sounded, for the
//! hour after), Ukraine's by region from its alert map. A region on alert for days is on
//! alert as a rule (the occupied ones, since 2022) and is marked standing, to be shown fainter.

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

use chrono::{DateTime, Duration, NaiveDateTime, TimeZone, Utc};
use serde_json::{Value, json};

use crate::engine::model::Time;
use crate::sources::endpoints::{TZEVA_ADOM_ALERTS, TZEVA_ADOM_PLACES, UKRAINE_ALERTS};
use crate::support::failure::{Failure, Fields, bad, s};
use crate::support::http;

/// A siren is shown this long after it sounded, fading.
fn siren_span() -> Duration {
    Duration::minutes(60)
}
/// A region on alert longer than this is on alert as a rule.
fn standing() -> Duration {
    Duration::days(2)
}

// ---------- Israel ----------

/// Tzeva Adom's places: Hebrew name → (English name, lon, lat).
type Places = HashMap<String, (String, f64, f64)>;
static PLACES: LazyLock<RwLock<Places>> = LazyLock::new(Default::default);

pub(super) fn read_places(_now: Time) -> Result<(), Failure> {
    let v = http::get(TZEVA_ADOM_PLACES.url, &[])?.json()?;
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

pub(super) fn read_israel(now: Time) -> Result<(), Failure> {
    // Alerts sound in groups ("Sderot, Netivot..."); the history has the last ones, each place with its time.
    let history = http::get(TZEVA_ADOM_ALERTS.url, &[])?.json()?;
    let sirens = israel_sirens(&history, &PLACES.read().unwrap(), now)?;
    super::STATE.write().unwrap().sirens = sirens;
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
                    out.push(json!({"name": name, "kind": kind, "at": at.to_rfc3339(), "xy": super::xy(*lon, *lat)}));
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

pub(super) fn read_ukraine(now: Time) -> Result<(), Failure> {
    let v = http::get(UKRAINE_ALERTS.url, &[])?.json()?;
    let alerts = ukraine_alerts(&v, now)?;
    super::STATE.write().unwrap().ukraine = alerts;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Time {
        chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc)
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
}
