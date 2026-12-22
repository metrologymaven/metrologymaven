---
id: D-110
title: No full paths of a person in the journal
status: proposed
raised_by: CORE.JRN.ENTRY and D-076
blocks: []
decide_by:
updated: 2026-12-22
---

# D-110: No full paths of a person in the journal

**Status: PROPOSED. Nothing of it is implemented.**

## Question

Only a person may name a file by its path on the computer; scripts and agents use handles below approved roots. The path that a person gives is written into the project as it is: in the arguments of the command and, for an import, in its event as `source`. `/Users/jane.doe/customers/acme/part7.csv` tells a user name and a customer to everybody who gets the project. The journal cannot be changed afterwards. What is stored instead?

## Recommendation

1. **What is stored.** For each parameter that the registry marks `path_like`, the bus looks at the value before it goes into the entry:
   - a handle (`root:<id>/<path>`) stays as it is;
   - a path below an approved root of the right kind is stored as the handle of that root;
   - any other path is stored as its file name only, in the form `file:<name>`. The prefix tells a reader that something was left out. It is no path that anybody could open.
2. **Where.** In one place, when the bus makes the entry document from the validated parameters (`Validated::entry_params`), so that no command can forget it. The handler still gets the full path, because it has to open the file. What it puts in its events comes from the stored form, which `HandlerCtx` offers next to the parameters. The effects check refuses an event that contains the full path of a parameter anywhere, so a command that ignores this fails its tests and does not leak.
3. **What the user sees.** The reply to the running command may hold the full path. It goes to the person who gave it and not into the project.
4. **Local memory.** An app that wants to offer the last folder again keeps it in the settings of the user. Those do not travel with a project. No command of today needs that.
5. **Replay.** The recorded arguments are the stored form. An import gets the recorded copy of its file under that name, so the event comes out the same. An export of a person is not run again (D-107).
6. **Old entries** stay as they are, readable and valid. Nothing rewrites them: that would break the chain.
7. **A warning before a project is passed on.** Commands that copy or package a project (`project.save_project_as@1`, `TRUST.PKG`) look for old entries with a full path in a `path_like` argument or in the `source` of an import. They report how many there are and in which entries, but not the paths, since the report may be passed on too. They do not refuse. Showing such a path is for `journal.show_entry@1`.

## What it does not cover

- A file name can hold a name too. It is kept: without it nobody can tell which file was imported.
- What is inside a file. The project keeps the whole source file (D-076), and CAD and result files often hold user names and paths of their own.
- Free text that a person types: notes, labels, reasons.
- The ID and the name of an approved root, which the administrator chose.
- The identity of the principal. The entry holds it on purpose, under a commitment with a salt, in the payload.

## Options

| Option | For | Against |
|---|---|---|
| A. **Handle, or file name** (proposed) | Tells which file it was, and nothing of the computer | The entry does not say where the file was. The person has to remember, or uses a root |
| B. The full path in the payload, removable later | Nothing is lost | It travels until somebody removes it, and the event of an import cannot go without the entry's replay |
| C. A salted digest of the full path beside the name | Somebody who knows the path can prove it | Paths can be guessed; it invites exactly the question that this is to end |
| D. As today, with a warning | No change | The harm is done when the warning comes |

## Consequences

- The form of the arguments changes only for calls of a person with a raw path. No schema version changes, since arguments are free-form for the entry. The parameter schemas of such commands have to accept `file:<name>` when they are read back, but the bus refuses it in a call: it names nothing.
- `CORE.JRN.ENTRY`, `CORE.BUS.POL.FS` and `IO.REG` (the `source` of the import event, `Location`) get a requirement each. D-076 loses its sentence about paths in arguments.
- A path that is not valid Unicode is refused today and stays refused.
- On Windows the file name is what follows the last `\\` or `/`; drive letters, UNC hosts and shares are not stored.

## Acceptance

- A person imports a file by its path. No byte of the project folder, blobs included, holds the folder names of that path, unless the file itself does.
- The same with a path below an approved root: the entry holds the handle.
- Both imports replay as `IDENTICAL`.
- A command whose event holds the full path of a parameter is refused before the commit.
- A project with an old entry that holds a full path opens and verifies. `project.save_project_as@1` reports one such entry and not the path.

## Decision

_Open._
