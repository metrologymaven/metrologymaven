#!/usr/bin/env python3
"""Deterministic fixture generator & verifier for VIZ.SHELL.THEME.L10N (`fixtures/viz/l10n/`).

Generates canonical RFC 8785 LF-free JSON fixtures:
  - `catalog-en.json`: complete English UI catalog (`fid-i18n-catalog@1`)
  - `catalog-de.json`: authentic German UI catalog (`fid-i18n-catalog@1`)
  - `catalog-pseudo.json`: ~40%-expanded pseudo-locale (`qps-ploc`) catalog intentionally omitting
    `shell.l10n.fallback_probe` to test AC-4 missing-message fallback + `locale.missing_message`
  - `catalog-ja.json`: authentic Japanese UI catalog (`fid-i18n-catalog@1`)
  - `script-fonts.json`: per-language font fallback chains (`fid-i18n-script-fonts@1`) with
    distinct Han variants (`ja`, `zh-Hans`, `zh-Hant`, `ko`), `ar` RTL, and Latin defaults
  - `session.json`: deterministic scripted session (`fid-l10n-session@1`) exercised across
    `en`, `de`, and `qps-ploc` for AC-1 byte-identical journal/file/MCP/CLI `--json` verification

Usage:
  python3 fixtures/viz/l10n/make_fixtures.py          # write/refresh fixtures
  python3 fixtures/viz/l10n/make_fixtures.py --write  # write/refresh fixtures
  python3 fixtures/viz/l10n/make_fixtures.py --check  # verify byte-for-byte & no extra files
"""

from __future__ import annotations

import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent

CATALOG_EN = {
    "format": "fid-i18n-catalog@1",
    "locale": "en",
    "messages": {
        "dialog.confirm.title": "Confirm",
        "menu.file.save": "Save",
        "palette.error.precondition": "Precondition check failed ({code})",
        "palette.status.disabled": "Disabled: {reason}",
        "palette.status.matches": "{count} matching commands",
        "panel.viz.palette.commands": "Commands",
        "panel.viz.palette.no_matches": "No matching commands",
        "panel.viz.palette.search_label": "Search commands",
        "panel.viz.palette.title": "Command Palette",
        "panel.viz.results.characteristics": "Characteristic Results",
        "panel.viz.results.col_actual_mm": "Actual (mm)",
        "panel.viz.results.col_characteristic": "Characteristic",
        "panel.viz.results.title": "Results Table",
        "panel.viz.tree.elements": "Inspection Elements",
        "panel.viz.tree.title": "Element Tree",
        "panel.viz.viewport.canvas": "Metrology 3D Viewport",
        "panel.viz.viewport.fit_view": "Fit View",
        "panel.viz.viewport.title": "3D Viewport",
        "shell.action.datum": "[3] Datum",
        "shell.action.fit": "[1] Fit",
        "shell.action.pick": "[2] Pick",
        "shell.action.plan": "[5] Plan",
        "shell.action.position": "[4] Pos",
        "shell.hud.drf": "DRF: A|B|C",
        "shell.l10n.fallback_probe": "Fallback Probe Ready",
        "shell.menu_bar.title": "Menu Bar",
        "shell.status.conforms": "[OK] CONFORMS",
        "shell.status.nonconforms": "[X] NONCONFORMS",
        "shell.status.stale": "[~] STALE",
        "shell.status_bar.deviation": "Deviation: {value}",
        "shell.status_bar.points": "Points: {count}",
        "shell.toolbar.dep_lens": "Dep Lens",
        "shell.toolbar.focus": "Focus [F11]",
        "shell.toolbar.save": "Save",
        "shell.toolbar.title": "Shell Toolbar",
        "shell.window.title": "Metrology Maven Shell",
    },
    "version": 1,
}

