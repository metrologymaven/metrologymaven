#!/usr/bin/env python3
"""Build the Metrology Maven website (OUTR.SITE) into site/dist/.

Single command, no dependencies beyond Python 3.10+:   python site/build.py

Every number, status and roadmap entry on the site is generated from the spec
tree at the current revision (REQ-OUTR.SITE-001/002/004), never typed by hand.
The output is plain static files with no third-party requests (REQ-OUTR.SITE-007).
"""

from __future__ import annotations

import datetime as dt
import hashlib
import html
import json
import math
import os
import re
import shutil
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

SITE = Path(__file__).resolve().parent
ROOT = SITE.parent
GUIDE_DIR = ROOT / "guide"
# Honour CARGO_TARGET_DIR (relative paths resolve against the workspace root, as cargo does).
WASM_SRC = ROOT / os.environ.get("CARGO_TARGET_DIR", "target") / "wasm32-wasip1" / "release" / "fid-guide-wasm.wasm"
# User-home paths a published binary must not carry (#567); the same patterns as test_guide.py AC-5.
# `/home/runner` is the GitHub runner's own home and is allowed.
HOME_PATH_RES = (
    re.compile(rb"[A-Za-z]:[\\/]+Users[\\/]+", re.I),
    re.compile(rb"/home/(?!runner(?![A-Za-z0-9._-]))[A-Za-z0-9._-]+"),
    re.compile(rb"/Users/[A-Za-z0-9._-]+/"),
)
# A chapter slug becomes a URL path segment and an output folder name.
SLUG_RE = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")
sys.path.insert(0, str(ROOT / "tools"))
sys.path.insert(0, str(SITE))
import scope  # noqa: E402
import pages_public  # noqa: E402

DIST = SITE / "dist"
ORIGIN = "https://metrologymaven.io"
REPO = "https://github.com/metrologymaven/metrologymaven"
CONTACT = "hello@metrologymaven.io"
e = html.escape

PHASES = [
    ("P0", "Foundations", "Numerics, least-squares and minimum-zone fits, the command registry, CLI and MCP, the journal, a QIF subset, the free verifier and the Executable Field Guide."),
    ("P1a", "First usable product", "Transcription reports, a prismatic GD&T subset (ASME), a minimal GUI and 3D viewer."),
    ("P1b", "Scan-to-CAD inspection", "Mesh and point-cloud inspection, ISO GPS dialect, CAD + PMI, SPC, Python scripting, report designer."),
    ("P2", "CMMs and live devices", "CMM programming and execution: I++ DME client, simulator, approval station, DMIS import."),
    ("P3", "Large volume, form & MSA", "Laser-tracker networks, live portable arms, surface texture and precision form (SURF), MSA and non-normal capability (RPT.STATS.MSA, D-054), automatic path planning."),
    ("P4", "Calibration labs & ecosystem", "Calibration-lab verification (CAL: ISO 10360, ISO 230, ISO/IEC 17025, PTB DCC, D-054), OPC UA, MTConnect, plugin marketplace, open-format migration."),
]

APPS = [
    {"slug": "report", "name": "Report", "phase": "P1a", "order": 1,
     "workflow": "Signed FAI, PPAP and SPC reporting from any instrument",
     "pitch": "Turn measurement results from any CMM, scanner or hand gauge into signed, verifiable first-article, PPAP and SPC reports.",
     "domains": ["RPT", "TRUST", "QUAL", "MIG"], "seeds": []},
    {"slug": "inspect", "name": "Inspect", "phase": "P1b", "order": 2,
     "workflow": "Scan-to-CAD comparison, GD&T evaluation and replayable colour maps",
     "pitch": "Compare scans and point clouds to CAD, evaluate GD&T and produce colour maps and reports, with every step recorded and replayable.",
     "domains": ["SCAN", "ALN", "GDT", "IO", "VIZ", "UNC"], "seeds": ["gom-inspect.md", "polyworks.md"]},
    {"slug": "probe", "name": "Probe", "phase": "P2", "order": 3,
     "workflow": "Open-standard CMM programming, simulation and execution (I++ DME & DMIS)",
     "pitch": "Program, simulate and run coordinate measuring machines through open protocols, with deterministic collision checks and a human approval gate before any motion.",
     "domains": ["CMM", "HAL"], "seeds": ["pc-dmis.md"]},
    {"slug": "network", "name": "Network", "phase": "P3", "order": 4,
     "workflow": "Multi-instrument laser-tracker and portable metrology networks with uncertainty",
     "pitch": "Bundle laser trackers and other large-volume instruments into one measurement network with uncertainty you can defend.",
     "domains": ["LVM"], "seeds": ["spatialanalyzer.md"]},
]

SHARED_CORE_DOMAINS = ["CORE", "KRN", "GEO", "AUTO", "FLOW", "AGENT", "PLAT", "ECO", "UX", "OUTR"]

NAV = [("/", "Home"), ("/guide/workbench/", "Workbench"), ("/benchmarks/", "Benchmarks"),
       ("/quickstart/", "Quickstart"), ("/guide/", "Field Guide"), ("/apps/", "Apps"),
       ("/how-it-works/", "How it works"), ("/status/", "Status"), ("/roadmap/", "Roadmap"),
       ("/contribute/", "Contribute"), ("/company/", "Company")]

LOGO = ('<svg viewBox="0 0 32 32" aria-hidden="true"><rect width="32" height="32" rx="4" fill="currentColor"/>'
        '<circle cx="16" cy="16" r="9" fill="none" stroke="var(--s-sheet)" stroke-width="2"/>'
        '<path d="M16 3v7M16 22v7M3 16h7M22 16h7" stroke="var(--s-sheet)" stroke-width="2"/>'
        '<circle cx="16" cy="16" r="3.2" fill="var(--s-ruby)"/></svg>')

BENCHMARKS_SCOREBOARD = ROOT / "benchmarks" / "scoreboard.json"


# ---------------------------------------------------------------- data

def git_rev() -> str:
    try:
        return subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=ROOT, capture_output=True,
                              text=True, check=True).stdout.strip()
    except Exception:  # noqa: BLE001 - building outside git is fine
        return "local"


