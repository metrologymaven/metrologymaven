```toml
# UX.COMP.CONT · CC-BY-4.0
format = "component-spec@1"
id = "comp.stepper"
title = "Wizard and workflow rail"

parts = [
  { name = "rail", description = "An ordered list of steps for the current job." },
  { name = "step", actionable = true, description = "The step number and concise task title." },
  { name = "state", description = "A shape paired with Pending, Current, Done or Blocked." },
  { name = "reason", description = "The missing input and recovery instruction beside a blocked step." },
  { name = "work", description = "The current step's fields or a completed step opened for review." },
  { name = "back", actionable = true, description = "Revisits the preceding available step without losing draft entries." },
  { name = "next", actionable = true, description = "Checks the current step and advances on success." },
]

keyboard = [
  { key = "F6", context = "The workflow rail has focus.", action = "next-region" },
  { key = "Shift+F6", context = "The workflow rail has focus.", action = "previous-region" },
  { key = "ArrowUp / ArrowDown", context = "A step in a vertical rail has focus.", action = "move-step-focus" },
  { key = "ArrowLeft / ArrowRight", context = "A step in a horizontal wizard header has focus.", action = "move-step-focus" },
  { key = "Home / End", context = "Focus is on a step.", action = "jump-to-edge" },
  { key = "Enter", context = "A current or completed step has focus.", action = "open-step" },
  { key = "Space", context = "A current or completed step has focus.", action = "open-step" },
  { key = "Tab / Shift+Tab", context = "Inside the wizard.", action = "traverse-controls" },
  { key = "Enter", context = "Back has focus.", action = "previous-step" },
  { key = "Space", context = "Back has focus.", action = "previous-step" },
  { key = "Enter", context = "Next has focus.", action = "validate-and-advance" },
  { key = "Space", context = "Next has focus.", action = "validate-and-advance" },
]

pointer_actions = [
  { gesture = "click", part = "step", action = "open-step" },
  { gesture = "click", part = "back", action = "previous-step" },
  { gesture = "click", part = "next", action = "validate-and-advance" },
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
rail.default = { background = "sem.surface.raised", border = "sem.border.strong" }
rail.loading = { text = "sem.text.secondary" }
rail.error = { border = "sem.border.strong" }
step.default = { background = "sem.surface.raised", text = "sem.text.primary" }
step.hover = { background = "sem.surface.sunken" }
step.focus = { outline = "sem.focus.ring" }
step.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
step.disabled = { text = "sem.text.muted" }
state.default = { text = "sem.text.secondary" }
reason.default = { text = "sem.text.primary", background = "sem.surface.base" }
work.default = { background = "sem.surface.base", text = "sem.text.primary" }
work.read-only = { border = "sem.border.subtle" }
back.default = { background = "sem.surface.raised", text = "sem.text.primary" }
back.hover = { background = "sem.surface.sunken" }
back.focus = { outline = "sem.focus.ring" }
back.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
back.disabled = { text = "sem.text.muted" }
next.default = { background = "sem.surface.raised", text = "sem.text.primary" }
next.hover = { background = "sem.surface.sunken" }
next.focus = { outline = "sem.focus.ring" }
next.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
next.disabled = { text = "sem.text.muted" }

[density]
rail.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
rail.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
step.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
step.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
state.compact = { margin-block = "sem.space.stack.sm" }
state.comfortable = { margin-block = "sem.space.stack.md" }
reason.compact = { margin-block = "sem.space.stack.sm" }
reason.comfortable = { margin-block = "sem.space.stack.md" }
work.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
work.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
back.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
back.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
next.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
next.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }

[a11y]
role = "navigation"
name_source = "The visible job title, with the part or run identifier when needed."
states = ["labelledby", "current", "disabled", "describedby", "busy", "posinset", "setsize"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Write the reason under every blocked title. Repeat it beside Next when the same prerequisite prevents advancing."
```

# Wizard and workflow rail

## Anatomy

Use the same numbered list across the top of a wizard or down the side of a job.
Each row contains its number, title, state glyph, state word and any reason. The
work area holds the selected step. Back and Next remain below its fields.

```mermaid
flowchart TD
    A["1 · Load bracket · Done"] --> B["2 · Select datums · Current"]
    B --> C["3 · Align scans · Blocked"]
    C --- D["Select the secondary datum on the bracket."]
    C --> E["4 · Inspect bores · Pending"]
```

## Behaviour

Give every step a glyph and visible state text, even when the rail is compact.

| State | Glyph | What the operator can do |
| --- | --- | --- |
| Pending | Hollow circle | Read the title and the preceding step to finish first. |
| Current | Filled pointer | Return to the in-progress fields. |
| Done | Check mark | Review the saved inputs. |
| Blocked | Bar across a circle | Read which prerequisite failed and how to supply it. |

One step is current while the wizard is in progress. Finishing can leave all steps
done. Reviewing a completed step keeps its fields read-only and preserves the current
draft. Back preserves entries. Next checks the inputs once and advances only when
the following step is available. Keep an unavailable Next visible with its reason.
When a prerequisite changes, refresh affected states and reasons together. Keep
the reason visible until the prerequisite is satisfied.

Hover shades the step. Pressing it accents the edge. Draw the focus ring on the
focused control independently of the current-step glyph. While checking inputs,
show the step title with **Checking** and prevent repeated submissions. A failed
check keeps the entries, displays the supplied error and moves focus to the first
invalid field. A blocked dependency can have a reason even when no field is invalid.

## Keyboard

**F6** and **Shift+F6** cycle workspace regions in either direction. Inside a modal
wizard the dialog confines focus. **Tab** enters the list once at its current step.
When every step is done, enter at the last focused step if it still exists,
otherwise at the first completed step. Tab then traverses the work area and
available footer controls. **Shift+Tab** reverses
the sequence. With no steps, announce the empty state and omit the list stop.

Use **Up** and **Down** on a vertical rail or **Left** and **Right** across a row.
Stop at each end. **Home** and **End** reach the first and last steps. Allow focus
on every step to read its reason. **Enter** or **Space** opens the current or a done
step and focuses its work heading. The same keys operate Back and Next. Back is
unavailable on the first step. At the last step, name the final action explicitly.

## Accessibility

Expose named navigation containing an ordered list of step buttons. Give each its
position, total, title and state. Mark the current step with the current property.
Hide redundant glyphs from speech. Associate the disabled state with its visible
explanation. Announce a changed prerequisite once and leave focus where it is.
Expose a busy work area while checking.

## Do and don't

- **Do** let an operator read “Select the secondary datum” at step 3 while working on step 2.
- **Don't** use a completed step's check mark to imply a part conforms.
