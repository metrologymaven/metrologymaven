# Threat model

What could go wrong with Metrology Maven on purpose, and what answers it. Report a vulnerability as
[SECURITY.md](../../SECURITY.md) says, not here and not in a public issue.

**State: first draft.** The maintainers wrote it. Nobody from outside has reviewed it, and no
release exists yet.

## What is protected

- **Results:** values, decisions and the journal of how they came about.
- **Data:** parts, drawings and measurements of the user, some of them under export control.
- **Machines and people:** whatever a measuring machine can hit.
- **Keys:** those that sign results and those that sign releases.

## Boundaries

```text
 files, drawings      AI agent          another program        device, machine
        |                 |                    |                      |
   [ readers ]      [ MCP server ]     [ control channel ]     [ driver host ]
        |                 |                    |                      |
        +-----------------+---------+----------+----------------------+
                                    |
                     [ command bus: who may do what ]
                                    |
                        [ journal, project store ]
                                    |
                       [ signed packages, releases ]
```

Each line that enters a box from above is a boundary: what comes over it is not trusted. All ways in
end at the command bus, which decides by who calls and by what the command can do.

## How to read the register

- **Controls** are requirements of the spec, and most are not built yet. On 2026-12-15, 19 of the 31
  spec nodes named here were not marked as built, among them every one for plugins, driver hosts,
  motion and its approval, and the build and supply chain. A node that is built names its crates in
  `built_in`.
- **Residual risk** is what is left when all controls of the entry are in place, in the judgement of
  the maintainers. Until a control is built, the risk is higher than stated. `low`: needs a fault in
  the program itself. `medium`: a person can be misled, or somebody who is trusted can do it. `high`:
  possible with the controls in place; such an entry links an issue.
- **Every area has an entry.** `cargo xtask qual threat check` fails if one is missing, or if a
  requirement that an entry names does not exist.
- **A gap that is known:** nothing in the spec says how the code of a dependency is looked at before it
  is used. The lock file fixes which code it is and the licences are checked, but neither finds code
  that does harm. There is no entry for this, because there is no control to name.
- **Not in the register:** a program that already runs with the rights of the user. It can do what the
  user can, so nothing in this program can stop it.
