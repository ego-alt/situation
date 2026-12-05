"""Score the ranking against your labels from /label, and fit the small models (learn.py).
Run on the Mac, on a copy of the database and the snapshots the labels were asked about:

    ssh pi 'sudo sqlite3 ~/Projects/situation/instance/situation.db ".backup /tmp/situation.db"'   # as root: WAL
    ssh pi 'sudo chown $USER /tmp/situation.db'
    scp pi:/tmp/situation.db /tmp/situation.db
    rsync -a pi:Projects/situation/instance/snapshots/ instance/snapshots/
    uv run python -I tools/train.py evaluate /tmp/situation.db              # the ranking and the bar
    uv run python -I tools/train.py evaluate /tmp/situation.db --set score.ITN_BONUS=3
    uv run python -I tools/train.py train /tmp/situation.db                 # fit rank and place, held out
    uv run python -I tools/train.py train /tmp/situation.db --save          # fit on everything, write instance/models
    uv run python -I tools/train.py dropped /tmp/situation.db               # what the news model leaves out

The Pi's instance/ belongs to the container's user, so a model goes in through the container:

    ssh pi 'docker exec -i situation sh -c "cat > /app/instance/models/rank.json"' < instance/models/rank.json

The app reads instance/models/ (rust/src/learn.rs) and looks again every minute, so a
copied model is in use without a restart. Grouping is scored against the ground truth
instead (tools/evaluate_grouping.py), and the news model is trained by tools/evaluate_news.py.
"""
import argparse
import importlib
import pathlib
import sqlite3
import sys
from contextlib import nullcontext
from datetime import UTC, datetime, timedelta

import numpy as np

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))
import learn  # noqa: E402
import news  # noqa: E402
from evaluation import groundtruth  # noqa: E402
from labels import HOLDOUT_DAYS, evaluate, place_examples, rank_examples, read_labels, split_holdout  # noqa: E402


def report(title: str, r: dict) -> str:
    pct = lambda x: "—" if x is None else f"{x:.0%}"  # noqa: E731
    return (f"{title:9} rank pairs {r['rank_pairs']:4}  agreement {pct(r['rank_agreement']):>4}   "
            f"bar {r['bar_stories']:3}  agreement {pct(r['bar_agreement']):>4}")


def describe(model: dict) -> str:
    if "features" in model and isinstance(model["weights"], list):
        return ", ".join(f"{f} {w:+.2f}" for f, w in zip(model["features"], model["weights"], strict=True))
    return ", ".join(f"{k} {v:g}" for k, v in model["weights"].items())


def evaluate_command(args):
    """Score the ranking and the bar on the older labels, the held-out ones and all."""
    for o in args.set:
        target, _, value = o.partition("=")
        module, _, name = target.rpartition(".")
        mod = importlib.import_module(module)
        if not hasattr(mod, name):
            sys.exit(f"{target} doesn't exist")
        setattr(mod, name, type(getattr(mod, name))(value))
    labels = read_labels(args.db)
    older, held = split_holdout(labels, HOLDOUT_DAYS if args.holdout is None else args.holdout)
    with learn.using({}) if args.hand else nullcontext():
        for title, part in (("older", older), ("held out", held), ("all", labels)):
            print(report(title, evaluate(part)))


def train_command(args):
    """Fit rank on your rankings and place on the ground truth's events, say how they
    do on held-out data against the hand rules, and with --save write them."""
    names = [n.strip() for n in args.only.split(",")]
    fitted = {}
    if "rank" in names:
        labels = read_labels(args.db)
        older, held = split_holdout(labels, HOLDOUT_DAYS)
        model = learn.fit_rank(rank_examples(older))
        if model is None:
            print("rank: too few rankings to fit yet")
        else:
            with learn.using({}):
                print(report("hand", evaluate(held)))
            with learn.using({"rank": model}):
                print(report("learned", evaluate(held)))
            fitted["rank"] = learn.fit_rank(rank_examples(labels))
    if "place" in names:
        windows = groundtruth.windows(args.groundtruth)
        if len(windows) < 2:
            print("place: needs two or more ground truth windows")
        else:
            model = learn.fit_place(place_examples(windows[:-1]))
            held = place_examples(windows[-1:])
            right = sum(int(np.argmax(x @ np.array(model["weights"]))) == t for x, t in held)
            hand = sum(int(np.argmax(x[:, learn.PLACE_FEATURES.index("share")])) == t for x, t in held)
            print(f"place on the newest window ({len(held)} events): hand rule {hand / len(held):.0%}, "
                  f"learned {right / len(held):.0%}")
            fitted["place"] = learn.fit_place(place_examples(windows))
    for name, model in fitted.items():
        print(f"{name}: {describe(model)}")
        if args.save and model:
            stamp = datetime.now(UTC).isoformat(timespec="minutes")
            print(f"saved {learn.save(name, {**model, 'trained': stamp})}")


def dropped_command(args):
    """List what the news model (news.py) leaves out, surest first, to skim for mistakes."""
    model = learn.load("news")
    since = (datetime.now(UTC) - timedelta(hours=args.hours)).strftime("%Y-%m-%d %H:%M:%S")
    con = sqlite3.connect(f"file:{args.db}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    items = [dict(r) for r in con.execute("SELECT source, outlet, title, summary, url, position FROM articles "
                                          "WHERE fetched >= ?", (since,))]
    con.close()
    p = news.chances(items, model) if model and items else None
    if p is None:
        print("no news model in use: the rules decide (news.is_news)")
        return
    out = sorted(((c, a) for a, c in zip(items, p, strict=True) if c >= model["threshold"]), key=lambda x: -x[0])
    print(f"{len(out)} of {len(items)} articles in the last {args.hours} hours left out "
          f"(threshold {model['threshold']:.2f})")
    for chance, a in out:
        print(f"  {chance:.2f}  {a['source']:11} {a['title'][:100]}")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    commands = parser.add_subparsers(dest="command", required=True)
    e = commands.add_parser("evaluate", help=evaluate_command.__doc__)
    e.add_argument("db", help="a copy of instance/situation.db")
    e.add_argument("--set", action="append", default=[], metavar="MODULE.NAME=VALUE",
                   help="try a setting, e.g. score.ITN_BONUS=3 (repeatable)")
    e.add_argument("--holdout", type=int, default=None, help="days of the newest labels to hold out")
    e.add_argument("--hand", action="store_true", help="the hand rules, ignoring any trained models")
    e.set_defaults(run=evaluate_command)
    t = commands.add_parser("train", help=train_command.__doc__)
    t.add_argument("db", help="a copy of instance/situation.db")
    t.add_argument("--save", action="store_true", help="fit on everything and write instance/models")
    t.add_argument("--only", default="rank,place", help="which models: rank (your labels), place (the ground truth)")
    t.add_argument("--groundtruth", default=None, help="the ground truth folder (default: groundtruth.directory())")
    t.set_defaults(run=train_command)
    d = commands.add_parser("dropped", help=dropped_command.__doc__)
    d.add_argument("db", help="a copy of instance/situation.db")
    d.add_argument("--hours", type=int, default=24, help="how far back to look")
    d.set_defaults(run=dropped_command)
    args = parser.parse_args(argv)
    args.run(args)


if __name__ == "__main__":
    main()
