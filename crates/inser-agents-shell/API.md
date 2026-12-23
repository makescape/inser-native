# inser-agents-shell — API publique

Vues racines du mode Agents : port de `features/agents/*.tsx` (racine du dossier) et de la barre de
titre du mode Agents (`AgentsTitleBar` de `shell/TitleBar.tsx`). Sur le modèle `inser-agents`
(`crates/inser-agents/MODEL.md`) et les vues partagées `inser-agents-ui` (`crates/inser-agents-ui/API.md`).

## Démarrage

```rust
inser_agents::init(cx);        // stores, sans connexion
inser_agents_ui::init(cx);     // raccourcis du fil
inser_agents_shell::init(cx);  // raccourcis du mode Agents + commandes de la palette
```

`inser_agents_shell::init` lie, dans le contexte de touches `AgentsView` (donc en mode Agents
seulement, aussi depuis le compositeur) :

| Touche | Action | Effet (comme `commands/builtin.ts`) |
|---|---|---|
| Ctrl+K ou Ctrl+Maj+K | `OpenAgentsPalette` | palette des agents (`agents.palette`), prioritaire sur l’accord global « Ctrl+K W » de l’éditeur |
| Ctrl+. | `SwitchSession` | ouvre le sélecteur, puis passe à la session suivante. Également ⌘ + point-virgule sur Mac, Ctrl+Alt + point-virgule ailleurs |
| Ctrl+N | `NewSessionHere` | nouvelle session dans le projet actif, hors du terminal |
| Ctrl+P | `QuickOpen` | fichiers de la session connectée si le harness fournit la liste et la lecture, sinon dossiers de l’éditeur |
| Ctrl+F | `FindInThread` | barre de recherche du fil du volet actif (`ThreadNav::request_find`, `agents.find`) |
| Ctrl+Maj+J | `OpenNextDecision` | rejoint la prochaine demande dans la fenêtre qui contient le fil, sans y répondre |
| Ctrl+Maj+B | `ToggleSessionPanel` | affiche ou masque la fiche du fil actif, hors du terminal |
| Ctrl+Alt+B | `ToggleContextPanel` | affiche ou masque la colonne de revue dans la fenêtre active |
| Ctrl+Maj+N | `DetachSession` | déplace la session active dans une nouvelle fenêtre, y compris depuis une fenêtre secondaire à plusieurs onglets |
| Ctrl+1 … Ctrl+9 | `SelectContextTab { n }` | n-ième onglet de la colonne de droite, colonne ouverte au besoin |

`AgentsView` gère aussi `inser_ui::actions::OpenSettings` (Ctrl+,) : en mode Agents, ce sont les
réglages des agents qui s'ouvrent (l'action ne remonte pas jusqu'à la coquille).

### Navigation dans la palette

L’accueil affiche les trois premières sessions à reprendre, puis les actions. Une recherche
trie les groupes par leur meilleure correspondance, avec cinq sessions au maximum avant
« Toutes les sessions ». Le préfixe `>` se limite aux commandes et aux réglages. Le préfixe
`#` cherche parmi les sessions, archives comprises. Le sélecteur affiche jusqu’à 150 lignes
et indique le nombre de correspondances supplémentaires. À la première pression du raccourci
il reste ouvert. Une répétition permet de valider au relâchement des modificateurs. Une saisie ou
la désactivation de la fenêtre annule cette validation. Les changements d’état du moteur
actualisent la liste en conservant la sélection. La disparition de la session choisie annule
aussi la validation au relâchement.

Quand le champ est vide, ← revient à l’accueil. Retour arrière fonctionne aussi dans les
sous-pages de réglages, d’historique et de fichiers. Échap ferme la palette et rend le focus.
Les vingt fichiers récents sont propres à la session et à la connexion, en mémoire seulement.
La recherche lit le dossier sur la première saisie, avec les limites de `review::home::WALK`.
Un changement de fil ou de connexion invalide les résultats.

La commande « Nouvelle session » conserve l’emplacement du brouillon actif. Depuis un fil,
elle reprend un brouillon du même projet ou choisit un emplacement libre. Une pièce jointe en
cours de lecture réserve l’emplacement. Lorsque les quatre sont occupés par d’autres projets,
le message le signale et aucun brouillon ne change de dossier.

## Branchement dans `inser-app`

### Corps — `AgentsView`

```rust
// slots.rs
view: cx.new(|cx| inser_agents_shell::AgentsView::new(window, cx).with_mode_tabs(mode_tabs.clone())),
```

- `AgentsView::new` appelle `AgentsStore::connect` (idempotent) et charge les brouillons, comme le
  montage de l'`AgentsView` d'origine.
