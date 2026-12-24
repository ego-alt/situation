//! The small learned models, checked and fitted on a copy of the database, on the Mac:
//!
//!   situation train evaluate <db> [--holdout DAYS] [--hand]
//!       the ranking and the bar against your answers on /label and your swipes on News, on
//!       the older ones, the newest DAYS (2) held out, and all; --hand: the hand rules, ignoring
//!       saved models. A swipe says each story you kept on that page beats the one you swiped.
//!   situation train fit <db> [--only rank,place] [--save]
//!       fit rank on your rankings and swipes and place on the ground truth's events, say how each does
//!       on held-out data against the hand rules, and with --save write instance/models
//!   situation train dropped <db> [--hours 24]
//!       what the news model leaves out, surest first, to skim for mistakes
//!   situation train grouping [--review]
//!       the grouping against the ground truth (instance/groundtruth): B-cubed over all
//!       articles and over headline-size events, with 95% intervals, and each window's review;
//!       with --review, after the language model has checked the headline-size stories
//!
//! The snapshots the answers were asked about must be in instance/snapshots (rsync them
//! from the Pi). The news model is fitted by tools/fit_news.py, from `situation export news`.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use chrono::{Duration, NaiveDateTime};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};

use crate::engine::news;
use crate::engine::review;
use crate::engine::model::Item;
use crate::engine::score::{BACKGROUND, rank_features};
use crate::ml::learn;
use crate::ml::learn::{PLACE_FEATURES, place_candidates};
use crate::reader::labels::{assessed, load_snapshot};
use crate::support::{db, llm};
use crate::support::cli::arg;
use crate::tools::{groundtruth, metrics};
use crate::tools::groundtruth::Window;

const HOLDOUT_DAYS: i64 = 2;
const RANK_PARTS: [&str; 4] = ["breadth", "lead", "itn", "home"];

pub fn run(args: &[String]) -> Result<()> {
    const USAGE: &str = "situation train <evaluate|fit|dropped> <db>, or situation train grouping [--review]";
    if args.get(2).map(String::as_str) == Some("grouping") {
        return grouping_command(args.iter().any(|a| a == "--review"));
    }
    let db_path = args.get(3).context(USAGE)?;
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    match args.get(2).map(String::as_str) {
        Some("evaluate") => evaluate_command(&conn, args),
        Some("fit") => fit_command(&conn, args),
        Some("dropped") => dropped_command(&conn, args),
        _ => bail!(USAGE),
    }
}

// ---------- your answers ----------

struct Label {
    kind: String,
    snapshot: String,
    a: Value,
    b: Value,
    answer: String,
}

fn taken(label: &Label) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(&label.snapshot, "%Y-%m-%dT%H%M").unwrap_or_default()
}

/// Your answers on /label, then your swipes, each as the rankings it makes.
fn read_labels(conn: &Connection) -> Result<Vec<Label>> {
    let mut stmt = conn.prepare("SELECT kind, snapshot, a, b, answer FROM labels WHERE source = 'you' ORDER BY id")?;
    let json = |s: String| serde_json::from_str(&s).unwrap_or(Value::Null);
    let rows = stmt.query_map([], |r| {
        Ok(Label { kind: r.get(0)?, snapshot: r.get(1)?, a: json(r.get(2)?), b: json(r.get(3)?), answer: r.get(4)? })
    })?;
    let mut labels: Vec<Label> = rows.collect::<rusqlite::Result<_>>()?;
    labels.extend(swipes(conn)?);
    Ok(labels)
}

/// Each swipe as rankings, assessed with the hand rules: every story on that page that its
/// reader didn't swipe beats the one they did. A page is the snapshot's best MAX_SHOWN at
/// Headline or above, as the app shows them.
fn swipes(conn: &Connection) -> Result<Vec<Label>> {
    // a copy from before swipes kept their snapshot has none to give
    let kept: i64 = conn.query_row("SELECT count(*) FROM pragma_table_info('dismissed') WHERE name = 'snapshot'", [], |r| r.get(0))?;
    if kept == 0 {
        return Ok(vec![]);
    }
    let mut stmt = conn.prepare("SELECT user, snapshot, urls FROM dismissed WHERE snapshot IS NOT NULL AND urls IS NOT NULL ORDER BY snapshot")?;
    let rows: Vec<(String, String, Value)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or(Value::Null))))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = vec![];
    let mut names: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
    names.dedup();
    for name in names {
        let Ok(snapshot) = load_snapshot(name) else { continue };
        let mut page: Vec<(Vec<Item>, crate::engine::score::Assessment)> =
            learn::using(HashMap::new(), || assessed(&snapshot)).into_iter().filter(|(_, a)| a.tier != BACKGROUND).collect();
        page.sort_by(|a, b| b.1.score.partial_cmp(&a.1.score).unwrap_or(std::cmp::Ordering::Equal));
        page.truncate(crate::engine::pipeline::MAX_SHOWN);
        let here: Vec<&(String, String, Value)> = rows.iter().filter(|r| r.1 == name).collect();
        for (user, _, urls) in &here {
            let Some(gone) = home(urls, &page) else { continue };
            let theirs: Vec<usize> = here.iter().filter(|r| &r.0 == user).filter_map(|r| home(&r.2, &page)).collect();
            for (_, (kept, _)) in page.iter().enumerate().filter(|(k, _)| !theirs.contains(k)) {
                let urls = |g: &[Item]| json!({ "urls": g.iter().map(|a| a.url.clone()).collect::<Vec<_>>() });
                out.push(Label { kind: "rank".into(), snapshot: name.to_string(), a: urls(kept), b: urls(&page[gone].0), answer: "a".into() });
            }
        }
    }
    Ok(out)
}

