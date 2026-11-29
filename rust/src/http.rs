//! How Situation asks for everything it reads (sources.get): one user agent, a timeout, an
//! error for an error status. Live, or from a tape that parity/live.py recorded
//! (SITUATION_TAPE=<folder>): each request is named there as `key` names it.
//!
//! Errors carry the name the Python app gives them (requests' exception classes, KeyError
//! and the like), since that's what it writes into source_status.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use reqwest::Url;
use serde_json::Value;

pub const USER_AGENT: &str = "situation/0.1 (personal news filter; home stack)";
pub const TIMEOUT: u64 = 20;

/// A failure, by the name the Python app would give it, and the status for an HTTP error.
#[derive(Debug, Clone)]
pub struct Failure {
    pub name: &'static str,
    pub status: Option<u16>,
    pub detail: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} {}", self.name, self.detail)
    }
}
impl std::error::Error for Failure {}

pub fn fail(name: &'static str, detail: impl Into<String>) -> Failure {
    Failure { name, status: None, detail: detail.into() }
}

/// The Python name of an error: a Failure's, else a ValueError.
pub fn name_of(e: &anyhow::Error) -> &'static str {
    e.downcast_ref::<Failure>().map_or("ValueError", |f| f.name)
}

/// Whether an error is a request failing (requests.RequestException), not the data being off.
pub fn is_request(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Failure>().is_some_and(|f| {
        matches!(f.name, "HTTPError" | "ConnectionError" | "ConnectTimeout" | "ReadTimeout" | "Timeout" | "SSLError"
            | "TooManyRedirects" | "ChunkedEncodingError" | "ContentDecodingError" | "RequestException" | "JSONDecodeError"
            | "MissingSchema" | "InvalidURL" | "InvalidSchema")
    })
}

pub struct Response {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn ok(&self) -> bool {
        self.status < 400
    }
    /// The body as requests' `.text` reads it: the charset the type names, else Latin-1 for text/*.
    pub fn text(&self) -> String {
        let ctype = self.content_type.as_deref().unwrap_or("").to_lowercase();
        let charset = ctype.split(';').filter_map(|p| p.trim().strip_prefix("charset=")).next().map(|c| c.trim_matches(['"', '\'']).to_string());
        let label = charset.or_else(|| ctype.starts_with("text/").then(|| "iso-8859-1".to_string()));
        match label.and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes())) {
            // requests decodes Latin-1 as Latin-1, where the WHATWG label means windows-1252
            Some(e) if e == encoding_rs::WINDOWS_1252 && self.latin1_named() => self.body.iter().map(|&b| b as char).collect(),
            Some(e) => e.decode_without_bom_handling(&self.body).0.into_owned(),
            None => String::from_utf8_lossy(&self.body).into_owned(),
        }
    }
    fn latin1_named(&self) -> bool {
        let ctype = self.content_type.as_deref().unwrap_or("").to_lowercase();
        !ctype.contains("windows-1252") && !ctype.contains("cp1252")
    }
    /// The body as JSON (requests' `.json()`), or a JSONDecodeError.
    pub fn json(&self) -> Result<Value, Failure> {
        let body = self.body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&self.body);
        serde_json::from_slice(body).map_err(|e| fail("JSONDecodeError", e.to_string()))
    }
}

/// A request's name on the tape (parity/live.py's key): its method, its address decoded,
/// its parameters sorted.
pub fn key(method: &str, url: &Url) -> String {
    let mut pairs: Vec<String> = url.query_pairs().map(|(k, v)| format!("{k}={v}")).collect();
    pairs.sort();
    let path = unquote(url.path());
    let host = url.host_str().unwrap_or("").to_lowercase();
    let netloc = match url.port() {
        Some(p) => format!("{host}:{p}"),
        None => host,
    };
    format!("{method} {}://{netloc}{path}?{}", url.scheme(), pairs.join("&"))
}

