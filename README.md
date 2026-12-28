# Situation

The day's news in the world and in Hong Kong, sorted by how far each story reaches, beside a map of where it's happening. A second tab, Dispatch, is a short daily issue to read.

![Situation](images/situation-2026-12.png)

<p>
  <img src="images/headline-2026-12.png" alt="A headline open: every outlet's own version, and the map at the place it names" width="49%">
  <img src="images/country-2026-12.png" alt="Ukraine picked: its card, its stories, and every place its war's reports named this week" width="49%">
</p>

![On a phone: today's stories, and a country at war](images/phone-2026-12.png)

## The news

Twenty-nine feeds are read every 15 minutes and grouped into stories. The stack's language model sorts them by how far they reach, never by how loudly they're covered.

It reads as a front page: **World**, then **Hong Kong**, each in the order of its momentum: the fifteen world stories with the most, and Hong Kong's eight.

> momentum = impact × the outlets reporting it, each counting half as much every 6 hours

| Impact | Weight | What it is |
|---|---|---|
| **Flash** (amber) | 3 | Grave and just happened: a war, a coup, a disaster a whole country stops for. Priority after half a day. |
| **Priority** (blue) | 2 | Reaches well beyond where it happened: world affairs, a landmark ruling, a giant company banned, a real breakthrough. |
| **Routine** (grey) | 1 | Real news that stays with one company, city or court. It never leads while something that reaches further is moving. |

A story climbs as outlets pick it up and sinks once they stop. **Breaking** marks a flash or priority story that three or more outlets have just taken up, within 3 hours. Sport, ceremonies and celebrity life are left out. A world story needs two outlets; Hong Kong's is in Chinese, from its newsrooms and the Observatory.

- **Stories** carry a second newsroom's headline (Hong Kong's, how the story begins) and a line of their last 24 hours, with a mark for when each outlet reported. They open to every outlet's headline and link. Many small events that are part of one thing, like an election night, show as one running story, and so does an event with what followed it, like a strike and the reactions to it. Opened, each of its headlines shows with its own outlets; Grouped and Separate at the list's top switch between running stories and their headlines on their own.
- **Signals** are disaster alerts and strong earthquakes, often seen before the news.
- **Your list**: tap a section's bar to fold it, swipe a headline away (with Undo), and see what's *new* or *updated* since your last visit.
- **Honest about itself**: the page says when its news is old, a feed has gone quiet or you're signed out.
- **Notifications, rarely**: a flash story the moment it's breaking, a Hong Kong story eight of its newsrooms take up within three hours, and typhoon signal No. 8 or higher or black rain. Each comes once, through the dashboard to the Home stack phone app, which collects them every quarter of an hour and opens the story.

## How a story gets on the page

```mermaid
flowchart TD
    feeds["<b>29 news feeds</b><br>every 15 minutes"]
    feeds --> news["<b>Is it news?</b>"]
    news --> group["<b>Group by event</b>"]
    group --> split["<b>LLM 1 · Split</b><br>more than one event?"]
    split --> merge["<b>LLM 2 · Merge</b><br>told twice? follows?"]
    merge --> judge["<b>LLM 3 · Judge</b><br>how far it reaches"]
    judge --> running["<b>Running stories</b><br>one topic, or one thread"]
    running --> order["<b>Momentum</b><br>impact × coverage"]
    order --> page["<b>The page</b>"]
    classDef llm fill:#1f4e8c,stroke:#1f4e8c,color:#ffffff
    class split,merge,judge llm
```

Blue is the language model, on the Mac mini. Everything else runs on the Pi.

Every story takes the same steps, whether or not it ends up on the page. Only what suits the news itself differs:

| Step | World | Hong Kong |
|---|---|---|
| **Is it news?** | A small trained model | A list of what isn't, such as podcasts |
| **Group** | By shared words, over 48 hours | By shared characters, over 24 hours |
| **Go on to the model** | With two outlets | With one |
| **Split** | One call a story with two reports or more | The same |
| **Merge** | One call for all the headlines | The same |
| **Judge** | Reach in the world, and the country: one call a story | Reach in the city: one call for every 40 |
| **Running stories** | Found | Not looked for |

