//! The print: a work from the Cleveland Museum of Art's open-access collection, a print or
//! drawing in landscape, with its description and its credit.

use std::sync::LazyLock;

use anyhow::Result;
use regex::Regex;
use rusqlite::Connection;
use serde_json::{Value, json};

use crate::sources::CLEVELAND_ART;
use crate::support::{common, http};
use crate::support::db::Report;
use crate::support::failure::{Failure, Fields, bad, int, s, truthy};
use crate::support::html::clean;

use super::{caught, first};

/// Seconds to wait for the collection's list, which the museum can take a minute to make up.
const PATIENCE: u64 = 180;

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
    Ok(ratio != 0.0 && (s(a, "description")).chars().count() >= 250 && (0.5..=2.0).contains(&ratio))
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
        "id": a.at("accession_number")?, "source": CLEVELAND_ART.name, "title": clean(a.at("title")?.as_str()),
        "maker": clean(Some(maker)), "date": a.get("creation_date").filter(|v| truthy(v)).cloned().unwrap_or(json!("")),
        "technique": clean(a.get("technique").and_then(Value::as_str)), "text": paragraphs(&parts),
        "url": a.at("url")?, "figure": a.at("images")?.at("web")?.at("url")?,
        "ratio": common::round(shape(a)?.unwrap_or(0.0), 3),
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
            let listed = http::get_with(CLEVELAND_ART.url, &params, PATIENCE)?.json()?;
            for a in listed.at("data")?.as_array().ok_or_else(|| bad("data"))? {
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
            let record = http::get(&format!("{}{k}", CLEVELAND_ART.url), &[])?.json()?;
            let record = record.at("data")?;
            let print = if worth(record)? { Some(print_of(record)?) } else { None };
            Ok(print.filter(|p| http::exists(s(p, "figure"))))
        })?;
        report.push(("print:cma".into(), if found.is_some() { sheets.len() } else { 0 }, found.is_none().then(|| "nothing to show".into())));
        Ok(found)
    };
    match read(conn) {
        Ok(f) => Ok(f),
        Err(e) => {
            report.push(("print:cma".into(), 0, Some(caught(e)?)));
            Ok(None)
        }
    }
}
