---
id: D-116
title: A listing of the files in an approved import folder
status: accepted
raised_by: IO.REG.ENV.IMPORT and IO.REG.ROOTS
blocks: []
decide_by:
updated: 2026-12-22
---

# D-116: A listing of the files in an approved import folder

## Question

An import names a file by its handle, `root:in/scan.stl`. Somebody who sees the program for the first time knows neither the name of the approved folder nor this form, and an agent cannot guess it. How do the app and `fid` show what can be imported?

## Decision

A read-only command, `import.list_files@1` (R0; CLI `fid import list-files`; MCP `import_list_files`). It needs no project.

1. **What is asked.** `folder`, an approved import folder as `root:NAME` or a folder below it as `root:NAME/FOLDER`, which can be left out when only one import folder is approved; `recursive`, false by default; and `name`, a text that the names of the listed files and folders have in them, whatever the size of the letters.
2. **What is answered.** For each file its `name`, `handle`, `size`, the time of its last change (`modified`) and its `kind`. The kind is the ID of the format that `import.list_formats@1` has for the extension, and the import command has the same name (`mesh-3mf`, `import.mesh_3mf@1`). A file that no import reads has the kind `not_readable`, a `reason` and no handle. The folders are named beside the files, in the form that `folder` takes. The order is natural: `scan 2` stands before `scan 10`.
3. **Nothing is opened.** The format is guessed from the extension alone, and the answer says so (`kinds_from: extension`). An extension can stand for several formats: `kind` is the first by name and `other_kinds` has the rest. The import itself still looks at the content.
4. **Nothing else is shown.** No answer or refusal has a path of the computer. Export folders are refused by name. A link that leads out of the folder is named as such, without its target, and is not followed. A link inside the folder to a file inside it is listed as that file, because an import reads it (`CORE.BUS.POL.FS`). A link to a folder is not followed. A file with a second hard link is named with the reason why an import refuses it.
5. **Hidden files** and folders are left out: a name that begins with a dot, and on Windows the hidden attribute. A sentence says how many.
6. **Names are untrusted text.** They are marked so in the schema and shown with escapes. A name that no handle can hold gets no handle, and a sentence that asks for another name.
7. **Limits.** An answer names at most 1000 files and 1000 folders, the first in the order, with the number of all of them and a sentence. At most 100,000 entries are looked at, and 32 levels. A folder that cannot be opened for another reason than missing rights makes the listing incomplete, and the answer says so.
8. **Agents** may use it. They already see the names of the approved folders, and they may import every file that is listed.
9. **An empty folder** answers with a sentence that says how files get there. The place of the folder on the computer is not in it: who set up the computer knows it.

## Options

| Option | For | Against |
|---|---|---|
| A. **A command of its own** (chosen) | One answer for the app, `fid` and agents | One more command |
| B. A file dialog of the operating system | Everybody knows it | Only a person at the app has one, and it shows the whole computer |
| C. The refusal of an import lists the files | No new command | The start screen would have to fail to show something |

## Consequences

- Detection by content stays with the import: a listing that opened every file would be slow on a network drive and would run readers on files that nobody chose.
- An approved folder that lies inside another one is listed with it. The setting `bus.fs_roots` allows that today, and an import reads there too.
- A file can be gone or changed between the listing and the import. The import checks everything again.
