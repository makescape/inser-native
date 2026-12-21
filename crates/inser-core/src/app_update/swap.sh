#!/bin/sh
# Remplacement d'inser par sa nouvelle version (`app_update::AppUpdateState::apply`). Lancé
# détaché par l'inser qui se ferme ; sa sortie est le journal `swap.log`. Arguments :
#   1 pid de l'inser qui se ferme      2 bundle en place (…/inser.app)
#   3 bundle préparé                   4 build en place     5 build préparée
#   6 dossier de la mise à jour (marqueur `started.txt`, journal, `rollback.txt`)
#   7 attente de la fermeture d'inser (s)   8 attente du démarrage sain (s)
#   puis les arguments d'inser, repris tels quels.
#
# L'ancienne version passe dans un dossier privé à côté, la nouvelle prend sa place et se
# lance avec le même environnement ; l'ancienne n'est retirée qu'une fois le marqueur de
# démarrage sain écrit par la nouvelle. Sinon la nouvelle est arrêtée, l'ancienne revient et se
# relance, et `rollback.txt` le dit. Relancé avec les mêmes arguments, il reprend où il en était.
set -u
trap '' HUP
pid=$1 app=$2 new=$3 old_build=$4 new_build=$5 dir=$6 exit_wait=$7 healthy_wait=$8
shift 8
receipt="$dir/swap.transaction"
marker="$dir/started.txt"
lock="$dir/swap.lock"
log="$dir/swap.log"
exe="Contents/MacOS/inser"

say() {
    printf '%s [remplacement] %s\n' "$(date '+%Y-%m-%dT%H:%M:%S')" "$*"
}

# Le fichier de retour arrière, lu par l'inser relancé : $1 = yes si la build préparée a été
# lancée et n'est plus à reproposer, no sinon ; $2 = la raison. La fin du journal suit.
report() {
    tmp="$dir/.rollback.$$"
    {
        printf 'failed=%s\nrestored=%s\nrejected=%s\nreason=%s\n\n' "$new_build" "$old_build" "$1" "$2"
        # Un journal déplacé depuis l'ouverture de stdout ne doit pas faire
        # perdre le diagnostic ni empêcher la prochaine tentative.
        if [ -f "$log" ] && [ -r "$log" ]; then
            tail -n 40 "$log" 2>/dev/null || printf '%s\n' "journal indisponible"
        fi
    } >"$tmp" && mv -f "$tmp" "$dir/rollback.txt"
}

# Le processus $1 tourne (un zombie, fini mais pas encore attendu, ne compte pas).
running() {
    case "$1" in ''|*[!0-9]*|0) return 1 ;; esac
    state=$(ps -o stat= -p "$1" 2>/dev/null | tr -d ' ')
    # macOS peut refuser ps. Une sortie vide ne prouve alors ni la fermeture
    # de l'ancienne app, ni l'échec du démarrage de la nouvelle.
    case "$state" in
        Z*) return 1 ;;
        '') kill -0 "$1" 2>/dev/null ;;
        *) return 0 ;;
    esac
}

# Le périphérique d'un dossier : un renommage ne traverse pas les volumes.
device() {
    stat -f %d "$1" 2>/dev/null || stat -c %d "$1"
}

# Un nom de dossier ne prouve pas qu'il appartient à inser. L'identifiant de la transaction
# et ses deux builds sont inscrits des deux côtés avant de toucher au premier bundle.
transaction() {
    printf '%s\n' "$token" "$old_build" "$new_build" "$app"
}

finish() {
    # En cas d'interruption, settle_swap doit encore pouvoir identifier ce
    # dossier par ses deux reçus tant qu'il contient un bundle.
    rm -rf "$work/old" "$work/new" "$work/new.part" "$work/failed" || return 1
    rm -rf "$work" || return 1
    rm -f "$receipt"
}

