//! Situation: an open-source intelligence wall for the home stack, in Rust.
//!
//!   situation serve [--port N]       the web server and the fetch loop (FETCH_LOOP=0: no loop)
//!   situation fetch                  one round of the news now, read by the language model if it's set
//!   situation dispatch               make up today's issue now, if it isn't yet
//!   situation forecast               ask today's question and look for results
//!   situation healthcheck            exit 0 when the server's /healthz answers OK (the container's check)
//!   situation check                  what's loaded: the embedding model, the learned models, the holidays
//!   situation parity <snapshot.json> [--models DIR] [--out FILE]
//!                                    one test snapshot through the pipeline, written as
//!                                    parity/reference/ holds them (rust/tests/parity.rs)
//!   situation memory                 where the memory goes, part by part
//!   situation train ...              check and fit the learned models (tools/train.rs)
//!   situation export <news|week> ...  data for the Python tools (tools/export.rs)

mod dispatch;
mod engine;
mod geo;
mod ingest;
mod ml;
mod reader;
mod server;
mod sources;
mod support;
mod tools;

use anyhow::Result;

use dispatch::{forecast, sections};
use ml::{embed, learn};
use server::job;
use support::{cli, db, http, llm, paths, random};
use tools::{export, parity, train};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("parity") => parity::snapshot(&args),
        Some("memory") => parity::memory(&args),
        Some("export") => {
            paths::from_env(&args);
            export::run(&args)
        }
        Some("train") => {
            paths::from_env(&args);
            train::run(&args)
        }
        Some(cmd @ ("fetch" | "dispatch" | "forecast")) => {
            paths::from_env(&args);
            let conn = db::open(&paths::instance().join("situation.db"))?;
            let now = db::now_utc();
            match cmd {
                "fetch" => {
                    job::fetch_once(&conn, now)?;
                    if let Some(model) = llm::model() {
                        job::read(&conn, &model)?;
                    }
                }
                "dispatch" => println!("{}", dispatch::publish(&conn, now)?.map_or("nothing to publish".into(), |e| format!("published {e}"))),
                _ => {
                    forecast::run(&conn, now, &mut random::Random::fresh())?;
                    let mut stmt = conn.prepare("SELECT edition, state, title FROM questions ORDER BY edition DESC LIMIT 4")?;
                    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))? {
                        let (e, st, t) = row?;
                        println!("{e} {st} {}", t.unwrap_or_else(|| "(nothing eligible)".into()));
                    }
                }
            }
            Ok(())
        }
        Some("healthcheck") => {
            // the container's HEALTHCHECK: the server's /healthz answers OK
            let ok = http::get_with(&format!("http://127.0.0.1:{}/healthz", server::PORT), &[], 4).is_ok();
            std::process::exit(if ok { 0 } else { 1 })
        }
        Some("check") => {
            paths::from_env(&args);
            println!("embedding model at {}: {}", paths::embed().display(), if embed::available() { "loaded" } else { "MISSING" });
            for name in ["news", "place"] {
                println!("model {name}: {}", if learn::load(name).is_some() { "saved" } else { "none (hand rules)" });
            }
            let until = sections::holidays_until();
            let soon = until.is_none_or(|u| u < (db::now_utc() + chrono::Duration::days(365)).date_naive());
            println!("Hong Kong holidays until {}{}", until.map_or("(none)".into(), db::date),
                     if soon { ": run tools/build_holidays.py" } else { "" });
            Ok(())
        }
        Some("serve") | None => {
            paths::from_env(&args);
            server::serve(cli::arg(&args, "--port").and_then(|p| p.parse().ok()).unwrap_or(server::PORT))
        }
        Some(other) => anyhow::bail!("unknown command {other}: serve, fetch, dispatch, forecast, check or parity"),
    }
}
