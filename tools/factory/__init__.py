"""Metrology Maven modular anti-hallucination factory (stdlib-only, deterministic).

Provides:
- Human-owned charter loading (`charter.py`)
- Deterministic Cargo reachability & LOC auditing (`reachability.py`)
- Executable seed-to-binary reality coverage (`seeds_reality.py`)
- Recursive git-hash-cached Reality Ledger & oracle integrity (`ledger.py`)
- Machine-executed proof receipts (`receipts.py`)
- Fail-closed CI anti-drift gates (`gates.py`)
- 1-page TRUTH.md executive dashboard rendering (`report.py`)
"""

from __future__ import annotations

DEPTH_GRADES: tuple[str, ...] = ("L0", "L1", "L2", "L3", "L4", "L5")
DEPTH_RANK: dict[str, int] = {g: i for i, g in enumerate(DEPTH_GRADES)}

__all__ = ["DEPTH_GRADES", "DEPTH_RANK"]
