# The Rust port

Situation rewritten in Rust, to the same behaviour, for the Pi's memory: a record of how it was done. It has served the Pi since 29 Nov 2026. On 11 Dec 2026 the Python engine went too: training and evaluation are `situation train`, and the Python left (`tools/`) labels with Claude and fits the news model on what `situation export` writes. Where this says Python, it's the app as it was.

## Why

The Python worker sits at about 350 MB on the Pi (measured 29 Nov 2026, nine hours after a restart, nothing in swap): that's its working size, not a leak. The Pi has 1.9 GB for six apps. The target is under 80 MB.

Phase 0, on a copy of the live database (Mac, x86_64), after one regroup and publish:

| Step | Memory | Added |
|---|---|---|
| Python itself | 12 MB | |
| numpy, scipy, tokenizers | 52 MB | +40 |
| Flask, SQLAlchemy, feedparser, requests, holidays | 86 MB | +34 |
| situation's modules, the app | 92 MB | +6 |
| embedding model (potion-base-8M) | 104 MB | +12 |
| gazetteer tables (`geo.py`) | 146 MB | +42 |
| one regroup pass | 196 MB | +50 |
| publishing, a second pass | 202 MB | +6 |

The rest of the 350 MB on the Pi is fetching, Dispatch, the forecast and caches filling over hours. In Rust the libraries are a few MB and the data is stored compactly, so 50–70 MB is the estimate.

## What doesn't change

- Behaviour: every story, tier, issue and page as the Python app makes them. The tuned heuristics are the product.
- The home-stack contract: port 8000, `/healthz`, `instance/` as the data folder, uid 10001, `homestack.toml`.
- The database: the same `situation.db` and schema, so there's no migration and the Python tools keep working on it.
- `static/` (JS, CSS, map, fonts) and, near enough, `templates/` (minijinja reads Jinja).
- (Then) `tools/` and `evaluation/` stayed in Python: they ran offline against a copy of the same database, and leaned on scikit-learn, numpy and the Claude SDK, so there's nothing to gain in porting them. `flask train`, `evaluate` and `dropped` became `tools/train.py`, checked to print the same reports and fit the same models on the Pi's labels.

## How it maps

