//! Papers: what the journals made more of, for Dispatch's front page. Read once a
//! day from Europe PMC (and Nature's own pages and Crossref) as an issue is made up; each
//! runs once, the longest out first.
//!
//! A paper's row is written as the Python app's session would leave it, column by column:
//! `free` is the JSON 'null' once it's been looked for and none found, SQL NULL before.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use anyhow::Result;
use chrono::{Duration, NaiveDate};
use fancy_regex::Regex as Fancy;
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::db::{self, t};
use crate::http;
use crate::pyjson::{Failure, Py, fail, s};
use crate::journals::{self, FIELDS, JOURNALS, Journal, LEFT_OUT};
use crate::model::Time;
use crate::news::unescape;
use crate::sources::clean;

const EUROPE_PMC: &str = "https://www.ebi.ac.uk/europepmc/webservices/rest/search";
const CROSSREF: &str = "https://api.crossref.org/works/";
const MOST: usize = 3;
const SPREAD: usize = 3;
const NOT_RESEARCH: [&str; 9] = ["Review", "News", "Editorial", "Letter", "Published Erratum", "Retraction of Publication",
                                 "Retracted Publication", "Expression of Concern", "Comment"];

fn window() -> Duration {
    Duration::days(21)
}
fn keep() -> Duration {
    window() + Duration::days(7)
}
fn earlier() -> Duration {
    Duration::days(7)
}
fn recent() -> Duration {
    Duration::days(180)
}

// ---------- text ----------

static TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static FIELD_RES: LazyLock<Vec<Fancy>> = LazyLock::new(|| FIELDS.iter().map(|(_, p)| Fancy::new(&format!("(?i){p}")).unwrap()).collect());
static LEFT_OUT_RE: LazyLock<Fancy> = LazyLock::new(|| Fancy::new(&format!("(?i){LEFT_OUT}")).unwrap());

fn plain(text: &str) -> String {
    TAGS.replace_all(&unescape(text), "").into_owned()
}

/// One of the words in its title, or two different ones in its abstract.
fn about(words: &Fancy, title: &str, abstract_: &str) -> bool {
    if words.is_match(&plain(title)).unwrap_or(false) {
        return true;
    }
    let found: HashSet<String> = words.find_iter(&plain(abstract_)).filter_map(|m| m.ok()).map(|m| m.as_str().to_lowercase()).collect();
    found.len() >= 2
}

fn belongs(j: &Journal, title: &str, abstract_: &str) -> bool {
    if about(&LEFT_OUT_RE, title, abstract_) {
        return false;
    }
    j.scope != "words" || FIELD_RES.iter().any(|w| about(w, title, abstract_))
}

// ---------- what Europe PMC says ----------

fn europe_pmc(issn: &str, since: NaiveDate, until: NaiveDate) -> Result<Vec<Value>, Failure> {
    let query = format!("ISSN:\"{issn}\" AND FIRST_IDATE:[{} TO {}]", db::date(since), db::date(until));
    let mut out = vec![];
    let mut cursor = "*".to_string();
    loop {
        let params = [("query", query.clone()), ("format", "json".into()), ("resultType", "core".into()),
                      ("pageSize", "1000".into()), ("cursorMark", cursor.clone())];
        let page = http::get(EUROPE_PMC, &params)?.json()?;
        let results = page.get("resultList").and_then(|r| r.get("result")).and_then(Value::as_array).cloned().unwrap_or_default();
        let empty = results.is_empty();
        out.extend(results);
        let next = page.get("nextCursorMark").and_then(Value::as_str).unwrap_or("").to_string();
        if next.is_empty() || next == cursor || empty {
            return Ok(out);
        }
        cursor = next;
    }
}