# Rien n'a été lancé : l'ancienne version reprend sa place si elle l'a quittée, et se relance si
# c'est elle qui vient de se fermer. $1 = la raison, puis les arguments d'inser.
give_back() {
    reason=$1
    shift
    say "$reason"
    if [ ! -e "$app" ] && [ -e "$old" ]; then
        mv "$old" "$app" || say "restauration impossible : l'ancienne version reste dans $old"
    fi
    if [ -e "$app" ] && [ ! -e "$old" ]; then
        finish || say "dossier de remplacement conservé : $work"
    fi
    report no "$reason"
    relaunch "$@"
}

# L'inser qui vient de se fermer se relance tel qu'il était, s'il est encore en place.
relaunch() {
    if [ "$closed" = 1 ] && [ -x "$app/$exe" ]; then
        "$app/$exe" "$@" </dev/null &
        say "inser $old_build relancé (pid $!)"
    fi
}

# Le bundle qui a échoué est déjà à l'écart. Après une interruption entre les deux
# déplacements, l'ancienne version doit revenir même si le pid d'origine a disparu.
restore_rejected() {
    if [ -e "$old" ] || [ -L "$old" ]; then
        if [ -e "$app" ] || [ -L "$app" ] || [ -L "$old" ] || [ ! -x "$old/$exe" ] || ! mv "$old" "$app"; then
            say "restauration impossible : l'ancienne version reste dans $old"
            return 1
        fi
        closed=1
    elif [ -L "$app" ] || [ ! -x "$app/$exe" ]; then
        say "l'ancienne version manque ($old) : transaction conservée"
        return 1
    fi
    report yes "$reason"
    finish || say "dossier de remplacement conservé : $work"
    relaunch "$@"
}

# Rien n'a été déplacé : la raison est dite (journal et `rollback.txt`), l'inser fermé se relance.
# $1 = la raison, puis les arguments d'inser.
refuse() {
    reason=$1
    shift
    say "$reason"
    report no "$reason"
    relaunch "$@"
}

# L'inser qui a lancé ce script se ferme : il ne doit plus tourner sur le bundle déplacé.
# `closed` = 1 s'il tournait encore ; échoue s'il ne s'est pas fermé à temps.
wait_quit() {
    waited=0
    while running "$pid"; do
        closed=1
        if [ "$waited" -ge "$exit_wait" ]; then
            return 1
        fi
        sleep 1
        waited=$((waited + 1))
    done
}

# L'application peut être partie avant le premier ps. Le lancement direct la
# désigne dans l'environnement, contrairement à une reprise du même script.
# Ne pas transmettre ce témoin aux applications relancées.
closed=0
if [ "${INSER_SWAP_PARENT:-}" = "$pid" ] || running "$pid"; then closed=1; fi
unset INSER_SWAP_PARENT

# Un seul remplacement à la fois : un second (deux clics, deux inser) s'efface.
if ! mkdir "$lock" 2>/dev/null; then
    other=$(cat "$lock/pid" 2>/dev/null || true)
    if [ -z "$other" ]; then
        # Un autre script peut être entre mkdir et l'écriture du pid.
        sleep 1
        other=$(cat "$lock/pid" 2>/dev/null || true)
    fi
    if [ -n "$other" ] && running "$other"; then
        say "un autre remplacement tourne (pid $other) : rien à faire"
        exit 0
    fi
    rm -rf "$lock"
    if ! mkdir "$lock"; then
        # Sans verrou rien ne bouge, mais l'inser qui se ferme ne reste pas fermé.
        if wait_quit; then
            refuse "verrou impossible : $lock" "$@"
        else
            say "verrou impossible : $lock"
        fi
        exit 1
    fi
fi
echo $$ >"$lock/pid"
trap 'rm -rf "$lock"' EXIT

say "remplacement d'inser $old_build par $new_build ($app)"

if ! wait_quit; then
    say "inser (pid $pid) ne s'est pas fermé en $exit_wait s : rien n'est remplacé"
    exit 1
fi

