#!/usr/bin/env python3
"""Calls of every algorithm in the kernel table (KRN.MAN.ASM). Stdlib only; CC-BY-4.0, invented data.

Writes calls-v1.txt: at least one call per registered fit in the encoding that the kernel reads, written here
from the description on the spec page and not with the crate. The points are exact rational points of
each shape, moved a few micrometres, every coordinate rounded once.

golden-v1.txt has the same calls with the kernel's answers. The crate writes it (see
crates/fid-kernel/tests/calls.rs). --check compares its calls and the digests in its answers.

Usage: make_fixtures.py [--check]
"""

import hashlib
import json
import pathlib
import struct
import sys
from fractions import Fraction as Q

HERE = pathlib.Path(__file__).resolve().parent
N = 24
# An orthonormal frame with rational entries, and an origin (metres).
E1, E2, E3 = [(Q(2, 3), Q(-1, 3), Q(2, 3)), (Q(2, 3), Q(2, 3), Q(-1, 3)), (Q(-1, 3), Q(2, 3), Q(2, 3))]
O = (Q(1, 100), Q(1, 50), Q(3, 100))


def at(x, y, z):
    return tuple(O[k] + x * E1[k] + y * E2[k] + z * E3[k] for k in range(3))


def turn(t):
    """(cos, sin) of an angle, for any rational t."""
    return (1 - t * t) / (1 + t * t), 2 * t / (1 + t * t)


def off(k):
    """A deviation of at most 5 um."""
    return Q((7 * k) % 11 - 5, 10 ** 6)


def around(k):
    return turn(Q(2 * k - N + 1, 8))


def along(k):
    return Q((5 * k) % N, 1000)


def point(k):
    return at(off(k), off(k + 3), off(k + 5))


def line(k):
    return at(along(k), off(k), off(k + 4))


def line2(k):
    return at(along(k), off(k), Q(0))


def plane(k):
    return at(along(k), Q((3 * k) % 7, 500), off(k))


def circle(k):
    (c, s), r = around(k), Q(1, 80) + off(k)
    return at(r * c, r * s, Q(0))


def circle3(k):
    (c, s), r = around(k), Q(1, 80) + off(k)
    return at(r * c, r * s, off(k + 2))


def sphere(k):
    (c, s), (a, b), r = around(k), turn(Q((5 * k) % N - 12, 16)), Q(1, 80) + off(k)
    return at(r * c * a, r * s * a, r * b)


def ellipse(k):
    c, s = around(k)
    return at((Q(1, 50) + off(k)) * c, (Q(1, 80) + off(k)) * s, Q(0))


def slot(k):
    """Every third point on a side of 20 mm, the others on the ends of 25 mm width."""
    (c, s), r = around(k), Q(1, 80) + off(k)
    if k % 3 == 0:
        return at(along(k) - Q(23, 2000), r if k % 2 else -r, Q(0))
    return at(r * c + (Q(1, 50) if c > 0 else Q(-1, 50)), r * s, Q(0))