- Le corps prend toute la place qu'on lui donne (`size_full`), et pose les 12 px de marge à gauche,
  à droite et en bas. La coquille masque la barre d’état et lui donne tout l’espace sous la
  barre de titre. Les notifications, la palette et les dialogues se placent dans ce cadre.
  La barre latérale mesure 224 px par défaut et peut atteindre 360 px.
- Pour que Ctrl+K / Ctrl+F / Ctrl+1…9 marchent, le focus doit être dans la vue : la coquille peut
  faire `window.focus(&agents.focus_handle(cx), cx)` en passant en mode Agents (`AgentsView: Focusable`).

### Barre de titre — `AgentsTitleBar`

```rust
let agents_title = inser_agents_shell::AgentsTitleBar::new(window, cx); // une fois, gardé par la coquille
// title_bar.rs, quand mode == Agents :
TitleBar::new()
    .child(agents_title.leading.clone())   // Panneau latéral
    .child(history(shell, cx))             // Précédent et Suivant pour le mode affiché
    .child(agents_title.trailing.clone())  // harness, Disposition, panneau de session, contexte (flex-1, à droite)
```

`leading` et `trailing` sont des `Entity<TitleLeading>` / `Entity<TitleTrailing>` qui s'observent
eux-mêmes (store, panneau de session) ; `trailing` contient son propre `inser_workbench::AppUsage`.

La coquille fournit un unique `FocusHandle` aux onglets Agents et Editor. Ils précèdent la
navigation de la barre latérale, y compris dans les réglages. Quand `nav_shown` est faux,
la barre de titre affiche les deux icônes avec le même focus. Dans les deux présentations,
les flèches changent de mode et Ctrl+Maj+A reste disponible. La coquille consulte
`AgentsStore::history_available` avant de proposer `go_back` et `go_forward`.

### Fiche de session

Dans la fenêtre principale, le bouton `SquareMenu` précède le bouton du panneau de contexte.
Quand la revue est ouverte, `SessionPanes` place cette commande dans l’en-tête du volet actif.
Le bouton, le raccourci et la commande de palette suivent le fil affiché par la fenêtre.
Sans fil connecté visible, le bouton n’est pas rendu et la fenêtre n’a pas de gestionnaire
pour `ToggleSessionPanel`. En largeur réduite la fiche flottante s’ouvre sur demande. La
commande n’a pas d’autre condition : le mode Editor de la fenêtre principale ne masque pas
celle d’une fenêtre détachée. La palette suit une seule règle dans tous ses modes (commandes,
fichiers, ligne) : quand sa liste change (index des fichiers, taille de la fenêtre), la ligne
choisie la reste par identifiant ; si elle disparaît, rien n’est choisi, même à son retour ou
après une liste vide, et Entrée n’exécute rien avant un nouveau choix. Une saisie choisit la
première ligne. La coquille
rend le corps avant la barre de titre (`bar_over_body`) : la colonne est mesurée avant que la
barre ne décide, dans la même image. En Classique, la barre reste avant le corps dans l’ordre
de Tab et dans l’arbre d’accessibilité (elle passe la première à `prepaint` et à `paint`).

`session_panel::layout::Canvas` mesure l’intérieur du volet actif après le partage de l’espace
avec la navigation et la revue. Pendant une transition, la colonne doit tenir à la fois dans
la place actuelle et dans la place prévue. `SessionPanelView::place` calcule le retrait commun
au fil, à la file et au compositeur, appliqué par `ThreadView::set_lane_inset`. L’en-tête
réserve sa propre marge si la carte monte au niveau du titre.

La fiche occupe 17,5 rem. La colonne demande au moins 60,5 rem + 44 px en largeur et
160 px de hauteur utile après les marges et la recherche. En dessous de ces seuils, le retrait du fil
vaut zéro. La fiche flotte sous l’en-tête du volet actif sans déborder sur la revue.
Échap et le clic extérieur la referment sans modifier la préférence de colonne.
Quand le focus passe dans le corps du fil actif et visible (`ThreadView::body_has_focus`),
la fiche flottante se masque sans déplacer le clavier. L’en-tête, la recherche et les menus
de premier plan restent accessibles avec la fiche ouverte. Quand la revue qui détenait le
clavier se ferme, la recherche ou la fiche encore visible le reprend. Les
dialogues de la fiche restent prioritaires. La mesure est invalidée quand le volet
n’est pas montré (tableau des preuves, revue plein cadre d’une fenêtre détachée compacte,
Board, Réglages). Quand la fiche temporaire est masquée, la carte garde les saisies, lectures et
envois en cours, récapitulatifs ; seules ses surfaces restent montrées, et le reste revient
à la réouverture. Son contenu n’est relu que si une opération ou une surface est active ; pour
la fusion, une action en cours ou un récapitulatif montré (`SquashCard::engaged`). Ses relevés
périodiques, ses liens enregistrés et le suivi des contrôles GitHub ne sont plus relus,
minuteurs compris, puis repris une fois au retour de la fiche. Une session en
veille (`Closed`) garde la sienne comme les autres. Le clavier rendu par la fiche ou une surface, ou
rendu à un champ de la fiche masquée (fermeture de la palette), va à la première cible
visible : fiche, compositeur, onglets de la revue (`SessionPanelView::give_focus_back`). Le choix ouvert ou fermé suit la session et ne change jamais avec la largeur.
Chaque fenêtre calcule sa propre présentation.

