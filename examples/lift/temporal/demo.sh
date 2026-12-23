#!/bin/sh
# Run from the repository root.
set -eu
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cargo run --locked --manifest-path compiler/Cargo.toml --example temporal -- "$dir/wallet"
cargo run --locked --manifest-path proof/Cargo.toml --example temporal -- examples "$dir/wallet"
