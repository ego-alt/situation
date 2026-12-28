//! Reading a feed: RSS 2.0, RSS 1.0 (RDF) or Atom, the parts feedparser gives Situation.
//!
//! A small reader of its own, so its rules can be feedparser's exactly where Situation leans
//! on them: a missing description is the item's content:encoded or media:description; a
//! missing link is its guid unless that's marked not a permalink; an atom:link to the page
//! (rel alternate, or none) wins over <link>; pubDate and Atom's <published> are when it came
//! out and dc:date and <updated> when it was revised, each standing in for the other where one
//! is missing as feedparser's do; a summary drops what its <script> and <style> hold. Dates
//! are read as feedparser's are, whole seconds in UTC. A feed it can't read has no items, as
//! with feedparser (which never raises over one).

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveTime, TimeZone, Utc};

use crate::engine::model::Time;

#[derive(Debug, Default, Clone)]
pub struct Entry {
    pub title: Option<String>,
    pub link: Option<String>,
    pub summary: Option<String>,
    /// when it came out, or else when it was revised (feedparser's published_parsed, with its fallback)
    pub published: Option<Time>,
    /// when it was revised, or else when it came out (updated_parsed)
    pub updated: Option<Time>,
    /// the <source> it names (Google News: the outlet)
    pub source: Option<String>,
}

// ---------- the XML ----------

enum Tok<'a> {
    Open { name: &'a str, attrs: Vec<(&'a str, String)>, empty: bool },
    Close(&'a str),
    Text(String),
}

/// Character and the five XML entity references; any other (an HTML one in a loose feed) is
/// left as it is, for the page's own unescaping to read.
pub fn xml_unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.as_bytes()[..rest.len().min(12)].iter().position(|&b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let ch = match name {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32),
            n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn tokens(doc: &str) -> Vec<Tok<'_>> {
    let mut out = vec![];
    let mut rest = doc;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            out.push(Tok::Text(xml_unescape(rest)));
            break;
        };
        if lt > 0 {
            out.push(Tok::Text(xml_unescape(&rest[..lt])));
        }
        rest = &rest[lt..];
        if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let end = r.find("]]>").unwrap_or(r.len());
            out.push(Tok::Text(r[..end].to_string()));
            rest = r.get(end + 3..).unwrap_or("");
        } else if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |e| &r[e + 3..]);
        } else if rest.starts_with("<?") || rest.starts_with("<!") {
            rest = rest.find('>').map_or("", |e| &rest[e + 1..]);
        } else if let Some(r) = rest.strip_prefix("</") {
            let end = r.find('>').unwrap_or(r.len());
            out.push(Tok::Close(r[..end].trim()));
            rest = r.get(end + 1..).unwrap_or("");
        } else {
            // a tag: up to the '>' outside quotes
            let b = rest.as_bytes();
            let mut i = 1;
            let mut quote = 0u8;
            while i < b.len() {
                match b[i] {
                    q @ (b'"' | b'\'') if quote == 0 => quote = q,
                    q if q == quote => quote = 0,
                    b'>' if quote == 0 => break,
                    _ => {}
                }
                i += 1;
            }
            let inner = &rest[1..i.min(rest.len())];
            let empty = inner.ends_with('/');
            let inner = inner.trim_end_matches('/');
            let name_end = inner.find(|c: char| c.is_whitespace()).unwrap_or(inner.len());
            out.push(Tok::Open { name: &inner[..name_end], attrs: attributes(&inner[name_end..]), empty });
            rest = rest.get(i + 1..).unwrap_or("");
        }
    }
    out
}

fn attributes(s: &str) -> Vec<(&str, String)> {
    let mut out = vec![];
    let mut rest = s.trim_start();
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
        let Some(end) = after[1..].find(q) else { break };
        out.push((name, xml_unescape(&after[1..1 + end])));
        rest = after[end + 2..].trim_start();
    }
    out
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn prefix(name: &str) -> &str {
    name.rsplit_once(':').map_or("", |(p, _)| p)
}

/// Drop what a <script> or <style> holds (feedparser's sanitiser does, for HTML).
fn sanitise(html: &str) -> String {
    let mut out = html.to_string();
    for tag in ["script", "style"] {
        loop {
            let lower = out.to_lowercase();
            let Some(start) = lower.find(&format!("<{tag}")) else { break };
            let end = lower[start..].find(&format!("</{tag}")).map(|e| start + e);
            let Some(end) = end else {
                out.truncate(start);
                break;
            };
            let close = lower[end..].find('>').map_or(out.len(), |c| end + c + 1);
            out.replace_range(start..close, "");
        }
    }
    out
}

// ---------- the feed ----------

