#!/usr/bin/env bash
# The kernel against reference data (KRN.MAN.VAL.RUN, UNC.RDL.GEN.MAKE), run from the repository root
# by the wasm32 job of rust.yml with the sealed reference module:
#
#   scripts/val-chain-ci.sh <module.wasm> <folder for the results>
#
# One case at each grid point of the 17 least-squares families is generated, computed a second time by
# the Python oracles and made into a release candidate. The harness then puts every case to the module
# and to the native build of the same program and compares the answers with the reference. No case may
# fail, exactly the cases listed below are refused, and both runs have to give the same file of results
# to the byte. That file has the deviations from the reference, not the answers themselves.
#
# The candidate and the results stay in the folder. They are a check of this commit and neither a
# release of reference data nor a validation report of a kernel release.
#
# Without a module (an empty first argument) only the native build is run.
set -euo pipefail

module=$1
out=$2
bin=${CARGO_TARGET_DIR:-target}/debug
k=crates/fid-kernel-wasm
v=crates/fid-val/rdl

cargo build -q --locked -p fid-rdl-gen -p fid-val -p fid-wasm-check -p fid-kernel-wasm
mkdir -p "$out"
if [ -n "$(ls -A "$out")" ]; then echo "error: $out is not empty"; exit 1; fi

"$bin/fid-rdl-make" draft --seed 1 --cases 1 --out "$out/draft"
python3 tools/rdl/cross_check.py "$out/draft" --out "$out/oracle.json" --jobs "$(nproc)"
"$bin/fid-rdl-make" candidate --seed 1 --cases 1 --oracle "$out/oracle.json" \
  --name rdl-release-0.0.0-candidate.1 --out "$out/release"

run() { # <file> <program> [<argument>...]
  local file=$1 program=$2 a code=0 args=()
  shift 2
  for a in "$@"; do args+=(--arg "$a"); done
  "$bin/fid-val" run --release "$out/release/release.json" --mappings $v/mappings.toml --criteria $v/criteria \
    --artifact "$program" "${args[@]}" --timeout-ms 120000 --out "$file" || code=$?
  # 1 with a file: a case failed, and the check below says which. 1 without one: the run stopped.
  if [ "$code" != 0 ] && { [ "$code" != 1 ] || [ ! -s "$file" ]; }; then exit 1; fi
}

run "$out/native.json" "$bin/fid-kernel-wasm"
results="$out/native.json"
if [ -n "$module" ]; then
  run "$out/module.json" "$bin/fid-wasm-check" run $k/wasm-runtime.toml $k/wasm-imports.allow "$module"
  results="$out/module.json"
fi

python3 - "$results" "$out/release/release.json" <<'PY'
import json, struct, sys
from collections import Counter

# One case at each grid point. A new family or grid point changes it, and maybe the list below.
CASES = 64
# Arcs of circles and caps of spheres of 5 and 10 degrees: these fits ask for more coverage.
REFUSED = {
    f"rdl:G/fit.{fit}.ls/seed1-cov{degrees}/0001": "algorithm_failed/insufficient_coverage"
    for fit in ("circle3", "sphere")
    for degrees in (5, 10)
}
results, release = (json.load(open(path, encoding="utf-8")) for path in sys.argv[1:])
number = lambda bits: struct.unpack(">d", bytes.fromhex(bits.removeprefix("0x")))[0]
for s in results["summaries"]:
    worst = ", ".join(f"{name} {number(x):.1e}" for name, x in sorted(s["worst_deviation"].items()))
    print(f"{s['algorithm']}: {s['passed']} passed, {s['failed']} failed, {s['not_run']} not run; largest deviation: {worst}")
cases = results["cases"]
problems = []
if len(cases) != CASES:
    problems.append(f"{len(cases)} cases instead of {CASES}")
if sorted(c["case_id"] for c in cases) != sorted(m["id"] for m in release["members"]):
    problems.append("the cases are not the data sets of the release")
counted = Counter((c["algorithm"], c["outcome"]) for c in cases)
summed = Counter({(s["algorithm"], o): int(s[o]) for s in results["summaries"] for o in ("passed", "failed", "not_run")})
if +counted != +summed:
    problems.append("the summaries do not add up to the cases")
failed = [c["case_id"] for c in cases if c["outcome"] == "failed"]
refused = {c["case_id"]: c["reason"] for c in cases if c["outcome"] == "not_run"}
wanted = {case: f"kernel_error{{{code}}}" for case, code in REFUSED.items()}
print(f"{len(cases)} cases, {len(failed)} failed, {len(refused)} not run")
if failed:
    problems.append(f"failed: {failed}")
if refused != wanted:
    problems.append(f"not run, or not refused, against the list: {sorted(set(refused.items()) ^ set(wanted.items()))}")
for problem in problems:
    print("error:", problem)
sys.exit(bool(problems))
PY

if [ -n "$module" ] && ! cmp "$out/native.json" "$out/module.json"; then
  echo "error: the module and the native build of the kernel do not give the same results"
  exit 1
fi
