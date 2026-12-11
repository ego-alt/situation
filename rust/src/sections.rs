//! Dispatch's sections other than the papers: the print, the poem,
//! the bird and the dates, and what each has run (the shown table).
//!
//! Each `take` gives what the issue keeps of its section, or None to go without it; it notes
//! how its sources answered in `report` and what it ran in `shown`, written with the issue.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use anyhow::Result;
use chrono::{Datelike, Duration, FixedOffset, NaiveDate};
use regex::Regex;
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};

use crate::db::Report;
use crate::http;
use crate::pyjson::{Failure, Py, fail, int, py_str, s, truthy};
use crate::page::iso;
use crate::py;
use crate::random::Random;
use crate::sources::clean;


// ---------- what's run (models.Shown) ----------

/// Those of `keys` the section hasn't run (all again, once it has run every one), in the
/// edition's own order: the first that will do is the issue's.
fn order(conn: &Connection, section: &str, keys: &[String], edition: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT \"key\" FROM shown WHERE section = ?")?;
    let ran: HashSet<String> = stmt.query_map([section], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut left: Vec<String> = keys.iter().filter(|k| !ran.contains(*k)).cloned().collect();
    left.sort();
    if !keys.is_empty() && left.is_empty() {
        conn.execute("DELETE FROM shown WHERE section = ?", [section])?;
        left = keys.to_vec();
        left.sort();
    }
    Random::from_str(&format!("{section}:{edition}")).shuffle(&mut left);
    Ok(left)
}

fn mark(conn: &Connection, section: &str, key: &str, edition: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO shown (section, \"key\", edition) VALUES (?, ?, ?) ON CONFLICT(section, \"key\") DO UPDATE SET edition = excluded.edition",
        params![section, key, edition],
    )?;
    Ok(())
}

/// What `make` makes of the first of `keys`, in the edition's order, that it makes something
/// of, trying `tries` at most; each tried is noted, run or passed over.
fn first(
    conn: &Connection,
    section: &str,
    keys: &[String],
    edition: &str,
    tries: usize,
    mut make: impl FnMut(&str) -> Result<Option<Value>>,
) -> Result<Option<Value>> {
    for key in order(conn, section, keys, edition)?.into_iter().take(tries) {
        let made = make(&key)?;
        mark(conn, section, &key, edition)?;
        if made.is_some() {
            return Ok(made);
        }
    }
    Ok(None)
}

/// A section's read failing as the Python app's does: a request or data error it notes, or
/// anything else, which stops the issue.
fn caught(e: anyhow::Error, also: &[&str]) -> Result<String> {
    if http::is_request(&e) {
        return Ok(http::name_of(&e).to_string());
    }
    match e.downcast_ref::<Failure>() {
        Some(f) if ["ValueError", "KeyError", "TypeError"].contains(&f.name) || also.contains(&f.name) => Ok(f.name.to_string()),
        _ => Err(e),
    }
}

// ---------- the poem ----------

static POEMS: LazyLock<indexmap::IndexMap<String, Value>> = LazyLock::new(|| {
    let mut by = indexmap::IndexMap::new();
    for file in ["poems.json", "passages.json"] {
        let text = std::fs::read_to_string(crate::paths::root().join("data").join(file)).unwrap_or_else(|_| "[]".into());
        for p in serde_json::from_str::<Vec<Value>>(&text).unwrap_or_default() {
            let first = p["lines"].get(0).and_then(Value::as_str).unwrap_or("");
            by.insert(format!("{}:{}:{}:{first}", s(&p, "book"), s(&p, "author"), s(&p, "title")), p);
        }
    }
    by
});

pub fn poem(conn: &Connection, edition: &str) -> Result<Option<Value>> {
    let keys: Vec<String> = POEMS.keys().cloned().collect();
    first(conn, "poem", &keys, edition, 1, |k| Ok(POEMS.get(k).cloned()))
}

// ---------- the print ----------

const CMA: &str = "https://openaccess-api.clevelandart.org/api/artworks/";
const CMA_NAME: &str = "Cleveland Museum of Art";

