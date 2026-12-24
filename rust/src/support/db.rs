//! The database: SQLite, times as text ("YYYY-MM-DD HH:MM:SS.ffffff", UTC, so they sort),
//! JSON as text.
//! The schema is created only for a new database; an existing one is used as it is.

use anyhow::Result;
use chrono::{NaiveDate, NaiveDateTime};
use rusqlite::Connection;
use serde_json::Value;

use crate::engine::model::Time;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS articles (
	id INTEGER NOT NULL, url VARCHAR NOT NULL, source VARCHAR NOT NULL, outlet VARCHAR NOT NULL,
	title VARCHAR NOT NULL, summary VARCHAR, published DATETIME, position INTEGER, fetched DATETIME,
	spots JSON, updated DATETIME, PRIMARY KEY (id), UNIQUE (url));
CREATE INDEX IF NOT EXISTS ix_articles_source ON articles (source);
CREATE INDEX IF NOT EXISTS ix_articles_fetched ON articles (fetched);
CREATE INDEX IF NOT EXISTS ix_articles_published ON articles (published);
CREATE TABLE IF NOT EXISTS stories (
	id INTEGER NOT NULL, headline VARCHAR NOT NULL, tier VARCHAR NOT NULL, score FLOAT NOT NULL,
	outlets INTEGER NOT NULL, leads INTEGER NOT NULL, itn VARCHAR, iso VARCHAR, place VARCHAR,
	lat FLOAT, lon FLOAT, x FLOAT, y FLOAT, first_seen DATETIME, newest DATETIME,
	closed BOOLEAN NOT NULL DEFAULT 0, running BOOLEAN NOT NULL DEFAULT 0, run_id INTEGER,
	shown BOOLEAN NOT NULL DEFAULT 0, PRIMARY KEY (id));
CREATE INDEX IF NOT EXISTS ix_stories_tier ON stories (tier);
CREATE INDEX IF NOT EXISTS ix_stories_closed ON stories (closed);
CREATE INDEX IF NOT EXISTS ix_stories_running ON stories (running);
CREATE INDEX IF NOT EXISTS ix_stories_run_id ON stories (run_id);
CREATE TABLE IF NOT EXISTS itn_snapshots (
	id INTEGER NOT NULL, fetched DATETIME, items JSON NOT NULL, ongoing JSON NOT NULL, PRIMARY KEY (id));
CREATE INDEX IF NOT EXISTS ix_itn_snapshots_fetched ON itn_snapshots (fetched);
CREATE TABLE IF NOT EXISTS story_articles (
	story_id INTEGER NOT NULL, article_id INTEGER NOT NULL, PRIMARY KEY (story_id, article_id),
	FOREIGN KEY(story_id) REFERENCES stories (id) ON DELETE CASCADE,
	FOREIGN KEY(article_id) REFERENCES articles (id) ON DELETE CASCADE);
CREATE TABLE IF NOT EXISTS source_status (
	"key" VARCHAR NOT NULL, last_try DATETIME, last_ok DATETIME, items INTEGER NOT NULL, error VARCHAR,
	PRIMARY KEY ("key"));
CREATE TABLE IF NOT EXISTS day_tallies (
	day DATE NOT NULL, major INTEGER NOT NULL, headline INTEGER NOT NULL, cleared INTEGER NOT NULL,
	PRIMARY KEY (day));
CREATE TABLE IF NOT EXISTS labels (
	id INTEGER NOT NULL, kind VARCHAR NOT NULL, snapshot VARCHAR NOT NULL, a JSON NOT NULL, b JSON NOT NULL,
	answer VARCHAR NOT NULL, at DATETIME, source VARCHAR NOT NULL DEFAULT 'you', PRIMARY KEY (id));
CREATE TABLE IF NOT EXISTS papers (
	doi VARCHAR NOT NULL, journal VARCHAR NOT NULL, kind VARCHAR NOT NULL, title VARCHAR NOT NULL,
	authors JSON, abstract VARCHAR, published DATE, url VARCHAR, figure VARCHAR, free JSON, "on" VARCHAR,
	cover VARCHAR, fetched DATETIME, enriched DATETIME, ran VARCHAR, PRIMARY KEY (doi));
CREATE INDEX IF NOT EXISTS ix_labels_kind ON labels (kind);
CREATE INDEX IF NOT EXISTS ix_labels_snapshot ON labels (snapshot);
CREATE INDEX IF NOT EXISTS ix_labels_source ON labels (source);
CREATE INDEX IF NOT EXISTS ix_labels_at ON labels (at);
CREATE INDEX IF NOT EXISTS ix_papers_on ON papers ("on");
CREATE INDEX IF NOT EXISTS ix_papers_ran ON papers (ran);
CREATE INDEX IF NOT EXISTS ix_papers_published ON papers (published);
CREATE INDEX IF NOT EXISTS ix_papers_kind ON papers (kind);
CREATE INDEX IF NOT EXISTS ix_papers_journal ON papers (journal);
CREATE TABLE IF NOT EXISTS signals (
	id VARCHAR NOT NULL, source VARCHAR NOT NULL, kind VARCHAR NOT NULL, level VARCHAR NOT NULL,
	title VARCHAR NOT NULL, place VARCHAR, iso VARCHAR, lat FLOAT NOT NULL, lon FLOAT NOT NULL,
	magnitude FLOAT, started DATETIME NOT NULL, ended DATETIME NOT NULL, url VARCHAR, seen DATETIME,
	PRIMARY KEY (id));
