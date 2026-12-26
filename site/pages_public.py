"""Wave 13 zero-JS public architecture, interoperability, trust, MCP & glossary pages.

All five pages run strictly under `script-src 'none'` and `style-src 'self'` with zero
inline scripts/styles, zero third-party loads, and live repository metadata extracted from
`layers.toml`, workspace `Cargo.toml` manifests, and `spec/**/NODE.md`.
"""

from __future__ import annotations

import re
from collections import Counter, defaultdict
from pathlib import Path

LAYER_ROLES = {
    "num": "Zero-dependency deterministic KNP-1 math primitives and shared identifiers (`fid-num`, `fid-types`).",
    "kernel": "Pure-Rust CPU-only f64 fitting, alignment, scan, statistics, conic/NLLS solver (`fid-clarabel`) and uncertainty kernels.",
    "model": "Canonical RFC 8785 JSON, GD&T Dialect Mapping Tables (`fid-gps`), GPU display policy (`fid-gpu-policy`), project/store models, DSSE signing, hash chains and standalone verifier (`fid-verify`).",
    "engine": "Command bus (`fid-bus`), deterministic replay engine, jobs, egress policy, HAL runtime (`fid-hal-runtime`) and command handlers.",
    "services": "QIF/STEP/IGES/Mesh/E57/DMIS I/O, PDF/AS9102 reporting, MCP surface projection (`fid-mcp`), reference suites and qualification.",
    "viewer": "3D rendering (`fid-render`), overlays, picking, and toolkit-neutral desktop shell crates (`fid-shell`, plus throwaway `fid-spike-gpui` gate spike).",
    "app": "Shipped CLI (`fid-cli`, `fid-compose`), vertical slice (`fid-slice`) and browser kernel package (`fid-kernel-wasm`).",
    "tool": "Repository CI gates, North Star benchmark harness (`fid-northstar`), site builder QA (`fid-outreach`), WASM runner (`fid-guide-wasm`) and xtasks.",
    "test-support": "Dev-dependency-only crash-recovery and fault-injection harnesses (exempt from layer ordering; never linked by shipped runtime dependencies).",
}

