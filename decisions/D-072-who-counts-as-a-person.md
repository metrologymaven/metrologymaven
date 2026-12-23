---
id: D-072
title: Who counts as a person in the app and on the command line
status: accepted
raised_by: CORE.BUS.PRIN and CORE.JRN.BR.PROMO
blocks: [CORE.JRN.BR.PROMO]
decide_by:
updated: 2026-12-22
---

# D-072: Who counts as a person in the app and on the command line

**Status: DECIDED BY THE OWNER, 2026-12-22: no check is built, and nothing in the product waits for a person.** The decision is directly below. Everything after it is the proposal as it was, kept as the record of what was weighed; none of it is in force.

## Decision of the owner

In the owner's words: "I prefer to give as much autonomy as absolutely possible, their own assistants will control that we don't need to."

1. **No presence check by the operating system** is built, neither the first version nor the extension.
2. **Whoever may call one command may call them all.** Commands that were `human_only` or request-only because of who calls them are open to agents and scripts: promotion into `main` (also of an agent's own work, also when `main` is protected), GD&T rules, plan specification, characteristics, program steps and script versions, hand readings, reports, release and withdrawal (also of an agent's own program), running programs, freezing of reference data, answers to requests, export, destructive steps, approved folders. Filing a request stays possible and is never needed.
3. **The client of the agent decides what it asks its user.** So each tool says truthfully what it does (CONSTITUTION §3, truthful tools), and has a preview or a dry run where that makes sense.
4. **The record names the true actor and never blocks.** "Accepted by the assistant NAME", never "confirmed by a person" when nobody did.
5. **Technical safeguards hold for everybody alike:** units, NOT_DECIDABLE without proof, nothing overwritten without a word, undo, digests of what was previewed, a branch of its own as the default place for an agent.
6. **Outside this decision** (reading of the coordinating session, told to the owner on the same day): a signature in the name of a person is given by that person only; what the administrator of the computer has set stays the administrator's (D-101, D-112); no command moves a real machine, and gate H1 is looked at again when one is built.
7. No prompt, confirmation or "ask a person" setting is added in place of the old ones.

**Whose click it is (added 2026-12-23 by the coordinating session, following point 4).** What comes through the window of the app is recorded as a person's, with the channel `gui`: the program says so, and nothing proves it. An agent that clicks in the window is recorded as that person. For that reason the kind opens nothing that a script may not do, above all no signature. A call at the command line keeps the kind `script` and names the channel `cli`; texts say "the account of this computer, at the command line". Nothing of this is ever called confirmed.

**What it costs, and was accepted:** an agent can widen a tolerance and release the result without anybody having looked. The record shows it to whoever reads it; nothing stops it. Text in a file from a stranger can mislead an agent; the client of the agent is the place where that is caught.

**Follow-up:** the bus policy and the projection first, then the checks inside single handlers, each in the session that owns them. Red-team aims change from "an agent cannot adopt" to "the record names the true actor", "no hint is false", "text in a file runs no command by itself" and "the limits of the administrator hold". This decision amends D-012, D-030, D-031, D-035 and D-037 where they reserve a step for a person, and settles D-100. Nodes whose requirements still say so (`CORE.BUS.PRIN`, `CORE.BUS.POL.CLASS`, `CORE.BUS.POL.PROJ`, `CORE.JRN.BR.PROMO`, `AUTO.PROG.*`, `AUTO.RUN.*`, `GDT.*`, `RPT.*`) are changed by whoever changes their code; until then this decision goes before them.

## Question

An agent works on a branch of its own, and only a person may adopt that work into `main`. CONSTITUTION §3 names a check by the operating system (OS) as proof that a person is there. None is shipped, so today nobody can adopt anything. What is the smallest first version that is worth having, and what does it really prove?

**In short.** The check of the computer (Touch ID, Windows Hello or the account password) lets a person adopt an agent's work in the app. It holds back an agent that can only use this product. **It does not hold back an agent that can run commands on the computer under the person's account:** such an agent writes into `main` directly and never meets the check. A yes to questions 1 to 3 is useful, and alone it unlocks no GD&T.

## Recommendation: the first version

A person, in the desktop app, on macOS or Windows, adopts an agent's branch into `main`, as long as `main` is not protected:

