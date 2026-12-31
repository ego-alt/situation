# Situation

The day's news in the world and in Hong Kong, sorted by how far each story reaches, beside a map of where it's happening. A second tab, Dispatch, is a short daily issue.

![Situation](images/situation-2026-12.png)

![On a phone: today's stories, and a country at war](images/phone-2026-12.png)

## The news

Twenty-nine feeds are read every 15 minutes and grouped into stories. The stack's model judges how far each reaches, never how loudly it's covered. The page shows the fifteen world stories and eight Hong Kong ones with the most momentum:

> momentum = impact × the outlets reporting it, each counting half as much every 6 hours

| Impact | Weight | What it is |
|---|---|---|
| **Flash** | 3 | Grave and just happened. Priority after half a day |
| **Priority** | 2 | Reaches well beyond where it happened |
| **Routine** | 1 | Stays with one company, city or court |

A world story needs two outlets; Hong Kong's needs one. **Breaking** marks a flash or priority story three or more outlets took up within 3 hours. Sport, ceremonies and celebrity life are left out. An event and what followed it show as one running story. Notifications go out only for a breaking flash story, a Hong Kong story eight newsrooms take up within 3 hours, and typhoon signal No. 8 or black rain.

The page is made up by rules first and never waits for the model, which runs on the Mac mini: it splits stories the rules ran together, relates each new event to earlier ones, and judges impact and country. Answers are kept, and asked again only when reports join a story. How it's measured: [docs/design.md](docs/design.md).

The map tints countries with flash or priority news, shows the places a story or a war names, and has live layers for sirens, outages, GPS jamming and military aircraft (`S`, `O`, `J`, `A`).

## Dispatch

An issue at 8 each morning in Hong Kong, the last seven kept: a print, a poem, a bird, a question to forecast, and dates coming up. Sources: [docs/dispatch.md](docs/dispatch.md).

## Run it

```sh
cd rust && cargo build --release && cd ..
rust/target/release/situation serve --port 8000
```

Commands: `fetch` (a round now), `dispatch` (today's issue now), `forecast`, `check` (what's loaded), `memory`.

Tests: `cargo test --release` and `cargo clippy --release --all-targets -- -D warnings` in `rust/`, then `uv run pytest` and `uvx ruff@0.9.7 check .`

| Variable | Does |
|---|---|
| `LLM_BASE_URL`, `LLM_API_KEY`, `LLM_MODEL` | The model. Without it, world stories four outlets carry are priority and the rest hidden |
| `FETCH_EVERY_MINUTES` | Default 15 |
| `FETCH_LOOP=0` | Fetch only by command |
| `LEARNED=0` | Hand rules instead of the trained news model |
| `EMBED=0`, `EMBED_MODEL_DIR` | No matching by meaning; where the embedding model is |

Served at `/situation/` behind the [dashboard](../dashboard)'s nginx. Commits to `main` that pass CI deploy to the Pi. The Pi has 1.9 GB for everything, so memory is what the app is built around: about 55 MB after a round.

## The code

One Rust binary, `rust/src/`; each folder's `mod.rs` says what's in it: `sources.rs` (every outside source), `ingest/`, `engine/` (news, stories, impact, momentum), `geo/`, `ml/`, `dispatch/`, `reader/`, `server/`, `support/`, `tools/`. The Python in `tools/` labels news, fits the news model and builds data files.

`instance/situation.db` holds 30 days of articles and stories, the last seven issues and your answers. `instance/models/news.json` is the trained news filter.

Map from [Natural Earth](https://www.naturalearthdata.com/) (public domain); towns from [GeoNames](https://www.geonames.org/) (CC BY 4.0); embedding model potion-base-8M by minishlab (MIT); flags from flag-icons (MIT); fonts Inter, IBM Plex Mono and 昭源宋體 Chiron Sung HK (SIL OFL).
