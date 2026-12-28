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
- Les scénarios **M24** et **M26** vérifient les deux hôtes réels sans compte, sans envoi et sans quota.
  Le premier lancement sur un profil vierge télécharge le paquet épinglé, sauf si un paquet
  local a été fourni par `INSER_HARNESS_PACKAGE`.
- Les scénarios réels qui interrogent un modèle utilisent les connexions Claude Code
  (OAuth du Mac) et Codex de la machine, le réseau et une partie du quota.
- **D41** installe Hono en Auto puis Zod en Yolo avec le vrai Bash et Claude Code, sans
  carte et sans nommer de magasin pnpm : le deuxième ajout doit retrouver celui du premier.
- **D42** joint le registre puis example.com sans carte avec Claude Code, dont le classifieur
  a jugé la commande. La session passe ensuite à Grok, que rien ne juge : deux connexions à
  example.com passent avec un seul « Autoriser pour ce tour ». Il faut aussi Grok connecté.
  Il faut Node 22 ou plus récent et pnpm 12 accessibles dans le bac à sable, ainsi
  qu’un accès au registre npm public. Les installations restent dans le profil jetable.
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
M26 passe en Studio en français à 720 × 480. Il contrôle le sélecteur de projets,
la recherche au clavier, le repli de la barre latérale et les brouillons longs.
Il relance Inser sous Kernel en clair puis sous Bash en sombre. Les captures permettent
de vérifier le rendu des deux thèmes. Le profil reste sans projet et sans fil envoyé.
D32 prépare deux fichiers Git de recette. Avec Claude Code Haiku 5.5, il utilise deux
tours sur Kernel puis deux sur Bash. Dans « Non commité », il annote trois lignes
retirées et cinq lignes ajoutées. Il ajoute au brouillon la sortie d’erreur du vrai
terminal puis retire la première note. Après relance, il relit les pièces enregistrées
avant toute tentative d’envoi de la revue. Il déplace les cinq lignes, vérifie le refus,
rattache explicitement la note et relit le message exact admis par le journal.
Les deux lectures de contrôle concernent les seuls journaux du profil jetable.
D34 vérifie sur les deux hôtes le choix de deux dépôts contenant chacun un `src/index.rs`.
Le profil temporaire contient uniquement les projets d’essai `api` et `client`. La commande
`harness_test_roots` de la construction `automation` remplace le sélecteur de dossiers
après vérification du profil. La nouvelle session vérifie les racines comme pour un choix manuel.
Ce scénario contrôle l’accord demandé sous Kernel puis Bash, le retour au projet principal
et l’ouverture d’un brouillon distinct par dépôt. Il vérifie les cibles après relance et
l’intégrité des fichiers, sans envoyer de message au modèle.
D63 utilise les mêmes dépôts avec trois tours réels de Claude Code Haiku 5.5 sous Kernel.
Une écriture acceptée dans `client`, une écriture refusée, l’annulation de ce seul dossier,
puis une nouvelle carte après relance. Le lanceur compare les deux fichiers à chaque étape.
D65 rejoue ce parcours sous Bash, où l’agent écrit dans `client` par la commande `put`.
D66 publie `client` depuis la fenêtre « Publier », sous Kernel puis Bash, avec un tour réel par hôte.
Les dépôts distants sont dans le profil temporaire : aucun envoi ne le quitte et aucune PR ne s’ouvre.
D44 crée deux journaux synthétiques Codex et Claude avec le même identifiant externe.
La commande sans argument `harness_test_import` passe les fichiers du seul profil de test
au lecteur utilisé par le sélecteur. Le scénario vérifie la lecture et le réimport après relance sous Kernel
et Bash, le dépliage d’un message long, la copie dans le brouillon et les empreintes des sources.
Les historiques de l’utilisateur ne sont pas nécessaires et le brouillon reste local.

D60 mélange deux identifiants Codex et place des lignes internes avant le premier
message Claude. Ouvrir les archives avant et après relance. Choisir « Reprendre les
derniers échanges » puis annuler pour vérifier le retour de la sélection manuelle.
Après confirmation, le lanceur compare le brouillon enregistré aux six messages
attendus, avant puis après relance. Aucun moteur ne doit démarrer.

D62 reprend les deux journaux de D44 sur un nouveau profil. Entre l’aperçu et le
clic sur « Importer », le lanceur remplace « abricot » par « potiron » dans la
première question Codex, sans changer la longueur du fichier. Le scénario vérifie
le refus, puis la détection du conflit sur un nouvel aperçu. Après redémarrage,
les deux questions d’origine sont toujours présentes. Le lanceur rétablit ensuite
le corpus initial avant de refaire les contrôles avec Bash.

