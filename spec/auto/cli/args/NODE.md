---
id: AUTO.CLI.ARGS
title: Typed and unit-bearing parameter parsing
level: 3
parent: AUTO.CLI
kind: task
status: leaf
phase: P0
size: M
owners: []
claimed_by:
satisfies: [REQ-AUTO.CLI-007]
covers: []
depends_on: [AUTO.CLI.TREE, AUTO.SURF.ROOTS]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
built_in: [fid-cli, fid-surface]
built_pr: 853
updated: 2026-12-23
---

# AUTO.CLI.ARGS: Typed and unit-bearing parameter parsing

## Purpose

Turns command-line tokens into the typed parameter object the bus expects, using the parameter specs in the projection. Quantities are passed as authored: the decimal string and the unit symbol go to the bus unchanged, and the single journaled rounding to SI happens in CORE (REQ-CORE.BUS-014).

## Scope

**In:**
- Parsing of booleans, integers, decimals, strings, enums, element references, handles, lists and quantities
- Quantity syntax `12.700 mm`, `12.700mm`, `--tol 0.05mm`
- Parameters from a JSON file (`--params @root:in/params.json` or `--params -` for stdin)
- Syntax errors as `usage_error` with the parameter name

**Out:**
- Unit validity against the quantity kind and conversion (`CORE.BUS`)
- Raw-path gating (`AUTO.SURF.ROOTS`; ARGS only marks which values are raw paths)

## Requirements

- **REQ-AUTO.CLI.ARGS-001** When a quantity parameter is given as a decimal followed by a unit symbol, with or without a space, the parser shall pass the decimal digits exactly as typed and the unit symbol exactly as typed to the bus. The sign for micro, which the bus does not know, is passed as `u`, and an area in cm2, mm2, um2, in2 or ft2 as the exact decimal of its square metres, the only unit of an area that the bus has.
- **REQ-AUTO.CLI.ARGS-002** If a quantity parameter of another kind than `dimensionless` is given without a unit, and REQ-008 does not cover it, then the parser shall fail with `usage_error` naming the parameter, its accepted units and, for a length, an area or an angle, what to type (`Say the unit: 0.1mm or 0.1in`), and shall send nothing.
- **REQ-AUTO.CLI.ARGS-003** The parser shall never convert, round or reformat the decimal of a quantity, including leading and trailing zeros and exponent notation.
- **REQ-AUTO.CLI.ARGS-004** When `--params` names a JSON document, the parser shall read it with a bounded reader (1 MiB, depth 32) and merge explicit flags over it, explicit flags winning.
- **REQ-AUTO.CLI.ARGS-005** The parser shall mark every value of a `path_like` parameter that is not a root handle as a raw path, so the gate can decide on it.
- **REQ-AUTO.CLI.ARGS-006** If a number without a unit, on the command line or in a JSON value, cannot be passed as a JSON number without a change of its value, then the parser shall refuse it with `usage_error`.
- **REQ-AUTO.CLI.ARGS-007** When a quantity parameter of kind `dimensionless` is given without a unit, the parser shall pass the decimal digits exactly as typed with the unit `1`.
- **REQ-AUTO.CLI.ARGS-008** When a length, an area or an angle of zero is given without a unit, the parser shall pass the decimal digits exactly as typed with the SI unit of the kind.
- **REQ-AUTO.CLI.ARGS-009** The parser shall take the unit of a number neither from SI nor from a setting of the user.
- **REQ-AUTO.CLI.ARGS-010** Where a parameter takes a length, an area or an angle as a text or with its unit in another parameter, the parser shall apply REQ-002, REQ-008 and REQ-009 to it as well.
- **REQ-AUTO.CLI.ARGS-011** The parser shall take a list of numbers as one text with commas between the values, such as `--at 30mm,20mm,20mm`, and as the flag once for each value, with the unit rules for each value; if it cannot read a value, then it shall say how a list is written.
- **REQ-AUTO.CLI.ARGS-012** A length, an area or an angle in JSON that is typed as a flag shall have its unit, as a text such as `"1mm"` or beside the value, unless it is zero; where the command has no place for it, the parser shall refuse the parameter and name `--params`. In a file, for `--params` or for a parameter, such numbers are in the units of the schema.
- **REQ-AUTO.CLI.ARGS-013** When a change to one step of a program is typed as JSON, the parser shall ask the program for the command of that step before it sends the change, and shall treat the arguments in it as flags of that command. For a command that this version does not know, typed in a step or in a patch, it shall refuse a number without a unit and name `--params`. An expression that is one text counts as that text, and an argument of a call counts by its name in whatever command it means a length, an area or an angle. What an expression computes is for the program checker and the run.
- **REQ-AUTO.CLI.ARGS-014** When the parameters of a program are typed as JSON for a run, the parser shall ask the program for its steps, and shall treat a value that is an argument of a step as a flag of that command.
- **REQ-AUTO.CLI.ARGS-015** When a document, a program or the arguments of an assistant have a length, an area or an angle without a unit, the answer shall say what the number was read as, in SI and in the units of the reader; for a program this shall be said when it is imported and when it is checked, and not at each run.

