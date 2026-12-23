---
id: PLAT.DEPLOY.MCONF
title: Managed machine-wide policy configuration layer
level: 3
parent: PLAT.DEPLOY
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-store, fid-compose]
satisfies: [REQ-PLAT.DEPLOY-006]
covers: []
depends_on: [CORE.STO]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# PLAT.DEPLOY.MCONF: Managed policy configuration

## Purpose

Lets an administrator lock settings for everybody on a computer, for example telemetry off or fixed folders, in the settings file of the computer, which users cannot change. This leaf provides the table `locked` of that file, its checks, its precedence and the refusal to run without it. [D-112](../../../../decisions/D-112-one-file-of-the-administrator.md) decides that it is one file and not a second one; [D-101](../../../../decisions/D-101-owner-check-of-the-windows-machine-settings.md) decides where it is and who may write it.

## Scope

**In:**
- The table `locked` of the machine settings file (format `fid-settings/2`), its bounded parsing and its checks against the declared settings
- The precedence rule: managed > project > user > machine > default, for every locked key
- The refusal to run when the file is there and is not used, and the commands that still run then

**Out** (and which node owns it instead):
- Settings storage, schemas, the owner check of the file and the `settings.*` commands (`CORE.STO.SET`)
- Installing the file (administrators, or `PLAT.DEPLOY.SILENT` documents how)
- OS-native policy channels such as Windows Group Policy templates and macOS configuration profiles (future sibling; see Open questions)

## Requirements

- **REQ-PLAT.DEPLOY.MCONF-001** The loader shall read what is locked from the table `locked` of the machine settings file, and from no other place.
- **REQ-PLAT.DEPLOY.MCONF-002** When the file locks a key, the effective value of that key shall be the locked value regardless of project, user, machine or default values, and no command shall change it.
- **REQ-PLAT.DEPLOY.MCONF-003** When no machine settings file exists, the layer shall lock nothing and impose no error.
- **REQ-PLAT.DEPLOY.MCONF-004** If the file cannot be parsed, exceeds 1 MiB, has a format or member this version does not know, names an unknown key in `locked`, gives a locked setting or an administrator's setting a wrong value, or has a key in both tables, then every command but those of REQ-007 shall be refused with a message that names the file and the mistake.
- **REQ-PLAT.DEPLOY.MCONF-005** If somebody who is no administrator can change the file or a folder on the way to it, or one of them is a link, then the file shall not be used and every command but those of REQ-007 shall be refused with that reason.
- **REQ-PLAT.DEPLOY.MCONF-006** `settings.list_values@1` shall show for each locked key its value, the source `managed`, and to anyone but an agent the path and SHA-256 of the file.
- **REQ-PLAT.DEPLOY.MCONF-007** While REQ-004 or REQ-005 refuses commands, the help, the version, `fid doctor`, `fid canon`, `fid ctrl`, `fid kernel-call`, `settings.list_values@1` and `settings.show_privacy@1` shall still run, and each row of the listing shall say why the file is not used, because each setting can be locked in it.
- **REQ-PLAT.DEPLOY.MCONF-008** If a file `policy.toml` is in the folder of the machine settings, then the settings shall not be used, and the refusal shall say that the rules belong in `locked` of `settings.json` and that `policy.toml` has to be removed.
- **REQ-PLAT.DEPLOY.MCONF-009** When the folder `fiducial` does not exist and nobody but the owner of the system folder can write there, the layer shall lock nothing, if that owner is the administrator or is unknown in this container; if the folder or the file exists and its owner is unknown, then the refusal shall say so.
- **REQ-PLAT.DEPLOY.MCONF-010** The refusal of a file or folder with a wrong owner or wrong permissions shall name the commands that correct them, on systems that have such commands.

## Acceptance criteria

