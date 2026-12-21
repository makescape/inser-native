# Tâches - Lot 1 : châssis

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

Spec : [spec.md](spec.md) · Conception : [design-lot1.md](design-lot1.md)

```mermaid
flowchart LR
    T1["T1 Notifications"] --> T2["T2 État du harness"]
    T2 --> T3["T3 Usage par compte"]
    T3 --> T4["T4 Barre de titre"]
    T1 --> T5["T5 Liste des sessions"]
    T5 --> T6["T6 Largeurs"]
    T4 --> T7["T7 Documentation"]
    T6 --> T7
```

- [x] **T1 - Notifications** (AC-1.6) : `toasts.ts` testé, `crates/inser-agents-ui/src/widgets/toaster.rs` ; remplace `error` / `ErrorToast`.
- [x] **T2 - État du harness** (AC-1.5) : événement `harnessLost` dans `crates/inser-core/src/harness/daemon.rs`, `subscribe(onUpdate, onLost)` dans `harness/{client,tauri,mock}.ts`, `link` dans le store, « Relancer ».
- [x] **T3 - Usage par compte** (AC-1.3, AC-1.5) : lecture des comptes, seuils 75/90, fenêtre la plus consommée, `crates/inser-agents-shell/src/usage_meters.rs` ; suppression de la logique « LLM suivi ».
- [x] **T4 - Barre de titre** (AC-1.1, AC-1.3, AC-1.5) : logo et titre, état du harness, compteurs, Approbations ; « + Session » et la cloche retirés.
- [x] **T5 - Liste des sessions** (AC-1.2) : tri par dernière activité dans `derive.ts`, `crates/inser-agents-shell/src/session_list.rs`, haut de la barre latérale ; arbre et boutons factices retirés.
- [x] **T6 - Largeurs** (AC-1.4) : `crates/inser-agents-ui/src/widgets/resize_handle.rs`, largeurs dans l'écran gardé.
- [x] **T7 - Documentation** : `DESIGN.md` (Mode Agents), commentaires de module périmés.
