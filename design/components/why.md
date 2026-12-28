```toml
# UX.COMP.WHY. Licence CC-BY-4.0.
format = "component-spec@1"
id = "comp.why"
title = "Why?"

[[parts]]
name = "panel"
description = "A side panel for one result at the revision the user inspected."

[[parts]]
name = "heading"
description = "Why? followed by the characteristic and run, with a heading for each section."

[[parts]]
name = "actual"
description = "The shared value display with its original formatting and evidence cues."

[[parts]]
name = "source"
actionable = true
description = "An underlined link to the exact record, input, definition, statement or journal entry."

[[parts]]
name = "identifier"
description = "Selectable, wrapping ID, version or digest alongside the source name."

[[parts]]
name = "outcome"
description = "The recorded decision glyph, outcome text and any reason."

[[parts]]
name = "copy"
actionable = true
description = "A button beside each identifier that copies exactly that field."

[[parts]]
name = "reason"
description = "An inline explanation of missing data, a disabled action or a failed request."

[[parts]]
name = "fix"
actionable = true
description = "A link to the recovery action offered for a recorded reason."

[[parts]]
name = "feedback"
description = "Brief progress, completion or clipboard feedback, also announced to assistive technology."

[[parts]]
name = "close"
actionable = true
description = "The Close button in the panel header."

[states]
default = { applies = true }
hover = { applies = true }
focus = { applies = true }
active = { applies = true }
disabled = { applies = true }
read-only = { applies = true }
error = { applies = true }
loading = { applies = true }

[tokens.panel.default]
background = "sem.surface.raised"
border = "sem.border.strong"

[tokens.panel.read-only]
background = "sem.surface.raised"

[tokens.panel.loading]
text = "sem.text.secondary"

[tokens.heading.default]
text = "sem.text.primary"

[tokens.heading.focus]
outline = "sem.focus.ring"

[tokens.actual.default]
text = "sem.text.primary"

[tokens.source.default]
text = "sem.text.link"

[tokens.source.hover]
background = "sem.surface.sunken"

[tokens.source.focus]
outline = "sem.focus.ring"

[tokens.source.active]
border = "sem.border.strong"

[tokens.source.disabled]
text = "sem.text.muted"

[tokens.identifier.default]
text = "sem.text.secondary"

[tokens.outcome.default]
text = "sem.text.primary"
conforms = "sem.status.conforms"
nonconforms = "sem.status.nonconforms"
indeterminate = "sem.status.indeterminate"
not-decidable = "sem.status.not-decidable"

[tokens.copy.default]
text = "sem.text.primary"

[tokens.copy.hover]
background = "sem.surface.sunken"

[tokens.copy.focus]
outline = "sem.focus.ring"

[tokens.copy.active]
border = "sem.border.strong"

[tokens.copy.disabled]
text = "sem.text.muted"

[tokens.reason.default]
text = "sem.text.secondary"

[tokens.reason.error]
text = "sem.text.primary"

[tokens.fix.default]
text = "sem.text.link"

[tokens.fix.hover]
background = "sem.surface.sunken"

[tokens.fix.focus]
outline = "sem.focus.ring"

[tokens.fix.active]
border = "sem.border.strong"

[tokens.fix.disabled]
text = "sem.text.muted"

[tokens.feedback.default]
text = "sem.text.secondary"

[tokens.feedback.error]
text = "sem.text.primary"

[tokens.close.default]
text = "sem.text.primary"

[tokens.close.hover]
background = "sem.surface.sunken"

[tokens.close.focus]
outline = "sem.focus.ring"

[tokens.close.active]
border = "sem.border.strong"

[density.panel.compact]
padding-inline = "sem.space.inset.sm"
section-gap = "sem.space.stack.sm"
item-gap = "sem.space.gap.xs"

[density.panel.comfortable]
padding-inline = "sem.space.inset.md"
section-gap = "sem.space.stack.md"
item-gap = "sem.space.gap.sm"

[density.source.compact]
min-height = "size.target.min"

[density.source.comfortable]
min-height = "size.target.min"

[density.copy.compact]
min-height = "size.target.min"

[density.copy.comfortable]
min-height = "size.target.min"

[density.fix.compact]
min-height = "size.target.min"

[density.fix.comfortable]
min-height = "size.target.min"

[density.close.compact]
min-height = "size.target.min"

[density.close.comfortable]
min-height = "size.target.min"

[[keyboard]]
key = "Tab"
context = "Focus is in the panel."
action = "next-control"

[[keyboard]]
key = "Shift+Tab"
context = "Focus is in the panel."
action = "previous-control"

[[keyboard]]
key = "F6"
context = "Focus is in the panel."
action = "next-region"

[[keyboard]]
key = "Shift+F6"
context = "Focus is in the panel."
action = "previous-region"

[[keyboard]]
key = "Enter"
context = "A source link has focus."
action = "open-source"

[[keyboard]]
key = "Enter"
context = "A suggested fix link has focus."
action = "open-fix"

[[keyboard]]
key = "Enter"
context = "An ID or digest copy button has focus."
action = "copy-field"

[[keyboard]]
key = "Space"
context = "An ID or digest copy button has focus."
action = "copy-field"

[[keyboard]]
key = "Enter"
context = "Close has focus."
action = "close-panel"

[[keyboard]]
key = "Space"
context = "Close has focus."
action = "close-panel"

[[keyboard]]
key = "Escape"
context = "Focus is in the panel and no child popover is open."
action = "close-panel"

[[pointer_actions]]
gesture = "click"
part = "source"
action = "open-source"

[[pointer_actions]]
gesture = "click"
part = "fix"
action = "open-fix"

[[pointer_actions]]
gesture = "click"
part = "copy"
action = "copy-field"

[[pointer_actions]]
gesture = "click"
part = "close"
action = "close-panel"

[a11y]
role = "region"
name_source = "The visible Why? heading, characteristic name and run ID."
states = ["labelledby", "describedby", "busy", "disabled", "live"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.raised", "sem.surface.sunken"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Place the supplied reason beside the affected control and associate it with that control."
```

