# align-oracle

Measures two rates of the alignment code: how many **wrong** alignments are given without any doubt, and how many **right** ones are called `poor_fit`. The parts, the scans and the true place of every scan are made up here, so nothing of the judgement comes from the code that is measured. A test tool only: not a member of the workspace, not run by CI.

## Run it

```sh
python3 -m venv /tmp/oracle/venv && /tmp/oracle/venv/bin/pip install -r requirements.txt
/tmp/oracle/venv/bin/python oracle.py --list broad --seed 7 --runs 200 --checkout ../.. --work /tmp/oracle
```

`--checkout` is the source tree to measure, by default the one that this folder lies in. It has to have the `fid-align` of the branch with `doubts` (D-131). For a commit: `git archive COMMIT | tar x -C DIR`, then `--checkout DIR`. The driver is copied to `--work`, its paths are set to that tree, its `Cargo.lock` is taken over, and it is built there. Nothing is written to the checkout.

| List | Cases |
|---|---|
| `broad` | 25 parts, 10 kinds of scan, 5 given starts: near, 10 to 40 degrees off, half and quarter turn, shifted |
| `search` | The same parts and scans from any place: the search, its first position, then a best-fit. Slow: up to some minutes for a shaft, a flange or a gear |
| `targeted` | What is hard: turns and shifts after which a part nearly fits, thin line scans, sheet, small parts, right and wrong locks |
| `silent` | The 23 cases that had no doubt in the review of `5d69d1289`; `--seed` does not count. The start poses are checked against `silent.csv` |

The list, and every scan, follow from the seed and the versions in `requirements.txt`. A case is named `part.seed.kind.start` and runs alone with `--case NAME`; in `targeted` the seed in the name is ten times that of the list, plus 0 to 9. `--dry` gives the names with a digest of each scan, `--out FILE` every answer as JSON lines. `python -m unittest` checks the judgement. `manifold3d` is needed to cut and join the solids.

## Read the figures

`judge.py` holds the limits and their reasons: right is up to 0.1 mm plus noise and warp, wrong is above 1 mm, over the whole part. In the tables `R:` and `W:` count the doubts of right and wrong ones, and one alignment can have several. `W:none` is the number that matters most. `W:mild` have only `fit_not_checked` or `weakly_held`, which do not say that the place is wrong.

- A silent case with `*` is one where the scan does not show the error, for example a piece without the only chamfer. The code cannot know the place, but it can say that there are several.
- `mislocked` holds a wrong value by a lock. That it is wrong is the fault of the caller; that nothing says so is what is measured.
- `poor_fit` on a right place is always a false alarm. `fits_another_way` is one only where our own fit finds no other place either; such cases are listed.

## Figures for `5d69d1289`

The review, 881 runs with an earlier form of this tool (18 parts; the hump had a coarse nominal, 12 of its runs are among the "between"):

| | Runs | Right | of these `poor_fit` | Wrong | without any doubt | mild only | Between | Not converged | Refused |
|---|---|---|---|---|---|---|---|---|---|
| Given start | 630 | 377 | 30 | 179 | 12 | 9 | 14 | 7 | 53 |
| Search, then best-fit | 75 | 70 | 3 | 5 | 1 | 1 | 0 | 0 | 0 |
| Targeted | 176 | 76 | 16 | 86 | 10 | 3 | 12 | 1 | 1 |
| All | 881 | 523 | 49 | 270 | 23 | 13 | 26 | 8 | 54 |

This tool:

| List, seed | Runs | Right | of these `poor_fit` | Wrong | without any doubt | mild only | Between | Not converged | Refused |
|---|---|---|---|---|---|---|---|---|---|
| `broad`, 101 | 250 | 129 | 8 | 91 | 3 | 5 | 4 | 3 | 23 |
| `targeted`, 102 | 150 | 82 | 19 | 67 | 10 | 4 | 0 | 1 | 0 |
| `search`, 101 | 36 | 32 | 0 | 4 | 0 | 0 | 0 | 0 | 0 |
| `silent` | 23 | 0 | 0 | 23 | 23 | 0 | 0 | 0 | 0 |

The lists are not drawn alike, so compare a list only with the same list, seed and number of runs of another version. `targeted` was made from known weaknesses; its share is no rate of daily work.

## What it cannot show

- Whether a limit holds for scans of real parts. The noise is even and Gaussian, and there is no reflection, no stitching of several views and no wear.
- CAD bodies as the reference, scopes, outlier rules, weights, scan to scan, and the command line. A measured mesh goes in as the application hands it over, and the code uses its vertices.
- Whether the text of a doubt is good advice. Read some.
- Determinism over thread counts: run a case twice, the second time below `taskset -c 0`, and compare the `--out` files.
- Errors between the limits. They are counted, not judged.
