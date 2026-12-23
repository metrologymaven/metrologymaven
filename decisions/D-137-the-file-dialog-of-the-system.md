---
id: D-137
title: The window opens the file dialog of the system and keeps to approved folders
status: accepted
raised_by: VIZ.SHELL.DOCK.WINDOW
amends: [D-068]
blocks: []
decide_by:
updated: 2026-12-23
---

# D-137: The window opens the file dialog of the system and keeps to approved folders

## Question

A person who starts the program had to type `root:folder/file.3mf` to import a file, and could not get to a project that was not among the last eight. They expect the dialog that every other program has. May the window have it, and what happens with the path that it gives?

## Decision

1. The window opens the dialog of the operating system for files to import and for the folder of a project. It uses the crate `rfd` 0.17 (MIT) without its default features.
2. A path from the dialog becomes a handle of an approved folder at once (`fid_compose::Places`). It goes to no command, no journal, no message and no log. Commands still take handles only and check them themselves; the dialog gives no right that the approved folders do not give.
3. What lies outside every approved folder is not read. The window says so with the name of the file or folder, without its place, and names the approved folders. When a command to approve an own folder exists, that message leads to it.
4. The lists of the window stay: of the projects in the approved folders, and of the files (`import.list_files@1`). Where the system has no dialog the window says so and goes on with them.

## Why `rfd`

- On Windows and macOS it calls the dialog of the system. On Linux it asks the desktop portal through `libdbus`, which it loads when it is there. So it brings in neither `zbus` nor GTK, which D-068 and D-044 keep out.
- Version 0.18 needs Rust 1.92, and the workspace promises 1.89.
- It adds three packages to the lock file (`rfd`, and newer versions of `block2` and `objc2-app-kit` for macOS). All are MIT, Zlib or Apache-2.0.
- Dialogs of our own would need the right to list any folder of the computer.

## What was tested

With a stand-in for the dialog: one file, several files, none, a file outside the approved folders, a file of an unknown kind, a project folder, and a system without a dialog. The two walks through the real window run on Linux without a portal, where the window goes on with its own way.

Not tested: the dialog itself on Windows, macOS and a Linux desktop with a portal; nobody has seen it yet. `cargo deny` was not at hand here and runs in CI.
