```toml
# UX.COMP.DATA. Original specification and synthetic examples, CC-BY-4.0.
# Type tokens name their light binding. Resolve the same roles for the active
# theme, including floor. Density changes spacing without shrinking type.
format = "component-spec@1"
id = "comp.property-grid"
title = "Property grid"

[[parts]]
name = "field"
actionable = true
description = "An inspector row with a stable property key and an active value cell."

[[parts]]
name = "group"
actionable = true
description = "A section heading and disclosure for related fields."

[[parts]]
name = "name"
description = "Visible property name supplied by the field schema."

[[parts]]
name = "editor"
actionable = true
description = "A temporary draft for an editable setting."

[[parts]]
name = "unit"
description = "A persistent unit beside a quantity and its editor."

[[parts]]
name = "lock"
description = "A lock shape and the words Read-only."

[[parts]]
name = "record"
description = "The recorded value, provenance and evidence as a value display."

[[parts]]
name = "why"
actionable = true
description = "The Why? button for this specific record."

[[parts]]
name = "status"
description = "The supplied state glyph, pattern and full localised label."

[[parts]]
name = "reason"
description = "A visible explanation of the unavailable operation and the next step."

[states]
default = { applies = true }
hover = { applies = true }
focus = { applies = true }
active = { applies = true }
disabled = { applies = true }
read-only = { applies = true }
error = { applies = true }
loading = { applies = true }

[tokens.field.default]
background = "sem.surface.base"
text = "sem.text.primary"
typography = "type.body.light"

[tokens.field.hover]
border = "sem.border.strong"

[tokens.field.focus]
outline = "sem.focus.ring"

[tokens.field.active]
background = "sem.surface.sunken"

[tokens.field.disabled]
text = "sem.text.muted"

[tokens.field.read-only]
border = "sem.border.strong"

[tokens.field.error]
text = "sem.text.primary"
border = "sem.border.strong"

[tokens.field.loading]
text = "sem.text.muted"

[tokens.group.default]
text = "sem.text.primary"
typography = "type.label.light"
background = "sem.surface.raised"

[tokens.group.focus]
outline = "sem.focus.ring"

[tokens.name.default]
text = "sem.text.primary"
typography = "type.body.light"

[tokens.editor.default]
text = "sem.text.primary"
typography = "type.body.light"

[tokens.editor.focus]
outline = "sem.focus.ring"

[tokens.unit.default]
text = "sem.text.primary"
typography = "type.label.light"

[tokens.lock.default]
text = "sem.text.primary"
typography = "type.label.light"

[tokens.record.default]
text = "sem.text.primary"
typography = "type.numeric.light"

[tokens.why.default]
text = "sem.text.link"
typography = "type.label.light"

[tokens.why.focus]
outline = "sem.focus.ring"

[tokens.status.default]
typography = "type.label.light"
conforms = "sem.status.conforms"
nonconforms = "sem.status.nonconforms"
indeterminate = "sem.status.indeterminate"
not-decidable = "sem.status.not-decidable"
not-evaluated = "sem.status.not-evaluated"
stale = "sem.status.stale"

[tokens.reason.default]
text = "sem.text.muted"
typography = "type.body.small.light"

[density.field.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.field.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[density.group.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.group.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[density.editor.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.editor.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[density.why.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.why.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[[keyboard]]
key = "Tab"
context = "On entry or after the last active editor control."
action = "next-control"

[[keyboard]]
key = "Shift+Tab"
context = "Moving backwards through the inspector."
action = "previous-control"

[[keyboard]]
key = "Up"
context = "In the grid outside edit mode."
action = "previous-row"

[[keyboard]]
key = "Down"
context = "In the grid outside edit mode."
action = "next-row"

[[keyboard]]
key = "Left"
context = "On an expanded group."
action = "collapse"

[[keyboard]]
key = "Right"
context = "On a collapsed group."
action = "expand"

[[keyboard]]
key = "Left"
context = "On a field."
action = "focus-group"

[[keyboard]]
key = "Right"
context = "On an expanded group."
action = "first-field"

[[keyboard]]
key = "Home"
context = "In the grid outside edit mode."
action = "first-row"

[[keyboard]]
key = "End"
context = "In the grid outside edit mode."
action = "last-row"

[[keyboard]]
key = "Page Up"
context = "In the grid outside edit mode."
action = "page-up"

[[keyboard]]
key = "Page Down"
context = "In the grid outside edit mode."
action = "page-down"

[[keyboard]]
key = "F2"
context = "On a writable field."
action = "edit"

[[keyboard]]
key = "Enter"
context = "On a writable field."
action = "edit"

[[keyboard]]
key = "Enter"
context = "In a valid single-line editor."
action = "submit"

[[keyboard]]
key = "Escape"
context = "In a field editor."
action = "discard"

[[keyboard]]
key = "Space"
context = "On a boolean draft."
action = "toggle-draft"

[[keyboard]]
key = "Alt+Down"
context = "On a choice draft."
action = "show-options"

[[keyboard]]
key = "Up"
context = "In a choice list."
action = "previous-option"

[[keyboard]]
key = "Down"
context = "In a choice list."
action = "next-option"

[[keyboard]]
key = "Enter"
context = "In a choice list."
action = "choose-option"

[[keyboard]]
key = "Escape"
context = "In a choice list."
action = "dismiss-options"

[[keyboard]]
key = "F2"
context = "On a value of record."
action = "focus-why"

[[keyboard]]
key = "Space"
context = "On Why?."
action = "open-explanation"

[[keyboard]]
key = "Enter"
context = "On Why?."
action = "open-explanation"

[[keyboard]]
key = "Escape"
context = "On Why?."
action = "focus-field"

[[keyboard]]
key = "Ctrl+C"
context = "On a focused recorded quantity."
action = "copy-record"

[[keyboard]]
key = "Enter"
context = "On Apply."
action = "submit"

[[keyboard]]
key = "Enter"
context = "On Cancel."
action = "discard"

[[pointer_actions]]
gesture = "click"
part = "field"
action = "focus-field"

[[pointer_actions]]
gesture = "click an expanded heading"
part = "group"
action = "collapse"

[[pointer_actions]]
gesture = "click a collapsed heading"
part = "group"
action = "expand"

[[pointer_actions]]
gesture = "click the edit affordance"
part = "editor"
action = "edit"

[[pointer_actions]]
gesture = "click Apply"
part = "editor"
action = "submit"

[[pointer_actions]]
gesture = "click Cancel"
part = "editor"
action = "discard"

[[pointer_actions]]
gesture = "click a checkbox"
part = "editor"
action = "toggle-draft"

[[pointer_actions]]
gesture = "click a choice field"
part = "editor"
action = "show-options"

[[pointer_actions]]
gesture = "click a choice"
part = "editor"
action = "choose-option"

[[pointer_actions]]
gesture = "click"
part = "why"
action = "open-explanation"

[a11y]
role = "grid"
name_source = "The Properties heading plus selected entity name or selected entity count."
states = ["activedescendant", "readonly", "busy", "disabled", "describedby", "rowcount", "colcount"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Show the lock and the reason in the row. Keep the reason visible when its editor cannot receive focus."
```