/// A print's width over height, if it has a picture to show.
fn shape(a: &Value) -> Result<Option<f64>, Failure> {
    let image = a.get("images").filter(|v| truthy(v)).and_then(|i| i.get("web")).filter(|v| truthy(v));
    match image {
        None => Ok(None),
        Some(img) => Ok(Some(int(img.at("width")?)? as f64 / int(img.at("height")?)? as f64)),
    }
}

fn worth(a: &Value) -> Result<bool, Failure> {
    let Some(ratio) = shape(a)? else { return Ok(false) };
    Ok(ratio != 0.0 && py::len(s(a, "description")) >= 250 && (0.5..=2.0).contains(&ratio))
}

static INLINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"</?(?:a|span|strong|b|u)\b[^>]*>").unwrap());
static BR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<br\s*/?>").unwrap());
static BREAKS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:<br>\s*){2,}").unwrap());

/// Pieces of the museum's text as one: a blank line between paragraphs, a <br> a new line.
fn paragraphs(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|part| {
            let inline = INLINE.replace_all(part, "");
            BR.split(&inline).map(|l| clean(Some(l))).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
        })
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn print_of(a: &Value) -> Result<Value, Failure> {
    let about = s(a, "description");
    let aside = s(a, "did_you_know");
    let mut parts: Vec<&str> = BREAKS.split(about).collect();
    if !about.contains(aside) {
        parts.push(aside);
    }
    let maker = a.get("creators").and_then(Value::as_array).and_then(|c| c.first()).map(|c| c.at("description").map(|d| d.as_str().unwrap_or("")));
    let maker = match maker {
        Some(m) => m?,
        None => "",
    };
    Ok(json!({
        "id": a.at("accession_number")?, "source": CMA_NAME, "title": clean(a.at("title")?.as_str()),
        "maker": clean(Some(maker)), "date": a.get("creation_date").filter(|v| truthy(v)).cloned().unwrap_or(json!("")),
        "technique": clean(a.get("technique").and_then(Value::as_str)), "text": paragraphs(&parts),
        "url": a.at("url")?, "figure": a.at("images")?.at("web")?.at("url")?,
        "ratio": py::round(shape(a)?.unwrap_or(0.0), 3),
    }))
}

pub fn print(conn: &Connection, edition: &str, report: &mut Report) -> Result<Option<Value>> {
    let mut read = |conn: &Connection| -> Result<Option<Value>> {
        let mut sheets: indexmap::IndexMap<String, String> = indexmap::IndexMap::new();
        for department in ["Japanese Art", "Chinese Art"] {
            let params = [
                ("cc0", "1".to_string()), ("has_image", "1".into()), ("type", "Print".into()), ("department", department.into()),
                ("limit", "1000".into()), ("fields", "accession_number,description,images".into()),
            ];
            let listed = http::get(CMA, &params)?.json()?;
            for a in listed.at("data")?.as_array().ok_or_else(|| fail("TypeError", "data"))? {
                if worth(a)? {
                    let acc = match a.at("accession_number")? {
                        Value::String(x) => x.clone(),
                        other => other.to_string(),
                    };
                    sheets.entry(s(a, "description").to_string()).or_insert(acc);
                }
            }
        }
        let keys: Vec<String> = sheets.values().cloned().collect();
        let found = first(conn, "print", &keys, edition, 3, |k| {
            let record = http::get(&format!("{CMA}{k}"), &[])?.json()?;
            let record = record.at("data")?;
            Ok(if worth(record)? { Some(print_of(record)?) } else { None })
        })?;
        report.push(("print:cma".into(), if found.is_some() { sheets.len() } else { 0 }, found.is_none().then(|| "nothing to show".into())));
        Ok(found)
    };
    match read(conn) {
        Ok(f) => Ok(f),
        Err(e) => {
            report.push(("print:cma".into(), 0, Some(caught(e, &[])?)));
            Ok(None)
        }
    }
}

// ---------- the bird ----------

