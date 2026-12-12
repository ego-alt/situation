"""Fit and check stage 1's news model: which articles aren't news (opinion, video, live
pages, round-ups...). Run on the Mac, on what the app exports:

    rust/target/release/situation export news /tmp/news.json.gz
    uv run python -I tools/fit_news.py /tmp/news.json.gz            # how it does, cross-validated
    uv run python -I tools/fit_news.py /tmp/news.json.gz --save     # and write instance/models/news.json

The export holds every labelled article (the ground truth's windows, the test set, and
news-train.json.gz, for training only) with the model's inputs as the app computes them:
the rules' evidence, the outlet and url tokens and the meaning vector. Here only the
fitting happens: the vector cut to its MEANING main directions (PCA), tokens seen in
MIN_ARTICLES or more articles, and a logistic regression. The app applies the saved model
(rust/src/engine/news.rs `chances`) and drops what it scores at or above the threshold that gave
SHIP_PRECISION in cross-validation.
"""
import argparse
import gzip
import json
import pathlib
import random
import sys
from collections import Counter
from datetime import date

import numpy as np

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
import check_news_labels  # noqa: E402

TARGET = 0.95
SHIP_PRECISION = 0.90     # the app drops what the model is this sure of
MEANING = 64              # the embedding's main directions kept, of 256
MIN_ARTICLES = 25         # a token counts once this many training articles carry it


def scores(dropped: list[bool], truth: list[bool], draws: int = 1000, seed: int = 0) -> dict:
    """Precision and recall of dropping (truth: True = not news), with intervals."""
    def pr(idx):
        tp = sum(1 for i in idx if dropped[i] and truth[i])
        fp = sum(1 for i in idx if dropped[i] and not truth[i])
        fn = sum(1 for i in idx if not dropped[i] and truth[i])
        return (tp / (tp + fp) if tp + fp else 0.0), (tp / (tp + fn) if tp + fn else 0.0)
    n = len(truth)
    p, r = pr(range(n))
    rng = random.Random(seed)
    samples = sorted(pr([rng.randrange(n) for _ in range(n)]) for _ in range(draws))
    ps = sorted(s[0] for s in samples)
    rs = sorted(s[1] for s in samples)
    lo, hi = int(0.025 * draws), int(0.975 * draws) - 1
    return {"precision": p, "recall": r, "p_ci": (ps[lo], ps[hi]), "r_ci": (rs[lo], rs[hi]), "dropped": sum(dropped)}


def matrix(rows: list[dict], model: dict) -> np.ndarray:
    """Each article's numbers for the model, as rust/src/engine/news.rs `chances` makes them: the evidence,
    the vector's main directions, and its tokens."""
    index = {t: i for i, t in enumerate(model["tokens"])}
    flags = np.zeros((len(rows), len(index)))
    for row, a in enumerate(rows):
        for t in a["tokens"]:
            if t in index:
                flags[row, index[t]] = 1.0
    meaning = (np.array([a["vector"] for a in rows]) - np.array(model["mean"])) @ np.array(model["components"]).T
    return np.hstack([np.array([a["evidence"] for a in rows]), meaning, flags])


def chances(rows: list[dict], model: dict) -> np.ndarray:
    return 1 / (1 + np.exp(-(matrix(rows, model) @ np.array(model["weights"]) + model["bias"])))


def fit(rows: list[dict], not_news: list[bool], evidence: list[str]) -> dict:
    """The model, trained on these articles: about 150 numbers an article. Cutting from 548
    (all 256 directions, tokens seen 3 times) cost 0.6 points of F1, within noise."""
    from sklearn.decomposition import PCA
    from sklearn.linear_model import LogisticRegression
    seen = Counter(t for a in rows for t in set(a["tokens"]))
    pca = PCA(MEANING, random_state=0).fit(np.array([a["vector"] for a in rows]))
    model = {"evidence": evidence, "tokens": sorted(t for t, n in seen.items() if n >= MIN_ARTICLES),
             "mean": pca.mean_.tolist(), "components": pca.components_.tolist()}
    x = matrix(rows, model)
    lr = LogisticRegression(C=1.0, max_iter=5000, class_weight="balanced").fit(x, not_news)
    return model | {"weights": lr.coef_[0].tolist(), "bias": float(lr.intercept_[0]), "width": x.shape[1]}


