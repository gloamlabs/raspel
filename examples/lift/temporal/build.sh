#!/bin/sh
# Run from the repository root after npm ci in sdk/.
set -eu
out=${1:?provide a new output directory}
cargo run --locked --manifest-path compiler/Cargo.toml --example temporal -- "$out"
cargo run --locked --manifest-path compiler/Cargo.toml --example bounded_temporal -- "$out/long"
cargo run --locked --manifest-path compiler/Cargo.toml --example refinement -- "$out/adaptive"
cp examples/lift/temporal/refinement.html examples/lift/temporal/rotation.html examples/lift/temporal/compression.html "$out/"
(cd sdk && ./node_modules/.bin/tsc && npm run build:verifier)
cp sdk/dist/proof.js sdk/dist/proof-worker.js sdk/dist/proof.wasm "$out/"
cp examples/lift/temporal/index.html examples/lift/temporal/wallet.rpl "$out/"
cp examples/transitions/at-least-2.ras examples/transitions/at-least-3.ras examples/lift/temporal/at-least-4.ras "$out/"
printf 'Serve with python3 -m http.server 8765 --bind 127.0.0.1 --directory "%s"\n' "$out"