fn types(record: &Value) -> HashSet<String> {
    record.get("pubTypeList").and_then(|t| t.get("pubType")).and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

fn kind_of(record: &Value, j: &Journal) -> &'static str {
    let types = types(record);
    if types.contains("Comment") {
        return "commentary";
    }
    if types.contains("News") {
        return "news";
    }
    if NOT_RESEARCH.iter().any(|n| types.contains(*n)) {
        return "other";
    }
    if types.contains("research-article") || crate::py::len(s(record, "abstractText")) >= 400 {
        return "research";
    }
    let titled = COMMENTARY_TITLES.iter().find(|(k, _)| *k == j.key).is_some_and(|(_, r)| r.is_match(s(record, "title")));
    if titled { "commentary" } else { "other" }
}

/// Each journal's form for a commentary's title, where it has one (anchored, as re.match is).
static COMMENTARY_TITLES: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    JOURNALS
        .iter()
        .filter(|j| !j.commentary_title.is_empty())
        .map(|j| (j.key, Regex::new(&format!("^(?:{})", j.commentary_title)).unwrap()))
        .collect()
});

static LINK_DOI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"doi:\s*(10\.\S+?)\.?\n?\z").unwrap());

/// The DOIs in a record's PubMed links of one kind ("Comment on", "Preprint in"…).
fn links(record: &Value, kind: &str) -> Vec<String> {
    let mut out = vec![];
    let list = record.get("commentCorrectionList").and_then(|c| c.get("commentCorrection")).and_then(Value::as_array);
    for c in list.into_iter().flatten() {
        if c.get("type").and_then(Value::as_str) != Some(kind) {
            continue;
        }
        if let Some(m) = LINK_DOI.captures(s(c, "reference")) {
            out.push(m[1].to_lowercase());
        } else if s(c, "source") == "PPR" && !s(c, "id").is_empty() {
            out.push(format!("PPR:{}", s(c, "id")));
        }
    }
    out
}

fn free_copy(record: &Value) -> Value {
    if !s(record, "pmcid").is_empty() {
        return json!({"url": format!("https://pmc.ncbi.nlm.nih.gov/articles/{}/", s(record, "pmcid")), "label": "PubMed Central"});
    }
    if s(record, "isOpenAccess") == "Y" {
        return json!({"url": format!("https://doi.org/{}", s(record, "doi")), "label": "Open access"});
    }
    let mut refs = links(record, "Update of");
    refs.extend(links(record, "Preprint in"));
    if let Some(r) = refs.first() {
        return match r.strip_prefix("PPR:") {
            Some(id) => json!({"url": format!("https://europepmc.org/article/PPR/{id}"), "label": "Preprint"}),
            None => json!({"url": format!("https://doi.org/{r}"), "label": "Preprint"}),
        };
    }
    Value::Null
}

fn surnames(record: &Value) -> Vec<String> {
    let authors = record.get("authorList").and_then(|a| a.get("author")).and_then(Value::as_array).cloned().unwrap_or_default();
    authors
        .iter()
        .map(|a| [s(a, "lastName"), s(a, "collectiveName")].into_iter().find(|x| !x.is_empty()).unwrap_or(s(a, "fullName")).to_string())
        .take(200)
        .collect()
}

fn date_of(text: &str) -> Option<NaiveDate> {
    let head: String = text.chars().take(10).collect();
    NaiveDate::parse_from_str(&head, "%Y-%m-%d").ok()
}

static DAY_GIVEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d{4} \w{3} \d").unwrap());

fn published_on(record: &Value) -> Option<NaiveDate> {
    if let Some(d) = date_of(s(record, "electronicPublicationDate")) {
        return Some(d);
    }
    let first = date_of(s(record, "firstPublicationDate"));
    let printed = record.get("journalInfo").map_or("", |j| s(j, "dateOfPublication"));
    let month_only = !DAY_GIVEN.is_match(printed);
    if let Some(f) = first
        && chrono::Datelike::day(&f) == 1
        && month_only
    {
        return date_of(s(record, "dateOfCreation")).or(first);
    }
    first
}

// ---------- the publishers' own pages ----------

