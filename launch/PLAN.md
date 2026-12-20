# App launch plan

## How milestones relate to phases

[Decision D-017](../decisions/D-017-app-milestones-vs-phases.md) ties each app’s 1.0 to
completion of every phase that holds its core workflow. A phase starting does
not mean an app is ready. Label early offline betas with the exact scope in
[the criteria file](criteria.toml). These are release gates, not a report of
current capabilities.

A release manager signs off each milestone. Alpha checks the app composition
and a shared foundation. Beta adds a proposed parity threshold [unverified].
For 1.0 the gate checks the app and its dependencies through the core phase,
including acceptance results for finished leaves.

For launch-1, **both Report and Inspect** need live evidence for scan inspection
(JOB.ACC.01), transcription (JOB.ACC.02), drawing-only inspection (JOB.ACC.03)
and an operator’s kiosk run (JOB.ACC.05). A maintainer also confirms that the
correlation study is public. Only sections and thickness from JOB.ACC.07 count
for Inspect here. Gap and flush belong to launch-2.

## Report

- **Alpha** lets a tester try assembling a report from saved results.
- **Beta** covers reporting from imported measurements. Try both an existing
  CMM report and a ballooned drawing with results from several instruments.
- **1.0** requires completion through P1b and the launch-1 evidence above.
  The workflow runs from measurements to a first-article report.

## Inspect

- **Alpha** lets a tester try comparing a saved scan against its CAD model.
- **Beta** covers file-based scan comparison through a colour map and GD&T report.
- **1.0** requires completion through P1b and the launch-1 evidence above,
  including the operator’s repeat run of a released program.

## Probe

- **Alpha** lets a tester try editing a measurement program.
- **Beta** covers offline programming and simulation. Keep machine execution
  out of the demonstration.
- **1.0** requires completion through P2 and live evidence for JOB.ACC.10,
  from PMI through simulation to a human-approved CMM run.

## Network

- **Alpha** lets a tester explore saved station observations.
- **Beta** covers offline network adjustment with recorded observations.
- **1.0** requires completion through P3 and live evidence for JOB.ACC.09,
  from multiple tracker stations through adjustment to build guidance.

Run the plan and wording checks from the repository root.

```sh
fid-outreach plan-check --criteria launch/criteria.toml --apps site/inputs/apps.toml --plan launch/PLAN.md --reviews launch/reviews
fid-outreach claim-lint --rules crates/fid-brand-lint/rules/claim-rules.toml launch/PLAN.md
```