CATALOG_DE = {
    "format": "fid-i18n-catalog@1",
    "locale": "de",
    "messages": {
        "dialog.confirm.title": "Bestätigen",
        "menu.file.save": "Speichern",
        "palette.error.precondition": "Vorbedingung fehlgeschlagen ({code})",
        "palette.status.disabled": "Deaktiviert: {reason}",
        "palette.status.matches": "{count} passende Befehle",
        "panel.viz.palette.commands": "Befehle",
        "panel.viz.palette.no_matches": "Keine passenden Befehle",
        "panel.viz.palette.search_label": "Befehle suchen",
        "panel.viz.palette.title": "Befehlspalette",
        "panel.viz.results.characteristics": "Merkmalsergebnisse",
        "panel.viz.results.col_actual_mm": "Istwert (mm)",
        "panel.viz.results.col_characteristic": "Merkmal",
        "panel.viz.results.title": "Ergebnistabelle",
        "panel.viz.tree.elements": "Prüfelemente",
        "panel.viz.tree.title": "Elementbaum",
        "panel.viz.viewport.canvas": "3D-Messansicht",
        "panel.viz.viewport.fit_view": "Ansicht einpassen",
        "panel.viz.viewport.title": "3D-Ansicht",
        "shell.action.datum": "[3] Bezug",
        "shell.action.fit": "[1] Einpassen",
        "shell.action.pick": "[2] Wählen",
        "shell.action.plan": "[5] Prüfplan",
        "shell.action.position": "[4] Lage",
        "shell.hud.drf": "Bezug: A|B|C",
        "shell.l10n.fallback_probe": "Rückfallprüfung bereit",
        "shell.menu_bar.title": "Menüleiste",
        "shell.status.conforms": "[OK] KONFORM",
        "shell.status.nonconforms": "[X] NICHT KONFORM",
        "shell.status.stale": "[~] VERALTET",
        "shell.status_bar.deviation": "Abweichung: {value}",
        "shell.status_bar.points": "Punkte: {count}",
        "shell.toolbar.dep_lens": "Abhängigkeiten",
        "shell.toolbar.focus": "Fokus [F11]",
        "shell.toolbar.save": "Speichern",
        "shell.toolbar.title": "Werkzeugleiste",
        "shell.window.title": "Metrology Maven Oberfläche",
    },
    "version": 1,
}

# Pseudo-locale (`qps-ploc`): ~40% expanded accented strings wrapped in `[...]`.
# Intentionally omits `shell.l10n.fallback_probe` (present in `catalog-en.json`) to verify AC-4.
CATALOG_PSEUDO = {
    "format": "fid-i18n-catalog@1",
    "locale": "qps-ploc",
    "messages": {
        "dialog.confirm.title": "[Çöñƒîŕɱ ~~~]",
        "menu.file.save": "[Šàṽé ~~]",
        "palette.error.precondition": "[Ƥŕéçöñðîţîöñ çĥéçķ ƒàîļéð ({code}) ~~~~~~~~]",
        "palette.status.disabled": "[Ďîšàɓļéð: {reason} ~~~~]",
        "palette.status.matches": "[{count} ɱàţçĥîñĝ çöɱɱàñðš ~~~~~~~]",
        "panel.viz.palette.commands": "[Çöɱɱàñðš ~~~]",
        "panel.viz.palette.no_matches": "[Ñö ɱàţçĥîñĝ çöɱɱàñðš ~~~~~~~]",
        "panel.viz.palette.search_label": "[Šéàŕçĥ çöɱɱàñðš ~~~~~]",
        "panel.viz.palette.title": "[Çöɱɱàñð Ƥàļéţţé ~~~~~]",
        "panel.viz.results.characteristics": "[Çĥàŕàçţéŕîšţîç Ŕéšüļţš ~~~~~~~~]",
        "panel.viz.results.col_actual_mm": "[Àçţüàļ (ɱɱ) ~~~~]",
        "panel.viz.results.col_characteristic": "[Çĥàŕàçţéŕîšţîç ~~~~~]",
        "panel.viz.results.title": "[Ŕéšüļţš Ţàɓļé ~~~~~]",
        "panel.viz.tree.elements": "[Îñšƥéçţîöñ Éļéɱéñţš ~~~~~~~]",
        "panel.viz.tree.title": "[Éļéɱéñţ Ţŕéé ~~~~]",
        "panel.viz.viewport.canvas": "[Ḿéţŕöļöĝý 3Ď Ṽîéŵƥöŕţ ~~~~~~~~]",
        "panel.viz.viewport.fit_view": "[Ƒîţ Ṽîéŵ ~~~]",
        "panel.viz.viewport.title": "[3Ď Ṽîéŵƥöŕţ ~~~~]",
        "shell.action.datum": "[3] [Ďàţüɱ ~~]",
        "shell.action.fit": "[1] [Ƒîţ ~~]",
        "shell.action.pick": "[2] [Ƥîçķ ~~]",
        "shell.action.plan": "[5] [Ƥļàñ ~~]",
        "shell.action.position": "[4] [Ƥöš ~~]",
        "shell.hud.drf": "[ĎŔƑ: À|Ɓ|Ç ~~~~]",
        "shell.menu_bar.title": "[Ḿéñü Ɓàŕ ~~~]",
        "shell.status.conforms": "[OK] [ÇÖÑƑÖŔḾŠ ~~~]",
        "shell.status.nonconforms": "[X] [ÑÖÑÇÖÑƑÖŔḾŠ ~~~~]",
        "shell.status.stale": "[~] [ŠŢÀĻÉ ~~]",
        "shell.status_bar.deviation": "[Ďéṽîàţîöñ: {value} ~~~~]",
        "shell.status_bar.points": "[Ƥöîñţš: {count} ~~~~]",
        "shell.toolbar.dep_lens": "[Ďéƥ Ļéñš ~~~]",
        "shell.toolbar.focus": "[Ƒöçüš [Ƒ11] ~~~~]",
        "shell.toolbar.save": "[Šàṽé ~~]",
        "shell.toolbar.title": "[Šĥéļļ Ţööļɓàŕ ~~~~~]",
        "shell.window.title": "[Ḿéţŕöļöĝý Ḿàṽéñ Šĥéļļ ~~~~~~~~]",
    },
    "version": 1,
}

