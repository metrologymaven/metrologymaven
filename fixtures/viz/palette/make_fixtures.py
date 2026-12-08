#!/usr/bin/env python3
"""Deterministic stdlib-only fixture generator & verifier for `VIZ.SHELL.PALETTE.*`
(`fixtures/viz/palette/`).

Generates canonical byte-exact fixtures shared across `VIZ.SHELL.PALETTE.SEARCH`,
`VIZ.SHELL.PALETTE.FORMS`, and `VIZ.SHELL.PALETTE.KEYMAP`:
  - `manifest-200.json`: 200 valid `CORE.REG.MAN` v1 commands in LF-free RFC 8785 canonical JSON,
    carrying the real `GEO.FRAME.UNITS` `quantity_catalogue_digest`, exact per-command SHA-256
    `definition_digest`s, all 11 side-effect classes (`R0..A0`), multiple namespaces (enabled &
    disabled in `test-app.toml`), GUI vs non-GUI exposure, `active`/`deprecated`/`hidden` lifecycle
    states, multi-major commands, `align.run_bestfit@1` with FPL selection + param preconditions,
    no-param `W2` `project.mark_checkpoint@1` for AC-4 journal parity on `min.fid`, valid
    `x-quantity`/`x-unit`/`x-ref`/`x-selector`/`x-untrusted`/`x-ui` keywords for `PALETTE.FORMS`
    and `PALETTE.KEYMAP`, and zero surface name collisions under `fid_surface::project`.
  - `manifest-200.digest`: `sha256:<hex>\\n` of `manifest-200.json`.
  - `catalog-en.json`: English `fid-i18n-catalog@1` with command titles & precondition messages.
  - `catalog-de.json`: German `fid-i18n-catalog@1` with translated titles & precondition messages.
  - `test-app.toml`: valid `ECO.APPS.MANIFEST.SCHEMA` v1 app manifest enabling
    `["align", "datum", "feature", "project", "view"]` with `forbidden_classes = ["M1"]`.

Usage:
  python3 fixtures/viz/palette/make_fixtures.py          # write/refresh fixtures
  python3 fixtures/viz/palette/make_fixtures.py --write  # write/refresh fixtures
  python3 fixtures/viz/palette/make_fixtures.py --check  # verify byte-for-byte & no extra files
"""

from __future__ import annotations

import copy
import hashlib
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[2]
CATALOGUE_DIGEST_PATH = (
    ROOT / "fixtures" / "core" / "reg" / "def" / "schema" / "catalogue" / "geo_frame_units.sha256"
)

SURFACES = ["cli", "mcp", "python", "gui", "control"]
SINCE_DATE = "2026-12-07"


def jcs(v: object) -> str:
    """RFC 8785 canonical JSON for fixture values (strings, bools, null, ints, arrays, objects)."""
    if v is None:
        return "null"
    if v is True:
        return "true"
    if v is False:
        return "false"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, float):
        if v != v or v in (float("inf"), float("-inf")) or v != int(v) or abs(v) >= 1e21:
            raise ValueError(f"fixture float must be integral: {v!r}")
        return str(int(v))
    if isinstance(v, str):
        return json.dumps(v, ensure_ascii=False)
    if isinstance(v, list):
        return "[" + ",".join(jcs(x) for x in v) + "]"
    if isinstance(v, dict):
        keys = sorted(v, key=lambda k: k.encode("utf-16-be"))
        return "{" + ",".join(json.dumps(k, ensure_ascii=False) + ":" + jcs(v[k]) for k in keys) + "}"
    raise TypeError(f"unsupported JSON type: {type(v)}")


