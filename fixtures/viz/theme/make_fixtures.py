#!/usr/bin/env python3
"""Deterministic synthetic fixture generator for VIZ.SHELL.THEME.TOKENS (`fixtures/viz/theme/`).

Generates project-authored test tokens (intentionally distinct from UX release values in
`design/tokens/`, per `spec/viz/shell/theme/tokens/NODE.md:63`) while keeping:
- complete `fid-design-package@1` compliance (`fid-design pkg-check` = 0 findings),
- WCAG 2.2 AA/AAA contrast compliance (`>= 4.5:1` light/dark/floor, `>= 7.0:1` hc,
  `>= 3.0:1` focus/non-text) for Wave-2 `VIZ.SHELL.THEME.CHECK` AC-1 reuse,
- exact `VIZ.OVERLAY.STATUS` locked status & out-of-tolerance parity (`fid-overlay::LOCKED`),
- byte-exact RFC 8785 canonical expected theme resolution JSONs for AC-1,
- AC-2 `skin-status-override`, AC-3 `skin-brand-ok` (with deterministic stdlib PNG & SVG),
- AC-4 `pkg-bad-alias`,
- `VIZ.SHELL.THEME.CHECK` AC-2 `pkg-low-contrast` (light theme grey text at ~3.0:1).

Usage:
  python3 fixtures/viz/theme/make_fixtures.py          # write/refresh fixtures
  python3 fixtures/viz/theme/make_fixtures.py --check  # verify byte-for-byte
"""

from __future__ import annotations

import hashlib
import json
import math
import pathlib
import struct
import sys
import zlib

HERE = pathlib.Path(__file__).resolve().parent

# Locked VIZ.OVERLAY.STATUS palette (exact parity with fid-overlay::status::LOCKED).
LOCKED_STATUS = {
    "light": {
        "conforms": "#004b61",
        "nonconforms": "#a00013",
        "indeterminate": "#221d06",
        "not-decidable": "#1c1f0c",
        "not-evaluated": "#000000",
        "stale": "#5b3d00",
    },
    "dark": {
        "conforms": "#3ceeff",
        "nonconforms": "#ffcb93",
        "indeterminate": "#fef7db",
        "not-decidable": "#f6fae1",
        "not-evaluated": "#ebf1d1",
        "stale": "#f8d700",
    },
    "hc": {
        "conforms": "#004b61",
        "nonconforms": "#a90617",
        "indeterminate": "#221d06",
        "not-decidable": "#1c1f0c",
        "not-evaluated": "#000000",
        "stale": "#6b3100",
    },
    "floor": {
        "conforms": "#004b61",
        "nonconforms": "#a00013",
        "indeterminate": "#221d06",
        "not-decidable": "#1c1f0c",
        "not-evaluated": "#000000",
        "stale": "#5b3d00",
    },
}
LOCKED_UNDER = "#7c6d45"
LOCKED_OVER = "#8b5f57"

# Project-authored synthetic primitive colors (distinct from UX release values in design/tokens/).
PRIMITIVE_COLORS = {
    "slate": {
        "0": "#fcfdff",
        "50": "#f1f4f8",
        "100": "#e4e9f0",
        "200": "#cdd4de",
        "300": "#b4bec9",
        "400": "#96a1ad",
        "600": "#525b66",
        "700": "#4b545f",
        "800": "#3d4550",
        "850": "#3b424d",
        "900": "#262b33",
        "925": "#22262c",
        "950": "#15181d",
        "975": "#14171c",
        "1000": "#0b0d10",
        "hc-sunken": "#eff2f6",
        "dark-raised": "#232830",
        "dark-sec": "#dce2ea",
        "dark-muted": "#c6cfd9",
    },
    "cobalt": {
        "50": "#e8f1fb",
        "200": "#bddaff",
        "250": "#a6ceff",
        "300": "#8ec0ff",
        "600": "#1f5fa8",
        "700": "#15457a",
        "800": "#103661",
        "900": "#0b2442",
        "950": "#16263b",
    },
    "jade": {
        "50": "#e6faf8",
        "200": "#b8efe9",
        "400": "#48c9c0",
        "600": "#00756e",
        "700": "#005e58",
        "800": "#004c47",
        "900": "#003632",
        "950": "#0f2624",
    },
    "plum": {
        "200": "#f9d2ee",
        "250": "#ffd1f6",
        "400": "#ec84d4",
        "600": "#9c2b82",
        "700": "#801f69",
        "800": "#6b1457",
        "900": "#4f1341",
        "950": "#3e0b32",
    },
    # Locked status primitives matching VIZ.OVERLAY.STATUS::LOCKED.
    "status": {
        "conforms-light": LOCKED_STATUS["light"]["conforms"],
        "conforms-dark": LOCKED_STATUS["dark"]["conforms"],
        "nonconforms-light": LOCKED_STATUS["light"]["nonconforms"],
        "nonconforms-dark": LOCKED_STATUS["dark"]["nonconforms"],
        "nonconforms-hc": LOCKED_STATUS["hc"]["nonconforms"],
        "indeterminate-light": LOCKED_STATUS["light"]["indeterminate"],
        "indeterminate-dark": LOCKED_STATUS["dark"]["indeterminate"],
        "not-decidable-light": LOCKED_STATUS["light"]["not-decidable"],
        "not-decidable-dark": LOCKED_STATUS["dark"]["not-decidable"],
        "not-evaluated-light": LOCKED_STATUS["light"]["not-evaluated"],
        "not-evaluated-dark": LOCKED_STATUS["dark"]["not-evaluated"],
        "stale-light": LOCKED_STATUS["light"]["stale"],
        "stale-dark": LOCKED_STATUS["dark"]["stale"],
        "stale-hc": LOCKED_STATUS["hc"]["stale"],
    },
}

