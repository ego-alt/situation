"""Your judgements on /label, scored and trained on: which stories matter.

  rank   two stories: which matters more?
  show   one story: would you want it on your page today? Rankings set the
         order; this says where the bar goes.

The app (rust/src/labels.rs) asks each question about a saved snapshot of the
articles (instance/snapshots/) and keeps the answers in the labels table, so
tools/train.py can score any version of the ranking on exactly what you judged,
and fit the rank model on it. The newest HOLDOUT_DAYS days of labels are held
out: tune on the older ones, and believe a change only if the held-out numbers
agree. Offline, on a copy of the database and the snapshots.

(Which articles are one event isn't a matter of taste: Claude labels it, in
evaluation/groundtruth.py.)
"""
import gzip
import json
import os
import pathlib
import re
import sqlite3
from dataclasses import dataclass
from datetime import datetime, timedelta

import cluster as clustering
import learn
from geo import locate
from news import news_only
from score import assess, match_itn, rank_features
from sources import BY_KEY

ROOT = pathlib.Path(__file__).resolve().parent
HOLDOUT_DAYS = 2
SHOWN = timedelta(hours=24)          # what the page counts as today
_NAME = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{4}$")


@dataclass
class Label:
    kind: str           # rank or show
    snapshot: str       # the snapshot's name, its time taken: 2026-10-19T0200
    a: dict             # the story judged (rank: the first of the two): its headline and urls
    b: dict
    answer: str         # rank: a, b or equal; show: yes, no or borderline


def read_labels(db_path: str) -> list[Label]:
    """Your answers, from a copy of instance/situation.db."""
    con = sqlite3.connect(f"file:{db_path}?mode=ro", uri=True)
    rows = con.execute("SELECT kind, snapshot, a, b, answer FROM labels WHERE source = 'you' ORDER BY id").fetchall()
    con.close()
    return [Label(kind, snapshot, json.loads(a), json.loads(b), answer) for kind, snapshot, a, b, answer in rows]


# Snapshots ------------------------------------------------------------------

def snapshots_dir() -> pathlib.Path:
    """instance/snapshots, or SNAPSHOTS_DIR."""
    return pathlib.Path(os.environ.get("SNAPSHOTS_DIR") or ROOT / "instance" / "snapshots")


def read_snapshot(data: dict) -> tuple[list[dict], dict, datetime]:
    """Items deduplicated, with outlets and times, as the pipeline sees them."""
    seen, items = set(), []
    for i in data["items"]:
        if i["url"] in seen or i["source"] not in BY_KEY:
            continue
        seen.add(i["url"])
        items.append({**i, "outlet": BY_KEY[i["source"]].outlet,
                      "published": datetime.fromisoformat(i["published"]) if i["published"] else None})
    return items, data["itn"], datetime.fromisoformat(data["taken"])


def load_snapshot(name: str) -> tuple[list[dict], dict, datetime]:
    if not _NAME.match(name or ""):
        raise ValueError("not a snapshot name")
    with gzip.open(snapshots_dir() / f"{name}.json.gz", "rt", encoding="utf-8") as f:
        return read_snapshot(json.load(f))


def assessed(items: list[dict], itn: dict, now: datetime) -> list[tuple[list[dict], dict]]:
    """Each story with its assessment, as the pipeline's regrouping makes them.
    Without the history of when an "In the news" item first appeared, every
    match counts as fresh."""
    items = news_only(items)                 # as the pipeline groups them
    groups = [[items[i] for i in g] for g in clustering.cluster(items)]
    matched = match_itn(groups, itn.get("items", []))
    active = len({i["outlet"] for i in items if i["published"] and i["published"] >= now - SHOWN})
    return [(g, assess(g, locate(g), matched.get(k), now, active=active)) for k, g in enumerate(groups)]


def name_of(a: dict) -> str:
    """The outlet's name, as the questions show it."""
    return BY_KEY[a["source"]].name if a["source"] in BY_KEY else a["outlet"]


# Scoring and training ---------------------------------------------------------

