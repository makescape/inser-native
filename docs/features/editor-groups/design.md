# Design technique - Groupes d'éditeurs et glisser-déposer

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Slug :** editor-groups
- **Date :** 2026-11-29
- **Statut :** Approuvé (gate tenue de façon autonome, à la demande de l'utilisateur)
- **Spec :** [spec.md](spec.md)

## Vue d'ensemble

Quatre décisions portent tout le design.

1. **Disposition : un arbre pur.** Le module `crates/inser-editor/src/layout/tree.rs` ne contient aucune dépendance React ni zustand. Il fait toutes les opérations (diviser, insérer, retirer, déplacer, fusionner, normaliser, voisin dans une direction, ordre de lecture) et il est testé seul. Le store ne fait qu'appeler ces fonctions.
2. **Un document, plusieurs vues.** `buffers.ts` garde **un enregistrement par fichier** : texte de référence, dirty, eol, diagnostics. Il garde aussi **un `EditorState` par vue** (couple groupe + fichier), et les transactions sont synchronisées entre les vues d'un même fichier, comme dans l'exemple « split view » de CodeMirror. Seule la transaction d'origine notifie le LSP, le dirty et la session. Chaque vue a son historique, son curseur et son défilement.
3. **Onglets par groupe.** Dans le store, `tabs: Tab[]` + `active` deviennent `groups: Record<GroupId, { tabs: TabKey[]; active: TabKey | null }>` + `layout` + `activeGroup`. L'état propre au fichier (`dirty`, `eol`, `diff`) sort de `Tab` vers `files: Record<TabKey, TabInfo>`, partagé par tous les groupes qui l'affichent.
4. **Glisser par pointer events**, dans un seul contrôleur `crates/inser-editor/src/views/editor_area.rs`. Il sert aux trois sources : onglet, poignée de groupe, fichier de l'explorateur. Le calcul de la zone visée est une fonction pure `hitTest`. Le motif vient de `Explorer.startDrag` : seuil de 4 px, écouteurs sur `window`, Échap en capture, clic ignoré après un glisser.

## Analyse d'impact

| Zone | Fichiers | Changement |
|---|---|---|
| Arbre de disposition (nouveau) | `crates/inser-editor/src/layout/tree.rs` (+ test) | types, opérations pures, normalisation, contraintes de taille |
| Géométrie du dépôt (nouveau) | `crates/inser-editor/src/layout/hit.rs` (+ test) | `hitTest(point, groupes, source)` → cible (barre/index, bord, centre, rien) |
| Contrôleur de glisser (nouveau) | `crates/inser-editor/src/views/editor_area.rs`, `crates/inser-editor/src/views/editor_area.rs`, `crates/inser-editor/src/views/ghost.rs` | cycle du glisser, fantôme, aperçu, Ctrl, Échap |
| Buffers | `crates/inser-editor/src/store/buffers.rs` | fichier → doc partagé ; vues par `ViewSlot` ; synchronisation ; scroll par vue |
| LSP | `crates/inser-lsp/src/client.rs`, `session.ts`, `crates/inser-lsp/src/providers.rs` | une notification par changement ; diagnostics sur toutes les vues ; contexte = vue du groupe actif ; Ctrl+clic sur la vue cliquée |
| Store workspace | `crates/inser-editor/src/store/` (+ tests) | `groups`, `layout`, `activeGroup`, `files` ; actions de groupe ; ouverture dans le groupe actif ; fermeture à la dernière vue |
| Session | `crates/inser-editor/src/session.rs`, `session.ts` (+ tests) | `SessionState` v2 avec la disposition ; lecture de v1 |
| UI éditeur | `crates/inser-editor/src/views/editor_area.rs` → `crates/inser-editor/src/views/editor_area.rs`, `crates/inser-editor/src/views/editor_area.rs`, `crates/inser-editor/src/views/editor_area.rs`, `crates/inser-editor/src/views/editor_area.rs` | rendu de l'arbre, interstices, en-tête (⠿, onglets, ×), fil d'Ariane |
| Barre de titre | `crates/inser-app/src/shell/title_bar.rs` | les onglets partent ; logo, actions, zone de déplacement, contrôles |
| Clavier | `crates/inser-ui/src/commands.rs` (+ test), `builtin.ts` | correspondance par `e.code` ; accords « Ctrl+K puis X » ; commandes de groupe |
| Vue active | `builtin.ts`, `crates/inser-workbench/src/palette/mod.rs`, `crates/inser-remote/src/dialogs.rs`, `settings/open.ts`, `crates/inser-terminal/src/panel.rs`, `crates/inser-editor/src/views/save_as.rs`, `crates/inser-app/src/shell/status_bar.rs`, `crates/inser-workbench/src/git/view.rs`, `crates/inser-editor/src/views/explorer.rs`, `git/store.ts`, `terminal/sessions.ts` | lisent l'onglet et la vue du **groupe actif** via des sélecteurs communs |
| Explorateur | `crates/inser-editor/src/views/explorer.rs` | une ligne de fichier peut se glisser vers l'éditeur ; « grab » sur les en-têtes de racine |
| Curseurs | `crates/inser-ui/src/tokens.rs` | `[data-grab]` et `html[data-grabbing]` ; vérification de la règle `pointer` existante |
| Docs | `DESIGN.md`, `PRODUCT.md` | en-tête de groupe, zones de dépôt, raccourcis ; limite « un seul éditeur » levée |

## Architecture

```mermaid
flowchart TB
    subgraph UI["UI éditeur"]
        groupsView["EditorGroups.tsx<br/>rendu de l'arbre + interstices"]
        groupView["GroupView.tsx<br/>GroupHeader · GroupTabs · CodeEditor"]
        overlay["DropOverlay · DragGhost"]
    end
    subgraph Logic["Logique pure"]
        tree["layout/tree.ts"]
        hit["layout/hit.ts"]
    end
    drag["layout/drag.ts<br/>contrôleur pointer events"]
    ws["stores/workspace.ts<br/>groups · layout · files · activeGroup"]
    buffers["editor/buffers.ts<br/>doc par fichier · état par vue"]
    lsp["lsp/client.ts"]
    session["stores/session.ts<br/>SessionState v2"]
    explorer["Explorer.tsx"]

    groupsView --> groupView
    groupView -- "pointerdown onglet / ⠿" --> drag
    explorer -- "pointerdown fichier" --> drag
    drag -- "position" --> hit
    drag --> overlay
    drag -- "moveTab, splitWith, moveGroup…" --> ws
    ws -- "opérations" --> tree
    groupView -- "attachView(slot)" --> buffers
    buffers -- "changement d'origine (1×)" --> lsp
    lsp -- "diagnostics → toutes les vues" --> buffers
    ws --> session

    classDef new fill:#d4f8d4,stroke:#2e7d32
    classDef changed fill:#fff4c2,stroke:#b8860b
    class groupsView,groupView,overlay,tree,hit,drag new
    class ws,buffers,lsp,session,explorer changed
```

## Composants

### `layout/tree.ts` (pur)

```ts
type GroupId = number;
type Dir = "row" | "column";            // row = côte à côte
type LayoutNode =
  | { kind: "group"; id: GroupId }
  | { kind: "split"; dir: Dir; children: LayoutNode[]; sizes: number[] }; // sizes : fractions, somme 1
type Edge = "left" | "right" | "top" | "bottom";
```

- `splitGroup(tree, target, edge, newId)` insère `newId` du côté `edge` de `target`, en coupant sa part en deux. Si le parent a déjà la bonne direction, le groupe est ajouté à côté au lieu d'imbriquer un nouveau split.
- `removeGroup(tree, id)` donne la part du groupe retiré à son voisin immédiat (le précédent, sinon le suivant ; T7), rend `null` si l'arbre devient vide, puis **normalise** : split à un enfant → l'enfant ; split dans un split de même direction → aplati ; tailles renormalisées.
- `moveGroup(tree, id, target, edge)` = `removeGroup` + `splitGroup`. C'est un no-op si `target === id`.
- `resize(tree, path, index, delta, box, min)` déplace la frontière entre deux enfants, bornée par les minimums de chaque côté. La taille minimale d'un sous-arbre est calculée récursivement (240 px de large et 120 px de haut par groupe).
- `canSplit(tree, target, edge, box)` vérifie qu'il y a la place pour deux groupes au-dessus du minimum (AC-1.7).
- `readingOrder(tree)` rend les groupes de gauche à droite puis de haut en bas (AC-5.2). `neighbor(tree, id, dir, boxes)` donne le groupe voisin dans une direction, d'après les rectangles calculés (AC-5.3).
- `layoutBoxes(tree, box)` → `Map<GroupId, Rect>`. C'est la même géométrie que le rendu, pour `hit` et `neighbor`.

### `layout/hit.ts` (pur)

`hitTest(p, targets, source)` prend une liste de `{ id, rect, tabsRect, tabRects[] }` mesurée dans le DOM au début du glisser (et à chaque redimensionnement) et rend :

- `{ kind: "tabs", group, index }` si le point est dans la barre d'onglets ; l'index d'insertion vient du milieu des onglets ;
- `{ kind: "edge", group, edge, preview: Rect }` si le point est dans le quart de bord le plus proche et que `canSplit` le permet ; la moitié du groupe sert d'aperçu ;
- `{ kind: "center", group, preview }` ;
- `{ kind: "none" }`.

Cas exclus :
- un groupe ne se dépose pas sur lui-même ;
- un onglet seul dans son groupe n'a ni bord ni centre sur ce groupe (AC-2.4) ;
- avec un seul groupe, la poignée n'a aucune cible (AC-3.3).

### `layout/drag.ts` (contrôleur)

`startDrag(e, source)`, où `source` vaut `{ kind: "tab", group, tab }`, `{ kind: "group", group }` ou `{ kind: "file", file }`.

1. Le seuil de 4 px est attendu avant de commencer. En dessous, le clic garde son sens (AC-2.8).
2. Pendant le glisser :
   - `html[data-grabbing]` est posé, pour le curseur « grabbing » partout ;
   - un `useDrag` (petit store zustand) porte `{ source, point, target, copy }` ;
   - `copy` vaut `e.ctrlKey`, relu à chaque `pointermove` et sur `keydown`/`keyup` Control ;
   - `DragGhost` et `DropOverlay` en lisent l'état.
3. Au relâchement, on appelle l'action du store selon la cible ; Échap annule (AC-2.7).
4. Le clic qui suit un glisser est ignoré.

### `editor/buffers.ts` : un doc, des vues

```ts
type ViewSlot = { group: GroupId; file: TabKey };
type FileDoc = { primary: EditorState; views: Map<GroupId, EditorView | null> };
```

- `buffers: Map<FileKey, FileDoc>`. Chaque vue a son propre `EditorState`, créé à partir du texte du fichier avec ses extensions : historique, sélection et pliage lui sont propres.
- **Synchronisation :** les extensions de chaque état contiennent un `updateListener`. Pour une transaction **sans** l'annotation `syncAnnotation` qui change le document, il réapplique `tr.changes` aux autres états du fichier avec `syncAnnotation.of(true)` et `Transaction.addToHistory.of(false)`. Il notifie aussi **une seule fois** `hooks.changed` (LSP `docChanged`, dirty, session). Une transaction synchronisée ne notifie rien.
- Un fichier sans vue (onglet en arrière-plan) garde `primary`, et `updateBuffer` le met à jour. À l'ouverture d'une nouvelle vue, son état est créé avec le texte courant.
- Pour dispatcher dans une vue montée et mettre à jour un état non monté, il y a `updateAll(file, f)` (diagnostics, `replaceDoc`, réglages).
- `attachView(slot, view)`, `detachView(slot)`, `showBuffer(slot, file)`. Le défilement est mémorisé **par slot**.
- `getActiveView()` reste disponible : il rend la vue du groupe actif.
- `dropBuffer(file)` n'est appelé qu'à la fermeture de la **dernière** vue (AC-4.4).

### LSP

- `docChanged` n'est appelé que pour la transaction d'origine, ce qui garantit une seule notification par changement.
- `onDiagnostics` et `clearLint` passent par `updateAll` : les diagnostics s'affichent dans toutes les vues (AC-4.3).
- `activeContext()` rend la vue du groupe actif et son fichier.
- `onCtrlClick(view)` donne le focus au groupe de la vue cliquée, puis appelle `goToDefinition`.

### Store `workspace.ts`

- `files: Record<TabKey, { path; name; dirty; eol; diff? }>` est l'état par fichier.
- `groups: Record<GroupId, { tabs: TabKey[]; active: TabKey | null }>`, avec `layout: LayoutNode` et `activeGroup: GroupId`.
- Les sélecteurs `activeTab(s)`, `activeFile(s)` et `groupOfView(...)` remplacent les lectures de `s.active` / `s.tabs` dans tout le code.
- Actions :
  - `openFile` / `openDiff` → groupe actif (AC-1.3) ;
  - `activate(group, tab)`, `focusGroup(id)`, `closeTab(group, tab)` (confirmation seulement si c'est la dernière vue d'un fichier modifié), `closeGroup(id)` ;
  - `splitGroup(id, edge)` (clone l'onglet actif), `moveTab(from, tab, to, index | edge, copy)`, `moveGroup(id, target, edge)`, `mergeGroup(id, into)`, `resizeSplit(path, index, delta, box)`, `cycleTab` sur le groupe actif.
- Le dernier groupe ne disparaît jamais : vide, il affiche l'accueil vide existant (AC-1.6).

### Session v2

```jsonc
{
  "v": 2,
  "layout": { "kind": "split", "dir": "row", "sizes": [0.5, 0.5], "children": [{ "kind": "group", "id": 1 }, { "kind": "group", "id": 2 }] },
  "groups": { "1": { "tabs": [{ "folder": 12, "path": "…", "cursor": { "line": 4, "col": 1 }, "diff": null }], "active": 0 }, "2": { "tabs": [], "active": null } },
  "activeGroup": 1,
  "expanded": { }, "collapsedRoots": [], "sidebar": { }, "bottom": { }, "terminals": [ ]
}
```

- `parseSession` lit v2. Une session v1 devient un seul groupe, avec ses `tabs` et `activeTab` (AC-6.2). Une disposition invalide retombe sur un seul groupe contenant tous les onglets valides.
- Un onglet en attente (dossier hors ligne) garde son **groupe** et sa position, et le groupe garde sa place même vide (AC-6.3).

### UI

- `crates/inser-editor/src/views/editor_area.rs` rend l'arbre récursivement :
  - un split = un flex `row`/`column` d'enfants séparés par des interstices de 6 px `role="separator"` ;
  - le motif de redimensionnement est celui d'`App.startResize` (capture et `lostpointercapture`) ;
  - au clavier, le séparateur se déplace avec ← → / ↑ ↓.
- `crates/inser-editor/src/views/editor_area.rs` est un panneau de la charte (`rounded-panel`, `border-hairline`, `bg-panel`), avec un liseré d'accent discret sur le groupe actif quand il y en a plusieurs. Il contient :
  - **ligne 1** (`GroupHeader`) : poignée `⠿` (`data-grab`, pas de focus clavier), onglets du groupe (`GroupTabs`, repris de `TitleBar.Tabs` avec `tabSuffixes` par groupe), espace, puis `×` du groupe (seulement s'il y a plusieurs groupes) ;
  - **ligne 2** : fil d'Ariane, avec la pastille « Modifié » du fichier actif ;
  - **contenu** : `CodeEditor` (une vue par groupe) ou `DiffView`.
- `crates/inser-app/src/shell/title_bar.rs` garde le logo, les boutons, la zone de déplacement et les contrôles de fenêtre. Le bloc aligné sur le panneau latéral et le séparateur ajoutés juste avant sont retirés, puisqu'il n'y a plus d'onglets à aligner.

### Clavier

- `registry.ts` :
  - Une touche peut se nommer par son **code physique** (`Digit1`, `Backslash`, `IntlBackslash`, `KeyK`, `KeyW`, flèches). C'est indispensable sur AZERTY : Ctrl+1 donne `e.key = "&"`, et `\` passe par AltGr.
  - `Ctrl+\` accepte aussi `Ctrl+IntlBackslash` (la touche `<` du clavier ISO).
  - **Accords :** `keybinding: "Ctrl+K ArrowLeft"`. Après `Ctrl+K`, le registre attend 1,5 s. La touche suivante est consommée en capture (jamais transmise à CodeMirror) ; Échap ou une touche inconnue annule. La barre d'état affiche « Ctrl+K… » pendant l'attente.
- Commandes :

| Commande | Raccourci |
|---|---|
| `view.splitRight` | Ctrl+\ |
| `view.splitDown` | — (palette) |
| `view.focusGroup1` … `4` | Ctrl+1 … Ctrl+4 |
| `view.moveTabLeft` / `Right` / `Up` / `Down` | Ctrl+K puis la flèche |
| `view.closeGroup` | Ctrl+K W |

### Curseurs (US-7)

`crates/inser-ui/src/tokens.rs` a déjà une règle `pointer` sur `button`, `[role=tab]`, `[role=treeitem]`, `[role=option]`, `a[href]`, `select` et `summary`, plus `default` pour ce qui est désactivé. On ajoute :

```css
[data-grab] { cursor: grab; }
html[data-grabbing], html[data-grabbing] * { cursor: grabbing !important; }
```

- `data-grab` va sur la poignée `⠿` et sur les en-têtes de racine de l'explorateur.
- Un audit vérifie que chaque élément cliquable entre dans la règle. Un `div` cliquable sans rôle reçoit le rôle qui convient, ou à défaut `cursor-pointer`.

## Flux principal : déposer un onglet sur un bord

```mermaid
sequenceDiagram
    actor U as Utilisateur
    participant T as GroupTabs (groupe A)
    participant D as layout/drag.ts
    participant H as layout/hit.ts
    participant O as DropOverlay
    participant W as stores/workspace
    participant B as editor/buffers

    U->>T: pointerdown sur « main.rs »
    T->>D: startDrag({tab, group: A})
    U->>D: pointermove (> 4 px)
    D->>D: html[data-grabbing], mesure des groupes
    loop chaque pointermove
        D->>H: hitTest(point, cibles, source)
        H-->>D: {edge: right, group: B, preview}
        D->>O: aperçu (rectangle translucide)
    end
    U->>D: pointerup
    D->>W: moveTab(A, main.rs, B, edge right, copy=false)
    W->>W: tree.splitGroup(B, right, C) + onglet A→C
    W->>W: removeGroup(A) si vide
    W->>B: vue C attachée (nouvel état), vue A détachée
    W-->>U: rendu : C à droite de B, actif
```

## Alternatives écartées

| Option | Pourquoi elle est écartée |
|---|---|
| Onglets de la barre de titre qui suivent le groupe actif | choix de l'utilisateur : onglets par groupe, visibles partout, et cible de dépôt évidente |
| Glisser HTML5 (`draggable`) | intercepté par la fenêtre Tauri sous Windows (déjà constaté dans l'explorateur) ; pas de contrôle du fantôme ni du curseur |
| Un seul `EditorState` partagé entre deux `EditorView` | CodeMirror ne le permet pas : une vue possède son état ; curseur et défilement doivent de toute façon différer |
| Historique d'annulation commun aux vues | demanderait de router Ctrl+Z vers l'état d'origine de chaque changement ; l'historique par vue est le modèle de référence de CodeMirror et reste prévisible |
| Grille fixe (2 ou 4 cases) au lieu d'un arbre | ne permet pas « à droite de ce groupe-ci » ni les mélanges horizontal / vertical |
| Bibliothèque de mise en page (dockview, flexlayout) | dépendance lourde, style et accessibilité à réécrire, contrôle du glisser perdu ; l'arbre tient en ~300 lignes testables |

## Risques et parades

| Risque | Impact | Parade |
|---|---|---|
| Double notification LSP ou dirty avec deux vues | Élevé | annotation de synchro ; une seule notification par transaction d'origine ; test sur deux états d'un même fichier |
| Régressions partout où `s.active` / `s.tabs` sont lus (≈ 20 fichiers) | Élevé | sélecteurs communs introduits d'abord ; un seul groupe d'abord (comportement inchangé), multi-groupes ensuite ; tests du store mis à jour |
| Raccourcis AZERTY (Ctrl+1 → `&`, `\` via AltGr) | Moyen | correspondance par `e.code` ; tests de `commandForEvent` avec des événements AZERTY simulés |
| Ctrl+K avalé alors que l'utilisateur voulait taper | Faible | Ctrl+K n'est pris par rien d'autre ; délai de 1,5 s, Échap, indication dans la barre d'état |
| Coût de plusieurs vues CodeMirror | Faible | au plus quelques groupes ; les états non affichés ne sont pas rendus |
| Mesure du DOM pendant le glisser | Faible | mesure au début et sur `resize` ; `hitTest` pur sur des rectangles |
| Session v2 illisible par une ancienne version | Faible | une ancienne version lit une session inconnue comme vide, sans planter (comportement actuel de `parseSession`) |

## Stratégie de test

- **Unitaires (bun)** :
  - `tree.ts` : division, normalisation, déplacement, fusion, redimensionnement borné, `canSplit`, ordre de lecture, voisin ;
  - `hit.ts` : chaque zone, exclusions, onglet seul, groupe unique ;
  - `registry.ts` : `e.code`, AZERTY, accords, délai, Échap ;
  - `buffers.ts` : deux états synchronisés, une seule notification, historique par vue ;
  - `crates/inser-editor/src/session.rs` : v2 aller-retour, v1 → un groupe, disposition invalide ;
  - store : `moveTab`, `closeTab` sur la dernière vue, `closeGroup`.
- **Rendu** (navigateur intégré, `invoke` simulé) : en-têtes de groupe, interstices, aperçu des zones, fantôme, curseurs.
- **Manuel** (fenêtre native) : glisser réel sous WebView2, raccourcis AZERTY, LSP dans deux vues.
