# Conception - Lot 2, première partie : menu contextuel des sessions

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Spec :** [spec.md](spec.md), AC-2.2 à AC-2.4 ; demande du 2026-11-30 : « comme sous Claude Code »
- **Date :** 2026-11-30
- **Statut :** Approuvée le 2026-11-30, sans les sections ni l'imbrication

Aujourd'hui, un clic droit sur une carte ouvre le menu du navigateur (Actualiser, Inspecter…). Il est remplacé par un menu de session.

## Entrées

| Entrée (touche) | Effet | D'où vient la donnée |
|---|---|---|
| Ouvrir dans ▸ | volet actif, autre volet, mode Editor (dossier de la session) | fenêtre |
| Épingler (P) | la session reste en tête de liste | inser |
| Marquer comme non lu (U) | point sur la carte jusqu'à son ouverture ; grisé si déjà non lue | inser |
| Renommer (R) | titre modifié dans la carte, Échap annule | inser |
| Dupliquer (F) | nouvelle session depuis le dernier checkpoint ; grisé pendant un tour ou sans checkpoint | `harness_fork_task`, à ajouter au client |
| Copier l'identifiant, Copier le chemin | presse-papiers | fenêtre |
| Archiver (A) | quitte la liste, notification avec « Annuler » ; section repliée « Archivées » en bas de liste pour restaurer | inser |
| Supprimer… (D), en rouge | dialogue de confirmation, puis suppression définitive | `harness_delete`, à ajouter au client |

Absent : « Continuer dans le cloud » (termorcharness n'a pas de cloud). À décider : « Déplacer vers une section » et « Imbriquer sous », que Codescape n'a pas et qui demandent des groupes dans la liste.

## Parcours

```mermaid
flowchart TD
    card(["Carte de session"]) -- "clic droit, Maj+F10" --> menu["SessionMenu [nouveau]"]
    menu -- "P, U, R, A" --> catalog["Catalogue local [nouveau]"]
    catalog --> list["SessionList [modifié]"]
    menu -- "F" --> fork["harness_fork_task"]
    menu -- "D" --> confirm{"Confirmé ?"}
    confirm -- "non" --> list
    confirm -- "oui" --> del["harness_delete"]
    del -- "réussi" --> list
    del -- "refus affiché tel quel" --> toast["Notification"]
    fork --> list
    classDef new fill:#d4f8d4,stroke:#2e7d32,color:#000
    class menu,catalog new
```

## Solution

- `crates/inser-agents-shell/src/session_menu.rs`, posé au pointeur, sur le mécanisme de menu existant (`thread/Menu.tsx`) : flèches, → pour le sous-menu, Échap rend le focus à la carte, lettres actives menu ouvert.
- Catalogue local (titres, épingles, non lues, archives) : un module pur testé, gardé dans `localStorage` (`inser.agents.catalog`), revalidé à la lecture. Le harness n'a ni titre, ni épingle, ni archive.
- Le titre renommé remplace partout le titre tiré du transcript (`useTitles`).

## Précisions de l'implémentation (2026-11-30)

- **Menu** : `shell/Menu.tsx` étendu (placement au point par portail, sous-menu, lettre de raccourci, entrée en rouge) plutôt que `thread/Menu.tsx`, dont l'apparence est celle du fil. Clic droit, Maj+F10 ou la touche Menu ; F2 renomme aussi depuis la carte.
- **Ouvrir dans › Mode Editor** : ouvre `task.repo`, seul dossier que la fenêtre connaît (le projet, ou le dossier d'une session sans projet) ; le chemin du worktree n'est pas exposé par le harness. « Copier le chemin » copie ce même dossier.
- **Supprimer** (`harness_delete`, lu dans termorcharness : host `sessions.rs` `delete`, core `harness/delete.rs` `delete_task`, git `remove.rs` `remove_task`) : la session est arrêtée (cartes refusées), ses travailleurs arrêtés mais gardés ; puis sont effacés son dossier de session sans projet, son worktree (`git worktree remove --force` : les changements non appliqués partent), ses références de checkpoints, d'application et de plan, ses dossiers internes (scratch, cookies, contexte), ses autorisations et secrets de tâche, sa conversation et son journal (en dernier). Restent les branches, l'index et la copie de travail du projet ; une session sur place laisse le dossier tel quel. Refus possibles affichés tels quels : tâche tenue par une autre opération, application interrompue, tour qui ne finit pas à temps. Le dialogue adapte son texte au placement connu (`meta.placement`), et reste prudent (« s'il en a un ») pour une session relue du journal.
- **Dupliquer** (`harness_fork_task`) : la fenêtre lit le dernier checkpoint par `harness_journal { taskId, kind: "checkpoint.created", limit: 1 }` (le plus récent d'abord, reads.rs) et l'envoie par son tour (sinon par son commit), noms que `checkpoints/mod.rs` `resolve` accepte. Entrée grisée pendant la lecture, sans checkpoint ou pendant un tour. La copie (`ForkView`) est ajoutée fermée, avec le moteur, l'instance et le compte de la source, nommée « … (copie) » ; son premier message la rouvre (`harness_resume`).
- **Archiver** : refusé pour une session qui attend une décision ; une carte qui arrive pour une session archivée la restaure, pour qu'une attente ne soit jamais cachée. Une archivée ne revient pas par Précédent.
- Le bouton Approbations de la barre de titre a été retiré le même jour (demande de l'utilisateur, voir design-lot1.md).

## Alternatives écartées

- **Base SQLite pour le catalogue** (choix de Codescape) : quelques clés par session tiennent dans `localStorage`.
- **Entrées grisées « bientôt »** : le lot 1 vient de retirer les boutons factices.

## Risques

| Risque | Parade |
|---|---|
| Supprimer est irréversible | dialogue qui dit ce qui part ; avant d'écrire son texte, vérifier dans termorcharness le sort du worktree et de ses changements |
| « Dupliquer » demande un checkpoint | vérifier qu'il se lit depuis la fenêtre ; sinon l'entrée est retirée et signalée |
| Catalogue perdu avec le stockage de la fenêtre | les sessions restent dans le journal du harness ; seuls titres, épingles et archives repartent à zéro |

## Hors de cette partie

Sélection multiple, recherche, filtre par projet, Ctrl+K, page « Archivées », ajout de projet : suite du lot 2.
