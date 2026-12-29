"""Fail-closed CI anti-hallucination and anti-drift gate engine (`factory.py gate`)."""

from __future__ import annotations

import subprocess
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

from . import DEPTH_RANK
from .charter import Charter
from .ledger import (
    ExecutionReceipt,
    RealityCard,
    SubsystemTree,
    load_baseline,
    load_l2_cards,
    load_receipts,
    sha256_file,
    verify_oracle_manifest,
)
from .reachability import WorkspaceScan
from .seeds_reality import SEED_STAGE_RANK, SeedsAndSpecScan


@dataclass(frozen=True)
class Finding:
    code: str
    severity: str  # ERROR | WARN
    subject: str
    message: str

    def to_dict(self) -> dict[str, str]:
        return asdict(self)


def git_changed_files(root: Path, base: str, head: str) -> list[str]:
    """Return sorted repo-relative changed paths between `base` and `head`."""
    proc = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", f"{base}..{head}"],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    )
    return sorted(ln.strip() for ln in proc.stdout.splitlines() if ln.strip())


def evaluate_gates(
    root: Path,
    charter: Charter,
    ws: WorkspaceScan,
    ss: SeedsAndSpecScan,
    trees: dict[str, SubsystemTree],
    changed_files: list[str] | None = None,
    allow_charter_edit: bool = False,
    allow_frozen_domain: bool = False,
) -> list[Finding]:
    """Run all deterministic anti-hallucination and anti-drift gates.

    Returns findings sorted deterministically by `(severity, code, subject)`.
    Any `ERROR` finding causes `factory.py gate` to fail closed with exit code 1.
    """
    findings: list[Finding] = []

    # 1. Diff-scoped immutability and frozen-domain protection
    if changed_files:
        protected = set(charter.protected_paths)
        frozen_prefixes = {
            f"spec/{dom.lower()}/": dom for dom in charter.frozen_domains
        }
        for rel in sorted(set(changed_files)):
            norm = rel.replace("\\", "/")
            if norm in protected and not allow_charter_edit:
                findings.append(
                    Finding(
                        code="FACT-IMMUTABLE-TAMPER",
                        severity="ERROR",
                        subject=norm,
                        message=(
                            "Protected charter/oracle/baseline file modified without "
                            "explicit human authorization (--allow-charter-edit)."
                        ),
                    )
                )
            if not allow_frozen_domain:
                for pref, dom in frozen_prefixes.items():
                    if norm.startswith(pref):
                        findings.append(
                            Finding(
                                code="FACT-FROZEN-DOMAIN",
                                severity="ERROR",
                                subject=norm,
                                message=(
                                    f"Domain '{dom}' is frozen in factory.toml during "
                                    f"active wedge '{charter.active_wedge}'."
                                ),
                            )
                        )

    # 2. No-orphan crate gate + quarantine shrinking check
    quarantine = set(charter.legacy_orphan_quarantine)
    live_orphans = set(ws.orphan_lib_crates)
    new_orphans = sorted(live_orphans - quarantine)
    for cname in new_orphans:
        findings.append(
            Finding(
                code="FACT-NEW-ORPHAN",
                severity="ERROR",
                subject=cname,
                message=(
                    f"Product library crate '{cname}' is not transitively reachable "
                    f"from any shipping binary in factory.toml {list(charter.shipping_binaries)}."
                ),
            )
        )
    resolved_quarantine = sorted(quarantine - live_orphans)
    for cname in resolved_quarantine:
        findings.append(
            Finding(
                code="FACT-QUARANTINE-RATCHET",
                severity="WARN",
                subject=cname,
                message=(
                    f"Legacy orphan '{cname}' is now wired or retired! "
                    "Remove it from factory.toml legacy_orphan_quarantine to tighten the ratchet."
                ),
            )
        )

    # 3. Meta-tooling LOC bloat ceiling
    if ws.tool_prod_loc > charter.max_tool_layer_prod_loc:
        findings.append(
            Finding(
                code="FACT-TOOLING-BLOAT",
                severity="ERROR",
                subject="layers:tool",
                message=(
                    f"Non-shipping tool-layer prod LOC ({ws.tool_prod_loc:,}) exceeds "
                    f"charter ceiling ({charter.max_tool_layer_prod_loc:,}). "
                    "Invest in shipping consumer surface, not more meta-tooling."
                ),
            )
        )

    # 4. Zero todo!/unimplemented! macros in non-test code
    total_todos = sum(ws.todo_macro_crates.values())
    if total_todos > charter.max_todo_macros:
        for cname, cnt in sorted(ws.todo_macro_crates.items()):
            findings.append(
                Finding(
                    code="FACT-TODO-MACRO",
                    severity="ERROR",
                    subject=cname,
                    message=f"Found {cnt} todo!/unimplemented! macro(s) in non-test src/.",
                )
            )

    # 5. Locked real-world oracle fixture manifest integrity
    for subj, msg in verify_oracle_manifest(root):
        findings.append(
            Finding(
                code="FACT-ORACLE-TAMPER",
                severity="ERROR",
                subject=subj,
                message=msg,
            )
        )

    # 6. Reality Card schema, staleness, and anti-hallucination receipt proof checks
    cards, card_errors = load_l2_cards(root)
    for rel, msg in card_errors:
        findings.append(
            Finding(
                code="FACT-AUDIT-SCHEMA",
                severity="ERROR",
                subject=rel,
                message=msg,
            )
        )

    receipts, receipt_errors = load_receipts(root)
    for rel, msg in receipt_errors:
        findings.append(
            Finding(
                code="FACT-RECEIPT-INVALID",
                severity="ERROR",
                subject=rel,
                message=msg,
            )
        )

    for sub_id, card in sorted(cards.items()):
        _check_card(root, charter, trees, card, receipts.get(sub_id), findings)

    # 7. Monotonic non-regression against `audit/baseline.json`
    baseline = load_baseline(root)
    if baseline:
        _check_baseline(baseline, ws, ss, cards, findings)

    findings.sort(key=lambda f: (0 if f.severity == "ERROR" else 1, f.code, f.subject))
    return findings


