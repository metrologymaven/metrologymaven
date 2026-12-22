# Installing the command line

This page covers `fid`, the command line, and `fid-verify`, which only checks result packages. The desktop
apps are not released yet.

**There is no release to download yet, and nothing is signed.** Until there is, a maintainer can build
the packages below with the `packages` workflow on GitHub (Actions, packages, Run workflow) and pass them
on. Windows and macOS warn about programs that are not signed.

Check a download first: see [VERIFY.md](../../VERIFY.md).

| System | Files |
|---|---|
| Windows 10 and 11, x86-64 | `.msi`, or `.zip` to unpack anywhere |
| Ubuntu 24.04 and 26.04, x86-64 | `.tar.gz` for yourself, `.deb` for everybody on the computer |
| macOS 15 and 26, Apple silicon | `.tar.gz` |

Automatic tests install and run the packages on Windows Server (standing in for Windows 10 and 11), on both
Ubuntu versions and on macOS 15. Windows 10, Windows 11 and macOS 26 themselves have not been tried yet.

You need no administrator rights: the `.msi` on Windows and the `.tar.gz` on Linux and macOS install for you
alone.

There is also an `.rpm`. It is tested on Fedora 43, which is not a supported system. No installer uses the
network.

## For yourself, without administrator rights

**Windows.** Open the `.msi`. It installs below `%LOCALAPPDATA%\Programs\Fiducial` and adds the program to
your `PATH`; open a new terminal to use it. Remove it under Settings, Apps.

**Linux.** Unpack the `.tar.gz` and run `./install.sh` in the new folder. The program goes to
`~/.local/share/fiducial/app`, with a link in `~/.local/bin`. Run the script of a newer version to upgrade; an
older one stops unless you add `--downgrade`. If an upgrade fails, for example because the disk is full, the
old version stays. The last line it prints names the script that removes the program again.

**macOS.** Unpack the `.tar.gz` and follow `docs/INSTALL.md` in it: its commands copy the program to
`~/.local/opt` and link it in `~/.local/bin`. To upgrade, remove the old version first.

## For everybody on the computer, unattended

| System | Install | Remove |
|---|---|---|
| Windows | `msiexec /i <file>.msi ALLUSERS=1 MSIINSTALLPERUSER="" /qn /norestart /l*v install.log` | `msiexec /x <file>.msi ALLUSERS=1 MSIINSTALLPERUSER="" /qn /norestart` |
| Ubuntu | `sudo dpkg -i <file>.deb` | `sudo dpkg -r metrologymaven-fid` |
| Fedora | `sudo rpm -i <file>.rpm` | `sudo rpm -e metrologymaven-fid` |

`msiexec` exits with 0 when it worked. With `/qn` it shows no window.

An upgrade or removal leaves your projects and settings alone. That includes the settings file of the
computer, if an administrator made one: it stays after the program is removed. Delete it by hand if you no
longer need it.

## Check the computer and the install

```sh
fid doctor
fid doctor --check-install
```

`fid doctor` says whether the computer is supported and strong enough. With `--check-install` it also
compares every installed file with the list the package came with. Nothing is sent anywhere. To get help, save
the report with `fid doctor --json` and pass the file on: your name, the computer's name and your folders are
left out. `fid doctor --help` lists the exit codes.

## Allow a folder for projects

`fid` opens projects only in folders that an administrator has approved, and the command line cannot change
that list. Write it into the machine settings file:

| System | File |
|---|---|
| Windows | `%ProgramData%\fiducial\settings.json` |
| Linux | `/etc/fiducial/settings.json` |
| macOS | `/Library/Application Support/fiducial/settings.json` |

```json
{
  "format": "fid-settings/1",
  "values": {
    "bus.fs_roots": [
      {"id": "work", "kind": "export", "path": "/srv/measurements"}
    ]
  }
}
```

`export` allows writing; a project in an `import` folder is never changed. Name a project in the folder
with `root:` and the `id`, and check it:

```sh
fid project list-stages --project root:work/bracket
```

**`fid` cannot create a project yet.** The command is planned as `fid project create-project`. Only the
Linux file has been tried with an installed program.