/// urllib's unquote: %XX escapes decoded, as UTF-8 (a bad sequence replaced).
pub fn unquote(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The address with its parameters, as requests puts them on.
pub fn url_with(url: &str, params: &[(&str, String)]) -> Result<Url, Failure> {
    let mut u = Url::parse(url).map_err(|e| fail(if url.contains("://") { "InvalidURL" } else { "MissingSchema" }, e.to_string()))?;
    if !params.is_empty() {
        let mut q = u.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
    }
    Ok(u)
}

struct Tape {
    folder: std::path::PathBuf,
    index: HashMap<String, Value>,
}

static TAPE: LazyLock<Option<Tape>> = LazyLock::new(|| {
    let folder = std::path::PathBuf::from(std::env::var_os("SITUATION_TAPE")?);
    let index = serde_json::from_str(&std::fs::read_to_string(folder.join("index.json")).ok()?).ok()?;
    Some(Tape { folder, index })
});

fn from_tape(tape: &Tape, k: &str) -> Result<Response, Failure> {
    let Some(entry) = tape.index.get(k) else { return Err(fail("ConnectionError", format!("not on the tape: {k}"))) };
    if let Some(err) = entry["error"].as_str() {
        let name: &'static str = Box::leak(err.to_string().into_boxed_str());
        return Err(fail(name, "recorded"));
    }
    let body = std::fs::read(tape.folder.join(entry["file"].as_str().unwrap_or(""))).map_err(|e| fail("ConnectionError", e.to_string()))?;
    Ok(Response { status: entry["status"].as_u64().unwrap_or(200) as u16, content_type: entry["type"].as_str().map(str::to_string), body })
}

fn client(timeout: u64, follow: bool) -> reqwest::blocking::Client {
    // ring, not aws-lc: no C toolchain or cmake to build it for the Pi
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(timeout))
        .redirect(if follow { reqwest::redirect::Policy::limited(30) } else { reqwest::redirect::Policy::none() })
        .build()
        .expect("an HTTP client")
}

static CLIENTS: LazyLock<std::sync::Mutex<HashMap<(u64, bool), reqwest::blocking::Client>>> = LazyLock::new(Default::default);

fn send(method: &str, url: &Url, timeout: u64) -> Result<Response, Failure> {
    if let Some(tape) = TAPE.as_ref() {
        return from_tape(tape, &key(method, url));
    }
    let follow = method == "GET";
    let c = CLIENTS.lock().unwrap().entry((timeout, follow)).or_insert_with(|| client(timeout, follow)).clone();
    let req = if method == "HEAD" { c.head(url.clone()) } else { c.get(url.clone()) };
    let resp = req.send().map_err(classify)?;
    let status = resp.status().as_u16();
    let content_type = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_string);
    let body = resp.bytes().map_err(classify)?.to_vec();
    Ok(Response { status, content_type, body })
}

fn classify(e: reqwest::Error) -> Failure {
    let name = if e.is_timeout() {
        if e.is_connect() { "ConnectTimeout" } else { "ReadTimeout" }
    } else if e.is_redirect() {
        "TooManyRedirects"
    } else if e.is_body() || e.is_decode() {
        "ChunkedEncodingError"
    } else {
        "ConnectionError"
    };
    fail(name, e.to_string())
}

/// What a source answers (sources.get): an HTTPError for an error status.
pub fn get_with(url: &str, params: &[(&str, String)], timeout: u64) -> Result<Response, Failure> {
    let u = url_with(url, params)?;
    let resp = send("GET", &u, timeout)?;
    if resp.status >= 400 {
        return Err(Failure { name: "HTTPError", status: Some(resp.status), detail: format!("{} for {u}", resp.status) });
    }
    Ok(resp)
}

pub fn get(url: &str, params: &[(&str, String)]) -> Result<Response, Failure> {
    get_with(url, params, TIMEOUT)
}

/// A HEAD request as requests.head makes it: redirects not followed, no error for a status.
pub fn head(url: &str) -> Result<Response, Failure> {
    send("HEAD", &url_with(url, &[])?, TIMEOUT)
}

/// Python-style lookups on JSON that fail as Python's would.
pub trait Py {
    fn at(&self, k: &str) -> Result<&Value, Failure>;
    fn idx(&self, i: usize) -> Result<&Value, Failure>;
}

impl Py for Value {
    fn at(&self, k: &str) -> Result<&Value, Failure> {
        match self {
            Value::Object(o) => o.get(k).ok_or_else(|| fail("KeyError", k.to_string())),
            _ => Err(fail("TypeError", format!("not a dict: [{k}]"))),
        }
    }
    fn idx(&self, i: usize) -> Result<&Value, Failure> {
        match self {
            Value::Array(a) => a.get(i).ok_or_else(|| fail("IndexError", i.to_string())),
            Value::Object(_) => Err(fail("KeyError", i.to_string())),
            _ => Err(fail("TypeError", format!("not a list: [{i}]"))),
        }
    }
}

/// Python's truthiness, for `x or y` on JSON.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `d.get(k) or ""` as a str.
pub fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_as_the_recorder_makes_them() {
        let u = url_with("https://news.google.com/rss/search?q=when:1d+site:apnews.com&hl=en-US", &[]).unwrap();
        assert_eq!(key("GET", &u), "GET https://news.google.com/rss/search?hl=en-US&q=when:1d site:apnews.com");
        let u = url_with("https://x.org/a%20b", &[("t", "2026-11-29T00:00:00+00:00".into())]).unwrap();
        assert_eq!(key("GET", &u), "GET https://x.org/a b?t=2026-11-29T00:00:00+00:00");
    }
}
