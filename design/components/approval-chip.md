```toml
# UX.COMP.CMD, CC-BY-4.0
format = "component-spec@1"
id = "comp.approval-chip"
title = "Approval chip"

parts = [
  { name = "class-icon", description = "Highest side-effect class glyph and text code." },
  { name = "classes", description = "Visible list of every distinct class in the selection." },
  { name = "count", description = "Exact, pluralised command count in words and digits." },
  { name = "review", actionable = true, description = "Review changes button that opens the current plan." },
  { name = "confirm-count", actionable = true, description = "Labelled input in the expanded batch review." },
  { name = "action", actionable = true, description = "An eligible review action with its own class icon and count." },
  { name = "reason", description = "Current refusal, required human route or failure beside the action." },
]

keyboard = [
  { key = "Tab", context = "In the chip group or its review.", action = "next-control" },
  { key = "Shift+Tab", context = "In the chip group or its review.", action = "previous-control" },
  { key = "Enter / Space", context = "Review changes has focus.", action = "open-review" },
  { key = "Text input", context = "The count input has focus.", action = "enter-count" },
  { key = "Enter / Space", context = "An enabled action has focus.", action = "choose-action" },
  { key = "Escape", context = "Review is open.", action = "cancel-review" },
]

pointer_actions = [
  { gesture = "click", part = "review", action = "open-review" },
  { gesture = "edit count with an on-screen keyboard", part = "confirm-count", action = "enter-count" },
  { gesture = "click", part = "action", action = "choose-action" },
]

[states]
default = { applies = true }
hover = { applies = true }
focus = { applies = true }
active = { applies = true }
disabled = { applies = true }
read-only = { applies = true }
error = { applies = true }
loading = { applies = true }

[tokens]
class-icon.default = { text = "sem.text.primary" }
classes.default = { text = "sem.text.secondary" }
count.default = { text = "sem.text.primary" }
review.default = { background = "sem.surface.raised", text = "sem.text.primary" }
review.hover = { background = "sem.surface.sunken" }
review.focus = { outline = "sem.focus.ring" }
review.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
review.disabled = { text = "sem.text.muted" }
confirm-count.default = { background = "sem.surface.raised", text = "sem.text.primary" }
confirm-count.hover = { background = "sem.surface.sunken" }
confirm-count.focus = { outline = "sem.focus.ring" }
confirm-count.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
confirm-count.disabled = { text = "sem.text.muted" }
action.default = { background = "sem.surface.raised", text = "sem.text.primary" }
action.hover = { background = "sem.surface.sunken" }
action.focus = { outline = "sem.focus.ring" }
action.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
action.disabled = { text = "sem.text.muted" }
reason.default = { text = "sem.text.primary" }
confirm-count.error = { border = "sem.border.strong" }
action.loading = { text = "sem.text.secondary" }
classes.read-only = { text = "sem.text.secondary" }

[density]
class-icon.compact = { gap = "sem.space.gap.xs" }
class-icon.comfortable = { gap = "sem.space.gap.sm" }
classes.compact = { gap = "sem.space.gap.xs" }
classes.comfortable = { gap = "sem.space.gap.sm" }
count.compact = { gap = "sem.space.gap.xs" }
count.comfortable = { gap = "sem.space.gap.sm" }
review.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
review.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
confirm-count.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
confirm-count.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
action.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
action.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
reason.compact = { gap = "sem.space.gap.xs" }
reason.comfortable = { gap = "sem.space.gap.sm" }

[a11y]
role = "group"
name_source = "The proposal or batch name followed by the exact command count."
states = ["labelledby", "busy", "disabled", "describedby", "expanded", "controls", "readonly", "invalid", "required"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Show the stale check or gate plan's explanation beside the affected action. Name separate human routes in place of prohibited actions."
```

# Approval chip

## Anatomy