const WIKIDATA: &str = "https://query.wikidata.org/sparql";
const SUMMARY: &str = "https://en.wikipedia.org/api/rest_v1/page/summary/";
const ZH: &str = "https://zh.wikipedia.org/w/api.php";
const COMMONS: &str = "https://commons.wikimedia.org/w/api.php";
const KNOWN: &str = "?bird wdt:P2026 []; wdt:P105 wd:Q7432; wdt:P225 ?latin; wdt:P18 ?images; wikibase:sitelinks ?n.
  FILTER(?n >= 40)
  ?en schema:about ?bird; schema:isPartOf <https://en.wikipedia.org/>.
  ?zh schema:about ?bird; schema:isPartOf <https://zh.wikipedia.org/>.";
static OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(cc0|pd|cc-by(-sa)?-[\d.]+)").unwrap());
static ANY_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());

fn ask(query: &str) -> Result<Vec<Map<String, Value>>, Failure> {
    let v = http::get_with(WIKIDATA, &[("query", query.to_string()), ("format", "json".into())], 60)?.json()?;
    let rows = v.at("results")?.at("bindings")?.as_array().cloned().unwrap_or_default();
    rows.iter()
        .map(|r| {
            r.as_object()
                .ok_or_else(|| fail("TypeError", "row"))?
                .iter()
                .map(|(k, v)| Ok((k.clone(), v.at("value")?.clone())))
                .collect()
        })
        .collect()
}

fn last(url: &str) -> Result<&str, Failure> {
    url.rsplit_once('/').map(|(_, l)| l).ok_or_else(|| fail("IndexError", "last"))
}


fn photograph(file: &str) -> Result<Option<Map<String, Value>>, Failure> {
    let params = [
        ("action", "query".to_string()), ("titles", format!("File:{file}")), ("prop", "imageinfo".into()),
        ("iiprop", "url|size|extmetadata".into()), ("iiurlwidth", "1200".into()), ("format", "json".into()), ("formatversion", "2".into()),
    ];
    let v = http::get(COMMONS, &params)?.json()?;
    let info = v.at("query")?.at("pages")?.idx(0)?.at("imageinfo")?.idx(0)?;
    let meta: Map<String, Value> = info
        .at("extmetadata")?
        .as_object()
        .ok_or_else(|| fail("TypeError", "extmetadata"))?
        .iter()
        .map(|(k, v)| (k.clone(), v.get("value").cloned().unwrap_or(json!(""))))
        .collect();
    let m = |k: &str| meta.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    if !OPEN.is_match(&m("License")) {
        return Ok(None);
    }
    let w = info.at("width")?.as_f64().ok_or_else(|| fail("TypeError", "width"))?;
    let h = info.at("height")?.as_f64().ok_or_else(|| fail("TypeError", "height"))?;
    let thumb = info.at("thumburl")?.as_str().ok_or_else(|| fail("TypeError", "thumburl"))?;
    let mut out = Map::new();
    out.insert("figure".into(), json!(thumb.split('?').next().unwrap_or("")));
    out.insert("ratio".into(), json!(py::round(w / h, 3)));
    out.insert("credit".into(), json!(clean(Some(&ANY_TAG.replace_all(&m("Artist"), " ")))));
    out.insert("licence".into(), json!(m("LicenseShortName")));
    out.insert("photo".into(), info.at("descriptionurl")?.clone());
    Ok(Some(out))
}

/// A text's first sentences, as many as come to `most` characters (one, if that's longer).
fn first_sentences(text: &str, most: usize) -> String {
    let text = py::strip(text);
    let mut sentences = vec![];
    let mut start = 0;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (at, c) = chars[i];
        if py::is_space(c) && i > 0 && matches!(chars[i - 1].1, '.' | '!' | '?') {
            let mut j = i;
            while j < chars.len() && py::is_space(chars[j].1) {
                j += 1;
            }
            sentences.push(&text[start..at]);
            start = chars.get(j).map_or(text.len(), |c| c.0);
            i = j;
            continue;
        }
        i += 1;
    }
    sentences.push(&text[start..]);
    let mut kept: Vec<&str> = vec![];
    for sentence in sentences {
        if !kept.is_empty() && py::len(&[kept.join(" ").as_str(), sentence].join(" ")) > most {
            break;
        }
        kept.push(sentence);
    }
    kept.join(" ")
}

