# Conception technique - Coloration des Makefile et aperçu Markdown

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Slug :** makefile-et-apercu-markdown
- **Date :** 2026-11-29
- **Statut :** Approuvée
- **Spec :** [spec.md](spec.md)

## Analyse d'impact

| Zone | Fichiers | Changement |
|------|----------|------------|
| Langages | `crates/inser-editor/src/languages.rs` | reconnaissance par nom de fichier, Makefile, analyseur d'un bloc de code par son nom |
| Makefile | `crates/inser-editor/src/languages.rs` **(nouveau)** | analyseur `StreamLanguage`, indentation par tabulation |
| Aperçu | `crates/inser-editor/src/views/preview_view.rs` **(nouveau)** | analyse, liens, source en direct, rendu React |
| Onglets | `crates/inser-editor/src/store/`, `crates/inser-editor/src/session.rs` | nouveau type d'onglet « aperçu », enregistré et restauré |
| Documents | `crates/inser-editor/src/store/buffers.rs` | abonnement aux changements d'un document |
| Interface | `GroupView`, `GroupHeader`, `GroupTabs`, `DragGhost`, `focus.ts`, `theme.ts`, `shell/StatusBar.tsx` | affichage, bouton, focus, couleurs exportées |
| Commandes | `crates/inser-ui/src/commands.rs` | `markdown.openPreview`, `markdown.openPreviewToSide` |
| Filtres d'onglets | `crates/inser-workbench/src/palette/mod.rs`, `features/remote/store.ts`, `lsp/session.ts` | un aperçu n'est pas un fichier ouvert |
| Dépendances | `package.json` | `@lezer/markdown` et `style-mod` déclarés (déjà installés par CodeMirror) |
| Backend Rust | aucun | `state_json` reste opaque pour lui |

## Solution

### Vue d'ensemble

- **Makefile :** CodeMirror n'a pas de mode Makefile. Un petit analyseur ligne par ligne (`StreamLanguage`) suffit et ses couleurs viennent du thème existant.
- **Aperçu :** un onglet calqué sur l'onglet de diff (clé `preview:<FileKey>`). Le Markdown est analysé par `@lezer/markdown` (avec l'extension GFM), converti en un arbre simple, puis rendu en éléments React. Aucun HTML n'est jamais injecté.

### Architecture

```mermaid
flowchart LR
    cmd["builtin.ts<br/>markdown.openPreview*"] -->|"openPreview(file, where)"| ws["stores/workspace.ts<br/>onglet preview:FileKey"]
    ws --> session["stores/sessionState.ts"]
    ws --> gv["GroupView"]
    gv --> view["preview/PreviewView.tsx"]
    view --> source["preview/source.ts"]
    source -->|"subscribeDoc"| buffers["editor/buffers.ts"]
    source -->|"sans buffer : readFile"| disk["ipc/fs.ts"]
    view --> parse["preview/parse.ts<br/>@lezer/markdown + GFM"]
    view --> links["preview/links.ts"]
    links -->|"openFile"| ws
    view -->|"blocs de code"| langs["editor/languages.ts"]
    langs --> mk["editor/makefile.ts"]

    classDef new fill:#d4f8d4,stroke:#2e7d32,color:#000
    classDef changed fill:#fff3c4,stroke:#b7791f,color:#000
    class view,source,parse,links,mk new
    class cmd,ws,session,gv,buffers,langs changed
```

### Composants

