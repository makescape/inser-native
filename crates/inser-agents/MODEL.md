# inser-agents — le modèle du mode Agents

Port de `../inser/src/features/agents/**/*.ts` (hors vues `.tsx`). Cette crate ne contient
**aucune vue** : contrat du harness (orcharness `orcharness-kerneld` en RPC 4, paquets
historiques ex-termorcharness en RPC 1 et 2), client, stores GPUI (`Entity` + `EventEmitter`) et logique
pure. Les vues (fil, compositeur, revue, Board, barre latérale, palette, panneau de contexte,
dialogues, pages des réglages) se construisent dessus. Les modules suivent l'arborescence
d'origine : `thread/rows.ts` → `inser_agents::thread::rows`, `camelCase` → `snake_case`, mêmes
noms de types.

## Aperçu local (US23)

[PreviewTabs](src/review/preview.rs) détient chaque aperçu ouvert depuis un lien local vérifié. `ReviewTab::Preview { id }` conserve une référence dans la colonne de la session. Retirer le dernier onglet ou libérer la session rend le profil temporaire. Une navigation qui change d’origine reste suspendue jusqu’au choix explicite de l’utilisateur. Voir [le cycle de vie](../../docs/onglet-apercu.md).

## Démarrage

```rust
inser_agents::init(cx);                       // stockage + tous les stores globaux, sans connexion
let store = inser_agents::store::AgentsStore::global(cx);
store.update(cx, |s, cx| s.connect(cx)).detach();   // à l'ouverture de la vue du mode Agents
```

- `init` pose le stockage (`persist::Storage::default_for_app()` : fichiers JSON sous
  `inser_ui::core::paths().data_dir/agents/`), puis `toasts`, `defaults`, `model_visibility`,
  `compose` (stockage local + brouillons), `thread` (`ThreadNav`), `review` (onglets, fichiers,
  panneau de session, actions, chats latéraux, missions, terminaux) et le store principal.
- **Le harness n'est pas joint par `init`** (comme l'original : `AgentsView` appelle `connect` au
  montage, « Relancer »/« Réessayer » le rappellent).
- Client par défaut (`harness::harness_client(cx)`, créé à la première demande) : le vrai daemon
  (`harness::core::CoreTransport`, via `inser-core`) si le global `inser_ui::core::CoreHandle` est
  posé ; sinon, ou avec `INSER_HARNESS=mock`, le harness simulé (`harness::mock::MockHarness`, avec
  `machine_options` : `flags.json` simulé gardé sous la clé `inser.mock.flags.json`,
  `INSER_MOCK_TERMORCHARNESS_FLAGS` (nom historique : simule `ORCHARNESS_KERNEL_FLAGS` en RPC 4,
  `TERMORCHARNESS_FLAGS` en RPC 2), `INSER_MOCK_UNKNOWN_METHODS`, `INSER_MOCK_HARNESS_DOWN`, comptes de
  démonstration `INSER_MOCK_ACCOUNTS` = `single`, `two-claude` ou `claude-unavailable`).
  Le double annonce RPC 4 par défaut. `INSER_MOCK_RPC_PROTOCOL=2` reprend les noms
  du harness historique (ex-termorcharness) jusque dans les pièces jointes. `none` simule une réponse qui
  omet le protocole. Les tests peuvent aussi régler `MockOptions::rpc_protocol`.
  `INSER_MOCK_MISSION` (`operator` ou `kernel`, sinon rien : `parse_mission`, `MockOptions::mission`)
  pose la mission pilotée de démonstration (DEV-INS-8) : `MissionDouble::demo()` (instantané listé,
  consigne révisée à approuver) ou `KernelDouble::demo()` (vue projetée du Kernel 0.6.x, première
  révision de trois tâches, exécuteur certifié). Le double se rattache paresseusement à la
  première tâche qui appelle `harness_mission_state` (champ `lazy`) ; une autre tâche lit `null`
  et ses décisions sont refusées. `install_demo` ajoute les deux méthodes à `harness_methods`
  (sans autre capacité négociée, l'inventaire est celui des méthodes servies, comme
  `INSER_MOCK_PLAN_DECISION=1`). Sans la variable, rien ne change.
  `set_harness_client(cx, Some(client))` en substitue un (exemples, tests).

## Règles communes aux stores