CREATE INDEX IF NOT EXISTS ix_signals_iso ON signals (iso);
CREATE INDEX IF NOT EXISTS ix_signals_started ON signals (started);
CREATE TABLE IF NOT EXISTS questions (
	edition VARCHAR NOT NULL, state VARCHAR NOT NULL, asked DATETIME NOT NULL, market VARCHAR, event VARCHAR,
	slug VARCHAR, title VARCHAR, rule VARCHAR, source VARCHAR, subject VARCHAR, closes DATETIME,
	crowd FLOAT, volume FLOAT, news JSON, settled DATETIME, PRIMARY KEY (edition));
CREATE TABLE IF NOT EXISTS guesses (
	edition VARCHAR NOT NULL, user VARCHAR NOT NULL, chance INTEGER NOT NULL, crowd FLOAT NOT NULL,
	at DATETIME NOT NULL, PRIMARY KEY (edition, user), FOREIGN KEY(edition) REFERENCES questions (edition));
CREATE TABLE IF NOT EXISTS pages (id INTEGER NOT NULL, made DATETIME NOT NULL, body TEXT NOT NULL, PRIMARY KEY (id));
CREATE TABLE IF NOT EXISTS issues (edition VARCHAR NOT NULL, out DATETIME NOT NULL, sections JSON NOT NULL, PRIMARY KEY (edition));
CREATE TABLE IF NOT EXISTS dismissed (
	user VARCHAR NOT NULL, story_id INTEGER NOT NULL, at DATETIME NOT NULL, story JSON NOT NULL,
	snapshot VARCHAR, urls JSON, PRIMARY KEY (user, story_id));
CREATE TABLE IF NOT EXISTS reviews (
	id INTEGER NOT NULL, asker VARCHAR NOT NULL, events JSON NOT NULL, at DATETIME NOT NULL, PRIMARY KEY (id));
CREATE TABLE IF NOT EXISTS shown (
	section VARCHAR NOT NULL, "key" VARCHAR NOT NULL, edition VARCHAR NOT NULL, PRIMARY KEY (section, "key"));
"#;

/// A connection, with the schema made for a new database.
pub fn open(path: &std::path::Path) -> Result<Connection> {
    let conn = connect(path)?;
    // Write-ahead logging, kept in the file once set: the pages are read while a round writes,
    // and a round's commit is one append to the log, synced at checkpoints only, not a
    // rollback journal written and synced beside every change (the Pi's disk is an SD card).
    // The nightly backup reads it through SQLite's backup API, which takes the log in.
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.execute_batch(SCHEMA)?;
    for (table, column, kind) in ADDED {
        let has: bool = conn.query_row(&format!("SELECT count(*) FROM pragma_table_info('{table}') WHERE name = ?"), [column], |r| r.get::<_, i64>(0))? > 0;
        if !has {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
        }
    }
    Ok(conn)
}

/// Columns added to a table after databases with it were made: added to those on opening.
const ADDED: [(&str, &str, &str); 2] = [("dismissed", "snapshot", "VARCHAR"), ("dismissed", "urls", "JSON")];

/// A connection to a database whose schema is already there.
pub fn connect(path: &std::path::Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(30))?;
    // with WAL, a commit lost to a power cut is at worst the last round's, which the next makes again
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(conn)
}

