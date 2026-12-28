```toml
# UX.COMP.DATA. Original specification and synthetic examples, CC-BY-4.0.
# Type tokens name their light binding. Resolve the same roles for the active
# theme, including floor. Density changes spacing without shrinking type.
format = "component-spec@1"
id = "comp.table"
title = "Characteristic and results table"

[[parts]]
name = "cell"
actionable = true
description = "A labelled cell with distinct focus, row selection and pending marks."

[[parts]]
name = "header"
actionable = true
description = "Sticky column title, unit where uniform and current sort direction."

[[parts]]
name = "filter"
actionable = true
description = "Per-column criteria and outcome counts."

[[parts]]
name = "columns"
actionable = true
description = "Configuration for column visibility, pinning, order and width."

[[parts]]
name = "result"
actionable = true
description = "Right-aligned value of record with unit, one provenance badge and Why?."

[[parts]]
name = "basis"
description = "Evaluation basis for this record."

[[parts]]
name = "status"
description = "The supplied state glyph, pattern and full localised label."

[[parts]]
name = "interval"
description = "Limit marks, actual marker and uncertainty span with equivalent text."

[[parts]]
name = "editor"
actionable = true
description = "An exact decimal draft with unit, validation and a submit action."

[[parts]]
name = "target"
actionable = true
description = "Fly to the characteristic in the viewport."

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

[tokens.cell.default]
background = "sem.surface.base"
text = "sem.text.primary"
typography = "type.body.light"

[tokens.cell.hover]
border = "sem.border.strong"

[tokens.cell.focus]
outline = "sem.focus.ring"

[tokens.cell.active]
background = "sem.surface.sunken"

[tokens.cell.disabled]
text = "sem.text.muted"

[tokens.cell.read-only]
border = "sem.border.strong"

[tokens.cell.error]
text = "sem.text.primary"
border = "sem.border.strong"

[tokens.cell.loading]
text = "sem.text.muted"

[tokens.header.default]
background = "sem.surface.raised"
text = "sem.text.primary"
typography = "type.label.light"

[tokens.header.focus]
outline = "sem.focus.ring"

[tokens.filter.default]
text = "sem.text.primary"
typography = "type.body.light"

[tokens.filter.focus]
outline = "sem.focus.ring"

[tokens.columns.default]
text = "sem.text.primary"
typography = "type.label.light"

[tokens.columns.focus]
outline = "sem.focus.ring"

[tokens.result.default]
text = "sem.text.primary"
typography = "type.numeric.light"

[tokens.result.focus]
outline = "sem.focus.ring"

[tokens.basis.default]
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

[tokens.interval.default]
limits = "sem.border.strong"
actual = "sem.text.primary"
span = "sem.text.secondary"

[tokens.editor.default]
text = "sem.text.primary"
typography = "type.body.light"

[tokens.editor.focus]
outline = "sem.focus.ring"

[tokens.target.default]
text = "sem.text.link"

[tokens.target.focus]
outline = "sem.focus.ring"

[tokens.reason.default]
text = "sem.text.muted"
typography = "type.body.small.light"

[density.cell.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.cell.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[density.header.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.header.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[density.filter.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.filter.comfortable]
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

[[keyboard]]
key = "Up"
context = "On a data cell outside edit mode."
action = "previous-row"

[[keyboard]]
key = "Down"
context = "On a data cell outside edit mode."
action = "next-row"

[[keyboard]]
key = "Home"
context = "On a data cell outside edit mode."
action = "first-row"

[[keyboard]]
key = "End"
context = "On a data cell outside edit mode."
action = "last-row"

[[keyboard]]
key = "Page Up"
context = "On a data cell outside edit mode."
action = "page-up"

[[keyboard]]
key = "Page Down"
context = "On a data cell outside edit mode."
action = "page-down"

[[keyboard]]
key = "Space"
context = "On a data cell outside edit mode."
action = "select-row"

[[keyboard]]
key = "Ctrl+Space"
context = "On a data cell outside edit mode."
action = "toggle-selection"

[[keyboard]]
key = "Shift+Space"
context = "On a data cell outside edit mode."
action = "extend-range"

[[keyboard]]
key = "Shift+Up"
context = "On a data cell outside edit mode."
action = "extend-range"

[[keyboard]]
key = "Shift+Down"
context = "On a data cell outside edit mode."
action = "extend-range"

[[keyboard]]
key = "Shift+Home"
context = "On a data cell outside edit mode."
action = "extend-range"

[[keyboard]]
key = "Shift+End"
context = "On a data cell outside edit mode."
action = "extend-range"

[[keyboard]]
key = "Shift+Page Up"
context = "On a data cell outside edit mode."
action = "extend-range"

[[keyboard]]
key = "Shift+Page Down"
context = "On a data cell outside edit mode."
action = "extend-range"

[[keyboard]]
key = "Ctrl+A"
context = "On a data cell outside edit mode."
action = "select-all"

[[keyboard]]
key = "Ctrl+Shift+A"
context = "On a data cell outside edit mode."
action = "clear-selection"

[[keyboard]]
key = "Ctrl+Shift+Space"
context = "On a data cell outside edit mode."
action = "select-same-type"

[[keyboard]]
key = "Printable character"
context = "On a data cell outside edit mode."
action = "type-ahead-find"

[[keyboard]]
key = "F3"
context = "With a find prefix."
action = "next-match"

[[keyboard]]
key = "Shift+F3"
context = "With a find prefix."
action = "previous-match"

[[keyboard]]
key = "Escape"
context = "With a find prefix and no editor open."
action = "clear-find"

[[keyboard]]
key = "Ctrl+F"
context = "On a data cell outside edit mode."
action = "filter"

[[keyboard]]
key = "Enter"
context = "In a filter field."
action = "apply-filter"

[[keyboard]]
key = "Escape"
context = "In a filter field."
action = "cancel-filter"

[[keyboard]]
key = "Enter"
context = "On the Clear filters button."
action = "clear-filters"

[[keyboard]]
key = "Left"
context = "On a data cell or column header."
action = "previous-column"

[[keyboard]]
key = "Right"
context = "On a data cell or column header."
action = "next-column"

[[keyboard]]
key = "Ctrl+Home"
context = "In the grid outside edit mode."
action = "first-cell"

[[keyboard]]
key = "Ctrl+End"
context = "In the grid outside edit mode."
action = "last-cell"

[[keyboard]]
key = "Ctrl+Up"
context = "On a data cell."
action = "focus-header"

[[keyboard]]
key = "Down"
context = "On a column header."
action = "return-to-column"

[[keyboard]]
key = "Enter"
context = "On a sortable header."
action = "sort"

[[keyboard]]
key = "Alt+Down"
context = "On a column header."
action = "filter"

[[keyboard]]
key = "Space"
context = "In Columns on Show."
action = "toggle-column"

[[keyboard]]
key = "Space"
context = "In Columns on Pin."
action = "pin-column"

[[keyboard]]
key = "Alt+Left"
context = "In Columns on a column name."
action = "move-column-earlier"

[[keyboard]]
key = "Alt+Right"
context = "In Columns on a column name."
action = "move-column-later"

[[keyboard]]
key = "Left"
context = "In Columns on Width."
action = "narrow-column"

[[keyboard]]
key = "Right"
context = "In Columns on Width."
action = "widen-column"

[[keyboard]]
key = "Enter"
context = "In Columns."
action = "apply-columns"

[[keyboard]]
key = "Escape"
context = "In Columns."
action = "cancel-columns"

[[keyboard]]
key = "Enter"
context = "On a characteristic link or result row outside edit mode."
action = "fly-to"

[[keyboard]]
key = "F2"
context = "On an editable definition cell."
action = "edit-cell"

[[keyboard]]
key = "Enter"
context = "In a cell editor."
action = "commit-edit"

[[keyboard]]
key = "Escape"
context = "In a cell editor."
action = "cancel-edit"

[[keyboard]]
key = "F2"
context = "On a value of record."
action = "focus-why"

[[keyboard]]
key = "Enter"
context = "On the Why? button."
action = "open-explanation"

[[keyboard]]
key = "Space"
context = "On the Why? button."
action = "open-explanation"

[[keyboard]]
key = "Escape"
context = "In record actions."
action = "return-to-cell"

[[keyboard]]
key = "Ctrl+C"
context = "On a result cell outside edit mode."
action = "copy-results"

[[keyboard]]
key = "Tab"
context = "Between filters, columns and grid."
action = "next-control"

[[keyboard]]
key = "Shift+Tab"
context = "In the table panel."
action = "previous-control"

[[keyboard]]
key = "Shift+F10"
context = "On a cell or header."
action = "open-actions"

[[keyboard]]
key = "Enter"
context = "On Columns or its menu item."
action = "configure-columns"

[[keyboard]]
key = "Right"
context = "On Selection in Actions."
action = "selection-menu"

[[keyboard]]
key = "Enter"
context = "On a choice in Selection."
action = "apply-selection-action"

[[keyboard]]
key = "Escape"
context = "In the Selection submenu."
action = "return-to-actions"

[[keyboard]]
key = "Up"
context = "In the Columns list or Actions."
action = "previous-option"

[[keyboard]]
key = "Down"
context = "In the Columns list or Actions."
action = "next-option"

[[keyboard]]
key = "Escape"
context = "In Actions."
action = "return-to-cell"

[[keyboard]]
key = "Tab"
context = "In Columns."
action = "next-control"

[[keyboard]]
key = "Shift+Tab"
context = "In Columns."
action = "previous-control"

[[pointer_actions]]
gesture = "click"
part = "cell"
action = "select-row"

[[pointer_actions]]
gesture = "Ctrl+click"
part = "cell"
action = "toggle-selection"

[[pointer_actions]]
gesture = "Shift+click"
part = "cell"
action = "extend-range"

[[pointer_actions]]
gesture = "click"
part = "filter"
action = "filter"

[[pointer_actions]]
gesture = "click Apply"
part = "filter"
action = "apply-filter"

[[pointer_actions]]
gesture = "click Clear filters"
part = "filter"
action = "clear-filters"

[[pointer_actions]]
gesture = "click the title"
part = "header"
action = "sort"

[[pointer_actions]]
gesture = "click column filter"
part = "header"
action = "filter"

[[pointer_actions]]
gesture = "click Columns"
part = "columns"
action = "configure-columns"

[[pointer_actions]]
gesture = "click Show"
part = "columns"
action = "toggle-column"

[[pointer_actions]]
gesture = "click Pin"
part = "columns"
action = "pin-column"

[[pointer_actions]]
gesture = "drag a column earlier"
part = "header"
action = "move-column-earlier"

[[pointer_actions]]
gesture = "drag a column later"
part = "header"
action = "move-column-later"

[[pointer_actions]]
gesture = "drag the divider inward"
part = "header"
action = "narrow-column"

[[pointer_actions]]
gesture = "drag the divider outward"
part = "header"
action = "widen-column"

[[pointer_actions]]
gesture = "click Apply"
part = "columns"
action = "apply-columns"

[[pointer_actions]]
gesture = "double-click an editable definition cell"
part = "cell"
action = "edit-cell"

[[pointer_actions]]
gesture = "click Commit"
part = "editor"
action = "commit-edit"

[[pointer_actions]]
gesture = "click Cancel"
part = "editor"
action = "cancel-edit"

[[pointer_actions]]
gesture = "click characteristic link"
part = "target"
action = "fly-to"

[[pointer_actions]]
gesture = "click Why?"
part = "result"
action = "open-explanation"

[[pointer_actions]]
gesture = "right-click"
part = "cell"
action = "open-actions"

[a11y]
role = "grid"
name_source = "The visible table heading and active inspection run or stage."
states = ["busy", "disabled", "multiselectable", "readonly", "rowcount", "colcount", "activedescendant", "describedby"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Show the unavailable operation and source reason beneath the active cell or header."
```