| Python | Rust |
|---|---|
| Flask + gunicorn | axum + tokio, one binary; the fetch loop is a task |
| Jinja | minijinja |
| SQLAlchemy | rusqlite, on the existing schema |
| feedparser | a small reader of its own (`rust/src/ingest/feed.rs`), with feedparser's rules where Situation leans on them |
| requests | reqwest with rustls (ring, so no C toolchain or cmake for the Pi) |
| tokenizers + potion-base-8M | `rust/src/ml/wordpiece.rs`, uncased BERT written out (the same pieces as the tokenizers library for all 24,979 articles and a set of awkward strings), + the safetensors file mapped |
| numpy | plain vector maths (norms, dot products) |
| scipy `linkage`/`fcluster` (`cluster.py`) | kodama, or a small average-linkage |
| `holidays` (Hong Kong, lunar dates) | `data/holidays-hk.json`, written by `tools/build_holidays.py` (to 2038; `situation check` says when it runs short) |
| `random.Random` (Dispatch's rotation) | `rust/src/support/random.rs`: SplitMix64, seeded by the edition's SHA-256 (was CPython's Mersenne Twister, kept while the two apps had to agree) |
| `journals.py`'s word patterns | `rust/src/sources/journals.rs`, written once from it and edited there now |
| `re` | regex, and fancy-regex for the patterns with lookarounds (the journals' fields, `clean`'s reference numbers) |
| tzdata | chrono + chrono-tz |

## Parity

Python was the reference. `parity/dump.py` ran the Python pipeline on the three test snapshots (18–20 Oct 2026), as the tests do, and wrote every stage's result to `parity/reference/`: for each article whether it's news, its formats, cleaned title, headline check, country mentions and spots; every story (keyed by its articles' URLs) with its headline, tier, score, counts, place and map position; and the published page JSON. Twice: `rules/` with the hand rules, `models/` with production's learned news model (`parity/models/news.json`).

The references are deterministic: the same under different `PYTHONHASHSEED`s, so set order never leaks into the output. Each Rust stage must match its part exactly, with floats to six places. They're frozen now, the port's regression tests (`rust/tests/parity.rs`); a deliberate change to the pipeline means writing them again from `situation parity`. The scripts that made them and the tape harness below (`parity/dump.py`, `parity/live.py`, `parity/compare.py`, `situation parity-db`, `parity-live`) went with the Python app; they're in the history at 695309b.

## Phases

0. **Measure** (done): the table above; the parity references.
1. **Serving** (done, `rust/src/server/web/`, `rust/src/dispatch/`): `/`, `/api/situation` (with its ETag and 304s), `/api/country/<iso>`, `/dispatch`, `/dispatch/<edition>`, `/api/dispatch`, `/healthz`, `/favicon.ico` and static files asked for by their contents, from the existing database, read-only. Checked against the Python server on a copy of the live database: every JSON route the same, the pages' markup the same byte for byte (minijinja escapes as MarkupSafe does), their embedded data the same. The routes that change things (`/api/sync`, `/api/forecast`, `/label`) answer 501 until phases 3 and 4.
2. **The news pipeline** (done, `rust/src/`): `text`, `news` with the learned model and the embeddings, `score`, `geo`, `cluster`, `pipeline` (store, regroup, carry-over, tiers, tally), `situations`, `ongoing`, `page.publish`. Checked:
   - the three snapshots, hand rules and production's model: every article's news call, formats, cleaned title and places, every story and the page identical (`cargo test`, `rust/tests/parity.rs`);
   - one regrouping on a copy of the live database (29 Nov, 1,270 stories, 23 running): every story, id and running-story link, and the page, identical (`parity/dump.py --db` against `situation parity-db`); a second round 20 minutes on, each on its own database, identical; and the Python app's round on the database the port wrote, identical too, so the two can share a database.
3. **Fetching** (done): `rust/src/ingest/feed.rs` and `rust/src/ingest/fetch.rs` (the feeds, the Google News wires, Wikipedia's In the news and Ongoing), `rust/src/ingest/signals.rs` (GDACS, USGS), `rust/src/server/job.rs` (the server's loop and the Sync button), `rust/src/support/http.rs`.
4. **Dispatch** (done): `rust/src/dispatch/papers.rs`, `rust/src/dispatch/sections/` (the print, the poem, the bird, the dates, and what each has run), `rust/src/dispatch/` (making the issue up), `rust/src/dispatch/forecast/` (asking, settling, answering), `rust/src/reader/labels.rs` (/label), and the routes that change things: `/api/sync`, `/api/forecast/<edition>`, `/label`, `/api/label`.

   Phases 3 and 4 read the network, so they're checked on a tape (`parity/live.py`): one round of the server's loop (the news, the disaster services, the page, then Dispatch and the forecast) recorded once from the Python app, live, every answer kept; then the Python app replayed on the tape is the reference, and the port replayed on the same tape must write the same tables. Two rounds, each on a copy of the live database:
   - 29 Nov, 08:37 UTC, the day's issue undone: 91 answers; all 12 tables identical (24,989 articles, 1,235 stories, the page, 30 source statuses, the issue with all five sections, the question chosen and an older one settled, what each section ran).
   - 29 Nov, 09:23 UTC, the papers and signals wiped as well, so everything is read afresh: 180 answers, among them 66 publisher pages, Crossref, Elsevier's figure checks and the cover story; all tables identical again (224 papers stored, 6 figures, 27 commentaries tied to their papers, 4 signals).

   And by hand, both servers on the same database with the tape answering for Polymarket: a forecast answer (and six bad ones) give the same responses and the same guesses; Dispatch's page after answering is the same byte for byte; the label questions the port asks are among Python's, story for story. The port's own loop on the tape made the issue up and asked its question; one live round reached all 19 feeds.
5. **Cutover** (done, 29 Nov 2026): deployed straight after the tape rounds, without the week's shadow run; the Pi's deploy timer rolls back a release that fails its health check. Then the Python app's serving half was deleted (Flask, the fetchers, Dispatch, the forecast, the page and their tests).

## Matching Python, where it took care

The thresholds sit on exact numbers, so the port copied CPython 3.11 where it mattered (then `py.rs`; the behaviour is kept, in `rust/src/support/common.rs`, without the Python names):

- Dicts and Counters keep insertion order, and the TF-IDF and cosine sums run in it: the port's maps are `IndexMap`s, so the float sums are the same, bit for bit. `max()` and `most_common()` take the first of the largest; `sorted()` is stable.
- `round()` rounds the exact binary value half to even (Rust's formatting does the same); `x ** 0.5` and `phi ** 5` are C's `pow()`, so `powf`, not `sqrt` or `powi`. Python 3.12's `sum()` compensates; 3.11's doesn't, so moving the Python app to 3.12 would change the references.
- Python's `$` also matches before a final newline (`\n?\z` here); `str.split()` and `isspace()` count U+001C–U+001F as space, which Rust's `is_whitespace` doesn't.
- SQLAlchemy reloads a story once a regrouping lets go of it, so the page sees a story's articles in `story_articles` key order (article id), not the group's: the port reads them that way.
- New stories get the ids SQLite would give them in SQLAlchemy's order: the new events inserted, then the stories that left the window deleted, then each new running story.
- Where `situations.py` iterated a Python set, the order followed string hashes, so Python itself wasn't fixed there (ties only); the port uses sorted order. (`situations.py` has since gone: nothing offline used it.)
- The embeddings: numpy sums a text's pieces in f32 and divides by the f32 norm; BLAS orders its dot products its own way, so meaning likeness agrees to about 1e-7, which only matters right at a threshold. None of the checks above hit one.

Not ported: grouping by meaning (`cluster.by_meaning`, switched on by `instance/models/meaning.json`), which isn't deployed; with that file present the port says so and keeps to the rules.

## Memory and speed

On the Mac, after the cleanup (`situation memory` shows where it goes, part by part):

| | Rust | Python |
|---|---|---|
| serving pages, before any round | 12 MB | 98 MB |
| one regrouping and the page, live database | peak 63 MB, 1.4 s | peak 202 MB, 8 s |
| a whole round of the loop (news, Dispatch, forecast) | 5 s | |
| the server after a round | 54 MB of its own; 96 MB counting the embedding file's pages | 350 MB on the Pi |

What it keeps: the fortnight's word counts, a day each (7 MB, as Python's `_days`), the gazetteer (about 4 MB: one array of places, the names and codes borrowed from the file built into the binary), the countries and their pattern (3 MB), the tokenizer's vocabulary, the last page and its ETag, SQLite's page caches. The embedding file is mapped, not read: scoring a round's articles touches most of its 30 MB, but those are clean file pages the system takes back when it needs them.

What made the difference:
- Polymarket's event pages come to about 100 MB of JSON a round: each event is read as only the fields the choosing looks at and judged as its page comes in (a whole round peaked at 395 MB before; the forecast alone now at 58).
- The tokenizers library took 16 MB to load a 680 KB vocabulary; the tokenizer written out takes 5. With it went 49 of the 274 crates the port built.
- The gazetteer as a map of owned rows took 22 MB.
- The fortnight's word counts are worked out once an hour, each whole day once, as Python does; the port counted all fourteen days every round.
- The server keeps one SQLite connection per worker thread (it opened one per request and ran the schema each time), reads the page again only when it's been made again, and on Linux hands a round's peak back to the system (`malloc_trim`). The feeds are read by a pool of eight, as Python's are, not in batches of eight.
- mimalloc did worse than the system allocator (157 MB at peak, 133 MB after a round).

## Running it

From the repo root (the binary finds `static/`, `templates/` and `data/` there):

```sh
cargo build --release --manifest-path rust/Cargo.toml
./rust/target/release/situation serve --port 8000        # instance/situation.db, or SITUATION_INSTANCE=<folder>
./rust/target/release/situation check                    # the embedding model and the learned models it found
./rust/target/release/situation fetch                    # a round of the news now (also dispatch, forecast)
./rust/target/release/situation parity parity/snapshots/snapshot-2026-10-18.json --out out.json   # one snapshot, as parity/reference/ holds them
cargo test --release --manifest-path rust/Cargo.toml     # the parity tests
```
