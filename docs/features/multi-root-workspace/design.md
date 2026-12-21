# Design technique - Workspace multi-dossiers persisté

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Slug :** multi-root-workspace
- **Date :** 2026-11-29
- **Statut :** Approuvé (2026-11-29), implémenté
- **Spec :** [spec.md](spec.md)

## Vue d'ensemble

Trois idées portent tout le design :

1. **Une machine, un backend.** Le trait `Backend` est déjà adressé par chemin et sans état de racine (`crates/inser-core/src/backend/mod.rs` L302-361), et un `SshBackend` est déjà une connexion partageable. On remplace donc l'unique `AppState.backend` par une **table des machines** (`"local"`, et une entrée par hôte SSH). Chaque commande Tauri qui lisait le backend implicite reçoit une **clé de machine** explicite.
2. **Un fichier = (machine, chemin).** Deux hôtes peuvent servir le même `/home/u/app/main.rs`. Toutes les tables du frontend indexées par chemin passent à une **clé de fichier** `FileKey` qui inclut la machine. Une racine n'est qu'une vue sur sa machine : deux dossiers imbriqués sur la même machine partagent les mêmes buffers.
3. **La persistance est un service Rust.** Un module `store` (rusqlite, SQLite embarqué) écrit dans le dossier de données de l'application. Le frontend ne fait jamais de SQL : il appelle quelques commandes `workspace_*` qui prennent et rendent du JSON typé.

Les fonctions par racine (watch, LSP, Git, recherche, terminal) sont pilotées par un **cycle de vie des dossiers** (`mounting → mounted | offline | missing`) centralisé dans le store du workspace. Les features s'y abonnent par des événements « racine montée / démontée », à la place des `useWorkspace.subscribe(root !== prev.root)` d'aujourd'hui.

## Analyse d'impact

