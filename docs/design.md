# Design

What Situation is for, how it decides what's on the page, how each decision is measured, and what's next. What it does today is in the README; how it looks is in the dashboard's `docs/design.md`.

A home-stack app that tells you when something big is happening in the world, and stays quiet otherwise.

## The problem

- News apps send too many notifications, so they all get swiped away, the important ones included.
- Opening a news app every day never became a habit.
- Twitter surfaces some of it, but only when the algorithm happens to. Big stories went unnoticed until a friend mentioned them.

So the job isn't "more news". It's a **filter with a high bar**, delivered somewhere you'll see it without building a new habit.

## Principles

1. **Few, and only what matters.** A normal day shows five to ten stories out of several hundred. A quiet day shows fewer, and the page says so. Nothing is padded.
2. **Headlines first.** Each story is one line saying what happened, plus the outlets that carry it. Reading more is one tap away, at the source.
3. **Importance is what missing it would cost you.** Judged by what has happened, not by how many outlets carry it or how loudly: coverage only confirms a story and orders its tier.
4. **No notifications.** Nothing is pushed: the page is there when you want to look.
5. **Storylines over items.** Ongoing situations (a war, an outbreak, unrest) are tracked as one thing that develops, not re-announced every day.
6. **Bends without AI.** The stack's language model (on the Mac mini) judges each event and checks that each story on the page is one, after the page is out. While it's away its saved verdicts stand, new events carried by four or more outlets show as PRIORITY.

## Sources

| Kind | Sources | Why |
|---|---|---|
| Wires (Google News search) | Reuters World, AP | The two agencies most newsrooms build on; their own feeds are gone, so they're read through a Google News site search, titles only. |
| World desks (RSS) | BBC World, Guardian World, NYT World, Al Jazeera, France 24, DW, NPR World, Le Monde (English), Euronews, Bloomberg Politics (videos skipped) | Independent newsrooms on different continents; agreement between them is the main signal. |
| Region (RSS) | SCMP, Taipei Times, CNA Asia | Asia seen from Asia. |
| Hong Kong (RSS, in Chinese) | 香港電台, 明報, Yahoo 新聞, 集誌社, the Observatory's warnings | LOCAL. |
| Curated (Wikipedia) | "In the news" and its "Ongoing" list; the Current events portal | Human editors with a high, global bar. A story it lists says so. |

Twitter/X is out: its API is expensive and its ranking is the problem being solved. Feeds are configured in `rust/src/sources/outlets.rs`.

## How importance is decided

Every fetch (every 15 minutes):

1. **Collect** the latest items from every feed: title, summary, link and time.
2. **Cluster** items about the same event. The cluster key is TF-IDF over titles and summaries; items join when they're similar enough within 48 hours. A linked group is then cut into tight cores, and cores stay one story only if they share what happened, not just names: the Wainwright base fire and Alberta's referendum share "Alberta" and "Carney" but not "fire" or "vote", so one article mentioning both can't fuse them. Clusters live across fetches, so a story keeps its identity as it develops.
3. **Judge** each cluster (`rust/src/engine/judge.rs`): the language model reads up to twenty of its articles, the newest first, and answers with a tier, or none. Every story carried by two or more outlets is judged once, and again only when articles join it. It's never told how many outlets there are.
4. **Tier** each story (`rust/src/engine/tier.rs`) with two rules:
   - A story needs two outlets.
   - FLASH lasts half a day from when the second outlet had it, then it's PRIORITY.

   The page shows every FLASH and PRIORITY, and up to eight of LOCAL and of ROUTINE; within a tier, the most carried first, then the newest.

   **Hong Kong's own news** is LOCAL by its source: grouped on its own (`rust/src/engine/local.rs`: shared pairs of characters, over 24 hours), never judged, and one outlet is enough.
