#!/bin/sh
set -eu

limit=2500
words=$(wc -w < "${1:-AGENTS.md}")
if [ "$words" -gt "$limit" ]; then
    echo "AGENTS.md has $words words (limit $limit). Rewrite existing rules or move area guidance to docs/internals/ and probe instructions to the probe README." >&2
    exit 1
fi
