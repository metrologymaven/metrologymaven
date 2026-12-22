# Build, verify and deploy metrologymaven.io from this machine (needs `npx wrangler@4 login` once).
# CI (.github/workflows/site.yml) deploys every push to main; use this only when CI cannot.
# It builds the Field Guide WASM kernel the way CI does (home and checkout paths remapped out of the
# binary), and deploys only if the Field Guide tests pass with the WASM required, so a local binary
# that leaks a path or differs from the verified presets is never published.
$ErrorActionPreference = "Stop"
if ($env:SITE_DRAFTS) { throw "SITE_DRAFTS is set: drafts are never deployed. Clear it and run again." }
$root = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $root
$oldFlags = $env:CARGO_ENCODED_RUSTFLAGS
# The same pinned channel as CI (kernel-build/rust-toolchain.toml), so a local binary is built like CI's.
$channel = (Select-String -Path (Join-Path $root "kernel-build/rust-toolchain.toml") -Pattern '^channel = "([0-9.]+)"').Matches[0].Groups[1].Value
if (-not $channel) { throw "no pinned channel in kernel-build/rust-toolchain.toml" }
$oldRequire = $env:FID_GUIDE_REQUIRE_WASM
$oldOutreach = $env:FID_OUTREACH
$oldDecoder = $env:DAV1D
try {
    cargo "+$channel" build --locked -q -p fid-guide-wasm
    if ($LASTEXITCODE -ne 0) { throw "native fid-guide-wasm build failed" }
    # The last matching prefix wins, so the checkout maps to /src and the rest of the home folder to /~.
    # CARGO_ENCODED_RUSTFLAGS separates flags with 0x1F, so paths with spaces stay whole, and it takes
    # precedence over RUSTFLAGS. With --target it applies to the wasm32 artefacts only.
    $env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$HOME=/~" + [char]0x1f + "--remap-path-prefix=$root=/src"
    cargo "+$channel" build --locked --release --target wasm32-wasip1 -p fid-guide-wasm
    if ($LASTEXITCODE -ne 0) { throw "wasm32-wasip1 fid-guide-wasm build failed" }
    $env:CARGO_ENCODED_RUSTFLAGS = $oldFlags
    # The build compares every video of tools/video-encode with its frames, with these two programs. If
    # there is such a video and dav1d is not installed, it stops.
    cargo "+$channel" build --locked -q -p fid-outreach --bin fid-outreach
    if ($LASTEXITCODE -ne 0) { throw "fid-outreach build failed" }
    $env:FID_OUTREACH = (Get-Item (Join-Path $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }) "debug/fid-outreach*") | Where-Object { $_.Extension -in "", ".exe" } | Select-Object -First 1).FullName
    $env:DAV1D = (Get-Command dav1d -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source
    $decoder = @()
    if ($env:DAV1D) { $decoder = @("--decoder", $env:DAV1D) }
    python site/build.py
    if ($LASTEXITCODE -ne 0) { throw "site build failed" }
    # The checks of CI on every published video.
    python -m unittest discover -s tools/tests -p "test_site_videos.py"
    if ($LASTEXITCODE -ne 0) { throw "video tests failed: not deploying" }
    foreach ($page in Get-ChildItem -Path "site/dist/videos/*/index.html" -ErrorAction SilentlyContinue) {
        $package = "content/videos/$($page.Directory.Name)"
        $author = (Select-String -Path "$package/video.md" -Pattern '^author: (.+)$').Matches[0].Groups[1].Value
        & $env:FID_OUTREACH video-package --package $package --roster content/videos/roster.txt --author $author @decoder
        if ($LASTEXITCODE -ne 0) { throw "$package is not complete: not deploying" }
    }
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
    $env:CARGO_ENCODED_RUSTFLAGS = $oldFlags
    $env:FID_GUIDE_REQUIRE_WASM = $oldRequire
    $env:FID_OUTREACH = $oldOutreach
    $env:DAV1D = $oldDecoder
    Pop-Location
}
