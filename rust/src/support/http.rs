//! How Situation asks for everything it reads: one user agent, a timeout, and a Failure
//! (support/failure.rs) for no answer, an error status or a body that isn't what was asked for.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use reqwest::Url;
use serde_json::Value;

pub use crate::support::failure::Failure;

pub const USER_AGENT: &str = "situation/0.1 (personal news filter; home stack)";
pub const TIMEOUT: u64 = 20;

pub struct Response {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn ok(&self) -> bool {
        self.status < 400
    }
    fn checked(self) -> Result<Response, Failure> {
        if self.ok() { Ok(self) } else { Err(Failure::Status(self.status)) }
    }
    /// The body as text: in the charset its type names, else Latin-1 for text/* (as HTTP/1.1 had it).
    pub fn text(&self) -> String {
        let ctype = self.content_type.as_deref().unwrap_or("").to_lowercase();
        let charset = ctype.split(';').filter_map(|p| p.trim().strip_prefix("charset=")).next().map(|c| c.trim_matches(['"', '\'']).to_string());
        let label = charset.or_else(|| ctype.starts_with("text/").then(|| "iso-8859-1".to_string()));
        match label.and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes())) {
            // Latin-1 named is Latin-1, where the WHATWG label means windows-1252
            Some(e) if e == encoding_rs::WINDOWS_1252 && self.latin1_named() => self.body.iter().map(|&b| b as char).collect(),
            Some(e) => e.decode_without_bom_handling(&self.body).0.into_owned(),
            None => String::from_utf8_lossy(&self.body).into_owned(),
        }
    }
    fn latin1_named(&self) -> bool {
        let ctype = self.content_type.as_deref().unwrap_or("").to_lowercase();
        !ctype.contains("windows-1252") && !ctype.contains("cp1252")
    }
    /// The body as JSON.
    pub fn json(&self) -> Result<Value, Failure> {
        let body = self.body.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&self.body);
        serde_json::from_slice(body).map_err(|e| Failure::BadData(format!("not JSON: {e}")))
    }
}

/// %XX escapes decoded, as UTF-8 (a bad sequence replaced).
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

/// The address with its parameters added to its query.
pub fn url_with(url: &str, params: &[(&str, String)]) -> Result<Url, Failure> {
    let mut u = Url::parse(url).map_err(|e| Failure::BadData(format!("not an address ({e}): {url}")))?;
    if !params.is_empty() {
        let mut q = u.query_pairs_mut();
        for (k, v) in params {
            q.append_pair(k, v);
        }
    }
    Ok(u)
}

/// A root that Debian bookworm's certificates (the Pi's, the container's) predate, in
/// Mozilla's store since 2023: Georgia Tech's outage service (ingest/live/) is signed under it.
/// Added to the roots the system has; sha256 C3:2F:FD:9F:...:A1:43.
static SSL_COM_ECC_2022: LazyLock<reqwest::Certificate> = LazyLock::new(|| {
    reqwest::Certificate::from_pem(include_bytes!("../../certs/ssl-com-tls-ecc-root-ca-2022.pem")).expect("the SSL.com root")
});

fn client(timeout: u64, follow: bool) -> reqwest::blocking::Client {
    // ring, not aws-lc: no C toolchain or cmake to build it for the Pi
    let _ = rustls::crypto::ring::default_provider().install_default();
    reqwest::blocking::Client::builder()
        .user_agent(USER_AGENT)
        .add_root_certificate(SSL_COM_ECC_2022.clone())
        .timeout(Duration::from_secs(timeout))
        .redirect(if follow { reqwest::redirect::Policy::limited(30) } else { reqwest::redirect::Policy::none() })
        .build()
        .expect("an HTTP client")
}

static CLIENTS: LazyLock<std::sync::Mutex<HashMap<(u64, bool), reqwest::blocking::Client>>> = LazyLock::new(Default::default);

fn pooled(timeout: u64, follow: bool) -> reqwest::blocking::Client {
    CLIENTS.lock().unwrap().entry((timeout, follow)).or_insert_with(|| client(timeout, follow)).clone()
}

