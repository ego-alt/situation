//! The dates: what's coming that's worth knowing ahead (climbing World Cups, UFC cards,
//! Hong Kong's public holidays), said two weeks, a week and a day before and while it's on.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;
use anyhow::Result;
use chrono::{Datelike, Duration, FixedOffset, NaiveDate};
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};
use crate::support::db::Report;
use crate::support::http;
use crate::support::failure::{Failure, Fields, bad, int, s, text, truthy};
use crate::server::page::iso;
use crate::support::common;
use crate::support::random::Random;
use crate::sources::outlets::clean;
use crate::sources::endpoints::{CLEVELAND_ART, ESPN_UFC, IFSC_CALENDAR, WIKIDATA, WIKIMEDIA_COMMONS, WIKIPEDIA_SUMMARY, WIKIPEDIA_ZH};
use super::caught;
use super::bird::last;

const BEATS: [i64; 3] = [14, 7, 1];

fn hong_kong() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).unwrap()
}

fn entry(kind: &str, title: &str, day: NaiveDate, until: Option<NaiveDate>, more: &[(&str, Value)]) -> Value {
    let mut e = Map::new();
    e.insert("kind".into(), json!(kind));
    e.insert("title".into(), json!(title));
    e.insert("day".into(), json!(crate::support::db::date(day)));
    e.insert("until".into(), json!(crate::support::db::date(until.unwrap_or(day))));
    for k in ["place", "note"] {
        e.insert(k.into(), Value::Null);
    }
    e.insert("parts".into(), json!([]));
    for (k, v) in more {
        e.insert((*k).into(), v.clone());
    }
    Value::Object(e)
}

fn moment(text: &str) -> Result<crate::engine::model::Time, Failure> {
    crate::support::db::iso_time(text).ok_or_else(|| bad(format!("not a time: {text}")))
}

pub(super) fn part(name: &Value, starts: &str, ends: &Value) -> Result<Value, Failure> {
    let ends = match ends.as_str() {
        Some(e) if !e.is_empty() => iso(Some(moment(e)?)),
        _ => ends.clone(),
    };
    Ok(json!({"name": name, "starts": iso(Some(moment(starts)?)), "ends": ends}))
}

fn hk_day(text: &str) -> Result<NaiveDate, Failure> {
    Ok(moment(text)?.with_timezone(&hong_kong()).date_naive())
}

static HOLIDAYS: LazyLock<BTreeMap<NaiveDate, String>> = LazyLock::new(|| {
    let text = std::fs::read_to_string(crate::support::paths::root().join("data/holidays-hk.json")).unwrap_or_else(|_| "{}".into());
    serde_json::from_str::<BTreeMap<String, String>>(&text)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(d, n)| Some((NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok()?, n)))
        .collect()
});

/// The last day the holiday table knows.
pub fn holidays_until() -> Option<NaiveDate> {
    HOLIDAYS.keys().next_back().copied()
}

/// Hong Kong's public holidays between two days, a break of them as one.
pub(super) fn breaks(first_day: NaiveDate, last_day: NaiveDate) -> Vec<Value> {
    let years = [first_day.year(), last_day.year()];
    let mut runs: Vec<Vec<(NaiveDate, &str)>> = vec![];
    for (d, names) in HOLIDAYS.iter().filter(|(d, _)| years.contains(&d.year())) {
        let gap = runs.last().map(|r| *d - r.last().unwrap().0);
        if gap == Some(Duration::days(1)) || (gap == Some(Duration::days(2)) && d.weekday() == chrono::Weekday::Mon) {
            runs.last_mut().unwrap().push((*d, names));
        } else {
            runs.push(vec![(*d, names)]);
        }
    }
    let mut out = vec![];
    for run in runs {
        if run.last().unwrap().0 < first_day || run[0].0 > last_day {
            continue;
        }
        let mut names: Vec<String> = vec![];
        for (_, both) in &run {
            for n in both.split("; ") {
                let n = n.strip_suffix(" (observed)").unwrap_or(n).to_string();
                if !names.contains(&n) {
                    names.push(n);
                }
            }
        }
        let note = if names.len() > 1 { json!(names[1..].join("; ")) } else { Value::Null };
        out.push(entry("Holiday", &names[0], run[0].0, Some(run.last().unwrap().0), &[("note", note)]));
    }
    out
}

