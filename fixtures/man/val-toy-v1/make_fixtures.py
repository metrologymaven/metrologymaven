#!/usr/bin/env python3
"""Deterministic fixture generator for KRN.MAN.VAL.RUN and KRN.MAN.VAL.RPT (CC-BY-4.0).

Generates fixtures/man/val-toy-v1/:
  - mappings.toml: versioned case-to-call mapping data
  - criteria/toy-set-1.0.toml: versioned pass-criteria file
  - release.json: 12 synthetic cases (6 planes incl. 1 deliberately failing case,
    6 circles) with exact reference parameters
  - cards/: spec cards of the two toy algorithms and of one without a case
  - report/ and report-withheld/: the report of expected_results.json, written here from the
    page of KRN.MAN.VAL.RPT and not with the Rust code; once with the set published and once not

expected_results.json is the pinned output of the harness (a Rust test compares it).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import pathlib
import struct
import sys

HERE = pathlib.Path(__file__).resolve().parent


def f64_hex(x: float) -> str:
    if x == 0.0:
        x = 0.0
    bits = struct.unpack(">Q", struct.pack(">d", x))[0]
    return f"0x{bits:016x}"


def unit(v: tuple[float, float, float]) -> list[float]:
    n = math.sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
    return [v[0] / n, v[1] / n, v[2] / n]


def basis_from_normal(n: list[float]) -> tuple[list[float], list[float]]:
    helper = [1.0, 0.0, 0.0] if abs(n[0]) < 0.9 else [0.0, 1.0, 0.0]
    u = [
        n[1] * helper[2] - n[2] * helper[1],
        n[2] * helper[0] - n[0] * helper[2],
        n[0] * helper[1] - n[1] * helper[0],
    ]
    un = math.sqrt(sum(c * c for c in u))
    u = [c / un for c in u]
    v = [
        n[1] * u[2] - n[2] * u[1],
        n[2] * u[0] - n[0] * u[2],
        n[0] * u[1] - n[1] * u[0],
    ]
    return u, v


def plane_points(origin: list[float], normal: list[float], scale: float) -> list[list[str]]:
    u, v = basis_from_normal(normal)
    grid = [
        (-1.0, -1.0),
        (1.0, -1.0),
        (1.0, 1.0),
        (-1.0, 1.0),
        (0.0, -1.5),
        (0.0, 1.5),
        (-1.5, 0.0),
        (1.5, 0.0),
    ]
    pts = []
    for a, b in grid:
        p = [origin[i] + scale * (a * u[i] + b * v[i]) for i in range(3)]
        pts.append([f64_hex(c) for c in p])
    return pts


def circle_points(centre: list[float], normal: list[float], radius: float) -> list[list[str]]:
    """Twelve points, 30 degrees apart. No cos or sin: their last bits differ between systems."""
    u, v = basis_from_normal(normal)
    half_root_3 = math.sqrt(3.0) / 2.0
    cosines = [1.0, half_root_3, 0.5, 0.0, -0.5, -half_root_3, -1.0, -half_root_3, -0.5, 0.0, 0.5, half_root_3]
    pts = []
    for k in range(12):
        ca, sa = cosines[k], cosines[(k - 3) % 12]
        p = [centre[i] + radius * (ca * u[i] + sa * v[i]) for i in range(3)]
        pts.append([f64_hex(c) for c in p])
    return pts


def make_mappings_toml() -> bytes:
    return (
        "# Versioned case-to-call mapping data for fixtures/man/val-toy-v1 (CC-BY-4.0)\n"
        'version = "val-map-toy@1"\n'
        "\n"
        "[[mapping]]\n"
        'set = "toy-set"\n'
        'primitive = "plane"\n'
        'case_type = "ls"\n'
        'algorithm = "toy.plane.ls@1.0.0"\n'
        "\n"
        'params = \'{"method":"orthogonal_ls"}\'\n'
        "\n"
        "[mapping.output]\n"
        'normal = "feature.n"\n'
        'point = "feature.p"\n'
        'rms = "stats.rms"\n'
        "\n"
        "[[mapping.compare_rules]]\n"
        'param = "point"\n'
        'kind = "plane_offset"\n'
        'normal_param = "normal"\n'
        "\n"
        "[[mapping.compare_rules]]\n"
        'param = "normal"\n'
        'kind = "direction"\n'
        "sign_invariant = true\n"
        "\n"
        "[[mapping.compare_rules]]\n"
        'param = "rms"\n'
        'kind = "scalar"\n'
        "\n"
        "[[mapping]]\n"
        'set = "toy-set"\n'
        'primitive = "circle"\n'
        'case_type = "ls"\n'
        'algorithm = "toy.circle.ls@1.0.0"\n'
        "\n"
        'params = \'{"method":"algebraic_ls"}\'\n'
        "\n"
        "[mapping.output]\n"
        'centre = "feature.c"\n'
        'normal = "feature.n"\n'
        'radius = "feature.r"\n'
        'rms = "stats.rms"\n'
        "\n"
        "[[mapping.compare_rules]]\n"
        'param = "centre"\n'
        'kind = "point3d"\n'
        "\n"
        "[[mapping.compare_rules]]\n"
        'param = "normal"\n'
        'kind = "direction"\n'
        "sign_invariant = true\n"
        "\n"
        "[[mapping.compare_rules]]\n"
        'param = "radius"\n'
        'kind = "scalar"\n'
        "\n"
        "[[mapping.compare_rules]]\n"
        'param = "rms"\n'
        'kind = "scalar"\n'
    ).encode("utf-8")


def make_criteria_toml() -> bytes:
    return (
        "# Versioned pass criteria for toy-set 1.0 (CC-BY-4.0; internal toy limits [unverified])\n"
        'set = "toy-set"\n'
        'version = "1.0"\n'
        "\n"
        "[limits]\n"
        "centre = 1.0e-8\n"
        "normal = 1.0e-8\n"
        "point = 1.0e-8\n"
        "radius = 1.0e-8\n"
        "rms = 1.0e-9\n"
    ).encode("utf-8")


def make_release_json() -> bytes:
    cases: list[dict[str, object]] = []

    plane_specs = [
        ("plane-01", [0.0, 0.0, 0.25], unit((0.0, 0.0, 1.0)), 0.1, 0.0),
        ("plane-02", [1.5, -0.5, 0.0], unit((1.0, 0.0, 0.0)), 0.2, 0.0),
        ("plane-03", [0.2, 0.3, -0.4], unit((1.0, 1.0, 1.0)), 0.15, 0.0),
        ("plane-04", [-0.7, 0.8, 0.9], unit((0.2, -0.5, 0.8)), 0.25, 0.0),
        ("plane-05", [0.0, -1.2, 0.6], unit((0.3, 0.4, -0.5)), 0.12, 0.0),
        # Deliberately failing case: reference point shifted +0.005 m along the normal.
        ("plane-06-fail", [0.1, 0.2, 0.3], unit((0.0, 0.0, 1.0)), 0.1, 0.005),
    ]
    for cid, orig, norm, scale, ref_shift in plane_specs:
        ref_pt = [orig[i] + ref_shift * norm[i] for i in range(3)]
        cases.append(
            {
                "case_id": cid,
                "set": "toy-set",
                "set_version": "1.0",
                "primitive": "plane",
                "case_type": "ls",
                "points": plane_points(orig, norm, scale),
                "reference": {
                    "point": {"value": [f64_hex(c) for c in ref_pt], "uncertainty": f64_hex(0.0)},
                    "normal": {"value": [f64_hex(c) for c in norm], "uncertainty": f64_hex(0.0)},
                    "rms": {"value": f64_hex(0.0), "uncertainty": f64_hex(0.0)},
                },
            }
        )

    circle_specs = [
        ("circle-01", [0.0, 0.0, 0.0], unit((0.0, 0.0, 1.0)), 0.05),
        ("circle-02", [0.5, -0.25, 0.1], unit((0.0, 0.0, 1.0)), 0.12),
        ("circle-03", [-0.3, 0.4, 0.2], unit((1.0, 0.0, 0.0)), 0.08),
        ("circle-04", [0.1, 0.2, -0.3], unit((0.0, 1.0, 0.0)), 0.15),
        ("circle-05", [0.25, -0.15, 0.35], unit((1.0, 1.0, 0.0)), 0.075),
        ("circle-06", [-0.4, -0.2, 0.5], unit((0.3, -0.4, 0.5)), 0.2),
    ]
    for cid, ctr, norm, rad in circle_specs:
        cases.append(
            {
                "case_id": cid,
                "set": "toy-set",
                "set_version": "1.0",
                "primitive": "circle",
                "case_type": "ls",
                "points": circle_points(ctr, norm, rad),
                "reference": {
                    "centre": {"value": [f64_hex(c) for c in ctr], "uncertainty": f64_hex(0.0)},
                    "normal": {"value": [f64_hex(c) for c in norm], "uncertainty": f64_hex(0.0)},
                    "radius": {"value": f64_hex(rad), "uncertainty": f64_hex(0.0)},
                    "rms": {"value": f64_hex(0.0), "uncertainty": f64_hex(0.0)},
                },
            }
        )

    assert len(cases) == 12
    body_bytes = json.dumps(cases, sort_keys=True, separators=(",", ":")).encode("utf-8")
    suite_digest = "sha256:" + hashlib.sha256(body_bytes).hexdigest()
    release = {
        "schema": "val-release/v1",
        "license": "CC-BY-4.0",
        "release_id": "val-toy-v1",
        "suite_digest": suite_digest,
        "cases": cases,
    }
    return (json.dumps(release, sort_keys=True, indent=2) + "\n").encode("utf-8")


HEAD = "Generated by `fid-val report`. Do not edit: a check compares it with a regenerated copy."
CARDS = [("circle", "Toy circle fit"), ("plane", "Toy plane fit"), ("sphere", "Toy sphere fit without a case")]
KERNEL = "1.2.3"
ARTIFACT = "sha256:" + hashlib.sha256(b"toy artifact").hexdigest()
LIMITS = {"centre": 1.0e-8, "normal": 1.0e-8, "point": 1.0e-8, "radius": 1.0e-8, "rms": 1.0e-9}


def sha256(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


def canonical(value: object) -> bytes:
    """RFC 8785 for ASCII strings, arrays and objects: counts are decimal strings, floats are bits."""
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode("utf-8")


def from_hex(bits: str) -> float:
    return struct.unpack(">d", bytes.fromhex(bits[2:]))[0]


def three_digits(x: float) -> str:
    mantissa, exponent = f"{x:.2e}".split("e")
    return f"{mantissa}e{int(exponent)}"


def make_card(shape: str, title: str) -> bytes:
    return (
        "# Toy spec card of fixtures/man/val-toy-v1 (CC-BY-4.0)\n"
        f'id = "toy.{shape}.ls@1.0.0"\n'
        f'title = "{title}"\n'
        'method = "Stands in for a fit in the tests of the validation harness."\n'
        'applicability = "Tests only."\n'
        'references = ["Metrology Maven spec node KRN.MAN.VAL.RPT."]\n'
        'determinism = "D0"\n'
        'input_arity = "1"\n'
        'failure_modes = ["None that is of interest."]\n'
        'validation = "fixtures/man/val-toy-v1"\n'
    ).encode("utf-8")


def status(row: dict) -> str:
    return "failed" if row["failed"] or row["not_run"] else "passed"


def make_report(results: dict, publish: bool) -> dict[str, bytes]:
    algorithms: dict[str, dict] = {f"toy.{shape}.ls@1.0.0": {} for shape, _ in CARDS}
    for case in results["cases"]:
        rows = algorithms[case["algorithm"]]
        key = (case["set"], case["set_version"], case["primitive"])
        row = rows.setdefault(key, {"passed": 0, "failed": 0, "not_run": 0, "worst": {}})
        row[case["outcome"]] += 1
        for param, bits in case["deviations"].items():
            row["worst"][param] = max(row["worst"].get(param, 0.0), from_hex(bits))
    overall = {
        algorithm: max((status(row) for row in rows.values()), key=["passed", "failed"].index)
        if rows
        else "no_reference_cases"
        for algorithm, rows in algorithms.items()
    }
    outcomes = [case["outcome"] for case in results["cases"]]
    limits = {k: f64_hex(v) for k, v in LIMITS.items()}
    criteria = sha256(canonical({"limits": limits, "set": "toy-set", "version": "1.0"}))
    report = canonical(
        {
            "artifact_sha256": ARTIFACT,
            "criteria_versions": [{"digest": criteria, "set": "toy-set", "version": "1.0"}],
            "kernel_semver": KERNEL,
            "mapping_version": results["mapping_version"],
            "per_algorithm": [
                {
                    "id": algorithm,
                    "per_set": [
                        {
                            "failed": str(row["failed"]),
                            "not_run": str(row["not_run"]),
                            "not_run_reasons": {},
                            "passed": str(row["passed"]),
                            "primitive": primitive,
                            "set": name,
                            "status": status(row),
                            "version": version,
                            "worst_deviation": {k: f64_hex(x) for k, x in row["worst"].items()} if publish else None,
                        }
                        for (name, version, primitive), row in sorted(rows.items())
                    ],
                    "status": overall[algorithm],
                }
                for algorithm, rows in sorted(algorithms.items())
            ],
            "rdl_release": results["release_id"],
            "rdl_suite_digest": results["suite_digest"],
            "schema": "val-report/v1",
            "unmapped": [],
        }
    )
    digest = sha256(report)
    page = f"""# Validation report of kernel {KERNEL}

