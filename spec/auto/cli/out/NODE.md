---
id: AUTO.CLI.OUT
title: JSON and human output with exit codes
level: 3
parent: AUTO.CLI
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
built_in: [fid-cli]
built_pr: 128
satisfies: [REQ-AUTO.CLI-002, REQ-AUTO.CLI-005]
covers: []
depends_on: [AUTO.SURF.ENV, KRN.NUM.FMT.LEN, KRN.NUM.FMT.ANG]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# AUTO.CLI.OUT: JSON and human output with exit codes

## Purpose

Renders the shared envelope for the terminal: exactly one envelope on stdout under `--json`, a readable summary otherwise, everything else on stderr, and one documented exit code per outcome so shell scripts and CI can branch without parsing text.

## Scope

**In:**
- `--json` rendering and stdout discipline
- Human-readable rendering of envelopes
- The exit-code table and its generated documentation page
- The units of lengths and angles in the readable text

**Out:**
- Progress display (`AUTO.CLI.JOB`)
- The envelope itself (`AUTO.SURF.ENV`)
- The choice of display units by a user (`I18N.UNITS.PREF`)

## Requirements

- **REQ-AUTO.CLI.OUT-001** When `--json` is given, the CLI shall write exactly one envelope as one line of RFC 8785 JSON followed by a newline to stdout, and shall write logs, progress and warnings only to stderr.
- **REQ-AUTO.CLI.OUT-002** The CLI shall map outcomes to exit codes as: 0 committed, computed or dry_run; 1 internal error; 2 usage error; 3 refused by side-effect policy; 4 command failed; 5 cancelled; 6 `not_run` timeout; 7 `no_reply` timeout; 8 request filed for a human.
- **REQ-AUTO.CLI.OUT-003** The exit-code table shall be defined once in code and the CLI reference page listing it shall be generated from that definition.
- **REQ-AUTO.CLI.OUT-004** Without `--json`, the CLI shall print the outcome, the journal entry hash when committed and the error code and message when failed.
- **REQ-AUTO.CLI.OUT-005** Without `--json`, the CLI shall show every number of a result that is known to be a length in metres, an area in square metres or an angle in radians in millimetres, square millimetres or degrees, or in the units that the user chose (`I18N.UNITS.PREF`), with the unit beside it.
- **REQ-AUTO.CLI.OUT-006** When `--json` or `--si` is given, the CLI shall write the numbers of a result as the command gave them, in SI.
- **REQ-AUTO.CLI.OUT-007** If neither the result schema, nor a unit beside the number, nor the name of its member says what a number is, then the CLI shall show it unchanged.

## Acceptance criteria

- **AC-1** Given fixture command `demo.show_thing@1` (R0) on the fake bus, when `fid demo show-thing --json` runs, then stdout is exactly one line that parses as an envelope with outcome `computed`, and exit code is 0.
- **AC-2** Given the fake bus answering `policy_refused`, then exit code is 3 and stdout under `--json` holds one envelope with outcome `failed` and code `policy_refused`.
- **AC-3** Given fake-bus scripts for each outcome in the table, then each exit code matches REQ-AUTO.CLI.OUT-002.
- **AC-4** Given a run that emits warnings and progress under `--json`, then stdout still contains exactly one line.
- **AC-5** Given `cargo xtask gen-surfaces`, then `docs/cli/exit-codes.md` is generated and equals the table in code.
- **AC-6** Given results with lengths, areas and angles that are known by their schema, by `{"unit", "value"}` and by a name that ends with `_m`, `_m2` or `_rad`, then the readable text has them in mm, mm^2 and deg, and one line of `--json` is unchanged SI.
- **AC-7** Given numbers of unknown kind, texts that somebody wrote with a unit, and keys of a map that end with `_m`, then the readable text has them unchanged.
- **AC-8** Given the `fid` program and a point set typed in mm, then the readable text of its value has the typed numbers with mm, and with `--si` metres.

## Design

- **Registry command(s):** none.
- **Data structures:** `enum ExitCode` with `#[repr(u8)]` and a `from_envelope(&Envelope) -> ExitCode` function; the table is the single source for docs.
- **Algorithm:** a single `Output` sink that holds stdout until the final envelope is ready; everything else goes to stderr.
- **Units:** one function, `units::readable(result, schema, units)`, for every command. It follows the result schema of the manifest (`x-quantity`, `x-unit`, references, the branches of a choice that the value fits). The digits come from `fmt.length@1` and `fmt.angle@1` with 15 significant digits, without zeros at the end. A list of numbers of one quantity is one text, `[0, 50, 0] mm`. In an object with `metres_per_unit`, lengths are counted in units of a frame and multiplied by it. The text decides nothing, so no limits are given to the formatter.
- **Errors:** an encoding failure becomes exit 1 with an envelope `internal_error` written to stderr.
- **Determinism:** D0 for the rendering function.
- **Performance budget:** negligible.
- **Crate:** `fid-cli`

## Test fixtures

Fake bus scripted per outcome; fixture manifest `fixtures/manifest/min-classes.json`.

## Build prompt

> In crate `fid-cli`, implement output rendering. With `--json`, write exactly one RFC 8785 envelope line to stdout and nothing else; logs, progress and warnings go to stderr. Without it, print outcome, journal entry hash (committed) or error code and message (failed). Exit codes: 0 committed/computed/dry_run, 1 internal, 2 usage, 3 policy refusal (including `raw_path_refused` and M1/S1/A0 refusals), 4 failed, 5 cancelled, 6 not_run, 7 no_reply, 8 request filed. Define the table once as an enum and generate `docs/cli/exit-codes.md` from it in the surface generation step. Acceptance: one-line stdout under `--json` even with warnings; exit codes per outcome; generated table matches. Constraints: no panic, no `unsafe`, deny `unwrap`/`expect`/`panic`/`todo`/`unimplemented`/`unreachable`.

## Open questions

- A dry run answers with the events it would commit. Their numbers are SI and have no unit beside them, because the result schema does not describe events.
- Numbers in results that a command declares only as an object, without units, stay SI in the readable text. Each such command needs its members in its result schema.
- Decided 2026-11-18 (maintainer): `cli.invoke@1` stays internal to fid-cli and is not registered.

## Children

_Leaf: none._
