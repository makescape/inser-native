# inser-core — API publique

Backend d'inser sorti de `src-tauri`, sans Tauri. Comportement identique : chaque
ancienne commande `#[tauri::command]` est devenue une **fonction libre `pub` du même nom,
dans le même module**, qui prend l'état en premier paramètre au lieu de `State<'_, T>` /
`AppHandle`. Les paramètres suivants sont ceux de la commande, dans le même ordre
(camelCase côté JS → snake_case Rust : `onEvent` → `on_event`, `stateJson` → `state_json`).

## Aperçu local (US23)

Le module [backend::preview](src/backend/preview.rs) fournit `PreviewHost`, `PreviewTab`, les gestes et les décisions de navigation. Un lien de serveur vérifié est nécessaire. Le moteur tourne dans un processus séparé avec un profil temporaire par onglet. Voir [le contrat et les limites](../../docs/apercu-session.md).

## Bibliothèque locale

`store::library::Library` et `VersionAuthority` assurent la lecture filtrée,
la publication conditionnelle et la reprise par version. `LibraryError` est
non exhaustif. Une clé de requête réemployée pour un autre contenu produit
`requestReused`. Voir les [formats et limites](../../docs/bibliotheque-projet.md).

## Historiques CLI importés (US34)

Le module [backend::imports](src/backend/imports.rs) lit un seul fichier choisi par l'utilisateur avec
`read_history(provider, path, &limits)` : lecteurs versionnés distincts `codex-rollout-jsonl-v1` et
`claude-project-jsonl-v1`, chemin absolu, fichier ordinaire sans lien, même identité entre contrôle et
ouverture, tailles bornées par `HistoryLimits`. Il rend les messages (`HistoryMessage`), les lignes
illisibles isolées (`SkippedRecord`, `SkipReason`) et les comptes ignorés, sans jamais modifier
l'original. `probe_folder` qualifie un dossier de destination ou un worktree à adopter. La persistance,
la déduplication, la reprise et `may_dispose` sont dans `inser_agents::persist::imports`.

## Cycle de vie : `Core`

```rust
use inser_core::{Core, Paths};

let core = std::sync::Arc::new(Core::new(Paths::default_for_app())?); // std::io::Result<Core>
let rt = core.runtime();          // &tokio::runtime::Handle (multi-thread, possédé par Core)
// ... appels ...
core.shutdown();                  // aussi fait par Drop
```

| Élément | Rôle |
|---|---|
| `pub struct Paths { pub data_dir: Option<PathBuf>, pub local_data_dir: Option<PathBuf> }` | Remplace `AppHandle::path()`. |
| `Paths::default_for_app()` | `dirs::data_dir()/dev.inser.app` et `dirs::data_local_dir()/dev.inser.app` — les mêmes dossiers que Tauri (`%APPDATA%\dev.inser.app` / `%LOCALAPPDATA%\dev.inser.app` sous Windows) : la base des workspaces existante est reprise. |
| `Paths::packages_dir()` | `local_data_dir/codeharness` (paquets et journal du daemon, fichier `termorcharnessd.log` au nom historique gardé). |
| `Core::new(paths) -> io::Result<Core>` | Crée le runtime tokio, `AppState` (machine `local`), `HarnessState`, `LocalHistory`, puis ouvre la base dans `data_dir` comme le `setup` Tauri (un échec ne fait pas échouer `new` : voir `workspaces::store_status`). |
| `core.app: Arc<AppState>` | État des commandes fichiers/recherche/terminaux/git/LSP/SSH/workspaces. |
| `core.harness: Arc<HarnessState>` | Daemon du paquet sélectionné. |
| `core.app_update: Arc<AppUpdateState>` | Mise à jour d'inser lui-même (`Paths::app_update_dir()` : `local_data_dir/app-update`). |
| `core.history: Arc<LocalHistory>` | Cache des historiques locaux (Codex, Claude Code). |
| `core.runtime() -> &tokio::runtime::Handle` | **Toutes les fonctions `async` doivent tourner dans ce runtime** (elles utilisent `tokio::spawn`, `spawn_blocking`, la réactivité I/O). |
| `core.shutdown()` | Ce que faisaient `WindowEvent::Destroyed` + `RunEvent::Exit` : `AppState::shutdown()` (recherches annulées, terminaux tués, surveillances, serveurs LSP, connexions SSH fermées, base refermée) puis `HarnessState::shutdown()` (daemon arrêté, plus de redémarrage). Idempotent. `Drop for Core` l'appelle puis arrête le runtime (`shutdown_background`). |

Appel type depuis l'interface (les futures empruntent l'état : cloner l'`Arc<Core>`) :

```rust
let c = core.clone();
core.runtime().spawn(async move {
    let entries = inser_core::commands::fs_read_dir(&c.app, "local".into(), path).await;
    // renvoyer le résultat au fil de l'interface…
});
```

## Flux d'événements : `Sink<T>`

```rust
pub type Sink<T> = Arc<dyn Fn(T) + Send + Sync>;   // remplace tauri::ipc::Channel<T>
```

Appelé depuis n'importe quel fil du runtime, éventuellement plusieurs fois en parallèle ;
à l'interface de repasser sur son fil (canal, `AsyncApp::spawn`…). Tous les événements
sont `Debug + Clone + Serialize` (forme JSON inchangée : `#[serde(tag = …, rename_all = "camelCase")]`).