def _check_card(
    root: Path,
    charter: Charter,
    trees: dict[str, SubsystemTree],
    card: RealityCard,
    receipt: ExecutionReceipt | None,
    findings: list[Finding],
) -> None:
    tree = trees.get(card.subsystem_id)
    if tree is None:
        findings.append(
            Finding(
                code="FACT-AUDIT-UNKNOWN-SUBSYSTEM",
                severity="ERROR",
                subject=card.path_rel,
                message=f"Subsystem '{card.subsystem_id}' does not exist in spec/.",
            )
        )
        return

    if card.source_tree_sha != tree.source_tree_sha:
        findings.append(
            Finding(
                code="FACT-AUDIT-STALE",
                severity="ERROR",
                subject=card.subsystem_id,
                message=(
                    f"Reality card SHA ({card.source_tree_sha[:19]}...) does not match "
                    f"live tree ({tree.source_tree_sha[:19]}...). Re-audit & re-verify."
                ),
            )
        )

    # Verify all declared evidence paths actually exist on disk (no hallucinated file paths)
    for rel in card.evidence_paths:
        if not (root / rel).exists():
            findings.append(
                Finding(
                    code="FACT-AUDIT-HALLUCINATION",
                    severity="ERROR",
                    subject=f"{card.subsystem_id}:{rel}",
                    message="Declared evidence_path does not exist on disk.",
                )
            )

    # Strict L4 / L5 direct-to-consumer proof requirements
    if DEPTH_RANK[card.depth_grade] >= DEPTH_RANK["L4"]:
        if not card.evidence_paths:
            findings.append(
                Finding(
                    code="FACT-AUDIT-HALLUCINATION",
                    severity="ERROR",
                    subject=card.subsystem_id,
                    message=f"Grade {card.depth_grade} requires non-empty evidence_paths.",
                )
            )
        if not tree.shipping_wired:
            findings.append(
                Finding(
                    code="FACT-AUDIT-HALLUCINATION",
                    severity="ERROR",
                    subject=card.subsystem_id,
                    message=(
                        f"Cannot claim {card.depth_grade}: none of subsystem crates "
                        f"{list(tree.crates)} are linked into an active shipping binary."
                    ),
                )
            )
        if charter.require_independent_reviewer_model:
            if not card.reviewer_model or not card.author_model:
                findings.append(
                    Finding(
                        code="FACT-REVIEWER-REQUIRED",
                        severity="ERROR",
                        subject=card.subsystem_id,
                        message=(
                            f"Grade {card.depth_grade} requires both author_model and "
                            "independent reviewer_model."
                        ),
                    )
                )
            elif card.reviewer_model.lower() == card.author_model.lower():
                findings.append(
                    Finding(
                        code="FACT-SELF-REVIEW",
                        severity="ERROR",
                        subject=card.subsystem_id,
                        message=(
                            f"author_model and reviewer_model cannot be identical "
                            f"('{card.reviewer_model}') for grade {card.depth_grade}."
                        ),
                    )
                )

        if charter.require_execution_receipt_for_l4_plus:
            if receipt is None:
                findings.append(
                    Finding(
                        code="FACT-MISSING-RECEIPT",
                        severity="ERROR",
                        subject=card.subsystem_id,
                        message=(
                            f"Grade {card.depth_grade} requires a machine-executed "
                            f"receipt (`tools/factory.py verify-card {card.subsystem_id}`)."
                        ),
                    )
                )
            else:
                if not receipt.all_passed:
                    findings.append(
                        Finding(
                            code="FACT-RECEIPT-FAILED",
                            severity="ERROR",
                            subject=card.subsystem_id,
                            message="Execution receipt recorded a failing command or missing artifact.",
                        )
                    )
                if receipt.source_tree_sha != tree.source_tree_sha:
                    findings.append(
                        Finding(
                            code="FACT-RECEIPT-STALE",
                            severity="ERROR",
                            subject=card.subsystem_id,
                            message="Execution receipt source_tree_sha does not match live code.",
                        )
                    )
                for ev_rel in card.evidence_paths:
                    rec_dig = receipt.evidence_digests.get(ev_rel)
                    target = root / ev_rel
                    if not target.is_file():
                        continue
                    live_dig = sha256_file(target)
                    if rec_dig != live_dig:
                        findings.append(
                            Finding(
                                code="FACT-RECEIPT-EVIDENCE-DRIFT",
                                severity="ERROR",
                                subject=f"{card.subsystem_id}:{ev_rel}",
                                message="Evidence file digest changed after receipt generation.",
                            )
                        )


