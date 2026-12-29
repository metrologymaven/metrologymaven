"""Executable seed-to-binary reality coverage and spec-domain health scanner."""

from __future__ import annotations

import fnmatch
import re
from collections import Counter, defaultdict
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from .reachability import WorkspaceScan

_SEED_ID_RE = re.compile(r"^[A-Z]{2,5}\.[A-Z0-9_]+\.[0-9A-Z]+$")
_FRONTMATTER_RE = re.compile(r"^---\r?\n(.*?)\r?\n---", re.DOTALL)

# Ordered maturity stages for each competitor seed row (from weakest to strongest).
SEED_STAGES: tuple[str, ...] = (
    "OUT_OF_SCOPE",
    "COMMERCIAL_BOUNDARY",
    "UNCOVERED",
    "SPEC_OPEN",
    "LEAF_UNBUILT",
    "PARTIAL_BUILT",
    "BUILT_ORPHAN_OR_TOOL",
    "BUILT_COMPOSE_ONLY",
    "BUILT_APP_CLI_SLICE",
    "BUILT_DESKTOP_WIRED",
)
SEED_STAGE_RANK: dict[str, int] = {s: i for i, s in enumerate(SEED_STAGES)}


@dataclass(frozen=True)
class SeedReality:
    seed_id: str
    file: str
    description: str
    stage: str
    covering_nodes: tuple[str, ...]


@dataclass(frozen=True)
class DomainHealth:
    domain: str
    leaves: int
    built: int
    desktop_wired: int
    compose_only: int
    other_built: int
    open_nodes: int

    @property
    def built_pct(self) -> float:
        return (100.0 * self.built / self.leaves) if self.leaves else 0.0


@dataclass(frozen=True)
class SeedsAndSpecScan:
    total_seeds: int
    stage_counts: dict[str, int]
    by_file: dict[str, dict[str, int]]
    seed_stages: dict[str, str]
    domains: dict[str, DomainHealth]
    total_leaves: int
    total_built_leaves: int
    total_open_nodes: int
    nodes: dict[str, dict[str, Any]]

    def to_dict(self) -> dict[str, Any]:
        return {
            "total_seeds": self.total_seeds,
            "stage_counts": dict(sorted(self.stage_counts.items())),
            "by_file": {
                k: dict(sorted(v.items())) for k, v in sorted(self.by_file.items())
            },
            "seed_stages": dict(sorted(self.seed_stages.items())),
            "total_leaves": self.total_leaves,
            "total_built_leaves": self.total_built_leaves,
            "total_open_nodes": self.total_open_nodes,
            "domains": {
                k: {
                    "leaves": d.leaves,
                    "built": d.built,
                    "desktop_wired": d.desktop_wired,
                    "compose_only": d.compose_only,
                    "other_built": d.other_built,
                    "open_nodes": d.open_nodes,
                    "built_pct": round(d.built_pct, 1),
                }
                for k, d in sorted(self.domains.items())
            },
        }


def parse_frontmatter(path: Path) -> dict[str, Any]:
    """Parse single-line YAML frontmatter matching `spec/**/NODE.md` conventions."""
    text = path.read_text(encoding="utf-8", errors="replace")
    m = _FRONTMATTER_RE.match(text)
    if not m:
        return {}
    fm: dict[str, Any] = {}
    for line in m.group(1).splitlines():
        if ":" not in line:
            continue
        k, v = line.split(":", 1)
        k = k.strip()
        v = v.strip()
        if v.startswith("[") and v.endswith("]"):
            inner = v[1:-1].strip()
            fm[k] = (
                [x.strip().strip('"').strip("'") for x in inner.split(",") if x.strip()]
                if inner
                else []
            )
        else:
            fm[k] = v.strip('"').strip("'")
    return fm


def _load_oos_patterns(seeds_dir: Path) -> list[str]:
    oos_file = seeds_dir / "out-of-scope.md"
    if not oos_file.is_file():
        return []
    patterns: list[str] = []
    for line in oos_file.read_text(encoding="utf-8", errors="replace").splitlines():
        if not line.startswith("|"):
            continue
        parts = [p.strip().strip("`") for p in line.strip("|").split("|")]
        if not parts:
            continue
        pat = parts[0]
        if pat and pat.lower() != "pattern" and not set(pat) <= {"-", ":"}:
            patterns.append(pat)
    return patterns


def _is_oos(seed_id: str, patterns: list[str]) -> bool:
    return any(fnmatch.fnmatchcase(seed_id, pat) for pat in patterns)


def _load_spec_nodes(spec_dir: Path) -> dict[str, dict[str, Any]]:
    nodes: dict[str, dict[str, Any]] = {}
    if not spec_dir.is_dir():
        return nodes
    for p in sorted(spec_dir.rglob("NODE.md")):
        fm = parse_frontmatter(p)
        nid = fm.get("id")
        if isinstance(nid, str) and nid:
            fm["_path"] = p
            nodes[nid] = fm
    return nodes


def _is_commercial(nid: str, nodes: dict[str, dict[str, Any]]) -> bool:
    parts = nid.split(".")
    for i in range(1, len(parts) + 1):
        anc = ".".join(parts[:i])
        if anc in nodes and nodes[anc].get("commercial_repo"):
            return True
    return False


def _deepest_nodes(nids: list[str]) -> list[str]:
    nset = set(nids)
    return sorted(n for n in nset if not any(o.startswith(n + ".") for o in nset))


def _as_list(val: Any) -> list[str]:
    if isinstance(val, list):
        return [str(x) for x in val if str(x)]
    if isinstance(val, str) and val:
        return [val]
    return []


