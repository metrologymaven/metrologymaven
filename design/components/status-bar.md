```toml
# UX.COMP.CONT · CC-BY-4.0
format = "component-spec@1"
id = "comp.status-bar"
title = "Workspace status bar"

parts = [
  { name = "bar", description = "The persistent row of live items and related actions." },
  { name = "context", description = "The active part, run and project access mode." },
  { name = "live", description = "A concise named state, its glyph and the latest stable value." },
  { name = "details", actionable = true, description = "Opens details for the active job or selected status." },
  { name = "notifications", actionable = true, description = "Opens the notification list and displays its unread count." },
  { name = "reason", description = "The cause of an unavailable status action." },
]

keyboard = [
  { key = "F6", context = "Focus is in the preceding workspace region.", action = "enter-forward" },
  { key = "Shift+F6", context = "Focus is in the following workspace region.", action = "enter-backward" },
  { key = "Tab", context = "A status action has focus.", action = "next-control" },
  { key = "Shift+Tab", context = "A status action has focus.", action = "previous-control" },
  { key = "Enter", context = "Details has focus.", action = "open-details" },
  { key = "Space", context = "Details has focus.", action = "open-details" },
  { key = "Enter", context = "Notifications has focus.", action = "open-history" },
  { key = "Space", context = "Notifications has focus.", action = "open-history" },
  { key = "Escape", context = "A status details panel is open.", action = "close-details" },
  { key = "Enter / Space", context = "Close details has focus.", action = "close-details" },
]

pointer_actions = [
  { gesture = "click", part = "details", action = "open-details" },
  { gesture = "click", part = "notifications", action = "open-history" },
  { gesture = "choose Close details", part = "details", action = "close-details" },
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
bar.default = { background = "sem.surface.raised", border = "sem.border.strong" }
bar.loading = { text = "sem.text.secondary" }
bar.error = { border = "sem.border.strong" }
context.default = { text = "sem.text.primary" }
context.read-only = { text = "sem.text.secondary" }
live.default = { background = "sem.surface.base", text = "sem.text.primary" }
details.default = { background = "sem.surface.raised", text = "sem.text.primary" }
details.hover = { background = "sem.surface.sunken" }
details.focus = { outline = "sem.focus.ring" }
details.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
details.disabled = { text = "sem.text.muted" }
notifications.default = { background = "sem.surface.raised", text = "sem.text.primary" }
notifications.hover = { background = "sem.surface.sunken" }
notifications.focus = { outline = "sem.focus.ring" }
notifications.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
notifications.disabled = { text = "sem.text.muted" }
reason.default = { text = "sem.text.primary", background = "sem.surface.base" }

[density]
bar.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
bar.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
context.compact = { margin-block = "sem.space.stack.sm" }
context.comfortable = { margin-block = "sem.space.stack.md" }
live.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
live.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
details.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
details.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
notifications.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
notifications.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
reason.compact = { margin-block = "sem.space.stack.sm" }
reason.comfortable = { margin-block = "sem.space.stack.md" }

[a11y]
role = "status"
name_source = "The workspace status heading, with each live item named by its visible label."
states = ["live", "atomic", "relevant", "busy", "disabled", "describedby", "controls", "expanded"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Place the cause near the control, for example that no active measurement job has details to display."
```

# Workspace status bar

## Anatomy

Place the part and run at the reading start, followed by named live items.
Keep **Details** and **Notifications** at the reading end. The latter includes
an unread count. When space is tight, wrap the items in reading order and keep
both actions visible. Preserve units and outcome text in both densities.

The example traces a scan import from its first update to a single completion
announcement. The workspace keeps focus on the selected feature.

```mermaid
flowchart LR
    A[Run 18 selected] --> B[Importing scans]
    B --> C[Three scans loaded]
    C --> D[Polite announcement]
    C --> E[Details available]
```

## Behaviour

At rest identify the active part and run. When there is no selection, say
**No run selected**. In a read-only project keep the **Read-only** label
visible beside the project name. Disable an unavailable Details action with
its reason, for example “Select a run to see its import history.” Leave
Notifications available even when the unread count is zero.

During an import show the activity and source-supplied progress. When the
source fails, replace its loading state with the error glyph, a short failure
message and a route to the full error in Notifications. If a conformance result
appears here, pair its registered outcome glyph with the supplied text. For
example, display `state.indeterminate` with **Indeterminate** for the bore
whose result is selected. Keep the exact formatted string and unit from the
result. A previous run's outcome clears when the selection changes.

Hover shades an action. A pressed action gains a distinct edge. Retain the focus
ring while the label or unread count changes. Keep both actions stationary during
routine progress updates.

## Keyboard

**F6** reaches the bar in workspace order. **Shift+F6** visits regions in reverse.
Restore its last focused action if available, otherwise focus Notifications.
Repeated F6 continues the workspace cycle. **Tab** and **Shift+Tab** move between
the available actions and continue outside at either end. Live text needs no
separate Tab stop.

**Enter** or **Space** opens the selected details or notification list. **Escape**
or Close details returns to its invoking action. If that action disappeared,
restore focus to Notifications. Background updates never change keyboard focus.

## Accessibility

Expose each named live item as a status with **polite** announcements. Present
its label and value together as one atomic phrase, for example “Run 18, three
scans loaded”. Batch intermediate progress changes and announce the final state
once. Mark only the item being assembled busy, then clear busy when the complete
phrase is ready. A message already announced by the notification log updates the
visible count silently.

Keep buttons outside the live text. Name them from their visible labels, include
the unread count in the Notifications name and expose which panel each controls.
Associate disabled actions with their visible reasons.

## Do and don't

- **Do** announce “Run 18, import complete” while the inspector reads a result.
- **Don't** interrupt that reading with a new announcement for every incoming point.
