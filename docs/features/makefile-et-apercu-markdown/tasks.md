# Tâches - Coloration des Makefile et aperçu Markdown

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Spec :** [spec.md](spec.md)
- **Conception :** [design.md](design.md)
- **État de référence :** 318 tests réussis, `bun run build` réussi.

## Ordre

```mermaid
flowchart LR
    T1["T1 Makefile<br/>AC-1.1 à 1.5"] --> T3["T3 Onglet d'aperçu<br/>AC-2.1, 2.7, 2.8, 3.x"]
    T2["T2 Analyse et rendu<br/>AC-2.2 à 2.6"] --> T3
    T3 --> T4["T4 Revue et vérification"]
```

T1 et T2 sont menées en parallèle : elles ne touchent aucun fichier commun.

## Liste

- [x] **T1 - Makefile** (AC-1.1 à AC-1.5) : `editor/makefile.ts`, `editor/languages.ts` (noms de fichiers, `isMarkdown`, `codeParser`) et leurs tests.
- [x] **T2 - Analyse et rendu Markdown** (AC-2.2 à AC-2.6) : `features/preview/parse.ts`, `links.ts`, `crates/inser-editor/src/views/preview_view.rs`, export des couleurs de `editor/theme.ts`, dépendances, tests.
- [x] **T3 - Onglet d'aperçu** (AC-2.1, AC-2.7, AC-2.8, AC-3.1 à AC-3.3) : store, session, abonnement aux documents, `source.ts`, `crates/inser-editor/src/views/preview_view.rs`, en-tête, onglets, barre d'état, commandes, filtres d'onglets, tests.
- [x] **T4 - Revue et vérification** : relecture du diff, `bun test src`, `bun run build`, parcours des critères.

## Résultat de la vérification

400 tests réussis, `bun run build` réussi. « Navigateur » : navigateur intégré avec backend simulé ou page de vérification. Rien n'a été essayé dans l'application Tauri ni en SSH.

| Critère | État | Preuve |
|---------|------|--------|
| AC-1.1 à AC-1.3, AC-1.5 | Réussi | tests ; coloration vue dans le navigateur |
| AC-1.4 | Réussi | test ; retour à la ligne vu dans le navigateur |
| AC-2.1, AC-2.8 | Réussi | tests ; navigateur |
| AC-2.2, AC-2.3, AC-2.5, AC-2.6 | Réussi | tests ; rendu vu dans le navigateur |
| AC-2.4 | Partiel | ancres et classement des liens vérifiés ; copie dans le presse-papiers non vérifiée |
| AC-2.7 | Partiel | « Rien à afficher » vu ; messages d'erreur et hors ligne non vus à l'écran |
| AC-3.1 | Réussi | tests ; navigateur |
| AC-3.2 | Partiel | local réussi ; disque distant au-delà de 0,5 s |
| AC-3.3 | Réussi | tests seulement |
