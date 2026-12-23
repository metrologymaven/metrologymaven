---
id: D-112
title: One file of the administrator
status: accepted
raised_by: PLAT.DEPLOY.MCONF
blocks: []
decide_by:
updated: 2026-12-22
---

# D-112: One file of the administrator

**Status: ACCEPTED with the changes of the independent reviewer, 2026-12-22, and built.** Rules 6 and 9 were made clearer when it was built. Not built: Windows (rule 7).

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
3. **No lock is lost.** A program that does not know the format of the machine file does not start. Today another format counts as unreadable and the defaults apply, so an older program would run without the locks. **This has to be in before the first release**, also when the rest is not.
4. **Mistakes.** The program does not start when the file cannot be read, when it has a top-level key that is not known (`loked`), when anything in `locked` is wrong, or when `values` has a wrong value for a setting of the administrator. Any other wrong value in `values`, and a name there that is no setting, is ignored with a warning.
5. **What the message says.** The file stops the program for everybody on the computer. So it names the file and the key, and what an administrator has to do.
6. **Who may write it.** The one owner check of D-101 in `fid-store`: on Linux and macOS, root owns every level of the folder, nobody else can write it, and no level is a link. It is used as it is and not written again. A file that fails it is not used, and the program does not start, because it cannot know what was to be locked. The same holds for a folder that others can change, also when no file is in it: somebody could have removed one. A file or folder that does not exist is the normal case.
   - **What still runs** in every case of rules 3 to 6 is what a person needs to see and mend it: the help, the version, `fid doctor`, `settings.list_values@1` and `settings.show_privacy@1`. `fid canon` and `fid ctrl` use no setting and run too. This replaces the sentence "other commands go on" of D-101, point 3.
   - Where no file is read yet (rule 7), commands go on as D-101 says.
7. **Windows.** The folder is the one of D-101 below Program Files, asked from the system and never taken from a variable. No file is read there until the test of that place has passed.
8. **One command shows what holds.** `settings.list_values@1` already gives each value and where it comes from, with `managed` for a locked one. It should also name the file and its SHA-256, to people only.
9. **Changing it.** By hand only, as D-101 says: no command writes the file. `settings.set_admin_value@1` and `settings.set_value@1` answer with the file, the line to write and that administrator rights are needed. The first is hidden from everybody who has not confirmed; `fid settings set-admin-value` gives the same answer all the same. The first proposal, a parameter `lock: true`, contradicted D-101.
10. **What is kept from `fid-policy`:** the checks of values and the tests. The TOML reader goes. No release has read a `policy.toml`, so there is nothing to migrate.

If comments matter to administrators, a key `description` beside the two tables is enough; `policy.toml` has the same as `[meta]`.

## What it replaces

- REQ-PLAT.DEPLOY.MCONF-001, a file and place of its own, by rules 1 and 7.
- REQ-PLAT.DEPLOY.MCONF-005 and AC-6 of that leaf, by which a policy that a user can write still applies with a warning, by rule 6: it does not apply, and the program does not start.
- REQ-CORE.STO.SET-003, the order project, user, machine, default: `locked` comes before all of them.

## Decision

Option A with the rules above. Accepted under D-052 after the review of an independent agent, 2026-12-22. `PLAT.DEPLOY.MCONF` and `CORE.STO.SET` are updated.
