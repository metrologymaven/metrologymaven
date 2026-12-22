---
id: D-077
title: The composition writes the session header with the first entry and a checkpoint at close
status: accepted
raised_by: AUTO.SURF.COMPOSE, CORE.PRJ.CONT.LIFE
blocks: []
decide_by: 2026-12-22
updated: 2026-12-22
---

# D-077: Session header and close checkpoint in the composition

**Status: ACCEPTED 2026-12-22, autonomous under founder delegation and D-052.**

## Question

REQ-CORE.JRN-014 wants a header at the start of every session, and `CORE.PRJ.CONT.LIFE` a checkpoint at close. Projects opened through `fid-compose` get neither. When does such a session start, and what happens when the close checkpoint cannot be written?

## Decision

1. **A session is one opening of a project with the write lock.** It starts with its first entry. The `session_header` entry is appended directly before that entry, under the same commit lock. A `principal_upgrade` entry counts as a first entry.
2. **A session that appends nothing leaves the journal as it was.** That covers a project opened for reading, a refused command and a dry run. One case is left: the journal itself refuses the command after the header is appended, for example because its payload is too large. The header then stays, and it is the header of the next entry.
3. **The header is on the working branch**, has no logical parent, carries the principal of the entry that follows it and draws its own salts. It is not a state: the logical parent of the following command is still the last state.
4. **Closing the project writes a `close` checkpoint** if the session appended an entry. A checkpoint that fails is reported by an explicit close. When the project is only dropped, nothing can be reported; the journal then ends without a checkpoint for its last entry, exactly as after a crash, and a reader sees that.

## Alternatives rejected

- **Append the header when the project is opened.** `fid` opens the project once per command, so each refused command would add an entry to the journal.
- **One header per attached port.** Several ports share one project bus and one journal, and the header describes what is true for all of them: the program version and the manifests in force.

## Consequences

- `fid` writes two entries for each command that commits. A header entry is about 900 bytes [unverified until measured].
- `project.open_project@1` of `CORE.PRJ.CONT.LIFE` keeps its own rule (a header at open). It is not wired into the composition yet; whoever wires it must not write two headers for one session.