THEME_BINDINGS = {
    "light": {
        "sem.agent.accent": "{prim.color.jade.600}",
        "sem.agent.surface": "{prim.color.jade.50}",
        "sem.agent.text": "{prim.color.jade.800}",
        "sem.border.strong": "{prim.color.slate.600}",
        "sem.border.subtle": "{prim.color.slate.200}",
        "sem.border.value.claimed": "{prim.color.plum.600}",
        "sem.brand.accent": "{prim.color.cobalt.600}",
        "sem.brand.accent-hover": "{prim.color.cobalt.700}",
        "sem.brand.on-accent": "{prim.color.slate.0}",
        "sem.brand.subtle": "{prim.color.cobalt.50}",
        "sem.focus.ring": "{prim.color.cobalt.600}",
        "sem.status.conforms": "{prim.color.status.conforms-light}",
        "sem.status.indeterminate": "{prim.color.status.indeterminate-light}",
        "sem.status.nonconforms": "{prim.color.status.nonconforms-light}",
        "sem.status.not-decidable": "{prim.color.status.not-decidable-light}",
        "sem.status.not-evaluated": "{prim.color.status.not-evaluated-light}",
        "sem.status.stale": "{prim.color.status.stale-light}",
        "sem.surface.base": "{prim.color.slate.0}",
        "sem.surface.inverse": "{prim.color.slate.925}",
        "sem.surface.raised": "{prim.color.slate.50}",
        "sem.surface.sunken": "{prim.color.slate.100}",
        "sem.surface.value.claimed": "{prim.color.plum.200}",
        "sem.text.inverse": "{prim.color.slate.50}",
        "sem.text.link": "{prim.color.cobalt.700}",
        "sem.text.muted": "{prim.color.slate.850}",
        "sem.text.primary": "{prim.color.slate.975}",
        "sem.text.secondary": "{prim.color.slate.900}",
        "sem.text.value.claimed": "{prim.color.plum.900}",
        "sem.text.value.measured": "{prim.color.slate.975}",
    },
    "dark": {
        "sem.agent.accent": "{prim.color.jade.400}",
        "sem.agent.surface": "{prim.color.jade.950}",
        "sem.agent.text": "{prim.color.jade.200}",
        "sem.border.strong": "{prim.color.slate.400}",
        "sem.border.subtle": "{prim.color.slate.800}",
        "sem.border.value.claimed": "{prim.color.plum.400}",
        "sem.brand.accent": "{prim.color.cobalt.300}",
        "sem.brand.accent-hover": "{prim.color.cobalt.200}",
        "sem.brand.on-accent": "{prim.color.slate.1000}",
        "sem.brand.subtle": "{prim.color.cobalt.950}",
        "sem.focus.ring": "{prim.color.cobalt.300}",
        "sem.status.conforms": "{prim.color.status.conforms-dark}",
        "sem.status.indeterminate": "{prim.color.status.indeterminate-dark}",
        "sem.status.nonconforms": "{prim.color.status.nonconforms-dark}",
        "sem.status.not-decidable": "{prim.color.status.not-decidable-dark}",
        "sem.status.not-evaluated": "{prim.color.status.not-evaluated-dark}",
        "sem.status.stale": "{prim.color.status.stale-dark}",
        "sem.surface.base": "{prim.color.slate.950}",
        "sem.surface.inverse": "{prim.color.slate.100}",
        "sem.surface.raised": "{prim.color.slate.dark-raised}",
        "sem.surface.sunken": "{prim.color.slate.1000}",
        "sem.surface.value.claimed": "{prim.color.plum.900}",
        "sem.text.inverse": "{prim.color.slate.950}",
        "sem.text.link": "{prim.color.cobalt.250}",
        "sem.text.muted": "{prim.color.slate.dark-muted}",
        "sem.text.primary": "{prim.color.slate.50}",
        "sem.text.secondary": "{prim.color.slate.dark-sec}",
        "sem.text.value.claimed": "{prim.color.plum.250}",
        "sem.text.value.measured": "{prim.color.slate.50}",
    },
    "hc": {
        "sem.agent.accent": "{prim.color.jade.800}",
        "sem.agent.surface": "{prim.color.slate.0}",
        "sem.agent.text": "{prim.color.jade.900}",
        "sem.border.strong": "{prim.color.slate.1000}",
        "sem.border.subtle": "{prim.color.slate.700}",
        "sem.border.value.claimed": "{prim.color.plum.800}",
        "sem.brand.accent": "{prim.color.cobalt.800}",
        "sem.brand.accent-hover": "{prim.color.cobalt.900}",
        "sem.brand.on-accent": "{prim.color.slate.0}",
        "sem.brand.subtle": "{prim.color.cobalt.50}",
        "sem.focus.ring": "{prim.color.cobalt.800}",
        "sem.status.conforms": "{prim.color.status.conforms-light}",
        "sem.status.indeterminate": "{prim.color.status.indeterminate-light}",
        "sem.status.nonconforms": "{prim.color.status.nonconforms-hc}",
        "sem.status.not-decidable": "{prim.color.status.not-decidable-light}",
        "sem.status.not-evaluated": "{prim.color.status.not-evaluated-light}",
        "sem.status.stale": "{prim.color.status.stale-hc}",
        "sem.surface.base": "{prim.color.slate.0}",
        "sem.surface.inverse": "{prim.color.slate.1000}",
        "sem.surface.raised": "{prim.color.slate.0}",
        "sem.surface.sunken": "{prim.color.slate.hc-sunken}",
        "sem.surface.value.claimed": "{prim.color.plum.200}",
        "sem.text.inverse": "{prim.color.slate.0}",
        "sem.text.link": "{prim.color.cobalt.800}",
        "sem.text.muted": "{prim.color.slate.925}",
        "sem.text.primary": "{prim.color.slate.1000}",
        "sem.text.secondary": "{prim.color.slate.975}",
        "sem.text.value.claimed": "{prim.color.plum.950}",
        "sem.text.value.measured": "{prim.color.slate.1000}",
    },
    "floor": {
        "sem.agent.accent": "{prim.color.jade.700}",
        "sem.agent.surface": "{prim.color.jade.50}",
        "sem.agent.text": "{prim.color.jade.900}",
        "sem.border.strong": "{prim.color.slate.600}",
        "sem.border.subtle": "{prim.color.slate.300}",
        "sem.border.value.claimed": "{prim.color.plum.700}",
        "sem.brand.accent": "{prim.color.cobalt.700}",
        "sem.brand.accent-hover": "{prim.color.cobalt.800}",
        "sem.brand.on-accent": "{prim.color.slate.0}",
        "sem.brand.subtle": "{prim.color.cobalt.50}",
        "sem.focus.ring": "{prim.color.cobalt.700}",
        "sem.status.conforms": "{prim.color.status.conforms-light}",
        "sem.status.indeterminate": "{prim.color.status.indeterminate-light}",
        "sem.status.nonconforms": "{prim.color.status.nonconforms-light}",
        "sem.status.not-decidable": "{prim.color.status.not-decidable-light}",
        "sem.status.not-evaluated": "{prim.color.status.not-evaluated-light}",
        "sem.status.stale": "{prim.color.status.stale-light}",
        "sem.surface.base": "{prim.color.slate.0}",
        "sem.surface.inverse": "{prim.color.slate.925}",
        "sem.surface.raised": "{prim.color.slate.50}",
        "sem.surface.sunken": "{prim.color.slate.100}",
        "sem.surface.value.claimed": "{prim.color.plum.200}",
        "sem.text.inverse": "{prim.color.slate.0}",
        "sem.text.link": "{prim.color.cobalt.800}",
        "sem.text.muted": "{prim.color.slate.850}",
        "sem.text.primary": "{prim.color.slate.975}",
        "sem.text.secondary": "{prim.color.slate.900}",
        "sem.text.value.claimed": "{prim.color.plum.900}",
        "sem.text.value.measured": "{prim.color.slate.975}",
    },
}