5. **Running stories** (`rust/src/engine/situations.rs`): many events that are part of one thing, found from the news itself. Words whose use jumps over the last day against the fortnight before (at least 12 articles, 6 outlets, three times the usual rate; never a name that's always in the news, like "Trump") and mostly appear together are one candidate. An event joins when most of its articles use its words and it's near the candidate in meaning; a story stays in one country, needs three events, two of them carried by two or more outlets and none holding more than 70% of its articles (one big event is already a story), and words besides place names ("White House" is where, not what). It's named for a phrase at least three of its events use ("US midterm elections"), as their headlines write it; with none, its words were only shared by the day's stories ("president"), and there's no running story. It has its gravest event's tier. The page shows it once, its events as developments. Within a running story, an article the learned news filter doubts counts when the stricter rules call it news ("US midterms: Democrat wins North Carolina" is how running stories are headlined); election results pages are never news.
6. **Ongoing:** each item in ITN's "Ongoing" list becomes a storyline. A story attaches to it when its headline names one of the situation's countries, it or most of its articles do so in the words of conflict, and it's near the week's coverage in meaning; the page shows its latest development.

## The pipeline: four questions

Every article goes through four decisions, in order. Each has its own ground truth, its own metric, and its own method. A method can be a heuristic, hand-written rules, an off-the-shelf model or a language model, and each stage is chosen and improved on its own.

| Stage | Question | Objective or taste | Ground truth | Metric | Method today |
|---|---|---|---|---|---|
| **1. News** | Is this a report of something happening? | objective | the model | precision and recall of what's dropped (dropping real news costs more than letting cruft through) | a learned model on the feed's own evidence (`engine/news.rs`), with hand rules behind it |
| **2. Event** | Do these articles report one thing that happened? | objective | the model, weekly (`tools/label_week.py`) | B-cubed, over all articles and headline-size events (`tools/metrics.rs`) | hand rules (`engine/cluster.rs`) |
| **3. Situation** | Are these events part of one running story? | mixed: wars are objective, how wide is taste | the model with your rubric, plus your checks | is each headline event under the right situation | running stories from bursting words (`engine/situations.rs`), and Wikipedia's "Ongoing" list matched by country |
| **4. Tier** | What would missing it cost you: flash, priority, routine or nothing? | taste | you, reading the page | is the page right | the language model with your rubric (`engine/judge.rs`), and two rules (`engine/tier.rs`) |

On the side: **where** each event happens (`geo/`, or a place model trained on the labelled places).

Errors flow downstream: a non-news piece that gets through can join an event, a wrong merge blurs what the event is, and that blurs its tier. So each stage is measured on its own, and the page is checked as a whole.

## How it's measured

- **Define the unit before modelling.** Each stage's question, in one sentence, comes before any labels or models.
- **Objective questions get a model's labels; taste gets yours.** Stages 1–3 are labelled by a model in bulk; stage 4, and how wide a situation is, by you.
- **Evaluate on production data, raw.** Clean freely inside a model's pipeline, as long as production runs the same cleaning, and in its training data. Never clean the test set in a way the live app can't.
- **Simplest method first; escalate only on a measured need.** Rules, then off-the-shelf, then learned, then a language model.
- **Language models as labellers, rarely in production.** They're right for labelling high-volume objective stages. Live, they're only worth it where volume is low (stages 3–4), and the app must still work without one.
- **Curate datasets, don't just grow them.** Check label quality, report by stratum, and review each new batch before trusting it.
- **Every comparison comes with an interval,** against what's deployed, on the newest data.

### The apparatus

The engine is Rust (`rust/src/`); measuring runs from the same binary on a database copy, and Python does only what Rust shouldn't: asking the model (through llm-caller) and fitting with scikit-learn.

- **`rust/src/tools/metrics.rs`**: B-cubed, headline-size, F1, bootstrap intervals.
- **`rust/src/tools/groundtruth.rs`**: reads the event ground truth, one file per ISO week in `instance/groundtruth/` (not in git, backed up on the Pi). Each file records its rubric and model, its windows (a weekday and a weekend) and the model's labels; `situation train grouping` reviews each window.
- **`tools/label_week.py`**: labels a week, one request at a time (a run that stops carries on where it was), from `situation export week` on a database copy. The database keeps 30 days, so any recent week can be labelled after the fact.
- **`situation train grouping`**: the deployed grouping against the ground truth, with intervals. A change to the rules is judged by its score before and after.
- **`situation train fit`**: the place model, fitted on the ground truth's places.
- **`tools/fit_news.py`**: stage 1's model, cross-validated and fitted on `situation export news`.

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
- Label a week regularly, and have a second model check a sample of each.
- Report results by event size, region and topic, and fix what the rules get wrong consistently.

**Situation**
- Label running stories, a week at a time, and measure them.
- Join Wikipedia's "Ongoing" list and running stories into one list.

**The product**
- A neutral headline and a "why it matters" line for each story, from the stack's model. Without the model, the most-shared outlet title stays.
- The top headline on the dashboard's tile.
- A weekly recap, and a timeline for each ongoing situation.
