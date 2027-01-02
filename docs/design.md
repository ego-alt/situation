# Design

What Situation is for, and how each of its decisions is measured.

## Why

News apps notify too much, so everything gets swiped away; opening one daily never stuck; big stories went unnoticed. So the job is the day's news **once each and in order**, so a glance at the top is enough.

1. **What matters first**: about twenty stories out of several hundred, nothing padded.
2. **Headlines first**: one line each, the outlets that carry it, the source a tap away.
3. **Importance is reach**: how far beyond its own place, company or people a story goes. Coverage confirms a story and moves it, but doesn't make it important.
4. **Almost no notifications**: only what can't wait, once (`server/alerts.rs`).
5. **Storylines over items**: something that runs for days is one developing story.
6. **Works without the model**: its saved answers stand, and stories four outlets carry show as priority.

Sources are in `rust/src/sources.rs`: the wires, a dozen world desks, Asian outlets, Hong Kong's Chinese newsrooms and Observatory, and Wikipedia's "In the news" and "Ongoing" (which gives each war its track on the map). Twitter/X is out: its ranking is the problem being solved.

## Four questions

| Stage | Question | Ground truth | Metric | Method |
|---|---|---|---|---|
| **1. News** | Is this a report of something happening? | a model's labels | precision and recall of what's dropped | learned model (`engine/news.rs`), hand rules behind it |
| **2. Event** | Do these articles report one thing? | a model's labels, weekly | B-cubed, all articles and headline-size events | rules (`engine/cluster.rs`, `local.rs`), cut by the model (`split.rs`) |
| **3. Situation** | Are these events one running story? | the model with your rubric, and your checks | each headline event under the right story | which earlier event the model says each comes of (`relate.rs`, `situations.rs`) |
| **4. Tier** | Flash, priority, routine or nothing? | you, reading the page | is the page right | the model with your rubric (`judge.rs`), two rules (`tier.rs`), order by `momentum.rs` |

The model also names each event's country: right for 93% of a labelled week's stories, against 74% for the country the articles name most. Split and relate share one definition (`STORY` in `engine/model.rs`): two stories are different when each would have happened without the other. Change the definition, not one prompt. Errors flow downstream, so each stage is measured on its own and the page as a whole.

## How it's measured

- Define each stage's question in one sentence before any labels.
- Objective questions get a model's labels; taste gets yours.
- Evaluate on production data, raw. Never clean the test set in a way the live app can't.
- Simplest method first: rules, off-the-shelf, learned, then a language model, each only on a measured need. Live model calls only where volume is low, and the app must work without them.
- Curate datasets; report by stratum; every comparison has an interval, against what's deployed.

```sh
situation export week /tmp/situation.db /tmp/week.json   # last full week's windows
uv run python -I tools/label_week.py /tmp/week.json      # label it
situation train grouping                                 # score the grouping (--split: with the model's split)
situation export news /tmp/news.json.gz                  # then tools/fit_news.py /tmp/news.json.gz [--save]
situation parity <snapshot> --out <file>                 # rewrite the parity tests' outputs after a deliberate change
```

Labels live in `instance/groundtruth/` (not in git, backed up): `<week>.json.gz` is the test set (two 48-hour windows, every article), `news-train.json.gz` training only, `news-check.json.gz` a second model's opinion that marks disputed labels. A piece is only ever on one side of a split. Hand corrections sit in the file they correct, under `corrections`.

## Where it stands

- **News**: 90% precision and 81% recall, against 96% and 52% for the hand rules. Two labelling models agree on 95%.
- **Event**: the rules score 83% on headline-size events and 88% on all articles; off-the-shelf methods only tie them.
- **Situation** and **Tier**: checked by hand; no labels yet.

What was learned: decide the unit before labelling; score everything, not only the labelled articles; train on what you score; the feed tells news from features as well as the article page does; logistic regression holds up against forests and boosting; a few points' difference on small, correlated data is noise.
