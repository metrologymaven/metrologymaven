#!/usr/bin/env python3
"""Independent reference for UNC.PROP.LPU.COMB fixtures (stdlib only; CC-BY-4.0 data).

Nothing here runs or imports the Rust code, and the numbers are computed another way:

- sensitivities, variances and effective degrees of freedom in exact rational arithmetic on
  the binary64 inputs (the models are linear), square roots with 50 digits;
- the quantile of Student's t without gamma or beta functions: with t = sqrt(nu) sinh(s) the
  density is cosh(s)^-nu up to a constant, so P(|T| <= k) is the quotient of its integral up
  to asinh(k / sqrt(nu)) (tanh-sinh quadrature) and that over the half line (trapezoidal
  rule, which converges exponentially there). Checked below against the closed forms for one
  and two degrees of freedom and, for 1e9, against the normal quantile.

All models are made up for this leaf. The gauge block budget is not that of JCGM 100:2008 H.1.

Files (in this directory):
  manifest.json       canonical kernel manifest listing the test kernel of
                      crates/fid-kunc/tests/lpu_comb.rs
  gauge_block.json    AC-1, AC-2: a length as the sum of five inputs, two of them correlated
  abs_diff.json       AC-4: abs(a - b) with a - b = 1e-7 m and u(a - b) = 1e-6 m
  network.json        eight inputs, two correlation groups, five linear operators with several
                      outputs that feed each other, three outputs
  expected.json       digests, sensitivities, u_c and U for a fixed k = 2
  ws_expected.json    AC-2: degrees of freedom of the inputs, effective ones and k
  coverage.csv        p, nu, k of Student's t (nu `inf`: normal), doubles as hex and decimal

Usage: make_fixtures.py [--check]   (--check compares with the files on disk, writes nothing)
"""

import functools
import hashlib
import importlib.util
import json
import math
import pathlib
import random
import struct
import sys
from decimal import Decimal, getcontext
from fractions import Fraction

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[3]


def load(name, rel):
    spec = importlib.util.spec_from_file_location(name, ROOT / rel)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


schema = load("graph_schema_oracle", "fixtures/unc/model/graph/make_fixtures.py")
getcontext().prec = 50
D = Decimal


def h(x):
    return format(struct.unpack("<Q", struct.pack("<d", x + 0.0))[0], "016x")


def dec(q):
    return D(q.numerator) / D(q.denominator)


# --------------------------------------------------------------------------- Student's t

PI = D("3.14159265358979323846264338327950288419716939937510582097494")


def cosh(s):
    e = s.exp()
    return (e + 1 / e) / 2


def density(s, nu):
    """cosh(s)^-nu."""
    return (-nu * cosh(s).ln()).exp()


@functools.lru_cache(maxsize=None)
def half_line(nu):
    """Integral of the density over s > 0."""
    step = min(D("0.1"), D("0.3") / nu.sqrt())
    total, n = D("0.5"), 1
    while True:
        term = density(n * step, nu)
        total += term
        if term < D("1e-50"):
            return total * step
        n += 1


def up_to(end, nu):
    """Integral of the density over 0 < s < end, tanh-sinh."""
    return sum(weight * density(end * x, nu) for x, weight in nodes()) * end


@functools.lru_cache(maxsize=None)
def nodes():
    """(x, weight) of the tanh-sinh rule on (0, 1)."""
    half_pi, step, out = PI / 2, D(1) / 24, []
    for n in range(-110, 111):
        e = (n * step).exp()
        g = (half_pi * (e - 1 / e) / 2).exp()
        weight = step * half_pi * (e + 1 / e) / (g + 1 / g) ** 2
        if weight > D("1e-45"):
            out.append((g / (g + 1 / g), weight))  # (1 + tanh) / 2
    return out


def student(p, nu):
    """k with P(|T| <= k) = p, by Newton's method in s; the steps converge quadratically."""
    p, nu = D(p), D(nu)
    whole = half_line(nu)
    s = p * whole
    for _ in range(200):
        d = (p * whole - up_to(s, nu)) / density(s, nu)
        s += d
        if abs(d) < D("1e-18") * s:
            e = s.exp()
            return nu.sqrt() * (e - 1 / e) / 2
    raise AssertionError("no convergence")


