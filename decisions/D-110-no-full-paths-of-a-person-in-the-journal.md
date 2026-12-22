---
id: D-110
title: No full paths of a person in the journal
status: accepted
raised_by: CORE.JRN.ENTRY and D-076
blocks: []
decide_by:
updated: 2026-12-22
---

# D-110: No full paths of a person in the journal

**Status: ACCEPTED 2026-12-22 with the changes of a review, autonomous under D-052. Built, except for the settings: no program offers the commands for them yet.**

## Question

Only a person may name a file by its path on the computer; scripts and agents use handles below approved roots. The path that a person gives is written into the project as it is: in the arguments of the command and, for an import, in its event as `source`. `/Users/jane.doe/customers/acme/part7.csv` tells a user name and a customer to everybody who gets the project. The journal cannot be changed afterwards. What is stored instead?

## Recommendation

1. **What is stored.** For each parameter that the registry marks `path_like`, the bus looks at the value before it goes into the entry:
   - a handle (`root:<id>/<path>`) stays as it is;
   - a path is stored as its file name only, in the form `file:<name>`. The prefix tells a reader that something was left out. It is no path that anybody could open.
   A path that lies below an approved root is no exception: one rule is easier to trust. A handle that was given as a handle stays one. To store it as a handle would need the rules of that root for a call that was made without them, and the event would have to say the same as the arguments. Who wants the handle in the entry passes it.
2. **Where.** One function makes the stored form. Everything that writes a parameter into the project calls it:
   - the bus, when it makes the entry document from the validated parameters (`Validated::entry_params`);
   - the commands that build their entries themselves: `project.create_project@1` and `project.save_project_as@1` (`fid-project-cmd`, `lifecycle.rs`), for their genesis entries, for the entry in the copy and for the one in the source;

   **No idempotency key with such a path.** The store of keys keeps a digest of the arguments and the whole reply, and the reply of an import or export holds the path. With the stored form in both, a second file of the same name in another folder would pass for a retry of the first, and its caller would get the result of another file without a word. With the full path in the digest, whoever guesses a path could confirm it. So the bus refuses a call that has a key and a parameter that would be stored as `file:<name>` (`validation`, before anything is done). A handle may have one. No port passes a key today, so nobody loses anything.

   The handler still gets the full path, because it has to open the file. What it puts in its events comes from the stored form: `fid_types::kept_path` makes it, and `fid_io_reg::Location`, through which every import and export names its file, keeps nothing else.
   **The check.** The bus refuses an event, and a reply that is kept beside a key, if any string in it contains the full path of a parameter, that path after links are resolved, or the folder of either. So a command that ignores this fails its tests and does not leak. A folder with one component, such as `/` or `C:\\`, is not looked for: it is in every path. What the caller typed into another parameter, such as a note, is not looked for either: the arguments hold it already. An import may hold what its file says, also if the file names its own path: the bus looks into the bytes that the call has read before it refuses. In a packed file it finds nothing; then the person has to use a handle.
3. **What the user sees.** The reply to the running command may hold the full path. It goes to the person who gave it and not into the project.
4. **Local memory.** An app that wants to offer the last folder again keeps it in the settings of the user. Those do not travel with a project. No command of today needs that.
5. **Replay.** The recorded arguments are the stored form. An import gets the recorded copy of its file under that name, so the event comes out the same. An export of a person is not run again (D-107).
   `file:<name>` names no file, so the bus refuses it in a call, whoever makes it. The one exception is `RecordedRun` (D-107), which runs what an entry records: there the value is what the arguments of the entry hold, and the file comes from the replay record and not from a disk. No port, client or channel reaches that type.
6. **Old entries** stay as they are, readable and valid. Nothing rewrites them: that would break the chain.
7. **A warning before a project is passed on.** `project.save_project_as@1` does it (`whole_paths` in its reply); `TRUST.PKG` has to when it is built. The look reads the whole journal with its blobs once more before the copy is made, while the project takes no other change. Commands that copy or package a project look for old entries with a full path in a `path_like` argument or in the `source` of an import. They report how many there are and in which entries, but not the paths, since the report may be passed on too. They do not refuse. Showing such a path is for `journal.show_entry@1`.

## Settings

A setting can be a path as well, such as `stats.catalog_path`. Settings are in files of the user and of the computer, not in the project, so the path may stay there. The rule: a value that names a place on the computer is written into a project only as a parameter that the registry marks `path_like`, and then in the stored form. A command that sets a setting puts into its journal entry only that the setting was changed and its key, if the schema of the setting marks it as a path. Settings that travel with a project may not be paths. The schema of a setting gets the same `path_like` mark for this. The mark on a parameter cannot say it, because whether the value is a path depends on the key. So a handler may say what the entry keeps of its arguments (`Handler::kept_params`). The bus then refuses an idempotency key and does not file the call as a request, looks for the paths that were left out, in the events and in what the entry records as read, decided or as an output value, and notes the gap `arguments.kept`, so that no replay runs the entry. It compares with `/` and `\\` as the same and several of them as one, takes a list of paths apart at `:`, `;`, `,`, `|` and line ends, and reads `file://host/path`. A handler may leave out up to 256 paths, each path in a list counted once, but a file URL with a drive letter twice. The search refuses rather too much: a handle that stands between `:`, in quotes, or in a list that begins with something else can be taken for a path. Another spelling, such as percent signs, other upper and lower case or a relative form of the path, is not found, and neither is a relative path in a list that begins with a handle: this check is for mistakes of a handler, which is what keeps the path out. The bus cannot know the value that a setting had before; the handler keeps that out. Whoever builds the settings commands (`CORE.STO.SET`) has to record under this rule from the first entry on: a journal cannot be cleaned afterwards.

## What it does not cover

- A file name can hold a name too. It is kept: without it nobody can tell which file was imported.
- **The results catalog of a person.** `stats.register_catalog@1` keeps the whole path of the project that it registers, in the arguments and the event of its entry. The entry is in the journal of that person's catalog settings, which is no project and is passed on with none; the catalog has to open the project again. So its parameter has no `path_like` mark. Whoever copies that folder of settings copies the paths.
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

- The form of the arguments changes only for calls of a person with a raw path. No schema version changes, since arguments are free-form for the entry. The parameter schemas are not changed: the path is a string for them.
- `CORE.JRN.ENTRY`, `CORE.BUS.POL.FS` and `IO.REG` (the `source` of the import event, `Location`) get a requirement each. D-076 loses its sentence about paths in arguments.
- A path that is not valid Unicode is refused today and stays refused.
- On Windows the file name is what follows the last `\\` or `/`; drive letters, UNC hosts and shares are not stored.

## Acceptance

- A person imports a file by its path. No byte of the project folder, blobs included, holds the folder names of that path, unless the file itself does.
- The import replays as `IDENTICAL`. An entry of an older program with a whole path is `NOT_REPLAYABLE`: the program of today would write another one.
- A command whose event holds the full path of a parameter, its resolved form or its folder is refused before the commit.
- A person creates a project at a path and saves it as another one: neither project holds a folder name of the two paths.
- A call with an idempotency key and a path is refused and leaves nothing.
- `file:<name>` as a parameter of a call is refused for a person, a script and an agent.
- A setting that is a path is changed: the journal entry holds the key and no value.
- A project with an old entry that holds a full path opens and verifies. `project.save_project_as@1` reports one such entry and not the path.

## Decision

Option A. A review added that some commands build their entries themselves, that the store of idempotency keys holds paths, the rule for settings, the exception for a replay, and the folder and the resolved form in the check.

While it was built, one point was left out: a path below an approved root was to be stored as its handle (point 1).
