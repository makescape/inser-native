#!/usr/bin/env bash
# Tests natifs du cœur du client Android, sur JVM (JDK 17), sans dépendance, réseau ni SDK.
#
#   bash mobile/android/test.sh [filtre]
#
# Compile mobile/android/app/java/lab/inser/companion/core/ (aucun import android.*) et
# mobile/android/tests/java/ avec --release 8, dans un dossier temporaire neuf effacé à la sortie,
# puis rejoue les tests sur les vrais fichiers de mobile/contract/v1/. Un filtre qui ne
# sélectionne aucun test échoue.
set -euo pipefail
umask 077

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
REPO="$(cd "$HERE/../.." && pwd -P)"
CORE="$HERE/app/java/lab/inser/companion/core"
TESTS="$HERE/tests/java"
CONTRACT="$REPO/mobile/contract/v1"

fail() {
    printf 'test.sh : %s\n' "$*" >&2
    exit 1
}

jdk() {
    if [ -n "${JAVA_HOME:-}" ] && [ -x "$JAVA_HOME/bin/$1" ]; then
        printf '%s\n' "$JAVA_HOME/bin/$1"
    else
        command -v "$1" || fail "$1 introuvable (JDK 17 requis)"
    fi
}
JAVAC="$(jdk javac)"
JAVA="$(jdk java)"
# La JVM peut signaler ses options avant la ligne de version (notamment en CI).
# Ne pas recopier ces options dans un diagnostic.
JAVAC_VERSION="$("$JAVAC" -version 2>&1)" || fail "version du JDK illisible"
if ! printf '%s\n' "$JAVAC_VERSION" | grep -Eq '^javac 17([.]|$)'; then
    fail "JDK 17 requis"
fi

if grep -R -n -E '^import android\.|android\.[a-z]+\.[A-Z]' "$CORE" >/dev/null; then
    fail "le cœur doit rester indépendant d'Android : $(grep -R -l -E '^import android\.' "$CORE" | head -1)"
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/inser-android-tests.XXXXXX")"
trap 'rm -rf -- "$WORK"' EXIT
SOURCES="$WORK/sources.txt"
: >"$SOURCES"
while IFS= read -r -d '' f; do
    case "$f" in
        *'"'* | *'\'*) fail "chemin refusé : $f" ;;
    esac
    printf '"%s"\n' "$f" >>"$SOURCES"
done < <(find "$CORE" "$TESTS" -name '*.java' -type f -print0 | LC_ALL=C sort -z)

"$JAVAC" --release 8 -encoding UTF-8 -Xlint:all -Xlint:-options -Xlint:-serial -d "$WORK/classes" "@$SOURCES"
"$JAVA" -Dfile.encoding=UTF-8 -cp "$WORK/classes" lab.inser.companion.core.CoreTests "$CONTRACT" "${1:-}"
