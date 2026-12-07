#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "$1")"
exec "$here/../run-java.sh" "$here/FluidProbe.java" "$work" "$here/layouts.txt" "$work/vanilla.txt"
