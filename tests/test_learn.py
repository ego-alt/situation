"""The small models (learn.py), your preference labels (labels.py) and their
training (tools/train.py), the off-the-shelf grouping, and the countries' local
times and cards."""
import gzip
import json
import random
import sqlite3

import pytest

import cluster
import embed
import geo
import labels
import learn
import train
from tests.conftest import SNAPSHOT_2, snapshot_items


def test_ranking_weights_come_back_from_answers():
    """Answers made with Wikipedia worth three outlets and a lead worth nothing."""
    rng = random.Random(0)
    truth = [1.0, 0.0, 3.0, 1.0]
    examples = []
    for _ in range(300):
        a = [rng.uniform(1, 8), rng.randint(0, 3), rng.random() < 0.3, rng.random() < 0.2]
        b = [rng.uniform(1, 8), rng.randint(0, 3), rng.random() < 0.3, rng.random() < 0.2]
        score = lambda f: sum(w * x for w, x in zip(truth, f, strict=True))  # noqa: E731
        examples.append((a, b, score(a) > score(b)))
    w = learn.fit_rank(examples)["weights"]
    assert w["breadth"] == 1 and w["lead"] < 0.3 and 2 < w["itn"] < 5


def test_a_place_model_can_learn_that_actors_are_not_places():
    """"Washington warns Iran": with the hand rule the US can win on mentions;
    trained on answers that say Iran, the actor's weight goes down."""
    story = [{"title": "Washington warns Tehran over strikes", "summary": "The White House said Iran must stop."},
             {"title": "US warns Iran", "summary": "Washington and the Pentagon issued a statement on Iran."}]
    isos, x = learn.place_candidates(story)
    assert "IR" in isos and "US" in isos
    model = learn.fit_place([(x, isos.index("IR"))] * 20)
    assert learn.choose_place(model, story) == "IR"
    assert learn.choose_place(model, [{"title": "Protests in Paris", "summary": ""}]) == "FR"



@pytest.mark.skipif(not embed.available(), reason="the embedding model isn't here")
def test_meaning_likeness_sees_past_different_words():
    v = embed.encode(["Riots spread across France after police shooting",
                      "French unrest continues for a third night", "Wildfire near an Alberta army base"])
    assert v[0] @ v[1] > 0.3 > v[0] @ v[2]


def test_local_time_where_it_happens():
    assert geo.timezone("FR") == "Europe/Paris"
    assert geo.timezone("US", 34.05, -118.24) == "America/Los_Angeles"
    assert geo.timezone("US") == "America/New_York"                     # the capital's
    assert geo.timezone("RU", 43.1, 131.9) == "Asia/Vladivostok"
    assert geo.timezone("HK") == "Asia/Hong_Kong"


def test_country_card():
    card = geo.country("FR")
    assert [card[k] for k in ("name", "capital", "leader", "zone")] == ["France", "Paris", "Macron", "Europe/Paris"]
    assert geo.country("XX") is None


@pytest.mark.skipif(not embed.available(), reason="the embedding model isn't here")
def test_grouping_by_meaning_when_switched_on():
    """instance/models/meaning.json switches grouping from the hand rules to
    average linkage on meaning; every article lands in exactly one story."""
    items, _ = snapshot_items()
    assert cluster.cluster(items) == cluster.by_rules(items)
    learn.save("meaning", {"cut": 0.55})
    groups = cluster.cluster(items)
    assert groups == cluster.by_meaning(items, 0.55) != cluster.by_rules(items)
    assert sorted(i for g in groups for i in g) == list(range(len(items)))


def test_labels_are_scored_and_trained(tmp_path, capsys):
    """Answers the app kept (its labels table, about a saved snapshot) are scored
    against the ranking and the bar, and the rank model is fitted on them."""
    name, older = "2026-10-19T1135", "2026-10-15T1135"       # the same articles, asked about twice
    folder = labels.snapshots_dir()
    folder.mkdir(parents=True)
    for n in (name, older):
        with gzip.open(folder / f"{n}.json.gz", "wt", encoding="utf-8") as f:
            f.write(SNAPSHOT_2.read_text())
    stories = sorted(((g, a) for g, a in labels.assessed(*labels.load_snapshot(name)) if a["outlets"] >= 2),
                     key=lambda s: -s[1]["score"])
    story = lambda k: {"headline": stories[k][1]["headline"], "urls": [a["url"] for a in stories[k][0]]}  # noqa: E731
    rows = [("show", story(0), {}, "yes"), ("show", story(len(stories) - 1), {}, "borderline")]
    rows += [("rank", story(k), story(k + 1), "a" if k % 3 else "b") for k in range(8)]
    db = tmp_path / "situation.db"
    with sqlite3.connect(db) as con:
        con.execute("CREATE TABLE labels (id INTEGER PRIMARY KEY, kind, snapshot, a JSON, b JSON, answer, at, "
                    "source DEFAULT 'you')")
        con.executemany("INSERT INTO labels (kind, snapshot, a, b, answer) VALUES (?, ?, ?, ?, ?)",
                        [(kind, n, json.dumps(a), json.dumps(b), answer) for n in (older, name)
                         for kind, a, b, answer in rows])
    judged = labels.read_labels(str(db))
    r = labels.evaluate(judged)
    assert r["bar_stories"] == 2 and r["bar_agreement"] == 1            # the top story is shown; borderline left out
    assert r["rank_pairs"] == 16 and 0 < r["rank_agreement"] < 1
    assert len(labels.rank_examples(judged)) == 16
    assert labels.split_holdout(judged) == (judged[:10], judged[10:])     # the newest two days are held out
    train.main(["train", str(db), "--only", "rank", "--save"])
    assert "rank: breadth 1" in capsys.readouterr().out
    assert learn.load("rank")["trained"]
