# Design technique - Page « Usage » des réglages Agents

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4), et la page dit « journal du harness ». Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Slug :** usage-page
- **Date :** 2026-11-30
- **Statut :** Approuvée le 2026-11-30 (révision 2 : risques corrigés à la source, plus seulement atténués)
- **Spec :** [spec.md](spec.md)

## Analyse d'impact

Deux dépôts sont touchés. Dans termorcharness, la méthode de lecture s'accompagne de trois petits changements d'écriture, qui rendent les chiffres exacts et durables. Dans inser, une page de réglages s'ajoute.

| Zone | Fichiers / modules | Changement |
|------|--------------------|------------|
| Journal | `termorcharness/crates/termorcharness-store/src/journal.rs` | **Nouveaux** : index `events_by_kind_ts(kind, ts_ms)` créé à l'ouverture (`IF NOT EXISTS`, sans changer `SCHEMA_VERSION`) ; `kinds_between(since, until, kinds)` ; `task_kinds(task_ids, kinds)` ; `delete_task_retaining(task_id, retained)` (rollup + suppression, une seule transaction) |
| Écriture `budget.usage` | `termorcharness/crates/termorcharness-core/src/harness/budget/{mod.rs,spend.rs}`, `harness/agents.rs` | **Ajout de champs** : `engine` (moteur du tour ou du sous-agent) ; `usd` et `estimated` sur chaque entrée de `models`, calculés par le même `Spend::add` que le budget |
| Suppression de tâche | `termorcharness/crates/termorcharness-core/src/harness/delete.rs` | Le journal de la tâche est remplacé par un `usage.retained` (tokens et coût par tranche, sans contenu) |
| Agrégation | `termorcharness/crates/termorcharness-core/src/harness/usage_summary.rs` | **Nouveau** module pur (côté core, car `delete.rs` s'en sert aussi) |
| Lecture host | `termorcharness/host/termorcharness-host/src/reads.rs` | **Nouveau** `usage_summary()` |
| Routage RPC | `termorcharness/host/termorcharness-rpc/src/methods.rs`, `host/termorcharness-host/src/rpc.rs` | **Nouveau** `reads("harness_usage_summary")` et son bras dans `dispatch` |
| DTO + contrat TS | `termorcharness/host/termorcharness-rpc/src/usage.rs`, `typescript.rs`, `packages/harness-client/src/contract.ts` (régénéré) | **Nouveaux** `UsageSummaryCall`, `UsageSummary`, `UsageBucket` |
| Doc termorcharness | `termorcharness/docs/agents/budgets-and-places.md` | Sections « Usage dans le temps » et « Usage d'une tâche supprimée » |
| `harness_activity` | `termorcharness/host/termorcharness-host/src/activity*.rs` | Aucun (Codescape) ; `owner()` et `counted()` réutilisés |
| Contrat inser | `inser/src/features/agents/harness/contract.ts`, `client.ts`, `crates/inser-agents/src/harness/core.rs` | Types recopiés, méthode `usageSummary` |
| Garde de dérive | `inser/src/features/agents/harness/contract.drift.test.ts` | **Nouveau** : compare les types recopiés au contrat généré de termorcharness |
| Mock | `inser/src/features/agents/harness/mock.ts`, `crates/inser-agents/src/harness/mock/flags.rs` | Réponse déterministe ; drapeau « méthode inconnue » |
| Logique pure | `inser/src/features/agents/usageSummary.ts` (+ `.test.ts`) | **Nouveau** : regroupement local, totaux, tris, libellés |
| Store | `inser/src/features/agents/store.ts` | État `usageHistory`, `loadUsageSummary`, préférences de la page |
| Pages | `inser/src/features/agents/settings/pages.ts`, `crates/inser-agents-settings/src/nav.rs`, `crates/inser-agents-settings/src/screen.rs` | Page `"usage"` dans le groupe Tâches, après Budgets |
| Page | `inser/src/features/agents/settings/UsagePage.tsx` | **Nouveau** |
| Compteurs | `inser/src/features/agents/UsageMeters.tsx`, **nouveau** `crates/inser-agents-shell/src/usage_windows.rs` | Liste des fenêtres partagée ; bouton « Voir l'usage » |
| Suppression (texte) | `inser/src/features/agents/DeleteDialog.tsx` | Une phrase : tokens et coût restent comptés dans Usage, sans contenu |

Côté Rust d'inser (`src-tauri`), rien ne change : `harness_call` transmet déjà toute méthode `harness_*`.

## Solution proposée

### Vue d'ensemble

1. **À l'écriture**, termorcharness enregistre dans chaque `budget.usage` le **moteur** du rapport et le **coût de chaque modèle**, tel que le budget le calcule (plancher de prompt compris). La page et le budget ont donc une seule et même source pour le coût.
2. **À la suppression d'une tâche**, ses tranches d'usage sont gardées dans un événement `usage.retained`, puis son journal est effacé. Les deux opérations se font dans la même transaction SQLite : l'usage n'est jamais perdu ni compté deux fois.
3. **À la lecture**, `harness_usage_summary` agrège une plage UTC `[sinceMs, untilMs)`, grâce à l'index `(kind, ts_ms)`, en **tranches de 15 minutes UTC** × fournisseur × modèle. Tous les fuseaux du monde ont un décalage multiple de 15 minutes (Inde +5:30, Népal +5:45, Chatham +12:45). inser regroupe donc ces tranches **exactement** en heures ou en jours locaux, changements d'heure compris.
4. **Les événements écrits avant ce changement** sont relus de façon exacte, sans approximation silencieuse :
   - le moteur est retrouvé par `turn.started`, ou par `agent.started` pour un sous-agent, qui contient son propre `engine` ;
   - le total du coût est le `added.usd` journalisé, donc exact ;
   - sa répartition entre modèles d'un même événement est exacte quand l'événement n'a qu'un modèle. Avec plusieurs modèles, la tranche est marquée `costSplit: "proportional"`, et la page l'affiche « ≈ ».
5. **Les limites** ne demandent aucun appel nouveau : la page lit les emplacements `usage[key]` que remplissent déjà les compteurs.

### Architecture

```mermaid
flowchart LR
    page["UsagePage.tsx"] -->|"période, mesure"| store["store.ts loadUsageSummary"]
    page -->|"usage[key]"| meters["store.ts loadUsage (existant)"]
    store --> client["HarnessClient.usageSummary"]
    client -->|"harness_call"| rpc["rpc.rs harness_usage_summary"]
    client -.->|"mode mock"| mock["mock.ts"]
    rpc --> reads["reads.rs usage_summary"]
    reads --> agg["usage_summary.rs"]
    agg --> journal[("journal.sqlite3<br/>index (kind, ts_ms)")]
    budget["budget/mod.rs count<br/>+ engine, models[].usd"] -->|"budget.usage"| journal
    del["delete.rs delete_task"] -->|"usage.retained (même transaction)"| journal
    del --> agg
    page --> pure["usageSummary.ts regroupement local"]

    classDef new fill:#d4f8d4,stroke:#2e7d32
    class page,pure,agg,reads,rpc new
    classDef changed fill:#fff4cc,stroke:#b8860b
    class store,client,mock,journal,budget,del changed
```

### Composants

- **Écriture enrichie de `budget.usage`** (`budget/mod.rs` `count`, `spend.rs` `add`).
  - `Spend::add` renvoie déjà le coût de chaque usage, plancher compris. `Added` gagne `per_model: Vec<(Option<f64>, bool)>`.
  - `count` écrit `models[i].usd` (ou `null` sans prix) et `models[i].estimated`, plus `engine` dans la source :
    - pour le moteur du tour, son nom de `turn.started` ;
    - pour un sous-agent, `launch.engine`, transmis par `record_agent_usage` à `count_agents`.
  - Ces champs ne font que s'ajouter. `TokenUsage` n'a pas `deny_unknown_fields`, donc `Spend::journaled`, `activity/cost.rs` et Codescape lisent comme avant (un test le vérifie).
- **`usage_summary.rs`** (core, pur). Il transforme `&[Event]` en tranches. Pour chaque `budget.usage` (en ignorant `budget.pool_usage`, doublon des workers, et les `task_id` vides) :
  - **Moteur**, par ordre de préférence :
    1. `payload.engine` ;
    2. l'`agent.started` de même `(task_id, agentId)` pour une source `agent` ;
    3. le `turn.started` de même `(task_id, turn)` ;
    4. le type d'usage du moteur (`engine.<x>.usage`) du même tour.

    Le fournisseur s'obtient ensuite par `activity::owner(counted(...))`. Si aucune de ces sources n'existe, ce qui ne se produit pas pour un journal intact, le fournisseur vaut `null` et la page affiche « Fournisseur inconnu ».
  - **Coût**, dans l'ordre :
    1. `models[i].usd` → `costSplit: "exact"` ;
    2. sinon, si l'événement n'a qu'un modèle, `added.usd` → `exact` ;
    3. sinon, `added.usd` réparti au prorata de `prices::cost` de chaque modèle → `proportional`.

    `added.usd` `null` → les modèles sans prix (`prices::cost` → `None`) vont dans `unpricedTokens`, les autres gardent leur part de `knownUsd`.
  - **Tâches distinctes** par fournisseur : des `HashSet<task_id>`.
  - Il sert aussi à `delete.rs` pour fabriquer le rollup d'une tâche.
- **`usage.retained`**. C'est un événement au `task_id` vide, `turn` `null`, `ts_ms` = l'heure de la suppression. Son payload contient :
  - `{ deletedTask, buckets: [UsageBucket…], providers: [{provider, tasks: 1}] }` ;
  - des chiffres et des noms de modèles uniquement, jamais de consigne ni de chemin.

  À la lecture, tous les `usage.retained` sont lus, un par tâche supprimée, via l'index `(kind, ts_ms)` sans borne de temps, et leurs tranches sont filtrées par la plage. `harness_factory_reset` efface tout, ces événements compris : c'est voulu, et la doc le dit.
- **`Journal::delete_task_retaining`**. Dans une seule transaction :
  1. `INSERT` du `usage.retained` ;
  2. `DELETE` des `events_fts` ;
  3. `DELETE` des `events` de la tâche.

  `delete.rs` l'appelle à la place de `delete_task`. Le rollup est calculé sur les événements lus sous les verrous déjà pris. Une tâche sans aucun `budget.usage` n'écrit pas de rollup.
- **Index `events_by_kind_ts`**. Il est créé par `CREATE INDEX IF NOT EXISTS` à chaque ouverture en écriture.
  - On **ne change pas `SCHEMA_VERSION`** : un index en plus n'empêche pas une version plus ancienne de termorcharness d'ouvrir le journal. Un retour arrière reste possible, alors que `FutureSchema` le refuserait.
  - Sa création sur un journal existant est faite une seule fois.
- **`Journal::kinds_between`** : `kinds_since` borné en haut (`ts_ms < until`). **`task_kinds(task_ids, kinds)`** : `turn.started` et `agent.started` de quelques tâches, par l'index `events_by_task`, pour les tours et sous-agents commencés avant la plage.
- **`crates/inser-agents/src/usage_summary.rs`** (inser, pur, testé). Fonctions :
  - `periodRange(period, now)` → `{ sinceMs, untilMs }` :
    - 24 h : l'heure locale entamée et les 23 précédentes ;
    - N jours : minuit local d'il y a N − 1 jours, jusqu'à maintenant ;
  - `localSeries(buckets, resolution)` → série par jour ou par heure, jours et heures vides compris ;
  - `byProvider` et `byModel` → lignes triées selon la mesure ;
  - `byTime` → lignes avec activité, de la plus récente à la plus ancienne ;
  - `totals` → tokens par type, coût connu, tokens sans prix et présence de `proportional` ;
  - libellés : `formatUsd`, `formatTokens` (« 1,2 M »), `modelLabel` (`null` → « Modèle non précisé »).
- **Store**. Il ajoute :
  - `usageHistory: { period, summary, error, loading, unsupported, at }` ;
  - `loadUsageSummary(force?)` : `unknownMethod(e, "harness_usage_summary")` met `unsupported` ;
  - les préférences `{ period, metric, breakdown }`, gardées dans `localStorage` (`inser.agents.usagePage`) et revalidées à la lecture comme `defaults.ts`.
- **`crates/inser-agents-settings/src/pages/usage.rs`**. De haut en bas :
  - le titre ;
  - la ligne de provenance (AC-1.7), avec la date de la table de prix (`pricesAsOf`) ;
  - la barre d'outils : période, mesure (Coût / Tokens / Limites), Actualiser ;
  - pour Coût et Tokens :
    - le total, avec « + N tokens sans prix » s'il y a lieu ;
    - les fournisseurs, chacun avec sa barre de part ;
    - les barres dans le temps ;
    - les types de tokens ;
    - le tableau « Par modèle » / « Par jour » (« Par heure » pour 24 h). Le coût d'une ligne porte « ≈ » et une infobulle si une partie est `proportional`.
  - pour Limites : un bloc `UsageWindows` par compteur.
- **`crates/inser-agents-shell/src/usage_windows.rs`** : la liste des fenêtres d'un compte, extraite de `crates/inser-agents-shell/src/usage_meters.rs`, qui l'utilise désormais aussi. Le détail d'un compteur gagne « Voir l'usage » → `openSettings("usage")`, mesure Limites.
- **`crates/inser-agents/src/harness/drift_tests.rs`**. Si `../termorcharness/packages/harness-client/src/contract.ts` existe, il en extrait les champs de `UsageSummaryCall`, `UsageSummary` et `UsageBucket`, et les compare à la copie d'inser. Sans dépôt voisin, le test est sauté et le dit.

### Modèle de données

Pas de nouvelle table. Il y a un index en plus, des champs ajoutés à `budget.usage`, et un nouveau type d'événement, `usage.retained`.

```mermaid
erDiagram
    events ||--o{ budget_usage : "kind = budget.usage"
    events ||--o{ usage_retained : "kind = usage.retained"
    budget_usage {
        string engine "NOUVEAU"
        json models "TokenUsage + usd, estimated (NOUVEAU)"
        json added "tokens, usd, estimated"
        string source "engine | agent"
    }
    usage_retained {
        string deletedTask
        json buckets "UsageBucket[]"
        json providers "provider, tasks"
    }
    UsageSummary ||--o{ UsageBucket : "buckets"
    UsageBucket {
        i64 slotStartMs "tranche de 15 min UTC"
        string provider "null si inconnu"
        string model "null si non precise"
        u64 input
        u64 cacheRead
        u64 cacheWrite
        u64 cacheWriteLong
        u64 output
        f64 costUsd "null = sans prix"
        string costSplit "exact | proportional"
        u32 reports
    }
```

### API / interfaces

```rust
// termorcharness-rpc/src/usage.rs
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UsageSummaryCall { pub since_ms: i64, pub until_ms: i64 }
```

```ts
type UsageSummaryCall = { sinceMs: number; untilMs: number };
type UsageBucket = {
  /** Début de la tranche, multiple de 15 minutes UTC. */
  slotStartMs: number; provider: string | null; model: string | null;
  input: number; cacheRead: number; cacheWrite: number; cacheWriteLong: number; output: number;
  /** Coût équivalent API tel que le budget l'a compté ; null : sans prix. */
  costUsd: number | null;
  /** `proportional` : événement ancien à plusieurs modèles, total exact, répartition au prorata. */
  costSplit: "exact" | "proportional";
  reports: number;
};
type UsageSummary = {
  sinceMs: number; untilMs: number; readAtMs: number;
  pricesAsOf: string;
  buckets: UsageBucket[];
  /** Tâches distinctes ayant consommé sur la plage, par fournisseur (tâches supprimées comprises). */
  providers: { provider: string | null; tasks: number }[];
};
usageSummary(call: UsageSummaryCall): Promise<UsageSummary>;
```

Le harness refuse, avec un message en français :
- une plage où `untilMs <= sinceMs` ;
- des bornes qui ne sont pas des multiples de 15 minutes ;
- une plage de plus de 100 jours ;
- toute lecture quand il n'est pas prêt.

### Flux principal

```mermaid
sequenceDiagram
    actor U as Utilisateur
    participant P as UsagePage
    participant S as store
    participant H as termorcharnessd
    participant J as journal.sqlite3
    U->>P: Réglages → Usage (30 j, Coût)
    P->>S: loadUsageSummary()
    S->>S: periodRange("30d", now)
    S->>H: harness_usage_summary {sinceMs, untilMs}
    H->>J: kinds_between(since, until, [budget.usage, turn.started, agent.started, engine.*.usage])
    H->>J: kinds usage.retained (index kind, ts_ms)
    H->>J: task_kinds(tâches dont le tour a commencé avant)
    H->>H: tranches 15 min × fournisseur × modèle, coût exact ou proportional
    H-->>S: UsageSummary
    P->>P: localSeries / byProvider / byModel / totals
    P-->>U: totaux, barres, tableau
    alt harness ancien
        H-->>S: « méthode inconnue : harness_usage_summary »
        S-->>P: unsupported → message, Limites seules
    end
```

### Suppression d'une tâche

```mermaid
stateDiagram-v2
    [*] --> Active : task.created
    Active --> Deleting : harness_delete
    Deleting --> Retained : une transaction : INSERT usage.retained + DELETE events
    Deleting --> Active : échec, rien n'a changé
    Retained --> [*] : harness_factory_reset efface tout
```

## Alternatives écartées

| Option | Pourquoi écartée |
|--------|------------------|
| Étendre `harness_activity` | Contrat de Codescape ; décalage UTC fixe ; pas de dimension modèle. |
| Agréger dans inser depuis `harness_journal` | Ferait transiter tout le journal et dupliquerait prix et rattachement des tours. |
| Relire les fichiers des CLI comme t3code | Écarté par la spec. |
| Tranches d'une heure UTC | Fausses pour les fuseaux décalés d'une demi-heure ou de trois quarts d'heure : remplacées par des tranches de 15 minutes. |
| Fuseau IANA côté serveur (`chrono-tz`) | Dépendance inutile : les tranches de 15 minutes suffisent pour tous les fuseaux. |
| `SCHEMA_VERSION` 2 pour l'index | Empêcherait un termorcharness plus ancien d'ouvrir le journal (`FutureSchema`). `IF NOT EXISTS` sans changer la version est compatible dans les deux sens. |
| Recalculer le coût à la lecture | Diverge du budget (plancher) et des prix en vigueur au moment du tour : le coût est figé à l'écriture. |
| Garder les tâches supprimées dans le journal (suppression logique) | Garde aussi leur contenu, alors que l'utilisateur a demandé l'effacement. Le rollup ne garde que des chiffres. |

## Risques et corrections

| Risque (révision 1) | Correction (révision 2) | Preuve |
|---------------------|-------------------------|--------|
| Lecture lente sans index sur `ts_ms` | Index `(kind, ts_ms)` créé à l'ouverture, compatible avec les anciennes versions | Test de performance : 1 000 000 d'événements dont 50 000 `budget.usage`, 90 jours lus en moins de 200 ms (`#[ignore]`, lancé dans la tâche) ; `EXPLAIN QUERY PLAN` vérifié par un test |
| Fuseaux à une demi-heure faux | Tranches de 15 minutes, multiples de tous les décalages réels | Tests inser sous `TZ=Asia/Kolkata`, `Asia/Kathmandu`, `Europe/Paris` (passage à l'heure d'hiver), `Pacific/Chatham` |
| Coût de la page ≠ coût du budget | Coût par modèle journalisé à l'écriture par `Spend::add` ; anciens événements : total exact, répartition marquée « ≈ » | Test : somme des `costUsd` d'une tâche = `usd` final de son budget, plancher compris |
| Sous-agent rattaché au mauvais fournisseur | `engine` journalisé ; anciens événements : `agent.started.engine` | Test : tâche Claude qui délègue à Codex → tokens du sous-agent sous Codex |
| Tâches supprimées effacées de l'usage | `usage.retained` écrit dans la transaction de suppression | Tests : usage identique avant et après suppression ; suppression en échec → ni rollup ni effacement ; deux suppressions → un seul rollup |
| Harness ancien | Repli « méthode inconnue » (AC-4.3), comme `harness_stop` | Test du store et drapeau du mock |
| Contrat recopié qui dérive | `crates/inser-agents/src/harness/drift_tests.rs` contre le contrat généré | Le test échoue sur un champ ajouté ou renommé |
| Champs ajoutés à `budget.usage` qui cassent un lecteur | Ajouts seulement, aucun champ retiré ni renommé | Tests existants de `spend.rs`, `activity/cost.rs` et `Spend::journaled` sur un événement enrichi |

**Restent hors de portée, et la page le dit :**
- l'usage des CLI lancés hors termorcharness, par choix de la spec ;
- `harness_factory_reset`, qui efface tout, par choix de l'utilisateur ;
- le coût réellement facturé par un abonnement, que termorcharness ne connaît pas : la page affiche un équivalent API.

## Stratégie de test

- **termorcharness, `usage_summary.rs`** (événements construits à la main) :
  - tranches de 15 minutes ;
  - `budget.pool_usage` ignoré ;
  - sous-agent, avec `engine` ou par `agent.started` ;
  - tour commencé avant la plage ;
  - modèle `None` ;
  - modèle sans prix ;
  - `task_id` vide ignoré ;
  - coût `exact` et `proportional` ;
  - rollup `usage.retained` filtré par la plage ;
  - tâches distinctes.
- **termorcharness, budget** :
  - `models[i].usd` égale le coût de `Spend::add`, plancher compris ;
  - `engine` présent pour le moteur et pour un sous-agent ;
  - `Spend::journaled` et `activity/cost.rs` inchangés sur un événement enrichi.
- **termorcharness, journal** :
  - `kinds_between` respecte les deux bornes ;
  - `task_kinds` ;
  - l'index existe après ouverture, une seconde ouverture est sans effet, et le plan de requête utilise l'index ;
  - `delete_task_retaining` est atomique ;
  - test de performance `#[ignore]`.
- **termorcharness, suppression** (`tests/end_to_end`) : usage identique avant et après `harness_delete`.
- **termorcharness, RPC** :
  - le test d'appariement de `dispatch` ;
  - le test `typescript` (contrat régénéré) ;
  - les refus de plage.
- **inser** :
  - `usageSummary.test.ts`, avec les quatre fuseaux ci-dessus ;
  - `crates/inser-agents/src/store/tests/` : chargement ; anciens chiffres pendant l'actualisation ; erreur ; `unsupported` ; préférences ;
  - `pages.test.ts` ;
  - `crates/inser-agents/src/harness/mock/tests/` ;
  - `crates/inser-agents/src/harness/drift_tests.rs`.
- **QA manuelle** : `bun run tauri dev` en mode mock, puis sur un vrai termorcharness si un paquet récent est disponible. On parcourt tous les AC.

## Écarts d'implémentation (2026-11-30)

- **`usage.retained` par moteur.** Le rollup garde ses tranches par **moteur**, et non par fournisseur, et n'a pas de champ `providers`. Le core n'a pas le registre des fournisseurs, et `termorcharness task delete` (CLI) n'a pas de host. C'est le host qui fait la correspondance à la lecture. Une tâche supprimée compte parmi les tâches de chaque fournisseur qui a des tranches dans la période.
- **Anciens rapports à plusieurs modèles dont `added.usd` est `null`.** `knownUsd` n'est pas journalisé : les modèles qui ont un prix le prennent dans la table actuelle et sont marqués `proportional` (affichés « ≈ »).
- **Anciens rapports à plusieurs modèles dont un n'a plus de prix.** Si un des modèles n'a pas de prix dans la table actuelle (retiré ou inconnu), `added.usd` est réparti au prorata des **tokens** et non des prix. Il reste marqué `proportional`. Sinon ce modèle recevrait 0 $ d'un total qu'il a partagé.
- **Lecture en un seul instantané.** `harness_usage_summary` lit tout par `Journal::usage_read`, dans une seule transaction de lecture sur une connexion à part : les événements de la période, les `turn.started`/`agent.started` d'avant la plage pour les tâches non résolues, et les `usage.retained`. Une tâche supprimée pendant la lecture est donc comptée soit vivante, soit retenue, jamais les deux. Le décodage reste parallèle et hors du verrou. `kinds_between` et `task_kinds` restent disponibles.
- **Sous-agent ancien sans `engine`.** Son rapport ne prend le moteur du tour qu'après qu'on a cherché son `agent.started`, même antérieur à la plage. La tâche est marquée non résolue tant que cet `agent.started` manque.
- **Index `events_by_kind_ts` non bloquant.** Sa création à l'ouverture attend au plus 250 ms un autre écrivain. Un échec est journalisé sur stderr sans empêcher l'ouverture, et la création est retentée avant chaque lecture d'usage jusqu'à ce qu'elle réussisse. Toutes les requêtes marchent sans l'index, mais plus lentement.
- **Rollup lu dans la transaction de suppression.** `delete_task_retaining(task_id, rollup)` prend une fonction et non une valeur. Elle relit les événements de la tâche dans la transaction (`IMMEDIATE`) qui les supprime, puis les caviarde comme avant. Un `budget.usage` ajouté pendant le nettoyage est donc retenu.
- **Tranches mixtes.** Un même modèle peut avoir un prix dans un rapport et pas dans un autre de la même tranche. Le harness rend alors deux tranches (dont une à `costUsd` `null`), et inser les fusionne par fournisseur × modèle.
- **Performance.** Le test `#[ignore]` (1 000 000 d'événements, 90 jours, 45 000 événements lus) mesure de 133 à 164 ms en release, mais il est monté de 205 à 273 ms quand la machine était chargée à 88 % de CPU. Le décodage se fait en parallèle, hors du verrou. Le seuil de 200 ms n'est donc pas garanti sous forte charge.
- **Rendu non vérifié.** Hors de Tauri, l'app ne s'affiche pas (`getCurrentWindow`), et le contrôle du bureau est exclu. Le rendu de la page reste à vérifier dans `bun run tauri dev`.
- **Onglet d'un compte (2026-12-05).** « Coût et tokens » suit l'onglet comme « Activité » : seulement les tranches et les tâches du fournisseur du compte (`usage_summary::only_provider`), nommé « fournisseur X ». Une tranche à `provider: null` n'est rattachée que si son modèle figure dans le catalogue déjà lu (`harness_models`) des moteurs d'un seul fournisseur (`catalog_owners`, `attribute`), jamais d'après son nom ; sinon elle reste « Fournisseur inconnu », sous « Tous les comptes » seulement. Ses tâches restent comptées sous `null` : le nombre de tâches d'une ligne rattachée n'est pas connu.
- **`provider: null` des tours Codex (défaut du harness, constaté le 2026-12-05).** Le moteur Codex en mode termorcharness s'appelle `termorcharness` (`termorcharness-engine-codex/src/config.rs`, `Mode::name`), et non `termorcharness-codex` comme le supposent les tests du harness. `activity::owner` cherche l'id du registre (`codex`) dans ce nom et ne le trouve pas : les tranches de ces tours (et le `usage.retained` d'une tâche Codex supprimée, journalisé avec `engine: "termorcharness"`) arrivent sans fournisseur. À corriger dans termorcharness ; inser n'invente rien.
- **Premier affichage.** Tant que la première lecture n'a rien rendu et que le harness offre `harness_usage_summary`, les sections des chiffres s'affichent en squelettes (`inser_ui::primitives::skeleton`) ; les barres « Dans le temps » ont une info-bulle en carte (fournisseurs du point, total, part de la période).
- **Historiques locaux rapides (2026-12-05).** Mesuré sur une machine réelle (1 583 JSONL, 5,2 Go) : lire les octets prend 0,37 s, et le reste est le décodage JSON sur un seul fil. En build de développement, `inser-core` (membre du workspace) est en `opt-level` 0, d'où 16 s à la première lecture (3 s en release), refaites à chaque lancement faute de cache sur disque. Désormais, seuls les fichiers nouveaux ou changés (taille ou date) sont relus, sur tous les cœurs, et le cache par fichier est gardé dans `<local_data_dir>/local-activity-cache.json` (versionné, écrit d'un coup par renommage ; absent, illisible ou d'une autre version : tout est relu). Mesures en développement : 16,0 s → 1,4 s à la première lecture, 0,3 s aux lancements suivants. Les historiques locaux n'ont toujours pas de coût : la table de prix n'existe que compilée dans termorcharness (`budget/prices.rs`), sans méthode qui l'expose.


## Équivalent API et profils locaux (2026-12-21)

Cette évolution remplace les limitations ci-dessus sur les historiques locaux. La source des tarifs Codex est `kernel/core/src/harness/budget/openai-prices.json` dans Orcharness. Inser embarque le même fichier sous `crates/inser-core/src/openai-prices.json`. Les deux fichiers doivent rester identiques lors d’une mise à jour des tarifs.

- **Kernel.** Les montants existants viennent de `harness_activity` et de `harness_usage_summary`. Le champ facultatif `costEstimated` distingue les estimations des montants déjà enregistrés. La couverture d’un montant partiel par fournisseur reste inconnue quand le journal ne donne pas les tokens tarifés. Une date de prix absente ne reprend jamais la date locale par défaut.
- **Bash.** La lecture interne `bash_activity` part du profil de lancement d’Inser et vérifie son marqueur dédié. Les fichiers numériques d’un tour fournissent les requêtes. La dernière observation d’un même message remplace les précédentes. Les totaux du tour servent de secours sans prix si les requêtes manquent. Les relevés de contexte et les totaux de session ne sont jamais additionnés aux requêtes. Les dates absentes restent hors période. Le niveau du dernier tour ne s’étend pas aux précédents. Les anciens journaux qui ne distinguaient pas les écritures de cache ne permettent pas de les reconstituer.
- **CLI autonomes.** Seulement après activation, `local_activity` exclut les identifiants du journal SQLite Kernel et du profil Bash, ainsi que les tours copiés dans les bifurcations locales. La lecture saute les événements sans date valide, y compris au changement de jour. Les compteurs cumulés continuent à avancer en dehors de la période. Parmi les copies d’un même cumul, la lecture conserve l’intervalle le plus large et ne chiffre que les ventilations cohérentes avec cet intervalle.
- **Codex.** `turn_context` rattache le modèle au tour. Chaque nouveau relevé combine le delta du cumul et le dernier détail cohérent. Le calcul déduit de l’entrée les tokens lus et écrits en cache. La sortie inclut déjà le raisonnement. Le palier long s’applique quand le prompt complet dépasse strictement le seuil. Une écriture sans durée utilise le tarif long du Kernel, et reste sans prix si ce tarif est absent. Sans niveau annoncé, le tarif Standard est une référence affichée. Un niveau non pris en charge ou des catégories incohérentes ne produisent aucun montant.
- **Présentation.** Les vues utilisent les mêmes tranches UTC de 15 minutes. Le détail retient celles de la période reçue du Kernel, borne supérieure exclue. Les comptes distincts d’un fournisseur sont réunis. Le compteur annuel de tâches n’est pas repris comme nombre de tâches d’une période plus courte. Le coût affiché exclut les tokens sans tarif et ne mesure aucune dépense d’abonnement.
- **Cache.** La version 3 reconstruit les versions 1 et 2. Un changement de la grille tarifaire invalide également le cache. Elle conserve les compteurs, les heures, les modèles de la table et les empreintes des identifiants et chemins. Les prix sont recalculés après lecture. La sauvegarde utilise un fichier temporaire privé et un renommage atomique.

Les tests de `local_activity/usage_tests.rs` reconstruisent des profils jetables et des relevés synthétiques. Aucun compte réel n’est requis.
