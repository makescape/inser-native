# Racines d'une session · US19

Une session Agents a une racine principale et peut recevoir des dossiers supplémentaires sur le même hôte. Ce document décrit ce qu'inser vérifie, ce qu'il montre et pourquoi le départ multi-dépôt reste refusé avec le contrat RPC 4 actuel.

[Spécification](features/parite-agents/004-environnements/spec.md#us19) · [Contrat](features/parite-agents/004-environnements/contracts/environnements.md#us19) · [Recette](features/parite-agents/004-environnements/quickstart.md#us19)

## Code

| Rôle | Fichier |
| --- | --- |
| Négociation, forme de `harness_start` | `crates/inser-agents/src/harness/contract.rs` (`HarnessStatus::extra_directories`, `StartWithRoots`, `review_names_roots`) |
| Plan, identité, garde de départ | `crates/inser-agents/src/new_session/roots.rs` |
| Sonde locale en lecture seule | `crates/inser-agents/src/new_session/roots/probe.rs` |
| Revue, décisions, publication et reprise par racine | `crates/inser-agents/src/new_session/roots/review.rs` |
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
   - Un dossier supplémentaire reste en accès direct, même si l'hôte y propose un worktree. La sélection ne crée aucune isolation.
   - Destination Git : branche de la session pour la principale en worktree. Pour un dossier direct, les changements restent dans sa propre copie de travail, qu'inser ne publie pas. Sans dépôt, rien n'est publié.
5. **Garde (`StartGate`).**
   - Sans dossier supplémentaire retenu, le départ est mono-dépôt et ses paramètres sont identiques à ceux d'avant (`extraDirectories` absent).
   - Le départ multi-dépôt exige la négociation, des racines sans blocage, la preuve d'attribution par racine et l'accord sur l'accès direct de la liste exacte. Si la liste change, l'accord tombe.
6. **Contrôle au départ.** `RootPlan::holds` compare les racines affichées à une nouvelle lecture. Un remplacement au même chemin ou une disparition refuse l'envoi.
7. **Autres départs de la nouvelle session.**
   - La comparaison de moteurs (US30) ne démarre que sur le projet principal. Tant qu'un dossier supplémentaire est choisi, « Comparer des moteurs » n'est pas proposé et un volet de comparaison ouvert se ferme : sinon les dossiers seraient perdus sans rien dire. Retirer les dossiers la rend telle quelle.
   - Une demande de correction (US14) et un objectif borné (US29) passent par l'envoi ordinaire, donc par la même garde.
   - Dans le menu du projet, l'ordre des entrées est : les projets, « Choisir un dossier… », « Importer un historique Codex ou Claude… » (US34), puis « Ajouter des dossiers à cette session… ».

## Revue et reprise

- **Diff.**
  - En multi-dépôt, seul un résultat rattaché par l'hôte à une racine (`Qualified`) entre dans le diff de cette racine. Le diff de la tâche (`harness_changes`) est neutralisé : il est affiché, mais ne peut être ni décidé ni publié.
  - En mono-dépôt, le diff de la tâche reste celui du dépôt.
- **Décisions.**
  - En multi-dépôt, chaque réponse porte seulement sur sa propre carte (`Once`). Autoriser exige une racine connue, vérifiée et rattachée par l'hôte. Refuser reste toujours possible.
  - En mono-dépôt, les portées actuelles sont conservées.
- **Publication.** Seule la racine principale se publie, après confirmation de cette racine précise, si elle est encore vérifiée. Un dossier direct n'est jamais publié. Le résultat se lit racine par racine (`publish_outcomes`).
- **Disparition et reconnexion.**
  - Une racine qui disparaît ou change perd ses droits.
  - Après une reconnexion, aucune racine n'est vérifiée d'office : celle qu'on retrouve attend une réidentification explicite (`reidentify`). Elle n'est acceptée que s'il s'agit du même dossier, sur le même hôte.
  - L'absence d'un dossier secondaire ne donne aucun droit sur le principal.

## Écart H (hôte)

Dans le contrat RPC 4, `Card`, `AnswerCall`, `Changes` et `PublishCall` ne portent que la tâche. `Changes.repo` nomme seulement le principal. Aucune annonce de l'hôte ne dit qu'un résultat ou une écriture vise une racine précise. `review_names_roots` renvoie donc `false`, `RootAttribution::of` renvoie `Unproven`, et la garde refuse le départ multi-dépôt avec ce message : « Cet hôte n'identifie pas chaque dossier dans ses approbations, changements et publications… ».

Pour lever ce refus, l'hôte devrait annoncer un protocole qui rattache à une racine vérifiée chaque carte, chaque fichier de diff, chaque réponse et chaque publication. Il devrait aussi rendre la liste des racines réellement retenues par `harness_start`. Inser ne crée aucune annonce de ce type. Le double `double.rs` démontre la logique par racine sans rien envoyer sur le fil.

Limite : les contrats figés `kernel-061` et `kernel-068` n'ont pas pu être relus depuis ce poste, faute de droits de lecture. L'écart repose sur les types du dépôt et sur l'énoncé du ticket.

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
  2. annonce présente mais attribution non prouvée (refus H), avec les deux lignes de racine : principale `Direct access · the folder itself` et supplémentaire `Direct access · the agent edits this folder itself, without a worktree` ;
  3. après <kbd>Ctrl</kbd>+<kbd>Maj</kbd>+<kbd>Retour arrière</kbd>, plus de panneau, puis départ mono-dépôt ;
  4. doublon `api/` éliminé (« Only the primary project remains… ») ;
  5. avec l'hôte de comparaison simulé (US30) : volet de comparaison ouvert, puis dossier `client` ajouté → panneau des racines présent, entrée `quick-start-compare` et volet `comparison-sheet` absents (`session_roots_quick_start_comparaison_retiree_tant_que_des_dossiers_sont_choisis`).
- **Pour capturer.** Arrêter le test après `render_frame` à chaque état, ou reproduire ces étapes dans le lanceur E2E avec un profil temporaire. Le scénario `D34` n'est pas créé par ce ticket.

Ces tests ne valident pas le rendu : la validation de l'UI attend les captures du coordinateur.

## Retour arrière

Le départ mono-dépôt ne dépend d'aucun nouveau champ. Pour retirer la fonction, il suffit de supprimer l'entrée du menu et le panneau (`quick_start/roots.rs`). `HarnessStatus.extra_directories_protocol` est facultatif et ignoré ailleurs.
