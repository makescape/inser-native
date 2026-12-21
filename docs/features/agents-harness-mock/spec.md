# Spec - Mode Agents sur un mock du contrat du harness (ex-termorcharness)

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4), que le mock simule par défaut ; `INSER_MOCK_RPC_PROTOCOL=2` reprend les noms historiques. Voir le [README](../../../README.md#orcharness-en-développement).

- **Slug :** agents-harness-mock
- **Date :** 2026-11-29
- **Statut :** Approuvée (2026-11-29, décision de l'utilisateur)

> **inser natif.** Le mock est `crates/inser-agents/src/harness/mock/` (Rust), choisi avec `INSER_HARNESS=mock` (ou d'office hors de l'application : tests, exemples) ; le vrai harness (`TauriHarness` dans ce texte) est `crates/inser-agents/src/harness/core.rs` (`CoreTransport`, daemon lancé par `inser-core`). Le point d'injection est `harness_client(cx)` / `set_harness_client(cx, ..)`.

## Contexte

Le mode Agents d'inser existe visuellement (`crates/inser-agents*/` : sidebar en arbre, Board, volets, panneau de contexte) mais tourne sur des **données fictives figées** (`SESSIONS`, `PROJECTS` dans `crates/inser-agents/src/store/`). Rien n'y bouge : pas de tour en flux, pas de carte d'approbation, pas d'interruption.

La feature [agents-reels](../agents-reels/spec.md) visait à piloter directement Claude Code, Codex et des agents ACP. Elle est **en pause** : l'utilisateur a choisi de faire d'inser la **façade desktop de termorcharness**, son harness Rust (contrat RPC `harness_*`, événements `Update` : `entries`, `delta`, `status`, `card`, `cardClosed`, noyau `run_code`, checkpoints, worktrees tenus par le harness). L'objectif de termorcharness est d'être le meilleur harness du marché en économisant des tokens ; inser n'a donc pas à refaire ce travail.

termorcharness ne tourne pas encore sous Windows (daemon `termorcharnessd` refusé, sandbox AppContainer, pont Claude en Bun, Python, conflit `rusqlite` 0.41 contre 0.43). Pour avancer sans attendre, le mode Agents est branché sur un **mock qui parle exactement le contrat termorcharness** : mêmes noms de méthodes, mêmes formes de paramètres et d'événements. Le jour où termorcharness tournera sous Windows, un `TauriHarness` remplacera le mock derrière la même interface, sans toucher à l'UI.

## User stories

- **US-1** - En tant que développeur, je veux **utiliser le mode Agents de bout en bout** (créer une tâche, envoyer une consigne, voir l'agent répondre en flux, approuver ou refuser ses demandes, l'interrompre, relire ses changements) sur des **données simulées fidèles au contrat termorcharness**, pour valider l'interface avant que le vrai harness tourne sous Windows.
- **US-2** - En tant que développeur d'inser, je veux que l'UI ne dépende que d'une **interface `HarnessClient`** et que l'implémentation soit **substituable** (mock aujourd'hui, `TauriHarness` demain), pour brancher termorcharness sans réécrire les composants.
- **US-3** - En tant que développeur d'inser, je veux **rejouer des scénarios** déterministes (tour simple, tour avec carte, interruption, échec de démarrage), pour tester le store et l'UI sans agent réel.

## Parcours utilisateur

```mermaid
flowchart TD
    start(["Mode Agents"]) --> create["Nouvelle tâche :<br/>dépôt, moteur, consigne"]
    create -- "AC-1.4" --> starting["Tâche en Démarrage<br/>(harness_start)"]
    starting -- "échec simulé (AC-1.5)" --> failed["Tâche en échec,<br/>message d'erreur"]
    starting --> running["Tour en cours :<br/>texte en flux (AC-1.1)"]
    running --> card{"Carte d'approbation ?"}
    card -- "oui (AC-1.2)" --> answer{"Réponse"}
    answer -- "Autoriser" --> running
    answer -- "Refuser (AC-1.3)" --> refused["Outil refusé,<br/>le tour continue"]
    refused --> running
    running -- "Stop (AC-1.6)" --> idle["Tâche au repos"]
    card -- "non" --> idle
    idle --> review["Changements et diff<br/>(AC-1.8)"]
    idle -- "nouvelle consigne" --> running
    idle -- "rechargement (AC-1.9)" --> snapshot["Snapshot : tâches,<br/>transcript, cartes ouvertes"]
```

## Critères d'acceptation

### US-1 - Mode Agents interactif sur le mock

- **AC-1.1** - Tour en flux
  - Given une tâche au repos (`idle`)
  - When j'envoie une consigne depuis le compositeur
  - Then la tâche passe « En cours » (`status` `running`), le texte de l'agent s'affiche progressivement (événements `delta`), puis il est remplacé par les entrées définitives (`entries`, avec `seq` croissant), et la tâche revient au repos (`status` `idle`) à la fin du tour
- **AC-1.2** - Carte d'approbation acceptée
  - Given un tour en cours dont le scénario demande un outil soumis à approbation
  - When la carte (`card`) s'affiche dans le fil et que je clique « Autoriser » (portée Une fois, Ce tour ou Cette tâche)
  - Then `harness_answer` est appelé avec `{ cardId, decision: "allow", scope }`, la carte se ferme (`cardClosed`), la tâche sort de « Attend ta réponse » et le tour reprend
- **AC-1.3** - Carte d'approbation refusée
  - Given une carte ouverte
  - When je clique « Refuser »
  - Then `harness_answer` est appelé avec `decision: "deny"`, la carte se ferme, le fil montre l'outil refusé et le tour se termine sans appliquer l'action
- **AC-1.4** - Création de tâche
  - Given le mode Agents ouvert
  - When je crée une tâche (dépôt simulé, moteur, placement Worktree, mode d'autorisation, première consigne)
  - Then `harness_start` est appelé avec un `taskId` neuf, la tâche apparaît dans la sidebar sous son projet et dans le Board, d'abord en Démarrage (`starting`) puis en cours
- **AC-1.5** - Échec de démarrage
  - Given le scénario « démarrage en échec »
  - When je crée la tâche
  - Then elle passe `failed` avec son `error`, affiché sur la carte et dans le volet ; aucun tour ne démarre
- **AC-1.6** - Interruption
  - Given un tour en cours, avec ou sans carte ouverte
  - When je clique Stop
  - Then `harness_interrupt` est appelé, les fragments `delta` cessent, une carte ouverte se ferme (`cardClosed`), une entrée de fin de tour interrompu s'ajoute et la tâche passe `idle`
- **AC-1.7** - États et Board
  - Given plusieurs tâches dans des états différents
  - When j'affiche le Board ou la sidebar
  - Then chaque tâche est dans exactement une colonne selon la projection du design : `starting` / `running` → « En cours » ; carte ouverte ou `failed` → « Attend ta réponse » ; `idle` avec des changements → « En revue » ; `idle` marquée prête par le scénario → « Prêt à merger » ; `closed` → hors Board
- **AC-1.8** - Changements et diff
  - Given une tâche dont le tour a modifié des fichiers
  - When j'ouvre le panneau Changements
  - Then la liste vient de `harness_changes` (chemin, statut `A` / `M` / `D` / `R`, `+add −del`) et chaque fichier montre ses lignes de diff ; une tâche sans changement affiche un état vide ; une tâche `starting` affiche « en préparation »
- **AC-1.9** - Snapshot cohérent après rechargement
  - Given des tâches dont une en cours et une avec une carte ouverte
  - When je recharge l'interface (natif : je relance l'application ; à l'origine, rechargement du webview)
  - Then le store se reconstruit depuis `harness_status` puis `harness_transcript` par tâche, se réabonne, ignore les `entries` dont le `seq` est déjà connu, et la carte ouverte réapparaît une seule fois

### US-2 - Substitution du client

- **AC-2.1** - Point d'injection
  - Given l'application démarrée
  - When un module appelle `harness_client(cx)` (`getHarnessClient()` à l'origine)
  - Then il reçoit l'instance installée par `set_harness_client(cx, ..)`, le `MockHarness` par défaut ; aucun composant de `crates/inser-agents*/` n'importe `harness::mock` directement
- **AC-2.2** - Contrat fidèle
  - Given les types de `crates/inser-agents/src/harness/contract.rs`
  - When on les compare au contrat termorcharness (`host/termorcharness-rpc`, `hub.rs`)
  - Then noms de méthodes, champs (camelCase), valeurs d'état (`starting`, `running`, `idle`, `failed`, `closed`) et types d'événements (`entries`, `delta`, `status`, `card`, `cardClosed`) sont identiques ; ce que l'UI ajoute (colonnes du Board, titre) est dérivé côté inser, jamais ajouté au contrat
- **AC-2.3** - Erreur du client
  - Given un appel refusé par le client (tâche inconnue, carte déjà fermée)
  - When le store reçoit l'erreur (chaîne, comme `Response.error`)
  - Then un message non bloquant s'affiche et l'état local n'est pas modifié

### US-3 - Scénarios rejouables

- **AC-3.1** - Déterminisme
  - Given un `MockHarness` créé avec une horloge simulée et un scénario
  - When un test envoie une consigne et avance l'horloge
  - Then la suite d'événements reçue est toujours la même (ordre, `seq`, contenu)
- **AC-3.2** - Scénarios fournis
  - Given le mock
  - When on choisit un scénario
  - Then au moins ces scénarios existent : tour simple, tour avec carte, tour long interruptible, démarrage en échec, tour qui modifie des fichiers

## Hors périmètre

- Tout agent réel : Claude Code, Codex, OpenCode, ACP, et termorcharness lui-même.
- Tout code Rust : `TauriHarness`, binaire intermédiaire, commandes Tauri, `ipc::Channel`.
- Worktrees git réels, checkpoints réels, `harness_apply_changes`, `harness_publish_changes`, `harness_restore_checkpoint`, `harness_fork_task`.
- `gh` : création, statut et fusion de PR (la colonne « Prêt à merger » est alimentée par le scénario).
- Comptes, modèles, MCP, objectifs (`harness_goal_*`), plans, workers et budgets de termorcharness.
- Terminal d'agent réel dans le panneau de contexte.

## Hypothèses

- Le contrat termorcharness de la révision consultée le 2026-11-29 est stable pour les méthodes de base (`harness_status`, `harness_start`, `harness_send`, `harness_interrupt`, `harness_answer`, `harness_close`, `harness_transcript`, `harness_changes`) et l'enum `Update`.
- Les colonnes « En revue » et « Prêt à merger » resteront dérivées côté inser : termorcharness ne les porte pas.
- Le mock vit dans le frontend (TypeScript ; natif : Rust, `inser-agents`) ; aucune persistance au-delà de la session du webview (natif : du processus) n'est attendue, sauf ce qu'il faut pour simuler le rechargement (AC-1.9) — natif : `flags.json` simulé gardé sous `<data_dir>/agents/`.

## Questions ouvertes

- [ ] Le titre affiché d'une tâche : dérivé de la première consigne côté inser, ou un champ à demander à termorcharness ?
- [ ] Le regroupement par projet : à partir de `TaskView.repo` seul, ou faut-il un identifiant de projet côté termorcharness ?
