---
id: D-097
title: Excluded readings and fixed subgroups
status: accepted
raised_by: review of RPT.STATS.SPC.SUB on 2026-12-22
blocks: []
decide_by: 2026-12-22
updated: 2026-12-23
---

# D-097: Excluded readings and fixed subgroups

`interpretation: provisional`. No SPC expert has reviewed this rule.

## Question

A user excludes a reading of a characteristic whose control chart has fixed subgroups. Which readings form the subgroups afterwards, and what happens to the moving ranges of individuals next to the gap?

## Context

`FIXED_SIZE{n}` of [RPT.STATS.SPC.SUB](../spec/rpt/stats/spc/sub/NODE.md) makes consecutive blocks of the readings that remain. If n = 5 and reading 3 is excluded, the first subgroup is 1, 2, 4, 5, 6, and every later subgroup shifts by one reading. Subgroups then join readings of different production times. The spread within them grows, the limits get wider, and a signal can disappear because of an exclusion elsewhere.

A rational subgroup holds readings that were made under the same conditions, so its members are set when the readings are made and not when one is removed (Shewhart, 1931; ISO 7870-2 [unverified edition and clause]).

## Options

| Option | For | Against |
|---|---|---|
| Blocks of the readings that remain (as built) | Uses every remaining reading | One exclusion changes all later subgroups and the limits |
| Blocks before the exclusions, drop a block that loses a reading | An exclusion changes its own block only | Uses up to n − 1 good readings fewer for each exclusion |
| Blocks before the exclusions, keep the short block with its own limits | Uses every remaining reading | Needs limits that vary by subgroup, which are out of scope |

## Decision

Under [D-052](D-052-autonomous-zero-human-bottlenecks.md), the second option, provisionally:

1. Fixed blocks are formed in data-set order before the `USER` exclusions of the definition are applied.
2. A block that loses a reading becomes `INCOMPLETE_SUBGROUP`. Its other readings are listed with that reason. They stay in the overall population of Pp and Ppk.
3. For individuals, no moving range is formed across an excluded reading. The two readings beside it are not consecutive.
4. `BY_PIECE{n}` is unchanged. A piece that loses a reading is already `INCOMPLETE_SUBGROUP`.
5. (Added on 2026-12-23.) A row that an import left out, with `--skip-bad-rows` or because a DMIS result cannot be read, holds its place like an excluded reading.

Readings with an automatic reason, such as `NOT_DECIDABLE` or `NO_VALUE`, are not covered by point 1 (D-104 proposes that a value of another program keeps its place). Whether they also hold their place in a block is open. A reading without an ordering key has no place to hold.

## Consequences

- Applied on 2026-12-22 in `subgroup_with_gaps` of `fid-stats` and in the data set, limits, chart and capability commands. Their algorithm IDs are at version 2.0.0. Without an exclusion and without a row left out at the import the numbers are those of version 1.0.0.
- On 2026-12-23 point 5 was added. Before, 25 groups of 5 with one empty value gave other members to every later group, another Cp and signals that were none.
- Not covered: results imported before point 5 do not say where rows were left out, so their later groups still shift. In the order of time nobody knows the place, and the answers count such rows (`without_place`).
- Not covered: a data set from a saved catalog query. Its entries say what was left out beside them, and not of which characteristics a file has no result left.
- Not covered: a run rule over several points still counts the points on both sides of an excluded reading as consecutive.
- The requirements and criteria of `RPT.STATS.SPC.SUB` change in the same pull request as the code, so that the leaf never claims what the program does not do.