static META: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<meta\s+(?:name|property)="([^"]+)"\s+content="([^"]*)""#).unwrap());

fn page_meta(url: &str) -> Result<HashMap<String, String>, Failure> {
    let text = http::get(url, &[])?.text();
    let mut meta = HashMap::new();
    for m in META.captures_iter(&text) {
        meta.entry(m[1].to_string()).or_insert_with(|| unescape(&m[2]));
    }
    Ok(meta)
}

static ARTICLE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/articles/([\w.-]+)\n?\z").unwrap());

fn subject_dois(feed_url: &str) -> Result<HashSet<String>, Failure> {
    let body = http::get(feed_url, &[])?.body;
    Ok(crate::feed::parse(&body)
        .iter()
        .filter_map(|e| ARTICLE.captures(e.link.as_deref().unwrap_or("")).map(|m| format!("10.1038/{}", &m[1]).to_lowercase()))
        .collect())
}

static COVER_DOI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"href="https://doi\.org/(10\.[^"]+)""#).unwrap());
static COVER_IMG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<img\s+src="([^"]+)"[^>]*data-test="issue-cover-image""#).unwrap());

fn cover_story(page_url: &str) -> Result<Option<(String, Option<String>)>, Failure> {
    let text = http::get(page_url, &[])?.text();
    let Some(i) = text.find("data-test=\"issue-description\"") else { return Ok(None) };
    let span: String = text[i..].chars().take(6000).collect();
    let img = COVER_IMG.captures(&text).map(|m| m[1].to_string());
    Ok(COVER_DOI.captures(&span).map(|m| (m[1].to_lowercase(), img)))
}

fn references(doi: &str) -> Result<Vec<String>, Failure> {
    let v = http::get(&format!("{CROSSREF}{doi}"), &[])?.json()?;
    let refs = v.at("message")?.get("reference").and_then(Value::as_array).cloned().unwrap_or_default();
    Ok(refs.iter().filter_map(|r| r.get("DOI").and_then(Value::as_str).filter(|d| !d.is_empty()).map(str::to_lowercase)).collect())
}

static PII: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^S\w{16}$").unwrap());
static FIGURE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Fig|fig|MediaObjects").unwrap());

fn figure_for(doi: &str) -> Result<Option<String>, Failure> {
    if doi.starts_with("10.1016/") {
        let v = http::get(&format!("{CROSSREF}{doi}"), &[])?.json()?;
        let ids = v.at("message")?.get("alternative-id").and_then(Value::as_array).cloned().unwrap_or_default();
        let pii = ids.iter().filter_map(Value::as_str).find(|i| PII.is_match(i));
        if let Some(pii) = pii {
            for n in ["ga1", "gr1"] {
                let u = format!("https://ars.els-cdn.com/content/image/1-s2.0-{pii}-{n}.jpg");
                if http::head(&u)?.ok() {
                    return Ok(Some(u));
                }
            }
        }
        return Ok(None);
    }
    let image = match page_meta(&format!("https://doi.org/{doi}")) {
        Ok(meta) => meta.get("og:image").cloned().unwrap_or_default(),
        Err(e) if e.name == "HTTPError" => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok((image.starts_with("https://") && FIGURE.is_match(&image)).then_some(image))
}

// ---------- the table ----------

#[derive(Clone, Debug, Default)]
struct Paper {
    doi: String,
    journal: String,
    kind: String,
    title: String,
    authors: Option<String>,
    abstract_: Option<String>,
    published: Option<NaiveDate>,
    url: Option<String>,
    figure: Option<String>,
    free: Option<String>,
    on: Option<String>,
    cover: Option<String>,
    ran: Option<String>,
    enriched: Option<String>,
    new: bool,
}

const COLUMNS: &str = "papers.doi, papers.journal, papers.kind, papers.title, papers.authors, papers.abstract, papers.published, \
    papers.url, papers.figure, papers.free, papers.\"on\", papers.cover, papers.ran, papers.fetched, papers.enriched";

fn row(r: &rusqlite::Row) -> rusqlite::Result<Paper> {
    Ok(Paper {
        doi: r.get(0)?,
        journal: r.get(1)?,
        kind: r.get(2)?,
        title: r.get(3)?,
        authors: r.get(4)?,
        abstract_: r.get(5)?,
        published: r.get::<_, Option<String>>(6)?.and_then(|d| NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok()),
        url: r.get(7)?,
        figure: r.get(8)?,
        free: r.get(9)?,
        on: r.get(10)?,
        cover: r.get(11)?,
        ran: r.get(12)?,
        enriched: r.get(14)?,
        new: false,
    })
}

fn query(conn: &Connection, sql_where: &str, p: impl rusqlite::Params) -> Result<Vec<Paper>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS}  FROM papers  {sql_where}"))?;
    Ok(stmt.query_map(p, row)?.collect::<rusqlite::Result<_>>()?)
}