## Acceptance criteria

- **AC-1** Given the fixture command `demo.set_offset@1` with quantity parameter `offset` (length), when `fid demo set-offset --offset 12.700mm --dry-run --json` runs against the fake bus, then the bus receives `{"offset": {"value": "12.700", "unit": "mm"}}`.
- **AC-2** Given `--offset "1.2700e1 mm"`, then the bus receives value `"1.2700e1"` and unit `"mm"`.
- **AC-3** (error path) Given `--offset 12.7`, then exit code 2, message names `offset`, lists the declared units and says `Say the unit: 12.7mm or 12.7in`, and the fake bus receives nothing.
- **AC-4** Given `--params -` with stdin `{"offset":{"value":"3","unit":"in"},"label":"a"}` and flag `--label b`, then the bus receives label `b` and offset `3 in`.
- **AC-5** (error path) Given a 2 MiB params file, then exit code 2 with `params_too_large`.
- **AC-6** (error path) Given an integer parameter `count` and `--count 9007199254740993` (2^53 + 1), then exit code 2, the message names `count`, and the fake bus receives nothing.
- **AC-7** Given a parameter of kind `dimensionless` and the text `0.50`, then the bus receives value `"0.50"` and unit `"1"`.
- **AC-8** Given each parameter for a length, an area or an angle of every command of the program, then `0.1` alone is refused with what to type, and `0` alone is not refused for its unit; and each other parameter whose name means such a quantity is on the list of those written as a text, or on a list with the reason why it is none.
- **AC-9** Given each parameter of the program that is a list of numbers, then the form with commas gives the same parameters as the flag once for each value, and a value without its unit is refused in both.
- **AC-10** (error path) Given `--pairs` with a point at 1, then the refusal says `"1mm"` or `"1in"` and that a file has metres; with `"1mm"` the bus receives the value 1 and the unit mm; `--point 0,0,5` of a clip is refused, and `0,0,5mm` is not.
- **AC-11** Given a program with a step of `mesh.remove_noise@1`, when `program edit-update-step` is typed with a patch whose `min_area` is `"2"`, then it is refused with what to type and nothing is run; with `"2mm2"` the step holds the area in square metres; and a patch that itself names another command is read by that one.
- **AC-12** Given `geo query-selection` with a box in `"10mm"` and an angle in `"5deg"`, then the bus receives each as its text and its unit, and a number alone is refused.
- **AC-13** Given a program whose parameter `area` is the `min_area` of `mesh.remove_noise@1`, also through a variable or a subroutine, when a run is typed with `{"area":"2"}`, then it is refused with what to type and nothing is run; with `"2mm2"` the step gets the square metres, and `"5mm"` for a length gets there as a quantity.
- **AC-14** Given `--params` with `{"x":5}` for a length, then the terminal says that it was read as 5 m, which is 5000 mm, and `x` typed with its unit has no such line; a program file with `min_area` `"2"` has it when it is imported and when it is checked; and an assistant that gives a point at 5 reads it with the answer.

## Design

- **Registry command(s):** none.
- **Data structures:** `Args { stdin, handles }` implements `dispatch::ArgParser` and returns `CValue`s; a quantity is `{"unit", "value"}`, both texts. `raw_paths(major, params) -> Vec<RawPath { param, value }>` marks the raw paths in the assembled document, from flags and from `--params` alike. `HandleReader` opens a root handle; the target supplies it.
- **What a text means** follows from the declaration, never from the look of the text. The projection says which JSON types each parameter accepts (`ParamSpec.accepts`, from `type`, `enum`, `const`, `anyOf`, `oneOf`, `allOf` and a local `$ref`) and what an array holds (`ParamSpec.items`); `cli-tree.json` carries both (`cli-tree-v3`).

| Declared (`null` aside) | Text |
|---|---|
| `x-quantity` | a decimal with a unit; for kind `dimensionless` the unit `1` may be left out, and for a length, an area or an angle the unit of zero |
| text only, enums and references included | taken as it is |
| boolean only | `true` or `false` |
| integer or number only | a decimal without a unit |
| array only | one element per occurrence, read by the declaration of the elements |
| `string` or `array` | the text itself, as for `string`; JSON when it begins with `[` or `"` |
| anything else | JSON, so a text needs its quotes: `"mm"` |

