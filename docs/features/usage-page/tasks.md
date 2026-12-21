# Tâches - Page « Usage » des réglages Agents

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Slug :** usage-page
- **Design :** [design.md](design.md) (révision 2, approuvée le 2026-11-30)

Chaque tâche se teste seule et laisse le code en état de marche.

- **Côté termorcharness**, le travail se fait dans un worktree `C:\Users\kev\Documents\Lab\termorcharness-usage`, sur la branche `feat/usage-summary`. Le `main` de l'utilisateur, qui a des modifications en cours, reste intact.
- **Côté inser**, on avance en parallèle sur le contrat fixé par le design.

## Ordre d'exécution

```mermaid
flowchart LR
    subgraph termorcharness["termorcharness (worktree feat/usage-summary)"]
        T1["T1 - Journal : index, kinds_between,<br/>task_kinds, delete_task_retaining"]
        T2["T2 - budget.usage enrichi :<br/>engine, models[].usd"]
        T3["T3 - usage_summary.rs<br/>(agrégation pure)"]
        T4["T4 - Suppression avec<br/>usage.retained"]
        T5["T5 - RPC harness_usage_summary<br/>+ contrat + doc"]
    end
    subgraph inser["inser"]
        T6["T6 - Contrat, client, mock,<br/>garde de dérive"]
        T7["T7 - usageSummary.ts (pur)"]
        T8["T8 - Store usageHistory"]
        T9["T9 - UI : page, nav,<br/>UsageWindows, compteurs, suppression"]
    end
    T10["T10 - QA de bout en bout"]
    T1 --> T3
    T2 --> T3
    T3 --> T4
    T1 --> T4
    T3 --> T5
    T6 --> T7 --> T8 --> T9
    T5 -. "contrat généré (garde de dérive)" .-> T6
    T5 --> T10
    T9 --> T10
```

## Tâches

### termorcharness

