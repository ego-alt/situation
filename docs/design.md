# Design

What Situation is for, how it decides what's on the page, how each decision is measured, and what's next. What it does today is in the README; how it looks is in the dashboard's `docs/design.md`.

A home-stack app that keeps you aware of what's happening in the world and in Hong Kong, with what reaches furthest first.

## The problem

- News apps send too many notifications, so they all get swiped away, the important ones included.
- Opening a news app every day never became a habit.
- Twitter surfaces some of it, but only when the algorithm happens to. Big stories went unnoticed until a friend mentioned them.

So the job isn't "more news". It's the day's news **once each and in order**, so a glance at the top is enough and the rest is there when you want it.

## Principles

1. **What matters first.** A normal day shows about twenty stories out of several hundred, as a front page: the world's, then Hong Kong's, what matters and is moving first. Sport, ceremonies and celebrity life are left out, and nothing is padded.
2. **Headlines first.** Each story is one line saying what happened, plus the outlets that carry it. Reading more is one tap away, at the source.
3. **Importance is reach.** How far beyond its own place, company or people a story goes, whatever its subject. Not how many outlets carry it or how loudly, and not whether today's step is a big one: coverage confirms a story and, as it comes in, moves it up the list.
4. **Almost no notifications.** The page is there when you want to look. Only what can't wait is sent, once each, through the dashboard to the Home stack phone app (`rust/src/server/alerts.rs`): a FLASH story the moment it's breaking, a Hong Kong story eight of its newsrooms take up within three hours, and the Observatory issuing a No. 8 signal or higher or the black rainstorm warning. One story covered by every outlet is one notification, not one an app.
5. **Storylines over items.** A thing that runs for days (an election, a truce, a disaster's aftermath) is one story that develops, not re-announced every day.
6. **Bends without AI.** The stack's language model (on the Mac mini) sorts each story and checks that it's only one, after the page is out. While it's away its saved answers stand, and new stories carried by four or more outlets show as PRIORITY.

## Sources

| Kind | Sources | Why |
|---|---|---|
| Wires (Google News search) | Reuters World, AP | The two agencies most newsrooms build on; their own feeds are gone, so they're read through a Google News site search, titles only. |
| World desks (RSS) | BBC World, Guardian World, NYT World, Washington Post World, Financial Times World, France 24, DW, NPR World, Le Monde (English), Euronews, Bloomberg Politics, Markets and Economics (videos skipped; one outlet, however many of its feeds carry a story) (RSS); CNN (Google News search, titles only: its own feeds stopped in 2023) | Independent newsrooms on different continents; two of them on a story confirm it. |
| Region | SCMP, CNA Asia (RSS); Nikkei Asia (Google News search, titles only) | Asia seen from Asia. |
| Hong Kong (in Chinese) | 香港電台, 明報, Yahoo 新聞, 集誌社, 巴士的報, the Observatory's warnings (RSS); 東網, 星島頭條, Now 新聞 (Google News search, titles only); 香港01 (its site's own page data: it has no feed, and Google barely indexes it) | LOCAL. More newsrooms tell the day's big stories from the rest. |
| Curated (Wikipedia) | "In the news" and its "Ongoing" list | Human editors with a high, global bar. A story it lists says so, and its wars get a track on the map. |

Twitter/X is out: its API is expensive and its ranking is the problem being solved. Feeds are configured in `rust/src/sources.rs`.

## How importance is decided

Every fetch (every 15 minutes):

1. **Collect** the latest items from every feed: title, summary, link and time.
2. **Cluster** items about the same event. The cluster key is TF-IDF over titles and summaries; items join when they're similar enough within 48 hours. A linked group is then cut into tight cores, and cores stay one story only if they share what happened, not just names: the Wainwright base fire and Alberta's referendum share "Alberta" and "Carney" but not "fire" or "vote", so one article mentioning both can't fuse them. Clusters live across fetches, so a story keeps its identity as it develops.

   The rules' groups are only candidates; the language model settles them, in two steps, each once a round:
   - **Split** (`rust/src/engine/split.rs`): it reads every story that could be shown and has two reports or more, Hong Kong's too, and cuts apart any the rules ran together. What led up to an event and what came of it stay in its story: a truce, its breaches and the calls to extend it are one.
   - **Merge** (`rust/src/engine/merge.rs`): it reads the headlines of the stories that leaves, one call for the world's and one for Hong Kong's, and joins those told twice in other words. In the same call it names each event's follow-ups (a reaction, a response, a consequence), which stay stories of their own; a story it names as a follow-up is never joined. Each call's joins and follow-ups are kept together, one row of `reviews` (`events` and `follow_ups`), and made again at every regrouping.
