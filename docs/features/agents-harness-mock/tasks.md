# Tâches - Mode Agents sur un mock du contrat du harness (ex-termorcharness)

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4), que le mock simule par défaut ; `INSER_MOCK_RPC_PROTOCOL=2` reprend les noms historiques. Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Slug :** agents-harness-mock
- **Design :** [design.md](design.md)

Chaque tâche est testable seule et laisse l'application fonctionnelle.

## Ordre d'exécution

```mermaid
flowchart LR
    T1["T1 - Contrat TS, client, mock"] --> T2["T2 - Store et UI"]
    T2 --> T4["T4 - Build et tests"]
    T3["T3 - Docs"] --> T4
    T4 -.-> F1["F1 - Prérequis Windows termorcharness"]
    F1 -.-> F2["F2 - Binaire intermédiaire"]
    F2 -.-> F3["F3 - TauriHarness"]
    F3 -.-> F4["F4 - Packaging, CSP, processus"]

    classDef par fill:#d4f8d4,stroke:#2e7d32
    class T1,T3 par
```

T1 et T3 avancent en parallèle : T3 ne touche que `docs/features/`. Les jalons F1 à F4 sont futurs (pointillés).

## Tâches

- [ ] **T1** - Contrat TypeScript, client et mock *(en cours)*
  - Couvre : AC-2.1, AC-2.2, AC-3.1, AC-3.2
  - Fichiers : `crates/inser-agents/src/harness/contract.rs`, `client.ts`, `mock.ts` (+ tests)
  - Fini quand : les types recopient `termorcharness-rpc` et `Update` de `hub.rs` ; `getHarnessClient()` rend le `MockHarness` par défaut, `setHarnessClient()` le remplace ; les cinq scénarios rejouent la même suite d'événements avec une horloge manuelle (`bun test`)
- [x] **T2** - Branchement du store et de l'UI *(après T1)*
  - Couvre : AC-1.1 à AC-1.9, AC-2.3 (écarts : voir Notes)
  - Fichiers : `crates/inser-agents/src/store/`, `derive.ts` (+ `derive.test.ts`), `crates/inser-agents-shell/src/view.rs`, `crates/inser-agents-shell/src/sidebar.rs`, `crates/inser-agents-shell/src/board.rs`, `crates/inser-agents-shell/src/session_panes.rs`, `crates/inser-agents-shell/src/context_panel.rs`, `NewTaskDialog.tsx`, `status.tsx`, `crates/inser-agents/src/store/tests/`, `crates/inser-app/src/shell/title_bar.rs`
  - Fini quand : `SESSIONS` / `PROJECTS` figés ont disparu ; tour en flux, cartes, Stop, création de tâche, Board projeté et panneau Changements fonctionnent sur le mock ; tests du réducteur (`delta`, `seq`, snapshot) et de `boardColumn` passent
- [ ] **T3** - Documentation *(en cours)*
  - Couvre : -
  - Fichiers : `docs/features/agents-harness-mock/{spec,design,tasks}.md`, `docs/features/agents-reels/{spec,design}.md` (statut en pause)
  - Fini quand : spec, design et tâches écrits ; agents-reels marquée en pause avec renvoi
- [ ] **T4** - Vérification build et tests
  - Couvre : non-régression
  - Fichiers : -
  - Fini quand : `bun run build` et `bun test src` passent ; parcours de la spec vérifié à la main dans l'app

## Jalons futurs (intégration réelle)

- [ ] **F1** - Prérequis Windows côté termorcharness (hors d'inser) : `termorcharness-host` sous Windows 11, sandbox AppContainer, données sous `C:\termorcharness`, `rusqlite` aligné ou isolé, pont Claude et Python disponibles
- [ ] **F2** - Binaire intermédiaire Rust : embarque `termorcharness-host` sans la feature `server`, lignes JSON sur stdio au format `envelope.rs`, dans un Job Object `KILL_ON_JOB_CLOSE`
- [ ] **F3** - `TauriHarness` : commandes `harness_call` / `harness_subscribe`, relais des `event` par `ipc::Channel`, `setHarnessClient(new TauriHarness())` au démarrage ; les tests de T2 rejoués contre lui
- [ ] **F4** - Packaging (pont Claude, Python, Codex épinglé), CSP stricte, arrêt ordonné des processus à la fermeture d'inser

## Notes

Écarts de T2 avec la spec :

- **AC-1.7** : les colonnes « En revue » et « Prêt à merger » n'ont pas de source dans termorcharness ; le Board a quatre colonnes réelles (En cours, Attend ta réponse, Terminé, Échec) et une tâche `failed` va en « Échec », pas en « Attend ta réponse ». Table à jour dans le design.
- **AC-1.9** : pas de `harness_status` ; le store se reconstruit depuis le snapshot de `subscribe`, puis `harness_transcript` par tâche.
- **AC-1.5** : le mock n'a pas de scénario « démarrage en échec » déclenchable à la création ; l'affichage d'une tâche `failed` (carte du Board, bandeau dans le volet) se vérifie sur la tâche de démonstration.
- Création : pas de choix de modèle dans le formulaire (moteur, dépôt, placement, mode, consigne) ; le modèle reste celui par défaut du moteur.
