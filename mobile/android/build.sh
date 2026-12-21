#!/usr/bin/env bash
# Construit l'APK débogable du compagnon Inser (lab.inser.companion.dev) sans Gradle ni AGP.
#
#   bash mobile/android/build.sh <dossier de sortie privé>
#
# Entrées : ANDROID_HOME (SDK à plat : platforms/android-36, build-tools/36.0.0), JDK 17
# (JAVA_HOME ou javac/java/keytool/jar dans PATH). Surcharges possibles : ANDROID_JAR,
# ANDROID_BUILD_TOOLS.
#
# Étapes : aapt2 compile, aapt2 link (minSdk 26, targetSdk 36, --debug-mode), javac (Java 8,
# android.jar comme classpath d'amorçage), d8, zip, zipalign, apksigner avec une clé de test créée
# dans la sortie puis effacée, apksigner verify. Le contrat mobile/contract/v1/ est embarqué tel quel
# en ressource (assets/contract/v1/) et comparé octet par octet aux sources.
#
# Aucun réseau, aucune installation, aucun adb, aucune clé persistante, aucun fichier écrit hors de
# la sortie. Le dossier de sortie doit être absent ou vide et hors du dépôt.
set -euo pipefail
umask 077

fail() {
    printf 'build.sh : %s\n' "$*" >&2
    exit 1
}

[ "$#" -eq 1 ] || fail "usage : bash mobile/android/build.sh <dossier de sortie privé>"

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO="$(cd "$HERE/../.." && pwd -P)"
APP="$HERE/app"
CONTRACT_SRC="$REPO/mobile/contract/v1"

case "$1$REPO" in
    *'"'* | *'\'* | *$'\n'*) fail "chemin refusé : guillemet, barre oblique inverse ou saut de ligne" ;;