GLOSSARY_TERMS = [
    {
        "id": "abbott-firestone",
        "term": "Abbott-Firestone Bearing Area Curve (BAC)",
        "category": "Surface Texture",
        "definition": "Cumulative material ratio curve Rmr(c) from highest peak (0% material) to deepest valley (100% material) across a filtered roughness profile, revealing load-bearing plateau vs. oil-retaining valley depth.",
        "standard_ref": "ISO 21920-2:2021",
        "workbench_tab": "surface",
        "guide_slug": None,
    },
    {
        "id": "actual-mating-envelope",
        "term": "Actual Mating Envelope (AME)",
        "category": "GD&T",
        "definition": "Smallest ideal external counterpart (minimum circumscribed cylinder/parallel planes) or largest internal counterpart (maximum inscribed cylinder) that contacts a feature of size without penetrating material.",
        "standard_ref": "ASME Y14.5-2018",
        "workbench_tab": "dmt",
        "guide_slug": "fits",
    },
    {
        "id": "bonus-tolerance",
        "term": "Bonus Tolerance (MMC / LMC)",
        "category": "GD&T",
        "definition": "Additional geometric tolerance gained when a feature of size departs from its Maximum Material Condition (MMC) or Least Material Condition (LMC) toward the opposite size limit.",
        "standard_ref": "ASME Y14.5-2018; ISO 2692:2021",
        "workbench_tab": "fcf",
        "guide_slug": "gdt",
    },
    {
        "id": "chebyshev-min-zone",
        "term": "Chebyshev / Minimum-Zone (MZ) Fit",
        "category": "Fitting",
        "definition": "Feature association minimizing the peak-to-valley radial or orthogonal envelope width enclosing all measured points, matching the form definition for straightness, flatness, roundness, and cylindricity.",
        "standard_ref": "ISO 12181-1:2011; ISO 12781-1:2011",
        "workbench_tab": "form",
        "guide_slug": "fits",
    },
    {
        "id": "conformance-decision-rule",
        "term": "Conformance Decision Rule",
        "category": "Uncertainty & Risk",
        "definition": "Explicit rule combining a measured value, its expanded uncertainty U, and specification limits [LSL, USL]—such as guard-banded acceptance or false-accept PFA risk cap—to emit CONFORMS, NONCONFORMS, INDETERMINATE, or NOT_DECIDABLE.",
        "standard_ref": "ISO 14253-1:2017; JCGM 106:2012",
        "workbench_tab": "risk",
        "guide_slug": "decisions",
    },
    {
        "id": "determinism-classes",
        "term": "Determinism Classes (D0 / D1 / D2 / D3 / N)",
        "category": "Provenance",
        "definition": "Five-level CONSTITUTION §4 classification: D0 (portable bit-exact), D1 (per-platform bit-exact, with REP-1 equivalence across platforms), D2 (seeded), D3 (tolerance-convergent), and N (observed / NOT_REPLAYABLE).",
        "standard_ref": "CONSTITUTION §4; REP-1",
        "workbench_tab": "replay",
        "guide_slug": "numerics-replay",
    },
    {
        "id": "datum-reference-frame",
        "term": "Datum Reference Frame (DRF)",
        "category": "Alignment & GD&T",
        "definition": "Three-axis coordinate system established from ordered primary, secondary, and tertiary datum feature simulators (for example 3-2-1 plane-line-point) locking up to six rigid-body degrees of freedom.",
        "standard_ref": "ISO 5459:2011; ASME Y14.5-2018",
        "workbench_tab": "align",
        "guide_slug": "alignment",
    },
    {
        "id": "dialect-mapping-table",
        "term": "Dialect Mapping Table (DMT)",
        "category": "GD&T",
        "definition": "Explicit, digest-hashed lookup table resolving standard-dependent default behavior (ASME Y14.5 envelope principle vs. ISO 8015 independency principle) so geometric interpretations stay auditable.",
        "standard_ref": "ASME Y14.5-2018; ISO 8015:2011",
        "workbench_tab": "dmt",
        "guide_slug": "gdt",
    },
    {
        "id": "dsse-envelope",
        "term": "DSSE v1.0 Signed Envelope",
        "category": "Cryptographic Trust",
        "definition": "Dead Simple Signing Envelope binding a typed payload to Pre-Authentication Encoding (PAE) bytes signed with Ed25519 or low-S canonical ECDSA P-256 for offline provenance checks.",
        "standard_ref": "in-toto DSSE v1.0; RFC 8032; FIPS 186-5",
        "workbench_tab": "dsse",
        "guide_slug": "trust-provenance",
    },
    {
        "id": "feature-control-frame",
        "term": "Feature Control Frame (FCF)",
        "category": "GD&T",
        "definition": "Compartmentalized engineering drawing callout specifying geometric symbol, tolerance zone shape and width, material modifier (MMC/LMC/RFS), and ordered datum references.",
        "standard_ref": "ASME Y14.5-2018; ISO 1101:2017",
        "workbench_tab": "fcf",
        "guide_slug": "gdt",
    },
    {
        "id": "gage-rr-msa",
        "term": "Gage R&R (Repeatability, Reproducibility & ndc)",
        "category": "MSA & Statistics",
        "definition": "Measurement Systems Analysis decomposing observed spread via Two-Way ANOVA or X-bar/R into equipment variation (EV), appraiser variation (AV), interaction, and part-to-part variation (PV) alongside distinct categories (ndc).",
        "standard_ref": "AIAG MSA 4th Ed.; VDA 5",
        "workbench_tab": "msa",
        "guide_slug": "spc-msa",
    },
    {
        "id": "guard-band",
        "term": "Guard Band (ISO 14253-1)",
        "category": "Uncertainty & Risk",
        "definition": "Safety inset subtracted from specification limits (typically w = r * U) to shrink the acceptance zone and bound consumer false-acceptance risk when measurement uncertainty is non-zero.",
        "standard_ref": "ISO 14253-1:2017; JCGM 106:2012",
        "workbench_tab": "risk",
        "guide_slug": "decisions",
    },
    {
        "id": "gum-lpu",
        "term": "GUM Law of Propagation of Uncertainty (LPU)",
        "category": "Uncertainty & Risk",
        "definition": "First-order Taylor propagation combining input standard uncertainties and covariances via sensitivity coefficients (partial derivatives) and Welch-Satterthwaite effective degrees of freedom.",
        "standard_ref": "JCGM 100:2008 (GUM)",
        "workbench_tab": "unc",
        "guide_slug": "uncertainty",
    },
    {
        "id": "hash-chained-journal",
        "term": "Hash-Chained Semantic Journal",
        "category": "Cryptographic Trust",
        "definition": "Append-only JSONL sequence of metrology commands and results where each entry hashes the canonical RFC 8785 bytes of its payload and predecessor digest so any modification, deletion, or reorder breaks verification.",
        "standard_ref": "RFC 8785; 21 CFR Part 11",
        "workbench_tab": "chain",
        "guide_slug": "trust-provenance",
    },
    {
        "id": "ipp-dme",
        "term": "I++ DME & Vendor-Neutral HAL",
        "category": "Hardware & Scanning",
        "definition": "Standard command protocol for coordinate measuring machine controllers (planned P2 client) abstracted behind Metrology Maven's typed HAL IDL (SI units, kinematic FrameGraph, explicit health-state FSM in `fid-hal-idl`).",
        "standard_ref": "I++ DME; ISO 10360-2",
        "workbench_tab": "hal",
        "guide_slug": None,
    },
    {
        "id": "icp-se3",
        "term": "ICP (SE(3) Point-to-Plane Registration)",
        "category": "Alignment & 3D Scan",
        "definition": "Iterative Closest Point algorithm aligning a 3D optical scan to nominal CAD faces by linearizing rigid rotation and translation against local surface normals without scaling part geometry.",
        "standard_ref": "ISO 10360-8:2013",
        "workbench_tab": "scan",
        "guide_slug": "alignment",
    },
    {
        "id": "iso-16610-gaussian",
        "term": "ISO 16610-21 Gaussian L-Filter",
        "category": "Surface Texture",
        "definition": "Linear profile filter with weighting constant alpha = sqrt(ln 2 / pi) and cutoff wavelength lc separating long-wavelength waviness W(x) from short-wavelength roughness R(x) while preserving exact additive decomposition.",
        "standard_ref": "ISO 16610-21:2011; ISO 21920-2:2021",
        "workbench_tab": "surface",
        "guide_slug": None,
    },
    {
        "id": "knp1-profile",
        "term": "KNP-1 Numeric Profile",
        "category": "Provenance",
        "definition": "Strict deterministic computing profile requiring pure-Rust IEEE-754 f64 on CPU, no FMA contraction, no runtime SIMD dispatch, fixed reduction order, total-order min/max, deterministic counter-based RNG, BTreeMap-only iteration, and `fid-num` transcendentals.",
        "standard_ref": "IEEE 754-2019; CONSTITUTION §4",
        "workbench_tab": "units",
        "guide_slug": "numerics-replay",
    },
    {
        "id": "least-squares-fit",
        "term": "Least-Squares (Gaussian) Fit",
        "category": "Fitting",
        "definition": "Feature association minimizing the sum of squared orthogonal residuals between measured points and an ideal primitive (plane, line, circle, sphere, cylinder, cone, torus).",
        "standard_ref": "ISO 17450-1:2011",
        "workbench_tab": "primitives",
        "guide_slug": "fits",
    },
    {
        "id": "material-modifiers",
        "term": "MMC / LMC / RFS Material Condition Modifiers",
        "category": "GD&T",
        "definition": "Modifiers governing whether geometric tolerance stays constant regardless of feature size (RFS) or grows with departure from Maximum Material Condition (MMC) or Least Material Condition (LMC).",
        "standard_ref": "ASME Y14.5-2018; ISO 2692:2021",
        "workbench_tab": "fcf",
        "guide_slug": "gdt",
    },
    {
        "id": "mcc-mic-cylinder",
        "term": "Minimum Circumscribed & Maximum Inscribed Cylinder",
        "category": "Fitting",
        "definition": "One-sided mating envelopes representing the smallest sleeve fitting over an external shaft (MCC) and the largest pin fitting inside an internal bore (MIC).",
        "standard_ref": "ISO 12180-1:2011; ASME Y14.5-2018",
        "workbench_tab": "form",
        "guide_slug": "fits",
    },
    {
        "id": "monte-carlo-philox",
        "term": "Monte Carlo Method (MCM / Philox4x32-10)",
        "category": "Uncertainty & Risk",
        "definition": "Propagation of full input probability distributions through nonlinear measurement models via deterministic counter-based Philox sampling to check GUM LPU accuracy and compute JCGM 101 coverage intervals.",
        "standard_ref": "JCGM 101:2008 (GUM Supplement 1)",
        "workbench_tab": "unc",
        "guide_slug": "uncertainty",
    },
    {
        "id": "mpe-iso10360",
        "term": "Maximum Permissible Error (ISO 10360-2 E0,MPE)",
        "category": "Calibration & CMM",
        "definition": "Length-dependent acceptance envelope A + L/K verified across 7 spatial orientations x 5 calibrated lengths (35 measurements) during CMM acceptance and periodic re-verification.",
        "standard_ref": "ISO 10360-2:2009",
        "workbench_tab": "cmm10360",
        "guide_slug": None,
    },
    {
        "id": "nelson-rules",
        "term": "Nelson & Western Electric Control Rules",
        "category": "MSA & Statistics",
        "definition": "Non-random pattern detectors on Shewhart control charts catching single out-of-control points, mean shifts, monotonic trends, and alternating oscillation before scrap occurs.",
        "standard_ref": "ISO 7870-2:2023",
        "workbench_tab": "form",
        "guide_slug": "spc-msa",
    },
    {
        "id": "nonnormal-capability",
        "term": "Non-Normal Capability (ISO 22514-2 / Weibull MLE)",
        "category": "MSA & Statistics",
        "definition": "Process capability evaluation using empirical percentiles (P0.135, P50, P99.865) or 2-parameter Weibull MLE for zero-bounded right-skewed geometric characteristics where Normal Cpk overstates capability.",
        "standard_ref": "ISO 22514-2:2017",
        "workbench_tab": "nonnormal",
        "guide_slug": "spc-msa",
    },
    {
        "id": "nyquist-lobing",
        "term": "Nyquist Lobing Sampling Limit",
        "category": "Calibration & CMM",
        "definition": "Minimum touch-probe hit count (> 2k hits for k undulations per revolution, with 7k practical coverage) needed to avoid phase-dependent aliasing blind spots on lobed bores and shafts.",
        "standard_ref": "ISO 12181-2:2011",
        "workbench_tab": "sampling",
        "guide_slug": None,
    },
    {
        "id": "profile-surface",
        "term": "Profile of a Surface (NURBS / B-Spline)",
        "category": "GD&T & Geometry",
        "definition": "Bilateral or unilateral tolerance zone bounded by normal offsets from a true CAD curve or NURBS surface, evaluated by closest-point orthogonal projection from measured hits.",
        "standard_ref": "ASME Y14.5-2018; ISO 1660:2017",
        "workbench_tab": "nurbs",
        "guide_slug": "gdt",
    },
    {
        "id": "qif-qpid",
        "term": "QIF 3.0 & Persistent QPID (RFC 9562 UUIDv5)",
        "category": "Interoperability",
        "definition": "Open XML metrology data exchange standard linking CAD nominal definitions, inspection plans, and measured results via deterministic persistent identifiers.",
        "standard_ref": "ISO 23952:2020 (QIF 3.0); RFC 9562",
        "workbench_tab": "qif",
        "guide_slug": None,
    },
    {
        "id": "rep1-replay",
        "term": "REP-1 Replay Equivalence Policy",
        "category": "Provenance",
        "definition": "Pinned tolerance table (`rep-1@1.0.0`: 1.0 nm length, 1e-9 rad angle, strict decision-invariance) defining when a cross-platform or cross-manifest D1 replay is classified EQUIVALENT vs. DIVERGENT.",
        "standard_ref": "UNC.RDL.REP; TRUST.REPLAY",
        "workbench_tab": "replay",
        "guide_slug": "trust-provenance",
    },
    {
        "id": "result-package",
        "term": "Result Package (fid-pkg ZIP Archive)",
        "category": "Cryptographic Trust",
        "definition": "Self-contained open ZIP container bundling inspection records, AS9102 Form 3 CSV, deterministic PDF report, SHA-256 member manifest, hash-chained journal, and optional DSSE signatures.",
        "standard_ref": "TRUST.PKG; RFC 8785",
        "workbench_tab": "verify",
        "guide_slug": "trust-provenance",
    },
    {
        "id": "rocking-datum",
        "term": "Rocking Datum Ambiguity",
        "category": "Alignment & GD&T",
        "definition": "Non-uniqueness occurring when a convex planar datum surface can rest stably on two or more distinct three-point contact triplets; disclosed explicitly via a RockReport.",
        "standard_ref": "ISO 5459:2011",
        "workbench_tab": "form",
        "guide_slug": "fits",
    },
    {
        "id": "rps-alignment",
        "term": "Reference Point System (RPS) Alignment",
        "category": "Alignment & 3D Scan",
        "definition": "Iterative datum alignment constraining each fixture target strictly along designated clamping directions (X, Y, or Z), driving locked-axis residuals toward zero.",
        "standard_ref": "ISO 5459:2011; ASME Y14.5-2018",
        "workbench_tab": "align",
        "guide_slug": "alignment",
    },
    {
        "id": "sine-bar-uncertainty",
        "term": "Sine-Bar Stack & sec(alpha) Angular Sensitivity",
        "category": "Calibration & CMM",
        "definition": "Angle transfer using H = L * sin(alpha), whose GUM angular uncertainty scales as sec(alpha) / L—growing steeply above 45 deg.",
        "standard_ref": "JCGM 100:2008 (GUM)",
        "workbench_tab": "taper",
        "guide_slug": None,
    },
    {
        "id": "stylus-dilation",
        "term": "Stylus Ball Morphological Dilation & Bridging",
        "category": "Calibration & CMM",
        "definition": "Mechanical low-pass filtering caused by a finite spherical probe tip whose radius exceeds a bore valley's minimum concave curvature radius, attenuating measured roundness.",
        "standard_ref": "ISO 16610-41:2015; ISO 12181-2:2011",
        "workbench_tab": "sampling",
        "guide_slug": None,
    },
    {
        "id": "thermal-iso1",
        "term": "ISO 1 Differential Thermal Expansion (20 deg C)",
        "category": "Calibration & CMM",
        "definition": "Reference temperature (20 deg C) compensation accounting for the difference between workpiece thermal expansion (CTE_part * dT_part) and instrument scale expansion (CTE_scale * dT_scale).",
        "standard_ref": "ISO 1:2022",
        "workbench_tab": "thermal",
        "guide_slug": None,
    },
    {
        "id": "three-wire-vogel",
        "term": "Three-Wire Pitch Diameter & Vogel Helix Correction",
        "category": "Calibration & CMM",
        "definition": "External thread pitch-diameter measurement over three calibrated wires (`E = M - C - c_helix`), correcting for helical groove narrowing on steep or multi-start threads.",
        "standard_ref": "ISO 965-1; ASME B1.1; ASME B1.2",
        "workbench_tab": "thread",
        "guide_slug": None,
    },
    {
        "id": "uec-classes",
        "term": "Uncertainty Evidence Class (UEC-0..3)",
        "category": "Uncertainty & Risk",
        "definition": "Four-level evidence hierarchy preventing silent uncertainty fabrication: UEC-0 (not evaluated), UEC-1 (declared or spec-derived / unverified sources), UEC-2 (evaluated from characterized sources only), and UEC-3 (ISO 15530-3/-4 substitution or calibrated artifact).",
        "standard_ref": "JCGM 100:2008; ISO 15530-3:2011",
        "workbench_tab": "unc",
        "guide_slug": "uncertainty",
    },
    {
        "id": "virtual-condition",
        "term": "Virtual Condition (VC)",
        "category": "GD&T",
        "definition": "Worst-case collective functional boundary combining a feature's MMC/LMC size limit with its geometric tolerance (for an internal hole at MMC: MMC_dia - geometric_tol).",
        "standard_ref": "ASME Y14.5-2018; ISO 2692:2021",
        "workbench_tab": "fcf",
        "guide_slug": "gdt",
    },
]