- **Algorithm:** a quantity is `^[+-]?\d+(\.\d+)?([eE][+-]?\d+)?`, the number grammar of the bus (`CORE.BUS.UNIT`), so `.5mm` and `5.mm` are refused; it is read greedily, without going back; then optional spaces, then the unit. A unit is one word of visible characters and does not go on with the number: one that starts with a digit of any script, `.`, `,`, `+` or `-` is refused, so `12,7mm` is not 12 of the unit `,7mm`; `1`, the unit of a pure number, is accepted after a space (`0.5 1`); unit symbol kept verbatim (including `µm` and `um`); booleans `true|false`; JSON merge is shallow by parameter name.
- **Errors:** `usage_error` (with parameter name), `params_too_large`, `params_parse`.
- **Determinism:** D0.
- **Performance budget:** negligible (< 1 ms per invocation) [unverified until measured].
- **Accepted units in messages:** a table in `fid-cli`, because it may not link the unit catalogue (REQ-CORE.BUS.LINT-004). A test compares it with the catalogue. For a kind that the catalogue lacks, the message names the declared `x-unit`.
- **Crate:** `fid-cli` (module `args`); `fid-surface` (module `value_types`) for the accepted types

## Test fixtures

Fixture manifest `fixtures/manifest/cli-args.json` declaring `demo.set_offset@1` with quantity, enum, list and `path_like` parameters (project-authored); fake bus from `fid-surface` tests.

## Build prompt

> In crate `fid-cli`, implement parameter parsing from the projection's `ParamSpec`s. Quantities accept `<decimal><unit>` or `<decimal> <unit>`; pass the decimal text and unit symbol to the bus exactly as typed (no parsing to f64, no reformatting). Missing unit (except for kind `dimensionless`, whose unit is `1`) → exit 2 `usage_error` naming the parameter and its accepted units. Support `--params <handle>` or `--params -` (bounded JSON, 1 MiB, depth 32), with explicit flags overriding. Mark non-handle values of `path_like` parameters as `RawPath` for the gate. Acceptance: the cases in the spec, run against the fake bus. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; never convert units in the CLI (CONSTITUTION §4: one journaled rounding in CORE).

## Open questions

- **Numbers without a unit (decided with the code):** REQ-003 spoke of every numeric literal. On the bus a number without a unit is a JSON number, which has no trailing zeros, so `1.50` arrives as 1.5. REQ-003 now covers quantities, where the digits carry meaning, and REQ-006 refuses any other number whose value would change. Spec and code change in one PR under the maintainer's waiver of AGENTS rule 1.
- **`--params` reads standard input or a root handle only.** A raw path is refused for every principal. Nothing implements `HandleReader` yet; that belongs to `AUTO.CLI.TARGET`.
- **No guessed unit (REQ-008 and REQ-009, decided 2026-12-22):** the scan commands took a number alone as metres or radians, so `--spacing 0.1` meant 100 mm. A setting for inches must not change what a script means either. So a unit is always typed. JSON, as in `--params`, stays in the units of its schema.
- **A run that succeeds with typed parameters (AC-13) is not tested end to end:** at the command line only a released program runs without a person who confirms it. The refusals are tested with the real program, and what is sent in a test of `fid-cli`.
- **Quantities as text (REQ-010):** the schema of these parameters does not say what they are, so `fid-cli` has a list of them (`written::WRITTEN`). `mesh.remove_noise@1` takes an area as the bare number of square metres; the parser asks for a unit of area and sends the number of square metres. The steps of a program that are typed as JSON go through the same lists: a step by its command and with its own `unit`, a change of a step by the command that the program has for it. JSON typed for a list of points or pairs is JSON, in metres.
- **What a note advises (REQ-015):** the form that the parameter takes: the unit in the text for areas and the planes of a section, `{"value", "unit"}` for a number, `length_unit` beside a matrix, and for `view.set_clip` that it takes metres only. A command that refuses a text without a unit has no note, since the number was not read as anything, and an assistant whose call failed gets the refusal alone. Without a note are the steps of a program that come in a document (`program.check` says it) and the values of `binding` in a document, which only the program can explain. Nor have the turntable `axis` of a capture and the numbers in the `spec` of `view.set_colormap`, whose descriptions say metres.
- **An expression over a quantity:** a parameter that the program multiplies, as in `p * 2`, and that is typed as the text `5mm`, reaches the step as a text; whether an expression can calculate with quantities is for the expressions to decide.
- **Pure numbers (REQ-007, added later):** `--plane-normal "0 1"` was the only way to type a component of a direction. The kind `dimensionless` has one unit in the catalogue, so a number without a unit can mean nothing else. A test fails when the catalogue gives that kind a second unit, or the unit `1` to another kind. The unit still goes to the bus, so the journal holds the same as before. Where a manifest declares another unit for the kind, the number needs its unit. Spec and code change in one PR under the maintainer's waiver of AGENTS rule 1 (2026-12-15).

## Children

_Leaf: none._
