---
id: D-100
title: Trial runs of a draft without a confirmed person
status: accepted
raised_by: AUTO.RUN build and the first-user review of the shipped fid
blocks: []
decide_by:
updated: 2026-12-22
---

# D-100: Trial runs of a draft without a confirmed person

**Settled by the owner's decision on D-072 (2026-12-22).** Trial runs of drafts are allowed for a person, a script and an agent, and so are release and real runs. What stays of this text: the mark of a trial in record, results and exports, the limits per run, and the names of the authors at the start. The sentences that ask for a confirmed person no longer hold.

**The proposal as it was:** **This was a proposal. The owner decides it together with D-072 (how the shipped `fid` confirms a person; recorded on another branch). Nothing in it is built, and REQ-AUTO.RUN-001 and REQ-AUTO.RUN.BIND-001 stay in force until then.**

## Question

May a script, or a person at the terminal who is not confirmed, run a draft program on files as a trial?

## Context

A trial run of a draft needs a confirmed person today (REQ-AUTO.RUN-001, REQ-AUTO.RUN.BIND-001). The shipped `fid` cannot confirm one (D-072). So a first user can record, edit and check a program, and can never run it. Yet the same user, or a script, may issue every one of its steps by hand.

## Options

| Option | For | Against |
|---|---|---|
| Keep the rule | One rule for all runs; no result of an unreviewed program exists | Record once and inspect the next part does not exist in the product until a person can be confirmed |
| **Trial on files with the caller's own rights** | The steps gain no right; the main use becomes possible | The program does unattended what a caller did step by step (see below) |
| Run drafts like released programs | Simplest | Nobody could tell a reviewed result from an unreviewed one |

## Proposal

1. **Rights.** Any principal that may run a released program may start a trial of a draft or registered one. Each step goes to the bus as that principal's own command and is judged there, as it would be alone. A step the principal may not issue ends the run; one that an agent may only request is filed as a request, and the run stops there. The trial raises no right.
2. **Limits.** Before anything is journaled, the run is refused if the program can reach a step of class M1, S1, W3, A0, X1 or D1, a `human_only` command, an operator step, a `stats.*_catalog` command, or a step with `release: true`. It reads and writes files under the approved roots only. An approved folder may be synchronised, so an export can leave the computer.
3. **Separation.** It runs on `run/<run_id>`, and the run never adopts anything into `main`. Its record, its results and every export it writes say **trial, not released**. A format with no place for the mark is refused in such a run. The statistics catalogue and later exports from the branch carry the mark too. **None of this is so today:** the catalogue reads every branch, so trial results would appear in it unmarked, and a run that a person marks as a trial now has the mark in its record only. If the mark cannot be carried everywhere, this proposal should be refused.
4. **Unchanged.** Register, release, adopt-steps, run-batch, operator playback and the deprecation override. A deprecated program gets no trial without a person.

## What speaks against it

What a program can do that its single steps cannot:

| Risk | What limits it | What remains |
|---|---|---|
| Volume and speed: a loop fills the journal or the disk | Declared iteration limits, 100 000 steps in a document, 64 nested calls; cancelling between steps | One loop may run 1 000 000 times, and there is no limit per run. **A trial needs one, for steps and for exported bytes, before this is built** |
| Hidden steps and conditions: a step runs only for some data | `program.show` lists every step and `program.check` the class of the program; rule 2 looks at every reachable step, not at the ones that ran | Nobody has to look before starting. A script can do the same today, less visibly |
| Many exports | Approved roots; no file is ever replaced | Many new files in an approved folder |
| Bad input: a hostile file reaches many commands at once | Each reader has its limits, as for a single command | The same exposure, faster |
| A program written by an agent or a stranger runs with the caller's rights | Rule 1 and rule 2; the start names the authors of all unadopted steps and of the header | The caller must read it. A warning is easily passed over |
| A trial report is taken for an inspection result | The mark in record, results and exports; the results stay on the run's branch | **The mark can be cut off or overlooked outside the product.** This is the strongest argument against |

## What the first user gains

Record an inspection once and run it on the next part's file, in the shipped `fid`, without a confirmed person. The result says that it is a trial. An inspection result still needs a released program, and so a person.

## Consequences if accepted

- REQ-AUTO.RUN-001 and REQ-AUTO.RUN.BIND-001 change, and so does `principal_rule`, which the run ledger also applies when it reads a journal.
- To build first: the mark in every export format and in the catalogue, the limits per run, and the authors at the start.
- An agent has no run branch of its own yet, so its trial is still refused when the run is set up.
