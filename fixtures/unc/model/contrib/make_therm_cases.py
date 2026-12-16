#!/usr/bin/env python3
"""Independent stdlib reference for UNC.MODEL.CONTRIB.THERM (CC-BY-4.0).

Written from spec/unc/model/contrib/therm/NODE.md and the pinned order documented in
crates/fid-kunc/src/contrib/thermal.rs. It never runs or reads the Rust code.

Writes three files:

- fixtures/unc/model/contrib/therm_cases.json: 50 seeded cases and a list of boundary cases.
  Each holds the inputs and either the error the pinned rules give (`partials_error` when
  only a partial overflows) or
  * `deviation` and `partials`: bit patterns of a Python model of the pinned operation order
    (IEEE-754 binary64);
  * `exact`: the exact deviation and partials (rational arithmetic), rounded to the nearest
    double.
  The script asserts that every modelled value of the seeded cases lies within the stated
  bound of the exact value, that the exact partials agree with exact central differences at a
  1e-6 relative step, and that AC-1 is within 1 ulp of the decimal 2.3e-6.
  It also holds the expected SHA-256 of two expanded sub-graphs.
- crates/fid-unc/contributors/uc_thermal.json and uc_thermal_no_scale.json: the shipped
  contributors `uc:thermal@1.0.0` and `uc:thermal-no-scale@1.0.0` (contributor/v1) with their
  digests over RFC 8785 canonical JSON.

Usage:
    python fixtures/unc/model/contrib/make_therm_cases.py           # write
    python fixtures/unc/model/contrib/make_therm_cases.py --check   # compare, exit 1 on drift
"""

from __future__ import annotations

import hashlib
import json
import math
import struct
import sys
from fractions import Fraction
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
CASES = HERE / "therm_cases.json"
SHIPPED = ROOT / "crates" / "fid-unc" / "contributors"
WITH_SCALE = SHIPPED / "uc_thermal.json"
NO_SCALE = SHIPPED / "uc_thermal_no_scale.json"

ALGORITHM = "unc.contrib.thermal@1.0.0"
SEED = 0x5448524D  # "THRM"
T0 = 293.15
U = Fraction(1, 2**53)
REL_BOUND = Fraction(40001, 10000) * U
MAX = struct.unpack(">d", bytes.fromhex("7fefffffffffffff"))[0]


# ---------------------------------------------------------------------------- encoding


def raw_hex(x: float) -> str:
    return struct.pack(">d", x).hex()


def f64_hex(x: float) -> str:
    return raw_hex(0.0 if x == 0.0 else x)


def canon(obj: object) -> bytes:
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")


