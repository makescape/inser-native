#!/usr/bin/env bash
# Identité du paquet Linux. Le numéro Debian reste numérique, Inser affiche aussi la révision.
set -euo pipefail

version=${1:?version Cargo manquante}
revision=${2:?révision Git manquante}
if [[ ! $version =~ ^0\.1\.([5-9]|[1-9][0-9]{1,2})$ ]]; then
    echo "Version attendue de 0.1.5 à 0.1.999, reçu $version" >&2
    exit 1
fi
if [[ ! $revision =~ ^[0-9a-f]{40}$ ]]; then
    echo "Révision Git complète attendue" >&2
    exit 1
fi
if [[ ${GITHUB_REF_TYPE:-} == tag && ${GITHUB_REF_NAME:-} != "v$version" ]]; then
    echo "Le tag doit correspondre à v$version" >&2
    exit 1
fi
printf '%s+%.7s\n' "$version" "$revision"