| Événement | Variantes |
|---|---|
| `commands::SearchEvent` | `Matches { files: Vec<FileMatches> }` (regroupés : 300 occurrences ou 60 ms) · `Done(SearchSummary)` · `InvalidPattern { message }` |
| `commands::TerminalEvent` | `Output { data: String }` (UTF-8 recousu) · `Exit { code: Option<i32> }` (dernier) |
| `backend::WatchEvent` (struct) | `{ paths: Vec<String> /* absolus */, rescan: bool }` |
| `lsp::LspEvent` | `Message { server, generation, message: Value }` · `Ready { server, generation, capabilities }` · `Crashed { server, message, restarting }` |
| `backend::ssh::SessionEvent` | `Lost { message }` signale la déconnexion. `backend::ssh::lost_message()` fournit le libellé localisé. `backend::ssh::LOST` conserve sa valeur française historique. |
| harness | `serde_json::Value` brut du daemon (updates du snapshot, `{"type":"harnessLost"}`) |

## Erreurs

- `backend::Result<T> = Result<T, BackendError>` (`Io`, `TooLarge`, `NotUtf8`, `InvalidPattern`, `ProgramNotFound`, `Other`). `Display` fournit le message destiné à l'utilisateur dans la langue active. Les diagnostics externes gardent leur langue d'origine.
- `store::Result<T> = Result<T, StoreError>` (dont `Unavailable(String)` : base non ouverte).
- Harness, usage, session : `Result<T, String>`.

## Machines

`commands::MachineKey = String` : `"local"` (`commands::LOCAL`) ou `"ssh:<user>@<alias>:<port>"`
(rendue par `remote::machine_attach` / `ConnectStep::Connected.machine`).

## Commandes — `inser_core::commands` (état : `&AppState`, i.e. `&core.app`)

| Ancienne commande | Signature |
|---|---|
| `fs_read_dir` | `async fn fs_read_dir(state: &AppState, machine: String, path: PathBuf) -> Result<Vec<DirEntry>>` |
| `fs_read_file` | `async fn fs_read_file(state: &AppState, machine: String, path: PathBuf) -> Result<String>` |
| `fs_write_file` | `async fn fs_write_file(state: &AppState, machine: String, path: PathBuf, contents: String) -> Result<()>` |
| `fs_save_file` | `async fn fs_save_file(state: &AppState, machine: String, path: PathBuf, contents: String, base: SaveBase) -> Result<SaveOutcome>` |
| `fs_list_files` | `async fn fs_list_files(state: &AppState, machine: String, root: PathBuf) -> Result<FileList>` (50 000 fichiers max, `truncated`) |
| `fs_exists_dir` | `async fn fs_exists_dir(state: &AppState, machine: String, path: PathBuf) -> Result<bool>` |
| `search_start` | `async fn search_start(state: &AppState, id: u32, machine: String, root: PathBuf, query: SearchQuery, on_event: Sink<SearchEvent>) -> Result<()>` — se termine quand la recherche est finie ; `id` choisi par l'appelant, une recherche de même `id` est annulée. |
| `search_cancel` | `fn search_cancel(state: &AppState, id: u32)` |
| `terminal_spawn` | `async fn terminal_spawn(state: &AppState, machine: String, cwd: Option<PathBuf>, cols: u16, rows: u16, on_event: Sink<TerminalEvent>) -> Result<TerminalInfo>` (`TerminalInfo { pub id: u32, pub shell: String, pub local_pid: Option<u32> }`) |
| `terminal_write` | `async fn terminal_write(state: &AppState, id: u32, data: String) -> Result<()>` |
| `terminal_resize` | `async fn terminal_resize(state: &AppState, id: u32, cols: u16, rows: u16) -> Result<()>` |
| `terminal_kill` | `async fn terminal_kill(state: &AppState, id: u32) -> Result<()>` |
| `watch_start` | `async fn watch_start(state: &AppState, id: u32, machine: String, root: PathBuf, on_event: Sink<WatchEvent>) -> Result<()>` |
| `watch_stop` | `fn watch_stop(state: &AppState, id: u32)` |
| `git_discover` | `async fn git_discover(state: &AppState, machine: String, root: PathBuf) -> Result<git::Discovery>` (`Missing` · `NotRepo` · `Repos { repos }` · `Error { message }`) |
| `git_status` | `async fn git_status(state: &AppState, machine: String, repo: PathBuf) -> Result<git::GitStatus>` |
| `git_stage` / `git_unstage` | `async fn git_stage(state: &AppState, machine: String, repo: PathBuf, paths: Vec<String>) -> Result<()>` (idem `git_unstage`) |
| `git_stage_all` / `git_unstage_all` | `async fn git_stage_all(state: &AppState, machine: String, repo: PathBuf) -> Result<()>` (idem) |
| `git_discard` | `async fn git_discard(state: &AppState, machine: String, repo: PathBuf, tracked: Vec<String>, untracked: Vec<String>) -> Result<()>` |
| `git_status_for_commit` | `(state, machine, repo) → (MachineLease, GitStatus, Option<git::CommitSnapshot>)`. L’index et la liste proviennent de la même lecture. |
| `git_commit_leased` | `(state, &lease, repo, &snapshot, message) → GitOutput`. Refus si la connexion, la racine, la branche, HEAD ou les objets indexés ont changé. La dernière vérification précède Git. Un processus concurrent ou un hook peut encore modifier l’index. |
| `git_commit` | `async fn git_commit(state: &AppState, machine: String, repo: PathBuf, message: String) -> Result<git::GitOutput>` |
| `git_pull` / `git_push` | `async fn git_pull(state: &AppState, machine: String, repo: PathBuf) -> Result<git::GitOutput>` (idem) |
| `git_init` | `async fn git_init(state: &AppState, machine: String, root: PathBuf) -> Result<()>` |
| `git_show` | `async fn git_show(state: &AppState, machine: String, repo: PathBuf, revision: git::Revision, path: String) -> Result<Option<String>>` (`Revision::Head` / `Index`) |
| `lsp_start` | `async fn lsp_start(state: &AppState, machine: String, root: String, key: String, on_event: Sink<LspEvent>) -> Result<lsp::StartOutcome>` (`Ready { server, generation, name, capabilities }` · `Missing { programs }` · `Failed { name, message }` · `Unsupported`) |
| `lsp_send` | `async fn lsp_send(state: &AppState, server: u32, generation: u32, messages: Vec<serde_json::Value>) -> Result<()>` |
| `lsp_stop` | `fn lsp_stop(state: &AppState, server: u32)` (rend une référence) |
| `lsp_stop_all` | `fn lsp_stop_all(state: &AppState)` |
| `lsp_detect` | `async fn lsp_detect(state: &AppState, machine: String) -> Result<Vec<lsp::servers::FamilyDetection>>` |