esac
TARGET="$1"
case "$TARGET" in
    "") fail "dossier de sortie vide" ;;
    /*) ;;
    *) TARGET="$PWD/$TARGET" ;;
esac
PARENT="$(dirname -- "$TARGET")"
NAME="$(basename -- "$TARGET")"
case "$NAME" in
    . | .. | /) fail "nom de sortie refusé : $NAME" ;;
esac
[ -d "$PARENT" ] || fail "dossier parent absent : $PARENT"
OUT="$(cd "$PARENT" && pwd -P)/$NAME"
outside() {
    case "$1/" in
        "$REPO/"*) fail "la sortie doit être hors du dépôt ($REPO)" ;;
    esac
    [ "$1" != "/" ] && [ "$1" != "${HOME:-/}" ] || fail "sortie refusée : $1"
}
outside "$OUT"
if [ -e "$OUT" ] || [ -L "$OUT" ]; then
    [ -d "$OUT" ] || fail "la sortie n'est pas un dossier : $OUT"
    [ -z "$(ls -A -- "$OUT")" ] || fail "la sortie doit être vide : $OUT"
else
    mkdir -- "$OUT"
fi
OUT="$(cd "$OUT" && pwd -P)"
outside "$OUT"

# ---------- outils ----------

if [ -z "${ANDROID_JAR:-}" ] || [ -z "${ANDROID_BUILD_TOOLS:-}" ]; then
    : "${ANDROID_HOME:?ANDROID_HOME doit désigner le SDK Android local}"
fi
ANDROID_JAR="${ANDROID_JAR:-$ANDROID_HOME/platforms/android-36/android.jar}"
BT="${ANDROID_BUILD_TOOLS:-$ANDROID_HOME/build-tools/36.0.0}"
[ -f "$ANDROID_JAR" ] || fail "android.jar introuvable : $ANDROID_JAR"
for tool in aapt2 d8 zipalign apksigner; do
    [ -x "$BT/$tool" ] || fail "outil introuvable : $BT/$tool"
done

jdk() {
    if [ -n "${JAVA_HOME:-}" ] && [ -x "$JAVA_HOME/bin/$1" ]; then
        printf '%s\n' "$JAVA_HOME/bin/$1"
    else
        command -v "$1" || fail "$1 introuvable (JDK 17 requis)"
    fi
}
JAVAC="$(jdk javac)"
KEYTOOL="$(jdk keytool)"
JAR="$(jdk jar)"
command -v zip >/dev/null || fail "zip introuvable"
# La JVM peut signaler ses options avant la ligne de version (notamment en CI).
# Ne pas recopier ces options dans un diagnostic.
JAVAC_VERSION="$("$JAVAC" -version 2>&1)" || fail "version du JDK illisible"
if ! printf '%s\n' "$JAVAC_VERSION" | grep -Eq '^javac 17([.]|$)'; then
    fail "JDK 17 requis"
fi

WORK="$OUT/work"
mkdir -p "$WORK/compiled" "$WORK/gen" "$WORK/classes" "$WORK/dex" "$WORK/assets/contract/v1"

# ---------- contrat embarqué, sans copie divergente ----------

for f in contract.json fixtures.json cases.json timeline.json; do
    [ -f "$CONTRACT_SRC/$f" ] || fail "contrat absent : $CONTRACT_SRC/$f"
    cp -- "$CONTRACT_SRC/$f" "$WORK/assets/contract/v1/$f"
    cmp -s -- "$CONTRACT_SRC/$f" "$WORK/assets/contract/v1/$f" || fail "copie divergente : $f"
done

# ---------- ressources ----------

"$BT/aapt2" compile --dir "$APP/res" -o "$WORK/compiled/res.zip"
"$BT/aapt2" link \
    -o "$WORK/resources.apk" \
    -I "$ANDROID_JAR" \
    --manifest "$APP/AndroidManifest.xml" \
    --min-sdk-version 26 \
    --target-sdk-version 36 \
    --debug-mode \
    --java "$WORK/gen" \
    -A "$WORK/assets" \
    "$WORK/compiled/res.zip"

# ---------- code ----------

SOURCES="$WORK/sources.txt"
: >"$SOURCES"
while IFS= read -r -d '' f; do
    printf '"%s"\n' "$f" >>"$SOURCES"
done < <(find "$APP/java" "$WORK/gen" -name '*.java' -type f -print0 | LC_ALL=C sort -z)

"$JAVAC" -encoding UTF-8 -source 8 -target 8 -Xlint:-options \
    -bootclasspath "$ANDROID_JAR" -d "$WORK/classes" "@$SOURCES"
(cd "$WORK/classes" && "$JAR" --create --no-manifest --file "$WORK/classes.jar" .)
"$BT/d8" --debug --min-api 26 --lib "$ANDROID_JAR" --output "$WORK/dex" "$WORK/classes.jar"

# ---------- paquet, alignement, signature de test ----------

cp -- "$WORK/resources.apk" "$WORK/unsigned.apk"
touch -t 198001010000 "$WORK/dex/classes.dex"
(cd "$WORK/dex" && zip -q -X "$WORK/unsigned.apk" classes.dex)
"$BT/zipalign" -f 4 "$WORK/unsigned.apk" "$WORK/aligned.apk"

# Clé de test jetable : créée ici, effacée dès la signature. Aucun compte ni magasin réel.
KEYSTORE="$WORK/test-key.p12"
INSER_TEST_KS_PASS="inser-test-$(LC_ALL=C od -An -N8 -tx1 /dev/urandom | tr -d ' \n')"
export INSER_TEST_KS_PASS
cleanup() {
    rm -f -- "$KEYSTORE"
}
trap cleanup EXIT
"$KEYTOOL" -genkeypair -noprompt -storetype PKCS12 -keystore "$KEYSTORE" \
    -storepass:env INSER_TEST_KS_PASS -keypass:env INSER_TEST_KS_PASS -alias inser-test \
    -keyalg RSA -keysize 2048 -validity 2 \
    -dname "CN=Inser companion test key, O=Synthetic, C=FR" >/dev/null
APK="$OUT/inser-companion-dev.apk"
"$BT/apksigner" sign --ks "$KEYSTORE" --ks-pass env:INSER_TEST_KS_PASS --ks-key-alias inser-test \
    --min-sdk-version 26 --out "$APK" "$WORK/aligned.apk"
cleanup
unset INSER_TEST_KS_PASS
rm -f -- "$APK.idsig"

"$BT/apksigner" verify --verbose --min-sdk-version 26 "$APK" >"$OUT/apksigner-verify.txt"
"$BT/aapt2" dump badging "$APK" >"$OUT/badging.txt"

grep -q "package: name='lab.inser.companion.dev'" "$OUT/badging.txt" || fail "paquet inattendu"
grep -qiE "^(min)?sdkVersion:'26'" "$OUT/badging.txt" || fail "minSdk inattendu"
grep -qi "^targetSdkVersion:'36'" "$OUT/badging.txt" || fail "targetSdk inattendu"
grep -q "application-debuggable" "$OUT/badging.txt" || fail "APK non débogable"
if grep -q "uses-permission" "$OUT/badging.txt"; then
    fail "permission inattendue dans l'APK"
fi

printf 'APK : %s\n' "$APK"
printf 'Vérification : %s\n' "$OUT/apksigner-verify.txt"
printf 'Badging : %s\n' "$OUT/badging.txt"
