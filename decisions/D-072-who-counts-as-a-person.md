---
id: D-072
title: Who counts as a person in the app and on the command line
status: proposed
raised_by: CORE.BUS.PRIN and CORE.JRN.BR.PROMO
blocks: [CORE.JRN.BR.PROMO]
decide_by:
updated: 2026-12-22
---

# D-072: Who counts as a person in the app and on the command line

**Status: PROPOSED. The owner decides; nothing is implemented.**

## Question

An agent works on a branch of its own, and only a person may adopt that work into `main`. CONSTITUTION §3 names a check by the operating system (OS) as proof that a person is there. None is shipped, so today nobody can adopt anything. What is the smallest first version that is worth having, and what does it really prove?

## Recommendation: the first version

A person, in the desktop app, on macOS or Windows, adopts an agent's branch into `main`, as long as `main` is not protected:

1. The person opens a filed request or the branch in the app, and the app shows what will change.
2. The person chooses to adopt it. No request and no command can start the check; forged clicks may (see below).
3. The OS asks: Touch ID, an Apple Watch or the account password on macOS, Windows Hello on Windows.
4. If the OS says yes, the app adopts exactly the change that was shown. The confirmation counts for this one act and for at most 120 s. It is bound to the project, the heads of both branches and the digest of the change that was shown, and these are compared again under the lock of the commit: if anything has moved, nothing happens and the person looks again. An earlier Touch ID, such as the one that unlocked the computer, is not reused, and the check never confirms a session (REQ-CORE.BUS.PRIN-009).
5. The journal records that the OS check succeeded and on which platform, not by which method. Windows only says "verified" and macOS only "success", so whether it was a finger, a face or a password is not known.

On Windows this needs Windows 11 (build 22000) and Windows Hello set up. Without them nobody can adopt anything on that computer.

Anything else is a refusal with the reason: no check set up on the computer, a declined or timed-out dialog, an unknown answer. No setting or variable can answer for a person, and a test double is not compiled into the program.

**Not in it:** the command line, a session that stays confirmed, and Linux.

### What stays blocked

| Blocked until a later version | Why |
|---|---|
| Promotion into a protected `main`, which it is after the first release | Needs the stronger assertion of a release (W3) |
| Releasing a report or a program, and running a program on a machine | W3 and gate H1 |
| Adopting program steps, manual readings, GD&T rules and plans | `human_only`; see the proposed extension |
| Freezing reference data, changing the default decision rule | Waits for signing; see section 4 of the extension |
| Adopting work on Linux, over SSH or without a desktop | See below |

An agent can still do everything it can do today, on its own branch, and file requests.

## What the check proves, and what it does not

It proves to the running app that somebody who can unlock this computer was there and agreed to a dialog. It does **not** prove it to anybody who later reads the project file.

**An agent with a shell under the person's account can get around it.** It is not a matter of guessing a password:

- Whoever knows the password or the PIN passes the check, also an agent that was told it.
- It can start a `fid` or an app of its own, changed so that it skips the check, or write the project's files directly. The journal then says "confirmed" although nobody was. On Linux it can also load code into the real program or attach a debugger to it. The hardened runtime of macOS protects the real, signed app against loaded code, not a copy.
- It can send clicks to the app under some desktops, and so bring up the dialog at a moment when the person expects one.
- It can draw a dialog that looks like the real one and learn the password.

So the check stops an agent that works through the product only, such as an MCP client without a shell, and it makes accidents and reflexes less likely. It does not stop a program that wants to forge an approval. Only a key that the agent cannot use does that, because then a reader of the file can check the signature. That is the job of signing (S1, `TRUST.ESIG`), and the reason why releases are not in the first version.

## Why not more at once

| Left out | Reason |
|---|---|
| **Command line** | A shell agent counts as a `script` there, exactly like the person's own terminal. It could raise the dialog as often as it likes, and a limit on refusals would start again with every new `fid` |
| **A confirmed session** (REQ-CORE.BUS.PRIN-009) | One confirmation would cover every later call, also those of a script that an agent wrote |
| **Linux** | See the next section |
| **A PIN of our own, or a click alone** | The agent can read what `fid` stores, and can send clicks |
| **A security key (FIDO2)** | The strongest option without a desktop, but hardware, enrolment and a library. Worth its own decision, together with signing |

