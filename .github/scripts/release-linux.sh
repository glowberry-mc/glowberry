#!/usr/bin/env bash
set -euo pipefail

cpu=${1:?expected x86-64 or x86-64-v3}
case "$cpu" in
  x86-64) model=Nehalem ;;
  x86-64-v3) model=Haswell ;;
  *) exit 2 ;;
esac

target=x86_64-unknown-linux-gnu
# RUSTFLAGS replaces the linker option from Cargo's target configuration.
# The explicit target keeps these flags off host tools and build scripts.
export RUSTFLAGS="-C target-cpu=$cpu -C link-arg=-Wl,-z,pack-relative-relocs --remap-path-prefix=$PWD=."
build=(--locked --release --target "$target" --target-dir target)
features() { grep '^target_feature=' | sort; }
expected=$(rustc --target "$target" -C target-cpu="$cpu" --print cfg | features)
package() {
    local args=("${build[@]}" --manifest-path "$1/Cargo.toml" --bin "$2")
    actual=$(cargo rustc "${args[@]}" -- --print cfg | features)
    diff -u <(echo "$expected") <(echo "$actual")
    cargo build "${args[@]}"
}
package crates/glowberry-server glowberry
package tools/glowberry-plugc glowberry-plugc

archive="glowberry-linux-$cpu.tar.gz"
tar -czf "$archive" -C "target/$target/release" glowberry glowberry-plugc
test_dir=$(mktemp -d)
trap 'rm -rf "$test_dir"' EXIT
tar -xzf "$archive" -C "$test_dir"
export GLOWBERRY_DATA_DIR="$PWD/data/generated" GLOWBERRY_EULA=true
cd "$test_dir"
test -x glowberry
test -x glowberry-plugc
qemu-x86_64 -cpu "$model" ./glowberry pregen-bench --threads 1 --warmup-blocks 0 --radius-blocks 16 --json
# An exported Wasm function returning 42 forces native code generation.
printf '\x00asm\x01\x00\x00\x00\x01\x05\x01\x60\x00\x01\x7f\x03\x02\x01\x00\x07\x05\x01\x01f\x00\x00\x0a\x06\x01\x04\x00\x41\x2a\x0b' |
    qemu-x86_64 -cpu "$model" ./glowberry-plugc > compiled.cwasm
test -s compiled.cwasm
