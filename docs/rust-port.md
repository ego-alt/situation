# The Rust port

Situation rewritten in Rust, to the same behaviour, for the Pi's memory. Work happens on the `rust` branch; `main` keeps deploying the Python app until the cutover.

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
- `tools/` and `evaluation/` stay in Python: they run offline against the same database.

## How it maps

| Python | Rust |
|---|---|
| Flask + gunicorn | axum + tokio, one binary; the fetch loop is a task |
| Jinja | minijinja |
| SQLAlchemy | rusqlite, on the existing schema |
| feedparser | feed-rs (checked against every source's real XML) |
| requests | reqwest with rustls |
| tokenizers + potion-base-8M | the tokenizers crate (Rust already) + safetensors |
| numpy | plain vector maths (norms, dot products) |
| scipy `linkage`/`fcluster` (`cluster.py`) | kodama, or a small average-linkage |
| `holidays` (Hong Kong, lunar dates) | a JSON table made by a Python tool, refreshed yearly |
| `re` | regex, and fancy-regex for the 8 patterns with lookarounds or backreferences |
| tzdata | chrono + chrono-tz |

## Parity

Python is the reference. `parity/dump.py` runs the Python pipeline on the three test snapshots (18–20 Oct 2026), as the tests do, and writes every stage's result to `parity/reference/`: for each article whether it's news, its formats, cleaned title, headline check, country mentions and spots; every story (keyed by its articles' URLs) with its headline, tier, score, counts, place and map position; and the published page JSON. Twice: `rules/` with the hand rules, `models/` with production's learned news model (`parity/models/news.json`).

The references are deterministic: the same under different `PYTHONHASHSEED`s, so set order never leaks into the output. Each Rust stage must match its part exactly, with floats to six places.

## Phases

0. **Measure** (done): the table above; the parity references.
1. **Skeleton**: axum, `/healthz`, static files and the templates, serving the existing database read-only (the page is already published as JSON into `pages`). Checked: pages identical to Python's.
2. **The news pipeline**, in order: `text`, `news` (including the learned model), `score`, `geo`, `cluster`, `pipeline` (regroup, tiers), `situations`, `ongoing`, `page.publish`. Each gated by the references.
3. **Fetching**: `sources`, `fetch` (RSS, the Google News wires, Wikipedia's In the news and Ongoing), `signals` (GDACS, USGS).
4. **Dispatch**: `poems`, `dates`, `prints`, `birds`, `papers`, `forecast`, and the POST routes.
5. **Shadow run, then cutover**: a week beside production on a copy of the database, live feeds, not serving; compare its page and Dispatch with production's; then one deploy. Rolling back is reverting that commit.

Python's features are frozen while the port runs, so nothing has to be written twice.
