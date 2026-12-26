//! The news model and the grouping, checked on a copy of the database, on the Mac:
//!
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

use crate::engine::{cluster, news, situations};
use crate::engine::review;
use crate::engine::model::Item;
use crate::ml::learn;
use crate::support::{db, llm};
use crate::support::cli::arg;
use crate::tools::{groundtruth, metrics};

pub fn run(args: &[String]) -> Result<()> {
    const USAGE: &str = "situation train <dropped <db>|grouping> [--review]";
    match args.get(2).map(String::as_str) {
        Some("dropped") => {
            let conn = Connection::open_with_flags(args.get(3).context(USAGE)?, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            dropped_command(&conn, args)
        }
        Some("grouping") => grouping_command(args.iter().any(|a| a == "--review")),
        _ => bail!(USAGE),
    }
}

fn dropped_command(conn: &Connection, args: &[String]) -> Result<()> {
    let hours: i64 = arg(args, "--hours").map(|h| h.parse()).transpose()?.unwrap_or(24);
    let Some(model) = learn::load() else {
        println!("no news model in use: the rules decide (news::is_news)");
        return Ok(());
    };
    let since = db::t(db::now_utc() - Duration::hours(hours));
    let mut stmt = conn.prepare(&format!("SELECT {} FROM articles WHERE articles.fetched >= ? AND {}", crate::engine::pipeline::ARTICLE_COLUMNS, crate::sources::world_only()))?;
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
        let now = review::apply(groups.clone(), &answers, cluster::terms);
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
        outlet.extend(items.iter().map(|a| (a.url.clone(), a.source.clone())));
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
