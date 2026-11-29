"""Compare the Rust port's output for a snapshot with the Python reference.

    uv run python parity/compare.py parity/reference/rules/2026-10-18.json <rust output>

Articles are matched by URL and stories by their articles, so the first difference
says which stage drifted: an article's news call or places (stage 1), which articles
group together (stage 2), a story's score or tier, or the page. Floats are compared
to six places, as the reference keeps them. Exit status 1 when anything differs.
"""
import json
import sys


def norm(x):
    if isinstance(x, float):
        return round(x, 6)
    if isinstance(x, dict):
        return {k: norm(v) for k, v in x.items()}
    if isinstance(x, list):
        return [norm(v) for v in x]
    return x


def diff(a, b, path="", out=None, limit=40):
    """The paths where a and b differ, at most `limit`."""
    out = [] if out is None else out
    if len(out) >= limit:
        return out
    if isinstance(a, dict) and isinstance(b, dict):
        for k in sorted(set(a) | set(b)):
            if k not in a or k not in b:
                out.append(f"{path}.{k}: only in {'reference' if k in a else 'rust'}")
            else:
                diff(a[k], b[k], f"{path}.{k}", out, limit)
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            out.append(f"{path}: {len(a)} items in the reference, {len(b)} in rust")
        for i, (x, y) in enumerate(zip(a, b, strict=False)):
            diff(x, y, f"{path}[{i}]", out, limit)
    elif isinstance(a, float) or isinstance(b, float):
        if not (isinstance(a, int | float) and isinstance(b, int | float)) or abs(a - b) > 1e-6:
            out.append(f"{path}: {a!r} vs {b!r}")
    elif a != b:
        out.append(f"{path}: {a!r} vs {b!r}")
    return out


def main():
    ref, rust = (norm(json.load(open(p))) for p in sys.argv[1:3])
    problems = 0
    if "run" in ref:
        same = ref["run"] == rust["run"]
        print(f"run: {'same' if same else str(ref['run']) + ' vs ' + str(rust['run'])}")
        problems += not same

    ra = {a["url"]: a for a in ref.get("articles", [])}
    rb = {a["url"]: a for a in rust.get("articles", [])}
    bad = [(u, diff(ra[u], rb[u])) for u in ra if u in rb and diff(ra[u], rb[u])]
    missing = set(ra) ^ set(rb)
    print(f"articles: {len(ra)} vs {len(rb)}, {len(bad)} differ, {len(missing)} only on one side")
    for u, d in bad[:8]:
        print(f"   {u}\n      " + "\n      ".join(d[:6]))
    problems += len(bad) + len(missing)

    sa = {tuple(s["urls"]) + (s["running"],): s for s in ref["stories"]}
    sb = {tuple(s["urls"]) + (s["running"],): s for s in rust["stories"]}
    only_ref = [s for k, s in sa.items() if k not in sb]
    only_rust = [s for k, s in sb.items() if k not in sa]
    changed = [(k, diff(sa[k], sb[k])) for k in sa if k in sb and diff(sa[k], sb[k])]
    print(f"stories: {len(sa)} vs {len(sb)}; grouped differently: {len(only_ref)} reference-only, "
          f"{len(only_rust)} rust-only; same articles but differ: {len(changed)}")
    for s in only_ref[:5]:
        print(f"   reference only: {s['headline'][:70]!r} ({len(s['urls'])} articles)")
    for s in only_rust[:5]:
        print(f"   rust only:      {s['headline'][:70]!r} ({len(s['urls'])} articles)")
    for k, d in changed[:8]:
        print(f"   {sa[k]['headline'][:60]!r}\n      " + "\n      ".join(d[:6]))
    problems += len(only_ref) + len(only_rust) + len(changed)

    d = diff(ref["page"], rust["page"])
    print(f"page: {'same' if not d else f'{len(d)} differences'}")
    for line in d[:25]:
        print(f"   {line}")
    problems += len(d)
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
