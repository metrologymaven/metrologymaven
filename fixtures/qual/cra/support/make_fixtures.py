"""Writes the fixtures of QUAL.CRA.SUPPORT, and the expected page, from the spec page and not from
the Rust code. All product lines, periods and references are invented. CC-BY-4.0.

    python fixtures/qual/cra/support/make_fixtures.py [--check]
"""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
NOTE = "# Invented data for the tests of `qual cra support` (QUAL.CRA.SUPPORT)."

APPS = f"""{NOTE}
[[app]]
id = "inspect"
job = "Scan-to-CAD inspection"

[[app]]
id = "report"
job = "Reports"
"""

LTS = f"""{NOTE}
[policy]
min_window_months = 24

[[line]]
line = "1.2"
branch = "lts/1.2"
start = "2027-01-15"
end = "2029-01-15"
status = "supported"

[[line]]
line = "1.0"
branch = "lts/1.0"
start = "2025-01-15"
end = "2026-01-15"
status = "ended"
"""

FIXES = "The latest stable minor and every supported LTS line."
DELIVERY = "A new patch release through the usual channels; nothing is downloaded from inside the program."


def entry(line, months=36, review='{ status = "draft" }'):
    return f"""
[[line]]
id = "{line}"
months = {months}
fixes = "{FIXES}"
delivery = "{DELIVERY}"
review = {review}
"""


REVIEWED = '{ status = "counsel_reviewed", reviewer_ref = "LEGAL-7" }'
LINES = ["fid", "fid-verify", "inspect", "report"]


def support(skip=None, months=None, review=None):
    """`months` and `review` change the entry of `inspect`."""
    out = f'{NOTE}\nschema = "qual-cra-support/1"\n'
    for line in LINES:
        if line == skip:
            continue
        if line == "inspect":
            out += entry(line, months or 36, review or REVIEWED)
        else:
            out += entry(line)
    return out


def plain(s):
    """Markdown that shows the text as written."""
    return "".join("\\" + c if c in "\\`*_[]<>|#!~&" else c for c in s)


def page():
    """The page of the spec node: a fixed text and one row for each line, sorted by line."""
    head = (
        "# Support periods and security updates\n\n"
        "<!-- Written by `cargo xtask qual cra support` from `compliance/cra/support.toml`. Do not edit. -->\n\n"
        "For each product line: how long it gets security updates, which versions get them, and how they "
        "reach you. The statements concern Regulation (EU) 2024/2847, Article 13. A statement marked "
        '"draft" has not been reviewed by counsel and is not final.\n\n'
        "| Product line | Security updates for | Versions that get fixes | How fixes are delivered | Review |\n"
        "|---|---|---|---|---|\n"
    )
    rows = ""
    for line in sorted(LINES):
        review = "reviewed by counsel (LEGAL-7)" if line == "inspect" else "draft"
        rows += f"| `{line}` | 36 months | {plain(FIXES)} | {plain(DELIVERY)} | {review} |\n"
    return head + rows


def outputs():
    cases = {
        "ok": support(),
        "missing-line": support(skip="report"),
        "short": support(months=12),
        "no-reviewer": support(review='{ status = "counsel_reviewed" }'),
    }
    out = {}
    for case, data in cases.items():
        out[f"{case}/apps.toml"] = APPS
        out[f"{case}/lts.toml"] = LTS
        out[f"{case}/support.toml"] = data
    out["ok/expected-SUPPORT.md"] = page()
    return {name: text.encode("utf-8") for name, text in out.items()}


def main():
    check = "--check" in sys.argv[1:]
    out = outputs()
    there = {p.relative_to(HERE).as_posix() for p in HERE.rglob("*") if p.is_file()} - {"make_fixtures.py"}
    stale = sorted(there - set(out))
    for name, data in out.items():
        path = HERE / name
        if check:
            if not path.is_file() or path.read_bytes() != data:
                stale.append(name)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
    for name in stale:
        print(f"cra/support: {name} is stale")
    if check and stale:
        sys.exit(1)
    print(f"cra/support: {len(out)} files {'up to date' if check else 'written'}")


if __name__ == "__main__":
    main()
