"""Label news-or-not for every article in a database copy that has no label yet,
for training stage 1's model (tools/fit_news.py). Run on the Mac; needs
LLM_BASE_URL, LLM_API_KEY and LLM_MODEL (llm-caller).

    uv run python -I tools/label_news.py /tmp/situation.db [--dry-run]

Same rubric and requests as tools/label_week.py's news labels, but these are
for training only: articles in a ground truth week's windows, and the same
pieces under other urls (groundtruth.piece), are left out, so the test set
stays unseen. Labels go to news-train.json.gz in the ground truth
folder, and accumulate run by run (and are kept if a run stops part way); if
the rubric changes, they start over. The models that made them are recorded.
"""
import argparse
import pathlib
import sqlite3
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / "tools"))
import llm_caller  # noqa: E402

import groundtruth  # noqa: E402
from label_week import NEWS_CHUNK, NEWS_RUBRIC, ask, model_of, news_request, parse_news  # noqa: E402


def path_of(folder: str | None) -> pathlib.Path:
    return groundtruth.directory(folder) / "news-train.json.gz"


def load(folder: str | None = None) -> dict:
    """{"rubric", "models", "articles": {url: article with "news": bool}}, as the models
    labelled them (the app applies its rules on reading: a video page is never news)."""
    p = path_of(folder)
    store = groundtruth.read(p) if p.exists() else {"rubric": NEWS_RUBRIC, "articles": {}}
    model = store.pop("model", None)   # written before there could be more than one
    store["models"] = store.get("models") or ([model] if model else [])
    return store


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("db", help="a copy of instance/situation.db")
    p.add_argument("--dir", default=None)
    p.add_argument("--model", default=None, help="the model to ask (default: LLM_MODEL)")
    p.add_argument("--dry-run", action="store_true")
    args = p.parse_args()
    model = model_of(args.model, args.dry_run)
    store = load(args.dir)
    if store["rubric"] != NEWS_RUBRIC:
        print("the rubric changed: starting over")
        store = {"rubric": NEWS_RUBRIC, "models": [], "articles": {}}
    test = [a for a, _ in groundtruth.labelled(args.dir)]
    held_out = {a["url"] for a in test} | {groundtruth.piece(a["title"]) for a in test}
    con = sqlite3.connect(f"file:{args.db}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    rows = [dict(r) for r in con.execute("SELECT source, title, url, summary FROM articles")]
    con.close()
    fresh = lambda a: not {a["url"], groundtruth.piece(a["title"])} & held_out  # noqa: E731
    todo = [a for a in rows if fresh(a) and a["url"] not in store["articles"]]
    chunks = [todo[k:k + NEWS_CHUNK] for k in range(0, len(todo), NEWS_CHUNK)]
    print(f"{len(rows)} articles: {len(held_out & {a['url'] for a in rows})} in test windows, "
          f"{len(store['articles'])} labelled already, {len(todo)} to label in {len(chunks)} requests")
    if args.dry_run or not todo:
        return

    failed = labelled = 0
    try:
        for n, chunk in enumerate(chunks, 1):
            labels = parse_news(ask(news_request(chunk, model)) or {}, len(chunk))
            if labels is None:
                failed += 1
                continue
            store["articles"] |= {a["url"]: a | {"news": is_news} for a, is_news in zip(chunk, labels, strict=True)}
            labelled += len(chunk)
            print(f"\r{n}/{len(chunks)}", end="", flush=True)
    except llm_caller.LLMError as e:
        print(f"\nstopped at {n}/{len(chunks)}: {e}\nwhat's labelled is kept: run it again to carry on")
    finally:
        if labelled:
            store["models"] = sorted(set(store["models"]) | {model})
            groundtruth.write(path_of(args.dir), store)
    share = sum(not a["news"] for a in store["articles"].values()) / max(len(store["articles"]), 1)
    print(f"\n{len(store['articles'])} labelled ({share:.0%} not news); {failed} requests didn't add up (run again)")


if __name__ == "__main__":
    main()
