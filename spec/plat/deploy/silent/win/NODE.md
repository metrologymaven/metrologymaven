---
id: PLAT.DEPLOY.SILENT.WIN
title: Silent-install contract file and Windows MSI install, upgrade and uninstall test
level: 4
parent: PLAT.DEPLOY.SILENT
kind: task
status: leaf
phase: P1a
size: M
owners: []
claimed_by:
built_in: [fid-xtask]
satisfies: [REQ-PLAT.DEPLOY.SILENT-001, REQ-PLAT.DEPLOY.SILENT-002, REQ-PLAT.DEPLOY.SILENT-003, REQ-PLAT.DEPLOY.SILENT-004, REQ-PLAT.DEPLOY.SILENT-005, REQ-PLAT.DEPLOY.SILENT-007]
covers: []
depends_on: []
uses_artifacts: [ECO.REL.PKG.WIN, PLAT.DEPLOY.MCONF, PLAT.MATRIX.CI, PLAT.MATRIX.FILE]
side_effect: R0
determinism: N
cli: []
mcp: []
journal: []
updated: 2026-12-22
---

# PLAT.DEPLOY.SILENT.WIN: MSI contract and test

## Purpose

Publishes the silent-install contract that ECO's Windows MSI must meet (public properties, exit codes, logging) as a machine-readable file, and proves it on every release on each Tier 1 Windows version: silent machine-wide install, upgrade from the previous release, and uninstall that leaves user data and the managed policy file untouched.

## Scope

**In:**
- `platform/silent-contract.toml`: MSI public properties `INSTALLDIR` and `FID_SHORTCUTS` (`0`/`1`), the same in the MSI of every program (D-117); exit codes; log rule; a `[unix]` table read by `PLAT.DEPLOY.SILENT.UNIX`
- `docs/deploy/silent-install.md` Windows section generated from the contract
- CI job `<winver>-silent-msi` per Tier 1 Windows row: install, verify, upgrade, verify, uninstall, verify

**Out** (and which node owns it instead):
- Building the MSI (`ECO.REL.PKG.WIN`)
- Linux and macOS (`PLAT.DEPLOY.SILENT.UNIX`)
- Per-user installs (`PLAT.DEPLOY.NOADMIN`)

## Requirements

- **REQ-PLAT.DEPLOY.SILENT.WIN-001** The contract shall state exit codes 0 (success), 3010 (success, restart required), 1603 (fatal error) and 1618 (another install in progress) [unverified: Windows Installer code meanings], and the test shall fail on any other code for the success path.
- **REQ-PLAT.DEPLOY.SILENT.WIN-002** When the MSI is run with the quiet switch and the log switch to a given path, the test shall check that no window was created by the installer process tree and that the log file exists, is non-empty and contains the product version.
- **REQ-PLAT.DEPLOY.SILENT.WIN-003** When the MSI of an app is run with `INSTALLDIR` and `FID_SHORTCUTS=0`, the test shall check that the program is installed in a folder of its own below that folder and nowhere else and that no shortcut was created; when it is run without `FID_SHORTCUTS`, that one shortcut was created and that the uninstall removes it.
- **REQ-PLAT.DEPLOY.SILENT.WIN-004** When the previous release's MSI is installed, a fixture project and user settings are created, and the current MSI is then installed silently, the test shall check exit code 0 or 3010, the new version, and byte-identical project and settings files.
- **REQ-PLAT.DEPLOY.SILENT.WIN-005** After silent uninstall, the test shall check that the program's folder, `INSTALLDIR` when nothing else is in it, and the MSI's registry keys are gone and that user projects, user settings and `%ProgramData%\Fiducial\policy.toml` are byte-identical to before.
- **REQ-PLAT.DEPLOY.SILENT.WIN-006** The job shall run on every effective Tier 1 Windows row of the support matrix and be release-blocking.
- **REQ-PLAT.DEPLOY.SILENT.WIN-007** When two programs are installed from their MSIs and one is removed, with the usual folder and with the same `INSTALLDIR` for both, the test shall check that the other still runs, that its installed files are intact, and that user projects, user settings and the settings and policy of the machine are byte-identical to before (D-117).

