"""Recursive content-addressed Reality Ledger, Receipts, Oracles, and Baseline ratchet."""

from __future__ import annotations

import hashlib
import json
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from . import DEPTH_GRADES, DEPTH_RANK
from .reachability import WorkspaceScan
from .seeds_reality import SEED_STAGE_RANK, SeedsAndSpecScan


@dataclass(frozen=True)
class SubsystemTree:
    subsystem_id: str  # e.g. "IO.CAD"
    domain: str  # e.g. "IO"
    spec_files: tuple[str, ...]
    crates: tuple[str, ...]
    source_tree_sha: str  # "sha256:<hex>"
    shipping_wired: bool


@dataclass(frozen=True)
class RealityCard:
    subsystem_id: str
    path_rel: str
    schema_version: int
    source_tree_sha: str
    depth_grade: str
    author_model: str
    reviewer_model: str
    evidence_paths: tuple[str, ...]
    verify_commands: tuple[tuple[str, ...], ...]
    switching_blockers: tuple[str, ...]
    notes: str


@dataclass(frozen=True)
class ExecutionReceipt:
    subsystem_id: str
    path_rel: str
    source_tree_sha: str
    all_passed: bool
    commands: tuple[dict[str, Any], ...]
    evidence_digests: dict[str, str]
    receipt_digest: str


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(65536), b""):
            h.update(chunk)
    return f"sha256:{h.hexdigest()}"


def canonical_json_bytes(obj: Any) -> bytes:
    return (json.dumps(obj, sort_keys=True, indent=2, ensure_ascii=True) + "\n").encode("utf-8")


def _as_list(val: Any) -> list[str]:
    if isinstance(val, list):
        return [str(x) for x in val if str(x)]
    if isinstance(val, str) and val:
        return [val]
    return []


def compute_subsystem_trees(
    root: Path,
    ws: WorkspaceScan,
    ss: SeedsAndSpecScan,
) -> dict[str, SubsystemTree]:
    """Compute canonical content hashes for every L2 subsystem (`<L1>.<L2>`)."""
    spec_files_by_sub: dict[str, set[Path]] = {}
    crates_by_sub: dict[str, set[str]] = {}

    for nid, fm in ss.nodes.items():
        parts = nid.split(".")
        if len(parts) < 2:
            continue
        sub_id = f"{parts[0]}.{parts[1]}"
        spec_files_by_sub.setdefault(sub_id, set()).add(fm["_path"])
        cset = crates_by_sub.setdefault(sub_id, set())
        for b in _as_list(fm.get("built_in")):
            if b in ws.crates:
                cset.add(b)

    shipping_set = set(ws.shipping_crates)
    out: dict[str, SubsystemTree] = {}
    root_res = root.resolve()

    for sub_id in sorted(spec_files_by_sub.keys()):
        domain = sub_id.split(".")[0]
        crates = sorted(crates_by_sub.get(sub_id, set()))
        files_to_hash: dict[str, Path] = {}

        spec_rels: list[str] = []
        for sp in sorted(spec_files_by_sub[sub_id]):
            rel = sp.resolve().relative_to(root_res).as_posix()
            spec_rels.append(rel)
            files_to_hash[rel] = sp

        for cname in crates:
            manifest_path = root / ws.crates[cname].manifest_rel
            cdir = manifest_path.parent
            if manifest_path.is_file():
                rel = manifest_path.resolve().relative_to(root_res).as_posix()
                files_to_hash[rel] = manifest_path
            src_dir = cdir / "src"
            if src_dir.is_dir():
                for rs in sorted(src_dir.rglob("*.rs")):
                    rel = rs.resolve().relative_to(root_res).as_posix()
                    files_to_hash[rel] = rs

        h = hashlib.sha256()
        for rel in sorted(files_to_hash.keys()):
            fhash = sha256_file(files_to_hash[rel])
            h.update(f"{rel}\0{fhash}\n".encode("utf-8"))

        out[sub_id] = SubsystemTree(
            subsystem_id=sub_id,
            domain=domain,
            spec_files=tuple(sorted(spec_rels)),
            crates=tuple(crates),
            source_tree_sha=f"sha256:{h.hexdigest()}",
            shipping_wired=any(c in shipping_set for c in crates),
        )
    return out


