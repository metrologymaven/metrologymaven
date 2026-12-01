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
updated: 2026-12-01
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

- **REQ-AUTO.CLI.ARGS-001** When a quantity parameter is given as a decimal followed by a unit symbol, with or without a space, the parser shall pass the decimal digits exactly as typed and the unit symbol exactly as typed to the bus.
- **REQ-AUTO.CLI.ARGS-002** If a quantity parameter is given without a unit, then the parser shall fail with `usage_error` naming the parameter and its accepted units, and shall send nothing.
- **REQ-AUTO.CLI.ARGS-003** The parser shall never convert, round or reformat a numeric literal, including leading and trailing zeros and exponent notation.
- **REQ-AUTO.CLI.ARGS-004** When `--params` names a JSON document, the parser shall read it with a bounded reader (1 MiB, depth 32) and merge explicit flags over it, explicit flags winning.
- **REQ-AUTO.CLI.ARGS-005** The parser shall mark every value of a `path_like` parameter that is not a root handle as a raw path, so the gate can decide on it.

## Acceptance criteria

- **AC-1** Given the fixture command `demo.set_offset@1` with quantity parameter `offset` (length), when `fid demo set-offset --offset 12.700mm --dry-run --json` runs against the fake bus, then the bus receives `{"offset": {"value": "12.700", "unit": "mm"}}`.
- **AC-2** Given `--offset "1.2700e1 mm"`, then the bus receives value `"1.2700e1"` and unit `"mm"`.
- **AC-3** (error path) Given `--offset 12.7`, then exit code 2, message names `offset` and lists the declared units, and the fake bus receives nothing.
- **AC-4** Given `--params -` with stdin `{"offset":{"value":"3","unit":"in"},"label":"a"}` and flag `--label b`, then the bus receives label `b` and offset `3 in`.
- **AC-5** (error path) Given a 2 MiB params file, then exit code 2 with `params_too_large`.

## Design

- **Registry command(s):** none.
- **Data structures:** `ParamValue { Bool, Int(String), Decimal(String), Quantity { value: String, unit: String }, Str, Enum, Ref, Handle, RawPath(String), List(Vec<ParamValue>) }`.
- **Algorithm:** quantity grammar `^[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?\s*([^\s\d].*)$`; unit symbol kept verbatim (including `µm` and `um`); booleans `true|false`; JSON merge is shallow by parameter name.
- **Errors:** `usage_error` (with parameter name), `params_too_large`, `params_parse`.
- **Determinism:** D0.
- **Performance budget:** negligible (< 1 ms per invocation) [unverified until measured].
- **Crate:** `fid-cli`

## Test fixtures

Fixture manifest `fixtures/manifest/cli-args.json` declaring `demo.set_offset@1` with quantity, enum, list and `path_like` parameters (project-authored); fake bus from `fid-surface` tests.

## Build prompt

> In crate `fid-cli`, implement parameter parsing from the projection's `ParamSpec`s. Quantities accept `<decimal><unit>` or `<decimal> <unit>`; pass the decimal text and unit symbol to the bus exactly as typed (no parsing to f64, no reformatting). Missing unit → exit 2 `usage_error` naming the parameter and its accepted units. Support `--params <handle>` or `--params -` (bounded JSON, 1 MiB, depth 32), with explicit flags overriding. Mark non-handle values of `path_like` parameters as `RawPath` for the gate. Acceptance: the five cases in the spec, run against the fake bus. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`; never convert units in the CLI (CONSTITUTION §4: one journaled rounding in CORE).

## Open questions

- **Build attempt stopped before any code (2026-12-01; agent tool: Claude Code).** The leaf cannot be completed as written, so nothing was built and `built_in` is not set. Each point below was checked against the code on that date.
  - **AC-1 cannot pass: no dry-run invocation reaches a bus.** Its command line carries `--dry-run`. `fid_surface::project` sets `dry_run: false` for every command (the registry has no field to declare it), the tracker's `BusRequest` has no mode field, and `fid_cli::dispatch` therefore refuses every `--dry-run` with `dry_run_unsupported` and sends nothing, whatever the gate decides (pinned by `dry_run_is_never_sent_as_a_normal_invocation` in `crates/fid-cli/tests/dispatch.rs`). Forwarding the dry-run mode is `AUTO.CLI.GATE`'s, whose own AC-1 has the same dependency. Without `--dry-run`, the same line delivers `{"offset": {"unit": "mm", "value": "12.700"}}` today. Either AC-1 drops the flag (GATE AC-1 covers it), or this leaf waits for the registry's dry-run declaration, the tracker mode and GATE.
  - **AC-3 and REQ-002: no source for "the declared units".** The tree parameter (`CliParam`) carries the quantity kind and at most one unit. The units a kind accepts are in the quantity catalogue, which the manifest names by digest only and a surface crate may not link in full. Naming the kind and the one declared unit is possible now; a list needs the catalogue's units in the tree.
  - **AC-5 and Scope: a `--params` file named by a root handle cannot be opened from `fid-cli`.** Handle parsing, root lookup and the checked open are `fid_bus::policy::fs`, which a surface may not link, and `BusPort` offers no file read. The bound of REQ-004 can be tested over stdin; the handle form needs a seam.
  - **REQ-005: `path_like` is not in the tree.** `ArgParser::parse_value` receives a `CliParam`, which has no such field, and returns plain JSON, so no raw-path mark can leave the parser. Adding it is a tree format change owned by `AUTO.CLI.TREE` (with the committed tree fixtures), and how the mark reaches the gate is not stated.
  - **Scope (lists, enums, references): no element types.** The projection carries only a parameter's top-level `type`, so the parser cannot tell an array of quantities or integers from an array of strings.
  - **The Design's quantity grammar contradicts AC-3 and REQ-001.** Read as a regular expression it accepts `12.7` (value `12`, unit `.7`) and `12.7e5` (value `12.7`, unit `e5`), where AC-3 wants a refusal; it cannot express the unit `1` of a dimensionless quantity; and it admits `.5` and `1.`, which the bus refuses as `literal_syntax`. A longest-match scan of the number is needed, and the leaf should say so.
  - **REQ-003 and JSON numbers.** Integer flags and number tokens of a `--params` document travel as JSON numbers; `007`, `1e3` or `9007199254740993` would be reformatted or rounded unless the parser refuses every literal that does not survive the round trip. The leaf does not say which.
  - **Two spellings of `--params`.** Scope says `--params @root:in/params.json`, the Build prompt `--params <handle>`.

## Children

_Leaf: none._