def sha256_digest(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def empty_result_schema() -> dict[str, object]:
    return {
        "type": "object",
        "additionalProperties": False,
        "properties": {
            "ok": {"type": "boolean"},
        },
    }


def make_decl(
    cmd_id: str,
    *,
    major: int = 1,
    title: str,
    description: str,
    side_effect: str = "R0",
    mcp_projection: str | None = None,
    determinism: str = "D0",
    idempotency: str = "natural",
    fs_effect: str = "none",
    undo: str = "not_undoable",
    preconditions: list[dict[str, object]] | None = None,
    effects: list[str] | None = None,
    algorithms: list[str] | None = None,
    exposure: list[str] | None = None,
    lifecycle: dict[str, object] | None = None,
    human_only: bool = False,
    network: str = "none",
    web: str = "available",
    web_note: str | None = None,
    cli_bare: bool = False,
    params_schema: dict[str, object] | None = None,
    result_schema: dict[str, object] | None = None,
) -> dict[str, object]:
    if mcp_projection is None:
        if side_effect in ("M1", "S1", "A0"):
            mcp_projection = "never"
        elif side_effect in ("W3", "X1", "D1"):
            mcp_projection = "request_only"
        else:
            mcp_projection = "exposed"
    if exposure is None:
        exposure = ["cli", "gui"] if side_effect in ("M1", "S1", "A0") else ["cli", "mcp", "gui"]
    if lifecycle is None:
        lifecycle = {"state": "active", "since": SINCE_DATE}
    if params_schema is None:
        params_schema = {
            "type": "object",
            "additionalProperties": False,
            "properties": {},
        }
    if result_schema is None:
        result_schema = empty_result_schema()

    decl: dict[str, object] = {
        "id": cmd_id,
        "major": major,
        "title": title,
        "description": description,
        "params_schema": params_schema,
        "result_schema": result_schema,
        "side_effect": side_effect,
        "mcp_projection": mcp_projection,
        "determinism": determinism,
        "idempotency": idempotency,
        "fs_effect": fs_effect,
        "undo": undo,
        "preconditions": preconditions if preconditions is not None else [],
        "effects": effects if effects is not None else [],
        "algorithms": algorithms if algorithms is not None else [],
        "exposure": sorted(exposure, key=SURFACES.index),
        "lifecycle": lifecycle,
        "human_only": human_only,
        "network": network,
        "web": web,
        "cli_bare": cli_bare,
    }
    if web_note is not None:
        decl["web_note"] = web_note
    return decl


def build_curated_decls() -> list[dict[str, object]]:
    """Curated commands covering AC-1..AC-5, all 11 classes, multi-major, and PALETTE.FORMS/KEYMAP."""
    return [
        # 1. AC-2 & AC-3 centerpiece: align.run_bestfit@1 (context + deferred params precondition)
        make_decl(
            "align.run_bestfit",
            title="Run Best-Fit Alignment",
            description="Align selected scan or feature geometry to nominal CAD by least-squares best-fit.",
            side_effect="W2",
            undo="head_move",
            preconditions=[
                {
                    "bound": 16,
                    "expr": "selection.count > 0",
                    "message_key": "precondition.align.requires_selection",
                },
                {
                    "bound": 16,
                    "expr": "params.tolerance > 0",
                    "message_key": "precondition.align.positive_tolerance",
                },
            ],
            effects=["AlignmentComputed"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["tolerance"],
                "properties": {
                    "tolerance": {
                        "type": "number",
                        "x-quantity": "length",
                        "x-unit": "mm",
                        "minimum": 0,
                        "maximum": 100,
                    },
                    "max_iterations": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 500,
                    },
                    "target": {
                        "type": "string",
                        "x-ref": "feature",
                        "x-selector": "single",
                    },
                },
                "x-ui": {
                    "menu": ["Align", "Best-Fit"],
                    "shortcut": "Ctrl+Shift+B",
                    "synonyms": ["icp", "least squares fit", "best fit"],
                },
            },
        ),
        # 2. Competing bestfit match with 2-segment message_key (valid AxTree ReasonCode!)
        make_decl(
            "align.run_bestfit_features",
            title="Run Best-Fit Alignment on Features",
            description="Align extracted geometric features to nominal datums using best-fit optimization.",
            side_effect="W2",
            undo="head_move",
            preconditions=[
                {
                    "bound": 16,
                    "expr": "selection.count > 0",
                    "message_key": "align.no_selection",
                }
            ],
            effects=["AlignmentComputed"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["tolerance"],
                "properties": {
                    "tolerance": {"type": "number", "x-quantity": "length", "x-unit": "mm"},
                    "features": {
                        "type": "array",
                        "items": {"type": "string", "x-ref": "feature"},
                        "minItems": 1,
                        "maxItems": 64,
                    },
                },
                "x-ui": {"menu": ["Align", "Best-Fit Features"], "synonyms": ["feature fit"]},
            },
        ),
        # 3. Competing bestfit R0 inspection command (no precondition, no required params)
        make_decl(
            "align.inspect_bestfit_residuals",
            title="Inspect Best-Fit Residuals",
            description="Summarize residual RMS and maximum deviation from the active best-fit alignment.",
            side_effect="R0",
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "properties": {},
                "x-ui": {"menu": ["Align", "Inspect Residuals"], "synonyms": ["rms", "residuals"]},
            },
        ),
        # 4. align.run_321@1
        make_decl(
            "align.run_321",
            title="Run 3-2-1 Datum Alignment",
            description="Construct a 3-2-1 coordinate frame from primary plane, secondary axis, and origin.",
            side_effect="W2",
            undo="head_move",
            preconditions=[
                {"bound": 16, "expr": "doc.open", "message_key": "precondition.doc.requires_open"}
            ],
            effects=["AlignmentComputed"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["primary_datum"],
                "properties": {
                    "primary_datum": {"type": "string", "x-ref": "datum", "x-selector": "single"},
                    "angle_offset": {"type": "number", "x-quantity": "angle", "x-unit": "deg"},
                },
                "x-ui": {"menu": ["Align", "3-2-1"], "synonyms": ["datum frame", "abc"]},
            },
        ),
        # 5. align.run_rps@1 (nested object + array of quantities for PALETTE.FORMS)
        make_decl(
            "align.run_rps",
            title="Run Reference Point System Alignment",
            description="Solve iterative RPS datum point alignment over constrained point targets.",
            side_effect="W2",
            undo="head_move",
            preconditions=[
                {"bound": 16, "expr": "doc.open", "message_key": "precondition.doc.requires_open"}
            ],
            effects=["AlignmentComputed"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["points"],
                "properties": {
                    "points": {
                        "type": "array",
                        "minItems": 3,
                        "maxItems": 32,
                        "items": {
                            "type": "object",
                            "additionalProperties": False,
                            "required": ["id", "limit"],
                            "properties": {
                                "id": {"type": "string", "x-ref": "element"},
                                "limit": {"type": "number", "x-quantity": "length", "x-unit": "mm"},
                            },
                        },
                    },
                    "weighted": {"type": "boolean"},
                },
                "x-ui": {"menu": ["Align", "RPS"], "synonyms": ["rps", "reference points"]},
            },
        ),
        # 6. Deprecated GUI-visible alignment command
        make_decl(
            "align.legacy_fit",
            title="Legacy Fit Alignment",
            description="Deprecated alignment workflow superseded by align.run_bestfit@1.",
            side_effect="W2",
            undo="head_move",
            exposure=["cli", "gui"],
            lifecycle={
                "state": "deprecated",
                "since": "2026-06-01",
                "replaced_by": "align.run_bestfit@1",
            },
            effects=["AlignmentComputed"],
        ),
        # 7. Hidden alignment command (MUST be excluded from GUI palette)
        make_decl(
            "align.hidden_debug",
            title="Hidden Alignment Debug",
            description="Internal diagnostic command hidden from GUI palette.",
            side_effect="R0",
            exposure=["cli", "gui"],
            lifecycle={"state": "hidden", "since": "2026-06-01"},
        ),
        # 8. Non-GUI command (CLI + MCP only -> MUST be excluded from GUI palette)
        make_decl(
            "align.cli_dump",
            title="Dump Alignment Matrix CLI",
            description="Headless CLI/MCP diagnostic dump excluded from GUI surfaces.",
            side_effect="R0",
            exposure=["cli", "mcp"],
        ),
        # 9. AC-4 centerpiece: no-parameter W2 command for Palette vs CLI journal equivalence
        make_decl(
            "project.mark_checkpoint",
            title="Mark Project Checkpoint",
            description="Append a deterministic checkpoint marker event on the active project branch.",
            side_effect="W2",
            determinism="D0",
            undo="head_move",
            effects=["CheckpointMarked"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "properties": {},
                "x-ui": {
                    "menu": ["Project", "Mark Checkpoint"],
                    "shortcut": "Ctrl+Shift+M",
                    "synonyms": ["checkpoint", "milestone", "bookmark"],
                },
            },
        ),
        # 10. S1 command (mcp_projection == never, STILL GUI-visible per UX.COMP.CMD!)
        make_decl(
            "project.sign_record",
            title="Sign Inspection Record",
            description="Apply an electronic signature to the active inspection record.",
            side_effect="S1",
            mcp_projection="never",
            human_only=True,
            undo="not_undoable",
            exposure=["cli", "gui"],
            preconditions=[
                {
                    "bound": 16,
                    "expr": "doc.open && !doc.read_only",
                    "message_key": "precondition.doc.writable",
                }
            ],
            effects=["RecordSigned"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["reason"],
                "properties": {
                    "reason": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 256,
                        "x-untrusted": True,
                    }
                },
                "x-ui": {"menu": ["Project", "Sign Record"], "synonyms": ["esig", "attest"]},
            },
        ),
        # 11. W3 command (non-undoable release)
        make_decl(
            "project.release_fai",
            title="Release FAI Package",
            description="Finalize and release the First Article Inspection package.",
            side_effect="W3",
            mcp_projection="request_only",
            human_only=True,
            undo="not_undoable",
            effects=["PackageReleased"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["package_name"],
                "properties": {
                    "package_name": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 128,
                        "x-untrusted": True,
                    }
                },
                "x-ui": {"menu": ["Project", "Release FAI"], "synonyms": ["release", "publish"]},
            },
        ),
        # 12. X1 command (network egress)
        make_decl(
            "project.export_bundle",
            title="Export Signed Bundle",
            description="Transmit a signed inspection bundle to an approved destination.",
            side_effect="X1",
            mcp_projection="request_only",
            network="egress",
            undo="not_undoable",
            effects=["BundleExported"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["destination"],
                "properties": {
                    "destination": {"type": "string", "minLength": 1, "maxLength": 128, "x-untrusted": True},
                },
                "x-ui": {"menu": ["Project", "Export Bundle"], "synonyms": ["send", "egress"]},
            },
        ),
        # 13. D1 command (device network)
        make_decl(
            "project.connect_tracker",
            title="Connect Laser Tracker",
            description="Open a device session to a calibrated metrology laser tracker.",
            side_effect="D1",
            mcp_projection="request_only",
            network="device",
            undo="not_undoable",
            effects=["DeviceConnected"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["host"],
                "properties": {
                    "host": {"type": "string", "minLength": 1, "maxLength": 128, "x-untrusted": True},
                },
                "x-ui": {"menu": ["Project", "Connect Tracker"], "synonyms": ["laser", "device"]},
            },
        ),
        # 14. view.fit_all@1 (no required params, multi-major v1)
        make_decl(
            "view.fit_all",
            major=1,
            title="Fit All in Viewport",
            description="Frame all visible inspection elements inside the active 3D viewport.",
            side_effect="R0",
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "properties": {},
                "x-ui": {
                    "menu": ["View", "Fit All"],
                    "shortcut": "F",
                    "synonyms": ["zoom extents", "frame scene", "reset camera"],
                },
            },
        ),
        # 15. view.fit_all@2 (multi-major v2, optional margin param)
        make_decl(
            "view.fit_all",
            major=2,
            title="Fit All in Viewport v2",
            description="Frame all visible elements with configurable border margin.",
            side_effect="R0",
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "properties": {
                    "margin": {"type": "number", "x-quantity": "length", "x-unit": "mm", "minimum": 0},
                },
                "x-ui": {"menu": ["View", "Fit All v2"], "synonyms": ["zoom extents"]},
            },
        ),
        # 16. datum.create_plane@1 (enum, boolean, angle quantity, x-ref)
        make_decl(
            "datum.create_plane",
            title="Create Datum Plane",
            description="Construct a primary or secondary datum plane from selected points.",
            side_effect="W2",
            undo="head_move",
            effects=["DatumCreated"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["label"],
                "properties": {
                    "label": {"type": "string", "enum": ["A", "B", "C", "D"]},
                    "constrained": {"type": "boolean"},
                    "tilt_limit": {"type": "number", "x-quantity": "angle", "x-unit": "deg"},
                    "source": {"type": "string", "x-ref": "feature", "x-selector": "single"},
                },
                "x-ui": {"menu": ["Datum", "Create Plane"], "synonyms": ["datum a", "plane"]},
            },
        ),
        # 17. feature.measure_bore@1 (R1)
        make_decl(
            "feature.measure_bore",
            title="Measure Cylinder Bore",
            description="Evaluate bore diameter and cylindricity against nominal tolerance.",
            side_effect="R1",
            determinism="D1",
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["nominal_diameter"],
                "properties": {
                    "nominal_diameter": {"type": "number", "x-quantity": "length", "x-unit": "mm"},
                    "targets": {
                        "type": "array",
                        "items": {"type": "string", "x-ref": "feature"},
                        "x-selector": "list",
                    },
                },
                "x-ui": {"menu": ["Feature", "Measure Bore"], "synonyms": ["cylinder", "hole"]},
            },
        ),
        # 18. feature.set_label@1 (W1)
        make_decl(
            "feature.set_label",
            title="Set Feature Label",
            description="Rename a geometric feature label.",
            side_effect="W1",
            undo="head_move",
            effects=["FeatureRenamed"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["label"],
                "properties": {
                    "label": {"type": "string", "minLength": 1, "maxLength": 64, "x-untrusted": True},
                },
                "x-ui": {"menu": ["Feature", "Rename"], "synonyms": ["rename"]},
            },
        ),
        # 19. feature.sample_probe@1 (I1)
        make_decl(
            "feature.sample_probe",
            title="Sample Live Probe Point",
            description="Read one live probe contact reading without mutating stored geometry.",
            side_effect="I1",
            determinism="N",
        ),
        # 20. Non-enabled namespace `cmm` with M1 (mcp_projection == never, GUI-exposed!)
        make_decl(
            "cmm.move_probe",
            title="Move CMM Probe",
            description="Command physical CMM probe motion to a collision-checked target point.",
            side_effect="M1",
            mcp_projection="never",
            human_only=True,
            undo="not_undoable",
            exposure=["cli", "gui"],
            effects=["ProbeMoved"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["clearance"],
                "properties": {
                    "clearance": {"type": "number", "x-quantity": "length", "x-unit": "mm", "minimum": 1},
                },
                "x-ui": {"menu": ["CMM", "Move Probe"], "synonyms": ["jog", "motion"]},
            },
        ),
        # 21. Non-enabled namespace `admin` with A0 (mcp_projection == never, GUI-exposed!)
        make_decl(
            "admin.set_policy",
            title="Set Site Policy",
            description="Update machine-scope administrative policy rules.",
            side_effect="A0",
            mcp_projection="never",
            human_only=True,
            undo="not_undoable",
            exposure=["cli", "gui"],
            web="unavailable",
            web_note="Desktop administration only.",
            effects=["PolicyUpdated"],
            params_schema={
                "type": "object",
                "additionalProperties": False,
                "required": ["policy_name"],
                "properties": {
                    "policy_name": {"type": "string", "minLength": 1, "maxLength": 64, "x-untrusted": True},
                },
                "x-ui": {"menu": ["Admin", "Set Policy"], "synonyms": ["governance"]},
            },
        ),
    ]


