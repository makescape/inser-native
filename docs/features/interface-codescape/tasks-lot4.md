# Tâches - Lot 4 : revue et livraison

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

Spec : [spec.md](spec.md) · Conception : [design-lot4.md](design-lot4.md)

```mermaid
flowchart LR
    R1["R1 Onglets"] --> R2["R2 Fichiers et aperçu"]
    R2 --> R3["R3 Liens fichier:ligne"]
    R1 --> R4["R4 Diff coloré"]
    R1 --> R5["R5 Terminal"]
    R4 --> R6["R6 Appliquer, restaurer, bifurquer"]
    R3 --> V1["V1 Publier et rebaser"]
    R5 --> V1
    R6 --> V1
    V1 --> V2["V2 Panneau de session"]
    V1 --> V3["V3 Chat latéral"]
    V2 --> V4["V4 Nouvel onglet"]
    V3 --> V4
```

## 1. Relire (aucun code Rust)

- [x] **R1 - Onglets** (AC-4.1) : colonne à onglets par session, ouvrir, fermer, Ctrl+1 à 9.
- [x] **R2 - Fichiers et aperçu** (AC-4.2) : `listDir` et `readFile` au client et au mock, arbre, aperçu numéroté et coloré.
- [x] **R3 - Liens** (AC-4.2) : `fichier:ligne` du fil vers l'aperçu.
- [x] **R4 - Diff coloré** (AC-4.2) : Lezer, virtualisé.
- [x] **R5 - Terminal** (AC-4.2) : dans le dossier de la session, gardé par session, fermé à l'archivage et à la suppression.
- [x] **R6 - Appliquer, restaurer, bifurquer** (AC-4.3, AC-4.5) : confirmations, refus tels quels, réponse perdue.

## 2. Livrer et suivre

- [x] **V1 - Publier et rebaser** (AC-4.3, AC-4.5) : selon les drapeaux.
- [x] **V2 - Panneau de session** (AC-4.4) : dont les commandes Rust (ports, `gh`).
- [x] **V3 - Chat latéral** (AC-4.1).
- [x] **V4 - Nouvel onglet et documentation** (AC-4.1).