CATALOG_JA = {
    "format": "fid-i18n-catalog@1",
    "locale": "ja",
    "messages": {
        "dialog.confirm.title": "確認",
        "menu.file.save": "保存",
        "palette.error.precondition": "前提条件の検証に失敗しました ({code})",
        "palette.status.disabled": "無効: {reason}",
        "palette.status.matches": "{count} 件の一致するコマンド",
        "panel.viz.palette.commands": "コマンド一覧",
        "panel.viz.palette.no_matches": "一致するコマンドはありません",
        "panel.viz.palette.search_label": "コマンドを検索",
        "panel.viz.palette.title": "コマンドパレット",
        "panel.viz.results.characteristics": "特性結果一覧",
        "panel.viz.results.col_actual_mm": "実測値 (mm)",
        "panel.viz.results.col_characteristic": "特性",
        "panel.viz.results.title": "結果テーブル",
        "panel.viz.tree.elements": "検査要素",
        "panel.viz.tree.title": "要素ツリー",
        "panel.viz.viewport.canvas": "3D計測ビューポート",
        "panel.viz.viewport.fit_view": "ビューに合わせる",
        "panel.viz.viewport.title": "3Dビューポート",
        "shell.action.datum": "[3] データム",
        "shell.action.fit": "[1] 全体表示",
        "shell.action.pick": "[2] 選択",
        "shell.action.plan": "[5] 検査計画",
        "shell.action.position": "[4] 位置度",
        "shell.hud.drf": "DRF: A|B|C",
        "shell.l10n.fallback_probe": "フォールバック確認済み",
        "shell.menu_bar.title": "メニューバー",
        "shell.status.conforms": "[OK] 適合",
        "shell.status.nonconforms": "[X] 不適合",
        "shell.status.stale": "[~] 要再計算",
        "shell.status_bar.deviation": "偏差: {value}",
        "shell.status_bar.points": "点数: {count}",
        "shell.toolbar.dep_lens": "依存関係レンズ",
        "shell.toolbar.focus": "フォーカス [F11]",
        "shell.toolbar.save": "保存",
        "shell.toolbar.title": "シェルツールバー",
        "shell.window.title": "Metrology Maven シェル",
    },
    "version": 1,
}

SCRIPT_FONTS = {
    "default_mono": ["IBM Plex Mono", "monospace"],
    "default_sans": ["IBM Plex Sans", "Inter", "sans-serif"],
    "format": "fid-i18n-script-fonts@1",
    "locales": {
        "ar": {
            "direction": "rtl",
            "mono": ["IBM Plex Mono", "Noto Sans Arabic", "monospace"],
            "ui_sans": ["IBM Plex Sans", "Noto Sans Arabic", "sans-serif"],
        },
        "de": {
            "direction": "ltr",
            "mono": ["IBM Plex Mono", "monospace"],
            "ui_sans": ["IBM Plex Sans", "Inter", "sans-serif"],
        },
        "en": {
            "direction": "ltr",
            "mono": ["IBM Plex Mono", "monospace"],
            "ui_sans": ["IBM Plex Sans", "Inter", "sans-serif"],
        },
        "fr": {
            "direction": "ltr",
            "mono": ["IBM Plex Mono", "monospace"],
            "ui_sans": ["IBM Plex Sans", "Inter", "sans-serif"],
        },
        "ja": {
            "direction": "ltr",
            "mono": ["IBM Plex Mono", "Noto Sans Mono CJK JP", "monospace"],
            "ui_sans": ["IBM Plex Sans", "Noto Sans JP", "Hiragino Sans", "Yu Gothic UI", "sans-serif"],
        },
        "ko": {
            "direction": "ltr",
            "mono": ["IBM Plex Mono", "Noto Sans Mono CJK KR", "monospace"],
            "ui_sans": ["IBM Plex Sans", "Noto Sans KR", "Apple SD Gothic Neo", "Malgun Gothic", "sans-serif"],
        },
        "qps-ploc": {
            "direction": "ltr",
            "mono": ["IBM Plex Mono", "monospace"],
            "ui_sans": ["IBM Plex Sans", "Inter", "sans-serif"],
        },
        "zh-Hans": {
            "direction": "ltr",
            "mono": ["IBM Plex Mono", "Noto Sans Mono CJK SC", "monospace"],
            "ui_sans": ["IBM Plex Sans", "Noto Sans SC", "PingFang SC", "Microsoft YaHei", "sans-serif"],
        },
        "zh-Hant": {
            "direction": "ltr",
            "mono": ["IBM Plex Mono", "Noto Sans Mono CJK TC", "monospace"],
            "ui_sans": ["IBM Plex Sans", "Noto Sans TC", "PingFang TC", "Microsoft JhengHei", "sans-serif"],
        },
    },
    "version": 1,
}

