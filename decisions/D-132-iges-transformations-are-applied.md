---
id: D-132
title: IGES transformations are applied to the geometry
status: accepted
raised_by: IO.CAD.IGES.ENT
blocks: []
decide_by:
updated: 2026-12-23
---

# D-132: IGES transformations are applied to the geometry

**Status: ACCEPTED 2026-12-23 by the coordinating session (D-052).**

## Question

An IGES entity may name a transformation matrix (type 124), and that matrix another one. The first form of `IO.CAD.IGES.ENT` kept each matrix as a coordinate system of its own beside untouched geometry. Shall the reader keep it so, or apply the matrix?

## Context

- A body has one frame (`GEO.CAD.TOPO.MODEL`). The faces of one part may each have a matrix of their own, so they only meet after the matrices are applied.
- The exporters place an arc by a matrix, because an arc of type 100 lies in a plane of constant Z. There the matrix is a way to write geometry and not a coordinate system that anybody meant.
- The STEP reader applies the placements of its entities in the same way.

## Decision

1. The matrix of an entity, and those it refers to in turn, are applied to its faces, curves and points. The matrix of an entity that holds others is applied after theirs.
2. Every entity that was moved is listed with its matrices, so that nothing is lost for a reader who looks for a frame.
3. A matrix that is cyclic or not orthonormal to 1e-6 is not applied; what needs it is left out and named.
4. A matrix that mirrors (determinant -1) is applied. The outside of a solid stays its outside: the directions of its loops and the senses of its faces are turned where the mirrored surface has its normal the other way. The result has a warning, because a mirrored part is seldom meant.

## Options

| Option | For | Against |
|---|---|---|
| A. **Apply and list** (chosen) | Faces meet; the same model of faces as STEP | A matrix that was meant as a coordinate system is only listed |
| B. Keep matrices as frames | Nothing is interpreted | No body can be built from faces with different matrices |

## Consequences

- If users need the coordinate systems of an IGES file, a later node makes frames from the list.
