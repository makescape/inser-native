# Tâches - Groupes d'éditeurs et glisser-déposer

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Slug :** editor-groups
- **Design :** [design.md](design.md)

Chaque tâche est testable seule et laisse l'application fonctionnelle.

## Ordre d'exécution

```mermaid
flowchart LR
    T1["T1 - Clavier (e.code, accords) + curseurs"] --> T4
    T2["T2 - Buffers multi-vues + LSP"] --> T4["T4 - Store groupes + session v2"]
    T3["T3 - layout/tree.ts + hit.ts (purs)"] --> T4
    T4 --> T5["T5 - UI des groupes + commandes"]
    T5 --> T6["T6 - Glisser-déposer"]
    T6 --> T7["T7 - Revue, QA, docs"]

    classDef par fill:#d4f8d4,stroke:#2e7d32
    class T1,T2,T3 par
```

T1, T2 et T3 tournent en parallèle sur des fichiers disjoints : `registry.ts` et `crates/inser-ui/src/tokens.rs` pour T1, `buffers.ts` et `lsp/*` pour T2, `editor/layout/*` (nouveaux fichiers) pour T3.

## Tâches

- [x] **T1** - Registre de raccourcis : `e.code`, accords « Ctrl+K puis X » ; curseurs `data-grab` / `data-grabbing` ; audit des éléments cliquables
  - Couvre : AC-5.5 (socle), AC-7.1 à AC-7.3
  - Fichiers : `crates/inser-ui/src/commands.rs` (+ test), `crates/inser-ui/src/tokens.rs`, composants cliquables sans rôle
  - Fini quand : tests du registre (AZERTY, accords, délai, Échap) passent, build OK
- [x] **T2** - Buffers : un doc par fichier, un état par vue, synchronisation ; LSP : une notification, diagnostics sur toutes les vues, contexte de la vue active
  - Couvre : AC-4.2, AC-4.3, AC-4.5 (socle)
  - Fichiers : `crates/inser-editor/src/store/buffers.rs` (+ test), `crates/inser-lsp/src/client.rs`, `crates/inser-lsp/src/session.rs`
  - Fini quand : deux états synchronisés sont testés, l'app marche à l'identique avec une vue, build OK
- [x] **T3** - Arbre de disposition et géométrie du dépôt, purs
  - Couvre : AC-1.4, AC-1.7, AC-2.1 à AC-2.4, AC-3.3, AC-5.2, AC-5.3 (logique)
  - Fichiers : `crates/inser-editor/src/layout/tree.rs`, `crates/inser-editor/src/layout/hit.rs` (+ tests)
  - Fini quand : tests complets passent
- [x] **T4** - Store : `groups`, `layout`, `activeGroup`, `files` ; actions de groupe ; sélecteurs communs ; session v2
  - Couvre : AC-1.2, AC-1.3, AC-1.5, AC-1.6, AC-4.1, AC-4.4, AC-6.1 à AC-6.3
  - Fichiers : `crates/inser-editor/src/store/`, `crates/inser-editor/src/session.rs`, `crates/inser-editor/src/store/persist.rs` (+ tests), tous les lecteurs de `active` / `tabs`
  - Fini quand : build et tests OK, un seul groupe se comporte comme avant
- [x] **T5** - UI : `EditorGroups`, `GroupView`, `GroupHeader`, `GroupTabs`, interstices ; barre de titre sans onglets ; commandes et raccourcis de groupe
  - Couvre : AC-1.1 à AC-1.8, AC-5.1 à AC-5.4
  - Fichiers : `crates/inser-editor/src/*`, `crates/inser-app/src/shell/title_bar.rs`, `crates/inser-ui/src/commands.rs`
  - Fini quand : build OK, rendu vérifié dans le navigateur intégré
- [x] **T6** - Glisser-déposer : onglets, poignée, fichiers de l'explorateur, zones, fantôme, Ctrl, Échap
  - Couvre : US-2, US-3, AC-4.1, AC-2.9, AC-7.2
  - Fichiers : `crates/inser-editor/src/views/editor_area.rs`, `crates/inser-editor/src/views/editor_area.rs`, `crates/inser-editor/src/views/ghost.rs`, `crates/inser-editor/src/views/editor_area.rs`, `crates/inser-editor/src/views/editor_area.rs`, `crates/inser-editor/src/views/explorer.rs`
  - Fini quand : build OK, glisser vérifié au rendu
