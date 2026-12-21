# Running a voluntary survey

Start with the [adoption questionnaire](adoption-2027/survey.toml). It is a
proposal. No survey is open and no tool has been selected. Review the
[tool criteria](TOOL-CRITERIA.md) before choosing a deployment.

## Review the page

Run these examples from the repository root with the built CLI. The first
command checks announcement destinations against the official inventory.
Only the website and listed channels are eligible. Never prompt inside an app.
The second command writes the introduction and questions for review.

```sh
fid-outreach survey-def check --survey community/surveys/adoption-2027/survey.toml --channels community/channels.toml --json
fid-outreach survey-def render --survey community/surveys/adoption-2027/survey.toml --out intro.md
```

Use unique question IDs. List the permitted published options in `reportable`,
or use an empty list to exclude a question. Optional questions that could
identify someone need a `why` note. Free text and identifying fields such as
names and email addresses have no published cells.

## Close and aggregate

Keep the raw UTF-8 CSV outside every checkout. Export one row per respondent
and one column per question ID, including optional questions. An empty field
means no answer. Quote fields containing newlines, commas or double quotes and
double any quote inside a quoted field. Separate multiple choices with
semicolons. The limits are 100 MiB per export and 1 MiB per field.

```sh
fid-outreach survey-agg --survey community/surveys/adoption-2027/survey.toml --raw /private/export.csv --out surveys/2027Q1.json
fid-outreach survey-retention check --deletions community/surveys/deletions.toml --today 2027-07-01
```

The proposed minimum is 10 respondents per cell. Set a different minimum with
`--min-cell` only after reviewing the privacy implications. Use
`merge_with = { reporting = "inspection" }` on a question to count a small
reporting cell with inspection. Both options must be reportable. A merge
destination cannot itself be a source. A person selecting both counts once.

The marker `<10` means a count was withheld under the threshold policy.
It also marks a second, potentially larger count when showing that count
would reveal the first. The default threshold is provisional. Review any
release for disclosure risks before publication.

At close, replace the empty array in [deletions.toml](deletions.toml) with a
`[[survey]]` record for each survey. Copy the definition's ID and
`retention_days`, then enter `closed_on` and `planned_deletion` in ISO date
format. The planned date must equal the closing date plus the retention period.
See the [example](../../fixtures/outr/comm/survey/agg/deletions.toml). A
maintainer deletes the raw responses and exports, then adds `deleted_on` and
`deleted_by` through a pull request. The command checks these records and
never deletes data.
