# Publishing a quarterly adoption report

Build from reviewed local files. The examples use invented observations in
[the report fixture](../fixtures/outr/comm/report/ok). From that folder run

```sh
fid-outreach adoption-report build --quarter 2027Q1 --defs defs.toml --quarters quarters --surveys surveys --moderation mod --milestones criteria.toml --lint-rules claim-rules.toml --out reports
fid-outreach adoption-report regen-check --report reports/2027Q1.md --inputs-root .
fid-outreach adoption-report due --reports reports --today 2027-08-05
```

The last command reports a missing second quarter. Commit the first report
through review to start deadline checks. Pass an explicit date each time.
A quarter becomes overdue on the 31st day after it ends.

For publication use the project's metric definitions, launch criteria and
[claim rules](../crates/fid-brand-lint/rules/claim-rules.toml). Keep reports in
a direct child of the common input root so relative definition links resolve.
The header records paths relative to that root and the SHA-256 of each file
read, including the lint's names list. Use the same root for regeneration.

- Place `metric-quarter` output in `quarters/YYYYQn.json` for four quarters.
- Supply [survey aggregates](surveys/README.md) as `surveys/YYYYQn.json`,
  `surveys/YYYYQn-id.json` or `surveys/YYYYQn/id.json`. Never place individual
  responses here. Use the default minimum cell size of ten or higher for publication.
  Mask a second option if the total could reveal a single hidden count.
  A threshold marker may also indicate complementary suppression.
- Supply `mod-stats` output as `mod/YYYYQn.json`. Review quarterly counts for
  disclosure risk before release.
- Only target and announcement dates from the launch criteria appear as
  annotations. Unavailable data stays marked as such.

A claim error prevents publication. Regeneration compares all bytes, including
input hashes, so a change even to an input comment requires a fresh review.
