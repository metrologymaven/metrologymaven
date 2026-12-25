# Official community channels

Before proposing a channel, try reading a discussion while signed out. If reading
requires a login, link to a public read-only archive with the same information.
Prefer providers we can host ourselves and that let us export the history.

Check whether the provider tracks members. Choose tracking disabled wherever
possible. If members cannot switch it off, offer another listed channel without
tracking and name it in the listing. Record the provider's behaviour, the
moderation rules and the route for reporting abuse. Recheck these when terms change.

Propose changes to [the inventory](channels.toml) by pull request. A maintainer
other than the author must approve each change. The host enforces review. The
code-owner test checks the assignment only.

Use the [example inventory](../fixtures/outr/comm/chan/ok.toml) for the fields
of each `[[channel]]` table. Replace the initial empty array when adding the
first channel. Use absolute web URLs, or a `mailto:` link for reporting abuse.
From the checkout, run these commands with the built CLI.

```sh
fid-outreach chan-check community/channels.toml --json
fid-outreach chan-render community/channels.toml --out channels.md
```

The renderer checks the wording before writing the Markdown page. Neither
command contacts providers or verifies their statements.
