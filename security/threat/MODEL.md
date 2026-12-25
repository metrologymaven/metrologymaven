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

## Register

| ID | Area | Residual risk |
|---|---|---|
| TM-001 | MCP servers and tools | medium |
| TM-002 | MCP servers and tools | low |
| TM-003 | Control channel | low |
| TM-004 | Plugins and WASM components | medium |
| TM-005 | Plugins and WASM components | low |
| TM-006 | Driver hosts | medium |
| TM-007 | File and CAD import | medium |
| TM-008 | File and CAD import | low |
| TM-009 | Motion and its approval | medium |
| TM-010 | Signing keys | medium |
| TM-011 | Signing keys | medium |
| TM-012 | Build and supply chain | medium |
| TM-013 | Journal and local administrators | medium |
| TM-014 | Export-controlled data | medium |

### TM-001: MCP servers and tools

- **Boundary:** Text of a file, drawing or device, to the AI agent that reads it
- **Threat:** A part name, a drawing note or a device message holds an instruction. The agent takes it for one from its user and calls tools.
- **Controls:**
  - Text from outside is marked as data in each result, and it cannot close its own marking. (`REQ-AUTO.MCP.TAINT-001`, `REQ-AUTO.MCP.TAINT-002`, `REQ-AUTO.MCP.TAINT-003`, `REQ-AUTO.MCP.TAINT-004`)
  - There is no tool that starts motion, signs or administers. A tool that only files a request for a person says so. (`REQ-AUTO.MCP.PROJ-002`, `REQ-AUTO.MCP.PROJ-003`, `REQ-AUTO.MCP.PROJ-004`)
  - An agent that wants to send a file only files a request. The file is sent when a person approves it. (`REQ-CORE.BUS.POL.EGRESS-002`)
- **Residual risk:** medium
- **Owner:** maintainers

### TM-002: MCP servers and tools

- **Boundary:** An AI agent to the rights of the person it works for
- **Threat:** An agent gives itself the name or the rights of a person, so that its work passes as approved.
- **Controls:**
  - What a client says about itself is text and decides nothing. A person is confirmed on the desktop or by the operating system, and that is journaled. (`REQ-CORE.BUS.PRIN-007`, `REQ-CORE.BUS.PRIN-009`, `REQ-CORE.BUS.PRIN-011`)
  - Each tool call runs with the agent as its principal. (`REQ-AUTO.MCP.PROJ-005`)
- **Residual risk:** low
- **Owner:** maintainers

### TM-003: Control channel

- **Boundary:** Another user of the same computer, or the network, to the running app
- **Threat:** It connects to the port of the app and sends commands, or it stands in for the app and waits for a client to tell it the secret.
- **Controls:**
  - The app listens on loopback only, with bounded messages and connections. (`REQ-AUTO.CTRL.WIRE-001`, `REQ-AUTO.CTRL.WIRE-003`, `REQ-AUTO.CTRL.WIRE-006`)
  - Both sides prove that they know a secret from a file that only the user can read. The secret is never sent, and each start makes a new one. (`REQ-AUTO.CTRL.AUTH-001`, `REQ-AUTO.CTRL.AUTH-002`, `REQ-AUTO.CTRL.AUTH-003`, `REQ-AUTO.CTRL.AUTH-004`, `REQ-AUTO.CTRL.AUTH-005`, `REQ-AUTO.CTRL.AUTH-006`)
- **Residual risk:** low
- **Owner:** maintainers

### TM-004: Plugins and WASM components

- **Boundary:** Code of a plugin to the project, the files and the network of the user
- **Threat:** A plugin does something else than it says: it reads other files, sends data or changes results.
- **Controls:**
  - A plugin can do only what its manifest declares and the user granted. A refusal is journaled. (`REQ-ECO.SDK.ISO-001`, `REQ-ECO.SDK.ISO-005`)
  - The user sees who signed a package and has to confirm one that nobody known signed. A wrong signature is refused. (`REQ-ECO.SDK.SIGN-001`, `REQ-ECO.SDK.SIGN-002`, `REQ-ECO.SDK.SIGN-003`)
