# Tâches - Lot 5 : écrans et réglages

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

Spec : [spec.md](spec.md) · Conception : [design-lot5.md](design-lot5.md)

```mermaid
flowchart LR
    S1["S1 Navigation et filtre"] --> S2["S2 Approbations"]
    S1 --> S3["S3 Activité et Suivi"]
    S1 --> S4["S4 Journal"]
    S1 --> S5["S5 Application et Développement"]
    S2 --> A1["A1 Thèmes et préférences"]
    S3 --> A1
    S4 --> A1
    S5 --> A1
    A1 --> A2["A2 Page Apparence"]
    A1 --> A3["A3 Terminal, éditeur et fil"]
    A2 --> U1["U1 harness_activity"]
    A3 --> U1
    U1 --> U2["U2 Forfait et usage"]
    U2 --> U3["U3 Historiques locaux"]
    U2 --> U4["U4 Modèles visibles"]
    U4 --> U5["U5 OpenCode"]
```

## 1. Naviguer et suivre (aucun code Rust)

- [x] **S1 - Navigation** (AC-5.3) : table des pages, groupes Compte, Sessions, Application, « Rechercher un réglage ».
- [x] **S2 - Approbations** (AC-5.2) : « En attente » et « Historique ».
- [x] **S3 - Activité et Suivi des sessions** (AC-5.2).
- [x] **S4 - Journal** (AC-5.2) : pages de 100, filtre par session, détail.
- [x] **S5 - Application et Développement** (AC-5.3) : état du paquet, état du harness, noyaux (`harness_kernels`), drapeaux.

## 2. Apparence (aucun code Rust)

- [x] **A1 - Thèmes** (AC-5.4) : variables par thème, préférences gardées, thème système.
- [x] **A2 - Page Apparence** (AC-5.4) : thème, accent, taille du texte, densité.
- [x] **A3 - Suivi du thème** (AC-5.4) : terminaux, éditeur de code, fil.

## 3. Usage et modèles

- [x] **U1 - Activité du harness** (AC-5.1) : `harness_activity` au client et au mock.
- [x] **U2 - Forfait et usage** (AC-5.1) : onglets par compte, fenêtres, chiffres, calendrier, tokens, heures.
- [x] **U3 - Historiques locaux** (AC-5.1) : commande Rust, sans double compte, sur demande.
- [x] **U4 - Modèles visibles** (AC-5.3).
- [x] **U5 - OpenCode et documentation** (AC-5.3).