#[derive(Default)]
struct Raw {
    title: Option<String>,
    link: Option<String>,
    alternate: Option<String>,
    guid: Option<(String, bool)>,
    description: Option<String>,
    content: Option<String>,
    media: Option<String>,
    published: Option<String>,
    updated: Option<String>,
    source: Option<String>,
}

/// The articles on one of HK01's zone pages, each once: its sponsored ones and its 01論壇
/// opinion pieces left out.
pub fn parse_hk01(bytes: &[u8]) -> Vec<Entry> {
    let Ok(page) = serde_json::from_slice::<serde_json::Value>(bytes) else { return vec![] };
    let sections = page["sections"].as_array().into_iter().flatten();
    let mut seen = std::collections::HashSet::new();
    let mut entries = vec![];
    for d in sections.flat_map(|s| s["items"].as_array().into_iter().flatten()).map(|i| &i["data"]) {
        let text = |k: &str| d[k].as_str().map(str::to_string);
        if d["isSponsored"].as_bool() == Some(true) || d["mainCategory"].as_str() == Some("01論壇") {
            continue;
        }
        let Some(link) = text("canonicalUrl").filter(|l| seen.insert(l.clone())) else { continue };
        let at = |k: &str| d[k].as_i64().and_then(|s| DateTime::from_timestamp(s, 0));
        let (published, revised) = (at("publishTime"), at("lastModifyTime"));
        entries.push(Entry {
            title: text("title"),
            link: Some(link),
            summary: text("description"),
            published: published.or(revised),
            updated: revised.or(published),
            source: None,
        });
    }
    entries
}

pub fn parse(bytes: &[u8]) -> Vec<Entry> {
    let text = decode(bytes);
    let toks = tokens(&text);
    let mut entries = vec![];
    let mut i = 0;
    while i < toks.len() {
        if let Tok::Open { name, empty: false, .. } = &toks[i]
            && matches!(local(name), "item" | "entry")
        {
            let (raw, next) = item(&toks, i + 1, name);
            entries.push(finish(raw));
            i = next;
            continue;
        }
        i += 1;
    }
    entries
}

/// An item's children, up to its close; returns where it ended.
fn item(toks: &[Tok], mut i: usize, item_name: &str) -> (Raw, usize) {
    let mut raw = Raw::default();
    let mut depth = 0;
    while i < toks.len() {
        match &toks[i] {
            Tok::Close(n) if depth == 0 && *n == item_name => return (raw, i + 1),
            Tok::Close(_) => depth -= 1,
            Tok::Open { name, attrs, empty } => {
                let (l, p) = (local(name), prefix(name));
                let attr = |k: &str| attrs.iter().find(|(a, _)| local(a) == k).map(|(_, v)| v.clone());
                if l == "link" && (p == "atom" || attr("href").is_some()) {
                    let rel = attr("rel").unwrap_or_else(|| "alternate".into());
                    if rel == "alternate" {
                        raw.alternate = attr("href");
                    }
                    if !*empty {
                        let (_, next) = text_of(toks, i + 1);
                        i = next;
                        continue;
                    }
                } else if *empty {
                } else {
                    let (text, next) = text_of(toks, i + 1);
                    let deep = depth > 0;
                    match (p, l) {
                        (_, "title") if !deep => raw.title = Some(text),
                        ("", "link") if !deep => raw.link = Some(text),
                        (_, "guid") if !deep => raw.guid = Some((text, attr("isPermaLink").is_none_or(|v| v != "false"))),
                        ("", "description") | (_, "summary") if !deep => raw.description = Some(text),
                        ("content", "encoded") | ("", "content") if !deep => raw.content = Some(text),
                        ("media", "description") => raw.media = raw.media.or(Some(text)),
                        ("", "pubDate") | (_, "published") | ("dcterms", "issued") if !deep => raw.published = Some(text),
                        ("dc", "date") | (_, "updated") | ("dcterms", "modified") if !deep => raw.updated = Some(text),
                        (_, "source") if !deep => raw.source = Some(text),
                        _ => {
                            depth += 1;
                            i += 1;
                            continue;
                        }
                    }
                    i = next;
                    continue;
                }
            }
            Tok::Text(_) => {}
        }
        i += 1;
    }
    (raw, i)
}

