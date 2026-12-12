//! The news: its page, its data (with an ETag, for the page's polling), the live layers,
//! swiping a headline away and back, and the country cards.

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
use super::{Answer, App, Shared, error, etag, has, html, query, script_root, user};

pub(super) const STALE_SECS: i64 = 3600;

#[derive(Clone)]
pub(super) struct News {
    made: String,
    body: Arc<str>,
    etag: Arc<str>,
}

/// The page's data and its ETag: read and hashed again only when it's been made again.
pub(super) fn news(app: &App, c: &rusqlite::Connection) -> Result<News> {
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

pub(super) async fn index(State(app): State<Shared>, headers: HeaderMap, req: Request) -> Answer {
    let a = app.clone();
    let who = user(&headers);
    let (news, dismissed) = query(&app, move |c| Ok((news(&a, c)?, crate::reader::dismissed::recent(c, &who, db::now_utc())?))).await?;
    let tag = news.etag.to_string();
    let safe = news.body.replace('<', "\\u003c");
    let specific = req.uri().query().is_some_and(|q| !q.is_empty());
    let text = app.templates.get_template("index.html")?.render(minijinja::context! {
        news => JValue::from_safe_string(safe),
        etag => tag,
        dismissed => dismissed,
        root => script_root(&headers),
        specific => specific,
    })?;
    Ok(html(text))
}

pub(super) async fn situation(State(app): State<Shared>, headers: HeaderMap) -> Answer {
    let a = app.clone();
    let news = query(&app, move |c| news(&a, c)).await?;
    let tag = news.etag.to_string();
    if has(&headers, &tag) {
        return Ok((StatusCode::NOT_MODIFIED, [(header::ETAG, tag), (header::CACHE_CONTROL, "no-cache".into())]).into_response());
    }
    Ok(([(header::CONTENT_TYPE, "application/json".to_string()), (header::ETAG, tag), (header::CACHE_CONTROL, "no-cache".into())], news.body.to_string())
        .into_response())
}

/// The live layers (live.rs), with an ETag: the page asks every 30 seconds.
fn tagged(headers: &HeaderMap, body: String) -> Response {
    let tag = etag(&body);
    if has(headers, &tag) {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, tag), (header::CACHE_CONTROL, "no-cache".into())]).into_response();
    }
    ([(header::CONTENT_TYPE, "application/json".to_string()), (header::ETAG, tag), (header::CACHE_CONTROL, "no-cache".into())], body).into_response()
}

pub(super) async fn live_now(headers: HeaderMap) -> Response {
    tagged(&headers, crate::ingest::live::now().to_string())
}

pub(super) async fn live_jamming(headers: HeaderMap) -> Response {
    match crate::ingest::live::jamming() {
        Some(j) => tagged(&headers, j.to_string()),
        None => error(StatusCode::SERVICE_UNAVAILABLE, "not read yet"),
    }
}

/// Hide a headline from the reader: the story as the published page shows it is kept.
pub(super) async fn dismiss(State(app): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> Answer {
    let who = user(&headers);
    let a = app.clone();
    let found = query(&app, move |c| {
        let story = crate::reader::dismissed::on_page(&news(&a, c)?.body, id);
        if let Some(story) = &story {
            crate::reader::dismissed::dismiss(c, &who, story, db::now_utc())?;
        }
        Ok(story.is_some())
    })
    .await?;
    Ok(if found { StatusCode::NO_CONTENT.into_response() } else { error(StatusCode::NOT_FOUND, "That story isn't on the page any more.") })
}

/// Show a dismissed headline again (the Undo).
pub(super) async fn undismiss(State(app): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> Answer {
    let who = user(&headers);
    query(&app, move |c| crate::reader::dismissed::restore(c, &who, id)).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub(super) async fn country_card(State(app): State<Shared>, Path(iso): Path<String>) -> Answer {
    let card = query(&app, move |c| page::country(c, &iso.to_uppercase(), db::now_utc())).await?;
    Ok(match card {
        Some(card) => axum::Json(card).into_response(),
        None => error(StatusCode::NOT_FOUND, "no such country"),
    })
}
