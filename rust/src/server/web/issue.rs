//! Dispatch: an issue's page and data, and answering its forecast.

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
use super::{Answer, Shared, error, html, query, script_root, sync, user};

/// The woodcut's coast, put in Dispatch's page so it's drawn as the page loads.
static COAST: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| std::fs::read_to_string(paths::root().join("data/woodcut.json")).unwrap_or_default());

/// An issue, with its question as you've answered it.
fn issue_with_forecast(c: &rusqlite::Connection, edition: Option<String>, user: &str) -> Result<Value> {
    let mut data = dispatch::issue(c, edition.as_deref())?;
    let id = data.get("edition").and_then(|e| e.get("id")).and_then(Value::as_str).map(str::to_string);
    data.insert("forecast".into(), crate::dispatch::forecast::view(c, id.as_deref(), user, db::now_utc())?);
    Ok(Value::Object(data))
}

async fn dispatch_page(State(app): State<Shared>, headers: HeaderMap, edition: Option<Path<String>>, req: Request) -> Answer {
    let edition = edition.map(|Path(e)| e);
    let linked = edition.is_some();
    let who = user(&headers);
    let issue = query(&app, move |c| issue_with_forecast(c, edition, &who)).await?;
    let specific = req.uri().query().is_some_and(|q| !q.is_empty());
    let text = app.templates.get_template("dispatch.html")?.render(minijinja::context! {
        issue => JValue::from(minijinja::value::Serde(&issue)),
        coast => JValue::from_safe_string(COAST.clone()),
        root => script_root(&headers),
        specific => specific || linked,
    })?;
    Ok(html(text))
}

pub(super) async fn dispatch_index(state: State<Shared>, headers: HeaderMap, req: Request) -> Answer {
    dispatch_page(state, headers, None, req).await
}

pub(super) async fn dispatch_edition(state: State<Shared>, headers: HeaderMap, edition: Path<String>, req: Request) -> Answer {
    dispatch_page(state, headers, Some(edition), req).await
}

pub(super) async fn dispatch_api(State(app): State<Shared>, headers: HeaderMap, Query(q): Query<HashMap<String, String>>) -> Answer {
    let who = user(&headers);
    let issue = query(&app, move |c| issue_with_forecast(c, q.get("edition").cloned(), &who)).await?;
    Ok(axum::Json(issue).into_response())
}

/// Your chance of Yes for an edition's question ({"chance": 0-100}).
pub(super) async fn forecast_answer(State(app): State<Shared>, headers: HeaderMap, Path(edition): Path<String>, body: axum::body::Bytes) -> Answer {
    let who = user(&headers);
    let sent: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let Some(chance) = sent.get("chance").and_then(|c| crate::support::failure::int(c).ok()) else {
        return Ok(error(StatusCode::BAD_REQUEST, "A chance is a number from 0 to 100."));
    };
    let result = query(&app, move |c| {
        let now = db::now_utc();
        Ok(match crate::dispatch::forecast::answer(c, &edition, &who, chance, now) {
            Ok(()) => Ok(crate::dispatch::forecast::view(c, Some(&edition), &who, now)?),
            Err(e) => Err(e),
        })
    })
    .await?;
    Ok(match result {
        Ok(view) => axum::Json(view).into_response(),
        Err(crate::dispatch::forecast::Answer::Refused(why)) => error(StatusCode::BAD_REQUEST, why),
        Err(crate::dispatch::forecast::Answer::Unreachable(e)) => {
            eprintln!("forecast answer: {e:#}");
            error(StatusCode::BAD_GATEWAY, "Couldn’t reach Polymarket for the crowd’s odds. Try again in a minute.")
        }
    })
}
