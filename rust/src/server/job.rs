//! The loop the server runs: every FETCH_EVERY_MINUTES the news, then Dispatch and the forecast
//! if they're due, then the language model's reading of the day's events (engine/split.rs,
//! merge.rs, judge.rs, follows.rs); and the Sync button, which joins a fetch already running and spares the
//! news sites one moments after the last.

use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::Duration;
use rusqlite::Connection;

use crate::dispatch;
use crate::dispatch::forecast;
use crate::engine::model::{Item, Time};
use crate::engine::pipeline::{self, Story};
use crate::engine::tier::Tier;
use crate::engine::judge::{self, Verdict};
use crate::engine::{answers, follows, local, merge, split};
use crate::ingest::{fetch, signals};
use crate::server::{alerts, page};
use crate::support::db;
use crate::support::failure::Failure;
use crate::support::llm::{self, Model};
use crate::support::random::Random;

/// One fetch at a time: the loop and the Sync button share it.
pub static FETCHING: Mutex<()> = Mutex::new(());

fn cooldown() -> Duration {
    Duration::minutes(2)
}

/// One round of the news: the feeds and regrouping, the disaster services, forgetting
/// what's old, and the page made up again.
pub fn fetch_once(conn: &Connection, now: Time) -> Result<pipeline::RunResult> {
    // Everything a round reads, read at once (Wikipedia and the disaster services beside the
    // feeds, which is most of the wait on Sync); then written in the same order as ever.
    let started = std::time::Instant::now();
    let ((items, report), itn, signals) = std::thread::scope(|s| {
        let itn = s.spawn(fetch::fetch_itn);
        let signals = s.spawn(|| signals::read(now));
        (fetch::fetch_all(), itn.join().expect("reading In the news"), signals.join().expect("reading the disaster services"))
    });
    let result = pipeline::run(conn, &items, &itn, now)?;
    db::record(conn, &report, now)?;
    eprintln!("{}", round_line(&report, &result, started.elapsed()));
    if let Err(e) = signals::store(conn, now, signals) {
        eprintln!("signals: {e:#}");     // the disaster services are extra: the news goes on without them
    }
    pipeline::prune(conn, now)?;
    let page = page::publish(conn, now)?;
    if let Err(e) = alerts::notify(conn, now, &page) {
        eprintln!("alerts: {e:#}");     // the news goes on without them
    }
    Ok(result)
}

/// What a round did, for the container's log: one line, the silent feeds named.
fn round_line(report: &db::Report, r: &pipeline::RunResult, took: std::time::Duration) -> String {
    let silent: Vec<&str> = report.iter().filter(|(_, _, err)| err.is_some()).map(|(key, _, _)| key.as_str()).collect();
    let feeds = format!("{}/{} feeds", report.len() - silent.len(), report.len());
    let feeds = if silent.is_empty() { feeds } else { format!("{feeds} ({} silent)", silent.join(", ")) };
    format!("news: {feeds}, {} items ({} new), {} stories, {} shown, {:.1}s", r.fetched, r.new, r.stories, r.shown, took.as_secs_f64())
}

/// The rest of a round after the news: Dispatch, then the forecast, each on its own.
pub fn after_news(conn: &Connection, now: Time, rng: &mut Random) {
    match dispatch::publish(conn, now) {
        Ok(Some(edition)) => eprintln!("dispatch: published {edition}"),
        Ok(None) => {}
        Err(e) => eprintln!("making up Dispatch failed: {e:#}"),
    }
    match forecast::due(conn, now) {
        Ok(true) => {
            if let Err(e) = forecast::run(conn, now, rng) {
                eprintln!("forecast failed: {e:#}");
            }
        }
        Ok(false) => {}
        Err(e) => eprintln!("forecast failed: {e:#}"),
    }
}

/// Why a step stopped short.
const SILENT: &str = "the model didn't answer";

