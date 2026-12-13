#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "$1")"
exec "$here/../run-java.sh" "$here/FarmProbe.java" "$work" "$work/farm.txt"
