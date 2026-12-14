#!/usr/bin/env bash
# Usage: run.sh <output directory> [nether|end] [all|random|noise|simplex|temperature|fluids|columns|density|volumes|chunks|wide|carving
#        |columns-scan <seed> <shape> <x> <z> <width> <depth>
#        |chunk <seed> <x> <z>|point <seed> <function> <x> <y> <z>]
set -euo pipefail
here="$(dirname "$0")"
out="$(realpath -m "$1")"
shift
exec "$here/../run-java.sh" "$here/Harness.java" "$out" "$out" "$@"