# Une transaction n'est reprise que si son reçu est exactement celui de ce remplacement, des deux
# côtés, dans un vrai dossier. Sinon rien ne bouge (`apply` l'a normalement déjà vérifié).
if [ -e "$receipt" ] || [ -L "$receipt" ]; then
    token=$(head -n 1 "$receipt" 2>/dev/null)
    case "$token" in
        ''|*[!a-zA-Z0-9]*) refuse "transaction de remplacement illisible : $receipt" "$@"; exit 1 ;;
    esac
    work="$app.swap.$token"
    if [ -L "$receipt" ] || [ -L "$work" ] || [ ! -d "$work" ] || [ -L "$work/receipt" ] \
        || ! transaction | cmp -s - "$receipt" || ! cmp -s "$receipt" "$work/receipt"; then
        refuse "transaction de remplacement incohérente : $receipt" "$@"
        exit 1
    fi
elif [ ! -e "$new" ]; then
    if [ "$closed" = 1 ]; then
        refuse "la nouvelle version est introuvable ($new)" "$@"
        exit 1
    fi
    say "rien à remplacer : $new est déjà parti"
    exit 0
else
    if ! work=$(mktemp -d "$app.swap.XXXXXXXX"); then
        refuse "dossier de remplacement impossible à côté de $app" "$@"
        exit 1
    fi
    token=${work##*.}
    if ! transaction >"$work/receipt" || ! cp "$work/receipt" "$receipt.$$" || ! mv "$receipt.$$" "$receipt"; then
        # Ce dossier vient d'être créé par ce script et ne contient que son reçu.
        rm -rf "$work"
        rm -f "$receipt.$$"
        refuse "écriture impossible : $receipt" "$@"
        exit 1
    fi
fi
old="$work/old"
cand="$work/new"
failed="$work/failed"

if [ -e "$failed" ] || [ -L "$failed" ]; then
    if [ -L "$failed" ] || [ ! -d "$failed" ] || [ -e "$cand" ] || [ -L "$cand" ]; then
        say "transaction de remplacement incohérente : $receipt"
        exit 1
    fi
    reason="inser $new_build : reprise du retour arrière interrompu"
    say "$reason"
    restore_rejected "$@"
    exit 1
fi

if [ -e "$app" ] && [ -e "$old" ] && [ ! -e "$new" ] && [ ! -e "$cand" ]; then
    # Reprise : le remplacement est fait, reste à vérifier le démarrage.
    say "reprise : la nouvelle version est déjà en place"
elif [ ! -e "$new" ] && [ ! -e "$cand" ]; then
    if [ ! -e "$app" ] && [ ! -L "$app" ] && [ -d "$old" ] && [ ! -L "$old" ]; then
        closed=1
    fi
    if [ "$closed" = 1 ]; then
        give_back "la nouvelle version est introuvable ($new)" "$@"
        exit 1
    fi
    # Relancé après coup, rien à faire : le remplacement est fini.
    say "rien à remplacer : $new est déjà parti"
    exit 0
else
    if [ -e "$app" ] && [ -e "$old" ]; then
        refuse "ancienne version déjà présente dans $work" "$@"
        exit 1
    fi
    # 1. La nouvelle version à côté de l'ancienne, dans le même dossier.
    if [ ! -e "$cand" ]; then
        if [ "$(device "$(dirname "$new")")" = "$(device "$(dirname "$app")")" ]; then
            mv "$new" "$cand" || { give_back "déplacement impossible vers $cand" "$@"; exit 1; }
        else
            rm -rf "$cand.part"
            if command -v ditto >/dev/null 2>&1; then copy="ditto"; else copy="cp -pR"; fi
            if $copy "$new" "$cand.part" && mv "$cand.part" "$cand"; then
                rm -rf "$new"
            else
                give_back "copie impossible vers $cand" "$@"
                exit 1
            fi
        fi
    fi
    # 2. L'ancienne de côté, la nouvelle à sa place.
    if [ -e "$app" ]; then
        mv "$app" "$old" || { give_back "l'ancienne version ne se déplace pas ($app)" "$@"; exit 1; }
    fi
    mv "$cand" "$app" || { give_back "la nouvelle version ne se met pas en place ($app)" "$@"; exit 1; }
    say "inser $new_build en place, l'ancienne version attend dans $old"
fi

# 3. La nouvelle version se lance, avec l'environnement de l'ancienne ; elle écrit sa build dans
# le marqueur une fois sa fenêtre ouverte.
#
# Le shell récolte ses enfants dès leur fin, et le pid d'un enfant récolté peut déjà nommer un
# autre processus. La nouvelle version a donc pour parent un gardien (`cat`, qui n'attend
# personne) : finie, elle reste un zombie à son nom tant que le gardien vit. Le gardien lit un
# tube dont ce script tient seul l'écriture (fd 9) et s'arrête quand il se ferme, sans signal.
# Si le gardien manque (tube impossible, pid non transmis, gardien disparu), c'est notre
# mécanique qui a échoué, pas la nouvelle version : le suivi revient au lancement direct d'avant
# (`running`), journalisé, et rien n'est rejeté pour cette raison.

# Le gardien vit encore : enfant de ce script, pas un zombie. Si ps est refusé, seul `kill -0`
# répond : le gardien n'est alors pas déclaré perdu sur la foi d'une sortie vide.
keeper_alive() {
    [ -n "$keeper" ] || return 1
    kinfo=$(ps -o ppid= -o stat= -p "$keeper" 2>/dev/null)
    if [ -z "$kinfo" ]; then
        kill -0 "$keeper" 2>/dev/null
        return
    fi
    set -- $kinfo
    [ "$1" = "$$" ] || return 1
    case "${2-}" in Z*) return 1 ;; esac
    return 0
}

