# Conception - Objectifs, sous-agents et missions

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Spec :** [spec.md](spec.md)
- **Date :** 2026-11-30
- **Statut :** Approuvée le 2026-11-30

## Ce que le harness installé permet (0.2.4)

| Besoin | Source | Drapeau |
|---|---|---|
| Objectif : lire, poser, piloter | `harness_goal_get`, message `/goal …`, `harness_goal_set`, `harness_goal_control`, `goalProtocol` de `harness_status` | `runtime.goal`, **non réglable depuis l'application** |
| Sous-agents | blocs `agent` du transcript, appel `delegate` | aucun |
| Travailleurs | `workers: true` au démarrage et à la reprise | aucun (fonction compilée) |
| Suivi d'une mission | `harness_journal`, événements `plan.*` et `worker.*` | aucun |
| Assemblage | `harness_plan_assembly` (`propose`, `materialize`) | `plan.auto-advance`, **non réglable** |

Les drapeaux non réglables se changent dans `flags.json` du dossier de données du harness, puis au redémarrage du harness.

## Architecture

```mermaid
flowchart LR
    composer["Compositeur : /goal, pastille Objectif [modifié]"] -- "/goal …, goal_control" --> h["termorcharness"]
    store["store : objectifs par session [modifié]"] -- "goal_get sur goal.*" --> h
    goal["GoalCard dans le fil [nouveau]"] --> store
    rows["thread/rows.ts : regroupement des sous-agents [modifié]"] --> agents["Onglet Agents [nouveau]"]
    mission["Lignes de mission [nouveau]"] --> insp["Onglet Mission : inspecteur [nouveau]"]
    insp -- "journal toutes les 2 s, plan_assembly" --> h
    dev["Page Développement : drapeaux non réglables [modifié]"] -- "flags_file_set" --> rust["Rust : flags.json [nouveau]"]
    rust --> h
    classDef new fill:#d4f8d4,stroke:#2e7d32,color:#000
    class goal,agents,mission,insp,rust new
```

## Poser un objectif

```mermaid
sequenceDiagram
    participant U as Utilisateur
    participant C as Compositeur
    participant H as termorcharness
    U->>C: /goal « objectif »
    C-->>U: confirmation : 40 relances, 4 h, quota
    U->>C: confirme
    C->>H: harness_send « /goal objectif »
    H-->>C: goal.created
    C->>H: harness_goal_get
    H-->>C: objectif, état, limites
    loop chaque relance
        H-->>C: goal.continued, goal.status
        C-->>U: carte à jour
    end
    U->>C: Mettre en pause
    C->>H: harness_goal_control pause
```

## Choix retenus

| Question | Choix |
|---|---|
| Drapeaux non réglables | une commande Rust qui ne change que `runtime.goal` et `plan.auto-advance` dans `flags.json`, en gardant le reste, avec confirmation et sauvegarde ; puis « Redémarrer le harness » |
| Garde-fou de quota | confirmation au premier objectif de chaque session, limites du harness affichées (40 relances, 4 h) |
| Travailleurs | un réglage global dans « Nouvelles tâches », éteint par défaut, comme Codescape |
| Inspecteur et sous-agents | deux onglets de la colonne de droite, « Agents » et « Mission » |
| Assemblage | inclus (lot C) |
| Pause, arrêt de plan, réveil | exclus (hors Codescape) |
| Libellés | réécrits en bon français |

## Alternatives écartées

- **Te laisser éditer `flags.json` à la main** : les objectifs resteraient invisibles sans manipulation de fichier.
- **Panneau qui remplace la colonne, comme Codescape** : les onglets du lot 4 font déjà ce rôle.
- **Choix des travailleurs à chaque session** : un coût caché par défaut dans le compositeur ; le réglage global est plus visible.

## Risques

| Risque | Parade |
|---|---|
| Un objectif consomme beaucoup de quota | confirmation, limites affichées, pause et effacement toujours à portée |
| Écrire `flags.json` écrase une configuration | lecture, modification des deux clés seulement, sauvegarde à côté, refus si le fichier est illisible |
| Des travailleurs lancent plusieurs vraies sessions | réglage éteint par défaut, coût annoncé, sessions visibles et supprimables |
| Assemblage dans le worktree | prévisualisation, confirmation, « Restaurer » du lot 4 |
| Formats déduits du code, pas observés | essais réels sur le dépôt jetable avant de cocher |

## Découpage

1. **Lot B - Sous-agents** : aucun drapeau, utile tout de suite.
2. **Lot A - Objectif** : avec la commande de drapeaux.
3. **Lot C - Missions** : travailleurs, inspecteur, assemblage.

