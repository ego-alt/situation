//! The web server: the pages with their data, the data on its own, the country
//! cards, Dispatch, static files asked for by their contents, and /healthz.
//!
//! The templates are rendered by minijinja. Behind the dashboard's nginx the app is
//! mounted at a prefix it's told in X-Forwarded-Prefix.

mod files;
mod issue;
mod label;
mod news;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};
use anyhow::Result;
use axum::Router;
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use minijinja::value::Value as JValue;
use minijinja::{Environment, State as JState};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use crate::support::random::Random;
use crate::{support::db, dispatch, server::page, support::paths, engine::pipeline};
use files::{favicon, static_file, version};
use issue::{dispatch_api, dispatch_edition, dispatch_index, forecast_answer};
use label::{label_answer, label_next, label_page};
use news::{News, STALE_SECS, country_card, dismiss, index, live_jamming, live_now, news, situation, undismiss};

struct App {
    templates: Environment<'static>,
    db: PathBuf,
    started: Instant,
    versions: Mutex<HashMap<PathBuf, (SystemTime, String)>>,
    /// the page as last read, with its ETag, by when it was made
    news: Mutex<Option<News>>,
}

type Shared = Arc<App>;

/// HTML-escape as MarkupSafe does (Flask's templates): & < > " ' and nothing else.
fn markupsafe(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

fn templates() -> Result<Environment<'static>> {
    let mut env = Environment::new();
    env.set_formatter(|out, state, value| {
        if value.is_safe() || !matches!(state.auto_escape(), minijinja::AutoEscape::Html) {
            return minijinja::escape_formatter(out, state, value);
        }
        let mut text = String::new();
        if !(value.is_none() || value.is_undefined()) {
            markupsafe(&value.to_string(), &mut text);
        }
        out.write_str(&text).map_err(minijinja::Error::from)
    });
    let dir = paths::root().join("templates");
    for entry in std::fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "html") {
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            env.add_template_owned(name, std::fs::read_to_string(&path)?)?;
        }
    }
    Ok(env)
}

/// `asset('css/x.css')` in a template: a static file's address under the app's root, with
/// its contents' version so it can be cached for good.
fn add_asset(env: &mut Environment<'static>, app: std::sync::Weak<App>) {
    env.add_function("asset", move |state: &JState, path: String| -> String {
        let root = state.lookup("root").map(|v| v.to_string()).unwrap_or_default();
        let v = app.upgrade().map(|a| version(&a, &paths::static_dir().join(&path))).unwrap_or_default();
        format!("{root}/static/{path}?v={v}")
    });
}

/// Where the app is mounted: nginx strips the prefix and says what it was.
fn script_root(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-prefix")
        .and_then(|v| v.to_str().ok())
        .map(|p| p.trim_end_matches('/').to_string())
        .unwrap_or_default()
}

struct Failure(anyhow::Error);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        eprintln!("error: {:#}", self.0);
        error(StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong on the server.")
    }
}

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(e: E) -> Self {
        Failure(e.into())
    }
}

type Answer = std::result::Result<Response, Failure>;

/// Work on the database (and the pipeline) off the async threads, with that thread's connection.
async fn query<T: Send + 'static>(app: &App, f: impl FnOnce(&rusqlite::Connection) -> Result<T> + Send + 'static) -> Result<T> {
    let path = app.db.clone();
    tokio::task::spawn_blocking(move || db::with(&path, f)).await?
}

fn error(status: StatusCode, why: impl serde::Serialize) -> Response {
    (status, axum::Json(json!({"error": why}))).into_response()
}


fn etag(body: &str) -> String {
    format!("\"{}\"", hex::encode(Sha1::digest(body.as_bytes())))
}

/// Whether the browser has this version already: If-None-Match compared weakly, since nginx
/// marks the tag weak (W/"...") when it gzips the answer on the way out.
fn has(headers: &HeaderMap, tag: &str) -> bool {
    let asked = headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).unwrap_or("");
    asked.split(',').map(str::trim).any(|t| t == "*" || t.trim_start_matches("W/") == tag)
}

fn html(text: String) -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], text).into_response()
}

fn user(headers: &HeaderMap) -> String {
    std::env::var("AUTH_PROXY_HEADER")
        .ok()
        .and_then(|h| headers.get(h.as_str()).and_then(|v| v.to_str().ok()).map(str::to_string))
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| "local".into())
}

async fn healthz(State(app): State<Shared>) -> Answer {
    let last = query(&app, pipeline::last_fetch_ok).await?;
    let at = page::iso(last);
    let ran_an_hour = app.started.elapsed().as_secs() as i64 > STALE_SECS;
    if ran_an_hour && last.is_none_or(|l| (db::now_utc() - l).num_seconds() > STALE_SECS) {
        return Ok((
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(json!({"ok": false, "error": "no feed has answered for over an hour", "last_fetch": at})),
        )
            .into_response());
    }
    Ok(axum::Json(json!({"ok": true, "last_fetch": at})).into_response())
}

