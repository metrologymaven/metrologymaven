---
id: D-119
title: A warning of its own in an operator step
status: accepted
raised_by: AUTO.RUN.PLAY.STATE build
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-119: A warning of its own in an operator step

## Question

A screen beside a running program has to set a warning, such as a safe distance before a machine moves, apart from what the operator is asked to do. The descriptor `operator-v1` (AUTO.PROG.OPER) has only the prompt. Where does the author write the warning?

## Decision

1. The descriptor gets an optional member `warning`: a text of 1 to 1,024 bytes by the same rules as `prompt`. In the order of errors it comes after `image`.
2. The name of the format stays `operator-v1`. A descriptor without a warning is unchanged, byte for byte. A build that does not know the member refuses the program as having an unknown key, so no build runs a program and leaves its warning out.
3. A screen shows it before the prompt and apart from it, as untrusted text of the author.
4. It is a text and nothing else. It is no gate, no approval and no interlock, and a step that moves a machine needs its motion gate with or without it.
5. A step that moves a machine has no warning of its own. The author puts an operator step before it, so that a person has read it before the machine moves. The plan of a run marks the moving steps (`moves`).

## Alternatives

- A warning on every step: it would be shown while the machine already moves.
- A convention in the prompt, such as a line that begins with "Warning": a screen would have to guess.