def _fmt_code(text: str, e) -> str:
    """HTML-escape prose and convert inline backtick spans to `<code>...</code>`."""
    parts = re.split(r"`([^`]+)`", text)
    out: list[str] = []
    for idx, chunk in enumerate(parts):
        if idx % 2 == 1:
            out.append(f"<code>{e(chunk)}</code>")
        else:
            out.append(e(chunk))
    return "".join(out)


def _parse_fid_deps(cargo_toml: str, wasm_only: bool = False) -> list[str]:
    """Extract `[dependencies]` and `[target.*.dependencies]` starting with `fid-` (Python 3.10+ safe)."""
    deps: list[str] = []
    in_deps = False
    for raw in cargo_toml.splitlines():
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        if line.startswith("["):
            if line == "[dependencies]":
                in_deps = True
            elif line.startswith("[target.") and line.endswith(".dependencies]"):
                if wasm_only and (
                    'not(target_family = "wasm")' in line
                    or 'not(target_arch = "wasm32")' in line
                    or "windows" in line
                    or "unix" in line
                ):
                    in_deps = False
                else:
                    in_deps = True
            else:
                in_deps = False
            continue
        if in_deps:
            m = re.match(r'^"?(fid-[a-z0-9-]+)"?\s*=', line)
            if m:
                deps.append(m.group(1))
    return sorted(set(deps))


def load_workspace_crates(root: Path, nodes) -> dict:
    """Parse `layers.toml`, every workspace `Cargo.toml`, and `built_in` spec mappings."""
    layers_path = root / "layers.toml"
    order: list[str] = []
    crate_layer: dict[str, str] = {}
    if layers_path.exists():
        text = layers_path.read_text(encoding="utf-8")
        mo = re.search(r'^order\s*=\s*\[([^\]]+)\]', text, re.M)
        if mo:
            order = re.findall(r'"([^"]+)"', mo.group(1))
        in_crates = False
        for raw in text.splitlines():
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            if line.startswith("["):
                in_crates = line == "[crates]"
                continue
            if in_crates:
                mc = re.match(r'^"([^"]+)"\s*=\s*"([^"]+)"', line)
                if mc:
                    crate_layer[mc.group(1)] = mc.group(2)

    built_by_crate: Counter[str] = Counter()
    for n in nodes:
        for b in n.lst("built_in"):
            built_by_crate[b] += 1

    crate_dirs: list[Path] = []
    crates_dir = root / "crates"
    if crates_dir.exists():
        crate_dirs.extend(sorted(d for d in crates_dir.iterdir() if (d / "Cargo.toml").is_file()))
    vendored_clarabel = root / "vendor" / "fid-clarabel" / "crate"
    if (vendored_clarabel / "Cargo.toml").is_file():
        crate_dirs.append(vendored_clarabel)

    raw_crates: list[dict] = []
    wasm_dep_graph: dict[str, list[str]] = {}
    for cdir in crate_dirs:
        ctoml = cdir / "Cargo.toml"
        txt = ctoml.read_text(encoding="utf-8")
        mn = re.search(r'^name\s*=\s*"([^"]+)"', txt, re.M)
        name = mn.group(1) if mn else cdir.name
        deps = _parse_fid_deps(txt, wasm_only=False)
        wasm_dep_graph[name] = _parse_fid_deps(txt, wasm_only=True)
        layer = crate_layer.get(name, "unmapped")
        rel_dir = cdir.relative_to(root).as_posix()
        raw_crates.append({
            "name": name,
            "dir": cdir.name,
            "rel_dir": rel_dir,
            "layer": layer,
            "fid_deps": deps,
            "built_leaves": built_by_crate.get(name, 0),
        })

    # Compute exact wasm32 transitive fid-* closure rooted at fid-guide-wasm.
    wasm_direct = set(wasm_dep_graph.get("fid-guide-wasm", []))
    wasm_closure: set[str] = set()
    if "fid-guide-wasm" in wasm_dep_graph:
        stack = ["fid-guide-wasm"]
        while stack:
            cur = stack.pop()
            if cur in wasm_closure:
                continue
            wasm_closure.add(cur)
            for dep in wasm_dep_graph.get(cur, []):
                if dep not in wasm_closure:
                    stack.append(dep)

    crates: list[dict] = []
    for c in raw_crates:
        c["in_wasm"] = c["name"] in wasm_closure
        crates.append(c)
    crates.sort(key=lambda c: c["name"])

    extra_layers = sorted({c["layer"] for c in crates} - set(order))
    layer_order = order + extra_layers
    by_layer: dict[str, list[dict]] = defaultdict(list)
    for c in crates:
        by_layer[c["layer"]].append(c)

    return {
        "ordered_layers": order,
        "order": layer_order,
        "crates": crates,
        "by_layer": dict(by_layer),
        "wasm_direct_count": len(wasm_direct),
        "wasm_total_count": len(wasm_closure),
        "total": len(crates),
    }


def crates_page(d: dict, h: dict):
    e, fcf, page, REPO = h["e"], h["fcf"], h["page"], h["REPO"]
    ws = d["workspace_crates"]
    ordered_set = set(ws["ordered_layers"])
    summary_rows = []
    layer_blocks = []
    for layer in ws["order"]:
        items = ws["by_layer"].get(layer, [])
        if not items:
            continue
        wasm_n = sum(1 for c in items if c["in_wasm"])
        leaves_n = sum(c["built_leaves"] for c in items)
        layer_tag = e(layer) if layer in ordered_set else f'{e(layer)} <span class="pill spec">dev-only</span>'
        summary_rows.append(
            f'<tr><td class="mono"><b>{layer_tag}</b></td>'
            f'<td>{_fmt_code(LAYER_ROLES.get(layer, "Workspace crates assigned in `layers.toml`."), e)}</td>'
            f'<td class="n">{len(items)}</td>'
            f'<td class="n">{wasm_n}</td>'
            f'<td class="n">{leaves_n}</td></tr>'
        )
        crows = []
        for c in items:
            wasm_cell = '<span class="pill ok">WASM</span>' if c["in_wasm"] else '<span class="muted">–</span>'
            deps_txt = ", ".join(c["fid_deps"][:5]) + (f" (+{len(c['fid_deps']) - 5})" if len(c["fid_deps"]) > 5 else "")
            crows.append(
                f'<tr><td class="mono"><a href="{REPO}/tree/main/{e(c["rel_dir"])}">{e(c["name"])}</a></td>'
                f'<td class="n">{c["built_leaves"]}</td>'
                f'<td class="n">{len(c["fid_deps"])}</td>'
                f'<td class="mono"><small>{e(deps_txt or "none (leaf)")}</small></td>'
                f'<td>{wasm_cell}</td></tr>'
            )
        open_attr = " open" if layer in ("num", "kernel", "model") else ""
        layer_blocks.append(
            f'<details{open_attr}><summary><span class="mono">{e(layer)}</span> — {len(items)} crate(s) · {wasm_n} in browser WASM · {leaves_n} crate-leaf links</summary>'
            f'<div class="tbl"><table><thead><tr><th>Crate</th><th>Built leaves</th><th>fid-* deps</th><th>Workspace dependencies (incl. target-gated)</th><th>Browser WASM</th></tr></thead>'
            f'<tbody>{"".join(crows)}</tbody></table></div></details>'
        )

    transitive_only = ws["wasm_total_count"] - ws["wasm_direct_count"] - (1 if ws["wasm_total_count"] > 0 else 0)
    body = f"""
<section class="hero">
{fcf("◈", "CRATE ATLAS", f"{ws['total']} CRATES", "LAYERS.TOML")}
<h1>Workspace Crate &amp; Layer Atlas</h1>
<p class="lead">Every Rust crate in the open-core workspace (including vendored <code>fid-clarabel</code>), grouped by its layer in <code>layers.toml</code> (checked on every PR by <code>cargo xtask layers</code>, <code>lint-crate-graph</code>, and <code>kernel-allow</code>).</p>
<div class="stats">
<div class="stat"><b>{ws["total"]}</b><small>workspace crates</small></div>
<div class="stat"><b>{len(ws["ordered_layers"])}</b><small>ordered layers (+ dev test-support)</small></div>
<div class="stat"><b>{ws["wasm_total_count"]}</b><small>fid-* crates in browser WASM ({ws["wasm_direct_count"]} direct + {transitive_only} transitive + runner)</small></div>
<div class="stat"><b>{d["built"]:,}</b><small>unique built spec leaves</small></div>
</div>
<div class="btns"><a class="btn primary" href="/guide/workbench/">Run Live Browser Workbench →</a><a class="btn" href="/how-it-works/">Five-Layer Architecture</a><a class="btn" href="/benchmarks/">North Star Benchmarks</a></div>
</section>
<section class="sheet" aria-labelledby="cr-layers-h">
{fcf("1", "DEPENDENCY ORDER", "NUM -> TOOL")}
<h2 id="cr-layers-h">Strict downward-only layer matrix</h2>
<p class="muted">Across the {len(ws["ordered_layers"])} ordered layers (<code>num</code> through <code>tool</code>), a crate may depend only on crates in its own or lower layers. <code>test-support</code> is exempt from layer ordering and allowed in <code>[dev-dependencies]</code> only. <code>tool</code> crates (such as <code>fid-northstar</code> and <code>fid-outreach</code>) are never linked by shipped libraries or apps, and surface crates (<code>fid-mcp</code>, <code>fid-cli</code>) never link <code>fid-bus</code> in <code>[dependencies]</code>.</p>
<div class="tbl"><table><thead><tr><th>Layer</th><th>Architectural role</th><th>Crates</th><th>In WASM</th><th>Crate-leaf links</th></tr></thead><tbody>{"".join(summary_rows)}</tbody></table></div>
<p class="muted"><small>Note: spec leaves whose <code>built_in</code> list spans multiple crates count under each implementing crate, while non-crate tool/fixture leaves are included in the unique hero total ({d["built"]:,}).</small></p>
</section>
<section class="sheet" aria-labelledby="cr-list-h">
{fcf("2", "FULL INVENTORY", "AUTO-GENERATED")}
<h2 id="cr-list-h">All {ws["total"]} workspace crates by layer</h2>
<p class="muted">Generated directly from <code>layers.toml</code>, workspace <code>Cargo.toml</code> manifests (including target-gated dependencies), and <code>spec/**/NODE.md</code> at revision <span class="mono">{d["rev"]}</span>. Zero JavaScript on this page (<code>script-src 'none'</code>).</p>
{"".join(layer_blocks)}
</section>"""
    return page("/crates/", "Crate Atlas", f"Auto-generated map of all {ws['total']} Rust crates and dependency layers in Metrology Maven's open-core workspace.", body, d)