- **Residual risk:** medium
- **Owner:** maintainers

### TM-005: Plugins and WASM components

- **Boundary:** A WASM component that reads files or models a sensor, to the engine
- **Threat:** A component runs without end, takes all memory or reaches out of its sandbox.
- **Controls:**
  - A component gets no files, network, clock or random source. Its time and memory are limited, and only a component on the allowlist is loaded. (`REQ-HAL.HOST.WASM-001`, `REQ-HAL.HOST.WASM-002`, `REQ-HAL.HOST.WASM-004`)
- **Residual risk:** low
- **Owner:** maintainers

### TM-006: Driver hosts

- **Boundary:** The process that runs a device driver, on this or another computer, to the engine
- **Threat:** A changed driver is started, or a foreign host connects, and reports false measurements.
- **Controls:**
  - A driver on this computer is started only if its signature and digest are on the allowlist. A host on another computer has to report such a digest, for which there is only its word. If a driver crashes, the engine goes on. (`REQ-HAL.HOST.SUPER-001`, `REQ-HAL.HOST.SUPER-002`, `REQ-HAL.HOST.SUPER-005`)
  - Only an administrator installs a driver, never through MCP, and the digest of the package is journaled. (`REQ-HAL.HOST.PKG-002`, `REQ-HAL.HOST.PKG-003`)
  - A host on another computer is accepted only with the key that was pinned when it was paired. (`REQ-HAL.HOST.PROTO-004`)
- **Residual risk:** medium
- **Owner:** maintainers

### TM-007: File and CAD import

- **Boundary:** A file from a customer or supplier to the reader in the app
- **Threat:** A damaged or made-up file makes a reader crash, take all memory or run code.
- **Controls:**
  - The CAD reader of a third party runs in a process of its own, with limited memory and time, and its messages are checked. (`REQ-IO.CAD.WORKER-002`, `REQ-IO.CAD.WORKER-004`)
  - Each reader of our own is tested with random input, and a crash or too much memory stops the build. (`REQ-IO.CORP.FUZZ-001`, `REQ-IO.CORP.FUZZ-003`)
- **Residual risk:** medium
- **Owner:** maintainers

### TM-008: File and CAD import

- **Boundary:** The name of a file in a call, to the files of the user
- **Threat:** A command is given a path that leads out of the approved folders, for example over a link.
- **Controls:**
  - A name is resolved with all links, and what is not inside an approved folder is refused. Nothing is overwritten. (`REQ-CORE.BUS.POL.FS-002`, `REQ-CORE.BUS.POL.FS-003`, `REQ-CORE.BUS.POL.FS-005`, `REQ-CORE.BUS.POL.FS-006`)
- **Residual risk:** low
- **Owner:** maintainers

### TM-009: Motion and its approval

- **Boundary:** An agent or a program to a machine that moves
- **Threat:** A run is started or resumed without a person at the machine, or with an approval that was given for something else.
- **Controls:**
  - No MCP tool starts, continues or resumes motion. The approval is bound to the digests of program, plan, machine and setup, and the machine side checks it itself. (`REQ-CMM.EXEC-001`, `REQ-CMM.EXEC-002`, `REQ-CMM.EXEC-003`, `REQ-CMM.EXEC-005`, `REQ-CMM.EXEC-006`)
  - An approval counts only with the signature of a person who was verified by a key that is enrolled on the machine side. (`REQ-CMM.EXEC.AUTHN-001`, `REQ-CMM.EXEC.AUTHN-002`, `REQ-CMM.EXEC.AUTHN-003`, `REQ-CMM.EXEC.AUTHN-005`)
  - After a hold, only an act of a person at the machine resumes the run. (`REQ-CMM.EXEC.DRIVE-005`)
- **Residual risk:** medium
- **Owner:** maintainers

### TM-010: Signing keys

