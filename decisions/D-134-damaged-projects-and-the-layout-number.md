---
id: D-134
title: What a damaged project still allows, and when the layout number rises
status: accepted
raised_by: CORE.JRN.CHAIN.VERIFY
blocks: []
decide_by: 2026-12-23
updated: 2026-12-23
---

# D-134: What a damaged project still allows, and when the layout number rises

**Status: ACCEPTED 2026-12-23, autonomous under D-052. Parts 1 to 3 are built; "Order of the work" says what is not.**

## Question

Two things happen to a project folder that no command has done: a file in it is damaged, or a program of another version writes in it. What may a person still do with it, and what does the program tell them?

What it did before this decision, tried on a project of 14 entries by changing one thing at a time:

| Changed | `journal.verify_chain@1` | Reading | Writing |
|---|---|---|---|
| The payload of any entry is cut short, also of one that was undone or that only starts a session | **does not run**: `internal_error` | refused | refused |
| The payload of a command that leads to the head is missing | **does not run** | refused | refused |
| The payload of another entry is missing | `ok`, with a count | works | works |
| A source file of an import is cut short or missing | names the entry | works, says nothing | works |
| A row of `entries` is gone or has another hash or stream | **does not run** | refused | refused |
| The last entry is gone | "head past the chain" | works, says nothing | **works, and the next entry covers the loss** |
| One byte in a header is changed | **does not run** | refused | refused |
| A checkpoint does not fit | names it | works | works |
| A row of `heads` names an older entry, or a checkpoint is gone | `ok` | works | works |
| A stored file that no entry names is cut short | `ok` | works | works |

So the command that is there to name the damage is the first one that stops, and the one case in which entries were lost can be written over.

## Decision

### Part 1: the layout number

1. `format` names the layout. **If an entry, a table or a file of the new program cannot be read by the program before it, the layout number rises with it.** The older program then says that a newer version made the project, before it reads anything else, and not that entry 4 is damaged. This holds for the version of an entry header, of the Access Ledger, of the replay record, of a checkpoint body and of the database schema.
2. Header versions 3 to 6 have not been in any release, so they get one number together: **layout 2**. New projects and copies are made with it.
3. **The number rises before the first new entry, not when the project is opened.** Whoever only looks at an old project leaves it as it is. The new `format` is written beside the old one and takes its place in one step, so no crash leaves half a file. The number never falls.
4. A project of an older layout opens for reading and for writing. A program opens no project of a newer layout, also not for reading.
5. A test holds the pair: the highest header version and the layout number. Whoever raises the first without the second gets a failing test that says why.

### Part 2: damage is named

6. **The verification does not depend on the project being readable.** `journal.verify_chain@1` runs on every project whose database opens.
7. It goes on after the first damage and names every damaged entry, with kind and reason as before. `failure` stays the first. The member `damage` holds the first 1,000 and counts all. It also lists the entries whose payload is not there: they verify, since a payload may be removed on purpose, but nobody can read them.
   - A damaged payload or blob does not break the chain: the next entry follows from the header.
   - After a damaged header, the hash in its column or in the header itself counts as the hash of the lost entry if the next entry names it. Else the walk goes on at the next entry and that link is named too.
8. It also names what **depends** on the damage: each later entry that names something which a damaged or unreadable entry or a dependant of it has written, by its ID or its digest, in its arguments, events, inputs or outputs. If the header itself is lost, nobody knows what the entry wrote, so each later entry of its branch counts, and what follows from one of these on another branch. If an entry is gone, its branch is not known either, and every later entry counts.
   - An entry that used something without naming it is not found, as one that worked in the active stage. The header has a place for what a command read (`inputs`), but nearly no command fills it. So the list says what certainly refers to the damage, and not that the rest is untouched.
9. A newer entry stays no damage (REQ-011, REQ-012 of the node).

### Part 3: reading a damaged project

