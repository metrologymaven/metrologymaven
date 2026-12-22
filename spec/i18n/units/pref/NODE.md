---
id: I18N.UNITS.PREF
title: Lengths and angles in the units of the user
level: 3
parent: I18N.UNITS
kind: task
status: leaf
phase: P1a
size: S
owners: []
claimed_by:
built_in: [fid-cli, fid-compose, fid-view-defs]
satisfies: [REQ-I18N.UNITS-001, REQ-I18N.UNITS-004]
covers: []
depends_on: [KRN.NUM.FMT, CORE.STO.SET]
side_effect: R0
determinism: D0
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# I18N.UNITS.PREF: Lengths and angles in the units of the user

## Purpose

A user of inches reads every result of the command line in inches, and one of radians in radians. The choice belongs to the user and not to a project: two people read the same project, each in their own unit. Stored values, JSON and what an agent reads stay SI.

## Scope

**In:**
- The user settings `units.length` (`mm`, `in`) and `units.angle` (`deg`, `rad`)
- The readable output of the command line in these units, areas as the square of the length unit
- What happens when the setting cannot be read

**Out** (and which node owns it instead):
- Which numbers of a result are lengths or angles, `--si` and `--json` (`AUTO.CLI.OUT`)
- A unit for small lengths, degrees-minutes-seconds, presets, fixed precisions (`I18N.UNITS.PRESET`)
- What a typed number means (`I18N.UNITS.INPUT`)
- Units inside a report (`RPT.MODEL.FMT`)

## Requirements

- **REQ-I18N.UNITS.PREF-001** `units.length` and `units.angle` shall be settings of the scope `user`, with the defaults `mm` and `deg`; an administrator shall be able to give the computer another default, and the scope `project` shall not be allowed.
- **REQ-I18N.UNITS.PREF-002** Without `--json` and `--si`, the command line shall show every number of a result that is known to be a length, an area or an angle (`AUTO.CLI.OUT`) in the units of the user, with the unit beside it.
- **REQ-I18N.UNITS.PREF-003** An inch shall be exactly 0.0254 m, and each number shall be rounded once, by the formatter.
- **REQ-I18N.UNITS.PREF-004** A length shall be shown with as many significant digits in inches as in millimetres (15), so that a change of unit hides no digit that the other one shows.
- **REQ-I18N.UNITS.PREF-005** The units shall change neither the output with `--json` nor the output with `--si`, nor any stored value.
- **REQ-I18N.UNITS.PREF-006** If the settings file of the user cannot be read, or holds a unit that is none, then the command line shall use the default and shall say so beside the result.
- **REQ-I18N.UNITS.PREF-007** Where an administrator locks a unit, that unit shall be used.
- **REQ-I18N.UNITS.PREF-008** The value and the limits of a decision shall be shown so that they compare as the exact ones do: if rounding would make two of them equal or swap them, then more digits, or the exact numbers in SI, shall be shown.

## Acceptance criteria

With the real program, AC-7 in the library `fid-cli`:

- **AC-1** Given `units.length` set to `in` and points at 0, 25.4 mm and 0.001 mm, when their value is shown, then the text has `1` and `0.0000393700787401575` with the unit `in`, and no `mm`.
- **AC-2** Given `units.angle` set to `rad`, when the angle between two planes is shown, then it has the unit `rad`, and no number has the unit `deg`.
- **AC-3** Given AC-1, when the same command runs with `--json` and with `--si`, then each output is byte for byte that from before the setting.
- **AC-4** Given the same commands run by a user of millimetres and by one of inches, then the digest of the points and the fitted plane are equal.
- **AC-5** (error path) Given `settings set-value --key units.length --value '"ft"'`, then it is refused and nothing is journaled. Given a settings file with `"units.length": "ft"`, when a result is shown, then it is in mm and a warning names the setting.
- **AC-6** Given an administrator who locks `units.length` to `in`, then a user with `mm` reads inches, and the setting cannot be changed.
- **AC-7** Given a decision whose value is 2e-18 m over the upper limit, when it is shown in inches or millimetres, then the shown value is larger than the shown limit.

## Design

- **Registry command(s):** none; the settings change through `settings.set_value@1`.
- **Data structures:** `fid_view_defs::unit_settings()` declares the two settings; `fid_cli::units::Units` is what the output takes, and the command tree of a call carries it (`CliTree::with_units`).
- **Algorithm:** the host resolves the two settings once per process, with the locks of the administrator first; the output goes through the one function `fid_cli::units::readable`.
- **Errors:** none of its own; an unusable setting is a warning.
- **Determinism:** D0.
- **Performance budget:** none; two settings are read once.
- **Crate:** `fid-cli` (output), with the declaration in `fid-view-defs` and the reading in `fid-compose`.

## Test fixtures

None. The tests run the real program with a home of its own (Linux).

## Build prompt

> Declare the user settings `units.length` (`mm` or `in`, default `mm`) and `units.angle` (`deg` or `rad`, default `deg`) with `fid_settings!`, scope `user` only, and add them to `SETTINGS_SOURCES`. In `fid-cli`, let the command tree of a call carry the `Units` of the readable output, `mm` and `deg` by default. In `fid-compose`, resolve the two settings through the settings files of the host, so that a lock of the administrator counts, and give them to the program; an unusable value gives the default and a warning on standard error that names the setting. `--json` and `--si` do not change. Tests: AC-1 to AC-6 with the real program. Constraints: CONSTITUTION §4 (stored values are SI), §8 (no panic, no `unsafe`). Commit: `feat(I18N.UNITS.PREF): lengths and angles in the units of the user`.

## Open questions

- Numbers that a user of any unit reads bare and in SI, because their result does not say what they are:
  - the events of a dry run;
  - `transform` and `root_transform` of the alignment commands, and the pairs in their parameters. `align.set_matrix@1` shows them beside the `length_unit` that was typed, which misleads;
  - `lower` and `upper` of `compare.surface_bin@1`.
- The app has its own displays. They take the same settings when they are wired.

## Children

_Leaf: none._
