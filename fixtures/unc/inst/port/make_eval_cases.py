#!/usr/bin/env python3
"""Fixtures of UNC.INST.PORT.EVAL: `tracker_model.json`, an invented tracker, and `sph_ref.json`, the
covariance of one observation under it.

The reference is that of `make_sph_cases.py`: `cov_ref` is its 50-digit covariance, `cov_bits` its
own bit-level model of the kernel function, not the output of any crate.

CC-BY-4.0. Invented test data (D-038, D-045): the parameters describe no real instrument.
"""

import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import make_opt_cases as opt  # noqa: E402
import make_sph_cases as sph  # noqa: E402

PARAMS = {
    "sigma_r0": ("15", "um", 15e-6),
    "sigma_r1": ("2.5", "um/m", 2.5e-6),
    "sigma_az": ("25", "urad", 25e-6),
    "sigma_el": ("20", "urad", 20e-6),
}


def model():
    return {
        "schema": "instrument-model/v1",
        "id": "im:port-tracker@1.0.0",
        "kind": "observation",
        "device_class": "tracker",
        "params": [{"name": n, "unit": u, "value": v} for n, (v, u, _) in PARAMS.items()],
        "range": [{"axis": "range", "min": "0.5", "max": "40", "unit": "m"}],
        "source": "Invented example model for tests: the parameter values are made up and describe no real"
        " instrument (project fixture, D-038, CC-BY-4.0)",
    }


def optical():
    """The seeded scanner cases without `beam_c2`, which an instrument model cannot say.

    The covariance is again that of the script's bit-level model, checked here against its own
    100-digit reference to 1e-14, and `null` where the incidence is beyond `inc_max`.
    """
    out = []
    for case in json.loads((HERE / "opt_cases.json").read_text())["cases"]:
        num = lambda t: opt.from_bits(int(t, 16))  # noqa: E731
        q = {k: num(v) for k, v in case["params"].items()}
        q["beam_c2"] = 0.0
        if q["beam_c1"] < 0.0:
            continue  # refused: the beam would shrink to nothing
        p, b, n = ([num(x) for x in case[k]] for k in "pbn")
        got = opt.model(q, p, [0.0] * 3, b, n)
        cov = None
        if got[0] == "ok":
            cov = got[1]["cov"]
            assert opt.rel_frobenius(cov, opt.reference(q, p, [0.0] * 3, b, n)[0]) < opt.Decimal("1e-14")
        out.append({
            "params": {k: opt.hx(v) for k, v in q.items() if k != "beam_c2"},
            **{k: case[k] for k in "pbn"},
            "cov_bits": None if cov is None else [opt.hx(v) for row in cov for v in row],
        })
    return {"licence": "CC-BY-4.0; invented test data", "cases": out}


def files():
    yield "opt_ref.json", optical()
    p = sph.params(*(si for _, _, si in PARAMS.values()))
    yield "tracker_model.json", model()
    yield "sph_ref.json", sph.case("r 5 m, az 0.3 rad, el 0.1 rad", p, 5.0, 0.3, 0.1)


def main():
    stale = []
    for name, doc in files():
        data = json.dumps(doc, indent=2) + "\n"
        out = HERE / name
        if "--check" in sys.argv[1:]:
            if not out.exists() or out.read_text() != data:
                stale.append(name)
        else:
            out.write_text(data)
    if stale:
        sys.exit("stale: " + ", ".join(stale))


if __name__ == "__main__":
    main()