def build_all_200_decls() -> list[dict[str, object]]:
    decls = build_curated_decls()
    existing_keys = {(str(d["id"]), int(d["major"])) for d in decls}

    # Distribution to reach exact 200 commands:
    # Enabled namespaces in test-app.toml: align, datum, feature, project, view
    # Non-enabled namespaces: cmm, scan, report, admin
    generated_specs: list[tuple[str, int]] = [
        ("align", 22),
        ("datum", 24),
        ("feature", 26),
        ("project", 24),
        ("view", 23),
        ("cmm", 15),
        ("scan", 15),
        ("report", 15),
        ("admin", 15),
    ]
    # 21 curated + 179 generated = 200 exact commands!
    assert len(decls) + sum(n for _, n in generated_specs) == 200

    schema_kinds = ["none", "length", "angle", "enum", "string", "bool_int", "ref"]
    for ns, count in generated_specs:
        for i in range(1, count + 1):
            cmd_id = f"{ns}.op_{i:03d}"
            assert (cmd_id, 1) not in existing_keys
            existing_keys.add((cmd_id, 1))

            # Vary exposure, lifecycle, side-effect class, and parameter schemas deterministically.
            is_non_gui = (i % 7 == 0)
            is_hidden = (not is_non_gui) and (i % 11 == 0)
            is_deprecated = (not is_non_gui) and (not is_hidden) and (i % 9 == 0)

            if ns == "cmm" and i % 5 == 0:
                se = "M1"
                human_only = True
                undo = "not_undoable"
                exposure = ["cli"] if is_non_gui else ["cli", "gui"]
            elif ns == "admin" and i % 5 == 0:
                se = "A0"
                human_only = True
                undo = "not_undoable"
                exposure = ["cli"] if is_non_gui else ["cli", "gui"]
            elif i % 4 == 0:
                se = "W2"
                human_only = False
                undo = "head_move"
                exposure = ["cli", "mcp"] if is_non_gui else ["cli", "mcp", "gui"]
            elif i % 4 == 1:
                se = "R0"
                human_only = False
                undo = "not_undoable"
                exposure = ["cli", "mcp"] if is_non_gui else ["cli", "mcp", "gui"]
            elif i % 4 == 2:
                se = "R1"
                human_only = False
                undo = "not_undoable"
                exposure = ["cli", "mcp"] if is_non_gui else ["cli", "mcp", "gui"]
            else:
                se = "W1"
                human_only = False
                undo = "head_move"
                exposure = ["cli", "mcp"] if is_non_gui else ["cli", "mcp", "gui"]

            if is_hidden:
                lifecycle = {"state": "hidden", "since": "2026-06-01"}
            elif is_deprecated:
                lifecycle = {"state": "deprecated", "since": "2026-06-01"}
            else:
                lifecycle = {"state": "active", "since": SINCE_DATE}

            kind = schema_kinds[(i + len(ns)) % len(schema_kinds)]
            if kind == "none":
                ps: dict[str, object] = {
                    "type": "object",
                    "additionalProperties": False,
                    "properties": {},
                    "x-ui": {"menu": [ns.capitalize(), f"Op {i:03d}"], "synonyms": [f"{ns} action {i}"]},
                }
            elif kind == "length":
                ps = {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["distance"],
                    "properties": {
                        "distance": {"type": "number", "x-quantity": "length", "x-unit": "mm", "minimum": 0},
                    },
                    "x-ui": {"menu": [ns.capitalize(), f"Op {i:03d}"], "synonyms": [f"{ns} length {i}"]},
                }
            elif kind == "angle":
                ps = {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["angle"],
                    "properties": {
                        "angle": {"type": "number", "x-quantity": "angle", "x-unit": "deg"},
                    },
                    "x-ui": {"menu": [ns.capitalize(), f"Op {i:03d}"], "synonyms": [f"{ns} angle {i}"]},
                }
            elif kind == "enum":
                ps = {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["mode"],
                    "properties": {
                        "mode": {"type": "string", "enum": ["fast", "standard", "strict"]},
                    },
                    "x-ui": {"menu": [ns.capitalize(), f"Op {i:03d}"], "synonyms": [f"{ns} mode {i}"]},
                }
            elif kind == "string":
                ps = {
                    "type": "object",
                    "additionalProperties": False,
                    "properties": {
                        "note": {"type": "string", "minLength": 1, "maxLength": 120, "x-untrusted": True},
                    },
                    "x-ui": {"menu": [ns.capitalize(), f"Op {i:03d}"], "synonyms": [f"{ns} note {i}"]},
                }
            elif kind == "bool_int":
                ps = {
                    "type": "object",
                    "additionalProperties": False,
                    "properties": {
                        "preview": {"type": "boolean"},
                        "samples": {"type": "integer", "minimum": 1, "maximum": 1000},
                    },
                    "x-ui": {"menu": [ns.capitalize(), f"Op {i:03d}"], "synonyms": [f"{ns} sample {i}"]},
                }
            else:
                ps = {
                    "type": "object",
                    "additionalProperties": False,
                    "required": ["target"],
                    "properties": {
                        "target": {"type": "string", "x-ref": "element", "x-selector": "single"},
                    },
                    "x-ui": {"menu": [ns.capitalize(), f"Op {i:03d}"], "synonyms": [f"{ns} element {i}"]},
                }

            preconds: list[dict[str, object]] = []
            if i % 6 == 0:
                preconds = [
                    {
                        "bound": 16,
                        "expr": "doc.open",
                        "message_key": "precondition.doc.requires_open",
                    }
                ]

            web = "unavailable" if se == "A0" else "available"
            web_note = "Desktop administration only." if se == "A0" else None

            decls.append(
                make_decl(
                    cmd_id,
                    title=f"{ns.capitalize()} Operation {i:03d}",
                    description=f"Synthetic palette command {cmd_id}@1 for fixture coverage.",
                    side_effect=se,
                    undo=undo,
                    exposure=exposure,
                    lifecycle=lifecycle,
                    human_only=human_only,
                    preconditions=preconds,
                    effects=[f"{ns.capitalize()}OpApplied"] if se in ("W1", "W2", "W3", "M1", "S1", "A0") else [],
                    params_schema=ps,
                    web=web,
                    web_note=web_note,
                )
            )

    assert len(decls) == 200
    return decls


