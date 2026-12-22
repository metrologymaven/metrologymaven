#!/bin/sh
# Runs one install or removal command without a person at the computer (spec node
# PLAT.DEPLOY.SILENT.UNIX) and writes everything it says to a log.
#
#   fid-unattended.sh --log <file> [--unpack <archive>] -- <command> [<argument>...]
#
# With --unpack, the command runs in the folder that the .tar.gz holds, unpacked for as long as it takes.
# Exit code: the one of the command, 0 when it worked; 2 when this script could not start it. The log is
# written anew each time; its last line says the exit code. See docs/deploy/silent-install.md.
set -eu

fail() {
    echo "fid-unattended.sh: $1" >&2
    exit 2
}
absolute() {
    case "$1" in
    /*) printf '%s\n' "$1" ;;
    *) printf '%s/%s\n' "$PWD" "$1" ;;
    esac
}

log='' archive=''
while [ $# -gt 0 ]; do
    case "$1" in
    --log | --unpack)
        [ -n "${2:-}" ] || fail "$1 needs a file"
        if [ "$1" = --log ]; then log=$(absolute "$2"); else archive=$(absolute "$2"); fi
        shift 2
        ;;
    --)
        shift
        break
        ;;
    *) fail "unknown option $1" ;;
    esac
done
[ -n "$log" ] || fail "--log <file> is missing"
[ $# -gt 0 ] || fail "the command after -- is missing"
# Before anything is changed: without a log nobody would know what happened.
(: >"$log") 2>/dev/null || fail "cannot write the log $log"

work=''
trap '[ -z "$work" ] || rm -rf -- "$work"' EXIT
trap 'exit 1' HUP INT TERM
{
    echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) start"
    printf 'command:'
    printf ' %s' "$@"
    echo
} >>"$log"

code=0
if [ -n "$archive" ]; then
    echo "unpack: $archive" >>"$log"
    work=$(mktemp -d) || fail "no temporary folder"
    tar -xzf "$archive" -C "$work" >>"$log" 2>&1 || code=$?
    found=0 dir=''
    for entry in "$work"/*; do
        dir=$entry found=$((found + 1))
    done
    if [ "$code" -eq 0 ] && { [ "$found" -ne 1 ] || [ ! -d "$dir" ]; }; then
        echo "not an archive with one folder" >>"$log"
        code=1
    fi
    [ "$code" -ne 0 ] || cd "$dir"
fi
if [ "$code" -eq 0 ]; then
    "$@" >>"$log" 2>&1 || code=$?
fi
cd /
echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) exit code $code" >>"$log"
[ "$code" -eq 0 ] || echo "fid-unattended.sh: failed with exit code $code, see $log" >&2
exit "$code"
