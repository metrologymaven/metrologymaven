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
- **REQ-AUTO.CLI.OUT-008** Without `--json`, when standard output is a terminal, the CLI shall show a result as lines of "what: value" and each list of objects as a table, by one rule for all commands; when it is a pipe or a file, the CLI shall write the text of REQ-004 with the result as one line of JSON.
- **REQ-AUTO.CLI.OUT-009** A table shall have the names of the entries first and shall leave out IDs and digests, unless `--show-ids` is given; entries without a name, or with a name that looks like that of another entry, shall have the ID that tells them apart. If a table leaves out an ID or a digest, the CLI shall say how to see it. Wherever an ID or a digest is shown, it shall be whole.
- **REQ-AUTO.CLI.OUT-010** If a table is wider than the terminal, then the CLI shall say once below it what is the same for all entries, and if it is still too wide, show each entry as a block of lines. What does not fit in a cell shall be shown below the table under the names of its entries, never only counted.
- **REQ-AUTO.CLI.OUT-011** When a command has made something at a terminal, the last line shall be a command that shows that thing or makes something with it, if there is one that runs without a person who confirms it, as it is typed in `sh` and PowerShell, with the `--project` that was typed. No command shall be proposed for an ID that was given in the call, or after a command that takes something away.
- **REQ-AUTO.CLI.OUT-012** A refusal of a path or of a folder that is not approved shall name the approved folders by their handles, and a refusal of a command that a person has to confirm shall say how to confirm it, or that this program cannot ask a person yet.
- **REQ-AUTO.CLI.OUT-013** No text of a result shall make a line, a column, a control sequence or a sign that does not show at a terminal: a text of several lines, or one that is longer than the line, shall have a mark before each line; a text with other blanks than single ones shall stand in quotation marks, and so shall one with a comma or a colon between others in a line. A text that looks like a number in bits shall be shown with its number beside it, not in its place. No number shall be broken at the end of a line.
- **REQ-AUTO.CLI.OUT-014** If the call was a dry run, by the flag or by a parameter of the command, then the CLI shall say that nothing was written, or that only the call itself is in the journal if an entry was made, and shall not say that it is done; if the dry run does not know what it would write, the CLI shall say that. If the command ran something that failed or was cancelled, then the first line shall say that, with the reason and the warnings on lines of their own.
- **REQ-AUTO.CLI.OUT-015** When an answer at a terminal has a number other than zero that has no unit and that its schema does not call a count or a pure number, the CLI shall say that such numbers are as stored, in SI unless the help of the command says otherwise; whole numbers are no exception. A length in a frame that has units of its own shall be shown as a length of the part or, if the scale of the frame is not known, be said to be in units of that frame, and never as metres. With `--si` each length, area and angle that a schema or a name declares shall have its SI unit beside it at a terminal.
- **REQ-AUTO.CLI.OUT-016** When a list goes on in another page, the CLI shall say so at a terminal, with the flags that get it.
- **REQ-AUTO.CLI.OUT-017** The CLI shall leave nothing out of a result at a terminal without a word: a value that is null shall be shown as `-`, and what is too deep to show shall be named.
- **REQ-AUTO.CLI.OUT-018** For the computed result of `journal.replay_exact@1` and `journal.replay_verify@1`, the CLI shall exit 0 only if the aggregate is `IDENTICAL` and neither the trusted head nor the signature was found wrong; 9 if the replay found a difference, another head than the trusted one or an invalid signature; 5 if it was cancelled; and 10 if anything was not checked.

## Acceptance criteria