def card_filename(subsystem_id: str) -> str:
    return f"{subsystem_id.lower()}.toml"


def receipt_filename(subsystem_id: str) -> str:
    return f"{subsystem_id.lower()}.json"


def load_l2_cards(root: Path) -> tuple[dict[str, RealityCard], list[tuple[str, str]]]:
    """Load `audit/l2/*.toml` cards. Returns `(valid_cards, [(rel_path, error_msg)])`."""
    l2_dir = root / "audit" / "l2"
    cards: dict[str, RealityCard] = {}
    errors: list[tuple[str, str]] = []
    if not l2_dir.is_dir():
        return cards, errors

    root_res = root.resolve()
    for p in sorted(l2_dir.glob("*.toml")):
        rel = p.resolve().relative_to(root_res).as_posix()
        try:
            raw = tomllib.loads(p.read_text(encoding="utf-8"))
        except (OSError, tomllib.TOMLDecodeError) as exc:
            errors.append((rel, f"invalid TOML: {exc}"))
            continue

        sv = raw.get("schema_version")
        sub = raw.get("subsystem")
        sha = raw.get("source_tree_sha")
        grade = raw.get("depth_grade")
        author = raw.get("author_model", "")
        reviewer = raw.get("reviewer_model", "")
        ev_paths = raw.get("evidence_paths", [])
        v_cmds = raw.get("verify_commands", [])
        blockers = raw.get("switching_blockers", [])
        notes = raw.get("notes", "")

        if isinstance(sv, bool) or sv != 1:
            errors.append((rel, "schema_version must be 1"))
            continue
        if not isinstance(sub, str) or "." not in sub:
            errors.append((rel, "subsystem must be a valid L2 ID like 'IO.CAD'"))
            continue
        if p.name != card_filename(sub):
            errors.append((rel, f"filename must be '{card_filename(sub)}' for subsystem '{sub}'"))
            continue
        if not isinstance(sha, str) or not sha.startswith("sha256:") or len(sha) != 71:
            errors.append((rel, "source_tree_sha must be a 'sha256:<64-hex>' digest"))
            continue
        if not isinstance(grade, str) or grade not in DEPTH_GRADES:
            errors.append((rel, f"depth_grade must be one of {list(DEPTH_GRADES)}"))
            continue
        if not isinstance(author, str) or not isinstance(reviewer, str):
            errors.append((rel, "author_model and reviewer_model must be strings"))
            continue
        if not isinstance(ev_paths, list) or not all(isinstance(x, str) and x for x in ev_paths):
            errors.append((rel, "evidence_paths must be a list of non-empty strings"))
            continue
        if not isinstance(v_cmds, list) or not all(
            isinstance(cmd, list) and cmd and all(isinstance(a, str) and a for a in cmd)
            for cmd in v_cmds
        ):
            errors.append((rel, "verify_commands must be a list of non-empty argv string arrays"))
            continue
        if not isinstance(blockers, list) or not all(isinstance(x, str) for x in blockers):
            errors.append((rel, "switching_blockers must be a list of strings"))
            continue
        if not isinstance(notes, str):
            errors.append((rel, "notes must be a string"))
            continue

        cards[sub] = RealityCard(
            subsystem_id=sub,
            path_rel=rel,
            schema_version=1,
            source_tree_sha=sha,
            depth_grade=grade,
            author_model=author.strip(),
            reviewer_model=reviewer.strip(),
            evidence_paths=tuple(ev_paths),
            verify_commands=tuple(tuple(c) for c in v_cmds),
            switching_blockers=tuple(blockers),
            notes=notes,
        )
    return cards, errors


def compute_receipt_digest(payload: dict[str, Any]) -> str:
    body = {k: v for k, v in payload.items() if k != "receipt_digest"}
    return f"sha256:{hashlib.sha256(canonical_json_bytes(body)).hexdigest()}"


