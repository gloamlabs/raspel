#!/bin/sh
# Run from the repository root after npm ci in sdk/.
set -eu
out=${1:?pass a new directory for the static demo}
mkdir "$out"
cargo build --locked --manifest-path compiler/Cargo.toml
(cd sdk && ./node_modules/.bin/tsc && npm run build:verifier)
cp sdk/dist/proof.js sdk/dist/proof-worker.js sdk/dist/proof.wasm "$out/"
cp examples/lift/browser/index.html "$out/"
cp examples/lift/balance.rpl examples/lift/balance.ras examples/lift/tail.ras "$out/"
sed 's/1999999/2000000/' examples/lift/tail.rpl > "$out/tail.rpl"
compiler/target/debug/raspelc certify --lift "$out/balance.rpl" "$out/balance.ras" -o "$out/balance"
compiler/target/debug/raspelc certify --analysis "$out/tail.rpl" "$out/tail.ras" -o "$out/tail"
cp examples/lift/composition/balance.rpl "$out/quotes.rpl"
for k in 49 50; do
    cp "examples/lift/composition/quote-$k.ras" "$out/"
    compiler/target/debug/raspelc certify --lift "$out/quotes.rpl" "$out/quote-$k.ras" -o "$out/quote-$k"
done
printf 'Serve locally with python3 -m http.server 8765 --bind 127.0.0.1 --directory "%s"\n' "$out"
