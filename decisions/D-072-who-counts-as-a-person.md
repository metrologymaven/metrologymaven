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

CONSTITUTION §3 lets a person turn a command-line session or a script run into `human`, by confirming in the running app or by an OS user-presence check. No provider of such a check is shipped, so today nobody can adopt, promote or release through `fid`. Which check counts, for which act, and for how long, so that an agent with shell access cannot pass it?

## Context

**The attacker.** An AI agent with a shell under the person's own account. It can start `fid`, open a pseudo-terminal, set environment variables, talk to the control channel, file requests, and on some desktops send key presses and clicks. It does not know the person's password, and has no finger, face or security key. It is not root.

**What a prompt in the terminal proves.** Nothing. The agent can type "yes", and it can answer any question whose answer is on the machine. The same holds for a file, an environment variable or a flag.

**What a click in the app proves.** Less than REQ-CORE.BUS.PRIN-005 assumes. A program of the same user can send clicks under X11, on Windows to windows of the same integrity level, and on macOS if it was given the accessibility permission [unverified for each]. The origin token of D-035 marks the input that our own channels inject, not that of another program.

**What no check on this machine proves.** A program with the person's rights can write the project's files without `fid`, or run a changed `fid` that skips the check. The hash chain shows a later change to an entry, not that a person stood behind it. Only a key that the agent cannot use proves that to somebody else, which is what signatures are for (S1, `TRUST.ESIG`). The check below keeps agents honest that go through the product. It is not evidence against somebody who forges files.

## Options

| Option | For | Against |
|---|---|---|
| A. **OS user check** (recommended): Touch ID or password on macOS, Windows Hello, polkit on Linux | Already named in CONSTITUTION §3; nothing to enrol; the secret or gesture never passes through `fid` | Differs per platform; no dialog without a desktop; the person can be asked by an agent |
| B. Confirmation by a click in the running app | Same on every platform; can show the whole diff | An agent that can send clicks passes it |
| C. A password or PIN of our own | Works everywhere, also over SSH | The agent can read what `fid` stores and imitate the prompt; one more secret |
| D. A security key (FIDO2) with touch and PIN | Works without a desktop; the touch cannot be sent by software; its signature can be checked by others | Hardware to buy and enrol; a USB or NFC library |
| E. A key in the Secure Enclave or TPM that signs after the check | As D without extra hardware | Enrolment, recovery and key custody: the scope of `TRUST.ESIG` |

## Recommendation

Option A for the Lean profile, D later for machines without a desktop, D or E for the Regulated profile. With these rules:

1. **Acts that need the check.** `human_only` commands, W3, promotion into a protected branch, and the session upgrade. In the app too: a click stays enough for ordinary W2 edits, not for these.
2. **One confirmation, one act.** The confirmation is bound to the command, the project and the digest of its parameters, and is used up by that call or after 120 s. A release batch (H2) is one act. This is narrower than REQ-CORE.BUS.PRIN-009, which makes every later call of the session `human`: a person would confirm a script, and whoever wrote the script would get the rest of the run.
3. **Session upgrade.** It stays for ordinary W2 work in a CLI session or script run, for at most 15 minutes, and does not cover the acts of point 1.
4. **What the person sees.** The dialog names the act, the project and who asked, in words that `fid` writes. Text from an agent is never in it. The diff is shown in the app before it, because the OS dialog has room for a line or two.
5. **Asking too often.** An agent cannot pass the check but can make it appear, and hope for a reflex. An agent or MCP principal therefore never opens a dialog: it files a request, and the person starts the confirmation from the inbox. After a refusal, no dialog for the same act for 60 s; three refusals in a row close the way for the session.
6. **Fail closed.** No provider, no desktop, no enrolled method, an empty password, an unknown answer or a timeout is `upgrade_refused` with the reason. There is no setting or variable that says yes. Test providers are not compiled into the program.
7. **Record.** The journal entry names the method and the platform (`principal_upgrade`, REQ-CORE.BUS.PRIN-011), and never says more than that: "confirmed with the OS check", not "signed".

### Per platform

| Platform | Check | What an agent with a shell can still do |
|---|---|---|
| macOS | `LAContext`, policy `deviceOwnerAuthentication`: Touch ID or watch, else the account password | Make its own program ask, which confirms nothing in `fid`. Type a password it has been told. Load code into an unsigned `fid`: the release has to be signed with the hardened runtime [unverified] |
| Windows | `UserConsentVerifier` through `IUserConsentVerifierInterop`, which needs a window and, as documented, build 22000. Without Windows Hello: refused at first; a password dialog would be a second provider | As above. Whether the dialog can be driven by sent input has to be tested on each build we support [unverified] |
| Linux desktop | polkit, an action of ours with `auth_self`, asked over the system bus | Register an authentication agent of its own, which gets it no password but can trick the person into typing one. Point `DBUS_SYSTEM_BUS_ADDRESS` at a false bus: the provider uses the fixed socket and checks that its owner is root |
| Any, as root | Everything passes | No check on the machine helps |

On Linux the action must not be `auth_self_keep`, which stays valid for some minutes and so for the agent's next call. An administrator can also write a rule that answers "yes" without asking. The provider therefore accepts only an answer that came from an actual authentication, and refuses if it cannot tell the two apart [unverified that polkit reports this].

### Without a desktop

Over SSH, in a container and in CI there is no dialog of the OS. polkit has a text agent, which asks for the password in the terminal. It is safe only where the account has a password that the agent does not know, and an agent that owns the terminal can record what is typed into it. So it stays off. There, `fid` works as `script`: it files the request, and a person confirms it on a machine with a desktop. Option D can lift this later.

### What stays open to an agent

- It can ask, at a moment and with a request that look reasonable. The check proves that a person was there, not that they read the diff.
- It can show a dialog that looks like that of the OS and learn the password. After that it is the person, on this machine, for everything.
- It can write files directly, as said above.

## Decision

_Open._ To decide:

1. Option A as the check of the Lean profile, on the three platforms.
2. One confirmation per act (point 2), which narrows REQ-CORE.BUS.PRIN-009 and CONSTITUTION §3.
3. The check also in the app for the acts of point 1, which narrows REQ-CORE.BUS.PRIN-005.
4. The numbers: 120 s, 15 minutes, 60 s, three refusals.

If accepted: change CONSTITUTION §3, `CORE.BUS.PRIN` and `CORE.JRN.BR.PROMO`; add one leaf per provider under `PLAT`; and test each provider on a real machine by an agent that has a shell and tries to pass it.

**Sources read:** Microsoft's reference pages on [UserConsentVerifier](https://learn.microsoft.com/en-us/uwp/api/windows.security.credentials.ui.userconsentverifier) and [IUserConsentVerifierInterop](https://learn.microsoft.com/en-us/windows/win32/api/userconsentverifierinterop/nn-userconsentverifierinterop-iuserconsentverifierinterop), and the manual page [polkit(8)](https://manpages.debian.org/unstable/polkitd/polkit.8.en.html), each in excerpts. The macOS behaviour is not checked against Apple's documentation, and nothing here was tried on a device.
