#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "$1")"
shift
exec "$here/../run-java.sh" "$here/MobProbe.java" "$work" "$@"
