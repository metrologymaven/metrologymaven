#!/usr/bin/env python3
"""Metrology Maven Anti-Hallucination Factory CLI (stdlib-only).

Subcommands:
    python3 tools/factory.py scan [--json]
    python3 tools/factory.py gate [--base REF --head REF] [--allow-charter-edit] [--allow-frozen-domain] [--json]
    python3 tools/factory.py dirty [--domain DOM] [--json]
    python3 tools/factory.py verify-card <L2.SUBSYSTEM> [--timeout SEC]
    python3 tools/factory.py status [--out PATH] [--json]
    python3 tools/factory.py ratchet [--dry-run]
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Sequence

from factory.charter import CharterError, load_charter
from factory.gates import evaluate_gates, git_changed_files
from factory.ledger import (
    build_ratcheted_baseline,
    canonical_json_bytes,
    compute_subsystem_trees,
    find_dirty_subsystems,
    load_baseline,
    load_l2_cards,
)
from factory.reachability import scan_workspace
from factory.receipts import DEFAULT_CMD_TIMEOUT_S, verify_and_write_receipt
from factory.report import render_truth_markdown
from factory.seeds_reality import scan_seeds_and_specs

DEFAULT_ROOT = Path(__file__).resolve().parent.parent


def _build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="factory.py",
        description="Deterministic anti-hallucination factory and reality ledger CLI.",
    )
    p.add_argument("--root", type=Path, default=DEFAULT_ROOT, help="Repository root directory.")
    sub = p.add_subparsers(dest="cmd", required=True)

    p_scan = sub.add_parser("scan", help="Run deterministic reachability and seed reality scan.")
    p_scan.add_argument("--json", action="store_true", help="Print canonical JSON output.")

    p_gate = sub.add_parser("gate", help="Run fail-closed anti-hallucination and anti-drift gates.")
    p_gate.add_argument("--base", default=None, help="Git base ref for PR diff checks.")
    p_gate.add_argument("--head", default=None, help="Git head ref for PR diff checks.")
    p_gate.add_argument("--allow-charter-edit", action="store_true", help="Permit edits to protected charter/oracle paths.")
    p_gate.add_argument("--allow-frozen-domain", action="store_true", help="Permit edits inside frozen domains.")
    p_gate.add_argument("--json", action="store_true", help="Print canonical JSON output.")

    p_dirty = sub.add_parser("dirty", help="List active L2 subsystems that are unaudited or changed.")
    p_dirty.add_argument("--domain", default=None, help="Filter by L1 domain ID (e.g. IO, GDT).")
    p_dirty.add_argument("--json", action="store_true", help="Print canonical JSON output.")

    p_vc = sub.add_parser("verify-card", help="Execute an L2 card's verify_commands and write a signed receipt.")
    p_vc.add_argument("subsystem", help="L2 subsystem ID (e.g. IO.CAD).")
    p_vc.add_argument("--timeout", type=int, default=DEFAULT_CMD_TIMEOUT_S, help="Per-command timeout in seconds.")

    p_st = sub.add_parser("status", help="Render the 1-page TRUTH.md executive dashboard.")
    p_st.add_argument("--out", type=Path, default=None, help="Optional file path to write TRUTH.md.")
    p_st.add_argument("--json", action="store_true", help="Print full JSON status instead of Markdown.")

    p_rat = sub.add_parser("ratchet", help="Monotonically tighten audit/baseline.json.")
    p_rat.add_argument("--dry-run", action="store_true", help="Show ratchet changes without writing.")
    return p


def main(argv: Sequence[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    root = args.root.resolve()

    try:
        charter = load_charter(root / "factory.toml")
    except CharterError as exc:
        print(f"FACT-CHARTER-INVALID: {exc}", file=sys.stderr)
        return 1

    ws = scan_workspace(root, charter.shipping_binaries)
    ss = scan_seeds_and_specs(
        root,
        ws,
        primary_desktop_bin=charter.primary_desktop_bin,
        primary_cli_bin=charter.primary_cli_bin,
    )
    trees = compute_subsystem_trees(root, ws, ss)

    if args.cmd == "scan":
        payload = {"workspace": ws.to_dict(), "seeds_and_specs": ss.to_dict()}
        if args.json:
            sys.stdout.write(canonical_json_bytes(payload).decode("utf-8"))
        else:
            print(f"Workspace crates : {ws.total_crates} ({ws.total_prod_loc:,} prod LOC, {ws.total_test_loc:,} test LOC)")
            print(f"Shipping crates  : {len(ws.shipping_crates)} ({ws.shipping_prod_loc:,} prod LOC)")
            print(f"Tool-layer crates: {len(ws.tool_crates)} ({ws.tool_prod_loc:,} prod LOC / ceiling {charter.max_tool_layer_prod_loc:,})")
            print(f"Orphan prod libs : {len(ws.orphan_lib_crates)} ({ws.orphan_prod_loc:,} prod LOC / quarantine {len(charter.legacy_orphan_quarantine)})")
            print(f"Specs            : {ss.total_built_leaves}/{ss.total_leaves} leaves built, {ss.total_open_nodes} open")
            print(f"Seeds ({ss.total_seeds})      : {json.dumps(ss.stage_counts, sort_keys=True)}")
        return 0

    if args.cmd == "gate":
        changed = None
        if args.base and args.head:
            changed = git_changed_files(root, args.base, args.head)
        elif args.base or args.head:
            print("error: --base and --head must be passed together", file=sys.stderr)
            return 2
        findings = evaluate_gates(
            root=root,
            charter=charter,
            ws=ws,
            ss=ss,
            trees=trees,
            changed_files=changed,
            allow_charter_edit=args.allow_charter_edit,
            allow_frozen_domain=args.allow_frozen_domain,
        )
        errors = [f for f in findings if f.severity == "ERROR"]
        if args.json:
            payload = {
                "ok": len(errors) == 0,
                "error_count": len(errors),
                "warning_count": len(findings) - len(errors),
                "findings": [f.to_dict() for f in findings],
            }
            sys.stdout.write(canonical_json_bytes(payload).decode("utf-8"))
        else:
            for f in findings:
                print(f"[{f.severity}] {f.code} ({f.subject}): {f.message}")
            print(f"factory gate: {'PASS' if not errors else 'FAIL'} ({len(errors)} errors, {len(findings) - len(errors)} warnings)")
        return 0 if not errors else 1

    if args.cmd == "dirty":
        cards, _ = load_l2_cards(root)
        dirty = find_dirty_subsystems(trees, cards, charter.active_domains)
        if args.domain:
            dom = args.domain.upper()
            dirty = {dom: dirty.get(dom, [])} if dirty.get(dom) else {}
        if args.json:
            sys.stdout.write(canonical_json_bytes(dirty).decode("utf-8"))
        else:
            total = sum(len(v) for v in dirty.values())
            print(f"Dirty active L2 subsystems: {total}")
            for dom, items in sorted(dirty.items()):
                print(f"  {dom} ({len(items)}):")
                for it in items:
                    print(f"    - {it['subsystem']:18s} {it['reason']:12s} wired={it['shipping_wired']} crates={it['crates']}")
        return 0

    if args.cmd == "verify-card":
        sub_id = args.subsystem.upper()
        cards, card_errors = load_l2_cards(root)
        if card_errors:
            for rel, msg in card_errors:
                print(f"[ERROR] {rel}: {msg}", file=sys.stderr)
            return 1
        card = cards.get(sub_id)
        if card is None:
            print(f"error: no Reality Card found for '{sub_id}' under audit/l2/", file=sys.stderr)
            return 1
        tree = trees.get(sub_id)
        if tree is None:
            print(f"error: subsystem '{sub_id}' not found in spec/", file=sys.stderr)
            return 1
        out_path, receipt = verify_and_write_receipt(root, card, tree, timeout_s=args.timeout)
        print(f"wrote {out_path.relative_to(root).as_posix()} (all_passed={receipt['all_passed']})")
        return 0 if receipt["all_passed"] else 1

    if args.cmd == "status":
        cards, _ = load_l2_cards(root)
        dirty = find_dirty_subsystems(trees, cards, charter.active_domains)
        findings = evaluate_gates(root, charter, ws, ss, trees)
        if args.json:
            payload = {
                "active_wedge": charter.active_wedge,
                "workspace": ws.to_dict(),
                "seeds_and_specs": ss.to_dict(),
                "dirty_counts": {k: len(v) for k, v in sorted(dirty.items())},
                "findings": [f.to_dict() for f in findings],
            }
            text = canonical_json_bytes(payload).decode("utf-8")
        else:
            text = render_truth_markdown(charter, ws, ss, trees, cards, dirty, findings)
        if args.out is not None:
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(text, encoding="utf-8")
            print(f"wrote {args.out}")
        else:
            sys.stdout.write(text)
        return 0

    if args.cmd == "ratchet":
        cards, card_errors = load_l2_cards(root)
        if card_errors:
            for rel, msg in card_errors:
                print(f"[ERROR] {rel}: {msg}", file=sys.stderr)
            return 1
        prev = load_baseline(root)
        next_doc, changes = build_ratcheted_baseline(prev, ws, ss, cards)
        if not changes:
            print("ratchet: baseline already tight (0 changes)")
            return 0
        for ch in changes:
            print(f"  + {ch}")
        if not args.dry_run:
            bpath = root / "audit" / "baseline.json"
            bpath.parent.mkdir(parents=True, exist_ok=True)
            bpath.write_bytes(canonical_json_bytes(next_doc))
            print(f"wrote {bpath.relative_to(root).as_posix()}")
        return 0

    return 2


if __name__ == "__main__":
    raise SystemExit(main())
