# Tâches - Lot 2, suite : retrouver et ranger les sessions

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

Spec : [spec.md](spec.md) · Conception : [design-lot2.md](design-lot2.md) · Menu déjà livré : [tasks-lot2-menu.md](tasks-lot2-menu.md)

```mermaid
flowchart LR
    S1["S1 Recherche et filtre"] --> S2["S2 Palette Ctrl+K"]
    S1 --> S4["S4 Page Archivées"]
    S3["S3 Sélection multiple"] --> S4
    S1 --> S5["S5 Supprimer un projet"]
    S5 --> S6["S6 Ajouter un projet"]
    S2 --> S7["S7 Documentation"]
    S4 --> S7
    S6 --> S7
```

- [x] **S1 - Recherche et filtre** (AC-2.1) : `search.ts` testé, champ et filtre par projet en haut de la barre latérale.
- [x] **S2 - Palette Ctrl+K** (AC-2.1) : `crates/inser-agents-shell/src/palette.rs` ; accords « Ctrl+K … » de l'éditeur désactivés en mode Agents.
- [x] **S3 - Sélection multiple** (AC-2.2) : Ctrl+clic, Maj+clic, Échap ; menu sur « N sessions ».
- [x] **S4 - Page Archivées** (AC-2.3) : dans les réglages ; la section repliée devient un lien.
- [x] **S5 - Supprimer un projet** (AC-2.4) : depuis le filtre, nom à retaper, arrêt au premier refus, reprise du reste.
- [x] **S6 - Ajouter un projet** (AC-2.5, AC-2.6) : parcourir, cloner, créer ; commandes Tauri testées ; projets gardés au catalogue.
- [x] **S7 - Documentation** : `DESIGN.md`, conception mise à jour.