def formats_page(d: dict, h: dict):
    e, fcf, page, subtree = h["e"], h["fcf"], h["page"], h["subtree"]
    io_leaves, io_built, io_open = subtree("IO", d)
    formats = [
        ("QIF 3.0", "ISO 23952:2020", "Read / Check / Emit", "fid-qif, fid-qif-ir, fid-qif-model", "/guide/workbench/#qif", "Tab 20: QIF 3.0 Inspector"),
        ("STEP AP242 + PMI", "ISO 10303-242", "Read / PMI / Bounded Export", "fid-io-step, fid-io-pmi, fid-io-cad-export", "/guide/workbench/#cadexport", "Tab 36: CAD Export Plan"),
        ("IGES", "ASME Y14.26M", "Bounded Read / Export Plan", "fid-io-iges, fid-io-cad-export", "/guide/workbench/#cadexport", "Tab 36: CAD Export Plan"),
        ("STL & OBJ Meshes", "Binary/ASCII STL, Wavefront OBJ", "Read / Audit / Export", "fid-io-mesh, fid-scan-mesh, fid-scan-poly", "/guide/workbench/#mesh", "Tab 5: Mesh Inspector"),
        ("E57 & LAS Point Clouds", "ASTM E2807; ASPRS LAS", "Bounded Read / Register", "fid-io-e57, fid-io-las, fid-scan-cloud", "/guide/workbench/#multireg", "Tab 34: Multi-Scan Reg"),
        ("DMIS 5.3", "ISO 22093", "Lex / Parse / GDEF / Canonical Print (GEXEC open)", "fid-io-dmis", "/quickstart/", "CLI Quickstart"),
        ("Device HAL IDL & Runtime", "SI Unit IDL; FrameGraph; Health FSM (I++ DME in P2)", "Decode / Capability / FSM", "fid-hal-idl, fid-hal-runtime", "/guide/workbench/#hal", "Tab 38: HAL IDL Encoder"),
        ("DXF R12 Cross-Sections", "AutoCAD R12 ASCII", "Section Plan & Workbench DXF Export", "fid-scan-sect, fid-io-cad-export, fid-guide-wasm", "/guide/workbench/#section", "Tab 6: Cross-Section Slicer"),
        ("AS9102 Form 3 CSV", "SAE AS9102", "Deterministic Export", "fid-report-forms, fid-slice", "/guide/workbench/#fai", "Tab 23: AS9102 FAI Pack"),
        ("PDF Inspection Reports", "PDF 1.7 (ISO 32000-1) Clean-Room", "Deterministic Export", "fid-report-pdf", "/guide/workbench/#inspect", "Tab 1: Part Inspection"),
        ("Result Package ZIP", "fid-pkg; RFC 8785", "Pack / Offline Verify", "fid-pkg, fid-verify", "/guide/workbench/#verify", "Tab 4: Package Verifier"),
        ("Bounded XML & 2D Drawings", "XML 1.0; PDF/PNG/TIFF", "XXE-Safe Linear Read", "fid-xml, fid-io-draw", "/guide/workbench/#qif", "Tab 20: XXE Security Check"),
    ]
    frows = "".join(
        f'<tr><td><b>{e(name)}</b></td><td class="mono">{e(std)}</td><td>{e(direction)}</td>'
        f'<td class="mono"><small>{e(crates)}</small></td><td><a href="{e(href)}">{e(link_lbl)} →</a></td></tr>'
        for name, std, direction, crates, href, link_lbl in formats
    )
    io_subtrees = [
        ("IO.QIF", "QIF 3.0 XML schema IR, model mapping, and persistent QPID round-trip"),
        ("IO.CAD", "STEP AP242, semantic PMI extraction, IGES sections, and bounded CAD export"),
        ("IO.MESH", "Binary/ASCII STL and Wavefront OBJ bounded readers and writers"),
        ("IO.CLOUD", "ASTM E57 and LAS point-cloud readers with memory caps"),
        ("IO.DMIS", "ISO 22093 DMIS 5.3 lexer, tree, GDEF definitions/results, and canonical printer"),
        ("IO.RES", "External result table import/export adapters"),
        ("IO.REG", "Format plugin registry, ABI negotiation, and 2D drawing reader"),
        ("IO.CORP", "Offline fixture corpus manifests and format scoring"),
    ]
    srows = []
    for nid, desc in io_subtrees:
        lf, bt, op = subtree(nid, d)
        srows.append(
            f'<tr><td class="mono"><b>{e(nid)}</b></td><td>{_fmt_code(desc, e)}</td>'
            f'<td class="n">{bt}</td><td class="n">{lf}</td><td class="n">{op}</td></tr>'
        )
    body = f"""
<section class="hero">
{fcf("⇄", "OPEN FORMATS", "QIF 3.0", "ZERO LOCK-IN")}
<h1>Open Formats &amp; Interoperability Matrix</h1>
<p class="lead">Metrology Maven stores measurements natively in open, auditable formats—QIF 3.0, STEP AP242, STL/OBJ, E57/LAS, DMIS 5.3, DXF R12, AS9102 CSV, deterministic PDF 1.7, and ZIP Result Packages—with bounded parsers that reject XXE bombs and unbounded allocations.</p>
<div class="stats">
<div class="stat"><b>{len(formats)}</b><small>open format families</small></div>
<div class="stat"><b>{io_built}/{io_leaves}</b><small>IO spec leaves built</small></div>
<div class="stat"><b>{io_open}</b><small>open IO spec nodes</small></div>
<div class="stat"><b>0</b><small>proprietary file locks</small></div>
</div>
<div class="btns"><a class="btn primary" href="/guide/workbench/#qif">Try QIF 3.0 &amp; XXE Guard Live →</a><a class="btn" href="/guide/workbench/#cadexport">Try Bounded CAD Export</a><a class="btn" href="/crates/">Explore Crate Atlas</a></div>
</section>
<section class="sheet" aria-labelledby="fmt-mat-h">
{fcf("1", "MATRIX", "12 FORMATS")}
<h2 id="fmt-mat-h">Supported open standards &amp; wire formats</h2>
<p class="muted">Every parser enforces strict byte, nesting-depth, and entity limits in safe Rust (<code>#![forbid(unsafe_code)]</code>). Standards citations name designators only; no copyrighted standards text is embedded.</p>
<div class="tbl"><table><thead><tr><th>Format</th><th>Standard / Spec</th><th>Capabilities</th><th>Workspace Crates</th><th>Live Demo</th></tr></thead><tbody>{frows}</tbody></table></div>
</section>
<section class="sheet" aria-labelledby="fmt-spec-h">
{fcf("2", "SPEC TREE", "IO.*")}
<h2 id="fmt-spec-h">Live <code>IO.*</code> specification progress</h2>
<div class="tbl"><table><thead><tr><th>Subtree</th><th>Scope</th><th>Built</th><th>Leaves</th><th>Open</th></tr></thead><tbody>{"".join(srows)}</tbody></table></div>
<p class="muted">Zero JavaScript on this page (<code>script-src 'none'</code>). See full workspace status on <a href="/status/">Status →</a> or cryptographic packaging on <a href="/trust/">Trust &amp; Provenance →</a></p>
</section>"""
    return page("/formats/", "Open Formats", "Open metrology and CAD format interoperability matrix for Metrology Maven: QIF 3.0, STEP AP242, IGES, STL/OBJ, E57/LAS, DMIS, HAL IDL, DXF R12, AS9102 CSV, PDF 1.7 and Result Packages.", body, d)