def sha256_bytes(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


# ---------------------------------------------------------------------------- the pinned order


class Refused(Exception):
    def __init__(self, code: str, name: str | None = None, reason: str | None = None):
        super().__init__(code)
        self.code, self.name, self.reason = code, name, reason


def finite(name: str, v: float) -> float:
    if math.isnan(v) or math.isinf(v):
        raise Refused("invalid_input", name, "not_finite")
    return v


def body(who: str, alpha: float, t: float) -> tuple[float, float]:
    finite("alpha_" + who, alpha)
    if finite("t_" + who, t) <= 0.0:
        raise Refused("invalid_input", "t_" + who, "not_positive")
    return alpha, t - T0


def out(v: float) -> float:
    if math.isnan(v) or math.isinf(v):
        raise Refused("numeric")
    return v + 0.0


def model_values(c: tuple, want_partials: bool = True) -> tuple[float, list[float]]:
    """The deviation and its partials (length, alpha_part, t_part[, alpha_scale, t_scale])."""
    length, part, scale = c
    if finite("length", length) < 0.0:
        raise Refused("invalid_input", "length", "negative")
    length += 0.0
    ap, dp = body("part", *part)
    sc = None if scale is None else body("scale", *scale)
    r = ap * dp
    if sc is not None:
        r = r - sc[0] * sc[1]
    dev = out(length * r)
    if not want_partials:
        return dev, []
    partials = [out(r), out(length * dp), out(length * ap)]
    if sc is not None:
        partials += [out(-(length * sc[1])), out(-(length * sc[0]))]
    return dev, partials


# ---------------------------------------------------------------------------- exact values


def exact_dev(length: Fraction, part: tuple, scale: tuple | None) -> Fraction:
    r = part[0] * (part[1] - Fraction(T0))
    if scale is not None:
        r -= scale[0] * (scale[1] - Fraction(T0))
    return length * r


def flat(c: tuple) -> list[Fraction]:
    length, part, scale = c
    return [Fraction(v) for v in (length, *part, *(scale or ()))]


def exact_at(x: list[Fraction]) -> Fraction:
    return exact_dev(x[0], (x[1], x[2]), (x[3], x[4]) if len(x) == 5 else None)


def exact_partials(x: list[Fraction]) -> list[Fraction]:
    t0 = Fraction(T0)
    d = [exact_at(x) / x[0] if x[0] else exact_at([Fraction(1)] + x[1:]), x[0] * (x[2] - t0), x[0] * x[1]]
    if len(x) == 5:
        d += [-x[0] * (x[4] - t0), -x[0] * x[3]]
    return d


def check_bounds(c: tuple, dev: float, partials: list[float]) -> None:
    x = flat(c)
    t0 = Fraction(T0)
    size = abs(x[1] * (x[2] - t0)) + (abs(x[3] * (x[4] - t0)) if len(x) == 5 else 0)
    assert abs(Fraction(dev) - exact_at(x)) <= REL_BOUND * x[0] * size, c
    exact = exact_partials(x)
    for k, (got, want) in enumerate(zip(partials, exact)):
        assert abs(Fraction(got) - want) <= REL_BOUND * (size if k == 0 else abs(want)), (c, k)
        # REQ-002 for the formulas: the exact central difference at a 1e-6 relative step.
        h = x[k] * Fraction(1, 10**6)
        if h:
            up, down = list(x), list(x)
            up[k] += h
            down[k] -= h
            slope = (exact_at(up) - exact_at(down)) / (2 * h)
            assert abs(slope - want) <= abs(want) * Fraction(1, 10**8), (c, k)


# ---------------------------------------------------------------------------- seeded cases


class SplitMix:
    def __init__(self, seed: int):
        self.state = seed

    def next(self) -> int:
        self.state = (self.state + 0x9E3779B97F4A7C15) & 0xFFFFFFFFFFFFFFFF
        z = self.state
        z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & 0xFFFFFFFFFFFFFFFF
        z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & 0xFFFFFFFFFFFFFFFF
        return z ^ (z >> 31)

    def between(self, lo: float, hi: float) -> float:
        """A double in [lo, hi], from 53 random bits."""
        return lo + (hi - lo) * math.ldexp(float(self.next() >> 11), -53)


AC1 = (0.1, (11.5e-6, 295.15), None)


def seeded(rng: SplitMix, k: int) -> tuple:
    """Inputs inside the shipped ranges; every fifth case has no scale."""

    def one() -> tuple[float, float]:
        return rng.between(0.0, 30e-6), rng.between(283.15, 303.15)

    length = rng.between(0.0, 10.0)
    part, scale = one(), one()
    return length, part, None if k % 5 == 0 else scale


STEEL = (11.5e-6, 295.15)
INF = math.inf
# Hand-picked: the spec's "alpha_s = 0" next to no scale, equal expansions, zero and negative
# values, every refusal in order, and overflow.
EDGE = [
    AC1,
    (0.1, STEEL, (0.0, 295.15)),
    (0.5, STEEL, STEEL),
    (1.0, (23.0e-6, 298.15), (8.0e-6, 291.15)),
    (1.0, (11.5e-6, 291.15), None),
    (1.0, (-1.0e-6, 303.15), None),
    (0.0, STEEL, STEEL),
    (-0.0, STEEL, None),
    (1.0, (0.0, 283.15), None),
    (1.0, (11.5e-6, T0), (11.5e-6, T0)),
    (1.0, (1e-6, 4.0), None),
    (1.0, (1e-6, 1000.0), (2e-6, 900.0)),
    (math.nan, (math.nan, -1.0), None),
    (INF, STEEL, None),
    (-1.0, (INF, 295.15), None),
    (-5e-324, STEEL, None),
    (1.0, (INF, 0.0), None),
    (1.0, (11.5e-6, math.nan), STEEL),
    (1.0, (11.5e-6, 0.0), (math.nan, 0.0)),
    (1.0, (11.5e-6, -0.0), None),
    (1.0, (11.5e-6, -20.0), None),
    (1.0, STEEL, (math.nan, 0.0)),
    (1.0, STEEL, (11.5e-6, -INF)),
    (1.0, STEEL, (11.5e-6, 0.0)),
    (1.0, (1e300, 1e300), None),
    (1.0, (1e300, 1e300), (1e300, 1e300)),
    (MAX, (1.0, 300.0), None),
    (MAX, (0.0, 300.0), None),
    (MAX, (1e-3, 293.2), (2.0, T0)),
    (5e-324, (1e-6, 294.0), None),
]
N_SEEDED = 50


def case_record(c: tuple, bounds: bool) -> dict:
    length, part, scale = c
    rec = {"alpha_part": raw_hex(part[0]), "length": raw_hex(length), "t_part": raw_hex(part[1])}
    if scale is not None:
        rec["alpha_scale"] = raw_hex(scale[0])
        rec["t_scale"] = raw_hex(scale[1])
    try:
        dev, _ = model_values(c, want_partials=False)
    except Refused as r:
        err = {"code": r.code}
        if r.name is not None:
            err["name"] = r.name
            err["reason"] = r.reason
        rec["error"] = err
        return rec
    rec["deviation"] = f64_hex(dev)
    # A partial can overflow although the deviation does not.
    try:
        _, partials = model_values(c)
    except Refused as r:
        rec["partials_error"] = {"code": r.code}
        return rec
    if bounds:
        check_bounds(c, dev, partials)
    x = flat(c)
    rec["partials"] = [f64_hex(p) for p in partials]
    rec["exact"] = {"deviation": f64_hex(float(exact_at(x))), "partials": [f64_hex(float(p)) for p in exact_partials(x)]}
    return rec


# ---------------------------------------------------------------------------- the shipped contributors


TEMPERATURE_SOURCES = ["certificate", "dcc", "type_a_dataset"]
ALPHA_SOURCES = ["certificate", "declared"]
LENGTH_SOURCES = ["certificate", "dcc", "declared", "type_a_dataset"]


def param(name: str) -> dict:
    if name == "length":
        lo, hi, unit, kinds = 0.0, 10.0, "si:m", LENGTH_SOURCES
    elif name.startswith("alpha"):
        lo, hi, unit, kinds = 0.0, 30e-6, "si:K-1", ALPHA_SOURCES
    else:
        lo, hi, unit, kinds = 283.15, 303.15, "si:K", TEMPERATURE_SOURCES
    return {"max": f64_hex(hi), "min": f64_hex(lo), "name": name, "source_kinds": kinds, "unit": unit}


KIND = {"si:K": "temperature", "si:K-1": "thermal_expansion"}
PORTS = ["alpha_part", "t_part", "alpha_scale", "t_scale"]
NODE = "expansion_op"
OUTPUT = "length_deviation"


def unit_of(port: str) -> str:
    return "si:K-1" if port.startswith("alpha") else "si:K"


# The template's spreads are placeholders: `expand` refuses a thermal sub-graph unless the
# caller gave every uncertain input its own distribution.
TEMPLATE = {"alpha": (11.5e-6, 1e-6), "t": (T0, 1.0)}


def normal(mu: float, sigma: float) -> dict:
    return {"kind": "normal", "params": {"mu": f64_hex(mu), "sigma": f64_hex(sigma)}}


def model(name: str, ports: list[str], prefix: str, length: str, dists: dict, sources: dict | None) -> dict:
    inputs = []
    for p in sorted(ports):
        node = {"distribution": dists[p], "id": prefix + p, "quantity_kind": KIND[unit_of(p)], "unit": unit_of(p)}
        if sources is not None:
            node["source"] = sources[p]
        inputs.append(node)
    edges = [
        {"from": {"node": prefix + p, "port": "value"}, "to": {"node": prefix + NODE, "port": p}} for p in ports
    ] + [{"from": {"node": prefix + NODE, "port": "deviation"}, "to": {"node": prefix + OUTPUT, "port": "value"}}]
    edges.sort(key=lambda e: (e["to"]["node"], e["to"]["port"], e["from"]["node"], e["from"]["port"]))
    op_params = {"length": length}
    operator = {
        "algorithm_id": "unc.contrib.thermal",
        "algorithm_version": "1.0.0",
        "id": prefix + NODE,
        "params": op_params,
        "params_digest": sha256_bytes(canon(op_params)),
        "ports_in": [
            {"arity": "1", "name": p, "quantity_kind": KIND[unit_of(p)], "unit": unit_of(p)} for p in ports
        ],
        "ports_out": [{"name": "deviation", "quantity_kind": "length", "unit": "si:m"}],
    }
    return {
        "correlations": [],
        "edges": edges,
        "inputs": inputs,
        "name": name,
        "operators": [operator],
        "outputs": [{"id": prefix + OUTPUT, "quantity_kind": "length", "unit": "si:m"}],
        "schema": "uncertainty-model/v1",
        "semver": "1.0.0",
    }


def contributor(name: str, ports: list[str], applicability: list[str]) -> dict:
    dists = {p: normal(*TEMPLATE[p.split("_")[0]]) for p in ports}
    body_ = {
        "applicability": sorted(applicability),
        "id": f"uc:{name}@1.0.0",
        "params": [param(p) for p in sorted([*ports, "length"])],
        "references": [{"clause": "Reference temperature [unverified]", "designator": "ISO 1:2022"}],
        "schema": "contributor/v1",
        "semver": "1.0.0",
        "template": model(name, ports, "", "$param:length", dists, None),
    }
    full = dict(body_)
    full["digest"] = sha256_bytes(canon(body_))
    return full


def source(kind: str, label: str, author: str) -> dict:
    return {"author": author, "digest": sha256_bytes(label.encode("ascii")), "kind": kind}


def expanded_digests() -> dict[str, str]:
    """AC-3 without a scale, and the same part read off a glass scale."""
    dists = {
        "alpha_part": normal(11.5e-6, 1e-6),
        "t_part": normal(295.15, 0.2),
        "alpha_scale": normal(8.0e-6, 0.5e-6),
        "t_scale": normal(294.15, 0.1),
    }
    sources = {
        "alpha_part": source("declared", "fixture data sheet", "Planner"),
        "t_part": source("certificate", "fixture thermometer certificate", "Cal Lab"),
        "alpha_scale": source("certificate", "fixture scale certificate", "Cal Lab"),
        "t_scale": source("certificate", "fixture thermometer certificate", "Cal Lab"),
    }
    length = f64_hex(0.1)
    return {
        "no_scale": sha256_bytes(canon(model("thermal-no-scale", PORTS[:2], "temp1.", length, dists, sources))),
        "scale": sha256_bytes(canon(model("thermal", PORTS, "temp1.", length, dists, sources))),
    }


# ---------------------------------------------------------------------------- assembly


def build() -> dict[Path, str]:
    rng = SplitMix(SEED)
    cases = [case_record(seeded(rng, k), True) for k in range(N_SEEDED)]
    edge = [case_record(c, False) for c in EDGE]

    # AC-1 against the decimal value: within 1 ulp.
    dev, _ = model_values(AC1)
    ulp = Fraction(math.ulp(dev))
    assert abs(Fraction(dev) - Fraction(23, 10**7)) <= ulp
    check_bounds(*((AC1,) + model_values(AC1)))

    doc = {
        "ac1_decimal": f64_hex(2.3e-6),
        "algorithm": ALGORITHM,
        "cases": cases,
        "count": str(len(cases)),
        "edge": edge,
        "expanded_sha256": expanded_digests(),
        "license": "CC-BY-4.0",
        "rel_bound": "4.0001 * 2^-53",
        "seed": "0x5448524d",
        "t0": f64_hex(T0),
    }
    with_scale = contributor("thermal", PORTS, ["cmm", "length", "scale", "temperature"])
    no_scale = contributor("thermal-no-scale", PORTS[:2], ["length", "temperature"])

    def shipped(obj: dict) -> str:
        return json.dumps(obj, indent=2, sort_keys=True, ensure_ascii=True) + "\n"

    return {
        CASES: json.dumps(doc, indent=1, sort_keys=True, ensure_ascii=True) + "\n",
        WITH_SCALE: shipped(with_scale),
        NO_SCALE: shipped(no_scale),
    }


def main() -> int:
    files = build()
    if "--check" in sys.argv[1:]:
        bad = 0
        for p, text in files.items():
            if not p.is_file() or p.read_bytes() != text.encode("ascii"):
                print(f"drift: {p.relative_to(ROOT).as_posix()}", file=sys.stderr)
                bad += 1
        return 1 if bad else 0
    for p, text in files.items():
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(text.encode("ascii"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
