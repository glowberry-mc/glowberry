#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "$1")"
exec "$here/../run-java.sh" "$here/GravityProbe.java" "$work" "$work/vanilla.txt"
