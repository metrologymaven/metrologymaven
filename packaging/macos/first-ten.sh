#!/bin/sh
# The first ten minutes of a person who does not know us, on a Mac: install with the commands of the note in
# the package, find the program in a new terminal, follow docs/cli/first-report.md to the report, compare a scan
# (packaging/scan), update to the next version, go on in the same projects, remove the program. The project and the settings have to be there at
# every point. The other tests look at one of these steps each; this one does what the pages say.
#
# At the end it says what macOS does with a package that came from a browser. That is no check: nothing is
# signed yet, and what macOS does then is what a person meets.
#
# Run it as a user who is not an administrator, after an administrator allowed `projects` and `incoming` in the same
# folder and nothing else (`bus.fs_roots`).
#
# Not on your own computer: it installs and removes fid and writes ~/.zprofile of the user who runs it. It refuses
# unless MM_THROW_AWAY=yes says that nobody needs this machine afterwards.
#
#   packaging/macos/first-ten.sh <package dir> <next package dir> <fid-xtask program> <page> <folder>
set -eu
[ $# -eq 5 ] || {
    echo "usage: first-ten.sh <package dir> <next package dir> <fid-xtask program> <page> <folder>" >&2
    exit 2
}
[ "${MM_THROW_AWAY:-}" = yes ] || {
    echo "first-ten.sh: only on a machine that is thrown away afterwards; then set MM_THROW_AWAY=yes" >&2
    exit 2
}
# Nothing of this needs a network, so there is none.
if [ -z "${MM_OFFLINE:-}" ]; then
    MM_OFFLINE=1
    export MM_OFFLINE
    exec sandbox-exec -p '(version 1)(allow default)(deny network*)' "$0" "$@"
fi
old=$1 new=$2 xtask=$3 page=$4 folder=$5 start=$(date +%s)
fail() {
    echo "first-ten.sh: $1" >&2
    exit 1
}
say() { echo "== $(($(date +%s) - start)) s: $1"; }
# A new terminal window of a Mac: zsh as a login shell, with nothing of this script.
window() { env -i HOME="$HOME" USER="$(id -un)" TERM=dumb /bin/zsh -lic "$1"; }
unpack() {
    mkdir -p "$HOME/Downloads/$2"
    tar -xzf "$1"/metrologymaven-fid-[0-9]*.tar.gz -C "$HOME/Downloads/$2"
}
# The commands of the note with this heading, in the unpacked folder, as they stand there.
note() {
    (
        cd "$HOME/Downloads/$1"/metrologymaven-*
        sed -n "/^\`\`\`$2\$/,/^\`\`\`\$/p" docs/INSTALL.md | sed '/^```/d' >"$HOME/typed"
        [ -s "$HOME/typed" ] || fail "the note has no commands: $2"
        sh -eu "$HOME/typed"
    )
}
files() { (cd "$folder" && find . -type f ! -name lock ! -name '*-shm' ! -name '*-wal' -exec shasum -a 256 {} + | sort -k2); }

# Those that the administrator has allowed have to be there.
mkdir -p "$folder/projects" "$folder/incoming"
unpack "$old" old
note old sh
say 'installed'
! window 'command -v fid' >/dev/null || fail 'a new terminal knew fid before the note told it; then the note says too much'
# People have lines there, and the last one need not end with a new line.
# shellcheck disable=SC2016 # for the other shell
printf '%s' 'eval "$(echo export MM_BEFORE=1)"' >"$HOME/.zprofile"
note old 'sh path'
note old 'sh path'
# shellcheck disable=SC2016
window '[ "$MM_BEFORE" = 1 ]' || fail 'the line that was there before is damaged'
# What the person adds later stays too.
echo 'export MM_AFTER=1' >>"$HOME/.zprofile"
[ "$(grep -c '\.local/bin' "$HOME/.zprofile")" -eq 1 ] || fail 'the line is there twice'
before=$(window 'fid --version')
say "a new terminal knows it: $before"

window "'$xtask' page-run --page '$page' --folder '$folder'"
[ -s "$folder/projects/block.pdf" ] || fail 'no report'
say 'first report'
scan=$(cd "$(dirname "$0")/../scan" && pwd)
cp "$scan"/*.3mf "$folder/incoming"
window "'$xtask' page-run --page '$scan/page.md' --folder '$folder'"
say 'a scan with labels and a report'

# What is in the projects. A newer version may say more about it.
elements() { sed 's/.*"elements":\(.*\),"next":.*/\1/'; }
# shellcheck disable=SC2016 # for the other shell
ask='for p in block scan; do
    export FID_PROJECT=root:projects/$p; fid project list-elements --json && fid journal verify-chain --json || exit 1
