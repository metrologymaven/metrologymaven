"""TEMPORARY. The packages of one part of the workspace, as `-p` options; every package is in one part."""
import json
import subprocess
import sys

A = "fid-compose fid-cli fid-store".split()
B = ("fid-accept fid-agent fid-capture fid-desktop fid-inbox fid-mcp fid-northstar fid-pick fid-registry-build fid-shell "
     "fid-shell-ci fid-surface-gen fid-view-cmd fid-xtask").split()
out = subprocess.check_output(["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"], text=True,
                              encoding="utf-8")
names = sorted(p["name"] for p in json.loads(out)["packages"])
assert set(A + B) <= set(names), set(A + B) - set(names)
rest = [n for n in names if n not in A + B]
parts = {"a": A, "b": B, "c": [n for n in rest if n < "fid-knp1"], "d": [n for n in rest if n >= "fid-knp1"]}
print(" ".join(f"-p {n}" for n in parts[sys.argv[1]] if not (len(sys.argv) > 2 and n in sys.argv[2:])))