/// A Chinese Wikipedia title in Hong Kong's forms.
fn chinese(title: &str) -> Result<String, Failure> {
    let params = [
        ("action", "query".to_string()), ("titles", title.to_string()), ("prop", "info".into()), ("inprop", "varianttitles".into()),
        ("redirects", "1".into()), ("format", "json".into()), ("formatversion", "2".into()),
    ];
    let v = http::get(ZH, &params)?.json()?;
    let page = v.at("query")?.at("pages")?.idx(0)?;
    Ok(page.get("varianttitles").and_then(|t| t.get("zh-hk")).and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or(title).to_string())
}

fn bird_of(key: &str) -> Result<Option<Value>, Failure> {
    let about = format!(
        "SELECT ?latin (SAMPLE(?statuses) AS ?status) (SAMPLE(?images) AS ?image) ?en ?zh WHERE {{\n  VALUES ?bird {{ wd:{key} }} {KNOWN}\n  OPTIONAL {{ ?bird wdt:P141 ?s. ?s rdfs:label ?statuses. FILTER(LANG(?statuses) = \"en\") }}\n}} GROUP BY ?latin ?en ?zh"
    );
    let rows = ask(&about)?;
    if rows.len() != 1 {
        return Err(fail("ValueError", "one row"));
    }
    let known = &rows[0];
    let k = |name: &str| known.get(name).and_then(Value::as_str).ok_or_else(|| fail("KeyError", name.to_string()));
    let Some(picture) = photograph(&http::unquote(last(k("image")?)?))? else { return Ok(None) };
    let summary = http::get(&format!("{SUMMARY}{}", last(k("en")?)?), &[])?.json()?;
    let mut out = Map::new();
    out.insert("id".into(), json!(key));
    out.insert("source".into(), json!("Wikipedia"));
    out.insert("title".into(), summary.at("title")?.clone());
    out.insert("latin".into(), json!(k("latin")?));
    out.insert("zh".into(), json!(chinese(&http::unquote(last(k("zh")?)?))?));
    out.insert("status".into(), json!(py::capitalize(known.get("status").and_then(Value::as_str).unwrap_or(""))));
    out.insert("text".into(), json!(clean(Some(&first_sentences(summary.at("extract")?.as_str().unwrap_or(""), 500)))));
    out.extend(picture);
    Ok(Some(Value::Object(out)))
}

pub fn bird(conn: &Connection, edition: &str, report: &mut Report) -> Result<Option<Value>> {
    let mut read = |conn: &Connection| -> Result<Option<Value>> {
        let listed: Vec<String> = ask(&format!("SELECT DISTINCT ?bird WHERE {{ {KNOWN} }}"))?
            .iter()
            .map(|r| r.get("bird").and_then(Value::as_str).ok_or_else(|| fail("KeyError", "bird")).and_then(last).map(str::to_string))
            .collect::<Result<_, _>>()?;
        let found = first(conn, "bird", &listed, edition, 3, |k| Ok(bird_of(k)?))?;
        report.push(("bird:wiki".into(), if found.is_some() { listed.len() } else { 0 }, found.is_none().then(|| "no open photograph".into())));
        Ok(found)
    };
    match read(conn) {
        Ok(f) => Ok(f),
        Err(e) => {
            report.push(("bird:wiki".into(), 0, Some(caught(e, &["IndexError"])?)));
            Ok(None)
        }
    }
}

// ---------- the dates ----------

const BEATS: [i64; 3] = [14, 7, 1];
const CLIMBING: &str = "https://github.com/sportclimbing/ifsc-calendar/releases/latest/download/IFSC-World-Cups-and-World-Championships.json";
const UFC: &str = "https://site.api.espn.com/apis/site/v2/sports/mma/ufc/scoreboard";

fn hong_kong() -> FixedOffset {
    FixedOffset::east_opt(8 * 3600).unwrap()
}