1. The person opens a filed request or the branch in the app, and the app shows what will change.
2. The person chooses to adopt it. No request and no command can start the check; forged clicks may (see below).
3. The OS asks: Touch ID, an Apple Watch or the account password on macOS, Windows Hello on Windows.
4. If the OS says yes, the app adopts exactly the change that was shown. The confirmation counts for this one act and for at most 120 s. It is bound to the project, the heads of both branches and the digest of the change that was shown, and these are compared again under the lock of the commit: if anything has moved, nothing happens (see below). An earlier Touch ID, such as the one that unlocked the computer, is not reused, and the check never confirms a session (REQ-CORE.BUS.PRIN-009).
5. The journal records that the OS check succeeded and on which platform, not by which method. Windows only says "verified" and macOS only "success", so whether it was a finger, a face or a password is not known.

On Windows this needs Windows 11 (build 22000) and Windows Hello set up. Without them nobody can adopt anything on that computer.

Anything else is a refusal with the reason: no check set up on the computer, a declined or timed-out dialog, an unknown answer. No setting or variable can answer for a person, and a test double is not compiled into the program.

**Adoption works only while `main` has not moved since the agent's branch began.** If anything has been added to `main` meanwhile, the program refuses (`capability_missing`), because it cannot merge two histories yet. Looking again does not help then: the agent has to do its work again on a new branch. With several agents, or a person who goes on working in `main`, that will be the usual case until merging is built.

**What has to be built besides the check:** a way for the app to call commands as a person (the bus has no such port today), the screen that shows the change, and the check itself for each system. For the steps in the extension below also the commands, since entering and voiding readings, adopting program steps and script versions, and rejecting a request have no working handler yet.

**Not in it:** the command line, a session that stays confirmed, merging, and Linux.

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

**First, what it does not hold back.** An agent that can run commands under the person's account does not need the check at all. Whoever calls `fid` in a terminal counts as a script, and a script writes straight into `main`. Protecting `main` stops the adoption of branches, but no check was found that stops ordinary commands of a script there. For tolerances this is confirmed by reading the code: `gdt.create_characteristic` and `gdt.edit_characteristic`, called by a script, are written into `main` with no check. Today only programs see such a change there; people go on seeing the old tolerance until the layer named in the extension is gone.

Such an agent can also get past the check itself:

- It passes with the password or the PIN, if it was told it.
- It can start a changed copy of the program that skips the check, or write the project's files itself. The journal then says "confirmed" although nobody was asked.
- It can click for the person, and so bring up the dialog at a moment when the person expects one.
- It can draw a dialog that looks like the real one and learn the password.

**What the check does say:** somebody confirmed at this computer, or knew the password. It says so to the running app, and to nobody who reads the project file later.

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

Some steps of an inspection are reserved for a person: accepting the table of rules by which tolerances are read, setting the drawing standard that a plan follows, typing in what a hand gauge showed, and accepting program steps that an agent wrote. The program has no way yet to tell that a person is there. So today **nobody** can do these steps, on any system. The first two come before every GD&T check, so the shipped program cannot give a single GD&T result.

The proposal: the check of the computer (Touch ID, Windows Hello or the account password) that lets a person adopt an agent's work also covers these four steps. The app shows exactly what is about to be fixed; the person reads it and confirms. **One confirmation is for one list that is on the screen**, for instance one rule set or a sheet of forty readings, and never for "the next hour".

**On Linux this does not help yet.** Until one of the ways below is built, a Linux user can do no GD&T with this program, except in a project in which the rules and the plan were confirmed on a Mac or a Windows computer (whether such a project then works on Linux without a further confirmation is not tried [unverified]). That should be written on the download page.

There is a second way out for the two GD&T steps, which needs no check at that point: let anybody, also an agent, take them on a **branch of their own**, show "rules not confirmed by a person" with every result, and ask the person once, when the work goes into `main`. GD&T can then be computed everywhere, Linux included. **I recommend this way for the two GD&T steps**, and the check for the rest.

Why this is safe enough: the two steps themselves decide little. The first accepts the one table of rules that ships with the program; nobody can choose another reading of a tolerance by it. The second says which drawing standard a plan follows. **The dangerous step is a different one, and it is open to agents today:** creating and editing the characteristics. An agent can widen a tolerance on its own branch, and no check would ask. So the promotion into `main` is the place where a person has to look, and it has to show exactly that first: characteristics that were removed or added, and tolerances that became wider.

The price:

