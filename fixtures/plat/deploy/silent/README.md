Sources of four broken packages for the tests of unattended installs. Written for this project; same licence
as the code.

Built with `dpkg-deb` in a container by `packaging/linux/unattended.sh` (spec node PLAT.DEPLOY.SILENT.UNIX, AC-3
and AC-4):

- `deb-asks`: waits for an answer while it is installed.
- `deb-deletes-policy`: deletes `/etc/fiducial/policy.toml` when it is removed.

Built with the WiX Toolset 3 by `packaging/windows/silent.ps1` (spec node PLAT.DEPLOY.SILENT.WIN, AC-2 and AC-3):

- `msi/shows-window.wxs`: shows a window while it is installed; the program with the window is `window.cs`.
- `msi/deletes-policy.wxs`: deletes `%ProgramData%\Fiducial\policy.toml` when it is removed.