Chaque lot est vérifié dans l'application avec de vraies sessions avant le suivant.

## Réalisé : lot A

Lu au harness installé (tag `v0.2.4`) : `harness/goal/mod.rs` (`GoalState`, `GoalMessage::parse`, `control_goal_said`, défauts 40 relances et 4 h), `host/.../session.rs` (`goal_message` : `/goal …` lu au démarrage, à l'envoi, à la reprise), `sessions.rs` (`goal_get`, `goal_control`), `reads.rs` (`goalProtocol`), `projection/harness.rs` (notices `goal.*`), `flags.rs` (`flags.json`) et `modules.rs` (`SETTABLE`). Logique portée de Codescape (`thread/goal_card.rs`, `state.rs`, `composer/`).

| Tâche | Fichiers |
|---|---|
| A1 | `crates/inser-core/src/harness/flags_file.rs` (nouveau, 6 tests sur dossier temporaire) ; `harness/mod.rs` (commande `harness_flags_file_set`) ; `lib.rs` ; `harness/contract.ts` (`FlagFileWritten`), `client.ts`, `crates/inser-agents/src/harness/core.rs`, `mock.ts` (`setFlagFile`) ; `store.ts` (`setFlagFile`) ; `settings/flags.ts` et `flags.test.ts` ; `settings/FlagsPage.tsx` (section « Objectifs et missions ») |
| A2 | `thread/goals.ts` (nouveau, pur) et `goals.test.ts` ; `compose/mentions.ts` et son test (commande `goal`) ; `thread/Mentions.tsx` ; `thread/Composer.tsx` (pastille `GoalChip`, envoi, `runCommand`) ; `thread/GoalConfirm.tsx` (nouveau : confirmation, refus) ; `crates/inser-agents-shell/src/quick_start.rs` ; `store.ts` (`goalProtocol`, `goalsConfirmed`) |
| A3 | `thread/GoalCard.tsx` (nouveau) et `GoalCard.test.ts` ; `thread/Timeline.tsx` (un `/goal <objectif>` rendu en carte) ; `thread/notices.ts` et son test ; `store.ts` (`goals`, `refreshGoal`, `goalAction`) et `goals.store.test.ts` ; contrat (`goalProtocol`, `GoalState`, `GoalControl`, `GoalLimits`, garde de dérive) ; `harness/mockGoals.ts` (nouveau) et `mockGoals.test.ts`, `mock.ts` |

Le mock suit l'objectif écrit (drapeau `runtime.goal` dans son `flags.json` simulé, appliqué au rechargement de la fenêtre) : par défaut atteint en un tour ; « bloqu… » bloqué au premier tour ; « pause », « longue », « plusieurs tours » relancé tour après tour, à mettre en pause ; « limite » posé avec 2 relances, fini en « Limite atteinte » après le tour de bilan. Un Stop met l'objectif en pause, une session rouverte aussi.

Écarts :

- `flags.json` est réécrit trié et indenté, comme le harness l'écrit lui-même (`serde_json` sans `preserve_order`) : valeurs gardées, ordre et mise en forme d'un fichier écrit à la main non. La copie (`flags.json.bak`, à côté) est celle d'avant la dernière écriture ; un changement sans effet n'écrit rien. Un fichier que le harness ne lirait pas (JSON invalide, autre chose qu'un objet, valeur non booléenne) est refusé ; les noms inconnus ne sont pas vérifiés. Pas de fichier privé (`private_file` de termorcharness) : le dossier de données est déjà sous le profil.
- La confirmation est en ligne sous le drapeau (comme les autres confirmations des réglages), pas une fenêtre. « Redémarrer le harness » arrête les sessions qui travaillent et le dit ; avec le mock, il recharge la fenêtre.
- `/goal` seul (ou « /Objectif » du menu) allume la pastille ; un `/goal …` tapé sans que le harness annonce les objectifs, ou en mode Plan, est refusé au compositeur avec sa raison (« Ouvrir Développement » dans le premier cas). Une commande `/goal pause|reprendre|effacer` reste permise en mode Plan. Sur l'écran « nouvelle session », une commande est refusée : il n'y a pas encore d'objectif.
- La confirmation (fenêtre, Annuler au focus) montre les défauts du harness, que prend un objectif posé par message ; elle vaut une fois par session et par fenêtre, et pas pour une session qui a déjà un objectif au journal.
- Sur une session fermée, « Reprendre » part comme le message `/goal reprendre` (Codescape) ; « Mettre en pause » et « Effacer » passent par `harness_goal_control` même session fermée (Codescape ne fait rien), le harness le permet.
- Les boutons de la carte ne s'affichent que si le harness annonce les objectifs ; l'état s'affiche toujours. La durée se relit toutes les 30 s tant que l'objectif est en cours.
- Les notices d'objectif sont redites : « Premier tour de l'objectif », « Relance 3 de l'objectif · vérifications en échec », « Objectif bloqué · raison » (en rouge, comme « en erreur »), « Limite de l'objectif atteinte » ; une raison qui répète l'état (« mis en pause », « effacé ») n'est pas redite ; un `/goal` refusé (`turn.failed`) devient « Objectif refusé », l'état technique traduit. Les messages `/goal pause|reprendre|effacer` que le harness journalise restent des messages de l'utilisateur.
- `harness_goal_set` n'est pas appelé : l'objectif part toujours par message (sans vérifications ni limites choisies).

## Réalisé : lot C

Lu au harness installé (tag `v0.2.4`) : `docs/agents/workers.md` et `orchestration-plans.md`, `harness/workers/spawn.rs` (`worker.spawned`, `worker.stopped`, id `<coordinateur>-w<n>`), `harness/plan/run.rs` (`plan.declared`, `automatic`), `plan/assembly.rs`, `plan/materialize.rs` (`AssemblyProposal`, `Checkpoint`, `AssemblyRecovery`), `host/.../assembly.rs` et `rpc.rs` (`harness_plan_assembly`, `harness_journal` avec `kinds`), `session.rs` (`set_workers` : ni travailleur, ni tâche sans worktree), `transcript/projection/harness.rs` (notice `worker.spawned` : `moteur · titre · tâche`), `engine-claude/control.rs` (outils sans préfixe `mcp__kernel__`). Logique portée de Codescape : `thread/mission.rs` (`Work::read` et ses deux tests, `Node::label`, `mission_call`, `work_inspector`, `worker_detail`, `assembly_controls`, `assemble`), `right_panel.rs`, `card_dock.rs` (nom du travailleur devant sa demande), `settings_b/dev_mode.rs` (`workers` : worktree seulement).

| Tâche | Fichiers |
|---|---|
| C1 | `defaults.ts` (`workers`, `setWorkers`, `workersFor`) et `defaults.test.ts` ; `settings/DefaultsPage.tsx` (« Travailleurs ») ; `store.ts` (`workers` à `startTask` et à la reprise ; `pastPlacements` : placement relu de `task.created.inPlace`) ; `missions.store.test.ts` |
| C2 | `thread/mission.ts` (nouveau, pur : `readMission`, `nodeLabel`, `missionCalls`, `missionStatus`, `coordinatorOf`, `nestWorkers`, `workerTitles`, `lastTexts`) et `mission.test.ts` ; `thread/rows.ts` (ligne `mission`, jamais repliée) et `rows.test.ts` ; `thread/MissionRow.tsx` (nouveau) ; `thread/Timeline.tsx`, `crates/inser-agents-ui/src/thread/view.rs`, `crates/inser-agents-ui/src/thread/pending_approval.rs` (`from`), `find.ts`, `Timeline.test.ts` ; `review/tabs.ts` (onglet `mission`) et `tabs.test.ts`, `open.ts` (`openMission`), `home.ts`, `crates/inser-agents-ui/src/review/new_tab.rs` ; `review/missions.ts` (nouveau : lecture toutes les 2 s, fiche) ; `review/MissionTab.tsx` (nouveau) ; `crates/inser-agents-shell/src/context_panel.rs` ; `review/SideChat.tsx` ; `store.ts` (adoption des travailleurs, `coordinatorIn`, titre du travailleur) ; `crates/inser-agents-shell/src/session_panes.rs` (demandes relayées) ; `crates/inser-agents-shell/src/session_list.rs` (`nestWorkers`) ; `crates/inser-agents-shell/src/delete_dialog.rs` et `SessionList.test.ts` |
| C3 | contrat (`PlanAssemblyCall`, `PlanAssemblyProposalView` sous garde de dérive, `AssemblyCheckpoint`, `AssemblyRecovery`), `client.ts`, `crates/inser-agents/src/harness/core.rs`, `crates/inser-agents/src/harness/drift_tests.rs` (`harness_plan_assembly`) ; `review/missions.ts` (`propose`, `materialize`, `recover`, `retry`) ; `review/MissionTab.tsx` (assemblage) ; `thread/mission.ts` (`assemblyReady`, `lostAnswer`, `materializedIn`) ; mock : `harness/mockMission.ts` (nouveau), `mock.ts` (`planAssembly`, scénario), `mockMission.test.ts` |

Le mock part d'une consigne qui parle de mission ou de travailleurs (« Lance une mission avec des travailleurs ») dans une session en worktree démarrée ou reprise avec « Travailleurs » : un plan de trois tâches (« Schéma des données », puis « Route d'export » et « Tests de l'export » qui la suivent), dont le travailleur d'export écrit un chemin protégé (`fs.write`, sur carte dans tous les modes), puis un travailleur seul (« Audit des performances ») qui ne démarre pas. Chaque tâche finie est acceptée ; avec `plan.auto-advance` dans le `flags.json` simulé (Développement, puis rechargement), le plan est automatique et s'assemble une fois. « réponse perdue » dans la consigne perd la réponse du premier assemblage, écrit quand même. Sans le réglage, le coordinateur dit qu'il n'a pas les outils.

Écarts :

- Rattachement d'un travailleur à son coordinateur par son id (`<coordinateur>-w<n>`, la règle de `free_worker_id`), le plus simple : pas de lecture du journal pour le lien. Son titre vient de la notice `worker.spawned` du coordinateur. Dans la liste, un travailleur se range juste sous son coordinateur, en retrait, « Travailleur · projet » (pas d'arbre repliable) ; ailleurs (Board, palette) c'est une session comme une autre.
- Un travailleur lancé depuis l'ouverture de la fenêtre n'est pas dans le snapshot : il est adopté à sa première nouvelle (`status`, `entries`, `card`) par son `task.created` (comme la console de termorcharness) ; un échec de lecture attend la nouvelle suivante.
- `workers: true` n'est envoyé ni pour un chat latéral, ni pour un travailleur, ni quand le placement est inconnu ; celui d'une session relue du journal vient de `task.created.inPlace`.
- Une ligne de mission reste visible quand son tour se replie (ses travailleurs continuent après le tour) ; sans réponse, elle passe en « Interrompu » au message suivant ou quand la tâche ne travaille plus. « a/n terminées » et l'état d'un travailleur seul s'affichent une fois l'onglet Mission lu (comme Codescape, qui ne les a que pour l'appel inspecté) ; avant, « n tâches » ou « Démarrage ».
- L'onglet Mission (un par session) sans appel choisi montre le dernier appel de la session ; un sélecteur « Mission » change d'appel quand il y en a plusieurs (Codescape n'a que l'appel cliqué). La relecture toutes les 2 s vaut tant que l'onglet est affiché, colonne ouverte.
- Demandes relayées (AC-3.5) : au pied du fil du coordinateur, après les siennes, « Travailleur « titre » » au-dessus ; elles n'arrêtent ni la « Réflexion » ni le compositeur du coordinateur. Celles de confiance d'un projet restent dans la session du travailleur. Codescape ne les montre que l'inspecteur ouvert.
- Assemblage : « Réessayer » relance l'action refusée ; un refus qui dit « à réconcilier » relit l'état d'abord. Une réponse perdue (messages du Rust d'inser : « n'a pas répondu », « s'est arrêté », « injoignable ») relit `plan.assembly_materialized` au journal, puis `reconcile` ; écrit, c'est le succès ; rien d'écrit, « Réessayer ». Confirmation en ligne, pas une fenêtre. Après succès, l'onglet Changements s'ouvre (Codescape ferme l'inspecteur).
- Plan non automatique : la raison et « Ouvrir Développement » à la place de l'assemblage (Codescape n'affiche rien).
- Suppression du coordinateur : le dialogue dit combien de travailleurs connus sont arrêtés sans être supprimés (workers.md) ; sans travailleur connu, la phrase générale.
- Mock : le plan avance de lui-même, `plan.auto-advance` ou non (le vrai avance alors à chaque `wait` du modèle) ; l'arrêt du coordinateur n'arrête pas ses travailleurs simulés (la suppression, si) ; `reconcile` n'a jamais rien en suspens.

## Vérification dans l'application (2026-11-30)

Harness réel 0.2.4, dépôt public jetable, Haiku effort faible ; sessions supprimées et réglages remis par défaut ensuite (`flags.json` revenu à `{}`).

- **Lot B** : deux sous-agents regroupés, fiche dans l'onglet Agents, « Incident » après un arrêt. Corrigés : note d'arrêt anglaise traduite ; un arrêt demandé n'est plus affiché comme un échec.
- **Lot A** : `runtime.goal` écrit par la page Développement, objectif atteint en un tour, pause puis effacement. Corrigé : le titre de session gardait « /goal ».
- **Lot C** : plan de deux travailleurs avec dépendance, ligne « Plan de la mission », onglet Mission (états, fiche), travailleurs sous leur coordinateur, prévisualisation puis assemblage dans le worktree, dialogue de suppression du coordinateur.
- **Non vérifié** : demande d'autorisation d'un travailleur relayée chez le coordinateur (essai en mode Auto, sans carte) ; refus et réponse perdue de l'assemblage.
