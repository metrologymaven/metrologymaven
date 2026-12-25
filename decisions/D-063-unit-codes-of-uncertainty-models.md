---
id: D-063
title: Unit codes of uncertainty models include kelvin
status: accepted
raised_by: UNC.MODEL.GRAPH.SCHEMA (open question), UNC.MODEL.CONTRIB.THERM
blocks: []
decide_by: 2026-12-15
updated: 2026-12-15
---

# D-063: Unit codes of uncertainty models include kelvin

**Status: ACCEPTED 2026-12-15, autonomous under founder delegation and D-052.**

## Question

The nodes of an uncertainty model carry one of the unit codes `si:m`, `si:rad` and `si:1`. A thermal budget needs temperatures and expansion coefficients. Are codes added for them, or are units described as vectors of dimensions?

## Decision

Two codes are added, `si:K` and `si:K-1`.

- Codes are compared exactly. That keeps an angle out of a port for a ratio, which a vector of dimensions would not: both have dimension one.
- The models need few units. Each new one is a reviewed change of `fid_kunc::dist::UnitCode`.
- The two codes are for quantities inside a model. An uncertainty statement still takes `si:m`, `si:rad` and `si:1` only, so an output in kelvin cannot become a reported result.

## Consequences

- No existing model document or digest changes, because the old codes keep their spelling.
- A further quantity, such as a force or a pressure, needs its own code and an entry here.
