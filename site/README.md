# Building the public site

The live website and Field Guide use `python site/build.py` from the repository root. The Rust builder provides a separate, reproducible preview of app pages and release information. It writes a local directory and never publishes it. The current checked-in inputs describe a project with no published release.

## Preview the release site

From this folder, where `rust-toolchain.toml` pins the compiler and the parent workspace pins dependencies, run the following command with a fresh output path.

```sh
cargo run --locked -p fid-outreach -- site build --site . --out public --revision $(git rev-parse HEAD) --revision-date $(git log -1 --format=%cs)
```

Open `public/index.html`. All pages use relative links, so the same directory can be served below a path prefix. For a local link check, run `cargo run --locked -p fid-outreach -- link-check --edition public`. The footer on each page links to the input digests, release tags, and source revisions recorded in `build-manifest.json`.

The build verifies `inputs.lock.toml` before rendering. It writes to a temporary sibling and refuses to replace existing output. A content failure exits 1. A usage, read or parse error exits 2. Always check the exit code before using the result.

## Write a page

A standalone source such as `pages/guide/start.md` becomes `guide/start.html`. Use TOML front matter between lines of three plus signs. The shared frame supplies the page heading and orders navigation by `order`, then by path. Set `nav = false` to omit an entry.

```md
+++
title = "Reading a report"
nav = "Reports"
order = 10
+++
Follow the link to the [release status](../status/index.html).
```

Markdown supports tables and fenced code. Use an HTML fragment with the same front matter for custom markup. External links need an HTTPS URL and `rel="external"`. Scripts, inline styles, absolute resource paths and third-party embeds are rejected. Put static files in `assets/`. Put additional template styles in `templates/*.css` and refer to semantic tokens, for example `var(--text-body)`. The staged flat `themes.light` and `themes.dark` values override the frame's defaults. The current palette and app list come from the public website revision recorded in the lock.

## Add verified inputs

- The home and app pages use `pages/home.md`, `pages/apps/<id>.md` and the locked `inputs/apps.toml`. Keep `current_release = "none"` until a release is available. An actual tag requires `inputs/<tag>/parity.json`, the app status report and the matching `parity.md` archive.
- Tag claims in Markdown with `<!-- cap: GOM.ALN.04 -->` or in HTML with `data-cap="GOM.ALN.04"`. The parity file must contain a `release` tag and a `rows` array. Each row pairs a `seed_id` string with a `live` boolean. Aggregate counts alone cannot substantiate a claim. Every tagged ID must have a live row in the selected release. From the site folder, run `cargo run --locked -p fid-outreach -- cap-check --parity inputs/<tag>/parity.json --src pages --json` with the actual tag.
- Import each release through `site import fetch` or vendor the reviewed manifest and reports under `inputs/<tag>/`. Pin each file in the lock. Downloads require HTTPS URLs on the exact hosts in `hosts.toml`, verification files and a complete artefact list. Each `parity.md` produces an archived status page with the reports and their provenance.
- Add `pages/roadmap.md` and lock an `inputs/INDEX.md` spec report with its source revision to enable the roadmap. Only dates backed by `milestones.toml` may appear in the introduction.
- Blog sources use `blog/YYYY-MM-DD-slug.md` with `title`, `summary`, `date` and `kind` in the front matter. Set `kind` to `news` or `release_notes`. Only release notes require a `release` tag matching a staged manifest. The feed uses `base_url` from `site.toml`.

See the [CLI test sites](../fixtures/outr/site/) for complete synthetic inputs and the [documentation edition guide](../docs/qa/editions.md) for offline search and ZIP downloads.
