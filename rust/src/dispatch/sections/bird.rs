//! The bird: one of Wikidata's birds with a photograph on Commons free to show, its
//! English summary from Wikipedia and its Chinese name.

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
use super::{caught, first};

const KNOWN: &str = "?bird wdt:P2026 []; wdt:P105 wd:Q7432; wdt:P225 ?latin; wdt:P18 ?images; wikibase:sitelinks ?n.
  FILTER(?n >= 40)
  ?en schema:about ?bird; schema:isPartOf <https://en.wikipedia.org/>.
  ?zh schema:about ?bird; schema:isPartOf <https://zh.wikipedia.org/>.";

static OPEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(cc0|pd|cc-by(-sa)?-[\d.]+)").unwrap());

static ANY_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());

fn ask(query: &str) -> Result<Vec<Map<String, Value>>, Failure> {
    let v = http::get_with(WIKIDATA.url, &[("query", query.to_string()), ("format", "json".into())], 60)?.json()?;
    let rows = v.at("results")?.at("bindings")?.as_array().cloned().unwrap_or_default();
    rows.iter()
        .map(|r| {
            r.as_object()
                .ok_or_else(|| bad("row"))?
                .iter()
                .map(|(k, v)| Ok((k.clone(), v.at("value")?.clone())))
                .collect()
        })
        .collect()
}

pub(super) fn last(url: &str) -> Result<&str, Failure> {
    url.rsplit_once('/').map(|(_, l)| l).ok_or_else(|| bad("last"))
}

fn photograph(file: &str) -> Result<Option<Map<String, Value>>, Failure> {
    let params = [
        ("action", "query".to_string()), ("titles", format!("File:{file}")), ("prop", "imageinfo".into()),
        ("iiprop", "url|size|extmetadata".into()), ("iiurlwidth", "1200".into()), ("format", "json".into()), ("formatversion", "2".into()),
    ];
    let v = http::get(WIKIMEDIA_COMMONS.url, &params)?.json()?;
    let info = v.at("query")?.at("pages")?.idx(0)?.at("imageinfo")?.idx(0)?;
    let meta: Map<String, Value> = info
        .at("extmetadata")?
        .as_object()
        .ok_or_else(|| bad("extmetadata"))?
        .iter()
        .map(|(k, v)| (k.clone(), v.get("value").cloned().unwrap_or(json!(""))))
        .collect();
    let m = |k: &str| meta.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    if !OPEN.is_match(&m("License")) {
        return Ok(None);
    }
    let w = info.at("width")?.as_f64().ok_or_else(|| bad("width"))?;
    let h = info.at("height")?.as_f64().ok_or_else(|| bad("height"))?;
    let thumb = info.at("thumburl")?.as_str().ok_or_else(|| bad("thumburl"))?;
    let mut out = Map::new();
    out.insert("figure".into(), json!(thumb.split('?').next().unwrap_or("")));
    out.insert("ratio".into(), json!(common::round(w / h, 3)));
    out.insert("credit".into(), json!(clean(Some(&ANY_TAG.replace_all(&m("Artist"), " ")))));
    out.insert("licence".into(), json!(m("LicenseShortName")));
    out.insert("photo".into(), info.at("descriptionurl")?.clone());
    Ok(Some(out))
}

/// A text's first sentences, as many as come to `most` characters (one, if that's longer).
fn first_sentences(text: &str, most: usize) -> String {
    let text = text.trim();
    let mut sentences = vec![];
    let mut start = 0;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut i = 0;
    while i < chars.len() {
        let (at, c) = chars[i];
        if common::is_space(c) && i > 0 && matches!(chars[i - 1].1, '.' | '!' | '?') {
            let mut j = i;
            while j < chars.len() && common::is_space(chars[j].1) {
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
        if !kept.is_empty() && [kept.join(" ").as_str(), sentence].join(" ").chars().count() > most {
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
    let v = http::get(WIKIPEDIA_ZH.url, &params)?.json()?;
    let page = v.at("query")?.at("pages")?.idx(0)?;
    Ok(page.get("varianttitles").and_then(|t| t.get("zh-hk")).and_then(Value::as_str).filter(|t| !t.is_empty()).unwrap_or(title).to_string())
}

fn bird_of(key: &str) -> Result<Option<Value>, Failure> {
    let about = format!(
        "SELECT ?latin (SAMPLE(?statuses) AS ?status) (SAMPLE(?images) AS ?image) ?en ?zh WHERE {{\n  VALUES ?bird {{ wd:{key} }} {KNOWN}\n  OPTIONAL {{ ?bird wdt:P141 ?s. ?s rdfs:label ?statuses. FILTER(LANG(?statuses) = \"en\") }}\n}} GROUP BY ?latin ?en ?zh"
    );
    let rows = ask(&about)?;
    if rows.len() != 1 {
        return Err(bad("one row"));
    }
    let known = &rows[0];
    let k = |name: &str| known.get(name).and_then(Value::as_str).ok_or_else(|| bad(name.to_string()));
    let Some(picture) = photograph(&http::unquote(last(k("image")?)?))? else { return Ok(None) };
    let summary = http::get(&format!("{}{}", WIKIPEDIA_SUMMARY.url, last(k("en")?)?), &[])?.json()?;
    let mut out = Map::new();
    out.insert("id".into(), json!(key));
    out.insert("source".into(), json!("Wikipedia"));
    out.insert("title".into(), summary.at("title")?.clone());
    out.insert("latin".into(), json!(k("latin")?));
    out.insert("zh".into(), json!(chinese(&http::unquote(last(k("zh")?)?))?));
    out.insert("status".into(), json!(common::capitalize(known.get("status").and_then(Value::as_str).unwrap_or(""))));
    out.insert("text".into(), json!(clean(Some(&first_sentences(summary.at("extract")?.as_str().unwrap_or(""), 500)))));
    out.extend(picture);
    Ok(Some(Value::Object(out)))
}

pub fn bird(conn: &Connection, edition: &str, report: &mut Report) -> Result<Option<Value>> {
    let mut read = |conn: &Connection| -> Result<Option<Value>> {
        let listed: Vec<String> = ask(&format!("SELECT DISTINCT ?bird WHERE {{ {KNOWN} }}"))?
            .iter()
            .map(|r| r.get("bird").and_then(Value::as_str).ok_or_else(|| bad("bird")).and_then(last).map(str::to_string))
            .collect::<Result<_, _>>()?;
        let found = first(conn, "bird", &listed, edition, 3, |k| Ok(bird_of(k)?))?;
        report.push(("bird:wiki".into(), if found.is_some() { listed.len() } else { 0 }, found.is_none().then(|| "no open photograph".into())));
        Ok(found)
    };
    match read(conn) {
        Ok(f) => Ok(f),
        Err(e) => {
            report.push(("bird:wiki".into(), 0, Some(caught(e)?)));
            Ok(None)
        }
    }
}
