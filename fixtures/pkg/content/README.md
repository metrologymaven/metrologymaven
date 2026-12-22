# `fixtures/pkg/content/`

Fixtures for spec node `TRUST.PKG.CONTENT.EVID` (`fid-pkg::content::evid`, feature `export`).

- Seeded synthetic point sets, missing/corrupt CAS cases, 2 GiB streaming test, and D-045 interpretation register/roster cases are constructed deterministically in `crates/fid-pkg/tests/content_evid.rs`.
- `redacted/journal.jsonl` (`TRUST.PKG.CONTENT.JSEG`): the golden journal with one redacted field, written by `fixtures/journal/golden/make_fixtures.py`.

Licence: project licence (Apache-2.0 / MIT).