COMPONENT_ALIASES = {
    "button": {
        "comp.button.bg.primary": "{sem.brand.accent}",
        "comp.button.bg.primary-hover": "{sem.brand.accent-hover}",
        "comp.button.border.secondary": "{sem.border.strong}",
        "comp.button.fg.primary": "{sem.brand.on-accent}",
        "comp.button.fg.secondary": "{sem.text.primary}",
    },
    "input": {
        "comp.input.bg.default": "{sem.surface.base}",
        "comp.input.border.default": "{sem.border.strong}",
        "comp.input.border.focus": "{sem.focus.ring}",
        "comp.input.fg.default": "{sem.text.primary}",
        "comp.input.fg.placeholder": "{sem.text.muted}",
    },
    "table": {
        "comp.table.bg.header": "{sem.surface.sunken}",
        "comp.table.bg.selected": "{sem.brand.subtle}",
        "comp.table.border.row": "{sem.border.subtle}",
        "comp.table.fg.header": "{sem.text.secondary}",
    },
    "value": {
        "comp.value.bg.claimed": "{sem.surface.value.claimed}",
        "comp.value.border.claimed": "{sem.border.value.claimed}",
        "comp.value.fg.claimed": "{sem.text.value.claimed}",
        "comp.value.fg.measured": "{sem.text.value.measured}",
    },
}

# Project-authored synthetic spacing values (distinct from UX release 0/4/8/12/16...).
PRIM_SPACE = {
    "0": 0,
    "1": 4,
    "2": 6,
    "3": 10,
    "4": 14,
    "5": 18,
    "6": 22,
    "8": 30,
    "10": 38,
    "12": 46,
    "16": 60,
}

DENSITY_BINDINGS = {
    "comfortable": {
        "sem.space.gap.xs": "{prim.space.1}",
        "sem.space.gap.sm": "{prim.space.2}",
        "sem.space.gap.md": "{prim.space.4}",
        "sem.space.gap.lg": "{prim.space.6}",
        "sem.space.inset.xs": "{prim.space.1}",
        "sem.space.inset.sm": "{prim.space.2}",
        "sem.space.inset.md": "{prim.space.3}",
        "sem.space.inset.lg": "{prim.space.4}",
        "sem.space.stack.sm": "{prim.space.2}",
        "sem.space.stack.md": "{prim.space.4}",
        "sem.space.stack.lg": "{prim.space.8}",
    },
    "compact": {
        "sem.space.gap.xs": "{prim.space.1}",
        "sem.space.gap.sm": "{prim.space.1}",
        "sem.space.gap.md": "{prim.space.2}",
        "sem.space.gap.lg": "{prim.space.4}",
        "sem.space.inset.xs": "{prim.space.1}",
        "sem.space.inset.sm": "{prim.space.1}",
        "sem.space.inset.md": "{prim.space.2}",
        "sem.space.inset.lg": "{prim.space.3}",
        "sem.space.stack.sm": "{prim.space.1}",
        "sem.space.stack.md": "{prim.space.2}",
        "sem.space.stack.lg": "{prim.space.6}",
    },
}

