---
id: D-101
title: Owner check of the Windows machine settings with the ACL shim of D-048
status: accepted
raised_by: review of CORE.PRJ.CONT.LIFE (environment variables that widen access)
blocks: [CORE.STO.SET]
decide_by: before a Windows release that can use a project folder
updated: 2026-12-22
---

# D-101: Owner check of the Windows machine settings with the ACL shim of D-048

**Status: ACCEPTED 2026-12-22** under [D-052](D-052-autonomous-zero-human-bottlenecks.md), after two independent reviews. The second one moved the Windows file from `ProgramData` to `Program Files`; the reason is in the context.

- **Linux and macOS: built** (point 7).
- **Windows: built and switched on** (points 1 to 5), after `crates/fid-store/tests/windows_machine_settings.rs` had passed on Windows Server 2022 and 2025, as administrator and with nothing skipped (2026-12-22). The constant `READ_ON_WINDOWS` in `crates/fid-store/src/settings/machine.rs` turns it off again. What an administrator makes from Git Bash belongs to them as a person and is refused; the refusal has the two commands that correct it.

## Question

May the shim crate `fid-ctrl-acl` (D-048) also check who can write the machine settings file on Windows, and on which layer does it then belong?

## Context

- The machine settings hold what only an administrator may decide: the approved folders (`bus.fs_roots`) and the destinations that data may be sent to.
- **`ProgramData` is no place for them.** Ordinary users may create entries there `[unverified]`, and the owner and the access list of a folder do not prove who put it there. Suppose `fiducial` does not exist yet, and the volume holds a folder of some other program that belongs to the administrators and that users may change in every way, with a file in it. A user renames that folder to `ProgramData\fiducial` and the file to `settings.json`, writes what they like, and then takes the rights of the users away again. The owner and the list are now in order for good.
- Ordinary users cannot create anything in `Program Files` `[unverified]`, so nothing can be moved there either.
- D-048 limits the exception to "only the Windows token-file security", and its rule 4 asks for a decision for anything more.
- `fid-ctrl-acl` is on layer `services`. The readers are `fid-store` (`model`) and `fid-bus` (`engine`), which may not depend on it. It depends on no crate of the workspace.

## Options

| Option | For | Against |
|---|---|---|
| A: one more safe function in `fid-ctrl-acl`, over the `ffi::security` that is there | No new `unsafe`, no new Win32 call; the check runs on an open handle | The exception serves a second purpose; the crate moves to a lower layer |
| B: a second shim crate for `fid-store` | Each purpose has its own crate | The same `unsafe` code twice, and a second exception |
| C: stay closed on Windows | Nothing to review | No project folder can be used on Windows |
| D: trust the installer to create the folder | No code | Nothing notices a folder that somebody else made first, or a copy of `fid` without an installer |

## Decision

Option A.

1. **`unsafe` code: none is added.** `mod ffi` stays as it is. The check uses `ffi::security`, which copies the owner and the access list of an open handle (`GetSecurityInfo`, `IsValidSid`, `GetLengthSid`, `GetAce`, `LocalFree`).
2. **The file on Windows** is `Fiducial\settings.json` in the `Program Files` folder. The system names that folder (known folder API), and no variable of the process does. It is the folder of the 64-bit programs. A 32-bit `fid`, which the project does not ship, does not get that folder from the system (Microsoft documents this for `FOLDERID_ProgramFilesX64`) and then refuses.
3. **One new safe function** in `fid-ctrl-acl`, `(&File) -> io::Result<Access>`. It gives `Access::OwnerOnly` only if all of this holds:
   - The owner is BUILTIN\Administrators (S-1-5-32-544), LocalSystem (S-1-5-18) or TrustedInstaller (`NT SERVICE\TrustedInstaller`), which owns `Program Files`.
   - There is an access list, and every entry that applies to the object itself is a plain allow or deny entry.
   - No allow entry gives anyone else a right to write, create, delete, rename, or change attributes, permissions or owner.

   The process user gets no exemption, also as an administrator without elevation; `check_dir_private` gives them one.

   **The caller** is `FileStore::machine` in `fid-store` (`settings::machine`).
   - It opens `Program Files`, then `Fiducial`, then the file, and checks each handle with that same function. So `Program Files` itself is refused if others can create entries in it.
   - Any reparse point is refused.
   - std cannot open an entry relative to a handle on Windows, so each is opened by its path. That is safe because nobody but an administrator can replace an entry of a folder that has passed. The handles of the folders stay open until the file is open, and do not share deleting, so that a folder cannot be renamed meanwhile.
   - The bytes are read from the checked file handle; the path is never reopened. A missing file or folder gives empty settings, not a path.
   - Only "not found" means absent. Any other error is reported as unreadable, never as empty.
   - `ProgramData` is not read. If a settings file is there and none in the new place, the refusal is one sentence that says where it belongs. Once there is a file in the new place, the old one has no effect: anybody may have put it there.
   - The refusal is: "`<path>` is not used: users who are not administrators can change it. See docs/cli/first-project.md." A link and an unreadable file have a text of their own with the same ending.
   - A link is refused on every system. The message says that it is a link, where it points, and that the administrator has to put a real file there.
   - **An agent is not told the reason**, because it can name the folder that a link leads to, and so a person. It is told that the machine settings are not used and that a person can see why with `fid doctor`. A person gets the whole reason.
   - No command writes the machine settings through this store.
   - **Never ignored silently.** If the file is refused, is no settings file, or holds a value for a machine rule that is not valid, a command that depends on that rule stops with the reason. These depend on the approved folders: every command that names one (`root:…`), so also every command on a project; `project.list_templates` without a folder, which asks for all of them; and the commands of the results catalog as soon as a registered project lies in one. Every send depends on the destinations. Other commands go on, such as help, version and the lists of the registry. *(On Linux and macOS [D-112](D-112-one-file-of-the-administrator.md), rule 6, replaces this sentence: the same file holds what is locked, so only what a person needs to see and mend it still runs.)* Whoever reads another machine setting later has to do the same: `FileStore::machine` gives an error for it and not an empty store.