# Characteristic and results table

## Anatomy

The sticky header gives each column its name, sort state and filter. Keep the characteristic ID and name pinned initially. Pinning keeps the column visible during horizontal scroll. The body shows the record's supplied evaluation basis, cells, decision and a link to the characteristic. The active cell owns the editor or record controls. The reason line and count stay visible independently of row recycling.

| Characteristic | Nominal | Lower limit | Upper limit | Actual | Decision |
| --- | --- | --- | --- | --- | --- |
| C17 · Bore 3 | 12.000 mm | 11.980 mm | 12.020 mm | 12.040 mm · Computed | Cross glyph · Nonconforms |
| C18 · Bore 4 | 12.000 mm | 11.980 mm | 12.020 mm | No result | Not evaluated glyph · Not evaluated |

These synthetic rows show separate definition and result fields. Do not infer a decision by comparing the printed limits.

```mermaid
flowchart LR
  C["Focused cell"] --> D["Editable nominal"]
  D --> E["Decimal draft"]
  E --> F["Submit edit command"]
  C --> G["Recorded actual"]
  G --> H["Why? for this record"]
```

## Behaviour

Use a logical row and column model for at least 10,000 items, including the 100,000-row, 14-column spike. Only visible rows need to be materialised. Keep a single accessible cell per logical coordinate even where pinned columns meet scrolling ones.

