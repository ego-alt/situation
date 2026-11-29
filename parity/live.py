"""The fetch loop's round, recorded once and replayed, for the Rust port to match (phases 3 and 4).

    uv run python parity/live.py prepare <situation.db copy> <work dir> --now <ISO>
    uv run python parity/live.py record  <work dir>      # the Python app, live; every answer kept on tape
    uv run python parity/live.py replay  <work dir> --out <file>   # the Python app on the tape: the reference
    situation parity-live <work dir>                               # the Rust port on the tape (<work>/rust.db)
    uv run python parity/live.py dump <work>/rust.db --out <file>  # its tables, as replay's are written

`prepare` copies the database to <work>/base.db and undoes the day's issue (its question,
what it ran, and the journals' last read) so the round makes it up again. A round is what
the server's loop does: fetch_once (the feeds, "In the news", the disaster services, the
page), then dispatch.publish and forecast.run, all at the frozen `now`. Every GET and HEAD
it makes is kept on <work>/tape/ by its method and URL (query parameters sorted, as
`key` makes it; the Rust port makes the same key), with the answer's status, type and
body, so a replay asks the same questions and gets the same answers.

The dump is the tables a round writes, by their keys, without the moments the app takes
from the wall clock (an article's or paper's `fetched`), and the page.
"""
import argparse
import functools
import json
import pathlib
import random
import shutil
import sqlite3
import sys
import threading
from datetime import datetime, timedelta
from urllib.parse import parse_qsl, unquote, urlsplit

import requests

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))


def key(method: str, url: str) -> str:
    """A request's name on the tape: its method, its address decoded, its parameters sorted."""
    parts = urlsplit(url)
    query = "&".join(sorted(f"{k}={v}" for k, v in parse_qsl(parts.query, keep_blank_values=True)))
    return f"{method} {parts.scheme}://{parts.netloc.lower()}{unquote(parts.path)}?{query}"


def _full(url: str, params) -> str:
    return requests.Request("GET", url, params=params).prepare().url


class Tape:
    def __init__(self, folder: pathlib.Path):
        self.folder = folder
        self.folder.mkdir(parents=True, exist_ok=True)
        index = folder / "index.json"
        self.index = json.loads(index.read_text()) if index.exists() else {}
        self.lock = threading.Lock()      # the feeds are read eight at a time

    def save(self):
        (self.folder / "index.json").write_text(json.dumps(self.index, indent=1, sort_keys=True))

    def keep(self, k: str, resp: requests.Response | None, error: str | None):
        with self.lock:
            if k in self.index:
                return
            entry = {"error": error}
            if resp is not None:
                name = f"{len(self.index):05d}.bin"
                (self.folder / name).write_bytes(resp.content)
                entry.update(status=resp.status_code, type=resp.headers.get("Content-Type"), file=name, url=resp.url)
            self.index[k] = entry

    def answer(self, k: str, url: str) -> requests.Response:
        entry = self.index.get(k)
        if entry is None:
            raise requests.ConnectionError(f"not on the tape: {k}")
        if entry["error"]:
            raise getattr(requests.exceptions, entry["error"], requests.RequestException)(entry["error"])
        resp = requests.Response()
        resp.status_code = entry["status"]
        resp._content = (self.folder / entry["file"]).read_bytes()
        if entry["type"]:
            resp.headers["Content-Type"] = entry["type"]
        resp.url = entry["url"] or url
        resp.reason = "recorded"
        return resp


def patch(tape: Tape, live: bool):
    real_get, real_head = requests.get, requests.head

    def ask(method, real, url, params=None, **kw):
        full = _full(url, params)
        k = key(method, full)
        if not live:
            return tape.answer(k, full)
        try:
            resp = real(url, params=params, **kw)
        except requests.RequestException as e:
            tape.keep(k, None, type(e).__name__)
            raise
        tape.keep(k, resp, None)
        return resp

    requests.get = functools.partial(ask, "GET", real_get)
    requests.head = functools.partial(ask, "HEAD", real_head)


