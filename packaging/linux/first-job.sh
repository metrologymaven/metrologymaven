#!/bin/sh
# The first inspection job with an installed `fid`, as a user types it: create a project, enter four
# points, fit a plane, read it back, start a report, and check the journal. Needs an approved folder
# (docs/deploy/install.md) and no network.
#
#   packaging/linux/first-job.sh <fid> <project handle, such as root:projects/first>
set -eu
[ $# -eq 2 ] || {
    echo "usage: first-job.sh <fid> <project handle>" >&2
    exit 2
}
fid=$1
FID_PROJECT=$2
export FID_PROJECT

# Runs one command and keeps its envelope in $out.
run() {
    code=0
    out=$("$fid" "$@" --json) || code=$?
    if [ "$code" -ne 0 ]; then
        echo "first-job.sh: fid $1 $2: exit code $code: $out" >&2
        exit 1
    fi
    echo "fid $1 $2: ok"
}
# The first text field of that name in $out.
field() {
    value=$(printf '%s\n' "$out" | sed -n "s/.*\"result\":{.*\"$1\":\"\([^\"]*\)\".*/\1/p")
    [ -n "$value" ] || {
        echo "first-job.sh: no \"$1\" in $out" >&2
        exit 1
    }
    printf '%s\n' "$value"
}
has() {
    case "$out" in
    *"$1"*) ;;
    *)
        echo "first-job.sh: expected $1 in $out" >&2
        exit 1
        ;;
    esac
}

run project create-project --target "$FID_PROJECT" --label "First job"
project=$(field project)
run project create-part --label Block
part=$(field part)
run project create-revision --part "$part" --label A
revision=$(field revision)
run project create-plan --revision "$revision"
plan=$(field plan)
run project create-run --plan "$plan" --revision "$revision"
job=$(field run)
run project add-stage --run "$job" --label 1
# The corners of a 10 mm square at a height of 3 mm.
run geo create-point-set --name Corners --unit mm --coordinates "0 0 3
10 0 3
0 10 3
10 10 3"
points=$(field element)
run fit ls-plane --element "$points" --name Top
plane=$(field element)
# In metres: through (0.005, 0.005, 0.003), and the four points lie in it.
has '"p":[0.005,0.005,0.003]'
has '"n":4'
has '"rms":0,'
run project show-value --id "$plane"
has '"type":"feature.plane"'
has '"state":"current"'
out=$(printf '{"project":"%s","title":"First job"}\n' "$project" | "$fid" report create-report --params - --json) || {
    echo "first-job.sh: fid report create-report: $out" >&2
    exit 1
}
echo "fid report create-report: ok"
report=$(field report_id)
run report show-report --report "$report"
has 'First job'
run journal verify-chain
has '"ok":true'
echo "first-job.sh: passed"