def normal(p):
    """k with P(|Z| <= k) = p, from the Taylor series of the error function."""
    p = D(p)
    front = (2 / PI).sqrt()
    k = D(1)
    for _ in range(200):
        term, total, n = k, k, 0
        while abs(term) > D("1e-55"):
            n += 1
            term *= -k * k / (2 * n)
            total += term / (2 * n + 1)
        d = (p - front * total) / (front * (-k * k / 2).exp())
        k += d
        if abs(d) < D("1e-45"):
            return k
    raise AssertionError("no convergence")


assert abs(student("0.5", 1) - 1) < D("1e-34")
assert abs(student("0.95", 2) - D("0.95") * (2 / (1 - D("0.95") ** 2)).sqrt()) < D("1e-34")
_z = normal("0.95")
assert abs(_z - D("1.959963984540054235524594430520551527955550")) < D("1e-40")
assert abs(student("0.95", 10 ** 9) - _z - (_z ** 3 + _z) / (4 * D(10) ** 9)) < D("1e-16")

P = [0.5, 0.6827, 0.95, 0.9973, 0.9999]
NU = [1.0, 1.5, 2.718281828459045, 4.0, 7.3, 16.7, 22.9, 24.0, 50.0, 1234.5, 2e5, 1e9]


def coverage():
    rows = ["p_hex,nu_hex,k_hex,p,nu,k"]
    for p in P:
        for nu in NU:
            k = student(p, nu)
            rows.append(",".join([h(p), h(nu), h(float(k)), repr(p), repr(nu), str(+k)[:30]]))
        k = normal(p)
        rows.append(",".join([h(p), "inf", h(float(k)), repr(p), "inf", str(+k)[:30]]))
    return ("\n".join(rows) + "\n").encode("ascii")


# --------------------------------------------------------------------------- manifest

def sha(label):
    return "sha256:" + hashlib.sha256(label.encode("ascii")).hexdigest()


def canon(obj):
    text = json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
    assert "\\" not in text
    return text.encode("ascii")


TEST_ALGORITHMS = ["test.lpu.linear@1.0.0", "test.lpu.linear2@1.0.0", "test.lpu.abs@1.0.0",
                   "test.lpu.product@1.0.0", "test.lpu.fail@1.0.0"]


def alg_key(entry):
    name, version = entry["id"].split("@")
    return (tuple(name.split(".")), tuple(int(x) for x in version.split(".")))


def manifest():
    core = {
        "schema_version": "1",
        "name": "fid-kernel-lpu-comb-test",
        "semver": "0.1.0",
        "numeric_profile": "knp-1",
        "source_tree_digest": sha("lpu comb test source tree"),
        "lockfile_digest": sha("lpu comb test Cargo.lock"),
        "toolchain_digest": sha("lpu comb test toolchain"),
        "replay_runtime": {"version": "0.1.0", "config_digest": sha("lpu comb test replay config")},
        "algorithms": sorted(
            ({"id": i, "card_digest": sha("card " + i), "impl_digest": sha("impl " + i)} for i in TEST_ALGORITHMS),
            key=alg_key),
        "facade_selftest_digest": sha("lpu comb test facade self-test"),
        "solver_limits_digest": sha("lpu comb test solver limits"),
        "reference_suite_digest": sha("lpu comb test reference suite"),
        "reference_results_digest": sha("lpu comb test reference results"),
        "native_gate": "measured-only",
    }
    artifacts = [{"role": "wasm", "target": "wasm32-unknown-unknown", "sha256": sha("lpu comb test wasm")}]
    return {"artifacts": artifacts, "core": core, "core_digest": "sha256:" + hashlib.sha256(canon(core)).hexdigest()}


# --------------------------------------------------------------------------- models

M = ("length", "si:m")
port_in, port_out, edge = schema.port_in, schema.port_out, schema.edge


def inp(ident, kind, params, source="declared"):
    return schema.inp(ident, *M, kind, params, source, "lpu-comb:" + ident, "metrology-maven fixtures")


