# Posting a milestone announcement

The release manager collects the matching gate report, published site and
published docs edition. In `launch/announce/<milestone>/` create a Markdown
or HTML draft per channel and a `plan.toml`. For example, the following
illustrates a single post. Replace the example channel with an official ID
from the current channel inventory and assign a roster role.

```toml
version = 1
milestone = "inspect-beta"

[[post]]
channel = "forum"
draft = "forum.md"
owner = "release-manager"
timing = "release+0d"
```

State the exact milestone and scope. Link the release anchor that exists in
the published download page and the versioned docs. For a tag of
`v0.5.0-beta.1` the current site uses `download/index.html#release-v0.5.0-beta.1`
and `docs/v0.5.0-beta.1/index.html`. Older sites may use
`download.html#v0-5-0-beta-1`. Use the published form. Check that the URLs
resolve on the official site before copying a draft to an external channel.

Run this check from the repository root, substituting the milestone, release,
gate report and published trees.

```sh
fid-outreach ann-check --milestone inspect-beta --release v0.5.0-beta.1 \
  --plan launch/announce/inspect-beta/plan.toml --channels community/channels.toml \
  --gate gate.json --criteria launch/criteria.toml --site published/site \
  --docs published/docs --rules crates/fid-brand-lint/rules/claim-rules.toml
```

Stop on any finding or input error. Verify that the gate names this milestone
and release and says `ready`. After the check passes, **a person in the owner
role posts each draft by hand** at its relative time. Agents may write drafts
but must never post, send or upload them. Record the actual announcement date
and release in the criteria file. Within 30 calendar days copy
[the review template](../reviews/TEMPLATE.md) to a new file in the same
directory, fill it in and propose any criteria changes there.

The daily review check uses the UTC calendar date. It flags missing reviews
starting on day 31. Tracker updates are off by default. When maintainers
enable the repository variable `LAUNCH_REVIEW_ISSUES=true`, the workflow
maintains one `launch-review` issue per overdue milestone and closes it once
a complete review passes the check.