3. **Judge** each cluster (`rust/src/engine/judge.rs`): the language model reads up to twenty of its articles, the newest first, and answers with a tier, or none, by how far the story reaches, and the country it happened in. Every story carried by two or more outlets is judged once, and again only when articles join it. It's never told how many outlets there are.
4. **Tier** each story (`rust/src/engine/tier.rs`) with two rules:
   - A story needs two outlets.
   - FLASH lasts half a day from when the second outlet had it, then it's PRIORITY.

   **The order** (`rust/src/engine/momentum.rs`) is momentum: a tier's mass (3, 2 or 1) times the story's velocity, which is each outlet's latest report counting half as much every 6 hours. Reports push a story up and time slows it, so what's breaking climbs and what has gone quiet sinks, however many outlets once carried it. A ROUTINE story never leads while one that reaches further is moving. A story is *breaking* when at least three outlets took it up in the last 3 hours, they're most of its outlets, and it's more than ROUTINE. The page shows the first fifteen, each in full, and leaves the rest out.

   **Hong Kong's own news** is LOCAL by its source: grouped on its own (`rust/src/engine/local.rs`: shared pairs of characters, over 24 hours), and one outlet is enough. From there they take the same steps as the world's: split, merged, judged (by how much of the city they reach, up to 40 to a call) and ordered by momentum, the first eight on the page. Until they're judged, they count as ROUTINE.
5. **Running stories** (`rust/src/engine/situations.rs`): events that are part of one thing. Two things link events, and events linked either way, however indirectly, are one running story: a topic, and Merge's follow-ups. **A topic** is found from the news itself: words whose use jumps over the last day against the fortnight before (at least 12 articles, 6 outlets, three times the usual rate; never a name that's always in the news, like "Trump") and mostly appear together are one candidate. An event joins when most of its articles use its words and it's near the candidate in meaning; a story stays in one country, needs three events, two of them carried by two or more outlets and none holding more than 70% of its articles (one big event is already a story), and words besides place names ("White House" is where, not what). It's named for a phrase at least three of its events use ("US midterm elections"), as their headlines write it; with none, its words were only shared by the day's stories ("president"), and there's no topic. **A follow-up** links an event to what it led to, with none of those bars: an event and one follow-up are enough. A running story is named for the biggest topic in it, or else for its most carried event's headline, and has its gravest event's tier. The page shows a running story once, its events as developments, the newest first, every one once it's open and a tapped one's outlets under it, and orders it by all their reports together; alerts go by its events, each judged as a story of its own, so a new headline in it can still alert. Within a running story, an article the learned news filter doubts counts when the stricter rules call it news ("US midterms: Democrat wins North Carolina" is how running stories are headlined); election results pages are never news.
6. **Ongoing** (`rust/src/engine/ongoing.rs`): each war in ITN's "Ongoing" list has a track, the places the week's reports of it name in its countries. A country's card names its wars, and its map shows the track.

## The pipeline: four questions

Every article goes through four decisions, in order. Each has its own ground truth, its own metric, and its own method. A method can be a heuristic, hand-written rules, an off-the-shelf model or a language model, and each stage is chosen and improved on its own.

| Stage | Question | Objective or taste | Ground truth | Metric | Method today |
|---|---|---|---|---|---|
| **1. News** | Is this a report of something happening? | objective | the model | precision and recall of what's dropped (dropping real news costs more than letting cruft through) | a learned model on the feed's own evidence (`engine/news.rs`), with hand rules behind it |
| **2. Event** | Do these articles report one thing that happened? | objective | the model, weekly (`tools/label_week.py`) | B-cubed, over all articles and headline-size events (`tools/metrics.rs`) | hand rules (`engine/cluster.rs`), checked by the language model (`engine/split.rs`, `engine/merge.rs`) |
| **3. Situation** | Are these events part of one running story? | mixed: that they're linked is objective, how wide is taste | the model with your rubric, plus your checks | is each headline event under the right situation | running stories from bursting words and Merge's follow-ups (`engine/situations.rs`, `engine/merge.rs`) |
| **4. Tier** | How far does it reach: flash, priority, routine or nothing? | taste | you, reading the page | is the page right | the language model with your rubric (`engine/judge.rs`), and two rules (`engine/tier.rs`) |

On the side: **where** each event happens, said by the language model in the same answer as the tier: right for 93% of the labelled week's 311 stories with two outlets, against 74% for the country their articles name most, which stands in when no model has answered (`geo/`).

Errors flow downstream: a non-news piece that gets through can join an event, a wrong merge blurs what the event is, and that blurs its tier. So each stage is measured on its own, and the page is checked as a whole.

## How it's measured

- **Define the unit before modelling.** Each stage's question, in one sentence, comes before any labels or models.
- **Objective questions get a model's labels; taste gets yours.** Stages 1–3 are labelled by a model in bulk; stage 4, and how wide a situation is, by you.
- **Evaluate on production data, raw.** Clean freely inside a model's pipeline, as long as production runs the same cleaning, and in its training data. Never clean the test set in a way the live app can't.
- **Simplest method first; escalate only on a measured need.** Rules, then off-the-shelf, then learned, then a language model.
- **Language models label in bulk, and work live only where volume is low.** Live, that's checking the stories on the page and sorting them (stages 2 and 4), and the app must still work without one.
- **Curate datasets, don't just grow them.** Check label quality, report by stratum, and review each new batch before trusting it.
- **Every comparison comes with an interval,** against what's deployed, on the newest data.