def learned(rows, truth, splits, extra, trusted, evidence):
    """Each article's chance of not being news, from a model that never saw it: for each
    (train, test) split, a model trained on the train part (its trusted labels) and the
    training-only articles scores the test part. Nothing trains that is the same piece as
    something scored (one story in two feeds), so no copy is on both sides."""
    p, width = np.zeros(len(rows)), 0
    for train, test in splits:
        scored = {rows[i]["piece"] for i in test}
        train = [i for i in train if trusted[i] and rows[i]["piece"] not in scored]
        more = [a for a in extra if a["piece"] not in scored]
        labels = [truth[i] for i in train] + [a["not_news"] for a in more]
        model = fit([rows[i] for i in train] + more, labels, evidence)
        p[test], width = chances([rows[i] for i in test], model), model["width"]
    return p, width


def folds(rows, truth, k=5):
    """k splits, balanced for news and not, with every copy of a piece in the same one."""
    from sklearn.model_selection import StratifiedGroupKFold
    return list(StratifiedGroupKFold(k, shuffle=True, random_state=0).split(np.zeros(len(truth)), truth,
                                                                              [a["piece"] for a in rows]))


def by_window(rows):
    """Train on one window, test on another: closer to production, where the model meets
    a week it hasn't seen, and no story spans train and test."""
    names = [a["set"] for a in rows]
    return [(np.array([i for i, x in enumerate(names) if x != w]), np.array([i for i, x in enumerate(names) if x == w]))
            for w in sorted(set(names))]


def f1(s: dict) -> float:
    return 2 * s["precision"] * s["recall"] / ((s["precision"] + s["recall"]) or 1)


def operating(p: np.ndarray, truth: list[bool]) -> dict:
    """The threshold with the best F1, and for 90% and 95% precision the threshold with
    the most recall that keeps it, and that recall."""
    points = []
    for t in np.arange(0.02, 0.995, 0.005):
        s = scores(list(p >= t), truth, draws=1)
        points.append((float(t), s["precision"], s["recall"], f1(s)))
    at = {target: max([pt for pt in points if pt[1] >= target], key=lambda pt: pt[2], default=(1.0, 0, 0.0, 0))
          for target in (SHIP_PRECISION, TARGET)}
    return {"threshold": max(points, key=lambda pt: pt[3])[0],
            "recall_at": {k: pt[2] for k, pt in at.items()}, "threshold_at": {k: pt[0] for k, pt in at.items()}}