/// Fetch now instead of waiting for the next round.
async fn sync(State(app): State<Shared>) -> Answer {
    let status = query(&app, crate::server::job::sync_now).await?;
    Ok(axum::Json(json!({"status": status})).into_response())
}

fn router(app: Shared) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/situation", get(situation))
        .route("/api/country/{iso}", get(country_card))
        .route("/api/live", get(live_now))
        .route("/api/live/jamming", get(live_jamming))
        .route("/api/dismiss/{id}", post(dismiss).delete(undismiss))
        .route("/api/sync", post(sync))
        .route("/dispatch", get(dispatch_index))
        .route("/dispatch/", get(dispatch_index))
        .route("/dispatch/{edition}", get(dispatch_edition))
        .route("/api/dispatch", get(dispatch_api))
        .route("/api/forecast/{edition}", post(forecast_answer))
        .route("/label", get(label_page))
        .route("/api/label", get(label_next).post(label_answer))
        .route("/favicon.ico", get(favicon))
        .route("/healthz", get(healthz))
        .route("/static/{*file}", get(static_file))
        .layer(axum::middleware::from_fn(through_the_proxy))
        .with_state(app)
}

/// INTERNAL_AUTH_SECRET, when set: what nginx sends as X-Internal-Auth with who you are.
static INTERNAL_AUTH: std::sync::LazyLock<Option<String>> =

    std::sync::LazyLock::new(|| std::env::var("INTERNAL_AUTH_SECRET").ok().filter(|s| !s.is_empty()));

/// Only requests that came through nginx, once the stack has a secret: another container on
/// the network can't sync, answer or label as you. /healthz stays open for the container's check.
async fn through_the_proxy(req: Request, next: axum::middleware::Next) -> Response {
    if req.uri().path() == "/healthz" || proxied(req.headers(), INTERNAL_AUTH.as_deref()) {
        next.run(req).await
    } else {
        error(StatusCode::UNAUTHORIZED, "not through the home stack")
    }
}

fn proxied(headers: &HeaderMap, secret: Option<&str>) -> bool {
    let Some(secret) = secret else { return true };
    let sent = headers.get("x-internal-auth").map(|v| v.as_bytes()).unwrap_or_default();
    // compared in full whatever matches, so the time taken says nothing about the secret
    sent.len() == secret.len() && sent.iter().zip(secret.as_bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0
}

pub fn serve(port: u16) -> Result<()> {
    let db_path = paths::instance().join("situation.db");
    std::fs::create_dir_all(paths::instance())?;
    let app = Arc::new_cyclic(|weak: &std::sync::Weak<App>| {
        let mut templates = templates().expect("templates");
        add_asset(&mut templates, weak.clone());
        App { templates, db: db_path, started: Instant::now(), versions: Mutex::new(HashMap::new()), news: Mutex::new(None) }
    });
    db::open(&app.db)?; // the schema, for a new database
    std::thread::spawn(crate::geo::warm); // in the background: the server answers meanwhile
    if std::env::var("FETCH_LOOP").map_or(true, |v| v == "1") {
        crate::server::job::start(app.db.clone());
        crate::ingest::live::start();
    }
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
        eprintln!("situation listening on :{port} ({})", paths::instance().display());
        axum::serve(listener, router(app)).await?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_nginx_weakened_still_matches() {
        let asked = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert(header::IF_NONE_MATCH, v.parse().unwrap());
            h
        };
        assert!(has(&asked("\"ab\""), "\"ab\""));
        assert!(has(&asked("W/\"ab\""), "\"ab\""));
        assert!(has(&asked("\"x\", W/\"ab\""), "\"ab\""));
        assert!(!has(&asked("W/\"abc\""), "\"ab\""));
        assert!(!has(&HeaderMap::new(), "\"ab\""));
    }

    #[test]
    fn only_the_proxy_once_there_is_a_secret() {
        let sent = |v: &str| {
            let mut h = HeaderMap::new();
            h.insert("x-internal-auth", v.parse().unwrap());
            h
        };
        assert!(proxied(&HeaderMap::new(), None));
        assert!(proxied(&sent("s3cret"), Some("s3cret")));
        for wrong in ["", "s3cre", "s3cret!", "S3CRET"] {
            assert!(!proxied(&sent(wrong), Some("s3cret")));
        }
        assert!(!proxied(&HeaderMap::new(), Some("s3cret")));
    }
}