/// Have the model read the stories it hasn't yet, the same way for all and each step once: split
/// those that are several events, merge those told twice, judge how far each reaches, then say
/// what each follows from. Nothing is held while it's asked, so Sync goes on.
pub fn read(conn: &Connection, model: &Model) -> Result<()> {
    split(conn, model)?;
    merge(conn, model)?;
    let (world, local) = to_read(conn)?;
    judge(conn, model, "world", world, judge::RUBRIC, judge::AT_ONCE, judge::ask)?;
    judge(conn, model, "local", local, local::RUBRIC, local::AT_ONCE, local::ask)?;
    follows(conn, model)
}

/// The world's stories for the model to read, and Hong Kong's.
fn to_read(conn: &Connection) -> Result<(Vec<Story>, Vec<Story>)> {
    Ok(pipeline::to_read(conn, db::now_utc())?.into_iter().partition(|s| s.tier != Tier::Local))
}

/// Tier the stories by what the model has said since, and make the page up again.
fn apply(conn: &Connection) -> Result<()> {
    let _held = FETCHING.lock().unwrap_or_else(|p| p.into_inner());
    let now = db::now_utc();
    pipeline::regroup(conn, now)?;
    page::publish(conn, now)?;
    Ok(())
}

fn items(conn: &Connection, story: &Story) -> Result<Vec<Item>> {
    Ok(story.reports(&pipeline::articles_by_id(conn, &story.articles)?))
}

/// Cut apart the stories that are several events. What it said before failing counts.
fn split(conn: &Connection, model: &Model) -> Result<()> {
    let answers = answers::load(conn, Some(model), split::RUBRIC)?;
    let mut stories = pipeline::to_read(conn, db::now_utc())?;
    stories.retain(|s| s.articles.len() > 1 && !split::settled(&s.articles, &answers));
    let (mut asked, mut cut) = (0, 0);
    let outcome = stories.iter().try_for_each(|s| {
        let answer = split::ask(model, &items(conn, s)?).context(SILENT)?;
        asked += 1;
        cut += usize::from(answer.len() > 1);
        answers::save(conn, model, split::RUBRIC, &answer, None, db::now_utc())
    });
    if asked > 0 {
        eprintln!("split: {asked} stories read, {cut} cut");
    }
    if cut > 0 {
        apply(conn)?;
    }
    outcome
}

/// Join the stories told twice: a call for the world's headlines and one for Hong Kong's, when
/// there's a new one among them.
fn merge(conn: &Connection, model: &Model) -> Result<()> {
    let answers = answers::load(conn, Some(model), merge::RUBRIC)?;
    let (world, local) = to_read(conn)?;
    let mut changed = false;
    for (whose, stories) in [("world", world), ("local", local)] {
        if stories.iter().all(|s| merge::settled(&s.articles, &answers)) {
            continue;
        }
        let told: Vec<merge::Told> = stories.into_iter().map(|s| (s.headline, s.articles)).collect();
        let Some(answer) = merge::ask(model, &told).context(SILENT)? else {
            eprintln!("merge: {whose}, {} stories read, no answer", told.len());
            continue;
        };
        answers::save(conn, model, merge::RUBRIC, &answer, None, db::now_utc())?;
        let joined = told.len() - answer.len();
        eprintln!("merge: {whose}, {} stories read, {joined} joined to others", told.len());
        changed |= joined > 0;
    }
    if changed {
        apply(conn)?;
    }
    Ok(())
}

/// Ask what each event the page would show follows from, those not asked about yet, beside the
/// window's others: a call for the world's and one for Hong Kong's.
fn follows(conn: &Connection, model: &Model) -> Result<()> {
    let readings = answers::readings(conn, Some(model), follows::RUBRIC)?;
    let (world, local) = to_read(conn)?;
    let mut changed = false;
    for (whose, mut stories) in [("world", world), ("local", local)] {
        stories.retain(pipeline::shown_alone);
        stories.sort_by_key(|s| (s.first_seen, s.id));
        let new: Vec<usize> = (0..stories.len()).filter(|&n| !follows::settled(&stories[n].articles, &readings)).collect();
        if new.is_empty() {
            continue;
        }
        let when = |s: &Story| s.first_seen.map(|at| at.format("%m-%d %H:%M ").to_string()).unwrap_or_default();
        let told: Vec<merge::Told> = stories.into_iter().map(|s| (format!("{}{}", when(&s), s.headline), s.articles)).collect();
        let Some((asked, links)) = follows::ask(model, &told, &new).context(SILENT)? else {
            eprintln!("follows: {whose}, {} new of {}, no answer", new.len(), told.len());
            continue;
        };
        answers::save(conn, model, follows::RUBRIC, &asked, Some(&links), db::now_utc())?;
        eprintln!("follows: {whose}, {} new of {}, {} follow another", new.len(), told.len(), links.len());
        changed = true;
    }
    if changed {
        apply(conn)?;
    }
    Ok(())
}

