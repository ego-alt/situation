"""Write data/holidays-hk.json: Hong Kong's public holidays (statutory and general) for the
years around now, from the holidays library, as dates.breaks reads them: day → its names,
"; "-joined, by their everyday names (the port reads only the years a lookup asks for, as dates.breaks asks the
library for them). The Rust port reads this table, having no holidays library (lunar dates and the
rules for a holiday moved off a Sunday are the library's). Run it again before the last year
runs out: the port says so in `situation check` when the table ends within a year.

    uv run python tools/build_holidays.py
"""
import json
import pathlib
import re
from datetime import date

import holidays

FIRST, LAST = 2024, date.today().year + 12
OUT = pathlib.Path(__file__).resolve().parent.parent / "data" / "holidays-hk.json"

EVERYDAY = [
    (r" \(observed\)$", ""),
    (r"^The (second )?day following the Chinese Mid-Autumn Festival$", "Day after Mid-Autumn Festival"),
    (r"^The day following ", ""),
    (r"^[Tt]he first day of January$", "New Year's Day"),
    (r"^The (first|second) weekday after Christmas Day$", "Boxing Day"),
    (r"^(Lunar New Year)'s Day$|^The \w+ day of (Lunar New Year)$", "Lunar New Year"),
    (r"^[Tt]he Birthday of the Buddha$", "Buddha's Birthday"),
    (r"^Hong Kong Special Administrative Region ", "HKSAR "),
]


def everyday(names):
    """A day's names as people say them, each once: the day after a holiday is that holiday's."""
    said = []
    for name in names.split("; "):
        for pattern, plain in EVERYDAY:
            name = re.sub(pattern, plain, name)
        if name not in said:
            said.append(name)
    return "; ".join(said)


def main():
    found = holidays.country_holidays("HK", years=range(FIRST, LAST + 1), language="en_HK",
                                      categories=("public", "optional"))
    table = {d.isoformat(): everyday(names) for d, names in sorted(found.items())}
    OUT.write_text(json.dumps(table, ensure_ascii=False, indent=0) + "\n", encoding="utf-8")
    print(f"{OUT}: {len(table)} days, {FIRST}–{LAST}")


if __name__ == "__main__":
    main()
