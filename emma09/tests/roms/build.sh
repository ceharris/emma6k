#!/usr/bin/env bash
# Rebuilds the 6809 test ROMs from their sources with ca69's tools (tr69,
# cl69). The binaries are checked in, so `cargo test` doesn't need them.
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# cputest.asm is upstream's FLEX (TSC ASMB) source, unchanged: tr69
# translates it to ca69 source, which cl69 assembles and links.
tr69 --dialect asmb -o "$work/cputest.s" cputest.asm
cl69 -C cputest.cfg -o cputest.bin "$work/cputest.s"
cl69 -C flex_shim.cfg -o flex_shim.bin flex_shim.s