Every chip shows the highest class icon and code, the full class set, a command count
as text (“1 command” or “7 commands”) and an action label. Keep these together on
**Review changes** and each action, even at compact density. Wrap before abbreviating.
Read the count and classes from the same proposal summary. Count commands, including
repeated ones, independently of how many entities change.

For display choose the rightmost class present in this order from `AUTO.PROG.CHECK`.

`R0 < R1 < I1 < W1 < W2 < X1 < D1 < W3 < M1 < S1 < A0`

For example, W2 and X1 together show the `class.x1` glyph and both codes. Ordering
selects a glyph only. Eligibility comes from evaluating every command and gate.
The expanded review holds the plan, any count input, actions and their reasons.
Until a complete summary exists, show a loading, empty or error message in place of
the entire chip. Never guess a class or display a partial total.

```mermaid
flowchart TD
    A["Inspect every command"] --> B{"Separate human route?"}
    B -->|Yes| C["Name each route"]
    B -->|No| D{"Stale or unavailable?"}
    D -->|Yes| E["Disable Apply with reason"]
    D -->|No| F{"Batch?"}
    F -->|Yes| G["Type total command count"]
    G --> H["Check remaining gates"]
    F -->|No| H
```

## Behaviour

Hover highlights the control, focus adds the ring and a press shows active feedback.
Review opens a plan with titles, classes and counts in journal order by span. Show
the agent-authored cue until human adoption. A read-only review still explains its
commands. If the plan includes any of these classes, remove **all** approval actions
for that selection, including Apply and Apply-and-next. Name each separate route.

| Class | Human route shown beside the plan |
| --- | --- |
| W3 | Controlled release and adoption at the human release gate (H2). |
| M1 | Human motion review at the Approval Station (H1). |
| S1 | Out-of-band signing by the authorised person. |
| A0 | Authorised administrator in administration and safety settings. |

Keep request-only agent operations such as D1 or X1 labelled as requests. A filed
request is still pending. A chip grants no permissions and supplies no principal.

For an eligible selection, show the review actions the session allows. A stale span,
an unavailable gate or a missing ceremony disables both Apply actions with the specific
reason, such as “Target moved”. Keep Explain available. Reject opens the rejection
flow. Edit works on a review branch and leaves the proposal pending.

Treat more than one command as a batch even in a single span or proposal.
Also treat a selection of multiple spans or proposals as a batch. For each
batch list **every** class before the `ConfirmCount` step. Require the person to type the total command count into an
initially empty field. For groups of 3 and 4, typing 6 keeps Apply disabled. Typing 7
satisfies only this step. Never prefill, accept agent-supplied confirmation or submit
on a keystroke in the field. Clear the answer when the selection, plan, source heads
or target changes, even if the new count is identical.

On explicit Apply, recheck the reviewed heads and run the required gates under the
interactive human session before promotion. Show a busy state and prevent repeat
submissions. For a batch stop at the first failure, show the applied, failed and
pending spans and keep failed work open. Do not auto-advance on failure.

## Keyboard

Tab and Shift+Tab move between the separate controls. Enter or Space on Review changes
opens the plan. Focus its heading and read through the groups before the count hook and
actions. Tab within a modal review wraps at its edges. Enter or Space on an enabled
action chooses only that action. There is no default Apply on the group. Escape before
dispatch requests closure. If a count or reason has been entered, the
[dialog](dialog.md) focuses Keep editing. Clear that input only on explicit
Discard changes. When review closes, return focus to its opener.
On removal, restore focus to the next proposal or the empty-list heading.

## Accessibility

Name the group from the proposal and count. Expose distinct buttons, with the highest
class meaning, all classes and exact count available on each. Connect the expanded
review to its opener. Label the required count input “Type the total command count”
and describe any mismatch in text. Announce stale, disabled, busy, failed and completed
states. Keep reasons reachable by focus and avoid announcing the same glyph twice.

## Do and don't

- Do repeat the class icon and text count wherever an approval action appears.
- Don't offer a partial Apply that silently skips a restricted command or treats review as consent.
