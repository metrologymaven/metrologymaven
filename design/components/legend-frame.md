```toml
# UX.COMP.DATA. Original specification and synthetic examples, CC-BY-4.0.
# Type tokens name their light binding. Resolve the same roles for the active
# theme, including floor. Density changes spacing without shrinking type.
format = "component-spec@1"
id = "comp.legend-frame"
title = "Legend frame"

[[parts]]
name = "frame"
actionable = true
description = "A labelled region anchored inside the viewport."

[[parts]]
name = "title"
description = "Quantity name and active field or stage."

[[parts]]
name = "unit"
description = "Display unit from the active scale."

[[parts]]
name = "scale"
description = "Slot for the supplied scale, tick strings and optional histogram."

[[parts]]
name = "bin"
actionable = true
description = "A focusable bin with its interval, count and percentage."

[[parts]]
name = "outside"
description = "Below-range and above-range swatches with different shapes and text."

[[parts]]
name = "identity"
description = "The palette ID and formatter ID."

[[parts]]
name = "settings"
actionable = true
description = "The presentation controls for the current viewport."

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

[tokens.frame.default]
background = "sem.surface.raised"
border = "sem.border.strong"

[tokens.frame.hover]
border = "sem.border.strong"

[tokens.frame.focus]
outline = "sem.focus.ring"

[tokens.frame.active]
background = "sem.surface.sunken"

[tokens.frame.disabled]
text = "sem.text.muted"

[tokens.frame.read-only]
border = "sem.border.strong"

[tokens.frame.error]
text = "sem.text.primary"
border = "sem.border.strong"

[tokens.frame.loading]
text = "sem.text.muted"

[tokens.title.default]
text = "sem.text.primary"
typography = "type.label.light"

[tokens.unit.default]
text = "sem.text.primary"
typography = "type.body.light"

[tokens.scale.default]
tick = "sem.text.primary"
border = "sem.border.strong"
typography = "type.numeric.light"

[tokens.bin.default]
text = "sem.text.primary"
typography = "type.numeric.light"

[tokens.bin.focus]
outline = "sem.focus.ring"

[tokens.outside.default]
border = "sem.border.strong"
text = "sem.text.primary"
typography = "type.label.light"

[tokens.identity.default]
text = "sem.text.secondary"
typography = "type.code.light"

[tokens.settings.default]
text = "sem.text.primary"
typography = "type.label.light"

[tokens.settings.focus]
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

[density.frame.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.frame.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[density.bin.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.bin.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[density.settings.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.settings.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[[keyboard]]
key = "Tab"
context = "From the viewport into the legend."
action = "focus-frame"

[[keyboard]]
key = "Tab"
context = "In the legend, between the frame, scale and settings."
action = "next-control"

[[keyboard]]
key = "Shift+Tab"
context = "In the legend."
action = "previous-control"

[[keyboard]]
key = "Enter"
context = "On the frame with a matching scale."
action = "preview-bin"

[[keyboard]]
key = "Up"
context = "In a vertical scale."
action = "previous-bin"

[[keyboard]]
key = "Down"
context = "In a vertical scale."
action = "next-bin"

[[keyboard]]
key = "Left"
context = "In a horizontal scale."
action = "previous-bin"

[[keyboard]]
key = "Right"
context = "In a horizontal scale."
action = "next-bin"

[[keyboard]]
key = "Home"
context = "In the bin list."
action = "first-bin"

[[keyboard]]
key = "End"
context = "In the bin list."
action = "last-bin"

[[keyboard]]
key = "Escape"
context = "While previewing a bin."
action = "clear-preview"

[[keyboard]]
key = "Enter"
context = "On Legend settings."
action = "open-settings"

[[keyboard]]
key = "Up"
context = "In a settings choice list."
action = "previous-option"

[[keyboard]]
key = "Down"
context = "In a settings choice list."
action = "next-option"

[[keyboard]]
key = "Space"
context = "On the visibility switch."
action = "toggle-visibility"

[[keyboard]]
key = "Enter"
context = "On Apply in Legend settings."
action = "apply-settings"

[[keyboard]]
key = "Escape"
context = "In Legend settings."
action = "cancel-settings"

[[pointer_actions]]
gesture = "click title area"
part = "frame"
action = "focus-frame"

[[pointer_actions]]
gesture = "hover or click"
part = "bin"
action = "preview-bin"

[[pointer_actions]]
gesture = "leave the preview area"
part = "bin"
action = "clear-preview"

[[pointer_actions]]
gesture = "click Legend settings"
part = "settings"
action = "open-settings"

[[pointer_actions]]
gesture = "click visibility switch"
part = "settings"
action = "toggle-visibility"

[[pointer_actions]]
gesture = "click Apply"
part = "settings"
action = "apply-settings"

[[pointer_actions]]
gesture = "click Cancel"
part = "settings"
action = "cancel-settings"

[a11y]
role = "region"
name_source = "The visible legend title, displayed unit and viewport name."
states = ["busy", "disabled", "labelledby", "describedby"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Keep the current scale reason below the heading. Explain unavailable presentation choices beside the setting."
```