def _check_baseline(
    baseline: dict[str, Any],
    ws: WorkspaceScan,
    ss: SeedsAndSpecScan,
    cards: dict[str, RealityCard],
    findings: list[Finding],
) -> None:
    max_orph = baseline.get("max_orphan_lib_crates")
    if isinstance(max_orph, int) and len(ws.orphan_lib_crates) > max_orph:
        findings.append(
            Finding(
                code="FACT-BASELINE-REGRESSION",
                severity="ERROR",
                subject="orphan_lib_crates",
                message=(
                    f"Orphan library crate count regressed: {len(ws.orphan_lib_crates)} > "
                    f"baseline {max_orph}."
                ),
            )
        )

    max_tool = baseline.get("max_tool_layer_prod_loc")
    if isinstance(max_tool, int) and ws.tool_prod_loc > max_tool:
        findings.append(
            Finding(
                code="FACT-BASELINE-REGRESSION",
                severity="ERROR",
                subject="tool_layer_prod_loc",
                message=(
                    f"Tool-layer prod LOC regressed: {ws.tool_prod_loc:,} > "
                    f"baseline {max_tool:,}."
                ),
            )
        )

    for sid, floor_stage in sorted(baseline.get("seed_floors", {}).items()):
        cur_stage = ss.seed_stages.get(sid)
        if cur_stage is None:
            continue
        if SEED_STAGE_RANK.get(cur_stage, 0) < SEED_STAGE_RANK.get(floor_stage, 0):
            findings.append(
                Finding(
                    code="FACT-BASELINE-REGRESSION",
                    severity="ERROR",
                    subject=f"seed:{sid}",
                    message=f"Seed maturity regressed from {floor_stage} to {cur_stage}.",
                )
            )

    for sub_id, floor_grade in sorted(baseline.get("l2_grade_floors", {}).items()):
        card = cards.get(sub_id)
        if card is None:
            findings.append(
                Finding(
                    code="FACT-BASELINE-REGRESSION",
                    severity="ERROR",
                    subject=f"l2:{sub_id}",
                    message=f"Previously audited card (floor {floor_grade}) was removed.",
                )
            )
        elif DEPTH_RANK[card.depth_grade] < DEPTH_RANK.get(floor_grade, 0):
            findings.append(
                Finding(
                    code="FACT-BASELINE-REGRESSION",
                    severity="ERROR",
                    subject=f"l2:{sub_id}",
                    message=f"Subsystem depth grade regressed from {floor_grade} to {card.depth_grade}.",
                )
            )
