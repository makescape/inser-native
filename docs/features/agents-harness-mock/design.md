# Design technique - Mode Agents sur un mock du contrat du harness (ex-termorcharness)

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4), que le mock simule par défaut ; `INSER_MOCK_RPC_PROTOCOL=2` reprend les noms historiques. Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Slug :** agents-harness-mock
- **Date :** 2026-11-29
- **Statut :** Approuvé (2026-11-29, décision de l'utilisateur)
- **Spec :** [spec.md](spec.md)
- **Feature en pause :** [agents-reels](../agents-reels/design.md) (voir sa section « Ce qui reste valable pour la façade termorcharness »)

## Vue d'ensemble

Trois idées :

1. **Le contrat est celui de termorcharness, mot pour mot.** `contract.ts` recopie en TypeScript les types de `host/termorcharness-rpc` (`TaskState`, `TaskView`, `Changes`, `FileChange`, `DiffLine`) et l'enum `Update` de `host/termorcharness-host/src/hub.rs` (`entries`, `delta`, `status`, `card`, `cardClosed`). Rien n'y est ajouté pour les besoins d'inser.
2. **Une interface, deux implémentations.** L'UI et le store ne voient que `HarnessClient` (`client.ts`), obtenu par `getHarnessClient()`. Aujourd'hui `MockHarness` (`mock.ts`) ; demain `TauriHarness`, qui relaiera un binaire intermédiaire embarquant `termorcharness-host`.
3. **Ce qu'inser montre en plus est dérivé.** État d'affichage, colonnes du Board, titre, regroupement par dépôt, ancienneté : calculés dans `derive.ts` (pur) à partir de l'état termorcharness, jamais stockés dans le contrat.

## Analyse d'impact

| Zone | Fichiers / modules | Changement |
|------|--------------------|------------|
| Contrat | `crates/inser-agents/src/harness/contract.rs` | Nouveau : types termorcharness en TS |
| Client | `crates/inser-agents/src/harness/client.rs` | Nouveau : interface `HarnessClient`, `getHarnessClient` / `setHarnessClient` |
| Mock | `crates/inser-agents/src/harness/mock/` | Nouveau : `MockHarness`, scénarios, horloge injectable |
| Store | `crates/inser-agents/src/store/` | Modifié : `SESSIONS` / `PROJECTS` figés remplacés par un état alimenté par le client |
| Projection | `crates/inser-agents/src/derive.rs` | Nouveau : état d'affichage, colonnes, titre, dépôts, arbre des changements (pur, testé) |
| UI | `crates/inser-agents-shell/src/sidebar.rs`, `crates/inser-agents-shell/src/board.rs`, `crates/inser-agents-shell/src/session_panes.rs`, `crates/inser-agents-shell/src/context_panel.rs`, `status.tsx`, `crates/inser-agents-shell/src/view.rs`, `NewTaskDialog.tsx` (nouveau), `crates/inser-app/src/shell/title_bar.rs` (bouton « + Tâche ») | Modifiés : lecture du nouveau store, compositeur, cartes, Stop, création de tâche |
| Rust | `src-tauri/` | Aucun |

## Architecture

```mermaid
flowchart LR
    ui["UI Agents<br/>Sidebar, Board, SessionPanes, ContextPanel"] --> store["store.ts<br/>(zustand)"]
    store -->|"getHarnessClient()"| client["HarnessClient<br/>client.ts"]
    client -->|"aujourd'hui"| mock["MockHarness<br/>mock.ts"]
    mock --> scen["Scénarios<br/>et horloge simulée"]
    client -.->|"demain"| tauri["TauriHarness"]
    tauri -.->|"invoke + ipc::Channel"| bin["Binaire intermédiaire<br/>(Rust)"]
    bin -.->|"lignes JSON sur stdio"| host["termorcharness-host"]
    host -.-> engines["Moteurs et noyau run_code"]

    classDef new fill:#d4f8d4,stroke:#2e7d32
    class client,mock,scen,store new
```

Les traits pleins existent dans cette feature ; les pointillés sont la feuille de route.

## Composants

- **`contract.ts`** : types purs, sans logique. `TaskState = "starting" | "running" | "idle" | "failed" | "closed"`, `TaskView { taskId, repo, engine, account?, instance, isolation?, state, error }`, `Update` (union discriminée par `type`), `Card { id, taskId, turn, kind, name, summary, input, groupable, taint? }`, `Entry { v, seq, tsMs, turn?, role, message?, content: Block[] }`, `Changes`, `FileChange`, `DiffLine`. Les paramètres d'appel suivent `rpc.rs` : `harness_start { taskId, repo, engine, placement, permissionMode, … }`, `harness_send { taskId, … }`, `harness_answer { cardId, decision, scope }`.
- **`client.ts`** : une méthode typée par appel RPC, paramètres tels quels :
  `start(StartCall): Promise<TaskView>`, `send(SendCall): Promise<void>`, `answer({ cardId, decision: "allow" | "deny", scope: "once" | "turn" | "task" }): Promise<void>`, `interrupt(TaskCall): Promise<boolean>`, `stop(TaskCall): Promise<boolean>`, `close(TaskCall): Promise<void>`, `resume(ResumeCall): Promise<TaskView>`, `transcript(TaskCall): Promise<Entry[]>`, `changes(TaskCall): Promise<Changes>`, `engines(): Promise<EngineDescriptor[]>`, `models(ModelsCall): Promise<ModelInfo[]>`, et pour les réglages (v0.2.2) `engineAccounts`, `addEngineAccount`, `renameEngineAccount`, `removeEngineAccount`, `account`, `login`, `loginUrl`, `loginCode`, `loginCancel`, `logout`, `engineMaintenance`, `installEngine`, `cancelInstall`, `updateEngine`, `providerInstances`, `addProviderInstance`, `updateProviderInstance`, `removeProviderInstance`, `addProviderEndpoint`, `mcpServers`, `addMcpServer`, `removeMcpServer`, `enableMcpServer`, `probeMcpServer`, `enginePlaces`, `setEngineLimit`, `budgetPool`, `setBudget`, `trustedProjects`, `projectTrust`, `trustProject`, `distrustProject`, `flags`, `setFlag`, `quotaFallbacks`, `saveQuotaFallbacks`, `schedules`, `saveSchedules`, `secretIdentities`, `saveSecretIdentities`, `setSecretValue`, `removeSecretValue` (voir la table de correspondance), `subscribe(onUpdate): Promise<{ snapshot: { tasks, cards }, unsubscribe }>`. Il n'y a pas de `harness_status` : le snapshot de `subscribe` est la seule liste des tâches. Erreurs : promesse rejetée (`Error`, message = `Response.error`). `getHarnessClient()` rend l'instance installée, `MockHarness` par défaut ; `setHarnessClient()` sert aux tests et, plus tard, au démarrage de `TauriHarness`.
- **`mock.ts`** : `MockHarness` tient en mémoire, par tâche, le transcript (`seq` global croissant), l'état, la carte ouverte et les changements. Un tour est une liste d'étapes (`reasoning`, `say`, `notice`, `cell`) jouées par minuteries annulables ; options `speed`, `instant` (délais nuls, `settled()` pour attendre), `seed`, `fixtures` (six tâches de démonstration, quatre projets avec leurs déclarations et décisions de confiance), `live`, `flagsFile` / `flagsEnv` / `onFlagsFile` (`flags.json` et `TERMORCHARNESS_FLAGS` de la machine simulée ; `index.ts` garde le fichier dans localStorage sous `inser.mock.flags.json` pour qu'un rechargement vaille un redémarrage, et lit `inser.mock.TERMORCHARNESS_FLAGS` pour simuler la variable). Les modules expérimentaux (relais de quota, planifications, identités de secrets) ont leurs règles dans `crates/inser-agents/src/harness/mock/modules.rs` (refus recopiés de `fallback/policy.rs`, `schedules/file.rs`, `secret_broker/identities.rs`, `secret_identities.rs`, `providers/vault.rs`) ; le coffre simulé ne garde qu'un booléen « valeur présente » par identité. Les 39 drapeaux viennent de `crates/inser-agents/src/harness/mock/flags.rs`, généré depuis `FLAGS` de flags.rs (défaut, stade, résumé tels quels ; deux résumés y gardent un « + » de coupure, défaut de la source). Déterminisme (AC-3.1) par la graine et le mode `instant`.
- **`derive.ts`** : projection pure. `displayState(state, hasOpenCard)`, `boardColumn(display)`, `COLUMNS`, `taskTitle(taskId, entries)`, `repoName(path)`, `groupByRepo(tasks)`, `knownRepos(tasks)`, `createdAt(taskId)` / `ago()`, `mergeEntries()` (dédoublonnage par `seq`), `endsDelta()`, `fileTree(files)`, `hunkStart()`, `totals()`.
- **`store.ts`** (zustand) : données harness `tasks: Record<taskId, TaskView>`, `logs: Record<taskId, { entries, delta, loaded }>`, `cards: Record<cardId, Card>`, `changes: Record<taskId, slot>` (à la demande), `meta: Record<taskId, { model, mode, placement }>` (ce que la fenêtre a choisi à `start` / `send`, que `TaskView` ne porte pas), `engines`, `error` ; état de vue `view`, `layout`, `panes`, `active`, `tab`, `expanded`, `navOpen`, `creating`. Actions : `connect()` (idempotente, une souscription par client, updates reçues avant le snapshot rejouées après), `disconnect()`, `loadTranscript`, `loadChanges`, `startTask`, `send` (`harness_resume` si la tâche est fermée ou en échec), `answer`, `interrupt`, `stop` (repli sur `interrupt` face à « méthode inconnue : harness_stop »), `close`, et les actions de volets. Réducteur pur exporté : `applyUpdate(data, update)`.

## Flux principal : un tour avec carte

```mermaid
sequenceDiagram
    actor User as Utilisateur
    participant UI as SessionPanes
    participant S as store.ts
    participant C as HarnessClient
    participant M as MockHarness

    User->>UI: envoie une consigne
    UI->>S: send(taskId, texte)
    S->>C: harness_send
    C->>M: call
    M-->>S: status running
    M-->>S: delta text (plusieurs)
    M-->>S: entries seq n (remplace l'aperçu)
    M-->>S: card (outil à approuver)
    S-->>UI: colonne Attend ta réponse
    User->>UI: Autoriser, une fois
    UI->>S: answer(cardId, allow, once)
    S->>C: harness_answer
    C->>M: call
    M-->>S: cardClosed
    M-->>S: entries seq n+1 (résultat d'outil, réponse)
    M-->>S: status idle
    S-->>UI: colonne Terminé
```

1. `harness_send` rend immédiatement ; tout le reste arrive par l'abonnement, comme avec termorcharness.
2. Une carte en attente ne change pas l'état : la tâche reste `running`. « Attend ta réponse » se lit dans `snapshot.cards`, puis `card` / `cardClosed`.
3. Un `delta` n'est qu'un aperçu (des deltas de même `kind` s'accumulent) : l'entrée `text` / `reasoning` qui suit le remplace (règle de `hub.rs`) ; un `status` hors `starting` / `running` l'efface aussi.
4. Les entrées sont dédoublonnées par `seq` (un événement du journal = un `seq`, une ou plusieurs entrées), que l'entrée vienne de `transcript()` ou d'une update, dans n'importe quel ordre (AC-1.9).
5. Un Stop (`harness_stop`, bouton Stop et Échap du compositeur) : `cardClosed` des cartes ouvertes, puis un `entries` avec les `tool_result` restés en suspens (`denied` « the user interrupted the task » pour une carte, `interrupted` pour une cellule qui tournait : gardé au journal, jamais rendu au modèle) et la notice `turn.failed` « tour arrêté avant sa fin : arrêté par l’utilisateur », puis `status idle` avec cette erreur (la session reste ouverte ; le tour suivant l'efface). Sans tour admis, `harness_stop` vaut `harness_interrupt` et rend `false`. Un harness qui répond « méthode inconnue : harness_stop » (antérieur au 29/11/2026) : le store retombe sur `harness_interrupt`. Sur OpenCode natif, Stop est l'interruption seule.
   L'interruption (`harness_interrupt`, Maj+Échap) ne finit pas le tour : cartes refusées, cellule arrêtée avec un résultat `interrupted` que le modèle reçoit, puis l'agent conclut ; `false` s'il n'y avait pas de cellule (raisonnement, texte). Le mock approche l'interruption d'OpenCode natif (abandon du tour distant) par `turn.failed` « tour natif OpenCode interrompu ». Fermeture et confiance révoquée gardent la notice `turn.interrupted` du mock.
6. Refus (`decision: "deny"`) : `cardClosed`, `tool_result` `denied`, puis l'agent conclut sans exécuter et la tâche passe `idle`.

## État d'une tâche et projection vers le Board

```mermaid
stateDiagram-v2
    [*] --> starting: harness_start
    starting --> running: premier tour
    starting --> failed: échec au démarrage
    starting --> idle: stop
    running --> idle: fin de tour ou stop
    idle --> running: harness_send
    running --> failed: erreur du moteur
    closed --> starting: harness_resume
    failed --> starting: harness_resume
    starting --> closed: harness_close
    running --> closed: harness_close
    idle --> closed: harness_close
    failed --> closed: harness_close
```

`harness_send` ne repasse pas par `starting`. Le mock ne simule ni `starting → failed` sur une création (seule la tâche de démonstration échouée l'illustre, avec son `error` et la notice `turn.failed`), ni `running → failed`. `harness_delete` n'est pas dans `HarnessClient`.

Projection (`derive.ts`, première règle qui s'applique) :

| # | État termorcharness et contexte | État d'affichage (`displayState`) | Colonne du Board (`boardColumn`) |
|---|---|---|---|
| 1 | une carte ouverte (`card` sans `cardClosed`), tâche non fermée | `needs` | Attend ta réponse |
| 2 | `failed` | `failed` | Échec (avec `error`) |
| 3 | `starting` ou `running` | `working` | En cours |
| 4 | `idle` | `idle` | Terminé (tour fini, la tâche attend une consigne) |
| 5 | `closed` | `closed` | aucune (compteur « Tâches fermées » en pied, visible dans la sidebar) |

Colonnes, dans l'ordre : En cours, Attend ta réponse, Terminé, Échec. Les statuts PR « En revue » / « Prêt à merger » de la maquette et de la spec (AC-1.7) n'existent pas dans termorcharness : ils ne sont pas représentés tant qu'aucune source réelle (PR via `gh`) ne les alimente.

## Correspondance contrat termorcharness ↔ besoins de l'UI

| Besoin de l'UI | Source termorcharness | Remarque |
|---|---|---|
| Liste des tâches au chargement | `subscribe` → `snapshot.tasks` (`TaskView[]`) | Pas de `harness_status` dans le client ; les cartes ouvertes viennent de `snapshot.cards` |
| Créer une tâche | `harness_start` (`placement: worktree`) | Le worktree est créé par termorcharness |
| Envoyer une consigne | `harness_send` | Clé d'idempotence possible (`idempotencyKey`) |
| Stop | `harness_stop` (repli `harness_interrupt` sur « méthode inconnue ») | Finit le tour (`turn.failed`, raison `interrupted`), garde la session (`idle`, `error` = la raison). `TaskCall` → `bool` |
| Interrompre la cellule (Maj+Échap) | `harness_interrupt` | Cartes refusées, cellule arrêtée (`interrupted` rendu au modèle), le tour continue. `TaskCall` → `bool` |
| Fermer, rouvrir | `harness_close`, `harness_resume` | Une consigne sur une tâche fermée ou en échec la rouvre ; `harness_delete` absent du client |
| Transcript | `harness_transcript` + `entries` | `seq` pour dédoublonner |
| Texte en flux | `delta` (`text`, `reasoning`) | Non journalisé |
| Approbations | `card`, `harness_answer`, `cardClosed` | `decision` `allow` / `deny`, `scope` `once` / `turn` / `task` ; boutons Autoriser une fois / pour ce tour / pour la tâche (les deux derniers si `groupable`), Refuser (`deny`, `once`) |
| État de la tâche | `status` (`TaskState`) | 5 états |
| Changements et diff | `harness_changes` → `Changes` | Diff base → dernier checkpoint |
| Moteur, isolation | `TaskView.engine`, `isolation` | Pastille d'agent |
| **En revue / Prêt à merger** | **absent** | Non représenté (la PR passera par `gh`) |
| **Titre de session** | **absent** | Première ligne du premier message utilisateur du transcript, sinon le `taskId` |
| **Projet** | **absent** (seulement `repo`, un chemin) | Regroupement par `repo` ; libellé du dépôt simulé (`MOCK_REPOS`), sinon dernier segment du chemin |
| **Modèle, mode** | **absent** de `TaskView` | Tenus par le store (`meta`) depuis `start` / `send` ; le mode d'une tâche du snapshot est lu au journal (`task.mode_changed`, sinon `task.created`) ; « Mode inconnu » si illisible |
| **Ancienneté** | **absent** | Lue dans le `taskId` (`desk-<ms>-…`) |
| Branche du worktree | **absent** de `TaskView` | À lire dans `harness_changes` ou à demander |
| Programme d'un moteur (version, chemin, source, compatibilité, copie de termorcharness) | `harness_engine_maintenance` → `EngineMaintenance` (`refresh: "manual"` pour relire la machine) | Les places d'exécution sont `harness_engine_places` (ci-dessous) |
| Installer un moteur absent | `harness_engine_install` (rendu à la fin), `harness_install_cancel` (sans paramètre, une installation par machine) | Seulement si `managed.available` (jamais Claude Code). `InstallProgress` existe dans le contrat mais aucun canal de `harness_call` ne le pousse : progression indéterminée |
| Mettre à jour le programme de la machine | `harness_engine_update { engine, confirmed }` → `EngineMaintenance`, puis relecture tant que `update.updating` | `UpdateTarget.confirm` : la fenêtre montre `note` et renvoie `confirmed: true` ; refus du harness sinon |
| Comptes d'un moteur | `harness_engine_accounts`, `_account_add` / `_rename` / `_remove` (`accounts: true` seulement) | `default` = compte principal (ne se retire pas), `cli` = login du CLI (ni renommé, ni déconnecté, ni retiré) ; pas de dossier de config ni de « compte par défaut des tâches » dans le contrat |
| État d'un compte | `harness_account { provider, account }` → `AccountView` | `provider` = `EngineDescriptor.provider` (`chatgpt`, `claude`, `opencode`) |
| Instances de fournisseur (« Fournisseurs ») | `harness_provider_instances` (sans paramètre) → `InstanceView[]` | Ordre du registre : `<moteur>-cli` (login du CLI, `borrowed`), `<moteur>` (`default`), puis comptes (`legacyAccount`) et clés par `createdAtMs`. Ni `enabled` ni présence de clé dans la vue : une instance indisponible ne dit pas si elle est activée ; « clé absente » se lit dans la raison (`… : clé absente du coffre de la machine`) |
| Ajouter une clé d'API | `harness_provider_instance_add { driver, label, auth: "api-key", endpoint?, apiKey }` → `InstanceView` | Clé envoyée une fois, jamais rendue ni dans une erreur ; id `<moteur>-<slug du nom>`, `-2`… jamais redonné. Abonnement (`auth: "subscription"`) = un compte du moteur, ajouté depuis la page du moteur (qui lance sa connexion) ; `agent-providers` refusé (« se connectent dans son terminal ») |
| Renommer, (dés)activer, remplacer la clé | `harness_provider_instance_update { instance, label?, enabled?, apiKey? }` → `InstanceView` | Le nom d'un compte passe par son compte ; `apiKey` refusé hors `api-key` |
| Retirer une instance | `harness_provider_instance_remove { instance }` → `null` | Jamais `default` ni `borrowed` ; un compte par `harness_engine_account_remove` ; une clé refusée tant qu'une session travaille avec elle |
| Point d'accès compatible OpenAI | `harness_provider_endpoint_add { label, baseUrl, models?, apiKey }` → `InstanceView` | Derrière le drapeau `providers.declarative`, lu sur la machine maintenant (fichier + environnement, sans redémarrage : `FlagView.next`). Groupe « Compatible OpenAI » de « Fournisseurs » proposé seulement s'il est allumé ; vérifications dans l'ordre du harness (nom, clé, modèles 1 à 256, adresse https sans identifiants ni requête). Coupé, ses instances restent listées « moteur « openai-compatible » inconnu de cette version ». Drapeau allumé (lu maintenant), `harness_engines` ajoute en dernier le moteur `openai-compatible` (voir la ligne suivante) |
| Moteur compatible OpenAI | `harness_engines` (drapeau `providers.declarative` allumé) : `{ id: "openai-compatible", name: "Compatible OpenAI", logo: "openai-compatible", provider: "openai-compatible", providerName: "Point d’accès compatible OpenAI", accounts: false, modeNames: {}, trial: false, isolation: "kernel", apiEndpoints: [], api: true }` (engines/openrouter.rs `compatible_entry`, ajouté par providers/declarative.rs `describe`) | Ni programme ni comptes : `harness_engine_maintenance`, `_install`, `_update`, `harness_engine_accounts` et `harness_set_engine_limit` le refusent (« moteur openai-compatible non branché au harness (…) », `EngineChoice::parse`) ; `harness_engine_places` ne le liste que s'il tient des places. Pas d'instance implicite : `harness_models` et `harness_start` exigent `instance` (sinon « instance default / openai-compatible inconnue sur cette machine ») ; sur une instance prête, ses modèles déclarés (`Via <nom> · contexte N k`, sans effort, quatre modes), ou ceux de son point d'accès (`discover`, que le mock n'atteint pas : « … injoignable »). Drapeau allumé après l'ouverture du harness : la tâche échoue au démarrage du moteur (« … pour ce harness (activé depuis son ouverture ? relance termorcharness) »). Côté UI (`api`) : état lu dans ses instances (prête / aucune instance / indisponible), section Instances qui renvoie à Fournisseurs à la place de Programme et Comptes, catalogue de la première instance prête, pas de limite réglable ; « + Tâche » demande une instance prête et charge son catalogue (`catalogKey`) ; un défaut sur ce moteur drapeau éteint retombe sur le premier moteur (`initialChoice`) ; `setFlag` relit le registre |
| Serveurs MCP (« Serveurs MCP ») | `harness_mcp_servers { folders? }` → `McpSettings { file, servers, error, projects }` | `folders` = dépôts connus de la fenêtre (`knownRepos`). Jamais une valeur d'en-tête ou de variable : leurs noms, `variables`, `missing`, et `target` masqué (`***`). Serveurs de projet en lecture seule, avec `TrustState` ; pas de portée par moteur |
| Ajouter, couper, retirer un serveur | `harness_mcp_add { name, config }`, `harness_mcp_enable { name, enabled }`, `harness_mcp_remove { name }` → `null` | `config` = une entrée `mcpServers` (stdio `command`/`args`/`env`, réseau par `"termorcharness": {"network": true}` ; distant `url`/`type`/`headers`) ; nom pris refusé ; erreurs préfixées « serveurs MCP : » |
| Tester un serveur | `harness_mcp_probe { name }` → `McpProbe { name, tools, error }` | Serveur de l'utilisateur seulement ; « serveur coupé », variable absente, ou outils (`name`, `description`) ; rien n'est gardé côté harness (le store garde le dernier résultat) |
| Limites des moteurs (« Exécution », page du moteur) | `harness_engine_places` (sans paramètre), `harness_set_engine_limit { engine, limit }` → `PlacesView { engines, error, file, minLimit, maxLimit }` | Par moteur et par machine (`engine-limits.json`) ; 1 à 8 ou `null` (sans limite, le défaut) ; appliquée aussitôt, un tour en cours n'est jamais arrêté. `running` = tâches dont le tour tient une place (cartes comprises), `queued` = tours en file ; le mock ne met jamais un tour en file |
| Budget partagé (« Budgets ») | `harness_budget_pool { taskId }`, `harness_budget_set { taskId, tokens, usd, shared }` → `PoolView { tokens, usd, knownTokens, knownUsd, tokensComplete, usdComplete }` | **Seule forme exposée : le budget partagé d'un coordinateur** (tâche, travailleurs, sous-agents), derrière `orchestration.pool`, appliqué à l'ouverture (`on`) et **non réglable depuis la fenêtre**. `shared: false` refusé (« Choisis le budget partagé du coordinateur ») ; le budget d'une tâche seule (`set_budget`) n'a pas de méthode. Pas de défaut (aucun plafond). À 80 % : avertissement au journal ; atteint ou mesure incomplète sous un plafond : plus de tour, de travailleur ni de réveil. `poolChanged` pousse chaque changement. Le mock compte des jetons à chaque fin de tour, sans prix (dollars toujours incomplets), et refuse un tour sous un plafond atteint |
| Projets de confiance | `harness_trusted_projects` → `ProjectTrust[]` (le plus récent d'abord), `harness_project_trust { folder }`, `harness_trust_project { folder, digests }`, `harness_distrust_project { project }` → `bool` | `ProjectTrust { project, state, declarations, skipped, trusted, decidedAtMs, present }`, `Declaration { kind: mcp/skill/agent/system, name, source, sha256, detail }`. La confiance couvre serveurs MCP, skills et agents déclarés, pas les règles. Approuver envoie les empreintes lues (changées : refusé). Retirer arrête et ferme les sessions du projet. Même registre que `harness_mcp_servers` (projets des dossiers nommés, puis ceux décidés ; un projet sans serveur n'y figure pas) : le store relit les deux après une décision. Empreintes du mock simulées (FNV), pas des sha256 |
| Drapeaux | `harness_flags` → `FlagView[]`, `harness_flag_set { name, on? }` → `FlagView[]` | `{ name, summary, stage, on, source, next, settable }` : **pas de défaut dans la vue**. 39 drapeaux, 10 réglables (`SETTABLE` de modules.rs) ; écrits dans `flags.json`, appliqués au prochain démarrage (`next`), l'environnement l'emporte. Pas de « besoin de redémarrage » par drapeau : tous le demandent |
| Repli de quota (« Repli de quota ») | `harness_quota_fallbacks` (sans paramètre) → `QuotaFallbacks { file, state, reason, fallbacks, maxFallbacks }`, `harness_quota_fallbacks_save { fallbacks }` → `QuotaFallbacks` | Drapeau `quota.fallback` (lu à l'ouverture : coupé, refus « relais de quota : fonction expérimentale coupée… Active le flag quota.fallback… » avant toute lecture). `fallbacks` : id d'instance source → ids de relais **dans l'ordre** (clés triées) ; liste vide = refus explicite ; source absente = jamais touchée. Remplacé en entier, refusé si id invalide, auto-relais, doublon, plus de 8 ; un id inconnu de la machine est accepté (passé au relais). Pas de « condition » par relais : la décision (quota épuisé relu, usage inconnu, même abonnement, retour chez soi) est celle du harness. `quota.wait` est un autre drapeau, sans méthode |
| Identités de secrets (« Secrets ») | `harness_secret_identities` → `SecretIdentities { file, state, reason, identities: [{ entry: { name, hosts, header }, stored, vaultError }], vault }`, `harness_secret_identities_save { identities }`, `harness_secret_value_set { name, value }`, `harness_secret_value_remove { name }` → `SecretIdentities` | Drapeau `secrets.broker`. Jamais une valeur : seulement `stored`. Fichier remplacé en entier (règles `Identities::parse`, messages en anglais : nom `[a-z][a-z0-9_-]{0,63}`, 1 à 16 hôtes exacts `:port` hors 443, en-tête `Nom: …{secret}…` hors en-têtes du client) ; une identité retirée perd sa valeur. Valeur : identité déclarée, 8 caractères au moins, sans espaces autour ni caractère de contrôle, jamais citée dans un refus. Valeur saisie dans un champ masqué non contrôlé, vidée à l'envoi, expurgée (`scrub`) d'un refus ; jamais dans l'état, le DOM ni le stockage. La carte `secret.call` (jamais groupable) porte `secretRequest` quand l'identité n'a pas de valeur au coffre : la carte demande la valeur (même champ masqué non contrôlé), l'envoie par `harness_secret_value_set` puis répond `allow` ; jamais dans `harness_answer`. Un refus du coffre laisse la carte ouverte ; approuvée sans valeur, l'appel est refusé au modèle (« no credential stored »). Le mock pose cette carte quand la consigne nomme une identité déclarée (drapeau allumé, hors Plan) |
| Planifications (« Planifications ») | `harness_schedules` → `Schedules { file, state, reason, schedules: [{ entry, run }], maxSchedules, minEveryMinutes, maxEveryMinutes, maxFailures }`, `harness_schedules_save { schedules }` → `Schedules` | Drapeau `schedules`. `entry` = `{ id, enabled, rule: { times? \| everyMinutes?, days? }, project, prompt, engine, instance?, mode (plan/ask/auto), model?, effort?, approval? }` (`deny_unknown_fields`). Heure locale de la machine, pas de cron ni de fuseau par planification ; intervalle compté depuis minuit (15 à 720 min). **Pas de prochaine exécution dans la vue** : seulement `run` (`sinceMs`, `lastSlotMs`, `lastTask`, `failures`, `disabled`, `starting?`, `startReason?`), `null` tant que l'hôte n'a pas vu l'entrée (30 s ; le mock la voit à la lecture suivante). Machine endormie : au retour, seul le dernier créneau manqué part. Une planification approuvée (`approval`, proposée par un agent) ne change que d'`enabled` ou se supprime. `harness_wake_set` (réveil d'une tâche par courrier) n'est pas lié et reste hors du client |
| Connexion d'un compte | `harness_login` (rendu à la fin : `connected` / `cancelled`), `harness_login_url` (relu jusqu'au lien), `harness_login_cancel`. Aucun code n’est transmis (DEV-INS-325) : Claude se termine dans le navigateur ou par `claude auth login` dans un terminal, `harness_logout` | `harness_engine_login_terminal` / `harness_engine_sign_out` : agents ACP réglés par termorcharness seulement, refusés pour Codex, Claude Code et OpenCode natif ; absents du client |

## Feuille de route de l'intégration réelle

1. **Prérequis Windows côté termorcharness** (hors d'inser) : `termorcharness-host` compilable et testé sous Windows 11 ; sandbox AppContainer validée avec les données sous `C:\termorcharness` ; dépendance `rusqlite` alignée (0.41 contre 0.43 dans inser) ou isolée dans un processus séparé.
2. **Binaire intermédiaire** : un exécutable Rust à part, qui embarque `termorcharness-host` (sans la feature `server`) et parle en lignes JSON sur stdio, au format de `envelope.rs` (`{id, method, params}` → `{id, result}` ou `{id, error}`, `{event}` entre les deux). Un processus séparé règle le conflit `rusqlite` et protège inser d'un plantage du harness.
3. **`TauriHarness`** : commandes Tauri `harness_call` et `harness_subscribe` ; le Rust d'inser lance le binaire, relaie les réponses et pousse les `event` vers un `ipc::Channel`. `setHarnessClient(new TauriHarness())` au démarrage, le mock reste disponible pour les tests.
4. **Packaging** : le pont Claude (`claude-sdk/dist/termorcharness-claude-sdk` et son `manifest.json`), Python 3.11+ pour le noyau `run_code`, et la version épinglée de Codex, livrés avec inser ou installés à la demande (`harness_engine_install`, `harness_install_codex`).
5. **CSP** : passage de `"csp": null` à une CSP stricte (voir agents-reels, Sécurité), puisque le contenu d'agent devient réel.
6. **Processus Windows** : le binaire intermédiaire dans un Job Object `KILL_ON_JOB_CLOSE`, affecté avant exécution, arrêt borné à la fermeture d'inser (agents-reels, Gestion des processus Windows, essai A.15).

## Alternatives considérées

| Option | Pourquoi écartée |
|--------|------------------|
| Continuer agents-reels (moteurs Claude / Codex / ACP dans inser) | Doublonne termorcharness, qui fait déjà ce travail mieux (noyau, checkpoints, économie de tokens) |
| Attendre termorcharness sous Windows | Bloque l'UI pour une durée inconnue |
| Mock avec un contrat propre à inser, adapté plus tard | Chaque écart serait une réécriture au branchement ; le contrat exact rend la substitution mécanique |
| Mock côté Rust | Ajoute du Rust jetable et touche `src-tauri/`, où d'autres travaux sont en cours |

## Risques et parades

| Risque | Impact | Parade |
|------|--------|------------|
| Le contrat termorcharness évolue pendant que le mock vieillit | Moyen | Révision de référence notée dans `contract.ts` ; à terme, consommer `packages/harness-client` généré par `termorcharness-rpc` |
| Le mock est trop gentil (ordre parfait, pas de pertes) | Moyen | Scénarios d'erreur, rechargement en cours de tour, `entries` en double (AC-1.9) |
| Besoins de l'UI absents du contrat (titre, projet, revue) | Moyen | Dérivés côté inser ; liste tenue dans la table de correspondance, à proposer à termorcharness |
| Prérequis Windows de termorcharness plus longs que prévu | Élevé | L'UI reste utilisable sur le mock ; agents-reels reste en réserve |
| Conflit `rusqlite` 0.41 / 0.43 | Moyen | Binaire intermédiaire séparé : pas de lien Cargo entre inser et termorcharness |
| Packaging lourd (Bun, Python, Codex) | Moyen | Installation à la demande par les méthodes `harness_*` existantes |

## Stratégie de test

- **Unitaires (bun test)** : `MockHarness` avec horloge manuelle (suite d'événements de chaque scénario, `seq` croissant, `cardClosed` après `answer` et après `interrupt`) ; réducteur du store `applyUpdate` (aperçu `delta` remplacé, `entries` en double ignorées) ; `displayState` / `boardColumn` sur toute la table de projection et sur les tâches de démonstration (`derive.test.ts`) ; `getHarnessClient` / `setHarnessClient`.
- **Intégration** (`crates/inser-agents/src/store/tests/`) : store branché par `setHarnessClient` sur un `MockHarness` en mode `instant`, parcours AC-1.1 à AC-1.4, AC-1.6, AC-1.8, AC-1.9 (déconnexion puis reconnexion au même mock), AC-2.3, fermeture puis reprise.
- **Manuel** : parcours de la spec dans l'app (`bun run tauri dev`), rechargement du webview pendant une carte.
