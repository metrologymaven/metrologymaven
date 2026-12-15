```toml
# UX.COMP.CMD, CC-BY-4.0
format = "component-spec@1"
id = "comp.arg-form"
title = "Command argument form"

parts = [
  { name = "heading", description = "Command title, ID, class icon and text code." },
  { name = "label", description = "Catalogue name and required or optional text for one parameter." },
  { name = "field", actionable = true, description = "Generated value editor or picker for one schema path." },
  { name = "unit", actionable = true, description = "Unit selector inside the quantity editor." },
  { name = "list-action", actionable = true, description = "Add, remove or move an item within a list." },
  { name = "reason", description = "Field validation, gate or refusal text beside the affected control." },
  { name = "dry-run", actionable = true, description = "Optional action to preview the validated arguments." },
  { name = "preview", description = "Read-only result for the current argument values." },
  { name = "run", actionable = true, description = "Submit action named for the actual effect." },
  { name = "cancel", actionable = true, description = "Request closure while protecting unsent edits." },
]

keyboard = [
  { key = "Tab", context = "Within the form.", action = "next-control" },
  { key = "Shift+Tab", context = "Within the form.", action = "previous-control" },
  { key = "Text input", context = "An editable field has focus.", action = "edit-value" },
  { key = "Space", context = "A checkbox has focus.", action = "toggle-value" },
  { key = "Enter / Space", context = "A picker has focus.", action = "open-picker" },
  { key = "ArrowUp / ArrowDown", context = "A picker is open.", action = "browse-options" },
  { key = "Enter", context = "A picker choice has focus.", action = "choose-option" },
  { key = "Escape", context = "A picker is open.", action = "close-picker" },
  { key = "Enter / Space", context = "Add item has focus.", action = "add-item" },
  { key = "Enter / Space", context = "Remove item has focus.", action = "remove-item" },
  { key = "Enter / Space", context = "Move up or Move down has focus.", action = "move-item" },
  { key = "Enter / Space", context = "Dry run has focus.", action = "preview-command" },
  { key = "Enter / Space", context = "Run has focus.", action = "submit-command" },
  { key = "Enter / Space", context = "Cancel has focus.", action = "request-close" },
  { key = "Escape", context = "The dry-run preview has focus.", action = "close-preview" },
  { key = "Escape", context = "The unsent form is the top layer.", action = "request-close" },
]

pointer_actions = [
  { gesture = "edit text", part = "field", action = "edit-value" },
  { gesture = "click", part = "field", action = "toggle-value" },
  { gesture = "click picker", part = "field", action = "open-picker" },
  { gesture = "click", part = "unit", action = "open-picker" },
  { gesture = "choose a value", part = "field", action = "choose-option" },
  { gesture = "choose a unit", part = "unit", action = "choose-option" },
  { gesture = "click Add", part = "list-action", action = "add-item" },
  { gesture = "click Remove", part = "list-action", action = "remove-item" },
  { gesture = "click Move up or Move down", part = "list-action", action = "move-item" },
  { gesture = "click", part = "dry-run", action = "preview-command" },
  { gesture = "click", part = "run", action = "submit-command" },
  { gesture = "click", part = "cancel", action = "request-close" },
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
heading.default = { text = "sem.text.primary" }
label.default = { text = "sem.text.primary" }
field.default = { background = "sem.surface.raised", text = "sem.text.primary" }
field.hover = { background = "sem.surface.sunken" }
field.focus = { outline = "sem.focus.ring" }
field.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
field.disabled = { text = "sem.text.muted" }
unit.default = { background = "sem.surface.raised", text = "sem.text.primary" }
unit.hover = { background = "sem.surface.sunken" }
unit.focus = { outline = "sem.focus.ring" }
unit.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
unit.disabled = { text = "sem.text.muted" }
list-action.default = { background = "sem.surface.raised", text = "sem.text.primary" }
list-action.hover = { background = "sem.surface.sunken" }
list-action.focus = { outline = "sem.focus.ring" }
list-action.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
list-action.disabled = { text = "sem.text.muted" }
reason.default = { text = "sem.text.primary" }
dry-run.default = { background = "sem.surface.raised", text = "sem.text.primary" }
dry-run.hover = { background = "sem.surface.sunken" }
dry-run.focus = { outline = "sem.focus.ring" }
dry-run.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
dry-run.disabled = { text = "sem.text.muted" }
preview.default = { background = "sem.surface.sunken", text = "sem.text.primary" }
run.default = { background = "sem.surface.raised", text = "sem.text.primary" }
run.hover = { background = "sem.surface.sunken" }
run.focus = { outline = "sem.focus.ring" }
run.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
run.disabled = { text = "sem.text.muted" }
cancel.default = { background = "sem.surface.raised", text = "sem.text.primary" }
cancel.hover = { background = "sem.surface.sunken" }
cancel.focus = { outline = "sem.focus.ring" }
cancel.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
cancel.disabled = { text = "sem.text.muted" }
field.read-only = { border = "sem.border.subtle" }
field.error = { border = "sem.border.strong" }
preview.loading = { text = "sem.text.secondary" }

[density]
heading.compact = { gap = "sem.space.gap.xs" }
heading.comfortable = { gap = "sem.space.gap.sm" }
label.compact = { gap = "sem.space.gap.xs" }
label.comfortable = { gap = "sem.space.gap.sm" }
field.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
field.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
unit.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
unit.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
list-action.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
list-action.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
reason.compact = { gap = "sem.space.gap.xs" }
reason.comfortable = { gap = "sem.space.gap.sm" }
dry-run.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
dry-run.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
preview.compact = { gap = "sem.space.gap.xs" }
preview.comfortable = { gap = "sem.space.gap.sm" }
run.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
run.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
cancel.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
cancel.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }

[a11y]
role = "form"
name_source = "The translated command title in the heading."
states = ["labelledby", "busy", "disabled", "describedby", "required", "invalid", "readonly", "expanded", "controls"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Place the catalogue refusal or field error beside the affected input and repeat the blocking reason next to Run and Dry run."
```

