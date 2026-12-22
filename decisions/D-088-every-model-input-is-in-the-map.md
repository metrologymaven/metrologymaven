---
id: D-088
title: A model binding names every input
status: accepted
raised_by: UNC.MODEL.BIND
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-088: A model binding names every input

**Status: ACCEPTED 2026-12-22, autonomous under D-052.**

## Question

`unc.bind_model@1` connects the inputs of an uncertainty model to measured values. An input that no measured value goes to keeps what the model declares. Does the caller have to say that, or is it assumed?

## Context

UNC.MODEL.BIND contradicts itself. REQ-002 refuses a binding that leaves an input unmapped. AC-1 maps one input of a model with two inputs and expects the binding to be stored.

## Options

| Option | For | Against |
|---|---|---|
| A. Every input is named; `<input>:model` keeps what the model declares | A forgotten connection is an error before anything is computed | One more map entry for each such input |
| B. An unnamed input keeps what the model declares | Short commands | A temperature that nobody connected is evaluated at its declared mean, and nothing shows it |

## Decision

**A.** REQ-002 stays as it is. An input gets its value from `value` (the characteristic that is evaluated), `<characteristic>.value` or `model`. AC-1 of UNC.MODEL.BIND names both inputs.

## Consequences

- The refusal `input_unmapped` names the input, so the entry to add is known.
- What a mapped value replaces is D-089.