### Linux later, with polkit

polkit may already hold a permission, or an administrator may have written a rule that says yes without asking. The provider would therefore ask twice: first without allowing any interaction. Only the answer "a challenge is needed" (`is_challenge`) leads to the second question, with the dialog. If the first answer is already "authorised", nobody was asked, and the provider refuses. The action must be `auth_self`, not `auth_self_keep`, which stays valid for some minutes. It needs an action file that root installs, so it comes with a system package and not with a copied binary.

## Proposed extension: other acts behind the same check

**Status: PROPOSED, 2026-12-22. It comes after the first version above and changes nothing in it. No code before the owner has decided.**

### In plain words

Some steps of an inspection are reserved for a person: saying which rules the tolerances are read by, saying which drawing requirements a plan checks, typing in what a hand gauge showed, and accepting program steps that an agent wrote. The program has no way yet to tell that a person is there. So today **nobody** can do these steps, on any system. The first two come before every GD&T check, so the shipped program cannot give a single GD&T result.

The proposal: the check of the computer (Touch ID, Windows Hello or the account password) that lets a person adopt an agent's work also covers these four steps. The app shows exactly what is about to be fixed; the person reads it and confirms. **One confirmation is for one list that is on the screen**, for instance one rule set or a sheet of forty readings, and never for "the next hour".

**On Linux this does not help yet.** Until one of the ways below is built, a Linux user can do no GD&T with this program, except in a project in which the rules and the plan were confirmed on a Mac or a Windows computer (whether such a project then works on Linux without a further confirmation is not tried [unverified]). That should be written on the download page.

There is a second way out, which needs no check at all: let anybody, also an agent, choose rules and requirements on a **branch of their own**, print "rules not confirmed by a person" on every result made with them, and ask the person only when the work goes into `main`. The person then confirms once and not three times, and GD&T can be computed everywhere, Linux included. **My recommendation is to take this way for the two GD&T steps**, and the check for the rest. The price: results exist that rest on rules no person has read. They must not go into a report without the mark, and no release may contain them (section 5).

### 1. Which acts, what the person sees, and what an attacker gains

What stands in the table for the two `gdt` commands follows the coordinating session's description; their code is not on this branch, so their parameters were not checked.

| Act | What the app shows before the check | What an agent gains if it gets through |
|---|---|---|
| `gdt.adopt_rules` | Standard and edition, name and version of the rule set, what differs from the rules in force, how many characteristics are evaluated anew, digest | It chooses the reading under which a bad part passes. Every later result looks right and names a real rule set. High damage, but visible: the rule set is in every result |
| `gdt.set_plan_spec` | Plan, drawing and revision, the list of characteristics with their tolerances, additions and removals marked, digest | It leaves out or widens the one requirement that fails. High damage, and harder to see: nobody misses a line that is not there. So removals and wider tolerances come first in the list |
| `report.enter_reading`, `report.enter_series_reading`, `report.void_reading` | The whole sheet: characteristic, gauge with its calibration, value with unit, and for voiding the old value and the reason | It invents a measurement. The highest damage of all, because no data behind it can expose it. The check proves that somebody agreed to the sheet, not that anybody measured |
| `program.adopt_steps`, `script.adopt_version` | The steps or the difference to the adopted version, which agent wrote them, `reviewed_digest` or `version_digest` | It gets its own work accepted. The release stays a gate of its own, so nothing reaches a machine this way |
| `migrate.adopt_form_map` | The form, each field with its source, digest | Wrong values in the customer's form. Medium |
| `view.reject_proposal`, `request.reject_request` | What is rejected and the reason | It can make another agent's work disappear from the inbox, nothing more. These need no check of the computer; a click in the app is enough |

Order of building: the first version, then program steps, then rules and plan (if the second way out is not taken), and readings last, since the check says least about them.

### 2. One act or a session

**Recommendation: one act.** An act is one command whose complete content was on the screen, however long the list is. A list closes when the person confirms, and its digest is part of the confirmation.

- CONSTITUTION §3 also allows to confirm a session, which then counts as a person until it ends, with an entry in the journal. That entry says that a session was opened, not what the person saw. In that time every program with access to the session is that person, also a script that an agent wrote.
- The usual reason for a session is that being asked too often makes people stop reading. A closed list answers that: forty readings, one confirmation.
- If a session is wanted all the same: only in the app, never on the command line; for one project and one kind of act; at most 15 minutes, ended by a lock of the screen; with every act in the journal naming the confirmation. I advise against it for the first year.

