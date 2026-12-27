# Control chart reference values

Project-authored synthetic measurements in mm, CC-BY-4.0. Each row in
`values.csv` is one subgroup in time order. Read the rows from left to right.

Each block of five rows uses the five centres 98 through 102 once each,
with half-ranges 1, 2, 3, 4 and 0. For centre c and half-range a the five
observations are c−a, c+a, c, c+a, c−a. The squared deviations sum to
4a² and the sample standard deviation is a. Thus the 25 groups have
grand mean 100, average range 4, mean standard deviation 2 and mean
variance 6. The last row in each block has zero spread.

Using the n = 5 row of `spc.constants.normal@1.0.0` (UNVERIFIED), the
Shewhart (1931) limits are as follows.

| Chart | Lower | Centre | Upper |
|---|---:|---:|---:|
| X-bar from R | 100 − 0.577 × 4 = 97.692 | 100 | 100 + 0.577 × 4 = 102.308 |
| R | 0 | 4 | 2.114 × 4 = 8.456 |
| X-bar from s | 100 − 1.427 × 2 = 97.146 | 100 | 100 + 1.427 × 2 = 102.854 |
| s | 0 | 2 | 2.089 × 2 = 4.178 |

The independent I-MR input for the same tests is the existing
[`spc_imr_30.json`](../spc_imr_30.json). Each successive absolute
difference contributes once, for 29 moving ranges. The D0 reductions
use `fid-num` instead of the left-to-right sum in the run-rule fixture.
