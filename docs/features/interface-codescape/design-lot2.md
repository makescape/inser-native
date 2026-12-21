# Conception - Lot 2, suite : retrouver et ranger les sessions

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Spec :** [spec.md](spec.md), AC-2.1 à AC-2.6
- **Déjà livré :** menu contextuel d'une session, catalogue local, archivage et restauration, suppression, duplication ([design-lot2-menu.md](design-lot2-menu.md))
- **Date :** 2026-11-30
- **Statut :** Approuvée le 2026-11-30

## Ce qui reste

| Élément | AC | Ce que tu verras |
|---|---|---|
| Recherche et filtre | 2.1 | « Rechercher » devient un champ, suivi de « Filtrer par projet » (plusieurs possibles) et « Ajouter un projet » |
| Palette Ctrl+K | 2.1 | en mode Agents : sessions qui attendent d'abord, actions, pages des réglages, sessions |
| Sélection multiple | 2.2 | Ctrl+clic et Maj+clic ; le menu agit sur « N sessions » (épingler, non lu, archiver, supprimer) |
| Page Archivées | 2.3 | dans les réglages : recherche, rouvrir, restaurer, supprimer ; la section repliée de la liste devient un lien vers elle |
| Suppression d'un projet | 2.4 | depuis le filtre ; il faut taper son nom ; en cas d'échec on relance le reste |
| Ajouter un projet | 2.5 | dialogue : parcourir un dossier, cloner une URL, créer un projet |

## Architecture

```mermaid
flowchart LR
    side["AgentsSidebar [modifié]"] --> search["search.ts [nouveau]"]
    palette["AgentsPalette.tsx [nouveau]"] --> search
    cmd["commands/builtin.ts [modifié]"] -- "Ctrl+K" --> palette
    search --> store["store.ts [modifié]"]
    list["SessionList : sélection [modifié]"] --> store
    page["settings/ArchivedPage.tsx [nouveau]"] --> store
    add["AddProjectDialog.tsx [nouveau]"] -- "clone, dossier" --> rust["commandes Tauri [nouvelles]"]
    add --> catalog["catalog.ts : projets [modifié]"]
    del["DeleteProjectDialog.tsx [nouveau]"] -- "harness_delete, un par un" --> store
    store --> catalog
    classDef new fill:#d4f8d4,stroke:#2e7d32,color:#000
    class search,palette,page,add,rust,del new
```

## Solution

- **`search.ts`** (pur, testé) : sans accents ni casse, chaque mot doit se trouver dans le titre, le projet, le dossier, l'identifiant ou le texte du fil. Sert au champ, à la palette et à la page Archivées.
- **Palette** : composant propre au mode Agents, car celle de l'éditeur ne connaît que fichiers, commandes et lignes. Les accords « Ctrl+K … » de l'éditeur sont désactivés en mode Agents ; en mode Editor rien ne change.
- **Projets** : inser les déduit aujourd'hui des sessions. Un projet ajouté sans session est gardé dans le catalogue local.
- **Cloner et créer** : deux commandes Tauri, sur le modèle de `git_init`. Clone : URL passée après `--`, destination absente ou vide, aucune question interactive de git, annulable. Créer : nouveau dossier puis `git init`.

## Suppression d'un projet

```mermaid
sequenceDiagram
    participant U as Utilisateur
    participant D as DeleteProjectDialog
    participant S as store.ts
    participant H as termorcharness
    U->>D: tape le nom du projet
    D->>S: supprimer ses N sessions
    loop une par une
        S->>H: harness_delete
        alt refus
            H-->>S: message
            S-->>D: arrêt, « Réessayer » sur le reste
        else supprimée
            H-->>S: ok
        end
    end
    S->>S: projet retiré du catalogue
    D-->>U: bilan (le dossier du projet reste)
```

## Précisions de l'implémentation (2026-11-30)