| Zone | Fichiers / modules | Changement |
|------|--------------------|------------|
| Persistance (nouveau) | `crates/inser-core/src/store/{mod,schema,export}.rs`, `crates/inser-core/Cargo.toml` | rusqlite `bundled`, schéma, migrations, export / import |
| Machines | `crates/inser-core/src/commands.rs` (`AppState`, L25-91) | `backend` → `machines: HashMap<MachineKey, Arc<dyn Backend>>` ; `switch_backend` supprimé ; watch, recherche et terminaux indexés |
| Commandes [B] | `commands.rs` L94-523 (fs, search, terminal, watch, git, lsp) | paramètre `machine` ajouté ; `watch_*` et `search_*` prennent un identifiant |
| SSH | `crates/inser-core/src/remote.rs` | `active` et `close_others` supprimés ; dédup par `MachineKey` ; `workspace_open_*` → `machine_attach` / `machine_release` |
| LSP Rust | `crates/inser-core/src/lsp/mod.rs` | `stop_machine(key)` ; dédup par clé de machine au lieu de `Arc::ptr_eq` |
| Enregistrement Tauri | `crates/inser-core/src/lib.rs` L19-72 | nouvelles commandes ; ouverture du store dans `setup` ; flush à la fermeture |
| IPC | `src/ipc/{fs,search,watch,terminal,git,lsp,ssh}.ts`, `crates/inser-core/src/workspaces.rs` (nouveau) | argument `machine` ; wrappers `workspace_*` |
| Identité des fichiers | `crates/inser-editor/src/paths.rs` (nouveau), `crates/inser-editor/src/paths.rs` | `FileKey`, racine d'un fichier, chemin relatif à sa racine |
| Workspace | `crates/inser-editor/src/store/` | `root`/`remote` → `folders[]` + cycle de vie ; onglets par `FileKey` ; restauration ; sauvegarde différée |
| Session (nouveau) | `crates/inser-editor/src/store/persist.rs` | instantané ↔ état d'UI (onglets, curseurs, dépliés, panneaux, terminaux) |
| Éditeur | `crates/inser-editor/src/store/buffers.rs`, `crates/inser-editor/src/views/editor_area.rs`, `crates/inser-editor/src/views/diff_view.rs` | buffers par `FileKey` ; en-tête relatif à la racine |
| Remote | `crates/inser-remote/src/store.rs`, `crates/inser-remote/src/view.rs`, `crates/inser-remote/src/status.rs` | une connexion par machine ; file d'attente d'authentification ; « Ajouter au workspace » |
| Explorateur | `crates/inser-app/src/shell/mod.rs`, `crates/inser-editor/src/views/explorer.rs` | N racines repliables, état hors ligne / introuvable, retirer, glisser |
| Git | `crates/inser-workbench/src/git/model.rs`, `crates/inser-workbench/src/git/view.rs` | découverte par racine ; `Repo` porte sa machine |
| Recherche / palette | `crates/inser-workbench/src/search/mod.rs`, `crates/inser-workbench/src/search/view.rs`, `crates/inser-workbench/src/palette/{fileIndex,Palette}.tsx` | une recherche et un index par racine, fusionnés et groupés |
| Watch | `crates/inser-workbench/src/live.rs` | une surveillance par racine, suivie par le bus (montage, démontage, renumérotation) |
| Terminal | `crates/inser-terminal/src/view.rs` | terminal rattaché à une racine ; fermeture par racine ; réouverture |
| LSP client | `crates/inser-lsp/src/client.rs`, `crates/inser-lsp/src/session.rs`, `crates/inser-lsp/src/store.rs` | serveur par (famille, racine) ; documents et problèmes par `FileKey` |
| Barre d'état / titre | `crates/inser-app/src/shell/status_bar.rs`, `crates/inser-app/src/shell/title_bar.rs` | pastille par machine ; dossier sur les onglets ambigus ; nom du workspace |
| Accueil (nouveau) | `crates/inser-editor/src/views/welcome.rs` | ouvrir un dossier, se connecter, workspaces récents |
| Commandes | `crates/inser-ui/src/commands.rs` | ajouter / retirer un dossier, workspaces, export / import |
| Docs | `PRODUCT.md` | « Limites de la v1 » et « Remote SSH » mis à jour |

## Architecture

```mermaid
flowchart LR
    subgraph Front["Frontend (React / zustand)"]
        ws["stores/workspace.ts<br/>folders[] + cycle de vie"]
        sess["stores/session.ts<br/>instantané UI"]
        feats["Explorer · Git · Search<br/>Palette · Terminal · LSP"]
        remoteStore["features/remote/store.ts<br/>connexion par machine"]
    end

    subgraph Rust["Backend Rust (Tauri)"]
        cmds["commands.rs<br/>commandes + machine"]
        machines["AppState.machines<br/>MachineKey → Arc&lt;dyn Backend&gt;"]
        remote["remote.rs<br/>machine_attach / release"]
        store["store/ (rusqlite)"]
        local["LocalBackend"]
        ssh["SshBackend (1 par hôte)"]
    end

    db[("inser.db<br/>app_data_dir")]
    file[/".inser-workspace"/]

    ws -- "mount / unmount" --> feats
    ws <--> sess
    feats -- "invoke(machine, …)" --> cmds
    remoteStore -- "ssh_connect, machine_attach" --> remote
    ws -- "workspace_save, _load" --> store
    cmds --> machines
    remote --> machines
    machines --> local
    machines --> ssh
    store --> db
    store -- "export / import" --> file

    classDef new fill:#d4f8d4,stroke:#2e7d32
    classDef changed fill:#fff4c2,stroke:#b8860b
    class sess,store,db,file new
    class ws,feats,remoteStore,cmds,machines,remote changed
```

## Composants

### Rust

