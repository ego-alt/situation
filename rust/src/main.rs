//! Situation: an open-source intelligence wall for the home stack, in Rust.
//!
//!   situation serve [--port N]       the web server and the fetch loop (FETCH_LOOP=0: no loop)
//!   situation fetch                  one round of the news now (flask fetch)
//!   situation dispatch               make up today's issue now, if it isn't yet (flask dispatch)
//!   situation forecast               ask today's question and look for results (flask forecast)
//!   situation healthcheck            exit 0 when the server's /healthz answers OK (the container's check)
//!   situation check                  what's loaded: the embedding model, the learned models, the holidays
//!   situation parity <snapshot.json> [--models DIR] [--out FILE]
//!                                    one test snapshot through the pipeline, written as
//!                                    parity/dump.py writes the Python app's, to compare
//!   situation parity-db <db copy> --now <ISO> [--models DIR] --out FILE
//!                                    one regrouping on a copy of a real database
//!   situation parity-live <work dir> one round of the server's loop on the tape parity/live.py
//!                                    recorded, on <work>/rust.db
//!   situation memory                 where the memory goes, part by part



mod cluster;
mod db;
mod dispatch;
mod embed;
mod feed;
mod geo;
mod fetch;
mod forecast;
mod http;
mod job;
mod journals;
mod labels;
mod learn;
mod model;
mod news;
mod ongoing;
mod page;
mod paths;
mod pipeline;
mod projection;
mod py;
mod score;
mod signals;
mod situations;
mod sources;
mod text;
mod papers;
mod parity;
mod pyjson;
mod pyrandom;
mod sections;
mod web;
mod wordpiece;

use std::path::PathBuf;

use anyhow::Result;

pub fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

pub fn root() -> PathBuf {
    std::env::var_os("SITUATION_ROOT").map(PathBuf::from).unwrap_or_else(|| {
        // the repo when run from rust/, else the folder the binary is in
        let here = std::env::current_dir().unwrap();
        if here.join("static").is_dir() { here } else { here.parent().map(PathBuf::from).unwrap_or(here) }
    })
}

pub fn init(args: &[String]) {
    let root = root();
    let instance = std::env::var_os("SITUATION_INSTANCE").map(PathBuf::from).unwrap_or_else(|| root.join("instance"));
    paths::init(root, instance, arg(args, "--models").map(PathBuf::from));
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("parity") => parity::snapshot(&args),
        Some("parity-db") => parity::database(&args),
        Some("parity-live") => parity::live(&args),
        Some("memory") => parity::memory(&args),
        Some(cmd @ ("fetch" | "dispatch" | "forecast")) => {
            init(&args);
            let conn = db::open(&paths::instance().join("situation.db"))?;
            let now = db::now_utc();
            match cmd {
                "fetch" => {
                    let r = job::fetch_once(&conn, now)?;
                    println!("{{'fetched': {}, 'new': {}, 'stories': {}, 'shown': {}}}", r.fetched, r.new, r.stories, r.shown);
                }
                "dispatch" => println!("published: {}", dispatch::publish(&conn, now)?.unwrap_or_else(|| "None".into())),
                _ => {
                    forecast::run(&conn, now, &mut job::fresh_random())?;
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
            let ok = http::get_with("http://127.0.0.1:8000/healthz", &[], 4).is_ok();
            std::process::exit(if ok { 0 } else { 1 })
        }
        Some("check") => {
            init(&args);
            println!("embedding model at {}: {}", paths::embed().display(), if embed::available() { "loaded" } else { "MISSING" });
            for name in ["news", "rank", "place", "meaning"] {
                println!("model {name}: {}", if learn::load(name).is_some() { "saved" } else { "none (hand rules)" });
            }
            let until = sections::holidays_until();
            let soon = until.is_none_or(|u| u < (db::now_utc() + chrono::Duration::days(365)).date_naive());
            println!("Hong Kong holidays until {}{}", until.map_or("(none)".into(), db::date),
                     if soon { ": run tools/build_holidays.py" } else { "" });
            Ok(())
        }
        Some("serve") | None => {
            init(&args);
            web::serve(arg(&args, "--port").and_then(|p| p.parse().ok()).unwrap_or(8000))
        }
        Some(other) => anyhow::bail!("unknown command {other}: serve, fetch, dispatch, forecast, check or parity"),
    }
}