- Chaque store est **une entité globale** : `X::global(cx: &mut App) -> Entity<X>` (créée à la
  première demande si `init` ne l'a pas fait). Champs `pub` en lecture ; on les change par les
  méthodes `fn action(&mut self, …, cx: &mut Context<Self>)`.
- Chaque changement fait `cx.notify()` **et** émet un événement (`…Event::Changed` au moins).
  Une vue s'abonne par `cx.observe(&entity, |this, _, cx| cx.notify()).detach()`, ou
  `cx.subscribe(&entity, |this, _, ev, cx| …)` pour réagir à un événement précis.
- **Les actions asynchrones rendent une `gpui::Task<T>`. Lâcher une `Task` l'annule.** Depuis une
  vue : `.detach()`, ou la garder, ou l'attendre dans `cx.spawn`. (`Task` est `#[must_use]`.)
- Erreurs du harness : `String`, le message tel quel (français). Les erreurs « notifiées » passent
  par `toasts::toast` (pile du mode Agents), les autres restent dans un champ `error`/`action_error`
  de leur emplacement, comme dans l'original.
- Persistance : ce que l'original gardait dans `localStorage` est dans `persist::storage(cx)` sous
  la **même clé** (`inser.agents.screen`, `inser.agents.catalog`, `inser.agents.projects`,
  `inser.agents.usagePage`, `inser.agents.taskDefaults`, `inser.agents.hiddenModels`…), revalidé à
  la lecture par le `parse_*` du module. IndexedDB (brouillons, file) → `compose::storage::LocalStore`
  (API synchrone, un fichier JSON par entrée sous `agents/compose/<table>/`).
- Heure locale : les fonctions qui en dépendent prennent un `&dyn zone::Zone` (`zone::LocalZone`
  dans l'app). `now_ms()` = `Date.now()`.

## Harness — `harness`

| TS | Rust |
|---|---|
| `harness/contract.ts` | `harness::contract` (réexporté par `harness::*`) : tous les types serde du protocole (`TaskView`, `Entry`, `Block`, `Card`, `Update`, `Snapshot`, `Changes`, `EngineDescriptor`, `ModelInfo`, `AccountView`, `EngineMaintenance`, `InstanceView`, `McpSettings`, `PlacesView`, `PoolView`, `ProjectTrust`, `FlagView`, `QuotaFallbacks`, `Schedules`, `SecretIdentities`, `UsageSummary`, `ProviderActivity`, `OpenCodeSettingsView`, `GoalState`…). `?:` → `Option` omis ; `T \| null` → `Option` écrit `null`. Unions de chaînes fermées → enums ; ouvertes (`ToolResult.status`, `Agent.step`) → `String` (+ `contract::tool_status::*`). |
| `harness/client.ts` | `harness::client` : `HarnessTransport` (trait : `call(method, Value)`, `subscribe(EventSink)`), `HarnessClient` (poignée clonable, une méthode typée par appel `harness_*` : `start`, `send`, `answer`, `interrupt`, `stop`, `close`, `delete`, `fork_task`, `apply_changes`, `restore_checkpoint`, `publish_changes`, `rebase_task`, `plan_assembly_{propose,materialize,reconcile}`, `resume`, `goal_get`, `goal_control`, `journal`, `folder_kind`, `harness_status`, `kernels`, `session_folder`, `transcript`, `changes`, `list_dir`, `read_file`, `engines`, `models`, comptes, programme, instances, MCP, places, budget, confiance, drapeaux, modules, usage, `local_activity`, `opencode_settings`, `diagnose`). Chaque méthode rend `HarnessFuture<T> = BoxFuture<'static, Result<T, String>>`. `HarnessEvent::{Update, Lost}`, `Subscription { snapshot, unsubscribe() }`, `JournalEvent`, `JournalCall`, `LocalActivity`, `HarnessDiagnosis`, `is_task_id`, `new_task_id`, `fresh_task_id`, `unknown_method`. |
| `harness/tauri.ts` | `harness::core` : `CoreTransport::new(Arc<Core>)` (appels via `inser_core::harness::harness_call`, abonnement via `harness_subscribe`, méthodes propres à inser : `harness_flags_file_set`, `local_activity`, `harness_diagnose`) ; `harness_package`, `check_harness_update`, `stop_harness` (→ `HarnessPackage`, `HarnessUpdate`), `watch_harness_update`, `set_harness_channel`, `apply_harness_update` (→ `UpdateStatus`, `Applied`). `harness::update` : `HarnessUpdateModel` (global : état poussé par `inser-core`, canal gardé sous `inser.agents.harness`, écran de mise à jour ; `start`, `background`, `close`, `retry`, `set_channel`), textes purs (`pill`, `listed_notes`, `running_sentence`, `restart_label`, `channel_note`, `Screen`, `Missing`). `app_update` : `AppUpdateModel` (global créé par `init` : état poussé par `inser_core::app_update`, même canal que le harness ; `check`, `start` (écran « Redémarrage d'inser… » puis `cx.quit()`), `pull` (build de développement : `git pull --ff-only` des sources, sans fermer inser), `close`, `set_channel`), textes purs (`pill`, `provenance_text`, `state_line`, `sources_caption`, `Screen`) ; simulation `INSER_MOCK_APP_UPDATE` (`ready`, `downloading`, `rollback`, `git`, `empty`). |
| `harness/index.ts` | `harness::{harness_client, current_harness_client, set_harness_client, default_client, CLIENT_ENV}` |
| `harness/mock*.ts` | `harness::mock` : `MockHarness` (clonable ; `MockOptions` = défauts TS, `MockOptions::instant()` pour les tests ; `settle()`/`step()` jouent les minuteries en mode instantané ; `snapshot`, `lose_harness`, `set_down`, `patch_program`, `flags_file`, `set_override(method, f)` + `real_call`, `calls`/`calls_to`/`clear_calls`, `dispose`). Sous-modules `activity`, `files`, `fixtures` (`mock_repos`), `flags` (`FLAG_SPECS`), `goals`, `mission`, `modules`, `redact`, `usage`, `util`. |
| `contract.drift.test.ts` | `harness/drift_tests.rs` (compare au contrat généré par le dépôt `makescape/orcharness` : `ORCHARNESS_DIR`, sinon `../orcharness` ; l'ancien `TERMORCHARNESS_DIR` et `../termorcharness` restent lus. Absent, le test le dit et ne vérifie que l'analyse). |

## Store principal — `store` (`store.ts`, `useAgents`)

`AgentsStore` (global : `AgentsStore::global(cx)`, `try_global`, `set_global` ; `AgentsStore::empty()`,
`from_storage(&Storage)`). Événements `AgentsEvent` : `Changed` (tout changement),
`Update(Update)` (une update du harness vient d'être appliquée), `LinkChanged(HarnessLink)`,
`SessionOpened(id)`, `SessionRemoved(id)`. Les événements `FocusDetached(id)`, `FocusMain`,
`RevealDecision(id)` et `DetachedContext { task_id, open }` ciblent la fenêtre qui doit
afficher le fil, sa décision ou sa revue.

### État (champs publics)

Données du harness (vidées par `disconnect`) : `connected`, `link: HarnessLink`
(`Connecting{attempt}` / `Ready` / `Lost{reason, attempts}`), `tasks: IndexMap<id, TaskView>`,
`logs: HashMap<id, TaskLog{entries, delta, loaded}>`, `cards: IndexMap<id, Card>`,
`changes: HashMap<id, ChangesSlot>` (`Loading{data}` / `Ready{data}` / `Error{error, data}`),
`meta: HashMap<id, TaskMeta{model, effort, mode, placement, fast, engine}>`, `engines`,
`models: HashMap<catalog_key, Vec<ModelInfo>>`, `model_errors`, `setup: BTreeMap<engine, EngineSetup>`,
`providers: ProvidersSlot`, `mcp: McpSlot`, `places: PlacesSlot`, `budgets: HashMap<id, PoolSlot>`,
`trust: TrustSlot`, `flags: FlagsSlot`, `fallbacks`, `secrets`, `schedules` (`ModuleSlot<V, Op>`),
`usage: HashMap<usage_key, UsageSlot>`, `meter_accounts`, `usage_history: UsageHistory`,
`deleting`, `goal_protocol`, `engine_switch_protocol` (`engineSwitchProtocol` ; `None` tant
qu'il n'est pas lu), `engine_reverts: HashMap<id, BTreeMap<seq, erreur>>`, `goals: HashMap<id, GoalSlot>`.
Gardé d'un lien à l'autre : `engine_choice: HashMap<id, EngineChoice>` (moteur du prochain
message d'une session ouverte, règles dans `store::engine`).

Fenêtre : `goals_confirmed`, `activity: Vec<ActivityItem>`, `view: View` (`Board`/`Sessions`/
`Settings`), `last_view`, `settings_page: SettingsPage`, `past`/`future: Vec<Screen>`,
`settings_engines_open`, `layout: Layout` (`One`/`Cols`/`Rows`), `panes: Vec<id>` (2 au plus),
`active`, `nav_open`, `context_open` (clé `contextOpen`), `nav_width` (224 px par défaut, de 224 à 360 px),
`context_width: Option` (320 px au moins, largeur proportionnelle si `None`),
`changes_focus: Option<ChangesFocus{task_id, path, tick}>`, `epoch` (clé de relecture des écrans
après une reconnexion), `draft_repo`, `catalog: Catalog`, `queues: BTreeMap<id, SessionQueue>`,
`echoes: HashMap<id, Echo{id, text, ts, after_seq, running_seen}>` (le message parti, affiché
avant que le transcript le porte : retiré par une entrée de l'utilisateur au-delà de `after_seq`,
un refus ou un tour fini sans elle, `settle_echo`), `mode_choice: HashMap<id, PermissionMode>` (le mode
choisi au compositeur, pas encore envoyé ; non gardé au redémarrage : le sélecteur montre alors le
mode tenu, lu au journal, et un point signale un choix pas encore parti), `cut: HashMap<id, CutReply>`
(la réponse reçue en flux d'un tour coupé par la perte du harness, affichée à sa place),
`unresponsive: Option<ms>` (le harness connecté ne répond plus à `harness_status`), `session_query`, `project_filter`, `projects`, `palette_open`, `adding_project`, `usage_prefs`.
Gardés à chaque changement : écran (`inser.agents.screen`), catalogue, projets, préférences d'usage.

### Sélecteurs

`shown_panes()`, `active_pane()`, `waiting(id)`, `listed_tasks()` (sans archivées ni chats
latéraux), `title_of(id)` (avant le transcript, celui de l'écho : `echo_title`), `titles()` (`useTitles`), `display_states()` (`useDisplayStates`),
`coordinator_in(id)`, `screen()`, `AgentsStore::is_real_harness(cx)`. Fonctions pures
(`store::*`) : `apply_update`, `settle_echo`, `past_tasks`, `past_placements`, `journaled_mode`, `checkpoint_name`, `scrub`,
`parse_screen`, `shown_panes`, `active_pane`, `another`, `waiting`, `without_pane`, `same_place`,
`title_of`, `worker_title`, `coordinator_in`, `link_waiting`, `catalog_key`, `width_in`,
constantes `NAV_WIDTH`, `CONTEXT_WIDTH`, `LINK_ATTEMPTS`, `LINK_RETRY_MS`, `HARNESS_STOPPED`,
`ONLY_ACCOUNT`, `SETUP_POLL_MS`, `HISTORY_MAX`.

### Actions (méthodes ; `→ Task<T>` = asynchrone)

- Lien (perte : `lose` marque les tours en cours interrompus, `LOST_TURN`, sans tour fantôme ;
  écrire ensuite relance le harness ; vivacité : `watch_liveness`, `liveness_ms` = `LIVENESS_MS`,
  notification « Le harness ne répond pas » qui part seule à la réponse suivante) : `connect → Task<()>` (une fois par client ; deux essais, `link_retry_ms` entre eux ;
  toast « Relancer » si perdu), `restart_harness → Task<()>` (daemon réel seulement), `apply_harness_update → Task<Result<Applied, String>>` (sans réabonner), `running_turns()`,
  `disconnect`.
- Tâches et tours : `load_transcript(id, force) → Task` (lit aussi au journal le mode et le modèle d'une
  tâche que la fenêtre n'a pas démarrée : `task.mode_changed`, sinon `task.created` ;
  `task.model_selected` de son moteur ou `turn.queued_by_user`, `journaled_model`), `load_changes(id) → Task`,
  `load_models(engine, force, instance) → Task`, `choose(id, TurnChoice)`,
  `start_task(NewTask) → Task<Option<id>>` (`NewTask.on_error` pour un chat latéral) et
  `begin_task(NewTask) → (id, Task<Option<id>>)` : vue provisoire `starting`, méta et écho du premier
  message posés dans la frame (dépôt vide = sans projet, remplacé par le dossier du harness) ; un
  refus les retire avec le volet ; `stop` tant que le message n'est pas au transcript (`harness_start`
  en vol, ou écho présent) attend qu'il y soit (`release_stop`), `send(id, consigne, mode, choice) → Task<bool>`,
  `answer(card, AnswerDecision, Scope) → Task` (rien si la carte est déjà approuvée par un mode choisi),
  `choose_mode(id, PermissionMode)` (retient le choix ; approuve, `Scope::Once`, les cartes en attente
  et à venir de la tâche que ce mode lève, `thread::approval::lifted_by`, miroir prudent de
  `PermissionMode::apply` du harness ; le mode part avec le message suivant, qui efface le choix), `interrupt(id) → Task`, `stop(id) → Task`
  (repli sur `harness_interrupt` pour un harness ancien), `close(id) → Task`.
- File d'attente (compositeur) : `queue_message(id, ComposedMessage{text, files, mode, choice}) → bool`
  (un message écrit pendant la fin d'un tour arrêté porte `after_stop` : la suspension de ce Stop ne
  le retient pas, `compose::queue::next_step`)
  (synchrone : le compositeur se vide dans la frame ; un message qui part pose son écho dans `echoes`),
  `resume_queue`, `send_queued_now`, `move_queued`, `edit_queued → bool`, `remove_queued`,
  `check_queued → Task`.
  La reprise laisse en attente les messages dont la livraison ou le stockage reste incertain.
  La file garde la suspension en cas d’arrêt, d’archivage ou de transfert inachevé
  vers le brouillon. Une entrée illisible est conservée pour récupération. Un nouvel
  envoi ou une modification du brouillon peut échouer si le stockage est indisponible.
- Un refus de quota peut produire une proposition (`quota_offers`). Le compte destinataire,
  la session et le message admis sont vérifiés avant `accept_quota_offer(id) → bool` (`true` :
  le relais attend son admission ; sinon rien n'est parti). Le nombre de
  pièces jointes figure dans la confirmation. `dismiss_quota_offer` laisse le choix intact.
- Aperçu du relais (US04, `store::relay::preview`). `relay_preview(id) → Option<RelayPreview>`,
  pur : `kind` (`RelayKind::Quota` pour la proposition de quota, prioritaire ; `RelayKind::Manual`
  pour un moteur ou un compte choisi au compositeur), `from`/`to` (`RelaySide`, compte masqué par
  `mask_account`), dossier, mode, `limit`, `prepared` (texte préparé par Inser), `queue`
  (`AffectedMessage` et leur `MessageFate` : en pause après quota, vers la destination, déjà
  confirmé ou à revalider), `omissions` (toujours `Omission::EngineMemoryUnknown` : la mémoire
  native n'est pas décrite), `summary` (résumé d'un nouveau fil, borné à `SUMMARY_MAX_BYTES`),
  `blocked`, `fingerprint`. L'empreinte couvre `relay_epochs` (version par session, avancée par
  `touch_relay` à chaque changement du choix, de l'offre ou de la file), la génération de
  connexion et tout le contenu affiché, y compris le texte entier des messages en file.
  `confirm_relay_preview(id, fingerprint) → RelayDecision::{Queued, Stale(Option<Box<RelayPreview>>),
  Refused}` : un écran dont l'empreinte a changé ne fait rien partir et rend l'aperçu à relire.
  `start_relay_thread(id, fingerprint, résumé) → Result<Task<Option<String>>, RelayRefusal::{Stale,
  Empty, TooLong, InFlight, Unavailable}>` : le nouveau fil part du seul résumé relu, par le départ
  normal ; `relay_threads` garde les sessions dont un tel départ est en cours (pas de second
  départ). Le moteur affiché ne change qu'à la preuve du harness (`task.engine_changed`).
  `simulate_quota_refusal(id, limit) → bool` est une fixture inerte sans harness simulé : elle
  suit le chemin réel du refus et n'envoie rien. Côté écran, le compositeur ouvre le même
  `RelayPreviewView` depuis « Continuer sur … » (portée quota) ou depuis « Aperçu », à côté de la
  puce moteur, affiché quand `relay_preview(id)` est `Manual` avec une file non vide ; un seul
  aperçu par compositeur, sa fermeture n'a aucun effet.
  Une autre destination exige un nouvel accord. Une réponse incertaine ne justifie
  jamais de rejouer seule la consigne.
  Quand un relais doit patienter, `confirmedTo` conserve le moteur et le compte
  approuvés dans la file. Un changement de destination suspend le message au
  départ, y compris après un redémarrage. L’archivage annule sa priorité.
  La langue du libellé ne change pas cette identité. Le transport vérifie à nouveau
  le compte auprès du daemon avant l’envoi ou la reprise. Un échec de lecture, une
  déconnexion ou une limite active pour le modèle suspendent le relais avant le
  premier appel de session. Une limite déjà réinitialisée ne le retient plus.
- Pour une nouvelle session Kernel, `engine_readiness` distingue une vérification en
  cours, un état inconnu, un moteur désactivé, un programme manquant et un compte à
  connecter. `usable_engine` respecte l’ordre du harness. Le choix explicite et
  le destinataire d’un brouillon déjà commencé restent prioritaires. Si un programme
  manque ou que le compte est déconnecté, l’envoi attend la configuration et une
  nouvelle validation dans le compositeur. Les réglages du Kernel ne choisissent
  pas le moteur d’une session Bash.
- `diagnostic::support_report` prépare un résumé avec version, plateforme, canal, harness
  et moteur. Le texte présenté avant copie exclut les extraits et chemins du journal.
- `add_pane()` ouvre le compositeur de nouvelle session dans le second volet sans démarrer de tâche.
  L’écran mémorise ce volet dans `draftPane`. Seules les tâches ont un identifiant dans `panes`.
  Sur le brouillon actif, `shown_panes().get(active_pane())` vaut `None`.
  `swap_panes()` échange les volets en gardant le même contenu actif. Le brouillon conserve
  l’indice logique 1. `draftFirst` mémorise sa place et `pane_order()` donne l’ordre d’affichage.
- Volets et navigation : `open_session(id, beside)`, `set_layout`, `close_pane`, `split_pane`,
  `focus_pane`, `show_board`, `go_back`, `go_forward`, `new_session(repo)`, `set_draft_repo`,
  `show_changes(id, path)` (ouvre aussi l'onglet Changements de `ReviewTabs`), `toggle_nav`,
  `toggle_context`, `set_context_open`, `set_nav_width`, `set_context_width`, `reset_context_width`,
  `collapse_context(before)`. Pour une session détachée, `open_session` demande le focus sur
  l’onglet existant. `set_session_context(id, open)` dirige la revue vers cet onglet sans
  modifier `context_open` dans la fenêtre principale.
- Fenêtres de session. `can_move_session(id)` vérifie la disponibilité de la tâche.
  Après ouverture de la destination, `detach_session(id)` retire le fil des volets principaux
  et `is_detached(id)` permet de retrouver son état, même pendant une perte de connexion.
  `dock_session(id, Option<SessionEdge>)` le ramène dans le volet actif ou sur le bord choisi.
  Fermer un onglet appelle `forget_detached(id)` et laisse intacts la tâche, sa file et son
  brouillon. Les fenêtres secondaires ne figurent pas dans l’écran sauvegardé.
  `open_decision(id)` demande à la fenêtre du fil d’afficher la première décision en attente.
  `open_related_session(from, target)` dirige le focus vers la fenêtre de la session liée.
- Réglages (vue) : `open_settings(Option<SettingsPage>)`, `close_settings`, `toggle_settings`,
  `show_settings_page`, `settings_back` (Échap), `toggle_settings_engines(Option<bool>)`.
- Menu d'une session : `rename_session(id, Option<&str>)`, `pin_session`, `mark_unread`,
  `archive_session → bool` (toast « Annuler »), `restore_session`, `archive_sessions(&[id]) → ArchiveReport`,
  `delete_session(id) → Task<Option<refus>>`, `delete_sessions(Vec<id>) → Task<DeleteReport>`,
  `last_checkpoint(id) → Task<Option<String>>`, `fork_session(id, checkpoint) → Task<Option<id>>`,
  `adopt_fork(id, ForkView)`.
- Barre latérale / palette : `set_session_query`, `toggle_project_filter(Option<&str>)`,
  `add_project(path)`, `forget_project(Option<&str>)`, `set_palette_open`, `set_adding_project`.
- Moteurs : `load_setup(engine, force)`, `refresh_program`, `install_engine`, `cancel_install`,
  `update_engine(engine, confirmed)`, `sign_in(engine, account)` (relit le lien de connexion dans
  `setup[engine].op = Login{url}`), `send_login_code → Task<bool>`, `cancel_sign_in`, `sign_out`,
  `add_account → Task<bool>`, `rename_account`, `remove_account`, `dismiss_setup_error`.
- Fournisseurs : `load_providers`, `add_provider_instance → Task<Option<InstanceView>>`,
  `update_provider_instance → Task<bool>`, `remove_provider_instance`, `add_provider_endpoint`,
  `dismiss_providers_error` (une clé d'API ne fait que traverser : jamais dans l'état, `scrub`).
- MCP : `load_mcp`, `add_mcp_server`, `remove_mcp_server`, `enable_mcp_server`, `probe_mcp_server`,
  `dismiss_mcp_error`. Places : `load_places`, `set_engine_limit(engine, Option<u32>)`,
  `dismiss_places_error`. Budget : `load_budget`, `set_budget(id, tokens, usd)`,
  `dismiss_budget_error`. Confiance : `load_trust`, `read_project_trust`, `clear_project_read`,
  `trust_project(folder, digests)`, `distrust_project`, `dismiss_trust_error`. Drapeaux :
  `load_flags`, `set_flag(name, Option<bool>)`, `set_flag_file → Task<Option<FlagFileWritten>>`,
  `dismiss_flags_error`. Modules : `load_fallbacks`/`save_fallbacks(map, instance)`,
  `load_secrets`/`save_secret_identities`/`set_secret_value`/`remove_secret_value`,
  `load_schedules`/`save_schedules(entries, id)`, `dismiss_*_error`.
- Objectifs : `refresh_goal(id)`, `goal_action(id, GoalAction) → Task<Option<refus>>`,
  `confirm_goal`, `dismiss_goal_error`.
- Usage : `load_usage(UsageTarget, force)`, `load_meters(force)`, `set_usage_prefs(|p| …)`,
  `load_usage_summary(force)`.
- Dossiers des sessions : `on_session_release(ReleaseHook) -> u64`, `off_session_release(u64)`,
  `release_session(id) → Task` (les terminaux s'y inscrivent ; appelé avant suppression,
  archivage, restauration, rebase).

## Autres stores

| Store (global) | Module (TS) | État | Actions | Événement |
|---|---|---|---|---|
| `ToastsStore` | `toasts` (`toasts.ts`) | `stack: ToastStack{items, paused, next}`, `hovered`, `focused` ; `items()` | `show`, `dismiss`, `take_action`, `set_attention`, `clear` ; libres : `toast(cx, text, Tone, ToastOptions) -> id`, `activate_toast(cx, id)` | `ToastsEvent::Changed` |
| `TaskDefaultsStore` | `defaults` | `defaults: TaskDefaults` (clé `inser.agents.taskDefaults`) | `set_choice`, `set_mode`, `set_placement`, `set_workers`, `reset_choice`, `reset` | `TaskDefaultsEvent::Changed` |
| `ModelVisibilityStore` | `model_visibility` | `hidden` | `set_shown`, `show_all`, `hidden_of` | `Changed` |
| `DraftsStore` | `compose::drafts` | `drafts: BTreeMap<clé, Draft>`, `loaded`, `save_delay` (clé `NEW_DRAFT` = fil à venir) | `load`, `draft(key)`, `set_draft`, `flush -> bool`, `drop_draft`, `reset` | `DraftsEvent::Changed` |
| `AttentionStore` | `attention` | demandes, échecs, résultats, échéances et délégations à vérifier par profil | `activate`, `snooze`, `unsnooze`, `mark_read`, `wake`, `edit_profile_settings` | `AttentionEvent::Delivered` |
| `ThreadNav` | `thread::nav` | `find`, `jump: Option<NavRequest>` | `request_find`, `request_jump`, `request_decision`, `request_exact`, `request_composer` | `ThreadNavEvent::{Find, Jump, Decision, Request, Compose}` |
| `ReviewTabs` | `review::tabs` | `sets: HashMap<id, TabSet>`, `next_terminal` | `tabs`, `show(id, ReviewTab)`, `open_terminal`, `new_tab`, `close`, `apply(id, op) -> Applied { closed, emptied }`, `select`, `forget` (sans session : `NO_SESSION`) | `ReviewTabsEvent::Changed(id)` |
| `TaskFiles` | `review::files` | `tasks: HashMap<id, TaskFilesState{listings, expanded, preview}>` | `files_of`, `load_dir → Task`, `open_file → Task`, `refresh → Task`, `toggle_dir`, `close_preview`, `forget` | `TaskFilesEvent::Changed(id)` |
| `SessionPanel` | `review::panel` | fiches fermées par session (persistées), colonne mesurée par fenêtre, fiche flottante locale à la fenêtre | `set_inline`, `measured`, `fits`, `visible`, `toggle_for`, `close_for`, `dismiss_floating`, `open_for`, `reset_layout` | `SessionPanelEvent::Toggled(bool)` |
| `ReviewActions` | `review::actions` (`actions.ts`) | `slots: HashMap<id, ActionSlot{ask, asked_on, acting, error, rereading, notice, warning, link, undo, undo_of, fork_id, checkpoints, checkpoints_error, workspace, published, rebased}>` ; `slot_of`, `settled_mark(&AgentsStore, id)` | `slot`, `load(id) → Task`, `open(id, Ask)`, `edit(id, branch, message)`, `cancel`, `confirm(id) → Task` (relâche la session avant restaurer/annuler/rebaser ; réponse perdue → relecture), `dismiss_notice` | `ReviewActionsEvent::Changed(id)` |
| `SideChats` | `review::side` (`side.ts`) | `slots` (`fresh`, `starting`, `error`) ; `side_of`, `last_side_chat_in` | `slot`, `current(main, &AgentsStore)`, `fresh`, `dismiss_error`, `ask(main, question) → Task<bool>` (tâche en Plan via `start_task{side_of, on_error}`, ou `send`) | `SideChatsEvent::Changed(main)` |
| `Missions` | `review::missions` (`missions.ts`) | `slots: HashMap<mission_key, MissionSlot{view, error, selected, proposal, acting, action_error, retry, lost}>` | `slot(task, call)`, `select`, `read(task, call, turn)`, `propose`, `materialize`, `recover`, `retry` (→ `Task`) | `MissionsEvent::Changed(key)` |
| `TaskTerminals` | `review::terminals` (`terminals.ts`) | `views: HashMap<u64, TermView>` (PTY privés, via `inser_core::commands::terminal_*`) | `start(id, task_id, cols, rows)`, `write`, `resize`, `close_terminal → Task`, `close_task_terminals → Task`, `terminals_of` ; s'inscrit à `AgentsStore::on_session_release` | `Output{id, data}`, `Notice{id, text}`, `View{id}` |
| `ServerBoard` | `review::terminals::servers` | Dernier relevé daté par session, génération et adresse manuelle distincte. Un terminal local encore actif fournit le PID utilisé pour rapprocher ses descendants. Les autres processus restent observés. |

`SessionPanel::global(cx)` équipe la fenêtre principale. Chaque `SessionPanel::secondary(cx)`
partage avec elle les identifiants des fiches fermées en vue large, enregistrés sous
`inser.agents.closedSessionPanels`. La fiche est donc visible par défaut quand elle tient
à côté du fil. Sinon, seul `toggle_for` peut ouvrir la fiche flottante du fil mesuré.
`close_for` ferme la présentation visible et `dismiss_floating` ne ferme que la fiche
flottante. `open_for` reste réservé à la colonne. `set_inline` reçoit la mesure de la
fenêtre sans toucher au choix enregistré. Un changement de session ou de présentation
oublie l’ouverture temporaire, tout comme `reset_layout` quand le volet n’est plus montré.

Les fenêtres partagent aussi `SessionPanel::sections`. `PanelSections::edit` conserve sous
`inser.agents.sessionPanelSections` les couples (section, visible) dans l’ordre choisi.
La lecture ignore les entrées invalides et les doublons, puis ajoute les sections manquantes
avec leur visibilité par défaut. En cas d’échec de l’écriture la fiche conserve son état et
signale l’erreur. Les détails dépliés et le mode de personnalisation restent locaux à la fiche.

Mission pilotée (DEV-INS-8) : `Missions` tient aussi un tableau par coordinateur
(`board(task)`, `read_board(task, AlertRoute, cx)`, `decide(task, DecisionScope, PermittedAction,
&ShownView, cx)`, `answer`, `control_mission`) et ses alertes (`badged(task)`,
`clear_badge(task, cx)`, `take_system_alerts()`). Raccords des vues : le fil du coordinateur lit
la mission une fois par époque du lien et montre la révision proposée
(`inser_agents_ui::thread::timeline::mission_card`) ; la liste des sessions montre
`badged(task)` et appelle `clear_badge` sur `AgentsEvent::SessionOpened` (toute ouverture).
Les notifications système (`take_system_alerts`, lecture en arrière-plan) restent à raccorder
dans `inser-app`.

`review::open` : `open_file_link(task_id, &FileTarget, cx)`, `open_agents(task_id, agent, cx)`,
`open_mission(task_id, call, turn, cx)` (onglet de revue + volet actif + panneau de contexte).
`settings::session_link` : `task_info(&AgentsStore, id) -> TaskInfo`, `open_task(id, cx)`.

À faire par les vues (hors modèle) : l'émulateur de terminal (grille, thème, copier/coller,
ajustement à la taille, anti-rebond de 50 ms avant `resize`), la relecture toutes les 2 s de
l'onglet Mission, la coloration syntaxique, le choix de dossier (`prompt_for_paths`).
| `UsageActivityStore` | `settings::usage_activity_store` (`useUsageActivity.ts`) | `journal{read, unsupported}`, `local{read, warnings}` | `load_journal(force)`, `load_local(force)`, `drop_local` | `UsageActivityEvent::Changed` |
| `JournalPages` (une par page, `cx.new`) | `settings::journal` (`useJournal.ts`) | `events`, `revision` (change avec `events`), `error`, `missing`, `loading`, `more` (seule une page sans rien de nouveau prouve la fin), `older`, `older_error` | `new(JournalFilter, cx)` (pages de 100), `with_fill(JournalFilter, Option<JournalFill>, cx)` (page Journal : pages de 500, lecture d'appoint bornée), `reload` (une liste montrée reste jusqu'à la réponse complète), `load_older` (sans effet pendant une lecture ; curseur strict sur le noyau, `seq` + 1 sur Bash sans perdre ni doubler un même `seq` ; Approbations : une page courte prouve la fin), `set_filter`, `shows_older`, `reading`, `page`, `turn_changed` (page Journal : le début ou la fin d'un tour dans le filtre déclenche une relecture de la première page, une relecture à la fois) | `JournalPagesEvent::Changed` |

## Logique pure, module par module

- **Racine** : `catalog` (`Catalog`, `set_*`, `is_hidden`, `pinned_first`, `archived_ids`,
  `folder_key`, `with_project`…), `derive` (`display_state`, `COLUMNS`, `task_title`, `repo_name`,
  `known_repos`, `ago`, `by_activity`, `newest_first`, `merge_entries`, `file_tree`, `hunk_start`,
  `totals`), `search` (`fold`, `matches`, `search_palette`, `project_groups`, `shown_sessions`),
  `usage` (`UsageTarget`, `usage_key`, `meters_of`, `task_account`, libellés des fenêtres, `busiest`,
  `usage_level`), `usage_summary` (`UsagePeriod`, `UsagePrefs`, `period_range`, totaux, séries,
  formats), `usage_activity`, `defaults`, `model_choice` (`effort_notches`, `resolve_choice`),
  `model_visibility`, `new_session` (`announce`, `placement_holds`), `diagnostic`
  (`diagnostic_steps`, `diagnosis_text`), `zone` (fuseaux, nombres à la française).
- **Tirée des vues** : `add_project` (`AddProjectForm`, noms de dossiers, `clone_project`/
  `create_project` via `inser_core::projects`), `palette` (`palette_rows`, `PaletteAction`,
  `move_selection`), `session_list` (`list_ids`, `Selection`, `session_menu`, `by_shortcut`,
  `deletion_notice`), `sidebar` (`filter_menu`, `DeleteSessionsForm`).
- **`compose`** : `attachments` (`ATTACHMENT_LIMITS`, `read_files`, `limit_error`), `drafts`,
  `mentions` (`commands`, positions en octets UTF-8), `queue` (états d'un message, `next_step`,
  `enqueue`, `flying`, `delivered`, `proof_of`…), `storage` (`LocalStore`).
- **`thread`** : `approval`, `goals` (`goal_send`, `goal_actions`), `mission` (`read_mission`,
  `coordinator_of`, `worker_titles`), `agents` (sous-agents), `notices` (`describe_notice`),
  `rows` (`build_rows`, `plan_timeline`, `DisplayRow`, formats de durée), `changes`
  (`changes_card`), `context_usage`, `trust`, `find` (plages en octets UTF-8), `nav`.
- **`review`** : `copy` (textes des confirmations et résultats, `Ask`, `read_refusal`), `folder`,
  `files`, `tabs`, `panel` (`session_servers`, `session_pull_request` via inser-core), `links`
  (`file_link`), `home` (`walk_files`, `search_files`), `syntax` (`lang_of`, `diff_sides`,
  `interleave` : la coloration elle-même est faite par la vue, tree-sitter de gpui-kit),
  `code_lines`, `side_text`, `actions`, `side`, `missions`, `open` (`open_file_link`,
  `open_agents`, `open_mission`), `terminals`.
- **`settings`** : `pages` (`NamedPage`, `SettingsPage::{Named, Engine}`, `filter_nav`,
  `resolve_settings_page`, `engine_summary`), `follow` (`ActivityItem`, `record_activity`,
  `slot_groups`, `journal_summary`), `budgets`, `fallbacks`, `flags`, `mcp`, `opencode`,
  `providers`, `schedules` (`settings::schedules::Zone` à lui), `secret_field`, `secrets`, `trust`,
  `setup` (`engine_status`, `account_name`, `owner_label`, `update_offered`), `session_link`
  (`task_info`, `open_task`), `page_text`, `page_models` (Archivées, Approbations, Usage,
  Modèles, OpenCode, navigation des réglages au clavier).

## Écarts assumés avec l'original

- Positions de texte en octets UTF-8 (`find::match_ranges`, `mentions`) au lieu d'unités UTF-16.
- « Même objet rendu » (`toBe`) → `Option::None` pour « rien de changé » (`merge_entries`,
  `record_activity`) ou égalité.
- `setTimeout` du mock → `settle()`/`step()` ; réaffectation d'une méthode du mock en test →
  `set_override`.
- Tests DOM (happy-dom : focus, `aria-*`, rendu) : laissés aux vues ; leur logique est portée.

## Tâches du Board

Une tâche vit dans `inser.agents.backlog.v1.<profil>`. Elle conserve localement le titre et
la description, la source, le compte lecteur et la révision du ticket, son projet, son état
et son échéance (instant et décalage UTC au choix). La demande reste distincte du texte
externe, modifiable jusqu’à confirmation. Avant le départ, relecture du ticket et de la
ligne locale. Un changement impose de revoir le choix. L’écriture sous verrou remplace le
fichier en entier et réserve l’identité exacte transmise à `harness_start`.

Une admission incertaine reste à vérifier. Le rapprochement compare le profil, l’identité,
le projet et le moteur, sans renvoyer la demande. Une nouvelle tentative sur la même identité
requiert une vérification des sessions y compris archivées et du journal, puis un choix
explicite dans la connexion courante. Une autre tâche ou un autre compte ne peut pas
réutiliser cette vérification. La projection `BacklogStore::agenda` expose les échéances et
les contrôles d’admission, séparément des demandes provenant des fils.

### Départs d’un plan de travailleurs

Les commandes de départ concernent le coordinateur entier. La lecture de la liste des travailleurs, la possibilité de les lancer, l’état du plan et son pilotage ont quatre conditions distinctes dans `AgentsStore::plan_rights`. La consultation seule interdit tout envoi. `Missions::departures` rapproche le dernier journal relu des sessions et des blocages de l’hôte, sans annoncer un démarrage sur la seule foi d’une reprise. Le numéro de tentative provient de `plan.attempt_intent`, jamais du suffixe d’un identifiant.

`Missions::command` traite la pause et la reprise. Un arrêt passe uniquement par `stop_scope` puis `stop_plan`, sur la même connexion et après vérification de la portée affichée. Les Kernels 0.6.1 et 0.6.8 reçoivent uniquement la tâche et l’action. Leur verrou sérialise les admissions, sans figer la liste des travailleurs au moment du clic. Un travailleur lancé avant réception de l’ordre peut donc aussi être interrompu. Après un arrêt ou une réponse perdue, `reread_plan` interroge séparément l’état du plan et la liste des travailleurs. Une reconnexion n’émet aucun ordre différé.

## Fiche de revue de la session

Le suivi de CI est commun aux fenêtres du même profil, dépôt, numéro et compte.
Une vue garde un `CiFollow` jusqu'à l'arrêt, au changement de cible ou à sa
fermeture. L'historique reste daté. Un échec est signalé une fois par essai et
n'est plus montré comme actif quand un essai ultérieur a réussi.

La lecture des discussions est à la demande. L'actualisation du lien ne recharge
que les discussions déjà demandées sur la même révision. Un retour ancien
garde son extrait et son lien. Pour le côté de la tête, `review_jump` vérifie
la racine et la version de la session. Le contenu admis par `harness_read_file`
doit correspondre au blob Git du chemin et de la révision. Le texte vérifié
est celui de l'aperçu, figé et étiqueté avec la révision, même en fin de tour.
Le côté de la base reste consultable par le lien de la discussion originale.

## Actions de projet (US20)

`review::terminals::project_actions` suit `.inser/actions.json` (version 1) par copie : accords hors du dépôt liés au projet, à l'action et à l'empreinte exacte, journal durable des exécutions, portes des dépendances, idempotence des déclenchements, reprise sans relance. Store global `ProjectActions` (`global`, `try_global`, `set_global`) ; `open_session(task_id)` lit les racines strictes au journal (`task.created`), `use_storage` impose un stockage (fixture en mémoire). Voir le [guide](../../docs/actions-projet.md).

- **Hôte réel** : `CoreActionHost` (`core_host`) adossé à `inser_core::backend::project_actions` sur le runtime de `Core` : lecture, revérification juste avant le départ, lancement sans shell, arrêt du seul enfant détenu, sonde d'identité. `install_core_host(cx) -> Result<(), String>` l'inscrit sur le store global ; refusé sans `Core` ou sur le harness simulé. Sans hôte inscrit, `UnavailableHost` dit la fonction indisponible.
- **Libération (US21)** : `prepare_release(task_id) -> Task<Option<CloseReadiness>>` ouvre la session si besoin, déclenche les nettoyages approuvés (clé stable `close_event_key(task_id)` : un nouvel essai ne relance rien), attend leur fin (plus longue durée maximale + `CLEANUP_GRACE_MS`), puis rend `active`, `to_verify`, `cleanup_incomplete`, `keep_folder`. `WorktreeReleases::confirm` l'appelle avant de fermer les terminaux ; `keep_folder` donne `Obstacle::ProjectActions(CloseReadiness)` et aucun appel `harness_worktree_release`. L'obstacle figure aussi dans l'aperçu et dans chaque revérification (`actions_obstacle`). Rien n'est arrêté pour libérer : l'utilisateur arrête ou tranche dans le panneau. Sans actions connues pour la session (hôte indisponible, racines incertaines), la libération est inchangée.

## Contrôle MCP local (US42)

`settings::mcp::control` publie une sélection des métadonnées de session sur demande depuis les réglages. Le changement de profil coupe les connexions et révoque les clients, y compris si le chemin du projet est conservé. Voir la [recette de lecture locale](../../docs/controle-mcp.md).

## Demandes MCP (US43)

`AgentsStore::admit_external` revérifie le profil, le projet, la cible et le tour avant de passer par les chemins locaux. Une perte de réponse reste incertaine. Un changement de profil efface les demandes. Le [contrat des actions](../../docs/actions-mcp.md) détaille les limites du RPC d’arrêt.
