"""Deterministic Cargo workspace reachability, layer classification, and LOC audit."""

from __future__ import annotations

import json
import re
import subprocess
import tomllib
from collections import defaultdict, deque
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

_TODO_RE = re.compile(r"\b(?:todo|unimplemented)!")
_STUB_RE = re.compile(r"\b(?:stub|placeholder|mock|fake|not yet implemented|dummy)\b", re.IGNORECASE)


@dataclass(frozen=True)
class CrateMetrics:
    name: str
    layer: str
    category: str  # SHIPPING | TOOL | TEST_SUPPORT | NON_SHIP_BIN | ORPHAN_LIB
    kinds: tuple[str, ...]
    manifest_rel: str
    files: int
    prod_loc: int
    test_loc: int
    todo_macros: int
    stub_word_hits: int
    shipping_bins: tuple[str, ...]
    rdeps_count: int


@dataclass(frozen=True)
class WorkspaceScan:
    total_crates: int
    total_prod_loc: int
    total_test_loc: int
    shipping_crates: tuple[str, ...]
    shipping_prod_loc: int
    tool_crates: tuple[str, ...]
    tool_prod_loc: int
    test_support_crates: tuple[str, ...]
    non_ship_bin_crates: tuple[str, ...]
    orphan_lib_crates: tuple[str, ...]
    orphan_prod_loc: int
    todo_macro_crates: dict[str, int]
    bin_reach_counts: dict[str, int]
    bin_reach_prod_loc: dict[str, int]
    crates: dict[str, CrateMetrics]

    def to_dict(self) -> dict[str, Any]:
        return {
            "total_crates": self.total_crates,
            "total_prod_loc": self.total_prod_loc,
            "total_test_loc": self.total_test_loc,
            "shipping_crates": list(self.shipping_crates),
            "shipping_prod_loc": self.shipping_prod_loc,
            "tool_crates": list(self.tool_crates),
            "tool_prod_loc": self.tool_prod_loc,
            "test_support_crates": list(self.test_support_crates),
            "non_ship_bin_crates": list(self.non_ship_bin_crates),
            "orphan_lib_crates": list(self.orphan_lib_crates),
            "orphan_prod_loc": self.orphan_prod_loc,
            "todo_macro_crates": dict(sorted(self.todo_macro_crates.items())),
            "bin_reach_counts": dict(sorted(self.bin_reach_counts.items())),
            "bin_reach_prod_loc": dict(sorted(self.bin_reach_prod_loc.items())),
            "crates": {k: asdict(v) for k, v in sorted(self.crates.items())},
        }


def load_layers_map(root: Path) -> dict[str, str]:
    """Load `[crates]` from `layers.toml` if present."""
    p = root / "layers.toml"
    if not p.is_file():
        return {}
    doc = tomllib.loads(p.read_text(encoding="utf-8"))
    crates = doc.get("crates", {})
    if not isinstance(crates, dict):
        return {}
    return {str(k): str(v) for k, v in crates.items()}


def load_cargo_metadata(root: Path) -> dict[str, Any]:
    """Run `cargo metadata --no-deps --format-version 1` deterministically."""
    proc = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    )
    return json.loads(proc.stdout)


def _count_crate_sources(crate_dir: Path) -> tuple[int, int, int, int, int]:
    """Return `(files, prod_loc, test_loc, todo_macros, stub_word_hits)`."""
    files = 0
    prod_loc = 0
    test_loc = 0
    todo_macros = 0
    stub_hits = 0

    for sub, is_test_dir in (("src", False), ("tests", True)):
        base = crate_dir / sub
        if not base.is_dir():
            continue
        for rs in sorted(base.rglob("*.rs")):
            files += 1
            text = rs.read_text(encoding="utf-8", errors="replace")
            lines = text.splitlines()
            rel_parts = rs.relative_to(base).parts
            is_test_file = is_test_dir or rs.name == "tests.rs" or "tests" in rel_parts[:-1]
            if is_test_file:
                test_loc += len(lines)
                continue
            in_cfg_test = False
            for ln in lines:
                if "#[cfg(test)]" in ln:
                    in_cfg_test = True
                if in_cfg_test:
                    test_loc += 1
                else:
                    prod_loc += 1
                    code_part = ln.split("//", 1)[0]
                    if _TODO_RE.search(code_part):
                        todo_macros += 1
                    if _STUB_RE.search(ln):
                        stub_hits += 1
    return files, prod_loc, test_loc, todo_macros, stub_hits