A list is merged again only when there's a new story in it, and a story is read again only when reports join it. The page never waits for the model: it's made up by the rules first, then again with the answers, which are kept for the next rounds. It only sorts: every headline is an outlet's own.

## The map

- **Countries** with FLASH or PRIORITY news are tinted amber or blue. Tap one for its card and its stories; *Show all* goes back.
- **Close up**, regions and cities appear, and an open story shows the places it names.
- **A country at war** shows every place the week's reports of it name, bigger the more often. That's where the reporting is, not a verified front line.
- **Live layers**: sirens, internet outages, GPS jamming and military aircraft (`S`, `O`, `J`, `A`).

## Dispatch

An issue comes out at 8 each morning in Hong Kong, under a woodcut of the Pearl River and that night's sky. The last seven are kept.

- **A print**, Japanese or Chinese, with what its museum says of it.
- **A poem** from 唐詩三百首 or 宋詞三百首, or now and then a passage of 古文觀止 with notes.
- **A bird**, one of the thousand or so best known.
- **A question** about the world: give your chance of Yes, then see how you and the crowd did.
- **Dates** coming up: public holidays, World Cup climbing, the UFC.

How each is chosen, and its sources: [`docs/dispatch.md`](docs/dispatch.md).

## Run it

```sh
cd rust && cargo build --release && cd ..
rust/target/release/situation serve --port 8000   # http://127.0.0.1:8000
```

| Command | Does |
|---|---|
| `situation fetch` | One round of the news now |
| `situation dispatch` | Make up today's issue now |
| `situation forecast` | Ask today's question and look for results |
| `situation check` | What's loaded |
| `situation memory` | Where the memory goes |

Tests and lint: `cargo test --release` and `cargo clippy --release --all-targets -- -D warnings` in `rust/`, then `uv run pytest` and `uvx ruff@0.9.7 check .`

### Settings

| Variable | Does |
|---|---|
| `LLM_BASE_URL`, `LLM_API_KEY`, `LLM_MODEL` | The language model. Without it, world stories four outlets carry are PRIORITY and the others aren't shown, and Hong Kong's all weigh the same. |
| `FETCH_EVERY_MINUTES` | How often to fetch (default 15) |
| `FETCH_LOOP=0` | Fetch only by command |
| `LEARNED=0` | Hand rules instead of the trained news model |
| `EMBED=0` | No matching by meaning |
| `EMBED_MODEL_DIR` | Where the embedding model is |

## Home stack

Served at `/situation/` behind the [dashboard](../dashboard)'s nginx, set up in `homestack.toml`. Commits to `main` that pass CI deploy to the Pi on their own. The stack's MCP server reads the news and Dispatch for assistants.

The Pi has 1.9 GB for everything, so memory is what the app is built around: it holds about 55 MB after a round.

## The code

One Rust binary, `rust/src/`. Each folder's `mod.rs` says what's in it.

```
sources.rs  what's read from outside: the outlets, every other service
ingest/     reading it: feeds, Wikipedia, disasters, the live layers
engine/     the news: is it news, which story, how far it reaches, where it stands
geo/        countries, places, time zones, the map's projection
ml/         the embedding and the learned news model
dispatch/   the daily issue
reader/     what you swipe away
server/     the routes, the page's data, the fetch loop
support/    plumbing: http, the language model, the database
tools/      run on the Mac: measuring, training, the parity tests
```

The Python in `tools/` labels news, fits one model and builds the data files. How stories are sorted and measured, and what's next: [`docs/design.md`](docs/design.md).

## Data

`instance/situation.db` holds 30 days of articles and their stories, the last seven issues, and your answers. `instance/models/news.json` is the one model we train: it drops opinion, video and round-ups before grouping.

Sources and licences: map from [Natural Earth](https://www.naturalearthdata.com/) (public domain); towns from [GeoNames](https://www.geonames.org/) (CC BY 4.0); embedding model potion-base-8M by minishlab (MIT); flags from flag-icons (MIT); fonts Inter, IBM Plex Mono and 昭源宋體 Chiron Sung HK (SIL OFL). `tools/build_map.py` and `tools/build_regions.py` build the map files.
