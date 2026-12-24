# Situation

An open-source intelligence wall for the home stack: the world map with the countries in today's major stories lit up, and only the headlines that clear a high bar.

![Situation](images/situation-2026-10.png)

<p>
  <img src="images/headline-2026-10.png" alt="A headline open: the map goes to the places it names, the French riots in Paris, Lyon, Limoges and Marseille" width="49%">
  <img src="images/active-situation-2026-10.png" alt="An active situation, the Russo-Ukrainian war: every place named there this week" width="49%">
</p>

![On a phone: today's stories, a country, and an active situation](images/phone-2026-10.png)

## Features

- **The map** is the centrepiece. Each country with news is tinted, amber for FLASH and blue for PRIORITY, and named on the map; close up, cities in the news are small dots. Tap a country to see its stories. The map uses the Patterson projection, so countries keep their familiar shapes, and fills the screen edge to edge.
- **Zoom in on a place.** Pinch, scroll or tap a country to zoom: regions and cities appear, and stories show as the places they name, such as the cities of the French riots. Tap an active situation to see every place named there in the past week, bigger the more often and fading with age. That shows where the reporting is, which isn't a verified front line.
- **The map follows what you pick.** A country, a place or an active situation filters the list and zooms the map to it; *Show all* brings back both. Moving the map yourself never changes the list, and *World* only zooms out.
- **A high bar.** Sixteen newsrooms on four continents, the AP and Reuters wires among them, are read every 15 minutes and grouped by event. A story is shown only when several independent newsrooms carry it, or Wikipedia's editors put it "In the news", which catches what these outlets under-cover. A normal day shows five to ten stories out of several hundred, and never more than ten.
- **Two tiers.** FLASH: the lead story on several front pages at once, or new on Wikipedia's "In the news" (for its first day) and carried by four or more outlets. PRIORITY: carried by four or more outlets (three if one leads with it); Hong Kong, Taiwan, China and the UK get a lower bar.
- **Today's news first.** A story fades from when it broke (full strength for 8 hours, then halving every 12) unless several outlets are still writing about it, so yesterday's big story yields to tonight's. Sport and entertainment stay below the bar.
- **Running stories.** An election night, a disaster's aftermath, a summit: many events that are each small but part of one thing. Situation spots them from the news itself (the words their coverage suddenly uses, across many outlets and events, kept to one country) and shows each once, with its biggest developments under it, and FLASH while several are breaking at once. An election is one item with its calls under it, instead of a scatter of race results.
- **Signals.** What disaster monitors see, often before the news: GDACS's orange and red alerts for earthquakes, cyclones, eruptions and floods, and USGS earthquakes of magnitude 6.5 or more (or with damage expected, or a tsunami). Each is a thin coral ring on the map and a line in its own short section, shown while it happens and for two days after; when the news covers it, the story says how long before the first report it was seen.
- **Active situations.** Wikipedia's "Ongoing" list (wars, offensives, outbreaks), each with its latest development that more than one outlet carries.
- **Swipe away what you don't care about.** Swipe a headline right to left (or press Delete on it) and it leaves your list and the map, with Undo in its place for a few seconds. Each is kept on the server with the story as it was shown (`dismissed`), as what you weren't interested in.
- **What's new since you last looked.** Stories you haven't seen are marked *new*, and those whose headline has moved on *updated*; opening one clears it. It's kept on your device, and a first visit marks nothing.
- **Honest about itself.** If the news on screen is old, the server can't be reached or you've been signed out, the page says so; a feed that has gone quiet shows in the status bar.
- **Regions as areas.** Close up, a region in the news (Alberta, the Donetsk region) is tinted as its outline; cities stay dots.
- **Country cards.** Tap a country for its capital, leader, local time and when it was last in the news.
- **Local time.** Each story shows when its latest report came on the clocks where it's happening, when they differ from yours.
- **Sources a tap away.** Open a story to see every outlet's own headline and link; the map goes to the places it names, and back when you close it.
- **Phone-first.** The map on top, the list under it.
- **To assistants.** The home stack's MCP server reads the news and the day's issue for an assistant.

How importance is decided, and what comes next: [`docs/design.md`](docs/design.md).

## Dispatch

The second tab is a daily issue to read, out each morning at 8 in Hong Kong: a front page read in place, then a print, a poem to learn by heart (some days a passage of 古文觀止 with notes on its words), a bird, one question about the world, and the dates coming up: public holidays, World Cup climbing, the UFC.

**Its sections are sources**, as the news's outlets are (`rust/src/dispatch/`). Each reads its sources as the issue is made up and gives what the issue keeps: the papers (`rust/src/dispatch/papers.rs`), then the print, the poem, the bird and the dates (`rust/src/dispatch/sections/`), in the order of the page. A section whose source doesn't answer is missed that day; what each has run is remembered (`Shown`) so nothing comes again until the rest of what it could run has; and an issue is all its sections or none. Every section reads its sources for the morning: only the poems, which had to be put right first, are kept in the app. A new section is one function and its place in `publish`.

- **A woodcut at its head.** Under the nameplate and its vermilion 邸報 seal, the mouth of the Pearl River engraved in the page's light lines: hatched land and woodcut peaks, the sea lined along the shore, and faintly over the sea the sky above Hong Kong at 9pm the day the issue came out, its bright stars (織女 and 牛郎 named), the river of stars and the moon at its phase. It's drawn in the page from the date and the map's own coastline (`static/js/woodcut.js`), the same every time an issue is opened.
- **One issue a day, kept as it came out.** An issue is made up when it comes out, from what its sources say then, and is fixed from then on; a day the server missed has no issue. Step through issues with ‹ and › or the arrow keys; each has its own address (`/dispatch/2026-11-12`).
- **Read there.** Every story has its abstract, its authors and its picture (dimmed from 7pm to 7am, as they're drawn on white); the links under it are for going further. One story leads, with the others beside and under it, the wider figure taking the wider slot; on a phone it's a list.
- **A rolling week.** Dispatch is a periodical, not an archive: today's issue and the six before it are kept, and the oldest goes as each new one comes out.

**The front page** is the day's papers, when there are some.

- **Papers** (`rust/src/dispatch/papers.rs`), only what the journals made more of: the cover story (Nature's issue page names it) and the papers a journal commissioned a commentary on (News & Views, Perspective, Preview, Dispatch, Commentary, Primer), with the commentary's headline and summary under their own, and a free copy (PubMed Central, open access or the preprint) when there is one. A paper isn't shown the day it's published: the last three weeks of each journal are read as an issue is made up, those waiting are spread over the days, at most three an issue and on some days none, and each runs once. A commentary is tied to the paper PubMed links it to, or else to the latest of its own journal's papers that it cites. A paper whose commentary came weeks after it is marked *From* its date.
- **The journals** are in `rust/src/sources/journals.rs` (Nature, Science, Neuron, Current Biology, PNAS, PLOS Biology), with how each one's papers are chosen: all of a neuroscience journal, a publisher's own subject feeds, or the words of a field (the brain, animals, people, evolution) in the title and abstract. Whatever its journal, a paper on the environment and its conservation is left out (`LEFT_OUT`). They're read as an issue is made up from [Europe PMC](https://europepmc.org/) (abstracts, article types, free copies and PubMed's commentary links), with Crossref for a commentary's references and the publishers' pages for figures. Science's site turns automated readers away, so its papers have no figure.

An issue waits for the journals to answer; a calendar that doesn't is only missed that day, and the line under the nameplate says so. `situation dispatch` makes up today's issue now (the server does as it comes out).

**The day's print.** A Japanese or Chinese print from the [Cleveland Museum of Art](https://www.clevelandart.org/open-access)'s open access collection (CC0), whole, with what the museum says of it (`rust/src/dispatch/sections/`): read from the museum's API as the issue is made up, one of the hundred or so it wrote enough about.

**The day's poem.** One poem from 唐詩三百首 or 宋詞三百首, set line by line in Hong Kong's characters, in Song type. About one day in ten it's a passage of 古文觀止 instead, to read with notes: press a faintly underlined word and what it means there comes up under it. Each of the 669 has its turn before any comes again, and nothing is written or generated for an issue. The poems are in `data/poems.json`, built by `tools/add_poems.py`: 唐詩三百首 from the [chinese-poetry](https://github.com/chinese-poetry/chinese-poetry) collection (MIT), as it's recited, with 全唐詩's characters; 宋詞三百首 from [Wikisource](https://zh.wikisource.org/wiki/宋詞三百首). The passages are in `data/passages.json`, built by `tools/add_passages.py` from [Project Gutenberg](https://www.gutenberg.org/ebooks/25225)'s text, kept where two other transcriptions bear it out. A note is a sense for which 教育部《[重編國語辭典修訂本](https://dict.revised.moe.edu.tw/)》 quotes that very passage, in the dictionary's own words ([CC BY-ND 3.0 TW](https://creativecommons.org/licenses/by-nd/3.0/tw/), from [g0v/moedict-data](https://github.com/g0v/moedict-data)). The tools also cut the typeface down to the characters used.

**The day's bird.** One of the world's best-known birds (`rust/src/dispatch/sections/`): a species [Wikidata](https://www.wikidata.org/) knows to have a photograph and an article in English and in Chinese, written about in 40 languages or more, a thousand or so of them. Wikipedia gives its account (CC BY-SA) and its Chinese name in Hong Kong's forms, Wikimedia Commons its photograph, shown only under an open licence, with who took it.

**The day's question.** Each issue asks one yes/no question about the world from [Polymarket](https://polymarket.com) (read only; nothing is traded), to build better models of how it works by finding out whether you were right. You answer with your chance of Yes on a slider; the issue after it settles says what happened, what you said and what the crowd said, with a Brier score for both.

- **Chosen by four numbers** (`rust/src/dispatch/forecast/`): a yes/no market open when the issue comes out and closing within the week but at least a day after it, with the crowd between 20% and 80% and at least $5k traded, one per event (its market nearest 50%). Sports, crypto, novelty markets and anything about deaths or attacks are never asked. The most traded in the past week wins (what people are trading on now, not what has run longest), never an event asked before; one within 10% of it is a tie, drawn at random.
- **What to think it through with:** the market's resolution rule and the articles Situation's newsrooms wrote on it the week before: only headlines naming every distinctive name in the question, so none rather than a wrong one. A question that leaves out its country (Polymarket's American ones often do) has it added. The crowd's odds show only once you've answered, so what you say is your own judgement.
- **Calm about results.** A result is in the issue of the morning after it came in, however late the market settles; a refunded one is void and not scored.
- **Yours.** Answers are kept in `instance/situation.db` per signed-in user (backed up with it), never sent anywhere. `situation forecast` asks today's question now and checks for results (the server does both hourly).

**Dates.** The days worth knowing are coming (`rust/src/dispatch/sections/`), each said four times: two weeks ahead, a week ahead, the day before, and while it's on. Hong Kong's public holidays (statutory and general, `data/holidays-hk.json` from `tools/build_holidays.py`), a run of them as one break. The climbing World Cups and World Championships with a semi-final or final in boulder or lead, from the [ifsc-calendar](https://github.com/sportclimbing/ifsc-calendar) project's file of the season: no youth, para or speed climbing. And the UFC's cards, from ESPN's schedule: the title names the headline, the whole card is on ESPN's page. From the day before, what there is to watch is listed in your own time, a climbing round with its stream, marked *Live* or *Replay*. No results, so a replay isn't spoiled. Days are Hong Kong's; the section appears only when a date is due.

## Run it

The app is one Rust binary (`rust/`):

```sh
cd rust && cargo build --release && cd ..
rust/target/release/situation fetch                 # fetch once
rust/target/release/situation serve --port 8000     # http://127.0.0.1:8000
rust/target/release/situation check                 # what's loaded: the embedding model, the learned models
```

The server also fetches every 15 minutes on its own (`FETCH_LOOP=0` turns that off), and logs a line for each round (feeds answering, items, stories, seconds) and each issue it publishes. Tests and lint: `cargo test --release` and `cargo clippy --release --all-targets -- -D warnings` in `rust/`; the parity tests hold the whole pipeline to its recorded outputs on three real snapshots (`parity/`; after a deliberate change, `situation parity <snapshot> --out <file>` writes them again), and the behaviour tests (`rust/src/tools/behaviour.rs`) say what it does on them.

The Python in `tools/` does what Rust shouldn't: asking the stack's model (through [llm-caller](https://github.com/ego-alt/llm-caller)) to label weeks of news (`label_week.py`, `label_news.py`, `check_news_labels.py`), fitting the news model with scikit-learn (`fit_news.py`), and building the data files (map, gazetteer, poems, passages, holidays). It reads what the app exports (`situation export news|week`) and needs no engine of its own; checking and fitting the other models is `situation train`. Tests and lint: `uv run pytest` and `uvx ruff check .`

### The code

`rust/src/`, by what each part does; each folder's `mod.rs` says what's in it.

```
main.rs        the commands (serve, fetch, dispatch, forecast, check, parity, train, export)
sources/       everything read from outside, in one place: outlets.rs (the news), journals.rs
               (Dispatch's papers), endpoints.rs (every other service), all one shape (Endpoint)
ingest/        reading them: the feeds and Wikipedia (fetch.rs, feed.rs), disasters (signals.rs),
               the live layers (live/: sirens, outages, jamming, aircraft, on their own loop)
engine/        the news pipeline: is it news (news.rs), one event (cluster.rs, checked by the
               language model in review.rs), one running story (situations.rs), how much it matters (score.rs), and the round (pipeline/)
geo/           where: countries, places inside them, time zones and facts, the map's projection
ml/            the embedding (embed.rs, wordpiece.rs) and the models learned from your labels (learn.rs)
reader/        what you do that's learned from: swiping away (dismissed.rs), /label (labels.rs)
dispatch/      the daily issue: papers.rs, sections/ (print, poem, bird, dates), forecast/
server/        the routes (web/: news, issue, label, files), the page's data, the fetch loop
support/       plumbing: http, the language model (llm.rs), db, failures, paths, the command line, randomness, small helpers
tools/         run on the Mac, never by the server: train, export, parity, ground truth, metrics
```

Tuning (thresholds, weights, how often) is at the top of the module it tunes.

### Measuring it

`/label` (linked at the foot of the page) asks what only you can answer: which of two stories matters more, and whether you'd want a story on your page at all. Swiping a headline away on News counts too: each swipe keeps the snapshot it was made on, and `situation train` reads it as every story you kept on that page beating the one you swiped.

Which news articles report one event is labelled by the stack's model, a week at a time, into the ground truth for grouping (one file per week in `instance/groundtruth/`):

```sh
rust/target/release/situation export week /tmp/situation.db /tmp/week.json   # last full week's windows, bundled
uv run python -I tools/label_week.py /tmp/week.json   # label it (steps in its docstring)
rust/target/release/situation train grouping                                 # score the grouping on it (--review: with the language model's check)
rust/target/release/situation train evaluate /tmp/situation.db              # the ranking and the bar against your labels
rust/target/release/situation train fit /tmp/situation.db --save             # fit the rank and place models
```

Grouping is scored per article (B-cubed, `rust/src/tools/metrics.rs`), over all articles and over headline-size events, with bootstrap intervals. Stage 1's news model: `situation export news /tmp/news.json.gz`, then `uv run python -I tools/fit_news.py /tmp/news.json.gz [--save]`. Where each stage stands and what's next: [`docs/design.md`](docs/design.md).

### Settings

| Variable | Does |
|---|---|
| `FETCH_EVERY_MINUTES` | How often to fetch (default 15) |
| `FETCH_LOOP` | Set to `0` to fetch only by command |
| `LEARNED` | Set to `0` to ignore trained models and use the hand rules |
| `EMBED` | Set to `0` to turn off meaning likeness (the embedding model) |
| `LLM_BASE_URL`, `LLM_API_KEY`, `LLM_MODEL` | The language model that checks the stories on the page are each one event; without all three, the rules alone group them |
| `EMBED_MODEL_DIR` | Where the embedding model is (the image has it in `models/`) |

Outlets, their weights and regions are in `rust/src/sources/outlets.rs`; every other service is in `rust/src/sources/endpoints.rs`.

## Home stack

Served at `/situation/` behind the [dashboard](../dashboard)'s nginx. How the stack runs it is in `homestack.toml`, and commits to `main` that pass CI deploy to the Pi on their own.

**Memory** is what it's built around, as the Pi has 1.9 GB for everything: the server holds about 55 MB after a round, and `situation memory` shows where it goes. The embedding file is mapped rather than read, large downloads are judged as they arrive, and a round's peak is handed back to the system.

## Data

- `instance/situation.db`: articles from the last 30 days, the stories they form, Wikipedia snapshots, your labels, the papers and commentaries Dispatch has read in the last four weeks, its last seven issues, and each day's question with your answers.
- `instance/models/`: the models `situation train fit --save` and `tools/fit_news.py --save` fitted.
- `models/potion-base-8M/`: the embedding model (MIT licence, minishlab), downloaded into the image at build time.
- `instance/snapshots/`: the articles as they were when you labelled (one every 6 hours while you do; ones without labels go after 30 days).
- The map is built from Natural Earth's 1:110m countries (public domain) with `python -I tools/build_map.py <countries.geojson>`; it writes `static/map/world.json` and `data/countries.json`.
- The zoomed-in map and the place names come from Natural Earth's 1:10m countries and states/provinces, and GeoNames' towns of over 15,000 people (CC BY 4.0, [geonames.org](https://www.geonames.org/)). `tools/build_regions.py` writes `static/map/regions/<country>.json` (loaded as you zoom) and `data/gazetteer.json`; its docstring says how to run it.
- Fonts: Inter, IBM Plex Mono and, for the poem or passage, the seal and the woodcut, 昭源宋體 Chiron Sung HK cut to the characters they use (all SIL Open Font License), served by the app.
