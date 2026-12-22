---
id: D-117
title: How an administrator chooses which programs a silent Windows install brings
status: accepted
raised_by: PLAT.DEPLOY.SILENT.WIN
blocks: []
decide_by:
updated: 2026-12-22
---

# D-117: How an administrator chooses which programs a silent Windows install brings

## Question

`PLAT.DEPLOY.SILENT` asked for a property of the Windows installer that names the set of apps to install. The package plan makes one `.msi` per program. Which of the two stays?

## Context

It blocked `PLAT.DEPLOY.SILENT.WIN`: with one program in a package, a property that names apps has nothing to choose from.

## Options

| Option | For | Against |
|---|---|---|
| A. One `.msi` per program, chosen by which files are rolled out | Each program is updated and removed alone; software distribution tools work with packages; built and tested already | Several files for several programs |
| B. One `.msi` with all apps and a property | One file | Every update brings all programs; a second kind of package; removing one app means a changed install |

## Recommendation

A.

## Decision

**A**, decided on 2026-12-22 under D-052 by the coordinating agent, for the project.

- One `.msi` per program, as `ECO.REL.PKG.PLAN` has it. Which programs a computer gets is chosen by which `.msi` files are rolled out. There is no property for it.
- Two properties are the same in every `.msi`: `INSTALLDIR`, the folder below which each program gets a folder of its own, and `FID_SHORTCUTS` (`1`, the default, or `0`), whether an app gets an entry in the Start menu. A program for the command line has none, so for it the second one changes nothing.
- The installer does not remember them: a rollout gives the same ones again when it upgrades.
- Two programs never share a folder, also with the same `INSTALLDIR`: the name of the program is always added below it.
- Removing one program leaves the others and all settings working.

Changed with this: REQ-PLAT.DEPLOY.SILENT-003, REQ-PLAT.DEPLOY.SILENT.WIN-003 and the design of `PLAT.DEPLOY.SILENT.WIN`.