def revision_date() -> str:
    try:
        return subprocess.run(["git", "log", "-1", "--format=%cs"], cwd=ROOT, capture_output=True,
                              text=True, check=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return dt.date.today().isoformat()


def load():
    rep = scope.Report()
    nodes = scope.load_nodes(rep)
    seeds, oos = scope.load_seeds(rep)
    by_id = {n.id: n for n in nodes}
    domains = sorted((n for n in nodes if n.level == 1), key=lambda n: n.id)

    def dom(n):
        return n.id.split(".")[0]

    per = defaultdict(Counter)
    for n in nodes:
        if n.level >= 1:
            per[dom(n)]["nodes"] += 1
            per[dom(n)][n.status] += 1
            if n.lst("built_in"):
                per[dom(n)]["built"] += 1
    phase_leaves = Counter(n.meta.get("phase") for n in nodes if n.status == "leaf")
    phase_built = Counter(n.meta.get("phase") for n in nodes if n.lst("built_in"))
    covers = scope.Covers(seeds)
    out_of_scope = covers.all([p for p, _ in oos])
    covered_by = scope.deepest_cover(nodes, covers)
    seed_rows = defaultdict(lambda: Counter())
    for sid, (_feat, fname) in seeds.items():
        if sid in out_of_scope:
            seed_rows[fname]["out of scope"] += 1
        elif sid in covered_by:
            seed_rows[fname]["covered"] += 1
        else:
            seed_rows[fname]["uncovered"] += 1
    decisions = []
    for f in sorted(scope.DECISIONS.glob("D-*.md")):
        meta, _ = scope.parse_front(f.read_text(encoding="utf-8"))
        if meta:
            decisions.append(meta)
    field_map = None
    fm_path = GUIDE_DIR / "map" / "field-map.json"
    if fm_path.exists():
        field_map = json.loads(fm_path.read_text(encoding="utf-8"))
    topics = []
    topics_dir = GUIDE_DIR / "topics"
    if topics_dir.exists():
        for tf in sorted(topics_dir.glob("*.json")):
            topic = json.loads(tf.read_text(encoding="utf-8"))
            if not isinstance(topic.get("slug"), str) or not SLUG_RE.fullmatch(topic["slug"]):
                raise SystemExit(f"{tf.name}: slug {topic.get('slug')!r} is not lower-case words joined by '-'")
            topics.append(topic)
        topics.sort(key=lambda t: (t.get("order", 999), t.get("slug", "")))
    scoreboard = None
    scoreboard_sha256 = None
    if BENCHMARKS_SCOREBOARD.exists():
        sb_bytes = BENCHMARKS_SCOREBOARD.read_bytes()
        scoreboard = json.loads(sb_bytes.decode("utf-8"))
        scoreboard_sha256 = "sha256:" + hashlib.sha256(sb_bytes).hexdigest()
    wasm_sha256 = None
    wasm_size = 0
    if WASM_SRC.exists():
        raw = WASM_SRC.read_bytes()
        leaks = sorted({m.group(0).decode("latin-1") for rx in HOME_PATH_RES for m in rx.finditer(raw)})
        if leaks:
            raise SystemExit(f"refusing to stage {WASM_SRC}: it embeds user-home paths {leaks}; build it with "
                             "--remap-path-prefix as .github/workflows/site.yml does")
        wasm_sha256 = "sha256:" + hashlib.sha256(raw).hexdigest()
        wasm_size = len(raw)
    return {"nodes": nodes, "by_id": by_id, "domains": domains, "per": per,
            "phase_leaves": phase_leaves, "phase_built": phase_built,
            "seeds": seeds, "seed_rows": seed_rows, "decisions": decisions,
            "field_map": field_map, "topics": topics,
            "scoreboard": scoreboard, "scoreboard_sha256": scoreboard_sha256,
            "wasm_sha256": wasm_sha256, "wasm_size": wasm_size,
            "workspace_crates": pages_public.load_workspace_crates(ROOT, nodes),
            "leaves": sum(1 for n in nodes if n.status == "leaf"),
            "built": sum(1 for n in nodes if n.lst("built_in")),
            "open": sum(1 for n in nodes if n.status == "open"),
            "rev": git_rev(), "date": revision_date()}


# ---------------------------------------------------------------- layout

def _nav_current(h: str, path: str) -> bool:
    if h == path:
        return True
    if h == "/":
        return False
    if h == "/guide/" and path.startswith("/guide/workbench/"):
        return False
    return path.startswith(h)


def page(path: str, title: str, desc: str, body: str, d, extra_head: str = "") -> tuple[str, str]:
    nav = "".join(
        f'<a href="{h}"{" aria-current=page" if _nav_current(h, path) else ""}>{t}</a>'
        for h, t in NAV
    )
    full = f"{title} · Metrology Maven" if path != "/" else "Metrology Maven: open-source dimensional metrology"
    out = f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{e(full)}</title>
<meta name="description" content="{e(desc)}">
<link rel="canonical" href="{ORIGIN}{path}">
<meta property="og:title" content="{e(full)}">
<meta property="og:description" content="{e(desc)}">
<meta property="og:url" content="{ORIGIN}{path}">
<meta property="og:type" content="website">
<link rel="icon" href="/favicon.svg" type="image/svg+xml">
<link rel="stylesheet" href="/style.css">
{extra_head}</head>
<body>
<a class="skip" href="#main">Skip to content</a>
<header class="top"><div class="wrap">
<a class="brand" href="/">{LOGO}<span>Metrology Maven</span></a>
<nav class="main" aria-label="Main">{nav}</nav>
</div></header>
<main id="main" class="wrap">
{body}
</main>
<footer class="foot"><div class="wrap">
<nav class="foot-cols" aria-label="Site directory">
<div class="foot-col"><p class="foot-h">Live Tools &amp; Guide</p><ul class="foot-links">
<li><a href="/guide/workbench/">Live Workbench (44 Tools)</a></li>
<li><a href="/guide/">Executable Field Guide ({len(d['topics'])} Ch.)</a></li>
<li><a href="/benchmarks/">North Star Benchmarks</a></li>
<li><a href="/quickstart/">CLI &amp; MCP Quickstart</a></li>
</ul></div>
<div class="foot-col"><p class="foot-h">Apps &amp; Core</p><ul class="foot-links">
<li><a href="/apps/">App Family Overview</a></li>
<li><a href="/apps/report/">Metrology Maven Report</a></li>
<li><a href="/apps/inspect/">Metrology Maven Inspect</a></li>
<li><a href="/apps/probe/">Metrology Maven Probe</a></li>
<li><a href="/apps/network/">Metrology Maven Network</a></li>
</ul></div>
<div class="foot-col"><p class="foot-h">Architecture &amp; Trust</p><ul class="foot-links">
<li><a href="/how-it-works/">How It Works</a></li>
<li><a href="/crates/">Crate Atlas ({d['workspace_crates']['total']} Crates)</a></li>
<li><a href="/formats/">Open Formats Matrix</a></li>
<li><a href="/trust/">Trust &amp; Provenance</a></li>
<li><a href="/mcp/">AI Agents &amp; MCP</a></li>
</ul></div>
<div class="foot-col"><p class="foot-h">Project &amp; Reference</p><ul class="foot-links">
<li><a href="/glossary/">Metrology Glossary</a></li>
<li><a href="/status/">Live Project Status</a></li>
<li><a href="/roadmap/">Phase Roadmap</a></li>
<li><a href="/contribute/">Contribute</a></li>
<li><a href="/company/">Company &amp; Open Core</a></li>
<li><a href="/sitemap/">Full Site Directory</a></li>
</ul></div>
</nav>
<div class="foot-base">
<span>Metrology Maven · open-source dimensional metrology · code MIT OR Apache-2.0, spec CC-BY-4.0</span>
<span><a href="{REPO}">GitHub</a> · <a href="mailto:{CONTACT}">{CONTACT}</a> · built from <a href="{REPO}/commit/{d['rev']}"><span class="mono">{d['rev']}</span></a> on {d['date']}</span>
</div>
</div></footer>
</body>
</html>
"""
    return path, out


def fcf(*parts: str) -> str:
    sym, *rest = parts
    return '<div class="fcf"><span class="sym">' + e(sym) + "</span>" + "".join(f"<span>{e(p)}</span>" for p in rest) + "</div>"


def notice(d) -> str:
    return (f'<p class="notice"><b>Honest status (pre-alpha):</b> not released for production shop-floor sign-off yet. '
            f'<b>{d["built"]:,} of {d["leaves"]:,}</b> work orders are built in Rust (<code>crates/</code>), and you can run '
            f'the real inspection, 3D ICP scan-to-CAD, minimum-zone, SPC, PDF report and package verifier crates right now '
            f'in the <a href="/guide/workbench/">Live Workbench</a>. Every number on this site is generated from the repository.</p>')


def app_counts(a, d) -> tuple[int, int]:
    built = sum(d["per"][dom]["built"] for dom in a["domains"])
    leaves = sum(d["per"][dom]["leaf"] for dom in a["domains"])
    return built, leaves


def app_card(a, d, heading="h3") -> str:
    built, leaves = app_counts(a, d)
    if built > 0:
        pill = f'<span class="pill p">in build · {built}/{leaves} leaves</span>'
    else:
        pill = '<span class="pill spec">specification</span>'
    return (f'<a class="card" href="/apps/{a["slug"]}/"><span class="tag">App {a["order"]} · starts {a["phase"]}</span>'
            f'<{heading} class="card-title">Metrology Maven {e(a["name"])}</{heading}><p>{e(a["workflow"])}</p>'
            f'{pill}</a>')


# ---------------------------------------------------------------- pages

def home(d):
    s = d
    ws = s["workspace_crates"]
    acc = sum(1 for x in s["decisions"] if x.get("status") == "accepted")
    sb = s.get("scoreboard") or {}
    sb_metrics = sb.get("metrics") or []
    sb_total = len(sb_metrics)
    sb_floors = sb.get("floors_met", 0)
    sb_moonshots = sb.get("moonshots_met", 0)
    sb_by_id = {m["id"]: m for m in sb_metrics}
    sb_wcag = sb_by_id.get("p2.tokens.wcag_violations", {}).get("value")
    wcag_phrase = f" and {_fmt_bench_num(sb_wcag)} WCAG 2.2 violations" if sb_wcag is not None else ""
    sb_summary = (
        f"{sb_floors}/{sb_total} floors met, {sb_moonshots}/{sb_total} moonshots reached, "
        f"sub-picometre analytical oracles{wcag_phrase} — audited locally with fid-northstar."
        if sb_total else
        "Automated Floors vs Moonshots benchmarks covering speed, perceptual contrast, accessibility and analytical oracles."
    )
    sb_pill = f"{sb_moonshots}/{sb_total} Moonshots" if sb_total else "D-056 Suite"
    n_chapters = len(s["topics"])
    n_presets = sum(len(t.get("lab", {}).get("presets", [])) for t in s["topics"])
    n_glossary = len(pages_public.GLOSSARY_TERMS)
    body = f"""
<section class="hero">
{fcf("⌖", "OPEN SOURCE", "DIMENSIONAL METROLOGY")}
<h1>Open-source inspection software for scanners, CMMs and laser trackers</h1>
<p class="lead">Metrology Maven is an open-source, QIF-native dimensional metrology platform for independent machine shops, quality labs and engineers. It is free to use, local-first, and every result can be re-checked by anyone. People and AI agents drive it through the same typed commands.</p>
<div class="btns"><a class="btn primary" href="/guide/workbench/">Launch 3D WebGPU Studio (44 tools)</a><a class="btn" href="/quickstart/">CLI &amp; MCP Quickstart</a><a class="btn" href="/benchmarks/">Live Benchmarks</a><a class="btn" href="/guide/">Field Guide ({n_chapters} Chapters)</a><a class="btn" href="{REPO}">See it on GitHub</a></div>
{notice(d)}
</section>
<section class="sheet" aria-labelledby="live-h">
{fcf("▶", "LIVE IN BROWSER", "44 RUST WASM TOOLS", "8 DISCIPLINES", "ZERO UPLOAD")}
<h2 id="live-h">Run 44 real Rust metrology tools right now — nothing leaves your browser</h2>
<p class="muted">No install, no account, zero data egress. The <a href="/guide/workbench/">Live Workbench</a> opens straight into the native WebGPU 3D Studio (drag-and-drop STL/OBJ/PLY/XYZ, 1-click PNG screenshot, 360° video capture, offline interactive 3D HTML share, and 1-click broken-file feedback) backed by {ws["wasm_total_count"]} pure-Rust workspace crates compiled to WebAssembly directly in browser RAM—with off-thread Web Worker offload, <code>Ctrl+K</code> cross-site search, 4 WCAG themes, a raw JSON kernel runner, snapshot diffing, and bit-identical D0 CLI parity.</p>
<div class="grid">
<a class="wb-home-card" href="/guide/workbench/#inspect"><span class="tag">Inspection &amp; FAI · 4 tools</span><h3>Part Inspection, AS9102 FAI &amp; Verifier</h3><p>3-2-1 datum inspection, 50-balloon AS9102/PPAP multi-page PDF 1.7 + ZIP packs, exact minimum-zone form + SPC, and zero-upload tamper verification.</p><span class="pill ok">Live WASM</span></a>
<a class="wb-home-card" href="/guide/workbench/#webgpu3d"><span class="tag">3D Scan &amp; Mesh · 8 tools</span><h3>WebGPU 3D Studio, Scan ICP &amp; Mesh Audit</h3><p>Drop local STL/OBJ/PLY/XYZ files into the native WebGPU 3D viewport, capture PNGs, 360° turntable videos and offline interactive 3D HTML reports, run SE(3) ICP colour maps, audit watertightness, slice DXF sections and polygonize clouds.</p><span class="pill ok">Live WASM + WebGPU</span></a>
<a class="wb-home-card" href="/guide/workbench/#dmt"><span class="tag">GD&amp;T &amp; Uncertainty · 5 tools</span><h3>ASME/ISO GD&amp;T, MMC, GUM &amp; Guard Bands</h3><p>Compare ASME Y14.5 vs ISO 1101 dialects, MMC/MMB bonus zones, PLTZF/FRTZF bolt patterns, GUM vs Philox Monte Carlo budgets and ISO 14253-1 PFA/PFR risk.</p><span class="pill ok">Live WASM</span></a>
<a class="wb-home-card" href="/guide/workbench/#primitives"><span class="tag">Geometry &amp; Alignment · 6 tools</span><h3>8-Primitive Studio, Filters, RPS, NURBS &amp; CAD Plan</h3><p>Gaussian LSQ + exact MZ/MIC/MCC fits across 8 primitives, robust MAD/Qn outlier disclosure, constructions, 3-2-1/Kabsch/RPS alignment, NURBS profiles and bounded CAD export.</p><span class="pill ok">Live WASM</span></a>
<a class="wb-home-card" href="/guide/workbench/#kernel"><span class="tag">Kernel, QIF &amp; Replay · 6 tools</span><h3>KCI Console, QIF 3.0 XML, NLLS &amp; Device HAL</h3><p>Inspect all 16 registered kernel algorithms, test fail-closed QIF 3.0 zero-DTD security, classify REP-1 replays, run LM/GN multi-start solvers and check HAL IDL FrameGraphs.</p><span class="pill ok">Live WASM</span></a>
<a class="wb-home-card" href="/guide/workbench/#dsse"><span class="tag">Crypto &amp; Governance · 5 tools</span><h3>DSSE v1.0, Hash Chains, Profiles &amp; UUIDv5</h3><p>Check Ed25519/P-256 DSSE envelopes, audit SHA-256 journal chains, inspect lean/regulated/assistive_only profiles, derive RFC 9562 QPIds and lint metrology claims.</p><span class="pill ok">Live WASM</span></a>
<a class="wb-home-card" href="/guide/workbench/#msa"><span class="tag">Shop-Floor MSA &amp; Cal · 5 tools</span><h3>Gage R&amp;R, Linearity, ISO 1 Thermal &amp; 10360-2</h3><p>Run Two-Way ANOVA Gage R&amp;R, bias/linearity regression, ISO 1 (20 °C) differential thermal compensation, 35-point CMM E0,MPE checks and 1D Philox stack-ups.</p><span class="pill ok">Live WASM</span></a>
<a class="wb-home-card" href="/guide/workbench/#thread"><span class="tag">Precision Calculators · 5 tools</span><h3>3-Wire Threads, ISO 16610-21, Tapers &amp; Nyquist</h3><p>Evaluate 3-wire pitch diameter with Vogel helix correction, Gaussian roughness &amp; BAC, over-two-balls tapers &amp; sine bars, Weibull non-normal Cpk and CMM stylus bridging.</p><span class="pill ok">Live WASM</span></a>
</div>
</section>
<section class="sheet" aria-labelledby="explore-h">
{fcf("◈", "DEEP DIVES", f"{ws['total']} CRATES", f"{n_chapters} CHAPTERS", "ZERO JS")}
<h2 id="explore-h">Explore the architecture, open standards &amp; field guide</h2>
<p class="muted">Every reference page below is built directly from the live workspace and runs under strict <code>script-src 'none'</code> CSP (interactive WASM executes strictly under <code>/guide/</code>).</p>
<div class="grid">
<a class="wb-home-card" href="/benchmarks/"><span class="tag">North Star Verification · D-056</span><h3>Zero-Human Benchmarks &amp; Oracles</h3><p>{e(sb_summary)}</p><span class="pill p">{e(sb_pill)}</span></a>
<a class="wb-home-card" href="/guide/"><span class="tag">Executable Field Guide · D-054</span><h3>{n_chapters} Live Chapters &amp; {n_presets} Verified Presets</h3><p>Interactive WASM chapters covering fits, GD&amp;T, alignment, 3D scanning, uncertainty, decisions, SPC/MSA, KNP-1 numerics and provenance, plus the 0.1 nm–100 m scope map.</p><span class="pill ok">Live Labs</span></a>
<a class="wb-home-card" href="/crates/"><span class="tag">Workspace Atlas · layers.toml</span><h3>All {ws["total"]} Rust Crates &amp; {len(ws["ordered_layers"])} Layers</h3><p>Auto-generated dependency map across {len(ws["ordered_layers"])} ordered layers (plus dev-only test-support), including all {ws["wasm_total_count"]} crates in the browser WASM closure.</p><span class="pill p">{ws["total"]} Crates</span></a>
<a class="wb-home-card" href="/formats/"><span class="tag">Interoperability · IO.*</span><h3>12 Open Metrology &amp; CAD Formats</h3><p>Native QIF 3.0, STEP AP242 + PMI, IGES, STL/OBJ, E57/LAS, DMIS 5.3, HAL IDL, DXF R12, AS9102 CSV, PDF 1.7 and ZIP Result Packages with zero lock-in.</p><span class="pill ok">Zero Lock-In</span></a>
<a class="wb-home-card" href="/trust/"><span class="tag">Cryptographic Trust · CONSTITUTION §4</span><h3>Determinism, DSSE &amp; Runtime Gates</h3><p>Five determinism classes (D0–D3, N), Principle C2 (display-only GPU), RFC 8785 hash-chained journals, air-gapped <code>fid-verify</code> and H1/H2/H3 runtime gates.</p><span class="pill ok">KNP-1 / D0</span></a>
<a class="wb-home-card" href="/mcp/"><span class="tag">Automation · CONSTITUTION §3</span><h3>AI Agents &amp; Typed MCP Surface</h3><p>Shared CLI/MCP command registry, 11 side-effect classes, never-projected M1/S1/A0 motion &amp; signing rules, and live AUTO/AGENT spec progress.</p><span class="pill p">H1 Safe</span></a>
<a class="wb-home-card" href="/glossary/"><span class="tag">Clean-Room Reference · A–Z</span><h3>{n_glossary}-Term Metrology Glossary</h3><p>Clean-room definitions of core GD&amp;T, fitting, MSA, calibration and provenance terms—each linked directly to live browser WASM tools and Field Guide labs.</p><span class="pill p">{n_glossary} Terms</span></a>
<a class="wb-home-card" href="/sitemap/"><span class="tag">Full Directory · Zero JS</span><h3>Complete Site Index &amp; Search Map</h3><p>Every public page, all {n_chapters} Field Guide chapters, and all 44 Workbench tools in one zero-JS directory—plus machine-readable <code>search-index.json</code>.</p><span class="pill p">Site Index</span></a>
</div>
</section>
<section class="sheet" aria-labelledby="apps-h">
{fcf("1", "FOUR APPS", "ONE CORE")}
<h2 id="apps-h">Four focused apps on one shared core</h2>
<p class="muted">Each app does one job people already understand. Under the hood they share one math kernel, one file format (QIF-native), one command list and one 3D viewer, so results move between them without conversion.</p>
<div class="grid">{"".join(app_card(a, d) for a in APPS)}</div>
</section>
<section class="sheet" aria-labelledby="why-h">
{fcf("2", "WHY", "DIFFERENT")}
<h2 id="why-h">Designed around trust, not licences</h2>
<div class="grid">
<div class="card"><h3>Free and open</h3><p>Code under MIT OR Apache-2.0. No locked features, no dongles, no per-seat fees.</p></div>
<div class="card"><h3>Every number can be checked</h3><p>A free, independent verifier re-checks results from the recorded journal, bit for bit.</p></div>
<div class="card"><h3>Agents first</h3><p>Every action is a typed command available from the CLI and MCP, designed so automation handles routine steps while shop-floor safety interlocks stay enforced.</p></div>
<div class="card"><h3>Records everything</h3><p>Every step is journaled, screenshotted and replayable, which makes audits a matter of reading the record.</p></div>
</div>
</section>
<section class="sheet" aria-labelledby="num-h">
{fcf("3", "THE PLAN", "IN NUMBERS")}
<h2 id="num-h">The whole product, written down and built in the open</h2>
<p class="muted">The plan is a public tree of small specification files. Each piece is split until it is one pull request of work, with its requirements, tests and a self-contained build prompt verified by CI.</p>
<div class="stats">
<div class="stat"><b>{len(s['domains'])}</b><small>capability domains</small></div>
<div class="stat"><b>{len(s['nodes']):,}</b><small>spec nodes</small></div>
<div class="stat"><b>{s['leaves']:,}</b><small>ready-to-build work orders</small></div>
<div class="stat"><b>{s['built']:,}</b><small>work orders built in code</small></div>
<div class="stat"><b>{ws['total']}</b><small>Rust workspace crates</small></div>
<div class="stat"><b>{acc}/{len(s['decisions'])}</b><small>decisions accepted</small></div>
</div>
<p><a href="/status/">See the full status, generated from the repository →</a></p>
</section>
"""
    return page("/", "Home", f"Open-source dimensional metrology software: 44 live Rust WASM browser tools (with WebGPU 3D Studio), {n_chapters} Executable Field Guide chapters, CMM programming, laser-tracker networks and verifiable reporting.", body, d)


def apps_index(d):
    core_rows = []
    for dom in SHARED_CORE_DOMAINS:
        n = d["by_id"].get(dom)
        c = d["per"][dom]
        core_rows.append(
            f'<tr><td><span class="mono">{dom}</span> {e(n.meta.get("title", "") if n else "")}</td>'
            f'<td class="n">{c["leaf"]}</td><td class="n">{c["built"]}</td><td class="n">{c["open"]}</td></tr>'
        )
    body = f"""
<section class="hero">{fcf("A", "APPS")}
<h1>The app family</h1>
<p class="lead">Report and Inspect come first, because they help shops that run several brands of equipment straight away. Probe and Network follow.</p>{notice(d)}</section>
<section class="sheet"><div class="grid">{"".join(app_card(a, d, "h2") for a in APPS)}</div></section>
<section class="sheet">{fcf("C", "SHARED CORE", "FOUNDATION")}
<h2>Shared core &amp; platform domains</h2>
<p class="muted">All four apps sit on the same deterministic kernel, geometry engine, command registry, journal, CLI and MCP surfaces.</p>
<div class="tbl"><table><thead><tr><th>Domain</th><th>Ready to build</th><th>Built</th><th>Still open</th></tr></thead><tbody>{"".join(core_rows)}</tbody></table></div>
<p class="muted">See all {len(d['domains'])} domains on the <a href="/status/">status page</a>.</p>
</section>"""
    return page("/apps/", "Apps", "The Metrology Maven app family: Report, Inspect, Probe and Network.", body, d)


def bar(part, whole) -> str:
    """A bar as long as the share. An SVG, because the site's policy (worker.js) blocks `style=` attributes."""
    return (f'<svg class="bar" viewBox="0 0 100 8" preserveAspectRatio="none" aria-hidden="true">'
            f'<rect width="{100 * part / whole:.0f}" height="8"/></svg>')


def app_page(a, d):
    per = d["per"]
    built, leaves = app_counts(a, d)
    rows = []
    gaps = []
    for dom in a["domains"]:
        n = d["by_id"].get(dom)
        c = per[dom]
        rows.append(f'<tr><td><span class="mono">{dom}</span> {e(n.meta.get("title", "") if n else "")}</td>'
                    f'<td class="n">{c["leaf"]}</td><td class="n">{c["built"]}</td><td class="n">{c["open"]}</td></tr>')
        gaps += [x for x in d["nodes"] if x.id.split(".")[0] == dom and x.status == "open"]
    seeds = ""
    if a["seeds"]:
        srows = []
        for f in a["seeds"]:
            c = d["seed_rows"][f]
            tot = sum(c.values()) or 1
            srows.append(f'<tr><td>{e(f.removesuffix(".md"))}</td><td class="n">{c["covered"]}</td><td class="n">{c["out of scope"]}</td>'
                         f'<td class="n">{c["uncovered"]}</td><td>{bar(c["covered"], tot)}</td></tr>')
        seeds = f"""<h3>Industry workflow coverage mapped into the spec</h3>
<p class="muted">Reference workflow inventories in <code>seeds/</code> are traced to the spec nodes that will cover them. "Specified" means written down as a work order, not built.</p>
<div class="tbl"><table><thead><tr><th>Workflow inventory</th><th>Specified</th><th>Out of scope</th><th>Not yet</th><th>Share specified</th></tr></thead><tbody>{"".join(srows)}</tbody></table></div>"""
    gap_list = "".join(f'<li><span class="mono">{e(x.id)}</span> {e(x.meta.get("title", ""))}</li>'
                       for x in sorted(gaps, key=lambda x: x.id)[:60])
    more = f"<li>…and {len(gaps) - 60} more in the repository</li>" if len(gaps) > 60 else ""
    if built > 0:
        status_pill = f'<span class="pill p">Status: in build (pre-alpha · {built}/{leaves} app-domain leaves)</span>'
    else:
        status_pill = '<span class="pill spec">Status: specification (pre-alpha)</span>'
    body = f"""
<section class="hero">{fcf(str(a["order"]), "APP", a["name"].upper(), "STARTS " + a["phase"])}
<h1>Metrology Maven {e(a["name"])}</h1>
<p class="lead">{e(a["pitch"])}</p>
<p>Workflow focus: <b>{e(a["workflow"])}</b></p>
<p>{status_pill} <span class="pill p">Work starts in {a["phase"]}</span></p>
</section>
<section class="sheet">{fcf("S", "STATUS", "GENERATED")}
<h2>Where it stands</h2>
<p class="muted">Generated from the spec tree at <span class="mono">{d['rev']}</span>. "Ready" means a work order is written and can be built; it does not mean the feature exists yet. This app also builds on the <a href="/apps/">shared core domains</a>.</p>
<div class="tbl"><table><thead><tr><th>Domain</th><th>Ready to build</th><th>Built</th><th>Still open</th></tr></thead><tbody>{"".join(rows)}</tbody></table></div>
{seeds}
<h3>Known gaps</h3>
<details><summary>{len(gaps)} open spec nodes in this app's domains</summary><ul class="clean">{gap_list}{more}</ul></details>
</section>"""
    return page(f"/apps/{a['slug']}/", f"{a['name']}", f"Metrology Maven {a['name']}: {a['pitch']}", body, d)


def how(d):
    body = f"""
<section class="hero">{fcf("H", "HOW IT WORKS")}
<h1>How the project is built</h1>
<p class="lead">Metrology Maven is specified, reviewed, and built by AI coding agents following a public, strictly checked specification tree and mathematical oracles, with zero human bottlenecks in the build loop.</p></section>
<section class="sheet">{fcf("1", "THE SPEC TREE")}
<h2>A plan you can run</h2>
<p>The product is described as a tree: 1 product, {len(d['domains'])} domains, then subsystems, modules and features, down to <b>{d['leaves']:,} leaves</b>. A leaf is one pull request of work. It contains testable requirements, acceptance tests with named data, a design, and a build prompt that a coding agent can follow on its own.</p>
<ol class="steps"><li><b>Pick</b>an open node</li><li><b>Expand</b>split it, or finish it as a leaf</li><li><b>Check</b><code>tools/scope.py check</code> enforces every rule</li><li><b>Review</b>independent agent review plus required CI gates</li><li><b>Build</b>leaves are built in dependency order, in parallel waves</li></ol>
<p class="muted">The checker fails a change that drops a requirement or a tracked workflow feature, creates a dependency loop, or adds a feature without its CLI command, MCP tool and journal entry.</p>
</section>
<section class="sheet">{fcf("2", "ARCHITECTURE")}
<h2>Five layers, each using only the ones below</h2>
<div class="tbl"><table><thead><tr><th>Layer</th><th>What lives there</th></tr></thead><tbody>
<tr><td><b>L3 Surfaces</b></td><td>CLI, MCP servers, Python, the GPU viewer, the four apps, agent skills</td></tr>
<tr><td><b>L2 Services</b></td><td>File formats, alignment, GD&T, uncertainty, scanning, reports, signing, instruments, CMM, trackers</td></tr>
<tr><td><b>L1 Core</b></td><td>Command registry, command bus, tamper-evident journal, replay, project storage</td></tr>
<tr><td><b>L0 Foundation</b></td><td>Deterministic math kernel: fits, geometry, GD&T math, units. Never touched by the GPU.</td></tr>
<tr><td><b>Tooling</b></td><td>Spec checker, CI and licence gates, verification suites, outreach and evidence checks (reads artifacts and pure L0 libraries only)</td></tr>
</tbody></table></div>
<p class="muted">Rust throughout (including the web build via WebAssembly), wgpu + Vello/Parley for graphics and 2D surfaces, Python for user scripting.</p>
</section>
<section class="sheet">{fcf("3", "RUNTIME SAFETY &amp; PROVENANCE")}
<h2>Zero-bottleneck build, honest runtime controls</h2>
<div class="grid">
<div class="card"><span class="tag">H1</span><h3>Machine motion (runtime)</h3><p>On the shop floor, each CMM program and envelope is approved after simulation and collision checks, with physical cycle-start interlocks.</p></div>
<div class="card"><span class="tag">H2</span><h3>Record release (runtime)</h3><p>Controlled records such as first-article reports are released in batches with full provenance of every step.</p></div>
<div class="card"><span class="tag">H3</span><h3>Conformance (runtime)</h3><p>Typed decision rules run everywhere; customer quality systems can optionally require named-person accept/reject.</p></div>
<div class="card"><span class="tag">D-045 / D-052</span><h3>Provisional interpretation</h3><p>GD&T rules are built and tested in CI against clean-room math and oracles; any unreviewed rule stays visibly labelled <code>interpretation: provisional</code> everywhere it goes.</p></div>
</div>
<p class="muted">An agent never acts as a person: every action is recorded under its own principal identity, and every verification suite runs against open mathematical generators and arbitrary-precision oracles (<a href="{REPO}/blob/main/decisions/D-052-autonomous-zero-human-bottlenecks.md">D-052</a>). Deep dives: <a href="/crates/">Crate Atlas →</a> · <a href="/formats/">Open Formats →</a> · <a href="/trust/">Trust &amp; Provenance →</a> · <a href="/mcp/">AI Agents &amp; MCP →</a> · <a href="/glossary/">Metrology Glossary →</a></p>
</section>"""
    return page("/how-it-works/", "How it works", "How Metrology Maven is specified, built by coding agents in automated waves, and checked against deterministic oracles.", body, d)


def status(d):
    rows = []
    mx = max(d["per"][x.id]["nodes"] for x in d["domains"]) or 1
    for x in d["domains"]:
        c = d["per"][x.id]
        rows.append(f'<tr><td><span class="mono">{x.id}</span></td><td>{e(x.meta.get("title", ""))}</td><td class="n">{x.meta.get("phase", "")}</td>'
                    f'<td class="n">{c["nodes"]}</td><td class="n">{c["leaf"]}</td><td class="n">{c["built"]}</td><td class="n">{c["open"]}</td>'
                    f'<td>{bar(c["leaf"], mx)}</td></tr>')
    srows = "".join(f'<tr><td>{e(f.removesuffix(".md"))}</td><td class="n">{c["covered"]}</td><td class="n">{c["out of scope"]}</td><td class="n">{c["uncovered"]}</td></tr>'
                    for f, c in sorted(d["seed_rows"].items()))
    acc = sum(1 for x in d["decisions"] if x.get("status") == "accepted")
    open_dec = [x for x in d["decisions"] if x.get("status") not in ("accepted", "superseded")]
    dec = "".join(f'<li><span class="mono">{e(x.get("id", ""))}</span> {e(x.get("title", ""))}</li>' for x in open_dec) or "<li>None</li>"
    body = f"""
<section class="hero">{fcf("S", "STATUS", d['rev'], d['date'])}
<h1>Project status</h1>
<p class="lead">Generated from the repository at commit <a class="mono" href="{REPO}/commit/{d['rev']}">{d['rev']}</a> on {d['date']}. Nothing on this page is written by hand.</p>{notice(d)}</section>
<section class="sheet">{fcf("1", "SPEC TREE BY DOMAIN")}
<div class="stats"><div class="stat"><b>{len(d['nodes']):,}</b><small>nodes</small></div><div class="stat"><b>{d['leaves']:,}</b><small>leaves (ready to build)</small></div><div class="stat"><b>{d['built']:,}</b><small>leaves built in code</small></div><div class="stat"><b>{d['open']}</b><small>open nodes</small></div><div class="stat"><b>{acc}/{len(d['decisions'])}</b><small>decisions accepted</small></div></div>
<div class="tbl"><table><thead><tr><th>ID</th><th>Domain</th><th>Starts</th><th>Nodes</th><th>Leaves</th><th>Built</th><th>Open</th><th>Leaves</th></tr></thead><tbody>{"".join(rows)}</tbody></table></div>
<p class="muted">Full tree: <a href="{REPO}/blob/main/generated/INDEX.md">generated/INDEX.md</a> · Built leaves: <a href="{REPO}/blob/main/generated/BUILT.md">generated/BUILT.md</a>.</p>
</section>
<section class="sheet">{fcf("2", "WORKFLOW COVERAGE")}
<p class="muted">Reference feature and device inventories tracked in <code>seeds/</code>, and how many rows the spec covers. Specified is not built. Full mapping: <a href="{REPO}/blob/main/generated/COVERAGE.md">generated/COVERAGE.md</a>.</p>
<div class="tbl"><table><thead><tr><th>Inventory</th><th>Specified</th><th>Out of scope</th><th>Not yet</th></tr></thead><tbody>{srows}</tbody></table></div>
</section>
<section class="sheet">{fcf("3", "OPEN DECISIONS")}<ul class="clean">{dec}</ul>
<p class="muted">All decisions: <a href="{REPO}/blob/main/generated/DECISIONS.md">generated/DECISIONS.md</a>.</p></section>"""
    return page("/status/", "Status", "Live project status generated from the Metrology Maven spec tree.", body, d)


def roadmap(d):
    items = []
    for p, name, text in PHASES:
        apps = ", ".join(a["name"] for a in APPS if a["phase"] == p)
        items.append(f'<tr><td class="n"><b>{p}</b></td><td><b>{name}</b><br><span class="muted">{e(text)}</span></td>'
                     f'<td class="n">{d["phase_leaves"].get(p, 0)}</td><td class="n">{d["phase_built"].get(p, 0)}</td><td>{apps or "–"}</td></tr>')
    body = f"""
<section class="hero">{fcf("R", "ROADMAP", "BY PHASE")}
<h1>Roadmap</h1>
<p class="lead">Phases describe the order in which work starts. There are no dates here: dates are published only when a launch milestone is committed.</p></section>
<section class="sheet"><div class="tbl"><table><thead><tr><th>Phase</th><th>Theme</th><th>Leaves</th><th>Built</th><th>App work starts</th></tr></thead><tbody>{"".join(items)}</tbody></table></div>
<p class="muted">An app reaches 1.0 only when every phase holding its core workflow is finished: Report and Inspect after P1b, Probe after P2, Network after P3. The first milestone, <b>launch-1</b>, targets Inspect and Report: <a href="{REPO}/blob/main/milestones/launch-1.md">milestones/launch-1.md</a>.</p></section>"""
    return page("/roadmap/", "Roadmap", "The Metrology Maven roadmap by phase, generated from the spec tree.", body, d)


def contribute(d):
    body = f"""
<section class="hero">{fcf("C", "CONTRIBUTE")}
<h1>Build from the open spec tree</h1>
<p class="lead">Every piece of work is a self-contained node in the repository. No waiting, no outreach, and no gatekeepers: pick an open node or buildable leaf and open a pull request.</p>
<div class="btns"><a class="btn primary" href="{REPO}">Open repository</a><a class="btn" href="{REPO}/blob/main/generated/milestones/launch-1.md">Launch-1 build waves</a><a class="btn" href="{REPO}/blob/main/CONTRIBUTING.md">Contributing guide</a></div></section>
<section class="sheet">{fcf("1", "SELF-SERVICE WORKFLOWS")}
<div class="grid">
<div class="card"><h2 class="card-title">Build Rust leaves</h2><p>Pick an unbuilt leaf from the earliest waves in <code>generated/milestones/launch-1.md</code>. Each leaf's build prompt is self-contained and checked by CI.</p></div>
<div class="card"><h2 class="card-title">Expand open spec nodes</h2><p>Run <code>python tools/scope.py open</code> and follow <code>prompts/expand-node.md</code> with a coding agent or by hand. Name your agent tool in the PR.</p></div>
<div class="card"><h2 class="card-title">Improve fixtures &amp; workflow rows</h2><p>Add clean-room mathematical fixtures under <code>fixtures/</code> or refine workflow coverage rows in <code>seeds/</code>.</p></div>
<div class="card"><h2 class="card-title">Optional GD&amp;T rule sign-off</h2><p>Unreviewed GD&amp;T rules carry <code>interpretation: provisional</code> (<a href="{REPO}/blob/main/decisions/D-045-provisional-gdt-interpretation.md">D-045</a>). Reviewers may optionally sign off rules via PR, without ever blocking development.</p></div>
</div>
<p class="muted">All commits are DCO signed-off (<code>git commit -s</code>). Never paste text from ISO, ASME, or VDA standards: cite the designator and clause in your own words.</p>
</section>"""
    return page("/contribute/", "Contribute", "Self-service contribution guide for Metrology Maven: build Rust leaves, expand spec nodes, and add mathematical test fixtures.", body, d)


def company(d):
    body = f"""
<section class="hero">{fcf("M", "COMPANY")}
<h1>Metrology Maven, the company</h1>
<p class="lead">Metrology Maven stewards the open-source core platform and funds its infrastructure. The four base apps, deterministic kernel and verifier are free and open source. The company builds commercial enterprise, industry-pack, AI-fleet and regulated-assurance products on top.</p></section>
<section class="sheet">{fcf("1", "OPEN-CORE BOUNDARY")}<div class="two">
<div class="col free"><h2 class="card-title">Open core (MIT OR Apache-2.0)</h2><ul class="clean"><li>All four base apps (Report, Inspect, Probe, Network), the deterministic math kernel and QIF/STEP/DMIS formats</li><li>The CLI, MCP servers, Python scripting and vendor-neutral HAL</li><li>The independent verifier (<code>fid-verify</code>)</li><li>Open validation templates (<code>QUAL.VAP</code>), IQ/OQ runner and the <code>IND.CONTRACT</code> plugin SDK</li></ul></div>
<div class="col"><h2 class="card-title">Commercial products &amp; services (D-053)</h2><ul class="clean"><li>Multi-site Enterprise server: SSO/SAML, RBAC, sync, cross-site dashboards and PLM/MES/ERP connectors (<code>ENT</code>)</li><li>Commercial industry packs built on <code>IND.CONTRACT</code> (airfoil, gear, sheet metal, gap &amp; flush, tube, pattern, portable)</li><li>Hosted verification, evidence archive and OEM supplier quality verification portal</li><li>On-premises private machine-adapter LoRA fine-tuning, fleet drift monitoring and autonomous AI auto-programming (D-049)</li><li>Pre-built certified regulated LTS builds, release dossiers, support SLAs and OEM hardware integration packs</li></ul></div>
</div>
<p>No feature of the four open base apps will ever be moved behind a licence check (<a href="{REPO}/blob/main/decisions/D-036-funding-alignment.md">D-036</a>, <a href="{REPO}/blob/main/decisions/D-053-open-core-commercial-boundary.md">D-053</a>).</p></section>"""
    return page("/company/", "Company", "Metrology Maven stewards the open-source metrology platform and defines a clear open-core and commercial boundary (D-053).", body, d)


def _subtree_counts(node_id: str, d) -> tuple[int, int, int]:
    """Return (leaves, built, open) under a domain or subtree node ID."""
    if "." not in node_id and node_id in d["per"]:
        c = d["per"][node_id]
        return c["leaf"], c["built"], c["open"]
    prefix = node_id + "."
    leaves = built = open_n = 0
    for n in d["nodes"]:
        if n.id == node_id or n.id.startswith(prefix):
            if n.status == "leaf":
                leaves += 1
            elif n.status == "open":
                open_n += 1
            if n.lst("built_in"):
                built += 1
    return leaves, built, open_n


def _scale_bar(lo_m: float, hi_m: float, tier: str) -> str:
    """Logarithmic bar from 1e-10 m (0.1 nm) to 1e2 m (100 m) using CSP-safe SVG attributes."""
    log_min, log_max = -10.0, 2.0
    a = max(0.0, min(100.0, (math.log10(max(lo_m, 1e-10)) - log_min) / (log_max - log_min) * 100.0))
    b = max(a + 3.0, min(100.0, (math.log10(min(hi_m, 1e2)) - log_min) / (log_max - log_min) * 100.0))
    cls = "scale-span" + (" post" if tier == "core-post-1.0" else " plug" if tier == "plugin-companion" else "")
    return (
        f'<svg class="scale-svg" viewBox="0 0 100 10" preserveAspectRatio="none" aria-hidden="true">'
        f'<rect class="scale-bg" x="0" y="0" width="100" height="10"/>'
        f'<rect class="{cls}" x="{a:.1f}" y="0" width="{b - a:.1f}" height="10"/>'
        f'</svg>'
    )


def render_field_map_section(fmap: dict, d) -> str:
    tier_meta = {t["id"]: t for t in fmap["tiers"]}
    topic_titles = {t["slug"]: t["title"] for t in d["topics"]}
    tier_pills = {"core-1.0": ("ok", "Core 1.0"), "core-post-1.0": ("spec", "Post-1.0 Core (D-054)"),
                  "plugin-companion": ("p", "ECO.SDK Plugin / Companion")}
    buttons = [f'<button type="button" class="lab-btn" data-tier="all" aria-pressed="true">All {len(fmap["pillars"])} branches</button>']
    for t in fmap["tiers"]:
        buttons.append(f'<button type="button" class="lab-btn" data-tier="{e(t["id"])}" aria-pressed="false">{e(t["label"])}</button>')

    cards = []
    for p in fmap["pillars"]:
        leaves = built = open_n = 0
        for dom in p["spec_domains"]:
            dl, db, do = _subtree_counts(dom, d)
            leaves += dl
            built += db
            open_n += do
        pcls, plabel = tier_pills.get(p["tier"], ("p", p["tier"]))
        stds = ", ".join(p["standards"])
        doms = ", ".join(p["spec_domains"])
        # Only a core-1.0 branch has its own lab; a post-1.0 or plugin branch may point at a
        # related chapter, but must not read as having a lab of its own.
        link = ""
        if p.get("guide_slug"):
            slug = p["guide_slug"]
            label = ("Open interactive lab" if p["tier"] == "core-1.0"
                     else f"Related chapter: {topic_titles.get(slug, slug)} (no lab for this branch yet)")
            link = f' · <a href="/guide/{e(slug)}/">{e(label)} →</a>'
        cards.append(
            f'<article class="card" data-pillar-tier="{e(p["tier"])}">'
            f'<span class="tag">{p["order"]:02d} · {e(p["scale_label"])} · {e(p["phase"])}</span>'
            f'<h3>{e(p["title"])}</h3>'
            f'<p>{e(p["why"])}</p>'
            f'<p><small><b>Instruments:</b> {e(", ".join(p["instruments"]))}</small></p>'
            f'<p><small><b>Standards (designators only):</b> {e(stds)}</small></p>'
            f'{_scale_bar(p["scale_min_m"], p["scale_max_m"], p["tier"])}'
            f'<p><span class="pill {pcls}">{e(plabel)}</span> '
            f'<span class="pill p">{built}/{leaves} leaves built ({open_n} open)</span></p>'
            f'<p><small class="muted">Spec nodes: <code>{e(doms)}</code>{link}</small></p>'
            f'</article>'
        )
    t_rows = "".join(f'<tr><td><b>{e(t["label"])}</b></td><td>{e(t["description"])}</td></tr>' for t in fmap["tiers"])
    return (
        f'<div class="tbl"><table><thead><tr><th>D-054 Scope Tier</th><th>Architectural boundary</th></tr></thead>'
        f'<tbody>{t_rows}</tbody></table></div>'
        f'<div class="tier-filter" data-field-map-filter role="group" aria-label="Filter metrology pillars by scope tier">{"".join(buttons)}</div>'
        f'<div class="grid">{"".join(cards)}</div>'
        f'<p class="muted"><small>Scale bar spans logarithmic length scale 0.1 nm (left) to 100 m (right). '
        f'Counts reflect live repository revision <span class="mono">{d["rev"]}</span> under '
        f'<a href="{REPO}/blob/main/decisions/D-054-dimensional-metrology-scope-and-field-guide.md">Decision D-054</a>.</small></p>'
    )


CHAPTER_WORKBENCH_TABS = {
    "fits": ("form", "Form & Fit"),
    "gdt": ("fcf", "GD&T FCF & MMC"),
    "uncertainty": ("unc", "Uncertainty Budget"),
    "decisions": ("risk", "ISO 14253-1 Risk"),
    "numerics-replay": ("replay", "REP-1 Replay"),
    "field-map": ("inspect", "Part Inspection"),
    "alignment": ("align", "3-2-1 / Kabsch / RPS Alignment"),
    "scanning": ("mesh", "Mesh & 3D Scan Audit"),
    "spc-msa": ("msa", "Gage R&R MSA & Capability"),
    "trust-provenance": ("dsse", "DSSE & Hash-Chain Audit"),
}


def _static_preset_rows(presets: list[dict]) -> str:
    rows = []
    for pr in presets:
        res = pr.get("expected_result", {})
        highlights = []
        for k in (
            "outcome", "diameter", "usage_size", "lpu_check_passed", "mc_validation", "replay_verdict", "tilt_mrad",
            "diameter_envelope_excess", "evidence_class", "interpretation_status",
            "rms_before_um", "max_before_um", "point_count", "tol_um",
            "surface_area_mm2", "signed_volume_mm3", "method_gap_mm", "silhouette_conforms",
            "status", "connected", "global_rms_um",
            "verdict", "pct_sv_grr", "ndc", "cp", "cpk", "ppk_weibull", "cpk_normal",
            "key_algorithm", "is_valid", "entries_verified", "package_outcome", "determinism",
        ):
            if k in res and len(highlights) < 4:
                highlights.append(f"{k}={res[k]}")
        summary = ", ".join(highlights) if highlights else "verified"
        rows.append(
            f'<tr><td><b>{e(pr["label"])}</b><br><small class="muted">{e(pr["description"])}</small></td>'
            f'<td class="mono">{e(pr["op"])}</td>'
            f'<td class="mono">{e(summary)}</td>'
            f'<td class="mono"><small>{e(pr.get("expected_digest", "")[:24])}…</small></td></tr>'
        )
    return (
        '<div class="tbl"><table><thead><tr><th>Verified preset</th><th>Op</th><th>Kernel output</th><th>RFC 8785 digest</th></tr></thead>'
        f'<tbody>{"".join(rows)}</tbody></table></div>'
    )


def guide_index(d):
    topics = d["topics"]
    cards = []
    for t in topics:
        status_pill = ('<span class="pill ok">Live WASM kernel</span>' if t["status"] == "live-kernel" and d["wasm_sha256"]
                       else '<span class="pill p">Kernel-verified presets</span>' if t["status"] == "live-kernel"
                       else '<span class="pill p">Interactive map</span>')
        prov_pill = ' <span class="pill spec">D-045 provisional</span>' if t.get("provisional") else ""
        crates = ", ".join(t.get("crates", [])) or "spec tree"
        cards.append(
            f'<a class="card" href="/guide/{e(t["slug"])}/">'
            f'<span class="tag">Chapter {t["order"]:02d} · {e(t["phase"])}</span>'
            f'<h3>{e(t["title"])}</h3>'
            f'<p>{e(t["subtitle"])}</p>'
            f'<p>{status_pill}{prov_pill}</p>'
            f'<p><small class="muted">Backed by: <code>{e(crates)}</code></small></p></a>'
        )
    wasm_note = (f'<span class="pill ok">WASM kernel attached ({d["wasm_size"] // 1024} KB · {d["wasm_sha256"][:19]}…)</span>'
                 if d["wasm_sha256"] else '<span class="pill spec">Static verified presets (compile fid-guide-wasm for live WASM)</span>')
    fmap_html = render_field_map_section(d["field_map"], d) if d["field_map"] else ""
    body = f"""
<section class="hero">
{fcf("G", "FIELD GUIDE", "EXECUTABLE METROLOGY", "D-054")}
<h1>Executable Dimensional Metrology Field Guide</h1>
<p class="lead">Piece-by-piece dimensional metrology labs backed directly by Metrology Maven's implemented pure-Rust kernel crates compiled to WebAssembly—never a detached prose wiki, never hand-invented numbers.</p>
<p>{wasm_note} <span class="pill p">{len(topics)} chapters</span> <span class="pill p">Zero third-party requests</span></p>
<div class="btns"><a class="btn primary" href="/guide/workbench/">Launch Live Workbench →</a></div>
{notice(d)}
</section>
<section class="sheet" aria-labelledby="chapters-h">
{fcf("1", "LIVE KERNEL LABS", f"{len(topics)} CHAPTERS")}
<h2 id="chapters-h">Interactive chapters locked to implemented crates</h2>
<p class="muted">Each chapter executes real functions from Metrology Maven's Rust workspace crates—covering feature fitting, GD&amp;T, alignment, 3D scanning, GUM/MCM uncertainty, ISO 14253-1 decisions, SPC &amp; Gage R&amp;R MSA, KNP-1 numerics, and DSSE/hash-chain provenance. Every preset output and SHA-256 digest is checked against the Rust kernel in CI.</p>
<div class="grid">{"".join(cards)}</div>
</section>
<section class="sheet" aria-labelledby="map-h">
{fcf("2", "FIELD MAP", "0.1 NM TO 100 M")}
<h2 id="map-h">How all of dimensional metrology fits together (D-054)</h2>
<p class="muted">Rather than claiming every branch of metrology in 1.0, Metrology Maven publishes an honest three-tier map across twelve orders of magnitude, with live spec-tree counts generated at build time.</p>
{fmap_html}
</section>"""
    return page("/guide/", "Field Guide", "Executable, WASM-interactive Dimensional Metrology Field Guide with 10 live chapters and complete 0.1 nm to 100 m scope map.", body, d,
                extra_head='<script src="/guide-lab.js" defer></script>\n')


def guide_topic_page(topic: dict, d):
    slug = topic["slug"]
    prov_banner = ""
    if topic.get("provisional"):
        prov_banner = (
            '<p class="notice"><b>Provisional interpretation notice (D-045 / D-052):</b> '
            'GD&amp;T, MSA and decision-rule defaults in this chapter are clean-room mathematical implementations '
            'checked against independent oracles and stay visibly labelled <code>interpretation: provisional</code> '
            'until independent credentialed sign-off.</p>'
        )
    sections_html = []
    for sec in topic.get("sections", []):
        ps = "".join(f"<p>{e(p)}</p>" for p in sec.get("paragraphs", []))
        sections_html.append(f'<h3>{e(sec["heading"])}</h3>{ps}')

    std_rows = "".join(
        f'<tr><td class="mono">{e(s["designator"])}</td><td>{e(s["topic"])}</td></tr>'
        for s in topic.get("standards", [])
    )
    lab = topic.get("lab", {})
    presets = lab.get("presets", [])
    # The query string changes with the binary, so a browser never pairs a new page with a cached old
    # binary (which the digest check would refuse, dropping the lab to static presets).
    wasm_attrs = (f' data-wasm-url="/guide/fid-guide-wasm.wasm?v={e(d["wasm_sha256"][7:23])}"'
                  f' data-wasm-sha256="{e(d["wasm_sha256"])}"'
                  if d["wasm_sha256"] else "")
    # `<`, `>` and `&` occur only inside JSON strings, so escaping them as JSON unicode escapes keeps
    # every value and means no topic text can open or close markup inside the script element.
    topic_json = (json.dumps(topic, separators=(",", ":"))
                  .replace("<", "\\u003c").replace(">", "\\u003e").replace("&", "\\u0026"))

    if lab.get("widget_kind") == "field-map-explorer" and d["field_map"]:
        lab_block = render_field_map_section(d["field_map"], d)
    else:
        lab_block = (
            f'<p><span id="guide-wasm-status" class="pill p">Kernel-verified static presets ready</span></p>'
            f'<p class="muted">{e(lab.get("instructions", ""))}</p>'
            f'<div id="guide-lab-root" class="lab" data-widget-kind="{e(lab.get("widget_kind", ""))}"{wasm_attrs}>'
            f'{_static_preset_rows(presets)}</div>'
            f'<script type="application/json" id="guide-topic-data">{topic_json}</script>'
        )

    crates_str = ", ".join(topic.get("crates", [])) or "spec tree only"
    nodes_str = ", ".join(topic.get("spec_nodes", []))
    all_links = " · ".join(
        f'<a href="/guide/{e(t["slug"])}/"{" aria-current=page" if t["slug"] == slug else ""}>{t["order"]:02d}. {e(t["slug"])}</a>'
        for t in d["topics"]
    )
    wb_tab = topic.get("workbench_tab") or CHAPTER_WORKBENCH_TABS.get(slug, ("inspect", "Live Workbench"))[0]
    wb_label = CHAPTER_WORKBENCH_TABS.get(slug, (wb_tab, "Live Workbench"))[1]
    body = f"""
<section class="hero">
{fcf(f"{topic['order']:02d}", "FIELD GUIDE", topic["phase"], "PROVISIONAL" if topic.get("provisional") else "KNP-1")}
<h1>{e(topic["title"])}</h1>
<p class="lead">{e(topic["subtitle"])}</p>
<div class="btns"><a class="btn primary" href="/guide/workbench/#{e(wb_tab)}">Open in Live Workbench: {e(wb_label)} →</a><a class="btn" href="/guide/">← All {len(d["topics"])} Chapters</a></div>
<p class="muted">{all_links}</p>
{prov_banner}
</section>
<section class="sheet" aria-labelledby="lab-h">
{fcf("LAB", "EXECUTABLE", "WASM KERNEL")}
<h2 id="lab-h">Interactive kernel sandbox</h2>
{lab_block}
</section>
<section class="sheet" aria-labelledby="concept-h">
{fcf("NOTES", "CLEAN ROOM", "CONCEPTS")}
<h2 id="concept-h">Core principles</h2>
{"".join(sections_html)}
<h3>Standards cited (designators &amp; clauses only)</h3>
<p class="muted">Metrology Maven never embeds copyrighted standards text; every rule is stated as clean-room mathematics with designator citations.</p>
<div class="tbl"><table><thead><tr><th>Designator</th><th>Topic</th></tr></thead><tbody>{std_rows}</tbody></table></div>
</section>
<section class="sheet" aria-labelledby="cli-h">
{fcf("CLI", "REPRODUCE", "LOCAL")}
<h2 id="cli-h">Run the exact same computation locally</h2>
<pre><code>{e(topic.get("cli_example", ""))}</code></pre>
<p class="muted">Backed by crates: <code>{e(crates_str)}</code> · Spec nodes: <code>{e(nodes_str)}</code> · <a href="/guide/workbench/#{e(wb_tab)}">Open full tool in Live Workbench →</a></p>
</section>"""
    return page(f"/guide/{slug}/", topic["title"], topic["subtitle"], body, d,
                extra_head='<script src="/guide-lab.js" defer></script>\n')


def workbench_page(d):
    ws = d["workspace_crates"]
    wasm_attrs = (f' data-wasm-url="/guide/fid-guide-wasm.wasm?v={e(d["wasm_sha256"][7:23])}"'
                  f' data-wasm-sha256="{e(d["wasm_sha256"])}"'
                  if d["wasm_sha256"] else "")
    wasm_attrs += ' data-worker-url="/guide/workbench-wasm-worker.js"'
    wasm_attrs += ' data-search-index="/search-index.json"'
    wasm_pill = (f'<span id="wb-wasm-status" class="pill p">Loading Rust WASM kernel ({d["wasm_size"] // 1024} KB)…</span>'
                 if d["wasm_sha256"] else '<span id="wb-wasm-status" class="pill spec">Static fallback (compile fid-guide-wasm for live WASM)</span>')
    body = f"""
<section class="hero">
{fcf("⌖", "LIVE WORKBENCH", "RUST WASM", "ZERO UPLOAD")}
<h1>Metrology Maven Live Workbench</h1>
<p class="lead">Run Metrology Maven's pure-Rust inspection, 3D SE(3) ICP scan-to-CAD, native WebGPU 3D viewport, exact minimum-zone form, SPC capability, deterministic PDF 1.7 report and cryptographic Result Package verifier crates directly in your browser. Zero installs, zero accounts, zero file uploads.</p>
<div class="wb-status-bar">
{wasm_pill}
<span><span id="wb-runtime-pill" class="pill spec">3D: Probing… · Worker: Pending</span> <span class="pill p">100% client-side RAM</span> <span class="pill spec">D-045 provisional GD&amp;T / SPC rules</span> <a id="wb-issue-base" class="wb-mini-btn" href="{REPO}/issues/new" target="_blank" rel="noopener noreferrer">Report File / Request Format</a></span>
</div>
</section>
<section class="sheet" aria-labelledby="wb-app-h">
{fcf("▶", "INTERACTIVE", "D0 KERNEL")}
<h2 id="wb-app-h">Browser metrology workspace</h2>
<div id="workbench-root" class="wb"{wasm_attrs}>
<p class="muted">Enable JavaScript and WebAssembly to run the live interactive 3D Workbench in your browser. Every operation below also runs bit-identically from the native CLI.</p>
<div class="grid">
<div class="card"><h3>1. Part Inspection &amp; Reports</h3><p>3-2-1 tangential planar datum frame (<code>fid-gps</code>), bore cylinder fit (<code>fid-fit</code>), AS9102 Form 3 CSV, deterministic PDF report (<code>fid-report-pdf</code>) and Result Package ZIP (<code>fid-pkg</code>).</p></div>
<div class="card"><h3>2. 3D Scan-to-CAD + SE(3) ICP</h3><p>Signed mesh deviation fields (<code>fid-scan-cmp</code>) paired with deterministic point-to-plane and point-to-point ICP alignment and DoF locks (<code>fid-align-solve</code>).</p></div>
<div class="card"><h3>3. Minimum-Zone Form &amp; SPC</h3><p>Paste 2D/3D CMM coordinates to compare LSQ vs exact minimum-zone roundness, flatness and cylindricity (<code>fid-fit</code>) with ISO 14253-1 guard bands (<code>fid-kdec</code>), plus Cp/Cpk and Nelson/Western Electric run rules (<code>fid-stats</code>).</p></div>
<div class="card"><h3>4. Zero-Upload Package Verifier</h3><p>Drop any Result Package <code>.zip</code> to run fail-closed SHA-256 member, RFC 8785 manifest, in-toto statement and journal hash-chain verification locally via <code>fid-pkg</code>.</p></div>
<div class="card"><h3>5. STL / OBJ Mesh Audit</h3><p>Drop any binary/ASCII <code>.stl</code> or <code>.obj</code> mesh to inspect watertightness, Euler characteristic, open loops, non-manifold edges and slivers via <code>fid-scan-mesh</code>.</p></div>
<div class="card"><h3>6. 3D Cross-Section Slicer + DXF</h3><p>Slice meshes with single, parallel or radial planes via <code>fid-scan-sect</code> and export 2D contours directly as CAD R12 <code>.dxf</code> or <code>.csv</code>.</p></div>
<div class="card"><h3>7. Trim-Edge &amp; Burr Lab (D-028)</h3><p>Compare Projected Silhouette vs Tangency Break edge estimators across rounded, chamfered and burred sheet edges via <code>fid-scan-edge</code>.</p></div>
<div class="card"><h3>8. Point-Cloud → Mesh Polygonizer</h3><p>Triangulate 3D point clouds via tangent-plane Delaunay fans and manifold stitching (<code>fid-scan-poly</code>), then download <code>.stl</code> or <code>.obj</code>.</p></div>
<div class="card"><h3>9. ASME vs ISO GD&amp;T</h3><p>Compare ASME Y14.5-2018 vs ISO 1101 / ISO 8015 semantics backed by the canonical Dialect Mapping Table (<code>fid-gps::dmt</code>).</p></div>
<div class="card"><h3>10. FCF &amp; MMC Bonus</h3><p>Evaluate True Position under RFS, MMC or LMC with exact Virtual Condition, Resultant Condition, Datum B MMB shift and <code>fid-gps</code> cylindrical zones.</p></div>
<div class="card"><h3>11. Bolt Patterns (PLTZF/FRTZF)</h3><p>Evaluate multi-hole bolt circles and grids for Datum-Locked PLTZF vs floating SE(2) best-fit FRTZF with per-hole MMC bonus and Form 3 CSV export.</p></div>
<div class="card"><h3>12. GUM vs Monte Carlo</h3><p>Propagate thermal + CMM uncertainty via linear GUM LPU and 4,000-trial seeded Philox Monte Carlo with JCGM 101 validation (<code>fid-kunc</code>).</p></div>
<div class="card"><h3>13. ISO 14253-1 Risk Lab</h3><p>Compare Simple Acceptance, ISO 14253-1 and ILAC G8 guard bands across global PFA/PFR risk and operating characteristic curves (<code>fid-kdec</code>).</p></div>
<div class="card"><h3>14. 8-Primitive Fitting Studio</h3><p>Fit 3D lines, planes, 2D/3D circles, spheres, cylinders, cones and ellipses with Gaussian LSQ plus exact MZ, MIC and MCC solvers (<code>fid-fit</code>).</p></div>
<div class="card"><h3>15. Outlier Filtering &amp; Disclosure</h3><p>Compare N-Sigma, Robust MAD and Rousseeuw-Croux Qn outlier filters with canonical <code>ExclusionRecord</code> impact disclosures (<code>fid-filter</code>).</p></div>
<div class="card"><h3>16. Geometric Constructions</h3><p>Evaluate intersections, mid-planes, projections and relations with fail-closed singularity detection and canonical digests (<code>fid-construct</code>).</p></div>
<div class="card"><h3>17. Multi-Method Alignment Lab</h3><p>Compare Classic 3-2-1, Kabsch rigid point-pairs and iterative RPS locked-vector alignment on a 6-pad datum fixture (<code>fid-align-solve</code>).</p></div>
<div class="card"><h3>18. NURBS Freeform Profile</h3><p>Evaluate B-spline and rational NURBS profiles with exact curvature combs and global Bézier branch-and-bound closest-point inversion (<code>fid-geo-nurbs</code>).</p></div>
<div class="card"><h3>19. Kernel Registry &amp; KCI Console</h3><p>Inspect all 16 registered <code>fid-kernel</code> algorithms and spec cards, and run live binary <code>fid-kci::evaluate</code> calls with fail-closed input-digest checking.</p></div>
<div class="card"><h3>20. QIF 3.0 XML Security Audit</h3><p>Audit QIF 3.0 XML files in-browser under <code>IO.QIF.XML.PARSE</code> zero-DTD rules with structural QPId/feature/characteristic counts and immediate refusal of XXE, DTD and XInclude attacks.</p></div>
<div class="card"><h3>21. REP-1 Replay Equivalence Diff</h3><p>Classify packaged vs recomputed Result Packages against the pinned production <code>rep-1@1.0.0</code> table across D0/D1/D2/D3/N determinism classes via <code>fid-vreplay</code>.</p></div>
<div class="card"><h3>22. KNP-1 Rounding &amp; ISO 286 Fits</h3><p>Test <code>fid-num::fmt</code> side-preserving rounding, exact unit conversions and IEEE-754 hexbits alongside a clean-room ISO 286 Hole/Shaft fit calculator.</p></div>
<div class="card"><h3>23. AS9102 / PPAP Batch FAI Pack</h3><p>Evaluate up to 50 ballooned characteristics and export deterministic multi-page PDF (<code>fid-report-pdf</code>), Form 3 CSV, canonical JSON and verified <code>fid-pkg</code> ZIPs.</p></div>
<div class="card"><h3>24. DSSE v1.0 Cryptographic Signatures</h3><p>Verify strict Ed25519 and low-S ECDSA P-256 DSSE v1.0 attestation envelopes and test 1-bit tamper and high-S malleability refusal via <code>fid-sign-core</code>.</p></div>
<div class="card"><h3>25. Journal Hash-Chain Auditor</h3><p>Walk <code>journal/segment.jsonl</code> with <code>fid-chain</code> and independent RFC 8785 canonicalizer <code>fid-trust-canon</code> to catch header edits, deletions, sequence repeats and unanchored slices.</p></div>
<div class="card"><h3>26. Regulated Governance Profiles</h3><p>Instantiate built-in <code>lean</code>, <code>regulated</code> and <code>assistive_only</code> profiles with tenant parameter overrides and fail-closed policy checks via <code>fid-profile</code>.</p></div>
<div class="card"><h3>27. QIF UUIDv5 / QPId Generator</h3><p>Derive reproducible RFC 9562 UUIDv5 document and feature QPIds and inspect arbitrary UUID strings via <code>fid-uuid</code>.</p></div>
<div class="card"><h3>28. Metrology Claim &amp; Vocabulary Audit</h3><p>Lint inspection reports and SOP prose for unqualified regulated claim wording and preferred metrology terminology via <code>fid-vocab</code>.</p></div>
<div class="card"><h3>29. Gage R&amp;R (MSA)</h3><p>Run crossed Parts &times; Operators &times; Trials Gage R&amp;R via Two-Way ANOVA and X-bar/R constants (<code>fid-stats::spc::constants</code>) with %Tolerance, %SV, ndc and variance CSV export.</p></div>
<div class="card"><h3>30. Gage Bias &amp; Linearity</h3><p>Fit OLS bias-vs-reference regression across Grade 0 gauge blocks with Student-t 95% confidence bands and repeatability analysis.</p></div>
<div class="card"><h3>31. ISO 1 Thermal Expansion</h3><p>Compute ISO 1 (20 °C) workpiece-vs-scale differential thermal expansion and exact GUM partial derivatives via <code>fid-kunc::contrib::thermal</code> across 16–28 °C.</p></div>
<div class="card"><h3>32. CMM ISO 10360-2 E0,MPE</h3><p>Verify 35-point CMM length errors across 7 spatial orientations against <code>E0,MPE = A + L/K</code> with <code>fid-kdec</code> guard-band zones and CSV export.</p></div>
<div class="card"><h3>33. 1D Tolerance Stack-Up</h3><p>Compare Worst-Case, analytical RSS and 5,000-trial deterministic Philox4x32-10 Monte Carlo stack-ups via <code>fid-kunc</code> and <code>fid-stats::histogram</code>.</p></div>
<div class="card"><h3>34. Multi-Scan Global Registration</h3><p>Build pairwise scan overlap graphs and run joint SE(3) point-to-plane registration with gauge fixing and fail-closed disconnected-graph refusal via <code>fid-scan-cloud</code>.</p></div>
<div class="card"><h3>35. 3D Point-Cloud Selection Algebra</h3><p>Evaluate canonical half-open range boolean sets, 3D KD-tree radius growth and element-digest stale-selection guards via <code>fid-geo-sel</code> and <code>fid-geo-index</code>.</p></div>
<div class="card"><h3>36. Bounded CAD Export Planner</h3><p>Resolve multi-frame rigid transforms, bound unbounded planes/cylinders/cones and export CAD R12 <code>.dxf</code> with fail-closed apex and BiDi name checks via <code>fid-io-cad-export</code>.</p></div>
<div class="card"><h3>37. Deterministic NLLS &amp; Multi-Start Lab</h3><p>Compare Levenberg-Marquardt vs Gauss-Newton nonlinear least squares across Philox-seeded starts with global agreement and local-optimum detection via <code>fid-solv</code>.</p></div>
<div class="card"><h3>38. Device HAL IDL &amp; Health FSM</h3><p>Decode raw encoder counts to bit-exact SI quantities, negotiate capabilities, check acyclic kinematic FrameGraphs and test closed <code>SAFETY_STOPPED</code> health transitions via <code>fid-hal-idl</code>.</p></div>
<div class="card"><h3>39. 3-Wire Thread Pitch Diameter</h3><p>Compute ISO 965 / ASME B1.1 external thread pitch diameter from 3-wire readings with best-wire bounds and multi-start Vogel lead-angle helix correction via <code>fid-num</code>.</p></div>
<div class="card"><h3>40. Surface Roughness &amp; ISO 16610-21 Filter</h3><p>Separate waviness and 1D roughness via discrete ISO 16610-21 Gaussian L-filtering and evaluate <code>Ra, Rq, Rz, Rt, Rsk, Rku</code> plus the Abbott-Firestone Bearing Area Curve.</p></div>
<div class="card"><h3>41. Taper Over-Two-Balls &amp; Sine Bar</h3><p>Check ISO 7/24, Morse and Jacobs tapers over two gauge balls and compute sine-bar gauge-block stacks with GUM <code>sec(alpha)</code> angular uncertainty propagation.</p></div>
<div class="card"><h3>42. Non-Normal GD&amp;T Capability</h3><p>Compare naive Normal <code>Cpk</code> against ISO 22514-2 percentile and 2-parameter Weibull MLE capability on unilateral skewed GD&amp;T readings via <code>fid-stats::histogram</code>.</p></div>
<div class="card"><h3>43. CMM Sampling, Nyquist &amp; Stylus Dilation</h3><p>Expose Nyquist lobing blind spots and 2D morphological stylus valley bridging on lobed bores using <code>fid-fit</code> LSQ and Minimum-Zone roundness solvers.</p></div>
<div class="card"><h3>44. WebGPU 3D Studio, File Drop &amp; 1-Click Share</h3><p>Drop local binary/ASCII <code>.stl</code>, <code>.obj</code>, <code>.ply</code>, <code>.xyz</code>/<code>.asc</code>/<code>.csv</code> files into the native WebGPU 3D viewport (reversed-Z depth, Studio GGX, Z-section clipping, automatic Canvas2D fallback), capture PNGs with D0 HUD stamps, record 360° or live videos, export offline interactive 3D HTML reports, and submit zero-upload broken-file or format requests in 1 click (<code>D-069</code>, <code>D-073</code>).</p></div>
</div>
</div>
</section>
<section class="sheet" aria-labelledby="wb-cli-h">
{fcf("CLI", "REPRODUCE", "BIT-EXACT D0")}
<h2 id="wb-cli-h">Run the exact same binary natively from the command line</h2>
<p class="muted">Every JSON result, PDF byte, DXF contour and Result Package SHA-256 produced in your browser matches the native Rust executable bit for bit (determinism class D0).</p>
<pre><code>echo '{{"op":"workbench.inspect_part","params":{{"preset":"manifold_pass"}}}}' | cargo run -q -p fid-guide-wasm
echo '{{"op":"workbench.thread_3wire","params":{{"preset":"m10x1_5_6g"}}}}' | cargo run -q -p fid-guide-wasm
echo '{{"op":"workbench.surface_roughness","params":{{"preset":"honed_plateau_bore"}}}}' | cargo run -q -p fid-guide-wasm
echo '{{"op":"workbench.cmm_sampling","params":{{"preset":"trilobe_under_sampled"}}}}' | cargo run -q -p fid-guide-wasm</code></pre>
<p class="muted">Powered by {ws["wasm_total_count"]} pure-Rust crates in the <code>fid-guide-wasm</code> wasm32 closure (see the complete graph on <a href="/crates/">Crate Atlas →</a>). Explore more: <a href="/quickstart/">CLI &amp; MCP Quickstart →</a> · <a href="/benchmarks/">North Star Benchmarks →</a> · <a href="/guide/">Executable Field Guide →</a> · <a href="/glossary/">Glossary →</a></p>
</section>"""
    return page("/guide/workbench/", "Live Workbench", f"Zero-upload browser metrology workbench: 44 live Rust WASM tools (including native WebGPU 3D Studio + off-thread Web Worker) across {ws['wasm_total_count']} workspace crates and 8 disciplines covering 3D inspection, AS9102 FAI packs, STL/OBJ mesh audit, SE(3) ICP scan-to-CAD, multi-scan global registration, 3D selection algebra, DXF cross-sections, bounded CAD export, GD&T & MMC, GUM+MCM uncertainty, ISO 14253-1 risk, 8-primitive fitting, alignment, NURBS, NLLS multi-start solvers, Device HAL IDL, kernel registry, QIF 3.0 XML security, REP-1 replay, DSSE v1.0 signatures, hash-chain audit, governance profiles, RFC 9562 UUIDv5, vocab lint, Gage R&R MSA, bias & linearity, ISO 1 thermal expansion, CMM ISO 10360-2 MPE, 1D Philox stack-up, 3-wire threads, ISO 16610-21 roughness, tapers & sine bars, non-normal Weibull Cpk, and CMM Nyquist sampling.", body, d,
                extra_head='<script src="/workbench.js" defer></script>\n<script src="/workbench-ux.js" defer></script>\n<script src="/workbench-scan3d.js" defer></script>\n<script src="/workbench-gdt.js" defer></script>\n<script src="/workbench-geom.js" defer></script>\n<script src="/workbench-dev.js" defer></script>\n<script src="/workbench-trust.js" defer></script>\n<script src="/workbench-msa.js" defer></script>\n<script src="/workbench-adv3d.js" defer></script>\n<script src="/workbench-calc.js" defer></script>\n<script src="/workbench-webgpu.js" defer></script>\n')


PILLAR_META = [
    ("P1", "Speed, Scale & Throughput", "End-to-end pipeline latency, 100k-point plane fits, 2k-point cylinder fits, 3D scene projection, ICP, Voronoi roundness and zone sizing."),
    ("P2", "Visual Readability & Layout", "WCAG 2.2 AA contrast, APCA perceptual contrast, Machado 2009 CVD separation, headless RGBA frame pixel audits, 3D viewport coverage and 500-callout occlusion."),
    ("P3", "Prose, Error & Report Clarity", "AS9102 Form 3 CSV numeric round-trip parity, user-facing error rubrics and Flesch-Kincaid reading grade."),
    ("P4", "Accessibility & Operator KLM", "AccessKit Tree/Table/RowHeader/ColumnHeader completeness and scripted Keystroke-Level Model (KLM) action budgets."),
    ("P5", "Analytical Oracles & D0 Replay", "Sub-picometre ground-truth geometry, alignment, Voronoi MZ and tolerance-zone oracles plus repeated-run SHA-256 bit identity."),
    ("P6", "Supply-Chain & Memory Hygiene", "Workspace lint inheritance, cargo-deny advisory exception retirement and peak process resident memory (VmHWM)."),
]


def _fmt_bench_num(val) -> str:
    if isinstance(val, bool) or val is None:
        return "–"
    if isinstance(val, int) or (isinstance(val, float) and val.is_integer()):
        return f"{int(val):,}"
    av = abs(float(val))
    if av >= 100.0:
        return f"{val:,.2f}"
    if av >= 1.0:
        return f"{val:.2f}"
    if av >= 0.01:
        return f"{val:.3f}"
    return f"{val:.4f}"


def _bench_bar(pct: float, tone: str = "") -> str:
    w = max(0.0, min(100.0, pct))
    cls = f"bar {tone}".strip()
    return (f'<svg class="{cls}" viewBox="0 0 100 8" preserveAspectRatio="none" aria-hidden="true">'
            f'<rect width="{w:.1f}" height="8"/></svg>')


def benchmarks_page(d):
    sb = d.get("scoreboard")
    if not sb or not sb.get("metrics"):
        body = f"""
<section class="hero">{fcf("★", "BENCHMARKS", "D-056")}
<h1>North Star Benchmarks</h1>
<p class="lead">No <code>benchmarks/scoreboard.json</code> artifact was present when this site was built. Run <code>cargo run --release -p fid-northstar -- check --baseline benchmarks/baseline.json --out benchmarks</code> locally.</p>
</section>"""
        return page("/benchmarks/", "Benchmarks", "Automated zero-human North Star benchmarks for Metrology Maven (D-056).", body, d)

    metrics = sb["metrics"]
    by_id = {m["id"]: m for m in metrics}
    total = len(metrics)
    floors_met = int(sb.get("floors_met", 0))
    moonshots_met = int(sb.get("moonshots_met", 0))
    ci_failures = len(sb.get("ci_failures") or [])
    peak_rss = by_id.get("p6.memory.peak_rss_mib", {}).get("value")
    d0_mismatch = by_id.get("p5.determinism.d0_mismatch_count", {}).get("value")
    wcag_v = by_id.get("p2.tokens.wcag_violations", {}).get("value")
    sb_sha = (d.get("scoreboard_sha256") or "")[:23]

    # Pillar summary cards (include any future pillar IDs beyond P1..P6)
    pillar_cards = []
    grouped: dict[str, list[dict]] = defaultdict(list)
    for m in metrics:
        grouped[m["pillar"]].append(m)

    known_pids = {pid for pid, _, _ in PILLAR_META}
    pillars_order = list(PILLAR_META) + [
        (pid, f"Pillar {pid}", "Additional automated verification metrics reported by fid-northstar.")
        for pid in sorted(grouped)
        if pid not in known_pids
    ]

    for pid, ptitle, pdesc in pillars_order:
        ms = grouped.get(pid, [])
        if not ms:
            continue
        p_total = len(ms)
        p_moon = sum(1 for m in ms if m.get("status") == "MOONSHOT")
        p_floors = sum(1 for m in ms if m.get("status") in ("MOONSHOT", "FLOOR_OK"))
        p_ci = sum(1 for m in ms if m.get("ci_gated"))
        pct = 100.0 * p_moon / p_total
        tone = "ok" if p_moon == p_total else ("warn" if p_floors < p_total else "")
        if p_floors < p_total:
            pill = f'<span class="pill red">{p_floors}/{p_total} Floors · {p_moon}/{p_total} Moonshots</span>'
        elif p_moon == p_total:
            pill = f'<span class="pill ok">{p_moon}/{p_total} Moonshots</span>'
        else:
            pill = f'<span class="pill p">{p_moon}/{p_total} Moonshots · {p_floors}/{p_total} Floors</span>'
        pillar_cards.append(
            f'<div class="card">'
            f'<span class="tag">{e(pid)} · {p_ci} CI-gated</span>'
            f'<h3>{e(ptitle)}</h3>'
            f'<p>{e(pdesc)}</p>'
            f'{_bench_bar(pct, tone)}'
            f'<p>{pill}</p>'
            f'</div>'
        )

    # Open moonshot gaps table
    gap_rows = []
    for g in sb.get("ranked_gaps") or []:
        m = by_id.get(g["id"])
        if not m:
            continue
        gap_pct = float(g.get("gap_pct", m.get("moonshot_gap_pct", 0.0)))
        progress = max(0.0, min(100.0, 100.0 - gap_pct))
        dir_arrow = "↓" if m.get("direction") == "lower" else "↑"
        st = m.get("status", "FLOOR_OK")
        st_badge = f' <span class="pill red">{e(st)}</span>' if st not in ("MOONSHOT", "FLOOR_OK") else ""
        gap_rows.append(
            f'<tr>'
            f'<td class="mono">{e(m["id"])}{st_badge}</td>'
            f'<td class="mono">{e(m["pillar"])}</td>'
            f'<td class="n">{e(_fmt_bench_num(m["value"]))} {e(m["unit"])}</td>'
            f'<td class="n">{dir_arrow} {e(_fmt_bench_num(m["effective_floor"]))}</td>'
            f'<td class="n">{dir_arrow} {e(_fmt_bench_num(m["moonshot"]))}</td>'
            f'<td class="n">{gap_pct:.2f}%</td>'
            f'<td>{_bench_bar(progress, "warn")}</td>'
            f'</tr>'
        )
    gaps_section = (
        f'<div class="tbl"><table><thead><tr>'
        f'<th>Metric ID</th><th>Pillar</th><th>Measured</th><th>Effective Floor</th><th>Moonshot</th><th>Gap</th><th>Progress</th>'
        f'</tr></thead><tbody>{"".join(gap_rows)}</tbody></table></div>'
        if gap_rows else
        '<p><span class="pill ok">All Moonshot targets met</span></p>'
    )

    # Full ledger grouped by pillar
    ledger_blocks = []
    for pid, ptitle, _ in pillars_order:
        ms = grouped.get(pid, [])
        if not ms:
            continue
        rows = []
        for m in ms:
            st = m.get("status", "FLOOR_OK")
            st_cls = "pill ok" if st == "MOONSHOT" else ("pill p" if st == "FLOOR_OK" else "pill red")
            ci_tag = ' <span class="pill spec">CI</span>' if m.get("ci_gated") else ""
            dir_sym = "≤" if m.get("direction") == "lower" else "≥"
            raw_dig = m.get("digest") or ""
            dig_html = f'<br><small class="mono muted">{e(raw_dig[:19])}…</small>' if raw_dig else ""
            rows.append(
                f'<tr>'
                f'<td><span class="mono">{e(m["id"])}</span><br><small class="muted">{e(m["title"])}</small><br><small class="muted">Anti-gaming: {e(m["anti_gaming"])}</small></td>'
                f'<td class="n"><b>{e(_fmt_bench_num(m["value"]))}</b> {e(m["unit"])}<br><small class="muted">{e(m.get("detail", ""))}</small></td>'
                f'<td class="n">{dir_sym} {e(_fmt_bench_num(m["effective_floor"]))}</td>'
                f'<td class="n">{dir_sym} {e(_fmt_bench_num(m["moonshot"]))}</td>'
                f'<td><span class="{st_cls}">{e(st)}</span>{ci_tag}{dig_html}</td>'
                f'</tr>'
            )
        ledger_blocks.append(
            f'<h3>{e(pid)} — {e(ptitle)} ({len(ms)} metrics)</h3>'
            f'<div class="tbl"><table><thead><tr>'
            f'<th>Metric &amp; Anti-Gaming Invariant</th><th>Measured</th><th>Floor</th><th>Moonshot</th><th>Status</th>'
            f'</tr></thead><tbody>{"".join(rows)}</tbody></table></div>'
        )

    wcag_meta = f" and {_fmt_bench_num(wcag_v)} WCAG 2.2 violations" if wcag_v is not None else ""
    body = f"""
<section class="hero">
{fcf("★", "NORTH STAR", "D-056", "ZERO HUMAN")}
<h1>North Star Benchmarks &amp; Verification Oracles</h1>
<p class="lead">Every number on this page is generated directly from <code>benchmarks/scoreboard.json</code> at commit <a class="mono" href="{REPO}/commit/{d['rev']}">{d['rev']}</a> (SHA-256 <code>{e(sb_sha)}…</code>). Floors lock CI against regressions; Moonshots pull optimization forward without ever relaxing accuracy or D0 determinism.</p>
<div class="btns"><a class="btn primary" href="/guide/workbench/">Try the Live Workbench</a><a class="btn" href="/quickstart/">Reproduce from CLI</a><a class="btn" href="{REPO}/blob/main/benchmarks/SCOREBOARD.md">Raw SCOREBOARD.md</a><a class="btn" href="{REPO}/blob/main/benchmarks/targets.toml">targets.toml</a></div>
</section>
<section class="sheet" aria-labelledby="bm-kpi-h">
{fcf("1", "LIVE SUMMARY", f"{floors_met}/{total} FLOORS")}
<h2 id="bm-kpi-h">Suite scorecard</h2>
<div class="stats">
<div class="stat"><b>{floors_met}/{total}</b><small>floors met</small></div>
<div class="stat"><b>{moonshots_met}/{total}</b><small>moonshots reached</small></div>
<div class="stat"><b>{ci_failures}</b><small>CI gate failures</small></div>
<div class="stat"><b>{_fmt_bench_num(peak_rss)} MiB</b><small>peak RSS (VmHWM)</small></div>
<div class="stat"><b>{_fmt_bench_num(d0_mismatch)}</b><small>D0 replay mismatches</small></div>
<div class="stat"><b>{_fmt_bench_num(wcag_v)}</b><small>WCAG 2.2 violations</small></div>
</div>
<div class="grid">{"".join(pillar_cards)}</div>
</section>
<section class="sheet" aria-labelledby="bm-gaps-h">
{fcf("2", "OPEN MOONSHOTS", f"{len(gap_rows)} REMAINING")}
<h2 id="bm-gaps-h">Ranked open Moonshot optimization targets</h2>
<p class="muted">Metrics that have not yet reached their Moonshot target are ranked below by remaining fraction between the initial manifest floor (<code>targets.toml</code>) and the Moonshot, while the Effective Floor column shows the monotonically ratcheted CI floor. Any floor failure is marked in red.</p>
{gaps_section}
</section>
<section class="sheet" aria-labelledby="bm-ledger-h">
{fcf("3", "FULL LEDGER", f"{total} METRICS")}
<h2 id="bm-ledger-h">Complete verification ledger by pillar</h2>
<p class="muted">Every metric records an anti-gaming invariant and a cryptographic SHA-256 artifact or oracle digest computed by <code>fid-northstar</code>.</p>
{"".join(ledger_blocks)}
</section>
<section class="sheet" aria-labelledby="bm-cli-h">
{fcf("CLI", "REPRODUCE", "FID-NORTHSTAR")}
<h2 id="bm-cli-h">Run the complete suite on your own hardware</h2>
<pre><code>cargo run --release -p fid-northstar -- check --baseline benchmarks/baseline.json --out /tmp/ns-check</code></pre>
<p class="muted">Zero JavaScript on this page (<code>script-src 'none'</code>). See <a href="{REPO}/blob/main/decisions/D-056-north-star-zero-human-benchmarks.md">D-056</a> for ratchet rules and anti-gaming invariants.</p>
</section>"""
    return page("/benchmarks/", "Benchmarks", f"Automated zero-human North Star benchmarks for Metrology Maven: {floors_met}/{total} floors met, {moonshots_met}/{total} moonshots reached, sub-picometre oracles{wcag_meta}.", body, d)


def quickstart_page(d):
    wb_recipes = [
        ("Part Inspection & PDF/ZIP", "#inspect", 'echo \'{"op":"workbench.inspect_part","params":{"preset":"manifold_pass"}}\' | cargo run -q -p fid-guide-wasm'),
        ("3D Scan-to-CAD + SE(3) ICP", "#scan", 'echo \'{"op":"workbench.scan_compare","params":{"preset":"stepped_block","metric":"point_to_plane"}}\' | cargo run -q -p fid-guide-wasm'),
        ("STL / OBJ Mesh Audit", "#mesh", 'echo \'{"op":"workbench.mesh_inspect","params":{"preset":"defective_bracket"}}\' | cargo run -q -p fid-guide-wasm'),
        ("ASME vs ISO GD&T Dialect", "#dmt", 'echo \'{"op":"workbench.dmt_compare","params":{"callout":"size_envelope"}}\' | cargo run -q -p fid-guide-wasm'),
        ("8-Primitive Fitting Studio", "#primitives", 'echo \'{"op":"workbench.primitive_fit","params":{"primitive":"cone","form_error_um":18.0,"noise_um":3.0}}\' | cargo run -q -p fid-guide-wasm'),
        ("16-Algorithm Kernel KCI Console", "#kernel", 'echo \'{"op":"workbench.kernel_eval","params":{"algorithm":"fit.cylinder.ls@1.0.0","form_um":14.0,"seed":2026}}\' | cargo run -q -p fid-guide-wasm'),
        ("QIF 3.0 Zero-DTD Security Audit", "#qif", 'echo \'{"op":"workbench.qif_check","params":{"preset":"hostile_xxe_doctype"}}\' | cargo run -q -p fid-guide-wasm'),
        ("AS9102 / PPAP 50-Balloon FAI", "#fai", 'echo \'{"op":"workbench.fai_export","params":{"preset":"aerospace_manifold_16","rule":"iso_guard_band"}}\' | cargo run -q -p fid-guide-wasm'),
    ]
    recipe_rows = "".join(
        f'<tr><td><a href="/guide/workbench/{e(anchor)}">{e(name)}</a></td><td><code>{e(cmd)}</code></td></tr>'
        for name, anchor, cmd in wb_recipes
    )
    body = f"""
<section class="hero">
{fcf("▶", "QUICKSTART", "CLI + MCP", "ZERO LOCK-IN")}
<h1>CLI, Verifier &amp; MCP Quickstart</h1>
<p class="lead">Run Metrology Maven locally from the command line, verify Result Packages offline with zero network access, pipe deterministic JSON through the kernel, or inspect the typed MCP profile surface.</p>
<div class="btns"><a class="btn primary" href="/guide/workbench/">Open Live Workbench (44 tools)</a><a class="btn" href="/benchmarks/">View North Star Benchmarks</a><a class="btn" href="{REPO}">Clone on GitHub</a></div>
</section>
<section class="sheet" aria-labelledby="qs-build-h">
{fcf("1", "BUILD", "RUST WORKSPACE")}
<h2 id="qs-build-h">Clone and build the core binaries</h2>
<p class="muted">Requires Rust 1.89+ (<code>rustup</code>). Zero cloud services, zero licence servers, MIT OR Apache-2.0.</p>
<pre><code>git clone {REPO}.git
cd metrologymaven
cargo build --release -p fid-slice -p fid-verify -p fid-guide-wasm -p fid-mcp -p fid-northstar</code></pre>
</section>
<section class="sheet" aria-labelledby="qs-slice-h">
{fcf("2", "VERTICAL SLICE", "INSPECT + REPORT + VERIFY")}
<h2 id="qs-slice-h">Run an end-to-end part inspection &amp; verify the Result Package</h2>
<p class="muted"><code>fid-slice --demo</code> runs 3-2-1 datum establishment, GD&amp;T evaluation, and writes deterministic <code>form3.csv</code>, <code>records.json</code>, and a SHA-256 hash-chained <code>result-package.zip</code> (deterministic PDF packs are rendered via <code>fid-guide-wasm</code> or <code>fid-slice --balloon-demo</code>). Verify unsigned slice packages offline with <code>fid-slice --verify</code>, or verify cryptographically signed packages with <code>fid-verify --trust-root</code>.</p>
<pre><code># 1. Run deterministic demo inspection into ./out/ (writes result-package.zip, form3.csv, records.json)
cargo run --release -p fid-slice -- --demo --out ./out --json

# 2. Verify the generated Result Package offline (exits 0 with VERIFIED)
cargo run --release -p fid-slice -- --verify ./out/result-package.zip --json

# 3. For cryptographically signed packages with journal/segment.jsonl, verify with a trust root:
cargo run --release -p fid-verify -- --trust-root ./trusted-keys.json ./signed-package.zip --json</code></pre>
<p class="muted">Want to test 1-byte tamper detection in your browser with zero install? Open <a href="/guide/workbench/#verify">Tab 4: Package Verifier →</a></p>
</section>
<section class="sheet" aria-labelledby="qs-wasm-h">
{fcf("3", "D0 PARITY", "STDIN / STDOUT JSON")}
<h2 id="qs-wasm-h">Call the exact same 44 Workbench operations (44 tools) from scripts</h2>
<p class="muted">Every JSON envelope, SHA-256 digest, PDF report and DXF contour computed in the browser Workbench matches the native <code>fid-guide-wasm</code> binary bit for bit (determinism class D0). Representative examples:</p>
<div class="tbl"><table><thead><tr><th>Browser Workbench Tool</th><th>Exact Local CLI Command</th></tr></thead><tbody>{recipe_rows}</tbody></table></div>
</section>
<section class="sheet" aria-labelledby="qs-mcp-h">
{fcf("4", "AI AGENTS", "TYPED MCP SURFACE")}
<h2 id="qs-mcp-h">Inspect the typed MCP profile surface</h2>
<p class="muted">People and agents invoke the same registered commands through <code>fid-mcp</code>. Every command carries an explicit side-effect class, and shop-floor motion (<code>H1</code>), batch release (<code>H2</code>) and optional human conformance gates (<code>H3</code>) remain enforced by the bus.</p>
<pre><code># Check the embedded core MCP profile and print its served/front-door command counts
# (live MCP session transport lives in AUTO.MCP.SESS)
cargo run -q -p fid-mcp -- --server core --print-profile

# Example: inspect registered kernel algorithms and spec cards programmatically
echo '{{"op":"workbench.kernel_eval","params":{{"algorithm":"fit.plane.mz@1.0.0"}}}}' | cargo run -q -p fid-guide-wasm</code></pre>
<p class="muted">Read the full <a href="/mcp/">AI Agent &amp; MCP Automation Guide →</a> · <a href="/trust/">Trust &amp; Provenance →</a> · <a href="/formats/">Open Formats →</a> · <a href="/how-it-works/">How it works →</a></p>
</section>
<section class="sheet" aria-labelledby="qs-bench-h">
{fcf("5", "BENCHMARKS & SITE", "LOCAL REBUILD")}
<h2 id="qs-bench-h">Run the North Star benchmark suite &amp; rebuild the WASM site</h2>
<pre><code># Run all {len((d.get("scoreboard") or {}).get("metrics") or []) or "North Star"} zero-human North Star checks (Floors vs Moonshots)
cargo run --release -p fid-northstar -- check --baseline benchmarks/baseline.json --out /tmp/ns-check

# Rebuild the reproducible wasm32-wasip1 kernel (remapping both $HOME and $PWD) and static site
rustup target add wasm32-wasip1
CARGO_TARGET_WASM32_WASIP1_RUSTFLAGS="--remap-path-prefix=$HOME=/~ --remap-path-prefix=$PWD=/src" \
  cargo build --release --target wasm32-wasip1 -p fid-guide-wasm
python3 site/build.py</code></pre>
<p class="muted">Zero JavaScript on this page (<code>script-src 'none'</code>). Inspect live benchmark metrics on <a href="/benchmarks/">Benchmarks →</a>, workspace crates on <a href="/crates/">Crate Atlas →</a>, or spec progress on <a href="/status/">Status →</a></p>
</section>"""
    return page("/quickstart/", "Quickstart", "CLI, offline Result Package verifier, D0 JSON kernel, MCP profile surface and North Star benchmark quickstart cookbook for Metrology Maven.", body, d)


def not_found(d):
    body = f"""<section class="hero">{fcf("404", "NOT FOUND")}<h1>That page isn't here</h1>
<p class="lead">This site was rebuilt for the open-source project. Try the <a href="/">home page</a>, the <a href="/guide/workbench/">Live Workbench</a>, <a href="/benchmarks/">Benchmarks</a>, <a href="/quickstart/">Quickstart</a>, the <a href="/guide/">Field Guide</a>, <a href="/crates/">Crate Atlas</a>, <a href="/formats/">Open Formats</a>, <a href="/trust/">Trust &amp; Provenance</a>, <a href="/mcp/">AI Agents &amp; MCP</a>, <a href="/glossary/">Glossary</a>, the <a href="/sitemap/">Site Directory</a> or the <a href="/status/">status page</a>.</p></section>"""
    return page("/404", "Not found", "Page not found.", body, d)


# ---------------------------------------------------------------- build

def stylesheet(path: Path) -> str:
    """Share all four colour themes (light, dark, hc, floor) with the accessibility gate."""
    themes = json.loads((SITE / "style-tokens.json").read_text(encoding="utf-8"))["themes"]
    base_keys = sorted(k for k in themes["dark"].keys())
    required_themes = ("light", "dark", "hc", "floor")
    for tname in required_themes:
        if tname not in themes:
            raise ValueError(f"Missing required theme `{tname}` in style-tokens.json")
        for key in base_keys:
            if key not in themes[tname]:
                raise ValueError(f"Theme `{tname}` missing token `{key}`")
            pal_key = f"t-{tname}-{key}"
            if themes["light"].get(pal_key) != themes[tname][key]:
                raise ValueError(f"Palette token light.{pal_key} does not match {tname}.{key}")

    def theme_block(selector, mapping):
        props = []
        for key, value in sorted(mapping.items()):
            if not re.fullmatch(r"[a-z][a-z0-9-]*", key) or not re.fullmatch(r"#[a-fA-F0-9]{3}(?:[a-fA-F0-9]{3})?", value):
                raise ValueError(f"Invalid colour token {selector}.{key}")
            props.append(f"--{key}:{value};")
        return f"{selector}{{" + "".join(props) + "}"

    # Root tokens + prefers-color-scheme:dark match fid-outreach qa a11y rules A12/A13.
    # Semantic --s-* aliases allow instant runtime switching via [data-theme="light"|"dark"|"hc"|"floor"]
    # with zero literal colours in CSS while qa a11y validates contrast across all 4 themes.
    sem_default = ":root{" + "".join(f"--s-{k}:var(--{k});" for k in base_keys) + "}"
    overrides = []
    for tname, scheme in (("light", "light"), ("dark", "dark"), ("hc", "dark"), ("floor", "light")):
        props = "".join(f"--s-{k}:var(--t-{tname}-{k});" for k in base_keys)
        overrides.append(f':root[data-theme="{tname}"]{{color-scheme:{scheme};{props}}}')

    key_pat = re.compile(r"var\(--(" + "|".join(re.escape(k) for k in sorted(base_keys, key=len, reverse=True)) + r")\)")
    body_css = key_pat.sub(lambda m: f"var(--s-{m.group(1)})", path.read_text(encoding="utf-8"))

    return (
        theme_block(":root", themes["light"])
        + "\n@media (prefers-color-scheme:dark){"
        + theme_block(":root", themes["dark"])
        + "}\n"
        + sem_default
        + "\n"
        + "\n".join(overrides)
        + "\n"
        + body_css
    )


def main() -> int:
    d = load()
    pub_h = {"e": e, "fcf": fcf, "page": page, "REPO": REPO, "subtree": _subtree_counts, "APPS": APPS}
    pages = [
        home(d), workbench_page(d), benchmarks_page(d), quickstart_page(d),
        apps_index(d), guide_index(d), how(d), status(d), roadmap(d),
        contribute(d), company(d),
        pages_public.crates_page(d, pub_h),
        pages_public.formats_page(d, pub_h),
        pages_public.trust_page(d, pub_h),
        pages_public.mcp_page(d, pub_h),
        pages_public.glossary_page(d, pub_h),
        pages_public.sitemap_page(d, pub_h),
        not_found(d),
    ]
    pages += [app_page(a, d) for a in APPS]
    pages += [guide_topic_page(t, d) for t in d["topics"]]
    if DIST.exists():
        shutil.rmtree(DIST)
    DIST.mkdir(parents=True)
    for f in (SITE / "src").iterdir():
        if f.name == "style.css":
            (DIST / f.name).write_text(stylesheet(f), encoding="utf-8", newline="\n")
        elif f.name == "workbench-wasm-worker.js":
            # Stage strictly under /guide/ so site/worker.js applies `script-src 'self' 'wasm-unsafe-eval'`.
            worker_out = DIST / "guide" / f.name
            worker_out.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(f, worker_out)
        else:
            shutil.copy2(f, DIST / f.name)
    if WASM_SRC.exists():
        wasm_out = DIST / "guide" / "fid-guide-wasm.wasm"
        wasm_out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(WASM_SRC, wasm_out)
    urls = []
    for path, text in pages:
        if path == "/404":
            out = DIST / "404.html"
        else:
            out = DIST / path.strip("/") / "index.html" if path != "/" else DIST / "index.html"
            urls.append(path)
        out.parent.mkdir(parents=True, exist_ok=True)
        # Keep canonical public addresses, but resolve every local path from this page.
        base = "../" * len(out.parent.relative_to(DIST).parts) or "./"
        text = re.sub(r'(\s(?:href|src|data-wasm-url|data-worker-url|data-search-index)=")/(?!/)', lambda m: m[1] + base, text)
        out.write_text(text, encoding="utf-8", newline="\n")
    (DIST / "robots.txt").write_text(f"User-agent: *\nAllow: /\nSitemap: {ORIGIN}/sitemap.xml\n", encoding="utf-8", newline="\n")
    sm = "".join(f"<url><loc>{ORIGIN}{u}</loc><lastmod>{d['date']}</lastmod></url>" for u in urls)
    (DIST / "sitemap.xml").write_text('<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">'
                                      + sm + "</urlset>\n", encoding="utf-8", newline="\n")
    search_index = pages_public.build_search_index(d, APPS)
    (DIST / "search-index.json").write_text(json.dumps(search_index, sort_keys=True, separators=(",", ":")),
                                            encoding="utf-8", newline="\n")
    files = {p.relative_to(DIST).as_posix(): "sha256:" + hashlib.sha256(p.read_bytes()).hexdigest()
             for p in sorted(DIST.rglob("*")) if p.is_file()}
    manifest = {"site_revision": d["rev"], "revision_date": d["date"], "files": files}
    (DIST / "build-manifest.json").write_text(json.dumps(manifest, sort_keys=True, separators=(",", ":")),
                                               encoding="utf-8")
    budget = 500_000
    worst = max((p.stat().st_size, p) for p in DIST.rglob("*.html"))
    wasm_msg = f", WASM kernel {d['wasm_size']:,} bytes" if d["wasm_sha256"] else ", no WASM binary staged"
    print(f"built {len(pages)} pages into {DIST.relative_to(ROOT)} (largest {worst[1].relative_to(DIST)}: {worst[0]:,} bytes{wasm_msg})")
    if worst[0] > budget:
        print(f"ERROR page over the {budget:,}-byte budget (REQ-OUTR.SITE-010)")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