def prepare(db: pathlib.Path, work: pathlib.Path, now: datetime, wipe: list[str]):
    work.mkdir(parents=True, exist_ok=True)
    base = work / "base.db"
    shutil.copy(db, base)
    edition = now.date().isoformat()
    c = sqlite3.connect(base)
    c.execute("DELETE FROM issues WHERE edition >= ?", (edition,))
    c.execute("DELETE FROM guesses WHERE edition >= ?", (edition,))
    c.execute("DELETE FROM questions WHERE edition >= ?", (edition,))
    c.execute("DELETE FROM shown WHERE edition >= ?", (edition,))
    c.execute("UPDATE papers SET ran = NULL WHERE ran >= ?", (edition,))
    yesterday = (now - timedelta(days=1)).strftime("%Y-%m-%d %H:%M:%S.%f")
    c.execute("UPDATE source_status SET last_ok = ?, last_try = ? WHERE key LIKE 'papers:%'", (yesterday, yesterday))
    for table in wipe:       # read afresh: every paper stored, enriched and linked anew, every signal new
        c.execute(f"DELETE FROM {table}")
    c.commit()
    c.close()
    (work / "now").write_text(now.isoformat())
    print(f"{base}: ready for the round at {now.isoformat()}")


def round_(work: pathlib.Path, db: pathlib.Path) -> None:
    """One round of the server's loop on `db`, at the frozen now."""
    now = datetime.fromisoformat((work / "now").read_text().strip())
    from app import create_app
    app = create_app({"TESTING": True, "FETCH_LOOP": False, "SQLALCHEMY_DATABASE_URI": f"sqlite:///{db}",
                      "MODELS_DIR": str(ROOT / "parity" / "models"), "SNAPSHOTS_DIR": str(work / "snapshots")})
    import app as app_module
    import dispatch
    import forecast
    import pipeline
    pipeline.clock = lambda: now
    pipeline._days.clear()
    pipeline._usual.clear()
    asking = forecast.ask
    forecast.ask = lambda edition, at, events=None, rng=None: asking(edition, at, events, rng or random.Random(0))
    with app.app_context():
        app_module.fetch_once()
        dispatch.publish(now)
        if forecast.due(now):
            forecast.run(now)


WALL_CLOCK = {"articles": {"fetched"}, "papers": {"fetched"}}
TABLES = {"source_status": "key", "signals": "id", "papers": "doi", "issues": "edition", "questions": "edition",
          "shown": "section, key", "itn_snapshots": "id", "day_tallies": "day",
          "articles": "url", "stories": "id", "story_articles": "story_id, article_id"}


def dump(db: pathlib.Path) -> dict:
    c = sqlite3.connect(db)
    c.row_factory = sqlite3.Row
    out = {}
    for table, order in TABLES.items():
        rows = []
        for r in c.execute(f"SELECT * FROM {table} ORDER BY {order}"):
            row = {k: r[k] for k in r.keys() if k not in WALL_CLOCK.get(table, ())}
            for k, v in row.items():
                if isinstance(v, str) and v[:1] in "[{":
                    try:
                        row[k] = json.loads(v)
                    except ValueError:
                        pass
                if isinstance(v, float):
                    row[k] = round(v, 6)
            rows.append(row)
        out[table] = rows
    page = c.execute("SELECT body FROM pages WHERE id = 1").fetchone()
    out["page"] = json.loads(page[0]) if page else None
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("step", choices=["prepare", "record", "replay", "dump"])
    ap.add_argument("paths", nargs="+", type=pathlib.Path)
    ap.add_argument("--now")
    ap.add_argument("--out", type=pathlib.Path)
    ap.add_argument("--wipe", default="", help="tables to empty in the base: papers,signals")
    args = ap.parse_args()
    if args.step == "prepare":
        prepare(args.paths[0], args.paths[1], datetime.fromisoformat(args.now), [t for t in args.wipe.split(",") if t])
        return
    if args.step == "dump":
        args.out.write_text(json.dumps(dump(args.paths[0]), ensure_ascii=False, indent=1, sort_keys=True))
        return
    work = args.paths[0]
    tape = Tape(work / "tape")
    db = work / f"{args.step}.db"
    shutil.copy(work / "base.db", db)
    patch(tape, live=args.step == "record")
    try:
        round_(work, db)
    finally:
        if args.step == "record":
            tape.save()
    if args.out:
        args.out.write_text(json.dumps(dump(db), ensure_ascii=False, indent=1, sort_keys=True))
    print(f"{args.step}: {len(tape.index)} answers on the tape; {db}")


if __name__ == "__main__":
    main()
