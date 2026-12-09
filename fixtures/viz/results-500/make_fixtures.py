#!/usr/bin/env python3
"""Deterministic fixture generator & verifier for VIZ.SHELL.TREE.RESULTS & VIZ.SHELL.TREE.WHY
(`fixtures/viz/results-500/`).

Generates canonical RFC 8785 LF-free JSON fixtures with zero CR bytes:
  - `results-500.json`: 500 synthetic ResultRecords covering all 6 outcomes
    (`CONFORMS`, `NONCONFORMS`, `INDETERMINATE`, `NOT_DECIDABLE`, `STALE`, `NOT_EVALUATED`),
    all 4 evaluation bases (`POINTS`, `FEATURES`, `RESULTS_ONLY`, `DIRECT_READING`),
    all 4 UEC classes (`UEC-0` strictly `expanded_u: null`, `UEC-1..3`),
    all 6 catalogued `NOT_DECIDABLE` / UEC-0 reason codes, full CONSTITUTION §5 provenance
    (directly preparing `VIZ.SHELL.TREE.WHY` AC-1), curated AC-1..AC-6 records, and
    numeric-vs-lexicographic sort traps.
  - `expected.json`: independent Python oracle summary (outcome counts, basis counts,
    UEC counts, filtered ID lists, kernel-value sort orders, curated AC IDs, SHA-256).
  - `results-500.digest`: `sha256:<64-hex>\\n` digest of `results-500.json`.

Usage:
  python3 fixtures/viz/results-500/make_fixtures.py          # write/refresh fixtures
  python3 fixtures/viz/results-500/make_fixtures.py --write  # write/refresh fixtures
  python3 fixtures/viz/results-500/make_fixtures.py --check  # verify byte-for-byte & no extra files
"""

from __future__ import annotations

import hashlib
import json
import math
import pathlib
import sys
from typing import Any

HERE = pathlib.Path(__file__).resolve().parent
SEED = 500
RECORD_COUNT = 500

ALLOWED_FILES = {
    "expected.json",
    "make_fixtures.py",
    "results-500.digest",
    "results-500.json",
}

MASK64 = (1 << 64) - 1


class SplitMix64:
    """Deterministic platform-independent 64-bit PRNG (never uses `random`)."""

    def __init__(self, seed: int) -> None:
        self.state = seed & MASK64

    def next_u64(self) -> int:
        self.state = (self.state + 0x9E3779B97F4A7C15) & MASK64
        z = self.state
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK64
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK64
        return (z ^ (z >> 31)) & MASK64

    def next_range(self, bound: int) -> int:
        return self.next_u64() % bound

    def next_uuid4(self) -> str:
        hi = self.next_u64()
        lo = self.next_u64()
        # Set RFC 4122 version 4 and variant 10xx bits.
        hi = (hi & 0xFFFFFFFFFFFF0FFF) | 0x0000000000004000
        lo = (lo & 0x3FFFFFFFFFFFFFFF) | 0x8000000000000000
        h = f"{hi:016x}{lo:016x}"
        return f"{h[0:8]}-{h[8:12]}-{h[12:16]}-{h[16:20]}-{h[20:32]}"

    def next_digest(self, tag: str) -> str:
        raw = f"{tag}:{self.next_u64():016x}:{self.next_u64():016x}".encode("ascii")
        return "sha256:" + hashlib.sha256(raw).hexdigest()


def normalize_jcs(obj: Any) -> Any:
    """Normalizes integer-valued floats and -0.0 so output matches RFC 8785 / `fid-canon`."""
    if isinstance(obj, bool) or obj is None or isinstance(obj, (int, str)):
        return obj
    if isinstance(obj, float):
        if not math.isfinite(obj):
            raise ValueError(f"non-finite float in fixture: {obj}")
        if obj == 0.0:
            return 0
        if obj.is_integer() and abs(obj) <= (1 << 53):
            return int(obj)
        return obj
    if isinstance(obj, list):
        return [normalize_jcs(v) for v in obj]
    if isinstance(obj, dict):
        return {k: normalize_jcs(v) for k, v in obj.items()}
    raise TypeError(f"unsupported JSON type: {type(obj).__name__}")