fn get(conn: &Connection, doi: &str) -> Result<Option<Paper>> {
    Ok(conn.query_row(&format!("SELECT {COLUMNS} FROM papers WHERE doi = ?"), [doi], row).optional()?)
}

fn save(conn: &Connection, p: &mut Paper) -> Result<()> {
    if p.new {
        conn.execute(
            "INSERT INTO papers (doi, journal, kind, title, authors, abstract, published, url, figure, free, \"on\", cover, fetched, enriched, ran) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![p.doi, p.journal, p.kind, p.title, p.authors, p.abstract_, p.published.map(db::date), p.url, p.figure, p.free,
                    p.on, p.cover, t(db::now_utc()), p.enriched, p.ran],
        )?;
        p.new = false;
    } else {
        conn.execute(
            "UPDATE papers SET journal = ?, kind = ?, title = ?, authors = ?, abstract = ?, published = ?, url = ?, figure = ?, free = ?, \
             \"on\" = ?, cover = ?, enriched = ?, ran = ? WHERE doi = ?",
            params![p.journal, p.kind, p.title, p.authors, p.abstract_, p.published.map(db::date), p.url, p.figure, p.free, p.on,
                    p.cover, p.enriched, p.ran, p.doi],
        )?;
    }
    Ok(())
}

/// Save what Europe PMC says about a research paper or commentary (papers._store).
fn store(conn: &Connection, j: &Journal, r: &Value, kind: &str, known: Option<Paper>) -> Result<Paper> {
    let doi = r.at("doi")?.as_str().unwrap_or("").to_lowercase();
    let mut p = match known {
        Some(p) => p,
        None => get(conn, &doi)?.unwrap_or(Paper { doi: doi.clone(), journal: j.key.into(), kind: kind.into(), new: true, ..Default::default() }),
    };
    if p.kind == "other" {
        return Ok(p);
    }
    p.title = clean(r.get("title").and_then(Value::as_str)).trim_end_matches('.').to_string();
    p.published = published_on(r);
    p.authors = Some(db::json_text(&json!(surnames(r))));
    p.url = Some(format!("https://doi.org/{doi}"));
    let abstract_ = clean(r.get("abstractText").and_then(Value::as_str));
    if !abstract_.is_empty() {
        p.abstract_ = Some(abstract_);
    }
    if kind == "research" {
        p.free = Some(db::json_text(&free_copy(r)));
    } else if p.on.is_none() {
        p.on = links(r, "Comment on").into_iter().next();
    }
    save(conn, &mut p)?;
    Ok(p)
}

