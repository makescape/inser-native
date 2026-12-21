#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
sha=12345678abcdef9012345678abcdef9012345678
export GITHUB_REF_TYPE=tag
for n in 1 9 10 99 100 999; do
    export GITHUB_REF_NAME="v0.0.$n"
    [[ $(bash linux-build-id.sh "0.0.$n" "$sha") == "0.0.$n+1234567" ]]
done

reject() {
    if bash linux-build-id.sh "$@" >/dev/null 2>&1; then
        echo "Identité incorrecte acceptée pour $1" >&2
        exit 1
    fi
}
export GITHUB_REF_NAME=v0.0.2
reject 0.0.1 "$sha"
export GITHUB_REF_TYPE=branch
[[ $(bash linux-build-id.sh 0.0.1 "$sha") == 0.0.1+1234567 ]]
reject 0.0.1 1234567
for n in 0 01 000 1000 2+dev 3-rc garbage; do
    reject "0.0.$n" "$sha"
done
