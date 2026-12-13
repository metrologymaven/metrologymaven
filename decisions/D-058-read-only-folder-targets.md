---
id: D-058
title: Read-only folder targets and bounded listings in the bus file policy
status: accepted
raised_by: amendment of CORE.BUS.POL.FS (read-only folder target)
blocks: [CORE.BUS.POL.FS]
decide_by: before the pull request that adds it merges
updated: 2026-12-02
---

# D-058: Read-only folder targets and bounded listings in the bus file policy

**Status: ACCEPTED 2026-12-02, autonomous under D-052.** It takes effect when the pull request
that adds it has passed independent agent review and merges. The draft and its build were
reviewed by independent agents in three rounds before any pull request was opened; this text
includes their findings.

## Question

May a command list the entries of a folder in an approved root and read that folder's member
files through the bus file policy (`CORE.BUS.POL.FS`) when the folder is not a project? If so,
in which roots, from which commands, with which bound, and what may a listing return?

## Context

- The policy resolves one file (`resolve`, only with an extension the command declares) or a
  folder target (`resolve_folder`). A `read_root` folder target can only become a project:
  `FolderTarget::open_project` needs a `format` file with a layout tag. No call lists a folder,
  and no call opens a folder that is not a project.
- `CORE.PRJ.TPL.PKG` defines a template package as a folder that holds `template.json` and blob
  files named by digest, with no other files, so it cannot carry a `format` file. Its Design
  asks for "directory listing through the bus file policy's resolved paths only", and its
  command `project.list_templates@1` lists the packages found in approved import roots. Neither
  can be done through the policy as it stands: a reader has to call `std::fs::read_dir` on a
  path it rebuilt itself, tell a folder from a file with its own status call, and give its blob
  files an extension only so that `resolve` will open them.
- The package family has two more commands. `CORE.PRJ.TPL.SAVE` writes a package under
  `fs_effect: write_root`. `CORE.PRJ.TPL.CREATE` declares `write_root` too, takes a `template`
  and a `target` parameter, and so reads a package and writes a project in one command. Their
  acceptance criteria use one handle, `root:templates/bracket`, for the write and for the read.
- Whatever is added here becomes the policy's contract with every command crate that reads a
  folder of files, and it decides what a command, and through its results an agent, can learn
  about the content of an approved root. That makes it a non-local choice (AGENTS.md rule 7).
- CONSTITUTION §3: agents get handles to approved import and export roots and cannot widen
  them. §8: all input is hostile; parsers are bounded and fail closed. C6: text that comes from
  content, which includes file names, is untrusted data.
- The folder is held through `cap-std`, the dependency that D-041 admits for root confinement.
  D-041's notes already record that some `cap-std` operations go by path on Windows.

## Options