/// The text inside an element, up to its close.
fn text_of(toks: &[Tok], mut i: usize) -> (String, usize) {
    let mut out = String::new();
    let mut depth = 0;
    while i < toks.len() {
        match &toks[i] {
            Tok::Text(t) => out.push_str(t),
            Tok::Open { empty: false, .. } => depth += 1,
            Tok::Close(_) if depth == 0 => return (out, i + 1),
            Tok::Close(_) => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    (out, i)
}

fn finish(raw: Raw) -> Entry {
    let link = raw
        .alternate
        .or(raw.link.map(|l| l.trim().to_string()))
        .or(raw.guid.filter(|(_, perma)| *perma).map(|(g, _)| g.trim().to_string()));
    let summary = raw.description.or(raw.content).or(raw.media).map(|s| sanitise(&s));
    let published = raw.published.as_deref().and_then(date);
    let updated = raw.updated.as_deref().and_then(date);
    Entry {
        title: raw.title,
        link,
        summary,
        published: published.or(updated),
        updated: updated.or(published),
        source: raw.source.map(|s| s.trim().to_string()),
    }
}

/// The document's text, in the encoding its XML declaration names (UTF-8 by default).
fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]).to_lowercase();
    let named = head.split("encoding=").nth(1).and_then(|r| r.get(1..)).and_then(|r| r.split(['"', '\'']).next()).map(str::to_string);
    match named.and_then(|n| encoding_rs::Encoding::for_label(n.as_bytes())) {
        Some(e) if e != encoding_rs::UTF_8 => e.decode_without_bom_handling(bytes).0.into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

// ---------- dates ----------

fn zone(name: &str) -> Option<i32> {
    let hours = match name.to_ascii_uppercase().as_str() {
        "GMT" | "UT" | "UTC" | "Z" => 0,
        "EST" => -5,
        "EDT" => -4,
        "CST" => -6,
        "CDT" => -5,
        "MST" => -7,
        "MDT" => -6,
        "PST" => -8,
        "PDT" => -7,
        "BST" => 1,
        "CET" => 1,
        "CEST" => 2,
        "HKT" => 8,
        "JST" => 9,
        _ => {
            let (sign, digits) = match name.as_bytes().first() {
                Some(b'+') => (1, &name[1..]),
                Some(b'-') => (-1, &name[1..]),
                _ => return None,
            };
            let digits: String = digits.chars().filter(char::is_ascii_digit).collect();
            let (h, m) = match digits.len() {
                4 => (digits[..2].parse::<i32>().ok()?, digits[2..].parse::<i32>().ok()?),
                2 | 1 => (digits.parse().ok()?, 0),
                _ => return None,
            };
            return Some(sign * (h * 3600 + m * 60));
        }
    };
    Some(hours * 3600)
}

fn month(name: &str) -> Option<u32> {
    let m = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let n = name.get(..3)?.to_ascii_lowercase();
    m.iter().position(|x| *x == n).map(|i| i as u32 + 1)
}

fn at(date: NaiveDate, time: NaiveTime, offset: i32) -> Option<Time> {
    let tz = FixedOffset::east_opt(offset)?;
    tz.from_local_datetime(&date.and_time(time)).single().map(|d| d.with_timezone(&Utc))
}

fn clock(s: &str) -> Option<NaiveTime> {
    let parts: Vec<&str> = s.split(':').collect();
    let h = parts.first()?.parse().ok()?;
    let m = parts.get(1).map_or(Some(0), |m| m.parse().ok())?;
    let sec = parts.get(2).map_or(Some(0), |x| x.split('.').next().unwrap_or("0").parse().ok())?;
    NaiveTime::from_hms_opt(h, m, sec)
}

/// RFC 822 ("Sun, 9 Nov 2026 7:05 EST") or W3C/ISO 8601 ("2026-11-29T08:34:00+08:00"), in
/// whole seconds, UTC; a time with no zone is UTC.
pub fn date(s: &str) -> Option<Time> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(d) = DateTime::parse_from_rfc2822(s) {
        return Some(d.with_timezone(&Utc)); // RFC 822 has no fractions of a second
    }
    rfc822(s).or_else(|| iso(s))
}

fn rfc822(s: &str) -> Option<Time> {
    let mut words: Vec<&str> = s.split([' ', ',']).filter(|w| !w.is_empty()).collect();
    if words.first().is_some_and(|w| w.chars().all(char::is_alphabetic) && month(w).is_none()) {
        words.remove(0);
    }
    if words.len() < 4 {
        return None;
    }
    let (day, mon) = match (words[0].parse::<u32>(), month(words[1])) {
        (Ok(d), Some(m)) => (d, m),
        _ => (words[1].parse().ok()?, month(words[0])?),
    };
    let mut year: i32 = words[2].parse().ok()?;
    if year < 100 {
        year += if year < 90 { 2000 } else { 1900 };
    }
    let time = clock(words[3])?;
    let offset = words.get(4).map_or(Some(0), |z| zone(z))?;
    at(NaiveDate::from_ymd_opt(year, mon, day)?, time, offset)
}

