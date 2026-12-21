"""A second labeller for stage 1: another model labels every article the first
did (the ground truth windows and the training articles), and where the two
disagree is printed. Run on the Mac; needs LLM_BASE_URL and LLM_API_KEY, and a
model (LLM_MODEL, or --model) other than the ones that made the labels it checks.

    uv run python -I tools/check_news_labels.py [--model qwen4-35b-a3b]

The labels go to news-check.json.gz in the ground truth folder and accumulate
run by run, kept if a run stops part way (a rubric change starts over; a
check by another model is left alone: move it aside to start a new one). tools/fit_news.py then scores
on the articles both labellers agree on as well as on all, and trains only on
agreed ones. Agreement is the ceiling for any method scored against the first
labels; where they disagree shows what the rubric (tools/label_week.py
NEWS_RUBRIC) leaves unclear. Both are stored as the labellers gave them: the app's rules
(a video page is never news) apply on reading, in `situation export news`. Every article
is checked, not just where a model errs, so the check can't favour the model.
"""
import argparse
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / "tools"))
import llm_caller  # noqa: E402

import groundtruth  # noqa: E402
import label_news  # noqa: E402
from label_week import NEWS_CHUNK, NEWS_RUBRIC, ask, model_of, news_request, parse_news  # noqa: E402


def path_of(folder: str | None) -> pathlib.Path:
    return groundtruth.directory(folder) / "news-check.json.gz"


def stored(folder: str | None = None) -> dict:
    """{"rubric", "model", "labels": {url: news-or-not}}: the check so far, empty
    without one (or after a rubric change)."""
    p = path_of(folder)
    store = groundtruth.read(p) if p.exists() else None
    return store if store and store["rubric"] == NEWS_RUBRIC else {"rubric": NEWS_RUBRIC, "model": None, "labels": {}}


def load(folder: str | None = None) -> dict[str, bool]:
    """{url: the second labeller's news-or-not}, empty without a check (or after a rubric change)."""
    return stored(folder)["labels"]


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--model", default=None, help="the model to check with (default: LLM_MODEL)")
    p.add_argument("--dir", default=None)
    args = p.parse_args()
    model = model_of(args.model)
    first_models = {w.get("model") for w in groundtruth.weeks(args.dir)} | set(label_news.load(args.dir)["models"])
    if model in first_models:
        sys.exit(f"{model} made labels this would check: a second opinion needs another model (--model)")
    store = stored(args.dir)
    if store["labels"] and store["model"] != model:
        sys.exit(f"{path_of(args.dir).name} is {store['model']}'s check ({len(store['labels'])} articles): "
                 f"move it aside to start one with {model}")
    labels = store["labels"]
    first = {a["url"]: (a, is_news) for a, is_news in groundtruth.labelled(args.dir)}
    first |= {u: (a, a["news"]) for u, a in label_news.load(args.dir)["articles"].items()}
    todo = [a for u, (a, _) in first.items() if u not in labels]
    chunks = [todo[k:k + NEWS_CHUNK] for k in range(0, len(todo), NEWS_CHUNK)]
    print(f"{len(first)} labelled articles, {len(labels)} checked already, "
          f"{len(todo)} to check in {len(chunks)} requests")

    failed = checked = 0
    try:
        for n, chunk in enumerate(chunks, 1):
            theirs = parse_news(ask(news_request(chunk, model)) or {}, len(chunk))
            if theirs is None:
                failed += 1
                continue
            labels |= dict(zip((a["url"] for a in chunk), theirs, strict=True))
            checked += len(chunk)
            print(f"\r{n}/{len(chunks)}", end="", flush=True)
    except llm_caller.LLMError as e:
        print(f"\nstopped at {n}/{len(chunks)}: {e}\nwhat's checked is kept: run it again to carry on")
    finally:
        if checked:
            groundtruth.write(path_of(args.dir), {"rubric": NEWS_RUBRIC, "model": model, "labels": labels})
    if chunks:
        print(f"\n{failed} requests didn't add up (run again)")

    both = [(a, ours, labels[u]) for u, (a, ours) in first.items() if u in labels]
    agree = sum(ours == theirs for _, ours, theirs in both)
    print(f"{model} agrees on {agree}/{len(both)} ({agree / max(len(both), 1):.1%})")
    for label, name in ((True, "labelled news, the check says not"), (False, "labelled not news, the check says news")):
        cases = [a for a, ours, theirs in both if ours is label and theirs is not label]
        print(f"\n{name} ({len(cases)}):")
        for a in cases[:20]:
            print(f"  {a['source']:10} {a['title'][:95]}")


if __name__ == "__main__":
    main()