def rectangle(k):
    """Six points on every side of 40 mm by 25 mm."""
    x, y, t = Q(1, 50) + off(k), Q(1, 80) + off(k), Q(k // 4 - 2, 200)
    return at(*[(t, y), (x, t), (t, -y), (-x, t)][k % 4], Q(0))


def cylinder(k):
    (c, s), r = around(k), Q(1, 80) + off(k)
    return at(r * c, r * s, along(k))


def out_of_cylinder(k):
    """The direction from the axis to point k, rounded: the normal of the cylinder there."""
    c, s = around(k)
    return tuple(c * E1[i] + s * E2[i] for i in range(3))


def cone(k):
    (c, s), h = around(k), along(k)
    r = Q(1, 200) + h / 2 + off(k)
    return at(r * c, r * s, h)


def paraboloid(k):
    """A dish of 40 mm focal length, radii of 10 to 40 mm."""
    (c, s), r = around(k), Q(1, 100) + Q(3, 100) * Q((7 * k) % N, N)
    return at(r * c, r * s, r * r / Q(16, 100) + off(k))


def torus(k):
    """A tube of 3 mm about a circle of 12 mm."""
    c, sn = around(k)
    d, e = turn(Q((5 * k) % N, 6) - 2)
    r = Q(3, 1000) + off(k)
    return at((Q(12, 1000) + r * d) * c, (Q(12, 1000) + r * d) * sn, r * e)


TOL = {"rock_tol": Q(1, 10 ** 9), "side_tol": Q(1, 10 ** 12)}
TRUST = {"boundary_tol": Q(1, 10 ** 9), "tr_fraction": Q(1, 5)}


def face(outward):
    return {"outward": outward, **TOL}


def around_it(side):
    return {"side": side, **TOL}


IN_PLANE = {"projection_plane": {"n": E3, "p": O}}
CASES = [
    # name, algorithm, points, constraints, seed
    ("point", "fit.point.ls@1.0.0", point, {}, None),
    ("line2", "fit.line2.ls@1.0.0", line2, IN_PLANE, None),
    ("line3", "fit.line3.ls@1.0.0", line, {}, None),
    ("plane", "fit.plane.ls@1.0.0", plane, {}, None),
    ("circle2", "fit.circle2.ls@1.0.0", circle, {"fixed_radius": Q(1, 80), **IN_PLANE}, None),
    ("circle3", "fit.circle3.ls@1.0.0", circle3, {}, None),
    ("sphere", "fit.sphere.ls@1.0.0", sphere, {}, None),
    ("ellipse", "fit.ellipse.ls@1.0.0", ellipse, IN_PLANE, None),
    ("cylinder", "fit.cylinder.ls@1.0.0", cylinder, {}, 7),
    ("cylinder-axis", "fit.cylinder.ls@1.0.0", cylinder, {"fixed_axis_direction": E3}, 0),
    ("cylinder-normals", "fit.cylinder.ls@1.0.0", cylinder, {}, 7),
    ("cone", "fit.cone.ls@1.0.0", cone, {}, 1),
    ("line2-mz", "fit.line2.mz@1.0.0", line2, IN_PLANE, None),
    ("plane-mz", "fit.plane.mz@1.0.0", plane, {}, None),
    ("line3-mz", "fit.line3.mz@1.0.0", line, {}, None),
    ("circle2-mz", "fit.circle2.mz@1.0.0", circle, IN_PLANE, 18446744073709551615),
    ("cylinder-mz", "fit.cylinder.mz@1.0.0", cylinder, {}, 2),
    ("cylinder-mc", "fit.cylinder.mc@1.0.0", cylinder, {}, 3),
    ("circle2-mc", "fit.circle2.mc@1.0.0", circle, IN_PLANE, None),
    ("sphere-mc", "fit.sphere.mc@1.0.0", sphere, {}, None),
    ("sphere-mz", "fit.sphere.mz@1.0.0", sphere, {}, 5),
    ("slot", "fit.slot.ls@1.0.0", slot, IN_PLANE, None),
    ("rectangle", "fit.rectangle.ls@1.0.0", rectangle, IN_PLANE, None),
    ("cone-mz", "fit.cone.mz@1.0.0", cone, {}, 1),
    ("ellipse-mz", "fit.ellipse.mz@1.0.0", ellipse, IN_PLANE, 1),
    ("torus", "fit.torus.ls@1.0.0", torus, {}, 1),
    ("paraboloid", "fit.paraboloid.ls@1.0.0", paraboloid, {}, 1),
    ("slot-mz", "fit.slot.mz@1.0.0", slot, IN_PLANE, None),
    ("rectangle-mz", "fit.rectangle.mz@1.0.0", rectangle, IN_PLANE, None),
    # Fits with settings (fit-settings@1): the last member of a case.
    ("circle2-mi", "fit.circle2.mi@1.0.0", circle, IN_PLANE, 1, TRUST),
    ("sphere-mi", "fit.sphere.mi@1.0.0", sphere, {}, 2, TRUST),
    ("cylinder-mi", "fit.cylinder.mi@1.0.0", cylinder, {}, 3, TRUST),
    ("line2-tan", "fit.line2.tan_minimax@1.0.0", line2, IN_PLANE, None, face(E2)),
    ("line2-tan-l1", "fit.line2.tan_l1@1.0.0", line2, IN_PLANE, None, face(E2)),
    ("line2-tan-l2", "fit.line2.tan_l2@1.0.0", line2, IN_PLANE, None, face(E2)),
    ("plane-tan", "fit.plane.tan_minimax@1.0.0", plane, {}, 1, face(E3)),
    ("plane-tan-l1", "fit.plane.tan_l1@1.0.0", plane, {}, 1, face(E3)),
    ("plane-tan-l2", "fit.plane.tan_l2@1.0.0", plane, {}, 1, face(E3)),
    ("cylinder-tan", "fit.cylinder.tan_minimax@1.0.0", cylinder, {}, 1, around_it("outer")),
    ("cylinder-tan-l1", "fit.cylinder.tan_l1@1.0.0", cylinder, {"fixed_axis_direction": E3}, 1, around_it("outer")),
    ("cylinder-tan-l2", "fit.cylinder.tan_l2@1.0.0", cylinder, {"fixed_axis_direction": E3}, 1, around_it("inner")),
    # Refused, see REFUSED.
    ("sphere-mi-other", "fit.sphere.mi@1.0.0", sphere, {}, 2, face(E3)),
    ("sphere-mi-region", "fit.sphere.mi@1.0.0", sphere, {}, 2, {"boundary_tol": Q(1, 10 ** 9), "tr_fraction": Q(0)}),
    ("plane-two-points", "fit.plane.ls@1.0.0", plane, {}, None),
    ("plane-seed", "fit.plane.ls@1.0.0", plane, {}, 0),
    ("plane-radius", "fit.plane.ls@1.0.0", plane, {"fixed_radius": Q(1, 80)}, None),
    ("cone-no-seed", "fit.cone.ls@1.0.0", cone, {}, None),
]
REFUSED = {
    "sphere-mi-other": ("invalid_params", "settings"),
    "sphere-mi-region": ("invalid_params", "tr_fraction"),
    "plane-two-points": ("algorithm_failed", "too_few_points"),
    "plane-seed": ("invalid_params", "seed_not_accepted"),
    "plane-radius": ("invalid_params", "constraints"),
    "cone-no-seed": ("invalid_params", "seed_required"),
}


def le(x):
    return struct.pack("<d", float(x) + 0.0)


def bits(x):
    return struct.pack(">d", float(x) + 0.0).hex()


def hexed(v):
    if isinstance(v, dict):
        return {k: hexed(x) for k, x in v.items()}
    if isinstance(v, str):
        return v
    return [bits(x) for x in v] if isinstance(v, tuple) else bits(v)


def canonical(doc):
    return json.dumps(doc, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")


def params(constraints, settings=None):
    fit = {
        "constraints": hexed(constraints),
        "nlls": {"cond_limit": bits(1e12), "lm_tau": bits(1e-3), "max_iter": "200", "method": "levenberg_marquardt",
                 "rank_tol": bits(1e-12), "tol_cost": bits(1e-14), "tol_grad": bits(1e-10), "tol_step": bits(1e-12)},
        "schema": "fit-params@1",
        # 20 degrees, as the fit contract pins it.
        "thresholds": {"cond_max": bits(1e8), "eig_ratio_max": bits(0.9), "min_coverage": "3fd657184ae74487",
                       "planarity_ratio_min": bits(10.0), "rank_tol": bits(1e-9)},
        "weights": "uniform",
    }
    if settings is None:
        return canonical(fit)
    return canonical({"fit": fit, "schema": "fit-settings@1", "settings": hexed(settings)})


def points(of, n, normal=None):
    parts = [of] if normal is None else [of, normal]
    numbers = b"".join(le(x) for part in parts for k in range(n) for x in part(k))
    return b"FIDPTS\x01" + bytes([len(parts) - 1]) + struct.pack("<Q", n) + numbers


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def call(name, algorithm, of, constraints, seed, settings=None):
    data = points(of, 2 if name == "plane-two-points" else N, out_of_cylinder if name == "cylinder-normals" else None)
    doc = {"algorithm": algorithm, "inputs": [{"bytes": data.hex(), "sha256": sha(data)}],
           "params": params(constraints, settings).hex()}
    if seed is not None:
        doc["seed"] = str(seed)
    return canonical(doc).decode("ascii")


# The operators of uncertainty models: parameters, one value for each port, and the answer worked out here
# (the sum with rational numbers; the other two with the operations of their cards in Python).
T0 = 293.15
OPERATORS = [
    ("linear", "unc.op.linear@1.0.0",
     {"terms": [{"factor": bits(1), "port": "indication", "unit": "si:m"},
                {"factor": bits(-1), "port": "deviation", "unit": "si:m"},
                {"factor": bits(-2.3e-6), "port": "t", "unit": "si:K"}], "unit": "si:m"},
     [0.025, 2.3e-6, 0.5]),
    ("thermal", "unc.contrib.thermal@1.0.0", {"length": bits(0.1)}, [11.5e-6, 295.15]),
    ("thermal-scale", "unc.contrib.thermal@1.0.0", {"length": bits(1)}, [23e-6, 298.15, 8e-6, 291.15]),
    ("stylus", "unc.contrib.stylus_radius@1.0.0",
     {"coverage_factor": bits(2), "form_range": bits(6e-7), "orientation": bits(-2), "u_fit": bits(1e-7),
      "u_ref_expanded": bits(4e-7)}, [7.5e-7]),
    ("product", "unc.op.product@1.0.0",
     {"factor": bits(-2), "terms": [{"port": "length", "power": "1", "unit": "si:m"},
                                    {"port": "alpha", "power": "2", "unit": "si:1"},
                                    {"port": "n", "power": "-1", "unit": "si:1"}], "unit": "si:m"},
     [0.1, 0.3, 7.0]),
    # Four points at quarter turns: each counts for a half in the least-squares diameter.
    ("fit-circle", "unc.op.fit_circle@1.0.0",
     {"directions": [[bits(1), bits(0)], [bits(0), bits(1)], [bits(-1), bits(0)], [bits(0), bits(-1)]],
      "method": "ls", "output": "diameter"}, [3e-6, -1e-6, 2.5e-7, 1e-6]),
    # Refused: a value is missing, and it is not read as zero.
    ("linear-one-missing", "unc.op.linear@1.0.0",
     {"terms": [{"factor": bits(1), "port": "a", "unit": "si:m"},
                {"factor": bits(1), "port": "b", "unit": "si:m"}], "unit": "si:m"}, [0.025]),
]
REFUSED["linear-one-missing"] = ("algorithm_failed", "input_count")


def answer_of(name, params, x):
    number = lambda h: struct.unpack(">d", bytes.fromhex(h))[0]  # noqa: E731
    if name == "linear":
        exact = sum(Q(number(t["factor"])) * Q(v) for t, v in zip(params["terms"], x))
        return exact.numerator / exact.denominator
    if name == "fit-circle":
        exact = sum(Q(v) for v in x) / 2
        return exact.numerator / exact.denominator
    if name == "product":
        above, below = number(params["factor"]), 1.0
        for t, v in zip(params["terms"], x):
            for _ in range(abs(int(t["power"]))):
                above, below = (above * v, below) if int(t["power"]) > 0 else (above, below * v)
        return above / below
    if name.startswith("thermal"):
        r = x[0] * (x[1] - T0)
        if len(x) == 4:
            r -= x[2] * (x[3] - T0)
        return number(params["length"]) * r
    return number(params["orientation"]) * x[0]


def operator_call(algorithm, params, x):
    inputs = [{"bytes": struct.pack("<d", v).hex(), "sha256": sha(struct.pack("<d", v))} for v in x]
    return canonical({"algorithm": algorithm, "inputs": inputs, "params": canonical(params).hex()}).decode("ascii")


def rows():
    return [(c[0], call(*c)) for c in CASES] + [(n, operator_call(a, p, x)) for n, a, p, x in OPERATORS]


HEAD = "# KRN.MAN.ASM: calls of every registered algorithm and seven refused ones. Written by make_fixtures.py. CC-BY-4.0.\n"


def calls():
    return HEAD + "".join("%s\t%s\n" % row for row in rows())


def words_of(name, out):
    """Whether the answer is proven to be the best one: the rule of `fid_fit::proof`, from its description."""
    _, feature, method = out["algorithm"].split("@")[0].split(".")
    number = lambda h: struct.unpack(">d", bytes.fromhex(h))[0]  # noqa: E731
    gap = number(out["certificate"]["gap"]) if out["certificate"] else None
    spread = number(out["stats"]["max"]) - number(out["stats"]["min"])
    if method == "ls":
        good = feature in ("point", "line2", "line3", "plane")
    elif method.startswith("tan_"):
        # The output does not have the optimality; these are the calls without a proof.
        good = name not in STRICT_LOCAL
    else:
        good = gap <= max(1e-10, 1e-4 * spread)
    if not good:
        return "not proven to be the best one"
    held = method.startswith("tan_") and feature == "cylinder"
    mc = (feature, method) == ("cylinder", "mc")  # its call gives no direction
    near = " within the searched region" if method == "mi" or (feature, method) == ("sphere", "mz") or held or mc else ""
    return "proven to be the best one" + near


STRICT_LOCAL = ("cylinder-tan", "plane-tan", "plane-tan-l1")


def check_golden(text):
    """The calls are those of calls-v1.txt, and the digests of each answer are right."""
    golden = [r.split("\t") for r in text.splitlines() if not r.startswith("#")]
    assert [(r[0], r[2]) for r in golden] == rows(), "golden-v1.txt has other calls"
    operators = {n: (p, x) for n, _, p, x in OPERATORS}
    for name, where, asked, code, answer in golden:
        asked, got = json.loads(asked), json.loads(answer)
        assert where == "any" and code == ("1" if name in REFUSED else "0"), name
        if name in REFUSED:
            assert (got["error"], got["reason"]) == REFUSED[name], name
            continue
        assert got["kernel"] == "unreleased", name
        out = bytes.fromhex(got["output"])
        assert got.get("optimum") == (None if name in operators else words_of(name, json.loads(out))), name
        assert got["output_digest"] == sha(out) and got["params_digest"] == sha(bytes.fromhex(asked["params"])), name
        assert got["input_digests"] == [i["sha256"] for i in asked["inputs"]], name
        assert got["algorithm"] == asked["algorithm"], name
        if name in operators:
            assert out == struct.pack("<d", answer_of(name, *operators[name])), name
            continue
        assert asked["algorithm"] == json.loads(out)["algorithm"], name
        assert got.get("seed") == asked.get("seed"), name
        assert len(json.loads(out)["residuals"]) == N, name


def main():
    path = HERE / "calls-v1.txt"
    data = calls().encode("ascii")
    if "--check" in sys.argv[1:]:
        if path.read_bytes() != data:
            sys.exit("stale: calls-v1.txt")
        check_golden((HERE / "golden-v1.txt").read_text("ascii"))
    else:
        path.write_bytes(data)
    print("ok: %d calls" % len(rows()))


if __name__ == "__main__":
    main()
