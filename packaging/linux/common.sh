# Shared by install.sh and uninstall.sh, which the package build puts this into.
# shellcheck shell=sh
#
# An install changes files one by one and only those of the package; files of the user are never
# moved or copied. What it is about to do is kept in $work until it is done:
#   items       the paths it changes, one a line
#   put/<line>  the new file; nothing, for a file that only the installed version has
#   sum/<line>  what the new file is, as `what` says it
#   old/<line>  a copy of the installed one, or none/<line> if there was nothing
#   done        every path is as it should be
# So an install that failed or was killed can be undone, by the next install or by a removal. That
# there is no other one at work is what the lock is for: the system gives it back when its holder ends,
# however that happens.

[ -n "${HOME:-}" ] || fail "HOME is not set"
data="${XDG_DATA_HOME:-}"
# A relative XDG_DATA_HOME is invalid and is ignored.
case "$data" in
/*) ;;
*) data="$HOME/.local/share" ;;
esac
while [ "${data%/}" != "$data" ] && [ "$data" != / ]; do data=${data%/}; done
bin="$HOME/.local/bin"
app="$data/@APP_DIR@"
root="$app/@PACKAGE@"
receipt="$app/receipts/@PACKAGE@"
lock="$app/.lock-@PACKAGE@"
work="$app/.new-@PACKAGE@"

# Waits until no other install or removal of this package is at work.
take_lock() {
    for f in "$lock" "$work"; do
        [ ! -L "$f" ] || fail "$f is a link and none of ours; move it away first"
    done
    command -v flock >/dev/null || fail "the program flock is needed; it is part of util-linux"
    while :; do
        mkdir -p "$app"
        exec 9>"$lock"
        flock -w 60 9 || fail "another install or removal of @TITLE@ is still running"
        # A removal deletes the file at its end; then this one is no longer the one others see.
        [ "$(stat -L -c %d:%i /proc/self/fd/9)" != "$(stat -c %d:%i "$lock" 2>/dev/null)" ] || return 0
    done
}

# Removes a folder and its parents while they are empty, up to but not including the data root.
prune() {
    dir=$1
    while [ "$dir" != "$data" ] && [ "$dir" != "$HOME" ] && [ "$dir" != "$HOME/.local" ] && [ "$dir" != / ]; do
        rmdir -- "$dir" 2>/dev/null || return 0
        dir=$(dirname -- "$dir")
    done
}

# Gives the lock back, and leaves nothing where nothing is installed.
leave() {
    [ -e "$receipt/files" ] || {
        rm -f -- "$lock"
        prune "$receipt"
        prune "$app"
    }
}

# What is at a path: "link <target>", "file <rights> <digest>", "other" or "nothing".
what() {
    if [ -L "$1" ]; then
        printf 'link %s\n' "$(readlink -- "$1")"
    elif [ -f "$1" ]; then
        rights=$(stat -c %a -- "$1") || return 1
        digest=$(sha256sum <"$1") || return 1
        printf 'file %s %s\n' "$rights" "$digest"
    elif [ -e "$1" ]; then
        echo other
    else
        echo nothing
    fi
}

# Moves $1 to $2, so that there is always the old or the new file there. Within a file system this needs
# no room on the disk. From another one `mv` copies first; so it does that under the name in between,
# which is ours.
place() {
    mv -f -- "$1" "$2.@PACKAGE@-new" && mv -f -- "$2.@PACKAGE@-new" "$2"
}

# Whether a folder between the program folder and a path in it is a link, which leads elsewhere, or no
# folder at all.
moved() {
    case "$1" in
    "$root"/*) ;;
    *) return 1 ;;
    esac
    d=$(dirname -- "$1")
    while :; do
        [ ! -L "$d" ] || return 0
        [ ! -e "$d" ] || [ -d "$d" ] || return 0
        [ "$d" != "$root" ] || return 1
        d=$(dirname -- "$d")
    done
}

# Undoes an install that did not finish. What is not as the install left it belongs to the user by now
# and stays. Fails when a step does; then $work with the copies of the old files stays as well, and it
# can be called again. No step may be left unchecked: `set -e` does not work in here.
undo() {
    [ -d "$work" ] || return 0
    if [ ! -e "$work/done" ] && [ -f "$work/items" ]; then
        n=0
        while IFS= read -r to; do
            n=$((n + 1))
            ! moved "$to" || continue
            new="$to.@PACKAGE@-new"
            if [ -e "$work/old/$n" ] || [ -L "$work/old/$n" ]; then
                rm -f -- "$new" || return 1
                now=$(what "$to") || return 1
                old=$(what "$work/old/$n") || return 1
                # Nothing to do when it was not replaced yet.
                if [ "$now" != "$old" ] && { [ "$now" = nothing ] || is_ours "$now" "$n"; }; then
                    mkdir -p "$(dirname -- "$to")" && place "$work/old/$n" "$to" || return 1
                fi
            elif [ -e "$work/none/$n" ]; then
                rm -f -- "$new" || return 1
                now=$(what "$to") || return 1
                if is_ours "$now" "$n"; then
                    rm -f -- "$to" || return 1
                fi
                [ "$(dirname -- "$to")" = "$bin" ] || prune "$(dirname -- "$to")"
            elif [ -e "$new" ] || [ -L "$new" ]; then
                # An undo that was killed between the two steps of `place`.
                now=$(what "$to") || return 1
                if [ "$now" = nothing ] || is_ours "$now" "$n"; then
                    mv -f -- "$new" "$to" || return 1
                else
                    rm -f -- "$new" || return 1
                fi
            fi
        done <"$work/items" || return 1
    fi
    # The list first: without it a folder that was only half deleted means nothing.
    rm -f -- "$work/items" && rm -rf -- "$work"
}
# is_ours <what is there> <line>: whether it is the file that the install put there.
is_ours() {
    [ -f "$work/sum/$2" ] || return 1
    put=$(cat "$work/sum/$2") || return 1
    [ "$1" = "$put" ]
}
cannot_undo() {
    echo "an install that did not finish could not be undone. The files it replaced are kept in $work/old;" \
        "see that the folders can be written and run this again"
}
