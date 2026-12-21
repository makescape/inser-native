# Conception - Lot 4 : revue et livraison

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4) ; ses branches publiées commencent par `orcharness/`. Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Spec :** [spec.md](spec.md), AC-4.1 à AC-4.5
- **Date :** 2026-11-30
- **Statut :** Approuvée le 2026-11-30

## Ce que le harness permet

| Action | Ce qu'elle écrit | Condition |
|---|---|---|
| Appliquer | les changements dans la copie de travail du projet, sans commit, tout ou rien | session en worktree, hors tour |
| Restaurer un checkpoint | le dossier de la tâche, après une sauvegarde (donc annulable) | hors tour |
| Bifurquer | un nouveau worktree et une session fermée | déjà branché dans inser |
| Publier | une branche `termorcharness/…`, un **push sur `origin`** et une **pull request en brouillon** | drapeau `changes.publish`, éteint par défaut |
| Rebaser | le worktree, après une sauvegarde ; marqueurs de conflit sur demande | drapeau `changes.rebase`, éteint par défaut |

Les drapeaux se règlent dans la page « Drapeaux » et demandent de relancer le harness.

## Ce que tu verras

| Élément | AC | Comportement |
|---|---|---|
| Colonne à onglets | 4.1 | Fichiers, Changements, Terminaux, Chat latéral, Nouvel onglet ; Ctrl+1 à 9, ouvrir et fermer ; onglets gardés par session |
| Fichiers | 4.2 | arbre du dossier de la session, fichiers ignorés pâles, point sur les modifiés ; aperçu numéroté et coloré (1 Mio au plus) |
| Liens | 4.2 | `fichier:ligne` dans la conversation ouvre l'aperçu sur la ligne |
| Changements | 4.2 | diff coloré, long diff fluide |
| Terminal | 4.2 | dans le dossier de la session, gardé quand on change de session, fermé à l'archivage ou à la suppression |
| Appliquer, restaurer, bifurquer | 4.3 | confirmation qui dit ce qui sera écrit ; « Annuler la restauration » |
| Publier, rebaser | 4.3 | proposés seulement si leur drapeau est actif ; sinon un lien vers « Drapeaux » |
| Panneau de session | 4.4 | carte flottante : branche, changements, publication, serveurs locaux, usage, pull request, éditeur |
| Refus | 4.5 | message du harness tel quel et « Réessayer », après relecture de l'état |

## Architecture

```mermaid
flowchart LR
    panel["ContextPanel : onglets [modifié]"] --> files["FilesTab + FilePreview [nouveaux]"]
    panel --> diff["Diff coloré, virtualisé [modifié]"]
    panel --> term["TaskTerminals [nouveau]"]
    panel --> side["SideChat [nouveau]"]
    files -- "list_dir, read_file" --> h["termorcharness"]
    diff -- "changes" --> h
    actions["ReviewActions [nouveau]"] -- "apply, restore, publish, rebase" --> h
    term -- "worktree lu au journal" --> pty["terminal d'inser (existant)"]
    links["liens fichier:ligne [nouveau]"] --> files
    card["SessionPanel [nouveau]"] -- "ports, gh" --> rust["commandes Tauri [nouvelles]"]
    classDef new fill:#d4f8d4,stroke:#2e7d32,color:#000
    class files,term,side,actions,links,card,rust new
```

## Une écriture dans ton projet

```mermaid
sequenceDiagram
    participant U as Utilisateur
    participant A as ReviewActions
    participant H as termorcharness
    U->>A: Appliquer
    A-->>U: ce qui sera écrit, fichiers concernés
    U->>A: confirme
    A->>H: harness_apply_changes
    alt accepté
        H-->>A: commit et fichiers
        A-->>U: réussite annoncée
    else refusé
        H-->>A: message
        A-->>U: message tel quel, « Réessayer »
    else réponse perdue
        A->>H: harness_changes
        H-->>A: état réel
        A-->>U: état montré avant tout nouvel essai
    end
```

## Solution

