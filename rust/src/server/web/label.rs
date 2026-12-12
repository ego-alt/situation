//! /label: the labelling page, its next question and your answer.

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
use super::{Answer, Shared, error, html, query, script_root};

/// A question to judge (labels.rs), and how many you've answered.
fn label_data(c: &rusqlite::Connection) -> Result<Value> {
    let now = db::now_utc();
    let mut rng = Random::fresh();
    Ok(json!({"question": crate::reader::labels::next_question(c, now, &mut rng)?, "counts": crate::reader::labels::counts(c, now)?}))
}

pub(super) async fn label_page(State(app): State<Shared>, headers: HeaderMap, req: Request) -> Answer {
    let label = query(&app, label_data).await?;
    let specific = req.uri().query().is_some_and(|q| !q.is_empty());
    let text = app.templates.get_template("label.html")?.render(minijinja::context! {
        label => JValue::from(minijinja::value::Serde(&label)),
        root => script_root(&headers),
        specific => specific,
    })?;
    Ok(html(text))
}

pub(super) async fn label_next(State(app): State<Shared>) -> Answer {
    Ok(axum::Json(query(&app, label_data).await?).into_response())
}

pub(super) async fn label_answer(State(app): State<Shared>, body: axum::body::Bytes) -> Answer {
    let sent: Value = serde_json::from_slice(&body).ok().filter(Value::is_object).unwrap_or(json!({}));
    let result = query(&app, move |c| {
        Ok(match crate::reader::labels::record(c, &sent, db::now_utc()) {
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