4. **Layer.** `fid-ctrl-acl` moves from `services` to `model`. That adds no dependency to it.
5. **D-048, rule 1** then reads "the token file, and the check of the machine settings file and its folder". Its other rules and the gate stay. The reason in `lint-exceptions.toml` names both uses.
6. **The installer** may create the folder. An upgrade has to keep the settings file, and removing the program must not delete it silently.
7. **Linux and macOS** follow the same rule with the same function. `/etc` (macOS: `/Library/Application Support`), the folder `fiducial` and the file are opened one inside the other without following a link. Each has to belong to `root`, with no write permission for a group or for others. Until now the file was read by path and nothing was checked.
   - Not covered, on Windows: a user can give a drive letter such as `C:` another meaning in their own session, so that `fid` there reads another folder. That gains them nothing, for the reason given below for a mount namespace.
   - Not covered: an access list of macOS, which the permission bits do not show.
   - Not covered, and not meant to be: a program that runs as the user can start `fid` where `/etc` is another folder, for example in a mount namespace. It gains nothing that it does not have, because it can read and write the files of that user itself. The setting limits a caller that has only the commands of `fid`, such as an agent on the MCP channel.

**Rights that came before the check.** The check says who can change the file from now on. It cannot say who wrote what is in it, and a program that opened the file while it could may still write. So the guide tells an administrator to make a refused folder and file anew after looking at the contents, and not only to correct the owner and the permissions.

## Tests

On every system:

- The path is not opened again: a file that appears or changes after the answer changes nothing, also when the answer was "no file".

On Linux and macOS, with the user of the test in place of `root`:

- Another owner, or write permission for a group or others, on each of the three: refused.
- A link as the folder or as the file, also one whose target is in order or missing: refused.
- The real folder of the system (`/etc`, `/Library/Application Support`) passes. If it did not on some computer, no settings could be used there.
- A refused file is named by every command that depends on it, also by those that would otherwise give a code of their own.
- Too large, a folder or a named pipe in place of the file, no permission: unreadable, not empty.

On Windows, before the settings are read there, in one file (`crates/fid-store/tests/windows_machine_settings.rs`):

- The attack from the context, as an ordinary user whom the test creates. It works in a folder where users can create entries, and that place is refused. It fails in a folder with the rights of `Program Files`, and in the real `Program Files` folder, there with a name of the test's own.
- A parent in which users can create entries is refused.
- A folder or file that users own, or may change in any way: refused. The process user as owner: refused.
- A link as the file and a junction as the folder: refused, also when the target passes.
- The real `Program Files` folder passes.
- No variable of the process moves the folder: `ProgramFiles`, `ProgramW6432`, `ProgramData` and `SystemDrive`, among others.

**Before a release for Windows** these tests need a result from a real Windows run; type-checking them for a Windows target is not enough.

## Consequences

- Until the Windows part is switched on, no project folder and no destination can be used on Windows. Afterwards they come from the same settings file as on Linux and macOS.
- On Windows an administrator needs no command for the rights: a new folder in `Program Files` inherits them `[unverified]`.
- `fid-store` has a Windows-only dependency on `fid-ctrl-acl`.
- **Not supported yet:** NixOS and Kubernetes ConfigMaps put the settings file there as a link, so it is refused. Accepting links in folders that belong to `root` can be a later decision with its own review.