DENSITY_TARGET_MIN = {
    "comfortable": {"light": 36, "dark": 36, "hc": 36, "floor": 52},
    "compact": {"light": 28, "dark": 28, "hc": 28, "floor": 44},
}

# Project-authored synthetic typography (distinct from UX release fonts/sizes).
TYPE_ROLES = {
    "body": {
        "light": ("Test Sans", 15, 400, 1.4, []),
        "dark": ("Test Sans", 15, 400, 1.4, []),
        "hc": ("Test Sans", 15, 500, 1.4, []),
        "floor": ("Test Sans", 19, 500, 1.45, []),
    },
    "body.small": {
        "light": ("Test Sans", 13, 400, 1.35, []),
        "dark": ("Test Sans", 13, 400, 1.35, []),
        "hc": ("Test Sans", 13, 500, 1.35, []),
        "floor": ("Test Sans", 17, 500, 1.4, []),
    },
    "code": {
        "light": ("Test Mono", 14, 400, 1.45, ["tnum"]),
        "dark": ("Test Mono", 14, 400, 1.45, ["tnum"]),
        "hc": ("Test Mono", 14, 500, 1.45, ["tnum"]),
        "floor": ("Test Mono", 17, 500, 1.45, ["tnum"]),
    },
    "family.display": {
        "light": ("Test Display", 26, 600, 1.2, []),
        "dark": ("Test Display", 26, 600, 1.2, []),
        "hc": ("Test Display", 26, 700, 1.2, []),
        "floor": ("Test Display", 34, 700, 1.2, []),
    },
    "heading.1": {
        "light": ("Test Sans", 22, 600, 1.25, []),
        "dark": ("Test Sans", 22, 600, 1.25, []),
        "hc": ("Test Sans", 22, 700, 1.25, []),
        "floor": ("Test Sans", 28, 700, 1.25, []),
    },
    "heading.2": {
        "light": ("Test Sans", 18, 600, 1.3, []),
        "dark": ("Test Sans", 18, 600, 1.3, []),
        "hc": ("Test Sans", 18, 700, 1.3, []),
        "floor": ("Test Sans", 23, 700, 1.3, []),
    },
    "heading.3": {
        "light": ("Test Sans", 16, 600, 1.35, []),
        "dark": ("Test Sans", 16, 600, 1.35, []),
        "hc": ("Test Sans", 16, 700, 1.35, []),
        "floor": ("Test Sans", 20, 700, 1.35, []),
    },
    "label": {
        "light": ("Test Sans", 13, 500, 1.35, []),
        "dark": ("Test Sans", 13, 500, 1.35, []),
        "hc": ("Test Sans", 13, 600, 1.35, []),
        "floor": ("Test Sans", 16, 600, 1.35, []),
    },
    "numeric": {
        "light": ("Test Sans", 15, 400, 1.4, ["tnum"]),
        "dark": ("Test Sans", 15, 400, 1.4, ["tnum"]),
        "hc": ("Test Sans", 15, 500, 1.4, ["tnum"]),
        "floor": ("Test Sans", 19, 500, 1.45, ["tnum"]),
    },
    "numeric.large": {
        "light": ("Test Sans", 22, 600, 1.2, ["tnum"]),
        "dark": ("Test Sans", 22, 600, 1.2, ["tnum"]),
        "hc": ("Test Sans", 22, 700, 1.2, ["tnum"]),
        "floor": ("Test Sans", 30, 700, 1.2, ["tnum"]),
    },
}

MOTION_GROUPS = {
    "motion.feedback.press": (90, 0, [0.2, 0, 0, 1]),
    "motion.feedback.toast": (180, 0, [0, 0, 0.2, 1]),
    "motion.panel.close": (140, 0, [0.4, 0, 1, 1]),
    "motion.panel.open": (190, 0, [0, 0, 0.2, 1]),
}

ELEVATIONS = {
    "0": (0, 0, 0, 0, "#00000000", "sem.surface.base", None),
    "1": (0, 1, 3, 0, "#00000020", "sem.surface.raised", "sem.border.subtle"),
    "2": (0, 4, 14, 0, "#00000038", "sem.surface.raised", "sem.border.strong"),
}

THEME_SETTING_NAMES = {
    "light": "light",
    "dark": "dark",
    "hc": "high_contrast",
    "floor": "shop_floor",
}

BRAND_TIER_TOKENS = [
    "sem.brand.accent",
    "sem.brand.accent-hover",
    "sem.brand.on-accent",
    "sem.brand.subtle",
]


def hex_to_rgb(h: str) -> tuple[int, int, int]:
    assert len(h) == 7 and h[0] == "#"
    return (int(h[1:3], 16), int(h[3:5], 16), int(h[5:7], 16))


def relative_luminance(h: str) -> float:
    def lin(c: int) -> float:
        s = c / 255.0
        return s / 12.92 if s <= 0.04045 else ((s + 0.055) / 1.055) ** 2.4

    r, g, b = hex_to_rgb(h)
    return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)


def wcag_contrast(fg: str, bg: str) -> float:
    l1, l2 = relative_luminance(fg), relative_luminance(bg)
    hi, lo = max(l1, l2), min(l1, l2)
    return (hi + 0.05) / (lo + 0.05)