child_state() {
    # 0 : elle tourne, enfant du gardien ; 1 : finie, ou ce pid n'est plus le sien ;
    # 2 : invérifiable (ps refusé), à ne jamais signaler ; 3 : gardien perdu, suivi direct.
    case "$child" in ''|*[!0-9]*|0) return 1 ;; esac
    [ -n "$keeper" ] || return 3
    info=$(ps -o ppid= -o stat= -p "$child" 2>/dev/null)
    if [ -z "$info" ]; then
        kill -0 "$child" 2>/dev/null && return 2
        return 1
    fi
    set -- $info
    if [ "$1" != "$keeper" ]; then
        # Rendue à launchd parce que le gardien a disparu, elle peut tourner encore.
        keeper_alive || return 3
        return 1
    fi
    case "${2-}" in Z*) return 1 ;; esac
    return 0
}

# Le gardien s'arrête et rend la nouvelle version à launchd, qui la récolte si elle est finie. Le
# fd 9 se ferme dans tous les cas : aucun processus lancé ensuite n'en hérite.
release_keeper() {
    exec 9>&-
    [ -n "$keeper" ] || return 0
    wait "$keeper" 2>/dev/null
    keeper=
}

# Ancien arrêt, sur la foi de `running` seul : suivi direct seulement.
stop_direct() {
    if running "$child"; then
        kill "$child" 2>/dev/null
        waited=0
        while running "$child" && [ "$waited" -lt 5 ]; do
            sleep 1
            waited=$((waited + 1))
        done
        running "$child" && kill -9 "$child" 2>/dev/null
    fi
}

# Lanceur, enfant du gardien : il écrit son pid, qui devient celui de l'application par `exec`.
# Le fichier du pid est pris par un lien exclusif ; si ce script l'a pris avant lui (gardien en
# retard ou perdu), il s'efface sans rien lancer. Pas de pid transmis = rien de lancé.
launcher='f=$1
shift
echo $$ >"$f.$$" && ln "$f.$$" "$f"
ok=$?
rm -f "$f.$$"
[ "$ok" = 0 ] || exit 1
exec "$@"'

rm -f "$marker"
child= keeper= mode= degraded=
pipe="$dir/.keeper.$$"
child_file="$dir/.child.$$"
rm -f "$pipe" "$child_file"
if ! mkfifo "$pipe"; then
    degraded="tube impossible à créer ($pipe)"
elif ! command exec 9<>"$pipe"; then
    degraded="tube impossible à ouvrir ($pipe)"
