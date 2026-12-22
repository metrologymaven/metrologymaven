---
id: D-112
title: One file of the administrator
status: proposed
raised_by: PLAT.DEPLOY.MCONF
blocks: []
decide_by:
updated: 2026-12-22
---

# D-112: One file of the administrator

**Status: PROPOSED. Text only.** `PLAT.DEPLOY.MCONF` is built as its leaf says and stays without `built_in` until this is decided.

## Question

An administrator now has two files for the same computer: `settings.json`, the machine layer of `CORE.STO.SET`, and `policy.toml` of `PLAT.DEPLOY.MCONF`. Which one decides, what happens if they contradict each other, and can it be one file?

## Context

| | `settings.json` (machine) | `policy.toml` |
|---|---|---|
| Written by | `settings.set_admin_value@1`, or by hand | By hand, or by software distribution |
| Order | Last: project, user, machine, default | First: before all others |
| A key it may hold | Only one that allows the scope `machine` | Every key |
| A value that is wrong | Ignored, with a warning | The program does not start |
| Place on Linux | `/etc/fiducial/` | `/etc/fiducial/` |

So the same administrator writes in one file what a user may change, and in the other what no user may. Today `policy.toml` decides when both set a key. Nothing says so where the other file is edited.

On Windows neither is safe yet: any user can make the folder in ProgramData before an administrator does (D-101). No policy is read there now. The program warns when it finds one.

## Options

| Option | For | Against |
|---|---|---|
| A. **One file, `settings.json`, with a second table `locked`** (proposed) | One place, one format, one owner check, no contradiction between files | The leaf changes; an administrator writes JSON |
| B. Two files, one folder, one owner check | Nothing to rebuild; TOML allows comments | Two places to look; contradictions stay possible |
| C. One file, `policy.toml`, for both | Comments | `settings.set_admin_value@1` would have to rewrite a file that people edit, and lose comments |

## Recommendation

Option A.

1. **The file.** `{"format": "fid-settings/2", "values": {...}, "locked": {...}}`. `values` are defaults for the computer that a user may change where the key allows it. `locked` holds before every scope and nobody can change it in the program. A file of format 1 is read as one without `locked`.
2. **A key in both tables** is an error, not a rule to remember.
3. **Mistakes.** Anything wrong in `locked`, or a file that cannot be read at all, stops the program with the file and the key. A wrong value in `values` is ignored with a warning, as today.
4. **Who may write it.** The one owner check of D-101 in `fid-store`, for every level of the folder. A file that fails it is not used, and the program does not start, because it cannot know what was to be locked.
5. **One command shows what holds.** `settings.list_values@1` already gives each value and where it comes from, with `managed` for a locked one. It should also name the file and its SHA-256, to people only.
6. **Changing it.** `settings.set_admin_value@1` gets `lock: true`, still for a confirmed person only.
7. **What is kept from `fid-policy`:** the checks of values and the tests. The TOML reader goes. No release has read a `policy.toml`, so there is nothing to migrate.

If comments matter to administrators, a key `description` beside the two tables is enough; `policy.toml` has the same as `[meta]`.

## Decision

_Open._