def flat_primitives() -> dict[str, str]:
    out: dict[str, str] = {}
    for ramp, steps in PRIMITIVE_COLORS.items():
        for step, val in steps.items():
            out[f"prim.color.{ramp}.{step}"] = val
    return out


def verify_wcag_and_locked_status() -> None:
    prims = flat_primitives()
    text_pairs = [
        ("sem.text.primary", "sem.surface.base"),
        ("sem.text.primary", "sem.surface.raised"),
        ("sem.text.primary", "sem.surface.sunken"),
        ("sem.text.secondary", "sem.surface.base"),
        ("sem.text.secondary", "sem.surface.raised"),
        ("sem.text.secondary", "sem.surface.sunken"),
        ("sem.text.muted", "sem.surface.base"),
        ("sem.text.muted", "sem.surface.raised"),
        ("sem.text.inverse", "sem.surface.inverse"),
        ("sem.text.link", "sem.surface.base"),
        ("sem.text.link", "sem.surface.raised"),
        ("sem.brand.on-accent", "sem.brand.accent"),
        ("sem.brand.on-accent", "sem.brand.accent-hover"),
        ("sem.text.primary", "sem.brand.subtle"),
        ("sem.agent.text", "sem.agent.surface"),
        ("sem.text.value.claimed", "sem.surface.value.claimed"),
        ("sem.text.value.measured", "sem.surface.raised"),
        ("sem.status.conforms", "sem.surface.raised"),
        ("sem.status.nonconforms", "sem.surface.raised"),
        ("sem.status.indeterminate", "sem.surface.raised"),
        ("sem.status.not-decidable", "sem.surface.raised"),
        ("sem.status.not-evaluated", "sem.surface.raised"),
        ("sem.status.stale", "sem.surface.raised"),
    ]
    nontext_pairs = [
        ("sem.focus.ring", "sem.surface.base"),
        ("sem.focus.ring", "sem.surface.raised"),
        ("sem.focus.ring", "sem.surface.sunken"),
        ("sem.border.strong", "sem.surface.base"),
        ("sem.border.strong", "sem.surface.raised"),
        ("sem.border.value.claimed", "sem.surface.base"),
        ("sem.border.value.claimed", "sem.surface.raised"),
    ]
    for theme, bindings in THEME_BINDINGS.items():
        resolved = {k: prims[v[1:-1]] for k, v in bindings.items()}
        for state, expected_hex in LOCKED_STATUS[theme].items():
            actual = resolved[f"sem.status.{state}"]
            assert actual == expected_hex, f"status mismatch {theme}.{state}: {actual} != {expected_hex}"
        min_text = 7.0 if theme == "hc" else 4.5
        for fg, bg in text_pairs:
            ratio = wcag_contrast(resolved[fg], resolved[bg])
            assert ratio >= min_text, f"WCAG text failure in {theme}: {fg} ({resolved[fg]}) on {bg} ({resolved[bg]}) = {ratio:.2f} < {min_text}"
        for fg, bg in nontext_pairs:
            ratio = wcag_contrast(resolved[fg], resolved[bg])
            assert ratio >= 3.0, f"WCAG non-text failure in {theme}: {fg} ({resolved[fg]}) on {bg} ({resolved[bg]}) = {ratio:.2f} < 3.0"


LOW_CONTRAST_LIGHT_GREY = "#939393"  # ~3.02:1 against #fcfdff (strictly < 4.5:1, within [2.95, 3.05])
LOW_CONTRAST_LIGHT_OVERRIDES = {
    "sem.surface.raised": "{prim.color.slate.0}",
    "sem.text.muted": "{prim.color.slate.low-contrast-grey}",
    "sem.text.primary": "{prim.color.slate.low-contrast-grey}",
    "sem.text.secondary": "{prim.color.slate.low-contrast-grey}",
    "sem.text.value.measured": "{prim.color.slate.low-contrast-grey}",
}


def verify_low_contrast_fixture() -> None:
    base_hex = PRIMITIVE_COLORS["slate"]["0"]
    ratio = wcag_contrast(LOW_CONTRAST_LIGHT_GREY, base_hex)
    assert 2.95 <= ratio <= 3.05, (
        f"pkg-low-contrast grey {LOW_CONTRAST_LIGHT_GREY} on {base_hex} = {ratio:.4f}, expected [2.95, 3.05]"
    )
    assert ratio < 4.5, f"pkg-low-contrast grey must fail 4.5:1 threshold, got {ratio:.4f}"


def canonical_json_bytes(obj: object) -> bytes:
    """RFC 8785 canonical JSON matching fid_canon::to_canonical_bytes (no trailing newline)."""
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def pretty_json_bytes(obj: object) -> bytes:
    return (json.dumps(obj, sort_keys=True, indent=2, ensure_ascii=False) + "\n").encode("utf-8")


def insert_nested(root: dict, parts: list[str], leaf: dict) -> None:
    cur = root
    for seg in parts[:-1]:
        cur = cur.setdefault(seg, {})
    cur[parts[-1]] = leaf


