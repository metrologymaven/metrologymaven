#!/bin/sh
# Upgrades on a disk that is too small, in a container without a network (spec node
# ECO.REL.PKG.LINUX). Whatever room there is, afterwards either the old or the new version is installed,
# whole, and once there is room the next upgrade works.
#
#   packaging/linux/full-disk.sh <image> <package dir with metrologymaven-report-*.tar.gz>
set -eu

fail() {
    echo "full-disk.sh: $1" >&2
    exit 1
}

if [ "${1:-}" = inside ]; then
    # /home/tester is a small file system; the archives are elsewhere.
    mkdir /tmp/a
    tar -xzf "$(ls /dist/metrologymaven-report-[0-9]*.tar.gz)" -C /tmp/a
    mv /tmp/a/* /tmp/old
    # Two versions with a program of 1 MiB and a second file that is larger than it.
    printf 'bin/report\ndocs/VERIFY.md\n' >/tmp/old/FILES
    cp -R /tmp/old /tmp/new
    for v in old new; do
        { printf '#!/bin/sh\necho %s\nexit\n' "$v" && head -c 1048576 /dev/urandom; } >/tmp/$v/payload/bin/report
        chmod 755 "/tmp/$v/payload/bin/report"
        head -c 1500000 /dev/urandom >"/tmp/$v/payload/docs/VERIFY.md"
    done
    cd "$HOME"
    state() { find .local -name '.lock-*' -o ! -type d -print | sort | while IFS= read -r f; do
        if [ -L "$f" ]; then readlink "$f"; else sha256sum "$f"; fi
    done; }
    # Leaves so many KiB free.
    fill() {
        rm -f filler
        free=$(df -k --output=avail . | tail -n 1)
        [ "$free" -le "$1" ] || head -c $(((free - $1) * 1024)) /dev/zero >filler
    }
    /tmp/new/install.sh >/dev/null
    new=$(state)
    /tmp/old/install.sh >/dev/null
    old=$(state)
    [ "$old" != "$new" ]

    kept=0 done=0 room=0
    while [ "$room" -le 6000 ]; do
        fill "$room"
        code=0
        /tmp/new/install.sh >/dev/null 2>/tmp/err || code=$?
        now=$(state)
        if [ "$code" -eq 0 ]; then
            [ "$now" = "$new" ] || fail "$room KiB free: it says installed, but the new version is not whole"
            done=$((done + 1))
        else
            [ "$now" = "$old" ] || fail "$room KiB free: neither version is whole; it said: $(cat /tmp/err)"
            kept=$((kept + 1))
        fi
        rm -f filler
        /tmp/old/install.sh >/dev/null
        [ "$(state)" = "$old" ] || fail "$room KiB free: the next install did not work"
        room=$((room + 150))
    done
    if [ "$kept" -le 3 ] || [ "$done" -le 3 ]; then fail "only $kept kept and $done done"; fi

    # Killed after each file that was put in place, and then the disk is full.
    mkdir /tmp/tools
    cat >/tmp/tools/mv <<'END'
#!/bin/sh
c=$(($(cat /tmp/count) + 1))
echo $c >/tmp/count
/usr/bin/mv "$@"
[ $c -ne "$N" ] || kill -9 $PPID
END
    chmod +x /tmp/tools/mv
    killed=0
    while :; do
        echo 0 >/tmp/count
        N=$((killed + 1)) PATH=/tmp/tools:$PATH /tmp/new/install.sh >/dev/null 2>&1 && break
        killed=$((killed + 1))
        fill 0
        # What the killed install had prepared goes first, which may make room enough.
        /tmp/new/install.sh >/dev/null 2>/tmp/err || true
        now=$(state)
        [ "$now" = "$old" ] || [ "$now" = "$new" ] ||
            fail "killed at step $killed, then a full disk: neither version is whole; it said: $(cat /tmp/err)"
        rm -f filler
        /tmp/old/install.sh >/dev/null
        [ "$(state)" = "$old" ] || fail "killed at step $killed: the next install did not work"
    done
    [ "$killed" -gt 5 ] || fail "only $killed steps"
    echo "full-disk.sh: $kept upgrades without enough room kept the old version, $done went through; $killed were killed before the disk was full"
    exit 0
fi

[ $# -eq 2 ] || {
    echo "usage: full-disk.sh <image> <package dir>" >&2
    exit 2
}
dist=$(cd "$2" && pwd) here=$(cd "$(dirname "$0")" && pwd)
docker run --rm --network none --user 1234:1234 --tmpfs /home/tester:uid=1234,exec,size=16m -e HOME=/home/tester \
    -v "$dist:/dist:ro" -v "$here/full-disk.sh:/full-disk.sh:ro" "$1" sh /full-disk.sh inside
