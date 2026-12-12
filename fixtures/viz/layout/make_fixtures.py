#!/usr/bin/env python3
"""Deterministic golden fixture generator & verifier for VIZ.SHELL.DOCK.LAYOUT (`fixtures/viz/layout/`).

Generates canonical RFC 8785 JSON fake monitor configurations and role layout fixtures used by
`AC-1`, `AC-2`, `AC-3`, and `AC-6` tests in `fid-shell` and `fid-view-cmd`:
  - `monitors-single-1080p.json`    (AC-1 / AC-6: single 1920x1080 @ 100%)
  - `monitors-dual-1080p.json`      (AC-2 source: dual 1920x1080 @ 100% with 40px taskbar)
  - `monitors-laptop-768p.json`     (AC-2 target: single 1366x768 @ 100% with 40px taskbar)
  - `monitors-hidpi-neg-origin.json`(edge case: negative left origin + HiDPI 150%/200% + insets)
  - `layout-with-rpt-designer.json` (AC-3: saved layout referencing unregistered `rpt.designer`)

Usage:
  python3 fixtures/viz/layout/make_fixtures.py          # write/refresh fixtures
  python3 fixtures/viz/layout/make_fixtures.py --write  # write/refresh fixtures
  python3 fixtures/viz/layout/make_fixtures.py --check  # verify byte-for-byte
"""

from __future__ import annotations

import hashlib
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent


def canonical_bytes(obj: object) -> bytes:
    """RFC 8785 canonical JSON bytes matching `fid_canon::to_canonical_bytes` (LF-free, sorted keys)."""
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def monitor(
    index: int,
    x: int,
    y: int,
    width: int,
    height: int,
    scale_bps: int,
    work_area: tuple[int, int, int, int] | None = None,
) -> dict[str, object]:
    wx, wy, ww, wh = work_area if work_area is not None else (x, y, width, height)
    return {
        "index": index,
        "rect": {"x": x, "y": y, "width": width, "height": height},
        "work_area": {"x": wx, "y": wy, "width": ww, "height": wh},
        "scale_bps": scale_bps,
    }


def screen_fingerprint(monitors: list[dict[str, object]]) -> dict[str, object]:
    payload = {"monitor_count": len(monitors), "monitors": monitors}
    digest = "sha256:" + hashlib.sha256(canonical_bytes(payload)).hexdigest()
    return {
        "digest": digest,
        "monitor_count": len(monitors),
        "monitors": monitors,
    }


def build_fixtures() -> dict[str, bytes]:
    single_1080p_mons = [monitor(0, 0, 0, 1920, 1080, 10000)]
    dual_1080p_mons = [
        monitor(0, 0, 0, 1920, 1080, 10000, (0, 0, 1920, 1040)),
        monitor(1, 1920, 0, 1920, 1080, 10000, (1920, 0, 1920, 1040)),
    ]
    laptop_768p_mons = [monitor(0, 0, 0, 1366, 768, 10000, (0, 0, 1366, 728))]
    hidpi_neg_mons = [
        monitor(0, -1920, 0, 1920, 1080, 15000, (-1920, 32, 1920, 1048)),
        monitor(1, 0, 0, 2560, 1440, 20000, (48, 0, 2512, 1400)),
    ]

    layout_with_rpt_designer = {
        "id": "user.with_designer",
        "name": "Report Designer Workspace",
        "origin": "user",
        "screen": screen_fingerprint(single_1080p_mons),
        "panels": ["rpt.designer", "viz.results", "viz.tree", "viz.viewport"],
        "dock": {
            "primary_window": {
                "monitor_index": 0,
                "rect": {"x": 0, "y": 0, "width": 1920, "height": 1080},
            },
            "primary": {
                "kind": "split",
                "axis": "horizontal",
                "ratio_bps": 2500,
                "first": {"kind": "leaf", "tabs": ["viz.tree"], "active": 0},
                "second": {
                    "kind": "split",
                    "axis": "vertical",
                    "ratio_bps": 7000,
                    "first": {
                        "kind": "split",
                        "axis": "horizontal",
                        "ratio_bps": 6500,
                        "first": {"kind": "leaf", "tabs": ["viz.viewport"], "active": 0},
                        "second": {"kind": "leaf", "tabs": ["rpt.designer"], "active": 0},
                    },
                    "second": {"kind": "leaf", "tabs": ["viz.results"], "active": 0},
                },
            },
            "floating": [],
            "focused": "viz.viewport",
        },
    }

    return {
        "monitors-single-1080p.json": canonical_bytes({"monitors": single_1080p_mons}),
        "monitors-dual-1080p.json": canonical_bytes({"monitors": dual_1080p_mons}),
        "monitors-laptop-768p.json": canonical_bytes({"monitors": laptop_768p_mons}),
        "monitors-hidpi-neg-origin.json": canonical_bytes({"monitors": hidpi_neg_mons}),
        "layout-with-rpt-designer.json": canonical_bytes(layout_with_rpt_designer),
    }


def main(argv: list[str]) -> int:
    mode = "--write"
    if len(argv) == 2 and argv[1] in ("--check", "--write"):
        mode = argv[1]
    elif len(argv) > 1:
        sys.stderr.write("usage: make_fixtures.py [--check | --write]\n")
        return 2

    fixtures = build_fixtures()
    for name, expected in sorted(fixtures.items()):
        if b"\r" in expected:
            sys.stderr.write(f"error: generated fixture {name} contains CR byte\n")
            return 1
        target = HERE / name
        if mode == "--check":
            if not target.is_file():
                sys.stderr.write(f"error: missing fixture {target}\n")
                return 1
            actual = target.read_bytes()
            if actual != expected:
                sys.stderr.write(
                    f"error: {target} differs from expected canonical bytes "
                    f"(actual={len(actual)} B, expected={len(expected)} B)\n"
                )
                return 1
        else:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(expected)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
