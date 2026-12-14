#!/bin/sh
# Run cargo fetch --locked first to cache dependencies for all platforms.
set -eu

cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/qasmkit-package.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
export CARGO_TARGET_DIR="$work/target"

# Cargo 1.97.1 can fail with "no hash listed" when verifying unpublished
# workspace dependencies. Compile and test the archives via cargo install.
cargo package --locked --offline --allow-dirty --no-verify \
    -p qasmkit-common -p qasmkit-ir -p qasmkit-qasm2 -p qasmkit-qasm3 -p qasmkit-sim -p qasmkit -p qasmkit-cli
cargo vendor --locked --offline "$work/vendor" > "$work/sources.toml"

export CARGO_HOME="$work/cargo-home"
repo=$PWD
cd "$work"
cli_version=""
for archive in target/package/qasmkit-*.crate; do
    tar -xzf "$archive" -C vendor
    # Supply the archive digest for Cargo's packaged lockfile check.
    digest=$(shasum -a 256 < "$archive")
    printf '{"files":{},"package":"%s"}\n' "${digest%% *}" \
        > "vendor/$(basename "$archive" .crate)/.cargo-checksum.json"
    case "$archive" in
        target/package/qasmkit-cli-*.crate)
            cli_version=$(basename "$archive" .crate)
            cli_version=${cli_version#qasmkit-cli-}
            ;;
    esac
done
# Re-run normal Cargo verification for each package with isolated dependencies.
for package in qasmkit-common qasmkit-ir qasmkit-qasm2 qasmkit-qasm3 qasmkit-sim qasmkit qasmkit-cli; do
    (cd "$repo" && cargo package --offline --locked --allow-dirty --config "$work/sources.toml" -p "$package")
done
cargo install --config "$work/sources.toml" --locked --offline --root "$work/install" --version "$cli_version" qasmkit-cli

cli="$work/install/bin/qasmkit"
cat > circuit.qasm <<'QASM'
OPENQASM 2.0;
include "qelib1.inc";
qreg q[1];
creg c[1];
x q;
measure q -> c;
QASM

"$cli" check circuit.qasm
"$cli" stats circuit.qasm > stats.txt
grep -Fx 'total_ops: 2' stats.txt
for source in circuit normalize expand decompose; do
    if [ "$source" != circuit ]; then
        "$cli" "$source" circuit.qasm > "$source.qasm"
        "$cli" check "$source.qasm"
    fi
    "$cli" sample --shots 4 --seed 7 "$source.qasm" > counts.txt
    grep -Fx '  1: 4' counts.txt
done

cat > circuit3.qasm <<'QASM3'
OPENQASM 3.0;
include "stdgates.inc";
qubit q;
bit[1] c;
reset q;
x q;
c[0] = measure q;
QASM3

"$cli" check circuit3.qasm
"$cli" normalize circuit3.qasm > normalize3.qasm
"$cli" check normalize3.qasm
for source in circuit3 normalize3; do
    "$cli" sample --shots 4 --seed 7 "$source.qasm" > counts3.txt
    grep -Fx '  1: 4' counts3.txt
done
