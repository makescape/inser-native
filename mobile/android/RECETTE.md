# Recette MOB-04 · Client Android

[DEV-INS-76](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-76) · [Registre mobile](../../.usecase/mobile.md) · [README](README.md)

Consignes pour le coordinateur, seul habilité à construire, installer et capturer. Uniquement des cibles jetables (émulateurs créés pour la recette), aucun appareil personnel, aucun compte réel, aucune publication. Les commandes `adb` ci-dessous sont indicatives et s’adaptent à l’image utilisée.

## 1. Construire et vérifier

```sh
OUT="$(mktemp -d "${TMPDIR:-/tmp}/inser android.XXXXXX")"   # dossier vide, espace volontaire
bash mobile/android/build.sh "$OUT"
cat "$OUT/apksigner-verify.txt"        # Verifies, v2 ou v3 : true
grep -E "package:|sdkVersion|targetSdkVersion|debuggable|permission" "$OUT/badging.txt"
bash mobile/android/test.sh
bun test ./mobile/android/tests/android.test.ts
```

Refus à contrôler aussi :

```sh
bash mobile/android/build.sh mobile/android/out      # refusé : sortie dans le dépôt, rien n'est créé
bash mobile/android/build.sh "$OUT"                  # refusé : sortie non vide
(cd /tmp && bash "$OLDPWD/mobile/android/build.sh" "$(mktemp -d)/apk")   # autre dossier courant : réussit
```

## 2. Cibles

| Format | Cible proposée | À consigner |
|---|---|---|
| Téléphone | Émulateur API 36, 1080 × 2400, image avec TalkBack | image, version, empreinte de l’APK |
| Tablette | Émulateur API 36, 2560 × 1600 (largeur ≥ 720 dp en paysage et en portrait) | idem |
| Ancien système | Émulateur API 26 ou 28, facultatif | retour sans `OnBackInvokedCallback` |

Installation sur cible jetable seulement, par exemple `adb -s <émulateur> install -r "$OUT/inser-companion-dev.apk"`. La clé change à chaque construction : désinstaller l’ancienne version d’abord.

## 3. États de capture

Un build débogable accepte, **au premier lancement seulement**, l’extra `inser.fixture`. L’état passe par la même revalidation qu’après une recréation.

```sh
adb shell am start -S -n lab.inser.companion.dev/lab.inser.companion.app.MainActivity --es inser.fixture thread-b-phone
```

| Nom | Destination attendue | Contenu attendu |
|---|---|---|
| `start` | Départ | « Aucun hôte associé », section Essai, quatre essais. Aucun hôte, projet ni texte témoin. |
| `hosts-phone` | Hôtes | Deux « Atelier » distingués par `host-a` (lecture seule) et `host-b` (lecture et réponse) |
| `hosts-tablet` | Hôtes | `host-a` refusé (non associé), `host-b` en lecture seule |
| `sessions-b-phone` | Sessions de B | « Fil témoin » et « Fil long », une demande en attente chacun |
| `thread-b-phone` | Fil de B | Sept événements, « témoin-B : cerise », demande `req-1` révision 2, jamais « pomme » |
| `thread-b-tablet` | Fil de B, deux volets | Même fil, « Lecture seule sur cet appareil » |
| `thread-a-phone` | Fil de A | « témoin-A : pomme », jamais « cerise » |
| `revoked` | Hôtes | Erreur « Accès révoqué », aucune donnée de B |
| `expired` | Hôtes | Erreur « Association expirée » |
| `out-of-scope` | Sessions de B | « La session enregistrée n’est plus accessible », jamais « réservé », `ses-9` ni « prune » |

Captures : `adb exec-out screencap -p > <fichier>.png`. Arbre d’accessibilité : `adb shell uiautomator dump /sdcard/ui.xml && adb pull /sdcard/ui.xml`. Thème : `adb shell cmd uimode night yes|no`.

## 4. Parcours

### MOB-04.1 · Installation vierge

