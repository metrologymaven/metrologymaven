#!/bin/sh
# Prints a package plan for the two command-line programs, `fid` and `fid-verify`, and the app `inspect`,
# whose program is `fid-desktop`, on the Tier 1 platforms: what the `packages` workflow builds until `cargo xtask rel pkg-plan`
# (ECO.REL.PKG.PLAN) and an app list are on this branch.
#
# With package names, only these.
#
#   packaging/cli-plan.sh <version> <commit time, YYYY-MM-DDThh:mm:ssZ> [<package>...]
set -eu
[ $# -ge 2 ] || {
    echo "usage: cli-plan.sh <version> <commit time> [<package>...]" >&2
    exit 2
}
version=$1 time=$2
shift 2
wanted=" ${*:-fid fid-verify inspect} "
sep=''
printf '{"version":"%s","commit_time":"%s","artefacts":[' "$version" "$time"
while read -r os arch target ext; do
    for p in fid:cli:fid fid-verify:verify:fid-verify inspect:app:fid-desktop; do
        name=${p%%:*} program=${p##*:} kind=${p#*:}
        kind=${kind%:*} file=$ext
        case "$wanted" in *" $name "*) ;; *) continue ;; esac
        [ "$os $kind" != "macos app" ] || file=dmg
        printf '%s{"package":"%s","kind":"%s","os":"%s","arch":"%s","tier":"tier1","target":"%s","contents":["%s"],"file_name":"metrologymaven-%s-%s-%s-%s.%s"}' \
            "$sep" "$name" "$kind" "$os" "$arch" "$target" "$program" "$name" "$version" "$os" "$arch" "$file"
        sep=,
    done
done <<EOF
macos aarch64 aarch64-apple-darwin tar.gz
ubuntu x86_64 x86_64-unknown-linux-gnu tar.gz
windows x86_64 x86_64-pc-windows-msvc msi
EOF
echo ']}'
