```toml
# UX.COMP.DATA. Original specification and synthetic examples, CC-BY-4.0.
# Type tokens name their light binding. Resolve the same roles for the active
# theme, including floor. Density changes spacing without shrinking type.
format = "component-spec@1"
id = "comp.value"
title = "Value display"

[[parts]]
name = "reading"
actionable = true
description = "Focus target for the complete formatter output and its unit."

[[parts]]
name = "quantity"
description = "Tabular numerals, signs and precision markers as supplied."

[[parts]]
name = "unit"
description = "The supplied unit next to the quantity."

[[parts]]
name = "source"
description = "One provenance badge with shape and visible source text."

[[parts]]
name = "status"
description = "The supplied state glyph, pattern and full localised label."

[[parts]]
name = "disclosure"
description = "The visible elision marker and a tooltip with the full reading."

[[parts]]
name = "why"
actionable = true
description = "The Why? button for this specific record."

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

[tokens.reading.default]
background = "sem.surface.base"
text = "sem.text.primary"
typography = "type.body.light"

[tokens.reading.hover]
border = "sem.border.strong"

[tokens.reading.focus]
outline = "sem.focus.ring"

[tokens.reading.active]
background = "sem.surface.sunken"

[tokens.reading.disabled]
text = "sem.text.muted"

[tokens.reading.read-only]
border = "sem.border.strong"

[tokens.reading.error]
text = "sem.text.primary"
border = "sem.border.strong"

[tokens.reading.loading]
text = "sem.text.muted"

[tokens.quantity.default]
text = "sem.text.primary"
typography = "type.numeric.light"

[tokens.unit.default]
text = "sem.text.primary"
typography = "type.body.light"

[tokens.source.default]
text = "sem.text.primary"
typography = "type.label.light"

[tokens.status.default]
typography = "type.label.light"
conforms = "sem.status.conforms"
nonconforms = "sem.status.nonconforms"
indeterminate = "sem.status.indeterminate"
not-decidable = "sem.status.not-decidable"
not-evaluated = "sem.status.not-evaluated"
stale = "sem.status.stale"

[tokens.disclosure.default]
background = "sem.surface.raised"
text = "sem.text.primary"
typography = "type.numeric.light"

[tokens.why.default]
text = "sem.text.link"
typography = "type.label.light"

[tokens.why.focus]
outline = "sem.focus.ring"

[tokens.reason.default]
text = "sem.text.muted"
typography = "type.body.small.light"

[density.reading.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.reading.comfortable]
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
context = "At the start of the display."
action = "focus-reading"

[[keyboard]]
key = "Tab"
context = "On the reading with an available explanation."
action = "focus-why"

[[keyboard]]
key = "Shift+Tab"
context = "On Why?."
action = "focus-reading"

[[keyboard]]
key = "Enter"
context = "On the reading."
action = "show-full-value"

[[keyboard]]
key = "Escape"
context = "While the full value tooltip is open."
action = "dismiss-tooltip"

[[keyboard]]
key = "Ctrl+C"
context = "On a reading that can be copied."
action = "copy-full-value"

[[keyboard]]
key = "Enter"
context = "On Why?."
action = "open-explanation"

[[keyboard]]
key = "Space"
context = "On Why?."
action = "open-explanation"

[[keyboard]]
key = "Tab"
context = "On Why? or the reading when Why? is unavailable."
action = "leave-display"

[[pointer_actions]]
gesture = "click the reading or its elision marker"
part = "reading"
action = "show-full-value"

[[pointer_actions]]
gesture = "hover over an elided reading"
part = "reading"
action = "show-full-value"

[[pointer_actions]]
gesture = "click"
part = "why"
action = "open-explanation"

[a11y]
role = "group"
name_source = "The visible characteristic name and field, followed by the complete reading and unit."
states = ["busy", "disabled", "describedby", "details"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Keep the explanation beside the reading even when the Why? action is unavailable."
```

# Value display

## Anatomy

Read from the characteristic to its field, then the quantity and unit, source, decision and Why? action. This synthetic diameter has a trailing zero that belongs to the result.

```mermaid
flowchart LR
  A["Bore 3 · Actual"] --> B["12.040 mm"]
  B --> C["Computed · POINTS · UEC-1"]
  C --> D["Cross glyph · Nonconforms"]
  B --> E["Why?"]
```

The source is one badge containing the supplied provenance icon and localised term. Include the evaluation basis and supplied class for UEC-1 through UEC-3. For UEC-0, substitute “not evaluated” for the class inside the badge. Never display a numeric class badge or placeholder uncertainty in that case. Keep evidence labels such as Claimed and Declared input visible beside the reading.

## Behaviour

Show the formatter's output string verbatim with its unit. If the formatter already included the unit, display it once. Preserve every sign, zero, separator, space and rounding marker. Never re-round, truncate, pad, parse or re-format a value of record. Copy and announce the complete string. A request for another unit goes to the formatter.

Show **exactly one provenance badge** for the supplied source. Use `prov.measured` for Measured, `prov.computed` for Computed, `prov.entered` for Entered, `prov.reported` for Reported or `prov.suggested` for Suggested. A proposed value stays separate from the actual result. Never infer provenance from the digits or choose a default for absent source metadata. Show a reason in place of an incomplete record.

Render the supplied status glyph, pattern and text together in both densities. For example, show `state.not-decidable` with “Not decidable” and the reason. Any colour supplements these cues. Do not derive a decision from the displayed digits.

Comfortable spacing allows source and decision alongside the reading. Compact spacing reduces gaps first. If necessary wrap the badges onto another line. When width is still short, **visually elide with a visible ellipsis**. Keep the unit visible and leave the underlying string intact. If a partial number could be mistaken for a result, show only the ellipsis in the quantity slot. The accessible name and a focus-reachable tooltip always expose the full string and unit, including in a grid cell.

The default reading is read-only. Hover and focus reveal the tooltip for an elided reading. Activation keeps it open until dismissal or focus departure. Draw the focus ring on the surrounding base or raised surface. While loading, show “Loading result” in place of the reading. On error, name the missing record or formatter failure and show the supplied recovery action in its host. A disabled Why? keeps its reason visible, for example “No result has been recorded for this stage.”

## Keyboard

Tab reaches the reading and then Why? before leaving the group. Shift+Tab reverses that order. Enter on the reading shows its complete content again. Escape dismisses the tooltip without moving focus. Ctrl+C copies the same complete reading, including its unit. Enter or Space on Why? opens the explanation for the exact record and field. Reuse an open panel, including when this display is already inside it. Closing returns focus to the invoking action.

Inside a grid, use the active cell as the reading focus target. The grid's cell action key enters the controls. Restore grid navigation on leaving them. If the record is absent, keep the explanation of its absence in the focus order.

## Accessibility

Name the group with the characteristic and field. Name the reading with that context, the full formatted string and unit. Expose `value_of_record`, `entity_id` and the record's `basis` through the shell. Associate provenance, status and any reason as descriptions. Expose Why? as a button named for this characteristic, with the shell's command attribute. Link the tooltip without reading the same string twice. Announce busy, then the new reading or error once. Keep an unavailable action visibly and programmatically disabled.

## Do and don't

- Do preserve “12.040 mm” on screen, in the tooltip and on copy. Do not shorten it to “12.04 mm”.
- Do keep the supplied decision when two display strings look equal. Do not reproduce the decision rule in the component.
