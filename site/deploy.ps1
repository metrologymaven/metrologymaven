# Build, verify and deploy metrologymaven.io from this machine (needs `npx wrangler@4 login` once).
# CI (.github/workflows/site.yml) deploys every push to main; use this only when CI cannot.
# It builds the Field Guide WASM kernel the way CI does (home and checkout paths remapped out of the
# binary), and deploys only if the Field Guide tests pass with the WASM required, so a local binary
# that leaks a path or differs from the verified presets is never published.
$ErrorActionPreference = "Stop"
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $root
$oldFlags = $env:CARGO_TARGET_WASM32_WASIP1_RUSTFLAGS
$oldRequire = $env:FID_GUIDE_REQUIRE_WASM
try {
    cargo build --locked -q -p fid-guide-wasm
    if ($LASTEXITCODE -ne 0) { throw "native fid-guide-wasm build failed" }
    # The last matching prefix wins, so the checkout maps to /src and the rest of the home folder to /~.
    $env:CARGO_TARGET_WASM32_WASIP1_RUSTFLAGS = "--remap-path-prefix=$HOME=/~ --remap-path-prefix=$root=/src"
    cargo build --locked --release --target wasm32-wasip1 -p fid-guide-wasm
    if ($LASTEXITCODE -ne 0) { throw "wasm32-wasip1 fid-guide-wasm build failed" }
    python site/build.py
    if ($LASTEXITCODE -ne 0) { throw "site build failed" }
    $env:FID_GUIDE_REQUIRE_WASM = "1"
    python -m unittest discover -s tools/tests -p "test_guide.py"
    if ($LASTEXITCODE -ne 0) { throw "Field Guide tests failed: not deploying" }
    Push-Location (Join-Path $root "site")
    try {
        npx --yes wrangler@4 deploy
        if ($LASTEXITCODE -ne 0) { throw "wrangler deploy failed" }
    } finally {
        Pop-Location
    }
} finally {
    $env:CARGO_TARGET_WASM32_WASIP1_RUSTFLAGS = $oldFlags
    $env:FID_GUIDE_REQUIRE_WASM = $oldRequire
    Pop-Location
}
