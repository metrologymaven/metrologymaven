#!/usr/bin/env bash
# Builds this checkout once more as the next patch version, and its packages for this system, so that an
# upgrade between two versions of the real programs can be tried. Cargo.toml and Cargo.lock are as
# before when it ends. Without the app, which takes long to build.
#
#   packaging/next-version.sh <folder for the packages>
set -euo pipefail
[ $# -eq 1 ] || {
    echo "usage: next-version.sh <folder for the packages>" >&2
    exit 2
}
out=$1
work=$(mktemp -d)
cp Cargo.toml Cargo.lock "$work"
trap 'cp "$work/Cargo.toml" "$work/Cargo.lock" . && rm -r "$work"' EXIT

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
next=${version%.*}.$((${version##*.} + 1))
# The packaging tool of the present version; `cargo xtask` would build it again.
cargo build -q -p fid-xtask
cp target/debug/fid-xtask* "$work"
sed "s/^version = \"$version\"/version = \"$next\"/" "$work/Cargo.toml" >Cargo.toml
cargo update --workspace --offline
case "$(uname -s)" in
Linux) os=linux ;;
Darwin) os=mac ;;
*) os=win ;;
esac
# As in .github/workflows/packages.yml.
[ "$os" != win ] || export RUSTFLAGS="-C target-feature=+crt-static"
cargo build --release --locked -p fid-compose -p fid-verify
unset RUSTFLAGS
packaging/cli-plan.sh "$next" "$(TZ=UTC git log -1 --format=%cd --date=format-local:%Y-%m-%dT%H:%M:%SZ)" fid fid-verify >"$work/plan.json"
"$work/fid-xtask" rel "pkg-$os" --plan "$work/plan.json" --bin target/release --out "$out"