fn climbing(calendar: &Value) -> Result<Vec<Value>, Failure> {
    let mut out = vec![];
    for e in calendar.at("events")?.as_array().ok_or_else(|| bad("events"))? {
        let mut rounds: Vec<&Value> = vec![];
        for r in e.at("rounds")?.as_array().ok_or_else(|| bad("rounds"))? {
            let kind = r.at("kind")?.as_str().unwrap_or("");
            let disciplines = r.at("disciplines")?.as_array().ok_or_else(|| bad("disciplines"))?;
            if ["semi-final", "final"].contains(&kind) && disciplines.iter().all(|d| matches!(d.as_str(), Some("boulder" | "lead"))) {
                rounds.push(r);
            }
        }
        if e.at("league_name")?.as_str() != Some("World Cups and World Championships") || rounds.is_empty() {
            continue;
        }
        let mut keyed: Vec<(crate::engine::model::Time, &Value)> =
            rounds.iter().map(|r| Ok((moment(r.at("starts_at")?.as_str().unwrap_or(""))?, *r))).collect::<Result<_, Failure>>()?;
        keyed.sort_by_key(|(t, _)| *t);
        let rounds: Vec<&Value> = keyed.into_iter().map(|(_, r)| r).collect();
        let mut held: Vec<String> = rounds.iter().flat_map(|r| r["disciplines"].as_array().unwrap().iter().filter_map(|d| d.as_str().map(str::to_string))).collect();
        held.sort();
        held.dedup();
        let starts = |r: &Value| -> Result<String, Failure> { Ok(r.at("starts_at")?.as_str().unwrap_or("").to_string()) };
        let parts: Vec<Value> = rounds
            .iter()
            .map(|r| part(r.at("name")?, &starts(r)?, r.at("ends_at")?))
            .collect::<Result<_, _>>()?;
        out.push(entry(
            "Climbing",
            e.at("name")?.as_str().unwrap_or(""),
            hk_day(&starts(rounds[0])?)?,
            Some(hk_day(&starts(rounds.last().unwrap())?)?),
            &[
                ("place", json!(format!("{}, {}", text(e.at("location")?), text(e.at("country_name")?)))),
                ("note", json!(common::capitalize(&held.join(" and ")))),
                ("parts", json!(parts)),
            ],
        ));
    }
    Ok(out)
}

fn cards(schedule: &Value) -> Result<Vec<Value>, Failure> {
    let mut out = vec![];
    for e in schedule.at("events")?.as_array().ok_or_else(|| bad("events"))? {
        let name = e.at("name")?.as_str().unwrap_or("");
        let status = e.at("status")?.at("type")?.at("name")?.as_str().unwrap_or("");
        if !name.starts_with("UFC") || status.contains("CANCELED") {
            continue;
        }
        let bouts = e.get("competitions").and_then(Value::as_array).filter(|b| !b.is_empty());
        let main = match bouts {
            Some(b) => b.last().unwrap().at("date")?,
            None => e.at("date")?,
        }
        .as_str()
        .unwrap_or("")
        .to_string();
        let empty = json!({});
        let venue = e.get("venues").and_then(Value::as_array).filter(|v| !v.is_empty()).map_or(&empty, |v| &v[0]);
        let address = venue.get("address").unwrap_or(&empty);
        let place: Vec<&str> = ["city", "country"].iter().filter_map(|k| address.get(*k).and_then(Value::as_str).filter(|v| !v.is_empty())).collect();
        out.push(entry(
            "UFC",
            name,
            hk_day(&main)?,
            None,
            &[
                ("place", if place.is_empty() { Value::Null } else { json!(place.join(", ")) }),
                ("parts", json!([part(&json!("Main card"), &main, &Value::Null)?])),
            ],
        ));
    }
    Ok(out)
}

pub(super) fn due(d: &Value, day: NaiveDate) -> bool {
    let date = |k: &str| NaiveDate::parse_from_str(s(d, k), "%Y-%m-%d").ok();
    let (Some(starts), Some(ends)) = (date("day"), date("until")) else { return false };
    BEATS.contains(&(starts - day).num_days()) || (starts <= day && day <= ends)
}

pub fn dates(day: NaiveDate, report: &mut Report) -> Result<Value> {
    let last_day = day + Duration::days(14);
    let span = format!("{}-{}", (day - Duration::days(1)).format("%Y%m%d"), (last_day + Duration::days(1)).format("%Y%m%d"));
    let mut found = breaks(day, last_day);
    // a calendar that can't be read is missed this once
    let mut read = |key: &str, got: Result<Vec<Value>>| -> Result<()> {
        match got {
            Ok(got) => {
                report.push((key.into(), got.len(), None));
                found.extend(got);
            }
            Err(e) => report.push((key.into(), 0, Some(caught(e)?))),
        }
        Ok(())
    };
    read("dates:climbing", (|| Ok(climbing(&http::get(IFSC_CALENDAR.url, &[])?.json()?)?))())?;
    read("dates:ufc", (|| Ok(cards(&http::get(ESPN_UFC.url, &[("dates", span)])?.json()?)?))())?;
    let mut due_now: Vec<Value> = found.into_iter().filter(|d| due(d, day)).collect();
    due_now.sort_by(|a, b| (s(a, "day"), s(a, "kind"), s(a, "title")).cmp(&(s(b, "day"), s(b, "kind"), s(b, "title"))));
    Ok(json!(due_now))
}
