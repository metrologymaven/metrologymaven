---
id: D-104
title: Statistics over transcribed results
status: proposed
raised_by: RPT.STATS.DSET.MAT
blocks: []
decide_by: 2027-01-31
updated: 2026-12-22
interpretation: provisional
---

# D-104: Statistics over transcribed results

**Status: PROPOSED 2026-12-22. `interpretation: provisional`.**

## Question

The leaves of RPT.STATS assume results that this program evaluated: each with a decision, one part instance for each run, a start time and a characteristic model with limits. What users have today are result files of other programs. These often have no decision, hold many parts in one run and state no time. Which of their values enter a statistic, what is a piece, in which order, and against which limits?

## Decision (proposed)

1. **A stated number stays in the calculation.** For a transcribed result, `NOT_DECIDABLE` speaks of the verdict of the source (missing, not understood, or a pass beyond its own limits). It says nothing against the value. Excluding it would remove every value of an ordinary table. Worse, a bad part that the source passed would vanish and the index would improve. Only what is no measurement is excluded without the user: no number, or no unit.
   - Values that the source passes beyond its own limits are listed one by one as `contradicted`.
   - The unit of a characteristic is that of the first selected value which no user has excluded. Values in another unit, or with a number and no unit, are named as `UNIT_MISMATCH`, and there is no index, limit or chart (`UNITS_DIFFER`) until a user has excluded them with a reason. The same holds for a stated value that is no finite number (`VALUES_UNREADABLE`): it can be the bad part. An empty cell states nothing. It is listed as `NO_VALUE` and stops nothing.
   - A value that a user excluded for such a fault is listed as `USER`, with who and why, and can be taken back in. It keeps its place in the order, like an empty cell (D-097). In the order of time, a value without a time has no known place. A moving range or a subgroup can then span it, and the answers count such values (`without_place`).
   - A saved catalog query that selects by verdict, evaluation basis or status is refused as a source (`stats.query_selects_by_result`). It would hide the bad parts, and nothing in the result would say so.
   - Each index over such values says "values as stated by the source, not checked by this program" and how many had no status.
2. **A piece** is the run and the part label. The same label in two files of a run is the same part, measured again. A file that names no part is one piece: that of the stage's serial number, or one of its own in each stage that it was imported into.
   - A DFQ series counts its readings and does not say whether they are of several pieces or repeats on one. Where there is more than one, reading the data set is refused (`stats.rows_unclear`) until its definition says `rows_are: pieces` or `repeats`.
   - The smallest sample size counts the pieces and never how often they were measured, in every data set.
3. **`part-sequence` is the order of the rows** of each characteristic, of the files in the order in which they were imported. No file guarantees that this is the order in time. **`run-time` is the time that the file states.** Every control chart, and every statement on stability, says which of the two it rests on, and whether the file states times or their zone at all.
   - Read are only forms that mean one thing (ISO 8601, or day.month.year with a time). `3/1/2026` is not guessed. The time of the import never stands in for a time. If the file states times that cannot be read or that belong to no value for certain, the answers say so. Two different times for one value are both left out.
   - In the order `run-time`, a value without a time that can be read stops the index and the chart (`TIMES_MISSING`) until a user has excluded it with a reason. If some times state their zone and others do not, that stops the index and the chart too (`TIMES_NOT_COMPARABLE`). Rows break a tie of two equal times.
4. **Limits come from the rows.** Rows that state none are ignored. If the used rows state different limits, there is no index (`LIMITS_DIFFER`). Limits are compared as decimals, so 25.02 and 25.020 are the same. One limit gives the one-sided index only.
   - The nominal comes from the rows in the same way. Two different ones stop the index and the chart (`NOMINALS_DIFFER`): they are two characteristics under one name.
5. **A characteristic goes by `<plan>/<id>`**, as in `decide.*` and `unc.*`. Two plans with one ID are two characteristics. In a data set from a saved catalog query the query says what belongs together, and the ID is used alone. Limits frozen over such a data set belong to that query and are named `query:<query>/<id>`: the same ID in another query is another characteristic.
6. **Values too far apart to compute with** give the status `OUT_OF_RANGE` for their characteristic only.

## Consequences

- `rows_are` is a new optional member of a data-set definition. A definition without it keeps its digest.
- REQ-RPT.STATS.DSET.EXCL-002 holds for results that this program evaluated. REQ-RPT.STATS.DSET.MAT-005 (one piece for each run) becomes point 2.
- The imports of CSV and DFQ files keep the nominal and the time of measurement as the file states them, the time with its zone or `NOT_STATED` or `NOT_READ`. Results without them have the same bytes as before. DFQ times are in K0004, which `aqdef-kset@1` does not have, so its lines also stay raw evidence of the file. Its meaning, and that index 0 stands for all characteristics, is `[unverified]` against a file of a vendor. So it never stops an import, and a time that belongs to no reading for certain is named as `time_unplaced`.
- An exported result file no longer has the time of the import in its column for the time of the result. The DFQ export has no field for the time and lists it as lost.
- A query can still select by tag, part or time. The result names the query by its digest, but does not say what the query leaves out.
- Not verified: whether a statistician agrees that `repeats` counts pieces, and with the defaults of 25 values and 20 subgroups.