/// Store a journal's papers in scope and its commentaries; returns how many papers.
fn read(conn: &Connection, j: &Journal, since: NaiveDate, until: NaiveDate) -> Result<usize> {
    let mut known: HashMap<String, Paper> =
        query(conn, "WHERE papers.journal = ?", [j.key])?.into_iter().map(|p| (p.doi.clone(), p)).collect();
    let mut in_subject = HashSet::new();
    for f in j.subject_feeds {
        in_subject.extend(subject_dois(f)?);
    }
    let mut count = 0;
    for r in europe_pmc(j.issn, since, until)? {
        let doi = s(&r, "doi").to_lowercase();
        let published = published_on(&r);
        if doi.is_empty() || published.is_none() {
            continue;
        }
        let mut kind = kind_of(&r, j);
        let title = clean(r.get("title").and_then(Value::as_str));
        let abstract_ = clean(r.get("abstractText").and_then(Value::as_str));
        match kind {
            "research" => {
                if j.scope == "subject" && !in_subject.contains(&doi) && !known.contains_key(&doi) {
                    continue;
                }
                if !belongs(j, &title, &abstract_) {
                    continue;
                }
                count += 1;
            }
            "news" => {
                if j.commentary_page_type.is_empty() || known.contains_key(&doi) || !in_subject.contains(&doi) {
                    continue;
                }
                let page_type = page_meta(&format!("https://doi.org/{doi}"))?.get("dc.type").cloned();
                kind = if page_type.as_deref() == Some(j.commentary_page_type) { "commentary" } else { "other" };
                if kind == "other" {
                    let mut p = Paper { doi: doi.clone(), journal: j.key.into(), kind: "other".into(), title, published, new: true, ..Default::default() };
                    save(conn, &mut p)?;
                    known.insert(doi, p);
                    continue;
                }
            }
            "commentary" => {}
            _ => continue,
        }
        let p = store(conn, j, &r, kind, known.remove(&doi))?;
        known.insert(doi, p);
    }
    Ok(count)
}

/// The errors papers.fetch's journals and enrichment step over (requests', ValueError, KeyError).
fn stepped_over(e: &anyhow::Error) -> bool {
    http::is_request(e) || e.downcast_ref::<Failure>().is_some_and(|f| matches!(f.name, "ValueError" | "KeyError"))
}

/// Read every journal for the last WINDOW and forget what's older than KEEP.
pub fn fetch(conn: &Connection, now: Time) -> Result<()> {
    let (since, until) = ((now - window()).date_naive(), now.date_naive());
    let mut report = vec![];
    for j in JOURNALS {
        // A journal's site that times out once at midnight usually answers a moment later:
        // one more try, so an issue isn't short of it for one slow answer.
        let slow = |e: &anyhow::Error| e.downcast_ref::<Failure>().is_some_and(|f| f.name.ends_with("Timeout"));
        match read(conn, j, since, until).or_else(|e| if slow(&e) { read(conn, j, since, until) } else { Err(e) }) {
            Ok(n) => report.push((format!("papers:{}", j.key), n, None)),
            Err(e) if stepped_over(&e) => report.push((format!("papers:{}", j.key), 0, Some(http::name_of(&e).to_string()))),
            Err(e) => return Err(e),
        }
    }
    db::record(conn, &report, now)?;
    link_commentaries(conn, since)?;
    covers(conn)?;
    enrich(conn, now, 60)?;
    prune(conn, now - keep())?;
    Ok(())
}