`AppState` expose aussi : `backend_for(&str) -> Result<Arc<dyn Backend>>`, `attach_machine`,
`replace_machine`, `remove_machine`, `drop_machine`, `reset_machines`, `shutdown`, et les champs
`remote`, `lsp`, `store`, `store_warning`.

### Enregistrement conditionnel et opérations confirmées

`AppState::machine_lease(&str) -> Result<MachineLease>` associe une clé à la connexion
et à sa génération. Après une reconnexion, une opération avec l’ancien bail ne peut pas
partir sur le nouvel hôte, même pour un chemin et un nom SSH identiques.

- `fs_read_file_leased(state, &lease, path)` vérifie le bail avant et après lecture.
  Calculer `backend::DiskVersion::of(text.as_bytes())` avant de normaliser les fins de ligne.
- `fs_save_file_leased(state, &lease, path, contents, base)` reprend la condition de
  `fs_save_file`. Utiliser `SaveBase::Version(version)` après une lecture, `Missing` pour
  une création. `Any` conserve le comportement sans condition de `fs_write_file`.
  La comparaison locale ou SFTP et la copie de secours avant réécriture sur place
  sont limitées à 20 Mio ou à la taille de la version attendue si elle est supérieure.
  Un fichier qui dépasse cette limite, y compris pendant la lecture, provoque une
  erreur avant tout remplacement ou troncature. Aucune empreinte partielle n’est rendue.
  `SaveOutcome::Saved(version)` donne la nouvelle référence. `Conflict(DiskState)`
  conserve la cible intacte et indique `Missing` ou `Present(version)`. Une erreur
  d’entrée-sortie ne vaut jamais confirmation d’enregistrement. Le bail est revérifié
  après l’écriture. Si la connexion change avant réception du résultat par l’interface,
  `AppState::check_save_lease` permet de garder le tampon modifié. L’ancien hôte a pu
  recevoir la sauvegarde, le nouvel hôte nécessite une comparaison.
- Un remplacement SFTP exige le renommage atomique du serveur. L’écriture prépare un
  fichier voisin puis revérifie la cible. Une modification extérieure entre le dernier
  contrôle et le renommage reste possible. SFTP v3 ne garantit pas la conservation
  des liens physiques, des ACL et des attributs étendus.
- `git_status_leased(state, machine, repo)` rend le bail et le statut. Pour abandonner
  des changements, préparer `git_discard_plan(state, &lease, repo, entries)` avant la
  confirmation, puis transmettre ce plan à `git_discard_leased`. Chaque lot vérifie le
  dépôt et les fichiers avant la commande Git. Si un autre programme intervient après
  un premier lot, l’erreur indique la partie déjà traitée. Relire le statut du dépôt
  avant toute nouvelle tentative. Pour pousser, utiliser
  `git_push_probe` puis `git_push_to(state, &lease, repo, target, publish)`.
  `PushProbe::Upstream` désigne la cible suivie. `Publish { choices, skipped }` demande
  un choix explicite. `Blocked` porte la raison du refus. La cible fixe le commit,
  la branche et le distant. Toute décision périmée nécessite une nouvelle lecture.
  Après le premier envoi, le suivi est vérifié avant d’écrire chaque clé, y compris
  l’adresse du distant. Si la configuration change entre les écritures, le résultat
  précise ce qui a été fait. Relire le suivi avant de réessayer. L’envoi a déjà réussi.
  Aucun sous-module n’est poussé. La dernière des deux clés lues par Git décide, et
  une entrée invalide bloque l’envoi même si une autre la suit. `push.recurseSubmodules=check|on-demand` ou
  `submodule.recurse=true` donnent `--recurse-submodules=check` (push refusé par Git si
  un commit de sous-module référencé n’est publié nulle part). `only` et les valeurs
  rejetées par Git donnent `Blocked` avant tout envoi.

## SSH et machines — `inser_core::remote` (état : `&AppState`)

