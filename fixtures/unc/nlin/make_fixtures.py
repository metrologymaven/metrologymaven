#!/usr/bin/env python3
"""Independent reference for UNC.PROP.NLIN fixtures (stdlib only; CC-BY-4.0 data).

Nothing here runs or imports the Rust code. The crate finds the second-order variance from
differences between evaluations of the model. Here it comes from the second derivatives of the
polynomials, taken symbolically, in exact rational arithmetic on the binary64 inputs:
tr((H V)^2) / 2 with the Hessian H and the covariance V. The cosine model uses the series of the
cosine with 50 digits. All models and numbers are made up for this leaf.

Files (in this directory):
  manifest.json       canonical kernel manifest listing the test kernel of
                      crates/fid-kunc/tests/nlin.rs
  linear.json         AC-1: a length as the sum of five inputs, two of them correlated. All
                      numbers are sums of few powers of two, so that binary64 makes no error
  cosine_error.json   AC-2: L cos(theta) at theta = 0 with u(theta) = 1 mrad
  product.json        AC-3: x1 x2 with means 0 and unit uncertainties
  quadratic.json      a quadratic polynomial in six inputs with a group of three correlated ones
  expected.csv        model, quantity, double as hex: v1, curvature; and the model digests

Usage: make_fixtures.py [--check]   (--check compares with the files on disk, writes nothing)
"""

import hashlib
import importlib.util
import json
import pathlib
import struct
import sys
from decimal import Decimal, getcontext
from fractions import Fraction as F

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def load(name, rel):
    spec = importlib.util.spec_from_file_location(name, ROOT / rel)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


schema = load("graph_schema_oracle", "fixtures/unc/model/graph/make_fixtures.py")
getcontext().prec = 50


def h(x):
    return format(struct.unpack("<Q", struct.pack("<d", x + 0.0))[0], "016x")