def load_receipts(root: Path) -> tuple[dict[str, ExecutionReceipt], list[tuple[str, str]]]:
    """Load and self-verify `audit/receipts/*.json` execution receipts."""
    rdir = root / "audit" / "receipts"
    receipts: dict[str, ExecutionReceipt] = {}
    errors: list[tuple[str, str]] = []
    if not rdir.is_dir():
        return receipts, errors

    root_res = root.resolve()
    for p in sorted(rdir.glob("*.json")):
        rel = p.resolve().relative_to(root_res).as_posix()
        try:
            raw = json.loads(p.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError) as exc:
            errors.append((rel, f"invalid JSON: {exc}"))
            continue

        if not isinstance(raw, dict):
            errors.append((rel, "receipt root must be an object"))
            continue
        sub = raw.get("subsystem")
        sha = raw.get("source_tree_sha")
        all_passed = raw.get("all_passed")
        cmds = raw.get("commands")
        ev_dig = raw.get("evidence_digests")
        rdig = raw.get("receipt_digest")

        if not isinstance(sub, str) or "." not in sub:
            errors.append((rel, "missing or invalid subsystem"))
            continue
        if p.name != receipt_filename(sub):
            errors.append((rel, f"filename must be '{receipt_filename(sub)}'"))
            continue
        if not isinstance(sha, str) or not sha.startswith("sha256:"):
            errors.append((rel, "invalid source_tree_sha"))
            continue
        if not isinstance(all_passed, bool):
            errors.append((rel, "all_passed must be bool"))
            continue
        if not isinstance(cmds, list) or not isinstance(ev_dig, dict):
            errors.append((rel, "commands must be list and evidence_digests must be object"))
            continue
        expected_dig = compute_receipt_digest(raw)
        if rdig != expected_dig:
            errors.append((rel, f"receipt_digest tamper/mismatch (expected {expected_dig})"))
            continue

        receipts[sub] = ExecutionReceipt(
            subsystem_id=sub,
            path_rel=rel,
            source_tree_sha=sha,
            all_passed=all_passed,
            commands=tuple(cmds),
            evidence_digests={str(k): str(v) for k, v in ev_dig.items()},
            receipt_digest=str(rdig),
        )
    return receipts, errors