- **Un seul dialogue de suppression multiple** : `crates/inser-agents-shell/src/delete_sessions_dialog.rs` (au lieu de `DeleteProjectDialog.tsx`) sert à la sélection et au projet ; un projet avec un dossier demande son nom, « Sans projet » non. `store.deleteSessions` supprime une à une et s'arrête au premier refus ; `deleteSession` (une session) partage le même cœur.
- **Ctrl+K** : le registre des commandes gagne `when` (raccourci non écouté du tout quand il est faux). Les accords « Ctrl+K … » de l'éditeur ont `when` = mode Editor ; `agents.palette` (Ctrl+K simple, donc pris aussi dans un champ comme le compositeur) a `when` = mode Agents. Testé dans `commands/builtin.test.ts` sur les vraies commandes.
- **Palette** : `crates/inser-agents-shell/src/palette.rs`, ouverte par `paletteOpen` du store ; ses lignes sont lues à l'ouverture (la liste ne bouge pas pendant un tour). Le classement suit codescape (`palette.rs` `search`), dans `search.ts`.
- **Recherche de la liste** : elle filtre la liste dans son ordre (épinglées, activité), sans la reclasser ; le fil n'est lu que pour une recherche non vide. Le filtre par projet (`projectFilter`) n'est pas gardé d'un lancement à l'autre.
- **Sélection multiple** : aussi au clavier (Ctrl+Espace, Maj+↑↓) ; elle ne garde que les cartes montrées. Archiver laisse en vue celles qui attendent une décision et le dit dans la notification ; la suppression les signale dans sa liste.
- **Page Archivées** : groupe « Tâches » de la navigation des réglages, et dans la palette. « Rouvrir » ouvre la session sans la restaurer.
- **Projets ajoutés** : clé à part `inser.agents.projects` (`catalog.ts` : `parseProjects`, `withProject`, `withoutProject`), proposés aussi dans le choix du projet du compositeur (`knownRepos`). Après l'ajout, une nouvelle session s'ouvre sur le projet (comme codescape).
- **Commandes Tauri** : module `crates/inser-core/src/projects.rs` (`project_clone`, `project_clone_cancel`, `project_create`), sur le backend local et `ExecRequest` comme `git_init`, mais hors de `git/mod.rs` pour ne pas toucher au reste ; les clones en cours sont dans une table du module plutôt que dans `AppState`. Invites coupées : `GIT_TERMINAL_PROMPT=0`, `GIT_ASKPASS` vide, `SSH_ASKPASS_REQUIRE=never`, `GCM_INTERACTIVE=never` et `credential.interactive=never` (gestionnaire d'identifiants de Git pour Windows), `ssh -o BatchMode=yes`. Le dossier parent doit exister (git ne crée rien au-dessus). Côté fenêtre, `ipc/projects.ts` (`projectOps`, remplaçable par les tests).

## Alternatives écartées

- **Ajouter des modes à la palette de l'éditeur** : 467 lignes liées aux fichiers et aux groupes, le mélange compliquerait les deux.
- **Registre de projets côté harness** : il n'en a pas.
- **Garder la section repliée et ajouter la page** : deux endroits pour la même liste.

## Risques

| Risque | Parade |
|---|---|
| Supprimer un projet efface plusieurs sessions et leurs worktrees non appliqués | nom à retaper, liste de ce qui part, arrêt au premier refus ; le dossier du projet n'est pas touché |
| Clone qui attend un mot de passe sans fin | invite de git coupée, erreur affichée telle quelle, bouton Annuler |
| Modifier le Rust relance `tauri dev` | prévenu avant ; les sessions ouvertes se ferment à la relance |
| Ctrl+K capté dans le compositeur | voulu : la palette s'ouvre aussi depuis un champ en mode Agents |

## Ordre prévu

Recherche et filtre, palette, sélection multiple, page Archivées, suppression d'un projet, ajout d'un projet (le seul qui touche au Rust, en dernier).
