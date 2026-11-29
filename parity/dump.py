"""Reference outputs for the Rust port: the Python pipeline, run on each test
snapshot as the tests run it, with every stage's result written down so the
Rust version can be checked against it stage by stage.

    uv run python parity/dump.py [--models <dir>] [--out parity/reference]

Without --models it uses the hand rules (as the tests do); with it, the
learned models saved there (as production does), written to <out>/models/.
parity/models/ holds a copy of production's news model (29 Nov 2026), so the
references can be made again: --models parity/models.
Stories are keyed by their articles' URLs, not database ids, except in the
page, whose ids come from a fresh database filled in the same order.

    uv run python parity/dump.py --db <copy of situation.db> --now <ISO time> --models parity/models --out <file>

runs one regrouping and publishes the page on that copy (it's changed), as the fetch
loop does after fetching: running stories, stories carried over from the last round
and the ongoing situations all happen there, which one-day snapshots can't show.
"""
import argparse
import json
import pathlib
import sys
import tempfile
from datetime import datetime

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

import geo  # noqa: E402
import news  # noqa: E402
import page  # noqa: E402
import pipeline  # noqa: E402
import score  # noqa: E402
from app import create_app  # noqa: E402
from models import Article, Story, db  # noqa: E402
from tests.conftest import FIXTURES, snapshot_items  # noqa: E402

SNAPSHOTS = ["snapshot-2026-10-18.json", "snapshot-2026-10-19.json", "snapshot-2026-10-20.json"]


def _round(x):
    """Floats to 6 places: the Rust side compares within that."""
    if isinstance(x, float):
        return round(x, 6)
    if isinstance(x, dict):
        return {k: _round(v) for k, v in x.items()}
    if isinstance(x, list | tuple):
        return [_round(v) for v in x]
    return x


def _articles() -> list[dict]:
    rows = Article.query.order_by(Article.url).all()
    out = []
    for a in rows:
        item = a.as_item()
        out.append({
            "url": a.url,
            "is_news": news.is_news(item),
            "formats": news.formats(item),
            "clean_title": score.clean_title(a.title),
            "is_headline": score.is_headline(a.title),
            "mentions": [list(m) for m in geo.mentions(a.title)],
            "spots": a.spots,
        })
    return out


def _stories() -> list[dict]:
    rows = Story.query.order_by(Story.id).all()
    by_id = {s.id: s for s in rows}
    out = []
    for s in rows:
        urls = sorted(a.url for a in s.articles)
        parent = by_id.get(s.run_id)
        out.append({
            "urls": urls,
            "headline": s.headline, "tier": s.tier, "score": s.score,
            "outlets": s.outlets, "leads": s.leads, "itn": s.itn,
            "iso": s.iso, "place": s.place, "lat": s.lat, "lon": s.lon, "x": s.x, "y": s.y,
            "closed": s.closed, "shown": s.shown, "running": s.running,
            "run": sorted(a.url for a in parent.articles)[:1] if parent else None,
        })
    return sorted(out, key=lambda s: (s["running"], s["urls"]))


def dump(snapshot: str, models: pathlib.Path | None) -> dict:
    data = json.loads((FIXTURES / snapshot).read_text())
    now = datetime.fromisoformat(data["taken"].replace("Z", "+00:00"))
    with tempfile.TemporaryDirectory() as tmp:
        tmp = pathlib.Path(tmp)
        app = create_app({"TESTING": True, "FETCH_LOOP": False,
                          "SQLALCHEMY_DATABASE_URI": f"sqlite:///{tmp / 'ref.db'}",
                          "SNAPSHOTS_DIR": str(tmp / "snapshots"),
                          "MODELS_DIR": str(models or tmp / "models")})
        with app.app_context():
            pipeline.clock = lambda: now
            pipeline._days.clear()
            pipeline._usual.clear()
            items, itn = snapshot_items(FIXTURES / snapshot)
            result = pipeline.run(lambda: items, lambda: itn, now)
            body = json.loads(page.publish(now))
            out = {"snapshot": snapshot, "now": data["taken"], "run": result,
                   "articles": _articles(), "stories": _stories(), "page": body}
            db.session.remove()
            return _round(out)


def dump_db(path: pathlib.Path, now: datetime, models: pathlib.Path | None) -> dict:
    """One regrouping and the page, on a copy of a real database."""
    app = create_app({"TESTING": True, "FETCH_LOOP": False, "SQLALCHEMY_DATABASE_URI": f"sqlite:///{path}",
                      "MODELS_DIR": str(models or path.parent / "no-models")})
    with app.app_context():
        pipeline.clock = lambda: now
        pipeline._days.clear()
        pipeline._usual.clear()
        stories = pipeline.regroup(now)
        pipeline.tally(now)
        del stories
        body = json.loads(page.publish(now))
        out = {"now": now.isoformat(), "stories": _stories(), "page": body}
        db.session.remove()
        return _round(out)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--models", type=pathlib.Path)
    ap.add_argument("--out", type=pathlib.Path, default=ROOT / "parity" / "reference")
    ap.add_argument("--db", type=pathlib.Path)
    ap.add_argument("--now")
    args = ap.parse_args()
    if args.db:
        ref = dump_db(args.db, datetime.fromisoformat(args.now), args.models)
        args.out.write_text(json.dumps(ref, ensure_ascii=False, indent=1, sort_keys=True) + "\n")
        running = sum(s["running"] for s in ref["stories"])
        shown = len(ref["page"]["stories"])
        print(f"{args.out}: {len(ref['stories'])} stories ({running} running), {shown} on the page")
        return
    out = args.out / ("models" if args.models else "rules")
    out.mkdir(parents=True, exist_ok=True)
    for snap in SNAPSHOTS:
        ref = dump(snap, args.models)
        path = out / snap.replace("snapshot-", "")
        path.write_text(json.dumps(ref, ensure_ascii=False, indent=1, sort_keys=True) + "\n")
        page_stories = len(ref["page"]["stories"])
        print(f"{path}: {len(ref['articles'])} articles, {len(ref['stories'])} stories, {page_stories} on the page")


if __name__ == "__main__":
    main()
