"""Write rust/src/journals.rs from journals.py: the journals Dispatch reads and the word
patterns that say which of their papers belong, so the Rust port reads the same ones. Run it
after changing journals.py.

    uv run python tools/build_journals_rs.py
"""
import json
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT))

import journals  # noqa: E402

OUT = ROOT / "rust" / "src" / "journals.rs"
TEXT = "&'static str"
FIELDS = [("key", TEXT), ("name", TEXT), ("issn", TEXT), ("scope", TEXT), ("commentary", TEXT), ("rank", "i64"),
          ("subject_feeds", "&'static [&'static str]"), ("cover_page", TEXT), ("commentary_page_type", TEXT),
          ("commentary_title", TEXT)]


def lit(s: str) -> str:
    return json.dumps(s, ensure_ascii=False)


def main():
    lines = [
        "//! The journals Dispatch reads and which of their papers belong (journals.py), written by",
        "//! tools/build_journals_rs.py: change journals.py, then run it again.",
        "",
        "pub struct Journal {",
        *(f"    pub {name}: {kind}," for name, kind in FIELDS),
        "}",
        "",
        "pub static JOURNALS: &[Journal] = &[",
    ]
    for j in journals.JOURNALS:
        feeds = ", ".join(lit(f) for f in j.subject_feeds)
        values = {"key": lit(j.key), "name": lit(j.name), "issn": lit(j.issn), "scope": lit(j.scope),
                  "commentary": lit(j.commentary), "rank": str(j.rank), "subject_feeds": f"&[{feeds}]",
                  "cover_page": lit(j.cover_page), "commentary_page_type": lit(j.commentary_page_type),
                  "commentary_title": lit(j.commentary_title)}
        lines.append("    Journal { " + ", ".join(f"{k}: {v}" for k, v in values.items()) + " },")
    lines += ["];", "", "pub fn by_key(key: &str) -> Option<&'static Journal> {",
              "    JOURNALS.iter().find(|j| j.key == key)", "}", "",
              "/// What the paper is about, each field's words as one pattern (case-insensitive).",
              "pub static FIELDS: &[(&str, &str)] = &["]
    lines += [f"    ({lit(k)}, {lit(r.pattern)})," for k, r in journals.FIELDS.items()]
    lines += ["];", "", "/// What it leaves out, whatever else a paper is about.",
              f"pub const LEFT_OUT: &str = {lit(journals.LEFT_OUT.pattern)};"]
    OUT.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"{OUT}: {len(journals.JOURNALS)} journals")


if __name__ == "__main__":
    main()
