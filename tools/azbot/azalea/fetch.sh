#!/usr/bin/env bash
set -euo pipefail

patch_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
data_dir="$patch_dir/../../../data"
checkout="$data_dir/azalea"
revision=b596da0f7e2d37ace08cbc6e4001adfe6f5b7f27
upstream=https://github.com/azalea-rs/azalea.git
patches=("$patch_dir"/*.patch)

if [[ -e "$checkout" ]]; then
    if [[ -e "$checkout/.git" ]] &&
        [[ "$(git -C "$checkout" rev-parse HEAD)" == "$revision" ]] &&
        git -C "$checkout" apply --reverse --check --index "${patches[@]}" 2>/dev/null; then
        exit 0
    fi
    printf 'Move %s aside before fetching the pinned Azalea checkout again.\n' "$checkout" >&2
    exit 1
fi

mkdir -p "$data_dir"
staging="$(mktemp -d "$data_dir/azalea-fetch.XXXXXX")"
trap 'rm -rf "$staging"' EXIT
git -C "$staging" init --quiet
git -C "$staging" remote add origin "$upstream"
git -C "$staging" fetch --quiet --depth 1 origin "$revision"
git -C "$staging" switch --quiet --detach FETCH_HEAD
git -C "$staging" apply --index "${patches[@]}"
mv -T "$staging" "$checkout"
