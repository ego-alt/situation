//! The small learned models, checked and fitted on a copy of the database, on the Mac:
//!
//!   situation train fit [--save]
//!       fit place on the ground truth's events, say how it does on the newest window against
//!       the hand rule, and with --save write instance/models
//!   situation train dropped <db> [--hours 24]
//!       what the news model leaves out, surest first, to skim for mistakes
//!   situation train grouping [--review]
//!       the grouping against the ground truth (instance/groundtruth): B-cubed over all
//!       articles and over headline-size events, with 95% intervals, and each window's review;
//!       with --review, after the language model has checked the headline-size stories
//!
//! The news model is fitted by tools/fit_news.py, from `situation export news`.

use std::collections::HashMap;

use anyhow::{Context, Result, bail};
use chrono::Duration;
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};

use crate::engine::{cluster, news, situations};
use crate::engine::review;
use crate::engine::model::Item;
use crate::ml::learn;
use crate::ml::learn::{PLACE_FEATURES, place_candidates};
use crate::support::{db, llm};
use crate::support::cli::arg;
use crate::tools::{groundtruth, metrics};
use crate::tools::groundtruth::Window;

pub fn run(args: &[String]) -> Result<()> {
    const USAGE: &str = "situation train <fit|dropped <db>|grouping> [--save] [--review]";
    match args.get(2).map(String::as_str) {
        Some("fit") => fit_command(args.iter().any(|a| a == "--save")),
        Some("dropped") => {
            let conn = Connection::open_with_flags(args.get(3).context(USAGE)?, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            dropped_command(&conn, args)
        }
        Some("grouping") => grouping_command(args.iter().any(|a| a == "--review")),
        _ => bail!(USAGE),
    }
}

fn round(x: f64, places: i32) -> f64 {
    let f = 10f64.powi(places);
    (x * f).round() / f
}

// ---------- place: a conditional logit over each event's candidate countries ----------

/// The ground truth's events with a place, as (each candidate's features, the right one).
fn place_examples(windows: &[Window]) -> Vec<(Vec<Vec<f64>>, usize)> {
    let mut out = vec![];
    for w in windows {
        let mut members: HashMap<&str, Vec<Item>> = HashMap::new();
        for a in w.items() {
            members.entry(w.truth[&a.url].as_str()).or_default().push(a.clone());
        }
        let mut events: Vec<_> = members.into_iter().collect();
        events.sort_by(|a, b| a.0.cmp(b.0));
        for (event, articles) in events {
            let Some(Some(truth)) = w.places.get(event) else { continue };
            let (isos, x) = place_candidates(&articles);
            if let Some(t) = isos.iter().position(|i| i == truth) {
                out.push((x, t));
            }
        }
    }
    out
}

fn best(x: &[Vec<f64>], w: &[f64]) -> usize {
    let scores: Vec<f64> = x.iter().map(|row| row.iter().zip(w).map(|(a, b)| a * b).sum()).collect();
    (0..scores.len()).fold(0, |m, i| if scores[i] > scores[m] { i } else { m })
}

/// Softmax over each event's candidates, with an L2 penalty, started from the hand rule
/// (the most mentioned country wins).
fn fit_place(examples: &[(Vec<Vec<f64>>, usize)]) -> Option<Value> {
    if examples.len() < 5 {
        return None;
    }
    let n = PLACE_FEATURES.len();
    let share = PLACE_FEATURES.iter().position(|f| *f == "share").unwrap();
    let mut w = vec![0.0f64; n];
    w[share] = 1.0;
    for _ in 0..3000 {
        let mut grad: Vec<f64> = w.iter().map(|v| 0.05 * v).collect();
        for (x, t) in examples {
            let s: Vec<f64> = x.iter().map(|row| row.iter().zip(&w).map(|(a, b)| a * b).sum()).collect();
            let top = s.iter().cloned().fold(f64::MIN, f64::max);
            let e: Vec<f64> = s.iter().map(|v| (v - top).exp()).collect();
            let sum: f64 = e.iter().sum();
            for (row, p) in x.iter().zip(e.iter().map(|v| v / sum)) {
                for j in 0..n {
                    grad[j] += row[j] * p;
                }
            }
            for j in 0..n {
                grad[j] -= x[*t][j];
            }
        }
        for j in 0..n {
            w[j] -= 0.5 * grad[j] / examples.len() as f64;
        }
    }
    Some(json!({ "features": PLACE_FEATURES, "weights": w.iter().map(|v| round(*v, 4)).collect::<Vec<_>>() }))
}

// ---------- the commands ----------

fn fit_command(save: bool) -> Result<()> {
    let windows = groundtruth::windows(&groundtruth::directory(), groundtruth::KEEP_WEEKS)?;
    let [older @ .., newest] = windows.as_slice() else { bail!("no ground truth to fit on") };
    let model = fit_place(&place_examples(older)).context("too few places to fit on: two or more ground truth windows are needed")?;
    let held = place_examples(std::slice::from_ref(newest));
    let right = |w: &[f64]| 100.0 * held.iter().filter(|(x, t)| best(x, w) == *t).count() as f64 / held.len().max(1) as f64;
    let hand: Vec<f64> = PLACE_FEATURES.iter().map(|f| f64::from(u8::from(*f == "share"))).collect();
    println!("place on the newest window ({} events): hand rule {:.0}%, learned {:.0}%", held.len(), right(&hand), right(&learn::floats(&model["weights"])));
    let mut model = fit_place(&place_examples(&windows)).context("too few places to fit on")?;
    let parts: Vec<String> = PLACE_FEATURES.iter().zip(learn::floats(&model["weights"])).map(|(f, w)| format!("{f} {w:+.2}")).collect();
    println!("place: {}", parts.join(", "));
    if save {
        model["trained"] = json!(db::now_utc().format("%Y-%m-%dT%H:%M").to_string());
        let path = crate::support::paths::models().join("place.json");
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&path, serde_json::to_string(&model)?)?;
        println!("saved {}", path.display());
    }
    Ok(())
}

