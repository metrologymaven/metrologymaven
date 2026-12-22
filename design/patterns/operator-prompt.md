```toml
# UX.PATTERN.OPERATE | CC-BY-4.0
format = "pattern-spec@1"
id = "pat.prompt"
title = "Operator prompt"
trigger = "A kiosk, Approval Station or completed setup review needs one response from the operator."
states = ["waiting", "editing", "submitting", "blocked", "holding", "held", "done"]
# Only the authorised run host can request a hold through this pattern.
commands = ["program.answer_step@1", "cmm.confirm_setup_run@1", "cmm.request_hold@1"]
cancel = [
  "Escape closes an open picker without accepting a selection. Keep the step and any draft response visible.",
  "Leaving an unanswered step requires an explicit choice before discarding a draft. Never advance, end a run or request motion on dismissal.",
]
failure = [
  "Keep a rejected answer on its step. Explain each field error with its code and focus the first correction.",
  "If the run has moved on, show its current step and keep the stale answer separate. Never submit it to the new step.",
]

[[steps]]
n = 1
actor = "system"
components = ["comp.stepper", "comp.panel"]
input = "Show the step number and total, one instruction and the named input. For a run with motion the run host pins Hold run outside the prompt."

[[steps]]
n = 2
actor = "operator"
components = ["comp.panel"]
input = "Supply only the input named on this step. The separate run host keeps its hold control available throughout a run with motion."

[[steps]]
n = 3
actor = "operator"
components = ["comp.panel"]
input = "Check the part, value and unit where applicable. Activate the named response once. Only a human may confirm a completed setup run."

[[steps]]
n = 4
actor = "system"
components = ["comp.stepper", "comp.panel"]
input = "Wait for the response to be recorded. Show the next instruction only when the host reports the next step."

[[keyboard]]
step = 2
keys = "Tab to the named input. Type the value or scan the barcode into the focused serial field."
note = "For a button response, Tab directly to the button. Shift+Tab returns to the preceding control. Hold run comes first in the motion run host's focus order."

[[keyboard]]
step = 3
keys = "Tab to the response if needed, then press Enter or Space. To request a hold, focus Hold run in the run host and press Space."
note = "A scanner's trailing Enter ends capture only. A deliberate button activation submits the answer."

[[journeys]]
map = "per-03"
steps = [3, 4, 5]

[[journeys]]
map = "per-04"
steps = [15, 17]
```

# Operator prompt

Show **one instruction per step**. At the kiosk, keep the run and part identifier beside
**Step 3 of 8**. Use the stepper's current glyph and state text. Give the current instruction
focus when the step changes. Announce its number, total and expected input together. Leave
later instructions hidden. A step title in the rail never advances the run.

## Floor layout

Use the floor theme throughout. Set the instruction in `type.heading.2.floor`. Use
`type.body.floor` as the minimum for body text, progress, input labels, buttons and
errors. Its [floor value](../tokens/type.tokens.json) is **18 px**. Use
`type.numeric.large.floor` for the reading and its unit. Wrap long text and keep the
unit visible while editing. Preserve the floor minimum target size and `sem.focus.ring`
at both densities.

## Run host and Approval Station

On **every step of a run with motion**, the run host keeps **Hold run** visible without
scrolling. Reserve space in the host header outside the prompt panel. Input, submission,
errors, overlays, zoom and the on-screen keyboard must leave that control reachable.
Only the authorised host sends the advisory `cmm.request_hold@1` request. Show
**Hold requested** while awaiting the outcome. Display **Run on hold** only when the
Motion Executive reports a hold. If the request fails or the outcome is unknown, say
so and keep the control available. A request alone gives no assurance of a stop.

The Approval Station prompt has only three motion-related outputs. It may return an
approval assertion, decline a request or send the operator-presence heartbeat. It
cannot issue a hold request, start a cycle or resume motion. Display only data supplied
by the Motion Executive. Quote program names, part names and every other content-derived
string and badge each as untrusted. Keep these strings out of instructions and control
labels. Keep the agent-authored flag visible alongside the review.

## Answering a step

Show only the instruction, input and action that apply to the current step.

- **Before the kiosk run**, the operator scans or types a serial. Treat it as untrusted
  text. Check the program's serial pattern and the 64-character limit before handing
  it to the program runner.
- **During the kiosk run**, a human answers the waiting step with
  `program.answer_step@1`. Bind the answer to the run, step and iteration. Preserve
  a gauge reading's exact decimal string and declared unit. Prevent repeat submission.
  Show each correction beside its field with the supplied code, such as `above_max`.
  For `not_waiting`, refresh the step before accepting further input.
- **After a completed setup run**, a separate human-only review offers
  `cmm.confirm_setup_run@1`. Identify the completed run and show the simulation
  comparison. Explain that confirmation unlocks the approved speed cap for that
  configuration. If the operator cannot confirm the match, leave it unconfirmed.
  A normal step answer cannot confirm setup.

## Example copy

| Use | Message ID | English example |
|---|---|---|
| Progress | `prompt.progress` | Step 3 of 8 |
| Scan instruction | `prompt.scan` | Scan the part barcode. |
| Barcode field | `prompt.barcode` | Part serial |
| Gauge reading | `prompt.reading` | Enter the bore gauge reading in mm. |
| Reading button | `prompt.record` | Record bore reading |
| Button response | `prompt.check` | If the completed setup run matched the simulation, press Confirm setup run. |
| Setup review button | `prompt.setup` | Confirm setup run |
| Run host control | `prompt.hold` | Hold run |
| Waiting for a response | `prompt.hold_pending` | Hold requested |
| Confirmed hold | `prompt.held` | Run on hold |
| Field error | `prompt.correction` | The reading exceeds the step limit. Check the unit and enter the reading again. |
| Stale answer | `prompt.stale` | This step has ended. Check the current step before entering a reading. |