fn entry(kind: &str, title: &str, day: NaiveDate, until: Option<NaiveDate>, more: &[(&str, Value)]) -> Value {
    let mut e = Map::new();
    e.insert("kind".into(), json!(kind));
    e.insert("title".into(), json!(title));
    e.insert("day".into(), json!(crate::db::date(day)));
    e.insert("until".into(), json!(crate::db::date(until.unwrap_or(day))));
    for k in ["place", "note", "link"] {
        e.insert(k.into(), Value::Null);
    }
    e.insert("parts".into(), json!([]));
    for (k, v) in more {
        e.insert((*k).into(), v.clone());
    }
    Value::Object(e)
}

fn moment(text: &str) -> Result<crate::model::Time, Failure> {
    py::fromisoformat(text).ok_or_else(|| fail("ValueError", format!("Invalid isoformat string: {text}")))
}

fn part(name: &Value, starts: &str, ends: &Value, link: Option<&Value>) -> Result<Value, Failure> {
    let ends = match ends.as_str() {
        Some(e) if !e.is_empty() => iso(Some(moment(e)?)),
        _ => ends.clone(),
    };
    Ok(json!({"name": name, "starts": iso(Some(moment(starts)?)), "ends": ends, "link": link.cloned().unwrap_or(Value::Null)}))
}

fn hk_day(text: &str) -> Result<NaiveDate, Failure> {
    Ok(moment(text)?.with_timezone(&hong_kong()).date_naive())
}

