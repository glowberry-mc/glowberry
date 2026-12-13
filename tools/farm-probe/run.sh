#!/usr/bin/env bash
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
work="$(realpath -m "$1")"
mode=${2:-farm}
case "$mode" in
    farm|growth|trees) ;;
    *) echo "Usage: $0 <directory> [farm|growth|trees]" >&2; exit 2 ;;
esac
exec "$here/../run-java.sh" "$here/FarmProbe.java" "$work" "$work/$mode.txt" "$mode"
