# Installing the command line

This page covers `fid`, the command line, and `fid-verify`, which only checks result packages. There is also
[a first app with a window](#the-app-with-a-window).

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
Ubuntu versions and on macOS 15 and 26. Windows 10 and Windows 11 themselves have not been tried yet.

You need no administrator rights: the `.msi` on Windows and the `.tar.gz` on Linux and macOS install for you
alone.

There is also an `.rpm`. It is tested on Fedora 43, which is not a supported system. No installer uses the
network.

## For yourself, without administrator rights

**Windows.** Open the `.msi`. It installs below `%LOCALAPPDATA%\Programs\Fiducial` and adds the program to
your `PATH`; open a new terminal to use it. Remove it under Settings, Apps. The `.zip` does none of that: unpack it where
you like and start `bin\fid.exe` in it with its whole path; to remove it, delete the folder.

**Linux.** Unpack the `.tar.gz` and run `./install.sh` in the new folder. The program goes to
`~/.local/share/fiducial/app`, with a link in `~/.local/bin`. After the first installation, log out of the computer and
in again; until then a terminal may not know the name `fid`. If you don't want to wait, type the line that the script
prints after `For this terminal:`. With another shell than bash, such as zsh or fish, add `~/.local/bin` to its `PATH`
yourself. Run the script of a newer version to upgrade; an
older one stops unless you add `--downgrade`. If an upgrade fails, for example because the disk is full, the
old version stays. The last line it prints names the script that removes the program again.

**macOS.** Unpack the `.tar.gz` and follow `docs/INSTALL.md` in it: its commands copy the program to
`~/.local/opt`, link it in `~/.local/bin`, and tell the terminal once to look there. Open a new terminal then. The same
commands of a newer version upgrade it.

## For everybody on the computer

| System | Install | Remove |
|---|---|---|
| Windows | `msiexec /i <file>.msi ALLUSERS=1 MSIINSTALLPERUSER=""` | Settings, Apps |
| Ubuntu | `sudo dpkg -i <file>.deb` | `sudo dpkg -r metrologymaven-fid` |
| Fedora | `sudo rpm -i <file>.rpm` | `sudo rpm -e metrologymaven-fid` |

To install on many computers with nobody there to answer, with exit codes and logs, see
[Installing without anybody at the computer](silent-install.md).

An upgrade or removal leaves your projects and settings alone. That includes the settings file of the
computer, if an administrator made one: it stays after the program is removed. Delete it by hand if you no
longer need it.

## The app with a window

Metrology Maven Inspect compares scanned parts with their nominal shape (3MF). It is new and cannot do much
yet: it reads no STEP, IGES or STL files, and it opens no project by a double click.

**Wait with it: this version has no start screen yet.** Its entry in the menu is there, but a click on it opens
nothing. That is planned for the next version.

| System | File | Its entry is in |
|---|---|---|
| Windows | `metrologymaven-inspect-….msi` | Start menu |
| Ubuntu | `sudo apt install ./metrologymaven-inspect-….deb` | menu of programs |
| Fedora | `sudo dnf install ./metrologymaven-inspect-….rpm` | menu of programs |
| Linux, for yourself | `.tar.gz`: unpack and run `./install.sh` | menu of programs |
| macOS | `.dmg`: open it and drag the app to Applications | Applications |

On Linux use `apt` or `dnf`, not `dpkg` or `rpm`: they also fetch the libraries that the window needs. With the
`.tar.gz` the app says which one is missing. No graphics card is needed.

The app needs a folder for projects, which an administrator allows once for the computer:
see [step 2 of the first report](../cli/first-report.md#2-allow-two-folders-once-as-administrator).

## The licences of the software in it

Every program contains software of others. `THIRD-PARTY.txt` lists it with the full texts, next to our own licences:

- **Windows:** in the folder of the program, for example `%LOCALAPPDATA%\Programs\Fiducial\fid\licences`.
- **Ubuntu and Fedora:** `/opt/metrologymaven/fid/licences`.
- **Linux and macOS, from the `.tar.gz`:** the folder `licences` in what you unpacked and in the installed program.
- **The app on macOS:** right-click it in Applications, choose Show Package Contents, then `Contents/Resources/licences`.

## Check the computer and the install

```sh
fid doctor
fid doctor --check-install
```

`fid doctor` says whether the computer is supported and strong enough. With `--check-install` it also
compares every installed file with the list the package came with. Nothing is sent anywhere. To get help, save
the report with `fid doctor --json` and pass the file on: your name, the computer's name and your folders are
left out. `fid doctor --help` lists the exit codes.

## Next

[From installation to the first report](../cli/first-report.md) goes on from here: it allows a folder for your
projects, which takes an administrator once, and measures a first part.
