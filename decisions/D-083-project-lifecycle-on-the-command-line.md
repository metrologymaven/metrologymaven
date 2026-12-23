---
id: D-083
title: Project lifecycle commands on the command bus
status: accepted
raised_by: CORE.PRJ.CONT.LIFE wiring into the fid program
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-083: Project lifecycle commands on the command bus

## Question

How do `project.create_project`, `open_project`, `close_project`, `save_project_as` and `list_projects` run through the bus and the `fid` program, when creating and copying append journal entries of their own?

## Context

[CORE.PRJ.CONT.LIFE](../spec/core/prj/cont/life/NODE.md) defines the five as registry commands, so they are `fid project create-project` and so on, not host subcommands. Three rules meet:

- The bus appends the entry of a committed command itself. A new project has no journal yet, and a save-as writes a pair of entries in two projects, so neither fits.
- `close_project` has class R0, and [AUTO.CLI.TARGET.HEADLESS](../spec/auto/cli/target/headless/NODE.md) opens a project for reading for R0 and R1. LIFE REQ-003 has close write a checkpoint, which needs the write lock.
- A `fid` process runs one command. There is no open project between two processes.

## Options

| Option | For | Against |
|---|---|---|
| Host subcommands outside the registry | No change to the bus | Contradicts the leaf; agents and Python would lack the commands |
| Let any handler append | Small change | Removes the guarantee that the bus writes every entry |
| A fixed list of commands that append their own entry | Keeps the guarantee for all others and is checked | The bus names two commands |

## Decision

Under [D-052](D-052-autonomous-zero-human-bottlenecks.md), adopt the third option on 2026-12-22.

1. `fid_bus::handler::OWN_ENTRY_COMMANDS` lists the two commands. The handler reports the entry hash, and the bus answers `committed` with it. A listed command that reports none and an unlisted one that reports one are both `internal/invariant_violated`. Neither runs as a background job or by approval of a request. The commit lock is held for the whole call. `save_project_as` runs on `main` only.
2. The effects class is unchanged, so policy, dry runs and roots apply as to every other command.
3. The command line opens a project for writing for `close_project`. A project under an import root cannot be opened so, and the refusal says that it opens read-only.
4. `create_project` and `open_project` release the project before they answer. In the `fid` program the open project is the one that `--project` or `FID_PROJECT` names. A lasting session belongs to the host that keeps one, such as the app.
5. The list of recent projects is `recent-projects.json` beside the user's `settings.json`. A damaged list counts as empty, and a list that cannot be written does not fail a command that has done its work.
6. The creation of the project cannot be undone. Undo stops there with `precondition/not_undoable`.
7. A new project is built in a temporary folder beside the target and renamed without replacing anything, as a copy is (`Store::create_into`). A creation that fails leaves no folder.
8. A target inside another project is refused for both commands with `policy/bad_handle`. A folder that the store does not know makes every later copy of the outer project fail.
9. If the source's journal cannot say whether the entry of a save-as was written, the copy stays, the error says so and the bus is poisoned, as after its own append of unknown outcome. If the entry is known to be written, the command succeeds.
10. The recent projects have one row per folder, not per project ID, so that a plain copy of a folder does not hide the original.
11. **Superseded 2026-12-23 by D-072 (LIFE REQ-014): agents create, open, close and list projects under the rules of everybody; save-as follows when the bus lets an agent leave its entry on `main`.** Before: agents have `open_project` only, and only for a project under an import root, which opens for reading: LIFE AC-8 asks for that and for nothing more. Under an export root it is refused for them with `policy/agent_write_forbidden`, because it takes the lock and its first entry would be on `main` (opening alone writes nothing, D-077), and an agent's open is not added to the recent projects. `create_project`, `save_project_as`, `close_project` and `list_projects` are `never` for agents: the first three write `main`, while an agent writes to its own branch (CONSTITUTION §3), and the list names projects and folders that nobody gave the agent. LIFE AC-4 has an agent refused for a raw path; for create and save-as the bus now refuses earlier, as an unknown command, and `open_project` still answers `raw_path_refused`. What decides is the principal, not the surface: a client of the control channel is an agent too (REQ-AUTO.CTRL-006, REQ-AUTO.CTRL.EXEC-002). The command line and Python run as a script and keep all five.
12. The five commands of the results catalog (`stats.register_catalog`, `unregister_catalog`, `reindex_catalog`, `query_results`, `save_query_catalog`) run without a project as well. The catalog covers all projects of the user, so no agent has them: they are not on MCP, and every surface answers an agent as for a command that does not exist. The rule stands behind that in the code too (`policy/outside_root`). A first call makes files, also of `query_results`, which reads only: the journal of the user's catalog settings and the index beside it.
13. A lock whose file names a different computer, or cannot be read, is not taken over, and no command clears it. `localhost` and the like name no computer, so a lock with such a name counts as one of a different computer. The refusal does not say that the project is open, because that cannot be seen from here. It names the computer, the process and the time, and says what a person can do: close the project there, or make sure that no computer has it open, copy the folder and delete the file `lock`. Deleting is safer than clearing the file: a writer on the same file system that comes back then fails with `lock_lost`, because the file is a different one.
14. Taking over the lock of a crashed program on the same computer is shown as a warning. Two computers can have the same name. A FUSE drive of a kind that is not known gives a warning too, once per project and user, also when a project is made or copied there: do not open the project from two computers.

Approved folders stay a machine setting that only an administrator changes. This decision adds no way around that. The refusal without any approved folder names the setting, its file and [the guide](../docs/cli/first-project.md).

## Consequences

A new user needs an administrator, or administrator rights, once before the first project.
