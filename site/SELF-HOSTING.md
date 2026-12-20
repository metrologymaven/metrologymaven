# Hosting a static mirror

From the root of a checkout, run the same site build as CI.

```sh
python site/build.py
```

Publish the contents of `site/dist/` at any path, including a path such as `/mirror/site/`. Any static file server works if it serves `index.html` for directory requests. Keep the trailing slash on directory URLs. The site needs no server-side code, rewrite rule, database or third-party service.

The Field Guide includes static examples. To include its live calculator, use the Rust channel in `kernel-build/rust-toolchain.toml`, install its `wasm32-wasip1` target and run the Field Guide build step in `.github/workflows/site.yml` before running the Python command. Preserve the same binary when comparing two mirrors. Serve `.wasm` as `application/wasm`.

Check the generated files before publishing. The checker sends requests directly to an in-process file server. It needs neither Node.js nor a running web server.

```sh
cargo run --locked -p fid-outreach -- site serve-check --root site/dist --prefix /
cargo run --locked -p fid-outreach -- site serve-check --root site/dist --prefix /mirror/site/
```

## Checking a mirror

Fetch `build-manifest.json` from both deployments. Compare `site_revision`, `revision_date` and the sorted file names and SHA-256 digests. For example, run `diff -u project/build-manifest.json mirror/build-manifest.json` on local copies. Compute the digest of each mirrored file's bytes with `sha256sum` and compare against its entry. The manifest excludes itself. A different checkout, a missing WASM module or different WASM build inputs can change the results.

## Auditing the build

The build reads both colour themes from [style-tokens.json](style-tokens.json). The accessibility check verifies the resulting stylesheet against the same tokens.

```sh
cargo run --locked -p fid-outreach -- qa a11y --root site/dist --tokens site/style-tokens.json --config site/a11y-suppressions.json --out a11y.json
```

The optional `qa crawl` and `qa run` commands use Node.js on `PATH` and the browser build pinned in [qa-browser.toml](qa-browser.toml). The browser communicates over private pipes. The local file server answers requests for a loopback origin through DevTools without opening a listening port. Point `FID_QA_BROWSER` at that executable if it is outside its usual installation directory. Each run has its own temporary profile. Requests to the configured public origin use local files. The crawler blocks and reports other origins.

```sh
cargo run --locked -p fid-outreach -- qa crawl --root site/dist --public-origin https://metrologymaven.io --out crawl.json
cargo run --locked -p fid-outreach -- qa run --config site/site-qa.toml --out qa-report.json
```

The second command also checks accessibility, wording and transfer budgets. Paths in the configuration are relative to the configuration file. A failed gate returns 1. A gate that could not run returns 2.

## Optional headers

A content security policy can limit loads to the same origin. For the live calculator, permit WebAssembly compilation on the Field Guide pages. Test the policy on the mirror before applying it.

```text
Content-Security-Policy: default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'
X-Content-Type-Options: nosniff
Referrer-Policy: no-referrer
```
