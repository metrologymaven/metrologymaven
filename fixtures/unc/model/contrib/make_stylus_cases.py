#!/usr/bin/env python3
"""Independent stdlib reference for UNC.MODEL.CONTRIB.STYLUS (CC-BY-4.0).

Written from spec/unc/model/contrib/stylus/NODE.md, the pinned order documented in
crates/fid-kunc/src/contrib/stylus.rs and the fid-num `red::norm2` rule (KRN.NUM.RED). It
never runs or reads the Rust code.

Writes two files:

- fixtures/unc/model/contrib/stylus_cases.json: for each case the four qualification values,
  the orientation, the tip radius deviation dr, and either the error the pinned rules give or
  * `u_r` / `size`: the bit patterns of a Python model of the pinned operation order
    (IEEE-754 binary64 arithmetic, correctly rounded square root from integer arithmetic,
    so no libm value is involved);
  * `exact_lo` / `exact_hi`: the doubles just below and above the exact u_r (rational
    arithmetic and integer square roots).
  The script asserts that every modelled u_r lies within
  REL_BOUND * u_r + ABS_FLOOR of the exact value (REL_BOUND = 4.0001 * 2^-53,
  ABS_FLOOR = 2^-1072), and that AC-1 is within 1 ulp of the decimal sqrt(0.05) * 1e-6.
  It also holds the expected SHA-256 of the expanded sub-graph of the AC-2 case.
- crates/fid-unc/contributors/uc_stylus_qual.json: the shipped contributor
  `uc:stylus-qual@1.0.0` (contributor/v1) with its digest over RFC 8785 canonical JSON.

Usage:
    python fixtures/unc/model/contrib/make_stylus_cases.py           # write
    python fixtures/unc/model/contrib/make_stylus_cases.py --check   # compare, exit 1 on drift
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
CASES = HERE / "stylus_cases.json"
SHIPPED = ROOT / "crates" / "fid-unc" / "contributors" / "uc_stylus_qual.json"

ALGORITHM = "unc.contrib.stylus_radius@1.0.0"
SEED = 0x5354594C  # "STYL"
U = Fraction(1, 2**53)
REL_BOUND = Fraction(40001, 10000) * U
ABS_FLOOR = Fraction(1, 2**1072)
MAX = struct.unpack(">d", bytes.fromhex("7fefffffffffffff"))[0]
SENS = {"external_diameter": 2.0, "internal_diameter": -2.0, "external_radius": 1.0, "internal_radius": -1.0}
ORIENTATIONS = ["external_diameter", "internal_diameter", "external_radius", "internal_radius"]


# ---------------------------------------------------------------------------- encoding


def f64_hex(x: float) -> str:
    if x == 0.0:
        x = 0.0
    return struct.pack(">d", x).hex()


def from_hex(s: str) -> float:
    return struct.unpack(">d", bytes.fromhex(s))[0]


def canon(obj: object) -> bytes:
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")


def sha256_bytes(data: bytes) -> str:
    return "sha256:" + hashlib.sha256(data).hexdigest()


# ---------------------------------------------------------------------------- exact helpers


def sqrt_bounds(q: Fraction) -> tuple[Fraction, Fraction]:
    """Rationals lo <= sqrt(q) <= hi with hi - lo below 2^-400 relative (q > 0)."""
    n, d = q.numerator, q.denominator
    # Scale by 4^e so that the integer square root has about 400 bits.
    e = (402 - (n.bit_length() - d.bit_length())) // 2
    if e >= 0:
        m = (n << (2 * e)) // d
        r = math.isqrt(m)
        return Fraction(r, 2**e), Fraction(r + 1, 2**e)
    m = n // (d << (-2 * e))
    r = math.isqrt(m)
    return Fraction(r * 2 ** (-e)), Fraction((r + 1) * 2 ** (-e))


def next_up(x: float) -> float:
    return math.nextafter(x, math.inf)


def next_down(x: float) -> float:
    return math.nextafter(x, -math.inf)


def bracket(lo: Fraction, hi: Fraction) -> tuple[float, float]:
    """Adjacent-or-equal doubles a <= lo <= hi <= b (finite inputs)."""
    a = float(lo)
    if Fraction(a) > lo:
        a = next_down(a)
    b = float(hi)
    if Fraction(b) < hi:
        b = next_up(b)
    return a, b


def sqrt_rn(x: float) -> float:
    """Correctly rounded square root of a double x >= 0, from integer arithmetic."""
    if x == 0.0:
        return x
    lo, hi = sqrt_bounds(Fraction(x))
    a, b = float(lo), float(hi)
    # A square root of a double is never exactly halfway between two doubles, and the
    # bounds are 2^-400 apart, so both round the same way.
    assert a == b, x
    return a


def ulp(x: float) -> Fraction:
    return Fraction(next_up(abs(x))) - Fraction(abs(x))


# ---------------------------------------------------------------------------- model of the pinned order


def pow2(k: int) -> float:
    return math.ldexp(1.0, k)


def exponent(m: float) -> int:
    return math.frexp(m)[1] - 1


def scale_factors(e: int) -> tuple[float, float]:
    if e > 1022:
        return pow2(-1022), pow2(1022 - e)
    if e >= -1022:
        return pow2(-e), 1.0
    return pow2(1022), pow2(-e - 1022)


class Refused(Exception):
    def __init__(self, code: str, name: str | None = None, reason: str | None = None):
        super().__init__(code)
        self.code, self.name, self.reason = code, name, reason


def norm2(xs: list[float]) -> float:
    """fid-num red.norm2 for at most 256 elements (one block)."""
    m = 0.0
    for x in xs:
        if abs(x) > m:
            m = abs(x)
    if m == 0.0:
        return 0.0
    e = exponent(m)
    d1, d2 = scale_factors(e)
    s, c = -0.0, -0.0
    for x in xs:
        y = x * d1 * d2
        t_in = y * y
        if math.isinf(t_in):
            raise Refused("numeric")
        t = s + t_in
        if abs(s) >= abs(t_in):
            c = c + ((s - t) + t_in)
        else:
            c = c + ((t_in - t) + s)
        s = t
    if math.isinf(s) or math.isinf(c):
        raise Refused("numeric")
    total = s if c == 0.0 else s + c
    if math.isinf(total):
        raise Refused("numeric")
    r = sqrt_rn(total)
    r = r * pow2(e) if e >= -1022 else r * pow2(e + 1022) * pow2(-1022)
    if math.isinf(r):
        raise Refused("numeric")
    return r


def check_value(name: str, x: float, positive: bool) -> float:
    if math.isnan(x) or math.isinf(x):
        raise Refused("invalid_input", name, "not_finite")
    if positive and not x > 0.0:
        raise Refused("invalid_input", name, "not_positive")
    if not positive and x < 0.0:
        raise Refused("invalid_input", name, "negative")
    return x + 0.0


def model_u_r(uref: float, k: float, ufit: float, form: float) -> float:
    uref = check_value("u_ref_expanded", uref, True)
    k = check_value("coverage_factor", k, True)
    ufit = check_value("u_fit", ufit, False)
    form = check_value("form_range", form, False)
    a = (uref * 0.5) / k if uref >= pow2(-1021) else (uref / k) * 0.5
    if math.isinf(a):
        raise Refused("numeric")
    c = form / sqrt_rn(12.0)
    u_r = norm2([a, ufit, c])
    if u_r == 0.0:
        raise Refused("invalid_input", "u_r", "underflow")
    return u_r


def model_size(uref: float, k: float, ufit: float, form: float, orientation: str, dr: float) -> tuple[float, float]:
    if math.isnan(dr) or math.isinf(dr):
        raise Refused("invalid_input", "r", "not_finite")
    u_r = model_u_r(uref, k, ufit, form)
    out = SENS[orientation] * dr
    if math.isinf(out):
        raise Refused("numeric")
    return u_r, out + 0.0


def exact_u_r_sq(uref: float, k: float, ufit: float, form: float) -> Fraction:
    a = Fraction(uref) / (2 * Fraction(k))
    return a * a + Fraction(ufit) * Fraction(ufit) + Fraction(form) * Fraction(form) / 12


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

    def below(self, n: int) -> int:
        return self.next() % n

    def mant(self) -> float:
        """A double in [1, 2) with a random 52-bit fraction."""
        return 1.0 + math.ldexp(float(self.next() >> 12), -52)

    def pow2_range(self, lo: int, hi: int) -> float:
        """mant * 2^e, e uniform in [lo, hi]."""
        return math.ldexp(self.mant(), lo + self.below(hi - lo + 1))

    def any_double(self) -> float:
        """A positive finite double with a uniformly drawn biased exponent (subnormals included)."""
        bits = (self.below(2047) << 52) | (self.next() >> 12)
        return struct.unpack(">d", struct.pack(">Q", bits))[0]


AC1 = (0.4e-6, 2.0, 0.1e-6, 0.6e-6)


def realistic(rng: SplitMix) -> tuple:
    uref = rng.pow2_range(-27, -17)
    kk = rng.below(5)
    k = [1.0, 2.0, 2.5, 3.0][kk] if kk < 4 else math.ldexp(rng.mant(), rng.below(4))
    ufit = 0.0 if rng.below(10) == 0 else rng.pow2_range(-30, -18)
    form = 0.0 if rng.below(10) == 0 else rng.pow2_range(-27, -17)
    orientation = ORIENTATIONS[rng.below(4)]
    dr = math.ldexp(rng.mant(), -24 + rng.below(5)) * (1.0 if rng.below(2) == 0 else -1.0)
    return uref, k, ufit, form, orientation, dr


def extreme(rng: SplitMix) -> tuple:
    uref = rng.any_double()
    k = rng.any_double() if rng.below(2) == 0 else rng.pow2_range(-60, 60)
    pick = rng.below(4)
    ufit = 0.0 if pick == 0 else rng.any_double()
    pick = rng.below(4)
    form = 0.0 if pick == 0 else rng.any_double()
    orientation = ORIENTATIONS[rng.below(4)]
    dr = rng.any_double() * (1.0 if rng.below(2) == 0 else -1.0)
    return uref, k, ufit, form, orientation, dr


# Hand-picked boundary cases: overflow just inside and outside, subnormal results, the
# underflow refusal and both branches of the halving rule.
EDGE = [
    (MAX, MAX, 0.0, 0.0, "external_radius", 1.0),
    (MAX, 0.5, 0.0, 0.0, "external_radius", 0.5),
    (MAX, 0.5, 0.0, 0.0, "external_diameter", 0.5),
    (MAX, 0.5, MAX, 0.0, "external_radius", 0.5),
    (MAX, 0.25, 0.0, 0.0, "external_radius", 0.5),
    (1e300, 1e-10, 0.0, 0.0, "internal_radius", 1.0),
    (MAX, 1.0, 0.0, MAX, "internal_diameter", 1.0),
    (0.0, 2.0, 0.0, 0.0, "external_radius", 1.0),
    (-0.0, 2.0, 0.0, 0.0, "external_radius", 1.0),
    (1e-6, 0.0, 0.0, 0.0, "external_radius", 1.0),
    (1e-6, -0.0, 0.0, 0.0, "external_radius", 1.0),
    (1e-6, 2.0, -1e-9, 0.0, "external_radius", 1.0),
    (1e-6, 2.0, -0.0, -0.0, "external_radius", 1.0),
    (1e-6, 2.0, 0.0, -1e-9, "external_radius", 1.0),
    (5e-324, 1.0, 0.0, 0.0, "external_radius", 1.0),
    (5e-324, 0.25, 0.0, 0.0, "external_radius", 1.0),
    (1e-320, 1.0, 0.0, 0.0, "internal_diameter", 3.0),
    (math.ldexp(1.0, -1021), 3.0, 0.0, 0.0, "external_radius", 1.0),
    (math.ldexp(1.0, -1021) * (1.0 - 2.0**-53), 3.0, 0.0, 0.0, "external_radius", 1.0),
    (math.ldexp(1.0, -1022), 1e-300, 0.0, 0.0, "external_radius", 1.0),
    (1e-6, 1e300, 1e-310, 1e-309, "external_radius", 1.0),
    (1e-6, 2.0, 1e-7, 2e-7, "internal_diameter", 1e308),
    (1e-6, 2.0, 1e-7, 2e-7, "internal_diameter", 5e-324),
    (1e-6, 2.0, 1e-7, 2e-7, "external_radius", -0.0),
    (5e-324, 1.0, 0.0, 5e-324, "external_radius", 1.0),
    (1e-6, 2.0, 1e-7, 2e-7, "external_diameter", MAX),
    (1e-6, 2.0, 1e-7, 2e-7, "internal_radius", MAX),
]

N_REALISTIC = 160
N_EXTREME = 56


def case_record(args: tuple) -> dict:
    uref, k, ufit, form, orientation, dr = args
    rec = {
        "coverage_factor": struct.pack(">d", k).hex(),
        "form_range": struct.pack(">d", form).hex(),
        "orientation": orientation,
        "u_fit": struct.pack(">d", ufit).hex(),
        "u_ref_expanded": struct.pack(">d", uref).hex(),
        "dr": struct.pack(">d", dr).hex(),
    }
    try:
        u_r, size = model_size(uref, k, ufit, form, orientation, dr)
    except Refused as r:
        err = {"code": r.code}
        if r.name is not None:
            err["name"] = r.name
            err["reason"] = r.reason
        rec["error"] = err
        return rec
    lo, hi = sqrt_bounds(exact_u_r_sq(uref, k, ufit, form))
    # The modelled value lies within the stated bound of the exact u_r.
    err = max(abs(Fraction(u_r) - lo), abs(Fraction(u_r) - hi))
    assert err <= REL_BOUND * lo + ABS_FLOOR, (args, float(err / Fraction(u_r)))
    a, b = bracket(lo, hi)
    rec["exact_lo"] = f64_hex(a)
    rec["exact_hi"] = f64_hex(b)
    rec["size"] = f64_hex(size)
    rec["u_r"] = f64_hex(u_r)
    return rec


# ---------------------------------------------------------------------------- the shipped contributor


PARAM_ORDER = ["coverage_factor", "form_range", "orientation", "u_fit", "u_ref_expanded"]
PARAMS = [
    {"name": "coverage_factor", "unit": "si:1", "min": 1.0, "max": 10.0, "source_kinds": ["certificate", "dcc"]},
    {"name": "form_range", "unit": "si:m", "min": 0.0, "max": 1e-4, "source_kinds": ["qualification"]},
    {"name": "orientation", "unit": "si:1", "min": -2.0, "max": 2.0, "source_kinds": ["declared"]},
    {"name": "tip_radius", "unit": "si:m", "min": 0.0, "max": 0.0, "source_kinds": ["qualification"]},
    {"name": "u_fit", "unit": "si:m", "min": 0.0, "max": 1e-4, "source_kinds": ["qualification"]},
    {"name": "u_ref_expanded", "unit": "si:m", "min": 1e-9, "max": 1e-4, "source_kinds": ["certificate", "dcc"]},
]
PORT_R = {"arity": "1", "name": "r", "quantity_kind": "length", "unit": "si:m"}
PORT_SIZE = {"name": "size", "quantity_kind": "length", "unit": "si:m"}


def operator(op_id: str, params: dict) -> dict:
    return {
        "algorithm_id": "unc.contrib.stylus_radius",
        "algorithm_version": "1.0.0",
        "id": op_id,
        "params": params,
        "params_digest": sha256_bytes(canon(params)),
        "ports_in": [PORT_R],
        "ports_out": [PORT_SIZE],
    }


# The template's tip radius spread: a placeholder. `expand` refuses any sub-graph whose
# tip radius input is not N(0, u_r) for the node's parameters, so only the typed expansion
# (which sets sigma = u_r) produces a sub-graph.
TEMPLATE_SIGMA = 1e-7


def model(prefix: str, op_params: dict, source: dict | None, sigma: float) -> dict:
    """The sub-graph in canonical order; `prefix` is "" for the template."""
    inp = {
        "distribution": {"kind": "normal", "params": {"mu": f64_hex(0.0), "sigma": f64_hex(sigma)}},
        "id": prefix + "tip_radius",
        "quantity_kind": "length",
        "unit": "si:m",
    }
    if source is not None:
        inp["source"] = source
    # Edges sorted by (target node, target port, source node, source port).
    edges = [
        {"from": {"node": prefix + "radius_op", "port": "size"}, "to": {"node": prefix + "size_deviation", "port": "value"}},
        {"from": {"node": prefix + "tip_radius", "port": "value"}, "to": {"node": prefix + "radius_op", "port": "r"}},
    ]
    edges.sort(key=lambda e: (e["to"]["node"], e["to"]["port"], e["from"]["node"], e["from"]["port"]))
    return {
        "correlations": [],
        "edges": edges,
        "inputs": [inp],
        "name": "stylus-qual",
        "operators": [operator(prefix + "radius_op", op_params)],
        "outputs": [{"id": prefix + "size_deviation", "quantity_kind": "length", "unit": "si:m"}],
        "schema": "uncertainty-model/v1",
        "semver": "1.0.0",
    }


def contributor() -> dict:
    params = []
    for p in PARAMS:
        params.append(
            {
                "max": f64_hex(p["max"]),
                "min": f64_hex(p["min"]),
                "name": p["name"],
                "source_kinds": sorted(p["source_kinds"]),
                "unit": p["unit"],
            }
        )
    refs = [
        {"clause": "Clause 4.3.3 [unverified]", "designator": "JCGM 100:2008"},
        {"clause": "Clause 4.3.7 [unverified]", "designator": "JCGM 100:2008"},
        {"clause": "Clause 5.1.2 [unverified]", "designator": "JCGM 100:2008"},
    ]
    body = {
        "applicability": ["cmm", "size", "stylus", "tactile"],
        "id": "uc:stylus-qual@1.0.0",
        "params": params,
        "references": refs,
        "schema": "contributor/v1",
        "semver": "1.0.0",
        "template": model("", {k: "$param:" + k for k in PARAM_ORDER}, None, TEMPLATE_SIGMA),
    }
    full = dict(body)
    full["digest"] = sha256_bytes(canon(body))
    return full


# The AC-2 expansion: instance `probe1`, internal diameter, AC-1 qualification values, the
# tip radius input N(0, u_r) with u_r from the bit model above. The source of `tip_radius`
# is the one the Rust test supplies.
AC2_INSTANCE = "probe1"
AC2_SOURCE = {"author": "Probe Lab Fixture", "digest": sha256_bytes(b"fixture qualification record"), "kind": "qualification"}


def ac2_expanded_digest() -> str:
    uref, k, ufit, form = AC1
    vals = {"coverage_factor": k, "form_range": form, "orientation": -2.0, "u_fit": ufit, "u_ref_expanded": uref}
    op_params = {key: f64_hex(vals[key]) for key in PARAM_ORDER}
    sigma = model_u_r(uref, k, ufit, form)
    return sha256_bytes(canon(model(AC2_INSTANCE + ".", op_params, AC2_SOURCE, sigma)))


# ---------------------------------------------------------------------------- assembly


def build() -> dict[Path, str]:
    rng = SplitMix(SEED)
    cases = [case_record(AC1 + ("internal_diameter", 1.0))]
    for _ in range(N_REALISTIC):
        cases.append(case_record(realistic(rng)))
    for _ in range(N_EXTREME):
        cases.append(case_record(extreme(rng)))
    for e in EDGE:
        cases.append(case_record(e))

    # AC-1 against the decimal value sqrt(0.05) * 1e-6: within 1 ulp.
    ac1 = from_hex(cases[0]["u_r"])
    lo, hi = sqrt_bounds(Fraction(5, 100) * Fraction(1, 10**12))
    assert max(abs(Fraction(ac1) - lo), abs(Fraction(ac1) - hi)) <= ulp(ac1)
    ac1_lo, ac1_hi = bracket(lo, hi)

    ok = 0
    for c in cases:
        if "error" not in c:
            ok += 1
    doc = {
        "abs_floor": f64_hex(float(ABS_FLOOR)),
        "ac1_decimal_lo": f64_hex(ac1_lo),
        "ac1_decimal_hi": f64_hex(ac1_hi),
        "ac2_expanded_sha256": ac2_expanded_digest(),
        "algorithm": ALGORITHM,
        "cases": cases,
        "count": str(len(cases)),
        "count_ok": str(ok),
        "license": "CC-BY-4.0",
        "rel_bound": "4.0001 * 2^-53",
        "seed": "0x5354594c",
    }
    pretty = lambda obj: json.dumps(obj, indent=1, sort_keys=True, ensure_ascii=True) + "\n"
    return {CASES: pretty(doc), SHIPPED: json.dumps(contributor(), indent=2, sort_keys=True, ensure_ascii=True) + "\n"}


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
