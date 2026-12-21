# Design technique - Mode Agents réel (worktrees, agents Claude / Codex / ACP)

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Slug :** agents-reels
- **Date :** 2026-11-29 (révision 2, après la revue Codex et les prototypes Windows v2)
- **Statut :** En pause (2026-11-29), était Brouillon (révision 2)
- **Spec :** [spec.md](spec.md) (une proposition de révision de l'AC-5.4 y est ajoutée, marquée « à valider »)

> **Statut : en pause (2026-11-29)**
>
> Stratégie changée par l'utilisateur : inser ne pilotera pas directement Claude Code, Codex et les agents ACP. Il devient la **façade desktop de termorcharness**, le harness Rust qui tient déjà le contrat RPC `harness_*`, le noyau `run_code`, les checkpoints et les worktrees.
> termorcharness ne tourne pas encore sous Windows ; en attendant, le mode Agents est branché sur un **mock qui parle exactement le contrat termorcharness**.
> Suite : [agents-harness-mock](../agents-harness-mock/design.md). Ce document reste la référence pour les essais Windows, la matrice de capacités et la réponse à la revue Codex.

## Vue d'ensemble

Cinq idées portent tout le design :

1. **Un hôte d'agents en Rust, un contrat au vocabulaire ACP.** Le module `src-tauri/src/agents/` tient les sessions, persiste leur transcript dans le store SQLite et publie vers le frontend. Le contrat reste celui d'inser (calqué sur termorcharness), mais ses mots sont ceux de l'**Agent Client Protocol** (agentclientprotocol.com, protocole v1) : fragments de message et de réflexion, `tool_call` / `tool_call_update` avec statut et contenu, `plan`, permission = liste d'options `{ optionId, kind: allow_once | allow_always | reject_once | reject_always }`, `cancel`, `load` / `resume`. Le frontend ne parle jamais aux CLI.
2. **Approche hybride : trois moteurs derrière un trait.** Claude Code (stream-json + control requests) et Codex (`codex app-server`) restent pilotés **nativement**, parce que leurs protocoles donnent plus que leurs adaptateurs ACP (sandbox Codex, `structuredPatch`, questions Claude). Un troisième moteur **`AcpEngine` générique** fait tourner en Chat tout agent ACP déclaré dans les réglages (programme + arguments).
3. **Chaque session est un acteur sérialisé.** Une file de commandes par session, une **génération** par processus, un `turnId` par tour, un `requestId` par demande. Chaque événement publié porte un `seq` par session (entrées, statut, cartes), ce qui donne un **snapshot cohérent avec curseur** et un réabonnement sans trou.
4. **Le worktree est l'unité, et ses opérations sont sûres.** OID résolu avant création, verrou par dépôt, journal d'étapes rejoué après un crash, revalidation avant suppression. Tous les processus d'un worktree vivent dans des **Job Objects Windows affectés avant exécution**, et sont arrêtés dans l'ordre avant toute suppression.
5. **L'UI existante est conservée, ses données changent.** Les mocks de `crates/inser-agents/src/store/` disparaissent. Le Board passe d'une carte par session à une carte par worktree. Le split réutilise `crates/inser-editor/src/layout/tree.rs` + `hit.ts`, le Markdown réutilise le rendu sûr de `crates/inser-editor/src/views/preview_view.rs`.

## Périmètre

- **Ajout par rapport à la spec : moteur ACP générique.** Tout agent ACP déclaré dans les réglages (profil « Agent ACP » : programme, arguments) peut ouvrir une session **Chat**. Aucun AC n'est modifié : AC-3.1, 3.5 et 5.x s'appliquent à ces profils « dans la mesure des capacités annoncées par l'agent » (voir la matrice). **À signaler :** la ligne « Agents autres que Claude Code et Codex en Chat » de la section *Hors périmètre* de la spec est rendue caduque par cette décision. Elle reste à retirer de la spec lors de la validation.
- **Révision proposée de l'AC-5.4** (dans la spec, marquée « à valider ») : Codex n'a de question bloquante qu'en mode Plan, et jamais de demande de validation de plan (annexes A.11 et A.13).
- Inchangé : machine locale uniquement, Windows d'abord (macOS / Linux par la même API, non testés).

## Analyse d'impact

| Zone | Fichiers / modules | Changement |
|------|--------------------|------------|
| Hôte d'agents (nouveau) | `src-tauri/src/agents/{mod,host,actor,contract,engine,jsonl,jsonrpc,always}.rs` | acteurs de session, `seq`, persistance, `agents_attach`, mémoire « Toujours » par empreinte, notifications |
| Moteur Claude (nouveau) | `agents/claude.rs` | stream-json ↔ contrat ; `--session-id` / `--resume` ; `can_use_tool` ; `interrupt` ; `set_permission_mode` / `set_model` |
| Moteur Codex (nouveau) | `agents/codex.rs` | superviseur du `codex app-server` partagé ; `thread/*`, `turn/*` ; approbations, `requestUserInput`, mode de collaboration |
| Moteur ACP (nouveau) | `agents/acp.rs` | client ACP v1 sur `jsonrpc.rs` ; types de `agent-client-protocol-schema` |
| Processus Windows (nouveau) | `src-tauri/src/backend/job.rs`, `backend/conpty_job.rs` | Job Objects `KILL_ON_JOB_CLOSE` affectés avant exécution ; création ConPTY avec `PROC_THREAD_ATTRIBUTE_JOB_LIST` |
| Processus | `backend/local_process.rs`, `backend/local_pty.rs`, `backend/mod.rs` | `ProcessRequest.job` / `PtyOptions.job` optionnels ; création suspendue + reprise |
| Worktrees (nouveau) | `agents/worktrees.rs`, `names.rs`, `ops.rs` | création / suppression journalisées, verrou par dépôt, identité git, validation des chemins |
| Diff, commit, push, PR (nouveau) | `agents/changes.rs`, `agents/gh.rs` | diff contre `base_oid`, lecture des deux côtés, commit et push explicites, PR liée à une identité stable |
| Commandes Tauri | `crates/inser-core/src/lib.rs` | `agents_*`, plugin de notification, `AgentHost` dans `setup` |
| État de l'app | `crates/inser-core/src/commands.rs` (`AppState`, `shutdown`, `reset_machines`) | `agents: AgentHost` hors registre des machines ; `shutdown` arrête les agents **avant** de fermer le store |
| Persistance | `store/schema.rs` (v1 → v2), `store/agents.rs` (nouveau), `store/mod.rs` | DDL v2, sauvegarde `VACUUM INTO` avant migration, mode dégradé si la v2 échoue |
| Sécurité | `src-tauri/tauri.conf.json` | CSP explicite (aujourd'hui `csp: null`) |
| Dépendances Rust | `crates/inser-core/Cargo.toml` | `tauri-plugin-notification = "2"`, `uuid` (v4), `windows-sys = "0.61"` (`cfg(windows)`, déjà présent en transitif), `agent-client-protocol-schema = "=1.22.0"` (`default-features = false`) |
| Permissions Tauri | `src-tauri/capabilities/default.json` | `notification:default` |
| IPC (nouveau) | `crates/inser-core/src/harness/mod.rs` | types du contrat, commandes `agents_*` ; `terminal_spawn` **n'est pas modifié** |
| Store agents | `crates/inser-agents/src/store/` (réécrit), `model.ts`, `derive.ts`, `transcript.ts`, `panes.ts` | état réel, curseurs, réducteur ACP, table de décision du Board, split plafonné à 4 |
| UI agents | `crates/inser-agents-shell/src/sidebar.rs`, `crates/inser-agents-shell/src/board.rs` (une carte par worktree), `crates/inser-agents-shell/src/session_panes.rs`, `crates/inser-agents-shell/src/context_panel.rs`, `status.tsx`, `crates/inser-agents-shell/src/view.rs` ; nouveaux `ChatView.tsx`, `crates/inser-agents-ui/src/thread/composer.rs`, `cards/{ApprovalCard,QuestionCard,PlanCard}.tsx`, `DiffTab.tsx`, `CreateWorktree.tsx`, `RemoveWorktree.tsx`, `TrustDialog.tsx`, `drag.ts`, `terminals.ts` | données réelles, cartes typées |
| Rendu Markdown | `crates/inser-editor/src/views/preview_view.rs`, `crates/inser-editor/src/views/preview_view.rs`, `links.ts` | réutilisés tels quels pour le texte d'agent (aucun HTML injecté, liens classés) |
| Diff (front) | `crates/inser-editor/src/views/diff_view.rs` → extraction de `crates/inser-editor/src/views/diff_view.rs` | rendu CodeMirror merge pur `{ original, modified, language }`, réutilisé par l'éditeur et `DiffTab` |
| Terminal (front) | `crates/inser-terminal/src/view.rs` → extraction de `crates/inser-terminal/src/emulator.rs` | création xterm réutilisable par le mode Agents |
| Réglages | `crates/inser-agents-settings/src/pages/` (nouveau), `crates/inser-workbench/src/settings/page.rs` | profils d'agent lus et écrits **via Rust** (`agents_profiles_*`), pas en localStorage |
| Barre de titre | `crates/inser-app/src/shell/title_bar.rs` | cloche = sessions `awaiting_*` ; « + Tâche » ouvre la création de worktree |

## Architecture

```mermaid
flowchart LR
    subgraph Front["Frontend (React / zustand)"]
        ui["features/agents<br/>Sidebar · Board · Panes · cartes"]
        astore["features/agents/store.ts<br/>curseurs + transcript.ts + derive.ts"]
        ipc["ipc/agents.ts"]
    end
    subgraph Rust["Backend Rust (Tauri)"]
        host["agents/host.rs + actor.rs<br/>AgentHost, un acteur par session"]
        claude["agents/claude.rs<br/>ClaudeEngine"]
        codex["agents/codex.rs<br/>CodexEngine (superviseur)"]
        acp["agents/acp.rs<br/>AcpEngine"]
        wt["agents/worktrees.rs · ops.rs<br/>changes.rs · gh.rs"]
        jobs["backend/job.rs · conpty_job.rs<br/>Job Objects"]
        store["store/ (rusqlite)<br/>schéma v2"]
    end
    cli1(["claude.exe"])
    cli2(["codex.exe app-server"])
    cli3(["agent ACP"])

    ui <--> astore
    astore -- "invoke + Channel" --> ipc
    ipc --> host
    ipc --> wt
    host --> claude
    host --> codex
    host --> acp
    host --> store
    claude --> jobs
    codex --> jobs
    acp --> jobs
    jobs --> cli1
    jobs --> cli2
    jobs --> cli3

    classDef new fill:#d4f8d4,stroke:#2e7d32
    classDef changed fill:#fff4c2,stroke:#b8860b
    class ipc,host,claude,codex,acp,wt,jobs new
    class ui,astore,store changed
```

`wt` passe par `Backend::exec` (git, gh) ; les PTY des onglets Terminal passent par `jobs` (ConPTY rattaché).

## Composants

### Rust - `src-tauri/src/agents/`

- **`contract.rs`** : types du contrat (section suivante), sérialisés en camelCase et repris à l'identique dans `crates/inser-core/src/harness/mod.rs`.
- **`engine.rs`** : trait `AgentEngine` / `EngineSession`, événements `EngineEvent` étiquetés par génération. Point d'extension pour termorcharness.
- **`jsonl.rs`** : découpe en lignes avec **budget de trame** (8 Mio). Au-delà, les octets sont jetés jusqu'au prochain `\n`, une `Notice` « trame trop grande ignorée » est émise, la session continue. Une ligne qui n'est pas du JSON valide est journalisée (tronquée à 512 octets, expurgée) et ignorée, sans altérer les lignes suivantes. Le décodage UTF-8 se fait **après** découpe, sur la ligne complète.
- **`jsonrpc.rs`** : client JSON-RPC 2.0 sur lignes, partagé par Codex et ACP. Allocation des ids, table des requêtes en vol (`oneshot`), routage des requêtes serveur → client. Il distingue requête et réponse par la **présence de `method`**, jamais par la valeur de `id`, puisque Codex numérote ses requêtes à partir de 0. Une requête serveur inconnue reçoit aussitôt `{"error":{"code":-32601}}`, avec une `Notice` journalisée une fois par méthode. Une notification inconnue est ignorée.
- **`host.rs` - `AgentHost`** (dans `AppState.agents`, **hors** du registre des machines, puisque `reset_machines` supprime `LOCAL`, `commands.rs` L360-375) : registre des acteurs, abonnement unique (`agents_attach`), verrous par dépôt, `JobRegistry`, mémoire « Toujours », notifications, budgets globaux.
- **`actor.rs`** : un acteur par session (voir « Contrat d'état et de concurrence »).
- **`always.rs`** : empreintes « Toujours pour cette session » (voir « Permissions »).
- **`claude.rs`**, **`codex.rs`**, **`acp.rs`** : moteurs, détaillés plus bas.
- **`worktrees.rs`**, **`ops.rs`**, **`names.rs`** : voir « Worktrees ».
- **`changes.rs`**, **`gh.rs`** : voir « Diff, commit et push » et « PR et Board ».
- **`profiles.rs`** : profils d'agent résolus côté Rust (voir « Sécurité »).
- **`mod.rs`** : commandes Tauri `agents_*`, toujours sur la machine `local`.

### Frontend - `crates/inser-agents*/`

- **`store.ts`** (réécrit) : `repos`, `worktrees`, `sessions` (avec `cursor` = dernier `seq` appliqué), `transcripts`, `openCards`, `prs`, `profiles`. Côté vue : `layout: LayoutNode`, `groups`, `activeGroup`, `expanded`, `navOpen`, `contextTab`. `init()` appelle `agents_attach(channel)` (voir « Snapshot et abonnement »).
- **`transcript.ts`** (pur, testé) : réducteur `(Transcript, SessionEvent | Chunk) → Transcript`. Ordre par `seq`, rejet de `seq ≤ cursor`, détection de trou, fusion `tool_call` / `tool_call_update` par `toolCallId`, remplacement des fragments par l'entrée finale de même `itemKey`.
- **`derive.ts`** (pur, testé) : table de décision exclusive du Board (voir « PR et Board »), compteur de la cloche.
- **`ChatView.tsx`** : transcript virtualisé (`@tanstack/react-virtual`). Le texte d'agent est rendu par `features/preview/parse.ts` + `crates/inser-editor/src/views/preview_view.rs` : aucun HTML n'est interprété (`crates/inser-editor/src/views/preview_view.rs` L1-2, L169-170), et les liens passent par `classifyLink` (`links.ts`).
- **`crates/inser-agents-ui/src/thread/composer.rs`** : saisie, Stop / Échap, sélecteurs de profil (verrouillé après lancement), modèle, mode. Les modes proposés viennent de la matrice de capacités du moteur.
- **`cards/ApprovalCard.tsx`**, **`QuestionCard.tsx`**, **`PlanCard.tsx`** : cartes typées (voir « Cartes typées »).
- **`DiffTab.tsx`** : arbre des fichiers, `MergeDiff`, commit, push, PR.
- **`CreateWorktree.tsx`**, **`RemoveWorktree.tsx`** (confirmation à jeton), **`TrustDialog.tsx`** (confiance du dépôt ou du profil).
- **`panes.ts`**, **`drag.ts`** : split plafonné à 4 volets.
- **`terminals.ts`** : registre xterm des onglets Terminal / Shell, sur `features/terminal/xterm.ts`.

## Contrat d'agent (vocabulaire ACP)

Le contrat reprend les **noms et la sémantique d'ACP v1** (crate `agent-client-protocol-schema` 1.22.0, `src/v1/client.rs` et `tool_call.rs`) là où le sens est le même. Ce qui reste propre à inser : `seq`, `itemKey`, `turnEnd`, les états de session, les cartes `question` et `plan`, et le résumé `+/−`.

### Rust (`agents/contract.rs`)

```rust
pub type SessionId = i64;  pub type WorktreeId = i64;  pub type Seq = i64;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)] #[serde(rename_all = "snake_case")]
pub enum EngineKind { Claude, Codex, Acp, Shell }           // Shell : onglet terminal sans agent

#[derive(Serialize, Deserialize, Clone, Copy)] #[serde(rename_all = "snake_case")]
pub enum SessionMode { Chat, Terminal }

/// AC-5.1 ; correspondance par moteur : « Matrice de capacités ».
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)] #[serde(rename_all = "snake_case")]
pub enum Permission { Plan, Ask, AutoEdits, FullAccess }

/// Voir « Contrat d'état et de concurrence ».
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)] #[serde(rename_all = "snake_case")]
pub enum SessionState { Closed, Starting, Ready, Running, AwaitingApproval, AwaitingInput, Interrupting, Error }

#[derive(Serialize, Clone)] #[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub id: SessionId, pub worktree_id: WorktreeId, pub profile_id: String, pub engine: EngineKind,
    pub mode: SessionMode, pub title: String, pub model: Option<String>, pub permission: Permission,
    pub state: SessionState, pub generation: u32, pub turn: u32,
    pub error: Option<String>, pub activity: Option<String>, pub last_activity_ms: i64,
    pub engine_session_id: Option<String>,
    pub unseen_turn_end: bool,            // tour terminé pas encore regardé (Board, AC-4.3 / 6.1)
    pub seq: Seq,                         // dernier seq publié pour cette session
}

#[derive(Serialize, Deserialize, Clone, Copy)] #[serde(rename_all = "snake_case")]
pub enum Role { User, Agent, System }

/// ACP ToolKind.
#[derive(Serialize, Deserialize, Clone, Copy)] #[serde(rename_all = "snake_case")]
pub enum ToolKind { Read, Edit, Delete, Move, Search, Execute, Think, Fetch, SwitchMode, Other }

/// ACP ToolCallStatus (pending | in_progress | completed | failed).
#[derive(Serialize, Deserialize, Clone, Copy)] #[serde(rename_all = "snake_case")]
pub enum ToolCallStatus { Pending, InProgress, Completed, Failed }

/// ACP ToolCallContent.
#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum ToolCallContent {
    Content { text: String, truncated: bool },
    Diff { path: String, old_text: Option<String>, new_text: String },
    Terminal { output: String, exit_code: Option<i32>, truncated: bool },
}

#[derive(Serialize, Deserialize, Clone)] #[serde(rename_all = "camelCase")]
pub struct ToolCallFields {             // champs optionnels communs à tool_call / tool_call_update
    pub title: Option<String>, pub kind: Option<ToolKind>, pub status: Option<ToolCallStatus>,
    pub locations: Option<Vec<String>>, pub content: Option<Vec<ToolCallContent>>,
    pub raw_input: Option<Value>, pub raw_output: Option<Value>,
    pub summary: Option<ToolSummary>,   // ajout inser : cible, +/−
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Block {
    UserMessage { text: String },
    AgentMessage { text: String },                          // ACP agent_message_chunk, consolidé
    AgentThought { text: String },                          // ACP agent_thought_chunk, consolidé
    ToolCall { tool_call_id: String, fields: ToolCallFields },
    ToolCallUpdate { tool_call_id: String, fields: ToolCallFields },
    Plan { entries: Vec<PlanEntry> },                       // ACP plan (affichage)
    CardOpened { card: Card },                              // trace de la carte dans l'historique
    CardResolved { card_id: String, outcome: CardOutcome },
    Notice { kind: NoticeKind, text: String },
    TurnEnd { turn_id: String, stop_reason: StopReason, duration_ms: u64, model: Option<String> },
}

/// ACP StopReason + `failed` (ajout inser : erreur ou mort du CLI pendant le tour).
#[derive(Serialize, Deserialize, Clone, Copy)] #[serde(rename_all = "snake_case")]
pub enum StopReason { EndTurn, Cancelled, Refusal, MaxTokens, MaxTurnRequests, Failed }

#[derive(Serialize, Deserialize, Clone)] #[serde(rename_all = "camelCase")]
pub struct Entry { pub seq: Seq, pub ts_ms: i64, pub turn: u32, pub generation: u32,
                   pub role: Role, pub item_key: Option<String>, pub content: Vec<Block> }

/// Mises à jour publiées ; toutes portent `seq`, sauf `Chunk`.
#[derive(Serialize, Clone)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum AgentUpdate {
    Event { session_id: SessionId, seq: Seq, event: SessionEvent },
    Chunk { session_id: SessionId, after_seq: Seq, generation: u32, item_key: String,
            kind: ChunkKind, text: String },                 // éphémère, jamais persisté
    Host { change: HostChange },                            // dépôts / worktrees / profils modifiés
    Resync { session_id: SessionId },                       // file saturée : recharger après le curseur
}

#[derive(Serialize, Clone)] #[serde(tag = "kind", rename_all = "camelCase")]
pub enum SessionEvent { Entry(Entry), Status(SessionView), CardOpened(Card), CardClosed { card_id: String, outcome: CardOutcome } }

#[derive(Serialize, Clone, Copy)] #[serde(rename_all = "snake_case")]
pub enum ChunkKind { Message, Thought, ToolOutput, ToolInput }
```

### Cartes typées

```rust
#[derive(Serialize, Deserialize, Clone)] #[serde(rename_all = "camelCase")]
pub struct Card {
    pub id: String,                   // uuid v4, unique en base
    pub session_id: SessionId, pub generation: u32, pub turn: u32,
    pub engine_request_id: String,    // id natif sérialisé (Claude request_id, id JSON-RPC Codex / ACP)
    pub opened_seq: Seq,
    pub body: CardBody,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum CardBody {
    /// ACP session/request_permission : l'action et ses options.
    Approval { tool_call: ToolCallFields, tool_call_id: String, title: String,
               options: Vec<PermissionOption>, fingerprint: Option<String> },
    /// Questionnaire : réponses indexées par identifiant de question.
    Question { questions: Vec<Question> },
    /// Plan à valider (Claude ExitPlanMode) ou plan de fin de tour (Codex en Plan).
    Plan { text: String, entries: Vec<PlanEntry>, options: Vec<PermissionOption>, blocking: bool },
}

/// ACP PermissionOption.
#[derive(Serialize, Deserialize, Clone)] #[serde(rename_all = "camelCase")]
pub struct PermissionOption { pub option_id: String, pub name: String, pub kind: PermissionOptionKind }
#[derive(Serialize, Deserialize, Clone, Copy)] #[serde(rename_all = "snake_case")]
pub enum PermissionOptionKind { AllowOnce, AllowAlways, RejectOnce, RejectAlways }

#[derive(Serialize, Deserialize, Clone)] #[serde(rename_all = "camelCase")]
pub struct Question { pub id: String, pub header: String, pub question: String,
                      pub options: Vec<QuestionOption>, pub multi_select: bool,
                      pub allow_other: bool, pub secret: bool }

/// Réponse de l'utilisateur (agents_answer). `cancelTurn` est une action à part (ACP session/cancel).
#[derive(Deserialize)] #[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CardResponse {
    Option { option_id: String, message: Option<String> },        // approval, plan (message = retour au modèle)
    Answers { answers: BTreeMap<String, Vec<String>> },           // question
    CancelTurn,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "type", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum CardOutcome {
    Selected { option_id: String, kind: PermissionOptionKind },
    Answered { answers: BTreeMap<String, Vec<String>> },
    AutoAllowed { fingerprint: String },   // « Toujours » de l'hôte : la carte n'a pas été montrée
    Cancelled,                             // tour annulé
    Expired,                               // processus mort ou génération dépassée
}
```

Les options d'une carte `approval` sont **construites par le moteur** :

| Option inser (libellé) | `kind` | Claude | Codex | ACP |
|---|---|---|---|---|
| Autoriser une fois (principal) | `allow_once` | `allow` + `updatedInput` | `accept` | `optionId` de l'agent |
| Toujours pour *portée* dans cette session | `allow_always` | mémoire de l'hôte, puis `allow` | mémoire de l'hôte, puis `accept` | `optionId` de l'agent (portée définie et nommée par l'agent) |
| Refuser | `reject_once` | `deny`, `interrupt:false` | `decline` | `optionId` de l'agent |
| *Annuler le tour* (bouton d'action, pas une option) | - | `deny`, `interrupt:true` | `cancel` | `outcome: cancelled` + `session/cancel` |

`reject_always` n'est proposé que si un agent ACP le fournit. La carte `question` attend `CardResponse::Answers`. La carte `plan` bloquante (Claude) a deux options : `approve` (`allow_once`) et `keep_planning` (`reject_once`, avec retour au modèle facultatif).

### Commandes Tauri

| Commande | Entrée → sortie | AC |
|----------|-----------------|----|
| `agents_attach` | `channel: Channel<AgentUpdate>` → `Snapshot { epoch, repos, worktrees, profiles, sessions: SessionView[], openCards: Card[] }` | 1.2, 4.1, 8.1 |
| `agents_transcript` | `session, beforeSeq?, limit (≤ 500)` → `{ entries, hasMore }` | 8.1 |
| `agents_resync` | `session, afterSeq` → `{ entries, status, openCards, seq }` | 4.1 |
| `agents_detect` | `profileId?` → `[{ profileId, path, version, inTestedRange, loggedIn, loginCommand }]` + `gh` | 3.4, 3.5, 7.4 |
| `agents_profiles_list` / `_save` / `_delete` | profil → profil validé \| erreur `argNotAllowed` | 3.5 |
| `agents_trust` | `{ repo } \| { profile }, hash` → `()` | 3.1 |
| `agents_repo_add` / `_remove` / `_forget` / `_move` | `path` / `id` / `id` / `id, index` | 1.1–1.4 |
| `agents_refs` | `repo` → `{ default, branches[] }` | 2.1 |
| `agents_worktree_check` | `repo, name, branch?` → `{ name, branch, conflict, suggestion }` | 2.3 |
| `agents_worktree_create` | `{ repo, name?, branch?, baseRef? }` → `WorktreeView` | 2.1, 2.4 |
| `agents_worktree_inspect` | `id` → `{ dirty, unpushed, branchOid, sessionsLive, confirmToken }` | 7.6 |
| `agents_worktree_remove` | `id, deleteBranch, confirmToken` | 7.6 |
| `agents_session_create` | `{ worktree, profileId, mode, model?, permission }` → `SessionView` | 2.2, 2.5, 3.1–3.3 |
| `agents_send` | `session, text, model?, permission?, clientMessageId` → `{ turn }` \| `busy` \| `mainBusy` \| `untrusted` | 3.1, 4.2, 5.1, 8.2 |
| `agents_answer` | `cardId, response` → `{ outcome, alreadyResolved }` | 5.3, 5.4 |
| `agents_cancel` | `session` → `()` (Stop / Échap / Annuler le tour) | 4.4, 5.3 |
| `agents_seen` | `session, seq` → `()` | 6.1 |
| `agents_session_close` / `_delete` | `session` | 7.6 |
| `agents_terminal_open` / `_close` | `session` (profil résolu côté Rust) → `ptyId` \| carte d'indisponibilité | 2.2, 3.2, 3.4 |
| `agents_changes` | `worktree` → `{ baseOid, mode: "base" \| "mergeBase", files: [{ path, oldPath?, status, added, removed, binary }] }` | 7.1 |
| `agents_diff_file` | `worktree, path, oldPath?` → `{ base: Side, current: Side }` | 7.1 |
| `agents_commit` / `agents_push` | `worktree, message` / `worktree` | 7.2 |
| `agents_pr_status` | `worktree[]` → `PrInfo[]` (avec jeton de fraîcheur) | 6.3, 6.4 |
| `agents_pr_create` / `agents_pr_bind` | `worktree, base, title, body` / `worktree, number` | 7.3 |
| `agents_pr_merge_prepare` / `agents_pr_merge` | `worktree` → `{ headOid, checks, method }` / `worktree, headOid, method` | 7.5 |

`Side = { kind: "text", text } | { kind: "absent" } | { kind: "binary" } | { kind: "tooLarge", size } | { kind: "error", message }`.

## Matrice de capacités moteur × mode × action

Versions testées : **Claude Code 2.1.330**, **codex-cli 0.172.0**, Windows 11 (build 26300). Légende : **auto** = exécuté sans carte ; **carte** = carte `approval` ; **bloqué** = refusé à l'exécution ; ✔ = vérifié par un essai (annexe) ; *doc* = documenté par l'éditeur, non rejoué ; *?* = dépend de l'agent.

| Moteur | Mode inser | Réglage natif | Lire | Éditer | Commande | Question | Plan |
|---|---|---|---|---|---|---|---|
| Claude | Plan | `--permission-mode plan` | auto ✔ | bloqué par la politique du CLI (seul le fichier de plan est écrit, sous `~/.claude/plans`) ✔ | lecture seule auto, sinon bloqué (*doc*) | carte `question` | carte `plan` bloquante (`ExitPlanMode`) ✔ |
| Claude | Demander | `manual` | auto ✔ (`git status` sans carte) | carte ✔ | carte ✔ (`mkdir`), lecture seule reconnue auto ✔ | carte `question` ✔ | - |
| Claude | Éditions auto | `acceptEdits` | auto | auto ✔ | carte (*doc*) | carte `question` | - |
| Claude | Accès complet | `bypassPermissions` | auto | auto | auto | carte `question` ✔ | - |
| Codex | Plan | `collaborationMode: plan` + `sandbox: read-only` + `approvalPolicy: never` (`experimentalApi`) | auto, en sandbox ✔ | **bloqué par le sandbox OS** ✔ (`UnauthorizedAccessException`, fichier intact) | exécutée en sandbox lecture seule ✔ | carte `question` (`item/tool/requestUserInput`) ✔ | fin de tour sur le plan → carte `plan` non bloquante ✔ |
| Codex | Demander | `untrusted` + `workspace-write` | **carte** ✔ (même `Get-Content`) | carte (`item/fileChange/requestApproval`) ✔ | carte ✔ | indisponible : question en texte, fin de tour ✔ | - |
| Codex | Éditions auto | `on-request` + `workspace-write` | auto ✔ | auto ✔ | **auto en sandbox** ✔ (écriture limitée au worktree), carte si élévation demandée | indisponible | - |
| Codex | Accès complet | `never` + `danger-full-access` | auto | auto | auto | indisponible ✔ (`NO_TOOL`) | - |
| ACP | selon l'agent | `session/set_mode` vers le `modeId` associé dans le profil | *?* | carte si l'agent envoie `session/request_permission` | idem | carte si l'agent envoie `elicitation/create`, sinon texte | `plan` affiché ; validation = carte `approval` de l'agent (`switch_mode`) |

Constats qui ont changé le design :

- **Claude, Plan** : la lecture seule est une **politique du CLI**, pas un sandbox OS. inser ajoute une défense : en Plan, toute `can_use_tool` autre que `AskUserQuestion` / `ExitPlanMode` est refusée par l'hôte sans carte (`deny`, « mode Plan »). Après validation d'`ExitPlanMode`, le CLI repasse de lui-même en `permissionMode: "default"` (A.11) : l'hôte publie alors le nouveau mode (`Permission::Ask`) et le compositeur suit.
- **Codex, Demander** demande aussi pour les lectures. C'est bruyant mais conforme à « Demander ». Une politique `granular` pourra l'affiner plus tard.
- **Codex, Éditions auto** exécute aussi les commandes **dans le sandbox** sans demander. C'est une différence avec Claude, que le sélecteur affiche en infobulle (« Codex : commandes sandboxées sans demande, réseau coupé »).
- **Codex : `decline` fonctionne même absent d'`availableDecisions`** (0.172, A.12) : l'élément passe `declined` et le tour continue. Le remappage « Refuser → cancel » de la v1 du design est donc supprimé. Garde-fou : si le serveur répond par une erreur, l'hôte renvoie `cancel` et le note dans le fil.
- **Codex, `fileChange`** : décisions fixes `accept | acceptForSession | decline | cancel` (`availableDecisions` absent). `acceptForSession` n'est pas utilisé, parce que sa portée réelle n'est pas documentée.
- **Codex, questions** : `request_user_input` n'existe qu'en mode de collaboration Plan (A.13). D'où la proposition de révision de l'AC-5.4.

## Permissions et « Toujours »

- **Les suggestions des CLI ne sont jamais transmises.** L'essai A.11 montre que Claude suggère, pour `mkdir newdir`, `addRules` avec `ruleContent: "mkdir newdir *"` et `destination: "localSettings"` (une règle **persistante** écrite dans le worktree), plus `addDirectories` et `setMode acceptEdits`. Toutes élargissent le consentement. Côté Codex, `acceptWithExecpolicyAmendment` écrit une règle dans la configuration de l'utilisateur. inser répond toujours `allow` / `accept` simple.
- **« Toujours » est tenu par l'hôte**, par session inser (table `agent_allow_rules`, survit à une reprise), sur une **empreinte** affichée sur le bouton :
  - commande : `sha256(moteur, outil, commande exacte après normalisation des blancs, cwd canonique)`, libellé « Toujours pour `npm test` » ;
  - édition : `sha256(moteur, "edit", chemin canonique dans le worktree)`, libellé « Toujours pour `src/a.ts` (toute modification de ce fichier) ». La portée « fichier » est choisie et **nommée** (voir les réponses à la revue, point B1) ;
  - outils MCP et autres : `sha256(moteur, outil, entrée JSON canonique)` (action identique seulement) ;
  - ACP : l'option `allow_always` de l'agent est transmise telle quelle. Sa portée est celle de l'agent, son libellé est celui de l'agent.
- Une demande dont l'empreinte est connue reçoit `allow` / `accept` sans carte, et une entrée `CardOpened` + `CardResolved { AutoAllowed }` est journalisée (visible et dépliable dans le fil).
- En **Plan**, aucune empreinte n'est appliquée : une carte d'écriture n'est pas proposée, l'hôte refuse.

## Contrat d'état et de concurrence

### Acteur de session

Chaque session vit dans une tâche tokio qui possède seule son état `Live`. Tout passe par sa file `mpsc` bornée (64) : commandes IPC (`Send`, `Answer`, `Cancel`, `SetMode`, `Close`, `Seen`) et événements moteur. **Une seule opération à la fois par session** ; l'ordre de la file est l'ordre d'application.

- **Génération** (`u32`, persistée) : incrémentée à chaque lancement de processus (Claude, ACP) ou de rattachement d'un fil Codex (génération du serveur × `threadId`). Chaque `EngineEvent` porte sa génération. Un événement d'une génération dépassée est **ignoré** et journalisé, ce qui règle la fin de tour tardive après relance.
- **`turn`** (`u32`, inser) + **`turnId`** natif quand il existe (`turnId` Codex, id de la requête `session/prompt` ACP, `inser-<turn>` pour Claude dont le flux est ordonné sur un seul processus). Les événements Codex portent `turnId` : un `turn/completed` d'un autre tour est ignoré.
- **`requestId`** : chaque demande moteur ouvre une carte `Card.id` (uuid) liée à `(generation, engine_request_id)`. Une réponse à une carte d'une autre génération reçoit `Expired`.

### États

```mermaid
stateDiagram-v2
    [*] --> closed: créée ou restaurée (AC-8.1)
    closed --> starting: agents_send (AC-3.1, AC-8.2)
    error --> starting: agents_send, reprise (AC-8.2)
    starting --> running: init reçu, message écrit
    starting --> error: CLI absent, non connecté, reprise impossible (AC-3.4)
    ready --> running: agents_send (AC-4.2)
    running --> awaiting_approval: carte approval (AC-5.2)
    running --> awaiting_input: carte question ou plan (AC-5.4)
    awaiting_approval --> running: dernière carte répondue (AC-5.3)
    awaiting_input --> running: dernière carte répondue
    running --> interrupting: agents_cancel (AC-4.4)
    awaiting_approval --> interrupting: Annuler le tour (AC-5.3)
    interrupting --> ready: fin de tour cancelled, ou délai puis arrêt forcé
    running --> ready: fin de tour (AC-4.3)
    running --> error: CLI mort pendant le tour (AC-4.5)
    ready --> closed: fermeture, inactivité 30 min
```

- `closed` : aucun processus (neuve, restaurée, fermée, arrêtée par inactivité). Accepte un message.
- `starting` : lancement et initialisation (ajouté aux sept états demandés : il porte la carte d'indisponibilité d'AC-3.4 et le délai de démarrage).
- `ready` : processus vivant (ou fil rattaché), pas de tour. Accepte un message.
- `running` : un tour tourne, aucune carte ouverte.
- `awaiting_approval` / `awaiting_input` : au moins une carte ouverte. L'état est **dérivé du compte des cartes ouvertes** : fermer une carte alors qu'une autre reste ouverte ne repasse pas en `running`. `awaiting_input` l'emporte si les deux sortes coexistent.
- `interrupting` : annulation envoyée. On attend la fin de tour, avec un délai de **10 s**. Au-delà, le processus est arrêté par son Job (Claude, ACP) ou le tour est déclaré `cancelled` côté inser (Codex, serveur partagé), et une `Notice` « arrêt forcé » est ajoutée.
- `error` : le CLI est mort pendant un tour, y compris avec un **code 0 sans fin de tour**, ou la reprise est impossible. `error` est renseigné (stderr expurgé, 8 Kio).

### Règles

| Commande | Acceptée dans | Sinon |
|---|---|---|
| `agents_send` | `closed`, `ready`, `error` | `busy` (le compositeur désactive l'envoi) ; dédoublonnée par `clientMessageId` |
| `agents_answer` | carte ouverte de la génération courante | `{ alreadyResolved: true, outcome }` sans rien renvoyer au CLI |
| `agents_cancel` | `starting`, `running`, `awaiting_*` | sans effet (idempotent) |
| `agents_session_close` | tout état | passe par `interrupting` si un tour tourne |

- **Réponse idempotente** : `UPDATE agent_cards SET outcome = ?, closed_seq = ? WHERE id = ? AND outcome IS NULL`. Zéro ligne modifiée signifie déjà résolue : aucune écriture vers le CLI. La réponse au CLI n'est écrite **qu'après** ce passage en base.
- **Écriture stdin à l'issue inconnue** : jamais rejouée. Un échec d'écriture (pipe cassé) termine la génération : cartes `Expired`, session `error`. Une décision n'est donc jamais envoyée deux fois.
- **Commandes de contrôle Claude** (`set_permission_mode`, `set_model`) : l'acteur attend la réponse `success` (essayée, A.11 : `{"mode":"acceptEdits"}`, `{"model":"claude-haiku-5-5"}`), avec un délai de 5 s, **avant** d'écrire le prompt. En cas d'erreur ou de délai dépassé : relance avec `--resume` et les nouveaux arguments.
- **Requêtes inconnues** : JSON-RPC `-32601` (Codex, ACP) ; Claude `control_response` `{"subtype":"error","request_id":…,"error":"unsupported"}`. Une `Notice` est journalisée une fois par méthode.
- **Superviseur Codex** : une tâche possède le processus `app-server`, sa génération, l'allocation des ids, les requêtes client en vol et le routage `threadId → acteur`. Si le serveur meurt, toutes les requêtes en vol échouent, chaque acteur ayant un tour ouvert passe `error` (cartes `Expired`), et la génération du serveur est incrémentée. Le message suivant relance le serveur puis `thread/resume`.
- **Reprise impossible** : historique CLI absent (Claude « No conversation found », erreur de `thread/resume` ou `session/load`). La session passe `error` avec « Historique de l'agent introuvable » et l'action « Nouvelle conversation » : nouvel identifiant de moteur, transcript inser conservé.

### Corrélation fragments ↔ blocs finaux

- Chaque fragment porte un **`itemKey`** stable :
  - Claude : `message.id` (de `message_start`) + `:` + index du bloc (`content_block_start.index`). L'événement `assistant` final porte le même `message.id`, et son rang parmi les `assistant` de ce message donne l'index. On accepte un tableau de blocs : chaque bloc garde son index ;
  - Codex : `itemId` (`item/*/delta` → `item/completed`) ;
  - ACP : l'hôte consolide les `agent_message_chunk` / `agent_thought_chunk` consécutifs en un élément `acp:<n>`, clos au premier événement d'une autre nature ou à la fin du tour.
- Le front garde `previews: Map<itemKey, text>` ; l'`Entry` de même `itemKey` remplace l'aperçu. À la fin du tour ou au changement de génération, les aperçus restants sont jetés.
- **Sortie de commande** (Codex `item/commandExecution/outputDelta`) : `ChunkKind::ToolOutput`, aperçu borné à 64 Kio, remplacé par le `ToolCallUpdate` final.
- **Outils incomplets après Stop** : à `TurnEnd { cancelled }`, l'hôte écrit un `ToolCallUpdate { status: failed }` + `Notice "interrompu"` pour chaque `tool_call` resté `pending` / `in_progress` (Claude signale aussi `abandoned_blocks`, A.5).

## Snapshot et abonnement

- **`seq` par session** couvre tout ce qui est publié et persisté : entrées, changements de statut, ouverture et fermeture de cartes. `agent_sessions.seq` = dernier `seq` attribué ; il est attribué **dans la même transaction** que l'écriture.
- **`agents_attach(channel)`** prend le verrou de publication de l'hôte, puis :
  1. incrémente `epoch` et remplace le canal (l'ancien ne reçoit plus rien) ;
  2. construit le snapshot depuis la mémoire et la base (`SessionView.seq` = curseur) ;
  3. relâche le verrou.

  Toute publication prend ce même verrou : rien ne peut passer entre le snapshot et l'abonnement.
- Le front applique un `Event` si `seq == cursor + 1`. Avec `seq ≤ cursor`, il l'ignore. Avec un trou, il appelle `agents_resync(session, cursor)`, qui rend entrées, statut et cartes ouvertes après le curseur.
- **File saturée** : file par abonné bornée à 2 048 mises à jour. Pleine, elle jette d'abord les `Chunk`. Si un `Event` doit être jeté, l'hôte envoie `Resync { session }` (le front recharge depuis son curseur).
- **Historique** : `agents_transcript(session, beforeSeq, limit)` pagine vers le passé (500 au plus). Les cartes fermées reviennent par leurs entrées `CardOpened` / `CardResolved`.
- **À tester** : rechargement du webview pendant une carte ouverte, pendant une fin de tour, et entre deux `Event` (fixtures sur `FakeEngine`).

## Trait `AgentEngine` et moteurs

```rust
#[async_trait]
pub trait AgentEngine: Send + Sync {
    fn kind(&self) -> EngineKind;
    async fn detect(&self, profile: &Profile) -> EngineInfo;                      // AC-3.4, 3.5
    fn capabilities(&self, profile: &Profile) -> Capabilities;                    // matrice
    async fn open(&self, spec: OpenSpec, sink: EngineSink) -> Result<Box<dyn EngineSession>>;
}

#[async_trait]
pub trait EngineSession: Send + Sync {
    async fn prompt(&self, turn: u32, text: &str, opts: &TurnOptions) -> Result<()>;
    async fn respond(&self, card: &Card, response: &CardResponse) -> Result<()>;
    async fn cancel(&self) -> Result<()>;
    async fn set_mode(&self, permission: Permission, model: Option<&str>) -> Result<ModeChange>; // Applied | NeedsRestart
    async fn close(&self);                                    // stdin fermé, 5 s, puis TerminateJobObject
}

pub struct OpenSpec { pub cwd: PathBuf, pub profile: Profile, pub resume: Option<String>,
                      pub model: Option<String>, pub permission: Permission, pub generation: u32,
                      pub job: JobHandle }

pub struct EngineSink { /* mpsc vers l'acteur ; chaque envoi est étiqueté (generation) */ }
pub enum EngineEvent {
    Ready { engine_session_id: String, model: Option<String> },
    Chunk { item_key: String, kind: ChunkKind, text: String },
    Entry { role: Role, item_key: Option<String>, content: Vec<Block> },
    Request { engine_request_id: String, body: CardBody },
    RequestResolved { engine_request_id: String },             // résolue côté CLI
    ModeChanged { permission: Permission },                     // ex. après ExitPlanMode
    Activity { text: String },
    TurnEnded { turn_id: String, stop_reason: StopReason, duration_ms: u64, model: Option<String>, error: Option<String> },
    Exited { code: Option<i32>, stderr_tail: String, expected: bool },
}
```

### Claude Code (`claude.rs`)

- **Lancement** (un processus par session, cwd = worktree, dans le Job de la session) :
  ```text
  claude -p --input-format stream-json --output-format stream-json --verbose
         --include-partial-messages --permission-prompt-tool stdio
         --permission-mode <plan|manual|acceptEdits|bypassPermissions> [--model <m>]
         (--session-id <uuid> | --resume <uuid>) <arguments autorisés du profil>
  ```
  inser choisit l'UUID (`--session-id`) et le persiste avant le lancement ; `--resume` n'est utilisé qu'après `system/init` reçu (`engine_started`). Le prompt passe sur stdin, jamais en argument.
- **Correspondance** :
  | Message CLI | Contrat |
  |---|---|
  | `system/init` | `Ready` |
  | `stream_event` `message_start` | ouvre `message.id` |
  | `stream_event` `content_block_delta` (`text_delta`, `thinking_delta`, `input_json_delta`) | `Chunk` (`message`, `thought`, `tool_input`) |
  | `assistant` bloc `text` / `thinking` | `Entry` `AgentMessage` / `AgentThought` (même `itemKey`) |
  | `assistant` bloc `tool_use` | `Entry` `ToolCall { status: pending, kind, rawInput, summary }` (`Edit`/`Write`/`NotebookEdit` → `edit`, `Bash`/`PowerShell` → `execute`, `Read`/`Grep`/`Glob` → `read`/`search`, `WebFetch` → `fetch`) |
  | `user` + `tool_result` (+ `tool_use_result.structuredPatch`) | `Entry` `ToolCallUpdate { status: completed \| failed, content }` ; `+/−` depuis `structuredPatch` |
  | `user` + `tool_result_meta.permission_decision` `reject` | `ToolCallUpdate { status: failed }` + `Notice "refusé"` |
  | `system/status` (`permissionMode`) | `ModeChanged` |
  | `system/task_summary` | `Activity` |
  | `control_request can_use_tool` | `Request` (ci-dessous) |
  | `control_cancel_request` | `RequestResolved` (carte `Expired` ou `Cancelled`) |
  | `result` | `TurnEnded` : `success` → `end_turn` ; `terminal_reason ∈ {aborted_streaming, aborted_tools}` → `cancelled` ; sinon `failed` |
- **`can_use_tool`** (champs vérifiés, A.11) : `tool_name`, `display_name`, `input`, `tool_use_id`, `description`, `permission_suggestions` (ignorées), `blocked_path` (Bash hors répertoire), `requires_user_interaction: true` (questions et plans).
  - `AskUserQuestion` → carte `question`. Ids de question = index (`q0`, `q1`…). Réponse : `allow` avec `updatedInput = input + { answers: { "<texte de la question>": "<libellé>" } }` (A.11 : `"Your questions have been answered…"`). Plusieurs choix sont joints par `", "`.
  - `ExitPlanMode` → carte `plan` bloquante, `text = input.plan`. « Approuver » → `allow` + `updatedInput` ; « Continuer à planifier » → `deny` + `message` (le retour de l'utilisateur).
  - autres outils → carte `approval`.
- **Refuser** : `{"behavior":"deny","message":"<motif>","interrupt":false}`. Le tour **continue** (A.11 : `REFUSED_OK`, `result success`).
- **Annuler le tour** :
  - avec une carte ouverte : `{"behavior":"deny","message":…,"interrupt":true}`. Le tour s'arrête (`terminal_reason: aborted_tools`, A.11) ;
  - sans carte : `control_request interrupt` (A.5). Si une demande est en attente, le CLI émet `control_cancel_request` puis rejette l'outil (A.11), et le processus reste utilisable (`STILL_ALIVE` au tour suivant).
- **Sortie** : code 1 après une fermeture demandée suivant une interruption (A.5), donc `expected`. Code 0 **pendant** un tour sans `result` : `error`.

### Codex (`codex.rs`)

- **Un `codex app-server` partagé**, sous la supervision décrite plus haut, dans son propre Job. Poignée de main : `initialize { clientInfo, capabilities: { experimentalApi: true } }` (nécessaire pour `collaborationMode` et `requestUserInput`), puis `initialized`, puis `model/list`.
- **Conversation** : `thread/start { cwd, model, approvalPolicy, sandbox }` ou `thread/resume { threadId, … }`. **Tour** : `turn/start { threadId, input, approvalPolicy, sandboxPolicy, model, collaborationMode? }`. `collaborationMode = { mode: "plan", settings: { model, reasoning_effort: null, developer_instructions: null } }` en Plan, `mode: "default"` sinon (A.13, types générés avec `generate-ts --experimental`).
- **Correspondance** :
  | Message Codex | Contrat |
  |---|---|
  | `turn/started` | mémorise `turnId` |
  | `item/agentMessage/delta`, `item/reasoning/summaryTextDelta` | `Chunk` (`itemKey = itemId`) |
  | `item/commandExecution/outputDelta` | `Chunk` `tool_output` |
  | `item/started` `commandExecution` / `fileChange` / `mcpToolCall` | `Entry` `ToolCall { status: in_progress }` ; `fileChange.changes[].diff` → `ToolCallContent::Diff` |
  | `item/completed` `agentMessage` / `reasoning` | `Entry` `AgentMessage` / `AgentThought` |
  | `item/completed` outil (`status`: `completed` / `failed` / `declined`) | `Entry` `ToolCallUpdate` (`declined` → `failed` + `Notice "refusé"`) |
  | `item/completed` `plan`, `turn/plan/updated` | `Entry` `Plan` |
  | requête `item/commandExecution/requestApproval` | carte `approval` (`command`, `cwd`, `commandActions`) |
  | requête `item/fileChange/requestApproval` | carte `approval` (diff tiré de l'`item/started` du même `itemId`, A.12) |
  | requête `item/tool/requestUserInput` | carte `question` (`questions[].id`, `header`, `question`, `options`, `isOther`, `isSecret`) |
  | requête `item/permissions/requestApproval`, `mcpServer/elicitation/request`, `item/tool/call`, autres | `-32601` (v1) |
  | `serverRequest/resolved` | `RequestResolved` |
  | `turn/completed` (`status`: `completed` / `interrupted` / `failed`) | `TurnEnded` (`end_turn` / `cancelled` / `failed`) |
- **Réponses** : approbation `{ "id": <id>, "result": { "decision": "accept" | "decline" | "cancel" } }`. Question : `{ "id": <id>, "result": { "answers": { "<questionId>": { "answers": ["<libellé>"] } } } }` (A.13). Plan de fin de tour : « Implémenter » envoie un nouveau `turn/start` avec `collaborationMode.mode = "default"` et le mode inser choisi ; « Continuer à planifier » rend la main au compositeur.
- **Interruption** : `turn/interrupt { threadId, turnId }` → `{}` immédiat, puis `turn/completed status: interrupted` (A.14). Avec une carte ouverte : décision `cancel`.
- **Encodage** : la sortie des commandes PowerShell arrive avec des `U+FFFD` **déjà dans le JSON** (A.12). La perte a lieu dans Codex, avant l'émission : aucun repli côté inser n'est possible (voir R5).

### ACP générique (`acp.rs`)

- **Profil** : `{ kind: "acp", label, program, args[], modeMap: { plan?, ask?, autoEdits?, fullAccess? } }` (`modeId` de l'agent, préremplis pour les agents connus, par exemple `@agentclientprotocol/claude-agent-acp` : `plan` / `default` / `acceptEdits` / `bypassPermissions`).
- **Un processus par session**, dans le Job de la session. Échanges JSON-RPC 2.0 sur lignes (`jsonrpc.rs`) :
  1. `initialize { protocolVersion: 1, clientCapabilities: { fs: { readTextFile: false, writeTextFile: false }, terminal: false }, clientInfo }`. inser n'offre ni fichiers ni terminal : l'agent agit avec ses propres outils, et les demandes `fs/*` et `terminal/*` reçoivent `-32601` ;
  2. `session/new { cwd, mcpServers: [] }` → `sessionId`, `modes` ;
  3. reprise : `session/resume` si annoncé, sinon `session/load` si `agentCapabilities.loadSession`. Les `session/update` rejoués pendant `load` sont **ignorés**, puisqu'inser a son propre transcript ;
  4. `session/prompt { sessionId, prompt: [{ type: "text", text }] }` → `stopReason` = `TurnEnded` ;
  5. `session/update` : `agent_message_chunk` / `agent_thought_chunk` → `Chunk` puis `Entry` consolidée ; `tool_call` / `tool_call_update` → `Entry` à l'identique ; `plan` → `Entry Plan` ; `current_mode_update` → `ModeChanged` ; les autres sont ignorés en v1 ;
  6. `session/request_permission { toolCall, options }` → carte `approval` avec les **options de l'agent**. Réponse `{ outcome: { outcome: "selected", optionId } }` ;
  7. `session/cancel` (notification) pour Stop. Les demandes en attente reçoivent `{ outcome: { outcome: "cancelled" } }` ;
  8. `elicitation/create` → carte `question` si le schéma est un simple formulaire de choix, sinon `-32601`.
- **Capacités** : la matrice ACP est calculée depuis `initialize` et `session/new` (modes, `loadSession`) et affichée dans les réglages.
- **Crate** : voir « Choix pour ACP ».

### Choix pour ACP : crate `agent-client-protocol` ou client maison

| | `agent-client-protocol` 5.6.1 (SDK) | `agent-client-protocol-schema` 1.22.0 (types) + `jsonrpc.rs` maison |
|---|---|---|
| Rôle | connexions, acteurs, handlers, proxys, serveur MCP, v1 + v2 brouillon | types serde des messages v1 / v2 seulement |
| Dépendances | `futures`, `futures-concurrency`, `tracing`, `uuid`, `schemars`, `anyhow`, `rustc-hash`, derive maison ; feature `process` : `async-io`, `async-process`, `blocking`, `shell-words`, `rustix`, `windows-sys` | `serde`, `serde_json`, `serde_with`, `derive_more`, `strum`, `indexmap`, `uuid` (`schemars` retiré avec `default-features = false`) |
| tokio | indépendant de l'exécuteur (`futures::AsyncRead`) : il faudrait des adaptateurs `tokio-util::compat` absents du projet. Son lancement de processus (`async-process`) contournerait le Job Object et `spawn_process` | natif : même client tokio que Codex |
| Stabilité | 5 versions majeures, séparation v1 / v2 en cours | suit le protocole (v1 stable) ; épinglé `=1.22.0` |
| MSRV | 1.88 (projet : cargo 1.99, compatible) | 1.88 |

**Recommandation : types de `agent-client-protocol-schema` (épinglés, `default-features = false`) + client JSON-RPC maison** (`jsonrpc.rs`, environ 250 lignes, partagé avec Codex). Le SDK apporte un modèle d'acteurs et un lancement de processus qui doublonnent ceux d'inser, sans gain pour une dizaine de messages. Si la crate de types change trop, elle sera remplacée par des types écrits à la main, derrière `acp.rs` : le contrat d'inser n'en dépend pas.

## Gestion des processus Windows

- **`backend/job.rs`** : `JobHandle` (RAII). `CreateJobObjectW` + `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. Granularité : **un Job par session Chat**, **un Job par PTY** d'onglet Terminal ou Shell, **un Job pour le serveur Codex**. Les handles restent dans inser : si inser meurt (plantage, gestionnaire des tâches), Windows tue tous les arbres. Les Jobs imbriqués (Windows 8+) couvrent le cas où inser est lui-même dans un Job (terminal, IDE).
- **Affectation avant exécution** (prototype A.15, réussi) :
  - **processus à pipes** (`spawn_process`, tokio) : `creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)`, puis `AssignProcessToJobObject(job, child.raw_handle())`, puis reprise des threads du processus par `CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD)` + `ResumeThread` (cas D). `std::os::windows::process::CommandExt::raw_attribute` n'est pas stable en Rust 1.99 (compilation refusée), d'où cette voie ;
  - **PTY** : `portable-pty` 0.9 appelle `CreateProcessW` avec des drapeaux fixes (`psuedocon.rs` L139-145 : `EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT`) et n'offre aucun point d'accroche. `backend/conpty_job.rs` crée donc lui-même la ConPTY (`CreatePseudoConsole`) et le processus avec une liste d'attributs `{PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROC_THREAD_ATTRIBUTE_JOB_LIST}` : le processus naît dans le Job (cas C, `cmd.exe` dans le Job dès la création). Cette voie est utilisée pour les PTY locaux Windows du mode Agents ; les autres terminaux gardent `portable-pty` en v1 ;
  - **échec d'affectation** : `TerminateProcess` immédiat, puis erreur « impossible de contenir le processus ». Aucun processus ne tourne hors Job.
- **Arrêt d'un arbre** : `TerminateJobObject`, puis attente bornée (3 s, sondage de `JobObjectBasicAccountingInformation.ActiveProcesses == 0`). Mesuré : petit-enfant `powershell` mort en 7 ms (A.15). Un shim `.cmd` + `node` (agents npm) est couvert de la même façon, sans `taskkill /T`.
- **Arrêt ordonné d'un worktree** (`AgentHost::stop_worktree`), avant suppression ou retrait :
  1. **gel** : le worktree passe `stopping`, et `agents_send` / `agents_terminal_open` sont refusés ;
  2. `cancel` des tours (Claude, ACP), `turn/interrupt` des fils Codex de ce worktree ;
  3. fermeture de stdin, attente de 5 s au plus ;
  4. `TerminateJobObject` des Jobs de session et de PTY du worktree, avec attente du Job vide ;
  5. Codex : si un tour d'un fil de ce worktree n'est pas terminé dans les 10 s, le serveur partagé est relancé (les autres sessions Codex passent `error` puis reprennent par `thread/resume`) ;
  6. seulement ensuite, opérations git.
- **`AppState::shutdown`** (synchrone, `commands.rs` L333-354) appelle d'abord `agents.shutdown_blocking()` : gel global, fermeture de stdin, 2 s, `TerminateJobObject` de tous les Jobs, attente bornée, écriture des états `closed` / `error` et des cartes `expired`. **Puis seulement** le store est fermé (L352). Les acteurs refusent toute écriture après le gel.
- **`reset_machines`** (rechargement du webview) : les sessions Chat continuent. Les PTY du mode Agents, enregistrés dans `AgentHost` par worktree, sont fermés comme les autres terminaux, et leurs onglets affichent « Relancer ».
- **stderr** : tampon circulaire de 8 Kio par processus, expurgé (motifs `sk-…`, `ghp_…`, `github_pat_…`, `Bearer …`, `(api[_-]?key|token|password)=…`).

## Worktrees

- **Emplacement** : `~/.inser/worktrees/<slug-dépôt>/<nom>` (`USERPROFILE`).
- **Validation** :
  - nom : `[a-z0-9-]`, 1 à 40 caractères, pas un nom réservé Windows (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`) ;
  - branche : `git check-ref-format --branch` ;
  - ref de départ : `git rev-parse --verify --end-of-options <ref>^{commit}` ;
  - chemin : le parent `~/.inser/worktrees/<slug>` est canonicalisé, aucun composant n'est un point de reprise (jonction ou lien), et le chemin final est sous ce parent ;
  - comparaisons de chemins sur la forme canonique, sans `\\?\`, insensible à la casse (`path_key`).
- **Verrou par dépôt** (`tokio::Mutex` par `repo_id`) pour création, suppression, commit, push et gestion des branches.
- **Vérification** (`agents_worktree_check`, AC-2.3) : conflit si la branche **existe** (`git show-ref --verify refs/heads/<b>`), extraite ou non, si le dossier existe, ou si le `path_key` est déjà en base. La suggestion est le premier `<nom>-N` libre sur ces trois critères.
- **Création journalisée** (AC-2.1, AC-2.4), sous le verrou :
  1. résolution de `base_oid` **avant** toute écriture ;
  2. `agent_ops` ← `{ kind: create, step: planned, path, branch, base_oid }` ;
  3. `git worktree add -b <branche> <chemin> <base_oid>` (l'OID, pas la ref) ;
  4. `step: git_done`, lecture de l'identité : `git rev-parse --git-dir` dans le worktree (`<dépôt>/.git/worktrees/<id>`) ;
  5. insertion de `agent_worktrees`, suppression de l'op (une seule transaction).

  En cas d'échec à l'étape 3 : `git worktree remove --force` si le chemin est enregistré, suppression du dossier, `git update-ref -d refs/heads/<b> <base_oid>` (la branche n'est supprimée que si elle pointe encore sur `base_oid`), puis `git worktree prune`. Le message de git est rendu tel quel.
- **Reprise après crash** : au démarrage, chaque `agent_ops` restante est rejouée. `planned` → annulation (comme un échec). `git_done` → si le worktree est enregistré par git et sain, insertion ; sinon annulation.
- **Détection** (AC-1.1) : `git worktree list --porcelain` à l'ajout et à chaque `agents_attach`. Les worktrees externes ont `created_by_inser = 0`.
- **Introuvable** (AC-8.3) : chemin absent → `missing_since` renseigné, action « Retirer ».
- **Suppression** (AC-7.6) :
  1. `agents_worktree_inspect` rend `dirty` (`git status --porcelain=v2`), `unpushed` (`@{u}..HEAD`, ou `base_oid..HEAD` sans amont), `branchOid` et `confirmToken = sha256(git_admin_dir, branche, branchOid, dirty, unpushed)` ;
  2. `agents_worktree_remove(id, deleteBranch, confirmToken)`, sous le verrou : `stop_worktree` ;
  3. **revalidation** : le chemin figure dans `git worktree list --porcelain` avec le même dossier d'administration, la branche est la même, et le jeton recalculé est égal. Sinon : « Le worktree a changé depuis la confirmation », rien n'est supprimé ;
  4. `created_by_inser = 1` exigé ;
  5. `agent_ops` ← `remove`, `git worktree remove [--force si dirty confirmé] <chemin>`, puis, si la case est cochée, `git update-ref -d refs/heads/<b> <branchOid>` (suppression conditionnelle atomique : une branche déplacée depuis la confirmation n'est pas supprimée) ;
  6. suppression des lignes et de l'op.
- **Checkout principal** (AC-2.5) : l'exclusivité est un **bail pris au démarrage effectif**, c'est-à-dire au lancement du processus Chat ou du PTY d'un profil d'agent, et non à la création de l'onglet. Il est rendu quand le processus s'arrête. Un deuxième démarrage reçoit `mainBusy` et la proposition de créer un worktree. Un onglet Shell sans agent ne prend pas le bail.

```mermaid
flowchart TD
    ask["agents_worktree_inspect<br/>dirty, unpushed, confirmToken"] --> confirm{"Confirmé ?"}
    confirm -- "non" --> keep(["Rien ne change"])
    confirm -- "oui" --> lock["Verrou du dépôt"]
    lock --> stop["stop_worktree<br/>gel, cancel, TerminateJobObject"]
    stop --> check{"Identité git et jeton<br/>toujours valides ?"}
    check -- "non" --> refuse(["Refus : a changé"])
    check -- "oui" --> rm["git worktree remove"]
    rm --> br{"Supprimer la branche ?"}
    br -- "oui" --> upd["git update-ref -d<br/>refs/heads/b oid"]
    br -- "non" --> db["Lignes supprimées"]
    upd --> db

    classDef new fill:#d4f8d4,stroke:#2e7d32
    class lock,stop,check,upd new
```

## Diff, commit et push (AC-7.1, AC-7.2)

- **Sémantique figée** : le diff est calculé contre **`base_oid`**, l'OID de la ref de départ résolu à la création. C'est la lecture littérale de l'AC-7.1. Si `git merge-base --is-ancestor <base_oid> HEAD` est faux (la branche a été rebasée), le diff bascule sur `git merge-base HEAD <base_ref>`, et un bandeau l'indique (`mode: "mergeBase"`).
- **Fichiers** : `git diff --numstat -z -M <base>` + `--name-status -z -M` (arbre de travail contre la base), complétés par les non suivis de `git status --porcelain=v2 -z`. Les renommages gardent `oldPath`.
- **Contenu** : `agents_diff_file(worktree, path, oldPath?)` lit **les deux côtés en Rust**. La base vient de `git cat-file blob <base>:<oldPath ?? path>`, le côté courant du fichier sous le worktree (chemin validé sous la racine ; un lien symbolique est montré comme sa cible textuelle, comme git). Chaque côté vaut `text`, `absent` (ajout ou suppression), `binary`, `tooLarge` (> 2 Mio) ou `error`.
- **`MergeDiff.tsx`** : extraction du rendu CodeMirror merge de `editor/DiffView.tsx` (qui prend aujourd'hui `{ tab, group }` et lit ses propres sources, L43). L'éditeur l'enveloppe avec ses sources, `DiffTab` l'utilise avec les deux textes.
- **Ouvrir dans Editor** : ouverture du fichier local (`FileKey { machine: "local", path }`) dans le mode Editor. Si le worktree n'est pas un dossier du workspace, le fichier s'ouvre seul ; un fichier `absent` désactive le bouton.
- **Commit** (`agents_commit`), en Rust sous le verrou du dépôt : vérification que `HEAD` est sur la branche enregistrée, puis `git add -A` et `git commit -m <message>` dans la même opération. Portée affichée : « tous les changements du worktree ».
- **Push** (`agents_push`) : remote résolu en Rust (`branch.<b>.pushRemote`, puis `remote.pushDefault`, puis `origin`, qui doit exister) ; `git push --set-upstream <remote> refs/heads/<b>:refs/heads/<b>`. Jamais de `git push` nu : le `git_push` existant (`git/mod.rs` L418-419) suit l'amont configuré et prend le premier remote à défaut d'`origin` (L440), il n'est pas réutilisé.
- **Rafraîchissement** : à l'ouverture de l'onglet, à chaque `TurnEnd`, et sur les événements de `watch_start` du worktree tant que l'onglet Diff ou le panneau Changements est ouvert.

## PR et Board (AC-6.1 à AC-6.4, AC-7.3 à AC-7.5)

- **Identité stable** : un worktree est lié à `(pr_host, pr_repo = owner/nom du dépôt de base, pr_number)`, avec `pr_head_repo` et `pr_head_ref`.
  - `agent_repos.gh_repo` vient de `gh repo view --json nameWithOwner,url`, lancé une fois dans le dépôt, puis confirmé par l'utilisateur. Toutes les commandes passent ensuite `--repo <host>/<owner>/<nom>`.
  - `gh pr create --repo … --head <owner_du_push>:<b> --base <base> --title … --body-file -` (corps sur stdin). Le lien rendu (`https://<host>/<owner>/<nom>/pull/<n>`) est analysé et lié.
  - PR créée hors d'inser : `agents_pr_bind`. Découverte par `gh pr list --repo … --head <b> --state open --json number,headRepositoryOwner,headRefName,url` filtrée sur le propriétaire du remote de push. Avec plusieurs candidates, l'utilisateur choisit. Aucun appariement implicite par nom de branche.
  - **Branche cible** : préremplie depuis `base_ref` si son remote correspond à `gh_repo`, sinon depuis la branche par défaut du dépôt GitHub. Modifiable dans le dialogue.
- **Statut** : `gh pr view <n> --repo … --json number,state,isDraft,headRefOid,mergeable,mergeStateStatus,reviewDecision,statusCheckRollup,comments,autoMergeRequest,mergedAt,url` (champs vérifiés sur gh 2.102), uniquement pour les PR liées, 4 en parallèle au plus. Le polling a lieu à l'ouverture du Board, toutes les 60 s quand le mode Agents est visible, après création ou fusion, et au retour du focus. Chaque requête porte un **jeton croissant par PR** : une réponse plus ancienne que la dernière appliquée est jetée.
- **Classement exclusif d'une PR** (`derive.prState`) :
  | État | Condition (dans l'ordre) |
  |---|---|
  | `merged` | `state == MERGED` |
  | `closed` | `state == CLOSED` |
  | `queued` | `autoMergeRequest != null` |
  | `draft` | `isDraft` |
  | `blocked` | `mergeable == CONFLICTING`, ou `reviewDecision == CHANGES_REQUESTED`, ou un check en échec |
  | `pending` | un check en cours, ou `mergeable == UNKNOWN`, ou une valeur absente ou inconnue |
  | `ready` | `mergeable == MERGEABLE` et `mergeStateStatus ∈ {CLEAN, HAS_HOOKS}` |
  | `review` | le reste (`BLOCKED` sans cause connue, `UNSTABLE`, `BEHIND`…) |

  Checks : `statusCheckRollup[]` de type `CheckRun` (`status`, `conclusion` ; `SUCCESS` / `NEUTRAL` / `SKIPPED` = réussi ; `FAILURE` / `TIMED_OUT` / `CANCELLED` / `ACTION_REQUIRED` / `STARTUP_FAILURE` = échec ; sinon en cours) ou `StatusContext` (`state` : `SUCCESS` = réussi, `FAILURE` / `ERROR` = échec, `PENDING` / `EXPECTED` = en cours). Sans aucun check, la décision revient à `mergeStateStatus` (`CLEAN` seulement si GitHub n'exige rien). `UNSTABLE` (check non requis en échec) reste `review`.
- **Table de décision du Board** (une carte **par worktree** ; le Board actuel en rend une par session, `crates/inser-agents-shell/src/board.rs` L13-15). On applique la première ligne qui s'applique :
  | # | Sessions du worktree | PR | État affiché | Colonne |
  |---|---|---|---|---|
  | 1 | une `awaiting_approval` / `awaiting_input` | toute | Attend ta réponse | Attend ta réponse |
  | 2 | une `error` | toute | Erreur | Attend ta réponse (pastille rouge) |
  | 3 | une `starting` / `running` / `interrupting` | toute | En cours | En cours |
  | 4 | une `ready` avec `unseen_turn_end` | toute sauf `merged` | Attend ta réponse | Attend ta réponse |
  | 5 | - | `merged` | Fusionnée | aucune (quitte le Board) |
  | 6 | - | `ready` | Prêt à merger | Prêt à merger |
  | 7 | - | `draft`, `pending`, `blocked`, `review`, `queued` | En revue | En revue |
  | 8 | - | aucune, ou `closed` | Inactif | aucune |

  La ligne 4 évite qu'un tour terminé masque la revue **indéfiniment** : `unseen_turn_end` retombe dès que l'onglet de la session est affiché (`agents_seen`). Cela respecte la priorité d'AC-6.1 tant que l'utilisateur n'a pas regardé. Les sessions Terminal ne comptent pas (simple terminal en v1).
- **Merger** (AC-7.5) :
  1. `agents_pr_merge_prepare` relit la PR et rend `headRefOid`, l'état des checks et la méthode. Le dialogue de confirmation montre le SHA court ;
  2. à la confirmation : `gh pr merge <n> --repo … --<squash|merge|rebase> --match-head-commit <headRefOid>` ;
  3. sondage de `gh pr view` toutes les 3 s pendant 30 s au plus. La carte ne quitte le Board que sur `state == MERGED` ; avec `autoMergeRequest`, elle passe `queued` (« En file de fusion ») ;
  4. si le head a changé, `gh` refuse : le message est rendu et l'état est relu.

## Sécurité

- **Profils résolus côté Rust** : les profils (table `agent_profiles`) ne sont lus et écrits que par `agents_profiles_*`. Le frontend ne passe que des **identifiants** (`profileId`, `worktreeId`, `sessionId`) ; programme, arguments et cwd sont résolus en Rust. `terminal_spawn` n'est **pas** étendu : un onglet Terminal d'agent passe par `agents_terminal_open(session)`.
- **Arguments contrôlés** :
  - profils Chat `claude` / `codex` : arguments **en liste blanche**. Claude : `--safe-mode`, `--strict-mcp-config`, `--append-system-prompt <texte>`. Codex : aucun en v1. Les options qui changent la politique (`--permission-mode`, `--dangerously-skip-permissions`, `--settings`, `--mcp-config`, `--add-dir`, `-c`, `--sandbox`…) sont refusées (`argNotAllowed`), puisque le mode vient du compositeur ;
  - profils `acp` : programme et arguments libres (c'est l'agent lui-même), avec confirmation à la création ;
  - profils `terminal` (commande personnalisée) : **réservés aux onglets Terminal**, jamais au Chat.
- **Confiance** :
  - **du dépôt** : avant le premier lancement d'un agent dans un dépôt, puis à chaque changement de l'empreinte de sa configuration exécutable (`.claude/settings.json`, `.claude/settings.local.json`, `.mcp.json`, `.codex/config.toml`, `.codex/hooks*`), `TrustDialog` liste les hooks et serveurs MCP trouvés : « les agents exécuteront ceci ». L'empreinte acceptée est stockée (`agent_repos.trusted_config_hash`). Sans confiance, `agents_send` rend `untrusted`. C'est nécessaire parce que Claude en `-p` saute son propre dialogue de confiance ;
  - **du profil** : même mécanisme sur `sha256(program, args)`.
- **Contenu d'agent non fiable** : texte rendu par `features/preview/MarkdownNodes.tsx` (aucun `innerHTML`, HTML montré comme texte). Les liens sont classés par `links.ts` : externe → « copier l'adresse » ou ouverture après confirmation ; fichier → ouvert dans Editor seulement s'il est sous le worktree ; schémas déguisés bloqués. Les sorties d'outil sont affichées en texte brut.
- **CSP** (aujourd'hui `"csp": null`, `tauri.conf.json` L25-27) :
  ```text
  default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline';
  img-src 'self' data: asset: http://asset.localhost; font-src 'self' data:;
  connect-src ipc: http://ipc.localhost; object-src 'none'; base-uri 'none'; frame-src 'none'
  ```
  `devCsp` ajoute `http://localhost:1430 ws://localhost:1430` pour Vite. CodeMirror et xterm injectent des styles, d'où `'unsafe-inline'` pour les styles seulement. C'est une tâche à part, avec un passage sur tous les modes existants.

## Budgets et données sensibles

| Budget | Valeur | Au-delà |
|---|---|---|
| Trame JSONL / JSON-RPC | 8 Mio | trame jetée, `Notice` ; une requête serveur perdue ainsi reste sans réponse (risque R12) |
| Sortie d'outil persistée | 64 Kio par bloc (48 Kio de tête + 16 Kio de fin) | `truncated: true` |
| Aperçu de sortie (`Chunk` `tool_output`) | 64 Kio par élément | tronqué en tête |
| Regroupement des `Chunk` | 50 ms | - |
| File de l'acteur | 64 commandes | `busy` |
| File de l'abonné | 2 048 mises à jour | `Chunk` jetés, puis `Resync` |
| Processus Chat simultanés | 8 (réglage) | `agents_send` → « trop de sessions actives » |
| Démarrages simultanés | 2 | file d'attente |
| Inactivité Claude / ACP | 30 min | processus fermé, reprise au message suivant |
| `gh` en parallèle | 4 | file |
| Fichier de diff | 2 Mio par côté | `tooLarge` |
| stderr gardé | 8 Kio, expurgé | anneau |
| Page de transcript | 500 entrées | pagination |

- **Données conservées** : prompts, réponses, entrées et sorties d'outils (tronquées) dans la base SQLite du profil utilisateur, en clair, comme les journaux des CLI eux-mêmes (`~/.claude/projects`, `~/.codex/sessions`). Aucun jeton de CLI n'est lu ni stocké.
- **Suppression** : supprimer une session efface ses entrées, cartes et règles « Toujours ». « Oublier le dépôt » efface tout ce qui le concerne. Retirer un dépôt n'efface rien (voir le modèle de données).
- **Journaux** : expurgés comme stderr, sans prompts complets (512 premiers octets au plus).
- **Questions `isSecret`** (Codex) : la réponse est envoyée au CLI mais **jamais persistée** (`answers` remplacé par `"•••"` en base).

## Modèle de données

Migration **v2** dans `store/schema.rs` (`VERSION = 2`, `MIGRATIONS = &[v1, v2]`), dans sa transaction comme les autres (`schema.rs`). Les requêtes vont dans `store/agents.rs`.

```mermaid
erDiagram
    agent_repos ||--o{ agent_worktrees : contient
    agent_worktrees ||--o{ agent_sessions : heberge
    agent_profiles ||--o{ agent_sessions : lance
    agent_sessions ||--o{ agent_entries : transcript
    agent_sessions ||--o{ agent_cards : demandes
    agent_sessions ||--o{ agent_allow_rules : toujours
    agent_repos ||--o{ agent_ops : journal
    agent_repos {
        integer id PK
        text path_key "UNIQUE"
        integer removed_at "NULL si actif"
    }
    agent_worktrees {
        integer id PK
        integer repo_id FK
        text base_oid
        text git_admin_dir
    }
    agent_sessions {
        integer id PK
        integer worktree_id FK
        text profile_id FK
        integer seq
        integer generation
    }
    agent_entries {
        integer session_id PK
        integer seq PK
    }
    agent_cards {
        text id PK
        integer session_id FK
        text outcome "NULL si ouverte"
    }
```

### DDL v2

```sql
CREATE TABLE agent_profiles (
  id                 TEXT PRIMARY KEY,               -- 'claude', 'codex', 'acp:<uuid>', 'term:<uuid>'
  kind               TEXT NOT NULL CHECK (kind IN ('claude','codex','acp','terminal')),
  label              TEXT NOT NULL,
  program            TEXT NOT NULL,
  args_json          TEXT NOT NULL DEFAULT '[]',
  mode_map_json      TEXT NOT NULL DEFAULT '{}',    -- ACP : permission inser -> modeId
  default_mode       TEXT NOT NULL DEFAULT 'chat' CHECK (default_mode IN ('chat','terminal')),
  default_permission TEXT NOT NULL DEFAULT 'ask' CHECK (default_permission IN ('plan','ask','auto_edits','full_access')),
  trusted_hash       TEXT,                           -- sha256(program, args) accepté
  position           INTEGER NOT NULL,
  created_at         INTEGER NOT NULL
);

CREATE TABLE agent_repos (
  id                  INTEGER PRIMARY KEY,
  path                TEXT NOT NULL,                 -- chemin affiché
  path_key            TEXT NOT NULL UNIQUE,          -- canonique, minuscules
  name                TEXT NOT NULL,
  slug                TEXT NOT NULL UNIQUE,          -- dossier sous ~/.inser/worktrees
  position            INTEGER NOT NULL,
  added_at            INTEGER NOT NULL,
  removed_at          INTEGER,                       -- retrait doux (AC-1.4)
  gh_host             TEXT,
  gh_repo             TEXT,                          -- owner/nom confirmé
  trusted_config_hash TEXT
);

CREATE TABLE agent_worktrees (
  id               INTEGER PRIMARY KEY,
  repo_id          INTEGER NOT NULL REFERENCES agent_repos(id) ON DELETE RESTRICT,
  path             TEXT NOT NULL,
  path_key         TEXT NOT NULL UNIQUE,
  name             TEXT NOT NULL,
  title            TEXT,
  branch           TEXT,                             -- NULL : HEAD détachée (externe)
  base_ref         TEXT,
  base_oid         TEXT,                             -- NOT NULL si created_by_inser
  git_admin_dir    TEXT,                             -- <dépôt>/.git/worktrees/<id> ; NULL pour le principal
  is_main          INTEGER NOT NULL DEFAULT 0 CHECK (is_main IN (0,1)),
  created_by_inser INTEGER NOT NULL DEFAULT 0 CHECK (created_by_inser IN (0,1)),
  created_at       INTEGER NOT NULL,
  missing_since    INTEGER,
  pr_host TEXT, pr_repo TEXT, pr_number INTEGER, pr_head_repo TEXT, pr_head_ref TEXT, pr_url TEXT,
  CHECK (created_by_inser = 0 OR (base_oid IS NOT NULL AND branch IS NOT NULL)),
  CHECK (is_main = 0 OR created_by_inser = 0)
);
CREATE UNIQUE INDEX agent_worktrees_one_main ON agent_worktrees(repo_id) WHERE is_main = 1;

CREATE TABLE agent_sessions (
  id                INTEGER PRIMARY KEY,
  worktree_id       INTEGER NOT NULL REFERENCES agent_worktrees(id) ON DELETE RESTRICT,
  profile_id        TEXT NOT NULL,                   -- pas de FK : le profil peut être supprimé ; engine garde le type
  engine            TEXT NOT NULL CHECK (engine IN ('claude','codex','acp','shell')),
  mode              TEXT NOT NULL CHECK (mode IN ('chat','terminal')),
  title             TEXT NOT NULL,
  model             TEXT,
  permission        TEXT NOT NULL CHECK (permission IN ('plan','ask','auto_edits','full_access')),
  engine_session_id TEXT,                            -- UUID Claude, threadId Codex, sessionId ACP
  engine_started    INTEGER NOT NULL DEFAULT 0,
  last_state        TEXT NOT NULL DEFAULT 'closed' CHECK (last_state IN ('closed','error')),
  error             TEXT,
  seq               INTEGER NOT NULL DEFAULT 0,
  turn              INTEGER NOT NULL DEFAULT 0,
  generation        INTEGER NOT NULL DEFAULT 0,
  seen_seq          INTEGER NOT NULL DEFAULT 0,      -- unseen_turn_end = dernier TurnEnd > seen_seq
  position          INTEGER NOT NULL,
  created_at        INTEGER NOT NULL,
  last_activity     INTEGER NOT NULL,
  CHECK (engine <> 'shell' OR mode = 'terminal')
);

CREATE TABLE agent_entries (
  session_id   INTEGER NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
  seq          INTEGER NOT NULL,
  ts_ms        INTEGER NOT NULL,
  turn         INTEGER NOT NULL,
  generation   INTEGER NOT NULL,
  role         TEXT NOT NULL CHECK (role IN ('user','agent','system')),
  item_key     TEXT,
  content_json TEXT NOT NULL,                        -- Vec<Block>, sorties tronquées
  PRIMARY KEY (session_id, seq)
) WITHOUT ROWID;

CREATE TABLE agent_cards (
  id                TEXT PRIMARY KEY,
  session_id        INTEGER NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
  generation        INTEGER NOT NULL,
  turn              INTEGER NOT NULL,
  kind              TEXT NOT NULL CHECK (kind IN ('approval','question','plan')),
  engine_request_id TEXT NOT NULL,
  body_json         TEXT NOT NULL,                   -- CardBody (options, questions, plan)
  opened_seq        INTEGER NOT NULL,
  closed_seq        INTEGER,
  outcome           TEXT CHECK (outcome IN ('selected','answered','auto_allowed','cancelled','expired')),
  outcome_json      TEXT,                            -- CardOutcome (réponses secrètes masquées)
  created_at        INTEGER NOT NULL,
  resolved_at       INTEGER,
  CHECK ((outcome IS NULL) = (closed_seq IS NULL)),
  UNIQUE (session_id, generation, engine_request_id)
);
CREATE INDEX agent_cards_open ON agent_cards(session_id) WHERE outcome IS NULL;

CREATE TABLE agent_allow_rules (
  session_id  INTEGER NOT NULL REFERENCES agent_sessions(id) ON DELETE CASCADE,
  fingerprint TEXT NOT NULL,
  label       TEXT NOT NULL,
  created_at  INTEGER NOT NULL,
  PRIMARY KEY (session_id, fingerprint)
) WITHOUT ROWID;

CREATE TABLE agent_ops (
  id         INTEGER PRIMARY KEY,
  repo_id    INTEGER NOT NULL REFERENCES agent_repos(id) ON DELETE CASCADE,
  kind       TEXT NOT NULL CHECK (kind IN ('create','remove')),
  step       TEXT NOT NULL CHECK (step IN ('planned','git_done')),
  data_json  TEXT NOT NULL,                          -- chemin, branche, base_oid, branchOid
  started_at INTEGER NOT NULL
);
```

### Invariants

1. `seq` est strictement croissant par session, et `agent_sessions.seq = max(seq)` sur entrées, `opened_seq`, `closed_seq` et statuts publiés. Toute écriture liée (entrée + carte + `seq`) se fait dans **une** transaction.
2. Une carte ouverte (`outcome IS NULL`) n'existe que pour la génération courante d'une session vivante. Au démarrage d'inser, toutes passent `expired` (avec `closed_seq`), et les sessions passent `closed` (ou restent `error`).
3. `created_by_inser = 0` ⇒ jamais supprimé du disque par inser.
4. Un seul `is_main` par dépôt.
5. Aucune suppression en cascade depuis `agent_repos` ou `agent_worktrees` : les effacements sont explicites (`ON DELETE RESTRICT`), dans une transaction applicative.

### Retrait, réajout, migration

- **Retirer un dépôt** (AC-1.4) : `removed_at` est renseigné. Le dépôt et ses worktrees disparaissent de la sidebar, rien n'est effacé, ni en base ni sur le disque. Refusé si une session du dépôt est vivante.
- **Réajouter** le même `path_key` : `removed_at = NULL`. Worktrees, sessions et transcripts reviennent.
- **Oublier définitivement** (action distincte, confirmée) : effacement explicite de toutes les lignes du dépôt.
- **Échec de migration** : avant la v2, `VACUUM INTO '<base>.v1.bak'`. La v2 est appliquée dans sa transaction ; si elle échoue, la base reste en v1 intacte. inser démarre alors en **mode dégradé** : le mode Agents affiche « Migration impossible : <erreur> » et le reste de l'app fonctionne sur la v1. `store/mod.rs` distingue ce cas de `FutureVersion` et de la corruption.
- **Retour à une ancienne version** : un binaire v1 voit `user_version = 2` comme une version future et met la base de côté (`store/mod.rs` L204-224). Il faut le documenter dans les notes de version, avec la restauration possible de `<base>.v1.bak`.
- **État d'UI** (onglets, arbre de split, groupe actif) : clé `meta` `agents_ui`, JSON versionné (`v: 1`), lue et écrite par `agents_ui_load` / `agents_ui_save`, avec un parseur tolérant qui écrête à 4 volets.

## Réglages des agents (AC-3.5)

- Section **Agents** (`AgentsSection.tsx`) : une ligne par profil (Claude Code, Codex, profils ACP, commandes Terminal). Pour chacun : chemin détecté et version (`agents_detect`, avec un avertissement hors des versions testées), état de connexion (`claude auth status` JSON, `codex login status`), arguments (un par ligne, filtrés par la liste blanche), Chat ou Terminal par défaut, mode par défaut (`ask` à l'installation), table des modes ACP.
- Réglages globaux (localStorage, mécanisme existant, sans effet sur la sécurité) : méthode de fusion (`squash` par défaut), notifications, processus Chat simultanés.

## Notifications système (AC-5.5)

- `tauri-plugin-notification` v2 et la permission `notification:default`. L'envoi part de l'hôte au passage vers `awaiting_*`, ou vers `ready` avec `unseen_turn_end`, quand la fenêtre n'a pas le focus et que le réglage est actif. Une notification par passage.

## Split (AC-9.1, AC-9.2)

- `tree.ts` et `hit.ts` sont réutilisés tels quels. Le mode Agents a son `drag.ts`, sur le modèle de `editor/layout/drag.ts`.
- **Plafond de 4 volets** dans `panes.ts`. `canSplit` (`tree.ts` L334) ne borne que les dimensions minimales ; le plafond est donc appliqué par `panes.split` (refus au-delà de 4), les préréglages et `parseAgentsUi` (restauration écrêtée). Tests : déplacement du dernier onglet d'un volet, préréglage sur 4 volets existants, restauration de 5 volets.

## Réutilisation de l'UI existante

- **`store.ts`** : suppression de `SESSIONS`, `PROJECTS`, `sessionById`, `another`, `initialAgents` et `Message`. On garde `View`, `ContextTab` (sans `preview`), `navOpen`, `expanded`, `showBoard`, `setTab` et `toggleNav`.
- **`crates/inser-agents-shell/src/sidebar.rs`** : arbre `Projets › dépôt › worktree (principal en tête) › sessions` ; état vide « Ajoute un dépôt ».
- **`crates/inser-agents-shell/src/board.rs`** : une carte par worktree, selon la table de décision.
- **`crates/inser-agents-shell/src/session_panes.rs`**, **`crates/inser-agents-shell/src/context_panel.rs`** (Changements, Terminal ; « Aperçu » retiré) et **`crates/inser-app/src/shell/title_bar.rs`** (cloche) suivent.
- **Lancement et restauration** (AC-2.2, AC-3.2, AC-3.4, AC-8.1) :
  - onglet Shell (`engine = shell`) et onglet Terminal d'agent : à l'ouverture **par l'utilisateur**, `agents_terminal_open` lance d'abord `agents_detect` du profil. Si le CLI est absent ou non connecté, l'onglet affiche la carte d'indisponibilité (commande à lancer) au lieu de lancer le PTY ;
  - après un redémarrage ou un rechargement, ces onglets sont restaurés **sans processus**, avec un bouton « Relancer ». Rien ne part tout seul, même dans le volet actif.

## Flux principal

```mermaid
sequenceDiagram
    actor U as Utilisateur
    participant S as agents/store.ts
    participant A as Acteur de session
    participant E as ClaudeEngine
    participant P as claude.exe (Job)
    participant DB as store SQLite

    U->>S: message + Entrée
    S->>A: agents_send(session, texte, clientMessageId)
    A->>DB: entry user (seq n) + statut starting (seq n+1)
    A-->>S: Event n, Event n+1
    A->>E: open (génération g, --session-id ou --resume)
    E->>P: création suspendue, Job, reprise, initialize, user
    P-->>E: system/init, stream_event, assistant
    E-->>A: Ready, Chunk, Entry (g)
    A->>DB: entries (seq n+2…)
    A-->>S: Chunk, Event
    P-->>E: control_request can_use_tool
    E-->>A: Request (g, request_id)
    A->>DB: carte ouverte + statut awaiting_approval
    A-->>S: Event CardOpened, Event Status
    U->>S: Autoriser une fois
    S->>A: agents_answer(cardId, option)
    A->>DB: UPDATE … WHERE outcome IS NULL
    A->>E: respond, puis control_response allow
    P-->>E: tool_result, assistant, result
    E-->>A: Entry, TurnEnded (g)
    A->>DB: entries, turn_end, statut ready
    A-->>S: Event CardClosed, Entries, Status
```

## Alternatives considérées

| Option | Pourquoi écartée |
|--------|------------------|
| **PTY brut avec analyse** de la sortie du TUI | Fragile (ANSI, versions), aucun événement structuré. Gardé seulement pour l'onglet Terminal, sans analyse. |
| **Tout en ACP** (Claude et Codex via `claude-agent-acp` / `codex-acp`) | Dépendance Node à l'exécution, couche de plus. L'adaptateur Claude (0.113.0) passe par l'Agent SDK 0.3.331, qui relance lui-même le CLI. On perdrait le sandbox et les décisions fines de Codex, le `structuredPatch` et la reprise par id. **Retenu à la place :** contrat au vocabulaire ACP + moteur ACP générique pour les autres agents. |
| **SDK `agent-client-protocol`** pour le moteur ACP | Voir « Choix pour ACP » : exécuteur non tokio, lancement de processus hors Job, modèle d'acteurs en double. |
| **termorcharness maintenant** | Décidé hors v1 (spec). Il se branchera comme `AgentEngine`. |
| Claude via l'**Agent SDK** TypeScript dans le webview | Sidecar Node ; processus liés au webview. |
| Un `codex app-server` **par session** | Isolation plus simple, mais chaque instance relance ses serveurs MCP (`node`). Un plantage partagé est rattrapé par `thread/resume`. Pourra être revu si R10 pèse. |
| Transcript **dans les fichiers des CLI** seulement | Formats internes et changeants ; restauration fragile. |
| Worktrees **dans le dépôt** | Pollueraient `git status`. |
| **Diff contre la base de fusion** par défaut (v1 du design) | Base mouvante, contraire à la lettre de l'AC-7.1. `base_oid` par défaut, base de fusion seulement si la branche a été rebasée, avec un bandeau. |
| **Job Object affecté après le lancement** | Fenêtre de course : un petit-enfant créé avant l'affectation s'échappe. L'affectation avant exécution est faisable dans les deux cas (A.15). |
| **Mettre inser lui-même dans un Job** (héritage automatique) | Tuerait aussi les programmes lancés « détachés » (éditeur externe, navigateur), et ne permet pas d'arrêter **une** session. |
| Transmettre les **suggestions de permission** des CLI pour « Toujours » | Elles élargissent la portée et peuvent écrire des règles persistantes (A.11 : `destination: localSettings`). |

## Risques et parades

| # | Risque | Impact | Parade |
|---|--------|--------|--------|
| R1 | **Versions des CLI** : protocoles qui évoluent (`app-server` et `requestUserInput` marqués expérimentaux, `collaborationMode` sous `experimentalApi`) | Élevé | `agents_detect` avertit hors des versions testées (Claude 2.1.x, Codex 0.172.x). Fixtures JSONL des essais en tests de non-régression. Types Codex régénérables (`generate-ts --experimental`). Méthodes legacy (`execCommandApproval`, `applyPatchApproval`) gérées en repli. |
| R2 | **Processus orphelins** | Élevé | Job Objects affectés avant exécution (A.15), arrêt ordonné, `shutdown` avant fermeture du store. Test manuel : tuer inser dans le gestionnaire des tâches et vérifier l'absence de `claude.exe` / `codex.exe` / `node.exe`. |
| R3 | **Exécution via le webview** | Élevé | Identifiants seulement, profils en Rust, arguments en liste blanche, confiance du dépôt et du profil, CSP. |
| R4 | **Coût / quota** | Moyen | Rien n'est relancé au démarrage, plafond de processus, inactivité, Stop toujours visible. |
| R5 | **Encodage Windows** : `U+FFFD` déjà dans le JSON de Codex (A.12), la perte a lieu chez Codex | Faible | Limite documentée. Fixture `codex_readonly2.log` conservée. Aucun repli côté inser possible. |
| R6 | Codex écrit parfois par PowerShell plutôt que par `apply_patch` | Moyen | Carte de commande complète. `+/−` du tour dans l'onglet Diff. |
| R7 | **Claude Plan = politique du CLI, pas un sandbox** ; le plan est écrit sous `~/.claude/plans` (hors worktree) | Moyen | Refus par l'hôte de toute demande hors question / plan en Plan. Infobulle « Plan Claude : lecture seule appliquée par Claude Code ». Pour Codex, sandbox OS vérifié. |
| R8 | **Chemins longs** Windows | Moyen | Noms ≤ 40 caractères ; avertissement si `core.longpaths` est inactif. |
| R9 | **Taille de la base** | Faible | Budgets, pagination, suppression explicite. |
| R10 | **Plantage du serveur Codex partagé** | Moyen | Superviseur, `error` puis `thread/resume`. Relance du serveur aussi en dernier recours d'un arrêt de worktree. |
| R11 | Les CLI chargent la **configuration de l'utilisateur et du dépôt** (hooks, MCP, plugins) | Moyen | Dialogue de confiance par empreinte. `--safe-mode` (Claude) disponible dans la liste blanche. |
| R12 | **Trame > 8 Mio** contenant une requête serveur | Faible | Requête sans réponse : le délai d'`interrupting` puis l'arrêt forcé débloquent la session. |
| R13 | **`decline` Codex hors `availableDecisions`** : accepté en 0.172, peut-être refusé plus tard | Moyen | Repli `cancel` sur erreur, avec une `Notice`. Fixture de non-régression. |
| R14 | **ConPTY maison** (`conpty_job.rs`) : redimensionnement, encodage, fin de flux à réécrire face à `portable-pty` | Moyen | Limité aux PTY du mode Agents en v1. Prototype C réussi. Tests repris de `local_pty.rs` (aller-retour, redimensionnement, kill). |
| R15 | **Moteur ACP non essayé avec un vrai agent** (téléchargement npm non autorisé dans ce cadre) | Moyen | Sonde prête (`spike/v2/acp_probe.py`), à lancer avec l'accord de l'utilisateur. Types tirés de la crate de schéma officielle. Premier essai en tête de l'implémentation ACP. |
| R16 | **CSP** qui casse un mode existant | Moyen | Tâche à part, passage sur tous les modes, `devCsp` pour Vite. |

## Stratégie de test

- **Unitaires Rust** :
  - `claude.rs`, `codex.rs`, `acp.rs` : rejouer les **fixtures** de `spike/v2/out/` (chemins anonymisés) et vérifier la suite d'`EngineEvent` : `itemKey`, cartes typées, `deny` / `interrupt`, `control_cancel_request`, `declined`, `requestUserInput`, `turn/interrupt`, id de requête 0, `ModeChanged` après `ExitPlanMode` ;
  - sérialisation des réponses (`control_response`, `decision`, `answers`, `outcome`) ;
  - `jsonl.rs` / `jsonrpc.rs` : lignes coupées, UTF-8 coupé, trame > 8 Mio, JSON invalide, requête inconnue → `-32601` ;
  - `always.rs` : empreintes ; une suggestion de CLI n'est jamais renvoyée ;
  - worktrees : validation (noms réservés, jonctions, `..`), parsing `--porcelain`, `numstat -z`, `gh pr view` (CheckRun / StatusContext, valeurs inconnues), `derive.prState` ;
  - migration v1 → v2 sur une base v1 réelle, échec simulé de la v2 → v1 intacte et mode dégradé.
- **Intégration Rust** :
  - `AgentHost` avec `FakeEngine` : concurrence (double `agents_answer` → une seule écriture, carte d'une génération dépassée → `Expired`, fin de tour tardive ignorée, deux cartes ouvertes puis une fermée → reste `awaiting_*`), `agents_attach` pendant une carte et pendant une fin de tour, `Resync` sur file pleine, gel puis arrêt ordonné ;
  - faux CLI (exemple `fake_agent`, sur le modèle de `examples/fake_lsp.rs`) en stream-json et en ACP : lancement, approbation, Stop, mort avec code 0 pendant un tour → `error` ;
  - `job.rs` / `conpty_job.rs` (Windows) : le scénario du prototype A.15 en test (`cmd /c powershell` tué par la fermeture du Job, création suspendue et ConPTY) ;
  - worktrees sur dépôts temporaires : branche existante non extraite → conflit, double création concurrente (verrou), crash simulé entre `planned` et `git_done` → reprise, suppression après déplacement de la branche → refus, `update-ref -d` conditionnel.
- **Frontend (bun test)** : `transcript.ts` (curseurs, trous, fusion `tool_call_update`, aperçus), `derive.ts` (table de décision complète, `unseen_turn_end`), `panes.ts` (plafond 4), parseur `agents_ui`.
- **Manuel / E2E Windows** (Claude haiku, Codex `gpt-6-luna`) : parcours des AC, plus la matrice ligne à ligne, le rechargement du webview pendant une carte, la mort d'inser (aucun orphelin, `.cmd` compris), et la fusion avec un head changé (refus de `--match-head-commit`).

## Ce qui reste valable pour la façade termorcharness

Avec termorcharness comme moteur, tout ce qui concerne les CLI (stream-json Claude, `app-server` Codex, ACP, matrice moteur × mode, cartes typées par moteur, budgets de trames) passe côté harness. Le reste de ce design ne dépend pas du moteur et sera repris :

- **Worktrees, onglets et split** : modèle Orca (une tâche = un worktree, des onglets Chat / Terminal / Diff), plafond de 4 volets, réutilisation de `tree.ts` et `hit.ts`. Les worktrees eux-mêmes sont créés par termorcharness ; inser garde leur présentation et le Terminal du worktree.
- **Board** : table de décision par worktree, classement exclusif des PR (`derive.prState`), `unseen_turn_end`. termorcharness ne connaît que `starting` / `running` / `idle` / `failed` / `closed` : « en revue » et « prêt à merger » restent dérivés côté inser.
- **Diff et PR via `gh`** : identité stable de PR, `--match-head-commit`, polling avec jeton de fraîcheur, `MergeDiff.tsx`. termorcharness fournit les changements (`harness_changes`) et la publication d'une branche (`harness_publish_changes`) ; la PR reste à inser.
- **Persistance de l'UI** : onglets, volets et sélection (`agents_ui`) dans le store SQLite d'inser ; le transcript, lui, vient du journal de termorcharness (`harness_transcript`).
- **Notifications système** : passage vers une carte ouverte ou une fin de tour non vue, fenêtre sans focus.
- **Sécurité** : CSP stricte, contenu d'agent rendu par `crates/inser-editor/src/views/preview_view.rs` sans HTML, liens classés, le frontend ne passe que des identifiants.
- **Gestion des processus Windows** : Job Object avec `KILL_ON_JOB_CLOSE`, affectation avant exécution (A.15), arrêt borné, appliqués au **binaire intermédiaire** qui embarquera `termorcharness-host`.

## Réponses à la revue Codex

Chaque point a été vérifié contre le code et, quand c'était possible, par un prototype.

| # | Point | Vérification | Décision | Section |
|---|---|---|---|---|
| B1 | Modes / consentement : suggestions qui élargissent, clé `(outil, chemin)`, lecture seule non prouvée, Refuser → `cancel` | **Confirmé** : la suggestion Bash écrit une règle `localSettings` (A.11) ; `decline` fonctionne (A.12) ; Codex read-only bloque bien (A.12). | **Traité** : matrice vérifiée, suggestions jamais transmises, empreintes, Refuser = `decline`. **Rejeté en partie** : la portée « fichier » pour les éditions est gardée, mais **nommée** sur le bouton (« toute modification de ce fichier »). Une empreinte du contenu exact rendrait « Toujours » inutile pour des éditions, qui diffèrent toujours. L'AC-5.3 dit « même action » : un fichier nommé en est une lecture explicite, pas un consentement élargi en silence. | Matrice ; Permissions |
| B2 | Questions et plans typés ; AC-5.4 | **Confirmé** : `answers` indexées par id (A.13), pas de demande de plan Codex. | **Traité** : cartes `approval` / `question` / `plan`. **Proposition de révision de l'AC-5.4** dans la spec. | Cartes typées ; spec |
| B3 | Courses envoi / réponse / interruption | **Confirmé** sur le design v1 (`Waiting` ambigu, pas de génération). | **Traité** : acteur, génération, `turnId`, `requestId`, états distincts, idempotence, stdin, requêtes inconnues, superviseur Codex. | Contrat d'état |
| B4 | Snapshot et réabonnement | **Confirmé**. | **Traité** : `agents_attach` atomique, `seq` pour entrées, statut et cartes, `Resync`. | Snapshot et abonnement |
| B5 | Arrêt Windows | **Confirmé** dans le code : `LocalProcess::kill()` ne fait que `notify_one` (`local_process.rs` L234-235) ; PTY par `portable-pty` (`local_pty.rs` L79-116) sans Job ; `shutdown` synchrone qui ferme le store (`commands.rs` L333-354). | **Traité** et prototypé (A.15 : affectation suspendue, ConPTY + `JOB_LIST`) ; arrêt ordonné. | Gestion des processus |
| B6 | Worktrees : OID après création, branche non extraite, identité, bail du principal | **Confirmé** sur le design v1. | **Traité** : OID avant, verrou, journal, `git_admin_dir`, jeton, `update-ref -d` conditionnel, bail au démarrage effectif. | Worktrees |
| B7 | Primitive d'exécution trop large, confiance, Markdown, CSP | **Confirmé** pour `terminal_spawn(command)` et `csp: null`. **Partiellement inexact** pour le Markdown : le rendu existant (`features/preview/MarkdownNodes.tsx`) n'injecte déjà aucun HTML et classe les liens. Le design v1 ne le disait pas ; il suffit de le réutiliser. | **Traité** : identifiants seulement, liste blanche, confiance par empreinte, CSP. | Sécurité |
| B8 | PR : identité, `--match-head-commit`, `MERGED` | **Confirmé** (`--match-head-commit` présent dans gh 2.102 ; pas de champ « merge queue », `autoMergeRequest` sert d'indice). | **Traité**. | PR et Board |
| I1 | Corrélation des flux, reprise, sortie code 0 | **Confirmé**. | **Traité** : `itemKey`, `tool_call_update`, outils incomplets, délai d'interruption, contrôle avant prompt (vérifié), reprise impossible, code 0. | Corrélation ; Claude |
| I2 | Contrat SQLite, cascades, migration | **Confirmé** : la v1 du design effaçait en cascade au retrait ; un binaire v1 met de côté une base v2 (`store/mod.rs` L204-224). | **Traité** : DDL, invariants, retrait doux, sauvegarde, mode dégradé, `agents_ui` par IPC. | Modèle de données |
| I3 | États du Board | **Confirmé** : le Board rend une carte par session (`crates/inser-agents-shell/src/board.rs` L13-15). | **Traité** : classement exclusif des PR, table de décision, `unseen_turn_end`, jeton de fraîcheur. | PR et Board |
| I4 | Base du diff, cible de PR, push | **Confirmé** : `git_push` fait `git push` nu avec un amont et prend le premier remote à défaut d'`origin` (`git/mod.rs` L418-446) ; `stage_all` + `commit` séparés. | **Traité** : `base_oid`, remote résolu, refspec explicite, commit en une opération sous verrou. | Diff, commit et push |
| I5 | Diff → Editor | **Confirmé** : `DiffView({ tab, group })` (`crates/inser-editor/src/views/diff_view.rs` L43). | **Traité** : `MergeDiff.tsx`, lecture des deux côtés en Rust, `oldPath`, états `absent` / `binary` / `tooLarge` / `error`. | Diff |
| I6 | Budgets et données sensibles | **Confirmé**. | **Traité** : table des budgets, expurgation, secrets non persistés. | Budgets |
| I7 | Lancement et restauration implicites | **Confirmé** : la v1 du design « relançait à l'affichage ». | **Traité** : détection avant PTY, bouton « Relancer », rien d'automatique, `shell` dans le contrat. | Réutilisation de l'UI |
| m1 | Plafond de 4 volets | **Confirmé** : `canSplit` ne borne que les dimensions. | **Traité** dans `panes.ts` et la restauration. | Split |
| m2 | Repli d'encodage trop tardif | **Confirmé** par l'essai : `U+FFFD` déjà dans le JSON de Codex. | **Traité** : repli abandonné, limite documentée. | R5 |

Points de la revue **rejetés** : aucun en entier. Une partie de B1 (portée « fichier » gardée, mais nommée), et le constat Markdown de B7 (déjà couvert par le code existant).

## Annexe A - Essais réels (Windows 11 build 26300, 2026-11-29)

Scripts et journaux : `scratchpad/spike/` (A.1 à A.8) et `scratchpad/spike/v2/` (A.9 à A.16), avec `out/*.log` pour chaque scénario. Les extraits sont abrégés (`…`), et les chemins raccourcis.

### A.1 Versions et outils

`claude` 2.1.330, `codex-cli` 0.172.0, `gh` 2.102.0, git for Windows, Node 24.19.0 / npx 11.17.0, cargo 1.99.1. `claude auth status` rend du JSON (`"loggedIn": true`), `codex login status` rend « Logged in using ChatGPT ».

### A.2 à A.8 (essais de la v1, inchangés)

- **A.2** Claude, un tour avec approbation : `--permission-prompt-tool stdio` accepté ; `can_use_tool` → `allow` + `updatedInput` → fichier créé.
- **A.3** `stream_event` suit l'API Messages (`message_start`, `content_block_start|delta|stop`, `message_delta`, `message_stop`).
- **A.4** `--resume <id>` : même `session_id`, contexte conservé.
- **A.5** `control_request interrupt` → `success { still_queued: [] }`, `[Request interrupted by user]`, `result error_during_execution / aborted_streaming` ; code 1 à la fermeture de stdin.
- **A.6** Codex `app-server`, `untrusted` + `read-only` : première requête serveur d'id 0, approbation acceptée mais écriture bloquée par le sandbox.
- **A.7** Codex `thread/resume` dans un autre processus, `workspace-write` : fil repris, fichier créé.
- **A.8** (était « non essayé ») : couvert par A.11 à A.14, sauf le moteur ACP (A.16).

### A.9 Prototypes v2 : commandes

```text
python spike/v2/claude_perm.py  deny | deny_int | always | ask | plan        (claude --model haiku)
python spike/v2/claude_more.py  ask_bypass | bash_sugg | setmode | int_pending | plan_write
python spike/v2/codex_perm.py   edit_untrusted | edit_untrusted2 | edit_onreq | readonly | readonly2
                                | question | question_full | plan_codex | interrupt   (gpt-6-luna)
cargo build --offline && target/debug/jobobj.exe                            (spike/v2/jobobj, windows-sys 0.61.2)
```

### A.10 Claude : forme exacte de `can_use_tool`

Clés pour un outil d'action : `description`, `display_name`, `input`, `permission_suggestions`, `subtype`, `tool_name`, `tool_use_id` (plus `blocked_path` pour Bash hors répertoire). Pour `AskUserQuestion` / `ExitPlanMode` : `display_name`, `input`, `requires_user_interaction: true`, `tool_name`, `tool_use_id` (pas de suggestions).

```jsonc
<<< {"type":"control_request","request_id":"4040e64e-…","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"mkdir newdir","description":"Create directory named newdir"},
     "permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"mkdir newdir *"}],"behavior":"allow","destination":"localSettings"},
                               {"type":"addDirectories","directories":["…\\work-claude-bash_sugg"],"destination":"session"},
                               {"type":"setMode","mode":"acceptEdits","destination":"session"}],"blocked_path":"…\\newdir","tool_use_id":"toolu_…"}}
```

`git status` en `manual` : exécuté **sans** demande (lecture seule reconnue).

### A.11 Claude : refuser, annuler le tour, Toujours, question, plan, mode

- **Refuser** (`deny`, `interrupt:false`) : le tour continue, et le modèle répond `REFUSED_OK`.
  ```jsonc
  >>> {"type":"control_response","response":{"subtype":"success","request_id":"e1ac…","response":{"behavior":"deny","message":"…","interrupt":false}}}
  <<< {"type":"user",…"tool_result","content":"…","is_error":true…,"tool_result_meta":[{"non_execution_kind":"permission-rule","permission_decision":{"decision":"reject","source":"user_reject"}}]}
  <<< {"type":"result","subtype":"success","terminal_reason":"completed",…}
  ```
- **Annuler le tour** (`deny`, `interrupt:true`) : arrêt immédiat, code de sortie 1 à la fermeture.
  ```jsonc
  <<< {"type":"user",…"content":"The user doesn't want to proceed with this tool use. … STOP what you are doing…","is_error":true…,"tool_result_meta":[{"non_execution_kind":"user-rejected"}]}
  <<< {"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_tools",…}
  ```
- **Interruption pendant une demande ouverte** : `control_cancel_request` est émis pour la demande, l'outil est rejeté, et le tour suivant fonctionne (`STILL_ALIVE`).
  ```jsonc
  >>> {"type":"control_request","request_id":"int-1","request":{"subtype":"interrupt"}}
  <<< {"type":"control_cancel_request","request_id":"66f6c017-…"}
  <<< {"type":"control_response","response":{"subtype":"success","request_id":"int-1","response":{"still_queued":[]}}}
  ```
- **Transmettre la suggestion** `setMode acceptEdits` (scénario `always`) fait passer **toute la session** en `acceptEdits` (`system/status permissionMode: "acceptEdits"`) : `b.txt` est ensuite créé sans demande. C'est l'élargissement signalé par la revue.
- **Question** (`AskUserQuestion`), y compris en `bypassPermissions` :
  ```jsonc
  <<< {"type":"control_request",…{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[{"question":"Which color do you prefer?","header":"Color","options":[{"label":"rouge",…},{"label":"bleu",…}],"multiSelect":false}]},"requires_user_interaction":true,…}}
  >>> {…"response":{"behavior":"allow","updatedInput":{"questions":[…],"answers":{"Which color do you prefer?":"bleu"}}}}
  <<< {"type":"user",…"tool_result","content":"Your questions have been answered: \"Which color do you prefer?\"=\"bleu\". …"}
  ```
- **Plan** (`--permission-mode plan`) : le plan est écrit sans demande dans `~/.claude/plans/<nom>.md`. `ExitPlanMode` arrive par `can_use_tool` (`input.plan`, `input.planFilePath`). `deny` + `message` → le modèle re-propose. `allow` → `system/status permissionMode: "default"`, puis l'écriture du fichier **redemande** une autorisation (`can_use_tool Write`). Prié d'écrire directement en Plan (`plan_write`), le modèle n'a tenté aucune écriture et a présenté un plan.
- **`set_permission_mode` / `set_model`** en cours de session :
  ```jsonc
  >>> {"type":"control_request","request_id":"sm-1","request":{"subtype":"set_permission_mode","mode":"acceptEdits"}}
  <<< {"type":"control_response","response":{"subtype":"success","request_id":"sm-1","response":{"mode":"acceptEdits"}}}
  >>> {"type":"control_request","request_id":"md-1","request":{"subtype":"set_model","model":"haiku"}}
  <<< {"type":"control_response","response":{"subtype":"success","request_id":"md-1","response":{"model":"claude-haiku-5-5"}}}
  ```
  Le `Write` suivant n'a pas été demandé.

*Note : dans `claude_perm.py`, les messages accentués envoyés au CLI sont mal encodés (`refusÃ©`). C'est un artefact du script, réenregistré par PowerShell en ANSI, pas du CLI.*

### A.12 Codex : édition native, `decline`, Éditions auto, lecture seule

- **`untrusted` + `workspace-write`**, Refuser : une lecture (`Get-Content`) demande déjà une approbation. `availableDecisions = ["accept", {"acceptWithExecpolicyAmendment": …}, "cancel"]`. `decline`, **absent de la liste**, est accepté : l'élément passe `declined` et le tour continue (« REFUSED »).
- **Édition native** (`edit_untrusted2`) : `fileChange` annoncé par `item/started` (avec le diff), puis demande d'approbation sans `availableDecisions` :
  ```jsonc
  <<< {"method":"item/started","params":{"item":{"type":"fileChange","id":"exec-49d9…","changes":[{"path":"…\\note.txt","kind":{"type":"update","move_path":null},"diff":"@@ -1,2 +1,2 @@\n alpha\r\n-beta\r\n+gamma\r\n"}],"status":"inProgress"}…}}
  <<< {"method":"item/fileChange/requestApproval","id":1,"params":{"threadId":"…","turnId":"…","itemId":"exec-49d9…","startedAtMs":…,"reason":null,"grantRoot":null}}
  >>> {"id":1,"result":{"decision":"accept"}}
  ```
  Fichier modifié (`alpha\ngamma\n`).
- **`on-request` + `workspace-write`** (Éditions auto) : lecture et `fileChange` **sans aucune demande**, fichier modifié.
- **`never` + `read-only`** (Plan) : écriture refusée par le sandbox, fichier intact.
  ```jsonc
  <<< {…"type":"commandExecution",…"status":"failed",…"aggregatedOutput":"Set-Content : L'acc�s au chemin d'acc�s '…\\note.txt' est refus�. …"}
  ```
  Les `�` sont **dans le JSON émis par Codex** (R5).

### A.13 Codex : questions (`requestUserInput`) et mode Plan

Avec `initialize.capabilities.experimentalApi = true` et `turn/start.collaborationMode = {"mode":"plan","settings":{"model":"gpt-6-luna","reasoning_effort":null,"developer_instructions":null}}`, en `never` + `read-only` comme en `on-request` + `read-only` :

```jsonc
<<< {"method":"item/tool/requestUserInput","id":0,"params":{"threadId":"…","turnId":"…","itemId":"call_6464…","questions":[{"id":"color_choice","header":"Couleur","question":"Quelle couleur préférez-vous ?","isOther":true,"isSecret":false,"options":[{"label":"rouge","description":"Choisir rouge."},{"label":"bleu","description":"Choisir bleu."}]}],"isBlocking":true,"autoResolutionMs":null}}
>>> {"id":0,"result":{"answers":{"color_choice":{"answers":["bleu"]}}}}
<<< {"method":"serverRequest/resolved","params":{"threadId":"…","requestId":0}}
<<< … "text":"COLOR=bleu","phase":"final_answer" …
```

Hors mode Plan (`never` + `danger-full-access`, `experimentalApi`), l'outil n'existe pas : le modèle répond `NO_TOOL`. En Plan, une demande de plan (`plan_codex`) a lancé une lecture du dossier dans le sandbox, puis **terminé le tour** avec le plan en message final. Aucune requête de validation n'arrive.

### A.14 Codex : interruption

```jsonc
>>> {"id":4,"method":"turn/interrupt","params":{"threadId":"01a228d6-d14b-…","turnId":"01a228d6-d2bb-…"}}
<<< {"id":4,"result":{}}
<<< {"method":"turn/completed","params":{"threadId":"…","turn":{"id":"01a228d6-d2bb-…","status":"interrupted","durationMs":5397,…}}}
```

### A.15 Job Object affecté avant exécution (Rust, `spike/v2/jobobj`)

Chaque cas lance `cmd.exe /d /c powershell.exe -NoProfile -Command "$PID | Out-File …; Start-Sleep 60"`, lit le PID du petit-enfant `powershell`, ferme le handle du Job (`KILL_ON_JOB_CLOSE`) et attend sa mort.

```text
[A] AssignProcessToJobObject (suspendu) = true                      CreateProcessW(CREATE_SUSPENDED) puis ResumeThread
[A] petit-enfant powershell pid=19056 vivant=true dans_le_job=true
[A] job fermé -> powershell mort=true en 7.3766ms ; cmd mort=true
[D] AssignProcessToJobObject (suspendu, std::Command) = true        creation_flags(CREATE_SUSPENDED) + Toolhelp32
[D] threads repris = 1
[D] petit-enfant powershell pid=9564 vivant=true dans_le_job=true
[D] job fermé -> powershell mort=true en 8.5132ms ; cmd mort=true
[C] CreateProcessW ConPTY + JOB_LIST = true (err 0)                  CreatePseudoConsole + {PSEUDOCONSOLE, JOB_LIST}
[C] cmd.exe dans le job dès la création = true
[C] petit-enfant powershell pid=27820 vivant=true dans_le_job=true
[C] job fermé -> powershell mort=true en 6.6439ms ; cmd mort=true
```

Le cas B (`std::process::Command::raw_attribute(PROC_THREAD_ATTRIBUTE_JOB_LIST)`) ne compile pas en Rust 1.99 (`no method named raw_attribute` : API instable). `portable-pty` 0.9 : `CreateProcessW` à drapeaux fixes (`src/win/psuedocon.rs` L139-145), aucun point d'accroche. D'où `conpty_job.rs`.

### A.16 Agent ACP réel : non exécuté

- Paquet actuel : **`@agentclientprotocol/claude-agent-acp` 0.113.0** (dépend de `@agentclientprotocol/sdk` 2.12.0 et `@anthropic-ai/claude-agent-sdk` 0.3.331). `@zed-industries/claude-code-acp` et `@zed-industries/claude-agent-acp` sont dépréciés au profit de ce nom. `@zed-industries/codex-acp` est remplacé par `@agentclientprotocol/codex-acp` (`npm view`).
- `npx -y …` **télécharge et exécute** un paquet : ce n'est pas fait sans l'accord explicite de l'utilisateur. La sonde est prête : `python spike/v2/acp_probe.py npx -y @agentclientprotocol/claude-agent-acp@0.113.0` (`initialize` v1 → `session/new` → `session/prompt`, première option `allow_once` sur `session/request_permission`, `-32601` pour `fs/*` et `terminal/*`).
- Méthodes et énumérations relevées dans la crate `agent-client-protocol-schema` 1.22.0 (`src/v1`) : `initialize`, `session/new|load|resume|prompt|cancel|set_mode|request_permission`, `fs/read_text_file`, `terminal/*`, `elicitation/create` ; `SessionUpdate` = `user_message_chunk`, `agent_message_chunk`, `agent_thought_chunk`, `tool_call`, `tool_call_update`, `plan`, `available_commands_update`, `current_mode_update`… ; `PermissionOptionKind` = `allow_once | allow_always | reject_once | reject_always` ; `ToolCallStatus` = `pending | in_progress | completed | failed` ; `StopReason` = `end_turn | max_tokens | max_turn_requests | refusal | cancelled` ; `ProtocolVersion::LATEST = 1`.
- Risque R15.
