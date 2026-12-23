# The first ten minutes: what stands in the way

A person who does not know us gets a package and wants a first report. This page lists what stops or slows that
person, and what became of it. State of 2026-12-23. What only the owner can do has its steps in the
[owner's list](first-release-owner-list.md).

## What was tried

`packaging/linux/first-ten.sh`, `packaging/macos/first-ten.sh` and `packaging/windows/first-ten.ps1` do what
[the installation page](../deploy/install.md) and [the first report](../cli/first-report.md) say, with a new account
without administrator rights: install, find the program in a new terminal, 22 commands to the PDF, compare a scan and
label its largest deviation ([the steps](../../packaging/scan/page.md)), update, go on in both projects, remove the program. No network at any point. The folder has a blank, an umlaut and, on Linux and macOS,
Chinese characters; on Windows the name of the account has them.

| System | Result | To the first report |
|---|---|---|
| Ubuntu 24.04 and 26.04, Fedora 43 (containers) | passed | 9 s |
| macOS 15 | passed | 12 s |
| Windows Server 2025 | passed | 38 s |

The seconds are those of the machine. A person also reads and types; nobody has been watched doing it.

Run 51290496783 of the `packages` workflow. On Linux the update was also tried from a package of the shared version
c2fbdc2a5 to one of f450c4d70, a few hours apart: the older project is read, reported again and undone.

The scan came later, and has been tried on Linux only (Ubuntu 24.04, Fedora 43). It found that **f450c4d70 does not read
a project with labels on a comparison that an older development version made**: no report and no scan command works in it. That is to be
repaired. In CI both versions are built from the same commit, so the walk also opens the
[projects kept from older versions](../../packaging/scan/older) with the newer one.

## Repaired

- **Ubuntu: a new terminal did not know `fid`.** The folder `~/.local/bin` is looked for at a login only. The installer now
  prints a line for the open terminal, and the page says to log out and in.
- **macOS: no terminal ever knew `fid`.** The note in the package now has a line to type once.
- **macOS: an update was a removal and a new installation**, both typed. Now the lines that install also update, and the
  old version stays if the new one does not start. Tried in `sh` and `zsh` on Linux, on a Mac not yet.
- **Windows: the pages did not say that the `.zip` puts nothing in the `PATH`.**
- **Windows: `fid doctor` found no screen on a computer just switched on.** It now waits longer and says so.

## Still in the way, the worst first

| What the person meets | System | Who can end it |
|---|---|---|
| **There is nothing to download.** No release, no page with files | all | owner: items 1, 2, 4 and 8 |
| **An administrator has to write a settings file by hand**, in JSON, before the first project. In many companies that is a ticket and a day | all | us: own folders without an administrator (D-131) |
| **The system warns of an unknown program.** Windows says of the package: not signed, from the internet. The check of macOS (`spctl`) rejects the program | Windows, macOS | owner: items 1 and 2 |
| **The app opens nothing** when it is started from the menu | all | us: the start screen exists on a branch of its own and is not in the shared version yet |
| **There is no app for the Mac**: the licence texts of 13 libraries are missing, 12 of the project objc2 and one, `dispatch`. All say MIT; whether their projects have the text was not looked at | macOS | owner: item 10 |
| **Long numbers are copied by hand.** Many commands of the first report need an ID out of an answer before them | all | us: not planned yet; the app makes it unnecessary |

## Not known

- **What a person at the screen sees of these warnings, and whether they get past them.** On the Mac the program started all
  the same, with the mark of a browser on it. But nobody was logged in at the screen there, so this proves nothing for a
  real Mac. The window of Windows was not seen at all, since the installation ran without one. Needs a real computer of
  each: item 12.
- **Windows 10 and 11.** Windows Server stands in for them.
- **macOS 26**, for the ten minutes. The other tests of the packages passed there.
- **A project that is months old.** The formats have not been apart for longer than a few hours.
- **Whether a person understands the pages.** Somebody who measures parts and has not seen `fid` should try, with one of
  us watching and saying nothing.
