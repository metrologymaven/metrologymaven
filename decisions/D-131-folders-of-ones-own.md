---
id: D-131
title: A user allows folders without an administrator
status: accepted
raised_by: docs/cli/first-report.md step 2, and D-072 point 2 (approved folders)
blocks: [CORE.BUS.POL.FS]
decide_by:
updated: 2026-12-23
---

# D-131: A user allows folders without an administrator

**Status: ACCEPTED 2026-12-23** as an architecture decision under [D-052](D-052-autonomous-zero-human-bottlenecks.md). It carries out [D-072](D-072-who-counts-as-a-person.md), where the owner opened approved folders to everybody and left what the administrator has set to the administrator. It replaces [D-087](D-087-a-folder-of-ones-own-without-an-administrator.md), on which the owner has not spoken.

## Question

`fid` used only the folders of the machine setting `bus.fs_roots`. So the first thing a new user met was a file that only an administrator can write. How does a user, or an assistant for them, allow a folder?

## Decision

1. **A list in the user's own settings**, `bus.own_folders` (user scope). `settings.add_folder@1` (W2), `settings.remove_folder@1` (W2) and `settings.list_folders@1` (R0) are for everybody. Adding makes the folder if it is not there; removing deletes nothing on the disk. The answer says how commands name the folder. `settings.set_value` does not take this key, because the commands check a folder first.
2. **The record.** A change is an entry of the user's own journal, and each folder in the list has when it was added and who did it.
3. **Two folders from the start.** A user without a list has `root:projects/` (export) and `root:incoming/` (import), below `Metrology Maven` in their documents. The first `project.create_project` makes both and says where the project is. No read and no dry run makes them. An empty list is a list.
4. **The administrator's limit**, `bus.folder_limit` (machine scope). `bus.fs_roots` adds folders for everybody, and which others a user may allow is told apart like this:

   | Machine settings | Users may allow |
   |---|---|
   | No file, or neither key | every folder |
   | `bus.fs_roots` and no `bus.folder_limit` | none |
   | `bus.folder_limit`: a list | folders in one of these; none if it is empty |
   | `bus.folder_limit`: `"any"` | every folder |

   The administrator's folders are taken as they are written, since whoever may rename a folder of the limit could otherwise put a link in its place and move the limit. A link in such a path is followed only if the link and every folder above it belong to the administrator and no group and nobody else may write to these folders (`/tmp` on macOS, `/home` on some Linux systems); on Windows none is. With any other link that folder allows nothing, and the refusal names the link. The same holds for a folder of `bus.fs_roots`, unless `bus.folder_limit` is `"any"`. A key of the machine file that starts with `bus.` and is no setting is told by `list_folders` and `fid doctor`, with the nearest name.

   The second row is there because an administrator who has written a list so far was told that nobody can add to it. An ID that the administrator uses is theirs. A refusal names the setting, the file and who can change it. Machine settings that are not valid or that others can change still refuse every folder (D-101).
5. **Limits for everybody alike:** no root of a disk, no folder of the system or of a program, not the home folder as a whole, and no folder in it where programs keep their settings. They are checked when a folder is added and at every read of the settings, since people edit the file by hand. A folder that fails is not used, the others are, and `list_folders` says why. A damaged list is no empty one: `list_folders` fails with the name of the file, and the next `add_folder` keeps the damaged file beside the new one and starts anew.
6. **Links** are followed when a folder is added, and the list holds the path behind them. If the path leads through a link later, the folder is not used. The two folders of point 3 are looked up at every read, so a link that users have put in their documents, to a bigger disk, leads to them. Paths are compared after links, on Windows without regard to the case of ASCII letters.
7. **A program that runs** (`fid mcp`, the app) reads the settings again when one of the two files has changed, so a folder is there for the next call, whoever added it. It does not keep the user's journal open between calls, so other programs can write to it.

## Consequences

- **An assistant that has only `fid` can now reach a folder that nobody approved before.** That is what D-072 accepts. The administrator's limit is what holds for an assistant too.
- Documents are often synchronised, and that can damage a project that is open on two computers. The guide says to allow another folder then.
- The home folder comes from `HOME` or `USERPROFILE`. Whoever sets it for a call can evade point 5, and could write the settings file as well. The limit of point 4 does not depend on it.
- **Windows:** the machine settings are read there since D-101, so the folders work as elsewhere. The tests of the folders have not been run on Windows [unverified].
- `bus.fs_roots` keeps its form, so no settings file has to change. A computer without a machine file gets the two folders with the update; `"bus.folder_limit": []` takes them away.

## Rejected

- **Two fixed folders and nothing else** (D-087): a user who needs another disk would still need an administrator.
- **A machine list that only adds, with a limit only if somebody writes one:** simpler, but it would take away without a word what administrators have set.
