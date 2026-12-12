//! What disaster monitors see, often before the news does: GDACS's orange and
//! red alerts (earthquakes, cyclones, eruptions, floods) and USGS's strong earthquakes, the
//! same earthquake from both one signal; and the ones the page shows.

use std::sync::LazyLock;

use anyhow::Result;
use chrono::Duration;
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::Value;

use crate::engine::model::Time;
use crate::sources::endpoints::{GDACS, USGS};
use crate::support::{db, http};
use crate::support::db::t;
use crate::support::failure::{Fields, bad, s, text, truthy};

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
    let mut rows = rows(conn, "WHERE signals.ended >= ? AND signals.started <= ?", params![t(now - shown_span()), t(now)], now)?;
    rows.sort_by(|a, b| (a.level != "red").cmp(&(b.level != "red")).then(b.started.cmp(&a.started)));
    Ok(rows)
}

/// The stored signals `sql_where` picks.
fn rows(conn: &Connection, sql_where: &str, p: impl rusqlite::Params, now: Time) -> Result<Vec<Signal>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT id, source, kind, level, title, place, iso, lat, lon, magnitude, started, ended, url FROM signals {sql_where}"
    ))?;
    let rows = stmt
        .query_map(p, |r| {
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

const KINDS: [&str; 4] = ["EQ", "TC", "VO", "FL"];
const MIN_MAGNITUDE: f64 = 6.5;
const PAGER: [&str; 3] = ["yellow", "orange", "red"];

fn same_quake() -> (Duration, f64) {
    (Duration::minutes(30), 150.0)
}

/// GDACS's times, which are UTC without saying so.
fn utc(text: &str) -> Option<Time> {
    crate::support::db::iso_time(text)
}

fn title_of(kind: &str, name: &str, magnitude: Option<f64>) -> String {
    match kind {
        "EQ" => match magnitude.filter(|m| *m != 0.0) {
            Some(m) => format!("M{m:.1} earthquake"),
            None => "Earthquake".into(),
        },
        "TC" if !name.is_empty() => format!("Cyclone {}", crate::support::common::title(name.split('-').next().unwrap_or(""))),
        "TC" => "Tropical cyclone".into(),
        "VO" if !name.is_empty() => format!("{name} eruption"),
        "VO" => "Eruption".into(),
        _ => "Flooding".into(),
    }
}

/// "Philippines, Guam, Japan" as "Philippines and 2 more".
fn places_named(names: Option<&str>) -> Option<String> {
    let named: Vec<&str> = names.unwrap_or("").split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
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
        name = ERUPTION.replace(s(p, "name"), "").trim().to_string();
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
    let started = utc(from).ok_or_else(|| bad(from.to_string()))?;
    let to = p.get("todate").and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or(from);
    Ok(Some(Signal {
        id: format!("gdacs:{kind}:{}", text(p.at("eventid")?)),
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
        ended: utc(to).ok_or_else(|| bad(to.to_string()))?,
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
    let ms = p.at("time")?.as_f64().ok_or_else(|| bad("time"))?;
    let at = chrono::DateTime::from_timestamp_micros((ms * 1000.0).round_ties_even() as i64).ok_or_else(|| bad("time"))?;
    let place = p.get("place").and_then(Value::as_str).map(str::to_string);
    let named = crate::geo::places(place.as_deref().unwrap_or(""));
    Ok(Some(Signal {
        id: format!("usgs:{}", text(record.at("id")?)),
        source: "USGS".into(),
        kind: "EQ".into(),
        level: if alert == "orange" || alert == "red" { alert } else { "orange".into() },
        title: title_of("EQ", "", Some(magnitude)),
        place,
        iso: crate::support::common::most_common(&named).map(|(i, _)| i.to_string()),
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

fn same(a: &Signal, b: &Signal) -> bool {
    a.kind == "EQ" && b.kind == "EQ" && (a.started - b.started).abs() <= same_quake().0 && km(a, b) <= same_quake().1
}

/// Two USGS networks' reports of one quake agree to seconds (a sequence's aftershocks come
/// minutes apart), though a tsunami centre's quick position can be well over 100 km out
/// (30 Nov 2026 off Attu: 134 km). Much tighter in time than `same_quake`, which allows for GDACS's clock.
fn same_report() -> (Duration, f64) {
    (Duration::minutes(2), 200.0)
}

/// One USGS report per earthquake. Its networks can each file the same one (the national
/// network's "us...", Alaska's "ak..." or the tsunami centres' "at..."/"pt..."), and the feed
/// doesn't always join them: the national network's is kept (USGS's own solution), else the
/// strongest, at the earliest time any gave; and the ids of the others.
fn one_report_each(mut us: Vec<Signal>) -> (Vec<Signal>, Vec<String>) {
    let national = |s: &Signal| s.id.starts_with("usgs:us");
    us.sort_by(|a, b| {
        national(b).cmp(&national(a))
            .then(b.magnitude.partial_cmp(&a.magnitude).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.id.cmp(&b.id))
    });
    let (mut kept, mut dropped): (Vec<Signal>, Vec<String>) = (vec![], vec![]);
    for s in us {
        // the national network's own reports are each a quake of their own
        let twin = |k: &&mut Signal| {
            !(national(k) && national(&s)) && (k.started - s.started).abs() <= same_report().0 && km(k, &s) <= same_report().1
        };
        match kept.iter_mut().find(twin) {
            Some(k) => {
                k.started = k.started.min(s.started);
                dropped.push(s.id);
            }
            None => kept.push(s),
        }
    }
    (kept, dropped)
}

/// One signal per earthquake: GDACS's grading, USGS's magnitude and its earlier time.
fn merge(found: Vec<Signal>) -> Vec<Signal> {
    let (mut out, us): (Vec<Signal>, Vec<Signal>) = found.into_iter().partition(|s| s.source == "GDACS");
    let (us, _) = one_report_each(us);
    let n = out.len();
    for s in us {
        let twin = (0..n).find(|&i| same(&out[i], &s));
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
            let v = http::get(GDACS.url, &week)?.json()?;
            let features = v.get("features").and_then(Value::as_array).cloned().unwrap_or_default();
            Ok(features.iter().map(gdacs).collect::<Result<Vec<_>>>()?.into_iter().flatten().collect())
        })),
        ("usgs", Box::new(|| {
            let v = http::get(USGS.url, &[])?.json()?;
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
            Err(e) => db::status(conn, &k, now, None, crate::support::failure::of(&e).as_deref(), false)?,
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
    // One report per earthquake among those kept too: a quake's two reports can come in
    // different rounds, and the week's feed can stop listing one of them.
    let (_, twins) = one_report_each(rows(&tx, "WHERE source = 'USGS' AND kind = 'EQ'", [], now)?);
    for id in twins {
        tx.execute("DELETE FROM signals WHERE id = ?", [id])?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quake(id: &str, magnitude: f64, lon: f64, at: &str) -> Signal {
        let at = chrono::DateTime::parse_from_rfc3339(at).unwrap().to_utc();
        Signal {
            id: id.into(), source: "USGS".into(), kind: "EQ".into(), level: "orange".into(), title: title_of("EQ", "", Some(magnitude)),
            place: None, iso: None, lat: 51.5, lon, magnitude: Some(magnitude), started: at, ended: at, url: None,
        }
    }

    #[test]
    fn two_networks_reports_of_one_quake_are_one_and_the_national_networks_is_kept() {
        // 11 Dec 2026 off Adak: the national network's M5.1 and the tsunami centre's M5.2, either side of the date line
        let (kept, dropped) = one_report_each(vec![
            quake("usgs:attpvudc", 5.2, -179.95, "2026-12-11T13:20:00Z"),
            quake("usgs:us7000u5lg", 5.1, 179.94, "2026-12-11T13:20:00.264Z"),
            quake("usgs:us7000after", 4.9, 179.94, "2026-12-11T13:47:00Z"),   // an aftershock, 27 minutes on
        ]);
        assert_eq!(kept.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["usgs:us7000u5lg", "usgs:us7000after"]);
        assert_eq!(kept[0].started, chrono::DateTime::parse_from_rfc3339("2026-12-11T13:20:00Z").unwrap().to_utc(), "the earliest time");
        assert_eq!(dropped, ["usgs:attpvudc"]);
    }
}
