#!/bin/sh
# The first ten minutes of a person who does not know us, on a new computer of one distribution (a container
# without a network): unpack, install, find the program in a new terminal, follow docs/cli/first-report.md to
# the report, compare a scan (packaging/scan), update to the next version, go on in the same projects, remove the program. The project and the
# settings have to be there at every point, byte for byte once the program is gone.
#
# The other tests look at one of these steps each and tell the shell where the program is. This one does what
# docs/deploy/install.md says and nothing more.
#
#   packaging/linux/first-ten.sh <image> <package dir> <next package dir> <fid-xtask program>
set -eu

fail() {
    echo "first-ten.sh: $1" >&2
    exit 1
}
say() { echo "== $(($(date +%s) - start)) s: $1"; }

if [ "${1:-}" = person ]; then
    # What Ada types, in the terminal that she has open since before the installation.
    start=$3 page=/docs/cli/first-report.md folder="$HOME/Meßraum 测量 1"
    # A terminal window opened later: a new shell that still has the environment of the session.
    window() { env -i HOME="$HOME" USER=ada LOGNAME=ada TERM=dumb PATH="$PATH" bash -ic "$1" 2>/dev/null; }
    # After logging out and in again.
    session() { env -i HOME="$HOME" USER=ada LOGNAME=ada TERM=dumb PATH=/usr/local/bin:/usr/bin:/bin bash -lc "$1"; }
    unpack() { mkdir -p "$HOME/Downloads/$1" && tar -xzf "/$1"/metrologymaven-fid-[0-9]*.tar.gz -C "$HOME/Downloads/$1"; }
    # The files of the project, without what every opening writes anew.
    files() { (cd "$folder" && find . -type f ! -name 'lock' ! -name '*-shm' ! -name '*-wal' -exec sha256sum {} + | sort -k2); }
    case "$2" in
    install)
        unpack old
        (cd "$HOME"/Downloads/old/*/ && ./install.sh) >"$HOME/said" </dev/null
        cat "$HOME/said"
        say 'installed'
        if window 'command -v fid' >/dev/null; then
            echo "a new terminal knows fid at once"
        else
            echo "a new terminal does not know fid before the next login"
        fi
        # The line of the installer has to help in this very terminal.
        line=$(sed -n 's/^For this terminal: //p' "$HOME/said")
        [ -n "$line" ] || fail 'the installer does not say what to type now'
        eval "$line"
        fid --version | tee "$HOME/version"
        session 'command -v fid' >/dev/null || fail 'fid is not known after the next login'
        # Those that the administrator will allow have to be there.
        mkdir -p "$folder/projects" "$folder/incoming"
        say 'fid runs'
        ;;
    report)
        session "/fid-xtask page-run --page '$page' --folder '$folder'"
        [ -s "$folder/projects/block.pdf" ] || fail 'no report'
        say 'first report'
        cp /scan/*.3mf "$folder/incoming"
        session "/fid-xtask page-run --page /scan/page.md --folder '$folder'"
        say 'a scan with labels and a report'
        ;;
    update)
        # What is in the projects. A newer version may say more about it.
        elements() { sed 's/.*"elements":\(.*\),"next":.*/\1/'; }
        # shellcheck disable=SC2016 # for the other shell
        ask='for p in block scan; do
            export FID_PROJECT=root:projects/$p; fid project list-elements --json && fid journal verify-chain --json || exit 1
        done'
        session "$ask" | elements >"$HOME/before"
        unpack new
        (cd "$HOME"/Downloads/new/*/ && ./install.sh) </dev/null
        session "$ask" | elements >"$HOME/after"
        # Not every distribution has cmp.
        [ -s "$HOME/before" ] || fail 'the project did not answer'
        [ "$(cat "$HOME/before")" = "$(cat "$HOME/after")" ] || fail 'the project is another one after the update'
        # What was done with the old program: read it, report it again, undo the last step and redo it.
        again() {
            report=$(session "FID_PROJECT=root:projects/$1 fid report apply-template --template $2 --title Again --json" |
                sed -n 's/.*"report_id":"\([^"]*\)".*/\1/p')
            [ -n "$report" ] || fail "no second report of $1"
            session "FID_PROJECT=root:projects/$1 fid report export-csv --root root:projects --base again-$1 --resolved $report"
            grep -qF "$3" "$folder/projects/again-$1"*.csv || fail "$3 of the old program is not in the new report of $1"
            session "export FID_PROJECT=root:projects/$1; fid journal undo && fid journal redo"
        }
        again block tmpl:char-table 60.14
        again scan tmpl:deviation-summary 0.2500
        # Each result of a scan command, computed again: the labels are not in the report.
        readable() {
            session "FID_PROJECT=root:projects/$1 fid project list-elements --check-scan-results true --json" >"$HOME/scans"
            grep -q '"cannot_be_read":0' "$HOME/scans" || { cat "$HOME/scans"; fail "scan results of $1 cannot be read"; }
        }
        readable scan
        # Projects that were kept from older versions, made in the same way.
        for kept in /scan/older/*.tar.gz; do
            tar -xzf "$kept" -C "$folder/projects"
            kept=${kept##*/}
            readable "${kept%.tar.gz}"
            again "${kept%.tar.gz}" tmpl:deviation-summary 0.2500
            echo "reads the older project ${kept%.tar.gz}"
        done
        session 'FID_PROJECT=root:projects/block fid project create-part --label "After the update"'
        session 'FID_PROJECT=root:projects/block fid journal verify-chain --json' | grep -q '"ok":true'
        old=$(cat "$HOME/version") new=$(session 'fid --version')
        [ "$old" != "$new" ] || fail "still $new after the update"
        say "updated from $old to $new, and the projects go on"
        ;;
    remove)
        files >"$HOME/files"
        [ "$(wc -l <"$HOME/files")" -gt 3 ] || fail 'where is the project?'
        # What the installer said at the end.
        remove=$(sed -n 's/^Remove it with: //p' "$HOME/said")
        "$remove"
        ! session 'command -v fid' >/dev/null || fail 'fid is still there'
        [ "$(files)" = "$(cat "$HOME/files")" ] || fail 'the removal touched the project'
        [ -s /etc/fiducial/settings.json ] || fail 'the settings are gone'
        say 'removed; the project and the settings are there'
        ;;
    esac
    exit 0
