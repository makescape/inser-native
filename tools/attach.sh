#!/bin/sh
# Construit la bibliothèque de liaison pour le simulateur iPhone, avec son en-tête et son module.
#   sh tools/attach.sh            -> target/attach/{libinser_attach.a,include/,REVISION}
# Elle ne contient que le côté téléphone : ni hôte, ni port. Rien n'est à commiter.
set -eu
cd "$(dirname "$0")/.."
target=aarch64-apple-ios-sim
out=target/attach
rustup target list --installed | grep -qx "$target" || {
	echo "Cible absente. Installe-la : rustup target add $target" >&2
	exit 1
}
export IPHONEOS_DEPLOYMENT_TARGET=26.0
CARGO_TARGET_DIR="$PWD/target/attach-build" cargo build --locked --offline --release -p inser-attach --lib --target "$target"
rm -rf "$out"
mkdir -p "$out"
cp "target/attach-build/$target/release/libinser_attach.a" "$out/"
cp -R crates/inser-attach/include "$out/include"
revision=$(git rev-parse HEAD)
git diff --quiet HEAD -- crates/inser-attach crates/inser-core Cargo.lock && [ -z "$(git ls-files -o --exclude-standard crates/inser-attach crates/inser-core)" ] || revision="$revision+local"
printf '%s\n' "$revision" > "$out/REVISION"
echo "$out · $revision"