D46 vérifie que la saisie de `/goal` sans l’option Kernel, puis sous Bash avant et après
relance, conserve le même brouillon. Chaque hôte explique le refus sans ouvrir de tour.
D47 envoie deux pièces de test à Claude Code Haiku 5.5 sur le Kernel de développement.
Il ajoute une autre pièce au brouillon puis annule le message en gardant les fichiers.
Il retire la première pièce d’origine. Les deux autres doivent rester disponibles après relance.
Rétablir le message retire uniquement sa dernière pièce, sans envoyer le brouillon. Le presse-papiers doit être vide ou
contenir du texte simple pour permettre sa restauration.
D48 vérifie la reprise de la conversation sous Kernel puis Bash. Il consomme trois tours
courts par hôte sur Claude Code Haiku 5.5. Le second message écrit un mot dans un fichier.
Après annulation, redémarrage, rétablissement puis nouvelle annulation, le modèle doit citer
uniquement le premier mot sans outil. Les sept octets écrits au second tour doivent subsister.
D49 et D50 utilisent le Kernel de développement et Claude Code Haiku 5.5. D49 ferme le fil
avant chaque décision et relance Inser avec la note de révision encore en attente. Il faut trois
tours pour proposer le plan, le réviser puis l’approuver. Une visite de Bash entre les deux
premiers tours vérifie l’isolation de la note. D50 interrompt une question à choix
unique après la saisie de « JADE » dans « Autre ». Le contenu doit revenir dans le champ et
ne partir qu’après le clic sur « Répondre ». Prévoir jusqu’à deux tours pour la question.
D51 reprend le parcours de D47 sur une nouvelle session Bash avec les mêmes précautions
pour le presse-papiers et un tour de Claude Code Haiku 5.5.
D52 interrompt une commande Bash de 60 s dès son apparition, puis demande une réponse
sans outil à Claude Code Haiku 5.5. Le fil doit afficher l’interruption sous trois secondes.
D53 replie, déplie et copie une proposition de plus de vingt lignes dans le brouillon
ordinaire. Le lanceur compare ce Markdown à la proposition du Kernel. Il vérifie qu’un
seul tour a démarré, sans exécution ni envoi de la note. Prévoir un tour de Claude Code
Haiku 5.5 et un presse-papiers texte, restauré en fin de parcours.
D54 déplace vers une fenêtre détachée le fil dont le premier plan attend une confirmation.
La révision dans cette fenêtre remplace la proposition et le retour à la fenêtre principale exige
une nouvelle confirmation. Le scénario annule cette confirmation et ne passe jamais en Auto.
Prévoir deux tours courts de Claude Code Haiku 5.5 sur Kernel.
D55 ouvre le diff après un tour de Claude Code Haiku 5.5 sur chaque hôte. Il arrête le seul
processus de la famille vérifiée dans l’instance de recette. Pendant la coupure, la dernière
lecture reste affichée et identifiée. Après reconnexion, la portée doit réapparaître, le
témoin de sept octets doit être intact et les deux brouillons se voient sur les captures.
Le dossier contient déjà le fichier de Kernel au premier message sous Bash.
D56 interrompt le premier tour de chaque hôte dès que le bouton d’arrêt apparaît.
Kernel puis Bash doivent confirmer l’arrêt dans les deux secondes qui suivent Échap.
Le second tour doit répondre GNOP. Prévoir deux tours par hôte sur Claude Code Haiku 5.5.
D57 puis D58 vérifient trois remarques sur un fichier renommé. Sous Kernel, le premier
tour renomme le fichier de recette et modifie uniquement le nom d’une fonction. Sous Bash,
le lanceur prépare le même renommage dans l’index du projet temporaire avant d’ouvrir
l’application. La portée Non commité s’appuie alors sur deux noms attestés par Git.
Sur les deux hôtes, monter au clavier la remarque de contexte entre les deux définitions,
relancer Inser, vérifier les brouillons, envoyer une seule fois et relire le journal.
Prévoir deux tours de Claude Code Haiku 5.5 par scénario.

D59 démarre quatre tours de Claude Code Haiku 5.5 sous Kernel, puis quatre sous Bash.
Après une première annulation de `/clear`, l’agent retrouve le mot du premier tour.
Le deuxième essai vérifie le choix et le brouillon enregistrés avant la fermeture.
Après relance, un seul envoi ouvre une conversation neuve. Relancer encore et vérifier
que seul le nouveau mot est rappelé. Les contrôles portent aussi sur les admissions,
la reprise et la séparation des deux conversations.