def build_manifest_bytes(catalogue_digest: str) -> bytes:
    decls = build_all_200_decls()
    commands = []
    for decl in sorted(decls, key=lambda d: (str(d["id"]).encode("utf-8"), int(d["major"]))):
        body = copy.deepcopy(decl)
        body["definition_digest"] = sha256_digest(jcs(body).encode("utf-8"))
        commands.append(body)
    doc = {
        "commands": commands,
        "format": 1,
        "quantity_catalogue_digest": catalogue_digest,
    }
    return jcs(doc).encode("utf-8")


CATALOG_EN = {
    "format": "fid-i18n-catalog@1",
    "locale": "en",
    "messages": {
        "align.no_selection": "Select at least one feature before running feature best-fit alignment.",
        "cmd.align.inspect_bestfit_residuals.title": "Inspect Best-Fit Residuals",
        "cmd.align.run_321.param.angle_offset.label": "Angle Offset",
        "cmd.align.run_321.param.primary_datum.label": "Primary Datum",
        "cmd.align.run_321.title": "Run 3-2-1 Datum Alignment",
        "cmd.align.run_bestfit.param.max_iterations.label": "Maximum Iterations",
        "cmd.align.run_bestfit.param.target.label": "Target Feature",
        "cmd.align.run_bestfit.param.tolerance.label": "Alignment Tolerance",
        "cmd.align.run_bestfit.title": "Run Best-Fit Alignment",
        "cmd.align.run_bestfit_features.param.features.label": "Target Features",
        "cmd.align.run_bestfit_features.param.tolerance.label": "Alignment Tolerance",
        "cmd.align.run_bestfit_features.title": "Run Best-Fit Alignment on Features",
        "cmd.align.run_rps.param.points.id.label": "Reference Element",
        "cmd.align.run_rps.param.points.label": "RPS Control Points",
        "cmd.align.run_rps.param.points.limit.label": "Point Deviation Limit",
        "cmd.align.run_rps.param.weighted.label": "Weighted Fit",
        "cmd.align.run_rps.title": "Run Reference Point System Alignment",
        "cmd.datum.create_plane.param.constrained.label": "Constrained Orientation",
        "cmd.datum.create_plane.param.label.label": "Datum Label",
        "cmd.datum.create_plane.param.source.label": "Source Feature",
        "cmd.datum.create_plane.param.tilt_limit.label": "Tilt Limit",
        "cmd.feature.measure_bore.param.nominal_diameter.label": "Nominal Diameter",
        "cmd.feature.measure_bore.param.targets.label": "Target Features",
        "cmd.project.mark_checkpoint.title": "Mark Project Checkpoint",
        "cmd.project.sign_record.param.reason.label": "Signature Reason",
        "cmd.project.sign_record.title": "Sign Inspection Record",
        "cmd.view.fit_all.title": "Fit All in Viewport",
        "precondition.align.positive_tolerance": "Alignment tolerance must be strictly positive.",
        "precondition.align.requires_selection": "Select at least one element to run best-fit alignment.",
        "precondition.doc.requires_open": "Open a project before running this command.",
        "precondition.doc.writable": "Project must be open and writable.",
    },
    "version": 1,
}

