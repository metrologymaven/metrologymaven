---
id: D-130
title: A place on a scan is described and not decided
status: accepted
raised_by: an independent search for bad places called good on 2026-12-22
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-130: A place on a scan is described and not decided

## Question

May the program say that a place on a scan conforms?

## Context

[SCAN.CMP.CPT](../spec/scan/cmp/cpt/NODE.md) had rules that gave `CONFORMS` when nothing measured around a place spoke against it. Four reviews in a row found bad places that they called good. The last one, by somebody who had not written the rules, found 723 of 153 139: a crack through which the table was measured, a hole in a lid, a short edge of a casting, a nick whose wall was measured. The same rules were silent on most good places. The cause is not a missing rule: a scan samples a surface, and `CONFORMS` claims something about what lies between the samples.

## Options

| Option | For | Against |
|---|---|---|
| More rules | Keeps the word | A race that four rounds did not win; ever more good places without an answer |
| No answer on scans | Never wrong | The value and what was measured are useful to a person |
| A statement | Every part of it can be proven or tested | A person has to read a sentence instead of a word |

## Decision

A place on a scan gets a statement and never a verdict:

1. How many points of its face were measured, how many of them lie within and outside the limits, and their smallest, middle and largest deviation.
2. How many points nobody can attribute, and how many were not judged, and why. The three counts stay apart: only a point that is certainly of this face is outside its limits.
3. (Switched off for users since 2026-12-23, because two readers found cases in which it was too small. It comes back inside a named region whose conditions are checked.) The size below which a defect could have been missed: the largest ball around a spot of the face, up to its edge, without the nearest nominal point of a measured point within the limits. The real surface is no further from that nominal point than the measured point is, so no defect is larger than this as long as the pose is right and the noise is small against the limits and the thickness of the part. The claim is tested against parts with known defects. Where the limits reach through the part, the statement says that something behind it could have been measured in its place.
4. By which alignment the scan was placed and what is known against it.

The statement is data; its sentences are made where somebody reads them. It blocks nothing. The words conforms, good and passed are not used of a place on a scan. `CONFORMS` stays for features where it can be proven.

The rules, their switch and the parameter for a decision rule leave the program; they are in the history of the branch up to commit 67739009d.

## Consequences

- `NOT_DECIDABLE` with reason `sampled_only` is the only outcome of a record of a comparison point.
- "Out of limits" may become a verdict later, from points that are certainly of the face, beyond the limit and the uncertainty, and only after a search for good places called bad.
- The claim assumes that the pose is right and that the normals of a file face out of the material. The statement names what is known against the pose; it cannot find a wrong one.