# Property grid

## Anatomy

The heading names the selected entity or the number of entities. Inside each collapsible group a field places its name, value or editor, unit and applicable action together. Put the lock, status and any reason on the same row or a directly adjacent line. The following synthetic selection separates the setting from the evidence.

```mermaid
flowchart TD
  A["Bore 7 · Properties"] --> B["Definition"]
  A --> C["Results"]
  B --> D["Nominal · 10.000 mm · Edit"]
  C --> E["Actual · 10.003 mm · Lock · Read-only"]
  E --> F["Why?"]
```

## Behaviour

Start with committed values for the current selection. Build an editor only when the property declares an applicable registry edit command. Use its schema for decimal syntax, bounds, choices and units. Show the SI unit immediately next to **every editable quantity**, including during entry, validation, submission and retry. Keep the unit on the same line as the entry in compact and comfortable density. Wrap the field name or move the explanation below it before reducing the target area.

- Hover identifies the row. Focus draws the ring around the current cell or group control against its base or raised margin. Activation creates a temporary draft. Text, including imported names, is plain untrusted content. Make control and direction overrides visible.
- A field without a command has a lock cue and the text “Read-only”. Keep its value and reason reachable. If permission or run state disables an otherwise available command, retain the lock, show the specific reason and say how to proceed. For example, “This run is sealed. Choose an editable run to change the nominal.”
- Only common fields appear for a multiple selection. Show “Mixed” for differing inputs and a count of affected entities. Keep mixed values untouched until the user enters a replacement. Require compatible units and an eligible edit for every affected entity. Show the scope before submission.
- Submit edits as registry commands through the shell bus. For the sample nominal, send the decimal string `10.000` and unit `mm` to the declared command. Keep the draft separate from document state. Use a declared batch command if available, otherwise submit one command per entity. Show individual failures and retain the source response for every success. Refresh from accepted state. Never apply a draft directly to the model.
- While loading show “Loading properties” and the selection name. During submission mark affected rows busy and prevent duplicate commits. A rejected draft stays accessible with the returned error code, reason and correction beside the editor. When the selection changes, close any unsent draft with a visible discard choice. Match late responses by entity and field ID so they cannot populate another selection.
- A recorded result is permanently read-only. Use `comp.value` for the exact kernel string and unit, one provenance badge and the Why? action. Include the evaluation basis and supplied class for UEC-1 through UEC-3 in the badge. For UEC-0, substitute “not evaluated” for the class and omit any numeric uncertainty. Show the supplied status glyph and status text even in compact rows. Colour is supplementary. Keep a missing result separate from a zero reading.

## Keyboard

Tab enters the last visible field or the first group and leaves the grid after its active controls. Shift+Tab reverses. Up and Down traverse visible rows. Left on a field returns to its heading. Left closes an open group and Right opens one or enters its first field. Home and End reach the first and last visible row. Page Up and Page Down move one visible page, clamped at the ends. Collapsing a group returns focus to its header. With no selection, expose “Select an element to inspect” at the panel heading.

F2 or Enter starts editing. Space changes a boolean draft. Alt+Down opens choices, arrows navigate and Enter accepts a choice into the draft. Escape dismisses an open choice list first. Enter in the single-line editor submits, Escape cancels before submission. Moving focus alone never commits. Tab reaches Apply and Cancel where present. On acceptance return to the same property. On a record, Ctrl+C copies the complete reading and F2 focuses Why?. Enter or Space opens its explanation. Escape returns to the field.

## Accessibility

Expose the heading as the grid name, group headings as expandable rows with their span and level, and each field as a named row header and value cell. Associate the unit and any reason with the editor. Announce “Mixed”, scope, read-only, disabled, invalid and busy state changes, followed by the accepted value or error. A cell holding a record exposes `value_of_record`, `basis`, `entity_id` and the command on Why?. Describe the lock once through its text. A read-only quantity remains navigable and copyable.

## Do and don't

- Do leave the recorded actual intact while editing a nominal. Do not put an editor on the actual result.
- Do show “Mixed” with the number of affected bores. Do not fill the draft from the first bore.
