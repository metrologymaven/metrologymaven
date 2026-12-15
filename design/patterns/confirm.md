```toml
# UX.PATTERN.OPERATE | CC-BY-4.0
format = "pattern-spec@1"
id = "pat.confirm"
title = "Confirm a controlled action"
trigger = "A person requests a controlled action or a deletion with consequences to review."
states = ["review", "submitting", "handoff", "declined", "failed", "done"]
commands = ["program.release@1", "sign.sign_package@1", "egress.send@1", "report.remove_page@1"]
cancel = [
  "Before submission, Escape or the named keep action closes the dialog and leaves the object unchanged.",
  "Return focus to the invoking control. After hand-off the signing window owns any refusal and reports its outcome.",
]
failure = [
  "Show the command's code, affected object, reason and a concrete correction. Keep the review available.",
  "If the object, version or destination changed, invalidate the choice and require a fresh review. Never retry a send automatically.",
]

[[steps]]
n = 1
actor = "system"
components = ["comp.dialog"]
input = "Identify the action, exact object and version, consequence and undo rule. Focus the action that preserves the current state."

[[steps]]
n = 2
actor = "human"
components = ["comp.dialog"]
input = "Review the details and choose either the named action or the named alternative."

[[steps]]
n = 3
actor = "system"
components = ["comp.dialog"]
input = "Submit the reviewed action once. For S1, open the separate signing ceremony and wait for its result."

[[steps]]
n = 4
actor = "system"
components = ["comp.dialog", "comp.panel"]
input = "Announce the reported outcome against the object. Return focus to the invoking control or its surviving parent."

[[keyboard]]
step = 2
keys = "Tab and Shift+Tab cycle within the modal. Enter or Space activates only the focused button. Escape takes the keep action before submission."
note = "In the separate signing window, review the full preview and explicitly confirm before the operating system prompts for user verification."

[[journeys]]
map = "per-05"
steps = [6, 8]
```

# Confirm a controlled action

Put the action and object in the heading. Show the affected version or page, the
consequence and whether the action can be undone **before** the controls. Name both
choices with a verb and its object. Include the destination, affected count or resulting
state when that distinguishes the choice. Never use a generic acknowledgment or dismissal.
Use trusted identifiers in the labels and show any imported names separately as quoted,
untrusted text.

Open the modal with focus on the choice that keeps the current state. Associate the
consequence with both buttons so it is read with the choice. Keep the focus ring visible.
The opening keystroke cannot activate a button. Once submitted, prevent a second
activation. Closing a progress view does not reverse a submitted action.

## What the person decides

- **W3 release.** Show the registered program's version and digest. Publishing makes
  that version available to operators. Deprecation is a separate recorded action.
  Only a human can publish. If the check fails, show `check_failed` and direct the
  reviewer to run `program.check@1` before trying again.
- **S1 hand-off.** Display **The agent cannot sign.** Open the out-of-band signing
  window for the person. The hand-off alone leaves the package unchanged. The separate
  ceremony displays the statement digest, results, meaning, person's name and earlier
  signatures. Only there can the person confirm after seeing the full preview, then
  complete the separate operating-system check. Wait for the ceremony's result.
  A refusal leaves the input intact. Success creates a new package.
- **X1 egress.** Show the exact artifact digest, size and configured destination.
  The person's choice applies to this send only. On an uncertain outcome, show what
  the journal reports and ask the person to check delivery before another send.
- **Deletion.** List the page and all blocks that would disappear. Recheck the list
  before removing a nonempty page. Show the available Undo operation. If a deletion
  cannot be reversed, state that explicitly and omit any promise of recovery.

## Example copy

Each decision has one consequence and two choices. The signing notice uses the
`trust.sign.` namespace reserved by the [writing guide](../writing-guide.md).

| Use | Message ID | English example |
|---|---|---|
| W3 consequence | `confirm.program.effect` | Operators can run this version. You cannot undo publication. You can deprecate it later. |
| W3 release | `confirm.program.publish` | Publish P14 version 3 for operators |
| W3 alternative | `confirm.program.keep` | Keep P14 version 3 registered |
| S1 consequence | `trust.sign.agent_limit` | The agent cannot sign. Signing in the separate window creates a new package. You cannot undo it. |
| S1 hand-off | `confirm.package.review` | Open secure review for package Q17 |
| S1 alternative | `confirm.package.keep` | Leave package Q17 unchanged |
| X1 consequence | `confirm.send.effect` | Plant 2 will receive a copy. You cannot recall it. |
| X1 egress | `confirm.send.report` | Send report 1234 to Plant 2 |
| X1 alternative | `confirm.send.keep` | Keep report 1234 local |
| Deletion consequence | `confirm.page.effect` | This removes the page and both blocks from the draft. Undo restores them together. |
| Page deletion | `confirm.page.delete` | Delete page 3 and its 2 blocks |
| Deletion alternative | `confirm.page.keep` | Keep page 3 and its blocks |
