# Tâches - Lot 2, première partie : menu contextuel des sessions

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

Spec : [spec.md](spec.md) · Conception : [design-lot2-menu.md](design-lot2-menu.md)

```mermaid
flowchart LR
    M1["M1 Catalogue local"] --> M2["M2 Menu et clavier"]
    M2 --> M3["M3 Renommer, épingler, non lu"]
    M2 --> M4["M4 Archiver et restaurer"]
    M2 --> M5["M5 Supprimer"]
    M2 --> M6["M6 Dupliquer"]
    M3 --> M7["M7 Documentation"]
    M4 --> M7
    M5 --> M7
    M6 --> M7
```

- [x] **M1 - Catalogue local** : module pur testé (titres, épingles, non lues, archives), `inser.agents.catalog`.
- [x] **M2 - Menu** : `crates/inser-agents-shell/src/session_menu.rs`, clic droit et Maj+F10, flèches, sous-menu « Ouvrir dans », lettres, Échap ; copier l'identifiant et le chemin.
- [x] **M3 - Renommer, épingler, non lu** : renommage dans la carte, épinglées en tête, point de non-lu.
- [x] **M4 - Archiver** : notification « Annuler », section repliée « Archivées », restaurer.
- [x] **M5 - Supprimer** : `harness_delete` au client et au mock, dialogue dont le texte suit ce que supprime réellement termorcharness.
- [x] **M6 - Dupliquer** : `harness_fork_task` au client et au mock, depuis le dernier checkpoint lisible par la fenêtre.
- [x] **M7 - Documentation** : `DESIGN.md`, conception mise à jour.