def trust_page(d: dict, h: dict):
    e, fcf, page, subtree = h["e"], h["fcf"], h["page"], h["subtree"]
    tr_leaves, tr_built, tr_open = subtree("TRUST", d)
    sb = d.get("scoreboard") or {}
    by_id = {m["id"]: m for m in sb.get("metrics") or []}
    d0_raw = by_id.get("p5.determinism.d0_mismatch_count", {}).get("value")
    d0_disp = str(int(d0_raw)) if d0_raw is not None else "–"

    trust_subtrees = [
        ("TRUST.PKG", "Result Package ZIP layout, RFC 8785 manifest hashing, and offline integrity checks (`fid-pkg`)"),
        ("TRUST.SIGN", "DSSE v1.0 PAE envelopes, Ed25519 & low-S ECDSA P-256 verification, and KeyStore trait (`fid-sign-core`, `fid-keystore`)"),
        ("TRUST.CHAIN", "SHA-256 hash-chained semantic journal audit catching edits, deletions, and reorders (`fid-chain`)"),
        ("TRUST.REPLAY", "D0/D1/D2/D3/N replay classification and REP-1 tolerance table (`fid-vreplay`, `fid-rep`)"),
        ("TRUST.PROFILE", "Built-in governance profiles (`lean`, `regulated`, `assistive_only`) and policy override refusal (`fid-profile`)"),
        ("TRUST.ESIG", "Electronic signature ceremony records and meaning catalogue (`fid-esig`)"),
        ("TRUST.VERIFY", "Standalone offline verifier CLI (`fid-verify`) with zero GUI or store dependencies"),
    ]
    trows = []
    for nid, desc in trust_subtrees:
        lf, bt, op = subtree(nid, d)
        trows.append(
            f'<tr><td class="mono"><b>{e(nid)}</b></td><td>{_fmt_code(desc, e)}</td>'
            f'<td class="n">{bt}</td><td class="n">{lf}</td><td class="n">{op}</td></tr>'
        )
    body = f"""
<section class="hero">
{fcf("✓", "TRUST & PROVENANCE", "KNP-1", "DSSE v1.0")}
<h1>Cryptographic Provenance, Determinism &amp; Runtime Safety</h1>
<p class="lead">Every dimensional value of record in Metrology Maven is produced on a deterministic CPU-only numeric kernel (Principle <code>C2</code>: the GPU is for display only), linked into a SHA-256 hash-chained journal, and packaged into an open ZIP archive that any offline verifier can check without trusting the vendor.</p>
<div class="stats">
<div class="stat"><b>{e(d0_disp)}</b><small>D0 replay mismatches</small></div>
<div class="stat"><b>{tr_built}/{tr_leaves}</b><small>TRUST leaves built</small></div>
<div class="stat"><b>5</b><small>determinism classes (D0–D3, N)</small></div>
<div class="stat"><b>H1 / H2 / H3</b><small>human runtime gates</small></div>
</div>
<div class="btns"><a class="btn primary" href="/guide/workbench/#verify">Test 1-Byte Tamper Detection Live →</a><a class="btn" href="/guide/workbench/#dsse">DSSE Signature Verifier</a><a class="btn" href="/guide/trust-provenance/">Read Chapter 10 Lab</a></div>
</section>
<section class="sheet" aria-labelledby="tr-det-h">
{fcf("1", "DETERMINISM", "D0 / D1 / D2 / D3 / N")}
<h2 id="tr-det-h">Five explicit determinism classes (CONSTITUTION §4)</h2>
<p class="muted">Separately from determinism classes, Principle <code>C2</code> forbids computing any value of record or conformance verdict on the GPU—GPU shaders render display previews only.</p>
<div class="tbl"><table><thead><tr><th>Class</th><th>Execution Contract</th><th>Replay Criterion</th><th>Where Used</th></tr></thead><tbody>
<tr><td class="mono"><b>D0</b></td><td>Portable bit-exact CPU-only IEEE-754 <code>f64</code> under KNP-1 (no FMA, no runtime SIMD dispatch, fixed reductions, <code>BTreeMap</code>/<code>BTreeSet</code> only, <code>fid-num</code> transcendentals).</td><td>Bit-identical RFC 8785 JSON and SHA-256 digest across platforms (<code>IDENTICAL</code>).</td><td>Fits, GD&amp;T, uncertainty LPU, decision rules, PDF/CSV reports, Result Packages.</td></tr>
<tr><td class="mono"><b>D1</b></td><td>Per-platform bit-exact workflows where identical manifest + platform class must match bit for bit.</td><td>Bit-exact on same manifest + platform class; cross-platform/cross-manifest replays classified under <code>rep-1@1.0.0</code> (<code>1.0 nm</code>, <code>1e-9 rad</code>, strict decision invariance) (<a href="/guide/workbench/#replay">#replay →</a>).</td><td>Large scan pipelines and cross-platform replay comparisons.</td></tr>
<tr><td class="mono"><b>D2</b></td><td>Seeded deterministic workflows driven by an explicit counter-based RNG seed (Philox4x32-10).</td><td>Bit-identical given the same recorded seed and inputs.</td><td>Monte Carlo uncertainty propagation (<code>fid-kunc</code>) and seeded multi-start searches (<code>fid-solv</code>).</td></tr>
<tr><td class="mono"><b>D3</b></td><td>Tolerance-convergent iterative numerical algorithms bounded by pinned stopping tolerances.</td><td>Classified within pinned numerical tolerances and strict conformance decision invariance.</td><td>Iterative freeform/mesh optimization workflows.</td></tr>
<tr><td class="mono"><b>N</b></td><td>Observed external measurements or live instrument readings that cannot be recomputed synthetically.</td><td>Classified <code>NOT_REPLAYABLE</code>; original observed digests are preserved in the journal.</td><td>Live CMM, scanner, tracker, and manual gauge readings.</td></tr>
</tbody></table></div>
</section>
<section class="sheet" aria-labelledby="tr-chain-h">
{fcf("2", "PROVENANCE CHAIN", "OFFLINE VERIFY")}
<h2 id="tr-chain-h">From measurement hit to offline cryptographic verification</h2>
<ol class="steps">
<li><b>Canonical serialization</b><span>Every command and result serializes deterministically via RFC 8785 JCS (<code>fid-canon</code>).</span></li>
<li><b>Hash-chained journal</b><span>Each entry links to its predecessor SHA-256 digest (<code>fid-chain</code>); editing, dropping, or swapping one record breaks the chain (<a href="/guide/workbench/#chain">#chain →</a>).</span></li>
<li><b>DSSE v1.0 attestation</b><span><code>fid-sign-core</code> verifies Ed25519 and low-S canonical ECDSA P-256 signatures over PAE bytes, refusing malleable high-S signatures and weak algorithms (<a href="/guide/workbench/#dsse">#dsse →</a>).</span></li>
<li><b>Standalone offline check</b><span><code>fid-verify</code> sits in the <code>model</code> layer with zero GUI or database dependencies, verifying Result Packages air-gapped (<a href="/guide/workbench/#verify">#verify →</a>).</span></li>
</ol>
</section>
<section class="sheet" aria-labelledby="tr-gates-h">
{fcf("3", "SAFETY GATES", "H1 / H2 / H3")}
<h2 id="tr-gates-h">Human-in-the-loop runtime gates &amp; governance profiles</h2>
<div class="tbl"><table><thead><tr><th>Gate</th><th>Scope</th><th>Enforcement Rule (CONSTITUTION §3.2, D-008/D-037)</th></tr></thead><tbody>
<tr><td class="mono"><b>H1</b></td><td>Motion envelope approval</td><td>A human approves a simulated, collision-checked program, its motion envelope, and its machine/fixture/probe tuple <b>once</b>. Agents may then file run requests within that unchanged tuple/envelope, while each physical cycle still starts only from a physical controller, pendant, paired button, or verified presence tap.</td></tr>
<tr><td class="mono"><b>H2</b></td><td>Controlled record release</td><td>A human releases controlled records in batches, adopting agent-authored choices in the same act. Under <code>regulated</code> (<code>fid-profile</code>), <code>fid-esig</code> requires dual-review electronic signatures (<code>AUTHORED</code>, <code>APPROVED</code>, non-software keys); under <code>lean</code> (OS <code>HumanPresence</code> confirmation) and <code>assistive_only</code> (proposals-only agent writes), signatures stay optional (<a href="/guide/workbench/#profile">#profile →</a>).</td></tr>
<tr><td class="mono"><b>H3</b></td><td>Optional conformance authority</td><td>Named-person accept/reject is enforced only where a customer quality system requires human conformance disposition; typed decision rules decide everywhere else.</td></tr>
</tbody></table></div>
<h3>Live <code>TRUST.*</code> specification progress</h3>
<div class="tbl"><table><thead><tr><th>Subtree</th><th>Scope</th><th>Built</th><th>Leaves</th><th>Open</th></tr></thead><tbody>{"".join(trows)}</tbody></table></div>
<p class="muted">Zero JavaScript on this page (<code>script-src 'none'</code>). Explore live benchmarks on <a href="/benchmarks/">Benchmarks →</a> or agent safety on <a href="/mcp/">AI Agent &amp; MCP Guide →</a></p>
</section>"""
    return page("/trust/", "Trust & Provenance", "Cryptographic provenance, D0/D1/D2/D3/N determinism, KNP-1 numeric profile, DSSE v1.0 signatures, hash-chained journals, and H1/H2/H3 runtime safety gates in Metrology Maven.", body, d)


