# generated, do not edit
# manifest sha256:ab5b02bfd9ccc91fc95a6d58e93ebf920d4b1f2f19ac26a20d26b64b67b3381c
# generator fid-surface-gen 1
# Completion of `fid` for bash. Load it with: source fid.bash

_fid_quantity() {
    local re='^([+-]?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?)' num u
    [[ $cur =~ $re ]] || return 0
    num=${BASH_REMATCH[1]}
    for u in "$@"; do
        if [[ $num$u == "$cur"* ]]; then COMPREPLY+=("$num$u"); fi
    done
}

_fid_files() {
    compopt -o filenames 2>/dev/null
    local IFS=$'\n'
    COMPREPLY=($(compgen -f -- "$cur"))
}

_fid() {
    local cur=${COMP_WORDS[COMP_CWORD]} prev=
    COMPREPLY=()
    if (( COMP_CWORD > 0 )); then prev=${COMP_WORDS[COMP_CWORD-1]}; fi
    # bash splits `--flag=value` and `root:path` at `=` and `:` (COMP_WORDBREAKS).
    local eq=
    if [[ $prev == "=" ]] && (( COMP_CWORD > 3 )); then prev=${COMP_WORDS[COMP_CWORD-2]}; eq=1; fi
    if [[ $prev == ":" ]]; then return 0; fi
    if (( COMP_CWORD == 1 )); then
        COMPREPLY=($(compgen -W '--help --version align ctrl egress help mcp motion plugin probe program project rpt sim trust' -- "$cur"))
        return 0
    fi
    if (( COMP_CWORD == 2 )); then
        case ${COMP_WORDS[1]} in
            align) COMPREPLY=($(compgen -W 'adopt-alignment run-bestfit set-datum' -- "$cur")) ;;
            egress) COMPREPLY=($(compgen -W 'send' -- "$cur")) ;;
            motion) COMPREPLY=($(compgen -W 'move-axis' -- "$cur")) ;;
            plugin) COMPREPLY=($(compgen -W 'install-pack' -- "$cur")) ;;
            probe) COMPREPLY=($(compgen -W 'read-temperature' -- "$cur")) ;;
            program) COMPREPLY=($(compgen -W 'save-draft' -- "$cur")) ;;
            project) COMPREPLY=($(compgen -W 'list-features' -- "$cur")) ;;
            rpt) COMPREPLY=($(compgen -W 'release-report' -- "$cur")) ;;
            sim) COMPREPLY=($(compgen -W 'run-program' -- "$cur")) ;;
            trust) COMPREPLY=($(compgen -W 'sign-record' -- "$cur")) ;;
        esac
        return 0
    fi
    case "${COMP_WORDS[1]} ${COMP_WORDS[2]} $prev" in
        'align adopt-alignment --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'align adopt-alignment --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'align adopt-alignment --project') _fid_files; return 0 ;;
        'align run-bestfit --major') COMPREPLY=($(compgen -W '1 2' -- "$cur")); return 0 ;;
        'align run-bestfit --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'align run-bestfit --tolerance') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'align run-bestfit --project') _fid_files; return 0 ;;
        'align set-datum --angle') _fid_quantity arcmin arcsec deg gon rad; return 0 ;;
        'align set-datum --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'align set-datum --mode') COMPREPLY=($(compgen -W 'fast exact' -- "$cur")); return 0 ;;
        'align set-datum --offset') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'align set-datum --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'align set-datum --project'|'align set-datum --source') _fid_files; return 0 ;;
        'align set-datum --frame'|'align set-datum --note') return 0 ;;
        'egress send --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'egress send --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'egress send --tolerance') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'egress send --project') _fid_files; return 0 ;;
        'motion move-axis --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'motion move-axis --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'motion move-axis --tolerance') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'motion move-axis --project') _fid_files; return 0 ;;
        'plugin install-pack --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'plugin install-pack --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'plugin install-pack --tolerance') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'plugin install-pack --project') _fid_files; return 0 ;;
        'probe read-temperature --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'probe read-temperature --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'probe read-temperature --tolerance') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'probe read-temperature --project') _fid_files; return 0 ;;
        'program save-draft --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'program save-draft --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'program save-draft --tolerance') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'program save-draft --project') _fid_files; return 0 ;;
        'project list-features --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'project list-features --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'project list-features --tolerance') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'project list-features --project') _fid_files; return 0 ;;
        'rpt release-report --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'rpt release-report --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'rpt release-report --tolerance') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'rpt release-report --project') _fid_files; return 0 ;;
        'sim run-program --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'sim run-program --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'sim run-program --tolerance') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'sim run-program --project') _fid_files; return 0 ;;
        'trust sign-record --major') COMPREPLY=($(compgen -W '1' -- "$cur")); return 0 ;;
        'trust sign-record --params') COMPREPLY=($(compgen -W '-' -- "$cur")); return 0 ;;
        'trust sign-record --tolerance') _fid_quantity cm ft in m mm nm thou um; return 0 ;;
        'trust sign-record --project') _fid_files; return 0 ;;
    esac
    if [[ -n $eq ]]; then return 0; fi
    case "${COMP_WORDS[1]} ${COMP_WORDS[2]}" in
        'align adopt-alignment') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --version' -- "$cur")) ;;
        'align run-bestfit') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --tolerance --version' -- "$cur")) ;;
        'align set-datum') COMPREPLY=($(compgen -W '--angle --app --confirm-human --damaged --dry-run --frame --help --json --major --mode --note --offset --params --project --show-ids --si --source --version' -- "$cur")) ;;
        'egress send') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --tolerance --version' -- "$cur")) ;;
        'motion move-axis') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --tolerance --version' -- "$cur")) ;;
        'plugin install-pack') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --tolerance --version' -- "$cur")) ;;
        'probe read-temperature') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --tolerance --version' -- "$cur")) ;;
        'program save-draft') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --tolerance --version' -- "$cur")) ;;
        'project list-features') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --tolerance --version' -- "$cur")) ;;
        'rpt release-report') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --tolerance --version' -- "$cur")) ;;
        'sim run-program') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --tolerance --version' -- "$cur")) ;;
        'trust sign-record') COMPREPLY=($(compgen -W '--app --confirm-human --damaged --dry-run --help --json --major --params --project --show-ids --si --tolerance --version' -- "$cur")) ;;
    esac
    return 0
}

complete -F _fid fid