def build_package_files(bad_alias: bool, low_contrast: bool = False) -> dict[str, bytes]:
    files: dict[str, bytes] = {}
    all_token_names: set[str] = set()

    # 1. package.toml, CHANGELOG.md, deprecations.json
    files["package.toml"] = (
        'format = "fid-design-package@1"\n'
        'version = "1.0.0"\n'
        'token_format = "dtcg-second-editors-draft-2022-06-14"\n'
        'product_name = "{{FAMILY_NAME}}"\n'
    ).encode("utf-8")
    files["CHANGELOG.md"] = (
        "# Changelog\n\n"
        "Entry format: `- <class>: <name> - <one line>`.\n\n"
        "## 1.0.0\n\n"
        "Initial synthetic test token package for VIZ.SHELL.THEME.TOKENS.\n"
    ).encode("utf-8")
    files["deprecations.json"] = b"[]\n"

    # 2. tokens/primitive/color.tokens.json
    prim_doc: dict = {"prim": {"color": {"$type": "color"}}}
    for ramp, steps in sorted(PRIMITIVE_COLORS.items()):
        prim_doc["prim"]["color"][ramp] = {}
        ramp_steps = dict(steps)
        if low_contrast and ramp == "slate":
            ramp_steps["low-contrast-grey"] = LOW_CONTRAST_LIGHT_GREY
        for step, hex_val in sorted(ramp_steps.items()):
            prim_doc["prim"]["color"][ramp][step] = {"$value": hex_val}
            all_token_names.add(f"prim.color.{ramp}.{step}")
    files["tokens/primitive/color.tokens.json"] = pretty_json_bytes(prim_doc)

    # 3. tokens/semantic/color.tokens.json (defaults = light bindings; broken alias in pkg-bad-alias)
    sem_doc: dict = {"sem": {"$type": "color"}}
    for sem_name, alias in sorted(THEME_BINDINGS["light"].items()):
        if bad_alias and sem_name == "sem.text.link":
            val = "{prim.color.nonexistent.999}"
        elif low_contrast and sem_name in LOW_CONTRAST_LIGHT_OVERRIDES:
            val = LOW_CONTRAST_LIGHT_OVERRIDES[sem_name]
        else:
            val = alias
        insert_nested(sem_doc, sem_name.split("."), {"$value": val})
        all_token_names.add(sem_name)
    files["tokens/semantic/color.tokens.json"] = pretty_json_bytes(sem_doc)

    # 4. tokens/component/{button,input,table,value}.tokens.json
    for group_name, entries in sorted(COMPONENT_ALIASES.items()):
        comp_doc: dict = {"comp": {"$type": "color"}}
        for comp_name, alias in sorted(entries.items()):
            insert_nested(comp_doc, comp_name.split("."), {"$value": alias})
            all_token_names.add(comp_name)
        files[f"tokens/component/{group_name}.tokens.json"] = pretty_json_bytes(comp_doc)

    # 5. tokens/space.tokens.json
    space_doc: dict = {"prim": {"space": {"$type": "dimension"}}, "sem": {"space": {"$type": "dimension"}}}
    for step, px in sorted(PRIM_SPACE.items(), key=lambda kv: int(kv[0])):
        space_doc["prim"]["space"][step] = {"$value": f"{px}px"}
        all_token_names.add(f"prim.space.{step}")
    for sem_sp, alias in sorted(DENSITY_BINDINGS["comfortable"].items()):
        insert_nested(space_doc, sem_sp.split("."), {"$value": alias})
        all_token_names.add(sem_sp)
    files["tokens/space.tokens.json"] = pretty_json_bytes(space_doc)

    # 6. tokens/size.tokens.json
    size_doc = {
        "size": {
            "$type": "dimension",
            "target": {"min": {"$value": f"{DENSITY_TARGET_MIN['comfortable']['light']}px"}},
        }
    }
    all_token_names.add("size.target.min")
    files["tokens/size.tokens.json"] = pretty_json_bytes(size_doc)

    # 7. tokens/type.tokens.json
    type_doc: dict = {"type": {"$type": "typography"}}
    for role, per_theme in sorted(TYPE_ROLES.items()):
        for theme, (family, size_px, weight, line_h, features) in sorted(per_theme.items()):
            val: dict = {
                "fontFamily": family,
                "fontSize": f"{size_px}px",
                "fontWeight": weight,
                "lineHeight": line_h,
            }
            if features:
                val["fontFeatureSettings"] = list(features)
            full_name = f"type.{role}.{theme}"
            insert_nested(type_doc, full_name.split("."), {"$value": val})
            all_token_names.add(full_name)
    files["tokens/type.tokens.json"] = pretty_json_bytes(type_doc)

    # 8. tokens/motion.tokens.json
    motion_doc: dict = {"motion": {}}
    for group, (dur_ms, red_ms, easing) in sorted(MOTION_GROUPS.items()):
        insert_nested(motion_doc, (group + ".duration").split("."), {"$type": "duration", "$value": f"{dur_ms}ms"})
        insert_nested(motion_doc, (group + ".easing").split("."), {"$type": "cubicBezier", "$value": easing})
        insert_nested(
            motion_doc,
            (group + ".reduced-duration").split("."),
            {"$type": "duration", "$value": f"{red_ms}ms"},
        )
        all_token_names.add(f"{group}.duration")
        all_token_names.add(f"{group}.easing")
        all_token_names.add(f"{group}.reduced-duration")
    files["tokens/motion.tokens.json"] = pretty_json_bytes(motion_doc)

    # 9. tokens/elevation.tokens.json
    elev_doc: dict = {"elev": {"$type": "shadow"}}
    for level, (ox, oy, blur, spread, col, surf, bord) in sorted(ELEVATIONS.items()):
        ext: dict = {"surface": surf}
        if bord is not None:
            ext["border"] = bord
        elev_doc["elev"][level] = {
            "$extensions": {"org.metrologymaven.elevation": ext},
            "$value": {
                "blur": f"{blur}px",
                "color": col,
                "offsetX": f"{ox}px",
                "offsetY": f"{oy}px",
                "spread": f"{spread}px",
            },
        }
        all_token_names.add(f"elev.{level}")
    files["tokens/elevation.tokens.json"] = pretty_json_bytes(elev_doc)

    # 10. names.json (complete index of every token)
    names_doc = {
        "format": "fid-design-names@1",
        "names": [{"kind": "token", "name": name} for name in sorted(all_token_names)],
    }
    files["names.json"] = pretty_json_bytes(names_doc)

    # 11. Companion JSONs: themes, density, brand-tier, status, fonts, palettes
    for theme, bindings in sorted(THEME_BINDINGS.items()):
        theme_bindings = dict(bindings)
        if bad_alias and theme == "light":
            theme_bindings["sem.text.link"] = "{prim.color.nonexistent.999}"
        if low_contrast and theme == "light":
            theme_bindings.update(LOW_CONTRAST_LIGHT_OVERRIDES)
        files[f"tokens/themes/{theme}.json"] = pretty_json_bytes(
            {"bindings": theme_bindings, "format": "fid-design-theme@1", "theme": theme}
        )

    for density in ("comfortable", "compact"):
        files[f"tokens/density/{density}.json"] = pretty_json_bytes(
            {
                "bindings": DENSITY_BINDINGS[density],
                "density": density,
                "format": "fid-design-density@1",
                "target_min": {t: f"{px}px" for t, px in sorted(DENSITY_TARGET_MIN[density].items())},
            }
        )

    files["tokens/brand-tier.json"] = pretty_json_bytes(
        {"format": "fid-design-brand-tier@1", "tokens": BRAND_TIER_TOKENS}
    )

    files["tokens/status.json"] = pretty_json_bytes(
        {
            "cues": {
                "conforms": {"glyph": "state.conforms", "text": "icon.state.conforms"},
                "indeterminate": {"glyph": "state.indeterminate", "text": "icon.state.indeterminate"},
                "nonconforms": {"glyph": "state.nonconforms", "text": "icon.state.nonconforms"},
                "not-decidable": {"glyph": "state.not-decidable", "text": "icon.state.not-decidable"},
                "not-evaluated": {"glyph": "state.not-evaluated", "text": "icon.state.not-evaluated"},
                "out-of-tolerance": {"glyph": "pattern.out-of-tolerance", "text": "icon.pattern.out-of-tolerance"},
                "stale": {"glyph": "state.stale", "text": "icon.state.stale"},
            },
            "format": "status-palette@1",
            "formula": "ciede2000",
            "locked": True,
            "min_delta_e2000": 20,
            "sets": {
                "conforming": ["conforms"],
                "nonconforming": ["nonconforms", "out-of-tolerance", "stale"],
            },
            "themes": LOCKED_STATUS,
        }
    )

    files["tokens/fonts.json"] = pretty_json_bytes(
        {
            "families": [
                {
                    "family": "Test Mono",
                    "files": ["TestMono-Regular.woff2"],
                    "licence": "OFL-1.1",
                    "scripts": ["Latin"],
                    "source": "synthetic test fixture",
                    "tabular_numerals": True,
                },
                {
                    "family": "Test Sans",
                    "files": ["TestSans-Regular.woff2"],
                    "licence": "OFL-1.1",
                    "scripts": ["Latin"],
                    "source": "synthetic test fixture",
                    "tabular_numerals": True,
                },
                {
                    "family": "Test Display",
                    "files": ["TestDisplay-Bold.woff2"],
                    "licence": "OFL-1.1",
                    "scripts": ["Latin"],
                    "source": "synthetic test fixture",
                    "tabular_numerals": True,
                },
            ],
            "format": "font-list@1",
        }
    )

    files["tokens/palettes/catalogue.json"] = pretty_json_bytes(
        {"default": "pal.step.cvd@1", "format": "palette-catalogue@1", "palettes": ["pal.step.cvd@1"]}
    )

    pal_colors = ["#1b4b7a", "#3c7ab5", "#7aa8d6", "#bcd4ee", "#f1f4f8", "#edd2ad", "#dfa05a", "#c46c19", "#854108"]
    pal_body = {
        "centre_index": 4,
        "colors": pal_colors,
        "id": "pal.step.cvd",
        "kind": "stepped",
        "licence": "CC-BY-4.0",
        "over": LOCKED_OVER,
        "source": "synthetic project-authored test palette for VIZ.SHELL.THEME.TOKENS",
        "under": LOCKED_UNDER,
        "version": 1,
    }
    pal_digest = "sha256:" + hashlib.sha256(canonical_json_bytes(pal_body)).hexdigest()
    pal_body["digest"] = pal_digest
    files["tokens/palettes/pal.step.cvd@1.json"] = pretty_json_bytes(pal_body)

    return files


