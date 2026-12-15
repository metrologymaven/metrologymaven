```toml
# UX.PATTERN.PROPOSE. Licence CC-BY-4.0.
format = "pattern-spec@1"
id = "pat.agent-cue"
title = "Identify agent-authored content"
trigger = "An item with recorded agent authorship appears in a view, a draft or a station review."
states = ["loading","agent-authored","inspecting","adopted","unavailable"]
commands = []
cancel = ["Close the evidence panel to return to the item. The authorship cue stays visible and no adoption occurs."]
failure = ["When the source cannot be read, say “Authorship unavailable” and show a reason. Preserve a known agent flag. Do not infer human adoption from missing data."]

[[steps]]
n = 1
actor = "system"
components = ["comp.tree","comp.table"]
input = "Resolve authorship at the displayed revision. Pair an icon with visible text on the affected item."

[[steps]]
n = 2
actor = "human"
components = ["comp.panel","comp.why"]
input = "Inspect the author, branch and evidence available for this revision."

[[steps]]
n = 3
actor = "system"
components = ["comp.panel","comp.status-bar"]
input = "On a human adoption event, refresh the author status for the covered revision. Keep historical authorship in the evidence view."

[[keyboard]]
step = 2
keys = "F6 to the relevant region. Focus the item, then Tab to its evidence link and press Enter. Escape returns to the item."

[[journeys]]
map = "per-01"
steps = [8,10]

[[journeys]]
map = "per-02"
steps = [7,8]

[[journeys]]
map = "per-04"
steps = [15,17]
```

# Identify agent-authored content

Show a small outlined branch with two joined nodes and the literal **agent-authored** or its
localised equivalent. Keep the icon and words together at all densities. The label belongs
to the item, outside any quoted name. Mark the icon decorative when the text is already in
the accessible name. Announce a changed status once, without taking focus.

This cue answers who authored the item. The [value display](../components/value.md) still
has exactly one source badge. A measured result in an agent-authored draft remains Measured.
Do not put model confidence into the result, badge or report.

| View | Where the cue stays visible |
| --- | --- |
| Tree | At the affected node, before its name. Reuse the item identity when rows are recycled. |
| Table | In the identifying cell of each affected row, outside the quantity. Include it when reading the row header. |
| Viewport | Beside the affected label. If labels collide, retain the cue in a pinned keyed list with the same entity link. |
| Draft report | In the affected block heading and repeated continuation headings. Preserve the text in greyscale and the reading order. |
| Approval Station | In the fixed program header, before the quoted program name. Keep the flag visible when details collapse or scroll. |
| Proposal Inbox and other views | In the proposal header and beside each affected item, including a search result or preview shown on its own. |

## Station accessibility

Only render the station's supplied fields. Read its agent-authored flag before the program
identity and include it in the accessible summary. Keep the flag readable at high contrast
and under enlargement. Neither sound nor a tooltip can substitute for it. No evidence link
in this pattern opens an engineering view on the station. When such navigation is unavailable
the header itself contains the complete flag and no focusable link.

## When the cue changes

The pattern reads status and offers no adoption command. Reviewing, saving, exporting or
promoting a branch cannot by itself establish human adoption. Remove the pending cue only
for content covered by the recorded human adoption at that revision. Leave other items and
previous drafts unchanged. A later agent edit carries the cue again. On the station always
honour the supplied flag, even if a local view has seen an adoption event.