else
    (
        exec 8<"$pipe" 9>&- || exit 1
        /bin/sh -c "$launcher" inser-launcher "$child_file" "$app/$exe" "$@" </dev/null 8<&- &
        exec cat <&8 >/dev/null 8<&-
    ) &
    keeper=$!
    tries=0
    while [ ! -e "$child_file" ] && [ ! -L "$child_file" ] && [ "$tries" -lt 100 ] && running "$keeper"; do
        sleep 0.1
        tries=$((tries + 1))
    done
    # Ce script prend le fichier s'il est encore libre : le lanceur ne lancera plus rien.
    [ -e "$child_file" ] || [ -L "$child_file" ] || ln -s /dev/null "$child_file" 2>/dev/null
    if [ -f "$child_file" ] && [ ! -L "$child_file" ]; then
        child=$(cat "$child_file" 2>/dev/null)
        case "$child" in ''|*[!0-9]*|0) child= ;; esac
    fi
    if [ -z "$child" ]; then
        degraded="le gardien (pid $keeper) n'a pas transmis le pid de la nouvelle version"
    fi
fi
rm -f "$pipe"
# Le témoin pris par ce script reste : un lanceur encore en retard le trouverait libre sinon.
if [ -L "$child_file" ]; then
    say "témoin conservé ($child_file) : un lanceur en retard n'y lancera rien"
else
    rm -f "$child_file"
fi
if [ -n "$child" ]; then
    mode=keeper
    say "inser $new_build lancé sous son gardien (pid $child), attente de son démarrage ($healthy_wait s au plus)"
    if ! keeper_alive; then
        say "gardien perdu (pid $keeper) : suivi direct d'inser $new_build (pid $child)"
        mode=direct
    fi
else
    say "gardien indisponible : $degraded ; lancement direct, comme avant le gardien"
    release_keeper
    mode=direct
    "$app/$exe" "$@" </dev/null &
    child=$!
    say "inser $new_build lancé (pid $child), attente de son démarrage ($healthy_wait s au plus)"
fi
waited=0
while :; do
    if [ "$(cat "$marker" 2>/dev/null)" = "$new_build" ]; then
        if finish; then
            say "inser $new_build a démarré : l'ancienne version est retirée"
        else
            say "inser $new_build a démarré, nettoyage à reprendre : $work"
        fi
        exit 0
    fi
    if [ "$mode" = keeper ]; then
        child_state
        case $? in
            1)
                reason="inser $new_build s'est arrêté au démarrage"
                break
                ;;
            3)
                say "gardien perdu (pid $keeper) : suivi direct d'inser $new_build (pid $child)"
                mode=direct
                ;;
        esac
    fi
    if [ "$mode" = direct ] && ! running "$child"; then
        reason="inser $new_build s'est arrêté au démarrage"
        break
    fi
    if [ "$waited" -ge "$healthy_wait" ]; then
        reason="inser $new_build n'a pas signalé son démarrage en $healthy_wait s"
        break
    fi
    sleep 1
    waited=$((waited + 1))
done

# 4. Retour arrière : la nouvelle s'arrête, l'ancienne revient et se relance.
say "$reason : retour à inser $old_build"
# Sous le gardien, un signal seulement à la nouvelle version vivante et encore son enfant : son pid
# ne peut alors être celui d'aucun autre processus.
if [ "$mode" = keeper ]; then
    child_state
    case $? in
        0)
            kill "$child" 2>/dev/null
            waited=0
            while child_state && [ "$waited" -lt 5 ]; do
                sleep 1
                waited=$((waited + 1))
            done
            child_state && kill -9 "$child" 2>/dev/null
            ;;
        2) say "inser $new_build (pid $child) : état invérifiable, aucun signal envoyé" ;;
        3)
            say "gardien perdu (pid $keeper) : arrêt direct d'inser $new_build (pid $child)"
            mode=direct
            ;;
    esac
fi
[ "$mode" = direct ] && stop_direct
release_keeper
if [ -d "$old" ] && [ ! -L "$old" ] && [ ! -e "$failed" ] && [ ! -L "$failed" ] && mv "$app" "$failed"; then
    restore_rejected "$@"
else
    # L'exécutable en place est celui qui vient d'échouer. Ne pas le relancer.
    say "restauration impossible : vérifier $old et $app"
    report yes "$reason"
fi
exit 1
