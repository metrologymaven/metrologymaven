#!/bin/sh
# Installs the built `fid` as a user would and follows docs/cli/first-report.md with it, in a container of
# one distribution without a network: every command, compared with the answer that the page shows.
#
#   packaging/linux/page.sh <image> <package dir> <fid-xtask program>
set -eu

if [ "${1:-}" = inside ]; then
    folder=/home/ada/metrology page=/docs/cli/first-report.md
    if [ "$(id -u)" -eq 0 ]; then
        # The one step of an administrator.
        /fid-xtask page-run --page "$page" --folder "$folder" --settings
        exec setpriv --reuid 1234 --regid 1234 --clear-groups env HOME=/home/ada sh /page.sh inside
    fi
    mkdir "$HOME/unpacked"
    tar -xzf /dist/metrologymaven-fid-[0-9]*.tar.gz -C "$HOME/unpacked"
    sh "$HOME"/unpacked/*/install.sh </dev/null
    PATH="$HOME/.local/bin:$PATH"
    export PATH
    /fid-xtask page-run --page "$page" --folder "$folder"
    exit 0
fi

[ $# -eq 3 ] || {
    echo "usage: page.sh <image> <package dir> <fid-xtask program>" >&2
    exit 2
}
dist=$(cd "$2" && pwd) here=$(cd "$(dirname "$0")" && pwd) xtask=$(realpath "$3")
docker run --rm --network none --tmpfs /home/ada:uid=1234,exec -v "$dist:/dist:ro" -v "$here/page.sh:/page.sh:ro" \
    -v "$here/../../docs:/docs:ro" -v "$xtask:/fid-xtask:ro" "$1" sh /page.sh inside
echo "page.sh: passed on $1"
