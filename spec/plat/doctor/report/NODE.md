---
id: PLAT.DOCTOR.REPORT
title: Doctor report schema, text rendering and redaction
level: 3
parent: PLAT.DOCTOR
kind: task
status: leaf
phase: P0
size: S
owners: []
claimed_by:
built_in: [fid-doctor]
built_pr: 652
satisfies: [REQ-PLAT.DOCTOR-003, REQ-PLAT.DOCTOR-008]
covers: []
depends_on: [PLAT.DOCTOR.PROBE, PLAT.DOCTOR.LOOKUP]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-11-16
---

# PLAT.DOCTOR.REPORT: Report schema, rendering and redaction

## Purpose

Defines the doctor report: a versioned JSON document holding the snapshot and the assessment, the human-readable text rendering of the same content, and the redaction pass that makes a report safe to paste into a public bug report. JSON and text are two views of one value, so they can never disagree.

## Scope

**In:**
- `DoctorReport` type and its JSON Schema (`schema_version` 1)
- Text rendering (sections: platform, hardware, GPU, verdicts, unknowns)
- Redaction of identifying strings, on by default
- Parsing a report back (for `show-report`) with bounded input

**Out** (and which node owns it instead):
- Gathering and assessing (`PLAT.DOCTOR.PROBE`, `PLAT.DOCTOR.LOOKUP`)
- The commands and flags (`PLAT.DOCTOR.CMD`)

## Requirements

- **REQ-PLAT.DOCTOR.REPORT-001** The report JSON shall carry `schema_version`, tool version, build phase, the snapshot, the assessment and the outcome, and shall validate against the published JSON Schema.
- **REQ-PLAT.DOCTOR.REPORT-002** The text rendering shall contain every item, verdict, shortfall and unknown reason present in the JSON, so that a test can check each JSON leaf value appears in the text.
- **REQ-PLAT.DOCTOR.REPORT-003** By default the redaction pass shall replace the current user name, host name, home directory and any absolute path outside the install directory with `<redacted:user>`, `<redacted:host>`, `<redacted:home>` or `<redacted:path>` in every string of the report.
- **REQ-PLAT.DOCTOR.REPORT-004** When the caller passes `include_identifying = true`, the redaction pass shall be skipped and the report shall carry `redacted: false`.
- **REQ-PLAT.DOCTOR.REPORT-005** If a report given for parsing exceeds 1 MiB, has an unsupported `schema_version` or fails schema validation, then parsing shall fail with a typed error.
- **REQ-PLAT.DOCTOR.REPORT-006** When rendering a parsed report, every string shall be rendered as data with control and escape characters replaced, per CONSTITUTION C6.

## Acceptance criteria

- **AC-1** Given the assessment from `PLAT.DOCTOR.LOOKUP` AC-1 and its snapshot, when rendered to JSON, then it validates against `platform/doctor-report.schema.json` and equals `fixtures/plat/doctor/report-win11.json` byte for byte.
- **AC-2** Given the same report, when rendered to text, then the output equals `fixtures/plat/doctor/report-win11.txt`, and every JSON leaf value appears in it.
- **AC-3** Given a snapshot whose `detail` strings contain the test's user name, host name and `C:\Users\<name>\data`, when redacted, then none of those substrings remain and the placeholders appear.
- **AC-4** Given `include_identifying = true`, when rendered, then the strings are unchanged and `redacted` is false.
- **AC-5** (error path) Given `fixtures/plat/doctor/report-schema99.json`, when parsed, then the result is `UnsupportedSchema`.
- **AC-6** Given `fixtures/plat/doctor/report-escape.json` containing ANSI escape sequences in a detail string, when rendered to text, then no escape byte (0x1B) appears in the output.

## Design

- **Registry command(s):** none; library used by `PLAT.DOCTOR.CMD`.
- **Data structures:** `DoctorReport { schema_version: 1, tool_version, phase, redacted: bool, snapshot: EnvSnapshot, assessment: Assessment }`. No timestamp in the report body so the same machine state gives the same report; the command may add one in its human header only.
- **Algorithm:** RFC 8785 canonical JSON through `fid-canon` (fixed key order); the JSON Schema `platform/doctor-report.schema.json` is written by the independent oracle `fixtures/plat/doctor/report/make_report.py` and checked against the fixtures in CI; text renderer walks the same structure; redaction gathers identifying strings from the OS at call time (user, host names, home, logon domains) and replaces them, after replacing absolute paths not under the install directory by pattern.
- **Errors:** `TooLarge`, `UnsupportedSchema`, `SchemaInvalid { pointer }`, `Parse`.
- **Determinism:** D0 for render and parse.
- **Performance budget:** trivial.
- **Crate:** `fid-doctor` (module `report`).

## Test fixtures

Golden JSON and text files under `fixtures/plat/doctor/`, derived from the PROBE and LOOKUP fixtures; licensed with the code.

## Build prompt

> In crate `fid-doctor`, add module `report`: `DoctorReport { schema_version: 1, tool_version, phase, redacted, snapshot, assessment }` serialised as RFC 8785 canonical JSON, the JSON Schema `platform/doctor-report.schema.json` (written by the oracle script `fixtures/plat/doctor/report/make_report.py`, validated against the fixtures by `check_report_schema.py`), `to_json`, `to_text` (sections Platform, Hardware, GPU, Verdicts, Unknowns; every JSON leaf value appears), redaction through `Redactor::new(&Identity::from_os()?, install_dir)` replacing user name, host names, logon domains, home directory and absolute paths outside the install directory with `<redacted:user|host|home|path>` (on by default; skipped when `include_identifying`), and `parse(bytes)` with a 1 MiB cap, schema-version check and schema validation. Text rendering escapes control characters (CONSTITUTION C6: report content is untrusted data).
>
> Acceptance tests: the six criteria above with fixtures in `fixtures/plat/doctor/`. Constraints: CONSTITUTION §8. Commit: `feat(fid-doctor): report schema, rendering and redaction`.