static HOLIDAYS: LazyLock<BTreeMap<NaiveDate, String>> = LazyLock::new(|| {
    let text = std::fs::read_to_string(crate::paths::root().join("data/holidays-hk.json")).unwrap_or_else(|_| "{}".into());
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
fn breaks(first_day: NaiveDate, last_day: NaiveDate) -> Vec<Value> {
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
    for e in calendar.at("events")?.as_array().ok_or_else(|| fail("TypeError", "events"))? {
        let mut rounds: Vec<&Value> = vec![];
        for r in e.at("rounds")?.as_array().ok_or_else(|| fail("TypeError", "rounds"))? {
            let kind = r.at("kind")?.as_str().unwrap_or("");
            let disciplines = r.at("disciplines")?.as_array().ok_or_else(|| fail("TypeError", "disciplines"))?;
            if ["semi-final", "final"].contains(&kind) && disciplines.iter().all(|d| matches!(d.as_str(), Some("boulder" | "lead"))) {
                rounds.push(r);
            }
        }
        if e.at("league_name")?.as_str() != Some("World Cups and World Championships") || rounds.is_empty() {
            continue;
        }
        let mut keyed: Vec<(crate::model::Time, &Value)> =
            rounds.iter().map(|r| Ok((moment(r.at("starts_at")?.as_str().unwrap_or(""))?, *r))).collect::<Result<_, Failure>>()?;
        keyed.sort_by_key(|(t, _)| *t);
        let rounds: Vec<&Value> = keyed.into_iter().map(|(_, r)| r).collect();
        let mut held: Vec<String> = rounds.iter().flat_map(|r| r["disciplines"].as_array().unwrap().iter().filter_map(|d| d.as_str().map(str::to_string))).collect();
        held.sort();
        held.dedup();
        let starts = |r: &Value| -> Result<String, Failure> { Ok(r.at("starts_at")?.as_str().unwrap_or("").to_string()) };
        let parts: Vec<Value> = rounds
            .iter()
            .map(|r| part(r.at("name")?, &starts(r)?, r.at("ends_at")?, r.get("stream_url")))
            .collect::<Result<_, _>>()?;
        out.push(entry(
            "Climbing",
            e.at("name")?.as_str().unwrap_or(""),
            hk_day(&starts(rounds[0])?)?,
            Some(hk_day(&starts(rounds.last().unwrap())?)?),
            &[
                ("place", json!(format!("{}, {}", py_str(e.at("location")?), py_str(e.at("country_name")?)))),
                ("note", json!(py::capitalize(&held.join(" and ")))),
                ("link", e.get("site_url").cloned().unwrap_or(Value::Null)),
                ("parts", json!(parts)),
            ],
        ));
    }
    Ok(out)
}

fn cards(schedule: &Value) -> Result<Vec<Value>, Failure> {
    let mut out = vec![];
    for e in schedule.at("events")?.as_array().ok_or_else(|| fail("TypeError", "events"))? {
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
        let link = match e.get("links").and_then(Value::as_array).and_then(|l| l.first()) {
            Some(l) => l.at("href")?.clone(),
            None => Value::Null,
        };
        out.push(entry(
            "UFC",
            name,
            hk_day(&main)?,
            None,
            &[
                ("place", if place.is_empty() { Value::Null } else { json!(place.join(", ")) }),
                ("link", link),
                ("parts", json!([part(&json!("Main card"), &main, &Value::Null, None)?])),
            ],
        ));
    }
    Ok(out)
}

fn due(d: &Value, day: NaiveDate) -> bool {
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
            Err(e) => report.push((key.into(), 0, Some(caught(e, &["IndexError"])?))),
        }
        Ok(())
    };
    read("dates:climbing", (|| Ok(climbing(&http::get(CLIMBING, &[])?.json()?)?))())?;
    read("dates:ufc", (|| Ok(cards(&http::get(UFC, &[("dates", span)])?.json()?)?))())?;
    let mut due_now: Vec<Value> = found.into_iter().filter(|d| due(d, day)).collect();
    due_now.sort_by(|a, b| (s(a, "day"), s(a, "kind"), s(a, "title")).cmp(&(s(b, "day"), s(b, "kind"), s(b, "title"))));
    Ok(json!(due_now))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    fn keys(names: &[&str]) -> Vec<String> {
        names.iter().map(|k| k.to_string()).collect()
    }

    #[test]
    fn a_section_runs_everything_once_before_anything_again() {
        let conn = crate::db::open(std::path::Path::new(":memory:")).unwrap();
        let all = keys(&["a", "b", "c", "d", "e"]);
        assert_eq!(order(&conn, "poem", &all, "2026-12-11").unwrap(), order(&conn, "poem", &all, "2026-12-11").unwrap());
        let mut ran = vec![];
        for n in 0..5 {
            let edition = format!("2026-12-{:02}", 10 + n);
            let next = order(&conn, "poem", &all, &edition).unwrap();
            assert_eq!(next.len(), 5 - n, "only what hasn't run is left");
            mark(&conn, "poem", &next[0], &edition).unwrap();
            ran.push(next[0].clone());
        }
        ran.sort();
        assert_eq!(ran, all);
        assert_eq!(order(&conn, "poem", &all, "2026-12-20").unwrap().len(), 5, "then all of them again");
        assert_eq!(order(&conn, "bird", &all, "2026-12-20").unwrap().len(), 5, "each section has its own memory");
    }

    #[test]
    fn a_run_of_holidays_is_one_break() {
        crate::paths::for_tests();
        let christmas = breaks(day("2026-12-20"), day("2026-12-31"));
        assert_eq!(christmas.len(), 1);
        assert_eq!((s(&christmas[0], "title"), s(&christmas[0], "day"), s(&christmas[0], "until")), ("Christmas Day", "2026-12-25", "2026-12-26"));
        let easter = breaks(day("2026-04-01"), day("2026-04-10"));
        assert_eq!(easter.len(), 1, "Good Friday to the day after Easter Monday, over the weekend");
        assert_eq!((s(&easter[0], "day"), s(&easter[0], "until")), ("2026-04-03", "2026-04-07"));
    }

    #[test]
    fn a_date_is_said_two_weeks_a_week_and_a_day_ahead_and_while_it_is_on() {
        let christmas = json!({"day": "2026-12-25", "until": "2026-12-26"});
        let said: Vec<String> = (0..30)
            .map(|n| day("2026-12-01") + Duration::days(n))
            .filter(|d| due(&christmas, *d))
            .map(|d| d.format("%d").to_string())
            .collect();
        assert_eq!(said, ["11", "18", "24", "25", "26"]);
    }
}
