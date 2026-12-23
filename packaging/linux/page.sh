#!/bin/sh
# Installs the built `fid` as a user would and follows docs/cli/first-report.md with it, in a container of
# one distribution without a network: every command, compared with the answer that the page shows.
#
#   packaging/linux/page.sh <image> <package dir> <fid-xtask program>
set -eu

if [ "${1:-}" = inside ]; then
    mkdir "$HOME/unpacked"
    tar -xzf /dist/metrologymaven-fid-[0-9]*.tar.gz -C "$HOME/unpacked"
    sh "$HOME"/unpacked/*/install.sh </dev/null
    PATH="$HOME/.local/bin:$PATH"
    export PATH
    # The folder that `fid` has from the start.
    /fid-xtask page-run --page /docs/cli/first-report.md --folder "$HOME/Documents/Metrology Maven"
    exit 0
fi

[ $# -eq 3 ] || {
    echo "usage: page.sh <image> <package dir> <fid-xtask program>" >&2
    exit 2
}
dist=$(cd "$2" && pwd) here=$(cd "$(dirname "$0")" && pwd) xtask=$(realpath "$3")
docker run --rm --network none --user 1234:1234 -e HOME=/home/ada --tmpfs /home/ada:uid=1234,exec \
    -v "$dist:/dist:ro" -v "$here/page.sh:/page.sh:ro" \
    -v "$here/../../docs:/docs:ro" -v "$xtask:/fid-xtask:ro" "$1" sh /page.sh inside
echo "page.sh: passed on $1"
