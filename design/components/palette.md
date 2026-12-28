```toml
# UX.COMP.CMD, CC-BY-4.0
format = "component-spec@1"
id = "comp.palette"
title = "Command palette"

parts = [
  { name = "search", actionable = true, description = "Labelled field for a title, alias or command ID." },
  { name = "results", description = "Ordered list with a match count and empty or loading text." },
  { name = "entry", actionable = true, description = "Focus target for one command, including its refusal reason." },
  { name = "class-icon", description = "Side-effect glyph with the class code." },
  { name = "title", description = "Localised action name and versioned command ID." },
  { name = "shortcut", description = "Effective shortcut in the current keymap." },
  { name = "reason", description = "Visible text under an unavailable action." },
  { name = "close", actionable = true, description = "Dismisses the palette and returns focus." },
]

keyboard = [
  { key = "Ctrl+K", context = "Windows or Linux workspace, default binding.", action = "open-palette" },
  { key = "Meta+K", context = "macOS workspace, default binding.", action = "open-palette" },
  { key = "Tab", context = "Palette open.", action = "next-control" },
  { key = "Shift+Tab", context = "Palette open.", action = "previous-control" },
  { key = "Text input", context = "Search has focus.", action = "filter-commands" },
  { key = "ArrowDown", context = "Search or an entry has focus.", action = "next-command" },
  { key = "ArrowUp", context = "Search or an entry has focus.", action = "previous-command" },
  { key = "Home", context = "An entry has focus.", action = "first-command" },
  { key = "End", context = "An entry has focus.", action = "last-command" },
  { key = "Enter", context = "Search with a current result or a focused entry.", action = "choose-command" },
  { key = "Space", context = "A command button has focus.", action = "choose-command" },
  { key = "Escape", context = "Palette open.", action = "close-palette" },
  { key = "Enter / Space", context = "Close has focus.", action = "close-palette" },
]

pointer_actions = [
  { gesture = "edit search text", part = "search", action = "filter-commands" },
  { gesture = "click", part = "entry", action = "choose-command" },
  { gesture = "click", part = "close", action = "close-palette" },
]

[states]
default = { applies = true }
hover = { applies = true }
focus = { applies = true }
active = { applies = true }
disabled = { applies = true }
read-only = { applies = false, reason = "The search stays editable in a read-only project. Each command has its own availability." }
error = { applies = true }
loading = { applies = true }

[tokens]
search.default = { background = "sem.surface.raised", text = "sem.text.primary" }
search.hover = { background = "sem.surface.sunken" }
search.focus = { outline = "sem.focus.ring" }
search.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
search.disabled = { text = "sem.text.muted" }
results.default = { background = "sem.surface.raised", text = "sem.text.secondary" }
entry.default = { background = "sem.surface.raised", text = "sem.text.primary" }
entry.hover = { background = "sem.surface.sunken" }
entry.focus = { outline = "sem.focus.ring" }
entry.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
entry.disabled = { text = "sem.text.muted" }
class-icon.default = { text = "sem.text.primary" }
title.default = { text = "sem.text.primary" }
shortcut.default = { text = "sem.text.secondary" }
reason.default = { text = "sem.text.primary" }
close.default = { background = "sem.surface.raised", text = "sem.text.primary" }
close.hover = { background = "sem.surface.sunken" }
close.focus = { outline = "sem.focus.ring" }
close.active = { background = "sem.brand.subtle", border = "sem.border.strong" }
close.disabled = { text = "sem.text.muted" }
results.loading = { text = "sem.text.secondary" }
results.error = { border = "sem.border.strong" }

[density]
search.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
search.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
results.compact = { gap = "sem.space.gap.xs" }
results.comfortable = { gap = "sem.space.gap.sm" }
entry.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
entry.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }
class-icon.compact = { gap = "sem.space.gap.xs" }
class-icon.comfortable = { gap = "sem.space.gap.sm" }
title.compact = { gap = "sem.space.gap.xs" }
title.comfortable = { gap = "sem.space.gap.sm" }
shortcut.compact = { gap = "sem.space.gap.xs" }
shortcut.comfortable = { gap = "sem.space.gap.sm" }
reason.compact = { gap = "sem.space.gap.xs" }
reason.comfortable = { gap = "sem.space.gap.sm" }
close.compact = { padding-inline = "sem.space.inset.sm", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.xs" }
close.comfortable = { padding-inline = "sem.space.inset.md", min-width = "size.target.min", min-height = "size.target.min", gap = "sem.space.gap.sm" }

[a11y]
role = "dialog"
name_source = "The visible Command palette heading."
states = ["labelledby", "modal", "busy", "disabled", "describedby", "keyshortcuts"]

[focus]
token = "sem.focus.ring"
against = ["sem.surface.base", "sem.surface.raised", "sem.surface.sunken", "sem.brand.subtle"]
width_px = 2
offset_px = 2

[disabled_reason]
shown_as = "visible"
part = "reason"
note = "Show the localised refusal on its own line in the entry and describe the command button with it."
```