## Acceptance criteria

- **AC-1** Given the release-candidate MSI and the previous release's MSI, when the job runs on each Tier 1 Windows runner, then all phases pass, with two programs of which one is removed first.
- **AC-2** (error path) Given fixture MSI `fixtures/plat/deploy/msi-shows-dialog` that opens a dialog, then the job fails with `UiShown`.
- **AC-3** (error path) Given a fixture MSI whose uninstall deletes the policy file, then `PolicyFileRemoved`.
- **AC-4** Given `platform/silent-contract.toml`, when `xtask plat-deploy silent-contract --check` runs, then it validates and the generated doc matches the committed one.

## Design

- **Registry command(s):** none; CI tooling (`xtask plat-deploy silent-msi`, `xtask plat-deploy silent-contract --check`).
- **Data structures:** `SilentContract { schema_version, msi: MsiContract { properties, exit_codes, log_switch }, unix: UnixContract }`.
- **Algorithm:** snapshot user data and policy file digests → `msiexec /i <msi> /qn /l*v <log> <props>` [unverified exact switches] → watch window creation → verify → repeat for upgrade and `/x` uninstall.
- **Errors:** `ExitCode`, `UiShown`, `LogMissing`, `WrongApps`, `ShortcutCreated`, `DataChanged`, `PolicyFileRemoved`, `Leftovers`.
- **Determinism:** N.
- **Performance budget:** under 15 minutes per runner [unverified].
- **Crate:** `xtask` (module `plat_deploy_silent`).

## Test fixtures

Fixture MSIs built in CI from tiny test sources (one shows a dialog, one deletes the policy file); a fixture project and settings file. Licensed with the code.

## Build prompt

> Write `platform/silent-contract.toml` (schema 1): MSI properties INSTALLDIR and FID_SHORTCUTS (0/1), one MSI per program (D-117); exit codes 0, 3010, 1603, 1618; log switch; and a `[unix]` table with per-OS unattended commands and the same exit/log rule. Add `xtask plat-deploy silent-contract --check` (validate and regenerate the Windows section of `docs/deploy/silent-install.md`) and `xtask plat-deploy silent-msi --msi <new> --previous <old>` that runs quiet install with logging, subset/shortcut checks, upgrade over the previous release with fixture project and settings unchanged, and uninstall leaving user data and `%ProgramData%\Fiducial\policy.toml` intact, failing on any window created by the installer tree. Emit job entries per effective Tier 1 Windows row (release-blocking). Tests: AC-1..AC-4. Constraints: CONSTITUTION §8; tooling reads artifacts only. Commit: `feat(xtask): silent MSI contract and test`.

## Open questions

- As built: the test is `packaging/windows/silent.ps1`, not a subcommand of `xtask`; it gets the commands, options and exit codes from `cargo xtask plat-deploy silent-contract --msi-json`. `silent-jobs` lists the jobs `windows-<version>-x86_64-silent-msi` in the form of `plat-matrix jobs`; the release workflow that lets them block a release does not exist yet.
- As built: a window counts when its process is `msiexec` or was started by it, looked for every 50 ms. The test with a package that shows one proves that the machine can show it.
- Passed on 2026-12-22 on Windows Server 2025 and 2022, which stand in for Windows 11 and 10 (`platform/ci-runners.toml`). Exit codes 3010 and 1618 are from the documentation of Windows Installer and were not seen [unverified].
- Without `INSTALLDIR`, an upgrade goes to the usual folder also when the version before was elsewhere [unverified: not in the test]. An uninstall finds the folder by itself, as long as what it undoes names a folder with files of the package: Windows Installer takes the others for the usual ones. That is why the entry in `PATH` is the folder of the program (`BinDir`).

## Children

_Leaf: none._
