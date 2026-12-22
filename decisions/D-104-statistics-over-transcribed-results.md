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
   - Values of one characteristic in another unit are named as `UNIT_MISMATCH`, and there is no index, limit or chart (`UNITS_DIFFER`) until a user has excluded them with a reason. They are neither averaged nor dropped in silence.
   - Each index over such values says "values as stated by the source, not checked by this program" and how many had no status.
2. **A piece** is the run and the part label. The same label in two files of a run is the same part, measured again. A file that names no part is one piece: that of the stage's serial number, or one of its own.
   - A DFQ series counts its readings and does not say whether they are of several pieces or repeats on one. Where there is more than one, reading the data set is refused (`stats.rows_unclear`) until its definition says `rows_are: pieces` or `repeats`. With `repeats`, the smallest sample size counts the pieces.
3. **`part-sequence` is the order of the rows**, of the files in the order in which they were imported. No file guarantees that this is the order in time. Every control chart, and every statement on stability, says "in the order of the rows; the file states no times". `run-time` has no value for these results and gives `MISSING_ORDER_KEY`.
4. **Limits come from the rows.** Rows that state none are ignored. If the used rows state different limits, there is no index (`LIMITS_DIFFER`). Limits are compared as decimals, so 25.02 and 25.020 are the same. One limit gives the one-sided index only.
5. **A characteristic goes by `<plan>/<id>`**, as in `decide.*` and `unc.*`. Two plans with one ID are two characteristics. In a data set from a saved catalog query the query says what belongs together, and the ID is used alone.

## Consequences

- `rows_are` is a new optional member of a data-set definition. A definition without it keeps its digest.
- REQ-RPT.STATS.DSET.EXCL-002 holds for results that this program evaluated. REQ-RPT.STATS.DSET.MAT-005 (one piece for each run) becomes point 2.
- **Times and nominals are lost before the statistics can see them.** The import of CSV files drops a mapped `timestamp_text` and `nominal` (`source_row` in `crates/fid-io-res/src/exchange.rs`). The import of DFQ files keeps the time field K0004 and the nominal K2101 only as raw text or not at all (`crates/fid-io-res/src/aqdef/`). When an import hands a time over, `run-time` can use it and the sentence of point 3 falls away. When it hands a nominal over, two nominals of one characteristic have to stop the index like two units.
- Not verified: whether a statistician agrees that `repeats` counts pieces, and with the defaults of 25 values and 20 subgroups.
