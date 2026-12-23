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

1. **A session is one opening of a project with the write lock.** It starts with its first entry. The `session_header` entry is appended directly before that entry, in the same transaction: either both entries are in the journal or neither is, also after a crash. A `principal_upgrade` entry counts as a first entry.
2. **A session that appends nothing leaves the journal as it was.** That covers a project opened for reading, a refused command and a dry run. If the journal itself refuses the command, for example because its payload is too large, there is no header either.
3. **The header is on the working branch**, has no logical parent, is written by the program and not by the caller: its principal is of kind `system` with the identity `fid`. It draws its own salts. An agent's first command therefore puts no entry of the agent on `main`. The header is not a commit in the sense of REQ-AUTO.MCP-004: it runs no command, changes no state and holds nothing that the agent chose. It is not a state: the logical parent of the following command is still the last state, and in the branch table the head of the branch stays at that state, so that a new session does not make a proposal stale.
4. **Closing the project writes a `close` checkpoint** if the session appended an entry and the journal has no checkpoint among its last 256 entries. `fid` opens the project once for each command. A checkpoint for every one of them would grow without a bound, and a checkpoint cannot be deleted. The price: a journal that lost the entries after its last checkpoint still verifies, and after crashes, which write none, these can be more than 256. A verification therefore reports the last checkpoint and how many entries come after it. That is no weaker than before, because these checkpoints are unsigned rows in the same database, and whoever can cut the entries can cut them too. Checkpoints for a signature or an export are always written. Such a head closes the gap only up to itself, and only if it is kept outside the project. A checkpoint that fails is reported by an explicit close; `fid` closes explicitly and prints a warning, since the commands are committed. When the project is only dropped, nothing can be reported; the journal then ends without a checkpoint for its last entry, exactly as after a crash, and a reader sees that.

5. **Verification has no limit on the number of checkpoints.** It reads them in the order of their sequence numbers next to the entries, one at a time. The limit of 65,536 would have made a long project impossible to verify for good.

6. **The entries that a command appends itself count as well.** The entry that `project.save_project_as@1` leaves in the source gets the header like any other first entry. The head that the copy was made from is then the entry before the header, and the identity read accepts exactly that (`CORE.PRJ.CONT.LIFE`, "The source's entry of a save-as"). An older program refuses such a journal with `stale_head`.

## Alternatives rejected

- **A checkpoint at every close.** See 4.
- **Append the header in a transaction of its own.** A crash between the two leaves a header that no entry follows, which REQ-AUTO.SURF.COMPOSE-025 forbids.
- **Give the header the principal of the caller.** The first command of an agent would put an entry of the agent on `main`.

- **Append the header when the project is opened.** `fid` opens the project once per command, so each refused command would add an entry to the journal.
- **One header per attached port.** Several ports share one project bus and one journal, and the header describes what is true for all of them: the program version and the manifests in force.

## Consequences

- A `principal_upgrade` entry does not move the head of its branch in the branch table either, for the same reason. Before, it did so only after the project was opened again.
- `RecordJournal::branch_head` still returns the newest entry of a branch, header or not. An agent branch is forked from the head of the branch table instead, so that a header or an upgrade as the newest entry of `main` does not make its proposal stale. Agents commit through `fid-compose` since 2026-12-22; a branch that a program between that day and this rule forked from a header keeps that fork, is shown as stale, and a replay of its first entry finds another fork [unverified]. No release has written one.
- `fid` writes two entries for each command that commits. A header entry is about 900 bytes [unverified until measured].
- `project.open_project@1` of `CORE.PRJ.CONT.LIFE` follows rule 2 as well: it appends no header. `project.close_project@1` is an explicit request and seals the newest entry also if this session appended nothing, but not twice.
