# real-parts

The way of a customer with real parts, through the `fid` program alone: a new project, the STEP file as the design, a scan and a cloud, the comparison, the report as PDF and HTML, and on request a best fit. It is a check to be run by hand on every version that is shared; CI does not run it.

```sh
python3 -m venv venv && venv/bin/pip install cadquery-ocp-novtk==8.0.1.1.0 numpy==2.5.5
cargo build --release -p fid-compose --bin fid
venv/bin/python tools/real-parts/walk.py --fid target/release/fid --nist FOLDER --work NEW_FOLDER
```

`--parts ctc_01 stc_09` takes some of the parts, `--bestfit` also turns the scan away and fits it back. Linux only: the approved folders of the program are set in `/etc`, so the script runs in a mount namespace of its own (`unshare -r -m`) and changes nothing on the machine. Exit code 0 means that every check held; `results.json` in the new folder has all numbers. A part takes some hundred MB while it runs: its project and scans are deleted afterwards, except with `--keep` or when a check failed. The reports stay.

`torus_faces.py`, `make_tori.py`, `make_rounded.py`, `tori/` and `rounded/` are about one kind of face only, see [tori/README.md](tori/README.md) and [rounded/README.md](rounded/README.md).

## The parts

Five STEP files of the MBE PMI Validation and Conformance Testing project of NIST: two combined, one fully toleranced and two simplified test cases (CTC, FTC, STC). They are **not in this repository**, and the script does not fetch them.

- Page: <https://www.nist.gov/ctl/smart-connected-systems-division/smart-connected-manufacturing-systems-group/mbe-pmi-0>; the files are its "NIST PMI STEP files" (<https://www.nist.gov/document/nist-pmi-step-files>). Unpack them and give their folder as `--nist`.
- Terms, as that page has them (read 2026-12-23): the test cases, CAD models and STEP files can be used without any restrictions, NIST would like to be named, and use in a product is no endorsement of it by NIST.
- The script checks the SHA-256 of each file, because NIST has published several versions.

## What is checked

The reference is Open CASCADE, which shares no code with this project and is only a tool here (never a dependency).

- **Distances.** 5,000 points up to 0.3 mm off the surface: least, mean and largest deviation of the program against those from the distances of Open CASCADE. The mean has to agree to 0.1 um, the limits to 1 um: the files have edges up to 6 um off their own faces.
- **Changes.** The scan has dents and bumps of up to 0.5 mm at six known places. Each has to be found at its place to 0.02 mm, and nothing above 0.02 mm anywhere else (the triangles leave a curved surface by up to 5 um).
- **Report.** Both files exist, and the HTML has the least and the largest deviation of the scan. What the PDF shows is not checked.
- **Best fit** (`--bestfit`). The same scan, turned by 3 and 2 degrees and moved by 1.8 mm, has the same limits after the fit to 5 um.

A scan made from triangles has no noise, no holes and no wrong points. This says nothing about those.

## Results

Taken on 2026-12-23 with a release build of 51b000fd2 plus the correction of points on CAD faces that was not merged yet. Times depend on the machine and on what else runs: 4 cores with a load of about 11.

| Part | Triangles | Points | No match | STEP import | Scan import | Comparison | Report | Largest difference from Open CASCADE | Changes found | Elsewhere at most |
|---|---|---|---|---|---|---|---|---|---|---|
| ctc_01 | 841,328 | 420,644 | 2 | 1.0 s, 0.21 GB | 1.3 s, 0.37 GB | 48.9 s, 0.6 GB | 42.5 s, 0.6 GB | 0.0 um | 6 of 6 | 0.0044 mm |
| stc_09 | 616,980 | 308,424 | 0 | 1.5 s, 0.27 GB | 1.6 s, 0.31 GB | 38.7 s, 0.46 GB | 39.7 s, 0.47 GB | 0.0 um | 6 of 6 | 0.0025 mm |

Not finished in this run: `ctc_02`, whose comparison alone took 1,200 s and 1.44 GB for 2,210,506 triangles (nearly all of it in the search along spline edges); `stc_10` and `ftc_08` come after it.