def build_expected_theme_json(theme: str) -> bytes:
    prims = flat_primitives()
    colors: dict[str, str] = {}
    for sem_name, alias in THEME_BINDINGS[theme].items():
        colors[sem_name] = prims[alias[1:-1]]
    for entries in COMPONENT_ALIASES.values():
        for comp_name, alias in entries.items():
            colors[comp_name] = colors[alias[1:-1]]

    space: dict[str, int] = {f"prim.space.{k}": v for k, v in PRIM_SPACE.items()}
    for sem_sp, alias in DENSITY_BINDINGS["comfortable"].items():
        space[sem_sp] = space[alias[1:-1]]

    size = {"size.target.min": DENSITY_TARGET_MIN["comfortable"][theme]}

    type_scale: dict[str, dict] = {}
    for role, per_theme in TYPE_ROLES.items():
        family, size_px, weight, line_h, features = per_theme[theme]
        type_scale[f"type.{role}"] = {
            "font_family": family,
            "font_feature_settings": list(features),
            "font_size_px": size_px,
            "font_weight": weight,
            "line_height": line_h,
        }

    motion: dict[str, dict] = {}
    for group, (dur_ms, red_ms, easing) in MOTION_GROUPS.items():
        motion[group] = {
            "duration_ms": dur_ms,
            "easing": easing,
            "reduced_duration_ms": red_ms,
        }

    elevation: dict[str, dict] = {}
    for level, (ox, oy, blur, spread, col, surf, bord) in ELEVATIONS.items():
        entry: dict = {
            "blur_px": blur,
            "color": col,
            "offset_x_px": ox,
            "offset_y_px": oy,
            "spread_px": spread,
            "surface_role": surf,
        }
        if bord is not None:
            entry["border_role"] = bord
        elevation[f"elev.{level}"] = entry

    doc = {
        "color": colors,
        "density": "comfortable",
        "elevation": elevation,
        "motion": motion,
        "size": size,
        "space": space,
        "theme": THEME_SETTING_NAMES[theme],
        "theme_short": theme,
        "type_scale": type_scale,
    }
    return canonical_json_bytes(doc)