def linear(ident, rows, ports):
    """An operator y_r = sum_j rows[r][j] x_j over all edges of its ports (name, arity)."""
    alg = "test.lpu.linear" if len(ports) == 1 else "test.lpu.linear2"
    return {"id": ident, "algorithm_id": alg, "algorithm_version": "1.0.0",
            "params": {"rows": [[h(float(c)) for c in r] for r in rows]},
            "ports_in": [port_in(n, *M, k) for n, k in ports],
            "ports_out": [port_out("y%d" % r, *M) for r in range(len(rows))]}


def model(name, inputs, operators, outputs, edges, correlations):
    return {"schema": "uncertainty-model/v1", "name": name, "semver": "1.0.0", "inputs": inputs,
            "operators": operators, "outputs": [{"id": o, "quantity_kind": M[0], "unit": M[1]} for o in outputs],
            "edges": edges, "correlations": correlations}


def group(members, rows):
    return {"inputs": members, "matrix": [[h(x) for x in r] for r in rows]}


def gauge_block():
    xs = ["block", "diff", "drift", "probe_a", "probe_b"]  # canonical edge order
    return model("gauge-block", [
        inp("block", "normal", {"mu": 0.05000002, "sigma": 2.5e-8}, "certificate"),
        inp("diff", "normal", {"mu": 2.15e-7, "sigma": 5.8e-9}, "type_a_dataset"),
        inp("drift", "rect", {"a": -2.0e-8, "b": 2.0e-8}),
        inp("probe_a", "normal", {"mu": 1.0e-9, "sigma": 4.0e-9}),
        inp("probe_b", "normal", {"mu": -2.0e-9, "sigma": 3.0e-9}),
    ], [linear("sum", [[1, 1, 1, 1, -1]], [("terms", 5)])], ["length"],
        [edge(x, "value", "sum", "terms") for x in xs] + [edge("sum", "y0", "length", "value")],
        [group(["probe_a", "probe_b"], [[1.0, 0.5], [0.5, 1.0]])])


def abs_diff():
    u = 1.0e-6 * math.sqrt(0.5)
    return model("abs-diff", [
        inp("a", "normal", {"mu": 1.0e-7, "sigma": u}), inp("b", "normal", {"mu": 0.0, "sigma": u}),
    ], [linear("minus", [[1, -1]], [("terms", 2)]),
        {"id": "size", "algorithm_id": "test.lpu.abs", "algorithm_version": "1.0.0", "params": {},
         "ports_in": [port_in("x", *M, 1)], "ports_out": [port_out("y0", *M)]}], ["gap"],
        [edge("a", "value", "minus", "terms"), edge("b", "value", "minus", "terms"),
         edge("minus", "y0", "size", "x"), edge("size", "y0", "gap", "value")], [])


NETWORK_OPS = {
    # id: (ports, outputs); every port is (name, [source node, source port])
    "op_a": ([("p", [("x1", "value"), ("x2", "value"), ("x3", "value")])], 2),
    "op_b": ([("p", [("x4", "value"), ("x5", "value")]), ("q", [("op_a", "y0")])], 1),
    "op_c": ([("p", [("op_a", "y1"), ("op_b", "y0"), ("x6", "value")])], 3),
    "op_d": ([("p", [("op_c", "y0"), ("op_c", "y2"), ("x1", "value")]), ("q", [("x7", "value"), ("x8", "value")])], 1),
    # Evaluated before op_d by ID, after it by dependency.
    "op_aa": ([("p", [("op_d", "y0"), ("x3", "value")])], 1),
}