### 3. Linux and computers without a desktop

| Way | What it proves | What it does not prove, and what it costs |
|---|---|---|
| **polkit** with `auth_self` | That somebody typed the password of the account, or whatever the administrator put in its place, into a dialog of the desktop | An administrator's rule can say yes without a question; the two-step query above refuses then. Needs a system package and a desktop with an agent for the dialog. Not over SSH, as a rule |
| **PAM** from our own program | That somebody knew the password | The password goes through our program, and an agent can imitate our dialog and learn it. A PAM stack can also be set to accept everybody, and our program cannot see that. Works in a terminal, which is where an agent with a shell sits. **I would not build it** |
| **A security key** (FIDO2) that was registered before | That somebody touched this key at this moment, for this content. The only way here whose proof a later reader can check, because the key signs the digest | Hardware, a registration that itself needs a person, a library, a rule for a lost key. Works without a desktop if the key is in that computer |

Recommendation for Linux: polkit for desktops, together with the system package; the security key together with signing, and then for every system. **What stays blocked:** any computer that nobody sits at, such as a server, a container or CI. There is no honest check there. Work that is prepared there waits as a request until a person confirms it on a computer of their own.

### 4. Never behind this act

- **Releasing** a report, a program or a script, and withdrawing a release (W3).
- **Signing**, and everything about keys and signing profiles (S1, A0).
- **Freezing reference data**, and changing the default decision rule. An earlier text of this proposal said that the same check could carry these two. They change what every later result of every project is compared with, and a wrong one is not noticed in a single project. They wait for the signature.
- **Anything that moves a machine** (gate H1, M1). A dialog on a screen says nothing about who stands at the machine.
- Sending data out of the computer, consent to telemetry, and the settings of an administrator, approved folders above all.

The common reason: the check convinces the running app and nobody else. Whatever others have to rely on later needs a proof that they can check, and that is a signature.

### 5. The second way out for GD&T, in full

**The rule.** A result carries the state of the rules and of the plan it was made with: the digest of each, and `confirmed` with the entry of the confirmation or `not_confirmed`. It is part of the result and is never worked out later from the settings of the day.

**Where "rules not confirmed by a person" has to appear.** No row may be left out: a result that has lost its mark on the way looks confirmed.

| Place | How it appears | Test |
|---|---|---|
| Result record | Fields `rules { digest, state }` and `plan { digest, state }`; without them the record is not valid | A record without the fields is refused; a changed state changes the digest |
| Decision (pass or fail) | The outcome stands as computed, always together with the mark; never a bare "conforms" | Every function that prints an outcome gets one of each state |
| Catalog of results | A column, a filter, and a count in every total | A total over mixed results says how many are not confirmed |
| Reports: every format (PDF, HTML, spreadsheet, CSV, text) | On the first page, and in the row of each such result; in CSV and spreadsheet a column of its own | One report with one such result in each format; the test goes over the list of formats, so a new one without the mark fails |
| Forms of customers and first-article forms | The form is not filled in; the refusal says why | Filling a form with such a result is refused |
| Exchange formats (QIF, AQDEF, PiWeb) | In a field for remarks if the format has one, otherwise the export is refused | For each format: the mark is in the file, or there is no file |
| Result package and its verification | In the package; `fid-verify` says it in its summary and gives no plain PASS | A package with such a result, checked by the program |
| App | At the result, in tables, in the picture with the measured part, and in a picture that is saved | A test for each view that shows an outcome |
| Command line and MCP answer | A field in the answer and a line in the text, not among the untrusted text | The answer of every command that returns results |
| Statistics (capability, control charts) | Not used, unless the person asks for it; then the chart carries the mark | A series with one such result, both ways |
| Copies on other branches, merges, templates, new projects from a copy | The state goes along with the result, a confirmation does not go along with rules that are copied to another project | Copy, merge, template: the state is the same or `not_confirmed`, never better |
| Release and signature | Refused | Release and signature of such a result |

**What happens at the promotion.** The person confirms the rules and the plan by their digests, together with the diff.

