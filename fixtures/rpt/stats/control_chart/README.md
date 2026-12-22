# Control chart extension

Append the five rows in `spc_xbar_r_30x5_tail.csv` to
[`spc_xbar_r_25x5/values.csv`](../spc_xbar_r_25x5/values.csv) to obtain the
30-subgroup fixture. Each row contains five synthetic measurements in mm.
The extension is project-authored and licensed CC-BY-4.0.

Each new range is 4 mm. The last subgroup mean of 102.375 mm exceeds the
25-group upper control limit of 102.308 mm. Including the new groups shifts
the grand mean by 2.375 / 30 mm, raising the upper limit to about 102.387 mm.
Only the frozen baseline should flag that last subgroup. These expectations
use the unverified version 1.0.0 constants.
