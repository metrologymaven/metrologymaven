"""Writes the fixtures of QUAL.CRA.CLASS, and the expected status files, from the spec page and not
from the Rust code. Every value is a placeholder, never a legal conclusion. CC-BY-4.0.

    python fixtures/qual/cra/class/make_fixtures.py [--check]
"""

import hashlib
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
NOTE = "# Invented data for the tests of `qual cra check-class` and `qual cra status` (QUAL.CRA.CLASS)."

FIELD_REVIEWED = 'status = "counsel_reviewed"\nreviewer_ref = "LEGAL-7"\nreviewed_on = "2027-01-10"\n'
FIELD_DRAFT = 'status = "draft"\n'


def classification(final, role_reviewed=True):
    return (
        f'{NOTE}\nschema = "qual-cra-class/1"\nfinal = {"true" if final else "false"}\n\n'
        f'[product_class]\nvalue = "placeholder-a"\n{FIELD_REVIEWED}\n'
        f'[role]\nvalue = "placeholder-b"\n{FIELD_REVIEWED if role_reviewed else FIELD_DRAFT}'
    )


def support(reviewed=True):
    review = '{ status = "counsel_reviewed", reviewer_ref = "LEGAL-8" }' if reviewed else '{ status = "draft" }'
    out = f'{NOTE}\nschema = "qual-cra-support/1"\n'
    for line in ["fid", "fid-verify", "inspect"]:
        out += (
            f'\n[[line]]\nid = "{line}"\nmonths = 36\nfixes = "The latest stable minor."\n'
            f'delivery = "A new patch release."\nreview = {review}\n'
        )
    return out


def sha256(text):
    return "sha256:" + hashlib.sha256(text.encode("utf-8")).hexdigest()


def status(support_text, class_text, reasons):
    """`cra/status.json` by the rules of the page; `None` for a file that is not there."""
    support_reasons = [r for r in reasons if r.startswith("support: ")]
    class_reasons = [r for r in reasons if r.startswith("classification: ")]
    doc = {
        "class_sha256": sha256(class_text) if class_text is not None else None,
        "classification_status": "draft" if class_reasons else "counsel_reviewed",
        "reasons": reasons,
        "schema": "qual-cra-status/1",
        "support_sha256": sha256(support_text) if support_text is not None else None,
        "support_status": "draft" if support_reasons else "counsel_reviewed",
    }
    return json.dumps(doc, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def outputs():
    cases = {
        "reviewed": (support(), classification(final=True), []),
        "draft": (
            support(),
            classification(final=False, role_reviewed=False),
            ["classification: role is a draft", "classification: not final"],
        ),
        "bad-final": (
            support(reviewed=False),
            classification(final=True, role_reviewed=False),
            [
                "support: fid is a draft",
                "support: fid-verify is a draft",
                "support: inspect is a draft",
                "classification: role is a draft",
            ],
        ),
    }
    out = {}
    for case, (s, c, reasons) in cases.items():
        out[f"{case}/support.toml"] = s
        out[f"{case}/classification.toml"] = c
        out[f"{case}/expected-status.json"] = status(s, c, reasons)
    # The record of `reviewed/` is not there.
    out["expected-missing.json"] = status(support(), None, ["classification: missing"])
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
        print(f"cra/class: {name} is stale")
    if check and stale:
        sys.exit(1)
    print(f"cra/class: {len(out)} files {'up to date' if check else 'written'}")


if __name__ == "__main__":
    main()