/// (older, held out): the answers on the newest `days` days of snapshots are held out.
fn split_holdout(labels: &[Label], days: i64) -> (Vec<&Label>, Vec<&Label>) {
    let Some(newest) = labels.iter().map(taken).max() else { return (vec![], vec![]) };
    let cut = newest - Duration::days(days);
    labels.iter().partition(|l| taken(l) <= cut)
}

/// Each snapshot still on disk, grouped and scored as the app would, with its answers.
/// A snapshot's stories, each with its articles, as the app groups and scores them.
type Stories = Vec<(Vec<Item>, crate::engine::score::Assessment)>;

fn by_snapshot<'a>(labels: &[&'a Label]) -> Vec<(Stories, Vec<&'a Label>)> {
    let mut names: Vec<&str> = labels.iter().map(|l| l.snapshot.as_str()).collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .filter_map(|name| {
            let stories = assessed(&load_snapshot(name).ok()?);
            Some((stories, labels.iter().copied().filter(|l| l.snapshot == name).collect()))
        })
        .collect()
}

/// The story holding most of a judged story's articles (on a tie, the one met first):
/// `judged` is the story ({"urls": [...]}) or its urls.
fn home(judged: &Value, stories: &[(Vec<Item>, crate::engine::score::Assessment)]) -> Option<usize> {
    let urls = judged.get("urls").unwrap_or(judged);
    let mut votes: indexmap::IndexMap<usize, usize> = indexmap::IndexMap::new();
    for url in urls.as_array().into_iter().flatten().filter_map(Value::as_str) {
        if let Some(n) = stories.iter().position(|(g, _)| g.iter().any(|a| a.url == url)) {
            *votes.entry(n).or_default() += 1;
        }
    }
    votes.iter().fold(None, |best: Option<(usize, usize)>, (&n, &v)| match best {
        Some((_, bv)) if bv >= v => best,
        _ => Some((n, v)),
    }).map(|(n, _)| n)
}

struct Agreement {
    rank: (usize, usize),
    bar: (usize, usize),
}

/// Ranking: how often the higher score is the one you picked ("equal" left out). The bar:
/// how often a story's tier agrees with whether you'd show it ("borderline" left out).
fn evaluate(labels: &[&Label]) -> Agreement {
    let mut out = Agreement { rank: (0, 0), bar: (0, 0) };
    for (stories, answers) in by_snapshot(labels) {
        for l in answers {
            if l.kind == "show" && l.answer != "borderline" {
                if let Some(h) = home(&l.a, &stories) {
                    let shown = stories[h].1.tier != BACKGROUND;
                    out.bar.1 += 1;
                    out.bar.0 += usize::from(shown == (l.answer == "yes"));
                }
            } else if l.kind == "rank" && l.answer != "equal" {
                let (Some(a), Some(b)) = (home(&l.a, &stories), home(&l.b, &stories)) else { continue };
                let (sa, sb) = (stories[a].1.score, stories[b].1.score);
                out.rank.1 += 1;
                out.rank.0 += usize::from(sa != sb && (sa > sb) == (l.answer == "a"));   // a tie doesn't put the right one first
            }
        }
    }
    out
}

fn report(title: &str, r: &Agreement) -> String {
    let pct = |(agree, of): (usize, usize)| if of == 0 { "—".to_string() } else { format!("{:.0}%", 100.0 * agree as f64 / of as f64) };
    format!("{title:9} rank pairs {:4}  agreement {:>4}   bar {:3}  agreement {:>4}", r.rank.1, pct(r.rank), r.bar.1, pct(r.bar))
}

