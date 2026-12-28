# inser-agents-ui — API publique

Vues partagées du mode Agents, sur le modèle `inser-agents` (lire `crates/inser-agents/MODEL.md`).
Port de `features/agents/{ProviderIcon,status,Toaster,ResizeHandle}.tsx`, `settings/ui.tsx`,
`thread/*.tsx` et `review/*.tsx`. Le fil reprend l'apparence de T3 Code (MIT) comme l'original.

Démarrage : `inser_agents::init(cx)` puis `inser_agents_ui::init(cx)` (raccourcis du fil).
Toutes les vues lisent les stores globaux d'`inser-agents` et s'y abonnent elles-mêmes.

> Ordre : `gpui_kit::init`, puis `inser_agents::init`, puis `inser_agents_ui::init` (les raccourcis du
> compositeur et de la recherche, `AgentsComposer > Input` / `AgentsFindBar > Input`, passent alors devant).
> Exemple : `examples/thread.rs`.

## Aperçu local (US23)

[PreviewPane](src/review/preview.rs) affiche la page du moteur local dans une surface GPUI. Il associe onglet et session, traduit les gestes avec les dimensions de l’image et réserve les raccourcis du fil pendant la saisie. Voir [l’activation, les sélecteurs et les limites](../../docs/onglet-apercu.md).

## `theme` — tokens du fil (`.agent-thread` de thread.css)

- `ThreadTheme::get(cx) -> ThreadTheme` (Copy) : `background` (= token `thread`), `foreground`, `card`,
  `popover`, `primary`/`primary_fg` (l'accent d'inser s'il n'est pas Ambre), `secondary`, `muted`,
  `muted_fg`, `accent` (voile de survol 4 %), `message`, `message_fg`, `message_action(_fg)`,
  `error`, `error_fg`, `tool_error_icon`, `destructive`, `border`, `input`, `ring`, `info_fg`,
  `warning`, `warning_fg`, `warning_surface`, `code_background`, `composer_glass/highlight/outline`,
  `shadow(_soft)`, `veil`, `light`, `scale` ; `rem(n) -> Pixels` (16 px × taille du texte),
  `text(px) -> Pixels`, `markdown_fg()`.
- `ThreadTheme::resolve(ResolvedTheme, Accent, &Tokens, scale)`, `oklch(l, c, h)`, `hex(u32)`,
  `alpha(color, a)`, `CONTENT_MAX_REM` (46).

## `syntax` — coloration tree-sitter (thème courant)