def network():
    rng = random.Random(20261215)
    inputs = [inp("x%d" % i, "normal", {"mu": rng.uniform(-1, 1), "sigma": rng.uniform(0.1, 2)}) for i in range(1, 8)]
    inputs.append(inp("x8", "tri", {"a": -0.5, "b": 1.5, "c": 0.25}))
    operators, edges = [], []
    for ident, (ports, outs) in NETWORK_OPS.items():
        columns = sum(len(src) for _, src in ports)
        rows = [[rng.uniform(-2, 2) for _ in range(columns)] for _ in range(outs)]
        operators.append(linear(ident, rows, [(n, len(src)) for n, src in ports]))
        for n, src in ports:
            assert src == sorted(src), "columns are in canonical edge order"
            edges += [edge(a, b, ident, n) for a, b in src]
    edges += [edge("op_aa", "y0", "out_1", "value"), edge("op_c", "y1", "out_2", "value"),
              edge("op_a", "y0", "out_3", "value")]
    return model("network", inputs, operators, ["out_1", "out_2", "out_3"], edges, [
        group(["x1", "x4", "x6"], [[1.0, 0.3, -0.6], [0.3, 1.0, 0.25], [-0.6, 0.25, 1.0]]),
        group(["x2", "x7"], [[1.0, -0.8], [-0.8, 1.0]])])


# --------------------------------------------------------------------------- expectations

def variance_of(x):
    q = {k: number(v) for k, v in x["distribution"]["params"].items()}
    kind = x["distribution"]["kind"]
    if kind == "normal":
        return q["sigma"] ** 2
    if kind == "rect":
        return (q["b"] - q["a"]) ** 2 / 12
    a, b, c = q["a"], q["b"], q["c"]
    return (a * a + b * b + c * c - a * b - a * c - b * c) / 18


def mean_of(x):
    q = {k: number(v) for k, v in x["distribution"]["params"].items()}
    kind = x["distribution"]["kind"]
    if kind == "normal":
        return q["mu"]
    if kind == "rect":
        return (q["a"] + q["b"]) / 2
    return (q["a"] + q["b"] + q["c"]) / 3


def number(text):
    return Fraction(struct.unpack("<d", struct.pack("<Q", int(text, 16)))[0])


def solve(m):
    """Exact sensitivity rows and values of all ports of a model of linear operators."""
    ids = sorted(x["id"] for x in m["inputs"])
    of = {x["id"]: x for x in m["inputs"]}
    rows = {(i, "value"): {i: Fraction(1)} for i in ids}
    vals = {(i, "value"): mean_of(of[i]) for i in ids}
    todo = list(m["operators"])
    while todo:
        for op in todo:
            src = []
            for p in op["ports_in"]:
                at = [(e["from"]["node"], e["from"]["port"]) for e in m["edges"]
                      if (e["to"]["node"], e["to"]["port"]) == (op["id"], p["name"])]
                src += sorted(at)
            if all(s in rows for s in src):
                break
        todo.remove(op)
        for r, coeff in enumerate(op["params"]["rows"]):
            row, val = {}, Fraction(0)
            for c, s in zip(coeff, src):
                val += number(c) * vals[s]
                for i, d in rows[s].items():
                    row[i] = row.get(i, 0) + number(c) * d
            rows[(op["id"], "y%d" % r)], vals[(op["id"], "y%d" % r)] = row, val
    return ids, of, rows, vals


def covariance_terms(m, of, row):
    """{part: its variance}: every input outside the groups alone, every group as a whole. The
    products u_i u_j are rounded to 50 digits (u may be irrational)."""
    u = {i: dec(variance_of(of[i])).sqrt() for i in of}
    grouped = {i for g in m["correlations"] for i in g["inputs"]}
    parts = {(i,): dec(c * c * variance_of(of[i])) for i, c in row.items() if i not in grouped}
    for g in m["correlations"]:
        total = D(0)
        for a, r in zip(g["inputs"], g["matrix"]):
            for b, rho in zip(g["inputs"], r):
                total += dec(row.get(a, Fraction(0)) * row.get(b, Fraction(0)) * number(rho)) * u[a] * u[b]
        parts[tuple(g["inputs"])] = total
    return parts


def sizes_of(m, of, row):
    """{group: sum of |a_i|}, where a_i = c_i u_i sum_j rho_ij c_j u_j."""
    u = {i: dec(variance_of(of[i])).sqrt() for i in of}
    out = {}
    for g in m["correlations"]:
        a = [sum(dec(row.get(i, Fraction(0)) * row.get(j, Fraction(0)) * number(rho)) * u[i] * u[j]
                 for j, rho in zip(g["inputs"], r)) for i, r in zip(g["inputs"], g["matrix"])]
        out[tuple(g["inputs"])] = (sum(abs(x) for x in a), any(x < 0 for x in a))
    return out


