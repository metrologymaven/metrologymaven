---
id: D-129
title: Rounded transforms in the headers of PTX scans
status: accepted
raised_by: IO.CLOUD.PTX
blocks: [IO.CLOUD.PTX]
decide_by: before the leaf is built
updated: 2026-12-22
---

# D-129: Rounded transforms in the headers of PTX scans

**Status: ACCEPTED 2026-12-22 under D-052 (autonomous architecture decisions); an independent agent reviews it with the leaf.**

## Question

REQ-IO.CLOUD.PTX-005 refuses a scan whose 3×3 block is not orthonormal within 1e-9. What happens to a rotation that was written with a few decimals?

## Context

- PTX is text. A rotation written with six decimals has an error of up to 5e-7 in each number, so the product of two of its rows can be off by up to about 2e-6. No such file can pass a limit of 1e-9.
- Used as it is, such a matrix changes lengths: 2e-6 of 100 m is 0.2 mm.

## Options

| Option | For | Against |
|---|---|---|
| A. Keep 1e-9 | Simple | Refuses files that are in order |
| B. A wider fixed limit | Simple | Also accepts an error in a file with many digits |
| C. A limit from the digits written | Accepts what rounding explains and nothing more | A rule to explain |

## Decision

Option C.

1. The error of a number is half a unit of the last decimal, taken from the number of the block with the most decimals (a program that writes `0.123456` may write `1` for one). The limit is four times that error, at least 1e-9 and at most 1e-3.
2. Beyond the limit, and for a mirrored block, the import fails with `malformed` as before.
3. Between 1e-9 and the limit, the block is replaced by the rotation next to it (its polar factor, by Newton steps), and the report warns with `pose_normalised` and the size of the difference.
4. The comparison with the position and axes of the scanner (REQ-002) allows the rounding of both numbers in the same way.

## Consequences

- The points stay as the file has them. Only the pose is changed, and the report says so.
- REQ-002 and REQ-005 keep their numbers for files with ten or more decimals.
