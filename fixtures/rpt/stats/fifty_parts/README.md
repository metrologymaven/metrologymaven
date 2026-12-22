# Fifty parts, from a file to a control chart

An invented example: 50 parts, measured every four minutes, with a bore (25.000 mm, limits 24.980 and 25.020) and a flatness (at most 0.030 mm).

**The two images are drawn by a separate script, `draw.py`, from the numbers that `fid` answered.** The program itself has no command yet that draws a chart.

![Control chart of the bore](control-chart-bore.svg)

![Control chart of the flatness](control-chart-flatness.svg)

## The numbers

"Program" is what `fid` answered. "Check" is `make.py`, which works the same numbers out from their definitions with 60 decimal digits and uses no code of this repository.

| Characteristic | Number | Program | Check |
|---|---|---|---|
| Bore | Mean | 25.00126 | 25.00126 |
| Bore | Standard deviation | 0.0040245 | 0.0040245 |
| Bore | Pp | 1.656534 | 1.656534 |
| Bore | Ppk | 1.552173 | 1.552173 |
| Bore | Cp | 1.797463 | 1.797463 |
| Bore | Cpk | 1.684223 | 1.684223 |
| Bore | Lower control limit | 24.990131 | 24.990131 |
| Bore | Upper control limit | 25.012389 | 25.012389 |
| Bore | Mean moving range | 0.0041837 | 0.0041837 |
| Bore | Upper limit of the moving range | 0.0136764 | 0.0136764 |
| Flatness | Mean | 0.01434 | 0.01434 |
| Flatness | Standard deviation | 0.0027966 | 0.0027966 |
| Flatness | Pp | only one limit | none |
| Flatness | Ppk | 1.866571 | 1.866571 |
| Flatness | Cp | only one limit | none |
| Flatness | Cpk | 1.803249 | 1.803249 |
| Flatness | Lower control limit | 0.005654 | 0.005654 |
| Flatness | Upper control limit | 0.023026 | 0.023026 |
| Flatness | Mean moving range | 0.0032653 | 0.0032653 |
| Flatness | Upper limit of the moving range | 0.0106743 | 0.0106743 |

Both agree to twelve significant digits; the test `crates/fid-compose/tests/fifty_parts.rs` compares them each time it runs.

What the program says beside the indices:

- They rest on 50 values of 50 different parts.
- The control chart shows no point beyond its limits. That is no proof that the process is stable.
- The values and limits are those of the file and were not checked by the program. The file states no verdict for any of them.
- The measurement uncertainty was not evaluated, so nothing here says that a part conforms.
- The factors of the control chart (`spc.constants.normal@1.0.0`) have not been reviewed by an expert yet. `make.py` uses the same three factors, so it does not check them.

## The commands

The project folder is approved as `root:work`, the folder with the two files as `root:src`. Use the ID that `save-dataset` answers in place of `$SET`. The answer also says that the values are in the order of the times in the file, because every one of them has a time.

```sh
export FID_PROJECT=root:work/p
fid project create-project --target root:work/p --label "Fifty parts"
fid import results-csv --source root:src/parts.csv --map root:src/map.json --source-software CMM --create-missing true
fid stats save-dataset --name "Fifty parts"
fid stats compute-summary --dataset $SET --json > answers/summary.json
fid stats compute-capability --dataset $SET --subgroup individuals --estimator mrbar_d2@1 --json > answers/capability.json
fid stats build-control-chart --dataset $SET --char Bore --chart imr --json > answers/chart-bore.json
fid stats build-control-chart --dataset $SET --char Flatness --chart imr --json > answers/chart-flatness.json
python3 draw.py
```

`draw.py` draws exactly the points and lines of the two chart answers and computes nothing else.
