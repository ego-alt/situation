//! The bird: one of Wikidata's birds with a photograph on Commons free to show, its
//! English summary from Wikipedia, its Chinese name, and the birds it's often taken for.

use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;
use rusqlite::Connection;
use serde_json::{Map, Value, json};

use crate::sources::{INATURALIST, WIKIDATA, WIKIMEDIA_COMMONS, WIKIPEDIA_SUMMARY, WIKIPEDIA_ZH};
use crate::support::{common, http};
use crate::support::db::Report;
use crate::support::failure::{Failure, Fields, bad};
use crate::support::html::clean;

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

fn last(url: &str) -> Result<&str, Failure> {
    url.rsplit_once('/').map(|(_, l)| l).ok_or_else(|| bad("last"))
}

/// A photograph on Commons at `width`, with who took it; None when it isn't free to show.
fn photograph(file: &str, width: u32) -> Result<Option<Map<String, Value>>, Failure> {
    let params = [
        ("action", "query".to_string()), ("titles", format!("File:{file}")), ("prop", "imageinfo".into()),
        ("iiprop", "url|size|extmetadata".into()), ("iiurlwidth", width.to_string()), ("format", "json".into()), ("formatversion", "2".into()),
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
        "SELECT ?latin (SAMPLE(?statuses) AS ?status) (SAMPLE(?images) AS ?image) (SAMPLE(?inats) AS ?inat) ?en ?zh WHERE {{\n  VALUES ?bird {{ wd:{key} }} {KNOWN}\n  OPTIONAL {{ ?bird wdt:P141 ?s. ?s rdfs:label ?statuses. FILTER(LANG(?statuses) = \"en\") }}\n  OPTIONAL {{ ?bird wdt:P3151 ?inats }}\n}} GROUP BY ?latin ?en ?zh"
    );
    let rows = ask(&about)?;
    if rows.len() != 1 {
        return Err(bad("one row"));
    }
    let known = &rows[0];
    let k = |name: &str| known.get(name).and_then(Value::as_str).ok_or_else(|| bad(name.to_string()));
    let Some(picture) = photograph(&http::unquote(last(k("image")?)?), 1200)? else { return Ok(None) };
    let summary = http::get(&format!("{}{}", WIKIPEDIA_SUMMARY.url, last(k("en")?)?), &[])?.json()?;
    let mut out = Map::new();
    out.insert("id".into(), json!(key));
    out.insert("inat".into(), json!(known.get("inat")));
    out.insert("source".into(), json!("Wikipedia"));
    out.insert("title".into(), summary.at("title")?.clone());
    out.insert("latin".into(), json!(k("latin")?));
    out.insert("zh".into(), json!(chinese(&http::unquote(last(k("zh")?)?))?));
    out.insert("status".into(), json!(common::capitalize(known.get("status").and_then(Value::as_str).unwrap_or(""))));
    out.insert("text".into(), json!(clean(Some(&first_sentences(summary.at("extract")?.as_str().unwrap_or(""), 500)))));
    out.extend(picture);
    Ok(Some(Value::Object(out)))
}

/// The birds a species is often taken for, by iNaturalist's ids, the most often first: of the
/// times its sightings were given another name (`mixed`), those that stand out: a large
/// share, and common among all its sightings (`seen`).
fn often(mixed: &[(u64, f64)], seen: f64) -> Vec<u64> {
    let all: f64 = mixed.iter().map(|(_, n)| n).sum();
    mixed.iter().filter(|(_, n)| *n >= 20.0 && n / all >= 0.4 && n / seen >= 0.005).map(|(id, _)| *id).collect()
}

/// The birds the one with this iNaturalist id is often taken for, each with its photograph; a
/// distinctive one has none.
fn alike(id: &str) -> Result<Vec<Value>, Failure> {
    let similar = http::get(&format!("{}identifications/similar_species", INATURALIST.url), &[("taxon_id", id.to_string())])?.json()?;
    let mixed: Vec<(u64, f64)> = similar
        .at("results")?
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["taxon"]["id"].as_u64()?, r["count"].as_f64()?)))
        .collect();
    let taxon = http::get(&format!("{}taxa/{id}", INATURALIST.url), &[])?.json()?;
    let seen = taxon.at("results")?.idx(0)?.at("observations_count")?.as_f64().ok_or_else(|| bad("observations_count"))?;
    let ids: Vec<String> = often(&mixed, seen).iter().map(u64::to_string).collect();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let rows = ask(&format!(
        "SELECT ?inat (SAMPLE(?images) AS ?image) (SAMPLE(?ens) AS ?en) (SAMPLE(?zhs) AS ?zh) WHERE {{\n  VALUES ?inat {{ \"{}\" }}\n  ?bird wdt:P3151 ?inat; wdt:P105 wd:Q7432; wdt:P18 ?images.\n  ?ens schema:about ?bird; schema:isPartOf <https://en.wikipedia.org/>.\n  OPTIONAL {{ ?zhs schema:about ?bird; schema:isPartOf <https://zh.wikipedia.org/>. }}\n}} GROUP BY ?inat",
        ids.join("\" \"")
    ))?;
    let mut out = vec![];
    for id in &ids {
        let Some(row) = rows.iter().find(|r| r.get("inat").and_then(Value::as_str) == Some(id)) else { continue };
        let k = |name: &str| row.get(name).and_then(Value::as_str).ok_or_else(|| bad(name.to_string()));
        let Some(mut picture) = photograph(&http::unquote(last(k("image")?)?), 500)? else { continue };
        let title = http::unquote(last(k("en")?)?).replace('_', " ");
        picture.insert("title".into(), json!(title.split(" (").next()));
        picture.insert("url".into(), json!(k("en")?));
        if let Ok(zh) = k("zh") {
            picture.insert("zh".into(), json!(chinese(&http::unquote(last(zh)?))?));
        }
        out.push(Value::Object(picture));
    }
    Ok(out)
}

pub fn bird(conn: &Connection, edition: &str, report: &mut Report) -> Result<Option<Value>> {
    let mut read = |conn: &Connection| -> Result<Option<Value>> {
        let listed: Vec<String> = ask(&format!("SELECT DISTINCT ?bird WHERE {{ {KNOWN} }}"))?
            .iter()
            .map(|r| r.get("bird").and_then(Value::as_str).ok_or_else(|| bad("bird")).and_then(last).map(str::to_string))
            .collect::<Result<_, _>>()?;
        let mut found = first(conn, "bird", &listed, edition, 3, |k| Ok(bird_of(k)?))?;
        report.push(("bird:wiki".into(), if found.is_some() { listed.len() } else { 0 }, found.is_none().then(|| "no open photograph".into())));
        if let Some(id) = found.as_ref().and_then(|b| b["inat"].as_str()).map(str::to_string) {
            match alike(&id) {
                Ok(birds) => {
                    report.push(("bird:alike".into(), 1, None));
                    found.as_mut().unwrap()["alike"] = json!(birds);
                }
                Err(e) => report.push(("bird:alike".into(), 0, Some(caught(e.into())?))),
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_birds_often_taken_for_it_are_alike() {
        let gull = [(1, 603.0), (2, 88.0), (3, 49.0), (4, 147.0)];
        assert_eq!(often(&gull, 16_559.0), [1], "most of the mix-ups");
        let puffin = [(1, 90.0), (2, 12.0)];
        assert!(often(&puffin, 18_232.0).is_empty(), "not one rare among many sightings");
        assert!(often(&[(1, 2.0), (2, 1.0)], 651.0).is_empty(), "nor a couple of slips");
        assert!(often(&[], 0.0).is_empty());
    }
}