# Command argument form

## Anatomy

The heading identifies a versioned command by title, ID, side-effect icon and code.
Generate one labelled control per parameter from `params_schema`. Place any reason
under its field. Follow the last field with **Dry run** when supported, a read-only
preview area, the named Run action and **Cancel**. Compact layout stacks long labels
and reasons while keeping the unit visible alongside its value.

| Parameter type | Single control | What the person sees |
| --- | --- | --- |
| Quantity with unit | Quantity editor | Decimal text and an explicit, kind-restricted unit selector together. |
| Enum | Choice list | Translated options that preserve schema values. |
| Boolean | Checkbox | A checked or unchecked value next to the label. |
| String | Text field | Plain text with any length or pattern constraint. |
| Entity reference | Entity picker | Matching entities by name and stable ID, with keyboard search. |
| Handle to an approved root | Approved-root handle picker | Permitted roots and eligible entries inside the chosen root. |
| List | Ordered list editor | Item controls, positions and explicit Add, Remove, Move up and Move down buttons. |

Use the [manifest mapping](notes/manifest-mapping.md) to resolve overlapping string
annotations and generate list items recursively. Distinguish an omitted optional
field from an explicit false, empty or nullable value. Show an optional field's
presence checkbox with the field label. Use the same editor for that field when set.

```mermaid
flowchart TD
    A["Edit arguments"] --> B{"Schema and context valid?"}
    B -->|No| C["Show reason at field"]
    C --> A
    B -->|Yes| D["Choose an action"]
    D -->|Dry run supported| E["Show preview"]
    E -->|Edit| A
    E -->|Return| D
    D -->|Run| F["Recheck gates and submit"]
```

## Behaviour