- **AC-1** Given a user value 50 for `report.grid_pitch` and a file that locks it to 25, when the settings are listed, then the value is 25 from `managed`, and setting or resetting it is refused.
- **AC-2** Given no file, or no folder `fiducial`, when a command runs, then nothing is locked and it runs.
- **AC-3** (error path) Given a file that locks `report.grid_pich`, when a command runs, then it is refused with a message that names the file and that key.
- **AC-4** (error path) Given a file that locks `report.grid_pitch` to a text, or telemetry consent to on, when a command runs, then it is refused with a message that names the key.
- **AC-5** (bounds) Given a file larger than 1 MiB or nested 9,999 deep, when a command runs, then it is refused and nothing panics.
- **AC-6** Given a file, or a folder on the way to it, that others can change, or a link in its place, when a command runs, then it is refused with that reason, and the settings can still be listed.
- **AC-7** Given AC-1's file, when the settings are listed, then the row names the SHA-256 of the bytes of the file.
- **AC-8** Given a file of a format that this version does not know, or of format 1 with a table `locked`, when a command runs, then it is refused with a message that says so.
- **AC-9** (error path) Given `policy.toml` beside a good `settings.json`, or alone in the folder, when a command runs, then it is refused with a message that names both files.
- **AC-10** Given a container that does not know the owner of `/etc`, when a command runs without the folder `fiducial`, then it runs; with the folder it is refused, and the message says that the container does not show the owner.
- **AC-11** Given each kind of file that is not used, when an agent calls each command of the program, then no answer has the reason, or a path other than the fixed one.

## Design

- **Registry command(s):** none; what is locked shows in `settings.list_values@1` (R0) of `CORE.STO.SET`.
- **File format:** JSON: `{"format": "fid-settings/2", "description"?: string, "values": {key: value}, "locked": {key: value}}`. A file of `fid-settings/1` has `values` only.
- **Data structures:** `settings::machine::content` in `fid-store`: the two tables and the SHA-256 of the bytes. `FileStore::machine` gives a store with the locks in it, so every reader of a machine setting gets them; `FileStore::check_rules` checks them against the declared settings; `FileStore::refused` is a store with a reason and no values.
- **Algorithm:** read the bytes through the owner check; parse; refuse unknown members, a key in both tables and names that are no keys; validate all of `locked` and the administrator's settings in `values`; the host then refuses every command but the listed ones if there was a refusal.
- **Errors:** each refusal of `MachineSettingsRefused`, as a text with the file, the mistake and what an administrator has to do.
- **Determinism:** D0.
- **Performance budget:** load < 10 ms [unverified].
- **Crate:** `fid-store` (reading), `fid-compose` (checks against the settings of the program, refusal).

## Test fixtures

Texts in the tests; no files. `crates/fid-compose/tests/settings_program.rs` runs the real `fid`, each time with an `/etc` of its own (Linux).

## Build prompt

> In crate `fid-store`, module `settings::machine`, read the table `locked` of the machine settings file (format `fid-settings/2`; format 1 has none) from the bytes that the owner check of D-101 gave. Refuse an unknown format or member, a key in both tables, a locked name that is no setting, and a wrong value in `locked` or of an administrator's setting, each with the file and the mistake. Give the locks to every reader of the machine settings, before project, user, machine and default. In `fid-compose`, refuse every command while the file is there and not used, but `settings.list_values@1`, `settings.show_privacy@1` and the two of `doctor`. Name the file and its SHA-256 in the listing, but not to an agent.
>
> Acceptance tests: the acceptance criteria above with the real program. Constraints: CONSTITUTION §8 (no panic, no `unsafe`; bounded parsing, fail closed). Commit: `feat(PLAT.DEPLOY.MCONF): one file of the administrator (D-112)`.

## Open questions

- OS-native channels (Windows Group Policy ADMX templates writing to the registry, macOS configuration profiles) are not covered; a later sibling can map them onto the same table of locks (carried from PLAT.DEPLOY's open question).
- Windows: no file is read there until the check of D-101 has passed on a real Windows, so nothing is locked. `fid` warns if a file is there.
- `fid doctor` says beside its report why the file is refused. The report itself is about the computer and does not hold it.
- `bus.egress_destinations` cannot be locked yet: no setting of the shipped program, because nothing sends, so `fid` refuses the name. The reader of the destinations takes locks into account once it is declared.
- `PLAT.DEPLOY.SILENT` and its children, `KIOSK` and `ECO.REL.UPD` still speak of `policy.toml`. Uninstalling has to keep `settings.json` of the machine in its place.

## Children

_Leaf: none._
