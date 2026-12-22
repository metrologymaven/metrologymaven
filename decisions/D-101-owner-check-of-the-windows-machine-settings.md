---
id: D-101
title: Owner check of the Windows machine settings with the ACL shim of D-048
status: proposed
raised_by: review of CORE.PRJ.CONT.LIFE (environment variables that widen access)
blocks: [CORE.STO.SET]
decide_by: before a Windows release that can use a project folder
updated: 2026-12-22
---

# D-101: Owner check of the Windows machine settings with the ACL shim of D-048

**Status: PROPOSED.** Nothing of this is built.

## Question

May the shim crate `fid-ctrl-acl` (D-048) also check who can write the machine settings file on Windows, and on which layer does it then belong?

## Context

- `<ProgramData>\fiducial\settings.json` holds what only an administrator may decide: the approved folders (`bus.fs_roots`) and the destinations that data may be sent to.
- By default, an ordinary user may create folders in the `ProgramData` folder `[unverified]`. A program that runs as the user, an agent included, could then make `fiducial` first and approve folders for itself.
- Until there is a check, the file is not read on Windows (`machine_settings_file`), so nobody can use a project folder there.
- D-048 limits the exception to "only the Windows token-file security", and its rule 4 asks for a decision for anything more.
- `fid-ctrl-acl` is on layer `services`. The readers are `fid-store` (`model`) and `fid-bus` (`engine`), which may not depend on it. It depends on no crate of the workspace.

## Options

| Option | For | Against |
|---|---|---|
| A: one more safe function in `fid-ctrl-acl`, over the `ffi::security` that is there | No new `unsafe`, no new Win32 call; the check runs on an open handle | The exception serves a second purpose; the crate moves to a lower layer |
| B: a second shim crate for `fid-store` | Each purpose has its own crate | The same `unsafe` code twice, and a second exception |
| C: stay closed on Windows | Nothing to review | No project folder can be used on Windows |
| D: trust the installer to create the folder | No code | Nothing notices a folder that somebody else made first, or a copy of `fid` without an installer |

## Proposal

Option A.

1. **`unsafe` code: none is added.** `mod ffi` stays as it is. The check uses `ffi::security`, which copies the owner and the access list of an open handle (`GetSecurityInfo`, `IsValidSid`, `GetLengthSid`, `GetAce`, `LocalFree`).
2. **One new safe function** in `fid-ctrl-acl`: `check_admin_only(handle: &File) -> io::Result<Access>`, for a file and for a folder. It gives `Access::OwnerOnly` only if
   - the owner is BUILTIN\Administrators (S-1-5-32-544) or LocalSystem (S-1-5-18), and not merely the process user, which is where it differs from `check_dir_private`;
   - there is an access list, and every entry that applies to the object itself is a plain allow or deny entry;
   - every allow entry for anyone else grants no right to write, add, delete, or change attributes, permissions or owner (the rights in `DIR_WRITE_RIGHTS`, which have the same bits for a file).

   Everything else, an error included, is a refusal.
3. **The caller** is `machine_settings_file` in `fid-store`. It opens the folder `fiducial` and then the file with std (`FILE_FLAG_OPEN_REPARSE_POINT`, and `FILE_FLAG_BACKUP_SEMANTICS` for the folder), refuses either if it is a link or a junction, and checks both handles. A file that does not exist, in a folder that passes or does not exist either, means "no settings", as on the other systems.
   - Reading by path after the check is accepted: whoever can replace the file or the folder after both have passed is an administrator, as long as `ProgramData` itself lets nobody else delete what is in it.
4. **Layer.** `fid-ctrl-acl` moves from `services` to `model`. That adds no dependency to it.
5. **D-048, rule 1** then reads "the token file, and the check of the machine settings file and its folder". Its other rules and the gate stay. The reason in `lint-exceptions.toml` names both uses.
6. **For the administrator.** A folder made in `ProgramData` inherits the right of users to add files to it `[unverified]`, so it does not pass as it is. The refusal names the file and what is wrong with it, and `docs/cli/first-project.md` gives the `icacls` command that sets the rights.

## Tests

They run on the Windows job of CI only; nobody has run them when this is written.

- A folder or file that an ordinary user owns is refused, also when the access list is right.
- A folder and file owned by Administrators, where users may only read, are accepted.
- The same with one more entry that lets users write, add or delete: refused.
- No access list (null DACL): refused.
- A link or a junction as the folder or as the file: refused, also when its target passes.
- No file in a good folder: no settings, and no refusal.

## Consequences

- Windows gets project folders and destinations through the same settings file as Linux and macOS.
- An administrator has to set the rights of one folder once. The installer can do that later (`PLAT.DEPLOY`).
- `fid-store` gets a Windows-only dependency on `fid-ctrl-acl`.