- **Chemins** : tout fichier est lu par le harness (`harness_read_file`, `harness_list_dir`), qui refuse ce qui sort du dossier de la tâche, `.git` et les liens. inser ne résout jamais lui-même un chemin venu du modèle.
- **Dossier du terminal** : le worktree n'est pas dans la tâche ; il est lu au journal (`task.created`), sinon déduit du dossier de données du harness. Introuvable : le terminal le dit.
- **Diff** : les deux côtés de chaque fichier sont colorés avec Lezer, déjà utilisé par l'aperçu Markdown, puis réentrelacés.
- **Terminal** : le terminal existant (xterm, `portable-pty`) avec ses propres onglets ; aucun code Rust.
- **Chat latéral** : une vraie session en mode Plan, amorcée avec la fin du fil, masquée de la liste (lien gardé par inser). **Chaque question consomme du quota** ; il est dit à l'ouverture.
- **Panneau de session** : sous Windows, les serveurs locaux et la pull request externe demandent deux commandes Rust (ports ouverts par les processus de la session, `gh` avec délai). Éditeur : le mode Editor d'inser.

## Alternatives écartées

- **Lire le worktree avec les commandes de fichiers d'inser** : aucune limite de dossier.
- **`@codemirror/merge` pour le diff** : il lui faut les deux fichiers entiers, le harness ne donne que les extraits.
- **Éditeurs externes** (VS Code, Cursor) dans le panneau : inser est déjà l'éditeur.

## Risques

| Risque | Parade |
|---|---|
| Écriture non voulue dans le projet ou sur le distant | confirmation détaillée, relecture si un tour s'est fini entre-temps, aucun succès annoncé sans réponse |
| Un terminal ouvert dans le worktree bloque la suppression sous Windows | terminaux de la session fermés avant suppression, archivage ou restauration |
| Méthodes absentes du harness installé | refus « méthode inconnue » affiché, bouton retiré |
| Commandes Rust : relance de l'application | faites en dernier |

## Réalisé : partie 1 « Relire » (R1 à R6)

| Fichier | Rôle |
|---|---|
| `review/tabs.ts` | onglets par session, Ctrl+1 à 9 (`commands/builtin.ts`, mode Agents seulement) |
| `review/files.ts`, `crates/inser-agents-ui/src/review/files_tab.rs`, `crates/inser-agents-ui/src/review/code_lines.rs`, `syntax.ts` | arbre et aperçu lus par `harness_list_dir` / `harness_read_file`, lignes colorées et virtualisées |
| `review/links.ts`, `open.ts` | liens `fichier:ligne` du fil (`crates/inser-agents-ui/src/widgets/chat_markdown.rs`) vers l'aperçu |
| `review/folder.ts`, `terminals.ts`, `crates/inser-agents-ui/src/review/task_terminal.rs` | terminaux de la session ; `onSessionRelease` du store les ferme avant suppression, archivage et restauration |
| `review/copy.ts`, `actions.ts`, `crates/inser-agents-ui/src/review/review_actions.rs` | appliquer, restaurer (et annuler), bifurquer |
| `harness/` | `listDir`, `readFile`, `harnessStatus`, `applyChanges`, `restoreCheckpoint` au client, à Tauri et au mock (`crates/inser-agents/src/harness/mock/files.rs`) |

Écarts à cette conception :

- **Pas encore de « Nouvel onglet »** : un menu « + » (Fichiers, Changements, Nouveau terminal) ouvre les onglets ; fermer le dernier referme la colonne (Codescape montre la page « Nouvel onglet », qui viendra en V4). *Remplacé en partie 2 : voir ci-dessous.*
- **Restaurer et bifurquer** se choisissent dans l'onglet Changements (sélecteur de checkpoint), pas encore depuis le fil.
- **Fichiers** : l'arbre et l'aperçu partagent l'onglet (aperçu en dessous) ; seuls les liens Markdown du fil sont suivis, pas le code en ligne.
- **`harness_status`** est lu (`dataDir` seulement) pour retrouver un worktree absent du journal.
- **Appliquer** liste les fichiers du diff depuis la base ; déjà appliqué, la confirmation dit que seuls ceux changés depuis sont réécrits.
- **Mock** : `atelier-api` simule une modification non commitée (`app/models.py`) pour voir un refus d'application.

