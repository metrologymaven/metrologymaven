# NIST univariate summary statistics

`data.txt` contains the observation sequences and the certified sample means
and sample standard deviations from all nine [NIST Statistical Reference
Datasets](https://www.itl.nist.gov/div898/strd/univ/homepage.html) in this
category. Source credit goes to the National Institute of Standards and
Technology, US Department of Commerce. See [NIST's data and reuse
terms](https://www.nist.gov/copyrights-disclaimers). The file preserves the
source decimal strings and observation order. Its header records the name,
difficulty, count, certified mean and certified sample deviation of each set.
The next count tokens are the observations.

| Lower | Average | Higher |
| --- | --- | --- |
| [PiDigits](https://www.itl.nist.gov/div898/strd/univ/data/PiDigits.dat) | [NumAcc2](https://www.itl.nist.gov/div898/strd/univ/data/NumAcc2.dat) | [NumAcc4](https://www.itl.nist.gov/div898/strd/univ/data/NumAcc4.dat) |
| [Lottery](https://www.itl.nist.gov/div898/strd/univ/data/Lottery.dat) | [NumAcc3](https://www.itl.nist.gov/div898/strd/univ/data/NumAcc3.dat) | |
| [Lew](https://www.itl.nist.gov/div898/strd/univ/data/Lew.dat) | | |
| [Mavro](https://www.itl.nist.gov/div898/strd/univ/data/Mavro.dat) | | |
| [Michelso](https://www.itl.nist.gov/div898/strd/univ/data/Michelso.dat) | | |
| [NumAcc1](https://www.itl.nist.gov/div898/strd/univ/data/NumAcc1.dat) | | |

## Binary64 input precision

The proposed relative error limits for RPT.STATS.DESC are 1e-13 for lower
difficulty and 1e-9 for higher difficulty. The tests also use 1e-9 for
average difficulty. One certificate misses its proposed tolerance.
NumAcc4 has one central value and 500 symmetric pairs at a large offset.
Parsing the endpoints as binary64 makes half their difference
0.10000000055879354. Its relative error against the decimal certificate
0.1 is about 5.59e-9 before the kernel can recover any precision.
The test checks this specific result within one ULP, records the missed
tolerance, and separately checks the proposed tolerance on decimal
differences. It subtracts the first observation from each original token in
integer tenths before conversion to binary64. This reference check uses no
certified value to construct the sample. The command never alters the inputs.
