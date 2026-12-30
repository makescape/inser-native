#!/bin/sh
# Voir docs/contrat-orcharness.md. Seule la synchronisation exige les sources d'Orcharness.
set -eu
cd "$(dirname "$0")/.."
export INSER_HARNESS=mock
run_tests() {
    cargo test --locked -p inser-agents --lib "$@"
}

if [ "$#" -gt 1 ]; then
    echo "Usage: $0 --check | --sync" >&2
    exit 2
fi
case "${1:---check}" in
    --check) ;;
    --sync)
        cp "${ORCHARNESS_DIR:-../orcharness}/rpc/policy/cases.json" crates/inser-core/src/policy/cases.json
        INSER_SYNC_RPC=1 run_tests harness::drift_tests::snapshot::synchroniser -- --ignored --exact
        ;;
    *)
        echo "Usage: $0 --check | --sync" >&2
        exit 2
        ;;
esac
run_tests harness::drift_tests::
# Les règles d'une organisation : les mêmes cas, lus par Inser, Kernel et Bash.
cargo test --locked -p inser-core --lib policy::