fn iso(s: &str) -> Option<Time> {
    let s = s.replace(' ', "T");
    let (date_part, rest) = s.split_once('T').unwrap_or((&s, ""));
    let d = NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok().or_else(|| NaiveDate::parse_from_str(date_part, "%Y%m%d").ok())?;
    if rest.is_empty() {
        return at(d, NaiveTime::MIN, 0);
    }
    let zone_at = rest.find(['Z', 'z', '+', '-']).unwrap_or(rest.len());
    let time = clock(&rest[..zone_at])?;
    let z = &rest[zone_at..];
    let offset = if z.is_empty() { 0 } else { zone(z)? };
    at(d, time, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hk01_pages_give_each_article_once_without_ads_or_opinion() {
        let item = |id: u32, category: &str, sponsored: bool| {
            serde_json::json!({"data": {"title": format!("t{id}"), "canonicalUrl": format!("https://www.hk01.com/a/{id}"),
                "description": "d", "publishTime": 1_798_000_000 + id, "lastModifyTime": 1_798_000_100,
                "mainCategory": category, "isSponsored": sponsored}})
        };
        let page = serde_json::json!({"sections": [
            {"items": [item(1, "社會新聞", false), item(2, "01論壇", false), item(3, "社會新聞", true)]},
            {"items": [item(1, "社會新聞", false), item(4, "突發", false)]},
        ]});
        let entries = parse_hk01(page.to_string().as_bytes());
        let titles: Vec<_> = entries.iter().map(|e| e.title.clone().unwrap()).collect();
        assert_eq!(titles, ["t1", "t4"]);
        assert_eq!(entries[0].published.unwrap().timestamp(), 1_798_000_001);
        assert_eq!(entries[0].updated.unwrap().timestamp(), 1_798_000_100);
        assert!(parse_hk01(b"not json").is_empty());
    }

    fn d(s: &str) -> String {
        date(s).map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default()
    }

    #[test]
    fn dates_as_feedparser_reads_them() {
        assert_eq!(d("Sun, 9 Nov 2026 7:05 EST"), "2026-11-09 12:05:00");
        assert_eq!(d("Sat, 28 Nov 2026 17:31:17 -0500"), "2026-11-28 22:31:17");
        assert_eq!(d("Sun, 29 Nov 2026 07:19:21 GMT"), "2026-11-29 07:19:21");
        assert_eq!(d("2026-11-29T08:34:00.5+08:00"), "2026-11-29 00:34:00");
        assert_eq!(d("2026-11-29T08:34:00Z"), "2026-11-29 08:34:00");
        assert_eq!(d("2026-11-29 08:34"), "2026-11-29 08:34:00");
    }

    #[test]
    fn items_as_feedparser_gives_them() {
        let x = br#"<?xml version="1.0"?><rss version="2.0" xmlns:content="c" xmlns:media="m" xmlns:atom="a" xmlns:dc="d"><channel><title>t</title>
<item><title>Only content</title><link>https://a/1</link><content:encoded><![CDATA[<p>Body <b>here</b></p>]]></content:encoded></item>
<item><title>Media desc</title><link>https://a/2</link><media:description>Media text</media:description></item>
<item><title>Guid only</title><guid isPermaLink="true">https://a/3</guid></item>
<item><title>Guid notperma</title><guid isPermaLink="false">https://a/4</guid></item>
<item><title>Atom link</title><link>https://a/5</link><atom:link rel="alternate" href="https://b/5"/></item>
<item><title>Script</title><link>https://a/6</link><description>&lt;script&gt;evil()&lt;/script&gt;Text &amp;amp; more&lt;style&gt;p{}&lt;/style&gt;</description></item>
<item><title>Both</title><link>https://a/7</link><description>Desc</description><content:encoded>Content</content:encoded><dc:date>2026-11-29T08:34:00.5+08:00</dc:date></item>
<item><title>Src</title><link>https://a/8</link><source url="https://r">Reuters</source></item>
</channel></rss>"#;
        let e = parse(x);
        assert_eq!(e.len(), 8);
        assert_eq!(e[0].summary.as_deref(), Some("<p>Body <b>here</b></p>"));
        assert_eq!(e[1].summary.as_deref(), Some("Media text"));
        assert_eq!(e[2].link.as_deref(), Some("https://a/3"));
        assert_eq!(e[3].link, None);
        assert_eq!(e[4].link.as_deref(), Some("https://b/5"));
        assert_eq!(e[5].summary.as_deref(), Some("Text &amp; more"));
        assert_eq!(e[6].summary.as_deref(), Some("Desc"));
        assert!(e[6].published.is_some() && e[6].updated.is_some());
        assert_eq!(e[7].source.as_deref(), Some("Reuters"));
    }
}
