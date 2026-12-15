```toml
# UX.PATTERN.ERROR. Licence CC-BY-4.0.
format = "pattern-spec@1"
id = "pat.progress"
title = "Track and cancel a job"
trigger = "A command returns a job ID or a person reopens an active job."
states = ["queued", "running", "cancel-requested", "succeeded", "failed", "cancelled", "status-unavailable"]
commands = ["job.list_jobs@1", "job.show_status@1", "job.wait_job@1", "job.cancel_job@1"]
cancel = [
  "Escape closes job details and returns focus to Details. Work continues.",
  "Cancel on a job requests cancellation. Show that cancellation discards this job's partial results and keeps earlier committed results.",
  "Keep checking the same job ID until its terminal state is known.",
]
failure = [
  "Show the last confirmed status, the error code and a plain explanation. Keep the job ID available.",
  "Use Show status to refresh that job, or List jobs to find it. A failed job exposes its recovery actions.",
]

[[steps]]
n = 1
actor = "system"
components = ["comp.status-bar"]
input = "Track the job ID. Show stage and elapsed time with a fraction when available or an indeterminate indicator."

[[steps]]
n = 2
actor = "human"
components = ["comp.status-bar", "comp.panel"]
input = "Open Details and select the job by name, run and ID. Review progress and what cancellation would discard."

[[steps]]
n = 3
actor = "human"
components = ["comp.panel"]
input = "Choose Cancel for that job or close Details to continue working."

[[steps]]
n = 4
actor = "system"
components = ["comp.status-bar", "comp.panel", "comp.toast"]
input = "If cancellation was requested, show it as pending. Reconcile the request with the job's reported state."

[[steps]]
n = 5
actor = "human"
components = ["comp.status-bar", "comp.panel", "comp.toast"]
input = "Inspect the final status or choose Show status to recover from an interrupted update."

[[keyboard]]
step = 2
keys = "F6 to the status bar. From Notifications use Shift+Tab to reach Details. Enter or Space opens it. Tab to the job."

[[keyboard]]
step = 3
keys = "Tab to the job's Cancel button and press Enter or Space, or press Escape to close Details."

[[keyboard]]
step = 5
keys = "F6 to the status bar. Tab or Shift+Tab to Details or Notifications and Enter to open. Tab to Show status and press Enter to refresh."

[[journeys]]
map = "per-02"
steps = [2, 4, 6, 9]

[[journeys]]
map = "per-04"
steps = [7, 9]
```

# Track and cancel a job

Follow one job ID from submission to its final state. An inspector can
keep measuring while the [status bar](../components/status-bar.md) shows
the active job. **Details** opens the jobs visible to the current principal
through `job.list_jobs@1`. Keep separate rows for simultaneous jobs, even
when their command names match. Identify each by command, target or run
when known, and job ID. A selection change never retargets an action.

## Show what is known

Use `job.show_status@1` to refresh the selected job. Use the reported
`state`, `stage`, `progress` and timestamps. In the queue, show the wait
since `submitted_at`. While running, show elapsed time since `started_at`.
Stop the clock at `ended_at`. If a timestamp is missing, mark the time
unavailable until it arrives.

| Report | Display example | Behaviour |
| --- | --- | --- |
| Queued, no progress yet | **STEP import · Queued · Waiting 00:08** | Show a waiting indicator and elapsed queue time. |
| Running, fraction 0.42 | **Surface comparison · 42% · Elapsed 01:16** | Show a determinate bar for the reported fraction in [0, 1]. Zero is valid. |
| Running, no usable fraction | **Surface comparison · Running · Elapsed 01:16** | Show an indeterminate indicator and elapsed time. Never estimate a percentage from the clock. |
| Running, fraction 1 | **Surface comparison · 100% · Running · Elapsed 02:03** | Keep tracking the job until the source confirms its outcome. |

Use the reported stage label when available. Switch indicator type in place
as reports change. Name the progress bar for the job and stage. Expose the
current numeric value only for determinate progress. With reduced motion,
replace moving cues with a static indicator and visible state. Announce
stage changes politely and the final outcome once. Keep elapsed ticks out
of live announcements. Updates never take focus or move the buttons.

## Make cancellation explicit

Give **every cancellable job** its own **Cancel** button. Put the
keep-or-discard text next to **every** Cancel control, including compact
views, and associate it with the button as its accessible description.
Keep the text visible before activation without a hover or extra click.

> **Cancel** — Cancelling discards this job's partial results. Earlier
> committed results are kept.

Use concrete names when possible. In `per-02`, a STEP import, an STL
import and a best fit can already be committed before step 9 runs as a
job. Its row can say **Cancel surface comparison** with **Cancelling
discards the partial comparison. Both imports and the alignment are
kept.** In `per-04`, cancelling a PDF export job discards its partial
result and keeps the completed uncertainty evaluation. State the scope
of the selected job. Never promise to roll back the whole workflow.

**Cancel** sends `job.cancel_job@1` with the selected `job` ID. Only that
job's principal or a human principal can request cancellation. Use the
stored owner and current policy. Where unavailable, keep the disabled
action with its visible reason. For example, **Only the job owner or a
human can cancel this job.** Closing Details, switching projects or
dismissing a notification never requests cancellation.

While awaiting confirmation, show **Cancellation requested** and keep
the latest reported stage visible. Disable repeat requests with **Waiting
for job status**. This is a display state. A running job checks for
cancellation at a checkpoint. A queued job can be cancelled before it
starts. A request that reaches an already finished job leaves that
outcome unchanged.

## Reconcile the result

Read the returned status and follow the same ID through
`job.wait_job@1` or **Show status**. A wait with `timed_out: true`
ends only that wait. Continue showing the current job state.

| Final state | What to show |
| --- | --- |
| `cancelled` | **Cancelled. Partial results discarded.** Keep earlier committed work visible. |
| `succeeded` | **Completed** and the result link when available. If completion won the race, say **The job finished before cancellation.** |
| `failed` | **Failed** with the code, plain cause and [recovery actions](error.md). No partial result was committed. A job timeout belongs here. |

On a policy refusal, explain the reason beside Cancel and refresh status.
If contact is lost, mark the last update with its time and **Status
unavailable**. Offer **Show status** before allowing another request.
For `not_found`, retain the ID and offer **List jobs**. Never restart the
underlying command automatically or infer cancellation from silence.

Keep the final message in [Notifications](../components/toast.md). When
a focused Cancel action disappears, move focus to the same job's status
heading. Escape closes Details and returns to the invoking control, or
Notifications if that control is gone.