- `language_of(tag) -> Option<&'static str>` (étiquette de bloc ` ```ts ` ou extension).
- `highlight(lang, code, cx) -> Highlights` (`Rc<Vec<(Range<usize>, HighlightStyle)>>`, mis en cache),
  `highlight_tag(tag, code, cx)`.

## `widgets`

`overflow_text(id, label)` complète une ligne `.truncate()`. L’infobulle contient le libellé complet uniquement si le texte rendu est tronqué. Conserver le nom accessible sur le parent.

### `provider_icon` (`ProviderIcon.tsx`)
- `provider_icon(engine: &str, size: f32, color: Rgba, cx: &App) -> AnyElement` — logo couleur (img),
  monochrome dans `color` (masque), `openai-compatible` : glyphe Plug, inconnu : pastille `agent_color`.
- `has_logo(engine)`, `prepared_svg(svg)`. Logos embarqués : `assets/llm/*.svg` (lobe-icons, MIT).

### `status` (`status.tsx`)
- `status(DisplayState, cx) -> StatusMeta { label, color }`, `status_label`, `status_color(state, &Tokens)`.
- `column_label(Column)`, `agent_color(engine, cx)`, `agent_color_of(engine, &Tokens)`,
  `mode_label(PermissionMode)`, `MODES`.
- `status_icon(DisplayState, cx) -> AnyElement` (14 px ; « En cours » tourne en 1,6 s).
- `tick_every(Duration, &mut Context<V>) -> Task<()>` (`useNow` : garder la tâche), `NOW_EVERY` (30 s).

### `toaster` (`Toaster.tsx`)
- `Toaster` (vue) : `cx.new(|cx| Toaster::new(window, cx))`, à poser dans un conteneur `relative`
  (absolu en bas à droite). Survol/focus mettent en pause, Échap ferme la plus récente.
- `tone_icon(Tone, cx) -> (Lucide, Rgba)`.

### `menu` (`thread/Menu.tsx`, style « th-menu »)
- `MenuState { open, active, focus }` : `new(cx)`, `open(active, window, cx)`, `close(refocus, window, cx)`, `toggle`.
- `MenuPopup::new(id, label)` ou `MenuPopup::localized(id, english, french)` + `.side(MenuSide::{Top,Bottom})`, `.align(MenuAlign::{Start,End})`,
  `.width(px)`, `.max_height(px)`, `.track_focus(&state.focus)`, `.on_key(|MenuKey, window, cx|)`,
  `.on_close(|window, cx|)`, `.child(..)` — s'ancre au conteneur qui enveloppe le déclencheur.
- `MenuItem::new(id)` + `.active(bool)`, `.checked(bool)`, `.disabled(bool)`, `.title(..)`, `.on_select(..)`, `.child(..)`,
  `.name(..)` (nom accessible : ses enfants ne sont pas lus par l'arbre d'accessibilité).
- `menu_surface(&ThreadTheme) -> Div` (le cadre seul), `menu_key(key) -> Option<MenuKey>`,
  `step_index(enabled, current, step)`, `initial_index(enabled, checked)`.

### `modal_focus`
- `ModalFocus::new(window, cx)` à l'ouverture d'une fenêtre ; `card()` sur sa carte, `main()` sur l'action
  de l'étape, `close()` sur « Fermer » ou « Annuler » (jamais sur un contrôle désactivé). `show(étape, window,
  cx)` à chaque rendu : une étape nouvelle mène à `main`, sinon à `close`. `closed(window, cx)` rend le clavier.
  Une action sans retour ou publique n'est jamais `main`.
- `recover(window, cx) -> bool`, depuis `on_focus_lost` : le clavier d'un contrôle disparu reste dans la
  superposition montrée. Déjà branché dans la fenêtre principale et les fenêtres détachées.

### `copy` (`thread/useCopy.ts`)
- `CopyState` (entité) : `copied()`, `copy(text, cx)` (« copié » 1,2 s). `use_copy(id, window, cx)`
  (état gardé par la fenêtre, pour un `RenderOnce`), `copy_state(cx)`, `COPY_TIMEOUT`.

### `resize_handle` (`ResizeHandle.tsx`)
- `ResizeHandle::new(id, label, Side::{Left,Right}, value, min, max, initial, on_change(f32, window, cx))`
  + `.on_resizing(|bool, window, cx|)`, `.track_focus(&FocusHandle)`, `.on_reset(|window, cx|)` (double-clic
  et Entrée), `.collapsible(|window, cx|)` (glisser sous `min × COLLAPSE_RATIO` replie). Glisser,
  double-clic, ←/→ (Maj ×4), Origine/Fin, Entrée. Pur : `key_width(..)`, `drag_raw(..)`, `drag_width(..)`,
  `collapses(..)`, `STEP`, `COLLAPSE_RATIO`, `HANDLE_WIDTH`.

### `chat_markdown` (`thread/ChatMarkdown.tsx`)
- `ChatMarkdown::new(id, text)` + `.variant(Variant::{Assistant,User,Reasoning})`, `.streaming(bool)`,
  `.task(Option<id>)` (liens de fichiers ouverts dans la colonne de la session). Sélectionnable ;
  blocs de code avec en-tête, retour à la ligne, copie et coloration. Les liens http(s) et mailto
  sont copiés. Le texte en flux est lisible dès réception. Les images ne sont jamais chargées.
  La puce qui les remplace indique la description complète au survol. Le HTML brut reste du texte.
- Pur : `copyable_url(href)`, `link_action(href, task) -> LinkAction::{Copy, Open, Inert}`, `link_title`,
  `markdown_style(&ThreadTheme, Variant) -> TextViewStyle`.

### `settings_ui` (`settings/ui.tsx`)
- Constantes et mesures : `PAGE_TITLE_ID`, `density(cx)`, `text(px, cx)`.
- Mise en page : `page_head(title, help, aside, cx) -> Div`, `section(id, title, aside, first, content, cx)`,
  `group(rows, cx) -> Div`, `row() -> Div` (48 px), `form_field(label, hint, warn, control, cx)`.
- Petits éléments : `tag(label, cx)`, `dot(StatusDot, cx)`, `status_line(id, &EngineStatus, extra, cx)`,
  `engine_tile(engine, large, cx)`, `progress(id, cx)`.
- Boutons : `Button::new(id)` + `.tone(Tone::{Default,Raised,Ghost,Warn,Danger})`, `.icon(Lucide)`,
  `.label(..)`, `.title(..)`, `.name(..)` (nom accessible d'un bouton fait d'enfants ; par défaut le libellé,
  sinon l'info-bulle), `.disabled(..)`, `.track_focus(..)`, `.on_click(..)` ;
  `row_icon_button(id, icon, label, disabled, on_click, cx)` (24 px) ; `add_row(id, label, disabled, on_click, cx)`.
- Champs : `field(&Entity<InputState>, window, cx) -> Div` (FIELD), `input_value(&input, cx)`,
  `on_escape(cancel) -> key handler`, `toggle(id, checked, disabled, title, on_change, cx)` (interrupteur
  `switch_on`/`on_switch`), `toggle_named(id, name, checked, disabled, title, on_change, cx)` (le même, avec
  son nom accessible), `FieldSelect::new(id, Vec<SelectOption>, selected, on_change)` + `.placeholder`,
  `.name` (nom accessible), `.disabled`, `.width` ; `SelectOption::new(value, label)`.
- États : `pending(text, cx)`, `failed(id, what, error, retry, cx)`, `action_error(id, error, on_dismiss, cx) -> Option`,
  `inline_error(..) -> Option`, `refused_file(reason, file, cx)`, `FlagNote::new(flag, what)` (lit/charge les
  drapeaux du store ; « Drapeaux » ouvre la page), `flag_note_text(..)` (pur),
  `confirm(id, message, action, busy, cancel_focus, on_cancel, on_confirm, cx)`.

## `thread`

### Vues principales
- `ThreadView` (`Thread.tsx`) : `cx.new(|cx| ThreadView::new(task_id, window, cx))`, `task_id()`, `timeline()`,
  `composer()`, `open_find(window, cx)` (aussi ouvert par `ThreadNav::request_find`). Le fil (lit `AgentsStore` :
  tâche, journal, cartes, demandes relayées des travailleurs) occupe l’espace restant au-dessus de
  la confiance du projet (`TrustDock`), de la file repliable (`QueueTray`) et du compositeur.
  Ces contrôles ont leur propre zone. La liste ne défile jamais sous le champ. Implémente `Focusable`.
- `Timeline` (`Timeline.tsx`) : `Timeline::new(task_id, window, cx)`, `set_inset(px, cx)`, `toggle(id, cx)`,
  `open_all(&[id], cx)`, `reveal_block(key, open, cx)`, `count_matches(query)`, `rows()`, `turning()`. Liste GPUI
  virtualisée collée au bout (`FollowMode::Tail`), « Défiler jusqu'à la fin », sauts Alt+Page (`ThreadNav`).
  Remonter dans une réponse suspend le suivi. L’ajout de texte conserve la position de lecture.
  Les questions bloquantes apparaissent dans le fil de la tâche et dans celui de son coordinateur
  (`Item::Question`). La saisie partagée reste en mémoire jusqu’à la fermeture de la demande.
  Pur : `timeline_items(&TimelineInput) -> Vec<Item>`, `splice_range`, `user_items`, `jump_position`, `lane(th, el)`.
- `Composer` (`Composer.tsx`) : `Composer::new(task_id, window, cx)`, `set_asking(bool, cx)`, `focus(window, cx)`,
  `task_id()`, `Focusable`. `composer::init`, `KEY_CONTEXT`, `STOP_PENDING_MAX`.

### Pièces réutilisables (QuickStart, réglages)
- `composer` : `ModeChip::new(id, Option<PermissionMode>, names, allowed, model, on_change(mode, window, cx))`,
  `GoalChip::new(on_off)`, `subchip(id, &ThreadTheme)`, `run_command(CommandId, cx) -> CommandEffect`
  (`None`, `SetMode`, `ToggleFast`, `ArmGoal`, `OpenModel`) ; purs : `mode_info`, `mode_name`, `placeholder`, `can_send`.
- `model_picker` (`ModelPicker.tsx`) : `engine_locked()`, `CatalogInstance::{Default, Instance(String), Off}`,
  `ModelChoiceState { models, info, model, effort }`, `model_choice(engine, &ModelChoice, &CatalogInstance, cx)`
  (`useModelChoice`, charge le catalogue), `resolve_model_choice`, `summary`, `masked_text` ;
  `ModelPicker::new(id, engines, engine, &ModelChoiceState, on_change(ModelChoice, window, cx))` + `.on_engine(..)`,
  `.fast(on, on_toggle(bool, window, cx))` (interrupteur du mode rapide en tête de l'effort),
  `.block(bool)`, `.side(..)`, `.align(..)`, `.empty(..)`, `.menu(Entity<MenuState>)` (menu des modèles ;
  l'agent a sa propre puce et son propre menu, libellé seul sans `.on_engine`).
- `model_picker::relay_preview` (US04, aperçu du relais) : `RelayPreviewView` (entité :
  `new(task_id, on_close(window, cx), window, cx)`, `shown() -> Option<&RelayPreview>`, `is_stale()`). Lit
  `AgentsStore::relay_preview` à l'ouverture et garde cet écran ; tout changement de l'empreinte l'invalide
  (bandeau `relay-preview-stale`, confirmation désactivée) jusqu'à « Relire l’aperçu ». Actions : annuler (rien ne part),
  confirmer (portée quota seulement, `confirm_relay_preview` sur l'empreinte lue), nouveau fil (résumé
  éditable, borné, `start_relay_thread`). `on_close` est appelé à l'annulation et après un départ accepté.
  Purs : `preview_lines(&RelayPreview) -> PreviewLines` (textes FR/EN), `summary_count(octets, max)`.
  Identifiants : `relay-preview` (titre), `relay-preview-{limit,from,to,folder,mode,prepared,queue-N,omission-N,
  blocked,stale,notice,gone}`, boutons `relay-preview-{reread,cancel,new-thread,confirm}`, page résumé
  `relay-summary-{dest,scope,field,count,omission-N,back,start}`. Raccord : le `Composer` en détient au plus un ;
  il l'ouvre depuis « Continuer sur … » (`quota-offer-accept`, l'aperçu remplace l'offre) ou depuis « Preview /
  Aperçu » (`composer-relay-preview`, à côté de la puce moteur, si l'aperçu est `RelayKind::Manual` avec une file
  non vide) ; un second geste pendant qu'il est ouvert ne fait rien.
- `mentions` (`Mentions.tsx`) : `Mentions` (`track`, `found`, `is_open`, `highlighted`, `on_key -> MentionKey`,
  `choose -> Option<Chosen { text, caret, command, reference: Option<ReferenceStart::{Thread(task), Pull(PullKey)}> }>`),
  `MentionOption::{Mention, Command, Quote(QuoteItem), Pull(PullKey)}`, `Found`, `found_at`, `options_for(..)`,
  `options_with_references(found, sessions, quotable, project, current, state, bash)` (les options d'avant d'abord,
  puis « Citer · titre » départagé par projet, `@#` avec les archives, `@<URL de PR>`),
  `mention_sessions(&AgentsStore)`, `project_key`, `command_icon`, `MentionList::new(id, options, highlighted, on_choose)`.
- `references` (US08, citer une réponse, un fil ou une PR) : `QuoteDesk` (entité globale : `begin_quote`, `begin_pull`,
  `begin_replace`, `choose_message`, `set_range`, `set_consent`, `read_pull`, `build`, `confirm`, `refresh_checks`,
  `check_of`), `ReferencePanel::new(target, field)`, `quote_message(target, source, seq, range, cx)`,
  `quote_row(target, source, row_id, range, cx)` (bouton Citer d'une rangée), `quote_sessions`, `read_message`,
  `set_pull_source(cx, Rc<dyn PullSource>)` (lecteur de PR de l'hôte ; sans lui, lien seul « non lu »),
  `outgoing_checked(task, text, cx)` (relit chaque référence avant l'envoi). Lecteur de PR asynchrone (I32-A04) :
  `PullSource { read_now(&PullKey) -> Option<Access<PullSnapshot>> (défaut None, doublures sans attente),
  read(&PullKey, &mut App) -> Task<Access<PullSnapshot>> }` (hors du fil d'interface ; abandonner la tâche annule la
  lecture). `install_pull_source(cx) -> Result<(), String>` installe le lecteur réel (`gh api` en lecture seule par
  `inser_core::session_panel::pr_quote::read`, 10 s, sortie bornée, sans shell) ; refusé sous harness simulé
  (`INSER_HARNESS=mock` ou client simulé) et sans `CoreHandle`. `pull_access(key, Result<PullFactsRead, PullReadError>)`
  (lecture → `Access`, motif traduit ; projet local non déduit, donc accord de transfert demandé dans un projet).
  Panneau : `Picking { reading, read_at, .. }`, `reference-reading` (rôle `Status`) pendant la lecture, « Ajouter »
  masqué ; refus lisible (`reference-refusal`) puis ajout possible du lien seul. Cartes : détails d'une PR lue
  « titre, owner/repo#n, état, base …, tête … » ; `reference-checking-{id}` (rôle `Status`) pendant une
  revérification. `QuoteDesk::{pull_checking, forget_pulls, pull_fresh}`, `PULL_FRESH` (60 s : une lecture terminée
  vaut pour l'envoi du brouillon) ; sans lecture fraîche, l'envoi est refusé (« en cours de vérification ») et la
  lecture lancée. Annulation : choix annulé ou remplacé, référence retirée, brouillon parti. `Prefetched::{read_with,
  pending}`. Un lien seul ne lit rien, ni à l'ajout ni à l'envoi. « Ouvrir la source »
  (`reference-open-{id}`) : une PR s'ouvre sur son URL ; un message appelle `AgentsStore::reveal_entry(task, seq)`,
  qui ouvre la session et émet `AgentsEvent::RevealEntry { task, seq }`. Le `Timeline` de cette session, et lui seul,
  prend la demande une seule fois par `AgentsStore::take_reveal` (après le chargement du transcript s'il manque),
  ouvre le repli qui le cache, défile jusqu'à la ligne `seq:k`, la met en évidence `REVEAL_HIGHLIGHT` (2,5 s,
  `thread-revealed-{ligne}`) et l'annonce (`thread-reveal-status`, rôle `Status`, « Quoted message shown » /
  « Message cité affiché »). Une entrée absente (compactée, retirée, autre époque : `EntryReveal::Missing`) ou citée sous
  un autre profil ouvre la session sans défiler, avec la notice `quoted_message_missing()` ou
  `quoted_message_other_profile()` (« Message cité introuvable : … »). Rouvrir ne lit ni n'ajoute rien au brouillon.
- `attachments` (`Attachments.tsx`) : `Attachments` (entité : `new(key, cx)`, `set_key`, `files(cx)`, `reading()`,
  `remove`, `add_paths`, `add_files`, `paste(&ClipboardItem, cx)`, `Attachments::pick(&entity, cx)` : sélecteur du
  système), `pasted(item)`, `AttachMenu::new(id, on_pick).disabled(..)` + `.on_capture(on_capture)` (US25 : ajoute
  « Capturer une fenêtre… », id `attach-capture-window`, au clavier ↓ puis Entrée), `AttachmentChips::new(files, reading, on_remove)`,
  `SentFiles::new(Vec<ListedFile>)`.
- `images::capture` (US25, capturer une fenêtre) : `set_window_picker(Option<Arc<dyn WindowPicker>>, cx)` (installé par
  l'application : sélecteur du système, ou doublure synthétique en `automation`), `window_capture_available(cx)` ;
  `WindowCapture` (entité : `start(destination, label, UserGesture, cx)`, `set_current(destination, label, tailles, cx)`,
  `confirm`, `set_tool(Tool::{Crop, Mask})`, `apply(PixelRect)`, `undo_mask`, `reset_crop`, `use_current_thread`,
  `attach`, `dismiss`, `manual_add`, `stage()`, `flow()`, `is_open()` ; à sa destruction, original effacé et sélection
  libérée) ; événements `WindowCaptureAttached { destination, file, take }` (`take` croissant : un doublon est ignoré)
  et `WindowCaptureManualAdd { destination }`. Raccord : le `Composer` détient la prise (`window_capture()`), l'offre
  au menu « + » si un sélecteur est installé (le « + » est absent en Bash texte seul), ne l'ouvre qu'au clic, lui donne
  le brouillon montré (machine locale, `current_profile`, fil, génération du brouillon : envoyé ou effacé, le suivant
  est un autre) et joint l'image par `Attachments::add_files` au seul brouillon exact ; l'ajout manuel ouvre
  `Attachments::pick` du même fil. Sélecteurs : `attach-capture-window`, `window-capture` (dialogue),
  `window-capture-target`, `-confirm`, `-cancel`, `-preview`, `-tool-crop`, `-tool-mask`, `-undo-mask`, `-reset-crop`,
  `-destination`, `-changed`, `-use-thread`, `-attach`, `-notice`, `-error`, `-close`, `-manual`.
- `queue_tray` (`QueueTray.tsx`) : `QueueTray::new(task_id)`, `queue_status`, `state_label`, `state_help`, `row_text`,
  `RowAction`, `row_actions`, `th_icon_button`, `th_text_button`.
- `goal_confirm` (`GoalConfirm.tsx`) : `GoalConfirm::new(id, objective, on_confirm, on_cancel).limits(continuations, seconds)`,
  `GoalRefusal::new(message, unavailable, on_dismiss)` ; son bouton passe par `open_development_flag(from, flag, cx)`.
- `trust_dock` (`TrustDock.tsx`) : `TrustDock::new(Card)` (seul, aussi pour la page Approbations), `trust_text`, `kind_icon`.
- `context_chip` (`ContextChip.tsx`) : `ContextChip::new(task_id, window, cx)` (entité), `chip_view(..)`.
- `find_bar` (`FindBar.tsx`) : `FindBar::new(window, cx)`, `set_rows(rows, turning, cx)`, `focus_input(window, cx)`,
  `query()`, `count()` ; `FindEvent::{Reveal(Option<FindTarget { query, key, ordinal, open }>), Closed}` ;
  actions `FindNext`, `FindPrevious`, `FindClose`.
- `pending_approval` (`PendingApproval.tsx`) : `PendingApproval::new(card, from, window, cx)` (entité), `set_card`,
  `card()` ; pur : `option_label(option, busy, asked, filled)`.
- `rows_view` (lignes du fil : `UserMessage`, `AssistantMessage`, `Thinking`, `WorkGroup`, `SubAgents`, `MissionRow`,
  `GoalCard`) : `RowEnv { th, task_id, open, toggle, now }`, `row_content(&DisplayRow, &env, window, cx)`,
  `user_message`, `assistant_message`, `working_row`, `thinking_row`, `fold_row`, `work_group`, `work_entry_row`,
  `tool_call_body`, `reasoning_trace`, `agent_row`, `sub_agent_group`, `mission_row`, `goal_card`, `system_divider`,
  `task_error`, `sent_files`, `revealed_row(row_id, content, &th)` et `reveal_status()` (US08, message cité rouvert) ;
  purs : `group_icon`, `status_text`, `tall_message`, `agent_duration`.
- `changes_card` (`ChangesCard.tsx`) : `changes_card_view(task_id, done, turning, asking, &th, cx) -> Option<AnyElement>`.
- `timeline::mission_card` (DEV-INS-8, AC-5.3) : la révision de mission proposée dans le fil du coordinateur,
  entre la proposition de plan et la carte des changements (`Item::Mission(MissionCardView)`). Nœuds
  (dépendances, consigne, critère de fin, chemins, moteur, tentatives max), différences de nœuds et de réglages
  (`node_changes`, `setting_changes`), ce qu'elle invalide ; Approuver / Refuser par
  `Missions::decide(task, DecisionScope::Proposal, action permise, &ShownView montrée)` : une vue périmée
  n'envoie rien (notice, relecture), un refus du harness est montré tel quel. Purs : `mission_view(&Missions,
  &AgentsStore, task) -> Option<MissionCardView>`, `node_line`, `invalidates_text`, `short_revision`.
  `ensure_read(task, cx) -> bool` : lecture de la mission une fois par époque du lien, toutes fenêtres, jamais
  pour un travailleur (appelée par le fil à chaque rafraîchissement). Identifiants : `mission-card` (Group),
  `mission-card-title` (Heading), `mission-card-state`, `mission-card-{node,prompt,done,change,setting}-N`,
  `mission-card-unchanged`, `mission-card-invalidates`, `mission-card-status`, `mission-card-notice`,
  `mission-card-refusal`, `mission-card-action-N` (dans l'ordre des actions permises).
- `parts` (`WorkLog.tsx`, boutons « th-btn ») : `WorkIcon`, `work_icon`, `work_line`, `row_frame`, `work_block(BlockLayout, ..)`,
  `row_timestamp`, `full_date`, `th_button(th, id, BtnKind::{GhostMuted, Secondary, Glass})`, `th_icon_button`,
  `copy_button`, `live_label`, `live_activity_row`, `ROW_GROUP`.

## `review`

Chaque onglet est une vue : `cx.new(|cx| X::new(.., window, cx))`.
- `FilesTab::new(task_id, ..)` (`FilesTab.tsx` + `FilePreview`) ; purs `tree_rows`, `turn_ended`, `preview_text`.
- `NewTab::new(task_id, ..)` (`NewTab.tsx`) ; `tool_icon`, `tool_tab`, `step_hit`, `WalkState` ; US26 :
  `DEVICES_TILE_ID`, `devices_label()` (tuile proposée seulement avec un service d'appareils).
- `AgentsTab::new(task_id, agent: Option<String>, ..)`, `set_agent`, `agent()` ; `agent_row(id, &SubAgent, on_open, cx)`,
  `agent_duration`, `status_tone`, `raw_step`.
- `MissionTab::new(task_id, call: Option<String>, ..)`, `set_call`, `call()` (relecture toutes les 2 s) ; `MISSION_POLL_MS`,
  `SHOWN_FILES`, `acting_label`, `call_option`, `assembly_text`, `chosen_call`.
- `ReviewActionsView::new(task_id, ..)` (`ReviewActions.tsx`, lit `AgentsStore::changes`) : confirmation et compte rendu.
  `offers(cx) -> Option<Offers>` donne les actions du menu « … » avec le motif de leur refus, `ask(Ask, cx)` ouvre la
  confirmation, `turns(task_id, cx)` les checkpoints ; `confirm_label`, `files_heading`, `state_name`, `status_tone`.
- `SideChat::new(task_id, ..)` (`SideChat.tsx`) ; `side_card(&Card, &store, cx)` (version compacte), `work_line`, `can_send`.
- `TaskTerminal::new(task_id, id: u64, ..)`, `id()`, `focus(window, cx)`, `Focusable` (`TaskTerminal.tsx` : émulateur
  d'inser-terminal sur les PTY de `TaskTerminals`) ; `Screens::global(cx)`, `visible_text(&screens, id, cx)`,
  `grid_size(..)`, `status_of(..) -> Status`.
- `CodeLines` (vue, `CodeLines.tsx`) : `CodeLines::new(Vec<CodeLine>, label, window, cx)`, `set_rows(rows, label, cx)`,
  `set_target(Option<Target{index, tick}>, cx)`, `len()` : aperçu d'un fichier et carte d'approbation.
  La fonction `diff_rows(&FileChange, cx)` prépare les lignes (le `Diff` de
  ContextPanel : repères, filets de hunk, teintes `diff-*`), `file_rows(text, path, cx)`, `diff_tokens(&FileChange, cx)`
  (`diffTokens`), `token_lines(code, path, cx)`, `split_lines`, `path_language(path)` ; types
  `CodeLine { row: CodeRow<Run>, tone: Option<RowTone> }`, `Run`.

## Actions de projet (US20)

`review::task_terminal::project_actions_panel` : `ProjectActionsPanel::new(task_id, cx)` (store global, ouvre la session),
`with_actions(task_id, store, cx)`, `actions()`, `has_content(cx)` ; purs `rows`, `display_command`, `format_duration`,
`RowAction`. Monté par `TaskTerminal` en tête de l'onglet Terminal (`task-terminal-project-actions`, 320 px au plus,
défilant) seulement si la copie est lue et a une définition ; sinon rien au-dessus du terminal. Gestes nommés
« geste · libellé », atteints par Tab hors du terminal (le terminal garde Tab pour le shell).

- Recette native : `install_recipe(cx, trigger) -> Result<Entity<ProjectActions>, String>` pose la `fixture` (six états
  sur `FIXTURE_TASK`, stockage en mémoire, aucun processus) en store global ; `install_recipe_from_env(cx) -> Result<bool, String>`
  lit `RECIPE_ENV` (`INSER_PROJECT_ACTIONS_RECIPE`) et n'agit qu'avec `RECIPE_VALUE` (`fixture`) sur le harness simulé.
- Application réelle : `inser_agents::review::terminals::project_actions::install_core_host(cx)` hors harness simulé.

## Liste des changements

`review::DiffList::new(task_id, window, cx)` montre tous les fichiers de la portée choisie dans
`DiffCompare`, avec les réglages de `DiffView` (présentation, retour à la ligne, espaces, fichiers de test).
`summaries`, `totals`, `any_open`, `hidden_tests` et `current_path` servent à la barre et à l'arbre ;
`toggle_all`, `show_file` (depuis l'arbre) et `reveal_file` (depuis le fil, revient à la portée Session si
le fichier n'est pas dans la portée courante) agissent dessus. Une ligne se commente depuis son numéro : la
remarque s'écrit dessous et rejoint le brouillon avec le chemin, les lignes, le côté et ce qui est comparé
(`compose::notes::shown`), sans envoi.
Une relecture du diff garde la ligne en haut de la vue, les lignes dépliées qui n'ont pas changé et la saisie en
cours, qui suit ses lignes ; récrites, un avis le dit avant l'ajout. Si elles ont quitté le diff, la saisie se ferme et
son texte est offert dans une notification. `DiffCompare::follow` relit la portée affichée sans la vider.

## Image d’une fenêtre dans le brouillon

`thread::images::capture::set_window_picker` installe le sélecteur au
démarrage. Le compositeur propose la prise si le fil accepte les fichiers.
Le dialogue permet de choisir une fenêtre, de confirmer la prise et de
recadrer ou masquer des zones avant l’ajout. Seule l’image finale est
transmise au brouillon par `WindowCaptureAttached`. La génération commune
`DraftsStore::draft_generation` détecte aussi un effacement depuis une autre
fenêtre. Une nouvelle destination réclame confirmation. Échap abandonne
la prise et rend le focus au champ. L’ajout manuel reste une action séparée.

## Appareils virtuels (US26)

`device_review::set_device_bench(Option<Arc<DeviceBench>>, cx)` installe le service
au démarrage de l’application. Il active aussi l’onglet **Appareils**
(`ReviewTab::Devices`, via `review::tabs::set_devices_offered`). `device_bench(cx)`
et `device_bench_available(cx)` le relisent. Sans service, ni la tuile ni l’onglet
ne sont proposés.

`DeviceReview` est une entité qui présente une seule étape à la fois : chercher,
choisir une cible, la réserver, la démarrer, choisir une application déjà présente,
confirmer l’ouverture, capturer, joindre ou écarter, retirer, libérer.
`DeviceReview::new(cx)` puis `set_session(Destination, Holder, titre, cx)` gèrent
plusieurs sessions, chacune avec son parcours. `DeviceReview::for_session(task, cx)`
suit lui-même le brouillon de sa session (machine locale, `current_profile`,
génération du brouillon), son titre et la connexion du harness, et appelle
`connection_lost` quand elle se perd. Toute action attend alors **Relire la
réservation**. Accès : `flow()`, `destination()`, `show_notice(texte, cx)`.

Le panneau émet `DeviceReviewEvent::{Attached, Removed}`, purement informatifs :
la vue a déjà modifié le seul brouillon visé. Il émet aussi
`CaptureWindow(Destination)` et `AddManually(Destination)`. L’hôte les route vers
`start_window_capture(destination, titre, cx)`, qui ouvre la prise US25 du
compositeur ouvert de ce fil, et vers `add_manually(destination, cx)`, qui ouvre
`Attachments::pick` de ce brouillon. Les deux refusent avec un motif à montrer si
le fil, le profil ou la génération ont changé, ou en Bash texte seul. Le
compositeur se rend joignable par `register_composer(&Entity<Composer>, cx)`. Un
compositeur fermé, ou passé à un autre fil, n’est plus visé.

Dans la colonne de revue, l’onglet **Appareils** est unique par session et
refermable. Sa vue est gardée tant que la session existe : fermer l’onglet ne
libère rien. Dans « Nouvel onglet », la tuile `review::new_tab::DEVICES_TILE_ID`
(`home-tool-Devices`, libellé `devices_label()`) est grisée sans session. Les
sélecteurs du panneau sont décrits dans [le parcours](../../docs/appareils-virtuels.md).
