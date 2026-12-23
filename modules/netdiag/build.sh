#!/bin/sh
# Build the netdiag native module and put it where `module load netdiag` finds it:
# modules/netdiag/module.bin (untracked build output).
set -e
cd "$(dirname "$0")"
cargo build --release
cp target/release/netdiag module.bin
echo "built $(pwd)/module.bin"