/// An ISO 8601 time as the sources write them: a date, or a date and time with an optional
/// fraction and zone ("Z", "+08:00", "+0800"); a time without a zone is taken as UTC.
pub fn iso_time(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    use chrono::{FixedOffset, NaiveDate, NaiveTime, TimeZone};
    let text = text.trim();
    let (date, rest) = match text.char_indices().nth(10) {
        Some((i, c)) if c == 'T' || c == ' ' => (&text[..i], &text[i + 1..]),
        _ => (text, ""),
    };
    let d = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok().or_else(|| NaiveDate::parse_from_str(date, "%Y%m%d").ok())?;
    let (clock, zone) = match rest.find(['Z', 'z', '+', '-']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let time = if clock.is_empty() {
        NaiveTime::MIN
    } else {
        let (hms, frac) = clock.split_once(['.', ',']).unwrap_or((clock, ""));
        let parts: Vec<u32> = if hms.contains(':') {
            hms.split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?
        } else {
            (0..hms.len()).step_by(2).map(|i| hms.get(i..i + 2).and_then(|p| p.parse().ok())).collect::<Option<_>>()?
        };
        let micros = if frac.is_empty() { 0 } else { format!("{:0<6}", &frac[..frac.len().min(6)]).parse().ok()? };
        NaiveTime::from_hms_micro_opt(*parts.first()?, *parts.get(1).unwrap_or(&0), *parts.get(2).unwrap_or(&0), micros)?
    };
    let offset = match zone {
        "" | "Z" | "z" => 0,
        z => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let digits: String = z[1..].chars().filter(char::is_ascii_digit).collect();
            let h: i32 = digits.get(..2)?.parse().ok()?;
            let m: i32 = digits.get(2..4).map_or(Some(0), |m| m.parse().ok())?;
            sign * (h * 3600 + m * 60)
        }
    };
    FixedOffset::east_opt(offset)?.from_local_datetime(&d.and_time(time)).single().map(|t| t.with_timezone(&chrono::Utc))
}

thread_local! {
    static CONNECTION: std::cell::RefCell<Option<(std::path::PathBuf, Connection)>> = const { std::cell::RefCell::new(None) };
}

/// `f` with this thread's connection to `path`, opened the first time (the web server's
/// blocking threads each keep one, with its cache of prepared statements).
pub fn with<T>(path: &std::path::Path, f: impl FnOnce(&Connection) -> anyhow::Result<T>) -> anyhow::Result<T> {
    CONNECTION.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.as_ref().is_none_or(|(p, _)| p != path) {
            *slot = Some((path.to_path_buf(), connect(path)?));
        }
        f(&slot.as_ref().unwrap().1)
    })
}

/// A moment as the database stores it: UTC, to the microsecond, so text order is time order.
pub fn t(at: Time) -> String {
    at.naive_utc().format("%Y-%m-%d %H:%M:%S%.6f").to_string()
}

pub fn parse_time(s: &str) -> Option<Time> {
    for f in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M"] {
        if let Ok(n) = NaiveDateTime::parse_from_str(s, f) {
            return Some(n.and_utc());
        }
    }
    None
}

pub fn opt_time(s: Option<String>) -> Option<Time> {
    s.as_deref().and_then(parse_time)
}

pub fn date(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// JSON for a column: ", " and ": " between parts, anything past ASCII escaped (as the rows already stored are).
pub fn json_text(v: &Value) -> String {
    fn esc(s: &str, out: &mut String) {
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{08}' => out.push_str("\\b"),
                '\u{0c}' => out.push_str("\\f"),
                c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                    let mut buf = [0u16; 2];
                    for u in c.encode_utf16(&mut buf) {
                        out.push_str(&format!("\\u{u:04x}"));
                    }
                }
                c => out.push(c),
            }
        }
        out.push('"');
    }
    fn go(v: &Value, out: &mut String) {
        match v {
            Value::String(s) => esc(s, out),
            Value::Array(a) => {
                out.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    go(x, out);
                }
                out.push(']');
            }
            Value::Object(o) => {
                out.push('{');
                for (i, (k, x)) in o.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    esc(k, out);
                    out.push_str(": ");
                    go(x, out);
                }
                out.push('}');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut out = String::new();
    go(v, &mut out);
    out
}

/// Note one read of a source (SourceStatus): tried now; its count and error when `set`, and
/// answered now when it gave something (a count of None leaves the count as it was).
pub fn status(conn: &Connection, key: &str, now: Time, count: Option<usize>, error: Option<&str>, set: bool) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO source_status (\"key\", last_try, last_ok, items, error) VALUES (?1, ?2, NULL, 0, NULL) \
         ON CONFLICT(\"key\") DO UPDATE SET last_try = excluded.last_try",
        rusqlite::params![key, t(now)],
    )?;
    if let Some(n) = count {
        conn.execute("UPDATE source_status SET items = ? WHERE \"key\" = ?", rusqlite::params![n as i64, key])?;
        if n > 0 {
            conn.execute("UPDATE source_status SET last_ok = ? WHERE \"key\" = ?", rusqlite::params![t(now), key])?;
        }
    }
    if set || error.is_some() {
        conn.execute("UPDATE source_status SET error = ? WHERE \"key\" = ?", rusqlite::params![error, key])?;
    }
    Ok(())
}

/// How some sources answered a read: (status key, items, error).
pub type Report = Vec<(String, usize, Option<String>)>;

/// SourceStatus.record: several reads at once.
pub fn record(conn: &Connection, report: &Report, now: Time) -> rusqlite::Result<()> {
    for (key, n, err) in report {
        status(conn, key, now, Some(*n), err.as_deref(), true)?;
    }
    Ok(())
}

pub fn now_utc() -> Time {
    chrono::Utc::now()
}