# Legend frame

## Anatomy

The frame surrounds a title, display unit, scale area, two out-of-range swatches, palette ID, formatter ID and a settings control. The scale area accepts the kernel's ordered bin labels, counts, percentages, ticks, statistics and optional histogram. Keep the identity line outside the scale.

```mermaid
flowchart TD
  A["Bore wall deviation · mm"] --> B["Above range · upward tip"]
  B --> C["Scale and labelled intervals"]
  C --> D["Below range · downward tip"]
  D --> E["Palette ID · Formatter ID"]
```

For a synthetic bore inspection, a bin could read “0.010 mm to 0.020 mm · 24 points · 6%”. Reuse the supplied interval boundary conventions. Give the swatches both their distinct marker shape and the text “Above range” or “Below range”. A separate missing-data marker, when supplied, carries its own label.

## Behaviour

The default frame shows the active viewport's legend. Keep the unit and title together. Place the scale between the correct labelled extremes for its supplied direction. Preserve the scale area's content and aspect when the frame changes orientation. Comfortable spacing leaves more space between bin labels. Compact spacing wraps identity text or allows scrolling through bins while keeping the unit and end markers available. Do not shorten precision to make labels fit.

Show supplied strings verbatim. The frame never computes edges, counts, percentages, numeric labels or conformance. Use the supplied bin percentages for histogram lengths. Keep palette identity visible in greyscale. When a decision is supplied, pair its status glyph with the full status text in both densities, in addition to any colour. A point beyond the scale can still conform to a tolerance.

| Incoming state | Visible response |
| --- | --- |
| Waiting for the first field | Show the title and “Loading legend”. Reserve the scale area. |
| Scale or field digest differs | Show “Updating”, clear isolation and suppress stale counts, statistics and histogram bars. |
| Matching legend arrives | Replace the complete scale, labels and identity together. Retain focus on a surviving bin ID. |
| Matching field has no samples | Show the supplied empty-state text. Keep zero counts only when supplied. |
| Source fails | Name the unavailable field, show its reason and clear the old data. Keep settings accessible. |

Hover or keyboard focus on a bin outlines that bin and temporarily isolates its points in the viewport. Use a display-only mask. Pointer movement never moves keyboard focus. Leaving the pointer preview restores any focused bin. Leaving the scale or pressing Escape clears the mask. Draw the focus ring on the raised margin outside colour swatches so its contrast is independent of the palette.

The data is read-only. Legend settings can change visibility, anchor corner, size or orientation by submitting `view.set_legend@1` for this viewport. A pending command marks the settings busy. Keep the committed frame until acceptance. On rejection retain the previous placement and show the source reason. If settings are disabled, keep an explanation such as “Presentation settings are locked during playback” in view. The scale editor belongs to the overlay.

## Keyboard

Tab enters the frame, the bin list as one stop, then Legend settings. Shift+Tab reverses. Enter on the frame focuses the active bin or the first available one. In a vertical list use Up and Down, in a horizontal list Left and Right, following displayed order. Home and End go to the first and last bin. The ends hold focus. Focus and hover invoke the same isolation preview. Escape clears it and returns focus to the frame. When the list empties, move bin focus to the title area and skip the list.

Enter on settings opens the presentation controls. Tab traverses them. Up and Down choose options and Space toggles visibility in the draft. Enter on Apply submits. Escape cancels. Restore focus to settings after a successful update, or to the invoking viewport control when hidden. That control can show the legend again.

## Accessibility

Name the region from title, unit and viewport. Expose the scale as an ordered list with one accessible label per bin. Include boundaries, counts and percentages in the supplied order. Associate end swatch descriptions and both IDs with the scale. Announce busy changes, the selected preview interval and any disabled reason without narrating every pointer crossing. Identify the active interval by outline and text. Hide decorative duplicate graphics from the accessibility tree.

## Do and don't

- Do keep “Above range” distinct from “Nonconforms”. Do not use the highest swatch as a decision.
- Do announce “Updating” when switching stages. Do not leave the previous stage's sample count beside the new title.
