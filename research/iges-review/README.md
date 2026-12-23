# Review of the IGES import: files and scripts

**NOT FOR THE BASE.** Working material of one review, kept so that a repair can be judged with the same. Do not merge this folder into a shared version.

What was reviewed: claude/mm-step at cd62ce974, 2026-12-23. A sub-agent wrote everything here (Claude Code); nobody has tidied it. The findings went to the session of the STEP import.

## What is here

- `scripts/`: makes the parts with OCCT (`shapes.py`, `shapes2.py`, `gen*.py`), scan points on them (`pts.py`, `ip.py`), changed files (`mod.py`, `more.py`) and broken files (`bad.py`, `bad2.py`), and compares (`cmp.py`, `modcmp.py`, `go.sh`, `runp.sh`).
- `harness/`: small programs over the library: `h <chord in m> - FILE` (bodies, warnings, sizes; chord 0 only imports), `d FILE` (defects and approximations), `p FILE POINTS` (scan points against the bodies), `s` and `ps` (the same for STEP).
- `files/`: the files that findings name, all made with OCCT 8.0.1.1.0 by these scripts, and `expect.json`, OCCT's own values.

## To run it

The scripts and `harness/Cargo.toml` have the paths of the machine they were written on (`/home/user/mm-review-iges`, `/home/user/mm-review-target`). Change those first. The scripts expect to run in a folder of their own with a virtual environment `v` that has `cadquery-ocp==8.0.1.1.0` and `numpy`. All files together take about 70 MB. Run what reads broken files with a limit of time and memory.

## What is not here

- `impeller.igs` (SolidWorks 2010, 277 faces), the file of the HIGH finding: `pyiges/examples/impeller.igs` in the wheel `pyiges` 0.4.0 on PyPI. The package names the MIT licence; whether that covers this example part was not looked into. Points and STEP files made from it are left out too; `ip.py` makes the points.
- `DTMB-5415_bulbous_bow.iges`: from the documentation of deal.II, tutorial step-54. Its licence was not looked into.
- The other files that the scripts make.