- **`MachineKey`** (`commands.rs`) : `"local"` ou `"ssh:<user>@<alias>:<port>"`. C'est la chaîne qui circule dans l'IPC. Elle est calculée côté Rust à partir de la cible résolue (`ResolvedTarget` : alias, utilisateur, port), et rendue au frontend par `ssh_connect`. AC-3.6 : même alias, même utilisateur et même port donnent la même machine.
- **`AppState`** (`commands.rs`) :
  - `machines: RwLock<HashMap<MachineKey, Arc<dyn Backend>>>`. `"local"` est inséré au démarrage. `backend_for(&key) -> Result<Arc<dyn Backend>>` renvoie « machine inconnue » ou « connexion SSH fermée ».
  - `watches: Mutex<HashMap<u32 /* watch id */, Box<dyn WatchHandle>>>`. L'id est choisi par le frontend, une surveillance par racine.
  - `searches: Mutex<HashMap<u32 /* search id */, CancelToken>>`. Une recherche multi-racines = N recherches sous des ids distincts, annulées ensemble.
  - `terminals: HashMap<u32, (MachineKey, Arc<dyn Pty>)>`, pour pouvoir tuer ceux d'une machine.
  - `store: Mutex<Option<Store>>` (`None` si la base n'a pas pu être ouverte, voir AC-2.7).
  - `switch_backend` disparaît. `drop_machine(key)` annule les recherches, lâche les surveillances, tue les terminaux et arrête les serveurs LSP **de cette machine seulement**.
- **`remote.rs`** :
  - `RemoteState.sessions: HashMap<u32, SshBackend>` reste l'espace des **connexions en attente** et des tentatives. `active` et `close_others` sont supprimés.
  - `machine_attach(session) -> MachineKey` : déplace une connexion aboutie dans `AppState.machines`. Si la machine y est déjà (connexion partagée), la nouvelle connexion est fermée et la clé existante est rendue. Le compteur de références est tenu côté frontend : c'est lui qui sait combien de racines utilisent la machine.
  - `machine_release(key)` : appelé par le frontend quand la dernière racine d'une machine est retirée. Appelle `drop_machine` puis ferme la connexion.
  - `machine_replace(key, session)` : reconnexion. Remplace le backend d'une machine perdue par la nouvelle connexion, après `drop_machine` (les terminaux et serveurs morts sont nettoyés, le frontend les relance).
  - `ssh_cancel(token)` ne ferme plus que des connexions non attachées.
  - L'événement `SessionEvent::Lost` continue de passer par le `Channel` de `ssh_connect`. Le frontend le rattache à la machine.
- **`store/`** (nouveau) :
  - `Store::open(dir) -> Result<Store, OpenError>`. Il ouvre `inser.db` en WAL, lit `PRAGMA user_version` et applique les migrations connues. Une version supérieure ou une erreur d'ouverture (`SQLITE_CORRUPT`, `NOTADB`) **renomme** le fichier en `inser.db.broken-<horodatage>`, recrée une base vide et rend l'avertissement (AC-2.7).
  - Une seule `rusqlite::Connection` sous `Mutex`. Les requêtes sont courtes et sur un seul utilisateur, donc pas besoin de pool.
  - `export.rs` : format `.inser-workspace` et calcul des chemins relatifs (AC-6.2).
- **`lsp/mod.rs`** : `Server` garde la `MachineKey`. La réutilisation compare `key`, `root` et la `MachineKey`, au lieu de `Arc::ptr_eq`. `stop_machine(key)` sert à `drop_machine`. `workspaceFolders` reste à une racine : un serveur par (famille, racine), voir « Alternatives ».

### Frontend

- **`lib/fileKey.ts`** :
  - `type FileKey = string`. Une clé vaut `"<machine>\u0000<chemin>"`, avec le chemin normalisé (casse préservée, `pathKey` existant pour la comparaison sous Windows).
  - Fonctions : `fileKey(machine, path)`, `splitKey(key) -> { machine, path }`.
  - `rootOf(key, folders)` rend la racine montée **la plus profonde** de même machine qui contient le chemin.
  - Les onglets de diff gardent le préfixe `diff:` devant une `FileKey`.
- **`stores/workspace.ts`** :
  - `workspace: { id, name | null } | null`
  - `folders: Folder[]`, avec :
    ```ts
    type Folder = {
      id: number;            // id de workspace_folders, stable
      kind: "local" | "ssh";
      path: string;
      remote: RemoteTag | null;
      machine: MachineKey;   // "local" ou clé rendue par ssh_connect
      label: string;
      status: "mounting" | "mounted" | "offline" | "missing";
      error: string | null;
    };
    ```
  - `children` et `expanded` sont indexés par `FileKey`. `tabs: Tab[]` où `Tab.key: FileKey` remplace `Tab.path` comme identité, et `Tab.path` garde le chemin affiché.
  - `pendingTabs: Record<folderId, SessionTab[]>` : les onglets en attente des dossiers hors ligne ou introuvables (AC-2.4).
  - Actions :
    - `openWorkspace(id)` et `openFolderAlone(folder)` (AC-1.7, AC-5.7) ;
    - `addFolder(folder)` (AC-1.1 à AC-1.3), `removeFolder(id)` (AC-1.4, AC-1.6), `moveFolder(id, index)` (AC-1.5) ;
    - `mountFolder(id)` (montage et reconnexion) ;
    - `closeWorkspace()` (AC-5.3), `saveAs(name)` (AC-5.1).
  - Un **bus** `onFolderMounted(fn)` / `onFolderUnmounted(fn)` (module `stores/folderEvents.ts`) remplace les `subscribe(root)`. Git, la recherche, la palette, le watch, le terminal et le LSP s'y abonnent.
- **`stores/session.ts`** :
  - `snapshot(): SessionState` lit `useWorkspace`, `useUI`, `useTerminals`, la largeur du panneau latéral (montée dans `useUI`) et les curseurs (`buffers.cursorOf`).
  - `apply(state, folder)` restaure la part d'un dossier quand il est monté.
  - `scheduleSave()` : délai de 1 s, réarmé à chaque changement. Il s'abonne aux stores concernés.
  - `flush()` : appelé à la fermeture de la fenêtre, avant un changement de workspace et sur `beforeunload`.
  - `SessionState` est versionné (`v: 1`), et le parseur est tolérant comme `parseSettings` : un champ inconnu ou invalide est ignoré, jamais une erreur.
- **`features/remote/store.ts`** :
  - `connections: Record<MachineKey, Connection>` remplace `connection`.
  - Les globaux `attempt` et `attemptSeq` deviennent une **file d'authentification** : les connexions partent en parallèle, mais un seul dialogue (empreinte, phrase de passe, mot de passe) est montré à la fois. Les demandes pour une machine déjà en cours d'authentification attendent son issue (AC-3.2).
  - `connectMachine(target) -> Promise<MachineKey | "cancelled" | Error>` est utilisé par la restauration, l'ajout et la reconnexion.
  - Les récents SSH restent dans `localStorage["inser.ssh.recents"]` (AC-5.5, rien à migrer).
- **`shell/Welcome.tsx`** (nouveau) : remplace l'état vide de l'explorateur. Il montre `workspace_list()`, avec pour chaque entrée son nom ou « dossiers, … », sa date et un bouton de suppression (AC-5.4).

## Modèle de données

Base : `inser.db` dans `app.path().app_data_dir()`, soit `%APPDATA%\dev.inser.app\` sous Windows. L'identifiant Tauri est `dev.inser.app` (`tauri.conf.json` L5). La spec disait « `%APPDATA%\inser` » : je la corrige pour suivre la convention Tauri.

```mermaid
erDiagram
    workspaces ||--o{ workspace_folders : "contient"
    workspaces ||--o| workspace_session : "état d'UI"
    meta {
        text key PK "last_workspace"
        text value
    }
    workspaces {
        integer id PK
        text name "NULL = sans titre"
        text source_file "fichier .inser-workspace importé, NULL sinon, UNIQUE"
        text folders_sig "signature des dossiers, pour AC-5.7"
        integer created_at
        integer last_opened
    }
    workspace_folders {
        integer id PK
        integer workspace_id FK "ON DELETE CASCADE"
        integer position
        text kind "local | ssh"
        text path
        text ssh_alias "NULL si local"
        text ssh_user
        text ssh_host
        integer ssh_port
    }
    workspace_session {
        integer workspace_id PK "FK ON DELETE CASCADE"
        integer version
        text state_json
        integer saved_at
    }
```

- `folders_sig` est un hachage stable de la liste triée des (kind, machine, chemin normalisé). « Ouvrir un dossier… » cherche un workspace **sans titre** de même signature pour le rouvrir (AC-5.7). Il est recalculé à chaque changement de dossiers.
- **Pas de table `recent_folders`** : les workspaces sont eux-mêmes les récents (tous gardés, AC-5.6), et les récents SSH restent où ils sont.
- **Aucun secret** (AC-2.8) : seul `SshTarget`, déjà sans secret, est écrit. Un test vérifie le contenu de la base après une connexion par mot de passe.
- Migrations : `PRAGMA user_version`, avec une fonction par version dans `schema.rs`. La v1 crée tout.

`state_json` (v1) :

```jsonc
{
  "v": 1,
  "activeTab": { "folder": 12, "path": "C:\\…\\src\\App.tsx" },
  "tabs": [{ "folder": 12, "path": "…", "cursor": { "line": 40, "col": 3 }, "diff": null }],
  "expanded": { "12": ["src", "src/stores"] },   // relatifs à la racine
  "collapsedRoots": [14],
  "sidebar": { "width": 280, "view": "explorer", "visible": true },
  "bottom": { "open": true, "height": 240, "view": "terminal" },
  "terminals": [{ "folder": 12, "cwd": "…" }]
}
```

L'état référence les **ids de dossier**, pas les machines : un dossier SSH qui se reconnecte sous une autre session garde son état.

### Fichier `.inser-workspace` (v1)

```jsonc
{
  "format": "inser-workspace",
  "version": 1,
  "name": "Lab",
  "folders": [
    { "kind": "local", "path": "inser" },               // relatif au fichier (AC-6.2)
    { "kind": "local", "path": "D:\\autres\\lib" },
    { "kind": "ssh", "alias": "vps", "user": "deploy", "host": "vps.example", "port": 22, "path": "/srv/app" }
  ]
}
```

À l'import, `source_file` est le chemin canonique du fichier. Réimporter le même fichier met à jour les dossiers du workspace existant au lieu d'en créer un autre (AC-6.4).

## Interfaces (commandes Tauri)

**Nouvelles**

| Commande | Rôle |
|---|---|
| `store_status() -> { ok, warning? }` | état de la base au démarrage (AC-2.7) |
| `workspace_list() -> WorkspaceSummary[]` | récents, triés par `last_opened` |
| `workspace_load(id) -> { workspace, folders, session? }` | lecture complète |
| `workspace_last() -> id?` | dernier ouvert (`meta.last_workspace`), `null` après « Fermer le workspace » |
| `workspace_create(name?, folders) -> { workspace, folders }` | nouveau workspace, ou celui de même signature s'il est sans titre (AC-5.7) |
| `workspace_set_folders(id, folders) -> FolderRow[]` | ajout, retrait et ordre, en une transaction |
| `workspace_save_session(id, state_json)` | sauvegarde différée |
| `workspace_rename(id, name)` / `workspace_delete(id)` | AC-5.1 / AC-5.4 |
| `workspace_set_last(id?)` | AC-5.3 |
| `workspace_export(id, file)` / `workspace_import(file) -> id` | US-6 ; erreurs typées `ImportError { kind: "notJson" \| "badFormat" \| "futureVersion" \| "io" }` |
| `machine_attach(session) -> MachineKey`, `machine_release(key)`, `machine_replace(key, session)` | SSH |
| `fs_exists_dir(machine, path) -> bool` | contrôle de montage d'un dossier (AC-3.4) |

**Modifiées** (ajout de `machine` en premier argument) : `fs_*`, `git_*`, `lsp_start`, `lsp_detect`, `terminal_spawn`, `search_start(id, machine, root, query, ch)`, `search_cancel(id)`, `watch_start(id, machine, root, ch)` et `watch_stop(id)`.

**Supprimées** : `workspace_open_local`, `workspace_open_remote` et `terminal_kill_all` (remplacée par des `terminal_kill` par id).

## Flux principaux

### Restauration au lancement (AC-2.1 à AC-2.4, AC-3.1 à AC-3.4)

```mermaid
sequenceDiagram
    participant App as App.tsx
    participant WS as stores/workspace
    participant St as store (Rust)
    participant RS as remote/store
    participant R as remote.rs
    participant F as Features (git, watch, lsp…)

    App->>St: store_status(), workspace_last()
    St-->>App: id = 7
    App->>WS: openWorkspace(7)
    WS->>St: workspace_load(7)
    St-->>WS: folders[3] + session
    par dossier local
        WS->>WS: fs_exists_dir("local", path)
        WS->>F: onFolderMounted(12)
    and dossiers SSH (même hôte)
        WS->>RS: connectMachine(vps) ×2
        RS->>R: ssh_connect (une seule tentative)
        R-->>RS: auth demandée
        RS-->>RS: file d'authentification : 1 dialogue
        RS->>R: ssh_answer, puis machine_attach
        R-->>RS: "ssh:deploy@vps:22"
        RS-->>WS: machine (pour les 2 dossiers)
        WS->>F: onFolderMounted(13), onFolderMounted(14)
    end
    WS->>WS: session.apply() par dossier monté
    Note over WS: dossier hors ligne : onglets dans pendingTabs
```

1. Le workspace s'affiche **tout de suite**, avec les dossiers en `mounting`. Les dossiers ne s'attendent pas entre eux.
2. Chaque dossier qui passe `mounted` rouvre ses onglets (un fichier disparu est ignoré, AC-2.6), ses dossiers dépliés et ses terminaux (AC-2.9).
3. Un échec SSH passe le dossier en `offline` avec le message. Un dossier local absent passe en `missing`.

### Cycle de vie d'un dossier

```mermaid
stateDiagram-v2
    [*] --> mounting : ouverture, ajout
    mounting --> mounted : dossier trouvé / connexion OK
    mounting --> missing : dossier local absent
    mounting --> offline : hôte injoignable, auth annulée
    mounted --> offline : connexion de la machine perdue (AC-3.7)
    offline --> mounting : Reconnecter (AC-3.5)
    missing --> mounting : Localiser… (nouveau chemin)
    mounted --> [*] : Retirer du workspace
    offline --> [*] : Retirer du workspace
    missing --> [*] : Retirer du workspace
```

Une perte de connexion fait passer **tous** les dossiers de la machine en `offline` (AC-3.6). Leurs onglets restent ouverts avec leurs modifications (comme aujourd'hui), et l'enregistrement est refusé tant que le dossier est hors ligne.

## Alternatives écartées

| Option | Pourquoi elle est écartée |
|---|---|
| `tauri-plugin-store` (fichier JSON) | il n'y a ni requête (signature, source importée, tri des récents), ni transaction, ni migration ; un seul fichier réécrit en entier à chaque sauvegarde |
| `tauri-plugin-sql` (SQLite côté webview) | il expose le SQL au webview avec une capability large ; la validation et les migrations seraient dispersées en TS ; on garde le Rust maître des données |
| `localStorage` pour tout | il est lié au profil du webview (perdu s'il est vidé) et inaccessible au Rust pour l'export et l'import |
| Identité des fichiers par **racine** (`folderId + chemin`) | deux dossiers imbriqués sur la même machine ouvriraient deux buffers pour le même fichier ; la machine est la bonne granularité |
| Un serveur LSP par famille et **par machine**, avec plusieurs `workspaceFolders` | tous les serveurs ne gèrent pas `workspace/didChangeWorkspaceFolders` ; l'état est plus complexe à relancer ; le coût d'un serveur par racine est acceptable pour 1 à 10 dossiers. Ça reste une évolution possible |
| Un compteur de références de machines côté Rust | c'est le frontend qui sait quels dossiers utilisent quelle machine ; un double comptage risque de diverger, donc le Rust ne fait que ce qu'on lui demande |

## Risques et parades

| Risque | Impact | Parade |
|---|---|---|
| Le passage à `FileKey` touche presque tout le frontend : régressions sur les onglets, les buffers, le LSP et les diffs | Élevé | Faire ce changement en premier, **seul**, avec une seule racine (tâche T3), et vérifier que tout marche comme aujourd'hui avant d'ajouter N racines. Tests unitaires de `crates/inser-editor/src/paths.rs` et `rootOf` |
| La limite de 4 canaux exec SSH est partagée entre les racines d'un hôte (git, find, watch) | Moyen | Le sémaphore existant sérialise déjà. Les surveillances de racines d'une même machine sont décalées dans le temps. Le problème est documenté dans PRODUCT.md |
| Plusieurs dialogues d'authentification au lancement | Moyen | Une file d'authentification avec une seule tentative par machine (AC-3.2) |
| Base corrompue ou d'une version future | Moyen | La base est renommée de côté, jamais écrasée. L'app démarre sur l'accueil avec un message (AC-2.7). Test sur un fichier invalide |
| Écritures trop fréquentes (curseur) | Faible | Délai de 1 s et WAL. Le curseur n'est lu qu'au moment de l'instantané |
| Compilation de `rusqlite bundled` (C) sous Windows | Faible | MSVC est déjà requis par Tauri. Le temps de build initial augmente d'environ 20 s |
| Fuite d'un secret dans la base | Élevé | Seul `SshTarget` est sérialisé. Un test inspecte la base après une connexion par mot de passe (AC-2.8) |
| Fermeture brutale | Faible | Au pire on perd la dernière seconde (AC-2.5). `flush()` est appelé sur `onCloseRequested` |
| Commandes Tauri appelées avec une machine perdue | Faible | `backend_for` renvoie « connexion SSH fermée », déjà gérée par l'UI |

## Stratégie de test

- **Unitaires Rust** :
  - `store` : migrations, CRUD, cascade, signature, `source_file` unique, base corrompue mise de côté, version future, aucun secret ;
  - `export.rs` : chemins relatifs et absolus, aller-retour, erreurs d'import ;
  - `AppState` : `drop_machine` ne touche que sa machine.
- **Intégration Rust** (`backend/ssh/tests.rs`, avec `TestServer`) :
  - deux racines sur un même serveur partagent une connexion ;
  - la perte de la connexion ne touche pas `"local"` ;
  - `machine_replace` après une perte.
- **Unitaires TS** (`bun test`) :
  - `crates/inser-editor/src/paths.rs`, `rootOf` (imbriqués, casse Windows, deux machines, même chemin) ;
  - le parseur tolérant de `SessionState` ;
  - `snapshot` et `apply` sur des états factices ;
  - la file d'authentification (ordre, dédup par machine).
- **Manuel** (`make dev`) : dérouler chaque AC de la spec avec 2 dossiers locaux et 1 dossier SSH (serveur `examples/ssh_test_server.rs` ou un vrai hôte), relancer l'app, couper le réseau, importer et exporter.
