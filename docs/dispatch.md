# Dispatch

How the daily issue is made, and where each part comes from. The code is in `rust/src/dispatch/`; a new section is one function in `sections/` and its place in `publish`.

It's made at 8 in Hong Kong and fixed from then on; the last seven are kept at their own addresses (`/dispatch/2026-11-12`). A section whose source doesn't answer is missed that day, and the nameplate says so. Nothing repeats until the rest of its section has run (`Shown`). The woodcut (`static/js/woodcut.js`) draws the Pearl River's mouth and that night's sky over Hong Kong; pictures dim from 7pm to 7am.

| Part | From |
|---|---|
| The print | A Japanese or Chinese print from the [Cleveland Museum of Art](https://www.clevelandart.org/open-access)'s open access collection (CC0) |
| 唐詩三百首 | [chinese-poetry](https://github.com/chinese-poetry/chinese-poetry) (MIT), `tools/add_poems.py` |
| 宋詞三百首 | [Wikisource](https://zh.wikisource.org/wiki/宋詞三百首), `tools/add_poems.py` |
| 古文觀止, about one day in ten | [Project Gutenberg](https://www.gutenberg.org/ebooks/25225), checked against two other transcriptions, `tools/add_passages.py` |
| Its notes | 教育部《[重編國語辭典修訂本](https://dict.revised.moe.edu.tw/)》 ([CC BY-ND 3.0 TW](https://creativecommons.org/licenses/by-nd/3.0/tw/), via [g0v/moedict-data](https://github.com/g0v/moedict-data)), where it quotes that passage |
| The bird | A species [Wikidata](https://www.wikidata.org/) has a photo and 40+ language articles for; Wikipedia's account (CC BY-SA), a Commons photo under an open licence. The bird it's often mistaken for comes from [iNaturalist](https://www.inaturalist.org/) identifications |
| The question | [Polymarket](https://polymarket.com), read only |
| Holidays | `data/holidays-hk.json`, from `tools/build_holidays.py` |
| Climbing | [ifsc-calendar](https://github.com/sportclimbing/ifsc-calendar): World Cups and Championships, boulder or lead semis and finals |
| The UFC | ESPN's schedule |

The tools cut the typeface down to the characters used.

**The question** is one yes/no market that closes within the week (but a day after the issue), with the crowd between 20% and 80%, $5k or more traded, not about sport, crypto, novelties, deaths or attacks, from an event not asked before. The most traded wins, with ties within 10% drawn at random. You see the rule and last week's matching headlines, give your chance, then see the crowd's. Once it settles, the next issue gives you and the crowd a Brier score. Answers are kept per user.

**Dates** are announced two weeks ahead, a week ahead, the day before and while on; from the day before, what to watch is listed in your time, marked *Live* or *Replay*, never with a result.
