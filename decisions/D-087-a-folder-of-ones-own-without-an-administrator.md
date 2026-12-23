---
id: D-087
title: A project folder of one's own without an administrator
status: superseded
raised_by: test of the installed package as an ordinary user
blocks: [CORE.BUS.POL.FS]
decide_by: before the build that changes the approved roots
updated: 2026-12-23
---

# D-087: A project folder of one's own without an administrator

**Status: REPLACED 2026-12-23 by [D-131](D-131-folders-of-ones-own.md)**, an architecture decision under [D-052](D-052-autonomous-zero-human-bottlenecks.md) that follows from [D-072](D-072-who-counts-as-a-person.md). Nothing here was built. The owner has not said anything about this proposal.

## Question

`fid` reads and writes only in the folders of the machine setting `bus.fs_roots`, which only an administrator can write. How does an ordinary user create a first project and bring in measurement and CAD files, without letting an agent widen what it can reach?

## Context

- CONSTITUTION §3: agents get handles to approved import and export roots and cannot widen them. Raw paths stay refused for `script`.
- [CORE.BUS.POL.FS](../spec/core/bus/pol/fs/NODE.md) reads the roots from machine scope only. A value at user or project scope is ignored.
- No provider can prove today that a person is present, so `--confirm-human` always fails and every `fid` command runs as `script`. `fid` cannot tell a person from an agent that types the same command.
- D-058: a root is for import or for export, and reading files belongs to import roots. Opening a project is the only exception.

**What the approved roots protect against.** They hold back an agent that has only `fid`: over MCP, or because it may run nothing but `fid`. They do not hold back an agent with a shell in the user's account. It can read and write the user's files without `fid`, run a changed `fid`, and, on a Linux system that allows user namespaces, show `fid` an `/etc` of its own. The tests of the first project do exactly that.

**A gap found on the way.** On Windows the place of the machine settings comes from the environment variable `ProgramData`. A caller who can set the environment of `fid` can already point it at a settings file of its own, and approve any folder.

## Options

| Option | For | Against |
|---|---|---|
| A. As today | Nothing changes | An ordinary user cannot use the program |
| B. The installer or the package approves a folder | No change to the policy | An installer that runs as root does not know the users, and one without rights cannot write the setting |
| C. A settings file of the user, for folders inside the home folder | The user chooses the folder | Any agent with a shell can write it, and so widen what a later agent without one can reach. The refusal has to print what to write, which a coding agent will simply do |
| D. A command that asks on the terminal | Easy to use | A program can answer a terminal, so this proves no person |
| **E. Two fixed folders in the home folder, built into the program** | No file, variable, flag or command decides what is approved, so there is nothing to widen | The folders are approved without anybody's act; the user cannot choose another place |

## Recommendation

Option E. Its cost is one fixed place that is known in advance. The cost of C is a new way to approve folders.

1. **The folders.** If the administrator has not set `bus.fs_roots`, two roots exist:

   | Root | Folder | Kind |
   |---|---|---|
   | `root:projects/` | `<home>/MetrologyMaven/projects` | export |
   | `root:import/` | `<home>/MetrologyMaven/import` | import |

   They are beside each other and not one inside the other. With `import` inside the export root, a command could write a file there that another command then reads as input, and a project could be named `import`. `Documents` is not used, because it is often synchronised, which can damage a live database.

2. **Only on the command line.** The roots exist for the `cli` port. MCP, the control channel and Python get them only if an administrator sets them. So no agent that has only MCP can read or write anything that it could not before. Whether the MCP host gets them is decided when that host is built.

3. **The administrator wins.** If `bus.fs_roots` is present in the machine settings with any value, valid or not, the built-in roots do not exist. An empty list locks them. They do not exist either if the machine settings file is there but cannot be read.

4. **The home folder comes from the operating system's account record**: the entry of the effective user ID on Unix, and the profile folder of the process's user on Windows. `HOME`, `USERPROFILE` and `XDG_CONFIG_HOME` are not read. The place of the machine settings on Windows also comes from the system and no longer from `ProgramData`, because otherwise a caller could evade item 3.

5. **When they are refused.** There are no built-in roots for user ID 0, if the real and effective user differ, for the service accounts of Windows, or if the home folder is missing, is `/` or belongs to someone else. A root is refused if `MetrologyMaven` or the folder in it is a link, is not a folder, belongs to another user or can be written by everybody. Every rule of `CORE.BUS.POL.FS` stays: links and hard links that lead out are refused, and nothing is overwritten.

6. **When they are made.** Reading creates nothing. The first `create-project` with a target in `root:projects/` creates `MetrologyMaven`, `projects` and `import`, open to the user only. The program then says on standard error where both are. The result, the errors and the journal keep naming handles only (`CORE.BUS.POL.FS` REQ-010).

7. **What the user reads.** A refusal because of an unknown root names the roots that exist. If the built-in ones exist, it shows `root:projects/<name>` as the target to use. If none exist, it names the administrator's setting and its file as today, and says why there are no built-in ones.

8. **Provenance.** `Root` records whether a root is built in or set by the administrator, so that a report of the installation can say so. Handles in the journal name the root ID, as today.

## What changes for an agent, compared with today

| Agent | Today, no setting | With this decision |
|---|---|---|
| Only MCP, control channel or Python | Reaches no folder | The same |
| May run `fid` commands and nothing else | Reaches no folder | **New:** can create projects and new export files in `MetrologyMaven/projects`, change the projects there through journalled commands, and read what the user puts into `MetrologyMaven/import`. Nobody approved that in advance. It still cannot overwrite a file, reach another folder or add one |
| Has a shell in the user's account | Can read and write all files of the user, without `fid` | The same. `fid` gives it nothing new |
| Any, on a computer where `bus.fs_roots` is set | What the administrator approved | The same |

So the second row is a real widening, and the price of a program that works after installation. It is limited to two folders that hold nothing until someone uses Metrology Maven. A user who puts a file into `import` makes it readable to every command that this user, or an agent for them, runs with `fid`. The guide must say so.

A computer whose administrator installed `fid` and left the setting out gets the two folders with the update. An administrator who does not want them sets `"bus.fs_roots": []`. The release notes and the guide must say so.

## Consequences

- CONSTITUTION §3 stays as it is. Agents still cannot widen the roots, because nothing that they can write is read.
- `CORE.BUS.POL.FS` needs a requirement for the built-in roots, and its Design text "Roots are the admin setting" an addition. `CORE.STO.SET` needs one for the place of the machine settings on Windows. Those are spec changes of their own, before the build.
- Reading the account record without `unsafe` needs a dependency: `nix` with only the feature `user` on Unix, and `known-folders` on Windows [unverified: both as to licence, maintenance and behaviour with network accounts].
- A user who wants another folder, for example on a larger disk, still needs an administrator. When a person's presence can be proven, a human-only command can offer that.
- The checks of item 5 on Windows cover links and the profile folder. Who owns a folder and who can write to it is not checked there without further code [unverified how much that matters inside a profile].

**Tests that the build must have:** an ordinary user without any setting creates a project and imports a file with the shipped program; changed `HOME`, `XDG_CONFIG_HOME`, `USERPROFILE` and `ProgramData` change nothing; an empty list, an invalid value and an unreadable machine file each leave no built-in root; root, a link at each of the three levels and a folder of another user are refused; an MCP port has no roots; a refusal and a read create no folder.

## Decision

None; see D-131.