done'
window "$ask" | elements >"$HOME/before"
[ -s "$HOME/before" ] || fail 'the projects did not answer'
unpack "$new" new
note new sh
window "$ask" | elements >"$HOME/after"
cmp "$HOME/before" "$HOME/after" || fail 'the project is another one after the update'
# What was done with the old program: read it, report it again, undo the last step and redo it.
again() {
    report=$(window "export FID_PROJECT=root:projects/$1; fid report apply-template --template $2 --title Again --json" |
        sed -n 's/.*"report_id":"\([^"]*\)".*/\1/p')
    [ -n "$report" ] || fail "no second report of $1"
    window "export FID_PROJECT=root:projects/$1; fid report export-csv --root root:projects --base again-$1 --resolved $report"
    grep -qF "$3" "$folder/projects/again-$1"*.csv || fail "$3 of the old program is not in the new report of $1"
    window "export FID_PROJECT=root:projects/$1; fid journal undo && fid journal redo"
}
again block tmpl:char-table 60.14
again scan tmpl:deviation-summary 0.2500
# Each result of a scan command, computed again: the labels are not in the report.
readable() {
    window "export FID_PROJECT=root:projects/$1; fid project list-elements --check-scan-results true --json" >"$HOME/scans"
    grep -q '"cannot_be_read":0' "$HOME/scans" || { cat "$HOME/scans"; fail "scan results of $1 cannot be read"; }
}
readable scan
# Projects that were kept from older versions, made in the same way.
for kept in "$scan"/older/*.tar.gz; do
    tar -xzf "$kept" -C "$folder/projects"
    kept=${kept##*/}
    readable "${kept%.tar.gz}"
    again "${kept%.tar.gz}" tmpl:deviation-summary 0.2500
    echo "reads the older project ${kept%.tar.gz}"
done
window 'export FID_PROJECT=root:projects/block; fid project create-part --label "After the update" && fid journal verify-chain'
after=$(window 'fid --version')
[ "$before" != "$after" ] || fail "still $after after the update"
say "updated from $before to $after, and the projects go on"

files >"$HOME/files"
[ "$(wc -l <"$HOME/files")" -gt 3 ] || fail 'where is the project?'
note new 'sh remove'
# shellcheck disable=SC2016
[ "$(cat "$HOME/.zprofile")" = 'eval "$(echo export MM_BEFORE=1)"
export MM_AFTER=1' ] || fail 'the removal did not take exactly its own line out of .zprofile'
! window 'command -v fid' >/dev/null || fail 'fid is still there'
files | cmp - "$HOME/files" || fail 'the removal touched the project'
[ -s '/Library/Application Support/fiducial/settings.json' ] || fail 'the settings are gone'
say 'removed; the project and the settings are there'

echo '-- a package from a browser (no check)'
spctl --status 2>&1 || true
mkdir -p "$HOME/browser/by-tar"
cp "$old"/metrologymaven-fid-[0-9]*.tar.gz "$HOME/browser/fid.tar.gz"
mark="0081;$(printf '%x' "$(date +%s)");Safari;"
xattr -w com.apple.quarantine "$mark" "$HOME/browser/fid.tar.gz"
tar -xzf "$HOME/browser/fid.tar.gz" -C "$HOME/browser/by-tar"
program=$(ls "$HOME"/browser/by-tar/*/bin/fid)
try() {
    code=0
    "$program" --version >"$HOME/said" 2>&1 &
    child=$!
    n=0
    while kill -0 "$child" 2>/dev/null && [ $n -lt 30 ]; do
        n=$((n + 1))
        sleep 1
    done
    if kill -0 "$child" 2>/dev/null; then
        kill -9 "$child"
        echo "  still waiting after 30 s"
    fi
    wait "$child" || code=$?
    echo "  exit code $code: $(cat "$HOME/said")"
}
echo "unpacked with tar in a terminal; its marks: $(xattr "$program" | tr '\n' ' ')"
try
# What the Finder does when somebody double-clicks the package: the mark goes on every file.
xattr -r -w com.apple.quarantine "$mark" "$HOME/browser/by-tar"
echo "unpacked by a double click; its marks: $(xattr "$program" | tr '\n' ' ')"
spctl --assess --type execute -vv "$program" 2>&1 | sed 's/^/  spctl: /' || true
try
rm -r "$HOME/browser" "$HOME/Downloads/old" "$HOME/Downloads/new"
echo "first-ten.sh: passed"