def sha(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def label(text):
    return sha(text.encode("ascii"))


def canon(obj):
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii")


# --------------------------------------------------------------------------- manifest

ALGORITHMS = ["test.nlin.cosine@1.0.0", "test.nlin.poly@1.0.0", "test.nlin.wall@1.0.0"]  # in canonical order


def manifest():
    core = {
        "schema_version": "1", "name": "fid-kernel-nlin-test", "semver": "0.1.0", "numeric_profile": "knp-1",
        "source_tree_digest": label("nlin test source tree"), "lockfile_digest": label("nlin test Cargo.lock"),
        "toolchain_digest": label("nlin test toolchain"),
        "replay_runtime": {"version": "0.1.0", "config_digest": label("nlin test replay config")},
        "algorithms": [{"id": i, "card_digest": label("card " + i), "impl_digest": label("impl " + i)}
                       for i in ALGORITHMS],
        "facade_selftest_digest": label("nlin test facade self-test"),
        "solver_limits_digest": label("nlin test solver limits"),
        "reference_suite_digest": label("nlin test reference suite"),
        "reference_results_digest": label("nlin test reference results"), "native_gate": "measured-only",
    }
    artifacts = [{"role": "wasm", "target": "wasm32-unknown-unknown", "sha256": label("nlin test wasm")}]
    return {"artifacts": artifacts, "core": core, "core_digest": sha(canon(core))}


# --------------------------------------------------------------------------- models

M, RAD = ("length", "si:m"), ("plane_angle", "si:rad")


def model(name, inputs, operator, ports, params, groups=()):
    """One operator over `inputs`, (id, unit, mu, sigma); `ports` are (name, unit, input ids)."""
    return {
        "schema": "uncertainty-model/v1", "name": name, "semver": "1.0.0",
        "inputs": [schema.inp(i, *q, "normal", {"mu": mu, "sigma": u}, "declared", "nlin:" + i,
                              "metrology-maven fixtures") for i, q, mu, u in inputs],
        "operators": [{"id": "f", "algorithm_id": operator, "algorithm_version": "1.0.0", "params": params,
                       "ports_in": [schema.port_in(n, *q, len(ids)) for n, q, ids in ports],
                       "ports_out": [schema.port_out("y0", *M)]}],
        "outputs": [{"id": "y", "quantity_kind": M[0], "unit": M[1]}],
        "edges": [schema.edge(i, "value", "f", n) for n, _, ids in ports for i in ids]
                 + [schema.edge("f", "y0", "y", "value")],
        "correlations": [{"inputs": ids, "matrix": [[h(x) for x in r] for r in rows]} for ids, rows in groups],
    }


def poly(name, inputs, terms, groups=()):
    """sum of c * x_i * x_j ... over `terms` = (c, i, j, ...), the x in ID order."""
    text = " ".join("*".join([h(float(t[0]))] + [str(i) for i in t[1:]]) for t in terms)
    ids = [i for i, _, _ in inputs]
    assert ids == sorted(ids)
    return model(name, [(i, M, mu, u) for i, mu, u in inputs], "test.nlin.poly", [("x", M, ids)],
                 {"terms": text}, groups)


# name: (inputs (id, mu, u), terms, correlation groups)
POLYNOMIALS = {
    "linear": ([("block", 0.0625, 2.0 ** -25), ("diff", 2.0 ** -22, 2.0 ** -27), ("drift", 0.0, 2.0 ** -26),
                ("probe_a", 2.0 ** -30, 2.0 ** -28), ("probe_b", -(2.0 ** -29), 2.0 ** -28)],
               [(1, 0), (1, 1), (1, 2), (1, 3), (-1, 4)],
               [(["probe_a", "probe_b"], [[1.0, 0.5], [0.5, 1.0]])]),
    "product": ([("x1", 0.0, 1.0), ("x2", 0.0, 1.0)], [(1, 0, 1)], []),
    "quadratic": ([("a", 1.5, 0.1), ("b", -0.7, 0.2), ("c", 0.3, 0.15), ("d", 2.1, 0.05), ("e", 0.0, 0.3),
                   ("g", 1.0, 0.12)],
                  [(0.9, 0), (-1.1, 1), (0.4, 0, 0), (0.7, 0, 2), (-0.35, 1, 1), (0.25, 2, 4), (1.3, 3), (0.6, 3, 5),
                   (-0.2, 4, 4), (0.15, 1, 3)],
                  [(["b", "c", "e"], [[1.0, 0.6, -0.3], [0.6, 1.0, 0.2], [-0.3, 0.2, 1.0]])]),
}

L, U_L, U_THETA = 0.1, 1e-7, 1e-3


def cosine():
    return model("cosine-error", [("length", M, L, U_L), ("theta", RAD, 0.0, U_THETA)], "test.nlin.cosine",
                 [("length", M, ["length"]), ("theta", RAD, ["theta"])], {})


# --------------------------------------------------------------------------- expected numbers

def derivative(terms, i):
    """Of a list of (coefficient, [indices]), by the product rule."""
    out = []
    for c, xs in terms:
        for k, x in enumerate(xs):
            if x == i:
                out.append((c, xs[:k] + xs[k + 1:]))
    return out


def value(terms, x):
    total = F(0)
    for c, xs in terms:
        for i in xs:
            c *= x[i]
        total += c
    return total


def expected(name):
    inputs, raw, groups = POLYNOMIALS[name]
    n = len(inputs)
    x, u = [F(mu) for _, mu, _ in inputs], [F(s) for _, _, s in inputs]
    terms = [(F(float(t[0])), list(t[1:])) for t in raw]
    ids = [i for i, _, _ in inputs]
    rho = [[F(int(i == j)) for j in range(n)] for i in range(n)]
    for members, rows in groups:
        for a, r in zip(members, rows):
            for b, v in zip(members, r):
                rho[ids.index(a)][ids.index(b)] = F(v)
    cov = [[rho[i][j] * u[i] * u[j] for j in range(n)] for i in range(n)]
    grad = [value(derivative(terms, i), x) for i in range(n)]
    hess = [[value(derivative(derivative(terms, i), j), x) for j in range(n)] for i in range(n)]
    hv = [[sum(hess[i][k] * cov[k][j] for k in range(n)) for j in range(n)] for i in range(n)]
    v1 = sum(grad[i] * cov[i][j] * grad[j] for i in range(n) for j in range(n))
    return {"v1": v1, "curvature": sum(hv[i][j] * hv[j][i] for i in range(n) for j in range(n)) / 2}


def expected_cosine():
    """Along theta the change is L (cos u - 1) to both sides; the mixed term is zero."""
    u, one = Decimal(U_THETA), Decimal(1)
    less, term = Decimal(0), one
    for k in range(1, 12):
        term *= -u * u / (2 * k * (2 * k - 1))
        less += term
    return {"v1": Decimal(U_L) ** 2, "curvature": (2 * Decimal(L) * less) ** 2 / 2}


def outputs():
    models = {name: poly(name, *spec) for name, spec in POLYNOMIALS.items()}
    numbers = {name: expected(name) for name in POLYNOMIALS}
    assert numbers["linear"]["curvature"] == 0 and numbers["product"] == {"v1": 0, "curvature": 1}
    models["cosine_error"], numbers["cosine_error"] = cosine(), expected_cosine()
    files = {"manifest.json": canon(manifest())}
    rows = []
    for name, m in sorted(models.items()):
        files[name + ".json"] = (json.dumps(m, indent=1, ensure_ascii=True) + "\n").encode("ascii")
        rows.append("%s,digest,%s" % (name, sha(schema.canon_bytes(schema.canonical(m)))))
        rows += ["%s,%s,%s" % (name, k, h(float(v))) for k, v in sorted(numbers[name].items())]
    files["expected.csv"] = ("\n".join(["model,quantity,value"] + rows) + "\n").encode("ascii")
    return files


def main():
    check = "--check" in sys.argv[1:]
    bad = 0
    files = outputs()
    for rel, data in sorted(files.items()):
        path = HERE / rel
        if not check:
            path.write_bytes(data)
        elif not path.exists() or path.read_bytes() != data:
            print("stale: " + rel)
            bad += 1
    if check:
        on_disk = {p.name for p in HERE.iterdir() if p.suffix in (".json", ".csv")}
        for extra in sorted(on_disk - set(files)):
            print("not generated: " + extra)
            bad += 1
    if bad:
        sys.exit(1)
    print("ok: %d files" % len(files))


if __name__ == "__main__":
    main()