## Découpage en deux temps

1. **Relire** : onglets, fichiers et aperçu, liens, diff coloré, terminal, appliquer, restaurer, bifurquer (aucun code Rust).
2. **Livrer et suivre** : publier, rebaser, panneau de session, chat latéral, « Nouvel onglet ».

Je vérifie à l'écran entre les deux.

## Vérification dans l'application (partie 1, 2026-11-30)

Harness réel, sessions jetables sur un dépôt temporaire (Haiku, effort faible), supprimées ensuite.

- **Vérifié** : onglets, arbre et aperçu, lien `fichier:ligne`, diff, terminal (gardé au changement de session), appliquer (réussite et refus), restaurer et annuler, bifurquer ; la restauration ferme le terminal et le processus qui y tournait.
- **Aussi vérifié (lots 2 et 3)** : carte de confiance (refusée), file d'attente (monter, modifier, supprimer, vidée dans l'ordre), long fil et recherche, dupliquer, archiver, restaurer, suppression groupée.
- **Corrigé au passage** : Échap perdu dans « Ajouter un projet » après un envoi ; file d'attente qui masquait le fil.
- **Non vérifié** : diff très long, réponse perdue, comparaison avec un harness sans ces méthodes, dépôt de fichiers depuis l'Explorateur.
- **Limite du harness** : il lance git sans la configuration système (`GIT_CONFIG_NOSYSTEM`). Sous Windows avec `core.autocrlf=true`, un fichier propre en CRLF peut être refusé par « Appliquer » comme « déjà modifié ».

## Réalisé : partie 2 « Livrer et suivre » (V1 à V4)

| Fichier | Rôle |
|---|---|
| `harness/` (`contract`, `client`, `tauri`, `mock`) | `publishChanges` (`harness_publish_changes`), `rebaseTask` (`harness_rebase_task`) ; `PublishCall` et `RebaseCall` sous la garde de dérive ; le mock refuse comme le harness (drapeau, tour, sur place, branche prise, session contaminée pour `termorcharness`, conflit pour `atelier-api`, « rien à faire ») et journalise `task.changes_published` / `task.rebased` |
| `review/copy.ts`, `actions.ts`, `crates/inser-agents-ui/src/review/review_actions.rs` | « Publier… » et « Rebaser… » (V1) dans la barre d'actions, selon les drapeaux ; confirmation (branche, message, fichiers publiés, push sur origin, pull request en brouillon) ; refus lu par `readRefusal` ; réponse perdue : `task.changes_published` / `task.rebased` relus au journal ; « Annuler le rebase » |
| `crates/inser-core/src/session_panel.rs`, `review/panel.ts`, `crates/inser-agents-shell/src/session_panel.rs` | panneau de session (V2) : `session_servers` (ports en écoute d'IP Helper, processus de la famille d'inser relevée par `usage.rs`, dossier courant lu dans le PEB, dans le worktree ou le projet) et `session_pull_request` (`gh pr view`, 12 s) ; branche par `git_status` |
| `review/side.ts`, `crates/inser-agents-ui/src/review/side_chat.rs`, `catalog.ts` | chat latéral (V3) : tâche en mode Plan, amorcée de la fin du fil, marquée `catalog.side` |
| `review/tabs.ts`, `home.ts`, `crates/inser-agents-ui/src/review/new_tab.rs`, `crates/inser-agents-shell/src/context_panel.rs` | « Nouvel onglet » (V4) : « + » ouvre la page, une tuile ouvre son outil à sa place, fermer le dernier onglet la laisse |

Écarts à cette conception :

