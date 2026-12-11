//! The loop the server runs: every FETCH_EVERY_MINUTES the news, then Dispatch if it's due, then the forecast if it's due; and the Sync button,
//! which joins a fetch already running and spares the news sites one moments after the last.

use std::sync::Mutex;

use anyhow::Result;
use chrono::Duration;
use rusqlite::Connection;

use crate::model::Time;
use crate::pyrandom::Random;
use crate::{db, dispatch, fetch, forecast, labels, page, pipeline, signals};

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
    labels::prune_snapshots(conn, now)?;
    page::publish(conn, now)?;
    Ok(result)
}

/// What a round did, for the container's log: one line, the silent feeds named.
fn round_line(report: &db::Report, r: &pipeline::RunResult, took: std::time::Duration) -> String {
    let silent: Vec<&str> = report.iter().filter(|(_, _, err)| err.is_some()).map(|(key, _, _)| key.as_str()).collect();
    let feeds = format!("{}/{} feeds", report.len() - silent.len(), report.len());
    let feeds = if silent.is_empty() { feeds } else { format!("{feeds} ({} silent)", silent.join(", ")) };
    format!("news: {feeds}, {} items ({} new), {} stories, {} on the page, {:.1}s", r.fetched, r.new, r.stories, r.shown, took.as_secs_f64())
}

/// A seed for the forecast's draw, as Python's Random() takes one from the system.
pub fn fresh_random() -> Random {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    Random::from_int(n ^ (std::process::id() as u128) << 64)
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
            let mut rng = fresh_random();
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
        let report = vec![("bbc".to_string(), 40, None), ("npr".to_string(), 0, Some("ReadTimeout".to_string()))];
        let r = pipeline::RunResult { fetched: 40, new: 3, stories: 120, shown: 10 };
        let line = round_line(&report, &r, std::time::Duration::from_millis(4120));
        assert_eq!(line, "news: 1/2 feeds (npr silent), 40 items (3 new), 120 stories, 10 on the page, 4.1s");
    }
}
