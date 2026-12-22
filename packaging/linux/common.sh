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

# What is at a path: "link <target>", "file <digest>", "other" or "nothing".
what() {
    if [ -L "$1" ]; then
        printf 'link %s\n' "$(readlink -- "$1")"
    elif [ -f "$1" ]; then
        printf 'file %s\n' "$(sha256sum <"$1")"
    elif [ -e "$1" ]; then
        echo other
    else
        echo nothing
    fi
}

# Copies $1 to $2 in one step: there is always the old or the new file. The name in between is ours.
place() {
    rm -f -- "$2.@PACKAGE@-new"
    cp -Pp -- "$1" "$2.@PACKAGE@-new"
    mv -f -- "$2.@PACKAGE@-new" "$2"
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
# and stays.
undo() {
    [ -d "$work" ] || return 0
    if [ ! -e "$work/done" ] && [ -f "$work/items" ]; then
        n=0
        while IFS= read -r to; do
            n=$((n + 1))
            if [ -e "$work/old/$n" ] || [ -L "$work/old/$n" ] || [ -e "$work/none/$n" ]; then
                ! moved "$to" || continue
                rm -f -- "$to.@PACKAGE@-new"
                now=$(what "$to")
                [ "$now" = nothing ] || { [ -f "$work/sum/$n" ] && [ "$now" = "$(cat "$work/sum/$n")" ]; } || continue
                if [ -e "$work/none/$n" ]; then
                    rm -f -- "$to"
                    [ "$(dirname -- "$to")" = "$bin" ] || prune "$(dirname -- "$to")"
                else
                    mkdir -p "$(dirname -- "$to")"
                    place "$work/old/$n" "$to"
                fi
            fi
        done <"$work/items"
    fi
    # The list first: without it a folder that was only half deleted means nothing.
    rm -f -- "$work/items"
    rm -rf -- "$work"
}