- **Liens** : la pull request et les serveurs locaux se **copient** (bouton), comme les liens du fil ; inser n'ouvre pas de navigateur.
- **Nouvel onglet** : la recherche porte sur les fichiers de la session seulement (pas d'URL : pas de navigateur dans la colonne) ; tuiles fixes (Terminal, Fichiers, Changements, Chat latéral), sans « Personnaliser » ni épingles ; pas encore de raccourci (Codescape : ⌘T, ⌥⌘S ; Ctrl+Alt se confond avec AltGr).
- **Chat latéral** : démarré comme chez Codescape sur le **dossier du projet** (un worktree à lui pour un dépôt git), pas sur le worktree de la session ; il lit donc le projet, pas les changements non appliqués. Sans projet : un dossier de session à lui. Une question pendant qu'il répond attend (le bouton est grisé), sans file. Archiver la session garde ses chats latéraux ; la **supprimer les supprime** aussi (après sa propre suppression ; un refus est notifié) ; les dialogues de suppression l'annoncent. Une demande de confiance du projet s'y affiche avec le détail de ce qu'elle autorise.
- **Panneau de session** : pas de choix de branche, pas d'association manuelle de pull request, pas de menu « environnement » (inser n'a qu'une machine en mode Agents) ; usage = le compte de la session (fenêtre la plus consommée), un clic ouvre la page Usage. Serveurs : processus 64 bits seulement (le dossier courant d'un processus 32 bits n'est pas lu) ; un serveur lancé hors d'inser n'est pas vu.
- **Rebaser** ferme les terminaux de la session avant, comme une restauration (le dossier est réécrit).

## Vérification (partie 2, 2026-11-30)

Mock et tests seulement : aucune publication ni reprise sur un vrai dépôt, aucun drapeau du harness réel, aucune session réelle.

- **Vérifié par les tests** : `review/deliver.test.ts` (publier, contaminée, branche prise, drapeau éteint, rebaser et annuler, conflits, réponses perdues), `side.test.ts`, `home.test.ts`, `panel.test.ts`, `tabs.test.ts` ; Rust : `session_panel::tests` (ports et dossier courant réels du processus de test, filtrage de la famille, lecture de `gh`).
- **Non vérifié** : l'écran ; `gh` et `GetExtendedTcpTable` dans l'application ; les vrais textes de refus du harness hors de ceux recopiés de son dépôt.

## Vérification dans l'application (partie 2, 2026-11-30)

Harness réel, une session jetable et son chat latéral sur le dépôt temporaire (Haiku, effort faible), supprimés ensuite.

- **Vérifié** : « Nouvel onglet » et ses tuiles ; chat latéral (question, réponse, fin du fil connue, absent de la liste, confiance demandée avec son détail puis refusée) ; panneau de session (branche, serveur local lancé dans le terminal, usage, réponse de `gh` sans distant) ; ligne « Publier et Rebaser : drapeaux éteints » ; suppression (chat latéral annoncé puis supprimé, serveur arrêté, aucun worktree restant).
- **Corrigé au passage** : confiance du chat latéral montrée comme une approbation ordinaire ; chats latéraux absents des dialogues de suppression ; usage du panneau resté sur « … » ; double anneau de focus ; état vide affiché sous un chat latéral en attente ; onglets qui débordaient de la colonne.
- **Non vérifié** : publication et rebase réels (drapeaux éteints, aucun distant), pull request existante, « Annuler le rebase ».

## Essais réels de livraison (2026-11-30)

Dépôt public jetable `MakFly/inser-essai-livraison`, drapeaux `changes.publish` et `changes.rebase` allumés le temps des essais puis remis par défaut ; une session jetable (Haiku, effort faible), supprimée ensuite.

- **Vérifié** : publier (branche `termorcharness/…` poussée, pull request #1 en brouillon, auteur « noreply ») ; rebase sans conflit puis « Annuler le rebase » ; rebase en conflit (refus nommant le fichier, puis « Poser les conflits », marqueurs dans la session, résolus par l'agent) ; appliquer une session rebasée ; pull request existante lue par `gh` dans le panneau ; réponse à des demandes d'exécution depuis la page Approbations ; dépôt d'un fichier sur le compositeur (événement simulé, pas un vrai glisser depuis l'Explorateur).
- **Corrigé** : la pull request publiée apparaissait deux fois dans le panneau quand `gh` la voyait aussi ; Échap ne fermait le panneau que si le focus y était.
- **Reste** : l'avis « fichier en conflit » de la colonne reste affiché après la résolution par l'agent, jusqu'à l'action suivante.
