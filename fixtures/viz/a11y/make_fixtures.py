#!/usr/bin/env python3
"""Deterministic golden fixture generator & verifier for VIZ.SHELL.A11Y.AXTREE (`fixtures/viz/a11y/`).

Generates canonical RFC 8785 JSON (`fixtures/viz/a11y/ids-min.json`) listing the exact
deterministic pre-order `WidgetId` sequence emitted by `DockHost::register_demo_panels()`
on `fixtures/projects/min.fid` (`AC-1`, `REQ-VIZ.SHELL.A11Y.AXTREE-002`).

Usage:
  python3 fixtures/viz/a11y/make_fixtures.py          # write/refresh fixture
  python3 fixtures/viz/a11y/make_fixtures.py --write  # write/refresh fixture
  python3 fixtures/viz/a11y/make_fixtures.py --check  # verify byte-for-byte
"""

from __future__ import annotations

import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
TARGET = HERE / "ids-min.json"

IDS_MIN_PAYLOAD = {
    "fixture": "fixtures/projects/min.fid",
    "format": "fid.a11y.ids",
    "project_uuid": "01936f00-0000-7000-8000-000000000001",
    "version": 1,
    "widget_ids": [
        "shell.window",
        "viz.tree",
        "viz.tree/title",
        "viz.tree/elements",
        "viz.tree/datum_a",
        "viz.tree/bore_cyl",
        "viz.tree/pos_tol",
        "viz.viewport",
        "viz.viewport/title",
        "viz.viewport/canvas",
        "viz.viewport/fit_view",
        "viz.results",
        "viz.results/title",
        "viz.results/characteristics",
        "viz.results/col_char",
        "viz.results/col_actual",
        "viz.results/row_1",
        "viz.results/val_1",
        "viz.results/row_2",
        "viz.results/val_2",
        "viz.results/row_3",
        "viz.results/val_3",
    ],
}


def canonical_bytes(obj: object) -> bytes:
    """RFC 8785 canonical JSON bytes matching `fid_canon::to_canonical_bytes` (LF-free, sorted keys)."""
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def main(argv: list[str]) -> int:
    mode = "--write"
    if len(argv) == 2 and argv[1] in ("--check", "--write"):
        mode = argv[1]
    elif len(argv) > 1:
        sys.stderr.write("usage: make_fixtures.py [--check | --write]\n")
        return 2

    expected = canonical_bytes(IDS_MIN_PAYLOAD)
    if b"\r" in expected:
        sys.stderr.write("error: generated fixture contains CR byte\n")
        return 1

    if mode == "--check":
        if not TARGET.is_file():
            sys.stderr.write(f"error: missing fixture {TARGET}\n")
            return 1
        actual = TARGET.read_bytes()
        if actual != expected:
            sys.stderr.write(
                f"error: {TARGET} differs from expected canonical bytes "
                f"(actual={len(actual)} B, expected={len(expected)} B)\n"
            )
            return 1
        return 0

    TARGET.parent.mkdir(parents=True, exist_ok=True)
    TARGET.write_bytes(expected)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