fn send(method: &str, url: &Url, timeout: u64) -> Result<Response, Failure> {
    let follow = method == "GET";
    let c = pooled(timeout, follow);
    let req = if method == "HEAD" { c.head(url.clone()) } else { c.get(url.clone()) };
    received(req.send().map_err(classify)?)
}

fn received(resp: reqwest::blocking::Response) -> Result<Response, Failure> {
    let status = resp.status().as_u16();
    let content_type = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_string);
    let body = resp.bytes().map_err(classify)?.to_vec();
    Ok(Response { status, content_type, body })
}

/// A JSON body posted, with these headers; an error status is a Failure.
pub fn post(url: &str, headers: &[(&str, &str)], body: &Value, timeout: u64) -> Result<Response, Failure> {
    let mut req = pooled(timeout, false).post(url_with(url, &[])?).header(reqwest::header::CONTENT_TYPE, "application/json").body(body.to_string());
    for (name, value) in headers {
        req = req.header(*name, *value);
    }
    received(req.send().map_err(classify)?)?.checked()
}

fn classify(e: reqwest::Error) -> Failure {
    if e.is_timeout() { Failure::Timeout } else { Failure::Unreachable(e.to_string()) }
}

/// What a source answers; an error status is a Failure.
pub fn get_with(url: &str, params: &[(&str, String)], timeout: u64) -> Result<Response, Failure> {
    send("GET", &url_with(url, params)?, timeout)?.checked()
}

pub fn get(url: &str, params: &[(&str, String)]) -> Result<Response, Failure> {
    get_with(url, params, TIMEOUT)
}

/// Whether there's something at an address: a HEAD request answered without an error status.
pub fn exists(url: &str) -> bool {
    url_with(url, &[]).ok().and_then(|u| send("HEAD", &u, TIMEOUT).ok()).is_some_and(|r| r.status < 400)
}

/// An address's path: after the scheme and host, before any query or fragment, without the
/// last segment's ";params" (the news model's url tokens are cut from it).
pub fn url_path(url: &str) -> &str {
    let mut rest = url;
    // the scheme: letters, digits, + - . before a ':'
    if let Some(i) = rest.find(':') {
        let scheme = &rest[..i];
        if !scheme.is_empty()
            && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            rest = &rest[i + 1..];
        }
    }
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        rest = &after[end..];
    }
    if let Some(i) = rest.find('#') {
        rest = &rest[..i];
    }
    if let Some(i) = rest.find('?') {
        rest = &rest[..i];
    }
    let from = rest.rfind('/').unwrap_or(0);
    if let Some(i) = rest[from..].find(';') {
        rest = &rest[..from + i];
    }
    rest
}

/// A JSON body posted to the home stack's dashboard, as one of its apps (`DASHBOARD_URL`, with
/// the stack's shared secret). None when the stack has no secret to send.
pub fn dashboard(path: &str, body: &Value, timeout: u64) -> Option<Result<Response, Failure>> {
    let secret = std::env::var("INTERNAL_AUTH_SECRET").ok().filter(|s| !s.is_empty())?;
    let root = std::env::var("DASHBOARD_URL").unwrap_or_else(|_| "http://dashboard:8000".into());
    Some(post(&format!("{}{path}", root.trim_end_matches('/')), &[("x-internal-auth", &secret)], body, timeout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_path() {
        assert_eq!(url_path("https://www.bbc.co.uk/news/articles/x?at=1#y"), "/news/articles/x");
        assert_eq!(url_path("https://example.com"), "");
        assert_eq!(url_path("https://e.com/a;b/c;d?q"), "/a;b/c");
    }

    #[test]
    fn addresses_and_escapes() {
        let u = url_with("https://x.org/a%20b?q=1", &[("t", "2026-11-29T00:00:00+00:00".into())]).unwrap();
        assert_eq!(u.as_str(), "https://x.org/a%20b?q=1&t=2026-11-29T00%3A00%3A00%2B00%3A00");
        assert_eq!(unquote(u.path()), "/a b");
        assert_eq!(unquote("%E4%B8%AD%zz%"), "中%zz%");
        assert!(url_with("x.org", &[]).is_err());
    }
}
