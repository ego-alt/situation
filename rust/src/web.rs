//! The web server: the pages with their data, the data on its own, the country
//! cards, Dispatch, static files asked for by their contents, and /healthz.
//!
//! The templates are the Python app's, rendered by minijinja. Behind the dashboard's nginx
//! the app is mounted at a prefix it's told in X-Forwarded-Prefix, as ProxyFix reads it.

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
use minijinja::value::{Kwargs, Value as JValue};
use minijinja::{Environment, State as JState};
use rusqlite::OptionalExtension;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use crate::random::Random;
use crate::{db, dispatch, page, paths, pipeline};

const KEEP_STATIC: u64 = 365 * 24 * 3600;
const STALE_SECS: i64 = 3600;

struct App {
    templates: Environment<'static>,
    db: PathBuf,
    started: Instant,
    versions: Mutex<HashMap<PathBuf, (SystemTime, String)>>,
    /// the page as last read, with its ETag, by when it was made
    news: Mutex<Option<News>>,
}

#[derive(Clone)]
struct News {
    made: String,
    body: Arc<str>,
    etag: Arc<str>,
}

/// The page's data and its ETag: read and hashed again only when it's been made again.
fn news(app: &App, c: &rusqlite::Connection) -> Result<News> {
    let made: Option<String> = c.query_row("SELECT made FROM pages WHERE id = 1", [], |r| r.get(0)).optional()?;
    if let (Some(m), Some(n)) = (&made, app.news.lock().unwrap().as_ref())
        && *m == n.made
    {
        return Ok(n.clone());
    }
    let body = page::published(c, db::now_utc())?;
    let made = c.query_row("SELECT made FROM pages WHERE id = 1", [], |r| r.get(0))?;
    let fresh = News { made, etag: etag(&body).into(), body: body.into() };
    *app.news.lock().unwrap() = Some(fresh.clone());
    Ok(fresh)
}

type Shared = Arc<App>;

/// A static file's version: its contents' hash, short (as app.version).
fn version(app: &App, file: &std::path::Path) -> String {
    let mtime = std::fs::metadata(file).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let mut cache = app.versions.lock().unwrap();
    if let Some((m, v)) = cache.get(file)
        && *m == mtime
    {
        return v.clone();
    }
    let v = std::fs::read(file).map(|bytes| hex::encode(Sha1::digest(&bytes))[..10].to_string()).unwrap_or_default();
    cache.insert(file.to_path_buf(), (mtime, v.clone()));
    v
}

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
        if value.is_none() || value.is_undefined() {
            text.push_str(if value.is_none() { "None" } else { "" });
        } else {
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

fn add_url_for(env: &mut Environment<'static>, app: std::sync::Weak<App>) {
    env.add_function("url_for", move |state: &JState, endpoint: String, kwargs: Kwargs| -> Result<String, minijinja::Error> {
        let root = state.lookup("request").and_then(|r| r.get_attr("script_root").ok()).map(|v| v.to_string()).unwrap_or_default();
        let url = match endpoint.as_str() {
            "static" => {
                let filename: String = kwargs.get("filename")?;
                let v = app.upgrade().map(|a| version(&a, &paths::static_dir().join(&filename))).unwrap_or_default();
                format!("{root}/static/{filename}?v={v}")
            }
            "index" => format!("{root}/"),
            "dispatch_page" => format!("{root}/dispatch"),
            "label_page" => format!("{root}/label"),
            other => return Err(minijinja::Error::new(minijinja::ErrorKind::UndefinedError, format!("no endpoint {other}"))),
        };
        kwargs.assert_all_used()?;
        Ok(url)
    });
}

fn script_root(headers: &HeaderMap) -> String {
    headers
        .get("x-forwarded-prefix")
        .and_then(|v| v.to_str().ok())
        .map(|p| p.trim_end_matches('/').to_string())
        .unwrap_or_default()
}

fn request_ctx(headers: &HeaderMap, view_args: Value, query: &str) -> JValue {
    JValue::from(minijinja::value::Serde(json!({"script_root": script_root(headers), "view_args": view_args, "query_string": query})))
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

/// The woodcut's coast, put in Dispatch's page so it's drawn as the page loads.
static COAST: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| std::fs::read_to_string(paths::root().join("data/woodcut.json")).unwrap_or_default());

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

async fn index(State(app): State<Shared>, headers: HeaderMap, req: Request) -> Answer {
    let a = app.clone();
    let who = user(&headers);
    let (news, dismissed) = query(&app, move |c| Ok((news(&a, c)?, crate::dismissed::recent(c, &who, db::now_utc())?))).await?;
    let tag = news.etag.to_string();
    let safe = news.body.replace('<', "\\u003c");
    let asked = req.uri().query().unwrap_or("").to_string();
    let text = app.templates.get_template("index.html")?.render(minijinja::context! {
        news => JValue::from_safe_string(safe),
        etag => tag,
        dismissed => dismissed,
        request => request_ctx(&headers, json!({}), &asked),
    })?;
    Ok(html(text))
}

async fn situation(State(app): State<Shared>, headers: HeaderMap) -> Answer {
    let a = app.clone();
    let news = query(&app, move |c| news(&a, c)).await?;
    let tag = news.etag.to_string();
    if has(&headers, &tag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, tag), (header::CACHE_CONTROL, "no-cache".into())]).into_response());
    }
    Ok(([(header::CONTENT_TYPE, "application/json".to_string()), (header::ETAG, tag), (header::CACHE_CONTROL, "no-cache".into())], news.body.to_string())
        .into_response())
}

