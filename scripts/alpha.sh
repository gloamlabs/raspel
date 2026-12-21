#!/bin/sh
# Build from Cargo.lock and exercise the public CLI with synthetic inputs.
set -eu

fail() {
    printf 'alpha: %s\n' "$*" >&2
    exit 1
}

CDPATH= cd "$(dirname "$0")/.."
case "$(uname -s)" in
    Darwin|Linux) ;;
    *) fail "run this check on macOS or Linux" ;;
esac
for tool in cargo rustc; do
    command -v "$tool" >/dev/null || fail "install Rust 1.89+ with Cargo"
done
export RASPEL_Z3="${RASPEL_Z3:-z3}"
command -v "$RASPEL_Z3" >/dev/null || fail "install Z3 or set RASPEL_Z3 to its absolute path"
rustc --version
"$RASPEL_Z3" -version

target=${CARGO_TARGET_DIR:-compiler/target}
cargo build --release --locked --manifest-path compiler/Cargo.toml --target-dir "$target"
cli="$target/release/raspelc"
[ -x "$cli" ] || fail "expected a host build at $cli (check Cargo target settings)"

umask 077
work=$(mktemp -d "${TMPDIR:-/tmp}/raspel-alpha.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' HUP INT TERM

# Compare complete output, including newlines and any unexpected extra records.
expect_output() {
    printf '%b\n' "$1" > "$work/expected"
    diff -u "$work/expected" "$work/out" || fail "unexpected output for $2"
}

printf '%s\n' 'Checking a native release on both sides of the limit'
program=examples/symbolic/limit
"$cli" build "$program.rpl" "$program.ras" -o "$work/limit"
printf '100\n20\n' | "$work/limit" > "$work/out"
expect_output 'merchant\t"covered"' covered
printf '19\n20\n' | "$work/limit" > "$work/out"
expect_output 'merchant\t"short"' short

printf '%s\n' 'Checking a new operation against persisted disclosure history'
state="$work/runtime"
printf '19\n' | "$cli" runtime init examples/symbolic/eligibility.rpl "$state"
"$cli" runtime run "$state" first examples/session/adult.ras
"$cli" runtime read "$state" first app_a > "$work/out"
expect_output true first

# A fresh ID rules out idempotent replay. Only this operation has no solver.
RASPEL_Z3="$work/no-solver" "$cli" runtime run "$state" again examples/session/adult.ras \
    --specialize-known 2>"$work/reuse" || {
        cat "$work/reuse" >&2
        fail "reuse failed"
    }
cat "$work/reuse" >&2
grep -Fq 'PERSISTENT | reused=1' "$work/reuse" || fail "expected proof reuse"
"$cli" runtime read "$state" again app_a > "$work/out"
expect_output true again

printf '%s\n' 'Checking coalition denial and unchanged runtime state'
cp "$state/state.rruntime" "$work/before"
code=0
"$cli" runtime run "$state" denied examples/session/over21.ras --specialize-known \
    > "$work/out" 2>"$work/denial" || code=$?
cat "$work/denial" >&2
[ "$code" -eq 1 ] && [ ! -s "$work/out" ] && grep -Fxq 'DENIED | no release committed' "$work/denial" \
    || fail "expected policy denial with exit 1 and empty stdout, got exit $code"
code=0
"$cli" runtime read "$state" denied app_b > "$work/out" 2>"$work/read" || code=$?
[ "$code" -eq 2 ] && [ ! -s "$work/out" ] && grep -Fxq \
    'no committed records for this operation and recipient' "$work/read" \
    || fail "expected no mailbox for the denied operation"
cmp -s "$work/before" "$state/state.rruntime" || fail "denial changed the persisted snapshot"
printf 'Alpha smoke passed. Compiler at %s\n' "$cli"