fi

[ $# -eq 4 ] || {
    echo "usage: first-ten.sh <image> <package dir> <next package dir> <fid-xtask program>" >&2
    exit 2
}
old=$(cd "$2" && pwd) new=$(cd "$3" && pwd) here=$(cd "$(dirname "$0")" && pwd) xtask=$(realpath "$4")
start=$(date +%s)
computer=$(docker run --rm -d --network none -v "$old:/old:ro" -v "$new:/new:ro" -v "$here/first-ten.sh:/first-ten.sh:ro" \
    -v "$here/../../docs:/docs:ro" -v "$here/../scan:/scan:ro" -v "$xtask:/fid-xtask:ro" "$1" sleep 3600)
trap 'docker rm -f "$computer" >/dev/null' EXIT
# With the umask of a terminal; that of `docker exec` can let everybody write, and then `fid` rightly refuses the
# settings.
admin() { docker exec "$computer" sh -c 'umask 022 && exec "$@"' sh "$@"; }
ada() {
    docker exec --user ada -e HOME=/home/ada -e USER=ada -w /home/ada "$computer" \
        sh -c 'umask 022 && exec sh /first-ten.sh person "$1" "$2"' sh "$1" "$start"
}
admin useradd --create-home --shell /bin/bash ada
ada install
# An administrator allows two folders of hers, and with that no others: `fid` alone would take one in her documents
# (page.sh), and the settings of the computer have to outlive the program.
folder="/home/ada/Meßraum 测量 1"
# shellcheck disable=SC2016 # for the shell in the container
admin sh -c 'mkdir -p /etc/fiducial && printf "%s\n" "$1" >/etc/fiducial/settings.json' sh \
    '{"format":"fid-settings/1","values":{"bus.fs_roots":[{"id":"projects","kind":"export","path":"'"$folder"'/projects"},{"id":"incoming","kind":"import","path":"'"$folder"'/incoming"}]}}'
say 'an administrator allowed the folders'
ada report
ada update
ada remove
echo "first-ten.sh: passed on $1"
