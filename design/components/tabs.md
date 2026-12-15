```toml
# UX.COMP.CONT · CC-BY-4.0
format = "component-spec@1"
id = "comp.tabs"
title = "Tabs"

parts = [
  { name = "strip", description = "A labelled row or column of related views." },
  { name = "tab", actionable = true, description = "A view name and the persistent selection indicator." },
  { name = "page", description = "The content named and controlled by its tab." },
  { name = "reason", description = "A prerequisite shown beside the unavailable view name." },
]

keyboard = [
  { key = "F6", context = "Focus is in the tab strip or its page.", action = "next-region" },
  { key = "Shift+F6", context = "Focus is in the tab strip or its page.", action = "previous-region" },
  { key = "Tab", context = "Focus is on a tab.", action = "enter-page" },
  { key = "Shift+Tab", context = "Focus is at the first page control.", action = "return-to-strip" },
  { key = "ArrowLeft / ArrowRight", context = "A horizontal tab has focus.", action = "move-focus" },
  { key = "ArrowUp / ArrowDown", context = "A vertical tab has focus.", action = "move-focus" },
  { key = "Home", context = "A tab has focus.", action = "first-tab" },
  { key = "End", context = "A tab has focus.", action = "last-tab" },
  { key = "Enter", context = "An available tab has focus.", action = "select-view" },
  { key = "Space", context = "An available tab has focus.", action = "select-view" },
]

pointer_actions = [
  { gesture = "click", part = "tab", action = "select-view" },
]

[states]
default = { applies = true }
hover = { applies = true }
focus = { applies = true }
active = { applies = true }
disabled = { applies = true }
read-only = { applies = false, reason = "Changing the active view leaves the document untouched. Its own fields can be read-only." }
error = { applies = true }
loading = { applies = true }

[tokens]
strip.default = { background = "sem.surface.raised", border = "sem.border.strong" }
strip.loading = { text = "sem.text.secondary" }
strip.error = { border = "sem.border.strong" }
tab.default = { background = "sem.surface.raised", text = "sem.text.primary" }
tab.hover = { background = "sem.surface.sunken" }
tab.focus = { outline = "sem.focus.ring" }
tab.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
tab.disabled = { text = "sem.text.muted" }
page.default = { background = "sem.surface.base", text = "sem.text.primary" }
reason.default = { text = "sem.text.primary", background = "sem.surface.base" }

[density]
strip.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
strip.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
tab.compact = { padding-inline = "sem.space.inset.sm", gap = "sem.space.gap.xs", min-height = "size.target.min", min-width = "size.target.min" }
tab.comfortable = { padding-inline = "sem.space.inset.md", gap = "sem.space.gap.sm", min-height = "size.target.min", min-width = "size.target.min" }
page.compact = { padding = "sem.space.inset.sm", gap = "sem.space.gap.xs" }
page.comfortable = { padding = "sem.space.inset.md", gap = "sem.space.gap.sm" }
reason.compact = { margin-block = "sem.space.stack.sm" }
reason.comfortable = { margin-block = "sem.space.stack.md" }

[a11y]
role = "tablist"
name_source = "The visible heading of the view set, such as Bore 4 inspection."
states = ["orientation", "labelledby", "controls", "selected", "disabled", "describedby", "busy", "hidden"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Show the missing input and how to provide it beside the tab label, including when the tab is inactive."
```

# Tabs

## Anatomy

The strip groups alternate views of one selection. Each tab names one page. A solid
edge marks the selected tab. The focus outline can be on another tab. Keep the active
page adjacent to the strip in reading order.

```mermaid
flowchart LR
    A[Diameter selected] -->|Right| B[Deviation plot focused]
    B -->|Right| C[Trend focused]
    C -->|Enter| D[Trend selected]
    D -->|Tab| E[Trend page]
```

## Behaviour

Use manual activation so an inspector can pass over a costly plot without building it.
A click selects the tab directly. Hover shades its surface. The pressed accent clears
on release while the selected edge stays. Preserve the focus outline independently.
Activation keeps the part and characteristic fixed across views.

For a bore with only one measured run, show **Trend** and the reason “Measure a second
run to compare results.” Disabled tabs remain reachable by arrow keys. Activation
leaves the current page intact. When the current tab disappears, select the next
available neighbour, then the previous. If none remain, show the reason in the
page area and keep the enclosing panel reachable.

During loading, name the requested view and run. If loading fails, keep the tab
selected and show the source error and recovery action on its page. Discard late
responses for a different run. Both densities keep labels legible, scrolling the
strip just enough to expose a focused tab and its outline.

## Keyboard

**F6** and **Shift+F6** move forward and back between visible panels in workspace
order, wrapping at the ends. Entering the strip by **Tab** lands on the selected
tab, or the first disabled tab when all are unavailable. The strip is one Tab stop.
**Left** and **Right** follow physical neighbours in a row. **Up** and **Down**
do the same in a column. Wrap at both ends. **Home** and **End** go to the first
and last tabs in reading order.

**Enter** or **Space** selects the focused available tab. **Tab** then enters
the selected page, even when focus had moved to a different tab without activation.
Use the page itself when it has no controls. **Shift+Tab** from the first page
control returns to the selected tab. Leaving the strip clears uncommitted focus
movement. A strip with no tabs contributes no stop.

## Accessibility

Name the tablist from the view set and expose its orientation. Link each tab to
its tabpanel in both directions. Expose selected on exactly one available tab and
hide inactive pages from navigation. Announce a focused disabled tab with its
reason. Set busy on the loading page alone. Selection and focus must remain
distinguishable without colour.

## Do and don't

- **Do** preserve the selected bore when switching from Diameter to Trend.
- **Don't** start another measurement or lose a draft when a tab receives focus.