| Ancienne commande | Signature |
|---|---|
| `ssh_hosts` | `fn ssh_hosts(state: &AppState) -> Result<HostList>` (`{ hosts: Vec<HostEntry>, config_path, warnings }`) |
| `ssh_connect` | `async fn ssh_connect(state: &AppState, target: ConnectTarget, on_event: Sink<SessionEvent>) -> Result<ConnectStep>` |
| `ssh_trust_host` | `fn ssh_trust_host(state: &AppState, token: u32) -> Result<()>` |
| `ssh_answer` | `async fn ssh_answer(state: &AppState, token: u32, secret: Option<String>) -> Result<ConnectStep>` |
| `ssh_cancel` | `fn ssh_cancel(state: &AppState, token: u32)` |
| `ssh_read_dir` | `async fn ssh_read_dir(state: &AppState, session: u32, path: PathBuf) -> Result<Vec<DirEntry>>` |
| `machine_attach` | `fn machine_attach(state: &AppState, session: u32) -> Result<MachineKey>` |
| `machine_release` | `fn machine_release(state: &AppState, key: String)` |
| `machine_replace` | `fn machine_replace(state: &AppState, key: String, session: u32) -> Result<()>` |
| `machines_reset` | `fn machines_reset(state: &AppState)` (au démarrage de l'interface) |

`ConnectTarget { pub host: String, pub user: Option<String>, pub port: Option<u16>, pub hostname: Option<String> }`.
`ConnectStep` : `Connected { session, info: SessionInfo, machine }` · `UnknownHost { token, host, port, fingerprint, algorithm, other_types }` (→ `ssh_trust_host` puis reconnecter) · `NeedSecret { token, prompt: SecretPrompt }` (→ `ssh_answer`) · `Failed { error: ConnectError }`.

## Workspaces — `inser_core::workspaces` (état : `&AppState`)

| Ancienne commande | Signature |
|---|---|
| `store_status` | `fn store_status(state: &AppState) -> StoreStatus` (`{ ok: bool, warning: Option<String> }`) |
| `workspace_list` | `fn workspace_list(state: &AppState) -> store::Result<Vec<WorkspaceSummary>>` |
| `workspace_load` | `fn workspace_load(state: &AppState, id: i64) -> store::Result<WorkspaceData>` |
| `workspace_last` | `fn workspace_last(state: &AppState) -> store::Result<Option<i64>>` |
| `workspace_create` | `fn workspace_create(state: &AppState, name: Option<String>, folders: Vec<FolderSpec>) -> store::Result<WorkspaceData>` |
| `workspace_set_folders` | `fn workspace_set_folders(state: &AppState, id: i64, folders: Vec<FolderSpec>) -> store::Result<Vec<FolderRow>>` |
| `workspace_save_session` | `fn workspace_save_session(state: &AppState, id: i64, state_json: String) -> store::Result<()>` |
| `workspace_rename` | `fn workspace_rename(state: &AppState, id: i64, name: Option<String>) -> store::Result<()>` |
| `workspace_delete` | `fn workspace_delete(state: &AppState, id: i64) -> store::Result<()>` |
| `workspace_set_last` | `fn workspace_set_last(state: &AppState, id: Option<i64>) -> store::Result<()>` |
| `workspace_export` | `fn workspace_export(state: &AppState, id: i64, file: PathBuf) -> store::Result<()>` |
| `workspace_import` | `fn workspace_import(state: &AppState, file: PathBuf) -> store::Result<i64>` |

Synchrones (SQLite sous verrou, requêtes courtes). `FolderSpec` : `Local { path }` · `Ssh { alias, user, host, port, path }`.
`open_store(state, dir)` est appelé par `Core::new`.

## Projets — `inser_core::projects` (machine locale, sans état)

| Ancienne commande | Signature |
|---|---|
| `project_clone` | `async fn project_clone(id: u32, url: String, dest: PathBuf) -> backend::Result<()>` |
| `project_clone_cancel` | `fn project_clone_cancel(id: u32)` |
| `project_create` | `async fn project_create(path: PathBuf) -> backend::Result<()>` |

## Revue GitHub de la session

Sur Mac ou Windows pris en charge, `session_panel::servers::survey_servers` date les écoutes
attribuables à la session. `verify_server` vérifie de nouveau le dossier et l’identité du
processus au clic. `verify_manual` distingue les adresses locales saisies des observations.
Le PID local fourni par `TerminalInfo` reste en mémoire et ne figure pas dans la réponse
sérialisée. Un terminal distant ne fournit aucun PID local.

La lecture de la PR dans `session_panel::pr_link` qualifie le dépôt et le compte.
La branche du dossier de la session peut suggérer une PR. Le choix reste local
au profil et à la tâche. Une URL de comparaison ne donne pas de numéro de PR.

Sur demande, `session_panel::pr_ci::read` relit la PR et le compte autour des
[contrôles](https://docs.github.com/en/rest/checks/runs), des statuts et des
[règles de branche](https://docs.github.com/en/rest/branches/branch-protection).
Les essais sont numérotés par identifiants croissants pour chaque nom et
application. Ce rang parmi les résultats reçus ne vaut pas numéro d'exécution
de workflow. Le résultat de la fusion provisoire est séparé de celui de la tête.
Une page incomplète ou une exigence illisible empêche de conclure à la réussite.
Le verdict de la CI seul ne donne jamais l'autorisation de fusionner.

`session_panel::pr_discussions::read_discussions` suit séparément les pages
de commentaires, de revues et de [fils du diff](https://docs.github.com/en/graphql/reference/pulls).
Une unique requête GraphQL de lecture utilise `fullDatabaseId`. Les textes sont
des données externes. La lecture borne les pages, respecte les délais annoncés
par la forge et ne journalise pas les sorties brutes.

Le module `session_panel::pr_stack` qualifie la PR liée, le compte et le profil dans
`StackScope`. `read_checked` et `StackProjection` décrivent les couches et les relations
incertaines. `prepare` calcule l’aperçu d’une seule étape. `execute` contrôle son empreinte
et relit la pile. `squash_gate` protège la fusion. Le transport GitHub des piles ne propose
que des lectures. Les essais utilisent `StackDouble`. Voir les [piles de PR](../../docs/piles-pr.md).

## Harness — `inser_core::harness` (état : `&Arc<HarnessState>`, i.e. `&core.harness`)

Le catalogue historique accepte RPC 1 et 2. Sur un profil vierge macOS Apple Silicon,
Stable et Dernière installent le Kernel RPC 4 épinglé par le client (source `épinglé`).
La version, l’URL, la taille et l’empreinte viennent du client. L’installation vérifie
l’archive puis les fichiers annoncés par son manifeste. Un paquet tiers ou local peut aussi
activer Orcharness RPC 4 après vérification de `harness_status.rpcProtocol`. Son profil par défaut est
`local_data_dir/orcharness`. Une valeur explicite de `ORCHARNESS_KERNEL_DATA` prime.
Les sessions dépendent de ce profil et le noyau en mode stdio en garde le verrou exclusif.

`INSER_HARNESS_PACKAGE` prime sur le paquet d’une préversion et sur un choix manuel.
La feature macOS `local-preview` utilise `dev.inser.app.preview`. Elle vérifie
l’empreinte du manifeste intégrée lors de la compilation avant le lancement.
`fixed_package_reason()` explique le refus des installations et retraits manuels
quand le paquet a été imposé. `HarnessState::check_kind_change` vérifie le mode du
profil avant d’enregistrer Bash, incompatible avec le service Kernel persistant.

Une build de debug lancée depuis `<cible>/debug` offre aussi la source du harness
(`harness::dev_link`) : `Dev`, le paquet lié par `orcharness-dev`, ou `Latest`, celui d’un
Inser publié. `harness_source_watch(state, Sink<DevStatus>)` suit le choix (`orcharness-source`),
le lien et le constructeur (`orcharness-dev.json`). Les fichiers sont lus au premier démarrage du
processus ; la sélection active vit ensuite en mémoire, et les redémarrages ordinaires la gardent.
`harness_source_prepare(state, choix)` vérifie le paquet (et télécharge Dernière) sans rien prendre
ni toucher au daemon ; s’il tourne déjà, seul le choix se garde. Sur confirmation,
`HarnessState::commit_source` garde le choix et rend la sélection active, puis la fenêtre redémarre
le harness comme pour un changement d’hôte ; il ne prend rien (`false`) si une autre version
publiée est désignée depuis la préparation. Refusé quand « Continuer » est choisi ou qu’un service
tient le profil. Seuls les rappels de la préparation du catalogue se taisent sous Dev : un échec de
démarrage ou un retour arrière se dit. `DevStatus::waiting` dit ce que les
fichiers désignent d’autre (une nouvelle build). Dev en marche, le catalogue ne propose rien, comme
pour tout paquet local, et un téléchargement commencé avant ne se montre plus ni ne laisse
d’écran de redémarrage ouvert. `start_service` adopte la sélection des fichiers, que lit son propriétaire. `INSER_HARNESS_PACKAGE`, `INSER_E2E_ROOT`,
la préversion et une build de release ignorent ce lien. `HarnessState::fixed_package_reason`
ajoute le paquet Dev choisi aux refus de la fonction du même nom.

Un choix manuel prime sur l’installation automatique. Une réparation garde la famille
du profil et refuse une version antérieure à celle que désigne le pointeur endommagé.
Le dernier paquet démarré et vérifié peut servir de repli. Si la famille est incertaine,
le diagnostic indique comment réinstaller explicitement le paquet.

Avec la feature `automation`, `HarnessState::automation_profile(epoch)` indique l’état
de la connexion observée par `harness_status`. Le résultat prêt contient la famille,
le protocole, le dossier, l’époque et l’éventuel repli Bash vers Kernel. Quand
`INSER_E2E_ROOT` est défini, les appels de démarrage, de reprise, d’envoi et de guidage
exigent le dossier physique de cette famille sous la racine du scénario. Une relance ou
une réinscription invalide la preuve. Cette commande est absente du binaire distribué.

Pour une carte Kernel `fs.write`, le client retrouve le dossier de travail dans
`task.created` et compare les métadonnées de la cible entre la demande et l’accord.
Un changement ou un dossier impossible à établir bloque l’accord. Le refus reste possible.
Ce contrôle porte sur les cartes soumises à approbation. En mode Auto, le Kernel peut
écrire des fichiers ordinaires sans présenter de carte.

Toutes passent par `tokio::task::spawn_blocking` : à appeler dans le runtime de `Core`.

| Ancienne commande | Signature |
|---|---|
| `harness_package` | `async fn harness_package(state: &Arc<HarnessState>) -> Result<PackageView, String>` (`{ name, build, packageRpc, source, recovery, warning, running, pending, kind, daemon, notice, bash }`) — lance le daemon au besoin. |
| `harness_package_update` | `async fn harness_package_update(state: &Arc<HarnessState>) -> Result<UpdateView, String>` (`Local` · `UpToDate` · `Pending { build }`) — prépare maintenant la dernière version du canal (même une version qui n'a pas démarré). |
| — | `fn harness_update_watch(state: &Arc<HarnessState>, on_status: Sink<UpdateStatus>)` : l'état de la mise à jour tout de suite puis à chaque changement (`{ channel, phase, release, installed, latest, ahead, outOfCatalog, firstInstall, rollback }`, `phase` : `idle` · `checking` · `downloading { received, total }` · `verifying` · `ready` · `failed { reason }` · `installing`) ; lance la préparation de l'heure. |
| — | `fn harness_set_channel(state: &Arc<HarnessState>, channel: Channel)` (`Stable` · `Latest`) : à poser avant l'abonnement ; changé, le catalogue du canal est relu. |
| — | `async fn harness_update_apply(state: &Arc<HarnessState>) -> Result<Applied, String>` (`Updated { build }` · `RolledBack(Rollback { failed, restored, reason, tail })` · `Failed { reason, tail }`) : redémarre sur la version prête, revient au paquet de repli si elle ne démarre pas. |
| `inser_trust_status` | `trust_status(state)` lit l’hôte des réglages. Sous Bash, cet hôte est le Kernel associé. Une connexion perdue interrompt la lecture. |
| — | `Route::flags_at(name, on, expected)` compare le chemin confirmé à celui de l’hôte courant sous le verrou d’écriture. Le chemin fourni ne choisit jamais la destination. |
| `harness_call` | `async fn harness_call(state: &Arc<HarnessState>, method: String, params: Value) -> Result<Value, String>` (méthodes `harness_*` seulement) |
| — | `async fn harness_relay(state: &Arc<HarnessState>, method: String, params: Value, to: RelayAccount) -> Result<Value, String>` vérifie la destination, la connexion et les limites retournées par le daemon avant `harness_send` ou `harness_resume`. Si `is_account_refusal` reconnaît l’erreur, aucun appel de session n’a été lancé. |
| `harness_subscribe` | `async fn harness_subscribe(state: &Arc<HarnessState>, on_event: Sink<Value>) -> Result<Value, String>` (rend le snapshot ; le dernier abonné reçoit les updates) |
| `harness_flags_file_set` | `async fn harness_flags_file_set(state: &Arc<HarnessState>, name: String, on: Option<bool>) -> Result<harness::Written, String>` |
| `harness_stop` | `async fn harness_stop(state: &Arc<HarnessState>) -> Result<(), String>` |
| `harness_diagnose` | `async fn harness_diagnose(state: &Arc<HarnessState>) -> Result<Diagnosis, String>` (`{ steps: Vec<Step>, log_path, local }`) |

`HarnessState::new(packages_dir: Option<PathBuf>)` ; `HarnessState::set_channel(channel)` ; `HarnessState::shutdown()`. Refus du démarrage sans paquet : `NO_PACKAGE` (catalogue injoignable), `NO_RELEASE` (le canal n'a rien pour `TARGET`, ou son catalogue répond 404).

## Mise à jour d'inser — `inser_core::app_update` (état : `&Arc<AppUpdateState>`, i.e. `&core.app_update`)

L’app lit son catalogue signé sur `https://inser-releases.pulseview.app/` sans repli.
Stable utilise `inser-catalog.json` et Dernière utilise `inser-catalog-latest.json`.
Seule l’adresse exacte `https://inser-releases.pulseview.app/v{version}/inser-{cible}.tar.gz`
de l’entrée est acceptée. Le module `catalog` reste partagé avec le harness historique
(clés Ed25519, choix du canal, téléchargement par curl, contrôle de taille et de SHA-256, extraction).
Une préversion locale (`local-preview`), une build `+dev` ou une ancienne `0.0.X` en bundle relève de `Provenance::LocalBundle`.
Elle ne recherche et n’installe aucune mise à jour par catalogue.
Seul un bundle macOS de distribution se met à jour (`Install::detect()` : `INSER_APP_BUNDLE`, sinon `…/X.app/Contents/MacOS/<exe>`).

Lors d’une recherche manuelle, un 404 du catalogue ou un catalogue signé sans version de cette cible donne `AppCheck::EmptyChannel { channel }`. L’état `empty_channel` s’applique au seul canal lu et n’affiche aucune pastille. Une version déjà installée donne `UpToDate`. Une erreur de lecture, de signature ou de validation reste une erreur.


| Élément | Signature |
|---|---|
| `BUILD` | `pub const BUILD: &str` : `INSER_BUILD` à la compilation, sinon `<version>+dev`. |
| — | `fn app_update_watch(state: &Arc<AppUpdateState>, on_status: Sink<AppUpdateStatus>)` : l'état tout de suite puis à chaque changement (`{ build, provenance, channel, phase, release, latest, ahead, rollback }`, `provenance` : `bundle` · `development` · `unsupported`, `phase` comme le harness) ; lance le démarrage une fois (retour arrière lu, ménage, préparation tout de suite puis toutes les heures). |
| — | `fn app_update_set_channel(state: &Arc<AppUpdateState>, channel: Channel)` : à poser avant `app_update_watch` ; changé ensuite, le catalogue est relu. |
| — | `async fn app_update_check(state: &Arc<AppUpdateState>) -> Result<AppCheck, String>` (`Unavailable` · `EmptyChannel { channel }` · `UpToDate` · `Ready { build }` · `Commits { count }`) : relit le catalogue maintenant ; une build qui n'a pas démarré n'est pas reproposée. |
| — | `async fn app_update_prepare_restart(state: &Arc<AppUpdateState>) -> Result<PreparedRestart, String>` vérifie le bundle et prépare le script. La fenêtre recontrôle les fichiers modifiés. Abandonner la préparation laisse l’app ouverte. Appeler `launch()` puis quitter dans le même tour si le lancement réussit. |
| — | `async fn app_update_apply(state: &Arc<AppUpdateState>) -> Result<String, String>` conserve le lancement direct de `swap.sh` et rend la build visée. |
| — | `AppUpdateState::mark_started()` : écrit `started.txt` (la build), le marqueur de démarrage sain ; à appeler une fois la fenêtre ouverte. `AppUpdateState::shutdown()` : arrête un téléchargement en cours. |

Le dossier `app-update/` contient `<build>/inser.app` (prêt), `started.txt`, `swap.sh`, `swap.lock/`, `swap.transaction`, `swap.log` et `rollback.txt` (`failed=`, `restored=`, `rejected=yes|no`, `reason=`, ligne vide, fin du journal). La reprise exige le reçu correspondant dans le répertoire privé voisin du bundle. La signature et l’évaluation de macOS sont contrôlées à la préparation et avant le remplacement.

## Divers

| Ancienne commande | Signature |
|---|---|
| `app_usage` | `usage::app_usage() -> impl Future<Output = Result<Usage, String>>` (`Usage { total, app, harness, other: Part }`, `Part { cpu: Option<f64>, memory: u64, processes: usize }`) |
| `bash_activity` | `local_activity::bash_activity(harness, since_ms, until_ms) -> Result<Report, String>` lit le profil Bash associé après vérification de son origine et exclusion des sessions Kernel. |
| `local_activity` | `local_activity::local_activity(history: &Arc<LocalHistory>, harness: &Arc<HarnessState>, since_ms: i64, until_ms: i64) -> Result<Report, String>` (async ; `Report { providers: Vec<ProviderSlots>, warnings }`) |
| `session_servers` | `session_panel::session_servers(roots: Vec<String>) -> Result<Vec<Server>, String>` (async) |
| `session_pull_request` | `session_panel::session_pull_request(repo: PathBuf) -> Result<Option<PullRequest>, String>` (async) |

## Non repris

- `tauri-plugin-dialog` : les dialogues de fichiers (ouvrir un dossier, export/import) sont à faire côté interface (ex. `rfd` ou GPUI `prompt_for_paths`).
- `tauri::generate_handler!`, fenêtres, icônes, `tauri.conf.json`, `capabilities/`.

## Fonctionnalité `test-server`

`cargo run -p inser-core --example ssh_test_server --features test-server -- <servi> <home>` :
serveur SSH en mémoire (`inser_core::test_server`), comme avant.

## Comparaison Git du dossier de session

`git::worktrees` tient les copies de travail de `/wt`, sur cette machine : `list`, `create`
(branche `wt/<nom>`, dossier `<dépôt>.worktrees/<nom>`), `remove` (`Removal::Unfinished` tant que
`force` n’est pas donné) et `file_count`.

`git::compare::compare(backend, repo, scope, generation)` compare deux révisions,
une branche depuis son ancêtre commun ou l’état local. La racine Git doit être celle
du dossier. Les lignes et les noms viennent de la même commande. Les limites et
les omissions sont explicites, notamment pour les binaires et les fichiers non suivis.

## Association expérimentale

`harness::attachment::pairing` gère les invitations à usage unique et les reçus du poste. L’appareil vérifie le compte, la destination, le périmètre et les dates du reçu. Une réponse incertaine exige une relecture. Le transport de production est indisponible. Voir [le contrat](../../mobile/contract/PAIRING.md) et [la recette](../../docs/association-appareils.md).

## Contrat mobile expérimental

Le module `harness::mobile` définit les types de projection du [contrat v1](../../mobile/contract/README.md).
`Access` croise les droits de l’association et les capacités de l’hôte. `HostSource` limite
chaque lecture aux projets accordés. Le client rapproche les événements par curseur et garde
une décision incertaine dans `DecisionSlot` jusqu’à vérification du reçu correspondant.
Ces fonctions pures ne fournissent aucun accès réseau. Le double des deux hôtes est limité aux tests.

## Tickets du Board

Le module `backend::tickets` lit les issues de GitHub.com par des requêtes GET de GitHub CLI.
Linear utilise trois documents GraphQL de lecture à destination fixe. Pour activer cette
source, définir explicitement `INSER_LINEAR_READ_HEADERS` pour le processus Inser. La valeur
est le chemin absolu d’un fichier d’en-tête privé existant, extérieur au dépôt. Il doit être
réservé à son propriétaire sous Unix (0600), sans lien symbolique et limité à 4 Kio.
Le fichier contient une seule ligne `Authorization` au [format Linear](https://linear.app/developers/graphql)
avec un accès de lecture limité aux équipes souhaitées. Ne jamais déposer cette valeur dans
les réglages, un ticket ou le dépôt. Le [curl du système](https://curl.se/docs/manpage.html#-H)
lit lui-même ce fichier. Il ne suit aucune redirection et ignore sa configuration utilisateur.

Le compte et l’organisation sont relus avant et après le chargement. La liste s’arrête à
quatre pages de 50 éléments. Une pagination tronquée est signalée. Une erreur GraphQL, un
changement d’identité ou une réponse de provenance incohérente ne donne aucun résultat.
Les jeux de données de recette nécessitent un harness simulé, la fonctionnalité
`automation` et le déclencheur `INSER_MOCK_TICKETS=us35`.

## Rattachement des hôtes Agents

Le module `harness::attachment` sépare l’autorité du poste (`Authority`) et l’état d’un client (`client::Desk`). `Transport::call` s’adresse à un hôte désigné. En production, `Unavailable` refuse toute opération et `availability` donne le motif. Le service local n’étend jamais ces droits. `remote_key` qualifie les brouillons par hôte et session. `web` produit les pages sans script et lit les formulaires. `Bench::open` exige ensemble la feature `automation`, `INSER_HARNESS=mock` et `INSER_ATTACH_RECIPE=us44`. Voir le [contrat et les limites](../../docs/rattachement-agents.md).

## Copies de comparaison Git

`git::trial::read_repo` relit la révision, la branche et les exclusions.
`prepare_copy` prépare une copie détachée identifiée par la tentative.
`copy_base` donne la révision de la copie. `verify_copy` valide à nouveau le
dépôt commun, le dossier et la révision avant l’admission. Les fonctions
sont asynchrones. Une erreur laisse la copie disponible pour examen.

## Sélection d’une fenêtre

`backend::window_capture::WindowPicker` demande une fenêtre à la suite d’un
geste explicite. Le titre n’identifie jamais la cible. `capture_selected`
contrôle le jeton et l’échelle avant de transmettre une seule image RGBA
bornée à 8 192 pixels de côté et 16 777 216 pixels en tout. Le tampon est
effacé à sa libération. Le sélecteur système macOS 14 exige un SDK compatible
lors de la compilation. L’ajout manuel reste disponible sur les autres postes.
Le double de test appartient aux tests et à la fonctionnalité `automation`.

## Appareils virtuels (US26)

`backend::devices::DeviceBench::new(machine, adapters, Ledger::open(dossier), clock)`
réunit un adaptateur par plateforme : `ios::SimctlAdapter` (`simctl` du dossier
développeur, jamais `xcrun`) et `android::AdbAdapter` (`adb` et `emulator`, seulement
les `emulator-*`). Construire le service n’exécute aucun outil. `tools()` vérifie la
présence des fichiers sans les lancer. `list(&UserGesture)` n’interroge les outils
qu’après un geste explicite. Les appareils physiques et les états inconnus sont refusés.

`reserve(&Holder::new(profil, session), plateforme, &id)` crée une réservation
exclusive de 15 minutes, une entrée par génération liée atomiquement dans le journal.
Deux sessions, même dans deux instances, ne détiennent jamais la même cible, et une
entrée illisible rend la cible incertaine. Le `Lease` rendu borne les opérations
suivantes à cette cible : `boot(lease, &UserGesture)` (un effet incertain n’est jamais relancé),
`apps`, `open(lease, OpenConsent)` (accord lié au bail et à l’application, sans
installation), `capture(lease, &UserGesture)` (un `CapturedFrame` d’US25, seulement
pour la cible réservée), `refresh(lease, &UserGesture)` (relit l’état, sans rien
démarrer ni arrêter) et `release(lease)`, qui vérifie le bail dans le journal et
publie la libération sans appeler aucun outil ni éteindre l’appareil.

`shutdown(lease, StopConsent::confirmed(&reservation), &UserGesture)` éteint la cible
d’un simulateur iOS après la question confirmée : l’accord porte le bail, la génération,
l’UDID et le nom montrés (`StopConsent::{device, name, generation}`), et tout écart refuse
sans commande (`StaleConsent`). `Platform::can_shut_down()` est faux pour Android : le
service refuse alors avant tout outil (`ShutdownNotOffered`), et `AdbAdapter` n’arrête
jamais rien. Le verrou exclusif de l’appareil est pris sans attendre (`Stopping`,
`InUse` sinon) ; l’unique `simctl shutdown` en reçoit un duplicata (`StopLock`) comme
entrée standard, si bien qu’il reste tenu tant que l’outil vit, même si Inser meurt.
L’échéance est absolue, fixée à l’appel (`STOP_BUDGET`, 60 s monotones) ; au délai,
l’outil est tué puis sa fin attendue `tools::STOP_TOOL_WAIT` (10 s) au plus avant le
déverrouillage. Fin non constatée : `ToolFailure::NotEnded` puis `DeviceError::ToolNotEnded`
(détail : l’erreur d’arrêt ou d’attente), « non confirmé » sans relevé, et la copie
d’Inser est fermée sans déverrouiller (l’outil garde le verrou jusqu’à sa fin). Un
`Off` n’est accepté après l’échéance que s’il est constaté par le relevé alors en cours. Le résultat
(`StopOutcome`) rend la réservation si `Off` est constaté, sinon la garde. Une demande
déjà transmise au service des simulateurs peut aboutir après la mort de l’outil.
`DeviceAdapter::shutdown_within(id, budget, StopLock)` a une implémentation par défaut ;
`ToolRunner::run_holding` donne le fichier comme entrée standard (seul cet appel attend
l’outil après sa mise à mort ; `run` le tue sans attendre). `Stopping` (verrou d’arrêt
tenu, y compris par l’outil ou un descendant après la mort d’Inser) dit quoi faire :
attendre, ou quitter le `simctl` resté actif. Un renouvellement refusé parce qu’une
autre instance du même détenteur a écrit la génération suivante relit le journal une
fois : le même bail relu vaut le nôtre ; `Lost` seulement pour une perte constatée. L’écriture
qui conclut `boot` ou `open` suit la même relecture unique : le même bail relu reçoit le
changement (origine, application) par-dessus, sans rejouer la commande ; une seconde
course donne `Lost`. `ToolNotEnded` dit que l’arrêt a été demandé et comment trouver le
`simctl` resté actif. `with_pace(pace)`
remplace le temps monotone (tests).

`resume(&Holder)` relit les réservations d’une session après un changement de
session ou une perte de connexion. `take_over_expired(.., génération)` reprend une
réservation expirée d’une autre session sur décision explicite, sans transmettre
l’origine du démarrage. Bail et ancien marqueur `releasing_until` sont bornés en temps
monotone depuis la première lecture de leur génération (900 s, 300 s). `DeviceError`
porte le motif et `choices()` les choix FR/EN. Aucun
choix n’installe, ne réinitialise ni ne prend le contrôle d’un appareil.
`synthetic::{SyntheticAdapter, recipe()}` n’existe qu’en test et avec `automation`.
Voir [le parcours et les limites](../../docs/appareils-virtuels.md).

## Contrôle MCP local (US42)

`Core::control_mcp` maintient des autorisations temporaires par client et projet. Seules les métadonnées choisies alimentent la vue paginée. La révocation ferme les voies ouvertes. Voir le [protocole de lecture local](../../docs/controle-mcp.md).

## Demandes MCP (US43)

`ControlMcp::set_action_right` sépare projets, actions et plafonds. Une proposition est liée au client, à la clé et au contenu. `decide` réserve la place après accord local et `take_admissions` revérifie les droits avant remise. Voir [les reçus et les limites](../../docs/actions-mcp.md).

## Lecture d'une PR citée (US08, `session_panel::pr_quote`)

Lecture seule et bornée d'une pull request GitHub pour une référence de brouillon : une seule
commande sans shell, `gh api --method GET --hostname github.com repos/<propriétaire>/<dépôt>/pulls/<n>`,
par le lanceur de la fiche de session (contrôle lecture seule). Propriétaire et dépôt limités à
`[A-Za-z0-9._-]` sans `-` initial, numéro de 1 à 2³²−1 ; délai de 10 s (processus tué), sortie
plafonnée à 512 Kio ; la réponse doit décrire la PR demandée. Seuls titre, état, base, tête et URL
sortent. Erreurs typées et traduites : `gh` absent, non connecté (`gh auth login`), introuvable ou
privée (404), refus (403), quota, délai, réponse illisible. Installée par inser-app via
`inser_agents_ui::thread::references::install_pull_source` (jamais sous harness simulé).
