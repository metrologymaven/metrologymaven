```toml
# UX.COMP.DATA. Original specification and synthetic examples, CC-BY-4.0.
# Type tokens name their light binding. Resolve the same roles for the active
# theme, including floor. Density changes spacing without shrinking type.
format = "component-spec@1"
id = "comp.tree"
title = "Element tree"

[[parts]]
name = "row"
actionable = true
description = "One entity, keyed by its permanent ID, with an explicit selection mark."

[[parts]]
name = "disclosure"
actionable = true
description = "An open or closed branch indicator, absent on leaves."

[[parts]]
name = "identity"
description = "Element type icon, name and any lock information."

[[parts]]
name = "count"
description = "A count with its noun, or pending text when unknown."

[[parts]]
name = "status"
description = "The supplied state glyph, pattern and full localised label."

[[parts]]
name = "visibility"
actionable = true
description = "Visibility toggle with text for the current state."

[[parts]]
name = "sort"
actionable = true
description = "Sibling order and its direction."

[[parts]]
name = "filter"
actionable = true
description = "Filter field, applied conditions and match count."

[[parts]]
name = "actions"
actionable = true
description = "Commands for the current item or selected items."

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

[tokens.row.default]
background = "sem.surface.base"
text = "sem.text.primary"
typography = "type.body.light"

[tokens.row.hover]
border = "sem.border.strong"

[tokens.row.focus]
outline = "sem.focus.ring"

[tokens.row.active]
background = "sem.surface.sunken"

[tokens.row.disabled]
text = "sem.text.muted"

[tokens.row.read-only]
border = "sem.border.strong"

[tokens.row.error]
text = "sem.text.primary"
border = "sem.border.strong"

[tokens.row.loading]
text = "sem.text.muted"

[tokens.disclosure.default]
icon = "sem.text.secondary"

[tokens.disclosure.focus]
outline = "sem.focus.ring"

[tokens.identity.default]
text = "sem.text.primary"
typography = "type.body.light"

[tokens.count.default]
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

[tokens.visibility.default]
text = "sem.text.primary"
typography = "type.label.light"

[tokens.visibility.focus]
outline = "sem.focus.ring"

[tokens.sort.default]
text = "sem.text.primary"
typography = "type.label.light"

[tokens.sort.focus]
outline = "sem.focus.ring"

[tokens.filter.default]
text = "sem.text.primary"
typography = "type.body.light"

[tokens.filter.focus]
outline = "sem.focus.ring"

[tokens.actions.default]
text = "sem.text.primary"
typography = "type.label.light"

[tokens.actions.focus]
outline = "sem.focus.ring"

[tokens.reason.default]
text = "sem.text.muted"
typography = "type.body.small.light"

[density.row.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.row.comfortable]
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

[density.actions.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.actions.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[density.visibility.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.visibility.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[density.disclosure.compact]
padding-inline = "sem.space.inset.sm"
gap = "sem.space.gap.xs"
min-height = "size.target.min"

[density.disclosure.comfortable]
padding-inline = "sem.space.inset.md"
gap = "sem.space.gap.sm"
min-height = "size.target.min"

[[keyboard]]
key = "Up"
context = "On a tree item."
action = "previous-row"

[[keyboard]]
key = "Down"
context = "On a tree item."
action = "next-row"

[[keyboard]]
key = "Home"
context = "On a tree item."
action = "first-row"

[[keyboard]]
key = "End"
context = "On a tree item."
action = "last-row"

[[keyboard]]
key = "Page Up"
context = "On a tree item."
action = "page-up"

[[keyboard]]
key = "Page Down"
context = "On a tree item."
action = "page-down"

[[keyboard]]
key = "Space"
context = "On a tree item."
action = "select-row"

[[keyboard]]
key = "Ctrl+Space"
context = "On a tree item."
action = "toggle-selection"

[[keyboard]]
key = "Shift+Space"
context = "On a tree item."
action = "extend-range"

[[keyboard]]
key = "Shift+Up"
context = "On a tree item."
action = "extend-range"

[[keyboard]]
key = "Shift+Down"
context = "On a tree item."
action = "extend-range"

[[keyboard]]
key = "Shift+Home"
context = "On a tree item."
action = "extend-range"

[[keyboard]]
key = "Shift+End"
context = "On a tree item."
action = "extend-range"

[[keyboard]]
key = "Shift+Page Up"
context = "On a tree item."
action = "extend-range"

[[keyboard]]
key = "Shift+Page Down"
context = "On a tree item."
action = "extend-range"

[[keyboard]]
key = "Ctrl+A"
context = "On a tree item."
action = "select-all"

[[keyboard]]
key = "Ctrl+Shift+A"
context = "On a tree item."
action = "clear-selection"

[[keyboard]]
key = "Ctrl+Shift+Space"
context = "On a tree item."
action = "select-same-type"

[[keyboard]]
key = "Printable character"
context = "On a tree item."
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
context = "On a tree item."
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
context = "On an expanded branch."
action = "collapse"

[[keyboard]]
key = "Right"
context = "On a closed branch."
action = "expand"

[[keyboard]]
key = "Right"
context = "On an open branch with children."
action = "first-child"

[[keyboard]]
key = "Left"
context = "On a leaf or closed child."
action = "parent"

[[keyboard]]
key = "Enter"
context = "On Sort, with a sibling order and direction chosen."
action = "sort"

[[keyboard]]
key = "Enter"
context = "On Expand all in Actions."
action = "expand-all"

[[keyboard]]
key = "Enter"
context = "On Collapse all in Actions."
action = "collapse-all"

[[keyboard]]
key = "Shift+F10"
context = "On a tree item."
action = "open-actions"

[[keyboard]]
key = "Space"
context = "On Visibility in Actions."
action = "toggle-visibility"

[[keyboard]]
key = "F2"
context = "On a writable item."
action = "rename"

[[keyboard]]
key = "Enter"
context = "In the name editor."
action = "commit-rename"

[[keyboard]]
key = "Escape"
context = "In the name editor."
action = "cancel-rename"

[[keyboard]]
key = "Enter"
context = "On Move in Actions after choosing a parent and insertion point."
action = "move-item"

[[keyboard]]
key = "Enter"
context = "On Retry in Actions for an unavailable branch."
action = "retry-load"

[[keyboard]]
key = "Escape"
context = "In Actions."
action = "return-to-row"

[[keyboard]]
key = "Tab"
context = "Between filter, sorting, tree and actions."
action = "next-control"

[[keyboard]]
key = "Shift+Tab"
context = "In the tree panel."
action = "previous-control"

[[keyboard]]
key = "Up"
context = "In Sort or Actions."
action = "previous-option"

[[keyboard]]
key = "Down"
context = "In Sort or Actions."
action = "next-option"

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

[[pointer_actions]]
gesture = "click"
part = "row"
action = "select-row"

[[pointer_actions]]
gesture = "Ctrl+click"
part = "row"
action = "toggle-selection"

[[pointer_actions]]
gesture = "Shift+click"
part = "row"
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
gesture = "click the closed disclosure"
part = "disclosure"
action = "expand"

[[pointer_actions]]
gesture = "click the open disclosure"
part = "disclosure"
action = "collapse"

[[pointer_actions]]
gesture = "choose order"
part = "sort"
action = "sort"

[[pointer_actions]]
gesture = "click"
part = "visibility"
action = "toggle-visibility"

[[pointer_actions]]
gesture = "drag to an allowed insertion point"
part = "row"
action = "move-item"

[[pointer_actions]]
gesture = "click"
part = "actions"
action = "open-actions"

[[pointer_actions]]
gesture = "click Rename"
part = "actions"
action = "rename"

[[pointer_actions]]
gesture = "click Retry"
part = "actions"
action = "retry-load"

[[pointer_actions]]
gesture = "click Expand all"
part = "actions"
action = "expand-all"

[[pointer_actions]]
gesture = "click Collapse all"
part = "actions"
action = "collapse-all"

[a11y]
role = "tree"
name_source = "The document name and the visible Elements heading."
states = ["activedescendant", "multiselectable", "disabled", "busy", "describedby"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Attach the reason to the affected row and repeat it beside the unavailable item in Actions."
```

