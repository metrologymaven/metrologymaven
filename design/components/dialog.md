```toml
# UX.COMP.CONT · CC-BY-4.0
format = "component-spec@1"
id = "comp.dialog"
title = "Dialog"

parts = [
  { name = "window", description = "The named surface for a bounded task or decision." },
  { name = "heading", description = "A task title with the affected item or run." },
  { name = "content", description = "Explanatory text, fields and validation messages." },
  { name = "reason", description = "Visible explanation for an unavailable action." },
  { name = "commit", actionable = true, description = "A verb naming the effect of submitting this task." },
  { name = "close", actionable = true, description = "A visible way to request closing the dialog." },
]

keyboard = [
  { key = "Tab", context = "A dialog contains focus.", action = "next-control" },
  { key = "Shift+Tab", context = "A dialog contains focus.", action = "previous-control" },
  { key = "F6 / Shift+F6", context = "A modeless dialog participates in workspace navigation.", action = "cycle-regions" },
  { key = "Escape", context = "The topmost dialog has no open child popup.", action = "request-close" },
  { key = "Enter", context = "The Close or Cancel button has focus.", action = "request-close" },
  { key = "Space", context = "The Close or Cancel button has focus.", action = "request-close" },
  { key = "Enter", context = "The enabled action button has focus.", action = "submit-task" },
  { key = "Space", context = "The enabled action button has focus.", action = "submit-task" },
  { key = "Enter / Space", context = "Keep editing has focus in the discard question.", action = "resume-editing" },
  { key = "Enter / Space", context = "Discard changes has focus in the discard question.", action = "discard-draft" },
]

pointer_actions = [
  { gesture = "click", part = "close", action = "request-close" },
  { gesture = "click", part = "commit", action = "submit-task" },
  { gesture = "choose Keep editing in the child dialog", part = "close", action = "resume-editing" },
  { gesture = "choose Discard changes in the child dialog", part = "commit", action = "discard-draft" },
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
window.default = { background = "sem.surface.raised", border = "sem.border.strong" }
window.loading = { text = "sem.text.secondary" }
window.error = { border = "sem.border.strong" }
heading.default = { text = "sem.text.primary" }
content.default = { background = "sem.surface.base", text = "sem.text.primary" }
content.read-only = { border = "sem.border.subtle" }
reason.default = { text = "sem.text.primary", background = "sem.surface.base" }
commit.default = { background = "sem.surface.raised", text = "sem.text.primary" }
commit.hover = { background = "sem.surface.sunken" }
commit.focus = { outline = "sem.focus.ring" }
commit.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
commit.disabled = { text = "sem.text.muted" }
close.default = { background = "sem.surface.raised", text = "sem.text.primary" }
close.hover = { background = "sem.surface.sunken" }
close.focus = { outline = "sem.focus.ring" }
close.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
close.disabled = { text = "sem.text.muted" }

[density]
window.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
window.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
heading.compact = { margin-block = "sem.space.stack.sm" }
heading.comfortable = { margin-block = "sem.space.stack.md" }
content.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
content.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
reason.compact = { margin-block = "sem.space.stack.sm" }
reason.comfortable = { margin-block = "sem.space.stack.md" }
commit.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
commit.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
close.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
close.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }

[a11y]
role = "dialog"
name_source = "The visible task heading, for example Edit datum labels for bracket 27."
states = ["labelledby", "describedby", "modal", "busy", "disabled", "invalid", "errormessage"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Show the unmet condition next to the action it prevents. Keep the close path available while editing."
```

# Dialog

## Anatomy

A heading names the task and its scope. The content explains the change and holds
the fields. Put each reason beside its affected action. Keep a visible close control
and an explicit action such as **Save labels** in reach when the content scrolls.

```mermaid
flowchart TD
    A[Close requested] --> B{Would entries be lost?}
    B -->|No| C[Close and return focus]
    B -->|Yes| D[Ask about unsaved labels]
    D -->|Keep editing or Escape| E[Return to draft]
    D -->|Discard changes| C
```

## Behaviour

Use a modal dialog for a decision that must precede more work. Use a modeless
dialog for a comparison that can stay open while the inspector selects another
feature. Preserve the named target while the workspace selection changes.

Remember the invoking control before opening. Set initial focus to the first
editable field, the heading for long instructions or the least destructive choice
for a decision. Hover shades a button. Pressing it adds an accent. Keep its focus
outline visible. Read-only content permits selection and copying. Show why saving
is unavailable, for example “Datum A already uses this label. Choose another label.”

During saving, keep the draft and show **Saving labels**. Prevent a second submission.
On failure, retain every entry and show the returned error code, reason and remedy.
Focus the first affected field or the error summary. A close request during a pending
write must preserve the draft and disclose whether the write is still running.

## Keyboard

**Trap focus while modal.** Tab moves from content to footer actions. From the
last available control it wraps to the first. **Shift+Tab** wraps in reverse.
Keep Close reachable even with empty content. Outside controls are inert. **F6**
and **Shift+F6** cannot leave the topmost modal. In a modeless dialog, Tab can
leave the dialog and both F6 directions participate in the workspace cycle.

**Escape** first closes an open child popup. With no popup it requests the same
close as Cancel, the window close button or a pointer click on Close. Escape may
close immediately only if no entered data would be lost. Otherwise ask first.
Focus **Keep editing** in the question. Escape there returns to the original field
with its draft intact. Only explicit **Discard changes** abandons that draft.

**Enter** and **Space** activate the focused button. Enter in a multiline field
inserts a line break. Background clicks never discard data. On close, return focus
to the invoking control. If it no longer exists, focus the next surviving item in
that panel, then the panel heading as a fallback.

## Accessibility

Expose the heading as the dialog name. Set modal only when the background is inert.
Link a short instruction as a description, and pair each invalid field with its error.
Keep the active question above its parent in the accessibility tree. Clear busy before
announcing a failed save. In both densities, scroll the focused control fully into view.

## Do and don't

- **Do** return to the datum label field when the operator decides to keep editing.
- **Don't** bind Escape to automatic discard or place initial focus on Discard changes.
