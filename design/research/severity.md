# Usability issue severity

Use the most consequential observed effect on the task. Preserve the affected job IDs,
participant codes and spec node for every finding. Add the tracker reference before
submitting a level 1 or 2 finding.

| Level | Observed effect |
| --- | --- |
| 1 | The participant cannot finish the task or the result is unusable. |
| 2 | A substantial delay, error or facilitator intervention interrupts the task. |
| 3 | The participant recovers from a short detour without help. |
| 4 | The participant reports a visual blemish with no effect on completion. |

## Release check

A human maintainer screens participants using the [protocol](protocol.md) and keeps
identities separate. In one directory put one [session](../schemas/usab-session.schema.json) per
eligible participant plus one [issue log](../schemas/usab-issues.schema.json). Use coded consent
references and short, anonymous issue titles. Keep raw responses private.

Run `fid-design usab-check --root sessions --suite suite.json --json`. In
`acceptance-suite@1`, supply `jobs` with `job_id` and `app` at the top level or in each
package. List the changed apps in `changed_apps` or include only applicable jobs.
Each of at least five different participants attempts every applicable job.

## Reporting

For reporting, include ISO calendar dates in `release_date`, `session_date` and
`publication_date`. Use the same release and publication dates in all sessions.
Run `fid-design sus-report --sessions sessions --history history.json --out public`.
Keep reports and history outside the sessions directory. A missing history file starts
an empty series. Use `--write-history` to save a `sus-history@1` document with
`releases` ordered by release date. Each entry stores the release, release date and
unrounded mean. Only one release is allowed per date.

The report compares the prior release by date. It flags a drop larger than five points
and warns if publication took more than 30 days. Review free text for privacy before
sharing reports. The fixtures in `fixtures/ux/research` are synthetic and licensed
CC-BY-4.0.