# Why?

Open **Why?** beside an actual value to trace it back to the inputs and the
journal entry that recorded it. The panel stays beside the work so an inspector
can select an input on the drawing and check which points contributed.

## Anatomy

The header names the characteristic and run and has a **Close** button.
Keep these six headings in reading and focus order, even when a section has
no data.

1. **Value.** Reuse the [value display](value.md) (`comp.value`). Show the
   formatter string verbatim, its unit, exactly one provenance badge and
   the supplied status glyph and text. Link the result and characteristic.
   Keep the whole number, all trailing zeros and every formatter marker.
   Never round, truncate or reformat it. If space runs out, use the value
   display's visible elision marker, full accessible name and focus-reachable
   tooltip. Keep any provisional interpretation label before the value.
2. **Algorithm.** Link the exact algorithm ID and version to its definition.
   Show the kernel version separately when supplied. For a standards-based
   result, link the interpretation record and expose the supplied designator,
   edition and clause as structured `standards_ref` fields. Use project
   string-table wording and cite the clause without reproducing its text.
3. **Inputs.** Give each input its own row in recorded order. Link the entity
   name and ID to the revision identified by the adjacent digest. Keep
   repeated names separate. Let long digests wrap between characters.
4. **Decision.** Link the versioned rule ID and the recorded decision.
   Show the outcome glyph and its localised text together, using the pair
   from the [status palette](../tokens/status.json). For `NOT_DECIDABLE`
   keep the recorded reason and any offered fix beside the outcome. A
   missing rule leaves this section visible.
5. **Uncertainty.** Link the source statement and show its assigned class
   and explanation. For **UEC-0** display **“not evaluated”**, the
   not-evaluated glyph and the recorded reason. Never display a number for
   UEC-0, including zero, a numeric class badge or a placeholder uncertainty.
   For **UEC-1**, **UEC-2** and **UEC-3**, show the supplied class label,
   method and any formatter-provided uncertainty or interval with its unit.
   Retain claimed, declared-input and uncharacterized-input labels where
   present. Link the cited model, contributors and validation records.
6. **Journal entry.** Link the full entry hash to the exact event in the
   journal. Include the run link and a copy button for the hash. Keep the
   entry hash separate from input and statement digests.

## Behaviour

**Open and inspect.** Click **Why?** or press Enter or Space on the source
value's **Why?** button. Show a single read-only panel pinned to that result
and revision. Move focus to its heading. A second request for the same
result returns focus there. An explicit **Why?** request for a different
result replaces the contents. Selecting a source alone keeps the original
trace open. Discard late responses for the previous result.

**Follow a source.** Every named entity, including one mentioned in a
reason, is a keyboard-reachable link. Open or select its exact version.
Use the linked ID and digest from the result even if the current revision
has a newer entity with the same name. Underline links at rest, shade the
hovered target, outline the focused target and mark the pressed target
until release. Keep actions available in both densities.

**Copy.** Put a separate **Copy ID** or **Copy digest** button beside each
ID or digest. Copy only the full recorded string, including its prefix and
version when present. Omit display line breaks and elision marks. Keep
focus on the button and announce success only after the clipboard accepts
the text. On failure, display the reason and leave the full text selectable.