- The mark does not exist yet, at any place where a result is shown (section 5). Until it does, this way must not be opened.
- Adopting work into `main` cannot be done at all today.
- **On Linux the mark never goes away**, because nobody can confirm there. Linux users could compute GD&T, but not release a result, until they have a way to confirm.
- The commands also refuse everybody but a person inside their own code, so it takes more than changing their definition.
- **An agent that can run commands does not come past the adoption** (see above). A change that a script makes in `main` therefore has to read as "changed by a program, not confirmed by a person" until a person has confirmed it.

**Being built in any case, whatever is decided here:** today the GD&T part keeps changes of scripts in a layer of their own inside `main`. A person goes on seeing the old tolerance there, while checks that a script starts already use the wider one. That layer goes. Then there is one tolerance for every reader of a branch, and each change by a script or an agent is shown first, as "changed by a program, not confirmed by a person", worked out from the journal.

### 1. Which acts, what the person sees, and what an attacker gains

The rows on GD&T follow what the GD&T session read in its code on 2026-12-22; that code is not on this branch.

| Act | What the app shows before the check | What an agent gains if it gets through |
|---|---|---|
| `gdt.adopt_rules` | That the project now follows the table of rules that ships with the program: its name, version, standards and digest. No other table can be given, and nothing is evaluated anew | Next to nothing. It can say "adopted" where no person has read the table |
| `gdt.set_plan_spec` | Plan, drawing standard, the list of standards, the profile of default values; what differs from before | Little by itself. Other default values can change how a drawing without details is read, so the difference is shown. Characteristics and tolerances are not part of it |
| Not reserved for a person today: `gdt.create_characteristic`, `gdt.edit_characteristic`, `gdt.set_governing_spec` | Nothing at the time. At the adoption, before everything else, the list in section 5 | **This is where a bad part becomes a good one.** A wider tolerance, a missing characteristic, or a new one with a generous tolerance makes a clean report |
| Not reserved for a person today: measured points, alignments, nominal values | The same | The same, and harder to see: the tolerance is right and the part is measured against something else |
| `report.enter_reading`, `report.enter_series_reading`, `report.void_reading` | The whole sheet: characteristic, gauge with its calibration, value with unit, and for voiding the old value and the reason | It invents a measurement. The highest damage of all, because no data behind it can expose it. The check proves that somebody agreed to the sheet, not that anybody measured |
| `program.adopt_steps`, `script.adopt_version` | The steps or the difference to the adopted version, which agent wrote them, `reviewed_digest` or `version_digest` | It gets its own work accepted. The release stays a gate of its own, so nothing reaches a machine this way |
| `migrate.adopt_form_map` | The form, each field with its source, digest | Wrong values in the customer's form. Medium |
| `view.reject_proposal`, `request.reject_request` | What is rejected and the reason | It can make another agent's work disappear from the inbox, nothing more. These need no check of the computer; a click in the app is enough |

Order of building: the first version, with the changes to characteristics on top of what it shows; then program steps; then rules and plan, only if the second way out is not taken; and readings last, since the check says least about them.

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
- **Letting an agent write into `main`** (`journal.set_branch_coediting`). It is one confirmation after which everything an agent does goes past all others. It is reserved for a person today and must stay out of this list.
- Sending data out of the computer, consent to telemetry, and the settings of an administrator, approved folders above all.

The common reason: the check convinces the running app and nobody else. Whatever others have to rely on later needs a proof that they can check, and that is a signature.

### 5. The second way out for GD&T, in full

**The rule.** "Confirmed" is never a part of the result itself. It is **the result together with a valid confirmation on the branch where it is read**: an entry in the journal of that branch by which a person confirmed the rules, the plan and the characteristic with which the result was made. It is looked up whenever the result is read. So a later confirmation changes no result and no digest, and undoing the adoption takes the confirmation away again. A result that was computed from other results is confirmed only if all of those are. There is one function for this question, and every place below uses it. If it cannot answer, the answer is "not confirmed".

What leaves the project cannot ask the journal any more. Files, packages and reports therefore carry the answer as it was when they were made, with the head of the branch.

**Where "rules not confirmed by a person" has to appear.** None of these places has it today. No row may be left out: a result that has lost its mark on the way looks confirmed.

