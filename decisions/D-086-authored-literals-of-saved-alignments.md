---
id: D-086
title: Authored literals of saved alignment definitions
status: accepted
raised_by: ALN.MODEL.LIB implementation on claude/mm-align
blocks: [ALN.MODEL.LIB]
decide_by: 2027-01-31
updated: 2026-12-22
---

# D-086: Authored literals of saved alignment definitions

## Question

How does `align.save_alignment@1` get the parameters as they were typed, which REQ-ALN.MODEL.LIB-001 wants stored next to the SI values?

## Context

The bus converts a typed length such as `0.5 in` once, records the literal in the arguments of the journal entry, and gives the handler the SI value only (`Validated::params` against `Validated::entry_params` in `fid-bus`). Neither the handler of the run nor that of the later save can see the literal. A definition therefore holds the SI values, and names the source alignment, whose journal entry has the literals.

The recall is not affected: it runs on SI values, so the result has the same bits (REQ-ALN.MODEL.LIB-006).

## Options

| Option | For | Against |
|---|---|---|
| Give handlers the entered document beside the SI values | One general solution; any definition or report can show what was typed | A change of the handler contract in `fid-bus` |
| Let the handler read the journal entry of the source run | No new contract | `StateView` gives events, not entry arguments; the entry can be on another branch |
| Accept the reference to the source entry | Nothing to build | A definition cannot show its literals once the source is deleted; REQ-001 has to change |

## Decision

Accepted on 2026-12-22: the first option. `HandlerCtx` offers the entered document read-only; that is work in `fid-bus`. Until then ALN.MODEL.LIB stays without `built_in`.