- **The same rules as those the results were made with:** the results become `confirmed` by an entry that names the confirmation and lists the results. The results themselves are not changed, and nothing is computed again.
- **Other rules:** no result made with the old ones is confirmed. In `main` each of them becomes `superseded` as soon as it has been computed again under the confirmed rules, and `stale` until then. Neither can go into a report, a statistic or a release. The new results are results of their own. The person sees before confirming how many results that concerns, and after the computation which outcomes have changed, passes that became fails first.
- **The plan changes, the rules stay:** the same, only for the characteristics whose requirement changed. A characteristic that the confirmed plan no longer has keeps its result as `stale`; it does not disappear.
- **Computing again is not possible**, for instance because the points are gone: the result stays `stale` for good.
- **Rules that are confirmed later once more in another version** have the same effect as other rules. The old results stay readable with the rules they were made with.
- A report or a package that was made before keeps the mark that it had. It is not reissued by itself.

### Technical part

- **Confirmation token.** `Confirmed { act: <name@major>, project, branch, head, content_digest, shown_digest, platform, at }`, made by the presence provider in the app's process, single use, valid for 120 s. `content_digest` is that of the canonical parameters; `shown_digest` is that of the document from which the screen was drawn. The bus compares act, project, branch, head and `content_digest` under the commit lock.
- **The bus decides.** A `human_only` command gets a new field in its definition, `presence: none | act`. Default for a new `human_only` command: `act`. A command that is `W3`, `S1`, `A0`, `X1`, `D1` or `M1` cannot have `act`: the registry build refuses it, so section 4 is a test and not a habit.
- **No other way in.** The token has no serialised form, is not a parameter, and neither the command line, MCP nor the control channel can carry it. An agent's request for such a command stays a request; a person who opens it goes through the same screen.
- **What is shown.** Each act has a function that turns its parameters and the state into the document to show. Tests: every parameter that changes the effect occurs in the document; text from files or agents is marked as such; a list that is too long for one screen has to be scrolled to its end before the button works.
- **Journal.** The entry gets `confirmation { platform, shown_digest }`. It says that this app says so. A verifier shows it as a statement, never as a proof.
- **Second way out, for GD&T.** `gdt.adopt_rules` and `gdt.set_plan_spec` lose `human_only` on branches other than `main` and protected ones; section 5 says where the mark appears and what a promotion does with it. That changes D-031, which made adoption commands `human_only`.
- **Tests before anything ships:** a confirmation used twice, for another project, after the head moved, for changed parameters, and after 120 s; an agent on every channel; a provider that says yes without asking.

### To decide

4. Whether the same check may cover the acts of section 1, and in which order.
5. One confirmation for one closed list, no session.
6. For the two GD&T steps: the check, or free choice on a branch with a mark on every result (recommended).
7. Linux: polkit with the system package, the security key together with signing, and until then a plain sentence for users.
8. The list of section 4, enforced when the registry is built.

## Decision

_Open._ To decide:

1. The first version as described, on macOS and Windows.
2. That adopting work needs this check also when the person clicks in the app. This narrows REQ-CORE.BUS.PRIN-005, which takes every click for a person.
3. That a confirmation covers one act. This narrows REQ-CORE.BUS.PRIN-009 and CONSTITUTION §3.

Points 4 to 8 are in the proposed extension and can be decided later.

If accepted: change CONSTITUTION §3, `CORE.BUS.PRIN` and `CORE.JRN.BR.PROMO`, add one leaf for each platform under `PLAT`, and try each on a real computer, once with a person and once with an agent that has a shell and tries to get past it.

**Checked and not checked.** Read in excerpts: Microsoft's pages on [UserConsentVerifier](https://learn.microsoft.com/en-us/uwp/api/windows.security.credentials.ui.userconsentverifier) and [IUserConsentVerifierInterop](https://learn.microsoft.com/en-us/windows/win32/api/userconsentverifierinterop/nn-userconsentverifierinterop-iuserconsentverifierinterop) (a window is needed, and Windows build 22000), and [polkit(8)](https://manpages.debian.org/unstable/polkitd/polkit.8.en.html). That neither macOS nor Windows reports the method, and what the hardened runtime protects, was confirmed from Apple's and Microsoft's pages in the review of this proposal. The two-step use of polkit is not checked [unverified]. Nothing was tried on a device.