def mcp_page(d: dict, h: dict):
    e, fcf, page, subtree = h["e"], h["fcf"], h["page"], h["subtree"]
    auto_leaves, auto_built, auto_open = subtree("AUTO", d)
    ag_leaves, ag_built, ag_open = subtree("AGENT", d)

    subtrees = [
        ("AUTO.MCP", "MCP tool projection, request-only W3/X1/D1 policy, never-projected M1/S1/A0 enforcement, discovery, and session transport (`fid-mcp`)"),
        ("AUTO.CLI", "Deterministic JSON-first command line interface sharing the exact same command registry (`fid-cli`, `fid-compose`)"),
        ("AUTO.SURF", "Shared surface contract, code generation, and composition root (`fid-surface`, `fid-surface-gen`, `fid-compose`)"),
        ("AUTO.CTRL", "Local authenticated control channel and Windows/POSIX ACL guard (`fid-ctrl`, `fid-ctrl-acl`)"),
        ("AUTO.PROG", "Versioned measurement programs and deterministic execution (`fid-program`)"),
        ("AUTO.REC", "Record-to-program adoption (human-only adoption gate) and release lifecycle (`fid-program-rec`)"),
        ("AUTO.RUN", "Run binding, batch execution, and run-record persistence (`fid-run`)"),
        ("AUTO.PY", "Scripted Python automation binding over the bus contract"),
        ("AUTO.SCRIPTED", "Scripted elements and scripted checks"),
        ("AGENT.PROPOSE", "Proposal brief and computed impact routed to the human review queue (`fid-agent`)"),
        ("AGENT.REVIEW", "Independent agent reviewer (isolated agent review session and CI verdict under D-037 P2 / D-052)"),
        ("AGENT.GATEPREP", "Gate preparation: previews, batched queues, and evidence packs for H1/H2/H3"),
        ("AGENT.SKILLS", "Curated skill catalog and worked recipes (`fid-agent`)"),
        ("AGENT.EVAL", "Evaluation task suite, oracles, and fixtures (`fid-eval-suite`)"),
        ("AGENT.HARNESS", "Agent-agnostic evaluation runner and scoring (`fid-eval-harness`)"),
        ("AGENT.BOARD", "Published scoreboard and claim register (`fid-eval-board`)"),
        ("AGENT.LOCAL", "Reference local agent and open-weight model guidance (`fid-eval-board`)"),
        ("AGENT.REDTEAM", "Red-team tasks and release-blocking verdict (`fid-eval-redteam`, `fid-eval-suite`)"),
    ]
    rows = []
    for nid, desc in subtrees:
        lf, bt, op = subtree(nid, d)
        rows.append(
            f'<tr><td class="mono"><b>{e(nid)}</b></td><td>{_fmt_code(desc, e)}</td>'
            f'<td class="n">{bt}</td><td class="n">{lf}</td><td class="n">{op}</td></tr>'
        )
    body = f"""
<section class="hero">
{fcf("⚙", "AUTOMATION & MCP", "SHARED REGISTRY", "M1 NEVER ON MCP")}
<h1>AI Agent &amp; MCP Automation Guide</h1>
<p class="lead">People, scripts, and AI agents call the exact same versioned commands (<code>name@major</code>) through a single typed registry. Every command declares one of 11 side-effect classes, and physical motion (<code>M1</code>), signing (<code>S1</code>), and admin/safety configuration (<code>A0</code>) are never projected on MCP.</p>
<div class="stats">
<div class="stat"><b>{auto_built}/{auto_leaves}</b><small>AUTO leaves built</small></div>
<div class="stat"><b>{ag_built}/{ag_leaves}</b><small>AGENT leaves built</small></div>
<div class="stat"><b>11</b><small>typed side-effect classes</small></div>
<div class="stat"><b>0</b><small>runtime bus links in fid-mcp</small></div>
</div>
<div class="btns"><a class="btn primary" href="/quickstart/">CLI &amp; MCP Quickstart →</a><a class="btn" href="/trust/">H1/H2/H3 Safety Gates</a><a class="btn" href="/guide/workbench/#kernel">Inspect Kernel Registry Live</a></div>
</section>
<section class="sheet" aria-labelledby="mcp-sec-h">
{fcf("1", "SIDE-EFFECT CLASSES", "CONSTITUTION §3")}
<h2 id="mcp-sec-h">Command side-effect classes &amp; MCP projection</h2>
<p class="muted"><code>fid-mcp</code> projects registered commands into typed MCP tool schemas while respecting strict architectural isolation: <code>cargo xtask lint-crate-graph</code> verifies that surface crates never link <code>fid-bus</code> in <code>[dependencies]</code>, routing every call through the <code>McpBus</code> adapter trait.</p>
<div class="tbl"><table><thead><tr><th>Codes</th><th>Side-Effect Classes</th><th>MCP Projection &amp; Agent Policy</th></tr></thead><tbody>
<tr><td class="mono"><b>R0, R1, I1</b></td><td>Read (<code>R0</code>), pure compute scratch (<code>R1</code>), simulator I/O (<code>I1</code>)</td><td><b>Exposed directly on MCP.</b> Produces deterministic D0 JSON and SHA-256 digests without mutating controlled records.</td></tr>
<tr><td class="mono"><b>W1, W2</b></td><td>Mutate draft / agent branch (<code>W1</code>, incl. advisory <code>run:hold</code>) or journaled working document (<code>W2</code>)</td><td><b>Named MCP tool.</b> Agents write to an agent branch and never adopt their own proposals (adopted by a human at <code>H2</code>).</td></tr>
<tr><td class="mono"><b>W3, X1, D1</b></td><td>Controlled record release (<code>W3</code>), data egress (<code>X1</code> via <code>egress.send@1</code>), energized non-motion device I/O (<code>D1</code>), plus <code>human_only: true</code> commands</td><td><b>Request-only on MCP.</b> Agent files a typed request for human approval; agents cannot execute <code>W3</code> or pass raw host paths.</td></tr>
<tr><td class="mono"><b>M1, S1, A0</b></td><td>Physical motion (<code>M1</code>), out-of-band signing (<code>S1</code>), admin &amp; safety configuration (<code>A0</code>)</td><td><b>Never projected on MCP</b> (<code>motion_tool_forbidden</code>). Under D-008/D-037, a human approves a simulated program + envelope once (<code>H1</code>); physical cycles start only via hardware/pendant interlocks.</td></tr>
</tbody></table></div>
</section>
<section class="sheet" aria-labelledby="mcp-cli-h">
{fcf("2", "COMMANDS", "TRY LOCALLY")}
<h2 id="mcp-cli-h">Inspect the MCP surface &amp; JSON kernel locally</h2>
<pre><code># Print the embedded core MCP profile and its served/front-door command counts
cargo run -q -p fid-mcp -- --server core --print-profile

# Call any of the 44 Workbench operations across 44 tools as deterministic stdin/stdout JSON
echo '{{"op":"workbench.kernel_eval","params":{{"algorithm":"fit.cylinder.ls@1.0.0","form_um":14.0,"seed":2026}}}}' | cargo run -q -p fid-guide-wasm

# Inspect governance profile policy ceilings and forbidden overrides
echo '{{"op":"workbench.profile_inspect","params":{{"profile":"regulated","tenant_preset":"two_stage_qa"}}}}' | cargo run -q -p fid-guide-wasm</code></pre>
</section>
<section class="sheet" aria-labelledby="mcp-spec-h">
{fcf("3", "SPEC TREE", "AUTO.* & AGENT.*")}
<h2 id="mcp-spec-h">Live <code>AUTO.*</code> &amp; <code>AGENT.*</code> specification progress</h2>
<div class="tbl"><table><thead><tr><th>Subtree</th><th>Scope</th><th>Built</th><th>Leaves</th><th>Open</th></tr></thead><tbody>{"".join(rows)}</tbody></table></div>
<p class="muted">Zero JavaScript on this page (<code>script-src 'none'</code>). Browse all workspace crates on <a href="/crates/">Crate Atlas →</a></p>
</section>"""
    return page("/mcp/", "AI Agents & MCP", "Typed MCP automation surface, shared CLI/MCP command registry, 11 CONSTITUTION §3 side-effect classes, and never-projected M1/S1/A0 motion safety rules in Metrology Maven.", body, d)