- **`editor/makefile.ts`** - `makefile(): Extension`. États : début de ligne, recette (ligne commençant par une tabulation, continuations `\` comprises), bloc `define`, références imbriquées `$(… $(…))`. Un jeton par élément d'AC-1.2. Il ajoute `Prec.highest(indentUnit.of("\t"))`, qui l'emporte sur le réglage « Insérer des espaces » pour ces seuls fichiers.
- **`editor/languages.ts`** - `lookup` teste d'abord le nom (`Makefile`, `makefile`, `GNUmakefile`, `Makefile.*`), puis l'extension (`mk`, `markdown` s'ajoutent). Ajouts : `isMarkdown(path)` et `codeParser(nom)` pour les blocs de code (`ts`, `rust`, `make`…).
- **`preview/parse.ts`** - `parsePreview(texte): Node[]`, module pur. Gère les liens par référence, les entités courantes, les listes serrées ou espacées, les ancres de titres (règle GitHub). HTML et commentaires deviennent du texte ; une image devient son texte alternatif et son chemin.
- **`preview/links.ts`** - `classifyLink(href, fichier)` : `anchor`, `file` (chemin résolu sur la même machine, dans une racine du workspace), `external` (`http`, `https`, `mailto`), `blocked` (tout le reste). Les liens sont des éléments `role="link"` sans `href` : la fenêtre ne peut pas naviguer.
- **`preview/source.ts`** - fournit le texte : le document ouvert s'il existe, sinon le disque. Limite le rythme : 150 ms après la dernière frappe, 300 ms au plus pendant une saisie continue.
- **`preview/PreviewView.tsx`** et **`crates/inser-editor/src/views/preview_view.rs`** - rendu, états vide et erreur, défilement conservé par groupe. Les blocs de code sont colorés par `highlightCode` avec le `HighlightStyle` de `theme.ts`.

### Données

Aucune migration. `Tab` gagne `preview?: { file: FileKey }`, `SessionTab` et `PendingTab` gagnent `preview?: boolean`. La version de session reste 2 : les champs absents valent « fichier ».

### Interfaces

```ts
// stores/workspace.ts
openPreview(file: FileKey, where: "here" | "side", box?: Rect): void;
export const isFileTab: (tab: Tab) => boolean;      // ni diff, ni aperçu

// editor/buffers.ts
subscribeDoc(file: FileKey, listener: () => void): () => void;
```

- `where: "side"` : le groupe voisin de droite, sinon un nouveau groupe ; le focus reste sur la source. Si la place manque, l'aperçu s'ouvre dans le groupe courant.
- Raccourcis : Ctrl+Maj+V et Ctrl+K V, actifs seulement quand l'onglet actif est un fichier Markdown. Ailleurs, les touches gardent leur sens.

### Parcours principal

```mermaid
sequenceDiagram
    actor U as Utilisateur
    participant H as GroupHeader
    participant W as workspace.ts
    participant P as PreviewView
    participant S as source.ts
    participant B as buffers.ts

    U->>H: bouton « Aperçu » (AC-3.1)
    H->>W: openPreview(file, "side")
    W->>W: onglet preview:file dans le groupe de droite
    W-->>P: rendu du groupe
    P->>S: watch(file)
    S->>B: getBuffer(file) puis subscribeDoc
    B-->>S: texte
    S-->>P: texte, analysé puis rendu
    U->>B: saisie dans la source
    B-->>S: changement
    S-->>P: texte à jour (moins de 500 ms, AC-3.2)
```

### Origine du texte d'un aperçu

```mermaid
stateDiagram-v2
    [*] --> Document : fichier ouvert dans un onglet
    [*] --> Disque : fichier non ouvert
    Disque --> Document : le fichier est ouvert
    Document --> Disque : dernier onglet source fermé
    Disque --> Disque : changement sur le disque, relecture
    Disque --> Indisponible : lecture impossible (AC-2.7)
    Indisponible --> Disque : fichier de nouveau lisible
```

## Ajustements faits pendant l'implémentation

- `commands/registry.ts` : nouvelle option `Command.yieldKey`. Le registre consommait un raccourci même désactivé ; Ctrl+Maj+V garde ainsi son sens hors d'un fichier Markdown. Ctrl+K V se comporte comme les autres accords en Ctrl+K : la touche reste consommée dans l'éditeur.
- `stores/workspace.ts` : ajout de `onDiskCheck` (la source d'un aperçu s'y abonne), `isFileKey`, `previewKeyOf`, `activeFile` ; `findTab` prend une sorte d'onglet.
- Les appels qui rendaient le focus à la vue CodeMirror masquée passent par `focusGroupEditor` (palette, réglages, terminal, dialogues).
- Disque distant : la surveillance SSH relève l'arborescence toutes les 2 à 30 s. Le délai d'AC-3.2 n'y est pas tenu pour un changement fait hors d'inser.
- Dossiers exclus de la surveillance (`node_modules`, `target`, `.venv`…) : un aperçu sans onglet source n'y est relu qu'au retour dans la fenêtre.
- Un aperçu déplacé vers un autre groupe ne garde pas son défilement.

## Alternatives écartées

| Option | Raison |
|--------|--------|
| `marked` ou `react-markdown` avec assainissement | dépendances en plus ; la CSP est désactivée (`tauri.conf.json`), toute injection de HTML aurait accès aux commandes Tauri |
| Étendre `lsp/markdown.ts` | analyseur volontairement réduit (ni tableaux, ni imbrication, ni liens) |
| Aperçu à la place de l'éditeur, sans onglet | ne permet pas le côte à côte (US-3) |
| `@codemirror/legacy-modes` | ne fournit pas de mode Makefile |

## Risques

| Risque | Impact | Parade |
|--------|--------|--------|
| Un endroit traite un aperçu comme un fichier (enregistrement, LSP, palette) | Élevé | `isFileTab` partout où `!t.diff` est testé ; tests du store et de la session |
| Injection ou navigation depuis un fichier hostile | Élevé | aucun `dangerouslySetInnerHTML`, liste blanche de liens, tests dédiés |
| Gros fichier Markdown qui ralentit la saisie | Moyen | rythme limité, aperçu hors du chemin de frappe, au-delà de 1 Mo mise à jour après 800 ms de pause (écart assumé à AC-3.2) |
| Disque non surveillé pour un fichier sans onglet source | Moyen | `source.ts` s'abonne aux événements transmis à `checkDisk` ; à vérifier en local et en SSH |
| Session lue par une ancienne version d'inser : l'aperçu revient en fichier | Faible | accepté |

## Stratégie de test

- **Unitaires (`bun test`) :** jetons de `makefile.ts` ligne par ligne ; noms reconnus ; `parsePreview` (chaque élément d'AC-2.2, HTML hostile) ; `classifyLink` ; rythme de `source.ts` ; onglets d'aperçu dans le store et la session.
- **Statique :** `bun run build` (`tsc --noEmit` puis Vite).
- **Manuel :** parcours des critères dans le navigateur (aperçu Vite) autant que possible sans backend ; le reste est à vérifier dans l'application Tauri.