{HEAD}

- Reference data: `{results["release_id"]}`, `{results["suite_digest"]}`
- Kernel artifact: `{ARTIFACT}`, the file that the command of this run named
- Mapping of cases to algorithms: `{results["mapping_version"]}`
- This report as JSON: `validation-report.json`, `{digest}`

## Results

- Cases: {outcomes.count("passed")} passed, {outcomes.count("failed")} failed, {outcomes.count("not_run")} not run
- Algorithms: {list(overall.values()).count("passed")} passed, {list(overall.values()).count("failed")} failed, \
{list(overall.values()).count("no_reference_cases")} without reference cases

An algorithm has passed only if every one of its cases has. A case that the kernel refused counts as not run, \
and its algorithm as failed.

Lengths are in metres and angles in radians, rounded to three digits; the JSON has the exact values. A case \
fails if its deviation and the uncertainty of the reference value are together above the limit, so a failed \
case can show a deviation below it. "Withheld" means that the terms of the reference set do not allow \
deviations here, or are not known.

| Algorithm | Set | Version | Shape | Result | Passed | Failed | Not run | Worst deviation |
|---|---|---|---|---|---|---|---|---|
"""
    out = {"validation-report.json": report}
    for algorithm, rows in sorted(algorithms.items()):
        evidence = (
            f'# {HEAD}\nalgorithm = "{algorithm}"\nrelease = "{KERNEL}"\nreport_digest = "{digest}"\n'
            f'status = "{overall[algorithm]}"\n'
        )
        if not rows:
            page += f"| {algorithm} | | | | no reference cases | | | | |\n"
        for (name, version, primitive), row in sorted(rows.items()):
            counts = (row["passed"], row["failed"], row["not_run"])
            worst = ", ".join(f"{k} {three_digits(x)}" for k, x in sorted(row["worst"].items()))
            cells = [algorithm, name, version, primitive, status(row), *map(str, counts), worst if publish else "withheld"]
            page += "| " + " | ".join(cells) + " |\n"
            evidence += (
                f'\n[[evidence]]\nset = "{name}"\nversion = "{version}"\nprimitive = "{primitive}"\nstatus = "{status(row)}"\n'
                "passed = %d\nfailed = %d\nnot_run = %d\n" % counts
            )
        out[f"cards/evidence/{algorithm}.toml"] = evidence.encode("utf-8")
    page += f"""
## Pass criteria

| Set | Version | Digest of the limits |
|---|---|---|
| toy-set | 1.0 | `{criteria}` |
"""
    out["validation-report.md"] = page.encode("utf-8")
    return out


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--check", action="store_true", help="Verify committed fixtures match generated bytes.")
    args = ap.parse_args()

    outputs = {
        HERE / "mappings.toml": make_mappings_toml(),
        HERE / "criteria" / "toy-set-1.0.toml": make_criteria_toml(),
        HERE / "release.json": make_release_json(),
    }
    for shape, title in CARDS:
        outputs[HERE / "cards" / f"toy.{shape}.ls@1.0.0.toml"] = make_card(shape, title)
    results = json.loads((HERE / "expected_results.json").read_bytes())
    for folder, publish in (("report", True), ("report-withheld", False)):
        for rel, content in make_report(results, publish).items():
            outputs[HERE / folder / rel] = content

    if args.check:
        ok = True
        for path, expected in outputs.items():
            if not path.exists():
                print(f"MISSING: {path}", file=sys.stderr)
                ok = False
                continue
            if path.read_bytes() != expected:
                print(f"DRIFT: {path}", file=sys.stderr)
                ok = False
        return 0 if ok else 1

    for path, content in outputs.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
