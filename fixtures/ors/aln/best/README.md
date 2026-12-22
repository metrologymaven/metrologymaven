# Best-fit alignment cases

Made by `ors-gen aln-best` (spec node `UNC.ORS.ALN.BEST`), CC-BY-4.0.

- `suite/`: `ors-aln@0.2.0`, with the exact cases of `../exact` as well. Two inputs are missing here because of their size (8 and 28 MB): those of `run_bestfit.large` and `run_bestfit_features.large`. Without them these two cases give `input_missing`. `ors-gen aln-best suite --oracle oracle.json --out <dir>` writes the complete suite, and a test compares it with these files and digests.
- What the inputs mean is in `../FORMATS.md`, which is also in the suite.
- `oracle.json`: the results of `tools/rdl/bestfit_oracle.py`.
- `mutants.json`, `large.json`: see `../make_best_mutants.py`.