def scan_workspace(
    root: Path,
    shipping_binaries: tuple[str, ...],
    metadata: dict[str, Any] | None = None,
) -> WorkspaceScan:
    """Audit crate reachability from `shipping_binaries` and classify all workspace crates."""
    meta = metadata if metadata is not None else load_cargo_metadata(root)
    layers = load_layers_map(root)

    ws_ids = set(meta.get("workspace_members", []))
    ws_pkgs = {
        p["name"]: p for p in meta.get("packages", []) if p["id"] in ws_ids
    }

    deps: dict[str, set[str]] = defaultdict(set)
    rdeps: dict[str, set[str]] = defaultdict(set)
    for name, pkg in ws_pkgs.items():
        for dep in pkg.get("dependencies", []):
            if dep.get("kind") in (None, "build") and dep["name"] in ws_pkgs:
                deps[name].add(dep["name"])
                rdeps[dep["name"]].add(name)

    def reachable_from(start: str) -> set[str]:
        if start not in ws_pkgs:
            return set()
        seen: set[str] = set()
        q: deque[str] = deque([start])
        while q:
            u = q.popleft()
            if u in seen:
                continue
            seen.add(u)
            for v in sorted(deps[u]):
                if v not in seen:
                    q.append(v)
        return seen

    per_bin_reach: dict[str, set[str]] = {
        b: reachable_from(b) for b in shipping_binaries
    }
    all_shipping: set[str] = set().union(*per_bin_reach.values()) if per_bin_reach else set()

    crates: dict[str, CrateMetrics] = {}
    shipping_list: list[str] = []
    tool_list: list[str] = []
    test_support_list: list[str] = []
    non_ship_bin_list: list[str] = []
    orphan_list: list[str] = []
    todo_map: dict[str, int] = {}

    for name in sorted(ws_pkgs.keys()):
        pkg = ws_pkgs[name]
        manifest_path = Path(pkg["manifest_path"])
        cdir = manifest_path.parent
        try:
            manifest_rel = manifest_path.resolve().relative_to(root.resolve()).as_posix()
        except ValueError:
            manifest_rel = manifest_path.as_posix()

        layer = layers.get(name, "unlisted")
        kinds = tuple(sorted({k for t in pkg.get("targets", []) for k in t.get("kind", [])}))
        files, prod_loc, test_loc, todo_macros, stub_hits = _count_crate_sources(cdir)
        ship_bins = tuple(sorted(b for b, rset in per_bin_reach.items() if name in rset))

        if name in all_shipping:
            category = "SHIPPING"
            shipping_list.append(name)
        elif layer == "tool":
            category = "TOOL"
            tool_list.append(name)
        elif layer == "test-support":
            category = "TEST_SUPPORT"
            test_support_list.append(name)
        elif "bin" in kinds:
            category = "NON_SHIP_BIN"
            non_ship_bin_list.append(name)
        else:
            category = "ORPHAN_LIB"
            orphan_list.append(name)

        if todo_macros > 0:
            todo_map[name] = todo_macros

        crates[name] = CrateMetrics(
            name=name,
            layer=layer,
            category=category,
            kinds=kinds,
            manifest_rel=manifest_rel,
            files=files,
            prod_loc=prod_loc,
            test_loc=test_loc,
            todo_macros=todo_macros,
            stub_word_hits=stub_hits,
            shipping_bins=ship_bins,
            rdeps_count=len(rdeps[name]),
        )

    bin_reach_counts = {b: len(rset) for b, rset in per_bin_reach.items()}
    bin_reach_prod_loc = {
        b: sum(crates[c].prod_loc for c in rset if c in crates)
        for b, rset in per_bin_reach.items()
    }

    return WorkspaceScan(
        total_crates=len(crates),
        total_prod_loc=sum(c.prod_loc for c in crates.values()),
        total_test_loc=sum(c.test_loc for c in crates.values()),
        shipping_crates=tuple(shipping_list),
        shipping_prod_loc=sum(crates[c].prod_loc for c in shipping_list),
        tool_crates=tuple(tool_list),
        tool_prod_loc=sum(crates[c].prod_loc for c in tool_list),
        test_support_crates=tuple(test_support_list),
        non_ship_bin_crates=tuple(non_ship_bin_list),
        orphan_lib_crates=tuple(orphan_list),
        orphan_prod_loc=sum(crates[c].prod_loc for c in orphan_list),
        todo_macro_crates=todo_map,
        bin_reach_counts=bin_reach_counts,
        bin_reach_prod_loc=bin_reach_prod_loc,
        crates=crates,
    )