def glossary_page(d: dict, h: dict):
    e, fcf, page = h["e"], h["fcf"], h["page"]
    groups = [
        ("a-d", "A – D", lambda ch: "A" <= ch <= "D"),
        ("e-l", "E – L", lambda ch: "E" <= ch <= "L"),
        ("m-q", "M – Q", lambda ch: "M" <= ch <= "Q"),
        ("r-z", "R – Z", lambda ch: "R" <= ch <= "Z"),
    ]
    sorted_terms = sorted(GLOSSARY_TERMS, key=lambda x: x["term"].upper())
    matched_ids: set[str] = set()
    grouped_terms: list[tuple[str, str, list[dict]]] = []
    for gid, lbl, pred in groups:
        items = [t for t in sorted_terms if pred(t["term"][0].upper())]
        matched_ids.update(t["id"] for t in items)
        grouped_terms.append((gid, lbl, items))
    other_items = [t for t in sorted_terms if t["id"] not in matched_ids]
    if other_items:
        grouped_terms.append(("other", "0 – 9 / Other", other_items))

    jump_links = " · ".join(f'<a href="#{gid}">{lbl}</a>' for gid, lbl, _ in grouped_terms)
    sections = []
    for gid, lbl, items in grouped_terms:
        cards = []
        for t in items:
            links = []
            if t.get("workbench_tab"):
                links.append(f'<a href="/guide/workbench/#{e(t["workbench_tab"])}">Live Workbench (#{e(t["workbench_tab"])}) →</a>')
            if t.get("guide_slug"):
                links.append(f'<a href="/guide/{e(t["guide_slug"])}/">Field Guide Chapter →</a>')
            link_html = f'<p><small>{" · ".join(links)}</small></p>' if links else ""
            cards.append(
                f'<article class="card" id="{e(t["id"])}">'
                f'<span class="tag">{e(t["category"])}</span>'
                f'<h3>{e(t["term"])}</h3>'
                f'<p>{_fmt_code(t["definition"], e)}</p>'
                f'<p><small class="muted">Standards (designators only): <span class="mono">{e(t["standard_ref"])}</span></small></p>'
                f'{link_html}</article>'
            )
        sections.append(
            f'<section class="sheet" id="{gid}" aria-labelledby="gl-{gid}-h">'
            f'{fcf(lbl, f"{len(items)} TERMS")}'
            f'<h2 id="gl-{gid}-h">{lbl}</h2>'
            f'<div class="grid">{"".join(cards)}</div>'
            f'</section>'
        )

    body = f"""
<section class="hero">
{fcf("A-Z", "GLOSSARY", f"{len(GLOSSARY_TERMS)} TERMS", "CLEAN ROOM")}
<h1>Dimensional Metrology Glossary</h1>
<p class="lead">Clean-room definitions of {len(GLOSSARY_TERMS)} core dimensional metrology, GD&amp;T, statistical quality, calibration, and cryptographic provenance terms—each linked directly to live browser WASM tools and Field Guide chapters.</p>
<p class="muted">Jump to section: {jump_links} · <a href="/guide/workbench/">Open Live Workbench (44 Tools) →</a> · <a href="/guide/">Executable Field Guide (10 Chapters) →</a></p>
</section>
{"".join(sections)}"""
    return page("/glossary/", "Metrology Glossary", f"Clean-room glossary of {len(GLOSSARY_TERMS)} dimensional metrology, GD&T, uncertainty, MSA, calibration, and cryptographic provenance terms linked to live WASM tools.", body, d)


WORKBENCH_DIRECTORY = [
    ("Inspection & FAI", [
        ("inspect", "1. Part Inspection & PDF/ZIP Reports"),
        ("form", "3. Minimum-Zone Form & SPC"),
        ("verify", "4. Zero-Upload Package Verifier"),
        ("fai", "23. AS9102 / PPAP 50-Balloon FAI Pack"),
    ]),
    ("3D Scan & Mesh", [
        ("scan", "2. 3D Scan-to-CAD + SE(3) ICP"),
        ("mesh", "5. STL / OBJ Mesh Audit"),
        ("section", "6. 3D Cross-Section Slicer + DXF"),
        ("edge", "7. Trim-Edge & Burr Lab (D-028)"),
        ("poly", "8. Point-Cloud → Mesh Polygonizer"),
        ("multireg", "34. Multi-Scan Global Registration"),
        ("select", "35. 3D Point-Cloud Selection Algebra"),
        ("webgpu3d", "44. WebGPU 3D Studio & Off-Thread Inspector"),
    ]),
    ("GD&T & Uncertainty", [
        ("dmt", "9. ASME vs ISO GD&T Dialect (DMT)"),
        ("fcf", "10. FCF & MMC Bonus"),
        ("pattern", "11. Bolt Patterns (PLTZF / FRTZF)"),
        ("unc", "12. GUM vs Philox Monte Carlo"),
        ("risk", "13. ISO 14253-1 Decision Risk Lab"),
    ]),
    ("Geometry & Alignment", [
        ("primitives", "14. 8-Primitive Fitting Studio"),
        ("filter", "15. Outlier Filtering & Disclosure"),
        ("construct", "16. Geometric Constructions"),
        ("align", "17. 3-2-1 / Kabsch / RPS Alignment Lab"),
        ("nurbs", "18. NURBS Freeform Profile"),
        ("cadexport", "36. Bounded CAD Export Planner"),
    ]),
    ("Kernel, QIF & Replay", [
        ("kernel", "19. Kernel Registry & KCI Console"),
        ("qif", "20. QIF 3.0 XML Security Audit"),
        ("replay", "21. REP-1 Replay Equivalence Diff"),
        ("units", "22. KNP-1 Rounding & ISO 286 Fits"),
        ("solv", "37. Deterministic NLLS & Multi-Start Lab"),
        ("hal", "38. Device HAL IDL & Health FSM"),
    ]),
    ("Crypto & Governance", [
        ("dsse", "24. DSSE v1.0 Cryptographic Signatures"),
        ("chain", "25. Journal Hash-Chain Auditor"),
        ("profile", "26. Regulated Governance Profiles"),
        ("uuid", "27. QIF UUIDv5 / QPId Generator"),
        ("vocab", "28. Metrology Claim & Vocabulary Audit"),
    ]),
    ("Shop-Floor MSA & Cal", [
        ("msa", "29. Gage R&R (Two-Way ANOVA & X-bar/R)"),
        ("bias", "30. Gage Bias & Linearity"),
        ("thermal", "31. ISO 1 Thermal Expansion (20 deg C)"),
        ("cmm10360", "32. CMM ISO 10360-2 E0,MPE"),
        ("stackup", "33. 1D Tolerance Stack-Up (WC / RSS / MC)"),
    ]),
    ("Precision Calculators", [
        ("thread", "39. 3-Wire Thread Pitch Diameter & Vogel"),
        ("surface", "40. Surface Roughness & ISO 16610-21 Filter"),
        ("taper", "41. Taper Over-Two-Balls & Sine Bar"),
        ("nonnormal", "42. Non-Normal GD&T Capability (Weibull)"),
        ("sampling", "43. CMM Sampling, Nyquist & Stylus Dilation"),
    ]),
]


