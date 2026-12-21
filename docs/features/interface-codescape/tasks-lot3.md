# Tâches - Lot 3 : conversation et champ de message

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

Spec : [spec.md](spec.md) · Conception : [design-lot3.md](design-lot3.md)

```mermaid
flowchart LR
    C1["C1 Brouillons"] --> C2["C2 File d'attente"]
    C2 --> C3["C3 Pièces jointes"]
    C1 --> C4["C4 Mentions et commandes"]
    C3 --> L1["L1 Long fil"]
    C4 --> L1
    L1 --> L2["L2 Recherche et saut de tour"]
    L1 --> L3["L3 Carte des changements"]
    L2 --> L4["L4 Nouvelle session"]
    L3 --> L4
    L4 --> L5["L5 Confiance et contexte"]
```

## 1. Écrire

- [x] **C1 - Brouillons** (AC-3.4) : stockage IndexedDB, `drafts.ts` testé, texte gardé par session et pour la nouvelle session.
- [x] **C2 - File d'attente** (AC-3.2, AC-3.3) : `queue.ts` testé, clé d'idempotence, états en attente, en vol, incertain, absent ; plateau au-dessus du champ.
- [x] **C3 - Pièces jointes** (AC-3.1) : menu, collage, glisser-déposer (`dragDropEnabled`), limites, puces dans le champ et dans le fil.
- [x] **C4 - Mentions et commandes** (AC-3.4) : `@` et `/`.

## 2. Lire et démarrer

- [x] **L1 - Long fil** (AC-3.5) : replis pilotés de l'extérieur, virtualisation par tour au-delà de 16 tours.
- [x] **L2 - Recherche et saut de tour** (AC-3.5) : Ctrl+F, Alt+Page préc./suiv.
- [x] **L3 - Carte des changements** (AC-3.5).
- [x] **L4 - Nouvelle session** (AC-3.6) : écran, annonce (projets récents retirés ensuite), `reason` au contrat ; `NewTaskDialog` supprimé.
- [x] **L5 - Confiance et contexte** (AC-3.6).
