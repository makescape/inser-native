#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
sha=12345678abcdef9012345678abcdef9012345678
export GITHUB_REF_TYPE=tag
for n in 5 9 10 99 100 999; do
    export GITHUB_REF_NAME="v0.1.$n"
    [[ $(bash linux-build-id.sh "0.1.$n" "$sha") == "0.1.$n+1234567" ]]
done

reject() {
    if bash linux-build-id.sh "$@" >/dev/null 2>&1; then
        echo "Identité incorrecte acceptée pour $1" >&2
        exit 1
    fi
}
export GITHUB_REF_NAME=v0.1.6
reject 0.1.5 "$sha"
export GITHUB_REF_TYPE=branch
[[ $(bash linux-build-id.sh 0.1.5 "$sha") == 0.1.5+1234567 ]]
reject 0.1.5 1234567
reject 0.0.2 "$sha"
for n in 0 4 05 000 1000 5+dev 6-rc garbage; do
    reject "0.1.$n" "$sha"
done
