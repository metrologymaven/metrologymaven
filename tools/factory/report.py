"""1-page `TRUTH.md` executive dashboard renderer."""

from __future__ import annotations

from typing import Any

from .charter import Charter
from .gates import Finding
from .ledger import RealityCard, SubsystemTree
from .reachability import WorkspaceScan
from .seeds_reality import SeedsAndSpecScan


def render_truth_markdown(
    charter: Charter,
    ws: WorkspaceScan,
    ss: SeedsAndSpecScan,
    trees: dict[str, SubsystemTree],
    cards: dict[str, RealityCard],
    dirty_by_domain: dict[str, list[dict[str, Any]]],
    findings: list[Finding],
) -> str:
    """Render a crisp, 90-second-readable 1-page Truth Dashboard."""
    err_count = sum(1 for f in findings if f.severity == "ERROR")
    warn_count = sum(1 for f in findings if f.severity == "WARN")
    gate_verdict = "PASS" if err_count == 0 else f"FAIL ({err_count} errors)"

    ship_pct = (100.0 * ws.shipping_prod_loc / ws.total_prod_loc) if ws.total_prod_loc else 0.0
    tool_pct = (100.0 * ws.tool_prod_loc / ws.total_prod_loc) if ws.total_prod_loc else 0.0
    orph_pct = (100.0 * ws.orphan_prod_loc / ws.total_prod_loc) if ws.total_prod_loc else 0.0

    sc = ss.stage_counts
    desk_seeds = sc.get("BUILT_DESKTOP_WIRED", 0)
    app_seeds = sc.get("BUILT_APP_CLI_SLICE", 0)
    comp_seeds = sc.get("BUILT_COMPOSE_ONLY", 0)
    unbuilt_seeds = sc.get("LEAF_UNBUILT", 0) + sc.get("SPEC_OPEN", 0)
    in_scope_seeds = (
        ss.total_seeds - sc.get("OUT_OF_SCOPE", 0) - sc.get("COMMERCIAL_BOUNDARY", 0)
    )
    exec_desktop_app = desk_seeds + app_seeds
    exec_pct = (100.0 * exec_desktop_app / in_scope_seeds) if in_scope_seeds else 0.0

    active_l2 = [t for t in trees.values() if t.domain in set(charter.active_domains)]
    dirty_l2_count = sum(len(v) for v in dirty_by_domain.values())
    l4_plus_cards = sum(1 for c in cards.values() if c.depth_grade in ("L4", "L5"))

    lines: list[str] = [
        f"# Metrology Maven Truth Dashboard (`{charter.active_wedge}`)",
        "",
        "_Generated deterministically by `tools/factory.py status`. Zero AI hand-waving._",
        "",
        "## 1. Executive Vital Signs",
        "",
        "| Signal | Value | Status / Rule |",
        "|---|---|---|",
        f"| **Factory Gate Verdict** | **{gate_verdict}** ({warn_count} warnings) | `tools/factory.py gate` |",
        f"| **Operating Mode** | AI Direct-to-Consumer (human review=`{charter.human_code_review}`, manual QA=`{charter.human_manual_qa}`) | Receipt-gated `L4`/`L5` |",
        f"| **Shipping Surface LOC** | **{ws.shipping_prod_loc:,}** prod LOC ({ship_pct:.1f}%) across {len(ws.shipping_crates)} crates | Primary desktop `{charter.primary_desktop_bin}` reaches {ws.bin_reach_counts.get(charter.primary_desktop_bin, 0)} crates ({ws.bin_reach_prod_loc.get(charter.primary_desktop_bin, 0):,} LOC) |",
        f"| **Meta-Tooling LOC (`tool` layer)** | **{ws.tool_prod_loc:,}** prod LOC ({tool_pct:.1f}%) across {len(ws.tool_crates)} crates | Ceiling: `{charter.max_tool_layer_prod_loc:,}` |",
        f"| **Unwired Orphan Product Libs** | **{len(ws.orphan_lib_crates)}** crates ({ws.orphan_prod_loc:,} prod LOC, {orph_pct:.1f}%) | Quarantine: `{len(charter.legacy_orphan_quarantine)}` (0 new allowed) |",
        f"| **Executable Competitor Parity** | **{exec_desktop_app} / {in_scope_seeds}** ({exec_pct:.1f}%) in Desktop/App + {comp_seeds} compose-only | {unbuilt_seeds} in-scope seeds still unbuilt (`LEAF_UNBUILT` + `SPEC_OPEN`) |",
        f"| **Recursive Reality Ledger (Active L2)** | **{len(cards)} / {len(active_l2)}** audited, **{l4_plus_cards}** at `L4+`, **{dirty_l2_count}** dirty | Cached by `source_tree_sha` |",
        "",
        "## 2. Active Wedge Priorities (`factory.toml`)",
        "",
        "| ID | Tier | Target | Milestone |",
        "|---|---|---|---|",
    ]
    for p in charter.priorities:
        lines.append(f"| `{p.id}` | {p.tier} | `{p.target_grade}` | {p.title} |")

    lines.extend(
        [
            "",
            "## 3. Real Seed Coverage by Incumbent (Executable vs. Unbuilt)",
            "",
            "| Seed File | Total | Desktop | App/CLI | Compose Only | Partial/Orph | Unbuilt Leaf | Spec Open | OOS / Comm |",
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|",
        ]
    )
    for fname, counts in sorted(ss.by_file.items()):
        tot = sum(counts.values())
        d = counts.get("BUILT_DESKTOP_WIRED", 0)
        a = counts.get("BUILT_APP_CLI_SLICE", 0)
        c = counts.get("BUILT_COMPOSE_ONLY", 0)
        po = counts.get("PARTIAL_BUILT", 0) + counts.get("BUILT_ORPHAN_OR_TOOL", 0)
        lu = counts.get("LEAF_UNBUILT", 0)
        op = counts.get("SPEC_OPEN", 0) + counts.get("UNCOVERED", 0)
        oc = counts.get("OUT_OF_SCOPE", 0) + counts.get("COMMERCIAL_BOUNDARY", 0)
        lines.append(
            f"| `{fname}` | {tot} | {d} | {a} | {c} | {po} | {lu} | {op} | {oc} |"
        )

    lines.extend(
        [
            "",
            "## 4. Frozen Domains (Blocked Until Active Wedge Exits)",
            "",
            "Frozen in `factory.toml`: "
            + ", ".join(f"`{d}`" for d in charter.frozen_domains),
            "",
            "## 5. Gate Findings",
            "",
        ]
    )
    if not findings:
        lines.append("_0 errors, 0 warnings._")
    else:
        lines.append("| Severity | Code | Subject | Detail |")
        lines.append("|---|---|---|---|")
        for f in findings:
            lines.append(f"| **{f.severity}** | `{f.code}` | `{f.subject}` | {f.message} |")

    lines.append("")
    return "\n".join(lines)