/// Hide a headline from the reader: the story as the published page shows it is kept.
async fn dismiss(State(app): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> Answer {
    let who = user(&headers);
    let a = app.clone();
    let found = query(&app, move |c| {
        let story = crate::dismissed::on_page(&news(&a, c)?.body, id);
        if let Some(story) = &story {
            crate::dismissed::dismiss(c, &who, story, db::now_utc())?;
        }
        Ok(story.is_some())
    })
    .await?;
    Ok(if found { StatusCode::NO_CONTENT.into_response() } else { error(StatusCode::NOT_FOUND, "That story isn't on the page any more.") })
}

/// Show a dismissed headline again (the Undo).
async fn undismiss(State(app): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> Answer {
    let who = user(&headers);
    query(&app, move |c| crate::dismissed::restore(c, &who, id)).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// One line for the app's tile on the dashboard (homestack.toml's `glance`): the top story.
async fn glance(State(app): State<Shared>) -> Answer {
    let a = app.clone();
    let news = query(&app, move |c| news(&a, c)).await?;
    Ok(axum::Json(json!({"text": top_story(&news.body)})).into_response())
}

/// The first story's headline in a published page, or a quiet day's line.
fn top_story(page: &str) -> String {
    let page: Value = serde_json::from_str(page).unwrap_or(Value::Null);
    match page["stories"].get(0) {
        Some(s) => {
            let place = s["place"].as_str().map(|p| format!("{p}: ")).unwrap_or_default();
            format!("{place}{}", s["headline"].as_str().unwrap_or(""))
        }
        None => "Nothing clears the bar right now.".into(),
    }
}

async fn country_card(State(app): State<Shared>, Path(iso): Path<String>) -> Answer {
    let card = query(&app, move |c| page::country(c, &iso.to_uppercase(), db::now_utc())).await?;
    Ok(match card {
        Some(card) => axum::Json(card).into_response(),
        None => error(StatusCode::NOT_FOUND, "no such country"),
    })
}

fn user(headers: &HeaderMap) -> String {
    std::env::var("AUTH_PROXY_HEADER")
        .ok()
        .and_then(|h| headers.get(h.as_str()).and_then(|v| v.to_str().ok()).map(str::to_string))
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| "local".into())
}

/// An issue, with its question as you've answered it.
fn issue_with_forecast(c: &rusqlite::Connection, edition: Option<String>, user: &str) -> Result<Value> {
    let mut data = dispatch::issue(c, edition.as_deref())?;
    let id = data.get("edition").and_then(|e| e.get("id")).and_then(Value::as_str).map(str::to_string);
    data.insert("forecast".into(), crate::forecast::view(c, id.as_deref(), user, db::now_utc())?);
    Ok(Value::Object(data))
}

async fn dispatch_page(State(app): State<Shared>, headers: HeaderMap, edition: Option<Path<String>>, req: Request) -> Answer {
    let edition = edition.map(|Path(e)| e);
    let view_args = edition.as_ref().map_or(json!({}), |e| json!({"edition": e}));
    let who = user(&headers);
    let issue = query(&app, move |c| issue_with_forecast(c, edition, &who)).await?;
    let asked = req.uri().query().unwrap_or("").to_string();
    let text = app.templates.get_template("dispatch.html")?.render(minijinja::context! {
        issue => JValue::from(minijinja::value::Serde(&issue)),
        coast => JValue::from_safe_string(COAST.clone()),
        request => request_ctx(&headers, view_args, &asked),
    })?;
    Ok(html(text))
}

async fn dispatch_index(state: State<Shared>, headers: HeaderMap, req: Request) -> Answer {
    dispatch_page(state, headers, None, req).await
}

async fn dispatch_edition(state: State<Shared>, headers: HeaderMap, edition: Path<String>, req: Request) -> Answer {
    dispatch_page(state, headers, Some(edition), req).await
}

async fn dispatch_api(State(app): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Answer {
    let who = user(&headers);
    let issue = query(&app, move |c| issue_with_forecast(c, q.get("edition").cloned(), &who)).await?;
    Ok(axum::Json(issue).into_response())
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
    let status = query(&app, crate::job::sync_now).await?;
    Ok(axum::Json(json!({"status": status})).into_response())
}

/// Your chance of Yes for an edition's question ({"chance": 0-100}).
async fn forecast_answer(State(app): State<Shared>, headers: HeaderMap, Path(edition): Path<String>, body: axum::body::Bytes) -> Answer {
    let who = user(&headers);
    let sent: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let chance = match sent.get("chance") {
        None => Ok(-1),
        Some(Value::Null) => Err("int() argument must be a string, a bytes-like object or a real number, not 'NoneType'"),
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)).ok_or("int() can't convert that"),
        Some(Value::String(t)) => crate::py::strip(t).parse::<i64>().map_err(|_| "invalid literal for int() with base 10"),
        Some(Value::Bool(b)) => Ok(*b as i64),
        _ => Err("int() argument must be a string or a number"),
    };
    let chance = match chance {
        Ok(c) => c,
        Err(e) => return Ok(error(StatusCode::BAD_REQUEST, e)),
    };
    let result = query(&app, move |c| {
        let now = db::now_utc();
        Ok(match crate::forecast::answer(c, &edition, &who, chance, now) {
            Ok(()) => Ok(crate::forecast::view(c, Some(&edition), &who, now)?),
            Err(e) => Err(e),
        })
    })
    .await?;
    Ok(match result {
        Ok(view) => axum::Json(view).into_response(),
        Err(crate::forecast::Answer::Refused(why)) => error(StatusCode::BAD_REQUEST, why),
        Err(crate::forecast::Answer::Unreachable(e)) => {
            eprintln!("forecast answer: {e:#}");
            error(StatusCode::BAD_GATEWAY, "Couldn’t reach Polymarket for the crowd’s odds. Try again in a minute.")
        }
    })
}

/// A question to judge (labels.rs), and how many you've answered.
fn label_data(c: &rusqlite::Connection) -> Result<Value> {
    let now = db::now_utc();
    let mut rng = Random::fresh();
    Ok(json!({"question": crate::labels::next_question(c, now, &mut rng)?, "counts": crate::labels::counts(c, now)?}))
}

async fn label_page(State(app): State<Shared>, headers: HeaderMap, req: Request) -> Answer {
    let label = query(&app, label_data).await?;
    let asked = req.uri().query().unwrap_or("").to_string();
    let text = app.templates.get_template("label.html")?.render(minijinja::context! {
        label => JValue::from(minijinja::value::Serde(&label)),
        request => request_ctx(&headers, json!({}), &asked),
    })?;
    Ok(html(text))
}

async fn label_next(State(app): State<Shared>) -> Answer {
    Ok(axum::Json(query(&app, label_data).await?).into_response())
}

async fn label_answer(State(app): State<Shared>, body: axum::body::Bytes) -> Answer {
    let sent: Value = serde_json::from_slice(&body).ok().filter(Value::is_object).unwrap_or(json!({}));
    let result = query(&app, move |c| {
        Ok(match crate::labels::record(c, &sent, db::now_utc()) {
            Ok(()) => Ok(label_data(c)?),
            Err(why) => Err(why),
        })
    })
    .await?;
    Ok(match result {
        Ok(v) => axum::Json(v).into_response(),
        Err(why) => error(StatusCode::BAD_REQUEST, why),
    })
}

/// A static file; one asked for by its contents (?v=) is kept a year. One asked for without
/// (a country's regions as the map zooms, a flag) carries its contents' hash, so a browser
/// that has it already is told 304 instead of being sent it again.
async fn static_file(Path(file): Path<String>, Query(q): Query<HashMap<String, String>>, headers: HeaderMap) -> Response {
    let base = paths::static_dir();
    let path = base.join(&file);
    let Ok(real) = path.canonicalize() else { return StatusCode::NOT_FOUND.into_response() };
    if !real.starts_with(base.canonicalize().unwrap_or(base)) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(bytes) = tokio::fs::read(&real).await else { return StatusCode::NOT_FOUND.into_response() };
    if q.contains_key("v") {
        let cache = format!("public, max-age={KEEP_STATIC}, immutable");
        return ([(header::CONTENT_TYPE, mime(&real).to_string()), (header::CACHE_CONTROL, cache)], bytes).into_response();
    }
    let tag = format!("\"{}\"", hex::encode(Sha1::digest(&bytes)));
    let revalidate = [(header::ETAG, tag.clone()), (header::CACHE_CONTROL, "no-cache".to_string())];
    if has(&headers, &tag) {
        return (StatusCode::NOT_MODIFIED, revalidate).into_response();
    }
    ([(header::CONTENT_TYPE, mime(&real).to_string())], revalidate, bytes).into_response()
}

async fn favicon(headers: HeaderMap) -> Response {
    static_file(Path("icon.svg".into()), Query(HashMap::new()), headers).await
}

fn mime(p: &std::path::Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "html" => "text/html; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn router(app: Shared) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/situation", get(situation))
        .route("/api/country/{iso}", get(country_card))
        .route("/glance", get(glance))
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
        add_url_for(&mut templates, weak.clone());
        App { templates, db: db_path, started: Instant::now(), versions: Mutex::new(HashMap::new()), news: Mutex::new(None) }
    });
    db::open(&app.db)?; // the schema, for a new database
    if std::env::var("FETCH_LOOP").map_or(true, |v| v == "1") {
        crate::job::start(app.db.clone());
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
    fn the_glance_is_the_top_story_or_a_quiet_line() {
        let page = r#"{"stories": [{"place": "Israel", "headline": "Eisenkot sworn in"}, {"place": "Japan", "headline": "Punch dies"}]}"#;
        assert_eq!(top_story(page), "Israel: Eisenkot sworn in");
        assert_eq!(top_story(r#"{"stories": []}"#), "Nothing clears the bar right now.");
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