CATALOG_DE = {
    "format": "fid-i18n-catalog@1",
    "locale": "de",
    "messages": {
        "align.no_selection": "Mindestens ein Merkmal für die Best-Fit-Ausrichtung auswählen.",
        "cmd.align.inspect_bestfit_residuals.title": "Best-Fit-Residuen prüfen",
        "cmd.align.run_321.param.angle_offset.label": "Winkelversatz",
        "cmd.align.run_321.param.primary_datum.label": "Primärbezug",
        "cmd.align.run_321.title": "3-2-1-Bezugsausrichtung ausführen",
        "cmd.align.run_bestfit.param.max_iterations.label": "Maximale Iterationen",
        "cmd.align.run_bestfit.param.target.label": "Zielmerkmal",
        "cmd.align.run_bestfit.param.tolerance.label": "Ausrichtungstoleranz",
        "cmd.align.run_bestfit.title": "Best-Fit-Ausrichtung ausführen",
        "cmd.align.run_bestfit_features.param.features.label": "Zielmerkmale",
        "cmd.align.run_bestfit_features.param.tolerance.label": "Ausrichtungstoleranz",
        "cmd.align.run_bestfit_features.title": "Merkmals-Best-Fit-Ausrichtung ausführen",
        "cmd.align.run_rps.param.points.id.label": "Bezugselement",
        "cmd.align.run_rps.param.points.label": "RPS-Referenzpunkte",
        "cmd.align.run_rps.param.points.limit.label": "Punkt-Abweichungsgrenze",
        "cmd.align.run_rps.param.weighted.label": "Gewichtete Einpassung",
        "cmd.align.run_rps.title": "RPS-Ausrichtung ausführen",
        "cmd.datum.create_plane.param.constrained.label": "Eingeschränkte Ausrichtung",
        "cmd.datum.create_plane.param.label.label": "Bezugsbuchstabe",
        "cmd.datum.create_plane.param.source.label": "Quellmerkmal",
        "cmd.datum.create_plane.param.tilt_limit.label": "Neigungsgrenze",
        "cmd.feature.measure_bore.param.nominal_diameter.label": "Nenndurchmesser",
        "cmd.feature.measure_bore.param.targets.label": "Zielmerkmale",
        "cmd.project.mark_checkpoint.title": "Projekt-Prüfpunkt setzen",
        "cmd.project.sign_record.param.reason.label": "Signaturbegründung",
        "cmd.project.sign_record.title": "Prüfprotokoll signieren",
        "cmd.view.fit_all.title": "Alles im Ansichtsfenster einpassen",
        "precondition.align.positive_tolerance": "Die Ausrichtungstoleranz muss positiv sein.",
        "precondition.align.requires_selection": "Mindestens ein Element muss für Best-Fit ausgewählt sein.",
        "precondition.doc.requires_open": "Öffnen Sie zuerst ein Projekt.",
        "precondition.doc.writable": "Das Projekt muss geöffnet und beschreibbar sein.",
    },
    "version": 1,
}

