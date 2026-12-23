# generated, do not edit
# manifest sha256:ab5b02bfd9ccc91fc95a6d58e93ebf920d4b1f2f19ac26a20d26b64b67b3381c
# generator fid-surface-gen 1
# Completion of `fid` for fish. Load it with: source fid.fish

function __fid_at
    set -l t (commandline -opc)
    test (count $t) -eq $argv[1]; or return 1
    test (count $argv) -lt 2; or test "$t[2]" = "$argv[2]"
end

function __fid_cmd
    set -l t (commandline -opc)
    test (count $t) -ge 3; and test "$t[2] $t[3]" = "$argv[1]"
end

function __fid_quantity
    set -l num (string match -r -- '^[+-]?[0-9]+(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?' (commandline -ct)); or return 0
    for u in $argv
        echo $num$u
    end
end

complete -c fid -f
complete -c fid -n '__fid_at 1' -a '--help --version align ctrl egress help mcp motion plugin probe program project rpt sim trust'
complete -c fid -n '__fid_at 2 align' -a 'adopt-alignment run-bestfit set-datum'
complete -c fid -n '__fid_at 2 egress' -a 'send'
complete -c fid -n '__fid_at 2 motion' -a 'move-axis'
complete -c fid -n '__fid_at 2 plugin' -a 'install-pack'
complete -c fid -n '__fid_at 2 probe' -a 'read-temperature'
complete -c fid -n '__fid_at 2 program' -a 'save-draft'
complete -c fid -n '__fid_at 2 project' -a 'list-features'
complete -c fid -n '__fid_at 2 rpt' -a 'release-report'
complete -c fid -n '__fid_at 2 sim' -a 'run-program'
complete -c fid -n '__fid_at 2 trust' -a 'sign-record'
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l app
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l confirm-human
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l damaged
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l dry-run
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l help
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l json
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l project -r -F
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l show-ids
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l si
complete -c fid -n '__fid_cmd "align adopt-alignment"' -l version
complete -c fid -n '__fid_cmd "align run-bestfit"' -l app
complete -c fid -n '__fid_cmd "align run-bestfit"' -l confirm-human
complete -c fid -n '__fid_cmd "align run-bestfit"' -l damaged
complete -c fid -n '__fid_cmd "align run-bestfit"' -l dry-run
complete -c fid -n '__fid_cmd "align run-bestfit"' -l help
complete -c fid -n '__fid_cmd "align run-bestfit"' -l json
complete -c fid -n '__fid_cmd "align run-bestfit"' -l major -x -a '1 2'
complete -c fid -n '__fid_cmd "align run-bestfit"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "align run-bestfit"' -l project -r -F
complete -c fid -n '__fid_cmd "align run-bestfit"' -l show-ids
complete -c fid -n '__fid_cmd "align run-bestfit"' -l si
complete -c fid -n '__fid_cmd "align run-bestfit"' -l tolerance -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "align run-bestfit"' -l version
complete -c fid -n '__fid_cmd "align set-datum"' -l angle -x -a '(__fid_quantity arcmin arcsec deg gon rad)'
complete -c fid -n '__fid_cmd "align set-datum"' -l app
complete -c fid -n '__fid_cmd "align set-datum"' -l confirm-human
complete -c fid -n '__fid_cmd "align set-datum"' -l damaged
complete -c fid -n '__fid_cmd "align set-datum"' -l dry-run
complete -c fid -n '__fid_cmd "align set-datum"' -l frame -x
complete -c fid -n '__fid_cmd "align set-datum"' -l help
complete -c fid -n '__fid_cmd "align set-datum"' -l json
complete -c fid -n '__fid_cmd "align set-datum"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "align set-datum"' -l mode -x -a 'fast exact'
complete -c fid -n '__fid_cmd "align set-datum"' -l note -x
complete -c fid -n '__fid_cmd "align set-datum"' -l offset -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "align set-datum"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "align set-datum"' -l project -r -F
complete -c fid -n '__fid_cmd "align set-datum"' -l show-ids
complete -c fid -n '__fid_cmd "align set-datum"' -l si
complete -c fid -n '__fid_cmd "align set-datum"' -l source -r -F
complete -c fid -n '__fid_cmd "align set-datum"' -l version
complete -c fid -n '__fid_cmd "egress send"' -l app
complete -c fid -n '__fid_cmd "egress send"' -l confirm-human
complete -c fid -n '__fid_cmd "egress send"' -l damaged
complete -c fid -n '__fid_cmd "egress send"' -l dry-run
complete -c fid -n '__fid_cmd "egress send"' -l help
complete -c fid -n '__fid_cmd "egress send"' -l json
complete -c fid -n '__fid_cmd "egress send"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "egress send"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "egress send"' -l project -r -F
complete -c fid -n '__fid_cmd "egress send"' -l show-ids
complete -c fid -n '__fid_cmd "egress send"' -l si
complete -c fid -n '__fid_cmd "egress send"' -l tolerance -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "egress send"' -l version
complete -c fid -n '__fid_cmd "motion move-axis"' -l app
complete -c fid -n '__fid_cmd "motion move-axis"' -l confirm-human
complete -c fid -n '__fid_cmd "motion move-axis"' -l damaged
complete -c fid -n '__fid_cmd "motion move-axis"' -l dry-run
complete -c fid -n '__fid_cmd "motion move-axis"' -l help
complete -c fid -n '__fid_cmd "motion move-axis"' -l json
complete -c fid -n '__fid_cmd "motion move-axis"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "motion move-axis"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "motion move-axis"' -l project -r -F
complete -c fid -n '__fid_cmd "motion move-axis"' -l show-ids
complete -c fid -n '__fid_cmd "motion move-axis"' -l si
complete -c fid -n '__fid_cmd "motion move-axis"' -l tolerance -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "motion move-axis"' -l version
complete -c fid -n '__fid_cmd "plugin install-pack"' -l app
complete -c fid -n '__fid_cmd "plugin install-pack"' -l confirm-human
complete -c fid -n '__fid_cmd "plugin install-pack"' -l damaged
complete -c fid -n '__fid_cmd "plugin install-pack"' -l dry-run
complete -c fid -n '__fid_cmd "plugin install-pack"' -l help
complete -c fid -n '__fid_cmd "plugin install-pack"' -l json
complete -c fid -n '__fid_cmd "plugin install-pack"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "plugin install-pack"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "plugin install-pack"' -l project -r -F
complete -c fid -n '__fid_cmd "plugin install-pack"' -l show-ids
complete -c fid -n '__fid_cmd "plugin install-pack"' -l si
complete -c fid -n '__fid_cmd "plugin install-pack"' -l tolerance -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "plugin install-pack"' -l version
complete -c fid -n '__fid_cmd "probe read-temperature"' -l app
complete -c fid -n '__fid_cmd "probe read-temperature"' -l confirm-human
complete -c fid -n '__fid_cmd "probe read-temperature"' -l damaged
complete -c fid -n '__fid_cmd "probe read-temperature"' -l dry-run
complete -c fid -n '__fid_cmd "probe read-temperature"' -l help
complete -c fid -n '__fid_cmd "probe read-temperature"' -l json
complete -c fid -n '__fid_cmd "probe read-temperature"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "probe read-temperature"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "probe read-temperature"' -l project -r -F
complete -c fid -n '__fid_cmd "probe read-temperature"' -l show-ids
complete -c fid -n '__fid_cmd "probe read-temperature"' -l si
complete -c fid -n '__fid_cmd "probe read-temperature"' -l tolerance -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "probe read-temperature"' -l version
complete -c fid -n '__fid_cmd "program save-draft"' -l app
complete -c fid -n '__fid_cmd "program save-draft"' -l confirm-human
complete -c fid -n '__fid_cmd "program save-draft"' -l damaged
complete -c fid -n '__fid_cmd "program save-draft"' -l dry-run
complete -c fid -n '__fid_cmd "program save-draft"' -l help
complete -c fid -n '__fid_cmd "program save-draft"' -l json
complete -c fid -n '__fid_cmd "program save-draft"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "program save-draft"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "program save-draft"' -l project -r -F
complete -c fid -n '__fid_cmd "program save-draft"' -l show-ids
complete -c fid -n '__fid_cmd "program save-draft"' -l si
complete -c fid -n '__fid_cmd "program save-draft"' -l tolerance -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "program save-draft"' -l version
complete -c fid -n '__fid_cmd "project list-features"' -l app
complete -c fid -n '__fid_cmd "project list-features"' -l confirm-human
complete -c fid -n '__fid_cmd "project list-features"' -l damaged
complete -c fid -n '__fid_cmd "project list-features"' -l dry-run
complete -c fid -n '__fid_cmd "project list-features"' -l help
complete -c fid -n '__fid_cmd "project list-features"' -l json
complete -c fid -n '__fid_cmd "project list-features"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "project list-features"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "project list-features"' -l project -r -F
complete -c fid -n '__fid_cmd "project list-features"' -l show-ids
complete -c fid -n '__fid_cmd "project list-features"' -l si
complete -c fid -n '__fid_cmd "project list-features"' -l tolerance -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "project list-features"' -l version
complete -c fid -n '__fid_cmd "rpt release-report"' -l app
complete -c fid -n '__fid_cmd "rpt release-report"' -l confirm-human
complete -c fid -n '__fid_cmd "rpt release-report"' -l damaged
complete -c fid -n '__fid_cmd "rpt release-report"' -l dry-run
complete -c fid -n '__fid_cmd "rpt release-report"' -l help
complete -c fid -n '__fid_cmd "rpt release-report"' -l json
complete -c fid -n '__fid_cmd "rpt release-report"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "rpt release-report"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "rpt release-report"' -l project -r -F
complete -c fid -n '__fid_cmd "rpt release-report"' -l show-ids
complete -c fid -n '__fid_cmd "rpt release-report"' -l si
complete -c fid -n '__fid_cmd "rpt release-report"' -l tolerance -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "rpt release-report"' -l version
complete -c fid -n '__fid_cmd "sim run-program"' -l app
complete -c fid -n '__fid_cmd "sim run-program"' -l confirm-human
complete -c fid -n '__fid_cmd "sim run-program"' -l damaged
complete -c fid -n '__fid_cmd "sim run-program"' -l dry-run
complete -c fid -n '__fid_cmd "sim run-program"' -l help
complete -c fid -n '__fid_cmd "sim run-program"' -l json
complete -c fid -n '__fid_cmd "sim run-program"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "sim run-program"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "sim run-program"' -l project -r -F
complete -c fid -n '__fid_cmd "sim run-program"' -l show-ids
complete -c fid -n '__fid_cmd "sim run-program"' -l si
complete -c fid -n '__fid_cmd "sim run-program"' -l tolerance -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "sim run-program"' -l version
complete -c fid -n '__fid_cmd "trust sign-record"' -l app
complete -c fid -n '__fid_cmd "trust sign-record"' -l confirm-human
complete -c fid -n '__fid_cmd "trust sign-record"' -l damaged
complete -c fid -n '__fid_cmd "trust sign-record"' -l dry-run
complete -c fid -n '__fid_cmd "trust sign-record"' -l help
complete -c fid -n '__fid_cmd "trust sign-record"' -l json
complete -c fid -n '__fid_cmd "trust sign-record"' -l major -x -a '1'
complete -c fid -n '__fid_cmd "trust sign-record"' -l params -x -a '-'
complete -c fid -n '__fid_cmd "trust sign-record"' -l project -r -F
complete -c fid -n '__fid_cmd "trust sign-record"' -l show-ids
complete -c fid -n '__fid_cmd "trust sign-record"' -l si
complete -c fid -n '__fid_cmd "trust sign-record"' -l tolerance -x -a '(__fid_quantity cm ft in m mm nm thou um)'
complete -c fid -n '__fid_cmd "trust sign-record"' -l version