- [x] **T7** - Revue de code, QA de chaque AC, DESIGN.md, PRODUCT.md

## Notes

Les écarts au design découverts pendant l'implémentation sont notés ici.

### T1

- **Syntaxe des raccourcis** (documentée sur `Command.keybinding`) : la touche nue se compare toujours à `e.key` (exception « ` » = `Backquote`) ; **entre crochets**, elle se compare au code physique, comme dans VS Code : `Ctrl+[Digit1]`, `Ctrl+[Backslash]`, `Ctrl+[KeyW]`. Les étapes d'un accord sont séparées par une espace : `Ctrl+K ArrowLeft`, `Ctrl+K [KeyW]`. Pour T5 : `view.splitRight` = `Ctrl+[Backslash]` + `altKeybindings: ["Ctrl+[IntlBackslash]"]` ; `view.focusGroupN` = `Ctrl+[DigitN]` ; `view.closeGroup` = `Ctrl+K [KeyW]` (la touche W physique, « Z » en AZERTY) ou `Ctrl+K W` (la lettre W).
- **AltGr** (`getModifierState("AltGraph")`, ou Ctrl+Alt sans `Alt` dans le raccourci) ne déclenche jamais de raccourci.
- **Accords** : une séquence l'emporte sur un raccourci simple égal à sa première étape. Pendant l'attente (1,5 s, `CHORD_TIMEOUT`), toute touche non modificatrice est consommée ; Échap ou une touche sans suite annule. Écart au design : Ctrl resté enfoncé depuis `Ctrl+K` est toléré à l'étape suivante si aucune séquence n'exige Ctrl (« Ctrl+K puis Ctrl+← » marche).
- **État d'attente** : `usePendingChord` (zustand, `{ pending: "Ctrl+K" | null }`), affiché « Ctrl+K… » dans la barre d'état. `installKeymap(target, { timeout })` accepte un délai pour les tests.
- **Curseurs** : `[data-grab]` (grab) et `html[data-grabbing]` (grabbing `!important`) dans `crates/inser-ui/src/tokens.rs` ; `data-grab` sur les en-têtes de racine de l'explorateur quand il y a au moins deux racines ; `data-grabbing` posé au premier mouvement de `startDrag`, retiré à la fin ou à l'annulation.
- **Audit** : tous les éléments cliquables relevés étaient déjà des `<button>` ou portaient `tab` / `treeitem` / `option` (onglets d'éditeur et de terminal, lignes de l'explorateur, Git, Recherche, Problèmes, Références, Remote, pastilles de la barre d'état, récents de l'accueil, Menu, menu du terminal, toasts, interrupteurs et segments des réglages, options de palette et de dialogues). La règle `pointer` couvre en plus `button`, `link`, `menuitem*`, `switch`, `radio`, `checkbox` en rôle, et les cases à cocher natives (panneau de recherche de CodeMirror). Les fonds de dialogue (`onMouseDown` de fermeture) et les séparateurs (`role=separator`, col/row-resize) gardent leur curseur.

### T3 (fait)

- `tree.ts` exporte aussi `findPath(tree, id)` et `nodeAt(tree, path)`. `normalize` rend `LayoutNode | null` (null si aucun groupe). `resize(tree, path, index, deltaPx, box)` prend les minimums de `minSize` (pas de paramètre `min`) et rend le même objet si rien ne change.
- Géométrie : `GAP` (6 px) entre enfants ; `sizes` portent sur l'espace sans les interstices ; le dernier enfant finit pile au bord de la boîte.
- `canSplit` ne vérifie que l'axe de la division (l'autre axe ne change pas) : une fenêtre basse n'empêche pas de diviser à droite.
- `readingOrder(tree, box)` et `neighbor(tree, id, dir, box)` prennent la boîte (et non les rectangles) ; égalité de recouvrement → premier groupe dans l'ordre de l'arbre.
- `parseLayout` : forme invalide → null ; groupe inconnu de `knownIds` ou en double → retiré ; tailles corrigées ; profondeur max 32.
- `hitTest(point, metrics, source, tree, box)` : quand la source quitte sa place (groupe glissé, onglet seul), `canSplit` est évalué sur l'arbre **sans** le groupe source. Bord refusé par `canSplit` → centre (ou rien sur son propre groupe). Index d'insertion à interpréter par le store pour un réordonnement (position avant retrait).

### T2 - Buffers multi-vues + LSP

- **API de `buffers.ts`** : `attachView(group, view)`, `detachView(group)`, `showBuffer(group, file)` (crée le slot même sans vue montée), `viewOf(group)`, `viewedKey(group = actif)`, `getActiveView()`, `groupOfView(view)`, `stateOf(group, file)`, `groupsOf(file)`, `getBuffer(file)` (vue du groupe actif, puis toute vue montée, puis slot, puis primaire), `updateBuffer(file, spec, group?)`, `dispatchTo(group, file, tr)`, `updateAll(file, f)`, `revealAt(file, target, group = actif)`, `replaceDoc`, `dropView(group, file)`, `dropBuffer(file)`, `clearBuffers()`, `syncSpec(tr)` (pure), `syncAnnotation`.
- **Crochets pour T4/T5** : `setActiveGroupResolver(() => GroupId)` (défaut : groupe 1) et `setGroupFocusHandler((group) => void)` (défaut : rien), appelé par `focusGroupOf(view)` au Ctrl+clic. `createBuffer` passe désormais `(update, group)` à `onUpdate` : T4 peut ignorer le curseur d'un groupe non actif.
- **Écart** : `GroupId` est déclaré dans `buffers.ts` (`number`) pour ne pas dépendre de `layout/tree.ts`, écrit en parallèle ; T4 peut l'importer de l'un ou l'autre.
- **Écart** : l'état « primaire » n'est la référence que tant qu'aucun groupe n'a de slot ; le premier slot le reprend tel quel (historique et diagnostics gardés), le dernier fermé par `dropView` le redevient. Une nouvelle vue copie texte, sélection, diagnostics et défilement de la vue de référence.
- **`replaceDoc`** passe par `updateBuffer` : une transaction d'origine (hors historique) recopiée dans les autres vues, une seule notification.
- **`autocompletion()`** figure dans `setup` et dans `lspExtensions` : sans risque (les extensions internes sont des constantes dédupliquées, les configurations fusionnées) ; laissé tel quel.
- **Tests** : `settings.test.ts` importe désormais une instance fraîche du store (`./settings.ts?fresh`), car `buffers.test.ts` charge le store avant que son `localStorage` simulé soit posé.

### T4 - Store groupes + session v2

- **État** (`stores/workspace.ts`) : `files: Record<TabKey, TabInfo>` (`TabInfo` = `Tab` : `key`, `path`, `name`, `dirty`, `eol`, `diff?` ; objet stable, partagé par les groupes), `groups: Record<GroupId, { tabs: TabKey[]; active: TabKey | null }>`, `layout: LayoutNode`, `activeGroup: GroupId`, `cursor` (vue du groupe actif seulement). Invariant : une clé est dans `files` si et seulement si au moins un groupe l'affiche. Départ et `replaceWorkspace` : groupe 1 seul, vide. `GroupId` unifié : déclaré dans `layout/tree.ts`, réexporté par `buffers.ts` et `workspace.ts`.
- **Sélecteurs** : `activeTab(s)`, `activeTabInfo(s)` (stables) ; `groupTabs(s, id)`, `tabsOf(s)` (onglets distincts, groupes dans l'ordre de la disposition), `viewsOf(s, key)` rendent un nouveau tableau : dans un composant, `useShallow`. `isOpen(s, key)`. `findTab(tabs, file, side)` garde sa signature (lui passer `tabsOf(s)`).
- **Actions** : `openFile` / `openDiff` → groupe actif (déjà ouvert ailleurs : une vue de plus dans le groupe actif) ; `activate(group, key)` (donne aussi le focus au groupe) ; `focusGroup(id)` (recale `cursor` sur la vue du groupe) ; `closeTab(group, key)` ; `closeGroup(id)` → `Promise<boolean>` (le dernier groupe reste, ses onglets sont fermés) ; `splitGroup(id, edge, box?)` → id créé ou null ; `moveTab(from, key, to, copy)` avec `to` = `{ group, index }` | `{ group, edge }` | `{ group, center: true }` (`TabDestination`) ; `moveGroup(id, target, edge)` ; `mergeGroup(id, into)` (l'onglet actif de `id` devient actif dans `into`) ; `resizeSplit(path, index, deltaPx, box)` ; `moveActiveTab(direction, box)` ; `cycleTab`, `reorderTabs(keys, group = actif)` ; `restoreGroups(layout, active)` (session) ; `save(file = onglet actif du groupe actif)`.
- **Buffers** : les slots sont créés à l'affichage (`showBuffer` du `CodeEditor`, ou `revealAt` avec le groupe) ; le store n'appelle que `dropView` (vue non dernière, onglet déplacé) et `dropBuffer` (dernière vue). Un onglet déplacé sans autre vue garde son état complet (historique compris) : `dropView` le rend à l'état primaire, que reprend le premier slot de la cible. `setActiveGroupResolver` et `setGroupFocusHandler` sont branchés en fin de module.
- **Groupes vidés** : retirés par `closeTab`, `closeGroup`, `moveTab`, `mergeGroup` et le retrait d'un dossier, jamais le dernier ; le focus passe au groupe précédent dans l'ordre de l'arbre (sinon le suivant). La relocalisation d'un dossier garde les groupes vidés (ses onglets y sont rouverts aussitôt).
- **Onglets en attente** : `PendingTab` gagne `group?` et `index?`. `restorePending` rouvre chaque onglet dans son groupe (le groupe actif s'il n'existe plus) sans changer le groupe actif ; `active: true` active l'onglet dans son groupe ; un groupe sans onglet actif prend le premier rouvert. Même fichier dans deux groupes : une vue de plus, à son curseur.
- **Session v2** (`crates/inser-editor/src/session.rs`) : `{ v: 2, layout, groups: { [id]: { tabs: SessionTab[], active: index | null } }, activeGroup, expanded, collapsedRoots, sidebar, bottom, terminals }` ; `activeTab` et `tabs` disparaissent. v1 → groupe 1 (`activeTab` → position). Disposition illisible, ou qui laisse de côté un groupe ayant des onglets → groupe 1 avec tous les onglets valides (ordre des groupes, sans doublon). Les groupes sont créés vides au `begin` de la restauration (`restoreGroups`), avant tout montage : un groupe dont tout attend garde sa place.
- **Écart** : `activeDone` (plan de restauration) disparaît ; l'onglet actif de chaque groupe voyage avec ses onglets en attente (`PendingTab.active`), et `buildSession` le garde tant que son dossier n'est pas monté. Un onglet en attente est enregistré à sa position (`index`) dans son groupe. `savedOrder` rend l'ordre par groupe. `SnapshotInput` prend `layout`, `groups` (`{ tabs, active }` par id), `activeGroup` et `cursorOf(key, group)` (curseur de chaque vue).
- **UI provisoire** : `EditorArea` n'affiche que le groupe actif (`CodeEditor`, `PaneHeader`, `DiffView` reçoivent `group`) ; `TitleBar` montre `groupTabs` du groupe actif. **Pour T5** : rendre l'arbre (`layout`) avec un `CodeEditor` par groupe (`group` = id), brancher `focusGroup` au pointeur/focus d'un groupe, `resizeSplit` aux interstices, `closeGroup`, `splitGroup(activeGroup, "right" | "bottom", box)`, `moveActiveTab(dir, box)`, `focusGroupN` via `readingOrder(layout, box)` ; la boîte vient de la mesure du conteneur des groupes. Les onglets de `TitleBar` partent dans `GroupTabs` (avec `useShallow(groupTabs)`).

### T5 - UI des groupes + commandes

- **Composants** (`crates/inser-editor/src/`) :
  - `EditorArea` : réglages, accueil ou panneau vide de démarrage par-dessus tout le corps ; `EditorGroups` reste monté dessous (masqué).
  - `EditorGroups` : rend `layout`. **Écart au design** : pas de flex imbriqué ; les groupes sont placés en absolu d'après `layoutBoxes(layout, {0, 0, largeur, hauteur})` et rendus à plat, triés par id. Même géométrie que `tree.ts` / `hitTest` / `neighbor` au pixel près, et surtout une division ou un déplacement ne démonte pas les vues CodeMirror existantes (le flex imbriqué change le parent DOM du groupe divisé). Interstices `role="separator"` (`aria-orientation`, `aria-valuenow` = part en %, focalisables) d'après `splitBoxes` : pointer capture + `lostpointercapture` ; le pas est recalculé depuis la frontière réelle (bornée par les minimums, elle repart avec le pointeur) ; ←→ / ↑↓ = 16 px, Maj ×4.
  - `GroupView({ id, rect, position, several })` : panneau `rounded-panel` / `border-hairline` / `bg-panel` ; `onPointerDownCapture` et `onFocusCapture` → `focusGroup(id)`. Seul groupe sans onglet : `EditorWelcome` sans en-tête ; groupe vide parmi d'autres : en-tête et corps vide.
  - `GroupHeader({ group, several, focused, onGripPointerDown?, onTabPointerDown? })` (ligne 1) et `Breadcrumb({ file })` (ligne 2, ex-`PaneHeader` sans poignée ni `×` : la croix est sur l'onglet). `DiffView` a désormais un en-tête de 28 px (ligne 2), clé `${group}:${tab}`.
  - `GroupTabs({ group, marked, focused, onTabPointerDown? })` : reprise de `TitleBar.Tabs` sur `useShallow(groupTabs)`, suffixes par groupe. L'onglet actif est remis en vue aussi quand la barre change de taille (ResizeObserver : un groupe qui rétrécit cachait son onglet actif).
  - `CodeEditor` (fichier à part) ne prend le focus et ne met à jour le curseur de la barre d'état que si son groupe est actif (un groupe en arrière-plan ne vole pas le focus). `EditorWelcome` : l'ancien `Welcome` de l'éditeur.
  - Groupe actif distingué seulement s'il y a plusieurs groupes : liseré ambre de 2 px sous son onglet actif ; l'onglet actif d'un groupe sans focus passe en `fg-muted`.
- **Boîte des groupes** (`crates/inser-editor/src/store/mod.rs`) : `useGroupsSize` (zustand, `{ width, height }`, la dernière taille visible est gardée quand le corps est masqué) pour le rendu ; `groupsBox(): Rect | null` mesure le conteneur **à l'appel**, en coordonnées client (comme `clientX`/`clientY`), et retombe sur la dernière mesure visible ; `groupsElement()` rend le conteneur. Les commandes passent `groupsBox()` à `splitGroup`, `moveActiveTab`, `readingOrder`.
- **Commandes** (`builtin.ts`) : `view.splitRight` (`Ctrl+[Backslash]`, alt `Ctrl+[IntlBackslash]`), `view.splitDown`, tous deux désactivés sans onglet actif ; `view.focusGroup1..4` (`Ctrl+[Digit1..4]`, désactivée s'il n'y a pas assez de groupes : ni palette ni raccourci) ; `view.moveTabLeft/Right/Up/Down` (`Ctrl+K ArrowLeft`…, désactivées sans onglet actif) ; `view.closeGroup` (`Ctrl+K [KeyW]`, alt `Ctrl+K W`, désactivée avec un seul groupe). Après chacune, `closeSettings()` puis focus sur la vue du groupe actif par `setTimeout(0)` (pas `requestAnimationFrame`, qui ne tourne pas dans un webview qui ne peint pas). Le `×` de l'en-tête donne le focus à son groupe puis lance `view.closeGroup`.
- **Barre de titre** : onglets, bloc aligné sur le panneau latéral et séparateur retirés ; la classe `.fold-track` (theme.css) et `sidebarResizing` (stores/layout.ts) n'avaient pas d'autre usage et sont supprimés ; `App` garde l'état de redimensionnement du panneau latéral en local. `.fold-flip` reste (icône du bouton Panneau latéral).
- **DESIGN.md** : barre de titre sans onglets, en-tête de groupe, onglets sur panneau, interstices entre groupes, liseré dans la liste des usages de l'accent (et retrait de « poignée pendant le glisser » de cette liste, qui contredisait la règle des poignées).
- **Points d'accroche pour T6** :
  - `GroupHeader.onGripPointerDown(e)` : la poignée `<span data-grab data-group-grip={id}>` ;
  - `GroupTabs.onTabPointerDown(e, tab, index)` (passé par `GroupHeader.onTabPointerDown`) ; la croix d'un onglet arrête la propagation de `pointerdown` ; le clic d'un onglet appelle `closeSettings()` puis `activate` (à ignorer après un glisser) ;
  - DOM : `section[data-group={id}]` (rectangle du groupe), `[role=tablist][data-group-tabs={id}]` (barre), `[role=tab][data-tab-index][data-tab-key]` (onglets) ; `groupsElement()` et `groupsBox()` pour le conteneur. `GroupView` ne passe encore aucun gestionnaire : T6 les branche là.
- **Rendu vérifié** (navigateur intégré, Vite seul, `invoke` simulé) : un groupe identique à l'ancien rendu avec les onglets dans l'en-tête ; deux groupes (Ctrl+\ par `code`) ; trois en L (« Diviser l'éditeur en bas ») ; interstice glissé à la souris, borné à 240 px ; interstice au clavier ; Ctrl+1/2/3 dans l'ordre de lecture avec le focus dans l'éditeur, Ctrl+4 sans effet ; Ctrl+K ← (fusion dans le voisin, groupe vidé retiré) et Ctrl+K → (groupe créé) ; Ctrl+K W (code `KeyW`) et clic sur `×` ; réglages par-dessus les groupes ; seul groupe vide = accueil sans en-tête. Curseurs calculés : `pointer` sur onglets, croix et boutons, `grab` sur `⠿`, `col-resize` / `row-resize` sur les interstices.
- **Non vérifié** : fenêtre native (WebView2), vraie frappe AZERTY, survol réel des curseurs (lus par `getComputedStyle`), LSP dans deux vues, confirmation de fermeture d'un groupe modifié (dialogue simulé).

### T6 - Glisser-déposer

- **Modules** : `layout/drop.ts` (pur, testé) : `DragItem` (`{ kind: "tab", group, tab, alone }` | `{ kind: "group", group }` | `{ kind: "file", file }`), `dropAction(item, target, copy)` → `DropAction` (`none` | `moveTab` | `moveGroup` | `mergeGroup` | `openFile` avec `place` = `{ index }` | `{ edge }` | `{ center: true }`), `describeDrop(action, name, position)` (annonce), `sameTarget`, `markerRect(target, metrics)` (repère de 2 px au milieu de l'espace entre deux onglets, borné à la barre). `layout/drag.ts` (contrôleur) : `startDrag(e, item)`, `cancelDrag()`, `useDrag` (zustand, `{ source, point, target, copy, metrics } | null`), `useDropAnnounce` (`{ text }`), `measureGroups()`, `itemName(item)`, `DRAG_THRESHOLD` (4).
- **Écart au design** : la décision « cible → action » vit dans `drop.ts` (et non `drag.ts`) pour être testée sans charger le store ni le DOM. `DragState` porte aussi `metrics` (lus par `DropOverlay` pour le repère).
- **Barre d'onglets mesurée** : du premier onglet jusqu'au bout de la ligne 1 de l'en-tête (`×` du groupe compris) : relâcher à droite des onglets les ajoute à la fin. La poignée et ce qui est à sa gauche comptent comme le groupe (bord haut, ou centre).
- **Ctrl** : relu à chaque `pointermove` et sur `keydown`/`keyup` Control ; `hitTest` reçoit `alone: alone && !copy` (une copie ne quitte pas son groupe : ses bords restent proposés). Un onglet copié n'est pas atténué.
- **Arrêts** : Échap (capture, consommé seulement une fois le seuil franchi ; avant, il abandonne l'appui sans être avalé), `pointercancel`, `blur` de la fenêtre. `data-grabbing` et `useDrag` sont toujours remis à zéro dans `stop`. Un seul glisser à la fois. Le clic qui suit un vrai glisser est avalé en capture sur `window` jusqu'au `setTimeout(0)` (onglets et lignes de l'explorateur sans état local). Bouton du milieu : jamais de glisser.
- **Après le dépôt** : focus rendu à la vue du groupe actif (`setTimeout(0)`, comme les commandes) ; annonce aria-live d'après le rang du groupe actif **après** le dépôt (« « main.rs » déplacé dans le groupe 2. », « … copié … », « … dans un nouveau groupe, le groupe 3. », « Groupe déplacé : c'est maintenant le groupe 3. », « Groupes fusionnés dans le groupe 1. », « « style.css » ouvert dans … »).
- **Fichier de l'explorateur** : `focusGroup(cible)`, `openFile`, puis `moveTab` dans le même groupe vers l'index visé, ou vers le bord (copie si le fichier était déjà dans la cible, sinon déplacement). Un groupe vide parmi d'autres ne se sépare pas de son seul onglet : un fichier lâché sur son bord s'ouvre dans ce groupe. Les dossiers n'ont pas de `onPointerDown` (AC-2.9) ; le glisser des en-têtes de racine est inchangé (fonction distincte, non partagée).
- **Rendu** : `DragGhost` (portail, `raised`, `shadow-float`, icône + nom, « + » cerclé en copie, poignée + onglet actif ou « Groupe vide » pour un groupe ; passe à gauche du pointeur à moins de 280 px du bord droit) ; `DropOverlay` (portail : voile `accent/10` + filet `accent/50`, `rounded-panel`, retrait de 4 px, transition 100 ms coupée par `prefers-reduced-motion` ; repère `fg-muted` de 2 px) et région aria-live. Montés dans `EditorGroups`. Onglet glissé à 50 %, groupe glissé à 60 %.
- **Rendu vérifié** (navigateur intégré, Vite seul, `invoke` simulé, pointer events par `dispatchEvent`) : onglet → barre d'un autre groupe (repère entre les deux onglets, inséré à cette position, actif) ; → bord droit (aperçu sur la moitié, groupe 3 créé) ; → centre (fin des onglets) ; → sa propre barre (réordonné) ; → barre d'état (rien) ; Échap (rien, `defaultPrevented`, `data-grabbing` retiré) ; Ctrl pressé en cours de glisser (« + » sur le fantôme, onglet copié) ; `blur` et `pointercancel` (rien, état remis à zéro) ; clic milieu (pas de glisser) ; poignée → bord droit d'un autre groupe (déplacé) et → centre (fusion, onglet actif de la source actif) ; seul groupe : aucune zone ; fichier de l'explorateur → bord bas (nouveau groupe dessous), → barre à l'index 0 ; clic simple sur un fichier : ouvert comme avant ; dossier : pas de glisser ; bord trop étroit (AC-1.7) → centre. Clic après chaque glisser : n'atteint pas l'onglet. Curseurs calculés : `pointer` (onglet), `grab` (⠿), `grabbing` sur l'éditeur pendant le glisser. Aucune erreur console.
- **Non vérifié** : fenêtre native (WebView2) avec une vraie souris ; réordonnement des en-têtes de racine avec deux dossiers (le mock n'en avait qu'un ; code non modifié) ; lecteur d'écran réel ; dépôt pendant un redimensionnement de la fenêtre (re-mesure sur `resize` codée, non testée).

### T7 - Corrections de revue et QA

- **Historique d'annulation** (`buffers.ts`) : `dropView(group, file, heir?)` donne l'historique de la vue fermée à la vue restante (`heir`, sinon celle de référence) si elle n'en a pas : elle reprend l'état fermé avec sa propre sélection (`setState` si montée, défilement gardé). Nouveau `moveView(from, to, file)` : un onglet déplacé emporte son slot complet (historique, sélection, défilement) ; vers un groupe qui a déjà le fichier, c'est un `dropView` avec héritage. `moveTab`, `mergeGroup` et `restoreGroups` (onglets d'un groupe absent de la disposition) passent par `moveView`. Tests : `buffers.test.ts` (taper dans A, fermer A, Ctrl+Z dans B), `workspace.test.ts`.
- **Défilement** : le dernier slot fermé laisse son défilement au fichier (`FileDoc.scroll`), repris par le prochain slot créé. Une vue qui a reçu une cible de défilement sans l'avoir appliquée (`Pane.restoring` : jamais mesurée visible, ex. démontée aussitôt par le StrictMode, ou masquée) ne la remplace plus par son instantané (`keptScroll`, testé) ; le drapeau tombe à la première mesure visible (`requestMeasure`, écouteur). Vérifié au rendu en dev (StrictMode) et en build : curseur restauré à la ligne 100 et à la ligne 60 (même fichier dans deux groupes), centré.
- **Groupes vides restaurés** : action `pruneEmptyGroups()` (groupes sans onglet ni onglet en attente, jamais le dernier), appelée au `begin` de la restauration, à la fin de chaque `restorePending` (fichiers disparus) et au retrait d'un dossier.
- **Groupe actif** : tout changement passe par `arrange` (ou `focusGroup`), qui recale le curseur de la barre d'état. Focus : `editor/focus.ts` (`focusGroupEditor`, `focusActiveEditor`, `keepEditorFocus`) ; Ctrl+W et la croix d'un onglet rendent le focus à l'éditeur du groupe actif quand il était dans les groupes ; commandes de groupe et dépôts passent par `focusActiveEditor`. Onglet actif en diff : focus sur la vue du `DiffView` (`[data-diff-view]`), sans éditeur : sur l'onglet actif.
- **Dépôt d'un fichier sur un groupe vide** : seul le centre est proposé (`hitTest`, testé), aperçu et annonce cohérents.
- **Onglet en attente actif** : `withoutPendingActive` (testé) retire le drapeau des onglets en attente d'un groupe où l'utilisateur active un onglet (`activate`, `openFile`, `openDiff`, `moveTab`, `mergeGroup`).
- **« Localiser… »** : `relocatedTabs` reporte `index` ; `restorePending` replace les onglets rouverts à leur position (`placeRestored`, testé), session comprise.
- **Glisser d'une racine de l'explorateur** : `blur` et `pointercancel` annulent, pointeur suivi par `pointerId`, Échap avant le seuil non avalé.
- **Ctrl+K** : `keyZone(target)` (testé) ; aucun accord ne démarre dans un champ de saisie hors CodeMirror ; pendant l'attente, une touche dans le terminal n'est consommée que par une séquence globale, sinon l'attente est abandonnée et la touche va au shell.
- **Accessibilité** : barre d'onglets nommée « Fichiers ouverts, groupe N » s'il y a plusieurs groupes ; l'annonce de `DropOverlay` est vidée 1,5 s après sa pose, une annonce identique est vidée puis reposée (`createAnnouncer`, testé).
- **Tailles** : `fitLayout(tree, box)` (`tree.ts`, testé) porte chaque enfant à son minimum quand la boîte le permet, pris sur les marges des autres au prorata ; appliqué par `EditorGroups` à chaque changement de disposition ou de taille (action `fitLayout`).
- **Fermeture d'un groupe** : `removeGroup` donne sa part au voisin immédiat (le précédent, sinon le suivant), comme VS Code ; tests de `tree.ts` et de `hit.ts` mis à jour (un groupe glissé libère sa place au profit de son voisin seulement).
- **Rendu vérifié** (navigateur intégré, Vite seul, faux backend) : session `[0,2 ; 0,5 ; 0,3]` avec un groupe dont le fichier a disparu → groupe retiré, groupe 1 recalé à 240 px ; Ctrl+W sur le dernier onglet d'un groupe → focus et curseur du groupe voisin ; taper, diviser, fermer la vue d'origine, Ctrl+Z dans la nouvelle → annulé ; onglet déplacé vers un groupe qui ne l'affichait pas → défilement gardé ; diff actif + Ctrl+1 → focus dans le diff ; Ctrl+K dans la palette → laissé au champ.
- **Non vérifié** : fenêtre native (WebView2), lecteur d'écran réel, glisser réel à la souris d'une racine de l'explorateur.