TEST_APP_TOML = """# VIZ.SHELL.PALETTE.SEARCH AC-1 test application manifest (ECO.APPS.MANIFEST.SCHEMA v1).
schema = 1
id = "inspect"
status = "alpha"
status_scope = "Palette search test app covering scan-to-CAD inspection namespaces"
known_gaps = []
namespaces = ["align", "datum", "feature", "project", "view"]
forbidden_classes = ["M1"]
panels = ["viz.results", "viz.tree", "viz.viewport"]
layout = "inspect.default"

[branding]
name = "placeholder-inspect"
icon = "placeholder-inspect-icon"
colours = ["placeholder-accent"]
internal = true
"""


KEYMAP_OVERRIDES_VALID = {
    "overrides": [
        {
            "action": "view.fit_all@1",
            "chord": "Ctrl+Shift+F",
            "op": "rebind",
            "scope": "global",
        }
    ],
    "version": 1,
}

KEYMAP_OVERRIDES_CONFLICT = {
    "overrides": [
        {
            "action": "view.fit_all@1",
            "chord": "Ctrl+K",
            "op": "rebind",
            "scope": "global",
        }
    ],
    "version": 1,
}

KEYMAP_OVERRIDES_RESERVED = {
    "overrides": [
        {
            "action": "view.fit_all@1",
            "chord": "Alt+F4",
            "op": "rebind",
            "scope": "global",
        }
    ],
    "version": 1,
}