M25 crée un worktree avec `/wt` depuis le message, y démarre une session, puis le supprime.
Son en-tête `Projet : git` prépare un dépôt d’un commit, `projet/app`, dans la racine temporaire
du scénario et le fait connaître à Inser. D43 fait de même avec Kernel puis Bash en quatre
tours de Claude Code Haiku 5.5. Après le premier tour sur place, préparer un `/wt` et activer
les travailleurs d’écriture. Kernel doit refuser ce dépôt déjà utilisé sur place. L’essai
vérifie l’absence de copie et de fichier, désactive les travailleurs et envoie le brouillon
conservé. Sur chaque hôte, le fichier du second tour doit se trouver dans la copie seule.
D45 exécute deux tours courts de Claude Code Haiku 5.5 par hôte, d’abord sous Kernel puis
sous Bash. Pendant la lecture différée du fichier du projet, un message part dans la file et
une autre consigne guide le tour actif. Le premier tour doit tenir compte de la consigne en
conservant le contenu du fichier. Le tour suivant doit répondre au message en file.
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
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^M26-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D32-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D34-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D6[35]-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D43-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D(44|60)-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D45-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D46-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D47-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D48-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D(49|50)-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D(51|52)-'
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D5[3-9]-'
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

Le lanceur définit `ORCHARNESS_MASK_HOST=1` pour les essais réels. Dans le
paquet de développement, Kernel et Bash masquent les valeurs locales connues
(compte, dossier personnel, nom et courriel présents dans l’environnement)
dans les sorties de commandes. Ce réglage ne couvre ni les données absentes
de l’environnement ni les anciens paquets. Garder les projets et consignes
entièrement fictifs et relire les captures avant de les joindre à une fiche.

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
| `verifier-fruit <kernel ou bash>` | D48 et D55 contrôlent les sept octets du témoin du projet sur l’hôte choisi. |
| `menu-extrait` | D32 ouvre le menu sur la sélection courante du vrai terminal. |
| `verifier-brouillon-revue <kernel ou bash>` | D32 contrôle la consigne et les deux pièces après relance. La moindre autre ligne de terminal bloque l’essai. |
| `decaler-revue` et `remettre-revue` | D32 déplace les lignes de `fruits.txt` ou revient à l’état initial entre les hôtes. Le contenu, le dossier et le fichier sont contrôlés avant l’écriture. |
| `verifier-revue-bloquee <kernel ou bash>` et `verifier-revue <kernel ou bash>` | D32 exige un seul tour avant rattachement, puis une seule revue avec le bon commentaire, ses cinq lignes et l’extrait du terminal. |
| `verifier-brouillon-renommage <kernel ou bash>` et `verifier-renommage <kernel ou bash>` | D57 et D58 contrôlent les deux noms, les côtés, la ligne de contexte et l’ordre des trois remarques avant l’envoi puis dans le texte réellement reçu. |
| `verifier-contexte-arme <kernel ou bash>` et `verifier-nouvelle-conversation <kernel ou bash>` | D59 vérifie le choix et le brouillon sauvegardés, puis la coupure effective des échanges antérieurs dans le journal privé du profil de recette. |
| `verifier-plan-copie` | D53 compare le texte collé au plan du journal du profil jetable, saut de ligne final inclus. Aucun chemin admis. |
| `ajouter-dossier-test` et `verifier-racines [api=N client=N]` | D34 et D63 ajoutent `client` puis comparent les deux `src/index.rs`. Sans argument, les contenus d’origine. `*` accepte une version que le moteur peut encore écrire. |
| `verifier-publication N` | D66 relit les dépôts distants du profil temporaire. `client` a N commits sur `inser/recette`, avec le seul `src/index.rs`. `main` et `api` n’ont pas bougé. |
| `choisir-historiques-test` et `verifier-historiques` | D44, D60 et D62 utilisent seulement les deux journaux créés par le lanceur dans le profil temporaire. Vérification des noms, des liens et du contenu de chaque fichier. Seul D62 accepte l’argument `divergent`. |
| `changer-historique <divergent ou initial>` | D62 vérifie le contenu et l’identité du fichier ouvert avant d’écrire sept octets à une position connue. Aucun chemin fourni par la fiche n’est accepté. |
| `verifier-extrait-recent <kernel ou bash>` | D60 attend l’enregistrement du brouillon complet et vérifie l’absence de lancement de session. |
| `verifier-copie-geree <créée, libérée ou recréée>` | D61 relit le journal Bash, les deux dossiers du profil jetable et le reçu. Après relance, aucun dossier ne revient avant le nouvel envoi humain. |
| `verifier-fichier [!]<chemin>` | avec l’en-tête `Projet : git`, exige que ce chemin existe dans le dossier du projet de recette, ou n’existe pas avec `!` |
| `fenêtre <index>` | sélectionne une fenêtre de la liste MCP `windows` pour les prochains `run_flow` et la capture finale. Le lanceur cible l’index `0` au démarrage et après `relancer-app` |
| `arreter-harness` | SIGTERM au seul hôte de la famille vérifiée, enfant direct de l’instance du scénario. Un choix absent ou ambigu arrête le scénario. |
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
