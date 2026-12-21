#!/bin/sh
# Compile et exécute les vérifications partagées sur macOS, sans simulateur ni réseau.
# Usage : mobile/apple/Tools/run-core-checks.sh <dossier de sortie hors sources>
set -eu

here="$(cd "$(dirname "$0")/.." && pwd)"
out="${1:?usage: run-core-checks.sh <dossier de sortie hors sources>}"
mkdir -p "$out"

# Les noms de fichiers du dépôt ne contiennent pas d'espace.
# shellcheck disable=SC2046
xcrun --sdk macosx swiftc \
  -swift-version 5 \
  -target "$(uname -m)-apple-macos14.0" \
  -module-name CompanionCore \
  -module-cache-path "$out/module-cache" \
  $(find "$here/InserCompanion/Core" -name '*.swift' | sort) \
  $(find "$here/InserCompanionTests/Checks" -name '*.swift' | sort) \
  "$here/Tools/core-checks/main.swift" \
  -o "$out/core-checks"

"$out/core-checks"
