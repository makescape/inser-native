# Racines d'une session · US19

Une session Agents a une racine principale et peut recevoir des dossiers supplémentaires sur le même hôte. Quand l’hôte annonce les droits par dossier (`rootAttributionProtocol` 1), un seul fil modifie plusieurs dépôts : chaque écriture hors du projet se décide sur une carte qui nomme son dossier. Kernel et Bash l’annoncent.

[Spécification](features/parite-agents/004-environnements/spec.md#us19) · [Contrat](features/parite-agents/004-environnements/contracts/environnements.md#us19) · [Recette](features/parite-agents/004-environnements/quickstart.md#us19)

## Code

| Rôle | Fichier |
| --- | --- |
| Négociation, forme de `harness_start` | `crates/inser-agents/src/harness/contract.rs` (`HarnessStatus::extra_directories`, `StartWithRoots`, `review_names_roots`) |
| Plan, identité, garde de départ | `crates/inser-agents/src/new_session/roots.rs` |
| Sonde locale en lecture seule | `crates/inser-agents/src/new_session/roots/probe.rs` |
| Revue, décisions, publication et reprise par racine | `crates/inser-agents/src/new_session/roots/review.rs` |
| Contrat des droits par dossier (`Card.root`, `RootChanges`, annulation) | `crates/inser-agents/src/harness/roots.rs` |
| Départ, dossiers retenus, annulation d'un dossier | `crates/inser-agents/src/store/roots.rs`, `store/connect.rs` |
| Dossiers dans l'onglet Changements | `crates/inser-agents-shell/src/context_panel/changes/folders.rs` |
| Hôte d'essai qualifié, tests seulement | `crates/inser-agents/src/new_session/roots/double.rs` |
| Sélection et panneau de Quick Start | `crates/inser-agents-shell/src/quick_start/roots.rs` |

## Démarrage

1. **Négociation.** `harness_status` doit répondre `available`, `rpcProtocol` 4 et `extraDirectoriesProtocol` 1. Une autre version, une annonce absente ou un autre RPC refusent les dossiers supplémentaires. Un hôte qui n'annonce rien ignorerait le tableau sans erreur, ce qui perdrait des racines.
2. **Identité.** Chaque dossier doit être un chemin absolu sans `..`. Inser résout ensuite le chemin canonique, l'objet du système de fichiers (appareil et nœud sous Unix) et le dépôt qui contient `.git`. `harness_folder_kind` le valide sur l'hôte. Si l'hôte répond `missing`, sa réponse l'emporte sur la sonde.
3. **Plan.**
   - Un alias ou un doublon est retiré de la liste envoyée et reste affiché.
   - Une imbrication, un même dépôt, une absence, un chemin relatif ou un autre hôte bloquent le départ jusqu'au retrait du dossier.
   - Sur macOS et Windows, la comparaison des chemins ignore la casse.
4. **Accès réel.**
   - La principale suit le placement annoncé : worktree isolé ou dossier direct.
   - Un dossier supplémentaire reste en accès direct, même si l'hôte y propose un worktree. La sélection ne crée aucune isolation. L'agent le lit ; les processus de la tâche ne peuvent pas y écrire. Un fichier accepté y est écrit par l'hôte, directement.
   - Destination Git : branche de la session pour la principale en worktree. Pour un dossier direct, les changements restent dans sa propre copie de travail et ne partent que par « Publier ». Sans dépôt, rien n'est publié.
5. **Garde (`StartGate`).**
   - Sans dossier supplémentaire retenu, le départ est mono-dépôt et ses paramètres sont identiques à ceux d'avant (`extraDirectories` absent).
   - Le départ multi-dépôt exige la négociation, des racines sans blocage, la preuve d'attribution par racine et l'accord sur l'accès direct de la liste exacte. Si la liste change, l'accord tombe.
6. **Contrôle au départ.** `Departure::check` relit chaque dossier juste avant l'appel. Un remplacement au même chemin ou une disparition arrête l'envoi et rend le texte. L'hôte rend les dossiers retenus (`roots`) : une liste différente est signalée. Une session multi-dépôt part en Auto ou en Plan, sans travailleurs ni objectif borné.
7. **Autres départs de la nouvelle session.**
   - La comparaison de moteurs (US30) ne démarre que sur le projet principal. Tant qu'un dossier supplémentaire est choisi, « Comparer des moteurs » n'est pas proposé et un volet de comparaison ouvert se ferme : sinon les dossiers seraient perdus sans rien dire. Retirer les dossiers la rend telle quelle.
   - Une demande de correction (US14) et un objectif borné (US29) passent par l'envoi ordinaire, donc par la même garde.
   - Dans le menu du projet, l'ordre des entrées est : les projets, « Choisir un dossier… », « Importer un historique Codex ou Claude… » (US34), puis « Ajouter des dossiers à cette session… ».

## Droits, revue et reprise

L'hôte est seul juge des droits. Inser montre ce qu'il dit et ne déduit jamais un dossier d'un titre ou d'un chemin ressemblant.

```
 agent (bac à sable)            hôte Kernel                     Inser
 lit api et client
 write_file(client/src/a) --->  carte { root: client } ------>  « Dossier supplémentaire · client »
                                                    <---------  accord { rootId: client }, une fois
                                même dossier, même contenu ?
                                  non : rien n'est écrit
                                  oui : intention, écriture, reçu
 open(client/src/a, "w") --X    refusé par le bac à sable
```

- **Décisions.**
  - La carte montre le dossier et son chemin. L'accord porte `rootId` et la seule portée « une fois ». L'hôte refuse un accord sans dossier, ou pour un autre, et garde la carte ouverte.
  - Ni Auto, ni un passage en Full n'accordent une écriture hors du projet à la place de l'utilisateur.
  - Le fichier est remplacé seulement s'il est encore celui de la carte. Un lien, un second nom du fichier, le contenu de `.git` et un fichier qui peut contenir un secret sont refusés sans carte. L'agent ne peut ni supprimer ni renommer un fichier hors du projet.
- **Changements.** `harness_changes.roots` dit ce que la tâche a fait dans chaque dossier, d'après les écritures de l'hôte. L'onglet Changements montre ces dossiers au-dessus du projet. Le diff de la session, ses portées et ses actions restent ceux du projet.
- **Annuler un dossier.** « Annuler » rend tous les fichiers de ce seul dossier à leur état d'avant la session, après confirmation et entre deux tours. Si un fichier a changé depuis, rien n'est annulé dans ce dossier. Une réponse perdue garde la même clé : la demande suivante lit le reçu. Le prochain message prévient l'agent. L'annulation d'un tour ne touche pas ces dossiers.
- **Publication.** Chaque dossier se publie séparément. « Publier… » sur la ligne d'un dossier ouvre la même fenêtre que pour le projet, à son nom ([`review/delivery.rs`](../crates/inser-agents/src/review/delivery.rs)). Inser y travaille avec `git` et `gh` sur cette machine, sous Kernel comme sous Bash, sans passer par `harness_publish_changes`.
  - À l'ouverture, l'hôte redit si le dossier est encore celui de la session. Absent, remplacé ou en cours d'annulation, il ne se publie pas.
  - Au clic, Inser compare l'appareil et le nœud du dépôt, de son `.git` et du dossier de la session à ceux qu'il a relus. Une copie à l'identique posée au même chemin ne part donc pas. Les fichiers choisis se vérifient encore après la lecture du distant, juste avant le commit.
  - L'adresse et les règles de push se vérifient avant le commit, puis de nouveau juste avant le push : un hook a pu les changer. Le commit reste alors dans le dossier.
  - Seuls les fichiers tels que l'agent les a écrits sont cochés. Un fichier vu pendant un appel MCP, modifié depuis ou ajouté par quelqu'un d'autre se coche à la main. Un fichier part en entier, avec les modifications qui y étaient déjà.
  - Jamais de push forcé ni sur la branche par défaut. Le dossier passe sur la nouvelle branche.
  - Annuler et publier un même dossier s'excluent. Une annulation après publication change les fichiers, pas les commits partis.
  - Le reçu reste sur la ligne du dossier jusqu'à la fermeture d'Inser, et le lien de la PR jusqu'à la suppression de la session. La fiche de session ne suit que la PR du projet et ses contrôles.
- **Disparition et reprise.** Un dossier absent ou remplacé perd ses droits, carte ouverte comprise. Les autres continuent. Après une relance, l'hôte compare l'appareil et le nœud enregistrés au départ et la session rouvre avec les mêmes droits.

## Limites

- **Commandes de la machine.** Docker et `host_command` sont absents d'une telle session, car ils écrivent partout sans trace.
- **Serveurs MCP.** Un serveur MCP agit hors du bac à sable avec tes droits. Aucun hôte ne peut l'empêcher d'écrire, ni prouver qu'il a écrit. L'hôte compare chaque dossier avant et après l'appel. L'onglet Changements montre sous le dossier « Pendant un appel MCP · serveur/outil : fichiers ». Ces fichiers ne s'annulent pas depuis Inser. La comparaison lit 20 000 entrées au plus et ignore les dossiers de dépendances ; la ligne indique alors « liste incomplète ».
- **Bash.** L'agent écrit hors du projet par la commande `put` de son bac à sable, que l'hôte exécute après accord. Les accords valent pour une seule carte.
- **Windows.** Le Kernel n'y annonce pas les dossiers supplémentaires.
- **Exécution dans un dossier annexe.** Un outil qui écrit dans le dossier (compilation, installation) y échoue. Ouvrir une session sur ce dépôt.

## Clavier, langues, accessibilité

- Le menu du projet propose « Add folders to this session… » / « Ajouter des dossiers à cette session… » quand un projet de cette machine est choisi.
- Raccourcis, dans le contexte clavier `QuickStart` :
  - <kbd>Ctrl</kbd>+<kbd>Maj</kbd>+<kbd>O</kbd> ajoute des dossiers.
  - <kbd>Ctrl</kbd>+<kbd>Maj</kbd>+<kbd>Retour arrière</kbd> retire le dernier dossier supplémentaire.
  - <kbd>Ctrl</kbd>+<kbd>Maj</kbd>+<kbd>Y</kbd> confirme l'accès direct quand c'est le seul refus restant.
- Les actions du panneau sont des boutons focalisables : « Retirer », « L'utiliser seul » (pour préparer une autre session), « Garder seulement le projet principal » et « Autoriser l'accès direct ».
- Rôles d'accessibilité : groupe `quick-start-roots`, liste `quick-start-roots-list`, élément `quick-start-root` (indexé), état `quick-start-roots-refusal`, `-mono`, `-checking`, `-no-primary` et `-not-wired`.

## Données de recette GPUI (rendu joué par le coordinateur)

Fixture rendable : `crates/inser-agents-shell/src/quick_start/roots_tests.rs`.

```sh
cargo test --offline --locked -p inser-agents-shell --lib session_roots
```

- **Dossiers.** Répertoire temporaire neuf contenant `api/.git`, `api/src/index.rs`, `client/.git` et `client/src/index.rs` (même contenu). Aucun dépôt réel.
- **Hôte.** `MockHarness` instantané. Pour le second état, `harness_status` est surchargé avec `rpcProtocol` 4 et `extraDirectoriesProtocol` 1.
- **Fenêtre.** 720 × 560, `QuickStart` du volet `Second`, projet `api`, dossier supplémentaire `client`.
- **États à capturer, en anglais puis en français :**
  1. annonce absente (refus de négociation) ;
  2. annonce présente mais attribution non prouvée (refus), avec les deux lignes de racine ; puis les deux protocoles annoncés, l'accord demandé et la ligne `Read freely · each write asks you first` ;
  3. après <kbd>Ctrl</kbd>+<kbd>Maj</kbd>+<kbd>Retour arrière</kbd>, plus de panneau, puis départ mono-dépôt ;
  4. doublon `api/` éliminé (« Only the primary project remains… ») ;
  5. avec l'hôte de comparaison simulé (US30) : volet de comparaison ouvert, puis dossier `client` ajouté → panneau des racines présent, entrée `quick-start-compare` et volet `comparison-sheet` absents (`session_roots_quick_start_comparaison_retiree_tant_que_des_dossiers_sont_choisis`).
## Essai avec Kernel puis Bash

Avec le paquet de développement déjà construit, arrêter la boucle de développement d’essai, puis lancer

```sh
INSER_HARNESS_PACKAGE="$(readlink target/debug/orcharness-dev)" bun e2e/run.ts lance --harness réel --filtre '^D34-'
```

Le scénario `D34-racines-session` ouvre deux dépôts locaux neufs dans un profil temporaire. Chacun possède un fichier `src/index.rs` de contenu distinct. La commande `harness_test_roots` existe uniquement dans la construction `automation`. Elle ne prend aucun chemin en argument. Elle vérifie le profil isolé et les dossiers prévus, puis transmet le même choix que le sélecteur manuel à la nouvelle session au premier plan.

Le scénario contrôle les deux lignes, l’accord demandé sous Kernel, le motif du refus sous Bash, le retrait du dossier supplémentaire et l’intégrité des fichiers sous les deux hôtes. Il n’envoie aucun message. Les décisions sur deux dépôts avec un vrai moteur sont décrites dans la fiche FS-08.

## Retour arrière

Le départ mono-dépôt ne dépend d'aucun nouveau champ. Pour retirer la fonction, il suffit de supprimer l'entrée du menu et le panneau (`quick_start/roots.rs`). Les deux annonces du statut sont facultatives. Un Kernel plus ancien refuse de rouvrir une session à droits par dossier plutôt que d'y ouvrir l'écriture.
