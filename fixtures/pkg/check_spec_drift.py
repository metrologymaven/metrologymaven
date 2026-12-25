#!/usr/bin/env python3
"""Drift check between the fid-pkg crate and the published Result Package spec
(TRUST.PKG.FIXTURE REQ-005, AC-4).

Fails, naming each item, when one of these exists in the code but not in
docs/result-package/v1.md, or the reverse:

- error codes: every `"pkg.<code>"` literal in crates/fid-pkg/src/error.rs and
  crates/fid-pkg/src/reader/error.rs, against the spec's `### `pkg.<code>`` headings;
- reason tags of `pkg.limit` and `pkg.malformed`: the LIMIT_REASONS / MALFORMED_REASONS arrays
  plus every `limit("<tag>"` / `malformed("<tag>"` use in crates/fid-pkg/src/reader/, and of
  `pkg.digest_mismatch`: every `ReadError::mismatch(_, "<tag>")` use, against the first column
  of the spec's `<!-- reasons pkg.<code> -->` tables;
- manifest fields and statement fields, each on their own: every `("<field>", ...)` key that
  `to_value` of `Manifest` and of `Statement` in crates/fid-pkg/src/manifest.rs writes, against the
  first column of the spec's `<!-- fields manifest -->` and `<!-- fields statement -->` tables;
- folders of members: `MEMBER_DIRS` in the same file, against the folders in the spec's
  `<!-- members -->` table, without `signatures/`, which is not for members.

It then runs a self-test: it adds an error code to a copy of the code text and checks that the
comparison fails naming it (AC-4), and likewise for everything else, also in the way that rustfmt
breaks a long call into lines, and for things that are only in the spec.

Stdlib only. Run: python fixtures/pkg/check_spec_drift.py
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC = ROOT / "docs/result-package/v1.md"
SRC = ROOT / "crates/fid-pkg/src"
ERROR_FILES = [SRC / "error.rs", SRC / "reader/error.rs"]
READER_FILES = sorted((SRC / "reader").glob("*.rs"))
MANIFEST_FILE = SRC / "manifest.rs"


def array(text, name):
    m = re.search(r"pub const " + name + r": \[&str; \d+\] = \[(.*?)\];", text, re.S)
    return set(re.findall(r'"([a-z0-9_]+)"', m.group(1))) if m else set()


# An argument list up to the last comma, with parentheses nested twice at most.
ARGUMENTS = r"(?:[^()]|\((?:[^()]|\([^()]*\))*\))*?,"


def written_fields(manifest_text, name):
    """The keys in `to_value` of one type, or nothing if it is not found."""
    body = re.search(r"\nimpl " + name + r" \{(?:(?!\nimpl ).)*?pub fn to_value\(&self\)(.*?)\n    \}", manifest_text, re.S)
    return set(re.findall(r'\(\s*"([A-Za-z_][A-Za-z0-9_]*)"\s*,', body.group(1))) if body else set()


def code_items(errors_text, reader_text, manifest_text):
    """{"codes": set, "reasons:<code>": set, "fields:<type>": set, "folders": set} from the crate's sources."""
    items = {"codes": set(re.findall(r'"(pkg\.[a-z0-9_]+)"', errors_text))}
    items["reasons:pkg.limit"] = array(errors_text, "LIMIT_REASONS") | set(
        re.findall(r'\blimit\(\s*"([a-z0-9_]+)"', reader_text))
    items["reasons:pkg.malformed"] = array(errors_text, "MALFORMED_REASONS") | set(
        re.findall(r'\bmalformed\(\s*"([a-z0-9_]+)"', reader_text))
    items["reasons:pkg.digest_mismatch"] = set(
        re.findall(r"ReadError::mismatch\(" + ARGUMENTS + r'\s*"([a-z0-9_]+)"\s*,?\s*\)', reader_text))
    items["fields:manifest"] = written_fields(manifest_text, "Manifest")
    items["fields:statement"] = written_fields(manifest_text, "Statement")
    items["folders"] = array(manifest_text, "MEMBER_DIRS")
    return items


def first_column(block):
    return set(re.findall(r"^\| `([^`]+)` \|", block, re.M))