fn dropped_command(conn: &Connection, args: &[String]) -> Result<()> {
    let hours: i64 = arg(args, "--hours").map(|h| h.parse()).transpose()?.unwrap_or(24);
    let Some(model) = learn::load("news") else {
        println!("no news model in use: the rules decide (news::is_news)");
        return Ok(());
    };
    let since = db::t(db::now_utc() - Duration::hours(hours));
    let mut stmt = conn.prepare(&format!("SELECT {} FROM articles WHERE articles.fetched >= ? AND {}", crate::engine::pipeline::ARTICLE_COLUMNS, crate::sources::outlets::world_only()))?;
    let items: Vec<Item> = stmt.query_map([since], crate::engine::pipeline::article_row)?.collect::<rusqlite::Result<Vec<_>>>()?.iter().map(|a| a.as_item()).collect();
    let Some(chances) = news::chances(&items, &model) else {
        println!("the news model can't be applied (no embedding model, or saved for other evidence)");
        return Ok(());
    };
    let threshold = model["threshold"].as_f64().unwrap_or(1.0);
    let mut out: Vec<(f64, &Item)> = chances.into_iter().zip(&items).filter(|(c, _)| *c >= threshold).collect();
    out.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    println!("{} of {} articles in the last {hours} hours left out (threshold {threshold:.2})", out.len(), items.len());
    for (c, a) in out {
        println!("  {c:.2}  {:11} {}", a.source, a.title.chars().take(100).collect::<String>());
    }
    Ok(())
}

/// The groups after the model has looked at every headline-size one, as the page's are.
fn reviewed(groups: Vec<Vec<Item>>, model: &llm::Model) -> Result<Vec<Vec<Item>>> {
    let mut answers = vec![];
    loop {
        let now = review::apply(groups.clone(), &answers);
        let due: Vec<&Vec<Item>> = now
            .iter()
            .filter(|g| situations::outlets(g.iter()) >= metrics::HEADLINE_OUTLETS)
            .filter(|g| !review::settled(&g.iter().map(|a| a.id).collect::<Vec<_>>(), &answers))
            .collect();
        if due.is_empty() {
            return Ok(now);
        }
        eprintln!("asking about {} stories", due.len());
        let next = due.iter().map(|g| review::ask(model, g)).collect::<Result<Vec<_>, _>>()?;
        answers.extend(next);
    }
}

fn grouping_command(review: bool) -> Result<()> {
    let windows = groundtruth::windows(&groundtruth::directory(), groundtruth::KEEP_WEEKS)?;
    if windows.is_empty() {
        bail!("no ground truth in {}: run tools/label_week.py", groundtruth::directory().display());
    }
    let (mut truth, mut outlet, mut parts) = (HashMap::new(), HashMap::new(), HashMap::new());
    for w in &windows {
        let items: Vec<Item> = w.items().into_iter().cloned().collect();
        let mut groups = cluster::groups(&items);
        if review {
            groups = reviewed(groups, &llm::model().context("set LLM_BASE_URL, LLM_API_KEY and LLM_MODEL")?)?;
        }
        let found: HashMap<String, String> =
            groups.iter().enumerate().flat_map(|(k, g)| g.iter().map(move |a| (a.url.clone(), format!("{}/{k}", w.name)))).collect();
        parts.extend(metrics::bcubed(&w.truth, &found));
        truth.extend(w.truth.clone());
        outlet.extend(items.iter().map(|a| (a.url.clone(), a.outlet.clone())));
    }
    let big = metrics::headline_articles(&truth, &outlet);
    let headline: HashMap<String, (f64, f64)> = parts.iter().filter(|(u, _)| big.contains(*u)).map(|(u, p)| (u.clone(), *p)).collect();
    let events = big.iter().map(|u| &truth[u]).collect::<std::collections::HashSet<_>>().len();
    println!("{} windows, {} articles, {events} headline-size events\n", windows.len(), truth.len());
    for (title, p) in [("all articles", &parts), ("headline-size", &headline)] {
        let s = metrics::summary(p.values());
        let (f1, lo, hi) = metrics::f1_interval(p, &truth, 2000);
        println!("{title:14} P {:4.0}%  R {:4.0}%  F1 {:4.1}% ({:.1}–{:.1}%)", 100.0 * s.precision, 100.0 * s.recall, 100.0 * f1, 100.0 * lo, 100.0 * hi);
    }
    println!();
    for w in &windows {
        println!("{}", groundtruth::describe(w));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_learns_to_pick_the_right_candidate() {
        // the right country is the one in the headlines, not the one mentioned most
        let x = vec![vec![0.0, 0.0, 1.0, 0.8, 0.0, 0.0, 0.0, 0.0], vec![1.0, 1.0, 0.0, 0.2, 0.0, 0.0, 1.0, 0.0], vec![0.0; 7].into_iter().chain([1.0]).collect()];
        let examples: Vec<_> = (0..10).map(|_| (x.clone(), 1)).collect();
        let w = learn::floats(&fit_place(&examples).unwrap()["weights"]);
        assert_eq!(best(&x, &w), 1);
    }
}
