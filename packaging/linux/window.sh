#!/bin/sh
# Installs an app package on a system that has nothing else, starts its window on a virtual screen, waits for
# the first picture and removes the package again (spec node ECO.REL.PKG.LINUX): the .deb or .rpm with the
# package manager, which has to fetch what the app needs, and then the .tar.gz as an ordinary user.
#
#   packaging/linux/window.sh <image> <package dir> <package> <program>
#
# The screen is in a container of its own, so that nothing it needs hides what the package does not ask for.
# DOCKER_ARGS: more arguments for `docker run`, for a computer behind a proxy.
set -eu

starts=5
if [ "${1:-}" = inside ]; then
    step=$2 package=$3 program=$4
    file() { ls /dist/metrologymaven-"$package"-[0-9]*"$1"; }
    if command -v apt-get >/dev/null; then deb=yes; else deb=; fi
    # Starts the window some times and says how long the first picture took.
    pictures() {
        # A program that has no start screen says itself that it needs a project; from the menu it opens nothing.
        # Then only installing and removing is tried, and the result says so.
        if "$1" --help 2>&1 | grep -qF "usage: $program <root:"; then
            echo "::warning title=window not on this base yet::$program asks for a project and has no start screen"
            [ -e /tmp/window ] || echo untried >/tmp/window
            return 0
        fi
        n=0
        while [ $n -lt $starts ]; do
            n=$((n + 1))
            said=$(timeout 60 "$1" --exit-after-first-frame)
            case "$said" in
            "first frame after "[0-9]*" ms") echo "$1: $said" ;;
            *)
                echo "window.sh: $1 says: $said" >&2
                exit 1
                ;;
            esac
        done
    }
    case "$step" in
    result) if [ -e /tmp/window ]; then echo "installed and removed; its window was not tried"; else echo "passed"; fi ;;
    install)
        if [ "$deb" ]; then
            apt-get update -qq
            apt-get install -y -qq --no-install-recommends "$(file .deb)" >/dev/null
        else
            echo '%_pkgverify_level digest' >/etc/rpm/macros.unsigned
            dnf install -y -q --setopt=install_weak_deps=False --nogpgcheck "$(file .rpm)" >/dev/null
        fi
        ;;
    start) pictures "/usr/bin/$program" ;;
    remove)
        if [ "$deb" ]; then dpkg -r "metrologymaven-$package"; else rpm -e "metrologymaven-$package"; fi
        [ ! -e "/usr/bin/$program" ] && [ ! -e /opt/metrologymaven ]
        ;;
    user)
        mkdir -p "$HOME/unpacked"
        tar -xzf "$(file .tar.gz)" -C "$HOME/unpacked"
        sh "$HOME"/unpacked/*/install.sh
        entry=$(ls "$HOME"/.local/share/applications/*.desktop)
        icon=$(sed -n 's/^Icon=//p' "$entry")
        [ -s "$HOME/.local/share/icons/hicolor/256x256/apps/$icon.png" ]
        # As the desktop starts it.
        pictures "$(sed -n 's/^Exec="\(.*\)"\( %f\)\{0,1\}$/\1/p' "$entry")"
        sh "$HOME"/unpacked/*/uninstall.sh
        [ ! -e "$entry" ] && [ ! -e "$HOME/.local/bin/$program" ]
        ;;
    esac
    exit 0
fi

[ $# -eq 4 ] || {
    echo "usage: window.sh <image> <package dir> <package> <program>" >&2
    exit 2
}
image=$1 dist=$(cd "$2" && pwd) here=$(cd "$(dirname "$0")" && pwd)
shift 2
sockets=$(docker volume create)
screen='' app=''
cleanup() {
    for c in $screen $app; do docker rm -f "$c" >/dev/null; done
    docker volume rm "$sockets" >/dev/null
}
trap cleanup EXIT
# shellcheck disable=SC2086 # DOCKER_ARGS is a list
start() { docker run -d ${DOCKER_ARGS:-} -v "$sockets:/tmp/.X11-unix" "$@"; }
screen=$(start ubuntu:24.04 sh -c 'apt-get update -qq && apt-get install -y -qq --no-install-recommends xvfb >/dev/null &&
    exec Xvfb :99 -screen 0 1600x1000x24 -ac -nolisten tcp')
app=$(start -e DISPLAY=:99 -v "$dist:/dist:ro" -v "$here/window.sh:/window.sh:ro" "$image" sleep 1800)
tries=0
until docker exec "$app" test -S /tmp/.X11-unix/X99; do
    tries=$((tries + 1))
    [ $tries -lt 120 ] || {
        docker logs "$screen" >&2
        echo "window.sh: there is no screen" >&2
        exit 1
    }
    sleep 1
done
docker exec "$app" sh /window.sh inside install "$@"
# From here on without a network.
if [ -z "${DOCKER_ARGS:-}" ]; then docker network disconnect bridge "$app"; fi
docker exec "$app" sh /window.sh inside start "$@"
docker exec "$app" sh /window.sh inside remove "$@"
docker exec "$app" install -d -o 1234 -g 1234 /home/tester
docker exec -u 1234:1234 -e HOME=/home/tester "$app" sh /window.sh inside user "$@"
echo "window.sh: $1 $(docker exec "$app" sh /window.sh inside result "$@") on $image"