def spec_items(spec_text):
    items = {"codes": set(re.findall(r"^### `(pkg\.[a-z0-9_]+)`\s*$", spec_text, re.M))}
    for m in re.finditer(r"<!-- reasons (pkg\.[a-z0-9_]+) -->(.*?)<!-- /reasons -->", spec_text, re.S):
        items["reasons:" + m.group(1)] = first_column(m.group(2))
    for m in re.finditer(r"<!-- fields ([a-z]+) -->(.*?)<!-- /fields -->", spec_text, re.S):
        items["fields:" + m.group(1)] = first_column(m.group(2))
    for m in re.finditer(r"<!-- members -->(.*?)<!-- /members -->", spec_text, re.S):
        items["folders"] = {p.split("/")[0] for p in first_column(m.group(1)) if "/" in p} - {"signatures"}
    return items


def compare(code, spec):
    out = []
    for key in sorted(set(code) | set(spec)):
        c, s = code.get(key, set()), spec.get(key, set())
        for x in sorted(c - s):
            out.append(f"spec.drift {key}: `{x}` is in the code but not in docs/result-package/v1.md")
        for x in sorted(s - c):
            out.append(f"spec.drift {key}: `{x}` is in docs/result-package/v1.md but not in the code")
    return out


def self_test(errors_text, reader_text, manifest_text, spec_text):
    def drift(errors="", reader="", manifest=("", ""), spec=("", "")):
        for text, (old, _) in ((manifest_text, manifest), (spec_text, spec)):
            assert old in text, f"self-test: {old!r} is gone"
        code = code_items(errors_text + errors, reader_text + reader, manifest_text.replace(*manifest, 1))
        return compare(code, spec_items(spec_text.replace(*spec, 1)))

    only_code, only_spec = "is in the code but not", "but not in the code"
    for key, name, where, got in [
        ("codes", "pkg.injected", only_code, drift(errors='\nReadError::Injected => "pkg.injected",\n')),
        ("reasons:pkg.limit", "injected", only_code, drift(reader='\nlimit(\n    "injected",\n    "x",\n)')),
        ("reasons:pkg.malformed", "injected", only_code, drift(reader='\nmalformed("injected", "x")')),
        ("reasons:pkg.digest_mismatch", "injected", only_code,
         drift(reader='\nReadError::mismatch(\n    a.b(c.d()).as_str(),\n    "injected",\n)')),
        ("fields:manifest", "injected", only_code,
         drift(manifest=('("members", CValue::Arr(members)),', '("members", CValue::Arr(members)), ("injected", x),'))),
        ("fields:statement", "injected", only_code,
         drift(manifest=('("subject", CValue::Arr(subject)),', '("subject", CValue::Arr(subject)), ("injected", x),'))),
        ("folders", "injected", only_code, drift(manifest=('] = ["interp", "journal"', '] = ["injected", "interp", "journal"'))),
        ("codes", "pkg.injected", only_spec, drift(spec=("### `pkg.io`", "### `pkg.injected`\n\n### `pkg.io`"))),
        # A field of the statement in the table of the manifest.
        ("fields:manifest", "result_count", only_spec,
         drift(spec=("| `created_by` |", "| `result_count` | string | x |\n| `created_by` |"))),
        ("folders", "injected", only_spec, drift(spec=("| `kernel/manifest.json` |", "| `injected/x` | x | x |\n| `kernel/manifest.json` |"))),
    ]:
        assert len(got) == 1 and f"{key}: `{name}`" in got[0] and where in got[0], (key, name, got)


def main():
    errors_text = "\n".join(p.read_text(encoding="utf-8") for p in ERROR_FILES)
    reader_text = "\n".join(p.read_text(encoding="utf-8") for p in READER_FILES)
    manifest_text = MANIFEST_FILE.read_text(encoding="utf-8")
    code = code_items(errors_text, reader_text, manifest_text)
    spec_text = SPEC.read_text(encoding="utf-8")
    spec = spec_items(spec_text)
    for key in ("codes", "reasons:pkg.limit", "reasons:pkg.malformed", "reasons:pkg.digest_mismatch",
                "fields:manifest", "fields:statement", "folders"):
        if not code.get(key):
            print(f"spec.drift {key}: nothing found in the code; the extraction patterns are stale")
            return 1
    problems = compare(code, spec)
    for p in problems:
        print(p)
    if problems:
        return 1
    self_test(errors_text, reader_text, manifest_text, spec_text)
    n = {k: len(v) for k, v in code.items()}
    print(f"spec and code agree: {n['codes']} codes, {n['reasons:pkg.limit']} limit, "
          f"{n['reasons:pkg.malformed']} malformed and {n['reasons:pkg.digest_mismatch']} digest reasons, "
          f"{n['fields:manifest']} manifest and {n['fields:statement']} statement fields, {n['folders']} folders; "
          "the self-test finds each kind of difference")
    return 0


if __name__ == "__main__":
    sys.exit(main())