def verify_oracle_manifest(root: Path) -> list[tuple[str, str]]:
    """Verify every locked fixture in `audit/oracles/manifest.json` matches its SHA-256."""
    mpath = root / "audit" / "oracles" / "manifest.json"
    if not mpath.is_file():
        return []
    issues: list[tuple[str, str]] = []
    try:
        raw = json.loads(mpath.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        return [("audit/oracles/manifest.json", f"invalid JSON: {exc}")]

    entries = raw.get("fixtures", [])
    if not isinstance(entries, list):
        return [("audit/oracles/manifest.json", "'fixtures' must be a list")]
    for idx, entry in enumerate(entries):
        if not isinstance(entry, dict):
            issues.append((f"fixtures[{idx}]", "entry must be an object"))
            continue
        rel = entry.get("path")
        expected = entry.get("sha256")
        if not isinstance(rel, str) or not isinstance(expected, str):
            issues.append((f"fixtures[{idx}]", "entry requires string 'path' and 'sha256'"))
            continue
        target = root / rel
        if not target.is_file():
            issues.append((rel, "locked oracle fixture is missing on disk"))
            continue
        actual = sha256_file(target)
        if actual != expected:
            issues.append((rel, f"locked oracle digest changed: expected {expected}, got {actual}"))
    return issues


def find_dirty_subsystems(
    trees: dict[str, SubsystemTree],
    cards: dict[str, RealityCard],
    active_domains: tuple[str, ...],
) -> dict[str, list[dict[str, Any]]]:
    """Return L2 subsystems in active domains that are unaudited or whose tree SHA changed."""
    active_set = set(active_domains)
    dirty_by_domain: dict[str, list[dict[str, Any]]] = {}
    for sub_id, tree in sorted(trees.items()):
        if tree.domain not in active_set:
            continue
        card = cards.get(sub_id)
        if card is None:
            reason = "UNAUDITED"
            recorded_sha = None
            grade = None
        elif card.source_tree_sha != tree.source_tree_sha:
            reason = "TREE_CHANGED"
            recorded_sha = card.source_tree_sha
            grade = card.depth_grade
        else:
            continue
        dirty_by_domain.setdefault(tree.domain, []).append(
            {
                "subsystem": sub_id,
                "reason": reason,
                "live_sha": tree.source_tree_sha,
                "recorded_sha": recorded_sha,
                "recorded_grade": grade,
                "crates": list(tree.crates),
                "shipping_wired": tree.shipping_wired,
            }
        )
    return dirty_by_domain


def load_baseline(root: Path) -> dict[str, Any]:
    bpath = root / "audit" / "baseline.json"
    if not bpath.is_file():
        return {}
    return json.loads(bpath.read_text(encoding="utf-8"))


def build_ratcheted_baseline(
    prev: dict[str, Any],
    ws: WorkspaceScan,
    ss: SeedsAndSpecScan,
    cards: dict[str, RealityCard],
) -> tuple[dict[str, Any], list[str]]:
    """Monotonically tighten `audit/baseline.json`; never relax an already-achieved floor."""
    changes: list[str] = []

    prev_orphans = prev.get("max_orphan_lib_crates")
    cur_orphans = len(ws.orphan_lib_crates)
    if isinstance(prev_orphans, int):
        next_orphans = min(prev_orphans, cur_orphans)
        if next_orphans < prev_orphans:
            changes.append(f"max_orphan_lib_crates: {prev_orphans} -> {next_orphans}")
    else:
        next_orphans = cur_orphans
        changes.append(f"max_orphan_lib_crates: initialized to {next_orphans}")

    prev_tool_loc = prev.get("max_tool_layer_prod_loc")
    cur_tool_loc = ws.tool_prod_loc
    if isinstance(prev_tool_loc, int):
        next_tool_loc = min(prev_tool_loc, cur_tool_loc)
        if next_tool_loc < prev_tool_loc:
            changes.append(f"max_tool_layer_prod_loc: {prev_tool_loc} -> {next_tool_loc}")
    else:
        next_tool_loc = cur_tool_loc
        changes.append(f"max_tool_layer_prod_loc: initialized to {next_tool_loc}")

    prev_seeds: dict[str, str] = dict(prev.get("seed_floors", {}))
    next_seeds: dict[str, str] = dict(prev_seeds)
    for sid, stage in sorted(ss.seed_stages.items()):
        if stage in ("OUT_OF_SCOPE", "COMMERCIAL_BOUNDARY", "UNCOVERED"):
            continue
        old = prev_seeds.get(sid)
        if old is None:
            next_seeds[sid] = stage
        elif SEED_STAGE_RANK.get(stage, 0) > SEED_STAGE_RANK.get(old, 0):
            next_seeds[sid] = stage
            changes.append(f"seed {sid}: {old} -> {stage}")

    prev_l2: dict[str, str] = dict(prev.get("l2_grade_floors", {}))
    next_l2: dict[str, str] = dict(prev_l2)
    for sub_id, card in sorted(cards.items()):
        old = prev_l2.get(sub_id)
        if old is None:
            next_l2[sub_id] = card.depth_grade
            changes.append(f"l2 {sub_id}: initialized to {card.depth_grade}")
        elif DEPTH_RANK[card.depth_grade] > DEPTH_RANK.get(old, 0):
            next_l2[sub_id] = card.depth_grade
            changes.append(f"l2 {sub_id}: {old} -> {card.depth_grade}")

    doc = {
        "schema_version": 1,
        "max_orphan_lib_crates": next_orphans,
        "max_tool_layer_prod_loc": next_tool_loc,
        "seed_floors": dict(sorted(next_seeds.items())),
        "l2_grade_floors": dict(sorted(next_l2.items())),
    }
    return doc, changes
