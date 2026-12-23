#!/bin/sh
# Makes an image that has the libraries an app package asks for, and not the app, and prints its name. The
# tests without a network need it: the package manager could not fetch them there.
#
#   packaging/linux/with-libraries.sh <image> <package dir> <app>
#
# DOCKER_ARGS: more arguments for `docker run`, for a computer behind a proxy.
set -eu
[ $# -eq 3 ] || {
    echo "usage: with-libraries.sh <image> <package dir> <app>" >&2
    exit 2
}
dist=$(cd "$2" && pwd)
name=metrologymaven-with-libraries:$(printf '%s' "$1" | sed 's/@.*//' | tr -c 'a-z0-9.\n' -)
# The packages themselves say what they need. Removing the app leaves its libraries.
# shellcheck disable=SC2016 # for the shell inside
script='set -e
if command -v apt-get >/dev/null; then
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends /dist/metrologymaven-"$1"-[0-9]*.deb
    dpkg -r "metrologymaven-$1"
else
    echo "%_pkgverify_level digest" >/etc/rpm/macros.unsigned
    dnf install -y -q --setopt=install_weak_deps=False --nogpgcheck /dist/metrologymaven-"$1"-[0-9]*.rpm
    rpm -e "metrologymaven-$1"
    rm /etc/rpm/macros.unsigned
fi'
# shellcheck disable=SC2086 # DOCKER_ARGS is a list
made=$(docker create ${DOCKER_ARGS:-} -v "$dist:/dist:ro" "$1" sh -c "$script" sh "$3")
trap 'docker rm -f "$made" >/dev/null' EXIT
docker start -a "$made" >&2
docker commit -c 'CMD ["sh"]' "$made" "$name" >/dev/null
echo "$name"