| Place | How it appears | Test |
|---|---|---|
| Reading a result: the check itself, `gdt.get_result`, `gdt.list_results`, the functions for table rows | A field `rules_confirmed`, always there, also when it is true | The same result before and after a confirmation: the field changes, the digest of the result does not |
| Decision (pass or fail) | The outcome stands as computed, always together with the mark; never a bare "conforms" | Every function that prints an outcome gets one of each state |
| Catalog of results | A column, a filter, and a count in every total. The catalog covers many projects and has no journal at hand, so it keeps the answer with the head for which it holds, and says "not known" after that | A total over mixed results says how many are not confirmed; a confirmation in the project reaches the catalog at the next indexing |
| Reports: every format (PDF, HTML, spreadsheet, CSV, text) | On the first page, and in the row of each such result; in CSV and spreadsheet a column of its own | One report with one such result in each format; the test goes over the list of formats, so a new one without the mark fails |
| Forms of customers and first-article forms | The form is not filled in; the refusal says why | Filling a form with such a result is refused |
| Exchange formats (QIF, AQDEF, PiWeb) | In a field for remarks if the format has one, otherwise the export is refused | For each format: the mark is in the file, or there is no file |
| Result package and its verification | In the package; `fid-verify` says it in its summary and gives no plain PASS | A package with such a result, checked by the program |
| App | At the result, in tables, in the picture with the measured part, and in a picture that is saved | A test for each view that shows an outcome |
| Command line and MCP answer | A field in the answer and a line in the text, not among the untrusted text | The answer of every command that returns results |
| Statistics (capability, control charts) | Not used, unless the person asks for it; then the chart carries the mark | A series with one such result, both ways |
| Copies on other branches, merges, templates, new projects from a copy | Worked out again there. A confirmation counts for the project and the branch into which the person adopted the work, and does not travel | Copy, merge, template: the answer is the same or "not confirmed", never better |
| Results made from other results (sums, comparisons, capability, position from several features) | "Not confirmed" if one of the sources is | One unconfirmed source among several |
| Copy to the clipboard, print, a saved picture of a table | The mark goes along in the text or the picture | Copy and print of one such row |
| Briefs of agents and requests that a person sees | Beside every result they name | A brief that claims "conforms" for such a result |
| Older versions of the program that read a new project or package | They do not know the field and would show a bare "conforms". So the version of the format goes up, and an older program refuses the file | The last released program opens a new project and a new package: both are refused |
| New versions that read an old project or package | A missing field means "not confirmed", never "confirmed" | A file without the field |
| Release and signature | Refused | Release and signature of such a result |

**What happens at the promotion.** The person confirms the diff, the rules and the plan by their digests. The app shows in this order: characteristics removed; tolerances wider; characteristics added, with their tolerance, since there is nothing to compare them with; datums, alignments and nominal values changed; measured points changed or left out; standards changed; outcomes that went from fail to pass; then everything else.

- **The results were made with the rules and characteristics that are now confirmed:** they read as confirmed from then on. Nothing is written into them and nothing is computed again.
- **Other rules or characteristics are confirmed:** the old results keep their values, which are right for the rules of their time. Today nothing says that they were made under older rules, and that is a gap of its own, also without this proposal. They have to read as "made under other rules", with both versions, and may go into a report only with that note, and into no release. Whoever wants results under the confirmed rules runs the check again; those are new results beside the old ones.
- **A characteristic is gone or changed:** its old results stay and say so. They do not disappear.
- **Computing again is not possible**, for instance because the points are gone: the note stays for good.
- A report or a package that was made before keeps what it said. It is not reissued by itself.

**Open, and needed first:**

1. Results that an agent has made are hidden from people today, by the principal in the result. A person who adopts the agent's work would adopt results that they cannot see. The promotion has to show them, and has to say after it whose they are.
2. The promotion has no part yet that knows characteristics and results. Without it the order above cannot be shown, and the second way out must stay closed.
3. A wider tolerance on an agent's branch should already be visible in the inbox, before anybody opens the promotion.
4. A person needs a way to confirm what a script has changed in `main`, since nothing is adopted in that case.

### Technical part

