# Dispatch

How the daily issue is made up, and where each part comes from. The code is in `rust/src/dispatch/`.

## The issue

- It's made up when it comes out, at 8 in Hong Kong, and fixed from then on. A day the server missed has no issue.
- Today's and the six before it are kept, each at its own address (`/dispatch/2026-11-12`).
- A section whose source doesn't answer is missed that day, and the line under the nameplate names it. With neither the print nor the bird, the issue waits for the next round.
- Nothing comes again until the rest of what its section could run has (`Shown`).
- A new section is one function in `sections/` and its place in `publish`.

**The woodcut** at its head is drawn in the page (`static/js/woodcut.js`) from the map's own coastline and the date: the mouth of the Pearl River, and the sky above Hong Kong at 9 that night, with its bright stars and the moon at its phase. The seal reads 邸報, the imperial court's gazette.

**Pictures** are dimmed from 7pm to 7am, on your clock.

## The print

A Japanese or Chinese print from the [Cleveland Museum of Art](https://www.clevelandart.org/open-access)'s open access collection (CC0), one of the hundred or so it wrote enough about.

## The poem

One of 669 poems and passages, kept in the app. About one day in ten it's a passage, with notes on its faintly underlined words.

| What | From | Built by |
|---|---|---|
| 唐詩三百首 | [chinese-poetry](https://github.com/chinese-poetry/chinese-poetry) (MIT), with 全唐詩's characters | `tools/add_poems.py` |
| 宋詞三百首 | [Wikisource](https://zh.wikisource.org/wiki/宋詞三百首) | `tools/add_poems.py` |
| 古文觀止 | [Project Gutenberg](https://www.gutenberg.org/ebooks/25225), kept where two other transcriptions bear it out | `tools/add_passages.py` |
| Notes | 教育部《[重編國語辭典修訂本](https://dict.revised.moe.edu.tw/)》 ([CC BY-ND 3.0 TW](https://creativecommons.org/licenses/by-nd/3.0/tw/), from [g0v/moedict-data](https://github.com/g0v/moedict-data)), in its own words, where it quotes that very passage | `tools/add_passages.py` |

The tools also cut the typeface down to the characters used.

## The bird

A species [Wikidata](https://www.wikidata.org/) knows to have a photograph, articles in English and Chinese, and articles in 40 languages or more. Its account is Wikipedia's (CC BY-SA); its photograph is Wikimedia Commons', shown only under an open licence, with who took it.

Under it, the bird it's **often mistaken for**, if one stands out (rarely two), from [iNaturalist](https://www.inaturalist.org/), where several people name each sighting: one that makes up at least 40% of the wrong names its sightings were given, at least 20 times, and at least five times in a thousand sightings. Most birds have none.

## The question

One yes/no question a day from [Polymarket](https://polymarket.com), read only: nothing is traded. You give your chance of Yes; once it settles, the next issue says what happened, with a Brier score for you and for the crowd.

**Chosen from** markets that:

- close within the week, but at least a day after the issue
- have the crowd between 20% and 80%, and at least $5k traded
- aren't about sport, crypto, novelties, deaths or attacks
- belong to an event not asked before (one market each, the nearest 50%)

The most traded in the past week wins; those within 10% of it are drawn at random.

**To think it through** you get the market's rule and last week's articles whose headlines name everything distinctive in the question. The crowd's odds show only once you've answered. A refunded market is void and not scored.

Answers stay in `instance/situation.db`, for each signed-in user.

## The dates

Each is said four times: two weeks ahead, a week ahead, the day before, and while it's on. From the day before, what there is to watch is listed in your own time, marked *Live* or *Replay*, never with a result.

| What | From |
|---|---|
| Hong Kong's public holidays, a run of them as one break | `data/holidays-hk.json`, built by `tools/build_holidays.py` |
| Climbing World Cups and World Championships with a boulder or lead semi-final or final | [ifsc-calendar](https://github.com/sportclimbing/ifsc-calendar) |
| The UFC's cards | ESPN's schedule |