# Command palette

## Anatomy

Place **Search commands** and **Close** above the result list. In each entry keep the
class icon and code beside the title, the versioned ID on a second line and the shortcut
at the trailing edge. Wrap the shortcut and reason onto further lines before clipping them.
Use the [manifest mapping](notes/manifest-mapping.md) in both densities. Every command,
including W3, X1, D1, M1, S1 and A0, keeps its icon even when disabled.

```mermaid
flowchart TD
    A["Choose a result"] --> B{"Available now?"}
    B -->|No| C["Read the reason"]
    B -->|Yes| D{"Needs arguments?"}
    D -->|Yes| E["Open argument form"]
    D -->|No| F["Use the command's normal gates"]
```

## Behaviour

Open on the current app's GUI commands. Omit a command denied permanently to this
principal. Retain temporarily unavailable matches in place with disabled styling and
the registry's translated refusal text, such as “Select a feature first.” Re-evaluate
on context changes and again at activation. A disabled entry stays focusable and cannot
dispatch by click, key or shortcut.

Filter locally on each edit using the shell's ranked matches for localised and English
titles, aliases and IDs. Use local recency and then command ID to break ties. Keep the
current result by ID if it survives a refresh. Hover highlights without moving focus.
Focus draws the ring. A press marks only the current entry active. Show “Loading commands”
while waiting, then a match count or “No matching commands”. A failed refresh leaves the
query editable and replaces stale results with a readable error. Choosing a command
uses the [argument form](arg-form.md) when needed and the shared ShellBus path.

## Keyboard

Open with the effective `shell.palette.open` shortcut, by default Ctrl+K on Windows
and Linux or Cmd+K on macOS, or choose **View → Command Palette**. Start in Search.
Down enters the first match and Up enters the last. From an entry, move one row per
arrow and return to Search past either end. Home and End reach the list edges when
in the list and the text edges in Search. Tab cycles through Search, the current entry
and Close. Shift+Tab reverses. Skip the list when empty.

Enter chooses the current result. Keep the current match visibly marked in Search
and do nothing if there is none. Space activates a focused button and types a space
in Search. Escape or Close restores the opener. Cancelling a child form restores its
entry, or Search if that entry disappeared.

## Accessibility

Name the modal dialog from its heading. Label the search field independently. Expose
a list of list items, each named by its title with the `command` attribute set to its
versioned ID. Its button describes the class, shortcut and reason, exposes disabled
without dropping arrow focus and reports the effective key binding. Announce result
counts and loading or error text in a polite status region. Avoid reading the full
list after each edit.

## Do and don't

- Do keep the reason visible when a query matches only a disabled command.
- Don't jump to the first enabled entry on Enter or run a command as a side effect of filtering.
