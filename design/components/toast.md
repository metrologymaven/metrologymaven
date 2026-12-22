```toml
# UX.COMP.CONT · CC-BY-4.0
format = "component-spec@1"
id = "comp.toast"
title = "Toast and notification list"

parts = [
  { name = "notice", description = "One notification projected into the workspace from the notification list." },
  { name = "message", description = "Event time, source, glyph, visible status and short message." },
  { name = "details", actionable = true, description = "Opens the source result, error details or required task." },
  { name = "dismiss", actionable = true, description = "Removes this toast from the workspace." },
  { name = "history", actionable = true, description = "Opens the notification list from the status bar." },
  { name = "reason", description = "Why an action is unavailable and where to find the original event." },
]

keyboard = [
  { key = "F6 / Shift+F6", context = "Focus is in the workspace.", action = "cycle-regions" },
  { key = "Enter", context = "Notifications in the status bar has focus.", action = "open-history" },
  { key = "Space", context = "Notifications in the status bar has focus.", action = "open-history" },
  { key = "Tab / Shift+Tab", context = "A toast or the notification list has focus.", action = "traverse-controls" },
  { key = "Enter", context = "An event's details button has focus.", action = "open-source" },
  { key = "Space", context = "An event's details button has focus.", action = "open-source" },
  { key = "Enter", context = "Dismiss has focus.", action = "dismiss-notice" },
  { key = "Space", context = "Dismiss has focus.", action = "dismiss-notice" },
  { key = "Escape", context = "The notification list is open.", action = "close-history" },
  { key = "Enter / Space", context = "Close list has focus.", action = "close-history" },
]

pointer_actions = [
  { gesture = "click", part = "history", action = "open-history" },
  { gesture = "click", part = "details", action = "open-source" },
  { gesture = "click", part = "dismiss", action = "dismiss-notice" },
  { gesture = "choose Close list", part = "history", action = "close-history" },
]

[states]
default = { applies = true }
hover = { applies = true }
focus = { applies = true }
active = { applies = true }
disabled = { applies = true }
read-only = { applies = false, reason = "A notice records an event. Only its visibility and navigation actions can change." }
error = { applies = true }
loading = { applies = true }

[tokens]
notice.default = { background = "sem.surface.raised", border = "sem.border.strong" }
notice.loading = { text = "sem.text.secondary" }
notice.error = { border = "sem.border.strong" }
message.default = { background = "sem.surface.base", text = "sem.text.primary" }
details.default = { background = "sem.surface.raised", text = "sem.text.primary" }
details.hover = { background = "sem.surface.sunken" }
details.focus = { outline = "sem.focus.ring" }
details.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
details.disabled = { text = "sem.text.muted" }
dismiss.default = { background = "sem.surface.raised", text = "sem.text.primary" }
dismiss.hover = { background = "sem.surface.sunken" }
dismiss.focus = { outline = "sem.focus.ring" }
dismiss.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
dismiss.disabled = { text = "sem.text.muted" }
history.default = { background = "sem.surface.raised", text = "sem.text.primary" }
history.hover = { background = "sem.surface.sunken" }
history.focus = { outline = "sem.focus.ring" }
history.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
history.disabled = { text = "sem.text.muted" }
reason.default = { text = "sem.text.primary", background = "sem.surface.base" }

[density]
notice.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
notice.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
message.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
message.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
details.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
details.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
dismiss.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
dismiss.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
history.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
history.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
reason.compact = { margin-block = "sem.space.stack.sm" }
reason.comfortable = { margin-block = "sem.space.stack.md" }

[a11y]
role = "log"
name_source = "The Notifications heading above the chronological list."
states = ["live", "relevant", "atomic", "busy", "disabled", "describedby", "labelledby"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Explain an unreachable source in the entry itself. Retain the message, event time and Dismiss control."
```

# Toast and notification list

## Anatomy

The notification list owns each event. A toast shows the same event at the edge
of the workspace with its source, time, message, optional action and **Dismiss**.
**Notifications** in the status bar opens the list, including dismissed entries.

```mermaid
flowchart TD
    A[Record event in Notifications] --> B[Show toast]
    B -->|Open result| C[Inspect event source]
    B -->|Dismiss| D[Remove toast]
    B -->|Informational timeout| D
    D --> E[Reopen event from Notifications]
```

## Behaviour

Record every event before presenting it. **Errors, nonconformances and notices
requiring action persist until explicitly dismissed.** Opening details, moving
focus, changing panels or receiving another notice never dismisses them. A stack
that exceeds its space scrolls. Its heading shows the number of pending notices.
Keep every toast reachable later through the notification list, including after
timeout or dismissal. Dismissal changes presentation only.

For example, a notice for **Bore 4 · Run 18 · Nonconforms** shows the
`state.nonconforms` glyph, the visible outcome text and **Open result**.
Use the outcome and formatted values supplied by the record. A failed export
shows its supplied error code, the file name and a recovery action. If the
source is gone, keep the original message with a visible explanation such as
“Run 18 was removed. Open the project history to inspect it.”

Only informational notices with no required action may expire. Pause expiry
while hovered or focused and respect the user's persistent notification setting.
Hover shades the targeted button and pressing it accents the edge. A distinct
outline remains on the focused control. Show loading on the requested details
alone. On failure, preserve the original notice and explain how to retry.

## Keyboard

A new toast never takes focus. Use **F6** or **Shift+F6** to reach the status
bar, then **Enter** or **Space** on Notifications to open the list. Start on
the latest entry, or the empty-list heading when there are none. **Tab** and
**Shift+Tab** traverse actions in reading order. At either end, continue to
the next control outside the list. Bring each focused entry into view.

**Enter** or **Space** activates the focused action. After dismissal, focus
the same action on the next toast, then the previous toast, then Notifications
when the stack is empty. **Escape** or Close list returns to Notifications
without dismissing any entry.

## Accessibility

Expose the chronological list as a named log. Announce additions politely
with source and outcome once, using the same event ID for the toast and list.
Avoid repeating the entire log as entries arrive. Include the source in repeated
button names, for example “Dismiss notice for Bore 4, run 18”. Associate each
unavailable action with its explanation. Allow text to wrap at either density.

## Do and don't

- **Do** leave a nonconformance visible when the operator opens its measurement.
- **Don't** interpret dismissal as resolving a result or completing a required action.