def jcs(obj: Any) -> bytes:
    """RFC 8785 LF-free canonical JSON bytes matching `fid_canon::to_canonical_bytes`."""
    norm = normalize_jcs(obj)
    return json.dumps(norm, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def fmt_dec(value: float, decimals: int) -> str:
    """Canonical KRN.NUM.FMT ASCII string: optional '-', NEVER leading '+', no grouping."""
    if abs(value) < (0.5 * (10.0 ** (-decimals))):
        value = 0.0
    s = f"{value:.{decimals}f}"
    if s.startswith("-0.") and all(ch == "0" for ch in s[3:]):
        return s[1:]
    if s == "-0":
        return "0"
    return s


def cell(value: float, formatted: str | None = None, decimals: int = 4) -> dict[str, Any]:
    val = 0.0 if value == 0.0 else float(value)
    text = formatted if formatted is not None else fmt_dec(val, decimals)
    if text.startswith("+"):
        raise ValueError(f"leading '+' forbidden by KRN.NUM.FMT: {text!r}")
    return {"formatted": text, "value": val}


def make_provenance(
    rng: SplitMix64,
    *,
    algorithm_id: str,
    algorithm_version: str = "1.0.0",
    kernel_version: str = "0.1.0-alpha.1",
    decision_rule_id: str | None = "dr:guard-band(r=1.0)@1",
    dialect: str = "ISO",
    standard: str = "ISO 14253-1",
    edition: str = "2017",
    clause: str = "5.2",
) -> dict[str, Any]:
    return {
        "algorithm_id": algorithm_id,
        "algorithm_version": algorithm_version,
        "decision_rule_id": decision_rule_id,
        "input_digests": [
            rng.next_digest(f"in0:{algorithm_id}"),
            rng.next_digest(f"in1:{algorithm_id}"),
        ],
        "journal_entry_hash": rng.next_digest(f"jrn:{algorithm_id}"),
        "kernel_version": kernel_version,
        "spec_context": {
            "clause": clause,
            "dialect": dialect,
            "edition": edition,
            "standard": standard,
        },
    }


def make_record(
    rng: SplitMix64,
    *,
    balloon: int,
    name: str,
    feature_name: str | None,
    note: str | None,
    unit: str,
    nominal: dict[str, Any] | None,
    lsl: dict[str, Any] | None,
    usl: dict[str, Any] | None,
    actual: dict[str, Any] | None,
    deviation: dict[str, Any] | None,
    expanded_u: dict[str, Any] | None,
    uec: str,
    evaluation_basis: str,
    outcome: str,
    stale: bool = False,
    stale_since_digest: str | None = None,
    reason_code: str | None = None,
    claimed: bool = False,
    provisional: bool = False,
    declared_input: bool = False,
    uncharacterized_input: bool = False,
    provenance: dict[str, Any],
) -> dict[str, Any]:
    if uec == "UEC-0" and expanded_u is not None:
        raise ValueError(f"balloon {balloon}: UEC-0 must have expanded_u=None")
    if outcome == "NOT_DECIDABLE" and not reason_code:
        raise ValueError(f"balloon {balloon}: NOT_DECIDABLE requires reason_code")
    if stale and stale_since_digest is None:
        stale_since_digest = rng.next_digest(f"stale:{balloon}")
    return {
        "actual": actual,
        "balloon": balloon,
        "characteristic_id": f"char.{balloon:03d}",
        "claimed": claimed,
        "declared_input": declared_input,
        "deviation": deviation,
        "entity_id": rng.next_uuid4(),
        "evaluation_basis": evaluation_basis,
        "expanded_u": expanded_u,
        "feature_name": feature_name,
        "lsl": lsl,
        "name": name,
        "nominal": nominal,
        "note": note,
        "outcome": outcome,
        "provenance": provenance,
        "provisional": provisional,
        "reason_code": reason_code,
        "stale": stale,
        "stale_since_digest": stale_since_digest,
        "uec": uec,
        "uncharacterized_input": uncharacterized_input,
        "unit": unit,
        "usl": usl,
    }


def build_records() -> list[dict[str, Any]]:
    rng = SplitMix64(SEED)
    records: list[dict[str, Any]] = []

    # 1. WHY AC-1 canonical CONFORMS ASME characteristic (also exercises POINTS + UEC-2).
    records.append(
        make_record(
            rng,
            balloon=1,
            name="Bore Diameter D1",
            feature_name="Cyl_Bore_01",
            note="Primary locating bore ASME Y14.5",
            unit="mm",
            nominal=cell(12.0, "12.0000"),
            lsl=cell(11.95, "11.9500"),
            usl=cell(12.05, "12.0500"),
            actual=cell(12.012, "12.0120"),
            deviation=cell(0.012, "0.0120"),
            expanded_u=cell(0.004, "0.0040"),
            uec="UEC-2",
            evaluation_basis="POINTS",
            outcome="CONFORMS",
            provenance=make_provenance(
                rng,
                algorithm_id="dim.diameter.ls@1",
                decision_rule_id="dr:guard-band(r=1.0)@1",
                dialect="ASME",
                standard="ASME Y14.5",
                edition="2018",
                clause="7.2",
            ),
        )
    )

    # 2. AC-6 exact guard-band INDETERMINATE: limits ±0.050 mm, actual 0.042 mm, U = 0.012 mm (UEC-2).
    records.append(
        make_record(
            rng,
            balloon=2,
            name="Datum A Step Offset",
            feature_name="Plane_Step_02",
            note="Guard-band straddles USL (0.042 + 0.012 > 0.050)",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(-0.05, "-0.0500"),
            usl=cell(0.05, "0.0500"),
            actual=cell(0.042, "0.0420"),
            deviation=cell(0.042, "0.0420"),
            expanded_u=cell(0.012, "0.0120"),
            uec="UEC-2",
            evaluation_basis="POINTS",
            outcome="INDETERMINATE",
            provenance=make_provenance(
                rng,
                algorithm_id="dim.distance.plane@1",
                decision_rule_id="dr:guard-band(r=1.0)@1",
                dialect="ISO",
                standard="ISO 14253-1",
                edition="2017",
                clause="5.2",
            ),
        )
    )

    # 3. AC-3 NOT_DECIDABLE with decide.rule_missing (fix reachable in 1 activation).
    records.append(
        make_record(
            rng,
            balloon=3,
            name="Position Hole Pattern H3",
            feature_name="Cyl_Hole_03",
            note="No decision rule bound yet",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(0.0, "0.0000"),
            usl=cell(0.1, "0.1000"),
            actual=cell(0.034, "0.0340"),
            deviation=cell(0.034, "0.0340"),
            expanded_u=cell(0.006, "0.0060"),
            uec="UEC-2",
            evaluation_basis="FEATURES",
            outcome="NOT_DECIDABLE",
            reason_code="decide.rule_missing",
            provenance=make_provenance(
                rng,
                algorithm_id="gdt.position.ls@1",
                decision_rule_id=None,
                dialect="ASME",
                standard="ASME Y14.5",
                edition="2018",
                clause="10.2",
            ),
        )
    )

    # 4. AC-2 / AC-4 RESULTS_ONLY evaluation basis row (claimed UEC-1).
    records.append(
        make_record(
            rng,
            balloon=4,
            name="Supplier Cert Pitch Width",
            feature_name="Slot_Cert_04",
            note="Imported certificate summary only",
            unit="mm",
            nominal=cell(25.0, "25.0000"),
            lsl=cell(24.95, "24.9500"),
            usl=cell(25.05, "25.0500"),
            actual=cell(25.008, "25.0080"),
            deviation=cell(0.008, "0.0080"),
            expanded_u=cell(0.005, "0.0050"),
            uec="UEC-1",
            evaluation_basis="RESULTS_ONLY",
            outcome="CONFORMS",
            claimed=True,
            provenance=make_provenance(
                rng,
                algorithm_id="import.cert.record@1",
                decision_rule_id="dr:simple-acceptance@1",
                dialect="ISO",
                standard="ISO 14253-1",
                edition="2017",
                clause="5.3",
            ),
        )
    )

    # 5 & 6. AC-2 / AC-4 sort-trap pair: both format to "0.01", intentionally out of order
    # (0.0104 at balloon 5 BEFORE 0.0101 at balloon 6 so ascending sort MUST swap them!).
    records.append(
        make_record(
            rng,
            balloon=5,
            name="Tie Sort High (0.0104)",
            feature_name="Plane_Pad_05",
            note="Formats to 0.01 with kernel value 0.0104",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(-0.05, "-0.0500"),
            usl=cell(0.05, "0.0500"),
            actual=cell(0.0104, "0.01"),
            deviation=cell(0.0104, "0.01"),
            expanded_u=cell(0.002, "0.0020"),
            uec="UEC-2",
            evaluation_basis="POINTS",
            outcome="CONFORMS",
            provenance=make_provenance(
                rng,
                algorithm_id="gdt.flatness.chebyshev@1",
                dialect="ISO",
                standard="ISO 1101",
                edition="2017",
                clause="8.2.2",
            ),
        )
    )
    records.append(
        make_record(
            rng,
            balloon=6,
            name="Tie Sort Low (0.0101)",
            feature_name="Plane_Pad_06",
            note="Formats to 0.01 with kernel value 0.0101",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(-0.05, "-0.0500"),
            usl=cell(0.05, "0.0500"),
            actual=cell(0.0101, "0.01"),
            deviation=cell(0.0101, "0.01"),
            expanded_u=cell(0.002, "0.0020"),
            uec="UEC-2",
            evaluation_basis="POINTS",
            outcome="CONFORMS",
            provenance=make_provenance(
                rng,
                algorithm_id="gdt.flatness.chebyshev@1",
                dialect="ISO",
                standard="ISO 1101",
                edition="2017",
                clause="8.2.2",
            ),
        )
    )

    # 7 & 8. Numeric-vs-lexicographic string traps ("9.5000" vs "10.0000" and "-10.0000" vs "-2.0000").
    records.append(
        make_record(
            rng,
            balloon=7,
            name="Lex Trap Positive Large",
            feature_name="Boss_07",
            note="10.0000 sorts after 9.5000 numerically",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(-12.0, "-12.0000"),
            usl=cell(12.0, "12.0000"),
            actual=cell(10.0, "10.0000"),
            deviation=cell(10.0, "10.0000"),
            expanded_u=cell(0.01, "0.0100"),
            uec="UEC-2",
            evaluation_basis="FEATURES",
            outcome="CONFORMS",
            provenance=make_provenance(rng, algorithm_id="dim.length.ls@1"),
        )
    )
    records.append(
        make_record(
            rng,
            balloon=8,
            name="Lex Trap Positive Small",
            feature_name="Boss_08",
            note="9.5000 sorts before 10.0000 numerically",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(-12.0, "-12.0000"),
            usl=cell(12.0, "12.0000"),
            actual=cell(9.5, "9.5000"),
            deviation=cell(9.5, "9.5000"),
            expanded_u=cell(0.01, "0.0100"),
            uec="UEC-2",
            evaluation_basis="FEATURES",
            outcome="CONFORMS",
            provenance=make_provenance(rng, algorithm_id="dim.length.ls@1"),
        )
    )
    records.append(
        make_record(
            rng,
            balloon=9,
            name="Lex Trap Negative Small",
            feature_name="Step_09",
            note="-2.0000 sorts after -10.0000 numerically",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(-12.0, "-12.0000"),
            usl=cell(12.0, "12.0000"),
            actual=cell(-2.0, "-2.0000"),
            deviation=cell(-2.0, "-2.0000"),
            expanded_u=cell(0.01, "0.0100"),
            uec="UEC-2",
            evaluation_basis="POINTS",
            outcome="CONFORMS",
            provenance=make_provenance(rng, algorithm_id="dim.length.ls@1"),
        )
    )
    records.append(
        make_record(
            rng,
            balloon=10,
            name="Lex Trap Negative Large",
            feature_name="Step_10",
            note="-10.0000 sorts before -2.0000 numerically",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(-12.0, "-12.0000"),
            usl=cell(12.0, "12.0000"),
            actual=cell(-10.0, "-10.0000"),
            deviation=cell(-10.0, "-10.0000"),
            expanded_u=cell(0.01, "0.0100"),
            uec="UEC-2",
            evaluation_basis="POINTS",
            outcome="CONFORMS",
            provenance=make_provenance(rng, algorithm_id="dim.length.ls@1"),
        )
    )

    # 11. NONCONFORMS + provisional (D-045) + exact KRN.NUM.FMT "-0.0120" / "0.0500" style rows.
    records.append(
        make_record(
            rng,
            balloon=11,
            name="Outer Bore Diameter Oversize",
            feature_name="Cyl_Outer_11",
            note="Exceeds USL by 0.0124 mm",
            unit="mm",
            nominal=cell(12.0, "12.0000"),
            lsl=cell(11.95, "11.9500"),
            usl=cell(12.05, "12.0500"),
            actual=cell(12.0624, "12.0624"),
            deviation=cell(0.0624, "0.0624"),
            expanded_u=cell(0.005, "0.0050"),
            uec="UEC-2",
            evaluation_basis="FEATURES",
            outcome="NONCONFORMS",
            provisional=True,
            provenance=make_provenance(
                rng,
                algorithm_id="dim.diameter.ls@1",
                dialect="ASME",
                standard="ASME Y14.5",
                edition="2018",
                clause="5.5",
            ),
        )
    )

    # 12. KRN.NUM.FMT canonical "-0.0120" deviation example.
    records.append(
        make_record(
            rng,
            balloon=12,
            name="Datum Flange Runout",
            feature_name="Cyl_Flange_12",
            note="Canonical negative deviation -0.0120 mm",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(-0.05, "-0.0500"),
            usl=cell(0.05, "0.0500"),
            actual=cell(-0.012, "-0.0120"),
            deviation=cell(-0.012, "-0.0120"),
            expanded_u=cell(0.003, "0.0030"),
            uec="UEC-2",
            evaluation_basis="POINTS",
            outcome="CONFORMS",
            provenance=make_provenance(rng, algorithm_id="gdt.runout.ls@1"),
        )
    )

    # 13. NOT_DECIDABLE with unc.u_missing (UEC-0, strictly expanded_u=None).
    records.append(
        make_record(
            rng,
            balloon=13,
            name="Counterbore Depth U-Missing",
            feature_name="Plane_Cbore_13",
            note="Uncertainty not evaluated (UEC-0)",
            unit="mm",
            nominal=cell(5.0, "5.0000"),
            lsl=cell(4.95, "4.9500"),
            usl=cell(5.05, "5.0500"),
            actual=cell(5.004, "5.0040"),
            deviation=cell(0.004, "0.0040"),
            expanded_u=None,
            uec="UEC-0",
            evaluation_basis="POINTS",
            outcome="NOT_DECIDABLE",
            reason_code="unc.u_missing",
            provenance=make_provenance(
                rng,
                algorithm_id="dim.depth.ls@1",
                decision_rule_id="dr:guard-band(r=1.0)@1",
            ),
        )
    )

    # 14. NOT_DECIDABLE with decide.pdf_unavailable.
    records.append(
        make_record(
            rng,
            balloon=14,
            name="Profile Surface PDF Unavailable",
            feature_name="Surf_Freeform_14",
            note="Conformance probability rule requires PDF",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(-0.05, "-0.0500"),
            usl=cell(0.05, "0.0500"),
            actual=cell(0.018, "0.0180"),
            deviation=cell(0.018, "0.0180"),
            expanded_u=cell(0.007, "0.0070"),
            uec="UEC-2",
            evaluation_basis="POINTS",
            outcome="NOT_DECIDABLE",
            reason_code="decide.pdf_unavailable",
            provenance=make_provenance(
                rng,
                algorithm_id="gdt.profile.surface@1",
                decision_rule_id="dr:conformance-prob(p=0.95)@1",
            ),
        )
    )

    # 15. NOT_DECIDABLE with decide.label_only (DIRECT_READING + claimed).
    records.append(
        make_record(
            rng,
            balloon=15,
            name="Manual Micrometer Reading",
            feature_name="Boss_Manual_15",
            note="Transcribed direct reading; label-only rule",
            unit="mm",
            nominal=cell(18.0, "18.0000"),
            lsl=cell(17.98, "17.9800"),
            usl=cell(18.02, "18.0200"),
            actual=cell(18.005, "18.0050"),
            deviation=cell(0.005, "0.0050"),
            expanded_u=cell(0.004, "0.0040"),
            uec="UEC-1",
            evaluation_basis="DIRECT_READING",
            outcome="NOT_DECIDABLE",
            reason_code="decide.label_only",
            claimed=True,
            provenance=make_provenance(
                rng,
                algorithm_id="direct.reading.manual@1",
                decision_rule_id="dr:label-only@1",
            ),
        )
    )

    # 16. NOT_DECIDABLE with gdt.no_rule_bound (provisional GD&T).
    records.append(
        make_record(
            rng,
            balloon=16,
            name="Perpendicularity Wall W16",
            feature_name="Plane_Wall_16",
            note="GD&T callout missing decision rule binding",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(0.0, "0.0000"),
            usl=cell(0.05, "0.0500"),
            actual=cell(0.019, "0.0190"),
            deviation=cell(0.019, "0.0190"),
            expanded_u=cell(0.004, "0.0040"),
            uec="UEC-2",
            evaluation_basis="POINTS",
            outcome="NOT_DECIDABLE",
            reason_code="gdt.no_rule_bound",
            provisional=True,
            provenance=make_provenance(
                rng,
                algorithm_id="gdt.perpendicularity.ls@1",
                decision_rule_id=None,
                dialect="ISO",
                standard="ISO 1101",
                edition="2017",
                clause="17.13",
            ),
        )
    )

    # 17. NOT_DECIDABLE with gdt.unc_no_decision (UEC-0, expanded_u=None, provisional).
    records.append(
        make_record(
            rng,
            balloon=17,
            name="Cylindricity Spindle S17",
            feature_name="Cyl_Spindle_17",
            note="GD&T uncertainty required before decision",
            unit="mm",
            nominal=cell(0.0, "0.0000"),
            lsl=cell(0.0, "0.0000"),
            usl=cell(0.025, "0.0250"),
            actual=cell(0.009, "0.0090"),
            deviation=cell(0.009, "0.0090"),
            expanded_u=None,
            uec="UEC-0",
            evaluation_basis="POINTS",
            outcome="NOT_DECIDABLE",
            reason_code="gdt.unc_no_decision",
            provisional=True,
            provenance=make_provenance(
                rng,
                algorithm_id="gdt.cylindricity.mz@1",
                decision_rule_id="dr:guard-band(r=1.0)@1",
                dialect="ISO",
                standard="ISO 1101",
                edition="2017",
                clause="17.4",
            ),
        )
    )

    # 18. STALE masking prior CONFORMS outcome (must NEVER leak CONFORMS in UI/counts/sparkbar!).
    records.append(
        make_record(
            rng,
            balloon=18,
            name="Stale Datum Offset (Prior Conforms)",
            feature_name="Plane_Base_18",
            note="Upstream alignment changed; recomputation required",
            unit="mm",
            nominal=cell(10.0, "10.0000"),
            lsl=cell(9.95, "9.9500"),
            usl=cell(10.05, "10.0500"),
            actual=cell(10.002, "10.0020"),
            deviation=cell(0.002, "0.0020"),
            expanded_u=cell(0.003, "0.0030"),
            uec="UEC-2",
            evaluation_basis="POINTS",
            outcome="CONFORMS",
            stale=True,
            provenance=make_provenance(rng, algorithm_id="dim.distance.plane@1"),
        )
    )

    # 19. STALE masking prior NONCONFORMS outcome + claimed + declared_input (evidence preserved!).
    records.append(
        make_record(
            rng,
            balloon=19,
            name="Stale Bore Dia (Prior Nonconforms)",
            feature_name="Cyl_Bore_19",
            note="Stale claimed result awaiting recomputation",
            unit="mm",
            nominal=cell(15.0, "15.0000"),
            lsl=cell(14.98, "14.9800"),
            usl=cell(15.02, "15.0200"),
            actual=cell(15.035, "15.0350"),
            deviation=cell(0.035, "0.0350"),
            expanded_u=cell(0.005, "0.0050"),
            uec="UEC-1",
            evaluation_basis="FEATURES",
            outcome="NONCONFORMS",
            stale=True,
            claimed=True,
            declared_input=True,
            provenance=make_provenance(rng, algorithm_id="dim.diameter.ls@1"),
        )
    )

    # 20. NOT_EVALUATED (UEC-0, no measured values yet).
    records.append(
        make_record(
            rng,
            balloon=20,
            name="Unmeasured Back Chamfer",
            feature_name="Cone_Chamfer_20",
            note="Feature not yet measured",
            unit="deg",
            nominal=cell(45.0, "45.0000"),
            lsl=cell(44.5, "44.5000"),
            usl=cell(45.5, "45.5000"),
            actual=None,
            deviation=None,
            expanded_u=None,
            uec="UEC-0",
            evaluation_basis="POINTS",
            outcome="NOT_EVALUATED",
            reason_code="unc.instrument_missing",
            provenance=make_provenance(rng, algorithm_id="dim.angle.cone@1"),
        )
    )

    # 21. UEC-3 validated ISO 15530-3 CONFORMS + uncharacterized_input = False.
    records.append(
        make_record(
            rng,
            balloon=21,
            name="Master Ring Gage Diameter",
            feature_name="Cyl_Master_21",
            note="Calibrated substitution ISO 15530-3",
            unit="mm",
            nominal=cell(50.0, "50.0000"),
            lsl=cell(49.99, "49.9900"),
            usl=cell(50.01, "50.0100"),
            actual=cell(50.0012, "50.0012"),
            deviation=cell(0.0012, "0.0012"),
            expanded_u=cell(0.0015, "0.0015"),
            uec="UEC-3",
            evaluation_basis="POINTS",
            outcome="CONFORMS",
            provenance=make_provenance(
                rng,
                algorithm_id="dim.diameter.substitution@1",
                dialect="ISO",
                standard="ISO 15530-3",
                edition="2011",
                clause="7.1",
            ),
        )
    )

    # 22. UEC-1 declared_input + uncharacterized_input CONFORMS (must get claimed styling!).
    records.append(
        make_record(
            rng,
            balloon=22,
            name="Bracket Slot Width (Declared Input)",
            feature_name="Slot_Bracket_22",
            note="Uses uncharacterized probe qualification",
            unit="mm",
            nominal=cell(8.0, "8.0000"),
            lsl=cell(7.95, "7.9500"),
            usl=cell(8.05, "8.0500"),
            actual=cell(8.006, "8.0060"),
            deviation=cell(0.006, "0.0060"),
            expanded_u=cell(0.008, "0.0080"),
            uec="UEC-1",
            evaluation_basis="FEATURES",
            outcome="CONFORMS",
            claimed=False,
            declared_input=True,
            uncharacterized_input=True,
            provenance=make_provenance(rng, algorithm_id="dim.width.slot@1"),
        )
    )

    # 23..500: Deterministic synthetic population via SplitMix64(500).
    bases = ["POINTS", "FEATURES", "RESULTS_ONLY", "DIRECT_READING"]
    not_decidable_reasons = [
        "decide.rule_missing",
        "unc.u_missing",
        "decide.pdf_unavailable",
        "decide.label_only",
        "gdt.no_rule_bound",
        "gdt.unc_no_decision",
    ]
    kind_specs = [
        ("Bore Dia", "Cyl_Bore", "dim.diameter.ls@1", "mm", 12.0, 0.050),
        ("Flatness", "Plane_Face", "gdt.flatness.chebyshev@1", "mm", 0.0, 0.040),
        ("Position", "Cyl_Hole", "gdt.position.ls@1", "mm", 0.0, 0.100),
        ("Step Height", "Plane_Step", "dim.distance.plane@1", "mm", 20.0, 0.080),
        ("Cone Angle", "Cone_Seat", "dim.angle.cone@1", "deg", 60.0, 0.250),
        ("Slot Width", "Slot_Key", "dim.width.slot@1", "mm", 6.0, 0.030),
    ]

    for balloon in range(23, RECORD_COUNT + 1):
        kind_name, feat_prefix, algo_id, unit, nom_val, tol_half = kind_specs[balloon % len(kind_specs)]
        basis = bases[(balloon + rng.next_range(4)) % len(bases)]
        is_asme = (balloon % 2) == 0
        dialect = "ASME" if is_asme else "ISO"
        standard = "ASME Y14.5" if is_asme else "ISO 14253-1"
        edition = "2018" if is_asme else "2017"
        clause = "7.2" if is_asme else "5.2"
        provisional = algo_id.startswith("gdt.") and ((balloon % 3) == 0)

        bucket = rng.next_range(100)
        lsl_val = 0.0 if nom_val == 0.0 and algo_id.startswith("gdt.") else round(nom_val - tol_half, 6)
        usl_val = round(nom_val + tol_half, 6)

        stale = False
        reason_code: str | None = None
        decision_rule_id: str | None = "dr:guard-band(r=1.0)@1"
        claimed = basis in ("RESULTS_ONLY", "DIRECT_READING")
        declared_input = False
        uncharacterized_input = False

        if bucket < 46:
            # CONFORMS
            uec = "UEC-1" if claimed else ("UEC-3" if (balloon % 11) == 0 else "UEC-2")
            u_val = round(tol_half * (0.06 + 0.08 * (rng.next_range(100) / 100.0)), 4)
            u_val = max(u_val, 0.0010)
            span_safe = max((usl_val - lsl_val) * 0.5 - u_val - 0.002, 0.001)
            mid = 0.5 * (lsl_val + usl_val)
            frac = (rng.next_range(2001) - 1000) / 1000.0
            actual_val = round(mid + frac * span_safe * 0.8, 4)
            dev_val = round(actual_val - nom_val, 4)
            outcome = "CONFORMS"
            expanded_u_cell = cell(u_val)
            actual_cell = cell(actual_val)
            dev_cell = cell(dev_val)
        elif bucket < 66:
            # NONCONFORMS
            uec = "UEC-1" if claimed else "UEC-2"
            u_val = round(max(tol_half * 0.08, 0.0015), 4)
            over = round(u_val + 0.004 + (rng.next_range(400) / 10000.0), 4)
            high_side = (rng.next_range(2) == 0) or (lsl_val == 0.0 and algo_id.startswith("gdt."))
            actual_val = round(usl_val + over if high_side else lsl_val - over, 4)
            dev_val = round(actual_val - nom_val, 4)
            outcome = "NONCONFORMS"
            expanded_u_cell = cell(u_val)
            actual_cell = cell(actual_val)
            dev_cell = cell(dev_val)
        elif bucket < 78:
            # INDETERMINATE (guard-band straddling)
            uec = "UEC-1" if claimed else "UEC-2"
            u_val = round(max(tol_half * 0.22, 0.0040), 4)
            inset = round(u_val * (0.25 + 0.45 * (rng.next_range(100) / 100.0)), 4)
            actual_val = round(usl_val - inset, 4)
            dev_val = round(actual_val - nom_val, 4)
            outcome = "INDETERMINATE"
            expanded_u_cell = cell(u_val)
            actual_cell = cell(actual_val)
            dev_cell = cell(dev_val)
        elif bucket < 88:
            # NOT_DECIDABLE across all 6 catalogued reasons
            reason_code = not_decidable_reasons[rng.next_range(len(not_decidable_reasons))]
            outcome = "NOT_DECIDABLE"
            if reason_code in ("unc.u_missing", "gdt.unc_no_decision"):
                uec = "UEC-0"
                expanded_u_cell = None
                claimed = False
            elif reason_code == "decide.label_only":
                uec = "UEC-1"
                claimed = True
                decision_rule_id = "dr:label-only@1"
                expanded_u_cell = cell(round(max(tol_half * 0.1, 0.002), 4))
            else:
                uec = "UEC-1" if claimed else "UEC-2"
                if reason_code in ("decide.rule_missing", "gdt.no_rule_bound"):
                    decision_rule_id = None
                elif reason_code == "decide.pdf_unavailable":
                    decision_rule_id = "dr:conformance-prob(p=0.95)@1"
                expanded_u_cell = cell(round(max(tol_half * 0.1, 0.002), 4))
            actual_val = round(nom_val + tol_half * 0.3, 4)
            dev_val = round(actual_val - nom_val, 4)
            actual_cell = cell(actual_val)
            dev_cell = cell(dev_val)
        elif bucket < 94:
            # STALE (masks a prior CONFORMS or NONCONFORMS outcome)
            stale = True
            uec = "UEC-1" if claimed else "UEC-2"
            u_val = round(max(tol_half * 0.1, 0.002), 4)
            prior_nonconforms = (balloon % 2) == 0
            outcome = "NONCONFORMS" if prior_nonconforms else "CONFORMS"
            actual_val = round(usl_val + 0.02 if prior_nonconforms else nom_val + 0.003, 4)
            dev_val = round(actual_val - nom_val, 4)
            expanded_u_cell = cell(u_val)
            actual_cell = cell(actual_val)
            dev_cell = cell(dev_val)
        else:
            # NOT_EVALUATED (UEC-0, no actual/deviation/U)
            uec = "UEC-0"
            claimed = False
            outcome = "NOT_EVALUATED"
            reason_code = "unc.model_missing" if (balloon % 2) == 0 else None
            expanded_u_cell = None
            actual_cell = None
            dev_cell = None

        if uec == "UEC-1" and not claimed and (balloon % 5) == 0:
            declared_input = True
        if uec == "UEC-1" and (balloon % 7) == 0:
            uncharacterized_input = True

        records.append(
            make_record(
                rng,
                balloon=balloon,
                name=f"{kind_name} #{balloon:03d}",
                feature_name=f"{feat_prefix}_{balloon:03d}",
                note=f"Synthetic {dialect} inspection feature {balloon:03d}",
                unit=unit,
                nominal=cell(nom_val),
                lsl=cell(lsl_val),
                usl=cell(usl_val),
                actual=actual_cell,
                deviation=dev_cell,
                expanded_u=expanded_u_cell,
                uec=uec,
                evaluation_basis=basis,
                outcome=outcome,
                stale=stale,
                reason_code=reason_code,
                claimed=claimed,
                provisional=provisional,
                declared_input=declared_input,
                uncharacterized_input=uncharacterized_input,
                provenance=make_provenance(
                    rng,
                    algorithm_id=algo_id,
                    decision_rule_id=decision_rule_id,
                    dialect=dialect,
                    standard=standard,
                    edition=edition,
                    clause=clause,
                ),
            )
        )

    assert len(records) == RECORD_COUNT
    return records


def effective_outcome(rec: dict[str, Any]) -> str:
    return "STALE" if rec["stale"] else str(rec["outcome"])


def sort_ids_by_numeric(records: list[dict[str, Any]], field: str, descending: bool) -> list[str]:
    present: list[tuple[float, int, str]] = []
    missing: list[tuple[int, str]] = []
    for rec in records:
        c = rec[field]
        if c is None:
            missing.append((rec["balloon"], rec["characteristic_id"]))
        else:
            val = float(c["value"])
            if val == 0.0:
                val = 0.0
            present.append((val, rec["balloon"], rec["characteristic_id"]))
    if descending:
        present.sort(key=lambda t: (-t[0], t[1], t[2]))
    else:
        present.sort(key=lambda t: (t[0], t[1], t[2]))
    missing.sort()
    return [t[2] for t in present] + [t[1] for t in missing]


def build_payloads() -> tuple[bytes, bytes, bytes]:
    records = build_records()
    results_doc = {
        "format": "fid.viz.results.fixture",
        "records": records,
        "seed": SEED,
        "version": 1,
    }
    results_bytes = jcs(results_doc)
    results_sha256 = "sha256:" + hashlib.sha256(results_bytes).hexdigest()

    outcomes = ["CONFORMS", "NONCONFORMS", "INDETERMINATE", "NOT_DECIDABLE", "STALE", "NOT_EVALUATED"]
    bases = ["POINTS", "FEATURES", "RESULTS_ONLY", "DIRECT_READING"]
    uecs = ["UEC-0", "UEC-1", "UEC-2", "UEC-3"]

    counts = {o.lower(): 0 for o in outcomes}
    basis_counts = {b: 0 for b in bases}
    uec_counts = {u: 0 for u in uecs}
    by_outcome: dict[str, list[str]] = {o: [] for o in outcomes}
    results_only_ids: list[str] = []

    for rec in records:
        eff = effective_outcome(rec)
        counts[eff.lower()] += 1
        by_outcome[eff].append(rec["characteristic_id"])
        basis_counts[rec["evaluation_basis"]] += 1
        uec_counts[rec["uec"]] += 1
        if rec["evaluation_basis"] == "RESULTS_ONLY":
            results_only_ids.append(rec["characteristic_id"])

    # Sanity-check non-zero coverage of every outcome, basis, and UEC class.
    for k, v in counts.items():
        if v == 0:
            raise AssertionError(f"outcome {k} has 0 records")
    for k, v in basis_counts.items():
        if v == 0:
            raise AssertionError(f"basis {k} has 0 records")
    for k, v in uec_counts.items():
        if v == 0:
            raise AssertionError(f"uec {k} has 0 records")

    expected_doc = {
        "ac2_tie_pair_ids": ["char.006", "char.005"],
        "ac3_rule_missing_id": "char.003",
        "ac4_results_only_id": "char.004",
        "ac6_guard_band_id": "char.002",
        "basis_counts": basis_counts,
        "counts": counts,
        "format": "fid.viz.results.expected",
        "indeterminate_ids": by_outcome["INDETERMINATE"],
        "nonconforms_ids": by_outcome["NONCONFORMS"],
        "not_decidable_ids": by_outcome["NOT_DECIDABLE"],
        "not_evaluated_ids": by_outcome["NOT_EVALUATED"],
        "records_sha256": results_sha256,
        "results_only_ids": results_only_ids,
        "sort_actual_asc_ids": sort_ids_by_numeric(records, "actual", False),
        "sort_deviation_asc_ids": sort_ids_by_numeric(records, "deviation", False),
        "sort_deviation_desc_ids": sort_ids_by_numeric(records, "deviation", True),
        "stale_ids": by_outcome["STALE"],
        "total": len(records),
        "uec_counts": uec_counts,
        "version": 1,
        "why_ac1_conforms_asme_id": "char.001",
    }
    expected_bytes = jcs(expected_doc)
    digest_bytes = (results_sha256 + "\n").encode("ascii")
    return results_bytes, expected_bytes, digest_bytes


def main(argv: list[str]) -> int:
    mode = "--write"
    if len(argv) == 2 and argv[1] in ("--check", "--write"):
        mode = argv[1]
    elif len(argv) > 1:
        sys.stderr.write("usage: make_fixtures.py [--check | --write]\n")
        return 2

    results_bytes, expected_bytes, digest_bytes = build_payloads()
    targets: dict[str, bytes] = {
        "expected.json": expected_bytes,
        "results-500.digest": digest_bytes,
        "results-500.json": results_bytes,
    }

    for name, data in targets.items():
        if b"\r" in data:
            sys.stderr.write(f"error: CR byte in generated payload {name}\n")
            return 1

    if mode == "--check":
        errors: list[str] = []
        for entry in sorted(HERE.iterdir()):
            if entry.name.startswith(".") or entry.name == "__pycache__":
                continue
            if entry.name not in ALLOWED_FILES:
                errors.append(f"EXTRA: unexpected file {entry.relative_to(HERE)}")
        for name, expected in sorted(targets.items()):
            path = HERE / name
            if not path.is_file():
                errors.append(f"MISSING: {path}")
                continue
            actual = path.read_bytes()
            if actual != expected:
                errors.append(f"MISMATCH: {path} (actual={len(actual)} B, expected={len(expected)} B)")
        if errors:
            for e in errors:
                sys.stderr.write(f"error: {e}\n")
            return 1
        return 0

    HERE.mkdir(parents=True, exist_ok=True)
    for name, data in sorted(targets.items()):
        (HERE / name).write_bytes(data)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
