# Tests e2e du mode Agents (thread et compositeur)

## But

Rejouer des parcours d'usage réels du fil (thread) et du compositeur du mode Agents, sur l'app
compilée, pilotée comme un utilisateur (clics, frappes, touches) par
mcp-app-desktop et son pont GPUI (`gpui-mcp-app-desktop`, feature
`automation` d'`inser-app`). Chaque plainte d'usage devient un scénario rejouable, rangé par
difficulté :

| Dossier | Niveau | Ce qu'on y met |
|---|---|---|
| `1-basique/` | basique | un geste du compositeur, harness simulé, quelques secondes |
| `2-moyen/` | moyen | un tour complet (réel ou simulé), file, approbations, reprise |
| `3-difficile/` | difficile | deux choses en même temps : mode pendant une carte, arrêt pendant un outil, deux sessions, pièce jointe, harness qui redémarre |
| `4-tres-difficile/` | très difficile | pannes et longues durées : harness tué, flux long + défilement, canal de mise à jour, approbations croisées |
| `5-pratiquement-impossible/` | pratiquement impossible | courses et conditions extrêmes : clavier dans la même seconde, « perte réseau », 50 messages en file, fermeture d'inser en plein tour |

`commun/` contient les sous-flows partagés (attendre que l'app soit prête, nouvelle session, choix
du moteur, passage en Auto) ; `fixtures/` les fichiers utilisés par les scénarios.

## Prérequis

- macOS (le pont GPUI, les captures et le presse-papiers `pbcopy`/`osascript` le supposent).
- `mcp-app-desktop` dans le `PATH` (`which mcp-app-desktop`).
- `bun` (jamais npm) et la chaîne Rust du dépôt.
- Le scénario **M24** vérifie les deux hôtes réels sans compte, sans envoi et sans quota.
  Le premier lancement sur un profil vierge télécharge le paquet épinglé, sauf si un paquet
  local a été fourni par `INSER_HARNESS_PACKAGE`.
- Les scénarios réels qui interrogent un modèle utilisent les connexions Claude Code
  (OAuth du Mac) et Codex de la machine, le réseau et une partie du quota.
- **D41** installe Hono en Auto puis Zod en Yolo avec le vrai Bash et Claude Code, sur
  l’épingle Orcharness 0.0.2 : le registre npm demande une carte, accordée pour le tour.
- **D42** attend un Bash plus récent : le registre s’ouvre sans carte, puis deux connexions à
  example.com passent avec un seul « Autoriser pour ce tour ». Marqué « échec attendu » tant
  que l’épingle reste à 0.0.2 ; le harness n’annonce aucune capacité qui permette de le sauter.
  Il faut Node 22 ou plus récent et pnpm 12 accessibles dans le bac à sable, ainsi
  qu’un accès au registre npm public. Les installations restent dans le profil jetable.
  Les deux messages nomment le même magasin pnpm du projet (`--store-dir .pnpm-store`) :
  sur la préversion signée 0.0.2, chaque tour a un autre dossier personnel dans le bac à
  sable, et le magasin par défaut changerait au deuxième ajout.
- Chaque scénario a ses propres dossiers de données. Le lanceur vérifie le PID et le chemin
  de son binaire de test avant de cibler son noyau enfant, même si plusieurs profils utilisent
  le même paquet. Un `make dev` déjà en cours reste indépendant.
- B07 et D05 modifient le presse-papiers du Mac. La restauration ne couvre que le texte.
  Pour conserver les données du presse-papiers, préférer les tests en mémoire
  `cargo test -p inser-agents-shell --lib quick_start::paste_tests` et exclure ces deux YAML.

Les nouveaux parcours simulés couvrent le Board compact (B08), le passage de l’anglais
par défaut au français après relance (B09), une question multiple
et une approbation concurrente (M08), le commentaire de diff dans un brouillon (M09),
l’aperçu d’une écriture puis son refus motivé (M10) et la reprise d’une question dans
le chat latéral avec conservation de la saisie (M11). M12 conserve la file en anglais pendant
l’ouverture du contexte. M13 vérifie le brouillon en fermant puis rouvrant la carte de session, puis en ouvrant
la revue, où le même bouton permet de consulter la carte flottante, et en la refermant. M14 vérifie que le nouveau volet reçoit le focus et que les deux
brouillons survivent aux changements de disposition et à la réouverture du deuxième volet.
M15 suit quatre brouillons entre la grille, les quatre colonnes et le retour à un seul volet.
M16 passe au template Studio, replie les groupes de sessions, ajoute un volet par le menu « ⋯ »,
relance l'application puis revient à Classique sans perdre le brouillon.
M17 parcourt l'arbre des projets : sessions arrêtées sous leur projet, pli d'un projet, recherche,
« + » d'un projet, relance, puis rangement par état.
M18 conserve un brouillon pendant la recherche de commandes, le retour des réglages et le
changement de page vers les sessions. Depuis le champ d’un nouvel onglet, il ouvre les
changements, puis un fichier par ⌘P et le retrouve dans les fichiers récents. ⌘N garde ensuite le brouillon du second volet
et son point d’insertion.
M19 ouvre le sélecteur de session par ⌘. dans une fenêtre de 720 × 480, rejoint une demande
sans y répondre, revient par l’historique puis ouvre un nouveau brouillon.
M20 modifie l’ordre et la visibilité des sections de la fiche, la rouvre et rétablit les choix
initiaux. M21 utilise deux tours réels de Claude Code dans le dossier isolé de la session.
Il vérifie les actions des deux SVG produits, puis la disparition des aperçus au tour suivant.
M22 vérifie à 720 × 480 le bouton qui ouvre l’autre fenêtre, depuis les réglages puis barre latérale
repliée. Les chevrons ramènent du Board au brouillon, et le raccourci passe d’une fenêtre à l’autre
sans en ouvrir une troisième ni perdre la saisie.
M23 active les capacités RPC 4 simulées, vérifie le filtre ChatGPT et les historiques
locaux, puis les pages Claude Code et Développement.
M24 lance le vrai paquet sur Mac, vérifie Kernel, bascule vers Bash, revient au brouillon
Kernel et relance Inser sur Bash. Le scénario vérifie le profil RPC à chaque étape,
sans connexion à un compte ni envoi de message. Le paquet doit contenir les deux hôtes.
M25 crée un worktree avec `/wt` depuis le message, y démarre une session, puis le supprime.
Son en-tête `Projet : git` prépare un dépôt d’un commit, `projet/app`, dans la racine temporaire
du scénario et le fait connaître à Inser. D43 fait de même avec les vrais moteurs, Kernel puis Bash,
en quatre courts tours de Claude Code : d’abord sur place, puis dans un worktree de `/wt`, dont le fichier
ne doit pas apparaître dans le projet.
D07 détache la session avec `cmd+shift+n` (raccourci `ctrl-shift-n` adapté
à macOS), modifie le brouillon et ouvre Changes dans la fenêtre secondaire. Au premier retour,
le fil principal doit afficher le brouillon modifié et garder sa revue fermée. D07 détache
ensuite la session avec la recherche « closed » active. Entrée passe de la première à la
deuxième occurrence dans la nouvelle fenêtre, puis à la troisième après le retour, sans
envoyer le brouillon.
Les tests GPUI de `view/panel_tests.rs` mesurent les limites du fil et de
la saisie pendant le redimensionnement et les animations. La [recette des deux daemons](../docs/reviews/2026-12-12-ade.md)
distingue ces simulations des vérifications RPC avec Kernel et Bash.

## Lancer

```sh
bun e2e/run.ts liste                          # tous les scénarios, harness et statut déclaré
bun e2e/run.ts liste --niveau 1 --harness simulé
bun e2e/run.ts lance --niveau 1               # compile (target/e2e) puis joue le niveau basique
bun e2e/run.ts lance --filtre '^B09-'         # anglais sur profil vierge, puis français après relance
bun e2e/run.ts lance --harness réel --filtre '^M24-'  # sur Mac, Kernel puis Bash sans appel de modèle
make dev-harness
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D4[01]-'
bun e2e/run.ts lance --filtre 'B02|M05'       # par motif (regex sur l'id ou le titre)
bun e2e/run.ts lance --niveau 2,3 --sans-build --garder-donnees
bun test ./e2e/run.test.ts                    # tests du lanceur lui-même (sans app)
bun e2e/run.ts lance --harness simulé --filtre '^(?:B(?!07)|M|D(?!05)|T|P)[0-9]'
```

`lance` fait, pour chaque scénario :

1. `cargo build -p inser-app --features automation` avec `CARGO_TARGET_DIR=target/e2e` (une fois,
   sauf `--sans-build`) ;
2. une racine neuve `$TMPDIR/inser-e2e-<id>-…` par scénario, avec des dossiers distincts :
   `inser` pour `INSER_DATA_DIR`, `orcharness` pour `ORCHARNESS_KERNEL_DATA` (Kernel),
   `orcharness-bash` pour `ORCHARNESS_BASH_DATA` (Bash) et `harness` pour `TERMORCHARNESS_DATA`
   (anciens paquets). Ces valeurs remplacent celles du shell. En harness simulé, s'ajoute
   `INSER_HARNESS=mock` ; en harness réel, `INSER_E2E_ROOT` donne la racine absolue à la garde d'Inser ;
3. démarre le serveur MCP `mcp-app-desktop` sur stdio (le lanceur est un client MCP), `launch` de
   `target/e2e/debug/inser --agents` ;
4. harness réel uniquement : avant chaque morceau, contrôle du profil (voir ci-dessous) ;
5. `run_flow` du scénario, morceau par morceau (voir « Actions d'hôte ») ;
6. capture finale, journal de l'app, `stop` (l'app et son harness sont arrêtés), suppression des
   dossiers de données (sauf `--garder-donnees`).

### Contrôle du profil réellement ouvert (harness réel)

Avant chaque morceau `run_flow` d'un scénario réel, le lanceur appelle `invoke` avec
`{session, command: "harness_test_profile", args: {}, timeout_ms}` sur l'instance courante.
Le pont stdio peut préfixer le résultat par `harness_test_profile → (0s)` avec la durée
de l’appel. Le lanceur reconnaît ensuite trois formats JSON. `{"state":"pending"}`, `{"state":"failed","reason":…}` et
`{"state":"ready","family":"kernel"|"bash"|"legacy","dataDir":…,"rpcProtocol":4|2|1|null,"epoch":…,"fallback":…}`.
Une clé en plus ou en moins, un autre type ou un texte non JSON arrêtent le scénario.

- `pending` : nouvelle lecture toutes les 250 ms, pendant au plus 60 s et jamais au-delà du temps
  restant du scénario. Une annulation pendant l'attente ou pendant une lecture empêche le morceau.
- `ready` : après résolution physique des liens, `dataDir` doit être le dossier de la famille
  active (`orcharness`, `orcharness-bash` ou `harness`) et rester sous la racine du scénario.
  `fallback: true` (repli Bash → Kernel) exige la famille `kernel` et son dossier, et le repli est
  noté dans le déroulement. Un paquet historique RPC 2 (`legacy`) est accepté avec son dossier `harness`.
- Refus avant tout tour, verdict « erreur du lanceur » : dossier extérieur, autre profil du
  scénario (y compris par un lien interne), lien sortant, racine elle-même, `dataDir` nul ou
  introuvable, réponse absente (commande inconnue de l'app, pont muet), `failed`, délai dépassé.
  La cause donne la famille, le chemin attendu et le chemin reçu, ou dit pourquoi il manque.
  Seule la racine temporaire du scénario est supprimée : un lien n'est jamais suivi.
- Époque : chaque lecture vaut pour la session lancée et une époque qui recule, ou une famille qui
  change sans nouvelle époque, sont refusées. `relancer-app` repart d'une nouvelle session, relue
  avant son premier morceau ; même famille, même profil temporaire. Un changement de famille est
  noté (`famille bash → kernel`).
- Après `tuer-harness` ou `arreter-harness`, le lanceur exige une nouvelle époque.
  Il accepte de constater la panne pendant le premier morceau sans preuve valide uniquement
  pour les attentes, les captures, les assertions et le bouton facultatif de relance. La
  directive `# @hôte: verifier-profil` sépare ce constat des actions suivantes et impose
  une nouvelle lecture. Après `geler-harness`, le même constat est permis. Le dégel ne
  change pas l’époque. Un chemin annoncé reste vérifié dans tous les cas.
- Dans le binaire piloté avec `INSER_E2E_ROOT`, Inser vérifie aussi la preuve de la
  connexion et le dossier physique avant chaque démarrage, reprise, envoi ou guidage.
  Une relance en cours de morceau rend l’ancienne preuve inutilisable.

Les scénarios simulés n'appellent jamais `harness_test_profile` et n'ont pas besoin de daemon.

Les scénarios passent en série. Une relance attend la confirmation de fermeture de la session
précédente. En cas d'arrêt non confirmé, le lanceur interrompt la campagne, indique le dossier
conservé et signale une erreur même si toutes les étapes du scénario ont réussi.
Ctrl+C et SIGTERM ferment le pilote et son application. Une interruption, un échec ou une erreur du
lanceur donnent un code de sortie 1. Un échec attendu ne fait pas échouer la campagne.

### Jouer un scénario à la main (agent avec l'outil MCP)

```sh
bun e2e/run.ts prepare --harness réel   # crée les dossiers isolés et affiche l'appel `launch`
bun e2e/run.ts prepare --langue en      # profil vierge pour B09, harness simulé
```

Chaque `prepare` crée sa propre racine : deux instances pilotées en parallèle ne partagent ni
journal ni verrou. En harness réel, `prepare` ajoute `INSER_E2E_ROOT` et affiche l'appel
`invoke harness_test_profile` et le dossier attendu de chaque famille. Avant le premier
`run_flow`, et après chaque relance ou panne du harness, faire cet appel et ne rien envoyer
tant que la réponse n'est pas `ready` avec ce dossier (vérifier avec `realpath`).

Puis, avec les outils mcp-app-desktop : `launch` avec l'objet affiché, `run_flow` avec
`file` = chemin absolu du `.yaml`. Si le scénario contient des lignes `# @hôte: …`, `run_flow`
les ignore (ce sont des commentaires) : jouer à la main l'action indiquée à cet endroit (ou
copier les morceaux dans des fichiers séparés, comme le fait le lanceur). Finir par `stop`, puis
supprimer le dossier affiché par `prepare` (`chmod -R u+w` d'abord : le harness rend son
environnement Python en lecture seule).

## Lire les résultats

`e2e/results/<horodatage>/` (ignoré par git) :

- `resume.md` : un tableau scénario → verdict, durée, cause, première capture ;
- `resultats.json` : la même chose, avec la sortie complète de chaque morceau ;
- `<niveau>/<id>/` : `deroulement.txt` (tableau d'étapes de `run_flow`, ✓/✗/~ par étape),
  `partie-N.yaml` (ce qui a été joué), `journal-app.txt` (sortie de l'app), et les captures :
  celles demandées par `takeScreenshot`, `failure-step-N.png` à l'étape qui a échoué, `fin.png`.

Verdicts :

| Verdict | Sens |
|---|---|
| passé | le scénario a fait ce qu'il attend |
| échoué | régression, ou scénario « à vérifier » qui ne passe pas : lire la cause et la capture |
| échec attendu | le défaut connu (statut « échec attendu ») est toujours là |
| passé (retirer la marque) | un défaut connu est corrigé : passer le statut à « doit passer » |
| erreur du lanceur | l'app n'a pas démarré, flow illisible, délai max dépassé, profil du harness refusé : défaut d'outillage ou d'isolation, pas du produit |

`deroulement.txt` contient aussi une entrée « profil du harness » par contrôle : famille, RPC,
époque et dossier, repli ou changement de famille, ou la cause du refus.

## Conventions d'un scénario

Un scénario = un fichier `.yaml` au format Maestro accepté par `run_flow`, dans le dossier de son
niveau, nommé `<lettre><nn>-<slug>.yaml` (B basique, M moyen, D difficile, T très difficile,
P pratiquement impossible). En tête, un bloc de commentaires `# Clé : valeur` (les lignes de suite
sont indentées) :

```yaml
# Scénario      : B02 · L'envoi est instantané
# Objectif      : pourquoi ce parcours compte (la plainte d'origine si c'en est une)
# Harness       : simulé            # ou réel — lu par le lanceur
# Langue        : fr
# Fenêtre       : 720x480
# Préconditions : moteur, mode, harness, logins, données
# Étapes        :
#   1. …
# Attendu       : ce qui doit être vrai à la fin
# Budget        : délais chiffrés (ex. bulle visible < 150 ms)
# Statut        : doit passer       # ou « échec attendu — <plainte> », ou « à vérifier » — lu par le lanceur
# Délai max     : 600               # facultatif, secondes, lu par le lanceur
name: B02-envoi-instantane
tags: [basique, simule, compositeur]
---
- runFlow: ../commun/attendre-pret.yaml
- …
```

Règles de pilotage (GPUI) :

- `Langue` accepte `en` ou `fr`. L’anglais est la langue par défaut de l’app. Avec `en`, le
  lanceur laisse le profil vierge pour tester ce comportement. Les scénarios existants
  sans en-tête `Langue` gardent leurs sélecteurs en français. Pour ces scénarios et ceux
  avec `fr`, le lanceur crée `inser/roaming/appearance.json` dans le dossier temporaire
  du scénario avant le premier démarrage. Il conserve tout fichier existant et réutilise
  le même profil lors de `relancer-app`. La commande manuelle `prepare` utilise `fr`
  sauf si on précise `--langue en`.
- `Simulation` est facultatif. La valeur `guidage` de D31 active la consigne en cours
  de tour sur le double Codex à un seul compte. Un scénario réel ignore cette option.
- `Fenêtre` est facultatif. En pixels logiques, de `720x480` à `7680x4320`, ce champ
  alimente `INSER_AUTOMATION_WINDOW_SIZE` dans le seul processus de test. Par défaut,
  le pilotage utilise 75 % de la largeur et de la hauteur de l'écran principal
  (1 296 × 838 points sur un MacBook Pro 16″ en 1 728 × 1 117). B08 et M10
  demandent explicitement la taille minimale. Le lancement normal reste inchangé.
- Sélecteurs par rôle + nom accessible, texte ou label ; pas de CSS. Le nom est une sous-chaîne
  insensible à la casse et doit désigner **un seul** élément visible : un titre de session est
  à la fois un bouton de la barre latérale et le titre du fil, d'où `role: heading` ou
  `role: button` pour lever l'ambiguïté. Choisir des réponses attendues absentes de la consigne
  (« pong à l'envers » → `GNOP`).
- `inputText` **remplace** le contenu du champ (il n'a pas d'option d'ajout) ; un `\n` dans le
  texte est inséré comme saut de ligne, pas comme Entrée. Pour ajouter quelques caractères :
  `pressKey` touche par touche.
- Toujours `tapOn` le compositeur avant `inputText` / `pressKey` : `type`/`press` avec cible sur
  ce champ échouent (« did not take the focus after a click »).
- Un budget de temps s'écrit `extendedWaitUntil` avec `timeout` en ms et un `label` qui commence
  par « budget : ». La mesure inclut la latence du pont (~10 ms par relevé).
- Les tours réels passent par `../commun/choisir-claude-code.yaml` ou `choisir-codex.yaml` ;
  `mode-auto.yaml` évite les approbations quand le scénario n'en parle pas.

### Actions d'hôte

Une ligne de commentaire `# @hôte: <action> [argument]` entre deux commandes coupe le flow : le
lanceur joue le morceau précédent, exécute l'action sur la machine, puis le morceau suivant.

| Action | Effet |
|---|---|
| `verifier-profil [kernel\|bash]` | relit le profil avant le prochain morceau réel. Avec un hôte explicite, un autre hôte ou un repli fait échouer le contrôle |
| `presse-papiers <texte>` | met le texte (`\n` = saut de ligne) dans le presse-papiers ; restauré à la fin |
| `presse-papiers-fichier <chemin>` | met une référence de fichier (relatif à `e2e/`) dans le presse-papiers |
| `pause <ms>` | attend |
| `verifier-fichier [!]<chemin>` | avec l’en-tête `Projet : git`, exige que ce chemin existe dans le dossier du projet de recette, ou n’existe pas avec `!` |
| `fenêtre <index>` | sélectionne une fenêtre de la liste MCP `windows` pour les prochains `run_flow` et la capture finale. Le lanceur cible l’index `0` au démarrage et après `relancer-app` |
| `arreter-harness` | SIGTERM au noyau isolé, enfant direct de l'instance du scénario |
| `tuer-harness` | SIGKILL au même noyau isolé |
| `geler-harness` / `degeler-harness` | SIGSTOP / SIGCONT au daemon isolé et à ses descendants (l'agent) |
| `relancer-app` | demande au pilote d’arrêter le processus et ses enfants par signal, puis relance l’app sur les mêmes données. Le gestionnaire de fermeture GPUI peut ne pas s’exécuter |

Pour rejouer D07 à la main, lancer ses cinq morceaux dans une même application avec
le paramètre MCP `window` successivement à `0`, `1`, `0`, `2`, puis `0`. La fenêtre 1
se ferme après le premier retour. La fenêtre ouverte avec la recherche active reçoit
l’index 2. Vérifier qu’Entrée change l’occurrence trouvée et conserve le brouillon.

### Déplacer une session à la souris sur Mac

Avec un pont GPUI et un pilote qui exposent la géométrie dans `windows`, on peut
rejouer le premier aller-retour de D07 par glissement. L’activation est explicite car ce contrôle
place les fenêtres de test au premier plan. La campagne normale reste en arrière-plan.

1. Reprendre le début de D07 jusqu’au premier brouillon. Lire `windows`, puis appeler
   `invoke` avec `command: "activate_window"` et `window: 0`. Attendre que le fil soit visible.
2. Prendre la référence de la session dans la liste avec `snapshot`. Sur le MacBook
   de 16 pouces avec une fenêtre centrée de 1 296 × 838 points, utiliser `drag` avec
   cette référence dans `from`, `to: "point(1361,410)"` et `steps: 36`. Le point doit
   être sur le bureau, hors des fenêtres d’Inser de cette instance.
3. Vérifier les deux fenêtres avec `windows` et le brouillon avec `assertVisible` dans
   `run_flow`. Le texte d’un champ nommé est accessible à l’assertion même quand
   `snapshot` n’affiche que le nom de ce champ.
4. Pour revenir, activer la fenêtre secondaire, y reprendre la référence de l’onglet
   et viser une partie visible de la principale. Sur le même écran, soustraire
   l’origine de la secondaire à celle de la principale et ajouter la position dans
   la principale. Avec des origines de (432, 126) et (216, 135), `point(-141,449)`
   vise (75, 440) dans la principale. Vérifier le texte et l’absence de tour lancé.

Le presse-papiers est restauré en texte seulement : un contenu non textuel (image, fichier) copié
avant la campagne est perdu.

## Ajouter un scénario

1. Copier le scénario le plus proche dans le bon niveau, renommer, remplir l'en-tête.
2. Explorer l'écran avec mcp-app-desktop (`launch` comme `prepare` l'affiche, `snapshot` pour
   les rôles et noms exacts) avant d'écrire les sélecteurs.
3. `bun e2e/run.ts lance --filtre <id> --sans-build` jusqu'à ce que le scénario échoue pour la
   bonne raison (cause et capture lisibles) ou passe.
4. Un défaut connu non corrigé : `Statut : échec attendu — <plainte>`. Quand il passe, le
   lanceur le signale (« passé (retirer la marque) ») : repasser en `doit passer`.
5. `bun test e2e/run.test.ts` (vérifie entre autres que tous les en-têtes se lisent).

## Ce qui est automatisé, et ce qui ne l'est pas

- **De bout en bout** : compilation, isolation, lancement, rejeu, actions d'hôte, captures,
  journaux, verdicts et résumé, par `bun e2e/run.ts lance`, sans agent.
- **Pas d'horloge fine** : un budget « < 150 ms » est vérifié à la granularité du pont (relevés
  successifs), pas à la frame près.
- **Perte réseau** : approchée par le gel du harness (`geler-harness`) ; une vraie coupure par
  processus demande root. Le scénario P02 dit comment la faire à la main.
- **Sélecteur de fichiers natif** : non pilotable ; D05 colle une référence de fichier à la place.
- **Bulle utilisateur** : pas de rôle ni d'id propre ; on la repère par son bouton « Copier le
  message » (unique tant que l'agent n'a pas répondu) ou par un texte qui n'existe qu'en elle.
- **Harness simulé** : l'horloge du mock date les tâches d'une semaine, d'où des « Travaille depuis
  182h… » dans les captures ; sans incidence sur les verdicts.

### Tâches et lecture des tickets

`D36-import-et-taches` active la simulation `taches`. La fixture présente `acme/app#12`
et `ENG-12` avec le même titre, puis modifie le ticket Linear entre liste et aperçu.
Les lectures restent dans le processus. Aucun outil de forge et aucun accès Linear réel.


### D35 · Comparer des moteurs

La simulation `comparaison` propose deux modèles Codex, Claude Code et un moteur
sans isolation. Elle vérifie le refus de ce dernier, les exclusions du dépôt,
la sélection de trois couples et la réouverture de la comparaison sans nouvel
envoi. Les copies et les moteurs sont simulés. Le parcours de recette locale
vérifie séparément les worktrees Git avec le Kernel.

### D39 · Associer un appareil mobile

`D39-association-mobile` utilise la simulation `appareils` pour la recette MOB-02 sur le poste.
Le téléphone, la tablette et l’horloge sont synthétiques. Le parcours interroge le contrôle
des droits de l’hôte en mémoire. Les écrans iOS et Android sont testés séparément.
