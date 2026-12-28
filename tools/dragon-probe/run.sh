#!/usr/bin/env bash
# run.sh <directory> <set>: records one set of the dragon probe's modes, each in a
# directory of its own. JOBS (3) sets how many run at once.
set -euo pipefail
cd "$(dirname "$0")/../.."
directory="$(realpath -m "$1")"

# A line for each recording: its directory, then the mode and its arguments.
case "${2:?which set?}" in
    flight) modes='
        routes routes
        flight flight 30000 1
        parts parts 1 1500
        hover hover
        choices-10 choices 10 60 8
        choices-4 choices 4 100 8 40
        choices-0 choices 0 100 8 80
        turns-10 turns 10 30.5 66 0.5
        turns-0 turns 0 -20.5 66 35.5
        leave-10 leave 10
        leave-0 leave 0
        perch perch
        strafe strafe 60
        meet meet 3 9000 survival 10.5 66 0.5' ;;
    fight) modes="
        whole whole
        damage damage
        bite bite
        shove shove
        crystals crystals
        place place
        egg egg
        passages passages
        rest rest
        balls balls
        blows blows
$(for i in {0..9}; do echo "cancel$i cancel $i"; done)
$(for i in -1 -2 -3 60 130 250 520; do echo "halt$i halt $i"; done)" ;;
    *) echo "No such set: $2" >&2; exit 2 ;;
esac
record() {
    local name="$1"; shift
    rm -rf "${directory:?}/$name"
    tools/run-java.sh tools/dragon-probe/DragonProbe.java "$directory/$name" "$@" > "$directory/$name.log" 2>&1 ||
        { echo "$name failed, see $directory/$name.log" >&2; return 1; }
    rm -rf "$directory/$name/logs"
    # The replays carry on from the worlds that stopped halfway.
    [[ $name == halt* ]] || rm -rf "$directory/$name/worlds"
}
export -f record
export directory
mkdir -p "$directory"
sed '/^\s*$/d' <<< "$modes" | xargs -P "${JOBS:-3}" -I{} bash -euo pipefail -c 'record {}'