- **Boundary:** The release key to everybody who can change the build
- **Threat:** Somebody signs a changed program as a release of the project.
- **Controls:**
  - The key is available only after a person in the approver role has approved, and only for the files that were approved. It is never written to a disk or log. (`REQ-ECO.REL.SIGN.CUSTODY-001`, `REQ-ECO.REL.SIGN.CUSTODY-002`, `REQ-ECO.REL.SIGN.CUSTODY-003`, `REQ-ECO.REL.SIGN.CUSTODY-004`, `REQ-ECO.REL.SIGN.CUSTODY-007`)
  - The public keys are listed with their dates, and the old key signs the change to a new one. (`REQ-ECO.REL.SIGN.GUIDE-001`, `REQ-ECO.REL.SIGN.GUIDE-002`)
- **Residual risk:** medium
- **Owner:** maintainers

### TM-011: Signing keys

- **Boundary:** The signing key of a user to other programs of the same computer
- **Threat:** A program copies the key and signs results in the name of the user.
- **Controls:**
  - Only an administrator creates a key, never through MCP. The journal names the key and whether it is in hardware, and holds no key material. (`REQ-TRUST.SIGN.KEYSTORE.CMDS-001`)
  - On Linux a key on a token cannot be taken out of it, and a key in software is stored encrypted. (`REQ-TRUST.SIGN.KEYSTORE.LINUX-001`, `REQ-TRUST.SIGN.KEYSTORE.LINUX-002`)
  - On Windows the system refuses to export the key. A P-256 key is in hardware where there is some. (`REQ-TRUST.SIGN.KEYSTORE.WIN-001`, `REQ-TRUST.SIGN.KEYSTORE.WIN-002`)
  - On macOS the system refuses to export the key, and each use needs the user to be there. A P-256 key is in hardware where there is some. (`REQ-TRUST.SIGN.KEYSTORE.MAC-001`, `REQ-TRUST.SIGN.KEYSTORE.MAC-002`, `REQ-TRUST.SIGN.KEYSTORE.MAC-003`)
- **Residual risk:** medium
- **Owner:** maintainers

### TM-012: Build and supply chain

- **Boundary:** Code and tools of others to the build of the project
- **Threat:** A build action or a pull request brings in code that ends up in a release.
- **Controls:**
  - Build actions of others are named by the full hash of a commit, and what the build of a fork has cached never gets into the build of the project. (`REQ-ECO.CI.WF.CALL-001`, `REQ-ECO.CI.WF.CALL-005`)
  - The build of a pull request from a fork has no secrets and cannot write. (`REQ-ECO.CI.WF-004`)
  - Anybody can build a release again from the published recipe and compare. (`REQ-ECO.REL.REPRO-004`)
- **Residual risk:** medium
- **Owner:** maintainers

### TM-013: Journal and local administrators

- **Boundary:** The administrator of a computer to the record of what was measured
- **Threat:** Somebody with full rights changes or removes entries of the journal, or writes a new journal in its place.
- **Controls:**
  - Each entry holds the hash of the one before it, and the check computes every hash again. (`REQ-TRUST.CHAIN.LINKS-001`)
  - A signature, an export and a close make a checkpoint of the journal. (`REQ-CORE.JRN.CHAIN.CKPT-001`)
  - The check compares the journal with the checkpoints that it is given, so one that is kept elsewhere shows a change. (`REQ-TRUST.CHAIN.CKPT-001`, `REQ-TRUST.CHAIN.CKPT-002`)
- **Residual risk:** medium
- **Owner:** maintainers

### TM-014: Export-controlled data

- **Boundary:** A project with export-controlled data to an AI service or another computer
- **Threat:** Geometry or results leave the computer through an agent, or with a file that is sent.
- **Controls:**
  - The policy has to say that the geometry, points and journal of a project with such a tag are not given to MCP unless an administrator has allowed it. No requirement says yet that the program enforces this. (`REQ-QUAL.CRA-007`)
  - A file is sent only with the approval of a person for this file and this destination, which has to be configured. Only a running command of the right class may open a connection. (`REQ-CORE.BUS.POL.EGRESS-001`, `REQ-CORE.BUS.POL.EGRESS-002`, `REQ-CORE.BUS.POL.EGRESS-003`, `REQ-CORE.BUS.POL.EGRESS-004`)
- **Residual risk:** medium
- **Owner:** maintainers