def build_outputs() -> dict[str, bytes]:
    catalogue_digest = CATALOGUE_DIGEST_PATH.read_text(encoding="utf-8").strip()
    manifest_bytes = build_manifest_bytes(catalogue_digest)
    manifest_digest = (sha256_digest(manifest_bytes) + "\n").encode("utf-8")
    return {
        "catalog-de.json": jcs(CATALOG_DE).encode("utf-8"),
        "catalog-en.json": jcs(CATALOG_EN).encode("utf-8"),
        "keymap-overrides-conflict.json": jcs(KEYMAP_OVERRIDES_CONFLICT).encode("utf-8"),
        "keymap-overrides-reserved.json": jcs(KEYMAP_OVERRIDES_RESERVED).encode("utf-8"),
        "keymap-overrides-valid.json": jcs(KEYMAP_OVERRIDES_VALID).encode("utf-8"),
        "manifest-200.digest": manifest_digest,
        "manifest-200.json": manifest_bytes,
        "test-app.toml": TEST_APP_TOML.encode("utf-8"),
    }


def main(argv: list[str]) -> int:
    mode = "--write"
    if len(argv) == 2 and argv[1] in ("--check", "--write"):
        mode = argv[1]
    elif len(argv) > 1:
        sys.stderr.write("usage: make_fixtures.py [--check | --write]\n")
        return 2

    outputs = build_outputs()
    allowed = set(outputs.keys()) | {"make_fixtures.py"}

    if mode == "--check":
        errors: list[str] = []
        if not HERE.is_dir():
            sys.stderr.write(f"error: missing fixture directory {HERE}\n")
            return 1
        for entry in sorted(HERE.iterdir()):
            if entry.name.startswith(".") or entry.name == "__pycache__":
                continue
            if entry.name not in allowed:
                errors.append(f"EXTRA: unexpected file {entry.relative_to(HERE)}")
        for name, expected in sorted(outputs.items()):
            if b"\r" in expected:
                errors.append(f"CR byte in generated payload {name}")
                continue
            target = HERE / name
            if not target.is_file():
                errors.append(f"MISSING: {target}")
                continue
            actual = target.read_bytes()
            if actual != expected:
                errors.append(
                    f"MISMATCH: {target} (actual={len(actual)} B, expected={len(expected)} B)"
                )
        if errors:
            for e in errors:
                sys.stderr.write(f"error: {e}\n")
            return 1
        return 0

    HERE.mkdir(parents=True, exist_ok=True)
    for name, data in sorted(outputs.items()):
        if b"\r" in data:
            sys.stderr.write(f"error: CR byte in generated payload {name}\n")
            return 1
        (HERE / name).write_bytes(data)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
