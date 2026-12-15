```toml
# UX.COMP.CMD, CC-BY-4.0
format = "component-spec@1"
id = "comp.toolbar"
title = "Command toolbar"

parts = [
  { name = "group", description = "A labelled cluster of related actions with a boundary." },
  { name = "button", actionable = true, description = "One registered action or command, with an optional pressed state." },
  { name = "class-icon", description = "Side-effect class glyph and code before each command title." },
  { name = "title", description = "Action name retained in both densities." },
  { name = "shortcut", description = "Current scoped key hint when assigned." },
  { name = "reason", description = "Wrapped explanation for a disabled action." },
  { name = "overflow", actionable = true, description = "More actions button with a count of displaced entries." },
]

keyboard = [
  { key = "Tab", context = "Focus precedes the toolbar.", action = "enter-toolbar" },
  { key = "Tab / Shift+Tab", context = "Focus is in the toolbar.", action = "leave-toolbar" },
  { key = "ArrowRight", context = "A horizontal toolbar in left-to-right layout.", action = "next-control" },
  { key = "ArrowLeft", context = "A horizontal toolbar in left-to-right layout.", action = "previous-control" },
  { key = "ArrowDown", context = "A vertical toolbar.", action = "next-control" },
  { key = "ArrowUp", context = "A vertical toolbar.", action = "previous-control" },
  { key = "Home", context = "A toolbar control has focus.", action = "first-control" },
  { key = "End", context = "A toolbar control has focus.", action = "last-control" },
  { key = "Enter / Space", context = "A command or action has focus.", action = "invoke-action" },
  { key = "Enter / Space", context = "More actions has focus.", action = "open-overflow" },
  { key = "Escape", context = "More actions menu is open.", action = "close-overflow" },
]

pointer_actions = [
  { gesture = "click", part = "button", action = "invoke-action" },
  { gesture = "click", part = "overflow", action = "open-overflow" },
  { gesture = "click open trigger", part = "overflow", action = "close-overflow" },
]

[states]
default = { applies = true }
hover = { applies = true }
focus = { applies = true }
active = { applies = true }
disabled = { applies = true }
read-only = { applies = false, reason = "Read-only projects still offer valid commands. Disable unavailable buttons individually." }
error = { applies = true }
loading = { applies = true }

[tokens]
group.default = { background = "sem.surface.base", border = "sem.border.subtle" }
button.default = { background = "sem.surface.raised", text = "sem.text.primary" }
button.hover = { background = "sem.surface.sunken" }
button.focus = { outline = "sem.focus.ring" }
button.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
button.disabled = { text = "sem.text.muted" }
class-icon.default = { text = "sem.text.primary" }
title.default = { text = "sem.text.primary" }
shortcut.default = { text = "sem.text.secondary" }
reason.default = { text = "sem.text.primary" }
overflow.default = { background = "sem.surface.raised", text = "sem.text.primary" }
overflow.hover = { background = "sem.surface.sunken" }
overflow.focus = { outline = "sem.focus.ring" }
overflow.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
overflow.disabled = { text = "sem.text.muted" }
group.loading = { text = "sem.text.secondary" }
group.error = { border = "sem.border.strong" }

[density]
group.compact = { gap = "sem.space.gap.xs" }
group.comfortable = { gap = "sem.space.gap.sm" }
button.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
button.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
class-icon.compact = { gap = "sem.space.gap.xs" }
class-icon.comfortable = { gap = "sem.space.gap.sm" }
title.compact = { gap = "sem.space.gap.xs" }
title.comfortable = { gap = "sem.space.gap.sm" }
shortcut.compact = { gap = "sem.space.gap.xs" }
shortcut.comfortable = { gap = "sem.space.gap.sm" }
reason.compact = { gap = "sem.space.gap.xs" }
reason.comfortable = { gap = "sem.space.gap.sm" }
overflow.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
overflow.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }

[a11y]
role = "toolbar"
name_source = "The visible name of the tool group, qualified by pane when repeated."
states = ["labelledby", "orientation", "pressed", "busy", "disabled", "describedby", "expanded", "controls", "haspopup", "keyshortcuts"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Keep a reason under each disabled command, including within More actions."
```

# Command toolbar

## Anatomy

Start with a labelled group and place command buttons in their registered order.
Each shows a class icon and code, a short title, an assigned shortcut if present
and its refusal text when disabled. Keep the glyph and text together for every
class, including W3, X1, D1, M1, S1 and A0. Only a registered toggle shows a
persistent pressed mark. **More actions** counts the entries moved into its
[menu](menu.md). It has a disclosure mark of its own.

```mermaid
flowchart TD
    A["Width or density changes"] --> B{"Whole row fits?"}
    B -->|Yes| C["Show all buttons"]
    B -->|No| D["Reserve More actions"]
    D --> E["Move trailing buttons into menu"]
    E --> F{"Focused button moved?"}
    F -->|Yes| G["Focus More actions"]
    F -->|No| H["Retain current focus"]
```

## Behaviour

Use the [shared projection](notes/manifest-mapping.md) for command identity,
availability and key hints. A registered GUI action may also have a button. Omit
commands permanently forbidden to this principal. A temporary refusal leaves a
disabled button with a visible reason, such as “Select two features.” Prevent
dispatch from the button, its shortcut and the overflow menu.

At rest show titles with space for wrapped reasons. In compact density reduce
padding before moving whole buttons to overflow. Preserve order and membership
exactly once, including at high zoom. If only More actions fits, place every
entry there. On expansion keep focus by action ID and remove an empty overflow
trigger only after moving focus to a visible control.

Hover highlights a button, focus draws its ring and active styling lasts for the
press. While a call is pending show a busy message, keep the group's layout and
block repeat activation. Update a toggle from confirmed state only. On failure
retain its previous state and attach the error to the originating command.
Recheck the context before routing to the command form or ShellBus.

## Keyboard

One Tab stop enters at the last focused button or the first available focus
target, including disabled controls. Tab and Shift+Tab leave the group. In a
horizontal bar use Left and Right in visual order. In a vertical bar use Up
and Down. Stop at the ends. Home and End jump to the first and last controls.
Skip a bar with no controls.

Enter or Space activates the focused button or opens More actions. If resize
moved the focused command, start the opened menu on that command. Escape closes
it and restores the overflow trigger, or the returned command if the trigger
has disappeared. Opening overflow never invokes a displaced button.

## Accessibility

Expose the toolbar's name and orientation. Name each button by its title. Report
the `command` ID, side-effect class, effective shortcut and any disabled reason.
Expose pressed only on toggles. Announce busy and failure text near the action.
More actions announces its count and reports a controlled menu with expanded state.

## Do and don't

- Do move complete entries to overflow before compact labels start to overlap.
- Don't remove a class icon or hide a refusal behind a hover-only hint to save room.