| Question | Option | For | Against |
|---|---|---|---|
| Which roots | **A. Import roots only** | Keeps REQ-003: the root's kind is the grant, and reading belongs to import roots. `open_project` stays the only exception. `CORE.PRJ.TPL.PKG` REQ-005 lists packages in import roots anyway | A library that is both written and read must be one folder under two root IDs, and the handle a package was saved under is not the handle it is read under. The acceptance criteria of `CORE.PRJ.TPL.SAVE` and `CORE.PRJ.TPL.CREATE` use one ID and need a change |
| | B. Import and export roots, as `open_project` | The package family's criteria work as written; same lifecycle argument as for projects (written, then read) | `open_project` accepts only a folder with a layout tag. This would let every folder-reading command list any folder of an export root and read its members, which REQ-003 refuses for files; the names of what other commands exported would become readable |
| Which commands | A. `read_root` commands only | `fs_effect` stays the one direction of a command | `CORE.PRJ.TPL.CREATE` (`write_root`) could not read its template through the policy; the registry has one `fs_effect` per command and no per-parameter direction |
| | **B. Any command that declares a file effect** | A command that writes may read an import root; the root's kind still decides what a root is used for | `fs_effect` is no longer the direction of every parameter for this one resolver; the manifest does not show that a `write_root` command also reads |
| Entry point | A. `FolderTarget::open_read` after `resolve_folder` | One resolver for all folder targets | `resolve_folder` takes the use from `fs_effect`, so it fails for the row above; and the export-root refusal would come only at `open_read`, after resolution has told an existing name from a missing one |
| | **B. A second resolver, `resolve_read_folder`, plus `resolve_root_folders` for a root ID** | Knows the use, so an export root is refused before any file-system call; a command with a root ID parameter needs no made-up handle | Two resolvers to keep in step (they share one implementation) |
| What a listing returns | A. Names only | Smallest result | A caller cannot tell a folder from a file without its own status call, which is one of the workarounds this removes |
| | **B. Names and kinds** (`file`, `folder`, `link`, `other`) | Enough to check "only files, nothing else" and to find child folders; read from the directory entry without following a link | A kind is not a guarantee; every open must check again |
| | C. Names, kinds, sizes and times | Saves callers a later status call | More of the file system exposed than any known caller needs |
| Entries whose names are not handle-safe | A. Leave them out | Simple | A package with an extra, oddly named file would look clean |
| | B. Return them as they are, or escaped | Complete; a person could find the entry | Raw names carry control characters and bidirectional overrides into results and logs (C6). An escaped form needs its own grammar and still cannot be passed back to open the entry |
| | **C. Count them, without names** | The caller can fail closed on "something else is here"; nothing that is not a handle segment leaves the policy | The caller cannot say which entry it was. Names in decomposed form, which macOS tools commonly store [unverified], are only counted |
| Trust in listed names | A. Plain text | Simplest API | A handle-safe name is still up to 255 bytes chosen by whoever filled the root; C6 asks for it to be typed as untrusted |
| | **B. `Untrusted<String>`** | The type carries the rule to every command that returns a name | Callers unwrap to compare or open |
| Bound | A. No bound | Nothing to configure | Unbounded work and memory on a hostile folder (§8) |
| | B. Cut the listing short at a bound | Always returns something | A cut listing hides entries: wrong for integrity checks |
| | **C. Caller's limit plus a hard bound of 65,536, refused with `validation/input_limit`** | Bounded, never partial, no new error reason | A folder, or a root, with more than 65,536 direct entries cannot be listed; whoever can write that many files into an import root switches listing off for it |
| Extension rule for members | A. None | Simplest; the command names the members it opens | A root that an administrator limited to some extensions would give out other files, and their names, through folder commands |
| | **B. The root's own list, for member opens and for the names a listing gives** | The administrator's limit holds for every read from the root, names included; no new schema keyword | A package whose blobs have no extension cannot be read from such a root. No list comes from the command, so the registry no longer shows which file types a folder command reads |
| | C. A new schema keyword for member extensions | Per-command control, visible in the manifest | Changes the `CORE.REG.DEF.SCHEMA` vocabulary for one user; blob names by bare digest have no extension to list |

## Decision

**Accepted 2026-12-02, autonomous under D-052.** The options in bold, as specified in
`CORE.BUS.POL.FS` REQ-012 to REQ-028:

1. **Read-only folder target.** A command resolves a folder parameter with
   `resolve_read_folder` and calls `FolderTarget::open_read`. The result, `ReadFolder`, holds the
   opened folder as the capability. It can list entries and open member files for reading, and
   nothing else.
2. **Import roots only**, decided from the handle and the roots before any file-system call, so
   the refusal says nothing about what an export root holds. `open_project` remains the one
   exception to REQ-003's pairing of root kind and use. A human's raw path is accepted as for
   other folder targets.
3. **Any declared file effect.** A `read_root` or a `write_root` command may read a folder in an
   import root. `resolve` and `resolve_folder` keep reading `fs_effect` as the direction.
4. **Listing.** Names and kinds, sorted by the bytes of the names' UTF-8 encoding. An entry is
   named only when its name is handle-safe (`root:x/<name>` parses as one segment, and the name
   does not match `.fid-copy-*`); all other entries are counted, not named. Names are typed as
   untrusted text.
