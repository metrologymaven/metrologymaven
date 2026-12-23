---
id: UNC.UEC.BUDGET
title: Uncertainty budget of a result as a table
level: 3
parent: UNC.UEC
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
satisfies: [REQ-UNC.UEC-010]
covers: []
depends_on: [UNC.UEC.STMT, UNC.PROP.SELECT, UNC.PROP.RANK]
side_effect: R1
determinism: D0
cli: [fid unc show-budget]
mcp: [unc_show_budget]
journal: []
updated: 2026-12-22
interpretation: provisional
---

# UNC.UEC.BUDGET: Uncertainty budget of a result as a table

## Purpose

`unc.show_budget@1` answers "where does this uncertainty come from". For a result with a bound Uncertainty Model it lists every input with its value, standard uncertainty, distribution, sensitivity, contribution and share, and below them the combined standard uncertainty, k and U. A person reads it as a table in the terminal, a spreadsheet takes it as CSV, and a report or a window takes the rows.

## Scope

**In:** results of a characteristic with a bound model; the numbers of linear propagation, where `unc.propagate_auto@1` would use it; what is in force beside them.

**Out:** choosing the method (`UNC.PROP.SELECT`, asked here); attaching (`unc.propagate_commit@1`); the budget of a declared uncertainty, which has no inputs; the layout in a report (`RPT`); approximate shares after a Monte Carlo run (`UNC.PROP.RANK` has them, no command shows them yet).

## Requirements

- **REQ-UNC.UEC.BUDGET-001** When the command gets a result with a bound model for which linear propagation is good enough, the system shall return one row for each input with its value, unit, standard uncertainty, distribution, sensitivity, contribution and share, and the combined standard uncertainty, k and U.
- **REQ-UNC.UEC.BUDGET-002** If the rule of `UNC.PROP.SELECT` does not choose linear propagation, then the answer shall have no sensitivity, contribution, share, combined standard uncertainty or U, and shall say why.
- **REQ-UNC.UEC.BUDGET-003** The rows shall be ordered by the size of their share, or by contribution where there are no shares, the largest first, and by the ID of the input where two are equal or there is none.
- **REQ-UNC.UEC.BUDGET-004** If inputs are correlated, then the answer shall name them and say that their shares include what they add or cancel together and can be negative.
- **REQ-UNC.UEC.BUDGET-005** The answer shall show the uncertainty that is in force for the result with who stated it and that it was an agent or a script if so, whether it is the one of this budget, the largest of all others there were, one that was passed over, and the warning of D-118 rule 1, in every form.
- **REQ-UNC.UEC.BUDGET-006** The answer shall carry what is doubtful about the numbers, what holds back a release and the notice of an unreleased version, also in the table and in the CSV.
- **REQ-UNC.UEC.BUDGET-007** When asked for CSV, the system shall give one line for each input with full numbers in SI units, quoted by RFC 4180, in which no text can be taken for a formula by a spreadsheet, also not after a character that another spreadsheet takes for the end of a field; and with a semicolon between the fields and a decimal comma when asked for that.
- **REQ-UNC.UEC.BUDGET-008** The command shall store nothing.

## Acceptance criteria

- **AC-1** Given the budget `diameter` of `fixtures/unc/model/contrib/linear_cases.json` bound to a result, then the rows are indication, probe, form and temperature by contribution, each share is (c u)^2 / u_c^2 within 1e-12, the shares add up to 1, and u_c, k and U equal those of `unc.propagate_auto@1` to the last bit.
- **AC-2** Given a model with one large rectangular input, then the answer has the inputs with their uncertainties and distributions, none of the numbers of REQ-002, and the reason `not_normal`; after its Monte Carlo statement was attached, the answer shows that one as in force.
- **AC-3** Given two correlated inputs that partly cancel, then one share is negative, the shares add up to 1, and both inputs are named as correlated.
- **AC-4** Given a budget that was attached, then `in_force_is_this` is true; given a declared uncertainty or a later change of the value instead, it is false.
- **AC-5** Given an unreleased version or a model that is not at the measured value, then the table and the CSV say so as well as the answer.
- **AC-6** Given IDs with a comma, a quotation mark or a leading equals sign, then a CSV reader gets back the ID, with an apostrophe before the equals sign, also where the sign stands after a semicolon.
- **AC-7** (error path) Given a result without a model, then `model_missing` with the command that connects one; given an unknown format, then `bad_params`. The journal has no new entry after any call.
- **AC-8** Given the human output of `fid unc show-budget`, then the table stands on lines of its own below the result; given `--format csv`, then there is nothing but the CSV.

## Design

- **Registry command(s):** `unc.show_budget@1` (R1, since it calculates). Parameters: `result` as in `unc.propagate_auto@1`, `format` (`table`, the default, `csv`, or `csv-semicolon`).
- **Result:** `result`, `characteristic`, `notice`, `value`, `y`, `unit`, `u_c`, `k`, `U`, `nu_eff`, `why`, `no_shares` (a sentence), `inputs`, `correlated`, `marks`, `advice`, `held_back_by`, `in_force`, `replaced`, `calculated_not_used`, `declared_not_used`, `warnings`, `in_force_is_this`, `model`, `model_digest`, `binding`, `printout` (lines), `printout_only`, `interpretation`.
- **Rows:** `input`, `estimate`, `unit`, `u`, `distribution` (`normal`, `rectangular`, `triangular`, `arcsine`, `t`, `trapezoidal`), `dof` for `t`, `source`, `characteristic` if the value was measured, `sensitivity`, `contribution`, `share`.
- **Calculation:** the choice of `UNC.PROP.SELECT` without its trials; contributions and shares from `UNC.PROP.RANK`. No Monte Carlo run is made: the answer names `unc.propagate_auto@1` for that.
- **`in_force_is_this`:** the attached statement counts, is one of linear propagation, and has the model, the binding and the standard uncertainty of this budget.
- **Table:** lengths in mm and uncertainties in um, three significant digits, shares in percent with one decimal; the answer has the full numbers. The unit stands in the head of a column or beside the number.
- **CSV:** header, one line for each input, then one line for each of `u_c`, `k`, `U`, and for each mark, reason and notice. Decimal point, comma between the fields; `csv-semicolon` has a decimal comma and semicolons, because a spreadsheet in a language with a decimal comma reads the other one as text.
- **One source:** `InForce::shown` in `fid-unc` gives the uncertainty in force together with its author, the others and the warnings. This command and `unc.explain_result@1` take it from there, and so can every report and export.
- **Terminal:** `fid` prints the lines of `printout` below the result, for any command that has it. If the result says `printout_only`, as for CSV, it prints them alone: `fid unc show-budget --result C01 --format csv > budget.csv`.
- **Limits:** no shares for more than 1000 inputs, and the answer says so.
- **Crate:** `fid-unc`, module `propagate::budget`; the lines in `fid-cli`.

## Test fixtures

`fixtures/unc/model/contrib/linear_cases.json`; everything else is made in the tests.

## Build prompt

> In crate `fid-unc`, implement `unc.show_budget@1` as on this page over the functions of `propagate::select`, `propagate::lpu` and `fid_kunc::prop::rank`, and let `fid-cli` print `printout`. Tests AC-1 to AC-8, on a real project where one is needed. No panics, no `unwrap`.

## Open questions

- A budget after a Monte Carlo run could show the squared correlation of each input with the output, which is not a share of the variance for a curved model.
- A spreadsheet that expects a decimal comma reads the numbers as text.

## Children

_Leaf: none._