type Ask = fn(&Model, &[Vec<Item>]) -> Result<Vec<Verdict>, Failure>;

/// Judge the stories a rubric hasn't yet, `at_once` to a call. What it said before failing counts.
fn judge(conn: &Connection, model: &Model, whose: &str, mut stories: Vec<Story>, rubric: &str, at_once: usize, ask: Ask) -> Result<()> {
    let verdicts = judge::load(conn, Some(model), rubric)?;
    stories.retain(|s| !judge::settled(&s.articles, &verdicts));
    let mut judged = 0;
    let outcome = stories.chunks(at_once).try_for_each(|some| {
        let events = some.iter().map(|s| items(conn, s)).collect::<Result<Vec<_>>>()?;
        let said = ask(model, &events).context(SILENT)?;
        judged += said.len();
        said.iter().try_for_each(|verdict| judge::save(conn, model, rubric, verdict, db::now_utc()))
    });
    if judged > 0 {
        eprintln!("judge: {judged} {whose} stories judged");
        apply(conn)?;
    }
    outcome
}

/// "fetched", "joined" (one was running: this waited for it) or "recent".
pub fn sync_now(conn: &Connection) -> Result<&'static str> {
    let _held = match FETCHING.try_lock() {
        Ok(g) => g,
        Err(_) => {
            let _wait = FETCHING.lock().unwrap_or_else(|p| p.into_inner());
            return Ok("joined");
        }
    };
    let now = db::now_utc();
    if pipeline::last_fetch_ok(conn)?.is_some_and(|last| now - last < cooldown()) {
        return Ok("recent");
    }
    fetch_once(conn, now)?;
    Ok("fetched")
}

/// Give the round's peak back to the system: glibc keeps freed memory for the process.
fn trim() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim only returns free memory to the system
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The background loop, on its own thread.
pub fn start(db_path: std::path::PathBuf) {
    let minutes: u64 = std::env::var("FETCH_EVERY_MINUTES").ok().and_then(|m| m.parse().ok()).unwrap_or(15);
    std::thread::Builder::new()
        .name("situation-fetch".into())
        .spawn(move || {
            let mut rng = Random::fresh();
            loop {
                match db::open(&db_path) {
                    Ok(conn) => {
                        {
                            let _held = FETCHING.lock().unwrap_or_else(|p| p.into_inner());
                            if let Err(e) = fetch_once(&conn, db::now_utc()) {
                                eprintln!("fetch failed: {e:#}");
                            }
                        }
                        after_news(&conn, db::now_utc(), &mut rng);
                        trim();
                        if let Some(model) = llm::model()
                            && let Err(e) = read(&conn, &model)
                        {
                            eprintln!("judge: {e:#}");
                        }
                        trim();
                    }
                    Err(e) => eprintln!("can't open the database: {e:#}"),
                }
                std::thread::sleep(std::time::Duration::from_secs(minutes * 60));
            }
        })
        .expect("the fetch loop's thread");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_round_is_one_line_naming_the_silent_feeds() {
        let report = vec![("bbc".to_string(), 40, None), ("npr".to_string(), 0, Some("timeout".to_string()))];
        let r = pipeline::RunResult { fetched: 40, new: 3, stories: 120, shown: 10 };
        let line = round_line(&report, &r, std::time::Duration::from_millis(4120));
        assert_eq!(line, "news: 1/2 feeds (npr silent), 40 items (3 new), 120 stories, 10 shown, 4.1s");
    }
}