- [x] **T1** - Journal
  - Couvre : risque performance, AC-1.7 (tâches supprimées)
  - Fichiers : `crates/termorcharness-store/src/journal.rs`
  - Contenu :
    - index `events_by_kind_ts` en `IF NOT EXISTS`, `SCHEMA_VERSION` inchangé ;
    - `kinds_between` ;
    - `task_kinds` ;
    - `delete_task_retaining`, atomique.
  - Fini quand :
    - les tests passent (bornes, index créé et utilisé d'après `EXPLAIN QUERY PLAN`, ouverture répétée, atomicité) ;
    - le test de performance `#[ignore]` lit 90 jours sur un million d'événements en moins de 200 ms.
- [x] **T2** - `budget.usage` enrichi
  - Couvre : risques coût et sous-agent
  - Fichiers : `crates/termorcharness-core/src/harness/budget/{mod.rs,spend.rs}`, `harness/agents.rs`
  - Contenu : `engine`, `models[i].usd`, `models[i].estimated`.
  - Fini quand :
    - `models[i].usd` égale le coût de `Spend::add`, plancher compris ;
    - `engine` est présent pour le moteur comme pour un sous-agent ;
    - les tests existants (`spend`, `activity/cost`, `Spend::journaled`) passent sans changement.
- [x] **T3** - `usage_summary.rs`
  - Couvre : AC-1.1, AC-1.2, AC-2.1, AC-2.3, AC-4.1
  - Fichiers : `crates/termorcharness-core/src/harness/usage_summary.rs`
  - Fini quand les tests unitaires du design passent :
    - tranches de 15 minutes ;
    - `budget.pool_usage` ignoré ;
    - sous-agent ;
    - tour commencé avant la plage ;
    - modèle `None` ;
    - modèle sans prix ;
    - coût `exact` ou `proportional` ;
    - rollup filtré par la plage ;
    - tâches distinctes.
- [x] **T4** - Suppression avec `usage.retained`
  - Couvre : AC-1.7
  - Fichiers : `crates/termorcharness-core/src/harness/delete.rs`
  - Fini quand le test de bout en bout montre que l'usage est le même avant et après `harness_delete`, et qu'une suppression qui échoue ne change rien.
- [x] **T5** - RPC `harness_usage_summary`
  - Couvre : AC-1.1 à AC-4.2
  - Fichiers : `host/termorcharness-rpc/src/{usage.rs,methods.rs,typescript.rs}`, `host/termorcharness-host/src/{rpc.rs,reads.rs}`, `packages/harness-client/src/contract.ts`, `docs/agents/budgets-and-places.md`
  - Fini quand :
    - le test d'appariement de `dispatch` et le test `typescript` (contrat régénéré) passent ;
    - les refus de plage sont testés ;
    - `cargo test --workspace` est vert.

### inser

- [x] **T6** - Contrat, client, mock et garde de dérive
  - Couvre : AC-4.3, AC-4.5
  - Fichiers : `crates/inser-agents/src/harness/{contract.ts,client.ts,tauri.ts,mock.ts,mockFlags.ts,contract.drift.test.ts}`
  - Fini quand :
    - le mock répond de façon déterministe, avec plusieurs fournisseurs, un modèle sans prix, une tranche `proportional` et un jour vide ;
    - le drapeau « méthode inconnue » existe ;
    - le test de dérive compare la copie au contrat de `TERMORCHARNESS_DIR` (par défaut `../termorcharness`) et se saute en le disant quand ce contrat n'a pas encore `UsageSummary`.
- [x] **T7** - `crates/inser-agents/src/usage_summary.rs`
  - Couvre : AC-1.1, AC-1.2, AC-1.3, AC-1.5, AC-2.1, AC-2.2, AC-2.3, AC-4.1
  - Fichiers : `crates/inser-agents/src/usage_summary.rs` (+ `.test.ts`)
  - Fini quand les tests passent sous `TZ` Paris (changement d'heure), Kolkata, Katmandou et Chatham.
- [x] **T8** - Store
  - Couvre : AC-1.2, AC-1.3, AC-1.4, AC-4.2, AC-4.3
  - Fichiers : `crates/inser-agents/src/store/` (+ `crates/inser-agents/src/store/tests/`)
  - Fini quand les tests couvrent :
    - le chargement ;
    - les anciens chiffres gardés pendant l'actualisation ;
    - l'erreur ;
    - `unsupported` ;
    - les préférences gardées et revalidées.
- [x] **T9** - Interface
  - Couvre : AC-1.1 à AC-1.7, AC-2.x, AC-3.x, AC-4.x
  - Fichiers : `settings/{pages.ts,SettingsNav.tsx,UsagePage.tsx}`, `crates/inser-agents-settings/src/screen.rs`, `crates/inser-agents-shell/src/usage_meters.rs`, `crates/inser-agents-shell/src/usage_windows.rs`, `crates/inser-agents-shell/src/delete_dialog.rs`, `pages.test.ts`
  - Fini quand `bun run build` (tsc et vite) et `bun test src` passent.

### US-5 - Équivalent API des historiques locaux et de Bash

- [x] **T11** — Calculer les requêtes Codex avec la table datée partagée par Orcharness. Couvrir les paliers, les catégories de cache, les modèles inconnus et les tarifs manquants.
- [x] **T12** — Conserver les compteurs typés dans le cache version 3. Écarter les doublons, les sessions déjà gérées et les dates invalides sur des profils de test jetables.
- [x] **T13** — Afficher le total, les sources et la couverture. Les données locales suivent l’interrupteur et les bornes de la période. Le montant API est distinct de la facture et des quotas du forfait.

### Fin

- [~] **T10** - QA de bout en bout (automatisée faite ; rendu dans la fenêtre native à faire par l'utilisateur, voir design « Écarts d'implémentation »)
  - Couvre : tous les AC
  - Contenu : l'app en mode mock dans `bun run tauri dev`, en parcourant chaque AC, puis `cargo test --workspace` côté termorcharness et le test de dérive avec `TERMORCHARNESS_DIR` pointé sur le worktree.
