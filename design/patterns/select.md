```toml
# UX.PATTERN.SELECT · CC-BY-4.0
format = "pattern-spec@1"
id = "pat.select"
title = "Select items across linked views"
trigger = "A person targets an item in the viewport, tree or table of a document view."
states = ["empty", "focused", "resolving", "selected", "failed"]
commands = ["view.pick_point@1", "geo.resolve_selection@1", "view.set_selection@1", "view.get_selection@1"]
cancel = [
  "Escape closes the innermost menu or cancels a pending pick. Keep the last confirmed set and return focus to the source.",
  "To remove the confirmed selection, choose Select none or press Ctrl+Shift+A."
]
failure = [
  "Keep the last confirmed set on refusal. Show the cause and the returned error code beside the target.",
  "For UnknownItem, refresh the tree and choose an existing item. For TooManyItems, narrow the filter and select the matches again."
]

[[steps]]
n = 1
actor = "human"
components = ["comp.panel", "comp.tree", "comp.table"]
input = "Focus an item in the tree or table, or position the pick cursor on the part."

[[steps]]
n = 2
actor = "human"
components = ["comp.tree", "comp.table", "comp.menu"]
input = "Pick one item, extend a range, toggle an item or choose a selection action."

[[steps]]
n = 3
actor = "system"
components = ["comp.status-bar"]
input = "Resolve a viewport pick on the CPU. Use entity IDs for whole rows. Submit the requested change to view.set_selection@1."

[[steps]]
n = 4
actor = "system"
components = ["comp.tree", "comp.table", "comp.status-bar"]
input = "Publish one confirmed set to all three views and announce the total and types."

[[steps]]
n = 5
actor = "human"
components = ["comp.palette", "comp.menu"]
input = "Optionally open the command palette or attach the confirmed selection to an agent request for review."

[[keyboard]]
step = 1
keys = "F6 or Shift+F6 to the region, Tab to the control. Up or Down moves row focus. In the viewport use Shift+F10, Selection, Pick, Enter. Arrows move the cursor."

[[keyboard]]
step = 2
keys = "Space picks one. Shift+Space extends to focus. Shift with Up, Down, Home, End, Page Up or Page Down extends a range. Ctrl+Space toggles. Ctrl+A selects all, Ctrl+Shift+A clears and Ctrl+Shift+Space selects the same type."
note = "Shift+F10 opens Actions. Choose Selection with the arrows, Right to open, then Region and Enter. Ctrl+F, criteria, Enter and Ctrl+A in the results selects filtered rows. Escape cancels a pending pick."

[[keyboard]]
step = 5
keys = "Ctrl+K (Cmd+K on macOS) opens the palette. For an agent request use Shift+F10, Selection, Ask about selection, Enter. Tab to review the attached items. Escape requests closure. Keep editing is the default if there are unsent changes. Explicitly discard them to return to the source."

[[journeys]]
map = "per-02"
steps = [8]
```

# Select items across linked views

In the inspection journey (`per-02`, step 8), choose the proposed characteristics
to review. Picking a hole in the viewport marks its matching entry in the tree
and row in the table. Check the list before deciding which proposals to keep.
Selecting an item leaves the adoption decision open.

## One selection per document view

The viewport, tree and table share one set. Moving focus draws a separate
outline and leaves membership unchanged. Each selected row has a check mark
and an accessible selected state. Draw an outline around selected geometry.
Filtering, scrolling and collapsing branches preserve membership by ID.
Opening another document view gives it its own selection.

Within one frame of receiving a confirmed result [unverified timing], update
all linked views and the status bar together. Keep focus in the source. Show
**3 selected · 2 features · 1 characteristic** as text. Count each item once
even if several rows refer to it. Include **1 hidden by filter** when relevant.
Announce changes without moving focus. The selection count reads **0 selected**
when empty. Keep the active part and run visible separately.

## Pointer and keyboard

| Action | Pointer | Keyboard |
|---|---|---|
| Move to a row or aim a pick | Point to the row or geometry | Up or Down in a list. In viewport Pick mode, arrows move the cursor one pixel at a time. |
| Replace the set | Click a row or pick the geometry | Space on the row or at the cursor |
| Extend a range | Shift-click the last row | Shift+Space at the endpoint or Shift with Up, Down, Home, End, Page Up or Page Down |
| Toggle one item | Ctrl-click the row or geometry | Ctrl+Space at focus or at the cursor |
| Select every match | Choose **Select all** | Ctrl+A |
| Clear the set | Choose **Select none** or pick the background | Ctrl+Shift+A or Space on the background |
| Select the focused item's type | Choose **Select same type** | Ctrl+Shift+Space |
| Select a region or filter | Choose **Region** or **Filter** | Shift+F10, **Selection**, then **Region** or **Filter**. Follow [Select a region](lasso.md). |
| Use the set | Choose **Command palette** or **Ask about selection** | Ctrl+K (Cmd+K on macOS) or the **Selection** submenu in step 5 |

Open **Actions** with Shift+F10. Use Up and Down to find an entry, Right
to open **Selection** and Enter to choose. Shortcuts apply in the selection
control. Text editors keep their own shortcuts. To select a region with keys,
choose **Region** and enter its corners. To select by filter, press Ctrl+F,
type the criteria, press Enter and return to the list for Ctrl+A.

The last single selection anchors a range. If its row is absent, use the
row that had focus before extending. Follow the initiating list's current
order, including both endpoints. A range replaces the previous range as the
endpoint moves. Toggle adds or removes just one item. **Select all** replaces
the set with all selectable matches in the active view, including offscreen
rows. Skip ancestors shown only for context. **Select same type** narrows
that scope to the focused entity's type. In the viewport, resolve the target
first. Without a target, show **Pick an item to choose its type**.

## From a pick to a request

Show **resolving** beside the previous count while a pick is pending.
`view.pick_point@1` checks the candidate against geometry on the CPU.
Before a pick or lasso becomes command input, resolve it to an entity ID
with an index set or semantic query where needed (CONSTITUTION C2).
Keep screen positions, render IDs and GPU buffers out of the selection.
An empty replacement pick clears the set. A failed request keeps it.
Ignore late replies after cancellation or a change of document view.

Only `view.set_selection@1` changes the current set. A row already identifies
its entity. For a pick within an entity, `geo.resolve_selection@1` supplies
the selection reference. A toggle uses Add or Subtract according to membership.
Keep actions that need the pending result unavailable with a visible reason.

Read the confirmed items and digest with `view.get_selection@1`. The palette
offers compatible arguments for review. **Ask about selection** opens a draft
with the same IDs, types and count. Treat item names as untrusted data.
If the digest changes, show **Selection changed** and offer **Review selection**
before using it. Opening either surface runs no downstream action and sends
no request.
