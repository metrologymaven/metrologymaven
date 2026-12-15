```toml
# UX.PATTERN.SELECT · CC-BY-4.0
format = "pattern-spec@1"
id = "pat.lasso"
title = "Select a region"
trigger = "A person needs a group of points, triangles or items for the next action."
states = ["idle", "editing", "resolving", "preview", "selected", "failed"]
commands = ["view.resolve_lasso@1", "geo.resolve_selection@1", "geo.combine_selection@1", "view.set_selection@1", "view.get_selection@1"]
cancel = [
  "Escape requests closure. If closing loses entered vertices or other edits, focus Keep editing and require explicit Discard changes. On close, ignore outstanding results and restore focus and the last confirmed count.",
  "After applying, use Select none to clear the current set. Clearing leaves recorded geometry operations intact."
]
failure = [
  "Show the resolver's code and reason beside the draft. Keep the confirmed selection.",
  "For BadPolygon, edit the vertices and preview again. For EmptyTarget, choose a visible target. For UnknownView, reopen the viewport and redraw the region."
]

[[steps]]
n = 1
actor = "human"
components = ["comp.menu", "comp.dialog"]
input = "Open Selection and choose Region. Pick the target, shape, depth mode and operation. For named items choose Filter instead."

[[steps]]
n = 2
actor = "human"
components = ["comp.dialog", "comp.tree", "comp.table"]
input = "Draw or enter the boundary and choose Preview. For a filter, enter the criteria and inspect the matching rows."

[[steps]]
n = 3
actor = "system"
components = ["comp.dialog", "comp.status-bar"]
input = "Resolve the region on the CPU and show the number and types of matches alongside the current selection."

[[steps]]
n = 4
actor = "human"
components = ["comp.dialog", "comp.tree", "comp.table"]
input = "Review the proposed change. Adjust the region, apply it or select the filtered rows."

[[steps]]
n = 5
actor = "system"
components = ["comp.tree", "comp.table", "comp.status-bar"]
input = "Apply the resolved set once and refresh the viewport, tree, table and status bar."

[[steps]]
n = 6
actor = "human"
components = ["comp.palette", "comp.menu"]
input = "Optionally use the confirmed selection in the palette or review it in an agent request."

[[keyboard]]
step = 1
keys = "F6 to the viewport, Shift+F10 for Actions, arrows to Selection, Right, Region, Enter. Tab between controls and use the arrow keys to choose options."
note = "For a filter, F6 to the tree or table and Ctrl+F."

[[keyboard]]
step = 2
keys = "Tab through the coordinate fields, type each corner or vertex, then Tab to Preview and press Enter. For a filter, type the criteria, press Enter and Tab to the results."
note = "Press Enter on Add vertex, Remove vertex or Close polygon. For a brush, type its radius, then use the vertex controls to enter the path."

[[keyboard]]
step = 4
keys = "Shift+Tab to edit, Enter on Apply selection to accept or Escape to request closure. In the filtered list, Ctrl+A selects all matches and Ctrl+Space toggles a focused row."

[[keyboard]]
step = 6
keys = "Ctrl+K (Cmd+K on macOS) opens the palette. For a request use Shift+F10, Selection, Ask about selection, Enter. Escape requests closure with the same protection for unsent input."

[[journeys]]
map = "per-02"
steps = [6]
```

# Select a region

For a local best fit (`per-02`, step 6), isolate a patch on the measured part.
A rectangle over a flange may also cover the back wall. Choose **Visible only**
to keep the front surface or **Through** to include both. Read the proposed
count before using the selection as the scope of the fit.

## Define the region

Open **Actions → Selection → Region**. Focus starts on the target list.
Choose the entities to search, then the shape, depth mode and operation.
Tab moves to each control. Arrows move between options and Space toggles
a target. Enter activates the focused button.
**Replace** starts a new set. **Add** keeps existing members and includes
each new match once. **Subtract** removes only the matches.

| Shape | Pointer | Keyboard in the region dialog |
|---|---|---|
| Rectangle | Drag between opposite corners | Enter the two pairs of X and Y coordinates |
| Polygon | Click successive vertices and choose **Close polygon** | Enter each pair using **Add vertex**, then press Enter on **Close polygon** |
| Brush | Set a radius and drag a path | Type the radius, then enter the path as successive coordinate pairs |

Label the fields in viewport pixels and show the origin at the upper left.
X increases to the right and Y downwards. Tab follows the listed controls.
Each pair has a number and a **Remove vertex** control. Shift+Tab returns to
an earlier field. Show the boundary as an outline with numbered vertices,
distinct from the solid selection outline. The keyboard path needs no drag.

To choose by name or type instead, use **Filter** in the tree or table.
Ctrl+F focuses the field. Enter applies the criteria. Return focus to the
results, then use Ctrl+A for **Select all**. Include offscreen matches and
skip ancestor rows shown only for context. Use Up or Down and Ctrl+Space
to toggle individual matches. Filtering alone keeps the selection unchanged.

## Review the result

Choose **Preview**. Keep the current count visible and show **resolving**
until `view.resolve_lasso@1` finishes. The CPU decides membership, including
occlusion in **Visible only** mode. A pick or lasso must resolve to an index
set or a semantic query tied to the target before it can supply command
input (CONSTITUTION C2). A drawn outline alone cannot supply that input.

Show **Preview · 418 points on 1 mesh** separately from **Current · 32 points**.
For zero hits, show **No matches in this region** and offer **Edit region**.
If the brush reaches its 64-stamp limit and the stroke is truncated, show
**BrushTruncated** and ask for a shorter stroke before applying. Changing the
target, view or boundary invalidates the preview. Discard late replies and
request a fresh preview.

## Apply once

**Apply selection** uses `geo.resolve_selection@1` for each target and polygon.
The camera and boundary belong to the resolution arguments. Use
`geo.combine_selection@1` for brush unions and changes within an index set.
Keep the confirmed selection intact until the operations succeed. A filtered
row already has an entity ID and needs no geometric resolution.

Send entity IDs or references to the resolved sets to `view.set_selection@1`.
Within one frame of the result arriving [unverified timing], show that same
set in the viewport, tree and table of this document view. The status bar
announces the count and types in text, for example **418 points selected
on 1 mesh**. Return focus to the source.

The palette and **Ask about selection** read the same confirmed context
through `view.get_selection@1`. Review the targets before running a command
or sending a request. [Select items across linked views](select.md) covers
focus, clearing, range selection and changes to an attached selection.