def scan_seeds_and_specs(
    root: Path,
    ws: WorkspaceScan,
    primary_desktop_bin: str = "fid-desktop",
    primary_cli_bin: str = "fid-compose",
) -> SeedsAndSpecScan:
    """Cross-reference all `seeds/*.md` rows against `spec/**/NODE.md` and `WorkspaceScan`."""
    seeds_dir = root / "seeds"
    oos_patterns = _load_oos_patterns(seeds_dir)
    nodes = _load_spec_nodes(root / "spec")

    seeds: dict[str, tuple[str, str]] = {}
    if seeds_dir.is_dir():
        for sf in sorted(seeds_dir.glob("*.md")):
            if sf.name in ("README.md", "out-of-scope.md"):
                continue
            for line in sf.read_text(encoding="utf-8", errors="replace").splitlines():
                if not line.startswith("|"):
                    continue
                parts = [p.strip() for p in line.strip("|").split("|")]
                if len(parts) < 2:
                    continue
                sid = parts[0].strip("`")
                if _SEED_ID_RE.match(sid):
                    seeds[sid] = (sf.name, parts[1])

    seed_to_nodes: dict[str, list[str]] = defaultdict(list)
    all_seed_ids = sorted(seeds.keys())
    for nid, fm in nodes.items():
        for pat in _as_list(fm.get("covers")):
            if "*" in pat or "?" in pat:
                for sid in all_seed_ids:
                    if fnmatch.fnmatchcase(sid, pat):
                        seed_to_nodes[sid].append(nid)
            else:
                seed_to_nodes[pat].append(nid)

    app_bins = {"fid-cli", "fid-slice", "fid-verify", "fid-mcp", "fid-kernel-wasm"}
    in_desktop = {
        c for c, m in ws.crates.items() if primary_desktop_bin in m.shipping_bins
    }
    in_app = {
        c
        for c, m in ws.crates.items()
        if any(b in app_bins for b in m.shipping_bins)
    }
    in_compose = {
        c for c, m in ws.crates.items() if primary_cli_bin in m.shipping_bins
    }

    stage_counts: Counter[str] = Counter()
    by_file: dict[str, Counter[str]] = defaultdict(Counter)
    seed_stages: dict[str, str] = {}

    for sid, (fname, _desc) in sorted(seeds.items()):
        if _is_oos(sid, oos_patterns):
            stage = "OUT_OF_SCOPE"
        else:
            deepest = _deepest_nodes(seed_to_nodes.get(sid, []))
            if not deepest:
                stage = "UNCOVERED"
            elif all(_is_commercial(n, nodes) for n in deepest):
                stage = "COMMERCIAL_BOUNDARY"
            else:
                ranks: list[int] = []
                for n in deepest:
                    fm = nodes[n]
                    status = str(fm.get("status", ""))
                    built_in = _as_list(fm.get("built_in"))
                    if not built_in:
                        ranks.append(1 if status == "leaf" else 0)
                    else:
                        crates = [b for b in built_in if b in ws.crates]
                        if any(c in in_desktop for c in crates):
                            ranks.append(5)
                        elif any(c in in_app for c in crates):
                            ranks.append(4)
                        elif any(c in in_compose for c in crates):
                            ranks.append(3)
                        else:
                            ranks.append(2)
                mn, mx = min(ranks), max(ranks)
                if mx == 0:
                    stage = "SPEC_OPEN"
                elif mx == 1:
                    stage = "LEAF_UNBUILT"
                elif mn < 2 and mx >= 2:
                    stage = "PARTIAL_BUILT"
                elif mn == 2:
                    stage = "BUILT_ORPHAN_OR_TOOL"
                elif mn == 3:
                    stage = "BUILT_COMPOSE_ONLY"
                elif mn == 4:
                    stage = "BUILT_APP_CLI_SLICE"
                else:
                    stage = "BUILT_DESKTOP_WIRED"
        stage_counts[stage] += 1
        by_file[fname][stage] += 1
        seed_stages[sid] = stage

    # Domain breakdown across L1 domains
    dom_acc: dict[str, Counter[str]] = defaultdict(Counter)
    total_leaves = 0
    total_built = 0
    total_open = 0

    for nid, fm in nodes.items():
        if "." not in nid:
            continue
        dom = nid.split(".")[0]
        status = str(fm.get("status", ""))
        built_in = _as_list(fm.get("built_in"))
        if status == "open":
            dom_acc[dom]["open"] += 1
            total_open += 1
        elif status == "leaf":
            dom_acc[dom]["leaves"] += 1
            total_leaves += 1
            if built_in:
                dom_acc[dom]["built"] += 1
                total_built += 1
                crates = [b for b in built_in if b in ws.crates]
                if any(c in in_desktop for c in crates):
                    dom_acc[dom]["desktop"] += 1
                elif any(c in in_compose for c in crates):
                    dom_acc[dom]["compose"] += 1
                else:
                    dom_acc[dom]["other"] += 1

    domains = {
        dom: DomainHealth(
            domain=dom,
            leaves=c["leaves"],
            built=c["built"],
            desktop_wired=c["desktop"],
            compose_only=c["compose"],
            other_built=c["other"],
            open_nodes=c["open"],
        )
        for dom, c in sorted(dom_acc.items())
    }

    return SeedsAndSpecScan(
        total_seeds=len(seeds),
        stage_counts=dict(stage_counts),
        by_file={k: dict(v) for k, v in by_file.items()},
        seed_stages=seed_stages,
        domains=domains,
        total_leaves=total_leaves,
        total_built_leaves=total_built,
        total_open_nodes=total_open,
        nodes=nodes,
    )
