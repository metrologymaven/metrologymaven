# Registry manifest to command components

Use one command identity from discovery through submission. The
[synthetic manifest](../../../fixtures/ux/comp/cmd/manifest-sample.json) contains
`sample.preview_import@1` for design review under CC-BY-4.0. It is a format 1
example with a catalogue digest and a command definition digest. It does not
register an executable command or add an entry to the product.

## Command projection

| Source | Consumer and rule |
| --- | --- |
| `id` and `major` | Use `id@major` for the [palette](../palette.md), [menu](../menu.md), [toolbar](../toolbar.md), accessible `command` attribute and bus call. Preserve identity across translations and duplicate titles. |
| App namespaces and forbidden classes, `exposure`, `lifecycle.state` | Include commands projected to `gui` in this app. Include active commands and deprecated ones only when enabled. Exclude hidden and removed definitions. `mcp_projection` governs a separate surface. |
| `human_only` and current principal | Omit actions the principal may never run. Respect the session's actual permissions through every entry point. |
| `title`, `description` and `params_schema` UI annotations | Resolve the catalogue title from `x-ui.title_message_id` when supplied or the shell's ID-derived key. Use the manifest title as English fallback and the description for help. Treat text as plain data. |
| `side_effect` | Pair the class code with the matching glyph on every command entry, including disabled, context and overflow entries. The command's `determinism` field is independent. |
| `preconditions` and live context | Show a temporarily unavailable command disabled. Resolve the failing precondition's `message_key` to visible refusal text. Keep keyboard focus and read the reason. Block execution, including shortcuts, until rechecked. |
| Generated menu path and scoped keymap | Use the manifest plus registered GUI actions. Show the effective binding after `viz.shell.keymap` overrides. Leave an unbound shortcut blank. A shell-only action uses its registered identity. |
| `params_schema`, `definition_digest` and `quantity_catalogue_digest` | Build the [argument form](../arg-form.md) against that definition and catalogue. Discard stale previews and revalidate if the schema, catalogue or context changes. |
| Shell dry-run support and `undo` | Offer Dry run only when supported. Send `dry_run` outside the parameter object. Show the required non-undoable warning before a live action. |
| Proposal summary and gate plan | Use the exact command count, full class list and highest class icon on the [approval chip](../approval-chip.md). Determine eligibility across the entire selection. |

The icon key is `class.` followed by the lower-case side-effect code. W3, X1, D1,
M1, S1 and A0 use `class.w3`, `class.x1`, `class.d1`, `class.m1`, `class.s1` and
`class.a0` respectively. R0, R1, I1, W1 and W2 follow the same rule. Include a
translated description of the class. A missing action-specific glyph never replaces
or suppresses the class glyph.

```mermaid
flowchart TD
    A["GUI command in scope"] --> B{"Principal may ever run it?"}
    B -->|No| C["Omit entry"]
    B -->|Yes| D{"Available now?"}
    D -->|No| E["Disabled entry with reason"]
    D -->|Yes| F["Enabled entry"]
    E -->|Context changes| D
    F -->|Before dispatch| G["Validate inputs and gates"]
```

## Parameter mapping

Read `commands[0].params_schema.properties` in the fixture. Apply the specific
schema annotations before the general scalar rule. In particular, `path_like`
requires an approved-root handle picker for **every principal**. Never generate
a raw file-path field, including in list items, optional fields or alternate views.
Refuse an incompatible schema with a readable error instead of degrading to a
text editor. Layout hints in `x-ui` cannot relax these constraints.

| Sample field | Parameter type | Schema discriminator | One control | Binding and validation |
| --- | --- | --- | --- | --- |
| `tolerance` | Quantity with unit | `number` with `x-quantity: length` | Quantity editor | Keep an explicit unit beside the exact decimal. Start with `x-unit: mm` and offer only length units. Validate the exclusive lower bound in SI. |
| `mode` | Enum | `string` with `enum` | Choice list | Send the selected literal `append` or `replace` irrespective of the translated label. |
| `include_header` | Boolean | `boolean` | Checkbox | Send true or false when supplied. Preserve omission separately. |
| `label` | String | Plain `string` with `x-untrusted` | Text field | Accept up to 128 characters and display them literally. |
| `target` | Entity reference | `string` with `x-ref: feature` and `x-selector: single` | Entity picker | Choose one feature in scope. Submit its stable ID and recheck it before running. |
| `source` | Handle to an approved root | `string` with `path_like: true` | Approved-root handle picker | Limit the choice to a CSV entry under a granted import root per `x-extensions` and `fs_effect: read_root`. Submit the handle built by the picker. |
| `tags` | List | `array` with `items` | Ordered list editor | Apply the item schema recursively. If supplied, require 1–8 distinct strings of up to 32 characters each. Preserve order. |

For `tolerance`, the numeric type and exclusive lower bound apply to SI after
the bus recognises the authored literal through `x-quantity`. The [argument
form](../arg-form.md) specifies the ShellBus payload and refusal behaviour for
adapters that cannot transport the literal losslessly.

Use `required` for the presence markers on `mode`, `source`, `target` and
`tolerance`. Keep absent optional parameters out of the submitted object. Do not
add unknown properties. For an entity list, apply the entity picker to each
`items.x-ref` within the one list editor. For `write_root` choose an approved
export destination and respect the destination's overwrite policy.

## Review exercise

1. Match each top-level property to one row. Check that changing a label or
   reordering the JSON keys leaves the binding unchanged.
2. Switch the locale and enter `12,5` in a decimal-comma locale with `mm` selected.
   Expect `{"value":"12.5","unit":"mm"}`. Try restoring `deg` and verify both
   submission actions stay blocked with a unit-kind explanation.
3. Remove the approved import root. Check that Source explains the missing grant
   and offers no free-text substitute. Restore the grant and choose a CSV entry
   by keyboard.
4. Compare the same command in the palette, menu and toolbar. Expect the R1 glyph,
   command ID and the same validated parameters, regardless of entry point.
