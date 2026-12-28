```toml
# UX.PATTERN.CMDFLOW. Licence CC-BY-4.0.
format = "pattern-spec@1"
id = "pat.palette"
title = "Run a command from the palette"
trigger = "A person opens the palette with a document active, optionally with items selected."
states = ["searching","chosen","editing","previewing","confirming","running","complete","blocked","failed"]
commands = ["project.create_project@1","stats.compute_capability@1","report.export_pdf@1"]
cancel = ["Escape closes the innermost picker or preview, then returns to the results and finally restores focus to the opener. If arguments would be lost, focus Keep editing and require explicit Discard changes before leaving.","After dispatch, closing the palette only hides it. Use the job's explicit cancellation control for a cancellable run."]
failure = ["Keep the query, argument fields and selection when validation fails. Focus the first invalid field and read its reason.","For stale inputs show what changed, refresh the selection and require a new review. If dry run is supported, invalidate the old preview and require a fresh one before retrying. With an uncertain write outcome inspect the operation record before any retry."]

[[steps]]
n = 1
actor = "human"
components = ["comp.palette"]
input = "Open search and enter part of a command title or its registry ID."

[[steps]]
n = 2
actor = "human"
components = ["comp.palette"]
input = "Inspect the matching command's title, ID, class and availability, then choose the enabled row."

[[steps]]
n = 3
actor = "human"
components = ["comp.arg-form"]
input = "Check the selected entity IDs, enter required arguments and choose any unit or approved handle."

[[steps]]
n = 4
actor = "human"
components = ["comp.arg-form","comp.table"]
input = "When offered, inspect the dry run, then return to the form before dispatch."

[[steps]]
n = 5
actor = "human"
components = ["comp.arg-form","comp.dialog"]
input = "Run with the reviewed arguments. Complete any required confirmation or hand-off."

[[steps]]
n = 6
actor = "system"
components = ["comp.status-bar","comp.toast"]
input = "Show job progress or the terminal outcome for this invocation, including the result digest when supplied."

[[steps]]
n = 7
actor = "human"
components = ["comp.value","comp.why"]
input = "Inspect a value-producing result and follow Why? to its evidence."

[[keyboard]]
step = 1
keys = "Ctrl+K on Windows or Linux, Cmd+K on macOS, then type. Use the current binding if reassigned."

[[keyboard]]
step = 2
keys = "Up or Down to read matches and Enter to choose."

[[keyboard]]
step = 3
keys = "Tab or Shift+Tab between fields. Use the arrow keys in a picker and Enter to accept."

[[keyboard]]
step = 4
keys = "Tab to Dry run and press Enter. Navigate the preview with arrows and use Escape to return."

[[keyboard]]
step = 5
keys = "Tab to the named command and press Enter. Review the consequence before explicitly activating a confirmation action."

[[keyboard]]
step = 7
keys = "Tab to the result, then to Why? and press Enter. Escape restores focus to the result."

[[journeys]]
map = "per-01"
steps = [2,11]

[[journeys]]
map = "per-05"
steps = [11]
```

# Run a command from the palette

The palette offers the commands visible in this app. Search runs locally. A disabled match stays
readable with the reason from its precondition. Choosing it never starts a command. The context
shows exactly which document and selection the form received. Empty results offer to clear the
query, keeping that context.

## Check the inputs

A capability study starts with the selected data set. Read back its identity and revision before
running the calculation. For a destination use an approved handle picker. Treat names from a
project as quoted data. Show a preview action only for a command that supports it. Distinguish
preview data visibly and in the accessible name. It cannot stand in for a committed result.

Changing a field, selection or document head invalidates the preview. On dispatch, recheck the
principal, target and arguments through the same registry path as the menu. Route controlled or
irreversible work through [confirmation](confirm.md). A human-only step stays on its human route.
While work is running, suppress duplicate activation and link to [progress](progress.md).

## Inspect the result

Announce completion once. For a returned value, display the formatter string, unit, provenance,
copyable result digest and [Why?](../components/why.md) together. The link opens the explanation
at the revision that produced this result. Missing evidence gets a visible reason. Never relabel
an input digest as a result digest. On refusal use the [error pattern](error.md) and keep the
failed command available for correction.

The command patterns above identify the worked journeys. The command list itself comes from the
active manifest and the app's policy.