- Sort the full filtered index by the chosen column. Cycle ascending, descending, then original order. Use kernel numeric sort keys for quantities, a stable record ID tie-break and a final group for unavailable values in either direction. Keep incompatible quantities separate. Treat names and notes as untrusted plain text.
- Apply filters per column. Combine columns by intersection and choices within one outcome filter by union. Offer Conforms, Nonconforms, Indeterminate, Not decidable, Stale and Not evaluated, each with count, status glyph and text. Retain the previous rows while resolving and discard late replies from superseded requests. On failure keep the last good view and name the failed filter.
- Columns controls show, hide, pin, unpin, move and resize by stable column ID. Keep an identifying column visible. Pinned columns form a leading group. Clamp widths to protect the unit and status cues. Retain configuration across refresh. After hiding the focused column, focus the next visible column, falling back to the previous one.
- Preserve scroll position by leading row and column IDs and their offsets. Keep selected IDs, range anchor and focused cell ID across data refresh, independently of visual indices. A filtered selection survives with a hidden count. Remove deleted IDs. If focus or a scroll anchor disappears, use the next surviving row in prior order, then the previous one. When empty, retain filters and the header, and announce “No matching characteristics”.
- Render recorded values with `comp.value`, including the complete formatter output, unit and exactly one provenance badge. Show the record's evaluation basis as a separate row field. Use right-aligned tabular lining digits with distinct zero. Preserve decimal alignment through layout. With numeric limits, draw an inline interval with distinct end ticks, an actual point and capped uncertainty span when available. Use kernel quantities for placement and provide the full text equivalent. A missing uncertainty has no numeric span.
- Keep the glyph and status text visible together in compact and comfortable rows, even during hover or selection. Colour may reinforce them. Compact density reduces padding before wrapping. Hover marks a target, a check marks selection and the focus ring sits on the base or raised margin. Selected and focused rows may differ.
- A recorded result is always read-only. A declared nominal or tolerance editor accepts the exact decimal and adjacent unit. Commit submits the owning registry command. Show the pending state and preserve the previous committed value until acceptance. On rejection retain the draft, show the command's reason and return focus to the field. With no edit command show a lock, “Read-only” and the reason. Disable flight for missing geometry with visible text.

