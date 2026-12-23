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
        exec /fid-xtask page-run --page "$page" --folder "$folder" --settings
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
# The settings of the computer, from the administrator to the user.
etc=$(docker volume create)
trap 'docker volume rm "$etc" >/dev/null' EXIT
run() {
    user=$1 mode=$2 image=$3
    docker run --rm --network none --user "$user" -e HOME=/home/ada --tmpfs /home/ada:uid=1234,exec \
        -v "$etc:/etc/fiducial:$mode" -v "$dist:/dist:ro" -v "$here/page.sh:/page.sh:ro" \
        -v "$here/../../docs:/docs:ro" -v "$xtask:/fid-xtask:ro" "$image" sh /page.sh inside
}
run 0:0 rw "$1"
run 1234:1234 ro "$1"
echo "page.sh: passed on $1"