- **AC-1** Given fixture command `demo.show_thing@1` (R0) on the fake bus, when `fid demo show-thing --json` runs, then stdout is exactly one line that parses as an envelope with outcome `computed`, and exit code is 0.
- **AC-2** Given the fake bus answering `policy_refused`, then exit code is 3 and stdout under `--json` holds one envelope with outcome `failed` and code `policy_refused`.
- **AC-3** Given fake-bus scripts for each outcome in the table, then each exit code matches REQ-AUTO.CLI.OUT-002.
- **AC-4** Given a run that emits warnings and progress under `--json`, then stdout still contains exactly one line.
- **AC-5** Given `cargo xtask gen-surfaces`, then `docs/cli/exit-codes.md` is generated and equals the table in code.
- **AC-6** Given results with lengths, areas and angles that are known by their schema, by `{"unit", "value"}` and by a name that ends with `_m`, `_m2` or `_rad`, then the readable text has them in mm, mm^2 and deg, and one line of `--json` is unchanged SI.
- **AC-7** Given numbers of unknown kind, texts that somebody wrote with a unit and of which the schema does not say that they are quantities, and keys of a map that end with `_m`, then the readable text has them unchanged.
- **AC-8** Given the `fid` program and a point set typed in mm, then the readable text of its value has the typed numbers with mm, and with `--si` metres.
- **AC-9** Given a list of two named elements, when it is shown at a terminal, then it is a table with the names first, lengths in mm and no ID, and the last line names `--show-ids`; with `--show-ids` the IDs are whole.
- **AC-22** Given a user of inches and a measured distance with a nominal and a deviation typed in mm, then the readable text has the value, the nominal and the deviations in inches, each typed text of another unit in brackets behind its number; with `--json` the texts are as they were typed.
- **AC-10** Given the same list at a narrow terminal, then the column with one value for all is said once below, and at a narrower one each element is a block.
- **AC-11** Given the `fid` program at a terminal, when a part is created, then its ID is whole and the last line is `fid project create-revision --part <that ID> --label <label>`; when a revision is created, the part is not proposed again; in a pipe the result is one line of JSON.
- **AC-12** (error path) Given a name with a line break, an escape sequence, a mark that turns the text, one that does not show, or a row of blanks, then none of them reaches the terminal as such; given a text of three lines, each has the mark.
- **AC-13** (error path) Given a raw path in a call that no person has confirmed, or a folder that is not approved, then the refusal names the approved folders as `root:` handles; given `--confirm-human` where nobody can be asked, then the refusal says that.
- **AC-14** (error path) Given a dry run by a parameter whose result does not say so, then the first line is "Dry run: nothing was written."; given one with an entry in the journal, the first line says that; given a dry run without events, the next line says that the command does not say what it would write.
- **AC-15** Given a radius of 0.0127 or a distance of 2 without a unit, then a line says that such a length is in metres as stored; given bits, both the bits and the number are shown; given counts, pure numbers and lengths in mm only, there is no such line. Given an alignment that moves by 2000 mm, then `T: [2000, 0, 0] mm`. Given a dry run of a point set, then its points are in mm. Given a point in a frame of 25.4 mm per unit, then its length on the part is shown, with `--si` in m.
- **AC-16** Given a list with the token of a next page, or with the next place and its state, then a line has the flags and values that get it, and no line proposes them as the next command.
- **AC-17** Given `fid settings list-values` at a terminal, then the approved folders are listed below the table under `bus.fs_roots`.
- **AC-18** (error path) Given a name of 80 signs that ends in "Next: fid project close-project" at 80 columns, then no line begins with "Next".
- **AC-19** Given a list of 50,000 entries, then it is shown in a time that grows with its length.
- **AC-20** (error path) Given a program that ran and failed, then the first line is not "Done.", and its reason and its warnings are shown.
- **AC-21** Given a list of numbers that is longer than a line, then each number stands whole in one line.
- **AC-23** Given replay reports with each aggregate, trusted head and signature, then the exit codes match REQ-AUTO.CLI.OUT-018, and a report without an aggregate is 10.

## Design

- **Registry command(s):** none.
- **Data structures:** `enum ExitCode` with `#[repr(u8)]` and a `from_envelope(&Envelope) -> ExitCode` function; the table is the single source for docs.
- **Algorithm:** a single `Output` sink that holds stdout until the final envelope is ready; everything else goes to stderr.
- **Units:** one function, `units::readable(result, schema, units)`, for every command. It follows the result schema of the manifest (`x-quantity`, `x-unit`, references, the branches of a choice that the value fits). The digits come from `fmt.length@1` and `fmt.angle@1` with 15 significant digits, without zeros at the end. A list of numbers of one quantity is one text, `[0, 50, 0] mm`. In an object with `metres_per_unit`, lengths are counted in units of a frame and multiplied by it. The text decides nothing, so no limits are given to the formatter.
- **People at a terminal:** one function, `show::answer`, which knows no command. The next command follows from the manifest: a command that needs a parameter of the name that the ID has in the result; one that gives the value of the element first, then one that shows the thing by its name, then one that makes something with it, then the one that needs least.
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