La fiche expose `session_panel::fix_lines(index, &FixView)` pour la correction privée
d’une PR. Chaque `FixLine` décrit son rôle (`FixRole`), son nom accessible, le texte
visible et son action éventuelle (`FixAction`). Les lignes d’avant le titre (`Heading`)
restent dans la fiche : l’entrée `open` et le suivi. Les suivantes composent une surface
centrée sur la fenêtre, que la fiche monte avec `correction_surface` : choix
(`FixView::choosing` ou aucune demande), puis relecture avec le champ `draft` et les
sources repliées ; `FixAction::Back` et `FixAction::Review` passent de l’une à l’autre
sans rien envoyer. Les deux destinations forment un seul groupe de choix. Une révision
dépassée rend la validation indisponible jusqu’à la relecture et à une nouvelle
préparation. Chaque PR garde sa sélection et son texte quand la surface se ferme ou
passe à une autre PR de la même fiche. `preview` donne l’aperçu nettoyé d’une discussion.
`FixAction::Validate` confie la revalidation à `PrCorrections::confirm` (`inser-agents`).
Le numéro de tentative renvoyé identifie aussi le rappel de la fiche. Le registre
termine la vérification même sans la fiche et écarte les réponses des tentatives
abandonnées. Il met la demande en file une fois ou conserve son refus (`Stage::Refused`).
`PrCorrections::notice` le rend au fil de la session. Avec `FixView::history_only`,
le refus reste visible dans la fiche sans remplacer la sélection en cours.

La fiche monte `pr_stack_surface` et le dialogue de confirmation de squash au-dessus
du fil. La pile garde sa lecture à la fermeture. Une carte appartient à la vue et à la PR,
un journal au profil. `StackLine` distingue le libellé accessible, le texte affiché et les
informations de couche. La touche Échap rend le focus à la fiche.

### Fenêtres de session

`session_windows` associe chaque fil détaché à un onglet de `SessionWindow`. Toutes les
fenêtres observent le même `AgentsStore`. Le registre crée la destination avant de retirer
le fil de sa source. Un clic sur une session déjà détachée sélectionne son onglet.
Le bouton « Ramener à la fenêtre principale » ou le menu de la liste permet de la rattacher.

Chaque fenêtre secondaire crée une fiche avec `SessionPanel::secondary` et
`SessionPanelView::for_window`. La largeur de la revue appartient à la fenêtre et son
ouverture à l’onglet. Sous 710 px de largeur de fenêtre, la revue prend toute la place : le fil
et la fiche sont masqués, sans bouton de fiche ; la carte reste gardée et ses surfaces ouvertes
restent montrées (`SessionPanelView::vacate`).

`drag` suit le pointeur depuis la ligne de la liste, le titre du volet ou l’onglet.
`placement` calcule la même cible pour l’aperçu et le dépôt. Le centre de la zone des fils
ouvre la session dans le volet actif et un bord permet de partager la zone si deux volets
tiennent. Une autre fenêtre secondaire reçoit un onglet. Un dépôt sur le bureau ouvre
une fenêtre. Sous Wayland, les positions des fenêtres sont inconnues du client et le dépôt
direct entre fenêtres est indisponible.

Dans une fenêtre secondaire, Ctrl+Tab et Ctrl+Maj+Tab parcourent les sessions. Ctrl+W ferme
l’onglet de session quand la revue n’intercepte pas la commande. Fermer le dernier onglet
ferme la fenêtre. La tâche, sa file et le brouillon restent disponibles.

### Réglages — emplacement

La page des réglages vient d'une autre crate (`inser-agents-settings`, dont la bibliothèque ne dépend
pas : seul l'exemple l'utilise, en dépendance de développement) : emplacement par fabrique
globale, appelée une fois à la première ouverture des réglages.