5. **Bound.** The caller's limit and the hard bound `MAX_FOLDER_ENTRIES` = 65,536. One entry
   more is `validation/input_limit`. A listing is never cut short.
6. **Members.** `ReadFolder::open_file` takes a handle-safe name and opens under the rules of
   `ResolvedPath::open_read`: a regular file, no link or other reparse point followed, and no
   file with a second hard link when the folder is bound to a root. The link count is never
   taken from the open handle alone (REQ-020).
7. **A root's own extension list** applies to member opens and to the names a listing gives.
   The command declares no list for a folder parameter.
8. **Root child folders.** `resolve_root_folders` gives a command that declares a file effect a
   view of a configured import root. The view lists the root's direct child folders under
   rules 4 and 5, where the caller's limit bounds the child folders and the hard bound every
   entry read, and opens one child folder by name as a `ReadFolder`. It opens no file.
9. **No path the policy derived** leaves it through any of these (REQ-010 extended by REQ-028).
10. **No new error code or reason.** Every refusal uses the existing bus error catalogue.

## Consequences

- `CORE.BUS.POL.FS` gains REQ-012 to REQ-028 and AC-9 to AC-23; its build follows in a separate
  pull request (`fid-bus`, module `policy::fs`).
- **The hard-link rule is confirmed at open, within limits (rule 6).** No Unix call reads a
  name's file and its link count in one step, so the count cannot simply be read. On Linux the
  policy confirms it through the kernel's own record of the entry the file was opened through;
  other Unix systems only narrow the gap; Windows opens without delete sharing. The node's
  Design gives the method, the measurements and what is not covered. The same open serves
  `resolve` and `ResolvedPath::open_read`, so file handles gain the confirmation too, and a
  root-bound open on Linux costs about 4 µs more.
- `CORE.PRJ.TPL.PKG` can list a package folder and an import root's child folders, and read
  `template.json` and blobs named by bare digest, through the policy, provided the root has no
  extension list of its own and the names are handle-safe. Its own files are edited in its own
  pull request; `CORE.BUS.POL.FS` Open questions list what it needs to know.
- **`CORE.PRJ.TPL.SAVE` and `CORE.PRJ.TPL.CREATE` (rule 2).** A template library that agents both
  write and read is one folder configured under two root IDs, one export and one import. The
  administrator grants both uses explicitly, and "an import grant gives no write access"
  (REQ-011) then holds for each root ID, not for the folder. The handle `save_as_template`
  returns is under the export ID; `create_from_template` and `list_templates` use the import
  ID. Their acceptance criteria name one ID for both and need two. If that proves too awkward,
  a later decision can extend the `open_project` exception to packages; it would have to
  answer what then keeps an export root's other folders from being listed.
- **`CORE.PRJ.TPL.CREATE` (rule 3)** reads its template inside a `write_root` command. No
  made-up command definition is needed for that.
- **Member reads have no per-command allowlist (rule 7).** Parent REQ-CORE.BUS.POL-006 ("reject
  extensions not allowed for the command") is not contradicted, since no handle is resolved for
  a member, but it no longer bounds what a folder command reads: such a command can open every
  regular, singly linked file of a folder it is given. A command therefore passes `open_file`
  only names that its own format rules produce, and the parent needs a line for folder reads
  at its next edit.
- **What a listing reveals.** Commands that expose a listing let their callers, agents
  included, learn the handle-safe names of entries in folders of approved import roots, except
  files that a root's own extension list refuses. Before this, `resolve` revealed whether a
  name with an allowed extension exists, and `resolve_folder` under a `read_root` command
  whether any name exists, one name at a time.
- **Windows.** No safe call lists a folder through a handle. The policy lists by the path it
  reads back from the held handle and returns only names that it then confirms through the
  handle [unverified: reasoned from the `cap-primitives` 3.4.6 and `winx` 0.36 sources; not
  run against a swap, and not run on a network share]. The node's Design has the details next
  to its platform notes.
- Reading a folder in an export root, a writable folder target that is not a project, or
  listing below the first level of a root without a handle each needs its own change to
  `CORE.BUS.POL.FS`.
