---
id: ALN.PRE.FIT
title: Align a scan in one step: search then fit
level: 3
parent: ALN.PRE
kind: feature
status: open
phase: P1b
size: M
owners: []
claimed_by:
satisfies: [REQ-ALN.PRE-001, REQ-ALN.PRE-003]
covers: []
depends_on: [ALN.PRE.GLOBAL, ALN.PRE.AMBIG, ALN.BFIT.ICP, ALN.MODEL.ELEM]
cli: [fid align run-auto*]
mcp: [align_run_auto*]
journal: [align.run_auto*]
updated: 2026-12-22
---

# ALN.PRE.FIT: Align a scan in one step: search then fit

## Purpose

The way a beginner takes: one command that finds where a scan lies on its reference and then fits it, so that nobody has to know that a best-fit needs a start. Today that is two commands, `align.run_prealign@1` and `align.run_bestfit@1` with the first as its parent. Who only runs the second gets an alignment for which nobody looked whether the part also fits in another way (`not_searched` in its statement, ALN.MODEL.ELEM).

## Scope

**In:**
- One command that takes the measured element and the reference, runs the search and the best-fit after it, and stores both alignments
- What it answers when the part fits in several ways: the positions, how well each fits, and how to choose one
- The choice in the next call, by the number of the position or by a hint such as which way is up

**Out** (and which node owns it instead):
- The search itself (`ALN.PRE.GLOBAL`) and the rule for what is ambiguous (`ALN.PRE.AMBIG`)
- The fit itself (`ALN.BFIT.ICP`), which stays without a search
- What an alignment says about itself (`ALN.MODEL.ELEM`)

## Requirements

- **REQ-ALN.PRE.FIT-001** When the command runs on a scan and a reference that it fits in one way, the system shall store a search and a best-fit that starts from it, and shall return the best-fit.
- **REQ-ALN.PRE.FIT-002** If the scan fits in several ways about as well, then the system shall fit none of them unasked, and shall return every position with its residual and with the call that chooses it.
- **REQ-ALN.PRE.FIT-003** When the call names a position or a hint, the system shall fit that position, and the statement of the best-fit shall name the others and who chose.
- **REQ-ALN.PRE.FIT-004** If the search finds no position or the fit does not settle, then the command shall fail with what helps, and shall keep nothing.
- **REQ-ALN.PRE.FIT-005** The result shall be the same in every bit as that of the two commands with the same parameters.

## Interfaces

- **Offers:** `align.run_auto@1` (working name).
- **Consumes:** `align.run_prealign@1` and `align.run_bestfit@1` as they are.

## Decomposition hints

Probably one leaf. The search needs a mesh as the reference as long as `ALN.PRE.GLOBAL` cannot sample a CAD body.

## Open questions

- Whether two alignments are stored, as the two commands do, or one with the search inside. Two need no new form, and a deletion of the search is already covered.
- Whether an ambiguous search is kept, so that the choice needs no second search.

## Children

_None yet: status `open`._
