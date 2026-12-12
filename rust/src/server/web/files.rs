//! Static files, asked for by their contents (so they're kept a year), and the icon.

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
use super::{App, has, html};

const KEEP_STATIC: u64 = 365 * 24 * 3600;

/// A static file's version: its contents' hash, short (as app.version).
pub(super) fn version(app: &App, file: &std::path::Path) -> String {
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

/// A static file; one asked for by its contents (?v=) is kept a year. One asked for without
/// (a country's regions as the map zooms, a flag) carries its contents' hash, so a browser
/// that has it already is told 304 instead of being sent it again.
pub(super) async fn static_file(Path(file): Path<String>, Query(q): Query<HashMap<String, String>>, headers: HeaderMap) -> Response {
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

pub(super) async fn favicon(headers: HeaderMap) -> Response {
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