def make_deterministic_png(width: int, height: int) -> bytes:
    """Generates a deterministic valid 8-bit RGBA PNG using Python stdlib zlib + struct only."""

    def chunk(ctype: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(ctype + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + ctype + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    raw = bytearray()
    for y in range(height):
        raw.append(0)  # filter = None
        for x in range(width):
            border = x in (0, width - 1) or y in (0, height - 1)
            if border:
                raw.extend((0x4A, 0x14, 0x8C, 0xFF))
            elif (x + y) % 2 == 0:
                raw.extend((0x6A, 0x1B, 0x9A, 0xFF))
            else:
                raw.extend((0xF3, 0xE5, 0xF5, 0xFF))
    compressed = zlib.compress(bytes(raw), level=6)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", compressed) + chunk(b"IEND", b"")


def build_all_fixtures() -> dict[str, bytes]:
    verify_wcag_and_locked_status()
    verify_low_contrast_fixture()
    out: dict[str, bytes] = {}

    for rel, data in build_package_files(bad_alias=False).items():
        out[f"pkg-ok/{rel}"] = data

    for rel, data in build_package_files(bad_alias=True).items():
        out[f"pkg-bad-alias/{rel}"] = data

    for rel, data in build_package_files(bad_alias=False, low_contrast=True).items():
        out[f"pkg-low-contrast/{rel}"] = data

    for theme, setting_name in sorted(THEME_SETTING_NAMES.items()):
        out[f"expected-{setting_name}.json"] = build_expected_theme_json(theme)

    # AC-2: skin attempting to change NONCONFORMS to CONFORMS color
    out["skin-status-override/skin.json"] = pretty_json_bytes(
        {
            "format": "fid-shell-skin@1",
            "name": "status-override-fixture",
            "tokens": {
                "sem.status.nonconforms": LOCKED_STATUS["light"]["conforms"],
            },
        }
    )

    # AC-3: brand-tier skin with brand colors + valid PNG & SVG logos (<= 1 MiB)
    out["skin-brand-ok/skin.json"] = pretty_json_bytes(
        {
            "format": "fid-shell-skin@1",
            "logos": {
                "mark": "logos/brand.svg",
                "primary": "logos/brand.png",
            },
            "name": "acme-brand-ok",
            "themes": {
                "dark": {
                    "sem.brand.accent": "#ce93d8",
                    "sem.brand.accent-hover": "#e1bee7",
                    "sem.brand.on-accent": "#0b0d10",
                    "sem.brand.subtle": "#2a1236",
                },
            },
            "tokens": {
                "sem.brand.accent": "#6a1b9a",
                "sem.brand.accent-hover": "#4a148c",
                "sem.brand.on-accent": "#ffffff",
                "sem.brand.subtle": "#f3e5f5",
            },
        }
    )
    out["skin-brand-ok/logos/brand.png"] = make_deterministic_png(16, 16)
    out["skin-brand-ok/logos/brand.svg"] = (
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">'
        '<rect x="2" y="2" width="28" height="28" rx="4" fill="#6a1b9a"/>'
        '<circle cx="16" cy="16" r="8" fill="#ffffff"/>'
        "</svg>\n"
    ).encode("utf-8")

    return out


def main(argv: list[str]) -> int:
    check = "--check" in argv
    expected = build_all_fixtures()

    if check:
        ok = True
        for rel, data in sorted(expected.items()):
            path = HERE / rel
            if not path.is_file():
                print(f"MISSING: {rel}", file=sys.stderr)
                ok = False
                continue
            actual = path.read_bytes()
            if actual != data:
                print(f"DRIFT: {rel} ({len(actual)} bytes != {len(data)} expected)", file=sys.stderr)
                ok = False
        # Also verify no stale extra files exist under generated subdirs
        expected_set = set(expected.keys()) | {"make_fixtures.py"}
        for p in sorted(HERE.rglob("*")):
            if p.is_file():
                rel = p.relative_to(HERE).as_posix()
                if rel not in expected_set and "__pycache__" not in p.parts:
                    print(f"EXTRA: {rel}", file=sys.stderr)
                    ok = False
        if not ok:
            return 1
        print(f"ok ({len(expected)} files)")
        return 0

    for rel, data in sorted(expected.items()):
        path = HERE / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
    print(f"wrote {len(expected)} fixture files under {HERE}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