def _home(urls: list[str], where: dict[str, int]) -> int | None:
    """The group holding most of a judged story's articles."""
    votes: dict[int, int] = {}
    for u in urls:
        if u in where:
            votes[where[u]] = votes.get(where[u], 0) + 1
    return max(votes, key=votes.get) if votes else None


def _by_snapshot(labels: list[Label]):
    """(snapshot's articles, ITN, time taken, its labels) for each snapshot still on disk."""
    by: dict[str, list[Label]] = {}
    for label in labels:
        by.setdefault(label.snapshot, []).append(label)
    for name, group_labels in by.items():
        try:
            yield (*load_snapshot(name), group_labels)
        except (OSError, ValueError):
            continue


def evaluate(labels: list[Label]) -> dict:
    """Ranking: how often the higher score is the one you picked ("equal" left
    out). The bar: how often a story's tier agrees with whether you'd show it
    ("borderline" left out)."""
    rank = {"agree": 0, "disagree": 0}
    bar = {"agree": 0, "disagree": 0}
    for items, itn, taken, group_labels in _by_snapshot(labels):
        stories = assessed(items, itn, taken)
        where = {a["url"]: n for n, (g, _) in enumerate(stories) for a in g}
        for label in group_labels:
            if label.kind == "show" and label.answer != "borderline":
                home = _home(label.a["urls"], where)
                if home is not None:
                    shown = stories[home][1]["tier"] != "background"
                    bar["agree" if shown == (label.answer == "yes") else "disagree"] += 1
            elif label.kind == "rank" and label.answer != "equal":
                ga, gb = _home(label.a["urls"], where), _home(label.b["urls"], where)
                if ga is None or gb is None:
                    continue
                sa, sb = stories[ga][1]["score"], stories[gb][1]["score"]
                if sa == sb:
                    rank["disagree"] += 1      # a tie doesn't put the right one first
                else:
                    rank["agree" if (sa > sb) == (label.answer == "a") else "disagree"] += 1
    judged, barred = sum(rank.values()), sum(bar.values())
    return {"rank_pairs": judged, "rank_agreement": rank["agree"] / judged if judged else None,
            "bar_stories": barred, "bar_agreement": bar["agree"] / barred if barred else None}


def rank_examples(labels: list[Label]) -> list[tuple[list[float], list[float], bool]]:
    """Your rankings as examples for learn.fit_rank: both stories' score parts
    and which you picked. Stories are grouped as the app groups them."""
    out = []
    with learn.using({}):
        for items, itn, taken, group_labels in _by_snapshot([lb for lb in labels if lb.kind == "rank"]):
            stories = assessed(items, itn, taken)
            where = {a["url"]: n for n, (g, _) in enumerate(stories) for a in g}
            for label in group_labels:
                if label.answer == "equal":
                    continue
                ga, gb = _home(label.a["urls"], where), _home(label.b["urls"], where)
                if ga is not None and gb is not None and ga != gb:
                    out.append((rank_features(stories[ga][1]["parts"]), rank_features(stories[gb][1]["parts"]),
                                label.answer == "a"))
    return out


def place_examples(windows) -> list:
    """The ground truth's events with a place (evaluation/groundtruth.py) as examples for
    learn.fit_place: each event's candidate countries and the one it's in."""
    out = []
    for w in windows:
        members: dict[str, list[dict]] = {}
        for a in w.items:
            members.setdefault(w.truth[a["url"]], []).append(a)
        for event, arts in members.items():
            truth = w.places.get(event)
            if truth:
                isos, x = learn.place_candidates(arts)
                if truth in isos:
                    out.append((x, isos.index(truth)))
    return out


def split_holdout(labels: list[Label], days: int = HOLDOUT_DAYS) -> tuple[list[Label], list[Label]]:
    """(older, held out): the last `days` days of labelled snapshots are held out."""
    if not labels:
        return [], []
    newest = max(datetime.strptime(lb.snapshot, "%Y-%m-%dT%H%M") for lb in labels)
    cut = newest - timedelta(days=days)
    held = [lb for lb in labels if datetime.strptime(lb.snapshot, "%Y-%m-%dT%H%M") > cut]
    return [lb for lb in labels if lb not in held], held