# Element tree

## Anatomy

A filter and sibling sort sit above the tree. Each row contains indentation, disclosure for a branch, type icon, name, optional child count, selection mark, status and visibility control. Actions belongs to the current row. Keep status and visibility distinct.

```mermaid
flowchart TD
  A["Pump housing · 2 groups"] --> B["Datums · closed"]
  A --> C["Bores · 2 features · open"]
  C --> D["Bore 3 · selected"]
  C --> E["Bore 4 · focused"]
```

In this example closing Bores hides both children while retaining the Bore 3 selection. The branch can report “1 selected inside”. A pending count reads “Counting features” until known.

## Behaviour

Support at least 10,000 items over six or more levels. Only visible rows need to be materialised. Navigate the full logical order of expanded, matching items. Opening a branch requests its children lazily. While waiting, retain focus on the parent and show “Loading children”. If it closes before the response, cache the result without reopening it. Expand all and Collapse all change branch state without building offscreen row controls. On failure show the affected branch, the reason and Retry. An empty branch becomes a leaf.

- Sort siblings by document order, name, type or status, with an explicit direction and stable entity ID tie-break. Keep each subtree together. Reorder by drag or Move only in document order. Identify the destination parent and adjacent sibling before submission. Reject moving a parent into its descendant.
- Filter by plain name, type or state across the hierarchy, including unopened branches. Reveal ancestor paths as context, distinguish matches, and restore the previous expansion set on clearing. A pending query displays “Resolving” and the previous results until the new set is ready. Discard obsolete replies.
- Store scroll position as first visible entity ID and offset, selection as entity IDs, and focus and range anchor as independent IDs. Restore them across data refresh, including reordering. If a focused item becomes hidden, focus its nearest visible ancestor and retain hidden selections. If deleted, remove its selection and choose the next surviving sibling, then the previous one, then the parent. Recover a lost scroll anchor the same way. An empty tree keeps focus on the named tree with a clear-filter action.
- The default row is unselected. Hover identifies a target without changing selection. On focus draw a ring in the base or raised margin. Activation shows a pending command on the originating row. For read-only items show a lock and “Read-only”, the creating command, principal kind and journal reference. Explain disabled edits in visible text. Rename, movement, regrouping and visibility go through the owning registry commands. Update the tree only from accepted document or view state.
- Show the locked status glyph, pattern and localised status text together even in compact density. For example, use `state.indeterminate` and “Indeterminate”. Colour is supplementary. Compact rows reduce padding before wrapping names. Comfortable rows allow greater separation. Keep the disclosure and visibility controls at the minimum target size in each theme.