### The apparatus

The engine is Rust (`rust/src/`); measuring runs from the same binary on a database copy, and Python does only what Rust shouldn't: asking the model (through llm-caller) and fitting with scikit-learn.

- **`rust/src/tools/metrics.rs`**: B-cubed, headline-size, F1, bootstrap intervals.
- **`rust/src/tools/groundtruth.rs`**: reads the event ground truth, one file per ISO week in `instance/groundtruth/` (not in git, backed up on the Pi). Each file records its rubric and model, its windows (a weekday and a weekend) and the model's labels; `situation train grouping` reviews each window.
- **`tools/label_week.py`**: labels a week, one request at a time (a run that stops carries on where it was), from `situation export week` on a database copy. The database keeps 30 days, so any recent week can be labelled after the fact.
- **`situation train grouping`**: the deployed grouping against the ground truth, with intervals. A change to the rules is judged by its score before and after.
- **`tools/fit_news.py`**: stage 1's model, cross-validated and fitted on `situation export news`.

To label a week and score the grouping on it:

```sh
situation export week /tmp/situation.db /tmp/week.json   # the last full week's windows, bundled
uv run python -I tools/label_week.py /tmp/week.json      # label it (steps in its docstring)
situation train grouping                                 # score it (--split: with the language model's split)
situation export news /tmp/news.json.gz                  # then tools/fit_news.py /tmp/news.json.gz [--save]
```

The parity tests hold the whole pipeline to its recorded outputs on real days (`parity/`). After a deliberate change, `situation parity <snapshot> --out <file>` writes them again.

#### The labelled data

Three files in `instance/groundtruth/`, each with one job. A piece (the same headline under any url, `rust/src/tools/groundtruth.rs` `piece`) is only ever on one side of a train/test split.

| File | What | Labelled by | Used for |
|---|---|---|---|
| `<week>.json.gz` | Two 48-hour windows of a week, every article: news or not, and the events | Sonnet so far, then `LLM_MODEL` (`tools/label_week.py`) | **Test**: stage 1 is scored on it (cross-validated), stage 2 too. The newest week no model has seen is the final test. |
| `news-train.json.gz` | Other articles from the database, never the test weeks' pieces: news or not | Sonnet so far, then `LLM_MODEL` (`tools/label_news.py`) | **Training only**, adds to the folds. Top it up monthly so it spans more than one news cycle. |
| `news-check.json.gz` | A second opinion on the same articles, not more data | Opus (`tools/check_news_labels.py`; a check needs a model that made none of the labels) | Marks disputed labels: left out of training, and scored separately. |

The shipped model trains on the first two together (disputed labels left out), so its honest score is on a week labelled after it was trained. Hand corrections live in the file they correct, under `corrections` (url, from, to, why), so a relabel can see them.

## Where each stage stands

- **News.** The learned model scores 90% precision and 81% recall on corrected labels, against 96% and 52% for the hand rules alone. Two labelling models agree on about 95% of articles, so there's little left to gain.
- **Event.** The hand rules score 83% on headline-size events and 88% on all articles. An off-the-shelf method only ties them, so they stay.
- **Situation.** Checked by hand, day by day. There are no labels for it yet.
- **Tier.** Checked by hand on a day's real news. There are no labels for it.

The ground truth for events was labelled before a story took in what led up to it and what came of it, so the model's check can't be scored on it fairly until a week is labelled that way.

## What we've learned

1. **Decide the unit before labelling.** Labels of situations can't measure how well events are grouped.
2. **Score everything.** Scoring only the labelled articles made over-merging look free: 86% fell to 71% once fixed.
3. **Train on what you score.** Pairs taken from inside one label taught models to merge too much.
4. **The feed can tell news from features; the article's page adds nothing**, and half the outlets refuse the fetch. About 29% of articles aren't news.
5. **Simple models hold up.** For news, logistic regression ties or beats random forests and boosted trees on the same evidence.
6. **Small, correlated data can't separate methods.** A few points' difference is noise.

## Roadmap

**Tier**
- Read the page for a few weeks, and change the rubric where it's wrong.

**News**
- One final test on a week the model has never seen.
- Compare the page with the rules and with the model, on the same days.

**Event**
- Label a week with a story as the model's check now draws it, then regularly, and have a second model check a sample of each.
- Report results by event size, region and topic, and fix what the rules get wrong consistently.

**Situation**
- Label running stories, a week at a time, and measure them.

**The product**
- The top headline on the dashboard's tile.
- A weekly recap, and a timeline for each war.