def sitemap_page(d: dict, h: dict):
    e, fcf, page = h["e"], h["fcf"], h["page"]
    ws = d["workspace_crates"]
    apps = h["APPS"]
    topics = d["topics"]
    wb_count = sum(len(tabs) for _, tabs in WORKBENCH_DIRECTORY)

    page_groups = [
        ("Core & Getting Started", [
            ("/", "Home", "Open-source dimensional metrology overview, live WASM highlights, and project numbers."),
            ("/guide/workbench/", f"Live Workbench ({wb_count} Tools)", f"Zero-upload browser WASM workspace with {wb_count} tools (including native WebGPU 3D Studio + off-thread Web Worker), Ctrl+K palette, 4 themes, JSON runner, diff, and session history."),
            ("/quickstart/", "CLI & MCP Quickstart", "Build core binaries, run fid-slice, verify packages offline, and call the D0 JSON kernel."),
            ("/benchmarks/", "North Star Benchmarks (D-056)", "Zero-human Floors vs Moonshots scoreboard with sub-picometre analytical oracles."),
        ]),
        ("Four Apps on One Core", [
            ("/apps/", "App Family Overview", "Four focused metrology apps sharing one deterministic math kernel and QIF-native data model."),
        ] + [
            (f"/apps/{a['slug']}/", f"Metrology Maven {a['name']} ({a['phase']})", a["workflow"])
            for a in apps
        ]),
        ("Architecture, Formats, Trust & Reference", [
            ("/how-it-works/", "How It Works", "Spec tree workflow, five-layer architecture, and H1/H2/H3 runtime controls."),
            ("/crates/", f"Crate Atlas ({ws['total']} Crates)", f"Auto-generated map of all {ws['total']} workspace crates across {len(ws['ordered_layers'])} ordered layers and {ws['wasm_total_count']} browser WASM crates."),
            ("/formats/", "Open Formats Matrix", "12 open metrology, CAD, mesh, point-cloud, report, and package formats plus live IO.* progress."),
            ("/trust/", "Trust & Provenance", "D0/D1/D2/D3/N determinism, Principle C2, KNP-1, DSSE v1.0, hash-chained journal, and H1/H2/H3 gates."),
            ("/mcp/", "AI Agents & MCP Guide", "Shared CLI/MCP command registry, 11 side-effect classes, never-projected M1/S1/A0 rules, and AUTO/AGENT progress."),
            ("/glossary/", f"Metrology Glossary ({len(GLOSSARY_TERMS)} Terms)", "Clean-room dimensional metrology definitions cross-linked to live WASM tools and Field Guide chapters."),
        ]),
        ("Project Governance & Directory", [
            ("/guide/", f"Executable Field Guide ({len(topics)} Chapters)", "Interactive kernel labs and the 0.1 nm to 100 m Dimensional Metrology Field Map (D-054)."),
            ("/status/", "Live Project Status", "Generated domain-by-domain spec tree, workflow inventory coverage, and open decisions."),
            ("/roadmap/", "Phase Roadmap", "Phase sequence from P0 foundations through P4 calibration labs and ecosystem."),
            ("/contribute/", "Contribute", "Self-service guide for building Rust leaves, expanding spec nodes, and adding fixtures."),
            ("/company/", "Company & Open-Core Boundary", "MIT/Apache-2.0 open core vs commercial products boundary (D-036, D-053)."),
            ("/sitemap/", "Site Directory", "Human-readable map of every static page, Field Guide chapter, and Workbench tool."),
        ]),
    ]

    pg_cards = []
    for gtitle, entries in page_groups:
        lis = "".join(
            f'<li><a href="{e(u)}"><b>{e(t)}</b></a> — <span class="muted">{e(desc)}</span></li>'
            for u, t, desc in entries
        )
        pg_cards.append(f'<div class="card"><h3>{e(gtitle)}</h3><ul class="clean">{lis}</ul></div>')

    ch_rows = "".join(
        f'<tr><td class="n">{t["order"]:02d}</td><td><a href="/guide/{e(t["slug"])}/"><b>{e(t["title"])}</b></a></td>'
        f'<td class="mono">{e(t["phase"])}</td><td class="mono"><small>{e(", ".join(t.get("crates", [])) or "spec tree")}</small></td></tr>'
        for t in topics
    )

    wb_cards = []
    for cat_name, tabs in WORKBENCH_DIRECTORY:
        lis = "".join(
            f'<li><a href="/guide/workbench/#{e(tid)}">{e(lbl)}</a> <span class="mono muted">#{e(tid)}</span></li>'
            for tid, lbl in tabs
        )
        wb_cards.append(f'<div class="card"><span class="tag">{len(tabs)} tools</span><h3>{e(cat_name)}</h3><ul class="clean">{lis}</ul></div>')

    total_pages = sum(len(entries) for _, entries in page_groups) + len(topics) + 1  # +1 for /404
    body = f"""
<section class="hero">
{fcf("§", "SITEMAP", f"{total_pages} PAGES", f"{wb_count} LIVE TOOLS")}
<h1>Site Directory &amp; Full Index</h1>
<p class="lead">Every public page, Executable Field Guide chapter, and Live Browser Workbench tool in one zero-JavaScript directory. Machine-readable endpoints: <a href="/sitemap.xml"><code>sitemap.xml</code></a> · <a href="/search-index.json"><code>search-index.json</code></a>.</p>
<div class="stats">
<div class="stat"><b>{total_pages}</b><small>built HTML pages</small></div>
<div class="stat"><b>{wb_count}</b><small>live browser WASM tools</small></div>
<div class="stat"><b>{len(topics)}</b><small>Executable Field Guide chapters</small></div>
<div class="stat"><b>{len(GLOSSARY_TERMS)}</b><small>clean-room glossary terms</small></div>
</div>
<div class="btns"><a class="btn primary" href="/guide/workbench/">Launch Live Workbench (Ctrl+K searches everything) →</a><a class="btn" href="/crates/">Crate Atlas</a><a class="btn" href="/glossary/">Glossary</a></div>
</section>
<section class="sheet" aria-labelledby="sm-pages-h">
{fcf("1", "PUBLIC PAGES", "ZERO JS OUTSIDE /GUIDE/")}
<h2 id="sm-pages-h">All site sections &amp; reference pages</h2>
<div class="two">{"".join(pg_cards)}</div>
</section>
<section class="sheet" aria-labelledby="sm-guide-h">
{fcf("2", "FIELD GUIDE", f"{len(topics)} CHAPTERS")}
<h2 id="sm-guide-h">All {len(topics)} Executable Field Guide chapters</h2>
<div class="tbl"><table><thead><tr><th>#</th><th>Chapter</th><th>Phase</th><th>Backed By Crates</th></tr></thead><tbody>{ch_rows}</tbody></table></div>
</section>
<section class="sheet" aria-labelledby="sm-wb-h">
{fcf("3", "LIVE WORKBENCH", f"{wb_count} TOOLS · 8 DISCIPLINES")}
<h2 id="sm-wb-h">All {wb_count} Live Browser Workbench tools</h2>
<div class="grid">{"".join(wb_cards)}</div>
<p class="muted">Zero JavaScript on this page (<code>script-src 'none'</code>). Press <code>Ctrl+K</code> or <code>/</code> inside the <a href="/guide/workbench/">Live Workbench</a> to jump across all {wb_count} tools, {len(topics)} chapters, {len(GLOSSARY_TERMS)} glossary terms, and public pages.</p>
</section>"""
    return page("/sitemap/", "Site Directory", f"Complete directory of all {total_pages} pages, {len(topics)} Executable Field Guide chapters, and {wb_count} Live Browser Workbench tools on Metrology Maven.", body, d)


def build_search_index(d: dict, apps: list[dict]) -> dict:
    """Build deterministic prefix-agnostic search-index/v1 JSON for Ctrl+K cross-site search.

    Every `url` is relative to site root (no leading `/`) so clients under any mount prefix
    (`/` or `/mirror/site/`) can join it with the directory of `data-search-index`.
    """
    ws = d["workspace_crates"]
    items: list[dict] = [
        {"title": "Home — Metrology Maven", "url": "./", "kind": "Page",
         "keywords": "home open source dimensional metrology overview wasm quickstart benchmarks"},
        {"title": "North Star Benchmarks (D-056)", "url": "benchmarks/", "kind": "Page",
         "keywords": "benchmarks scoreboard floors moonshots fid-northstar oracles performance contrast wcag"},
        {"title": "CLI, Verifier & MCP Quickstart", "url": "quickstart/", "kind": "Page",
         "keywords": "quickstart cli install build fid-slice fid-verify fid-guide-wasm fid-mcp commands"},
        {"title": "Executable Metrology Field Guide", "url": "guide/", "kind": "Page",
         "keywords": "field guide chapters interactive wasm labs field map d-054"},
        {"title": "App Family (Report, Inspect, Probe, Network)", "url": "apps/", "kind": "Page",
         "keywords": "apps report inspect probe network shared core"},
        {"title": "How Metrology Maven Is Built", "url": "how-it-works/", "kind": "Page",
         "keywords": "architecture spec tree five layers runtime safety provenance d-052"},
        {"title": f"Workspace Crate & Layer Atlas ({ws['total']} Crates)", "url": "crates/", "kind": "Page",
         "keywords": "crates layers.toml rust workspace dependencies fid-clarabel wasm closure atlas"},
        {"title": "Open Formats & Interoperability Matrix", "url": "formats/", "kind": "Page",
         "keywords": "formats qif 3.0 step ap242 iges stl obj e57 las dmis dxf r12 as9102 pdf 1.7 zip io"},
        {"title": "Trust, Determinism & Provenance", "url": "trust/", "kind": "Page",
         "keywords": "trust provenance determinism d0 d1 d2 d3 knp-1 dsse hash chain h1 h2 h3 fid-verify fid-profile"},
        {"title": "AI Agent & MCP Automation Guide", "url": "mcp/", "kind": "Page",
         "keywords": "mcp ai agents side effect classes r0 r1 i1 w1 w2 w3 x1 d1 m1 s1 a0 motion_tool_forbidden mcpbus"},
        {"title": f"Dimensional Metrology Glossary ({len(GLOSSARY_TERMS)} Terms)", "url": "glossary/", "kind": "Page",
         "keywords": "glossary definitions terms gdt uncertainty msa calibration standards"},
        {"title": "Live Project Status", "url": "status/", "kind": "Page",
         "keywords": "status domains spec leaves built open decisions coverage"},
        {"title": "Phase Roadmap (P0–P4)", "url": "roadmap/", "kind": "Page",
         "keywords": "roadmap phases p0 p1a p1b p2 p3 p4 launch-1 milestone"},
        {"title": "Contribute to Metrology Maven", "url": "contribute/", "kind": "Page",
         "keywords": "contribute pull requests rust leaves spec nodes fixtures dco"},
        {"title": "Company & Open-Core Boundary (D-053)", "url": "company/", "kind": "Page",
         "keywords": "company open core mit apache commercial boundary d-036 d-053"},
        {"title": "Site Directory & Full Sitemap", "url": "sitemap/", "kind": "Page",
         "keywords": "sitemap directory all pages chapters tools index"},
    ]
    for a in apps:
        items.append({
            "title": f"Metrology Maven {a['name']} ({a['phase']})",
            "url": f"apps/{a['slug']}/",
            "kind": "App",
            "keywords": f"app {a['slug']} {a['phase']} {a['workflow']} {' '.join(a['domains'])}".lower(),
        })
    for t in d["topics"]:
        items.append({
            "title": f"Ch. {t['order']:02d}: {t['title']}",
            "url": f"guide/{t['slug']}/",
            "kind": "Field Guide",
            "keywords": f"chapter {t['slug']} {t['phase']} {t['subtitle']} {' '.join(t.get('crates', []))}".lower(),
        })
    for g in sorted(GLOSSARY_TERMS, key=lambda x: x["term"].upper()):
        items.append({
            "title": g["term"],
            "url": f"glossary/#{g['id']}",
            "kind": "Glossary",
            "keywords": f"glossary {g['id']} {g['category']} {g['standard_ref']} {g['workbench_tab'] or ''}".lower(),
        })
    return {
        "schema": "search-index/v1",
        "site_revision": d["rev"],
        "items": items,
    }

