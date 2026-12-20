"""The ground truth's files, as data: instance/groundtruth/ (or GROUNDTRUTH_DIR).

  <week>.json.gz        one ISO week labelled by tools/label_week.py:
                        week, made, model, rubric, news_rubric,
                        windows {name: {"taken", "items", "itn"}}   every article of two 48-hour windows
                        news    {name: {url: true | false}}          stage 1's truth: news or not
                        events  {name: [{"urls", "place"}]}          stage 2's truth: the articles' events
  news-train.json.gz    more news-or-not labels, for training only (tools/label_news.py)
  news-check.json.gz    a second labeller's (tools/check_news_labels.py)

The app reads them for its checks (rust/src/tools/groundtruth.rs: `situation train grouping`,
`situation export news`), applying its rules there (a video page is never news).
"""
import gzip
import json
import os
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parent.parent


def directory(path: str | None = None) -> pathlib.Path:
    return pathlib.Path(path or os.environ.get("GROUNDTRUTH_DIR") or ROOT / "instance" / "groundtruth")


def read(path: pathlib.Path) -> dict:
    with gzip.open(path, "rt", encoding="utf-8") as f:
        return json.load(f)


def write(path: pathlib.Path, data: dict) -> pathlib.Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    with gzip.open(path, "wt", encoding="utf-8") as f:
        json.dump(data, f, ensure_ascii=False)
    return path


def weeks(path: str | None = None) -> list[dict]:
    """Every labelled week, oldest first."""
    return [read(p) for p in sorted(directory(path).glob("*-W*.json.gz"))]


def labelled(path: str | None = None) -> list[tuple[dict, bool]]:
    """Every article of the weeks' windows with its news-or-not label, as its model gave it."""
    return [(a, news[a["url"]]) for week in weeks(path) for name, window in week["windows"].items()
            for news in [week.get("news", {}).get(name, {})] for a in window["items"] if a["url"] in news]


def piece(title: str) -> str:
    """The same piece under any url (two feeds of one outlet, a re-filed story): its headline,
    lowercased, without punctuation. As rust/src/tools/groundtruth.rs `piece`."""
    return " ".join(re.sub(r"[^\w\s]", " ", title.lower()).split())