**Empty, loading and unavailable data.** With no selected result, keep the
six headings and show “Select a result to inspect” in the panel. While a
section loads, show a progress message under its heading. A known empty
input list reads “No inputs recorded”. For an unavailable section or item,
show the text reason in place and keep any known identifiers copyable
when permitted. Use a visible disabled reason for a link whose target
cannot be opened. Preserve other sections and their focus when one fails.
Never substitute a fresh calculation, a different revision or an inferred
decision.

When the result offers a suggested fix, link it beside the reason. One
activation opens the named command for review. The panel makes no edits.
For example, the uncertainty reason `instrument_missing` maps to the
catalogue code `unc.instrument_missing`. Its offered fix can be **Bind instrument model** for `unc.bind_instrument_model@1`.
Show this action only when the source offers it. Preserve the reason if the
user lacks permission and explain why the action is disabled.

### Worked trace

An inspector checks which point set produced the flatness of datum face A.
The following six rows use the project's synthetic `flatness_conforms`
record. The display strings and input names illustrate a four-decimal
millimetre view. Each source name in the panel opens the indicated target.

| Section | What the inspector sees | Source to open |
| --- | --- | --- |
| Value | `interpretation: provisional` · Actual **0.0123 mm** · Computed · Conforms with its glyph | Characteristic `flat-1` in `run-2026-11-19-001` |
| Algorithm | `gdt.form.flatness.minzone@1.0.0` · kernel `0.1.0` | Definition and interpretation row `dmt:asme/flatness/none@1` |
| Inputs | Points and feature fit, each with its own digest below | Select the point set or open the fit |
| Decision | `dr:simple-acceptance@1` · `state.conforms` with **Conforms** | Rule version and recorded outcome |
| Uncertainty | UEC-2 · LPU · expanded uncertainty **0.0016 mm** | Statement `sha256:52b81ac81d6af723412e973e969e508b5ecc7ed00950fd41e5492ebaa2e60df7` |
| Journal entry | **Open journal entry** and **Copy digest** | `sha256:4daaf7559c64e73f359831fdb093cd271cebabb4f91f9d9e6a9690919448aef1` |

The **Inputs** rows use illustrative IDs for the two source entities.

| Input link | Digest copied from its row |
| --- | --- |
| Points · `points-A17` | `sha256:0cbe85b417542df6f1115f0c1738663b239ed10063683adb53473aeaa3f1cef8` |
| Feature fit · `fit-A17` | `sha256:bbe743f58c2af3c7c0958bd4ab1875db8e51672f5648e7f51e0e9e84c6d1022a` |

The linked interpretation row supplies two synthetic citations, `syn-std-a`
edition 2001 clause 4.2 and `syn-std-b` edition 2010 clause 7. If the point
set is offline, retain its digest and explain the unavailable source on
that row. The inspector can still open the fit and copy the journal hash.

## Keyboard

Tab moves from the heading to **Close**, then through the six sections.
Within each row, reach the source link, its copy buttons and any suggested
fix in reading order. Shift+Tab reverses the order. Enter follows a link.
Enter or Space activates a button. Scroll the focused item fully into view.
Keep disabled links focusable so the reason is available without hover,
and block activation while disabled.

Tab after the last control or Shift+Tab before the first returns to the
surrounding workspace without closing the panel. If no items are available,
**Close** remains reachable. Escape dismisses a child tooltip first, then
closes the panel. Closing returns focus to the invoking **Why?** button or
to the containing results list if that row has disappeared.

F6 and Shift+F6 follow the [panel region order](panel.md). The inspector
can move to the drawing and back without losing the selected input or
the last focused control in the explanation.

## Accessibility

Expose a named, non-modal region labelled by the visible heading. Use real
section headings, links and buttons. Announce a link's destination and
version, and name each copy button for its row, for example “Copy points
digest”. Associate each disabled control with its visible reason. Mark
only the loading section busy. Announce updates and clipboard feedback
through a polite live status without rereading the whole trace.

Expose **Why?** on every value of record and every not-decidable outcome,
including the shared display in this panel. Preserve each catalogue
`reason_code` and the fix action's `command`. Read the full value, unit,
badge and status once. Treat a glyph that duplicates a spoken label as
decorative. Render names from the project as plain text.

## Do and don't

- Do keep a recorded uncertainty label separate from the value's provenance
  badge. Don't turn a declared input into a measured value.
- Do open the input that matches the digest. Don't redirect an unavailable
  source to the latest run.
- Do keep a fix beside its reason. Don't make the inspector search a menu
  for the next step.
