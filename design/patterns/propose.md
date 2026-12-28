```toml
# UX.PATTERN.PROPOSE. Licence CC-BY-4.0.
format = "pattern-spec@1"
id = "pat.propose"
title = "Review a proposed change"
trigger = "An agent branch or tagged span appears in the Proposal Inbox, or a person selects several for review."
states = ["pending","inspecting","stale","restricted","confirming","applying","partial","applied","rejected","failed"]
commands = ["view.list_proposals@1","view.show_proposal@1","view.reject_proposal@1","journal.create_branch@1","journal.promote_branch@1","journal.promote_protected_branch@1"]
cancel = ["Escape requests closure of the topmost detail or confirmation. If a reason or count would be lost, focus Keep editing. Discard changes explicitly to clear the input and return to the initiating chip. Leave the proposal pending.","Closing review leaves already promoted spans intact. Reopen the Inbox to inspect their recorded status before continuing."]
failure = ["On a changed source or target, discard confirmation and show which head moved. Require a new review against the current head.","If a gate or promotion fails, stop. Read out applied, failed and pending spans separately and keep the failed proposal available for inspection."]

[[steps]]
n = 1
actor = "human"
components = ["comp.panel","comp.table"]
input = "Choose a proposal or a set of spans in the Inbox."

[[steps]]
n = 2
actor = "system"
components = ["comp.tabs","comp.table"]
input = "Present the branch, source and target heads, authorship and command summary alongside the computed differences."

[[steps]]
n = 3
actor = "human"
components = ["comp.tabs","comp.table","comp.why"]
input = "Follow a changed entity back to the command and compare its old and proposed values."

[[steps]]
n = 4
actor = "human"
components = ["comp.approval-chip","comp.dialog"]
input = "Choose Explain, Edit or Reject, or start an eligible apply. Enter a reason on rejection."

[[steps]]
n = 5
actor = "human"
components = ["comp.dialog","comp.approval-chip"]
input = "For batch apply, compare the classes and spans, type the total number of commands and explicitly submit the reviewed plan."

[[steps]]
n = 6
actor = "system"
components = ["comp.status-bar","comp.table"]
input = "After all required gates pass, record each promotion under the human principal and report the outcome for every span."

[[keyboard]]
step = 1
keys = "F6 to the Inbox. Use arrows to focus a row. Space selects it and Ctrl+Space toggles it in a set. Tab to Review changes and press Enter."

[[keyboard]]
step = 3
keys = "Left or Right on the tab list, Enter to open the chosen layer, then Tab and Enter on the command link."

[[keyboard]]
step = 4
keys = "Tab to a named chip and press Enter. In the reason field type the reason, then Tab to Reject proposal and press Enter."

[[keyboard]]
step = 5
keys = "Read the heading, then Tab to the empty count field and type the total. Tab to the named apply action and press Enter."

[[journeys]]
map = "per-02"
steps = [7,8]

[[journeys]]
map = "per-01"
steps = [10]
```

# Review a proposed change

## Start with the evidence

Show the [authorship cue](provenance.md), target branch, pinned heads and total number of
commands. List spans in journal order. Quote the declared model, rationale and untrusted
arguments as plain text. **Explain** expands the attached brief. Separate stated assumptions
from kernel-computed impact. Show confidence only as a level word with reasons in the brief.

The four tabs cover commands, entities, results and the visual comparison. Every semantic,
result or visual change has a focusable link to the command entry or a list of contributing
entries. Activating a link selects its sequence number in Commands. Back restores the original
change and scroll position. A removed payload retains its row and a reason for missing details.

| Icon and visible text | Example in the entity list | Command link destination |
| --- | --- | --- |
| Plus in a circle, Added | Bore B17 | Entry that created B17 |
| Pencil, Changed | Datum reference for B17, previous and proposed | Entry that rebound the reference |
| Minus in a square, Removed | Obsolete callout C04 | Entry that removed C04 |

Read the change word before the item name. Keep the same cues in monochrome. In Results pair
each outcome glyph with its text and offer Why? for each available revision.

## Decide which actions to show

Every approval control, including the final action and Apply and next, uses the
[approval chip](../components/approval-chip.md). Show the highest class icon, its class code,
the command count in words or digits with its noun, and the complete set of classes. For
example, “Apply 3 commands” carries the W2 icon and lists W1 and W2. Display priority grants
no authority. Evaluate **every** command, its human-only flag, the principal and current gates.

For the following classes omit the approval control entirely, including shortcuts and batch
actions containing the restricted span. Explain the separate route in the row.

| Class | Visible route |
| --- | --- |
| W3 | A person reviews and releases the controlled record through the release workflow. |
| M1 | A person uses the dedicated Approval Station. The Inbox cannot authorise motion. |
| S1 | The signer continues in the out-of-band signing workflow. |
| A0 | An authorised administrator opens the administration workflow. |

Keep X1 and D1 requests on their distinct human request paths. Do not convert a request or
an adoption into a branch edit. No agent can apply its own proposal. If an otherwise eligible
proposal is stale, disable Apply and Apply and next with the reason. After a target change,
require re-execution on the new head. If a gate is unavailable, name it.

## Confirm exactly what will change

List command titles, per-span counts and all classes. More than one command is a batch,
even within a single span. So is a selection of multiple spans or proposals. Require the batch reviewer to
type the **total command count** into an initially empty field. Three commands across two
spans require 3. Keep Apply unavailable until the count matches. Changing the selection,
spans, commands or heads invalidates the confirmation. Pressing Enter in the count field
does not apply anything.

Run the gates under the interactive human principal. If any gate is cancelled, stop before
promotion and keep the proposal pending. Promote in journal order using the reviewed end
head of each span.

An eligible proposal containing W1 or W2 edits can still target a protected branch. The
separate protected promotion is itself W3. State that it cannot be undone through
[confirmation](confirm.md) and require the external human assertion bound to this exact
promotion. The Inbox cannot issue that assertion. Disable both single and batch apply
when the ceremony is unavailable. This route cannot promote a proposal containing a W3
command.

On failure, retain completed promotions and show where work stopped. Apply and next advances only
after success. An applied proposal has one [history group](undo.md).

**Edit** opens a review branch at the proposal head and leaves the original pending.
**Reject proposal** requires a reason of 1 to 2,000 characters. Bind rejection to the reviewed
head and preserve the journal and rejected proposal for later inspection.