10. **A damaged project opens for reading, for somebody who asks for it** (`--damaged` on the command line). Its state is what the sound entries give. Left out is an entry whose payload is damaged or gone, one that names something which such an entry wrote, and one that does not apply without them. If a header is lost, the state is the one before it: nobody knows what came next on that branch.
11. **Nobody is given such a state as if it were whole.** An answer has no place for a warning today, so a state with gaps is never shown without having been asked for. The warning on standard error names the first damaged entry and the number of entries left out. Without `--damaged` each command is refused with the damage. A command that names something which a left-out entry wrote is refused with that entry, and not with "not found". Reports, packages, result lists, statistics, copies of the project and a program made from its journal are refused, since none of them can say yet that something is missing.
    - What a lost entry changed or deleted is shown as it was before. The warning says how many such elements there are and names the first ten. If a header is lost, the warning says that all of it may have changed since.
    - If the entry that made the project is damaged, or its place in the chain cannot be told, only the history can be looked at. If nothing is left that says what an entry was, the warning says that the project may be a saved copy and this a state of the original.
    - The branches and the runs cannot be listed, since both are read from whole entries only. A list of the entries ends with an error at the first damaged header; the ones before it can be listed with an upper bound.
    - Up to 16 times an entry is found that does not apply without the others. With more, only the history can be looked at. The changes of layers and groups of CAD parts count as one, because each holds the digest of all before it: without one of them, no later one applies. Each time the whole journal is read again, and nothing can cancel that, as with every opening.
    - An agent's session and the desktop app do not offer it yet. An agent can look at the history.
12. Nothing is recalculated without a word. A value whose source file is damaged is still the recorded value; the replay says that it cannot be repeated (`NOT_REPLAYABLE`).
13. A stored file that no entry names, whole or cut short, is no damage and closes nothing. An import that brings the same file again writes it whole.

### Part 4: writing after damage

14. **New work needs an explicit repair.** Opening for writing refuses if an entry, a payload, a checkpoint or the end of the journal is damaged, and names the damage and the way on. If only a blob that a payload names is damaged, writing goes on: that is found when something reads the blob, and opening does not read all files.
15. **The end is lost** (built): the entries that are there are sound, and a checkpoint, a head or another row names later ones. `journal.accept_loss@1` goes on without them. The caller names the last entry that is there, as the refusal gave it, so that nobody accepts another loss than the one they were told of. Its entry follows the last sound one and holds the hashes of the lost entries that are still named, at most 50,000. Anybody may run it whom the project allows to write (D-072).
    - It is for this only. With other damage, as a checkpoint of another history or an entry whose content is needed and gone, it refuses, and the refusal names that damage. Before the first command there is nothing to go on with.
    - A row of the head cache that is no digest, or names an entry that is there, tells of nothing lost: it closes no project, and the next opening for writing puts it right. One that holds the digest of no entry can be a trace and cannot be told from a wrong copy, so there the loss has to be accepted. A row for a branch that has no entry has nothing to be put right from, so it is deleted; `heads` is the only table that the store deletes rows of.
    - After it, rows that name exactly these entries are no reason to refuse the project. Any other loss is.
    - A verification says `ok: false` as before, and which entry accepted the loss (`damage.accepted`), also when the last row that named the lost entries has been written again. So a replay and a signed package of such a project say that it is damaged, for good.
    - Until it has run, no opening changes a row that tells of the lost entries. Before, opening for writing put the heads right, and the second try found nothing any more.
    - The command line opens such a project for writing for this command only. An agent's session does not offer it yet.
16. **The content of entries is lost** (not built): `journal.accept_damage@1` goes on without the entries whose payload is damaged or gone, if every header is sound. The way back to a whole project stays a sound copy, or the right file put back into `blobs/`; the refusal says that first.
    - **What is left out is what `--damaged` shows as left out** (10): these entries and those that depend on them. Reading with `--damaged` names that list by its digest, the SHA-256 of the canonical list of the hashes of both kinds. The caller gives this digest, so nobody accepts what they were not shown.
    - Its entry holds both lists, at most 50,000 entries together. A later program does not work the list out again, since its rules for what depends on what may be others.
    - From then on every reader of the journal takes an entry of the list as one that did nothing: the state, the branches, the runs, the requests and the undo tree are without it. Its header stays in the chain. The entry is not undoable, so an undo does not go behind it. A row of `idempotency` that names such an entry gives no answer: a call with its key runs again, instead of being told that it is done.
    - **It is said at every opening**, on standard error and in the instructions of an agent's session, because the state looks like any other. What makes a document of the whole project, or a list that others use without this program (11), stays refused until such a document can say what is missing. Work that is done again gets new entries.
    - The verification says `ok: false` as before and names the entry that accepted the damage. A replay reports every entry after the first left out one as not replayable, for it cannot make the state that they were made on.
    - Other damage of the same project later is new damage. It is refused, shown and accepted like the first.
    - **Not for a damaged header or a missing entry.** Then nobody knows what the later entries were made on, and the state could be one that never was. Such a project can be read (10), and a sound copy is the only way to write again. Nor for the entry that made the project.
