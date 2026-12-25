# Build and publish a documentation edition

Run these examples from the repository root. The small test edition uses a synthetic guide and two command references.

```sh
cargo build --locked -p fid-outreach
target/debug/fid-outreach docs-build --src fixtures/outr/docs/frame/src --ref fixtures/outr/docs/frame/ref --release v0.2.0 --out target/portal
target/debug/fid-outreach link-check --edition target/portal/v0.2.0
target/debug/fid-outreach docs-bundle --edition target/portal/v0.2.0 --out target/downloads
```

Start with an empty edition directory. Open `target/portal/v0.2.0/index.html` and search for `journal` or `fid demo read-item`. The search form works from a local file and over HTTP. Each edition contains its own index and scripts. The default index limit is 5,000,000 bytes. Set `max_bytes` in `<src>/search-budget.toml` to override it. A build that exceeds its budget exits 1 before writing any pages.

Pack the edition before adding portal links. The ZIP contains the files under `docs-v0.2.0/`. To verify it, run `sha256sum -c docs-v0.2.0.zip.sha256` from `target/downloads`. Extract the archive and open its `index.html`. The bundle command refuses non-static files, absolute internal links and remote resources in HTML. It accepts up to 512 MiB of input, 8 MiB per HTML page and 65,534 files.

## Publish several editions

Build each release under the same site root. Put one entry per release in `support.toml`. For the example above use a single entry.

```toml
[[release]]
tag = "v0.2.0"
channel = "stable"
supported = true
```

```sh
target/debug/fid-outreach docs-editions --site target/portal --support support.toml --json
```

`versions.html` groups the installed editions by support status. The newest supported stable version without a pre-release suffix gets the `latest/index.html` redirect. Beta and nightly editions can appear under Supported. Missing or unsupported entries in the support list put the installed edition in Archive. Each archived page links to the latest stable documentation or to the version list when no stable release exists.

Run this command again when support changes. It updates existing notices and removes its previous redirect if no stable edition remains. A missing release folder or no stable edition produces findings and exit 1. Invalid input and I/O failures exit 2.

## Test the browser experience

`cargo test --locked -p fid-outreach --test docs_build --test docs_publish --test search_index` checks accessibility, index generation, release selection, archive reproducibility and ZIP contents. The archive test uses Python 3's standard library as an independent reader.

For the browser checks, install `playwright-core` in a local test directory and point `DOCS_CHROME` at a Chromium or Edge executable. The script serves the exact-name fixture on loopback, then browses the unpacked ZIP with networking disabled. It fails on a missing resource, an off-origin request or incorrect search results.

```sh
npm install --prefix target/docs-browser --no-save playwright-core
NODE_PATH="$PWD/target/docs-browser/node_modules" DOCS_CHROME="$(command -v chromium)" node crates/fid-outreach/tests/docs_browser.cjs target/debug/fid-outreach
```
