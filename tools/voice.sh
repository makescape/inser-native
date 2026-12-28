#!/bin/sh
# Compile le programme d'écoute de la dictée (crates/inser-voice) à côté d'inser, et le signe
# sous son identifiant : macOS accorde le micro à cette identité, jamais à Inser.
# Mac seulement. Les arguments vont à cargo (ex. --release).
set -eu
[ "$(uname -s)" = Darwin ] || exit 0
cd "$(dirname "$0")/.."
cargo build --locked -p inser-voice --features engine --bin inser-voice "$@"
profile=debug
for arg in "$@"; do [ "$arg" != --release ] || profile=release; done
program="${CARGO_TARGET_DIR:-target}/$profile/inser-voice"
if ! codesign -dv "$program" 2>&1 | grep -qx 'Identifier=dev.inser.app.voice'; then
  codesign --force --sign - --identifier dev.inser.app.voice "$program"
fi