```rust
inser_agents_settings::init(cx);
inser_agents_shell::set_settings_factory(cx, |window, cx| inser_agents_shell::view::SettingsViews {
    page: cx.new(|cx| inser_agents_settings::SettingsPanel::new(window, cx)).into(),
    nav: Some(cx.new(|cx| inser_agents_settings::SettingsNav::new(window, cx)).into()),
});
```

`page` remplace le Board ou les volets ; `nav` remplace la navigation de la barre latérale (le pied
reste). Sans fabrique : « Réglages » en attente ; `nav: None` : la navigation habituelle reste.

## Modules

- `view` : `AgentsView`, `SettingsViews`, `SettingsFactory`, `set_settings_factory`,
  `context_width(Option<chosen>, room) -> ContextWidths { width, widest, default }` (le panneau de
  contexte laisse `THREAD_MIN` = 360 px au fil, sans plafond fixe ; défaut : la moitié de la place).
- `title_bar` : `AgentsTitleBar { leading, trailing }`, `TitleLeading`, `TitleTrailing`, `screen_title`.
- `dialogs` : `Dialogs` (entité globale : `Dialogs::global(cx)`, `show`, `close`), `Dialog::{Delete(id),
  DeleteSessions { ids, project }}`, `show_dialog(dialog, cx)`. `AgentsView` pose le dialogue ouvert.
- `sidebar` (`AgentsSidebar`), `session_list` (`SessionList`), `session_menu`, `board` (`Board`),
  `session_panes` (`SessionPanes`), `session_panel` (`SessionPanelView`), `context_panel`
  (`ContextPanel`), `palette` (`AgentsPalette`, `set_demo_query`), `quick_start` (`QuickStart`),
  `harness_diagnostic` (`HarnessDiagnostic`), `add_project_dialog` (`AddProjectDialog`),
  `delete_dialog` (`DeleteDialog`), `delete_sessions_dialog` (`DeleteSessionsDialog`),
  `worktrees_dialog` (`WorktreesDialog`, ouvert par `AgentsStore::open_worktrees`),
  `usage_meters` (`UsageMeters`), `usage_windows` : une vue par composant d'origine,
  `X::new(window, cx)`, montées par `AgentsView` (aucune à créer à part).
- `ui` : `placeholder`, `stub`, `spinning`.

## Exemple

```
INSER_DATA_DIR=<dossier temporaire> INSER_HARNESS=mock cargo run -p inser-agents-shell --example agents -- --view=sessions --panes=2
```

Options : `--view=board|sessions|new|settings`, `--panes=1|2`, `--rows`, `--context` / `--no-context`,
`--session-panel`, `--palette[=TEXTE]`, `--dialog=add-project|delete|delete-sessions`, `--no-nav`,
`--down` (harness arrêté : diagnostic).

## Backlog du Board

Le panneau permet de saisir une tâche locale ou de lire des tickets de GitHub et Linear.
Ajouter et dater une tâche ne démarre aucun tour. L’aperçu indique le projet et le compte
du moteur. Un ticket modifié demande de choisir entre la copie et le dernier contenu lu.
On peut détacher la consigne externe. Rattacher un fil du même projet ne le relance pas.
L’achèvement et la fermeture restent locaux. Le scénario `D36-import-et-taches` vérifie les
trois sources, le doublon, la divergence et le second départ soumis à accord.

## À traiter

Le filtre du Board et les actions de la palette utilisent la même clé par profil, hôte, fil, demande et révision. La ligne de session reste consultable dans les archives. Chaque demande possède sa propre action. Le choix d’une alerte relit la demande et cible sa fenêtre. Une demande périmée renvoie au Board. Aucune activation ne donne un accord.

Un report conserve l’instant et le fuseau choisis. Le compteur inclut les décisions urgentes même reportées. Au réveil et à la réouverture, Inser lit les reports enregistrés et livre chaque rappel au plus une fois. Le marquage précède la remise au système. Une interruption entre ces deux opérations peut donc empêcher l’affichage de l’avis. Le Board reste la référence.

Les avis système sont désactivés à l’origine. Une fois choisis, ils indiquent le type et, sur option, le nom du projet. Les extraits sont exclus. L’identifiant transmis au système est opaque et l’avis ne contient aucune action de réponse. GPUI peut remettre la demande au système sans confirmer son affichage. La recette simulée utilise un enregistreur en mémoire.

## Demandes MCP (US43)

`Board` affiche l’origine d’une session et les demandes du client. `ExternalRequests` exige la relecture du contenu entier pour proposer l’accord et laisse le refus accessible depuis la liste. Voir [la procédure](../../docs/actions-mcp.md).