## Keyboard

F6 or Shift+F6 reaches this region. Inside Actions, Right opens Selection. Choose with Up and Down, Enter applies and Escape returns to Actions. Follow the shared selection rules in `pat.select` for region and filter selection. Text editors retain their own typing and selection shortcuts.

Tab traverses filter, Sort, the active tree item and Actions. Shift+Tab reverses. An open menu uses Up and Down to choose an action, Enter to run it and Escape to return. Shift+F10 opens Actions from the row. Its Selection menu includes same type and filter selection. Space on its Visibility choice toggles the same state as the row control. F2 edits a writable name. Enter submits and Escape discards the draft.

Up and Down move focus without changing selection. Right opens a branch, then enters its first child once loaded. Left closes an open branch or goes to the parent. At a root or leaf an unavailable direction holds focus. Home and End reach the first and last logical row. Page Up and Page Down move by the number of fully visible rows, at least one, stopping at either end.

Space or a plain click selects one item and resets the anchor. Ctrl+Space toggles membership independently. Shift+Space or Shift with a vertical movement key selects the inclusive range from the anchor in current order. With a hidden or absent anchor start at the current row. Ctrl+A selects all matching rows in that order, including offscreen rows. Exclude ancestors shown only for context. Ctrl+Shift+Space selects items of the focused type. Ctrl+Shift+A clears even hidden selections. Announce count and types to the shared selection surface.

Type printable characters to find a name prefix across the current order, wrapping once. F3 and Shift+F3 move between matches. Escape or a navigation command clears the prefix. A miss leaves focus in place and announces “No matching element”. Ctrl+F focuses the filter. Enter applies it, Escape restores the previous filter, and the Clear filters button removes it.

## Accessibility

Name the tree from the document and Elements heading. Use one focus stop and a live active descendant. Expose each item as `treeitem` with stable `viz.tree/<entity id>`, name, level, position and sibling count when known, selection and expansion for parents. Announce busy, retry, disabled reason and visibility as appropriate. Before moving focus beyond the screen, materialise the destination and attach its accessible item. Keep recycled rows free of old IDs and descriptions. Expose the command on each action. Render imported names and tags as untrusted plain text with control and direction overrides made visible.

## Do and don't

- Do keep Bore 3 selected when its name changes or a new sibling sorts before it. Do not transfer selection to the old row number.
- Do distinguish an unloaded branch from an empty one. Do not display “0 features” while a request runs.

If the tree spike changes these interaction rules, record the change in the design package changelog with the affected action and test case.