## Open questions

- **Built in `fid-doctor` module `report`** (all six ACs, REQ-001 to REQ-006). Tests: `crates/fid-doctor/tests/report.rs`; independent stdlib oracle `fixtures/plat/doctor/report/make_report.py` (report JSON, text view and redaction re-implemented from this node's rules; every redaction case is also hand-labelled); schema check `fixtures/plat/doctor/report/check_report_schema.py` (`jsonschema`, 2020-12). Inputs are invented (D-038); D-045 does not apply (no GD&T rule).
- **Schema (deviation from the first Design).** `platform/doctor-report.schema.json` is written by the oracle script, not generated from the Rust types (the Design and Build prompt above now say so): the crate has no serde derive (it serialises through `fid-canon`), and keeping the schema out of the implementation makes the schema check an independent cross-check. The PROBE snapshot schema is embedded verbatim as a `$defs` resource with its own `$id`, so the script's `--check` fails when that schema changes. The parser is stricter than the schema where JSON Schema cannot say it (profiles in name order, shortfalls and unknowns in field order, outcome recomputed from tier and verdicts); `invalid_cases.json` labels those cases `schema_valid: true`. Parse errors carry a JSON Pointer and a fixed message, never an input value (an unknown key points at its object).
- **Shape.** "Fixed field order" is RFC 8785 key order. The outcome is carried in `assessment.outcome` with `assessment.exit_code` (LOOKUP's shape), not repeated at the top level. `tool_version` is supplied by the caller (the CMD leaf passes its binary's version), so goldens do not change with the workspace version.
- **Text view.** Rendered by walking the same value tree as the JSON, so every leaf appears; strings are quoted with `"` and backslash escaped, and every control, bidi and other format character is written as `\u{hex}` (C6). The exact layout is in the `report::text` module docs.
- **Redaction.** `Identity::from_os()` is `Identity::from_lookup` over the process environment and the OS host-name sources: on Windows `USERNAME`, `USERPROFILE` (else `HOMEDRIVE` + `HOMEPATH`), `COMPUTERNAME`, the DNS host name from `%SystemRoot%\System32\hostname.exe`, each host joined with `USERDNSDOMAIN`, the logon domains `USERDOMAIN` and `USERDNSDOMAIN`, and the OneDrive folders `OneDrive`, `OneDriveCommercial` and `OneDriveConsumer` (a path that starts with one is always taken at least to its end, like the home directory, so `OneDrive - <employer>` cannot leak); elsewhere `USER` (else `LOGNAME`), `HOME`, `HOSTNAME`, `/proc/sys/kernel/hostname`, `/etc/hostname` and `hostname`. A user, home or host that is missing or blank, a relative home, or any of these variables set but not UTF-8 fails closed with `identity_unavailable` naming the item (`user`, `host`, `home`, `domain`); there is no fallback from the home folder name to the user. `Redactor::new(identity, install_dir)` refuses a relative or root install directory, one with `..`, and one that holds the home directory. The rules are in the `report::redact` module docs: paths (including `~/`, `\\?\` and `file:///`; a redacted path also swallows the rest of its quoted string, or, looking ahead on its line up to a token that starts a path of its own, everything through the last token that holds a separator; over-redaction is accepted, and the words of an unquoted path after its last separator, as in `C:\Data\My Scans`, are not recognised and can remain), then home, then names (host names and first labels, logon or DNS domains, user, and the home folder's last component for renamed profiles), whole word, Unicode simple case folding (with Turkish `İ` folded to `i`, fail closed). On Unix the domains are the part after the first dot of each dotted host name, including the kernel host name joined to `/proc/sys/kernel/domainname`; `hostname -f` is not used because it may query DNS (C7). Redacted: every probed free-text string, the tool version and every profile name other than `minimum` and `recommended` (the profiles are re-sorted; a collision is `redaction_collision`). Kept: closed-vocabulary values. A detail that redaction lengthens past 200 characters is cut to 199 and ends with `…`; an `arch` or profile name past its bound is refused (`redaction_overflow`). A URL's `//host/...` part is redacted as a path (over-redaction, fail closed). Not handled: Unicode normalisation (a decomposed name does not match a precomposed one).
- **A session without a name.** Where the session has neither `USER` nor `LOGNAME`, or no `HOME`, as in services and containers, those of the account record of the process are taken: `id -un` by absolute path, and the home directory that the standard library reads. An account number without a name leaves the last folder of the home directory to stand in for it; that counts only when `id -u` works and `id -un` prints just that number. When `id` is missing, fails or says anything else, the report is refused. Not told apart: an account whose name is in a directory service (LDAP) that does not answer, for which `id` prints the bare number too. Without a home it fails closed as well. Before 2026-12-22 `fid doctor` took the folder at once, so for an account such as `www-data` with the home `/var/www` its name was not redacted.
- **For PLAT.DOCTOR.CMD.** Use `report.for_sharing(&Redactor::new(&Identity::from_os()?, install_dir)?, include_identifying)`, and `DoctorReport::parse` for `show-report`.

## Children

_Leaf: none._
