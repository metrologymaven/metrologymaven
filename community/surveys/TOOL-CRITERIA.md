# Choosing a survey tool

Record the tool, exact version, assessor and date. Check each of these seven
criteria for the intended configuration. For every criterion record `pass` or
`fail` and a short note naming the evidence. A change of version or deployment
calls for another assessment.

- **self_hosted** — Run the software on infrastructure we control.
- **no_ip_storage** — Turn off address storage in the app, proxy and logs.
- **no_fingerprint** — Disable collection or storage of device fingerprints.
- **no_third_party_cookies** — Confirm in a test session that no third-party
  cookies are set.
- **no_third_party_scripts** — Keep all scripts on the survey origin. Inspect
  what they load when a participant opens and submits the form.
- **raw_export** — Export a trial response as CSV and verify each column.
- **deletion** — Delete a trial response on request. Check backup retention too.

Use the [sample record](../../fixtures/outr/comm/survey/tool/ok/assessment.toml)
and save a clean, unfilled form page with no tokens or respondent details.

```sh
fid-outreach survey-tool check --assessment assessment.toml --form form.html --origin https://survey.example.org --json
```

The offline scan checks static URL attributes and inline CSS, and flags common
fingerprinting API names in scripts, event handlers and hidden inputs. Review
flags by hand. The scan cannot inspect response headers, fetched resources,
runtime network requests, server storage or obfuscated scripts. Verify those
separately before recording a pass.