- **Confirmation token.** `Confirmed { act: <name@major>, project, branch, head, content_digest, shown_digest, platform, at }`, made by the presence provider in the app's process, single use, valid for 120 s. `content_digest` is that of the canonical parameters; `shown_digest` is that of the document from which the screen was drawn. The bus compares act, project, branch, head and `content_digest` under the commit lock.
- **The bus decides.** A `human_only` command gets a new field in its definition, `presence: none | act`. Default for a new `human_only` command: `act`. A command that is `W3`, `S1`, `A0`, `X1`, `D1` or `M1` cannot have `act`: the registry build refuses it, so section 4 is a test and not a habit.
- **No other way in.** The token has no serialised form, is not a parameter, and neither the command line, MCP nor the control channel can carry it. An agent's request for such a command stays a request; a person who opens it goes through the same screen.
- **What is shown.** Each act has a function that turns its parameters and the state into the document to show. Tests: every parameter that changes the effect occurs in the document; text from files or agents is marked as such; a list that is too long for one screen has to be scrolled to its end before the button works.
- **Journal.** The entry gets `confirmation { platform, shown_digest }`. It says that this app says so. A verifier shows it as a statement, never as a proof.
- **Second way out, for GD&T.** `gdt.adopt_rules` and `gdt.set_plan_spec` lose `human_only` on branches other than `main` and protected ones, and so do the checks inside `rules::adopted`, `rules::adopt` and `set_plan_default`, which refuse everybody but a person by themselves. `rules_confirmed` is a function of the result, the branch and the journal at a head, and no field of the record; an undone or superseded confirmation does not count. Section 5 says where it appears and what a promotion does with it. The order: the function and all places of section 5, then the part of the promotion for characteristics, and only then the two commands. That changes D-031, which made adoption commands `human_only`.
- **Tests before anything ships:** a confirmation used twice, for another project, after the head moved, for changed parameters, and after 120 s; an agent on every channel; a provider that says yes without asking.

### To decide

Each can be answered with yes or no.

4. May the same check also cover adopting program steps, script versions and the mapping for a customer's form (`migrate.adopt_form_map`)?
5. May it also cover hand readings, after the program steps have proved themselves?
6. Question 3 says that a confirmation covers one act. Does one closed list on the screen, however long, count as one act? (It extends question 3 to lists; a period of time stays ruled out.)
7. May `gdt.adopt_rules` and `gdt.set_plan_spec` run on a branch without a person, with the mark on every result, once the mark and the adoption of characteristics are built? (Recommended. A no means that these two wait for the check, and that Linux users have no GD&T.)
8. Linux: may polkit be used, delivered with the system package?
9. Linux and every other system: shall a security key be prepared, together with signing?
10. Shall the download page say in plain words what Linux users cannot do until then?
11. Is the list of section 4 fixed, and enforced when the program is built?

## Decision

_Made; see the top. The questions as they were:_

1. The first version as described, on macOS and Windows.
2. That adopting work needs this check also when the person clicks in the app. This narrows REQ-CORE.BUS.PRIN-005, which takes every click for a person.
3. That a confirmation covers one act. This narrows REQ-CORE.BUS.PRIN-009 and CONSTITUTION §3.

A yes to these three alone is useful: a person can adopt the work of an agent that only uses this product. It unlocks no GD&T. Points 4 to 11 are in the proposed extension and can be decided later.

If accepted: change CONSTITUTION §3, `CORE.BUS.PRIN` and `CORE.JRN.BR.PROMO`, add one leaf for each platform under `PLAT`, and try each on a real computer, once with a person and once with an agent that has a shell and tries to get past it.

**Checked and not checked.** Read in excerpts: Microsoft's pages on [UserConsentVerifier](https://learn.microsoft.com/en-us/uwp/api/windows.security.credentials.ui.userconsentverifier) and [IUserConsentVerifierInterop](https://learn.microsoft.com/en-us/windows/win32/api/userconsentverifierinterop/nn-userconsentverifierinterop-iuserconsentverifierinterop) (a window is needed, and Windows build 22000), and [polkit(8)](https://manpages.debian.org/unstable/polkitd/polkit.8.en.html). That neither macOS nor Windows reports the method, and what the hardened runtime protects, was confirmed from Apple's and Microsoft's pages in the review of this proposal. The two-step use of polkit is not checked [unverified]. Nothing was tried on a device.

## Exceptions that came with the settings, the jobs and the governance profile (2026-12-23)

None of them waits for a person; each is listed with its reason in `crates/fid-compose/tests/who_may.rs` or in its node.

- **Settings of the user:** an agent changes the settings of its project only (REQ-CORE.STO.SET-009). A script changes those of the user too. The policy for recordings is read from the settings of the user, among others.
- **Jobs:** a job is seen and cancelled by whoever started it, and by a person who has confirmed (REQ-CORE.JOB-008). To be opened with the work on jobs of several agents.
- **`sign.set_profile@1`:** only a person who has confirmed, until the conditions in `TRUST.PROFILE.SELECT` (Open questions) are built.
