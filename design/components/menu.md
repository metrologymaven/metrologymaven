```toml
# UX.COMP.CMD, CC-BY-4.0
format = "component-spec@1"
id = "comp.menu"
title = "Menus and context menus"

parts = [
  { name = "trigger", actionable = true, description = "Named menu button or context target." },
  { name = "group", description = "Label and boundary for related entries." },
  { name = "item", actionable = true, description = "One command or registered GUI action." },
  { name = "class-icon", description = "Command side-effect glyph with its class code." },
  { name = "title", description = "Translated action title." },
  { name = "shortcut", description = "Key binding for the active scope." },
  { name = "submenu", actionable = true, description = "Named launcher with a directional disclosure mark." },
  { name = "reason", description = "Text underneath a disabled entry explaining what prevents the action." },
]

keyboard = [
  { key = "Enter / Space", context = "A menu trigger has focus.", action = "open-menu" },
  { key = "Shift+F10 / Menu", context = "A context target has focus.", action = "open-context" },
  { key = "ArrowDown", context = "An open menu.", action = "next-item" },
  { key = "ArrowUp", context = "An open menu.", action = "previous-item" },
  { key = "Home", context = "An open menu.", action = "first-item" },
  { key = "End", context = "An open menu.", action = "last-item" },
  { key = "Printable character", context = "An open menu.", action = "find-item" },
  { key = "Enter / Space / ArrowRight", context = "A submenu launcher in left-to-right layout.", action = "open-submenu" },
  { key = "ArrowLeft", context = "A nested menu in left-to-right layout.", action = "close-level" },
  { key = "Enter / Space", context = "A command or GUI action has focus.", action = "invoke-item" },
  { key = "Escape", context = "A menu level has focus.", action = "close-level" },
  { key = "Tab / Shift+Tab", context = "A menu level has focus.", action = "leave-menu" },
]

pointer_actions = [
  { gesture = "click", part = "trigger", action = "open-menu" },
  { gesture = "secondary click", part = "trigger", action = "open-context" },
  { gesture = "click", part = "item", action = "invoke-item" },
  { gesture = "click", part = "submenu", action = "open-submenu" },
  { gesture = "click open trigger", part = "trigger", action = "close-level" },
]

[states]
default = { applies = true }
hover = { applies = true }
focus = { applies = true }
active = { applies = true }
disabled = { applies = true }
read-only = { applies = false, reason = "A menu invokes actions. Read-only target permissions affect individual entries." }
error = { applies = true }
loading = { applies = true }

[tokens]
trigger.default = { background = "sem.surface.raised", text = "sem.text.primary" }
trigger.hover = { background = "sem.surface.sunken" }
trigger.focus = { outline = "sem.focus.ring" }
trigger.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
trigger.disabled = { text = "sem.text.muted" }
group.default = { border = "sem.border.subtle", text = "sem.text.secondary" }
item.default = { background = "sem.surface.raised", text = "sem.text.primary" }
item.hover = { background = "sem.surface.sunken" }
item.focus = { outline = "sem.focus.ring" }
item.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
item.disabled = { text = "sem.text.muted" }
class-icon.default = { text = "sem.text.primary" }
title.default = { text = "sem.text.primary" }
shortcut.default = { text = "sem.text.secondary" }
submenu.default = { background = "sem.surface.raised", text = "sem.text.primary" }
submenu.hover = { background = "sem.surface.sunken" }
submenu.focus = { outline = "sem.focus.ring" }
submenu.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
submenu.disabled = { text = "sem.text.muted" }
reason.default = { text = "sem.text.primary" }
group.loading = { text = "sem.text.secondary" }
group.error = { border = "sem.border.strong" }

[density]
trigger.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
trigger.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
group.compact = { gap = "sem.space.gap.xs" }
group.comfortable = { gap = "sem.space.gap.sm" }
item.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
item.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
class-icon.compact = { gap = "sem.space.gap.xs" }
class-icon.comfortable = { gap = "sem.space.gap.sm" }
title.compact = { gap = "sem.space.gap.xs" }
title.comfortable = { gap = "sem.space.gap.sm" }
shortcut.compact = { gap = "sem.space.gap.xs" }
shortcut.comfortable = { gap = "sem.space.gap.sm" }
submenu.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
submenu.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
reason.compact = { gap = "sem.space.gap.xs" }
reason.comfortable = { gap = "sem.space.gap.sm" }

[a11y]
role = "menu"
name_source = "The trigger label, or the action label and current context target."
states = ["labelledby", "busy", "disabled", "describedby", "haspopup", "expanded", "controls", "keyshortcuts"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Wrap the refusal below the title. Keep the item in arrow navigation and associate the text with it."
```

# Menus and context menus

## Anatomy

The trigger opens a labelled popup. A context menu takes its name and target from
the object under the pointer or the focused object for a keyboard invocation.
Arrange groups by the generated menu path. Each command item has a leading class
icon and code, its title, the effective shortcut when bound and room for a reason.
A submenu uses a disclosure mark in the trailing column. Reserve the class column
for actual commands, including W3, X1, D1, M1, S1 and A0. Use the same row for
[toolbar](toolbar.md) overflow and context commands in both densities.

```mermaid
flowchart TD
    A["Open on a target"] --> B{"Entry kind"}
    B -->|Group| C["Enter submenu"]
    C --> B
    B -->|Command| D{"Still available?"}
    D -->|Yes| E["Choose command"]
    D -->|No| F["Read refusal in place"]
```

## Behaviour

Build entries only from the [manifest and GUI-action registry](notes/manifest-mapping.md).
Limit a context menu to its registered scope. Within it, omit a command only for a
principal who may never run it. A missing selection, lock or unmet precondition leaves
the item disabled with its catalogue refusal text visible. This includes a menu where
all commands are unavailable. Show “No actions here” for a genuinely empty scope.

Hover highlights a row, keyboard focus outlines it and a press marks it active.
Opening a submenu preserves the parent highlight. During lookup show “Checking actions”
and block dispatch. On error show the failure in the group and keep dismissal available.
Recheck the original target before activation. If it changed, keep the row disabled
with a reason and invite the user to reopen the menu. Otherwise close the popup and
route the chosen command through the same form and gates as the [palette](palette.md).

## Keyboard

Enter or Space opens the focused trigger. Shift+F10 or the Menu key opens the context
menu. Focus the first item, including disabled items. Up and Down wrap through siblings,
skipping group captions and separators. Home and End reach the edges. Type a title prefix
to find the next match. Enter or Space activates an enabled item or expands a submenu.
Right opens a submenu and Left returns to its launcher. Reverse these two directions
in right-to-left layouts. A disabled item accepts focus and never executes.

Escape closes one level, restoring its opener. A click outside dismisses the stack.
Tab and Shift+Tab dismiss all levels and continue from the original trigger in the
requested direction. Keep focus on the trigger for an empty popup and honour dismissal.

## Accessibility

Expose a named menu, grouped menu items and separators. Triggers report the controlled
popup and expanded state. Each command item exposes its title, `command` ID, shortcut
and class description. Include the reason in its description and expose disabled while
retaining arrow focus. Announce the target on open and report busy, empty and failed
lookups without moving focus.

## Do and don't

- Do keep a disabled command in its usual position even when a neighbouring item works.
- Don't dispatch to a newly focused object when the original context target disappears.