fn evaluate_command(conn: &Connection, args: &[String]) -> Result<()> {
    let days = arg(args, "--holdout").map(|d| d.parse()).transpose()?.unwrap_or(HOLDOUT_DAYS);
    let labels = read_labels(conn)?;
    let every: Vec<&Label> = labels.iter().collect();
    let (older, held) = split_holdout(&labels, days);
    let show = || {
        for (title, part) in [("older", &older), ("held out", &held), ("all", &every)] {
            println!("{}", report(title, &evaluate(part)));
        }
    };
    if args.iter().any(|a| a == "--hand") { learn::using(HashMap::new(), show) } else { show() }
    println!("({} answers)", labels.len());
    Ok(())
}

// ---------- rank: Bradley–Terry on the score's parts ----------

type Pair = ([f64; 4], [f64; 4], bool);

/// Your rankings as examples: both stories' score parts, scored with the hand rules, and
/// whether you picked the first.
fn rank_examples(labels: &[&Label]) -> Vec<Pair> {
    let ranks: Vec<&Label> = labels.iter().copied().filter(|l| l.kind == "rank").collect();
    learn::using(HashMap::new(), || {
        let mut out = vec![];
        for (stories, answers) in by_snapshot(&ranks) {
            for l in answers.into_iter().filter(|l| l.answer != "equal") {
                if let (Some(a), Some(b)) = (home(&l.a, &stories), home(&l.b, &stories))
                    && a != b
                {
                    out.push((rank_features(&stories[a].1.parts), rank_features(&stories[b].1.parts), l.answer == "a"));
                }
            }
        }
        out
    })
}