fn link_commentaries(conn: &Connection, since: NaiveDate) -> Result<()> {
    let mut stmt = conn.prepare("SELECT papers.journal, papers.doi FROM papers WHERE papers.kind = ?")?;
    let research: HashSet<(String, String)> =
        stmt.query_map(["research"], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    for mut c in query(conn, "WHERE papers.kind = ? AND papers.published >= ?", params!["commentary", db::date(since)])? {
        if c.on.as_ref().is_some_and(|on| research.contains(&(c.journal.clone(), on.clone()))) {
            continue;
        }
        match subject(conn, &c) {
            Ok(found) => {
                if found.is_some() {
                    c.on = found;
                }
                save(conn, &mut c)?;
            }
            Err(e) if stepped_over(&e) => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// The paper a commentary is on, stored if it wasn't (papers._subject).
fn subject(conn: &Connection, c: &Paper) -> Result<Option<String>> {
    let Some(j) = journals::by_key(&c.journal) else { return Err(fail("KeyError", c.journal.clone()).into()) };
    let cited = match &c.on {
        Some(on) => vec![on.clone()],
        None => references(&c.doi)?,
    };
    if cited.is_empty() {
        return Ok(None);
    }
    let dois = cited.iter().map(|d| format!("DOI:\"{d}\"")).collect::<Vec<_>>().join(" OR ");
    let params = [("query", format!("ISSN:\"{}\" AND ({dois})", j.issn)), ("format", "json".into()), ("resultType", "core".into()),
                  ("pageSize", cited.len().to_string())];
    let found = http::get(EUROPE_PMC, &params)?.json()?;
    let mut out: indexmap::IndexMap<String, Value> = indexmap::IndexMap::new();
    for r in found.get("resultList").and_then(|l| l.get("result")).and_then(Value::as_array).cloned().unwrap_or_default() {
        if kind_of(&r, j) == "research" && published_on(&r).is_some() {
            out.insert(r.at("doi")?.as_str().unwrap_or("").to_lowercase(), r);
        }
    }
    if c.on.is_none() {
        let at = c.published;
        out.retain(|_, r| at.is_some_and(|a| a - published_on(r).unwrap() <= recent()));
    }
    let doi = crate::py::max_by(out.iter(), |(_, r)| published_on(r)).map(|(d, _)| d.clone());
    let Some(doi) = doi else { return Ok(None) };
    if !belongs(j, s(&out[&doi], "title"), s(&out[&doi], "abstractText")) {
        return Ok(None);
    }
    store(conn, j, &out[&doi], "research", None)?;
    Ok(Some(doi))
}

fn covers(conn: &Connection) -> Result<()> {
    for j in JOURNALS.iter().filter(|j| !j.cover_page.is_empty()) {
        let Ok(found) = cover_story(j.cover_page) else { continue };
        let Some((doi, image)) = found else { continue };
        if let Some(mut p) = get(conn, &doi)?
            && p.kind == "research"
        {
            p.cover = Some(image.filter(|i| !i.is_empty()).unwrap_or_else(|| "yes".into()));
            save(conn, &mut p)?;
        }
    }
    Ok(())
}

/// Look once for the figure of each paper that will run, and the summary of a commentary
/// Europe PMC has none for.
fn enrich(conn: &Connection, now: Time, limit: i64) -> Result<()> {
    let new = query(
        conn,
        "WHERE (papers.kind = ? AND (papers.cover IS NOT NULL OR papers.doi IN (SELECT papers.\"on\"  FROM papers  WHERE papers.kind = ? AND papers.\"on\" IS NOT NULL)) OR papers.kind = ?) AND papers.enriched IS NULL  LIMIT ? OFFSET ?",
        params!["research", "commentary", "commentary", limit, 0],
    )?;
    for mut p in new {
        let mut step = || -> Result<()> {
            if p.kind == "research" {
                p.figure = figure_for(&p.doi)?;
            } else if p.abstract_.as_deref().is_none_or(str::is_empty) {
                let j = journals::by_key(&p.journal).ok_or_else(|| fail("KeyError", p.journal.clone()))?;
                if !j.commentary_page_type.is_empty() {
                    let meta = page_meta(p.url.as_deref().unwrap_or("None"))?;
                    p.abstract_ = Some(clean(meta.get("description").map(String::as_str)));
                }
            }
            Ok(())
        };
        match step() {
            Ok(()) => {}
            Err(e) if stepped_over(&e) => continue,
            Err(e) => return Err(e),
        }
        p.enriched = Some(t(now));
        save(conn, &mut p)?;
    }
    Ok(())
}

fn prune(conn: &Connection, cutoff: Time) -> Result<()> {
    conn.execute(
        "DELETE FROM papers WHERE papers.fetched < ? AND (papers.doi NOT IN (SELECT papers.\"on\" FROM papers WHERE papers.\"on\" IS NOT NULL AND papers.fetched >= ?))",
        params![t(cutoff), t(cutoff)],
    )?;
    Ok(())
}

/// Whether a journal has answered since `when`.
pub fn read_since(conn: &Connection, when: Time) -> Result<bool> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM source_status WHERE source_status.\"key\" LIKE ? AND source_status.last_ok >= ?",
        params!["papers:%", t(when)],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

// ---------- for the issue ----------

static LARGE_SPRINGER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(https://media\.springernature\.com/)(m685|w440)/").unwrap());
static LARGE_ELS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(ars\.els-cdn\.com/.*-(?:ga|gr)\d+)\.jpg\n?\z").unwrap());

fn large(image: Option<&str>) -> Value {
    let Some(image) = image.filter(|i| !i.is_empty()) else { return Value::Null };
    let image = LARGE_SPRINGER.replace(image, "${1}lw1200/");
    json!(LARGE_ELS.replace(&image, "${1}_lrg.jpg"))
}

fn rank(p: &Paper) -> i64 {
    journals::by_key(&p.journal).map_or(0, |j| j.rank)
}

fn story(p: &Paper, notes: &[Paper], day: NaiveDate) -> Value {
    let j = journals::by_key(&p.journal);
    let cover = p.cover.as_deref().is_some_and(|c| !c.is_empty());
    let json_of = |t: &Option<String>| t.as_deref().and_then(|x| serde_json::from_str::<Value>(x).ok()).unwrap_or(Value::Null);
    let authors = json_of(&p.authors);
    json!({
        "id": p.doi, "source": j.map_or("", |j| j.name), "title": p.title, "url": p.url,
        "published": p.published.map(db::date), "authors": if authors.is_null() { json!([]) } else { authors },
        "abstract": p.abstract_.clone().unwrap_or_default(), "figure": p.figure, "figure_large": large(p.figure.as_deref()),
        "free": json_of(&p.free), "cover": cover,
        "cover_image": p.cover.as_deref().filter(|c| c.starts_with("https://")),
        "earlier": p.published.is_some_and(|d| d < day - earlier()),
        "commentary": notes.iter().map(|n| json!({
            "title": n.title, "url": n.url, "label": journals::by_key(&n.journal).map_or("", |j| j.commentary), "summary": n.abstract_,
        })).collect::<Vec<_>>(),
    })
}

/// The papers for the issue out on `day`, in the front page's order, each marked as run.
pub fn take(conn: &Connection, edition: &str, day: NaiveDate) -> Result<Value> {
    let mut notes: indexmap::IndexMap<String, Vec<Paper>> = indexmap::IndexMap::new();
    for n in query(conn, "WHERE papers.kind = ? AND papers.\"on\" IS NOT NULL", ["commentary"])? {
        notes.entry(n.on.clone().unwrap()).or_default().push(n);
    }
    let on: Vec<String> = notes.keys().cloned().collect();
    let marks = if on.is_empty() { "SELECT 1 FROM (SELECT 1) WHERE 1!=1".to_string() } else { vec!["?"; on.len()].join(", ") };
    let mut args: Vec<String> = vec!["research".into()];
    args.extend(on);
    let mut waiting = query(
        conn,
        &format!("WHERE papers.kind = ? AND papers.ran IS NULL AND (papers.cover IS NOT NULL OR papers.doi IN ({marks}))"),
        rusqlite::params_from_iter(args),
    )?;
    let no_cover = |p: &Paper| p.cover.as_deref().is_none_or(str::is_empty);
    waiting.sort_by(|a, b| (no_cover(a), a.published, rank(a), &a.title).cmp(&(no_cover(b), b.published, rank(b), &b.title)));
    let n = MOST.min(waiting.len().div_ceil(SPREAD));
    let mut taken: Vec<Paper> = waiting.into_iter().take(n).collect();
    for p in &mut taken {
        p.ran = Some(edition.to_string());
        save(conn, p)?;
    }
    taken.sort_by_key(|p| (no_cover(p), rank(p)));
    let stories: Vec<Value> = taken.iter().map(|p| story(p, notes.get(&p.doi).map_or(&[][..], Vec::as_slice), day)).collect();
    // the front page's order: a cover story leads, else the longest read; the rest as they came
    let lead = crate::py::max_by(0..stories.len(), |&i| (stories[i]["cover"].as_bool().unwrap_or(false), crate::py::len(s(&stories[i], "abstract"))));
    Ok(match lead {
        Some(l) => {
            let mut out = vec![stories[l].clone()];
            out.extend(stories.iter().enumerate().filter(|(i, _)| *i != l).map(|(_, s)| s.clone()));
            json!(out)
        }
        None => json!([]),
    })
}