def table(methods: dict[str, list[bool]], truth: list[bool]):
    print(f"{'method':38} {'drops':>6}   {'precision':>22}   {'recall':>22}     F1")
    for name, dropped in methods.items():
        s = scores(dropped, truth)
        ok = "✓" if s["precision"] >= TARGET and s["recall"] >= TARGET else " "
        print(f"{name:38} {s['dropped']:6}   {s['precision']:5.1%} ({s['p_ci'][0]:.1%}–{s['p_ci'][1]:.1%})   "
              f"{s['recall']:5.1%} ({s['r_ci'][0]:.1%}–{s['r_ci'][1]:.1%})  {f1(s):5.1%} {ok}")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("export", help="what `situation export news` wrote")
    parser.add_argument("--save", action="store_true", help="train on every label and save instance/models/news.json")
    args = parser.parse_args()
    with gzip.open(args.export, "rt", encoding="utf-8") as f:
        data = json.load(f)
    evidence = data["evidence"]
    video = {a["url"]: a["video"] for a in data["articles"]}
    rows = [a for a in data["articles"] if a["set"] != "extra"]
    truth = [a["not_news"] for a in rows]
    windows = sorted({a["set"] for a in rows})
    print(f"{len(rows)} articles from {len(windows)} windows, {sum(truth)} not news ({sum(truth) / len(truth):.0%})\n")
    methods = {
        "headline": [bool(a["evidence"][evidence.index("headline")]) for a in rows],
        "url": [bool(a["evidence"][evidence.index("url")]) for a in rows],
        "rules: headline or url (is_news)": [a["rules_drop"] for a in rows],
    }
    # A second labeller's labels (tools/check_news_labels.py), if any: train only on labels
    # both agree on, and score on those as well as on all.
    # The labellers' answers as given, with the app's rule on top: a video page is never news.
    check = {u: v and not video.get(u, False) for u, v in check_news_labels.load().items()}
    trusted = [check.get(a["url"], not t) is not t for a, t in zip(rows, truth, strict=True)]
    agreed = lambda a: check.get(a["url"], not a["not_news"]) != a["not_news"]  # noqa: E731
    extra = [a for a in data["articles"] if a["set"] == "extra" and agreed(a)]
    variants = {"learned": learned(rows, truth, folds(rows, truth), extra, trusted, evidence),
                "learned, by window": learned(rows, truth, by_window(rows), extra, trusted, evidence)}
    notes = [f"learned: {len(extra)} training-only articles besides the folds; by window: trained on one window, "
             "tested on the other"]
    if check:
        disputed = trusted.count(False)
        notes.append(f"second labeller: {sum(a['url'] in check for a in rows)} checked, {disputed} disputed "
                     f"({disputed / len(trusted):.1%}), left out of training")
    for name, (p, width) in variants.items():
        op = operating(p, truth)
        methods[name] = list(p >= op["threshold"])
        methods[f"{name}, at 90% precision"] = list(p >= op["threshold_at"][SHIP_PRECISION])
        notes.append(f"  {name:38} {width:5} features, threshold {op['threshold']:.2f} (best F1), "
                     f"{op['threshold_at'][SHIP_PRECISION]:.2f} (90% precision); recall at 95% precision "
                     f"{op['recall_at'][TARGET]:.1%}")
    table(methods, truth)
    if check:
        keep = [i for i, t in enumerate(trusted) if t]
        print(f"\nwhere both labellers agree ({len(keep)} articles):")
        table({name: [dropped[i] for i in keep] for name, dropped in methods.items()}, [truth[i] for i in keep])
    print("\n" + "\n".join(notes))
    dropped = methods["learned"]
    print("\nby outlet, learned:")
    for outlet, _ in Counter(a["source"] for a in rows).most_common():
        idx = [i for i, a in enumerate(rows) if a["source"] == outlet]
        s = scores([dropped[i] for i in idx], [truth[i] for i in idx], draws=1)
        print(f"  {outlet:12} {len(idx):5} articles, {sum(truth[i] for i in idx):4} not news   "
              f"precision {s['precision']:5.1%}   recall {s['recall']:5.1%}")
    if args.save:
        p, _ = variants["learned"]
        keep = [i for i, t in enumerate(trusted) if t]
        labels = [truth[i] for i in keep] + [a["not_news"] for a in extra]
        model = fit([rows[i] for i in keep] + extra, labels, evidence)
        s = scores(methods["learned, at 90% precision"], truth, draws=1)
        model |= {"threshold": operating(p, truth)["threshold_at"][SHIP_PRECISION], "trained": date.today().isoformat(),
                  "articles": len(keep) + len(extra),
                  "cross_validated": {"precision": round(s["precision"], 3), "recall": round(s["recall"], 3)}}
        path = ROOT / "instance" / "models" / "news.json"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(model))
        print(f"\nsaved {path.relative_to(ROOT)}: {model['width']} features, threshold {model['threshold']:.3f}, "
              f"trained on {model['articles']} articles")


if __name__ == "__main__":
    main()
