#!/bin/sh
# Installs the built `fid` with the commands of its install note and follows docs/cli/first-report.md with
# it: every command, compared with the answer that the page shows. Run it as a user who is not an
# administrator, after an administrator ran `fid-xtask page-run ... --settings` with the same folder.
#
#   packaging/macos/page.sh <package dir> <fid-xtask program> <page> <folder>
set -eu
[ $# -eq 4 ] || {
    echo "usage: page.sh <package dir> <fid-xtask program> <page> <folder>" >&2
    exit 2
}
work=$(mktemp -d)
tar -xzf "$1"/metrologymaven-fid-[0-9]*.tar.gz -C "$work"
block() { sed -n "/^\`\`\`$1\$/,/^\`\`\`\$/p" "$work"/*/docs/INSTALL.md | sed '/^```/d'; }
block sh >"$work/install"
block 'sh remove' >"$work/remove"
[ -s "$work/install" ] && [ -s "$work/remove" ]
(cd "$work"/metrologymaven-* && sh -eu "$work/install")
PATH="$HOME/.local/bin:$PATH"
export PATH
"$2" page-run --page "$3" --folder "$4"
sh -eu "$work/remove"
rm -r "$work"
echo "page.sh: passed"