def results(m):
    ids, of, rows, vals = solve(m)
    out = []
    for o in sorted(x["id"] for x in m["outputs"]):
        e = next(e for e in m["edges"] if e["to"]["node"] == o)
        at = (e["from"]["node"], e["from"]["port"])
        parts = covariance_terms(m, of, rows[at])
        u = sum(parts.values()).sqrt()
        out.append({"id": o, "y": h(float(vals[at])), "u_c": h(float(u)), "u_expanded": h(float(2 * u)),
                    "sensitivities": [h(float(rows[at].get(i, Fraction(0)))) for i in ids]})
    return out


DOF = {"gauge_block.json": {"block": 18.0, "diff": 24.0, "probe_a": 5.0, "probe_b": 5.0},
       "network.json": {"x1": 9.0, "x2": 4.5, "x3": 12.0, "x4": 6.0, "x5": 3.0, "x6": 30.0, "x8": 1.0}}


def welch(name, m):
    ids, of, rows, _ = solve(m)
    out = []
    for o in sorted(x["id"] for x in m["outputs"]):
        e = next(e for e in m["edges"] if e["to"]["node"] == o)
        row = rows[(e["from"]["node"], e["from"]["port"])]
        parts, sizes = covariance_terms(m, of, row), sizes_of(m, of, row)
        v, total, bound = sum(parts.values()), D(0), False
        for members, part in parts.items():
            taking = [DOF[name].get(i) for i in members if row.get(i)]
            known = [x for x in taking if x is not None]
            if known:
                size, opposed = sizes.get(members, (part, False))
                total += (size / v) ** 2 / D(min(known))
                bound |= len(set(taking)) > 1 or opposed
        nu = 1 / total
        out.append({"id": o, "nu_eff": h(float(nu)), "nu_eff_decimal": str(+nu)[:25],
                    "k_95": h(float(student(0.95, nu))), "k_99": h(float(student(0.99, nu))),
                    "group_dof": "1" if bound else "0"})
    return {"dof": [[i, h(DOF[name][i])] for i in sorted(DOF[name])], "outputs": out}


def model_digest(m):
    return "sha256:" + hashlib.sha256(schema.canon_bytes(schema.canonical(m))).hexdigest()


def outputs():
    man = manifest()
    models = {"gauge_block.json": gauge_block(), "abs_diff.json": abs_diff(), "network.json": network()}
    linear_ones = ["gauge_block.json", "network.json"]
    expected = {
        "core_digest": man["core_digest"],
        "digests": {name: model_digest(m) for name, m in models.items()},
        "outputs": {name: results(models[name]) for name in linear_ones},
    }
    ws = {name: welch(name, models[name]) for name in linear_ones}
    files = {"manifest.json": canon(man), "coverage.csv": coverage()}
    for name, m in models.items():
        files[name] = (json.dumps(m, indent=2, ensure_ascii=True) + "\n").encode("ascii")
    for name, doc in [("expected.json", expected), ("ws_expected.json", ws)]:
        files[name] = (json.dumps(doc, indent=1, sort_keys=True, ensure_ascii=True) + "\n").encode("ascii")
    return files


def main():
    check = "--check" in sys.argv[1:]
    bad = 0
    files = outputs()
    for rel, data in sorted(files.items()):
        path = HERE / rel
        if check:
            if not path.exists() or path.read_bytes() != data:
                print("stale: " + rel)
                bad += 1
        else:
            path.write_bytes(data)
    if check:
        on_disk = {p.name for p in HERE.iterdir() if p.is_file() and p.suffix in (".json", ".csv")}
        for extra in sorted(on_disk - set(files)):
            print("not generated: " + extra)
            bad += 1
    if bad:
        sys.exit(1)
    print("ok: %d files" % len(files))


if __name__ == "__main__":
    main()