Show a unit symbol at all times for every `x-quantity` field, including nested and
read-only values. Offer only units from that quantity kind in the bound catalogue.
Use `x-unit` only as a compatible initial hint. For length, reject `deg` even on
restored input. An unavailable catalogue, unknown kind or incompatible unit blocks
submission with a reason. Revalidate after a unit change and keep the authored
digits visible. Check bounds against SI using exact factors. Normalise decimal
separators without passing through a binary float. Thus `12,5` in a decimal-comma
locale becomes `"12.5"` and `12.3450 mm` submits `{"value":"12.3450","unit":"mm"}`.

The fixture's `tolerance` has `type: number` and `x-quantity: length` on the same
schema node. The number describes the normalised SI value. For both preview and
execution the form's ShellBus adapter sends the authored literal object above.
At the bus validation boundary, `CORE.BUS.PIPE.VALID` recognises the object via
`x-quantity`, delegates to `CORE.BUS.UNIT` and checks the resulting SI number
against the type and numeric bounds. The original literal remains available for
the journal. A generic JSON Schema validator alone cannot perform this conversion.
If the adapter cannot carry that format, block both actions with an explanation.
Show malformed literal, range and unit failures at the field. Preserve the draft
and never retry as a bare number, drop the unit or weaken the schema.

**Forbid a raw file-path field for every principal.** Always use the approved-root
handle picker for a top-level `path_like` string. A nested path annotation is
invalid. Block preview and submission and report the schema error. Never fall
back to a text field for that input. The picker lists only
granted roots of the required kind and enforces the declared file restrictions.
With no eligible root, disable the picker with the reason. Reject raw-path paste,
drop and text fallbacks. Recheck the handle at submission. Render `x-untrusted`
strings as plain data even inside errors or a preview.

At rest show schema defaults and required markers. Hover highlights a target, focus
outlines it and a press marks it active. Keep read-only evidence selectable. Report
invalid input inline, preserve the values and disable blocked actions with the
refusal text. While loading choices or waiting for a reply, show what is pending
and prevent duplicate submissions.

Offer **Dry run** only when the shell reports support. Send validated arguments
with the separate `dry_run` flag set. Label the preview as uncommitted. Clear it
on any edit, selection or context change. Preview failure keeps the form open
without falling back to execution. Only explicit Run requests normal execution.
Revalidate, show any required non-undoable confirmation and respect the actual
principal and gates. Keep failures editable and identify a filed request as pending.

## Keyboard

Tab follows visual field order, visiting a quantity's value then unit and a list's
items then their actions. Continue through Dry run when present, preview links,
Run and Cancel. Shift+Tab reverses. A modal form cycles at its ends. An embedded
form returns to its host's tab order. With no fields, start at the first action.

Space toggles a checkbox. Enter or Space opens a picker. Up and Down browse within
bounds, Enter accepts a choice and Escape restores the prior one. An empty picker
explains why. Focus the new item after Add and the nearest remaining item or Add
after Remove. Disable moves past either edge with a reason. Enter or Space activates
a focused button. Enter in a field never dispatches a command.

A focused dry-run preview is a separate layer. Escape there closes only the
preview and restores focus to Dry run with the arguments intact. With no picker
or preview open, Escape, Cancel and the window close control request the same
[dialog close](dialog.md). Close immediately only when no entered data would be
lost. Otherwise ask before closing and focus **Keep editing** by default. Choosing
it or pressing Escape in that question returns to the original field with its
draft intact. Only explicit **Discard changes** abandons edits. Restore focus to
the opener when the form actually closes.

## Accessibility

Name the form from its heading and each field from the parameter's catalogue label.
Use `<command id>/<parameter path>` for field IDs. Associate units, required state,
constraints and errors with their fields. Expose native-equivalent checkbox, list,
picker and button states, including disabled, read-only and expanded. Announce
list changes and preview results. On validation failure identify the first invalid
field and explain what to correct.

## Do and don't

- Do keep the full authored decimal, selected unit and editable input on a failed preview.
- Don't convert a rejected picker or unknown quantity into an unrestricted text field.