1. Désinstaller, installer, lancer depuis le lanceur sans extra, sur téléphone puis tablette.
2. Attendu : écran de départ seul. `uiautomator dump` ne contient ni `Atelier`, ni `host-`, ni `proj-`, ni `ses-`, ni `cerise`, ni `pomme`.
3. Toucher « Téléphone, deux hôtes de même nom » : le bandeau affiche `trial-xxxxxxxx`, `dev-phone`, `acct-alpha`, `inser.mobile/1`. « Terminer l’essai » revient à l’écran vierge.

### MOB-04.2 · Rotation, multi-fenêtre, recréation

1. Ouvrir `thread-b-phone` (ou naviguer : essai Téléphone, `host-b`, « Fil témoin »).
2. Pivoter (`adb emu rotate`, ou `adb shell settings put system user_rotation 1`). Attendu : même fil de B, même défilement de destinations, aucun doublon d’événement.
3. Passer en écran partagé puis en fenêtre libre si l’image le permet. Sur la tablette, sous 720 dp : un volet, au-dessus : deux volets, mêmes sessions.
4. Activer « Ne pas conserver les activités » (`adb shell settings put global always_finish_activities 1`), passer à l’accueil, revenir. Puis mort du processus : accueil, `adb shell am kill lab.inser.companion.dev`, relance depuis les récents. Attendu : « Reprise de votre sélection » brièvement, puis le fil de B. Rétablir le réglage à `0` ensuite.
5. Retour système (geste et bouton) : Fil, Sessions de B, Hôtes, puis sortie de l’application. Sur Android 13 et plus, l’aperçu prédictif de retour à l’accueil n’apparaît qu’à la racine.
6. Preuve d’absence d’écriture : les tests JVM `mob04_2` vérifient que seules des lectures partent. Sur appareil, aucune action d’écriture n’existe dans l’interface.

### MOB-04.3 · TalkBack, grande police, FR et EN

1. `adb shell settings put system font_scale 2.0` (puis `1.3`). Langue : `adb shell cmd locale set-app-locales lab.inser.companion.dev --locales fr-FR`, puis `en-US`.
2. Activer TalkBack. Parcourir Départ, Hôtes (dont `hosts-tablet` et `revoked` pour les erreurs), Sessions, Fil, en portrait puis en paysage.
3. Attendu : aucun texte coupé ou superposé. Ordre : retour, titre, sous-titre, bandeau d’essai, « Terminer l’essai », état (annoncé), « Réessayer », lignes. Chaque ligne se lit d’un bloc et annonce son action (« Ouvrir l’hôte », « Ouvrir la session »). Le focus revient au titre à chaque changement d’écran.
4. `uiautomator dump` : `resource-id` stables `lab.inser.companion.dev:id/host.host-b`, `…:id/session.host-b.ses-1`, `…:id/event.host-b.ses-1.4`, `…:id/request.host-b.ses-1.req-1`, `…:id/status_message`, `…:id/retry_button`.

## 5. Registre `.usecase/mobile.md`

Le ticket ne permet pas d’écrire hors de `mobile/android/`. Lignes à reporter par le coordinateur après exécution, une par cible et par langue :

| Cas | Cible | Version système | Client | Hôte | Commande | Résultat | Preuve expurgée |
|---|---|---|---|---|---|---|---|
| MOB-04.1 | téléphone, tablette | à renseigner | `0.1.0-dev`, empreinte APK | double `inser.mobile/1` | parcours 4.1 | à renseigner | capture et `ui.xml` sans donnée d’hôte |
| MOB-04.2 | téléphone, tablette | à renseigner | idem | idem | parcours 4.2, `test.sh mob04_2` | à renseigner | captures avant et après recréation |
| MOB-04.3 | téléphone, tablette | à renseigner | idem | idem | parcours 4.3, FR puis EN | à renseigner | captures police 200 %, `ui.xml` |

Un succès sur le double ne remplace pas la vérification du contrat réel, qui n’expose encore aucune méthode `mobile_*`.