/// The chance you pick A is σ(w·(a − b)), fitted by gradient descent with a little L2. The
/// weights stay positive (more outlets never makes a story matter less) and are scaled so
/// breadth's is 1, like the hand-set score.
fn fit_rank(pairs: &[Pair]) -> Option<Value> {
    if pairs.len() < 5 {
        return None;
    }
    let mut d: Vec<([f64; 4], f64)> = vec![];
    for (a, b, first) in pairs {
        let diff: [f64; 4] = std::array::from_fn(|i| a[i] - b[i]);
        d.push((diff, f64::from(u8::from(*first))));
        d.push((diff.map(|x| -x), f64::from(u8::from(!*first))));
    }
    let mut w = [1.0f64; 4];
    for _ in 0..3000 {
        let mut grad = [0.0f64; 4];
        for (x, y) in &d {
            let p = 1.0 / (1.0 + (-(0..4).map(|i| x[i] * w[i]).sum::<f64>()).exp());
            for i in 0..4 {
                grad[i] += x[i] * (p - y);
            }
        }
        for i in 0..4 {
            w[i] = (w[i] - 0.1 * (grad[i] / d.len() as f64 + 0.01 * w[i])).max(0.0);
        }
    }
    if w[0] <= 0.0 {
        return None;
    }
    let weights: serde_json::Map<String, Value> = RANK_PARTS.iter().zip(w).map(|(k, v)| (k.to_string(), json!(round(v / w[0], 3)))).collect();
    Some(json!({ "weights": weights }))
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

fn describe(model: &Value) -> String {
    match (&model["features"], &model["weights"]) {
        (Value::Array(f), Value::Array(w)) => f.iter().zip(w).map(|(f, w)| format!("{} {:+.2}", f.as_str().unwrap_or(""), w.as_f64().unwrap_or(0.0))).collect::<Vec<_>>().join(", "),
        (_, Value::Object(w)) => w.iter().map(|(k, v)| format!("{k} {}", v)).collect::<Vec<_>>().join(", "),
        _ => model.to_string(),
    }
}

fn fit_command(conn: &Connection, args: &[String]) -> Result<()> {
    let only = arg(args, "--only").unwrap_or_else(|| "rank,place".into());
    let mut fitted: Vec<(&str, Value)> = vec![];
    if only.contains("rank") {
        let labels = read_labels(conn)?;
        let every: Vec<&Label> = labels.iter().collect();
        let (older, held) = split_holdout(&labels, HOLDOUT_DAYS);
        match fit_rank(&rank_examples(&older)) {
            None => println!("rank: too few rankings to fit yet"),
            Some(model) => {
                println!("{}", learn::using(HashMap::new(), || report("hand", &evaluate(&held))));
                println!("{}", learn::using(HashMap::from([("rank".into(), model)]), || report("learned", &evaluate(&held))));
                if let Some(m) = fit_rank(&rank_examples(&every)) {
                    fitted.push(("rank", m));
                }
            }
        }
    }
    if only.contains("place") {
        let windows = groundtruth::windows(&groundtruth::directory(), groundtruth::KEEP_WEEKS)?;
        if windows.len() < 2 {
            println!("place: needs two or more ground truth windows");
        } else if let Some(model) = fit_place(&place_examples(&windows[..windows.len() - 1])) {
            let held = place_examples(&windows[windows.len() - 1..]);
            let w = learn::floats(&model["weights"]);
            let share = PLACE_FEATURES.iter().position(|f| *f == "share").unwrap();
            let right = held.iter().filter(|(x, t)| best(x, &w) == *t).count();
            let hand = held.iter().filter(|(x, t)| best(x, &(0..PLACE_FEATURES.len()).map(|j| f64::from(u8::from(j == share))).collect::<Vec<_>>()) == *t).count();
            let pct = |k: usize| 100.0 * k as f64 / held.len().max(1) as f64;
            println!("place on the newest window ({} events): hand rule {:.0}%, learned {:.0}%", held.len(), pct(hand), pct(right));
            if let Some(m) = fit_place(&place_examples(&windows)) {
                fitted.push(("place", m));
            }
        }
    }
    for (name, mut model) in fitted {
        println!("{name}: {}", describe(&model));
        if args.iter().any(|a| a == "--save") {
            model["trained"] = json!(db::now_utc().format("%Y-%m-%dT%H:%M").to_string());
            let path: PathBuf = crate::support::paths::models().join(format!("{name}.json"));
            std::fs::create_dir_all(path.parent().unwrap())?;
            std::fs::write(&path, serde_json::to_string(&model)?)?;
            println!("saved {}", path.display());
        }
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
    let mut stmt = conn.prepare(&format!("SELECT {} FROM articles WHERE articles.fetched >= ?", crate::engine::pipeline::ARTICLE_COLUMNS))?;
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
            .filter(|g| g.iter().map(|a| &a.outlet).collect::<std::collections::HashSet<_>>().len() >= metrics::HEADLINE_OUTLETS)
            .filter(|g| !review::settled(&g.iter().map(|a| a.id).collect::<Vec<_>>(), &answers))
            .collect();
        if due.is_empty() {
            return Ok(now);
        }
        eprintln!("asking about {} stories", due.len());
        let next = std::thread::scope(|s| {
            let half = due.len().div_ceil(2);
            let asking: Vec<_> = due.chunks(half).map(|c| s.spawn(move || c.iter().map(|g| review::ask(model, g)).collect::<Result<Vec<_>, _>>())).collect();
            asking.into_iter().map(|a| a.join().expect("asking the model")).collect::<Result<Vec<_>, _>>()
        });
        answers.extend(next.map_err(|e| anyhow::anyhow!("{e}"))?.into_iter().flatten());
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
        let mut groups: Vec<Vec<Item>> =
            crate::engine::cluster::cluster(&items).into_iter().map(|g| g.into_iter().map(|i| items[i].clone()).collect()).collect();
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
    fn rank_learns_which_part_your_picks_follow() {
        // as wide as each other, you always pick the one in Wikipedia's "In the news"
        let pairs: Vec<Pair> = (0..40)
            .map(|i| {
                let a = [2.0, 0.0, 1.0, 0.0];
                let b = [2.0, (i % 2) as f64, 0.0, 0.0];
                if i % 2 == 0 { (a, b, true) } else { (b, a, false) }
            })
            .collect();
        let w = fit_rank(&pairs).unwrap()["weights"].clone();
        assert!(w["itn"].as_f64().unwrap() > 1.0, "{w}");
        assert!(fit_rank(&pairs[..3]).is_none());
    }

    #[test]
    fn place_learns_to_pick_the_right_candidate() {
        // the right country is the one in the headlines, not the one mentioned most
        let x = vec![vec![0.0, 0.0, 1.0, 0.8, 0.0, 0.0, 0.0, 0.0], vec![1.0, 1.0, 0.0, 0.2, 0.0, 0.0, 1.0, 0.0], vec![0.0; 7].into_iter().chain([1.0]).collect()];
        let examples: Vec<_> = (0..10).map(|_| (x.clone(), 1)).collect();
        let w = learn::floats(&fit_place(&examples).unwrap()["weights"]);
        assert_eq!(best(&x, &w), 1);
    }

    #[test]
    fn the_newest_days_are_held_out() {
        let label = |s: &str| Label { kind: "rank".into(), snapshot: s.into(), a: Value::Null, b: Value::Null, answer: "a".into() };
        let labels = [label("2026-10-19T0200"), label("2026-10-25T0200"), label("2026-10-27T1400")];
        let (older, held) = split_holdout(&labels, 2);
        assert_eq!((older.len(), held.len()), (2, 1), "two days before the newest is the cut");
    }
}
