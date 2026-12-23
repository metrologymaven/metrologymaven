"""Compares what a STEP reader made of the parts in this folder with `reference.json` (OCCT).

    cargo build --release -p fid-io-step --example step_probe
    python3 fixtures/io/cad/step/brep/occt/compare.py target/release/examples/step_probe [-v]

The reader is any program that takes `--measure FILE` and prints one line of JSON as `step_probe`
does: per body faces, edges, vertices, area (m2), volume (m3), undecided, min and max (m), codes.
Exit code 1 if a part differs by more than its limit. Needs only the standard library.
"""
import json
import pathlib
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

HERE = pathlib.Path(__file__).resolve().parent
REL = 1e-6
# Parts with B-spline faces, on which the numbers of OCCT are inexact themselves (README.md).
REL_SPLINE = 3e-3
SPLINE = ("ellipse_prism", "extrusion_spline", "bspline_rational", "revolve")
# Sheets have no volume. The poles and the seam of a whole sphere are not in the file.
NO_VOLUME = ("open_face",)
NO_EDGES = ("sphere", "hollow_sph")
EXTENT_MM = 1e-4


def run(program, path):
    done = subprocess.run([program, "--measure", str(path)], capture_output=True, text=True, timeout=120)
    try:
        return json.loads(done.stdout)
    except ValueError:
        return {"error": f"exit {done.returncode}: {done.stderr[-200:]}"}


def differences(name, got, ref):
    if "error" in got:
        return [got["error"]]
    bodies = got["bodies"]
    if not bodies:
        return ["no body"]
    total = lambda key: sum(b[key] for b in bodies)
    out = []
    for key in ("faces", "edges"):
        if total(key) != ref[key] and not (key == "edges" and name.startswith(NO_EDGES)):
            out.append(f"{key} {total(key)}, reference {ref[key]}")
    limit = REL_SPLINE if name.startswith(SPLINE) else REL
    if total("undecided"):
        out.append(f"{total('undecided')} faces have no decidable inside, so area and volume are not compared")
    else:
        for key, scale in (("area", 1e6), ("volume", 1e9)):
            if key == "volume" and name.startswith(NO_VOLUME):
                continue
            error = (total(key) * scale - ref[key]) / (abs(ref[key]) or 1.0)
            if abs(error) > limit:
                out.append(f"{key} differs by {error:.1e} (relative)")
    for key, pick in (("min", min), ("max", max)):
        ours = [pick(b[key][k] for b in bodies) * 1e3 for k in range(3)]
        error = max(abs(a - b) for a, b in zip(ours, ref[key]))
        if error > EXTENT_MM:
            out.append(f"{key} differs by {error:.1e} mm")
    return out


def main():
    program, verbose = sys.argv[1], "-v" in sys.argv[2:]
    reference = json.loads((HERE / "reference.json").read_text())
    files = sorted(HERE.glob("*.stp"))
    with ThreadPoolExecutor(4) as pool:
        results = list(pool.map(lambda f: run(program, f), files))
    bad = 0
    for path, got in zip(files, results):
        found = differences(path.stem, got, reference[path.stem])
        bad += bool(found)
        if found or verbose:
            print(path.stem, "; ".join(found) or "ok")
    print(f"{len(files)} files, {bad} with differences")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