## Keyboard

F6 or Shift+F6 reaches this region. Inside Actions, Right opens Selection. Choose with Up and Down, Enter applies and Escape returns to Actions. Follow the shared selection rules in `pat.select` for region and filter selection. Text editors retain their own typing and selection shortcuts.

Tab and Shift+Tab move between the filter controls, Columns and the grid's single focus stop. Arrows move among cells, stopping at the edges. Home and End reach the first and last matching row in this column. Ctrl+Home and Ctrl+End reach the first and last data cells. Page Up and Page Down move by the fully visible body row count, at least one, excluding the sticky header.

Space selects the focused row and establishes the anchor. Ctrl+Space toggles a row. Shift+Space extends to the focused row. Shift with Up, Down, Home, End, Page Up or Page Down extends the inclusive range in current order, starting at the current row if the anchor is hidden. Ctrl+A selects all matches across pages. Ctrl+Shift+Space selects matching rows of the same entity type. Ctrl+Shift+A clears all selections, including hidden ones.

Type a name or characteristic ID prefix outside an editor to find the next matching row across the full index. F3 and Shift+F3 cycle matches, wrapping once. On a miss announce it and retain focus. Escape clears the prefix. Ctrl+Up reaches the current header. Enter sorts and Down returns to the same row ID when available. Ctrl+F or Alt+Down on a header opens its filter. Enter applies, Escape cancels and Clear filters restores all rows.

Shift+F10 opens Actions with Selection and Columns. Choose Columns with Enter to configure the current column. Use Up and Down to choose a column, Tab to reach Show, Pin and Width, Space to toggle, Alt+Left or Alt+Right to reorder and Left or Right on Width to resize. Enter applies, Escape restores the prior layout. Return focus to the active cell or its visible replacement.

Enter activates the row's `view.fly_to@1` target. F2 edits an eligible definition, then Enter commits or Escape cancels. On a value of record F2 reaches Why? instead. Enter or Space opens that explanation, Escape returns to the cell. Ctrl+C copies the selected rows as tab-separated text in displayed order, or the current cell with no selection. Use complete strings and units, including for elided values.

## Accessibility

Expose a named grid, row and column totals for the logical view, one-based indices and stable headers. Put sort direction on the active column header, selection on the row, and invalid, read-only and disabled reasons on affected cells. Announce updated counts and focus after a refresh. Materialise a destination before changing the active descendant. Expose `basis` from POINTS, FEATURES, RESULTS_ONLY or DIRECT_READING. Map each result to `value_of_record` with its Why? command. A Not decidable row exposes `not_decidable` and its `reason_code`.

## Do and don't

- Do sort actual diameters with their supplied numeric keys. Do not sort by the displayed precision or a parsed string.
- Do retain the focused characteristic when adding a run. Do not replace its result with a draft from a recycled cell.

Record any spike-driven interaction change in the package changelog with the affected keyboard action or refresh rule.