17. If the project was put back to an older copy of `project.db`, everything in it agrees and nothing tells of the later entries, but for files in `blobs/` that no entry names. That is not reported: the same files are left by a commit that failed.
18. The better repair is a sound copy of the project. If a file with the right hash is put back, the damage is gone, and no entry is needed. The refusal says that first.

### Part 5: what no digest covers

19. These cells of `project.db` can be changed and no verification sees it:
    - the rows of role `ref` in `entry_blobs`: that one was removed or added. Rows of role `payload` and `source` are checked. To be put into the header with the next header version, as the node already says;
    - a checkpoint that was removed, and an end of the journal that was removed together with its checkpoints and its row in `heads`. Only something outside the project can show that: a signed checkpoint, a package, another copy;
    - a row of `heads` that names an older entry of its branch. It is a cache; the journal wins;
    - `idempotency`, `snapshots`, `settings_current`: derived from entries. No command may take a value from them that it has not compared with the entry they name. `idempotency` is the one in use, and its row is compared with the entry it names before an answer is given from it.
    - the write-ahead log `project.db-wal`, removed after a crash or left behind when the folder was copied. Its index `project.db-shm` still tells of it, so the next opening, for reading too, warns that the last commits are lost, once. As long as nothing has been written to the project since, the old log can be put back; after that it would damage the project. The warning says both, because it is given before anybody knows whether something will be written; then SQLite makes a new index. Whatever opens the project first says it: also a registration in the catalog, and an agent is told in the instructions of its session. Without the index as well, nothing shows it. It is a warning and no refusal: what is left is sound.
20. The verification looks for rows that name an entry which is not there, as the replay already does (D-107), and calls them damage of kind `link`.

21. A file that cannot be read for now, as with too many open files or a server that does not answer, is not damaged. The command fails with the reason the system gives. What the disk or its file system says of itself (`EIO`, and on Linux `EUCLEAN`, `EBADMSG` and `ENODATA`) counts as damage, since the rest of the project can then still be read.

## Order of the work

Built on 2026-12-23: parts 1, 2 and 3. Of part 4, point 15 is built. Until the rest is, a project whose state cannot be read cannot be written either, and the refusal says that a sound copy is the way. So nothing can be exported from it, since an export is an entry too. What is not met by reading the state is looked for as well when a project is opened, for reading and for writing: each header with its columns and its link, the row of each payload, the checkpoints, and every row that names an entry. So a project that has lost its last entries is refused, and the next entry cannot cover the loss. Of the payload rows it is looked at that each entry has exactly one with a digest. Not looked at are the files that entries refer to, the rows of role `source` and `ref`, and whether the payload of an entry that the state does not need, as that of a session header or of another branch, is the one the entry committed to: `journal.verify_chain@1` names these, and until then the state that is shown is right and writing goes on.

## Options

| Option | For | Against |
|---|---|---|
| A. **Leave out what is damaged and what depends on it, say so, and go on only after an entry** (chosen) | The rest of the work can be read and exported; nothing doubtful passes as normal | A dependant may in truth be sound, and is refused all the same |
| B. Refuse the whole project | Simple; nothing wrong is ever shown | One cut file of a session header costs the whole inspection. That was the state before |
| C. Run the lost commands again | The state would be whole | The arguments were in the lost payload; and a value nobody recorded would stand as recorded |
| D. Keep the layout number and let the chain check find newer entries | No change of the file | An older program calls the project damaged, and a person looks for a backup instead of an update |
| E. Raise the number when a project is opened | One place in the code | Looking at an old project with a new program would lock out the old one |
