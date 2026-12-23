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
3. Inside the region named below, and nowhere else: the size below which a defect could have been missed: the largest ball around a spot of the face, up to its edge, without the nearest nominal point of a measured point within the limits. The real surface is no further from that nominal point than the measured point is, so no defect is larger than this as long as the pose is right and the noise is small against the limits and the thickness of the part. The claim is tested against parts with known defects. Where the limits reach through the part, the statement says that something behind it could have been measured in its place.
4. By which alignment the scan was placed, whether that was fitted to this same scan, and what is known against it.

### The region of the size

Every condition is checked in one place (`Site::region`), and where one does not hold the statement says so in place of a number:

- the nominal is a closed body;
- the limits are along the normal of the surface, and the largest angle to it is at most 60 degrees;
- everywhere around the place the part is thicker than the lower limit and six times the noise reach together;
- six times the noise is not more than the width between the limits;
- no point within the limits comes from a scan that a registration placed: of the error of a registration only a lower bound is known;
- the face could be followed everywhere within the search radius;
- at least one point of the face lies within the limits.

What no program can check stays an assumption, and the statement names it: the scan lies in the right place (a fit to a damaged scan spreads the damage and can hide it); every point is of the part and not of something that lies on it; the points were measured and not made up by a program that closed holes in a mesh; the normals of a file face out of the material. A part of the face in a strip narrower than 1/24 of the search radius can be passed over.

The statement is data; its sentences are made where somebody reads them. It blocks nothing. The words conforms, good and passed are not used of a place on a scan. `CONFORMS` stays for features where it can be proven.

The rules, their switch and the parameter for a decision rule leave the program; they are in the history of the branch up to commit 67739009d.

## Consequences

- `NOT_DECIDABLE` with reason `sampled_only` is the only outcome of a record of a comparison point.
- "Out of limits" may become a verdict later, from points that are certainly of the face, beyond the limit and the uncertainty, and only after a search for good places called bad.
- The claim assumes that the pose is right and that the normals of a file face out of the material. The statement names what is known against the pose; it cannot find a wrong one.
