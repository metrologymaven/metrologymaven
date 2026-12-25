---
id: D-066
title: A release without findings publishes an OpenVEX document without statements
status: accepted
raised_by: Review of PR 919 (QUAL.SBOM.VEX)
blocks: []
decide_by: 2026-12-17
updated: 2026-12-17
---

# D-066: A release without findings publishes an OpenVEX document without statements

**Status: ACCEPTED 2026-12-17, by the maintainer's agent under the standing delegation of such decisions.**

## Question

The JSON schema of OpenVEX 0.2.0 wants at least one statement (`"minItems": 1`), and its text speaks of "one or more" statements. A release whose scan finds nothing has nothing to state. What does `qual vex publish` write for it?

## Context

- The release evidence (`QUAL.EVID`, `release/evidence-members.toml`) lists `sbom/vex.json` as a required member of every beta, stable and LTS release. A missing member blocks the release (`ECO.REL.PROC.GATES` AC-3).
- Today, with no advisory database mirror and no findings, every early release is in this case.
- A statement needs a vulnerability. There is none to name, and inventing one would be false.

## Options

| Option | For | Against |
|---|---|---|
| A. No document; make the member optional when there are no findings | Every published document validates | The evidence tool, its page and the gate need a rule for an absent member with a reason; an absent file reads like a missing one to anybody who does not know the rule |
| B. **A document with an empty `statements` list** (accepted) | The evidence is complete and shows that there was nothing to state; nothing else changes | The document fails the OpenVEX JSON schema; a validating consumer rejects it |
| C. A placeholder statement | The schema passes | It states something about a vulnerability that does not exist |

## Decision

Option B. `qual vex publish` writes the document with `"statements": []` when the release has no findings. The page of `QUAL.SBOM.VEX` and the module documentation say that this document does not validate against the OpenVEX JSON schema, and why. The tests check that case on its own terms: the document is whole but for its empty list. The rules of the schema that the fixture script applies are for documents with statements.

## Consequences

- Revisit when the release workflow first produces findings, or when a consumer of our documents rejects the empty one: option A is then the way, with a change of `QUAL.EVID` and `ECO.REL.PROC.GATES`.
- No tool in this repository validates the documents against the published JSON schema; that schema is not vendored here.
