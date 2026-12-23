---
id: D-133
title: No commands of their own for the display units
status: accepted
raised_by: I18N.UNITS.CMD
blocks: []
decide_by:
updated: 2026-12-23
---

# D-133: No commands of their own for the display units

**Status: ACCEPTED 2026-12-23** under [D-052](D-052-autonomous-zero-human-bottlenecks.md) by the coordinating agent.

## Question

Does the program need `locale.list_display_units@1` and `locale.show_display_units@1`, as the node I18N.UNITS.CMD planned?

## Context

The units are ordinary settings of a user. `settings.list_values@1` with the prefix `units.` gives each of them with its value, the scope that the value comes from, its default, the scopes that may set it, and what a file says that is not used.

## Options

| Option | For | Against |
|---|---|---|
| A. **Drop both commands** (chosen) | One place that says what holds; nothing that can contradict it | No read lists the units that could be chosen |
| B. Build them | A list of the possible units for a settings page | Two more tools in the list of every assistant, and the same answer in a second form |

## Decision

Option A. The node is removed.

- What REQ-I18N.UNITS.CMD-002 asked for, the unit in force and the scope it comes from, `settings.list_values@1` gives.
- REQ-I18N.UNITS.CMD-001, a read that lists all kinds of quantities with their possible units, is given up. A value that is no such unit is refused by `settings.set_value@1`, and the help of the command line names the units that can be chosen.
- REQ-I18N.UNITS-001 stays satisfied by I18N.UNITS.PREF and I18N.UNITS.PRESET.

## Consequences

If the settings page of the app needs the possible values of a setting, they belong in the answer of `settings.list_values@1`, for every setting and not for the units alone (CORE.STO.SET).
