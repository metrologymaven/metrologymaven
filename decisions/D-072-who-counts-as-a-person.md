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
| Freezing reference data, changing the default decision rule, adopting program steps, manual readings | `human_only`; the same check can carry them once the first version has proved itself |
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

## Decision

_Open._ To decide:

1. The first version as described, on macOS and Windows.
2. That adopting work needs this check also when the person clicks in the app. This narrows REQ-CORE.BUS.PRIN-005, which takes every click for a person.
3. That a confirmation covers one act. This narrows REQ-CORE.BUS.PRIN-009 and CONSTITUTION §3.

If accepted: change CONSTITUTION §3, `CORE.BUS.PRIN` and `CORE.JRN.BR.PROMO`, add one leaf for each platform under `PLAT`, and try each on a real computer, once with a person and once with an agent that has a shell and tries to get past it.

**Checked and not checked.** Read in excerpts: Microsoft's pages on [UserConsentVerifier](https://learn.microsoft.com/en-us/uwp/api/windows.security.credentials.ui.userconsentverifier) and [IUserConsentVerifierInterop](https://learn.microsoft.com/en-us/windows/win32/api/userconsentverifierinterop/nn-userconsentverifierinterop-iuserconsentverifierinterop) (a window is needed, and Windows build 22000), and [polkit(8)](https://manpages.debian.org/unstable/polkitd/polkit.8.en.html). That neither macOS nor Windows reports the method, and what the hardened runtime protects, was confirmed from Apple's and Microsoft's pages in the review of this proposal. The two-step use of polkit is not checked [unverified]. Nothing was tried on a device.
