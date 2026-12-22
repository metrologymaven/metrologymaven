#!/bin/sh
# Prints a package plan for the two command-line programs, `fid` and `fid-verify`, on the Tier 1
# platforms: what the `packages` workflow builds until `cargo xtask rel pkg-plan`
# (ECO.REL.PKG.PLAN) and an app list are on this branch.
#
#   packaging/cli-plan.sh <version> <commit time, YYYY-MM-DDThh:mm:ssZ>
set -eu
[ $# -eq 2 ] || {
    echo "usage: cli-plan.sh <version> <commit time>" >&2
    exit 2
}
sep=''
printf '{"version":"%s","commit_time":"%s","artefacts":[' "$1" "$2"
while read -r os arch target ext; do
    for p in fid:cli fid-verify:verify; do
        name=${p%:*}
        printf '%s{"package":"%s","kind":"%s","os":"%s","arch":"%s","tier":"tier1","target":"%s","contents":["%s"],"file_name":"metrologymaven-%s-%s-%s-%s.%s"}' \
            "$sep" "$name" "${p#*:}" "$os" "$arch" "$target" "$name" "$name" "$1" "$os" "$arch" "$ext"
        sep=,
    done
done <<EOF
macos aarch64 aarch64-apple-darwin tar.gz
ubuntu x86_64 x86_64-unknown-linux-gnu tar.gz
windows x86_64 x86_64-pc-windows-msvc msi
EOF
echo ']}'
