#!/bin/sh
# Compile à côté d'inser le programme d'écoute de la dictée et celui de la lecture à voix haute
# (crates/inser-voice), et les signe chacun sous son identifiant : macOS accorde le micro à celui
# du premier, jamais à Inser ni au second.
# Mac seulement. Les arguments vont à cargo (ex. --release).
set -eu
[ "$(uname -s)" = Darwin ] || exit 0
cd "$(dirname "$0")/.."
cargo build --locked -p inser-voice --features engine,speech --bin inser-voice --bin inser-speech "$@"
profile=debug
for arg in "$@"; do [ "$arg" != --release ] || profile=release; done
for name in voice speech; do
  program="${CARGO_TARGET_DIR:-target}/$profile/inser-$name"
  if ! codesign -dv "$program" 2>&1 | grep -qx "Identifier=dev.inser.app.$name"; then
    codesign --force --sign - --identifier "dev.inser.app.$name" "$program"
  fi
done
