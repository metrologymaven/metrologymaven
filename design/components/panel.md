```toml
# UX.COMP.CONT · CC-BY-4.0
format = "component-spec@1"
id = "comp.panel"
title = "Dockable panel"

parts = [
  { name = "panel", description = "A named region, docked beside the view or floating above it." },
  { name = "title", description = "The panel name and optional selection context." },
  { name = "placement", actionable = true, description = "Opens a list of available docks and the Float command." },
  { name = "hide", actionable = true, description = "Hides this panel while retaining its contents." },
  { name = "divider", actionable = true, description = "Resizes a docked panel across its shared edge." },
  { name = "content", description = "Scrollable work area with an empty, busy or failed state." },
  { name = "reason", description = "Visible explanation beside an unavailable operation." },
]

keyboard = [
  { key = "F6", context = "Focus is in the workspace.", action = "next-region" },
  { key = "Shift+F6", context = "Focus is in the workspace.", action = "previous-region" },
  { key = "Tab", context = "Focus is in the panel.", action = "next-control" },
  { key = "Shift+Tab", context = "Focus is in the panel.", action = "previous-control" },
  { key = "Enter", context = "The placement button has focus.", action = "show-positions" },
  { key = "Space", context = "The placement button has focus.", action = "show-positions" },
  { key = "ArrowDown", context = "The positions list is open.", action = "next-position" },
  { key = "ArrowUp", context = "The positions list is open.", action = "previous-position" },
  { key = "Enter", context = "A dock or Float has focus in the list.", action = "place-panel" },
  { key = "Escape", context = "The positions list is open.", action = "cancel-placement" },
  { key = "Enter", context = "Hide has focus.", action = "hide-panel" },
  { key = "Space", context = "Hide has focus.", action = "hide-panel" },
  { key = "ArrowLeft / ArrowRight", context = "The vertical divider has focus.", action = "resize-panel" },
  { key = "ArrowUp / ArrowDown", context = "The horizontal divider has focus.", action = "resize-panel" },
  { key = "Home / End", context = "The divider has focus.", action = "resize-to-bound" },
  { key = "Enter", context = "The hidden panel's entry in the Panels list has focus.", action = "show-panel" },
]

pointer_actions = [
  { gesture = "click", part = "placement", action = "show-positions" },
  { gesture = "choose a position", part = "placement", action = "place-panel" },
  { gesture = "click", part = "hide", action = "hide-panel" },
  { gesture = "drag the divider", part = "divider", action = "resize-panel" },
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
panel.default = { background = "sem.surface.raised", border = "sem.border.strong" }
panel.loading = { text = "sem.text.secondary" }
panel.error = { border = "sem.border.strong" }
title.default = { text = "sem.text.primary" }
placement.default = { background = "sem.surface.raised", text = "sem.text.primary" }
placement.hover = { background = "sem.surface.sunken" }
placement.focus = { outline = "sem.focus.ring" }
placement.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
placement.disabled = { text = "sem.text.muted" }
hide.default = { background = "sem.surface.raised", text = "sem.text.primary" }
hide.hover = { background = "sem.surface.sunken" }
hide.focus = { outline = "sem.focus.ring" }
hide.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
hide.disabled = { text = "sem.text.muted" }
divider.default = { border = "sem.border.strong" }
divider.hover = { background = "sem.surface.sunken" }
divider.focus = { outline = "sem.focus.ring" }
divider.active = { background = "sem.brand.subtle" }
divider.disabled = { border = "sem.border.subtle" }
content.default = { background = "sem.surface.base", text = "sem.text.primary" }
content.read-only = { border = "sem.border.subtle" }
reason.default = { text = "sem.text.primary", background = "sem.surface.base" }

[density]
panel.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
panel.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
title.compact = { margin-block = "sem.space.stack.sm" }
title.comfortable = { margin-block = "sem.space.stack.md" }
placement.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
placement.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
hide.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
hide.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
divider.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
divider.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
content.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
content.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
reason.compact = { margin-block = "sem.space.stack.sm" }
reason.comfortable = { margin-block = "sem.space.stack.md" }

[a11y]
role = "region"
name_source = "The visible title, including the part ID when two panels have the same name."
states = ["labelledby", "busy", "disabled", "describedby", "expanded", "controls", "orientation", "valuenow", "valuemin", "valuemax"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Place the dock or size constraint below the affected control. Keep the reason visible while the list is open."
```

# Dockable panel

## Anatomy

A short header holds the title, **Position** and **Hide**. The content scrolls independently
of the header. The divider belongs to the dock edge. A floating panel keeps its title and
actions, with its window resized through the host's accessible window controls.

The diagram shows forward focus travel in a workspace with three open panels.

```mermaid
flowchart LR
    A[Part tree] --> B[3D view]
    B --> C[Results]
    C --> D[Properties]
    D --> E[Status bar]
    E --> A
```

## Behaviour

Changing the dock preserves the selected characteristic, scroll position and draft fields.
Hide remembers all three. Reopen the panel from the named entry in **Panels**. Closing a
project with drafts follows the dialog's data-loss rule.

Hover shades a control. Pressing it accents its edge. Focus keeps a separate outline even
while pressed. A read-only project still allows panel placement and copying results. During
a refresh, retain the header and label the content **Loading results for run 18**. If the
read fails, show the run ID, the supplied error code and a recovery action in the content.
Never relabel run 17's rows as run 18.

Include unavailable positions with a visible reason, for example “The right dock needs
more room. Narrow the part tree first.” Clamp divider movement to the available range.
Compact mode shortens spacing while keeping the divider's full target area.

## Keyboard

**F6** moves to the next visible workspace region, including floating panels in their
declared order. **Shift+F6** moves back. Both wrap, skip hidden regions and restore the
last focused control at the destination. If it disappeared, use the first available
header control. A modal dialog temporarily confines both keys to itself.

**Tab** and **Shift+Tab** follow visual reading order through the header, content and
divider, continuing outside at the ends. An empty panel still offers its header.
**Enter** or **Space** opens Position. **Up** and **Down** move through positions,
stopping at each end. **Enter** places the panel and returns focus to Position.
**Escape** closes the list unchanged. **Enter** or **Space** on Hide moves focus to
the next visible region. **Enter** on its Panels entry restores the panel and its focus.

On a divider, the arrow matching the movement shifts the edge by one current spacing
increment. **Home** sets the smallest panel size and **End** the largest. A pointer
drag uses the same bounds.

## Accessibility

Label the region from its title. Give Position an expanded state and identify the
controlled list. Expose the divider as a separator with its orientation, range and
current size. Announce the new location once after placement. Mark only refreshing
content busy. Associate each disabled control with its visible explanation.

## Do and don't

- **Do** let the inspector put Results below the 3D view while comparing the same bore.
- **Don't** move focus to Results each time a new measurement arrives.
