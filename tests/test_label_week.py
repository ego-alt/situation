"""Reading Claude's answers when labelling a week (tools/label_week.py)."""
import label_week

COUNTRIES = {"FR", "GB"}


def test_events_must_cover_every_article_once():
    answer = {"stories": [{"articles": [1, 2], "place": "fr"}, {"articles": [3], "place": "none"}]}
    assert label_week.parse(answer, 3, COUNTRIES) == ([[0, 1], [2]], ["FR", "none"])
    assert label_week.parse({"stories": [{"articles": [1], "place": "fr"}]}, 2, COUNTRIES) is None      # one left out
    assert label_week.parse({"stories": [{"articles": [1], "place": "xx"}]}, 1, COUNTRIES) == ([[0]], [None])


def test_news_labels_must_cover_every_article_once():
    assert label_week.parse_news({"news": [1, 3], "not_news": [2]}, 3) == [True, False, True]
    assert label_week.parse_news({"news": [1], "not_news": [1]}, 1) is None        # in both lists
    assert label_week.parse_news({"news": [1], "not_news": []}, 2) is None          # one left out


def test_prompts_show_the_outlet_and_the_url_path():
    article = {"url": "https://x.com/opinion/2026/a", "title": "T", "outlet": "BBC", "summary": "", "published": None}
    assert "BBC · /opinion/2026/a" in label_week.news_prompt([article])
    article["published"] = "2026-12-11T09:30:00+00:00"
    assert "BBC · Fri 11 Dec 09:30 UTC" in label_week.prompt([article])
