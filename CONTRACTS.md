# inser natif — règles de portage

Réécriture en Rust de bout en bout (GPUI via `gpui-kit` 0.12) de `../inser` (Tauri 2 + React 19).
L'original reste la référence, en lecture seule : `../inser/src` (UI React), `../inser/src-tauri` (backend),
`../inser/DESIGN.md` (langage visuel, tokens), `../inser/PRODUCT.md` (périmètre), `../inser/docs/` (specs).
**Ne jamais modifier `../inser`.**

## Disposition

```
crates/
  inser-core/   backend sans Tauri (fichiers, recherche, PTY, Git, SSH, LSP, store SQLite, harness)
                → API publique décrite dans crates/inser-core/API.md
  inser-ui/     socle partagé : tokens et apparence, primitives, contrats (ce fichier)
  inser-app/    binaire `inser` : coquille (barres, panneaux, mode) ; assemble les fonctionnalités
  inser-<feat>/ une crate par fonctionnalité
assets/         polices (Geist, Geist Mono, OFL ; embarquées hors macOS), icônes
```

## Règles

1. **Fidélité UX/UI.** Reprendre les écrans, raccourcis et comportements de l’app React.
   Lire le composant `.tsx` d’origine avant de porter. Suivre DESIGN.md et `inser_ui::typography`.
   Écrire les libellés en anglais puis en français avec `inser_core::i18n::tr` ou `inser_core::tr_format!`.
   L’anglais est la langue par défaut. Les clés de stockage, les identifiants RPC et les données de l’utilisateur
   restent indépendants de la langue.
2. **Aucune couleur en dur.** Toujours `cx.tokens().<token>` (`inser_ui::TokensExt`) — mêmes noms que
   theme.css (`panel`, `hairline`, `fg_muted`, `accent`, `git_modified`, `diag_error`, `term.red`…).
3. **Primitives** de `inser_ui::primitives` : `panel`, `panel_header`, `chassis`, `floating`, `divider_h/v`,
   `IconButton` (icônes Lucide : `Lucide::PanelLeft`, mêmes noms que lucide-react), `count_badge`, `kbd`.
   Les composants `gpui_kit::component::*` (Input/éditeur de code, Tree, List, Tab, Popover, Dialog,
   Menu, Switch, Select, Notification, Resizable…) sont la base ; leur thème est déjà aligné sur les tokens.
   Source et exemples : `~/.cargo/registry/src/index.crates.io-*/gpui-component-0.12.0/`.
4. **Contrats entre fonctionnalités** (`inser_ui`) — ne pas appeler une autre crate de fonctionnalité :
   - `workspace::WorkspaceHandle::get(cx)` → `Entity<Workspace>` : dossiers, fichier actif, curseur,
     langage, fichiers modifiés ; événements `WorkspaceEvent`. Propriétaire : `inser-editor`.
   - `actions::*` : `OpenFile { file, line, col }`, `RevealInExplorer`, `OpenDiff`, `OpenPreview`,
     `ToggleSidebar`, `NewTerminal`, `Save`… Déclencher : `window.dispatch_action(Box::new(..), cx)`.
     Le gestionnaire vit chez le propriétaire (`.on_action(...)` sur sa vue, ou `cx.on_action` global).
   - `commands::Commands::register(cx, Command { id, title, category, action })` : la palette.
     Reprendre les id et titres de `../inser/src/commands/builtin.ts`.
   - Besoin d'un contrat qui manque : l'ajouter à `inser-ui` **de façon additive** (nouveau champ,
     nouvelle action), sans casser l'existant, et le signaler dans le rapport final.
5. **Backend** : uniquement via `inser-core` (lire `crates/inser-core/API.md`). Le runtime tokio est celui
   de `Core` ; repasser sur le thread UI avec `cx.spawn(async move |this, cx| ...)` / `Entity::update`.
6. **Interface d'une crate de fonctionnalité** : `pub fn init(cx: &mut App)` (actions, commandes,
   raccourcis propres) et des vues `Entity<…>` créées par `XxxView::new(window, cx)`. `inser-app` les
   branche dans `crates/inser-app/src/slots.rs` — les agents de fonctionnalité **ne modifient pas
   inser-app** ; ils fournissent un exemple autonome `examples/<feat>.rs` qui ouvre leur vue dans une
   fenêtre (cf. `crates/inser-app/src/main.rs` pour l'initialisation : `gpui_kit::init`,
   `inser_ui::fonts::load`, `inser_ui::appearance::init`, `WorkspaceHandle::init`).
7. **Tests** : porter les tests `*.test.ts` de la logique (fonctions pures, stores) en tests Rust
   `#[test]` dans la crate. La logique pure vit hors des vues pour être testable.
8. **Build** : depuis la racine, `cargo check -p <crate>` / `cargo test -p <crate>` / `cargo clippy -p <crate>`.
   Toolchain nightly épinglée (`rust-toolchain.toml`). Le dossier `target/` est partagé : une attente de
   verrou (« Blocking waiting for file lock ») est normale, ne rien tuer.
9. **Commentaires en français**, sobres, comme dans l'original. Pas de `unwrap()` sur des données
   externes. Pas de dépendance JS, pas de webview.
10. **Vérifier visuellement** : lancer l'exemple et faire une capture (PowerShell + System.Drawing,
    `CopyFromScreen` sur le rectangle de la fenêtre) pour comparer à la description de DESIGN.md.
11. **Jamais d'entrée simulée** (SendKeys, SendInput, keybd_event, clics simulés) : les touches partent
    dans la fenêtre qui a le focus — celle de l'utilisateur. Capture passive uniquement ; piloter l'état
    de l'exemple par des options en ligne de commande.