SESSION = {
    "format": "fid-l10n-session@1",
    "locales": ["en", "de", "qps-ploc"],
    "measurements": [
        {
            "characteristic_id": "char.bore_diameter",
            "decimals": 4,
            "si_meters": 0.012,
            "unit": "mm",
        },
        {
            "characteristic_id": "char.flatness_datum_a",
            "decimals": 4,
            "si_meters": 0.00005,
            "unit": "mm",
        },
        {
            "characteristic_id": "char.position_deviation",
            "decimals": 4,
            "si_meters": -0.000012,
            "unit": "mm",
        },
    ],
    "status_bar_points": 1234567,
    "steps": [
        {
            "channel": "gui",
            "command": "settings.set_value@1",
            "params": {"key": "viz.shell.theme", "scope": "user", "value": "dark"},
        },
        {
            "channel": "gui",
            "command": "settings.set_value@1",
            "params": {"key": "viz.shell.ui_scale", "scope": "user", "value": 125},
        },
        {
            "channel": "cli",
            "command": "settings.set_value@1",
            "params": {"key": "viz.shell.reduced_motion", "scope": "machine", "value": "on"},
        },
        {
            "channel": "cli",
            "command": "settings.list_values@1",
            "params": {"prefix": "viz.shell.theme"},
        },
        {
            "channel": "mcp",
            "command": "settings.list_values@1",
            "params": {"prefix": "viz.shell.ui_scale"},
        },
        {
            "channel": "mcp",
            "command": "settings.set_value@1",
            "params": {"key": "viz.shell.theme", "scope": "user", "value": "light"},
        },
        {
            "channel": "cli",
            "command": "settings.reset_value@1",
            "params": {"key": "viz.shell.reduced_motion", "scope": "machine"},
        },
    ],
    "version": 1,
}

FIXTURES: dict[str, object] = {
    "catalog-de.json": CATALOG_DE,
    "catalog-en.json": CATALOG_EN,
    "catalog-ja.json": CATALOG_JA,
    "catalog-pseudo.json": CATALOG_PSEUDO,
    "script-fonts.json": SCRIPT_FONTS,
    "session.json": SESSION,
}

ALLOWED_FILES = set(FIXTURES.keys()) | {"make_fixtures.py"}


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

    if mode == "--check":
        errors: list[str] = []
        for entry in sorted(HERE.iterdir()):
            if entry.name.startswith(".") or entry.name == "__pycache__":
                continue
            if entry.name not in ALLOWED_FILES:
                errors.append(f"EXTRA: unexpected file {entry.relative_to(HERE)}")
        for name, payload in sorted(FIXTURES.items()):
            expected = canonical_bytes(payload)
            if b"\r" in expected:
                errors.append(f"CR byte in generated payload {name}")
                continue
            target = HERE / name
            if not target.is_file():
                errors.append(f"MISSING: {target}")
                continue
            actual = target.read_bytes()
            if actual != expected:
                errors.append(
                    f"MISMATCH: {target} (actual={len(actual)} B, expected={len(expected)} B)"
                )
        if errors:
            for e in errors:
                sys.stderr.write(f"error: {e}\n")
            return 1
        return 0

    HERE.mkdir(parents=True, exist_ok=True)
    for name, payload in sorted(FIXTURES.items()):
        data = canonical_bytes(payload)
        if b"\r" in data:
            sys.stderr.write(f"error: CR byte in generated payload {name}\n")
            return 1
        (HERE / name).write_bytes(data)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
