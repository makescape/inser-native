//! Le compositeur (`thread/Composer.tsx`).
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié. Rendu de
//! chat/ChatComposer.tsx (formulaire, corps, pied), chat/ComposerSurface.tsx (verre, contour),
//! chat/ComposerPrimaryActions.tsx (Envoyer, Stop), chat/ComposerControl.tsx et
//! chat/ComposerFooterControls.tsx (puce du mode d'autorisation).
//!
//! La même surface que le compositeur de « Nouvelle session » (`quick_start`), réservée au
//! pied du fil, champ de 2 à 9 lignes, puis « + » (pièces jointes, aussi collées ou déposées) à
//! gauche, le moteur, le modèle et Envoyer ou Stop à droite ; sous la surface, le mode
//! d'autorisation, l'objectif, le placement de la tâche et l'usage du contexte.
//! Texte et fichiers sont le brouillon de la session (`compose::drafts`). Entrée envoie (pendant
//! un tour : met en file, `QueueTray`), Maj+Entrée va à la ligne. Échap et le bouton Stop arrêtent le tour (la session
//! reste ouverte). Maj+Échap interrompt la cellule sous Kernel et le tour sous Bash. Objectif (lot A) :
//! `/Objectif`, ou `/goal` seul, allume la pastille « Objectif » ; le message part alors comme
//! `/goal <texte>`, le premier de la session après confirmation (`GoalConfirm`) ;
//! `/goal pause|reprendre|effacer` passent par `harness_goal_control`.

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, BoxShadow, Context, ElementId, Entity, ExternalPaths, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Render, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, actions, div, point, px,
};
use inser_agents::attention::LOCAL_HOST;
use inser_agents::compose::drafts::{DraftsStore, empty_draft};
use inser_agents::compose::excerpts::{DraftScope, ExcerptRefusal};
use inser_agents::compose::mentions::{CommandId, CommandState, session_command};
use inser_agents::compose::notes;
use inser_agents::defaults::{ModeResolution, mode_offered, resolve_mode};
use inser_agents::derive::{is_loose, worktree_of};
use inser_agents::harness::{EngineDescriptor, ListedAccount, PermissionMode, Placement, TaskState};
use inser_agents::model_choice::ModelChoice;
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::{AgentsStore, QuotaOffer, ComposedMessage, TurnChoice, engine_locked_reason, engine_required, switchable_engines};
use inser_agents::thread::goals::{GoalRefusal as Refusal, GoalSend, GoalSendOptions, bash_goal_unavailable, goal_send, missing_text};
use inser_agents::thread::images::capture::Destination;
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_core::backend::window_capture::UserGesture;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, size};

use super::attachments::{AttachMenu, AttachmentChips, Attachments, ExcerptCards, ExcerptEvent, SelectionProposal, bash_files_notice};
use super::composition::Composition;
use super::dictation::{self, dictation_button, dictation_notice};
use super::context_chip::ContextChip;
use super::excerpt_inbox::{ExcerptInbox, current_profile};
use super::goal_confirm::{BashGoalEdit, GoalConfirm, GoalFieldInputs, GoalRefusal};
use super::images::capture::{WindowCapture, WindowCaptureAttached, WindowCaptureManualAdd, window_capture_available};
use super::mentions::{MentionKey, MentionList, MentionOption, Mentions, ReferenceStart, mention_sessions, options_with_references};
use super::mentions::paths::{PathScope, PathSearch};
use super::references::{QuoteDesk, ReferencePanel, quote_sessions, sync_field};
use super::queue_tray::{ComposerChoice, th_text_button};
use super::model_picker::{CatalogInstance, ModelChoiceState, ModelPicker, account_options, model_choice};
use crate::review::files_tab::DraggedPath;
use crate::theme::{CONTENT_MAX_REM, ThreadTheme, ThreadTypography as _, alpha};
use crate::widgets::menu::{MenuAlign, MenuItem, MenuKey, MenuPopup, MenuState, initial_index, step_index};
use crate::widgets::status::{MODES, mode_label};

/// US38 : l'avis d'un texte de prompt MCP inséré, annulable.
mod correction_notice;
mod prompt_insert;
mod saved;
mod session_commands;
use session_commands::FreshState;

actions!(agents_composer, [ComposerEnter, ComposerUp, ComposerDown, ComposerRight, ComposerTab, ComposerEscape, ComposerInterrupt, ComposerDictate]);

/// Contexte clavier du compositeur : ses touches passent avant celles du champ.
pub const KEY_CONTEXT: &str = "AgentsComposer";

/// Installe les raccourcis du compositeur (la liste `@`/`/`, Entrée, Échap, Maj+Échap) et ceux
/// de la recherche dans le fil.
/// Groupe du formulaire, pour éclairer la surface pendant un glisser de fichiers.
const DROP_GROUP: &str = "th-composer-form";

pub fn init(cx: &mut App) {
    let ctx = Some("AgentsComposer > Input");
    let quote_file = inser_ui::keys::binding("ctrl-shift-i", inser_ui::actions::AddToMessage, Some("AgentsFilePreview"), cx);
    let dictate = inser_ui::keys::binding("ctrl-shift-d", ComposerDictate, ctx, cx);
    cx.bind_keys([
        quote_file,
        dictate,
        KeyBinding::new("enter", ComposerEnter, ctx),
        KeyBinding::new("up", ComposerUp, ctx),
        KeyBinding::new("down", ComposerDown, ctx),
        KeyBinding::new("right", ComposerRight, ctx),
        KeyBinding::new("tab", ComposerTab, ctx),
        KeyBinding::new("escape", ComposerEscape, ctx),
        KeyBinding::new("shift-escape", ComposerInterrupt, ctx),
        // Le menu flottant ferme lui-même sur Tab, avant le parcours global de la fenêtre.
        KeyBinding::new("tab", gpui_kit::NoAction, Some("AgentsMenu")),
        KeyBinding::new("shift-tab", gpui_kit::NoAction, Some("AgentsMenu")),
    ]);
    super::find_bar::init(cx);
}

/// Un Stop sans effet se réactive après ce délai (T3 : STOP_PENDING_MAX_MS).
pub const STOP_PENDING_MAX: Duration = Duration::from_secs(10);
/// Au-delà, la relecture des notes avant un envoi se dit.
const NOTES_READ_NOTICE: Duration = Duration::from_millis(400);

/// Description et icône d'un mode d'autorisation (`runtimeModeConfig` de T3).
pub fn mode_info(mode: PermissionMode) -> (&'static str, Lucide) {
    match mode {
        PermissionMode::Plan => (tr("Read only, proposes a plan", "Lecture seule, propose un plan"), Lucide::Eye),
        PermissionMode::Ask => (tr("Asks before acting", "Demande avant d'agir"), Lucide::Lock),
        PermissionMode::Auto => (tr("Edits without asking", "Éditions sans demander"), Lucide::ShieldCheck),
        PermissionMode::Full => (tr("Full access", "Accès complet"), Lucide::ShieldOff),
    }
}

fn mode_detail(mode: PermissionMode, bash: bool, npm_registry: bool) -> &'static str {
    match (bash, mode) {
        (true, PermissionMode::Plan) => tr("Read only, commands offline", "Lecture seule, commandes hors ligne"),
        (true, PermissionMode::Auto) => tr("Write access, HTTPS on request", "Écriture, HTTPS sur demande"),
        (true, PermissionMode::Full) if npm_registry => tr("Write access, HTTPS to npm only", "Écriture, HTTPS vers npm uniquement"),
        (true, PermissionMode::Full) => tr("Writes without asking, network blocked", "Écriture sans demande, réseau bloqué"),
        _ => mode_info(mode).0,
    }
}

/// Sous Bash, changer de mode ne répond jamais à une demande du tour en cours.
fn bash_mode_notice(held: Option<PermissionMode>, next: Option<PermissionMode>, npm_registry: bool) -> Option<String> {
    let (held, next) = (held?, next?);
    if held == next || !MODES.contains(&held) {
        return None;
    }
    let now = mode_label(held);
    let later = mode_label(next);
    let detail = mode_detail(next, true, npm_registry);
    Some(tr_format!(
        "{now} is active. Next message in {later} · {detail}",
        "{now} est actif. Prochain message en {later} · {detail}"
    ))
}

/// Ce que montre le champ vide.
pub fn placeholder(goal: bool, state: TaskState, asking: bool) -> &'static str {
    let turning = matches!(state, TaskState::Starting | TaskState::Running);
    if goal {
        tr("Describe your goal and measurable outcomes…", "Décris ton objectif et des résultats mesurables…")
    } else if matches!(state, TaskState::Closed | TaskState::Failed) {
        tr("Send a message to reopen the session…", "Une consigne rouvre la session…")
    } else if asking {
        tr("Respond to the approval request above", "Réponds à la demande d'approbation ci-dessus")
    } else if turning {
        tr("Agent working… Enter to queue, Esc to stop this turn", "L'agent travaille… Entrée met en file, Échap arrête le tour")
    } else {
        tr("Ask the agent anything…", "Demande n'importe quoi à l'agent…")
    }
}

/// Dans une colonne étroite, l’aide complète reste la description accessible.
pub fn compact_placeholder(goal: bool, state: TaskState, asking: bool) -> &'static str {
    if goal {
        tr("Describe your goal…", "Décris ton objectif…")
    } else if matches!(state, TaskState::Closed | TaskState::Failed) {
        tr("Send to reopen…", "Écris pour rouvrir…")
    } else if asking {
        tr("Reply above…", "Réponds au-dessus…")
    } else if matches!(state, TaskState::Starting | TaskState::Running) {
        tr("Queue a message…", "Mettre en file…")
    } else {
        tr("Ask the agent…", "Écrire à l’agent…")
    }
}

/// Un objectif part avec son texte : jamais vide, des fichiers seuls n'y suffisent pas. Rien ne
/// part pendant la lecture d'un fichier : il manquerait au message.
pub fn can_send(text: &str, goal: bool, files: usize, busy: bool, reading: bool) -> bool {
    (!text.trim().is_empty() || (!goal && files > 0)) && !busy && !reading
}

/// Ce qu'une commande `/` change dans le compositeur, une fois ses effets globaux joués.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandEffect {
    None,
    /// Passe à ce mode d'autorisation.
    SetMode(PermissionMode),
    /// Bascule le mode rapide.
    ToggleFast,
    /// Allume la pastille « Objectif ».
    ArmGoal,
    /// Ouvre le sélecteur de modèle.
    OpenModel,
    /// La sortie du mode plan demande un choix de permissions explicite.
    OpenMode,
    /// `/wt` d'un brouillon, qui connaît seul son projet.
    OpenWorktrees,
}

/// Les commandes `/` (`runCommand`). Sans Ask, quitter la lecture seule ouvre les modes pour
/// que l'utilisateur confirme le niveau d'autorisation du prochain message.
pub fn run_command(id: CommandId, cx: &mut App) -> CommandEffect {
    run_command_from(id, None, cx)
}

fn run_command_from(id: CommandId, from: Option<&str>, cx: &mut App) -> CommandEffect {
    let s = AgentsStore::global(cx).read(cx);
    if s.is_bash() && (id == CommandId::Goal || (id == CommandId::Mcp && !s.bash_mcp)) {
        return CommandEffect::None;
    }
    match id {
        CommandId::Chat => {
            crate::main_command(from, cx, |s, cx| s.new_session(None, cx));
            CommandEffect::None
        }
        CommandId::Mcp => {
            crate::main_command(from, cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Mcp)), cx));
            CommandEffect::None
        }
        CommandId::Plan => CommandEffect::SetMode(PermissionMode::Plan),
        CommandId::Default => CommandEffect::OpenMode,
        CommandId::Model => CommandEffect::OpenModel,
        CommandId::Fast => CommandEffect::ToggleFast,
        CommandId::Goal => CommandEffect::ArmGoal,
        CommandId::Fork | CommandId::Side | CommandId::Btw | CommandId::Clear => CommandEffect::None,
        CommandId::Worktrees => {
            let folder = from.and_then(|id| s.tasks.get(id)).filter(|t| !is_loose(&t.task_id, &t.repo)).map(|t| t.repo.clone());
            let Some(folder) = folder else { return CommandEffect::OpenWorktrees };
            crate::main_command(from, cx, |s, cx| s.open_worktrees(folder, None, cx));
            CommandEffect::None
        }
    }
}

/// Une puce sous la surface (« th-subchip ») : 24 px, rayon 6 px, couleur héritée.
pub fn subchip(id: impl Into<ElementId>, th: &ThreadTheme) -> gpui_kit::Stateful<gpui_kit::Div> {
    let _ = th;
    // Au clic sur la puce le volet parent ne doit pas prendre le clavier au champ avant
    // que le menu puisse mémoriser le focus à restaurer.
    div().id(id)
        .on_mouse_down(gpui_kit::MouseButton::Left, |_, w, _| w.prevent_default())
        .flex().flex_none().h(px(24.0)).items_center().gap(px(5.0)).px(px(6.0)).rounded(px(6.0)).whitespace_nowrap()
}

type OnOff = Rc<dyn Fn(&mut Window, &mut App)>;

pub fn bash_goal_draft_notice() -> &'static str {
    tr(
        "Goals are unavailable with Bash. Return to Kernel or remove the Goal chip to send a regular message.",
        "Les objectifs sont indisponibles avec Bash. Reviens au Kernel ou retire la pastille Objectif pour envoyer un message ordinaire.",
    )
}

/// Pastille « Objectif » sous la surface : un clic la retire.
#[derive(IntoElement)]
pub struct GoalChip {
    on_off: OnOff,
}

impl GoalChip {
    pub fn new(on_off: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self { on_off: Rc::new(on_off) }
    }
}

impl RenderOnce for GoalChip {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let hover = th.accent;
        let tip: SharedString = if AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).is_bash()) {
            bash_goal_draft_notice()
        } else {
            tr("Goal · Your message will be sent as /goal. Click to remove", "Objectif : le message part comme /goal. Un clic retire la pastille")
        }.into();
        let off = self.on_off.clone();
        subchip("goal-chip", &th)
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(tr("Goal", "Objectif"))
            .aria_description(tip.clone())
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
            .on_click(move |_, w, cx| off(w, cx))
            .child(div().text_color(th.primary).child(Icon::new(Lucide::Goal).with_size(th.rem(0.875))))
            .child(tr("Goal", "Objectif"))
            .child(Icon::new(Lucide::X).with_size(th.rem(0.75)))
    }
}

type OnMode = Rc<dyn Fn(PermissionMode, &mut Window, &mut App)>;

/// La commande « Mode normal » affiche le même menu que la puce.
pub fn open_mode_menu(menu: &Entity<MenuState>, window: &mut Window, cx: &mut App) {
    menu.update(cx, |m, cx| m.open_popup(None, window, cx));
}

/// Puce du mode d'autorisation et son menu vers le haut (T3 : ComposerFooterModeControls).
#[derive(IntoElement)]
pub struct ModeChip {
    id: ElementId,
    mode: Option<PermissionMode>,
    /// Modes proposés par le modèle ; `None` : inconnus, tous permis.
    allowed: Option<Vec<PermissionMode>>,
    model: Option<String>,
    /// Le mode que tient le harness, quand le choisi (`mode`) n'est pas encore parti.
    held: Option<PermissionMode>,
    /// Dans la rangée du « Composer Panel » : 30 px, 13 / 18 px medium gris, sans chevron.
    panel: bool,
    menu: Option<Entity<MenuState>>,
    on_change: OnMode,
}

impl ModeChip {
    pub fn new(
        id: impl Into<ElementId>,
        mode: Option<PermissionMode>,
        allowed: Option<Vec<PermissionMode>>,
        model: Option<String>,
        on_change: impl Fn(PermissionMode, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self { id: id.into(), mode, allowed, model, held: None, panel: false, menu: None, on_change: Rc::new(on_change) }
    }

    pub fn menu(mut self, menu: Entity<MenuState>) -> Self {
        self.menu = Some(menu);
        self
    }

    /// Le mode que tient la session : s'il diffère du choisi, la puce dit que le choisi part avec
    /// le message suivant (un redémarrage d'inser ne garde que le mode tenu).
    pub fn held(mut self, held: Option<PermissionMode>) -> Self {
        self.held = held;
        self
    }

    /// La puce dans la rangée des commandes du « Composer Panel ».
    pub fn panel(mut self, panel: bool) -> Self {
        self.panel = panel;
        self
    }
}

/// L'aide de la puce de mode : le mode affiché, et s'il n'est pas encore celui de la session.
fn mode_tip_for(mode: Option<PermissionMode>, held: Option<PermissionMode>, bash: bool, npm_registry: bool) -> String {
    match (mode, held) {
        (None, _) if bash => tr(
            "Choose permissions for the next message. This Bash session did not save its mode.",
            "Choisis les autorisations du prochain message. Cette session Bash n’a pas gardé son mode.",
        ).into(),
        (None, _) => tr(
            "Permissions: unknown session mode. Your selection will apply to the next message.",
            "Autorisations : mode de la session inconnu ; un mode choisi part avec le message suivant",
        ).into(),
        (Some(m), Some(h)) if h != m => tr_format!(
            "Permissions: {} on the next message (session still in {}). {}",
            "Autorisations : {}, au prochain message (la session est encore en {}). {}",
            mode_label(m),
            mode_label(h),
            mode_detail(m, bash, npm_registry)
        ),
        (Some(m), _) => tr_format!("Permissions: {}. {}", "Autorisations : {}. {}", mode_label(m), mode_detail(m, bash, npm_registry)),
    }
}

impl RenderOnce for ModeChip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let menu = self.menu.clone().unwrap_or_else(|| {
            window.use_keyed_state(ElementId::Name(format!("{:?}-menu", self.id).into()), cx, |_, cx| MenuState::new(cx))
        });
        let (open, active, focus) = (menu.read(cx).open, menu.read(cx).active, menu.read(cx).focus.clone());
        let store = AgentsStore::try_global(cx);
        let npm_registry = store.as_ref().is_some_and(|store| store.read(cx).bash_npm_registry);
        let bash = store.as_ref().is_some_and(|store| store.read(cx).is_bash());
        // Un mode retenu par une règle se rejoint aux flèches, pour lire pourquoi, sans se choisir.
        let locks: Vec<Option<(String, String)>> = MODES
            .iter()
            .map(|m| store.as_ref().and_then(|store| store.read(cx).mode_lock(*m).zip(store.read(cx).mode_managed(*m))))
            .collect();
        let offered: Vec<bool> = MODES.iter().zip(&locks).map(|(m, lock)| lock.is_none() && mode_offered(*m, self.allowed.as_deref())).collect();
        let enabled: Vec<bool> = offered.iter().zip(&locks).map(|(offered, lock)| *offered || lock.is_some()).collect();
        let checked = self.mode.and_then(|m| MODES.iter().position(|x| *x == m));
        let (icon, chip_label) = match self.mode {
            Some(m) => (mode_info(m).1, mode_label(m).to_string()),
            None if bash => (Lucide::Lock, tr("Choose mode", "Choisir un mode").to_string()),
            // Rare : le journal de la session est illisible (sinon son mode y est lu).
            None => (Lucide::Lock, tr("Unknown mode", "Mode inconnu").to_string()),
        };
        let pending = matches!((self.mode, self.held), (Some(m), Some(h)) if m != h);
        let hover = if self.panel { th.panel_row } else { th.accent };
        let toggle = menu.clone();
        let toggle_enabled = enabled.clone();
        let button = window.use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle().tab_stop(true));
        div()
            .relative()
            .flex()
            .flex_none()
            .child(
                subchip(self.id.clone(), &th)
                    .test_support()
                    .track_focus(button.read(cx))
                    .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(th.ring)]))
                    .role(gpui_kit::Role::Button)
                    .aria_label(chip_label.clone())
                    .aria_description(mode_tip_for(self.mode, self.held, bash, npm_registry))
                    .aria_expanded(open)
                    .cursor_pointer()
                    .when(open, |d| d.bg(hover))
                    .hover(move |s| s.bg(hover))
                    .when(self.panel, |d| {
                        d.h(th.rem(1.875))
                            .gap(px(4.0))
                            .pl(px(8.0))
                            .pr(px(10.0))
                            .rounded_full()
                            .th_role(typography::BUTTON_PRIMARY, &th)
                            .text_color(th.panel_muted)
                    })
                    .on_click(move |_, w, cx| {
                        let start = initial_index(&toggle_enabled, checked);
                        toggle.update(cx, |m, cx| m.toggle_popup(start, w, cx))
                    })
                    .child(Icon::new(icon).with_size(if self.panel { th.rem(1.0) } else { th.rem(0.875) }))
                    .child(chip_label)
                    // Le menu précise quand le nouveau mode prendra effet.
                    .when(pending, |d| d.child(div().size(px(6.0)).flex_none().rounded_full().bg(th.primary)))
                    .when(!self.panel, |d| d.child(Icon::new(Lucide::ChevronDown).with_size(th.rem(0.75)))),
            )
            .when(open, |d| {
                let (key_menu, close_menu) = (menu.clone(), menu.clone());
                let (key_change, key_enabled, key_offered) = (self.on_change.clone(), enabled.clone(), offered.clone());
                d.child(
                    MenuPopup::localized("mode-menu", "Permissions", "Autorisations")
                        .align(MenuAlign::Start)
                        .active_index(active)
                        .width(th.rem(if bash { 19.0 } else { 16.0 }))
                        .track_focus(&focus)
                        .on_key(move |key, w, cx| match key {
                            MenuKey::Close => key_menu.update(cx, |m, cx| {
                                m.close(None, w, cx);
                                cx.notify();
                            }),
                            MenuKey::Step(step) => key_menu.update(cx, |m, cx| {
                                m.active = step_index(&key_enabled, m.active, step);
                                cx.notify();
                            }),
                            MenuKey::Activate => {
                                let Some(i) = key_menu.read(cx).active else { return };
                                if !key_offered.get(i).copied().unwrap_or(false) {
                                    return;
                                }
                                key_menu.update(cx, |m, cx| {
                                    m.close(None, w, cx);
                                    cx.notify();
                                });
                                key_change(MODES[i], w, cx);
                            }
                        })
                        .on_close(move |w, cx| {
                            close_menu.update(cx, |m, cx| {
                                m.close(None, w, cx);
                                cx.notify();
                            })
                        })
                        .children(MODES.iter().enumerate().map(|(i, m)| {
                            let icon = mode_info(*m).1;
                            let detail = mode_detail(*m, bash, npm_registry);
                            let description = if let Some((_, managed)) = &locks[i] {
                                managed.clone()
                            } else if pending && Some(*m) == self.mode {
                                tr_format!("Next message · {detail}", "Prochain message · {detail}")
                            } else if pending && Some(*m) == self.held {
                                tr_format!("Current mode · {detail}", "Mode actuel · {detail}")
                            } else {
                                detail.to_string()
                            };
                            let off = !offered[i];
                            let lock = locks[i].clone();
                            let (menu, change, mode) = (menu.clone(), self.on_change.clone(), *m);
                            let label = mode_label(*m);
                            MenuItem::new(("mode", i))
                                .name(lock.as_ref().map_or_else(|| label.to_string(), |(_, managed)| format!("{label} · {managed}")))
                                .checked(Some(i) == checked)
                                .active(Some(i) == active)
                                .disabled(off)
                                .when(off, |item| item.title(lock.as_ref().map_or_else(|| tr_format!(
                                    "{label} isn’t available for {}",
                                    "{label} : non proposé par {}", self.model.clone().unwrap_or_else(|| tr("this model", "ce modèle").into())), |(reason, _)| reason.clone())))
                                .on_select(move |_, w, cx| {
                                    menu.update(cx, |m, cx| {
                                        m.close(None, w, cx);
                                        cx.notify();
                                    });
                                    change(mode, w, cx);
                                })
                                .child(div().mt(px(2.0)).flex_none().text_color(th.muted_fg).child(Icon::new(if lock.is_some() { Lucide::Lock } else { icon }).with_size(th.rem(1.0))))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .child(div().th_role(typography::MENU_ITEM, &th).child(label))
                                        .child(div().text_size(th.text(size::XS)).text_color(th.muted_fg).child(description)),
                                )
                        })),
                )
            })
    }
}

/// L'aide (et le libellé d'accessibilité) de la puce du moteur d'une session : pourquoi il est
/// fixé, ou qu'il change au prochain message. Noms des moteurs affiché et de la session.
pub fn engine_chip_tip(shown: &str, held: &str, locked: Option<&str>) -> String {
    match locked {
        Some(reason) => reason.to_string(),
        None if shown.is_empty() => tr("Choose an engine", "Choisir un moteur").into(),
        None if held.is_empty() => tr_format!("Engine: {shown} on the next message", "Moteur : {shown}, au prochain message"),
        None if shown != held => tr_format!(
            "Engine: {shown} on the next message (session still using {held})",
            "Moteur : {shown}, au prochain message (la session est encore sur {held})"
        ),
        None => tr_format!("Engine: {shown}", "Moteur : {shown}"),
    }
}

/// Les moteurs du rail du sélecteur d'une session : ceux qui peuvent la reprendre
/// ([`switchable_engines`]), plus les autres moteurs actifs, avec la raison pour laquelle ils ne
/// la reprennent pas. Les moteurs à l'essai et ceux coupés dans les réglages n'y sont pas.
pub fn rail_engines(engines: &[EngineDescriptor], current: &str) -> (Vec<EngineDescriptor>, Vec<(String, SharedString)>) {
    let switchable = switchable_engines(engines, current);
    let shown: Vec<EngineDescriptor> =
        engines.iter().filter(|e| e.id == current || (!e.trial && e.enabled != Some(false))).cloned().collect();
    let reasons = shown
        .iter()
        .filter(|e| !switchable.iter().any(|x| x.id == e.id))
        .map(|e| {
            let why = if e.is_api() { tr(
                "API engine · can’t resume an existing session",
                "moteur API, il ne reprend pas une session en cours",
            ) } else { tr(
                "Native agent · can’t resume an existing session",
                "agent natif, il ne reprend pas une session en cours",
            ) };
            (e.id.clone(), SharedString::from(why))
        })
        .collect();
    (shown, reasons)
}

/// Deux lignes au repos, neuf au maximum lorsque le fil dispose d’assez de hauteur.
pub const FIELD_ROWS: (usize, usize) = (2, 9);

/// Le choix pas encore envoyé, sinon le mode de la tâche. Si le journal n'a pas répondu,
/// omettre le champ conserve les autorisations de la session sur le harness.
fn session_mode(s: &AgentsStore, task_id: &str, choice: &ModelChoiceState) -> ModeResolution {
    let engine = s.pending_engine(task_id).map(|p| p.engine.as_str()).or_else(|| s.tasks.get(task_id).map(|t| t.engine.as_str()));
    if engine == Some("") {
        return ModeResolution::stopped(engine_required());
    }
    if engine == Some("opencode")
        && let Some(notice) = s.opencode_read_notice(task_id).or_else(|| choice.opencode_notice("opencode"))
    {
        return ModeResolution::stopped(notice);
    }
    let requested = s.mode_choice.get(task_id).copied().or_else(|| s.meta.get(task_id).and_then(|m| m.mode));
    // Les règles de l'organisation : le mode choisi reste écrit et montré, il ne part pas.
    let instance = s.tasks.get(task_id).filter(|t| engine == Some(t.engine.as_str())).map(|t| t.instance.as_str());
    let refused = s.policy_block().or_else(|| s.engine_lock(engine.unwrap_or_default(), instance));
    if let Some(notice) = refused {
        return ModeResolution { held_back: requested, ..ModeResolution::stopped(notice) };
    }
    if let Some((mode, notice)) = requested.and_then(|mode| Some((mode, s.mode_lock(mode)?))) {
        return ModeResolution { held_back: Some(mode), instead: s.mode_instead(mode), ..ModeResolution::stopped(notice) };
    }
    if requested.is_none() {
        // Bash n'enregistrait pas le mode du dernier tour avant la 0.5.0. Ne pas rouvrir en écriture
        // une ancienne session qui a pu être lancée en lecture seule.
        return match s.is_bash() {
            true => ModeResolution::stopped(tr("Choose a permission mode to continue this Bash session.", "Choisis un mode d’autorisation avant de poursuivre cette session Bash.")),
            false => ModeResolution::default(),
        };
    }
    resolve_mode(requested, choice.info.as_ref().map(|m| m.modes.as_slice()))
}

/// Le bouton d'un avis des règles : « Repasser en Auto », ou les lire quand rien d'autre ne débloque
/// l'envoi. `None` : l'avis vient d'ailleurs.
pub fn policy_action(
    place: &'static str,
    mode: &ModeResolution,
    s: &AgentsStore,
    pick: impl Fn(PermissionMode, &mut Window, &mut App) + 'static,
) -> Option<gpui_kit::AnyElement> {
    let button = |id: &str, label: String| {
        crate::widgets::settings_ui::Button::new(SharedString::from(format!("{place}-{id}"))).label(label)
    };
    if let Some(instead) = mode.instead {
        let name = mode_label(instead);
        return Some(button("mode-instead", tr_format!("Switch to {name}", "Repasser en {name}")).on_click(move |_, w, cx| pick(instead, w, cx)).into_any_element());
    }
    (mode.notice.is_some() && s.policy_block().is_some()).then(|| {
        button("policy", tr("View rules", "Voir les règles").into())
            .on_click(|_, _, cx| crate::main_command(None, cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Policy)), cx)))
            .into_any_element()
    })
}

/// Un objectif défini par `harness_goal_set` (US29) : le texte du champ à l'ouverture,
/// l'objectif, le formulaire des contrôles et limites, le dernier refus, une demande en vol.
struct GoalForm {
    text: String,
    objective: String,
    inputs: GoalFieldInputs,
    error: Option<String>,
    sending: bool,
}

/// Le compositeur d'une session existante.
pub struct Composer {
    task_id: String,
    drafts: Entity<DraftsStore>,
    saved: saved::SavedMenu,
    epoch: u64,
    pub(super) input: Entity<TextareaState>,
    field_rows: (usize, usize),
    attach: Entity<Attachments>,
    mentions: Mentions,
    command_target: Option<session_commands::CommandTarget>,
    fresh_shown: Option<FreshState>,
    paths: Option<PathSearch>,
    pub(super) stopping: bool,
    composition: Composition,
    /// La confirmation du premier objectif en attente : (message, objectif).
    asked: Option<(String, String)>,
    /// La définition bornée en attente d'accord (`harness_goal_set`, US29).
    defining: Option<GoalForm>,
    /// Le dernier refus d'un `/goal` : (message, objectifs non annoncés).
    refusal: Option<(String, bool)>,
    bash_goal_edit: Option<BashGoalEdit>,
    /// Le refus affiché vient des notes du brouillon : son message, et ce qui l'a causé.
    notes_refusal: Option<(String, ExcerptRefusal)>,
    /// La relecture des notes d'un envoi demandé ; il reprend à la fin.
    reading: Option<Task<()>>,
    /// Des cartes attendent une réponse (le fil le dit) : le texte d'aide change.
    asking: bool,
    picker: Entity<MenuState>,
    mode_menu: Entity<MenuState>,
    context: Entity<ContextChip>,
    placeholder: &'static str,
    pub(super) pane: Option<gpui_kit::Size<gpui_kit::Pixels>>,
    /// L'en-tête du volet montre déjà l'usage du contexte (template Studio).
    gauge_in_header: bool,
    /// Le texte vient d'être posé par le compositeur (ne pas le réécrire dans le brouillon).
    syncing: bool,
    pub(super) queue_selected: Entity<Option<String>>,
    /// La retouche d'un extrait en cours (US07) : la pièce et son champ.
    editing: Option<(String, u64, Entity<TextareaState>)>,
    /// Capturer une fenêtre (US25) : la prise, montrée au-dessus du fil.
    capture: Entity<WindowCapture>,
    /// La destination, le nom et les tailles des pièces dernièrement donnés à la prise.
    capture_current: Option<(Destination, SharedString, Vec<u64>)>,
    /// La dernière prise jointe : un doublon ou un retard ne joint rien.
    capture_take: u64,
    capture_was_open: bool,
    /// US04 : l'aperçu du relais ouvert depuis l'offre de quota (messages, limite, destination).
    relay_preview: Option<Entity<crate::thread::model_picker::relay_preview::RelayPreviewView>>,
    relay_scroll: gpui_kit::ScrollHandle,
    relay_focus: FocusHandle,
    footer_focus: FocusHandle,
    pub(super) form_focus: FocusHandle,
    pub(super) note_reveal: super::attachments::NoteReveal,
    last_relay_focus: Option<(gpui_kit::WeakFocusHandle, Option<gpui_kit::Size<gpui_kit::Pixels>>)>,
    manual_image_requests: usize,
    /// Le message choisi pour une citation (US08), pour y sélectionner un passage.
    quote_field: Option<(String, Entity<TextareaState>)>,
    _stop_timer: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// Ce qu'Envoyer approuve pendant une dictée : le message, et qui le recevra.
#[derive(PartialEq)]
struct Approved {
    text: String,
    draft: inser_agents::compose::drafts::saved::DraftStamp,
    /// La connexion et le profil.
    host: (u64, String),
    /// Le moteur et son compte.
    engine: (Option<String>, Option<String>),
    model: (Option<String>, Option<String>, Option<String>),
    mode: Option<PermissionMode>,
    fresh: Option<FreshState>,
}

/// Le fil partage la place du plateau avec la relecture seulement pendant le relais.
pub(super) struct RelayVisibilityChanged;
impl gpui_kit::EventEmitter<RelayVisibilityChanged> for Composer {}

impl Composer {
    pub(super) fn reviewing_relay(&self) -> bool {
        self.relay_preview.is_some()
    }

    pub fn set_pane(&mut self, pane: Option<gpui_kit::Size<gpui_kit::Pixels>>, cx: &mut Context<Self>) {
        if self.pane != pane {
            self.pane = pane;
            cx.notify();
        }
    }

    /// L'usage du contexte de la session, à poser dans l'en-tête de son volet.
    pub fn context_gauge(&self) -> &Entity<ContextChip> {
        &self.context
    }

    pub fn set_gauge_in_header(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.gauge_in_header != on {
            self.gauge_in_header = on;
            cx.notify();
        }
    }

    /// Le compositeur de la session `task_id`.
    pub fn new(task_id: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let task_id = task_id.into().to_string();
        // US26 : « Capturer une fenêtre » depuis l'onglet Appareils vise la prise de ce compositeur.
        let me = cx.entity();
        crate::device_review::register_composer(&me, cx);
        let drafts = DraftsStore::global(cx);
        if !drafts.read(cx).loaded {
            drafts.update(cx, |d, cx| d.load(cx));
        }
        let store = AgentsStore::global(cx);
        let epoch = store.read(cx).epoch;
        let mut selection = drafts.read(cx).selection(&task_id, epoch);
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).auto_grow(FIELD_ROWS.0, FIELD_ROWS.1);
            if let Some(draft) = drafts.read(cx).drafts.get(&task_id) {
                state.set_value(draft.text.clone(), window, cx);
                state.set_selected_range_with_direction(selection.0.clone(), selection.1, cx);
            }
            state
        });
        let key = task_id.clone();
        let attach = cx.new(|cx| Attachments::new(key, cx));
        let capture = cx.new(WindowCapture::new);
        let documents = crate::thread::timeline::document::ThreadDocuments::global(cx);
        let mode_menu = cx.new(|cx| MenuState::new(cx));
        let chip_id = task_id.clone();
        let context = cx.new(|cx| ContextChip::new(chip_id, window, cx));
        // Extraits (US07) : la proposition en attente et le décalage des sources, relues une fois.
        let inbox = ExcerptInbox::global(cx);
        inbox.update(cx, |i, cx| i.check_sources(&task_id, cx));
        // US38 : l'avis d'une insertion de prompt suit son registre.
        let inserts = inser_agents::compose::prompts::PromptInserts::global(cx);
        // US14 : le refus d'une correction confirmée se lit aussi dans le fil.
        let corrections = inser_agents::review::actions::correction::PrCorrections::global(cx);
        // Références (US08) : au retour sur le brouillon, chaque source est relue une fois pour
        // signaler une référence ancienne, bloquée ou dont l'accord ne vaut plus.
        let desk = QuoteDesk::global(cx);
        desk.update(cx, |d, cx| d.refresh_checks(&task_id, cx));
        // Une PR lue vaut 60 s pour l'envoi : au retour dans le champ, les sources sont relues, pour
        // que le premier envoi ne soit pas refusé « en cours de vérification ».
        let input_focus = input.focus_handle(cx);
        let subscriptions = vec![
            cx.on_focus_in(&input_focus, window, |this: &mut Self, _, cx| {
                let task = this.task_id.clone();
                QuoteDesk::global(cx).update(cx, |d, cx| d.refresh_checks(&task, cx));
            }),
            cx.observe(&inbox, |_, _, cx| cx.notify()),
            cx.observe(&inserts, |_, _, cx| cx.notify()),
            cx.observe(&corrections, |_, _, cx| cx.notify()),
            cx.observe(&desk, |_, _, cx| cx.notify()),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.on_text_changed(cx);
                }
            }),
            cx.observe(&input, move |this, input, cx| {
                let followed = this.composition.follow(input.read(cx).is_composing());
                if followed.save {
                    this.on_text_changed(cx);
                }
                if followed.ended {
                    cx.spawn(async move |this, cx| {
                        let _ = this.update(cx, |this, _| this.composition.settle());
                    }).detach();
                }
                // Les flèches et la souris ne produisent pas InputEvent::Change.
                let field = input.read(cx);
                let next = (field.selected_range(), field.is_selection_reversed());
                if next != selection {
                    selection = next;
                    let drafts = DraftsStore::global(cx);
                    let key = &this.task_id;
                    if AgentsStore::global(cx).read(cx).epoch == this.epoch
                        && drafts.read(cx).drafts.get(key).is_some_and(|d| input.read(cx).text() == d.text.as_str())
                    {
                        drafts.update(cx, |d, _| d.remember_selection(key, this.epoch, selection.0.clone(), selection.1));
                    }
                }
                cx.notify();
            }),
            cx.observe(&attach, |_, _, cx| cx.notify()),
            cx.observe(&mode_menu, |_, _, cx| cx.notify()),
            cx.observe(&store, |this, store, cx| {
                let epoch = store.read(cx).epoch;
                if this.epoch != epoch {
                    this.epoch = epoch;
                    this.saved = saved::SavedMenu::default();
                    let (range, reversed) = DraftsStore::global(cx).read(cx).selection(&this.task_id, epoch);
                    this.input.update(cx, |s, cx| s.set_selected_range_with_direction(range, reversed, cx));
                }
                if this.stopping && !store.read(cx).stopping_turn(&this.task_id) {
                    this.stopping = false;
                    this._stop_timer = None;
                }
                // Le profil a pu changer : la prise en cours le saura.
                this.sync_capture(cx);
                cx.notify();
            }),
            cx.observe_in(&drafts, window, |this, drafts, window, cx| {
                this.sync_capture(cx);
                // Le brouillon changé ailleurs (« Modifier » d'un message en file) revient au champ.
                let text = drafts.read(cx).drafts.get(&this.task_id).map_or("", |d| d.text.as_str());
                if this.input.read(cx).text() != text {
                    let text = text.to_owned();
                    let (range, reversed) = drafts.read(cx).selection(&this.task_id, this.epoch);
                    this.syncing = true;
                    this.command_target = session_commands::CommandTarget::read(&this.task_id, &text, cx);
                    this.input.update(cx, |s, cx| {
                        s.set_value(text, window, cx);
                        s.set_selected_range_with_direction(range, reversed, cx);
                    });
                    this.syncing = false;
                }
                this.follow_notes_refusal(cx);
                cx.notify();
            }),
            // Capturer une fenêtre (US25) : l'ajout au brouillon exact, l'ajout manuel, le focus.
            cx.subscribe(&capture, Self::on_capture_attached),
            cx.subscribe(&capture, Self::on_capture_manual),
            cx.observe_in(&capture, window, Self::on_capture_changed),
            // US47 : une demande transmise par un lecteur de document devient un brouillon non envoyé.
            cx.subscribe_in(&documents, window, Self::on_document_handoff),
        ];
        Self {
            command_target: session_commands::CommandTarget::read(&task_id, &input.read(cx).value(), cx),
            fresh_shown: None,
            task_id,
            drafts,
            saved: saved::SavedMenu::default(),
            epoch,
            input,
            field_rows: FIELD_ROWS,
            attach,
            mentions: Mentions::default(),
            paths: None,
            stopping: false,
            composition: Composition::default(),
            asked: None,
            defining: None,
            refusal: None,
            bash_goal_edit: None,
            notes_refusal: None,
            reading: None,
            asking: false,
            picker: cx.new(|cx| MenuState::new(cx)),
            mode_menu,
            context,
            placeholder: "",
            pane: None,
            gauge_in_header: false,
            syncing: false,
            queue_selected: cx.new(|_| None),
            editing: None,
            capture,
            capture_current: None,
            capture_take: 0,
            capture_was_open: false,
            relay_preview: None,
            relay_scroll: Default::default(),
            relay_focus: cx.focus_handle(),
            footer_focus: cx.focus_handle(),
            form_focus: cx.focus_handle(),
            note_reveal: Default::default(),
            last_relay_focus: None,
            manual_image_requests: 0,
            quote_field: None,
            _stop_timer: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    /// La prise d'une fenêtre de ce compositeur (US25).
    pub fn window_capture(&self) -> &Entity<WindowCapture> {
        &self.capture
    }

    /// Les ajouts manuels d'image demandés depuis la prise.
    #[cfg(test)]
    pub(crate) fn manual_image_requests(&self) -> usize {
        self.manual_image_requests
    }

    // --- Capturer une fenêtre (US25) ---------------------------------------------------------

    /// Le brouillon exact que ce compositeur montre : machine, profil, fil et génération.
    fn capture_destination(&self, cx: &mut App) -> Destination {
        Destination { host: LOCAL_HOST.into(), profile: current_profile(cx), task: self.task_id.clone(), draft_version: DraftsStore::global(cx).read(cx).draft_generation(&self.task_id) }
    }

    /// Dit à la prise le brouillon montré, son nom et le poids de ses pièces, s'ils ont changé :
    /// destination différente, elle devra être reconfirmée ; pièces changées, limites relues.
    fn sync_capture(&mut self, cx: &mut Context<Self>) {
        if !self.capture.read(cx).is_open() {
            return;
        }
        self.push_capture_current(cx);
    }

    fn push_capture_current(&mut self, cx: &mut Context<Self>) -> (Destination, SharedString) {
        let destination = self.capture_destination(cx);
        let label: SharedString = AgentsStore::try_global(cx).map_or_else(|| self.task_id.clone(), |s| s.read(cx).title_of(&self.task_id)).into();
        // Les tailles seules : jamais une copie du contenu des pièces.
        let sizes: Vec<u64> = DraftsStore::global(cx).read(cx).drafts.get(&self.task_id).map(|d| d.files.iter().map(|f| f.size).collect()).unwrap_or_default();
        let next = (destination.clone(), label.clone(), sizes);
        if self.capture_current.as_ref() != Some(&next) {
            self.capture_current = Some(next.clone());
            let (d, l, s) = next;
            self.capture.update(cx, |c, cx| c.set_current(d, l, s, cx));
        }
        (destination, label)
    }

    /// « Capturer une fenêtre… » : seul ce geste ouvre le sélecteur du système, pour ce fil.
    fn start_window_capture(&mut self, cx: &mut Context<Self>) {
        let text_only = AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).text_only());
        if text_only || !window_capture_available(cx) || self.capture.read(cx).is_open() {
            return;
        }
        let (destination, label) = self.push_capture_current(cx);
        self.capture.update(cx, |c, cx| c.start(destination, label, UserGesture::explicit(), cx));
    }

    /// L'image finale confirmée : jointe une seule fois, au seul brouillon qu'elle vise s'il est
    /// encore celui de ce compositeur. Sinon rien n'est joint, ni ici ni ailleurs.
    fn on_capture_attached(&mut self, _: Entity<WindowCapture>, event: &WindowCaptureAttached, cx: &mut Context<Self>) {
        if event.take <= self.capture_take {
            return;
        }
        if event.destination != self.capture_destination(cx) || self.attach.read(cx).key() != event.destination.task {
            toast(
                cx,
                tr(
                    "The image wasn’t added: the thread or its draft changed. Capture the window again.",
                    "L’image n’a pas été ajoutée : le fil ou son brouillon a changé. Capture de nouveau la fenêtre.",
                ),
                Tone::Error,
                ToastOptions::default(),
            );
            return;
        }
        // Seul un ajout accepté consomme la prise : un retard refusé ne bloque pas le bon.
        self.capture_take = event.take;
        let file = event.file.clone();
        // Limites et Bash revérifiés au moment même de l'ajout.
        self.attach.update(cx, |a, cx| a.add_files(vec![file], cx));
    }

    /// L'ajout manuel proposé par la prise : le sélecteur de fichiers de ce même fil.
    fn on_capture_manual(&mut self, _: Entity<WindowCapture>, event: &WindowCaptureManualAdd, cx: &mut Context<Self>) {
        if event.destination.task != self.task_id {
            return;
        }
        self.manual_image_requests += 1;
        Attachments::pick(&self.attach, cx);
    }

    /// La prise fermée (jointe, annulée, échouée) : le clavier revient au champ.
    fn on_capture_changed(&mut self, capture: Entity<WindowCapture>, window: &mut Window, cx: &mut Context<Self>) {
        let open = capture.read(cx).is_open();
        if self.capture_was_open && !open {
            self.capture_current = None;
            self.focus(window, cx);
        }
        self.capture_was_open = open;
    }

    /// Des demandes d'approbation attendent au-dessus (posé par le fil).
    pub fn set_asking(&mut self, asking: bool, cx: &mut Context<Self>) {
        if self.asking != asking {
            self.asking = asking;
            cx.notify();
        }
    }

    /// Donne le focus au champ.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }

    fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    fn caret(&self, cx: &App) -> Option<usize> {
        let range = self.input.read(cx).selected_range();
        range.is_empty().then_some(range.start)
    }

    fn accepts_path(&self, path: &DraggedPath, window: &Window, cx: &mut App) -> bool {
        if self.syncing || self.asking || self.asked.is_some() || self.defining.is_some() || self.reviewing_relay()
            || !path.valid(&self.task_id, window, cx)
        {
            return false;
        }
        let drafts = DraftsStore::global(cx);
        let store = AgentsStore::global(cx);
        let field = self.input.read(cx);
        let text = drafts.read(cx).drafts.get(&self.task_id).map_or("", |d| d.text.as_str());
        self.epoch == store.read(cx).epoch && store.read(cx).read_only_service().is_none()
            && field.is_editable() && !field.is_composing() && field.text() == text
    }

    fn drop_path(&mut self, path: &DraggedPath, window: &mut Window, cx: &mut Context<Self>) {
        if !self.accepts_path(path, window, cx) {
            toast(cx, tr("The session or draft changed. Select the path again.", "La session ou le brouillon a changé. Sélectionne à nouveau le chemin."), Tone::Info, ToastOptions::default());
            return;
        }
        let Some(mut link) = path.link() else { return };
        let text = self.text(cx);
        let at = self.input.read(cx).cursor();
        let Some((before, after)) = text.split_at_checked(at) else { return };
        if !before.is_empty() && !before.ends_with(char::is_whitespace) {
            link.insert(0, ' ');
        }
        if !after.starts_with(char::is_whitespace) {
            link.push(' ');
        }
        // Une seule édition annulable au curseur, sans supprimer une sélection existante.
        self.input.update(cx, |s, cx| s.insert(link, window, cx));
        self.on_text_changed(cx);
        self.focus(window, cx);
    }

    fn goal_mode(&self, cx: &App) -> bool {
        self.drafts.read(cx).goal_mode(&self.task_id)
    }

    fn set_goal_mode(&self, armed: bool, cx: &mut App) {
        AgentsStore::global(cx).update(cx, |s, cx| s.arm_goal_draft(&self.task_id, armed, cx));
    }

    fn busy(&self, cx: &App) -> bool {
        AgentsStore::try_global(cx).is_some_and(|s| {
            let s = s.read(cx);
            s.fresh_context_sending(&self.task_id) || s.goals.get(&self.task_id).is_some_and(|g| g.acting.is_some())
        })
    }

    fn can_stop(&self, cx: &App) -> bool {
        AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).can_stop_turn(&self.task_id))
    }

    // Un tour interrompu reste dans l'historique après reprise. Seule la toute
    // dernière entrée compte, y compris après réouverture d'une session fermée.
    fn can_prepare_resume(&self, cx: &mut App) -> bool {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let id = &self.task_id;
        s.is_bash() && self.fresh_state(cx).is_none() && s.session_connected(id) && s.read_only_service().is_none()
            && s.tasks.get(id).is_some_and(|t| matches!(t.state, TaskState::Idle | TaskState::Closed))
            && s.logs.get(id).is_some_and(|l| l.loaded && l.entries.last().is_some_and(|e| e.is_turn_interruption()))
            && !s.can_stop_turn(id) && s.pending_requests(id) == 0 && s.question_for(id).is_none()
            && s.queues.get(id).is_none_or(|q| q.items.is_empty())
            && !self.asking && !self.reviewing_relay() && !self.busy(cx) && !self.goal_mode(cx)
            && self.input.read(cx).value().is_empty() && !self.attach.read(cx).reading()
            && self.attach.read(cx).files(cx).is_empty() && self.excerpt_count(cx) == 0
    }

    fn on_text_changed(&mut self, cx: &mut Context<Self>) {
        self.bash_goal_edit = None;
        self.clear_queue_selection(cx);
        // Une frappe et Entrée peuvent arriver dans la même trame. Modifier l’objectif
        // n’a pas levé le mode Plan de la session.
        let still_in_plan = self.refusal.as_ref().is_some_and(|(reason, _)| {
            self.goal_mode(cx) && AgentsStore::global(cx).read(cx).goal_plan_refusal(&self.task_id) == Some(reason.as_str())
        });
        if !still_in_plan {
            self.refusal = None;
        }
        let caret = self.caret(cx);
        self.mentions.track(caret);
        if self.syncing {
            return;
        }
        let text = self.text(cx);
        let target = session_commands::CommandTarget::read(&self.task_id, &text, cx);
        let drafts = DraftsStore::global(cx);
        let key = self.task_id.clone();
        drafts.update(cx, |d, cx| {
            let mut draft = d.draft(&key);
            if draft.text != text {
                draft.text = text;
                d.set_draft(&key, draft, cx);
                let field = self.input.read(cx);
                d.remember_selection(&key, self.epoch, field.selected_range(), field.is_selection_reversed());
            }
        });
        self.command_target = target.map(|t| t.typed(drafts.read(cx).edit_revision(&key)));
        cx.notify();
    }

    /// US47 · T247 : la demande d'un lecteur, pour cette session seulement, posée dans un champ
    /// vide ; elle ne part qu'à l'envoi, par le circuit habituel. Un brouillon en cours est gardé.
    fn on_document_handoff(
        &mut self,
        _: &Entity<crate::thread::timeline::document::ThreadDocuments>,
        event: &crate::thread::timeline::document::ThreadDocumentsEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let crate::thread::timeline::document::ThreadDocumentsEvent::Handoff { task_id, handoff } = event else { return };
        if *task_id != self.task_id {
            return;
        }
        if self.text(cx).trim().is_empty() {
            self.set_text(&handoff.prompt, None, window, cx);
        } else {
            let prompt = &handoff.prompt;
            self.refusal = Some((
                tr_format!(
                    "Your draft is kept. Request from the document, to send yourself if needed: {prompt}",
                    "Ton brouillon est gardé. Demande du document, à envoyer toi-même si besoin : {prompt}"
                ),
                false,
            ));
        }
        cx.notify();
    }

    /// US04 : ouvre l'aperçu du relais de cette session (offre de quota ou « Aperçu » à côté de
    /// la puce moteur) ; sa fermeture le retire. Déjà ouvert, un second geste ne fait rien.
    pub(crate) fn open_relay_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.relay_preview.is_some() {
            return;
        }
        let me = cx.entity().downgrade();
        let view = cx.new(|cx| {
            crate::thread::model_picker::relay_preview::RelayPreviewView::new(
                self.task_id.clone(),
                move |window, cx| {
                    let _ = me.update(cx, |c, cx| {
                        c.relay_preview = None;
                        c.focus(window, cx);
                        cx.emit(RelayVisibilityChanged);
                        cx.notify();
                    });
                },
                window,
                cx,
            )
        });
        view.update(cx, |v, cx| v.focus_reading(window, cx));
        self.relay_scroll.set_offset(Default::default());
        self.relay_preview = Some(view);
        cx.emit(RelayVisibilityChanged);
        cx.notify();
    }

    fn set_text(&mut self, text: &str, caret: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| {
            s.set_value(text.to_string(), window, cx);
            if let Some(at) = caret {
                s.set_selected_range(at..at, cx);
            }
        });
        // set_value n'émet pas InputEvent::Change. Un choix de mention ou de commande
        // doit être enregistré avant que son action ne puisse fermer le fil.
        self.on_text_changed(cx);
    }

    /// Le choix de modèle de la tâche (`useModelChoice`) et son mode rapide retenu : ceux du
    /// moteur choisi pour le prochain message s'il y en a un (`AgentsStore::engine_choice`).
    fn choice(&self, cx: &mut App) -> (ModelChoiceState, Option<String>) {
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let Some(task) = s.tasks.get(&self.task_id).cloned() else { return (ModelChoiceState::default(), None) };
        let engine = s.shown_engine(&self.task_id).unwrap_or_else(|| task.engine.clone());
        let picked = s.task_choice(&self.task_id);
        let api = s.engines.iter().find(|e| e.id == engine).is_some_and(|e| e.api == Some(true));
        // Un pilote d'API sur une instance à lui (compatible OpenAI) : le catalogue de cette instance.
        let instance = if api && engine == task.engine && task.instance != task.engine {
            CatalogInstance::Instance(task.instance.clone())
        } else {
            CatalogInstance::Default
        };
        let unverified = engine == "opencode" && s.opencode_read_notice(&self.task_id).is_some();
        let mut state = model_choice(&engine, &ModelChoice { model: picked.model, effort: picked.effort }, &instance, cx);
        if unverified {
            // Garder le menu sans cocher le premier fournisseur avant la relecture.
            state.info = None;
            state.model = None;
            state.effort = None;
            state.picked_effort = None;
        }
        let fast = if state.info.as_ref().is_some_and(|i| i.fast.is_some()) { picked.fast.flatten() } else { None };
        (state, fast)
    }

    fn command_state(&self, cx: &mut App) -> CommandState {
        let (choice, fast) = self.choice(cx);
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let offered = !s.is_bash() && s.goal_protocol.unwrap_or(0) >= 1;
        CommandState {
            plan: session_mode(s, &self.task_id, &choice).mode == Some(PermissionMode::Plan),
            plan_offered: mode_offered(PermissionMode::Plan, choice.info.as_ref().map(|i| i.modes.as_slice())),
            fast: choice.info.as_ref().and_then(|i| i.fast.as_ref()).map(|_| fast.is_some()),
            goal: Some((offered, self.goal_mode(cx))),
            worktrees: s.tasks.get(&self.task_id).is_some_and(|t| !is_loose(&t.task_id, &t.repo) && s.worktrees_offered(Some(&t.repo))),
        }
    }

    fn sync_paths(&mut self, text: &str, window: &Window, cx: &mut Context<Self>) {
        if !self.input.focus_handle(cx).is_focused(window) || !self.mentions.searches_paths(text) {
            self.paths = None;
            return;
        }
        if self.paths.is_some() {
            return;
        }
        let Some(scope) = PathScope::current(&self.task_id, cx) else { return };
        let (client, task) = (scope.client(), self.task_id.clone());
        let requested = scope.clone();
        let walk = cx.spawn(async move |this, cx| {
            let result = inser_agents::review::home::walk_task_mentions(client, task).await;
            let _ = this.update(cx, |this, cx| {
                if requested.valid(cx) && let Some(search) = this.paths.as_mut().filter(|s| s.scope.valid(cx)) {
                    search.finish(result);
                    cx.notify();
                }
            });
        });
        self.paths = Some(PathSearch::new(scope, walk));
    }

    fn mention_options(&mut self, cx: &mut App) -> Vec<MentionOption> {
        let text = self.text(cx);
        let Some(found) = self.mentions.found(&text) else { return vec![] };
        if found.slash && self.fresh_state(cx).is_some() {
            return vec![];
        }
        if self.refusal.is_some() && session_command(&text).is_some() {
            return vec![];
        }
        let state = self.command_state(cx);
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        let task = s.tasks.get(&self.task_id);
        let project = task.filter(|t| !is_loose(&t.task_id, &t.repo)).map(|t| t.repo.clone());
        let mut options = options_with_references(&found, &mention_sessions(s), &quote_sessions(s), project.as_deref(), Some(&self.task_id), &state, s.bash_commands_only());
        self.mentions.append_session_commands(&text, &found, &mut options);
        if self.mentions.asks_skills(&text) && let Some(key) = task.filter(|t| !t.repo.is_empty()).map(|t| (t.repo.clone(), t.engine.clone())) {
            self.mentions.append_skills(&text, &found, s.catalog_skills(&key), &mut options);
            store.update(cx, |s, cx| s.load_catalog(&key, cx));
        }
        if let Some(paths) = self.paths.as_mut() && self.mentions.searches_paths(&text) {
            paths.append(&mut options, &found.query, cx);
        }
        options
    }

    fn pick_mode(&mut self, mode: PermissionMode, cx: &mut Context<Self>) {
        let (choice, _) = self.choice(cx);
        if !mode_offered(mode, choice.info.as_ref().map(|i| i.modes.as_slice())) {
            return;
        }
        // Le choix part avec le message suivant. Seul Kernel peut aussi lever une demande ici.
        let id = self.task_id.clone();
        AgentsStore::global(cx).update(cx, |s, cx| s.choose_mode(&id, mode, cx));
        self.refusal = None;
    }

    fn set_fast(&mut self, on: bool, cx: &mut Context<Self>) {
        let (choice, _) = self.choice(cx);
        let fast = if on { choice.info.as_ref().and_then(|i| i.fast.as_ref()).map(|f| f.id.clone()) } else { None };
        let store = AgentsStore::global(cx);
        let id = self.task_id.clone();
        store.update(cx, |s, cx| s.choose(&id, TurnChoice { model: choice.model, effort: choice.picked_effort, fast: Some(fast) }, cx));
    }

    fn apply(&mut self, effect: CommandEffect, window: &mut Window, cx: &mut Context<Self>) {
        match effect {
            CommandEffect::None | CommandEffect::OpenWorktrees => {}
            CommandEffect::SetMode(m) => self.pick_mode(m, cx),
            CommandEffect::OpenMode => open_mode_menu(&self.mode_menu, window, cx),
            CommandEffect::ToggleFast => {
                let fast_on = self.choice(cx).1.is_some();
                self.set_fast(!fast_on, cx);
            }
            CommandEffect::ArmGoal => self.set_goal_mode(true, cx),
            CommandEffect::OpenModel => self.picker.update(cx, |m, cx| m.open_popup(None, window, cx)),
        }
        cx.notify();
    }

    fn choose_mention(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let options = self.mention_options(cx);
        let Some(option) = options.get(index) else { return };
        let text = self.text(cx);
        if let MentionOption::Command(command) = option && command.id.session_only() {
            let Some(tail) = self.caret(cx).and_then(|at| text.get(at..)) else { return };
            return self.session_command(command.id, tail.trim(), window, cx);
        }
        let Some(chosen) = self.mentions.choose(&text, option) else { return };
        self.set_text(&chosen.text, Some(chosen.caret), window, cx);
        self.focus(window, cx);
        // « Citer » ou une PR : le panneau s'ouvre, rien n'est lu ni ajouté avant sa validation.
        if let Some(start) = chosen.reference {
            let target = self.task_id.clone();
            QuoteDesk::global(cx).update(cx, |d, cx| match start {
                ReferenceStart::Thread(source) => d.begin_quote(&target, &source, None, None, cx),
                ReferenceStart::Pull(key) => d.begin_pull(&target, key, cx),
            });
        }
        if let Some(id) = chosen.command {
            let effect = run_command_from(id, Some(&self.task_id), cx);
            self.apply(effect, window, cx);
        }
        cx.notify();
    }

    fn mention_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.text(cx);
        self.mentions.track(self.caret(cx));
        self.sync_paths(&text, window, cx);
        let options = self.mention_options(cx);
        match self.mentions.on_key(key, false, &text, &options) {
            MentionKey::Ignored => false,
            MentionKey::Handled => {
                cx.notify();
                true
            }
            MentionKey::Choose(i) => {
                self.choose_mention(i, window, cx);
                true
            }
        }
    }

    pub(super) fn during_turn(
        &mut self,
        action: ComposerChoice,
        turn: Option<u32>,
        epoch: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = AgentsStore::global(cx);
        let current = store.read(cx);
        if current.epoch != epoch || current.visible_turn(&self.task_id) != turn || turn.is_none() {
            self.refusal = Some((tr(
                "The turn changed. Check the thread before choosing again.",
                "Le tour a changé. Relis le fil avant de choisir de nouveau.",
            ).into(), false));
            cx.notify();
            return;
        }
        let Some(turn) = turn else { return };
        if self.fresh_state(cx).is_some() || self.fresh_shown.is_some()
            || matches!(session_command(&self.text(cx)), Some((CommandId::Clear, _)))
        {
            self.refusal = Some((tr(
                "Wait for the current turn to finish. A fresh message can’t be queued or used as guidance.",
                "Attends la fin du tour. Un message sans contexte ne peut ni être mis en file ni guider le tour.",
            ).into(), false));
            cx.notify();
            return;
        }
        if action == ComposerChoice::Queue {
            return self.submit(window, cx);
        }
        if self.editing.is_some() || self.held_for_review(cx) {
            return;
        }
        let text = self.text(cx);
        let files = self.attach.read(cx).files(cx);
        if self.goal_mode(cx) || inser_agents::thread::goals::is_goal_command(&text) || session_command(&text).is_some()
            || self.busy(cx) || self.attach.read(cx).reading()
        {
            self.refusal = Some((tr(
                "Finish the current operation or leave goal mode before using this action.",
                "Termine l’opération ou quitte le mode objectif avant d’utiliser cette action.",
            ).into(), false));
            cx.notify();
            return;
        }
        self.refusal = None;
        if action == ComposerChoice::Guide {
            let count = files.len() + self.excerpt_count(cx);
            let _ = store.update(cx, |s, cx| s.steer_turn(&self.task_id, turn, &text, count, cx));
        } else if can_send(&text, false, files.len() + self.excerpt_count(cx), false, false) {
            self.send_with_action(text, false, Some(turn), window, cx);
        }
        cx.notify();
    }

    /// Les pièces jointes du brouillon (extraits de travail, US07), comptées comme des fichiers
    /// pour autoriser un envoi sans texte.
    fn excerpt_count(&self, cx: &mut App) -> usize {
        DraftsStore::global(cx).read(cx).excerpt_set(&self.task_id).map_or(0, |s| s.pieces.len())
    }

    /// Une carte d'extrait demande une retouche, sa validation ou son abandon.
    fn on_excerpt(&mut self, event: ExcerptEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ExcerptEvent::Edit { id, text, version } => {
                if self.editing.is_some() {
                    return;
                }
                let input = cx.new(|cx| {
                    let mut state = TextareaState::new(window, cx).auto_grow(2, 10);
                    state.set_value(text, window, cx);
                    state
                });
                input.update(cx, |s, cx| s.focus(window, cx));
                self.editing = Some((id, version, input));
            }
            ExcerptEvent::SaveEdit => {
                let Some((id, seen, input)) = self.editing.clone() else { return };
                let text = input.read(cx).value().to_string();
                let task = self.task_id.clone();
                let drafts = DraftsStore::global(cx);
                // Une note de revue (US10) : seul son commentaire change.
                let note = drafts.read(cx).excerpt_set(&task).is_some_and(|s| s.notes().any(|n| n.id == id));
                let result = if note {
                    let scope = DraftScope { profile: current_profile(cx), task: task.clone() };
                    drafts.update(cx, |d, cx| d.edit_note(&scope, seen, &id, &text, cx))
                } else {
                    ExcerptInbox::global(cx).update(cx, |i, cx| i.edit(&task, &id, seen, &text, cx))
                };
                match result {
                    Ok(_) => self.editing = None,
                    Err(refusal) => {
                        if note { input.update(cx, |s, cx| s.focus(window, cx)); }
                        inser_agents::toasts::toast(cx, refusal.message(), inser_agents::toasts::Tone::Error, Default::default());
                    }
                }
            }
            ExcerptEvent::CancelEdit => self.editing = None,
            ExcerptEvent::FocusComposer => self.focus(window, cx),
        }
        cx.notify();
    }

    /// `keys` : par le raccourci, qui peut aussi se maintenir.
    fn dictate(&mut self, keys: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.focus(window, cx);
        // Un champ par brouillon : le texte ne peut pas arriver dans une autre session.
        let this = cx.weak_entity();
        let insert = move |spoken: &str, w: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| {
                this.input.update(cx, |s, cx| dictation::write(s, spoken, w, cx));
                // Le champ n'annonce pas ce qu'on y insère : sans cela, le brouillon l'ignorerait.
                this.on_text_changed(cx);
            }).is_ok()
        };
        if keys { dictation::press(&self.task_id, insert, window, cx) } else { dictation::toggle(&self.task_id, insert, window, cx) }
    }

    fn on_dictate(&mut self, _: &ComposerDictate, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dictate(true, window, cx) {
            cx.propagate();
        }
    }

    fn approved(&self, cx: &mut App) -> Approved {
        let (choice, fast) = self.choice(cx);
        let store = AgentsStore::global(cx);
        let s = store.read(cx);
        Approved {
            text: self.text(cx),
            draft: self.drafts.read(cx).draft_stamp(&self.task_id),
            host: (s.epoch, s.draft_profile()),
            engine: (s.shown_engine(&self.task_id), s.shown_account(&self.task_id).map(|a| a.account.id.clone())),
            mode: session_mode(s, &self.task_id, &choice).mode,
            model: (choice.model, choice.effort, fast),
            fresh: self.fresh_state(cx),
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // La dernière phrase dictée n'est pas encore dans le champ. Elle ne part que si rien d'autre
        // n'a changé en l'attendant : cet appui n'a approuvé que ce qui était là.
        let (this, approved) = (cx.weak_entity(), self.approved(cx));
        let asked = this.clone();
        if dictation::finish_then(&self.task_id, cx, move |cx| asked.update(cx, |c, cx| c.approved(cx) == approved).unwrap_or(false), move |same, w, cx| {
            let _ = this.update(cx, |c, cx| {
                if same { return c.submit(w, cx) }
                c.refusal = Some((dictation::held_back().into(), false));
                cx.notify();
            });
        }) {
            return;
        }
        self.bash_goal_edit = None;
        let text = self.text(cx);
        let fresh = self.fresh_state(cx);
        if self.fresh_shown != fresh {
            // Une décision vient de changer entre l’image et le geste. Ne jamais
            // réinterpréter un envoi sans contexte comme un envoi ordinaire.
            cx.notify();
            return;
        }
        if fresh.is_some() {
            return self.send_fresh(text, cx);
        }
        if let Some((command, argument)) = session_command(&text) {
            return self.session_command(command, argument, window, cx);
        }
        let files = self.attach.read(cx).files(cx);
        let reading = self.attach.read(cx).reading();
        let pieces = self.excerpt_count(cx);
        if self.editing.is_some() || !can_send(&text, self.goal_mode(cx), files.len() + pieces, self.busy(cx), reading) || self.held_for_review(cx) {
            return;
        }
        let store = AgentsStore::global(cx);
        let bash = store.read(cx).is_bash();
        if store.read(cx).text_only() && !files.is_empty() {
            return;
        }
        let (choice, _) = self.choice(cx);
        let mode = session_mode(store.read(cx), &self.task_id, &choice);
        let offered = !bash && store.read(cx).goal_protocol.unwrap_or(0) >= 1;
        let said = goal_send(&text, GoalSendOptions { goal_mode: self.goal_mode(cx), plan: mode.mode == Some(PermissionMode::Plan), offered });
        self.refusal = None;
        match said {
            GoalSend::Refused { reason: Refusal::Unavailable, .. } if bash => {
                self.bash_goal_edit = BashGoalEdit::refused(&self.task_id, &text, cx);
                let message = if self.goal_mode(cx) { bash_goal_draft_notice() } else { bash_goal_unavailable() };
                self.refusal = Some((message.into(), false));
            }
            GoalSend::Refused { reason, message } => self.refusal = Some((message.to_string(), reason == Refusal::Unavailable)),
            GoalSend::Arm => {
                self.set_goal_mode(true, cx);
                self.set_text("", Some(0), window, cx);
            }
            GoalSend::Control { action, .. } => {
                // `harness_goal_control` : la commande ne part pas comme un message ; refus tel quel.
                let id = self.task_id.clone();
                let epoch = store.read(cx).epoch;
                let revision = self.drafts.read(cx).edit_revision(&id);
                let task = store.update(cx, |s, cx| s.goal_action(&id, action, cx));
                // Le fil peut être déplacé ou fermé pendant la commande. Sa disparition
                // ne doit ni annuler l'appel, ni effacer le prochain brouillon.
                cx.spawn(async move |this, cx| {
                    let refused = task.await;
                    cx.update(|cx| {
                        if store.read(cx).epoch != epoch || !store.read(cx).tasks.contains_key(&id) {
                            return;
                        }
                        if let Some(reason) = refused {
                            if this.update(cx, |this, cx| {
                                this.refusal = Some((reason.clone(), false));
                                cx.notify();
                            }).is_err() {
                                inser_agents::toasts::toast(cx, reason, inser_agents::toasts::Tone::Error, Default::default());
                            }
                            return;
                        }
                        DraftsStore::global(cx).update(cx, |drafts, cx| {
                            let mut draft = drafts.draft(&id);
                            if draft.text == text && drafts.edit_revision(&id) == revision {
                                drafts.set_goal_mode(&id, false, cx);
                                draft.text.clear();
                                drafts.set_draft(&id, draft, cx);
                            }
                        });
                    });
                }).detach();
            }
            GoalSend::Set { message, objective } => {
                if mode.mode.is_none() && mode.notice.is_some() {
                    return;
                }
                // Contrat complet annoncé (US29) : contrôles et limites accordés à chaque
                // définition, puis `harness_goal_set`, jamais `/goal` en plus.
                if store.read(cx).goal_support().define.is_ok() {
                    if let Some(reason) = self.goal_context_refusal(cx) {
                        self.refusal = Some((reason, false));
                        cx.notify();
                        return;
                    }
                    if self.defining.is_none() {
                        let inputs = GoalFieldInputs::new(window, cx);
                        self.defining = Some(GoalForm { text: text.clone(), objective, inputs, error: None, sending: false });
                    }
                    cx.notify();
                    return;
                }
                // L'ancien transport seul offert : le message `/goal`, comme avant.
                let s = store.read(cx);
                let had_goal = s.goals_confirmed.contains(&self.task_id) || s.goals.get(&self.task_id).is_some_and(|g| g.goal.is_some());
                // Le premier objectif de la session se confirme (AC-1.2).
                if had_goal { self.send(message, false, window, cx) } else { self.asked = Some((message, objective)) }
            }
            GoalSend::Plain { message } => self.send(message, false, window, cx),
        }
        cx.notify();
    }

    /// « Lancer l'objectif » du formulaire : la définition saisie est accordée telle quelle, puis
    /// `harness_goal_set` part une seule fois. Un refus (formulaire, harness, effet inconnu)
    /// garde le dialogue, le brouillon et le mode Objectif ; rien n'est réessayé seul.
    fn confirm_definition(&mut self, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        // Pièces ajoutées pendant la saisie du formulaire : elles ne partiraient pas.
        let context = self.goal_context_refusal(cx);
        let Some(form) = self.defining.as_mut() else { return };
        if form.sending {
            return;
        }
        let definition = match form.inputs.fields(cx).definition(&form.objective) {
            Ok(definition) => definition,
            Err(error) => {
                form.error = Some(error);
                cx.notify();
                return;
            }
        };
        // Le harness a pu changer pendant la saisie : aucun repli silencieux vers `/goal`.
        if let Err(missing) = store.read(cx).goal_support().define {
            form.error = Some(missing_text(&missing));
            cx.notify();
            return;
        }
        if let Some(reason) = context {
            form.error = Some(reason);
            cx.notify();
            return;
        }
        form.error = None;
        form.sending = true;
        let text = form.text.clone();
        let id = self.task_id.clone();
        let epoch = store.read(cx).epoch;
        let revision = self.drafts.read(cx).edit_revision(&id);
        let task = store.update(cx, |s, cx| {
            s.agree_goal(&id, definition.clone(), cx);
            s.define_goal(&id, definition, cx)
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let out = task.await;
            cx.update(|cx| {
                let shown = this.update(cx, |c, cx| {
                    match &out {
                        Ok(_) => c.defining = None,
                        Err(error) => match c.defining.as_mut() {
                            Some(form) => {
                                form.sending = false;
                                form.error = Some(error.clone());
                            }
                            None => c.refusal = Some((error.clone(), false)),
                        },
                    }
                    cx.notify();
                });
                if store.read(cx).epoch != epoch || !store.read(cx).tasks.contains_key(&id) {
                    return;
                }
                match out {
                    Ok(_) => {
                        // Défini : le message suivant redevient ordinaire, le texte montré part du brouillon.
                        DraftsStore::global(cx).update(cx, |drafts, cx| {
                            let mut draft = drafts.draft(&id);
                            if draft.text == text && drafts.edit_revision(&id) == revision {
                                drafts.set_goal_mode(&id, false, cx);
                                draft.text.clear();
                                drafts.set_draft(&id, draft, cx);
                            }
                        });
                    }
                    Err(error) if shown.is_err() => {
                        toast(cx, error, Tone::Error, Default::default());
                    }
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    /// `harness_goal_set` ne porte que l'objectif, ses contrôles et ses limites : pièces jointes,
    /// notes de revue, extraits et références du brouillon seraient perdus, puis joints au
    /// message suivant sans rapport. Rien ne part, l'explication dit comment les envoyer.
    fn goal_context_refusal(&self, cx: &mut App) -> Option<String> {
        if let Some(reason) = AgentsStore::global(cx).read(cx).goal_plan_refusal(&self.task_id) {
            return Some(reason.to_string());
        }
        let context = self.attach.read(cx).has_files(cx) || self.excerpt_count(cx) > 0;
        context.then(|| {
            tr(
                "A goal can't carry attachments, review notes or excerpts. Send them in a separate message first, or remove them, then set the goal.",
                "Un objectif ne peut pas porter de pièces jointes, notes de revue ou extraits. Envoie-les d’abord dans un message séparé, ou retire-les, puis définis l’objectif.",
            )
            .to_string()
        })
    }

    /// Envoie `outgoing` à la place du texte du champ. Le champ et le brouillon se vident dans la
    /// même frame : le message est déjà gardé dans la file et affiché dans le fil.
    fn send(&mut self, outgoing: String, confirm_goal: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.send_with_action(outgoing, confirm_goal, None, window, cx);
    }

    fn send_with_action(
        &mut self,
        outgoing: String,
        confirm_goal: bool,
        interrupt: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Une confirmation ou une relecture différée n’a pas reçu l’accord de repartir sans contexte.
        if self.fresh_shown.is_some() || self.fresh_state(cx).is_some()
            || matches!(session_command(&self.text(cx)), Some((CommandId::Clear, _)))
        {
            return self.refuse_fresh(cx);
        }
        // Un brouillon gardé a pu rejoindre le champ pendant la confirmation de l'objectif.
        if self.editing.is_some() || self.reading.is_some() || self.held_for_review(cx)
            || self.goal_mode(cx) && !inser_agents::thread::goals::is_goal_command(&outgoing)
        {
            return;
        }
        let files = self.attach.read(cx).files(cx);
        let (choice, fast) = self.choice(cx);
        let store = AgentsStore::global(cx);
        if (store.read(cx).text_only() && !files.is_empty()) || (store.read(cx).is_bash() && confirm_goal) {
            if confirm_goal {
                self.refusal = Some((bash_goal_unavailable().into(), false));
            }
            cx.notify();
            return;
        }
        let id = self.task_id.clone();
        let mode = session_mode(store.read(cx), &id, &choice);
        if mode.mode.is_none() && mode.notice.is_some() {
            cx.notify();
            return;
        }
        // Le protocole ou le catalogue peut avoir changé pendant la confirmation de l'objectif.
        if confirm_goal {
            let offered = store.read(cx).goal_protocol.unwrap_or(0) >= 1;
            let options = GoalSendOptions { goal_mode: false, plan: mode.mode == Some(PermissionMode::Plan), offered };
            if let GoalSend::Refused { reason, message } = goal_send(&outgoing, options) {
                self.refusal = Some((message.into(), reason == Refusal::Unavailable));
                cx.notify();
                return;
            }
        }
        // Les extraits du brouillon partent après le texte, à l'identique de leur aperçu ;
        // illisibles ou préparés sous un autre profil, rien ne part.
        // Notes de revue (US10) : vérifiées sur le diff de session présent juste avant l'envoi ;
        // une note détachée ou un diff illisible arrêtent tout, rien n'est retiré du brouillon.
        // Chaque référence (US08) est ensuite relue : source révoquée, changée ou sans accord
        // valable, rien ne part.
        let profile = current_profile(cx);
        // Les notes d'une portée se relisent d'abord, sur le disque : l'envoi reprend ensuite.
        if let Some((version, shown)) = DraftsStore::global(cx).read(cx).shown_notes(&id) {
            return self.read_notes_then_send((outgoing, confirm_goal, interrupt), version, shown, window, cx);
        }
        let session = notes::session_changes(store.read(cx), &id).cloned();
        let outgoing = match DraftsStore::global(cx)
            .update(cx, |d, cx| d.check_notes(&id, &profile, session.as_ref(), cx))
            .and_then(|()| super::references::outgoing_checked(&id, &outgoing, cx))
        {
            Ok(text) => text,
            Err(refusal) => {
                self.refuse_pieces(refusal);
                cx.notify();
                return;
            }
        };
        let message = ComposedMessage {
            text: outgoing,
            files,
            mode: mode.mode,
            choice: TurnChoice { model: choice.model, effort: choice.effort, fast: Some(fast) },
        };
        // Écrit dans le stockage local avant tout appel ; `false` : rien n'est parti, le texte reste.
        if store.update(cx, |s, cx| s.queue_checked_draft(&id, message, interrupt, cx)) {
            if confirm_goal {
                store.update(cx, |s, cx| s.confirm_goal(&id, cx));
            }
            // Une préférence devenue incompatible ne doit pas revenir après un autre changement
            // de modèle alors que l'utilisateur vient d'envoyer en lecture seule.
            if mode.notice.is_some() && mode.mode == Some(PermissionMode::Plan) {
                store.update(cx, |s, cx| s.choose_mode(&id, PermissionMode::Plan, cx));
            }
            // Un objectif posé : le message suivant redevient ordinaire.
            self.set_goal_mode(false, cx);
            let key = self.task_id.clone();
            DraftsStore::global(cx).update(cx, |d, cx| {
                d.set_draft(&key, empty_draft(), cx);
                // Partis avec le message : ils ne reviennent pas au brouillon.
                d.clear_excerpts(&key, cx);
            });
            // Le brouillon est parti : une prise encore ouverte devra reconfirmer sa destination.
            self.sync_capture(cx);
            self.editing = None;
            self.set_text("", Some(0), window, cx);
        }
        cx.notify();
    }

    /// Montre le refus des pièces du brouillon.
    fn refuse_pieces(&mut self, refusal: ExcerptRefusal) {
        self.refusal = Some((refusal.message(), false));
        self.notes_refusal = Some((refusal.message(), refusal));
    }

    /// Le refus dû aux notes suit leur état : il change avec elles, et part quand plus aucune ne le cause.
    fn follow_notes_refusal(&mut self, cx: &mut App) {
        let Some((said, refusal)) = &self.notes_refusal else { return };
        // Un autre message a pris sa place, ou il a été fermé.
        if self.refusal.as_ref().is_none_or(|(message, _)| message != said) {
            self.notes_refusal = None;
            return;
        }
        let drafts = DraftsStore::global(cx).read(cx);
        let next = match refusal {
            ExcerptRefusal::NoteDetached { .. } | ExcerptRefusal::NoteLost { .. } => drafts.detached_refusal(&self.task_id, cx),
            ExcerptRefusal::Unread { .. } | ExcerptRefusal::DiffUnavailable
                if drafts.excerpt_set(&self.task_id).is_none_or(|set| set.notes().next().is_none()) => None,
            _ => return,
        };
        match next {
            Some(next) => self.refuse_pieces(next),
            None => (self.refusal, self.notes_refusal) = (None, None),
        }
    }

    /// Relit les lignes des notes `shown`, puis reprend l'envoi `sending`. Des lignes changées, ou une
    /// relecture sans réponse, l'arrêtent et le disent ; un message retouché entre-temps attend un
    /// nouvel envoi.
    fn read_notes_then_send(
        &mut self,
        sending: (String, bool, Option<u32>),
        version: u64,
        shown: Vec<notes::ReviewNote>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refusal = None;
        let scope = DraftScope { profile: current_profile(cx), task: self.task_id.clone() };
        let typed = self.text(cx);
        let read = notes::shown::read_again(&scope.task, shown, cx);
        self.reading = Some(cx.spawn_in(window, async move |this, cx| {
            // Une lecture qui dure se dit ; une courte ne fait pas clignoter l'avis.
            let slow = cx.background_executor().timer(NOTES_READ_NOTICE);
            let read = match futures::future::select(read, slow).await {
                futures::future::Either::Left((read, _)) => read,
                futures::future::Either::Right((_, read)) => {
                    let _ = this.update(cx, |c, cx| {
                        c.refusal = Some((tr("Checking the lines of your comments…", "Vérification des lignes de tes commentaires…").into(), false));
                        cx.notify();
                    });
                    read.await
                }
            };
            let _ = this.update_in(cx, |c, window, cx| {
                c.reading = None;
                c.refusal = None;
                cx.notify();
                let checked = DraftsStore::global(cx).update(cx, |d, cx| d.apply_reading(&scope, version, read, cx));
                if c.task_id != scope.task {
                    // Le champ montre une autre session : le brouillon attend dans la sienne.
                } else if let Err(refusal) = checked {
                    c.refuse_pieces(refusal);
                } else if c.text(cx) != typed {
                    let changed = tr("The message changed while its comments were checked. Send it again.", "Le message a changé pendant la vérification de ses commentaires. Renvoie-le.");
                    c.refusal = Some((changed.into(), false));
                } else {
                    let (outgoing, confirm_goal, interrupt) = sending;
                    c.send_with_action(outgoing, confirm_goal, interrupt, window, cx);
                }
                DraftsStore::global(cx).update(cx, |d, _| d.end_reading(&scope.task));
            });
        }));
        cx.notify();
    }

    /// Un brouillon gardé vient d'être joint au champ : cet envoi s'arrête une fois sur l'avis, le
    /// suivant (nouvelle action) part. Rien de récupéré ne part sans avoir été montré.
    fn held_for_review(&mut self, cx: &mut Context<Self>) -> bool {
        let key = self.task_id.clone();
        let Some(notice) = DraftsStore::global(cx).update(cx, |d, cx| d.send_notice(&key, cx)) else {
            return false;
        };
        self.refusal = Some((notice.into(), false));
        cx.notify();
        true
    }

    fn stop(&mut self, source: &'static str, cx: &mut Context<Self>) {
        let store = AgentsStore::global(cx);
        if self.stopping && store.read(cx).stopping_turn(&self.task_id) {
            return;
        }
        // Le journal Bash date le signal sans connaître le geste. En développement,
        // rapprocher les deux horodatages sans consigner le projet ni la consigne.
        if cfg!(debug_assertions) && store.read(cx).is_bash() {
            println!("[inser] bash stop requested ts_ms={} source={source} approval_pending={}", inser_agents::now_ms(), self.asking);
        }
        self.stopping = true;
        let id = self.task_id.clone();
        store.update(cx, |s, cx| s.stop(&id, cx)).detach();
        self._stop_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STOP_PENDING_MAX).await;
            let _ = this.update(cx, |this, cx| {
                this.stopping = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn on_enter(&mut self, _: &ComposerEnter, window: &mut Window, cx: &mut Context<Self>) {
        if self.dismiss_saved(cx) { return }
        // La liste `@` ou `/` ouverte prend ses touches d'abord.
        if self.mention_key("enter", window, cx) {
            return;
        }
        self.submit(window, cx);
    }

    fn clear_queue_selection(&self, cx: &mut Context<Self>) -> bool {
        self.queue_selected.update(cx, |sel, cx| {
            let had = sel.take().is_some();
            if had { cx.notify(); }
            had
        })
    }

    fn queue_key(&self, key: &str, cx: &mut Context<Self>) -> bool {
        if key != "up" && self.queue_selected.read(cx).is_none() {
            return false;
        }
        if self.goal_mode(cx) || !self.text(cx).is_empty() || !self.attach.read(cx).files(cx).is_empty() {
            self.clear_queue_selection(cx);
            return false;
        }
        let store = AgentsStore::global(cx);
        let ids: Vec<_> = store.read(cx).queues.get(&self.task_id).into_iter()
            .flat_map(|q| &q.items)
            .filter(|m| m.state == inser_agents::compose::queue::QueueState::Waiting)
            .map(|m| m.id.as_str()).collect();
        let selected = self.queue_selected.read(cx).clone();
        let at = selected.as_deref().and_then(|id| ids.iter().position(|&x| x == id));
        if key == "right" {
            let edit = at.map(|i| ids[i].to_owned());
            self.clear_queue_selection(cx);
            if let Some(id) = edit {
                store.update(cx, |s, cx| s.edit_queued(&self.task_id, &id, cx));
            }
            return selected.is_some();
        }
        let next = queue_step(ids.len(), at, key == "up");
        if next.is_none() && selected.is_none() { return false; }
        let value = next.map(|i| ids[i].to_owned());
        self.queue_selected.update(cx, |sel, cx| { *sel = value; cx.notify(); });
        true
    }

    fn on_right(&mut self, _: &ComposerRight, _: &mut Window, cx: &mut Context<Self>) {
        if !self.queue_key("right", cx) { cx.propagate(); }
    }

    fn on_up(&mut self, _: &ComposerUp, window: &mut Window, cx: &mut Context<Self>) {
        if !self.mention_key("up", window, cx) && !self.queue_key("up", cx) {
            cx.propagate();
        }
    }

    fn on_down(&mut self, _: &ComposerDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.mention_key("down", window, cx) && !self.queue_key("down", cx) {
            cx.propagate();
        }
    }

    fn on_tab(&mut self, _: &ComposerTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.mention_key("tab", window, cx) {
            cx.propagate();
        }
    }

    pub(super) fn dismiss_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.dismiss_saved(cx) || self.mention_key("escape", window, cx) || self.clear_queue_selection(cx)
    }

    fn on_escape(&mut self, _: &ComposerEscape, window: &mut Window, cx: &mut Context<Self>) {
        // Échap est aussi le geste de macOS pour finir une dictée : l'agent continue.
        let ended = self.composition.takes_escape(&self.input, window, cx);
        if dictation::escape(&self.task_id, cx) || ended || self.dismiss_selection(window, cx) {
            return;
        }
        if self.can_stop(cx) {
            self.stop("escape", cx);
        } else {
            cx.propagate();
        }
    }

    fn on_interrupt(&mut self, _: &ComposerInterrupt, _: &mut Window, cx: &mut Context<Self>) {
        // Seul Kernel interrompt une cellule. Les deux RPC arrêtent le tour entier sous Bash,
        // qui doit donc aussi suspendre la file et afficher l'arrêt en cours.
        let store = AgentsStore::global(cx);
        if store.read(cx).tasks.get(&self.task_id).is_some_and(|t| matches!(t.state, TaskState::Starting | TaskState::Running)) {
            if store.read(cx).is_bash() {
                self.stop("shift-escape", cx);
                return;
            }
            let id = self.task_id.clone();
            store.update(cx, |s, cx| s.interrupt(&id, cx)).detach();
        } else {
            cx.propagate();
        }
    }
}

/// La flèche d'Envoyer (14 px).
const SEND_ARROW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 14 14" fill="none"><path d="M7 11.5V2.5M7 2.5L3 6.5M7 2.5L11 6.5" stroke="#000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
/// Le carré de Stop (12 px).
pub(super) const STOP_SQUARE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 12 12" fill="#000"><rect x="2" y="2" width="8" height="8" rx="1.5"/></svg>"##;

impl Focusable for Composer {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

/// Largeur de la place gardée au sélecteur de moteur et de modèle.
pub const PICKER_SKELETON: f32 = 128.0;

/// Le sélecteur de moteur et de modèle, tant que les moteurs ne sont pas lus.
pub fn picker_skeleton(cx: &App) -> gpui_kit::AnyElement {
    let th = ThreadTheme::get(cx);
    div()
        .id("composer-model-loading")
        .role(gpui_kit::Role::Label)
        .aria_label(tr("Reading engines…", "Lecture des moteurs…"))
        // La hauteur de la puce attendue : la barre du compositeur ne bouge pas à son arrivée.
        .h(th.rem(if th.studio { 1.5 } else { 1.75 }))
        .flex()
        .flex_none()
        .items_center()
        .child(inser_ui::primitives::skeleton("composer-model-skeleton", div().h(px(14.0)).w(px(PICKER_SKELETON)), cx))
        .test_support()
        .into_any_element()
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let store = AgentsStore::global(cx);
        let Some(task) = store.read(cx).tasks.get(&self.task_id).cloned() else { return div().into_any_element() };
        if let Some(reason) = store.read(cx).read_only_service() {
            let row = div().id("service-read-only").p(px(12.)).flex().flex_wrap().items_center().gap(px(6.)).child(reason);
            #[cfg(target_os = "macos")]
            let row = row.when(store.read(cx).can_take_control(), |row| row.child(
                th_text_button("service-take-control", tr("Take control", "Prendre la main"), false, &th)
                    .on_click(move |_, _, cx| AgentsStore::global(cx).update(cx, |s, cx| s.take_control(cx)).detach())
                    .test_support(),
            ));
            return row.into_any_element();
        }
        // En fenêtre basse, la saisie défile en interne avant de déloger les boutons du bas.
        let room = self.pane.unwrap_or_else(|| window.viewport_size());
        let compact = self.pane.is_some() && room.width < px(360.);
        let short = room.height < th.rem(38.0);
        let very_short = room.height < th.rem(15.);
        let relay = self.reviewing_relay();
        // Après la molette, Tab peut viser un autre contrôle de la même zone hors écran.
        // Le champ conserve le clavier pendant une réduction du volet.
        let field_room = (relay && self.input.focus_handle(cx).is_focused(window)).then_some(room);
        let reading = if relay && self.relay_focus.contains_focused(window, cx) {
            Some(true)
        } else if field_room.is_some() || (relay && self.footer_focus.contains_focused(window, cx)) {
            Some(false)
        } else {
            None
        };
        let focus = reading.and_then(|_| window.focused(cx)).map(|h| (h.downgrade(), field_room));
        if self.last_relay_focus != focus {
            self.last_relay_focus = focus;
            match reading {
                Some(true) => self.relay_scroll.scroll_to_item(0),
                Some(false) => self.relay_scroll.scroll_to_bottom(),
                None => {}
            }
        }
        let shallow = relay || (self.pane.is_some() && room.height <= th.rem(26.0));
        let queued = store.read(cx).queues.get(&self.task_id).is_some_and(|q| !q.items.is_empty());
        let max_rows = match (short, queued) {
            (true, _) if relay || (queued && very_short && self.pane.is_some()) => 1,
            (false, _) if relay => 3,
            (true, true) if room.height <= th.rem(25.0) => FIELD_ROWS.0,
            (true, false) if shallow => 3,
            (true, true) => 3,
            (true, false) => 5,
            (false, true) => 7,
            (false, false) => FIELD_ROWS.1,
        };
        let min_rows = if shallow { 1 } else { th.composer_rows() };
        if self.field_rows != (min_rows, max_rows) {
            self.field_rows = (min_rows, max_rows);
            self.input.update(cx, |input, cx| input.set_auto_grow(min_rows, max_rows, cx));
        }
        let meta = store.read(cx).meta.get(&self.task_id).cloned().unwrap_or_default();
        let engines = store.read(cx).engines.clone();
        // Le moteur du prochain message : celui choisi au compositeur, sinon celui de la session.
        let shown_engine = store.read(cx).shown_engine(&self.task_id).unwrap_or_else(|| task.engine.clone());
        let locked = engine_locked_reason(store.read(cx).engine_switch_protocol, engines.iter().find(|e| e.id == task.engine));
        let name_of = |id: &str| engines.iter().find(|e| e.id == id).map(|e| e.name.clone()).unwrap_or_else(|| id.to_string());
        // Un moteur à plusieurs comptes se nomme avec celui qui sert ; le compte se choisit avec lui.
        let accounts = account_options(store.read(cx), &switchable_engines(&engines, &task.engine));
        let account_id_of = |a: Option<&ListedAccount>| a.map(|a| a.account.id.clone());
        let shown_account = account_id_of(store.read(cx).shown_account(&self.task_id));
        let held_account = account_id_of(store.read(cx).session_account(&self.task_id));
        let side = |engine: &str, account: &Option<String>| {
            let label = accounts.iter().find(|a| a.engine == engine && Some(&a.id) == account.as_ref()).map(|a| a.label.as_str());
            label.map_or_else(|| name_of(engine), |label| format!("{} · {label}", name_of(engine)))
        };
        let engine_tip = engine_chip_tip(&side(&shown_engine, &shown_account), &side(&task.engine, &held_account), locked);
        let engine_pending = store.read(cx).pending_engine(&self.task_id).is_some();
        let turning = store.read(cx).can_stop_turn(&self.task_id);
        let (choice, fast) = self.choice(cx);
        let mode = session_mode(store.read(cx), &self.task_id, &choice);
        let bash = store.read(cx).is_bash();
        // Un avis des règles porte son geste : revenir au mode permis, ou les lire.
        let policy_action = policy_action("composer", &mode, store.read(cx), {
            let this = cx.entity();
            move |m, w, cx| {
                this.update(cx, |c, cx| {
                    c.pick_mode(m, cx);
                    c.focus(w, cx);
                    cx.notify();
                })
            }
        });
        let mode_notice = mode.notice.clone().or_else(|| {
            if !bash || !turning { return None }
            bash_mode_notice(meta.mode, mode.mode, store.read(cx).bash_npm_registry).map(SharedString::from)
        });
        let text = self.text(cx);
        let files = self.attach.read(cx).files(cx);
        let reading = self.attach.read(cx).reading();
        let text_only = store.read(cx).text_only();
        let offer = store.read(cx).quota_offers.get(&self.task_id).cloned();
        // US04 : un moteur ou un compte choisi pour le prochain message alors que des messages
        // attendent ; les deux premiers tests évitent de relire le fil à chaque image.
        let manual_relay = self.relay_preview.is_none() && {
            let s = store.read(cx);
            s.pending_engine(&self.task_id).is_some()
                && s.queues.get(&self.task_id).is_some_and(|q| !q.items.is_empty())
                && s.relay_preview(&self.task_id).is_some_and(|p| p.kind == inser_agents::store::RelayKind::Manual && !p.queue.is_empty())
        };
        let blocked_files = text_only && !files.is_empty();
        // US38 : un texte de prompt vient d'être inséré, et le brouillon n'a pas été retouché.
        let inserted = inser_agents::compose::prompts::PromptInserts::global(cx).read(cx).pending(&self.task_id, &text).cloned();
        let refused = inser_agents::review::actions::correction::PrCorrections::global(cx).read(cx).notice(&self.task_id);
        let pieces = self.excerpt_count(cx);
        let command = session_command(&text).map(|(command, _)| command);
        // Ce qui se dicte remplira le brouillon : Envoyer le termine d'abord.
        let spoken = dictation::awaited(&self.task_id, self.goal_mode(cx), cx) && !self.busy(cx) && !reading;
        let sendable = !blocked_files
            && (spoken || can_send(&text, self.goal_mode(cx), files.len() + pieces, self.busy(cx), reading))
            && (command.is_some() || mode.mode.is_some() || mode.notice.is_none());

        // Le curseur suit (flèches, clic) : la liste `@` / `/`.
        let caret = self.caret(cx);
        self.mentions.track(caret);
        self.sync_paths(&text, window, cx);
        let options = self.mention_options(cx);
        let highlighted = self.mentions.highlighted(&text, &options);
        let list_open = self.input.focus_handle(cx).is_focused(window) && self.mentions.is_open(&text, &options);
        // Le message choisi pour une citation (US08), où sélectionner le passage.
        sync_field(&mut self.quote_field, &self.task_id, window, cx);
        let quote_field = self.quote_field.as_ref().map(|(_, field)| field.clone());

        let goal = self.goal_mode(cx);
        let question = !goal && store.read(cx).question_for(&self.task_id).is_some();
        let state = if turning { TaskState::Running } else { task.state };
        let description = if question {
            tr("Reply in the thread. Draft your next message here…", "Réponds dans le fil. Ici, prépare ton prochain message…")
        } else if bash && turning && self.asking && !goal {
            tr("Respond above to continue. Esc stops this turn.", "Réponds ci-dessus pour continuer. Échap arrête ce tour.")
        } else {
            placeholder(goal, state, self.asking)
        };
        let hint = if compact { compact_placeholder(goal, state, self.asking || question) } else { description };
        if hint != self.placeholder {
            self.placeholder = hint;
            self.input.update(cx, |s, cx| s.set_placeholder(hint, window, cx));
        }

        let this = cx.entity();
        let attach = self.attach.clone();
        let dragging_bg = th.accent;

        // US29 : un objectif défini par `harness_goal_set` n'a pas de message dans le fil ; sa
        // carte se pose au-dessus du compositeur.
        let goal_env = super::rows_view::RowEnv {
            th,
            task_id: SharedString::from(self.task_id.clone()),
            open: Rc::default(),
            toggle: Rc::new(|_, _| {}),
            now: inser_agents::now_ms(),
            find: None,
        };
        let goal_dock = super::rows_view::goal_dock(&goal_env, window, cx);
        // La liste `@` / `/` flotte au-dessus du champ.
        let mentions = list_open.then(|| {
            let this = this.clone();
            let trigger = self.mentions.found(&text);
            let shown = options.clone();
            let revision = self.drafts.read(cx).edit_revision(&self.task_id);
            MentionList::new("mentions", options.clone(), highlighted, move |i, w, cx| {
                this.update(cx, |c, cx| {
                    c.mentions.track(c.caret(cx));
                    if matches!(shown.get(i), Some(MentionOption::Command(command)) if command.id.session_only())
                        && c.drafts.read(cx).edit_revision(&c.task_id) != revision
                    {
                        return;
                    }
                    if c.mentions.found(&c.text(cx)) == trigger && c.mention_options(cx).get(i) == shown.get(i) {
                        c.choose_mention(i, w, cx);
                    }
                })
            })
        });
        let field = div()
            .id("composer-field")
            // Les autres champs du formulaire (citation, objectif…) gardent leurs propres touches.
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::save_input))
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_right))
            .on_action(cx.listener(Self::on_tab))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_dictate))
            .on_action(cx.listener(Self::on_interrupt))
            // Le texte indicatif (« L'agent travaille… Entrée met en file ») est aussi la
            // description du champ, pour qui ne voit pas le champ vide.
            .role(gpui_kit::Role::Group)
            .aria_label(tr("Composer", "Compositeur"))
            .aria_description(description)
            .th_role(typography::composer(cx), &th)
            .text_color(th.foreground)
            .child(inser_ui::field::flush_textarea(
                Textarea::new(&self.input)
                    .appearance(false)
                    .aria_label(if self.goal_mode(cx) { tr("Goal", "Objectif à atteindre") } else { tr("Message the agent", "Message à l'agent") })
                    .on_paste({
                        let attach = attach.clone();
                        move |item, _, cx| attach.update(cx, |a, cx| a.paste(item, cx))
                    }),
                typography::composer(cx),
                cx,
            ))
            .test_support();
        let attach_menu = AttachMenu::new("composer-attach", {
            let attach = attach.clone();
            move |_, cx| Attachments::pick(&attach, cx)
        })
        // US25 : offert seulement avec un sélecteur de fenêtre installé (le « + » est déjà
        // absent en Bash texte seul).
        .when(window_capture_available(cx), |menu| {
            let this = this.clone();
            menu.on_capture(move |_, cx| this.update(cx, |c, cx| c.start_window_capture(cx)))
        });
        let picker = ModelPicker::new("composer-model", switchable_engines(&engines, &task.engine), shown_engine.clone(), &choice, {
            let (store, id) = (store.clone(), self.task_id.clone());
            move |c, _, cx| store.update(cx, |s, cx| s.choose(&id, TurnChoice { model: c.model, effort: c.effort, fast: None }, cx))
        })
        .fast(fast.is_some(), {
            let this = this.clone();
            move |on, _, cx| this.update(cx, |c, cx| c.set_fast(on, cx))
        })
        // Le moteur se change pour le prochain message, si le harness le sait.
        .when(locked.is_none(), |p| {
            let (store, id) = (store.clone(), self.task_id.clone());
            let leaving = ModelChoice { model: choice.model.clone(), effort: choice.picked_effort.clone() };
            let (account_store, account_task, account_leaving) = (store.clone(), id.clone(), leaving.clone());
            p.on_engine(move |engine, _, cx| store.update(cx, |s, cx| s.choose_engine(&id, &engine, None, leaving.clone(), cx)))
                .accounts(accounts, shown_account, move |engine, account, _, cx| {
                    account_store.update(cx, |s, cx| s.choose_engine(&account_task, &engine, Some(&account), account_leaving.clone(), cx))
                })
        })
        .engine_tip(engine_tip)
        .engine_pending(engine_pending)
        // Le moteur par son seul logo ; son nom reste dans l'aide et le libellé d'accessibilité.
        .engine_icon_only(!shown_engine.is_empty())
        .compact(compact)
        .menu(self.picker.clone());
        // Moteurs pas encore lus : la place du sélecteur, plutôt qu'un nom qui changera.
        let picker = if store.read(cx).engines_pending() { picker_skeleton(cx) } else { picker.into_any_element() };
        self.fresh_shown = self.fresh_state(cx);
        let action = if turning && self.fresh_shown != Some(FreshState::Sending) {
            self.stop_button(&th, cx)
        } else {
            self.send_button(sendable, command, &th, cx)
        };
        // Un modèle qui écoute peut recevoir le son lui-même, si l'hôte prend des fichiers.
        dictation::reads(&self.task_id, &shown_engine, choice.info.as_ref().map(|i| i.id.as_str()).filter(|_| !text_only), cx);
        let dictate = if relay { None } else { dictation_button("composer-dictate", &self.task_id, &th, window, cx) }
            .map(|b| b.on_click(cx.listener(|c, _, w, cx| { c.dictate(false, w, cx); })).test_support());
        let notice = if relay { None } else { dictation_notice(&self.task_id, &th, window, cx) };
        let fresh_notice = self.fresh_notice(room.width, th, cx);

        // La surface, comme celle de « Nouvelle session » (`quick_start`) : verre `composer-glass`
        // à 80 %, filet et reflet du haut ; les pièces jointes, le champ, puis « + » à gauche et
        // le moteur, le modèle et Envoyer ou Stop à droite (le nom du modèle se tronque).
        let (inset_x, inset_top, inset_bottom) = th.composer_inset();
        let extras = [
            ExcerptCards::new(self.task_id.clone(), self.editing.as_ref().map(|(id, _, input)| (id.clone(), input.clone())), {
                let this = this.clone();
                move |event, w, cx| this.update(cx, |c, cx| c.on_excerpt(event, w, cx))
            }).reveal_notes(self.note_reveal.clone()).into_any_element(),
            AttachmentChips::for_draft(&attach, files, reading, cx).into_any_element(),
        ];
        let (inline, above) = if relay { (None, Some(extras)) } else { (Some(extras), None) };
        let (saved_button, saved_list) = if relay { (None, None) } else { self.saved_controls(&th, cx) };
        let target = this.clone();
        let surface = div()
            .flex_none()
            .relative()
            .w_full()
            .rounded(th.composer_radius())
            .bg(alpha(th.composer_glass, 0.8))
            .border_1()
            .border_color(th.composer_outline)
            .shadow(vec![BoxShadow { color: th.composer_highlight.into(), offset: point(px(0.0), px(1.0)), blur_radius: px(0.0), spread_radius: px(0.0), inset: true }])
            .p(px(1.0))
            .child(
                div()
                    .id("composer-drop")
                    .rounded(th.composer_radius())
                    // Des fichiers glissés n'importe où sur le compositeur : la surface s'éclaire.
                    .when(!text_only, |d| d.group_drag_over::<ExternalPaths>(DROP_GROUP, move |s| s.bg(dragging_bg)))
                    .group_drag_over::<DraggedPath>(DROP_GROUP, move |s| s.bg(dragging_bg))
                    .can_drop(move |drag, window, cx| {
                        drag.downcast_ref::<DraggedPath>().is_none_or(|path| {
                            target.update(cx, |this, cx| this.accepts_path(path, window, cx))
                        })
                    })
                    .children(inline.into_iter().flatten())
                    .child(div().relative().px(px(inset_x))
                        .pt(px(if shallow { inset_top.min(10.) } else { inset_top }))
                        .pb(px(if shallow { 4. } else { inset_bottom }))
                        .children(mentions).child(field))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(th.composer_gap())
                            .px(px(8.0))
                            .pb(px(8.0))
                            .when(!text_only, |d| d.child(attach_menu))
                            .children(saved_button)
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .min_w_0()
                                    .flex_1()
                                    .items_center()
                                    .justify_end()
                                    .gap(th.composer_gap())
                                    .children(notice)
                                    // US04 : l'aperçu du changement, à côté de la puce moteur.
                                    .when(manual_relay, |d| d.child(relay_preview_chip(cx.entity().downgrade(), &th)))
                                    .child(picker)
                                    .children(dictate)
                                    .child(action),
                            ),
                    ),
            );

        // Sous la surface : mode d'autorisation, objectif, placement ; l'usage du contexte à droite.
        let subbar = div()
            .when(relay, |d| d.track_focus(&self.footer_focus))
            .flex_none()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(4.0))
            .px(px(4.0))
            .pt(px(6.0))
            .pb(px(8.0))
            .bg(th.background)
            // Barre sous le compositeur : petits boutons, 12 / 16 px.
            .th_role(typography::BUTTON_SM, &th)
            .text_color(th.muted_fg)
            .child(
                ModeChip::new(
                    "composer-mode",
                    mode.shown(),
                    choice.info.as_ref().map(|i| i.modes.clone()),
                    choice.info.as_ref().map(|i| i.name.clone()),
                    {
                        let this = this.clone();
                        move |m, w, cx| {
                            this.update(cx, |c, cx| {
                                c.pick_mode(m, cx);
                                c.focus(w, cx);
                                cx.notify();
                            })
                        }
                    },
                )
                .menu(self.mode_menu.clone())
                .held(meta.mode.filter(|m| MODES.contains(m))),
            )
            .when(self.goal_mode(cx), |d| {
                let this = this.clone();
                d.child(GoalChip::new(move |w, cx| {
                    this.update(cx, |c, cx| {
                        c.set_goal_mode(false, cx);
                        c.refusal = None;
                        c.focus(w, cx);
                        cx.notify();
                    })
                }))
            })
            .when_some(meta.placement, |d, placement| {
                let repo = store.read(cx).tasks.get(&self.task_id).map(|t| t.repo.clone()).unwrap_or_default();
                // Dans un worktree de `/wt`, la puce le nomme et y ramène.
                // La copie faite par le harness n'a pas de nom parlant : la puce dit ce qu'elle est.
                let copied = inser_agents::derive::harness_copy(&repo);
                let linked = worktree_of(&repo).map(|(_, name)| if copied.is_some() { inser_agents::derive::copy_label().into() } else { name });
                let reopens = linked.is_some() && store.read(cx).worktrees_offered(Some(&repo));
                let (icon, label): (_, SharedString) = match (placement, linked) {
                    (Placement::Worktree, _) => (Lucide::FolderGit2, "worktree".into()),
                    (Placement::Folder, Some(name)) => (if copied.is_some() { Lucide::FolderGit2 } else { Lucide::GitBranch }, name.into()),
                    (Placement::Folder, None) => (Lucide::Folder, tr("folder", "dossier").into()),
                };
                let tip: SharedString = tr_format!("Session location: {label}", "Placement de la session : {label}").into();
                let (hover, store) = (th.accent, store.clone());
                let path = SharedString::from(repo.clone());
                // Depuis une copie, « /wt » s'ouvre sur le projet dont elle vient.
                let repo = copied.unwrap_or(repo);
                // Un clic ouvre « Ajouter un projet » : le placement d'une session est figé, la
                // suite se fait dans un projet.
                d.child(
                    subchip("placement-chip", &th)
                        .role(gpui_kit::Role::Button)
                        .aria_label(tip)
                        .aria_description(if reopens { "Worktrees" } else { tr("Add project", "Ajouter un projet") })
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .when(!path.is_empty(), |d| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(path.clone(), w, cx)))
                        .on_click(move |_, _, cx| {
                            store.update(cx, |s, cx| if reopens { s.open_worktrees(repo.clone(), None, cx) } else { s.set_adding_project(true, cx) })
                        })
                        .child(Icon::new(icon).with_size(th.rem(0.875)))
                        .child(label)
                        .test_support(),
                )
            })
            // L'usage du contexte, seul tout à droite de la barre.
            .when(!self.gauge_in_header, |d| {
                d.child(div().flex().flex_1().min_w_0().justify_end().child(self.context.clone()))
            });

        let prepare_resume = self.can_prepare_resume(cx);
        // Les avis, références et pièces jointes peuvent occuper plusieurs lignes.
        // Pendant le relais, ils défilent sans repousser le champ ni la confirmation.
        let bash_edit = self.bash_goal_edit.as_ref().filter(|edit| edit.message(&text, cx).is_some());
        let notices = |d: gpui_kit::Stateful<gpui_kit::Div>| d
            .when(prepare_resume, |d| {
                let this = this.clone();
                let ring = th.ring;
                let tip = tr("Draft a follow-up message for review. Nothing is sent yet.", "Prépare un message à relire avant l’envoi.");
                d.child(div().flex().pb(px(6.)).child(
                    th_text_button("composer-prepare-resume", tr("Prepare to resume", "Préparer la reprise"), true, &th)
                        .tab_index(0)
                        .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(ring)]))
                        .aria_description(tip)
                        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip, w, cx))
                        .on_click(move |_, window, cx| this.update(cx, |c, cx| {
                            if !c.can_prepare_resume(cx) { return }
                            let draft = tr(
                                "Check what’s already done, then continue from the interrupted step.",
                                "Vérifie ce qui a déjà été fait, puis reprends à l’étape interrompue.",
                            );
                            c.set_text(draft, Some(draft.len()), window, cx);
                            c.focus(window, cx);
                        }))
                        .test_support(),
                ))
            })
            .when(blocked_files, |d| {
                d.child(
                    div()
                        .id("composer-files-notice")
                        .role(gpui_kit::Role::Label)
                        .aria_label(bash_files_notice())
                        .pb(px(6.0))
                        .text_size(th.text(size::XS))
                        .text_color(th.warning_fg)
                        .child(bash_files_notice())
                        .test_support(),
                )
            })
            .when_some(offer.filter(|_| !relay), |d, offer| d.child(quota_offer(&self.task_id, &offer, this.downgrade(), &th)))
            .when_some(inserted, |d, record| d.child(prompt_insert::prompt_insert_notice(&self.task_id, &record, &th)))
            .when_some(refused, |d, text| d.child(correction_notice::correction_notice(&self.task_id, text, &th)))
            .child(SelectionProposal::new(self.task_id.clone()))
            .child(ReferencePanel::new(self.task_id.clone(), quote_field))
            .when_some(mode_notice, |d, notice| {
                d.child(
                    div()
                        .id("composer-mode-notice")
                        .role(gpui_kit::Role::Label)
                        .aria_label(notice.clone())
                        .pb(px(6.0))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(th.text(size::XS))
                        .text_color(th.muted_fg)
                        .child(notice)
                        .children(policy_action)
                        .test_support(),
                )
            })
            .when_some(goal_dock, |d, card| d.child(div().id("composer-goal-dock").pb(px(6.0)).child(card).test_support()))
            .when_some(self.refusal.clone(), |d, (message, unavailable)| {
                let editor = this.clone();
                let this = this.clone();
                d.child(GoalRefusal::new(message, unavailable, move |_, cx| {
                    this.update(cx, |c, cx| {
                        c.refusal = None;
                        c.bash_goal_edit = None;
                        cx.notify();
                    })
                }).for_task(self.task_id.clone()).with_bash_edit(bash_edit, move |shown, w, cx| {
                    editor.update(cx, |c, cx| {
                        if c.bash_goal_edit.as_ref() != Some(shown) || c.syncing || c.busy(cx) || c.fresh_state(cx).is_some() { return; }
                        if let Some(body) = shown.message(&c.text(cx), cx) {
                            c.set_text(body, Some(body.len()), w, cx);
                            c.focus(w, cx);
                        }
                    })
                }))
            });

        div()
            .id(SharedString::from(format!("composer-{}", self.task_id)))
            .track_focus(&self.form_focus)
            .group(DROP_GROUP)
            .on_drop(cx.listener(Self::drop_path))
            // Le dépôt de fichiers vaut pour tout le formulaire (`<form onDrop>`), barre du bas comprise.
            .when(!text_only, |d| d.on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                let paths = paths.paths().to_vec();
                this.attach.update(cx, |a, cx| a.add_paths(paths, cx));
            })))
            .w_full()
            .max_w(th.rem(CONTENT_MAX_REM))
            .mx_auto()
            .map(|d| if relay { d.min_h_0().overflow_y_scroll().track_scroll(&self.relay_scroll) } else { d.flex_none() })
            .flex()
            .flex_col()
            .when_some(self.relay_preview.clone(), |d, preview| {
                // Dans un volet trop bas pour le pied fixe, laisser défiler le
                // formulaire et garder plusieurs lignes pour la relecture.
                // Au minimum une ligne de 30 points, les boutons et les marges du dialogue.
                let minimum = px(30.) + th.rem(1.75) + px(8. + 2. * (6. + 1.));
                d.child(div().id("relay-reading").track_focus(&self.relay_focus)
                    .flex().flex_col().min_h(minimum)
                    .when(very_short, |d| d.flex_none().h(room.height * 0.65))
                    .child(preview))
            })
            .map(|d| match above {
                Some(extras) => {
                    let panel = div().id("relay-notices").flex_none().max_h(th.rem(if short { 1.5 } else { 5. })).overflow_y_scroll();
                    d.child(notices(panel).children(extras))
                }
                None => notices(d),
            })
            .when_some(self.asked.clone(), |d, (message, objective)| {
                let (cancel, confirm) = (this.clone(), this.clone());
                d.child(GoalConfirm::new(
                    "goal-confirm-dialog",
                    objective,
                    move |w, cx| {
                        confirm.update(cx, |c, cx| {
                            c.asked = None;
                            c.focus(w, cx);
                            c.send(message.clone(), true, w, cx);
                        })
                    },
                    move |w, cx| {
                        cancel.update(cx, |c, cx| {
                            c.asked = None;
                            c.focus(w, cx);
                            cx.notify();
                        })
                    },
                ))
            })
            // US29 : objectif, contrôles et limites saisis puis accordés ; `harness_goal_set`.
            .when_some(self.defining.as_ref(), |d, form| {
                let (cancel, confirm) = (this.clone(), this.clone());
                d.child(
                    GoalConfirm::new(
                        "goal-confirm-dialog",
                        form.objective.clone(),
                        move |_, cx| confirm.update(cx, |c, cx| c.confirm_definition(cx)),
                        move |w, cx| {
                            cancel.update(cx, |c, cx| {
                                c.defining = None;
                                c.focus(w, cx);
                                cx.notify();
                            })
                        },
                    )
                    .fields(form.inputs.clone())
                    .session_settings(true)
                    .error(form.error.clone())
                    .busy(form.sending),
                )
            })
            .children(saved_list)
            .children(fresh_notice)
            .child(surface)
            .child(subbar)
            // La prise d'une fenêtre (US25) : un dialogue modal au-dessus du fil, vide sinon.
            .child(self.capture.clone())
            .test_support()
            .into_any_element()
    }
}

/// US04 : « Aperçu », à côté de la puce moteur, quand le moteur ou le compte choisi changerait la
/// destination des messages en file. Ouvre l'aperçu du relais ; rien ne part à l'ouverture.
fn relay_preview_chip(me: gpui_kit::WeakEntity<Composer>, th: &ThreadTheme) -> impl IntoElement {
    let tip: SharedString = tr("See what the next engine will receive", "Voir ce que recevra le prochain moteur").into();
    let ring = th.ring;
    th_text_button("composer-relay-preview", tr("Preview", "Aperçu"), false, th)
        .tab_index(0)
        .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(ring)]))
        .aria_description(tip.clone())
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
        .on_click(move |_, window, cx| {
            let _ = me.update(cx, |c, cx| c.open_relay_preview(window, cx));
        })
        .test_support()
}

/// Quota épuisé : la cause, et le bouton qui continue la session sur un autre abonnement.
fn quota_offer(task_id: &str, offer: &QuotaOffer, me: gpui_kit::WeakEntity<Composer>, th: &ThreadTheme) -> impl IntoElement {
    let dismiss = task_id.to_string();
    let ring = th.ring;
    let label = tr_format!("Continue on {}", "Continuer sur {}", offer.to.label);
    div()
        .id("quota-offer")
        .role(gpui_kit::Role::Status)
        .aria_label(offer.cause.clone())
        .mb(px(6.0))
        .flex()
        .flex_wrap()
        .min_w_0()
        .items_center()
        .gap(px(6.0))
        .px(px(4.0))
        .text_size(th.text(size::XS))
        .text_color(th.warning_fg)
        .child(div().flex_none().child(Icon::new(Lucide::CircleAlert).with_size(th.rem(0.875))))
        .child(div().min_w_0().flex_1().child(offer.cause.clone()))
        .child(
            th_text_button("quota-offer-accept", label, true, th)
                .tab_index(0)
                .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(ring)]))
                // US04 : plus d'acceptation directe ; l'aperçu montre messages, limite et destination,
                // puis confirme lui-même sur l'état relu.
                .on_click(move |_, window, cx| {
                    let _ = me.update(cx, |c, cx| c.open_relay_preview(window, cx));
                })
                .test_support(),
        )
        .child(
            th_text_button("quota-offer-dismiss", tr("Dismiss", "Ignorer"), false, th)
                .on_click(move |_, _, cx| AgentsStore::global(cx).update(cx, |s, cx| s.dismiss_quota_offer(&dismiss, cx))),
        )
        .test_support()
}

impl Composer {
    fn send_button(&self, enabled: bool, command: Option<CommandId>, th: &ThreadTheme, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let busy = self.busy(cx);
        let fresh = self.fresh_shown;
        let revision = self.drafts.read(cx).edit_revision(&self.task_id);
        let epoch = self.epoch;
        let label: SharedString = match command {
            _ if busy => tr("Sending message", "Envoi du message"),
            _ if fresh == Some(FreshState::Uncertain) => tr("Retry the same message (Enter)", "Réessayer le même message (Entrée)"),
            _ if fresh.is_some() => tr("Send without previous messages (Enter)", "Envoyer sans les anciens messages (Entrée)"),
            Some(CommandId::Fork) => tr("Fork from the last reply (Enter)", "Partir de la dernière réponse (Entrée)"),
            Some(CommandId::Clear) => tr("Start with fresh context (Enter)", "Repartir sans les anciens messages (Entrée)"),
            Some(CommandId::Side | CommandId::Btw) => tr("Open side chat (Enter)", "Ouvrir le chat latéral (Entrée)"),
            _ => tr("Send (Enter)", "Envoyer (Entrée)"),
        }.into();
        let (bg, fg) = if enabled { (th.message_action, th.message_action_fg) } else { (alpha(th.foreground, 0.12), th.muted_fg) };
        let hover = mix_hover(th);
        let icon = if busy {
            inser_ui::primitives::spin(Icon::new(Lucide::LoaderCircle).with_size(th.rem(0.875)), Duration::from_secs(1)).into_any_element()
        } else if let Some(command) = command.filter(|_| fresh.is_none()) {
            Icon::new(super::mentions::command_icon(command)).with_size(px(14.0)).into_any_element()
        } else {
            Icon::default().data(SEND_ARROW.as_bytes()).with_size(px(14.0)).into_any_element()
        };
        div()
            .id("composer-send")
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .flex()
            .flex_none()
            .size(th.composer_action())
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(bg)
            .text_color(fg)
            .when(enabled, |d| {
                d.cursor_pointer().when(!th.studio, |d| d.shadow(vec![BoxShadow {
                    color: alpha(th.message_action, 0.24).into(),
                    offset: point(px(0.0), px(1.0)),
                    blur_radius: px(2.0),
                    spread_radius: px(0.0),
                    inset: false,
                }]))
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(move |this, _, w, cx| {
                    if epoch == this.epoch && this.fresh_state(cx) == fresh
                        && revision == this.drafts.read(cx).edit_revision(&this.task_id)
                    {
                        this.submit(w, cx);
                    }
                }))
            })
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
            .child(icon)
            .into_any_element()
    }

    fn stop_button(&self, th: &ThreadTheme, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let stopping = self.stopping;
        let label: SharedString = if stopping {
            tr("Stopping…", "Arrêt en cours…").into()
        } else if AgentsStore::global(cx).read(cx).is_bash() {
            tr(
                "Stop this Bash turn (Esc or Shift+Esc) and keep the session open.",
                "Arrêter ce tour Bash (Échap ou Maj+Échap) et garder la session ouverte.",
            ).into()
        } else {
            tr(
                "Stop this turn (Esc) and keep the session open.\nShift+Esc interrupts only the current cell and continues the turn.",
                "Arrêter le tour (Échap) : la session reste ouverte.\nMaj+Échap : interrompre seulement la cellule en cours, le tour continue.",
            ).into()
        };
        // Studio : arrêter un tour n'a rien de destructeur, le bouton reste dans le ton de la barre.
        let (rest, hover, mark) = if th.studio {
            (alpha(th.foreground, 0.08), alpha(th.foreground, 0.14), th.foreground)
        } else {
            (alpha(th.destructive, 0.9), th.destructive, th.message_action_fg)
        };
        div()
            .id("composer-stop")
            .role(gpui_kit::Role::Button)
            // L'info-bulle (deux phrases) est trop longue pour un nom : elle sert de description.
            .aria_label(if stopping { tr("Stopping…", "Arrêt en cours…") } else { tr("Stop turn", "Arrêter le tour") })
            .aria_description(label.clone())
            .flex()
            .flex_none()
            .size(th.composer_action())
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(rest)
            .text_color(mark)
            .when(stopping, |d| d.opacity(0.64))
            .when(!stopping, |d| d.cursor_pointer().hover(move |s| s.bg(hover)).on_click(cx.listener(|this, _, _, cx| this.stop("button", cx))))
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
            .child(Icon::default().data(STOP_SQUARE.as_bytes()).with_size(px(12.0)))
            .test_support()
            .into_any_element()
    }
}

/// Survol d'Envoyer : l'action à 90 % sur le fond du fil.
fn mix_hover(th: &ThreadTheme) -> gpui_kit::Rgba {
    inser_ui::tokens::mix(th.message_action, 0.9, th.background)
}

fn queue_step(len: usize, at: Option<usize>, up: bool) -> Option<usize> {
    if up {
        len.checked_sub(1).map(|last| at.map_or(last, |i| i.saturating_sub(1)))
    } else {
        at.map(|i| i + 1).filter(|&i| i < len)
    }
}

// US29 : objectif borné défini par `harness_goal_set` et sa carte, sur le double hors ligne.
#[cfg(test)]
mod goal_tests;

// US47 : demande transmise par un lecteur de document.
#[cfg(test)]
mod handoff_tests;

#[cfg(test)]
mod card_tests;

#[cfg(test)]
mod dictation_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AnyWindowHandle, TestAppContext, test::TestWindowExt as _};
    use inser_agents::compose::drafts::{Draft, recovered_notice};

    pub(super) fn setup_composer(cx: &mut TestAppContext) -> Entity<DraftsStore> {
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::persist::{Storage, set_storage};

        cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.tasks.insert("a".into(), serde_json::from_value(serde_json::json!({
                    "taskId": "a", "repo": "/r", "engine": "codex", "state": "running"
                })).unwrap());
                s.models.insert("codex".into(), vec![]);
                s
            });
            AgentsStore::set_global(cx, store);
            DraftsStore::global(cx)
        })
    }

    fn open_composer(cx: &mut App) -> (AnyWindowHandle, Entity<Composer>) {
        gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap()
    }

    #[gpui_kit::test]
    fn dev_ins_271_retirer_goal_du_fil_ne_fait_que_modifier_le_texte(cx: &mut TestAppContext) {
        let drafts = setup_composer(cx);
        let store = cx.update(AgentsStore::global);
        store.update(cx, |s, _| {
            s.bash = true;
            s.bash_composer = true;
        });
        let file = inser_agents::compose::attachments::draft_file("note.txt", b"MENTHE");
        let body = "Vérifie @src/main.rs\n\nGarde les accents et l’indentation.\n  FIN\n";
        let original = Draft { text: format!("/goal {body}"), files: vec![file.clone()] };
        drafts.update(cx, |d, cx| d.set_draft("a", original.clone(), cx));
        let (window, composer) = cx.update(open_composer);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("goal-remove-command").is_none());
            composer.update(cx, |c, cx| c.submit(w, cx));
            w.render_frame(cx);
            assert_eq!(w.find("goal-refusal").label(), Some(bash_goal_unavailable()));
            assert_eq!(drafts.read(cx).draft("a"), original);
            assert!(w.try_find("goal-open-flags").is_none());
            assert_eq!(w.find("goal-remove-command").label(), Some("Remove /goal"));
            w.click("goal-remove-command", cx);
            w.render_frame(cx);
            assert_eq!(composer.read(cx).text(cx), body);
            assert_eq!(drafts.read(cx).draft("a"), Draft { text: body.into(), files: vec![file] });
            assert!(w.try_find("goal-refusal").is_none());
            assert!(composer.focus_handle(cx).is_focused(w));
            assert!(store.read(cx).is_bash());
            assert!(store.read(cx).queues.is_empty());
        }).unwrap();
    }

    #[gpui_kit::test]
    fn dev_ins_271_pas_de_retrait_sur_un_autre_brouillon_ou_hote(cx: &mut TestAppContext) {
        use inser_core::i18n::{Language, with_language};
        let drafts = setup_composer(cx);
        let store = cx.update(AgentsStore::global);
        store.update(cx, |s, _| s.bash = true);
        let (window, composer) = cx.update(open_composer);
        let original = "/goal Garde @src/été.rs";
        cx.update_window(window, |_, w, cx| with_language(Language::French, || {
            composer.update(cx, |c, cx| {
                c.set_text(original, Some(original.len()), w, cx);
                c.submit(w, cx);
            });
            w.render_frame(cx);
            assert_eq!(w.find("goal-remove-command").label(), Some("Retirer /goal"));
            let shown = composer.read(cx).bash_goal_edit.clone().unwrap();
            assert_eq!(shown.message(original, cx), Some("Garde @src/été.rs"));
            assert_eq!(shown.message("/goal Autre", cx), None);

            // Une autre fenêtre retire le texte, puis le remet à l’identique.
            drafts.update(cx, |d, cx| {
                d.set_draft("a", Draft::text("autre"), cx);
                d.set_draft("a", Draft::text(original), cx);
            });
            assert_eq!(shown.message(original, cx), None);
            w.render_frame(cx);
            assert!(w.try_find("goal-remove-command").is_none());
            composer.update(cx, |c, cx| c.submit(w, cx));
            let current = composer.read(cx).bash_goal_edit.clone().unwrap();
            store.update(cx, |s, _| s.bash = false);
            assert_eq!(current.message(original, cx), None);
            store.update(cx, |s, _| { s.bash = true; s.epoch += 1; });
            assert_eq!(current.message(original, cx), None);
            assert_eq!(drafts.read(cx).draft("a").text, original);
            assert!(store.read(cx).queues.is_empty());
        })).unwrap();
    }

    #[gpui_kit::test]
    async fn dev_ins_223_enregistrer_dans_le_champ_met_de_cote_sans_envoi(cx: &mut TestAppContext) {
        use inser_agents::compose::queue::{Hold, NewMessage, SessionQueue, enqueue};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_ui::actions::Save;
        let drafts = setup_composer(cx);
        let mock = MockHarness::new(MockOptions::instant());
        let saves = Rc::new(std::cell::Cell::new(0));
        let store = cx.update(|cx| {
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            let save = inser_ui::keys::binding("ctrl-s", Save, None, cx);
            cx.bind_keys([save]);
            let saves = saves.clone();
            cx.on_action(move |_: &Save, _| saves.set(saves.get() + 1));
            AgentsStore::global(cx)
        });
        let connected = store.update(cx, |s, cx| s.connect(cx));
        cx.run_until_parked();
        connected.await;
        let queue = enqueue(&SessionQueue { hold: Some(Hold::Stopped), ..Default::default() }, NewMessage {
            id:"en-file".into(), task_id:"a".into(), text:"ABRICOT".into(), files:vec![], bash:false,
            mode:None, model:None, effort:None, fast:None, engine:Some("codex".into()),
            after_stop:false, confirmed_to:None, origin:None, attended:true,
        }, false);
        store.update(cx, |s, _| {
            s.tasks.insert("a".into(), serde_json::from_value(serde_json::json!({
                "taskId":"a","repo":"/test","engine":"codex","state":"idle"
            })).unwrap());
            s.models.insert("codex".into(), vec![]);
            s.queues.insert("a".into(), queue.clone());
            assert!(s.saved_draft_scope("a").is_some());
        });
        mock.clear_calls();
        let (window, composer) = cx.update(open_composer);
        for text in ["ABRICOT", "ANANAS"] {
            cx.update_window(window, |_, w, cx| {
                w.focus(&composer.focus_handle(cx), cx);
                w.render_frame(cx);
                w.input(text, cx);
            }).unwrap();
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.press(if cfg!(target_os = "macos") { "cmd-s" } else { "ctrl-s" }, cx);
            }).unwrap();
            cx.run_until_parked();
            assert_eq!(saves.get(), 0, "la sauvegarde de l’éditeur ne reçoit aucune action");
            let last = cx.update(|cx| inser_agents::toasts::ToastsStore::global(cx).read(cx).stack.items.last().map(|t| t.text.clone()));
            assert_eq!(drafts.read_with(cx, |d, _| d.draft("a").text), "", "{last:?}");
        }
        cx.update_window(window, |_, w, _| w.remove_window()).unwrap();
        drafts.update(cx, |d, cx| { d.reset(cx); d.load(cx); });
        let (window, composer) = cx.update(open_composer);
        cx.update_window(window, |_, w, cx| {
            w.focus(&composer.focus_handle(cx), cx);
            w.render_frame(cx);
            w.input("PRUNE", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("composer-saved", cx);
            w.render_frame(cx);
            w.click("saved-draft-restore-0", cx);
            w.render_frame(cx);
            assert_eq!(drafts.read(cx).draft("a").text, "PRUNE");
            w.click("saved-draft-swap", cx);
        }).unwrap();
        cx.run_until_parked();
        assert_eq!(composer.read_with(cx, |c, cx| c.text(cx)), "ANANAS");
        assert_eq!(store.read_with(cx, |s, _| s.queues["a"].clone()), queue);
        for method in ["harness_start","harness_send","harness_resume","harness_steer","harness_stop"] {
            assert!(mock.calls_to(method).is_empty(), "{method}");
        }
    }

    /// Le cadre du compositeur garde sa bordure au focus : le curseur seul le montre.
    #[gpui_kit::test]
    fn le_compositeur_garde_sa_bordure_au_focus(cx: &mut TestAppContext) {
        setup_composer(cx);
        let (window, composer) = cx.update(open_composer);
        cx.update_window(window, |_, w, cx| {
            composer.update(cx, |c, cx| c.focus(w, cx));
            inser_ui::assert_focus_keeps_borders!("compositeur", w, cx);
        }).unwrap();
    }

    #[gpui_kit::test]
    fn transfert_de_la_selection_unicode_et_du_curseur(cx: &mut TestAppContext) {
        let drafts = setup_composer(cx);
        let (source, old) = cx.update(open_composer);
        cx.update_window(source, |_, w, cx| {
            w.focus(&old.focus_handle(cx), cx);
            w.render_frame(cx);
            w.input("Été 🦊 déjà", cx);
        }).unwrap();
        let selected = "Été ".len().."Été 🦊".len();
        cx.update_window(source, |_, _, cx| {
            old.read(cx).input.clone().update(cx, |s, cx| {
                s.set_selected_range_with_direction(selected.clone(), true, cx);
            });
        }).unwrap();
        // Le détachement crée le nouveau champ avant de détruire celui d'origine.
        let (target, new) = cx.update(open_composer);
        drop(old);
        cx.update_window(source, |_, w, _| w.remove_window()).unwrap();
        cx.update_window(target, |_, w, cx| {
            w.focus(&new.focus_handle(cx), cx);
            w.render_frame(cx);
            let input = new.read(cx).input.read(cx);
            assert_eq!(input.selected_range(), selected);
            assert!(input.is_selection_reversed());
            w.input("à", cx);
        }).unwrap();
        cx.read(|cx| assert_eq!(drafts.read(cx).draft("a").text, "Été à déjà"));
        drop(new);
        cx.update_window(target, |_, w, _| w.remove_window()).unwrap();
        let (back, restored) = cx.update(open_composer);
        cx.update_window(back, |_, w, cx| {
            w.focus(&restored.focus_handle(cx), cx);
            w.render_frame(cx);
            assert_eq!(restored.read(cx).caret(cx), Some("Été à".len()));
            w.input("!", cx);
        }).unwrap();
        cx.read(|cx| assert_eq!(drafts.read(cx).draft("a").text, "Été à! déjà"));
    }

    #[gpui_kit::test]
    fn restauration_en_fin_de_brouillon_apres_remplacement_et_changement_de_lien(cx: &mut TestAppContext) {
        let drafts = setup_composer(cx);
        drafts.update(cx, |d, cx| {
            d.set_draft("a", Draft::text("été"), cx);
            assert!(d.flush("a", cx));
            d.reset(cx);
        });
        let (source, old) = cx.update(open_composer);
        let input = cx.read(|cx| old.read(cx).input.clone());
        cx.read(|cx| assert_eq!(old.read(cx).caret(cx), Some("été".len())));
        input.update(cx, |s, cx| s.set_selected_range(2..2, cx));
        drafts.update(cx, |d, cx| d.set_draft("a", Draft::text("suite"), cx));
        cx.read(|cx| assert_eq!(old.read(cx).caret(cx), Some("suite".len())));
        input.update(cx, |s, cx| s.set_selected_range(1..1, cx));
        drop(old);
        cx.update_window(source, |_, w, _| w.remove_window()).unwrap();
        cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| {
            s.epoch += 1;
            cx.notify();
        }));
        let (_, new) = cx.update(open_composer);
        cx.read(|cx| {
            assert_eq!(new.read(cx).text(cx), "suite");
            assert_eq!(new.read(cx).caret(cx), Some("suite".len()));
        });
        // Une reconnexion peut aussi conserver la vue déjà à l'écran.
        let input = cx.read(|cx| new.read(cx).input.clone());
        input.update(cx, |s, cx| s.set_selected_range(1..3, cx));
        cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| {
            s.epoch += 1;
            cx.notify();
        }));
        cx.read(|cx| assert_eq!(new.read(cx).caret(cx), Some("suite".len())));
    }

    // SC-007 (US07) : deux extraits ajoutés depuis la vraie vue (proposition, « Ajouter »),
    // prévisualisés puis relus après un arrêt, partent à l'identique dans un seul message ; zéro
    // ligne hors sélection, zéro pièce dans B, rien n'est renvoyé.
    #[gpui_kit::test]
    fn deux_extraits_relus_partent_a_l_identique_une_seule_fois(cx: &mut TestAppContext) {
        use super::super::excerpt_inbox::receive_selection;
        use inser_agents::harness::PermissionMode;
        use inser_ui::actions::{AddSelectionToMessage, SelectionSource};
        use inser_ui::workspace::FileKey;

        let drafts = setup_composer(cx);
        let store = cx.update(|cx| {
            let store = AgentsStore::global(cx);
            store.update(cx, |s, _| {
                s.tasks.insert("b".into(), serde_json::from_value(serde_json::json!({
                    "taskId": "b", "repo": "/r", "engine": "codex", "state": "running"
                })).unwrap());
                s.panes = vec!["a".into(), "b".into()];
                s.active = 0;
                s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
                s.rpc_protocol = Some(3);
            });
            store
        });
        drafts.update(cx, |d, _| d.save_delay = std::time::Duration::ZERO);
        let code = "fn é() {\n    let café = 1;\n    let naïve = 2;\n    déjà(café, naïve);\n}";
        let file = AddSelectionToMessage {
            source: SelectionSource::File { file: FileKey::local("/r/src/lib.rs"), root: Some(FileKey::local("/r")), remote: None, unsaved: true },
            first_line: 8,
            last_line: 12,
            columns: Some((0, 1)),
            text: code.into(),
            target: None,
        };
        let output = "error[E0425]: cannot find value `x`\n  --> src/lib.rs:10:5";
        let terminal = AddSelectionToMessage {
            source: SelectionSource::Terminal { machine: "local".into(), root: Some(FileKey::local("/r")), remote: None, cwd: None, title: None, command: None },
            first_line: 40,
            last_line: 41,
            columns: None,
            text: output.into(),
            target: None,
        };
        let (window, composer) = cx.update(open_composer);
        for action in [file, terminal] {
            cx.update(|cx| receive_selection(&action, cx));
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.click("proposal-add", cx);
            }).unwrap();
        }
        let pieces = |cx: &mut TestAppContext, task: &str| drafts.read_with(cx, |d, _| d.excerpt_set(task).map_or(0, |s| s.pieces.len()));
        assert_eq!((pieces(cx, "a"), pieces(cx, "b")), (2, 0));
        let previewed = drafts.update(cx, |d, cx| d.outgoing("a", "kernel", "Voici le défaut", cx)).unwrap();
        // Relance : l'état en mémoire est perdu, le brouillon relu.
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
        assert_eq!(pieces(cx, "a"), 2);
        cx.update_window(window, |_, w, cx| {
            w.focus(&composer.focus_handle(cx), cx);
            w.render_frame(cx);
            w.input("Voici le défaut", cx);
            w.press("enter", cx);
        }).unwrap();
        let sent: Vec<String> = store.read_with(cx, |s, _| s.queues["a"].items.iter().map(|m| m.text.clone()).collect());
        assert_eq!(sent, std::slice::from_ref(&previewed));
        let body: Vec<&str> = previewed
            .lines()
            .skip(2)
            .filter(|l| !l.is_empty() && !l.starts_with("```") && !l.starts_with("Excerpt from") && !l.starts_with("Terminal output"))
            .collect();
        assert_eq!(body, code.lines().chain(output.lines()).collect::<Vec<_>>(), "zéro ligne hors sélection");
        assert_eq!(pieces(cx, "a"), 0, "partis avec le message");
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
        assert_eq!(pieces(cx, "a"), 0, "ne reviennent pas");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("enter", cx);
        }).unwrap();
        assert_eq!(store.read_with(cx, |s, _| s.queues["a"].items.len()), 1, "un seul envoi");
        assert!(store.read_with(cx, |s, _| s.queues.get("b").is_none_or(|q| q.items.is_empty())));
    }

    // SC-010 (US10) : deux notes sur deux fichiers du diff de session et une erreur de test. Les
    // cartes se réordonnent, se retouchent et se retirent seules (FR/EN) ; après une relance et un
    // déplacement du fichier restant, l'envoi attend le rattachement explicite ; un seul message
    // part avec exactement une note et l'extrait ; rien ne revient, rien n'est publié.
    #[gpui_kit::test]
    fn deux_notes_un_extrait_relance_rattachement_et_envoi_unique(cx: &mut TestAppContext) {
        use inser_agents::compose::excerpts::{Capture, Origin, Piece};
        use inser_agents::harness::{Changes, DiffKind, DiffLine, FileChange, FileStatus, PermissionMode};
        use inser_agents::store::{ChangesSlot, HarnessLink};
        use inser_core::i18n::{Language, with_language};

        const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        const HEAD: &str = "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        const MOVED: &str = "2222222ccccccccccccccccccccccccccccccccc";
        let output = "error[E0425]: cannot find value `x`\n  --> src/lib.rs:10:5";
        let line = |kind, a: Option<i64>, b: Option<i64>, text: String| DiffLine { kind, a, b, text };
        let file_a = || {
            let mut lines = vec![line(DiffKind::Context, Some(7), Some(7), "c7".into())];
            lines.extend((1..=5).map(|k| line(DiffKind::Add, None, Some(7 + k), format!("ajout {k}"))));
            FileChange { path: "src/a.rs".into(), old_path: None, status: FileStatus::M, add: 5, del: 0, binary: false, lines }
        };
        let file_b = |shift: i64| {
            let mut lines = vec![line(DiffKind::Context, Some(19 + shift), Some(19), "c19".into())];
            lines.extend((1..=3).map(|k| line(DiffKind::Del, Some(19 + k + shift), None, format!("retrait {k}"))));
            FileChange { path: "src/b.rs".into(), old_path: None, status: FileStatus::M, add: 0, del: 3, binary: false, lines }
        };
        let changes = |head: &str, files: Vec<FileChange>| {
            let mut data: Changes = serde_json::from_value(serde_json::json!({"state": "ready", "repo": "/r", "base": BASE, "checkpoint": head})).unwrap();
            data.files = files;
            ChangesSlot::Ready { data }
        };
        let drafts = setup_composer(cx);
        let store = cx.update(|cx| {
            let store = AgentsStore::global(cx);
            store.update(cx, |s, _| {
                s.link = HarnessLink::Ready;
                s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
                s.rpc_protocol = Some(3);
                s.changes.insert("a".into(), changes(HEAD, vec![file_a(), file_b(0)]));
            });
            store
        });
        drafts.update(cx, |d, _| d.save_delay = std::time::Duration::ZERO);
        let diff = store.read_with(cx, |s, _| s.changes["a"].data().unwrap().clone());
        let scope = DraftScope { profile: "kernel".into(), task: "a".into() };
        drafts.update(cx, |d, cx| {
            d.add_note(&scope, 0, &diff, "src/a.rs", (1, 5), "Nommer mieux", cx).unwrap();
            d.add_note(&scope, 1, &diff, "src/b.rs", (3, 1), "Pourquoi retirer ?", cx).unwrap();
            let terminal = Origin::Terminal { machine: "local".into(), root: None, cwd: None, title: None, command: Some("cargo test".into()) };
            d.add_excerpt(&scope, 2, Capture { origin: terminal, first_line: 40, last_line: 41, columns: None, text: output.into() }, None, cx).unwrap();
        });
        let order = |cx: &mut TestAppContext| -> Vec<String> {
            drafts.read_with(cx, |d, _| d.excerpt_set("a").map(|s| s.pieces.iter().filter_map(|p| p.id().map(str::to_string)).collect()).unwrap_or_default())
        };
        assert_eq!(order(cx), ["n1", "n2", "e3"]);
        let (window, composer) = cx.update(open_composer);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("note-n1").label(), Some("Review note, src/a.rs, lines 8–12 (after), anchored"));
            assert_eq!(w.find("notes-private").label(), Some("Review notes are sent privately to this session’s agent. Nothing is published on GitHub."));
            assert_eq!(w.find(("note-down", 0usize)).label(), Some("Move the note on src/a.rs down"));
            assert_eq!(w.find(("note-up", 1usize)).label(), Some("Move the note on src/b.rs up"));
            assert_eq!(w.find(("note-edit", 1usize)).label(), Some("Edit the comment on src/b.rs"));
            assert_eq!(w.find(("note-remove", 0usize)).label(), Some("Remove the note on src/a.rs"));
            assert!(w.try_find(("note-up", 0usize)).is_none() && w.try_find(("note-detached", 0usize)).is_none());
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find("note-n2").label(), Some("Note de revue, src/b.rs, lignes 20 à 22 (avant), ancrée"));
                assert_eq!(w.find("notes-private").label(), Some("Les notes de revue partent en privé à l’agent de cette session. Rien n’est publié sur GitHub."));
                assert_eq!(w.find(("note-down", 0usize)).label(), Some("Descendre la note sur src/a.rs"));
                assert_eq!(w.find(("note-up", 1usize)).label(), Some("Monter la note sur src/b.rs"));
                assert_eq!(w.find(("note-edit", 1usize)).label(), Some("Modifier le commentaire sur src/b.rs"));
                assert_eq!(w.find(("note-remove", 0usize)).label(), Some("Retirer la note sur src/a.rs"));
            });
            w.render_frame(cx);
            w.click(("note-down", 0usize), cx);
        }).unwrap();
        assert_eq!(order(cx), ["n2", "n1", "e3"]);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click(("note-up", 1usize), cx);
            w.render_frame(cx);
            w.click(("note-edit", 1usize), cx);
            w.render_frame(cx);
            let input = composer.read(cx).editing.as_ref().map(|(_, _, input)| input.clone()).expect("retouche ouverte");
            assert_eq!(input.read(cx).value(), "Pourquoi retirer ?");
            input.update(cx, |s, cx| s.set_value("Pourquoi retirer ces lignes ?", w, cx));
            w.click(("note-edit-save", 1usize), cx);
            w.render_frame(cx);
            assert_eq!(w.find(("note-comment", 1usize)).label(), Some("Pourquoi retirer ces lignes ?"));
            w.click(("note-remove", 0usize), cx);
        }).unwrap();
        assert_eq!(order(cx), ["n2", "e3"], "seule la première note est retirée");
        // Relance, puis le fichier restant a bougé : nouveau point, lignes 30 à 32.
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
        assert_eq!(order(cx), ["n2", "e3"], "la note retirée ne revient pas");
        store.update(cx, |s, cx| {
            s.changes.insert("a".into(), changes(MOVED, vec![file_a(), file_b(10)]));
            cx.notify();
        });
        let refusal = |cx: &mut TestAppContext| cx.read(|cx| composer.read(cx).refusal.clone().map(|r| r.0));
        let sent = |cx: &mut TestAppContext| store.read_with(cx, |s, _| s.queues.get("a").map(|q| q.items.iter().map(|m| m.text.clone()).collect::<Vec<_>>()).unwrap_or_default());
        cx.update_window(window, |_, w, cx| {
            w.focus(&composer.focus_handle(cx), cx);
            w.render_frame(cx);
            assert_eq!(w.find(("note-detached", 0usize)).label(), Some("The session diff changed since this note. Reattach it to the new diff or remove it."));
            assert_eq!(w.find("note-n2").label(), Some("Review note, src/b.rs, lines 20–22 (before), needs reattaching"));
            w.input("Corrige", cx);
        }).unwrap();
        cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
        assert!(sent(cx).is_empty(), "rien ne part avant le rattachement");
        assert_eq!(cx.read(|cx| composer.read(cx).text(cx)), "Corrige", "le texte reste dans le champ");
        assert_eq!(refusal(cx).as_deref(), Some("The lines of a note changed. Reattach or remove it before sending."));
        assert_eq!(order(cx), ["n2", "e3"], "ni pièce ni ordre retirés");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            with_language(Language::French, || {
                w.render_frame(cx);
                assert_eq!(w.find(("note-reattach", 0usize)).label(), Some("Rattacher à ce diff"));
            });
            w.render_frame(cx);
            assert_eq!(w.find(("note-reattach", 0usize)).label(), Some("Reattach to this diff"));
            w.click(("note-reattach", 0usize), cx);
            w.render_frame(cx);
            assert!(w.try_find(("note-detached", 0usize)).is_none());
            assert_eq!(w.find("note-n2").label(), Some("Review note, src/b.rs, lines 30–32 (before), anchored"));
            w.focus(&composer.focus_handle(cx), cx);
            w.press("enter", cx);
        }).unwrap();
        let expected = format!(
            "Corrige\n\nReview note on src/b.rs, lines 30-32 (before side of the session diff 0000000aaa..2222222ccc):\n```\nretrait 1\nretrait 2\nretrait 3\n```\nPourquoi retirer ces lignes ?\n\nTerminal output of `cargo test`, lines 40-41:\n```\n{output}\n```"
        );
        assert_eq!(sent(cx), [expected]);
        assert!(order(cx).is_empty(), "partis avec le message");
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
        assert!(order(cx).is_empty(), "ne reviennent pas");
        assert!(drafts.read_with(cx, |d, _| d.excerpt_set("a").is_none_or(|s| !s.pieces.iter().any(|p| matches!(p, Piece::Note(_))))));
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.press("enter", cx);
        }).unwrap();
        assert_eq!(sent(cx).len(), 1, "un seul envoi");
    }

    // Une note d'une autre portée que la session est relue sur le disque avant chaque envoi : ses lignes
    // changées l'arrêtent sans rien perdre, un message retouché pendant la relecture attend un nouvel
    // envoi, et « Rattacher » la remet sur ses lignes retrouvées.
    #[gpui_kit::test]
    fn note_d_une_portee_relue_avant_l_envoi(cx: &mut TestAppContext) {
        use futures::FutureExt as _;
        use futures::channel::oneshot;
        use futures::future::LocalBoxFuture;
        use inser_agents::compose::excerpts::DraftScope;
        use inser_agents::compose::notes::shown::{Anchor, Compared};
        use inser_agents::harness::{Changes, DiffKind, DiffLine, PermissionMode};
        use inser_agents::review::files::compare::{CompareSource, DiffCompare};
        use inser_agents::store::{ChangesSlot, HarnessLink};
        use inser_core::git::compare::{Bound, ChangeStatus, ComparedFile, ComparedLine, Comparison, LocalSummary, Part, Scope};

        type Asked = Rc<std::cell::RefCell<Vec<(u64, oneshot::Sender<Result<Comparison, String>>)>>>;
        /// Une comparaison locale dont le test donne la réponse.
        struct Disk(Asked);
        impl CompareSource for Disk {
            fn compare(&self, _: String, _: Scope, generation: u64, _: &App) -> LocalBoxFuture<'static, Result<Comparison, String>> {
                let (tx, rx) = oneshot::channel();
                self.0.borrow_mut().push((generation, tx));
                rx.map(|r| r.unwrap_or_else(|_| Err("annulé".into()))).boxed_local()
            }
        }

        let drafts = setup_composer(cx);
        let asked = Asked::default();
        let store = cx.update(|cx| {
            DiffCompare::global(cx).update(cx, |d, cx| d.set_source(Some(Rc::new(Disk(asked.clone()))), cx));
            let store = AgentsStore::global(cx);
            store.update(cx, |s, _| {
                s.link = HarnessLink::Ready;
                s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
                s.rpc_protocol = Some(3);
                let data: Changes = serde_json::from_value(serde_json::json!({"state": "ready", "repo": "/r", "base": "0000000aaa", "checkpoint": null, "files": []})).unwrap();
                s.changes.insert("a".into(), ChangesSlot::Ready { data });
            });
            store
        });
        // Ce que la comparaison trouve maintenant : `text`, à la ligne `at` de « src/a.rs ».
        let answer = |cx: &mut TestAppContext, at: u32, text: &str| {
            let (generation, tx) = asked.borrow_mut().pop().expect("une relecture");
            let bound = |label: &str| Bound { label: label.into(), oid: None, ancestor_of: None };
            let file = ComparedFile {
                part: Part::Unstaged, status: ChangeStatus::Modified, path: "src/a.rs".into(), old_path: None, binary: false, omitted: None, whole: None, repository: false,
                lines: vec![ComparedLine { old: None, new: Some(at), text: text.into() }],
            };
            let _ = tx.send(Ok(Comparison {
                repo: "/r".into(), scope: Scope::Local, generation, base: bound("HEAD"), head: bound("copie"), files: vec![file], files_omitted: 0,
                local: LocalSummary::default(), worktree_stamp: None, private: false,
            }));
            cx.run_until_parked();
        };
        let scope = DraftScope { profile: "kernel".into(), task: "a".into() };
        let anchor = Anchor { checkout: None, compared: Compared::Unstaged, repo: "/r".into(), base: String::new(), head: String::new() };
        let line = DiffLine { kind: DiffKind::Add, a: None, b: Some(5), text: "neuf".into() };
        let add = |cx: &mut TestAppContext| {
            drafts.update(cx, |d, cx| {
                let seen = d.excerpts_version("a");
                d.add_shown_note(&scope, seen, &anchor, "src/a.rs", None, std::slice::from_ref(&line), (0, 0), "Pourquoi ?", cx).unwrap();
            });
        };
        let (window, composer) = cx.update(open_composer);
        let refusal = |cx: &mut TestAppContext| cx.read(|cx| composer.read(cx).refusal.clone().map(|r| r.0));
        let sent = |cx: &mut TestAppContext| store.read_with(cx, |s, _| s.queues.get("a").map(|q| q.items.iter().map(|m| m.text.clone()).collect::<Vec<_>>()).unwrap_or_default());
        let typed = |cx: &mut TestAppContext, text: &str, enter: bool| {
            cx.update_window(window, |_, w, cx| {
                w.focus(&composer.focus_handle(cx), cx);
                w.render_frame(cx);
                w.input(text, cx);
                if enter {
                    w.press("enter", cx);
                }
            }).unwrap();
            cx.run_until_parked();
        };
        let card = |cx: &mut TestAppContext| cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            (1..=9).find_map(|n| w.try_find(SharedString::from(format!("note-n{n}"))).and_then(|e| e.label().map(str::to_string)))
        }).unwrap();
        add(cx);
        assert_eq!(card(cx).as_deref(), Some("Review note, src/a.rs, line 5 (after) · Uncommitted, anchored"));
        typed(cx, "Corrige", true);
        assert!(sent(cx).is_empty(), "rien ne part avant la relecture");
        // Une relecture qui dure se dit.
        cx.executor().advance_clock(NOTES_READ_NOTICE);
        cx.run_until_parked();
        assert_eq!(refusal(cx).as_deref(), Some("Checking the lines of your comments…"));
        // Une seconde Entrée n'en lance pas une autre.
        cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
        assert_eq!(asked.borrow().len(), 1);
        answer(cx, 5, "changé");
        assert!(sent(cx).is_empty());
        assert_eq!(refusal(cx).as_deref(), Some("The lines of a note changed. Reattach or remove it before sending."));
        assert_eq!(cx.read(|cx| composer.read(cx).text(cx)), "Corrige", "le texte reste dans le champ");
        assert_eq!(card(cx).as_deref(), Some("Review note, src/a.rs, line 5 (after) · Uncommitted, needs reattaching"));
        // Les lignes sont revenues, deux lignes plus bas.
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(("note-detached", 0usize)).label(), Some("These lines changed since this note. Reattach it or remove it."));
            w.click(("note-reattach", 0usize), cx);
        }).unwrap();
        cx.run_until_parked();
        answer(cx, 7, "neuf");
        assert_eq!(card(cx).as_deref(), Some("Review note, src/a.rs, line 7 (after) · Uncommitted, anchored"));
        // Le message change pendant la relecture : il ne part pas à moitié écrit.
        cx.update_window(window, |_, w, cx| {
            w.focus(&composer.focus_handle(cx), cx);
            w.press("enter", cx);
        }).unwrap();
        cx.run_until_parked();
        typed(cx, " vite", false);
        answer(cx, 7, "neuf");
        assert!(sent(cx).is_empty());
        assert_eq!(refusal(cx).as_deref(), Some("The message changed while its comments were checked. Send it again."));
        cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
        cx.run_until_parked();
        answer(cx, 7, "neuf");
        let text = cx.read(|cx| composer.read(cx).text(cx));
        assert_eq!(text, "", "parti");
        let block = "Review note on src/a.rs, line 7 (after side of the unstaged changes index..working tree):\n```\nneuf\n```\nPourquoi ?";
        let messages = sent(cx);
        assert_eq!(messages.len(), 1);
        assert!(messages[0].contains("Corrige") && messages[0].ends_with(block), "{messages:?}");
        assert!(drafts.read_with(cx, |d, _| d.excerpt_set("a").is_none_or(|s| s.pieces.is_empty())));
    }

    // Une remarque dont la ligne a changé n'est pas un cul-de-sac, pour les deux formats de fiche. Récrite au
    // même numéro : « Rattacher » reprend le nouveau texte, montré dans la fiche, qui part ainsi. Partie du
    // diff : la fiche le dit, garde le commentaire et n'offre plus un bouton qui échouerait. Le message
    // rouge suit ces états, et part avec la dernière remarque détachée.
    #[gpui_kit::test]
    fn une_ligne_changee_se_rattache_ou_se_dit_partie(cx: &mut TestAppContext) {
        use futures::FutureExt as _;
        use futures::future::LocalBoxFuture;
        use inser_agents::compose::notes::shown::{Anchor, Compared};
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{Changes, DiffKind, DiffLine, HarnessClient, PermissionMode, set_harness_client};
        use inser_agents::review::files::compare::{CompareSource, DiffCompare};
        use inser_agents::store::{ChangesSlot, HarnessLink};
        use inser_core::git::compare::{Bound, ChangeStatus, ComparedFile, ComparedLine, Comparison, LocalSummary, Part, Scope};
        use inser_core::i18n::{Language, with_language};

        const BASE: &str = "0000000aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        /// Le dossier et le diff de session : `text` ajouté à la ligne `at` de « src/a.rs », au point `point`.
        #[derive(Clone)]
        struct Disk(std::sync::Arc<std::sync::Mutex<(u32, &'static str, &'static str)>>);
        impl CompareSource for Disk {
            fn compare(&self, _: String, scope: Scope, generation: u64, _: &App) -> LocalBoxFuture<'static, Result<Comparison, String>> {
                let (at, text, _) = *self.0.lock().unwrap();
                let bound = |label: &str| Bound { label: label.into(), oid: None, ancestor_of: None };
                let file = ComparedFile {
                    part: Part::Unstaged, status: ChangeStatus::Modified, path: "src/a.rs".into(), old_path: None, binary: false, omitted: None, whole: None, repository: false,
                    lines: vec![ComparedLine { old: None, new: Some(at), text: text.into() }],
                };
                futures::future::ready(Ok(Comparison {
                    repo: "/r".into(), scope, generation, base: bound("HEAD"), head: bound("copie"), files: vec![file], files_omitted: 0,
                    local: LocalSummary::default(), worktree_stamp: None, private: false,
                }))
                .boxed_local()
            }
        }
        impl Disk {
            fn session(&self) -> serde_json::Value {
                let (at, text, point) = *self.0.lock().unwrap();
                serde_json::json!({"state": "ready", "repo": "/r", "base": BASE, "checkpoint": point, "files": [
                    {"path": "src/a.rs", "status": "M", "add": 1, "del": 0, "binary": false, "lines": [{"kind": "+", "a": null, "b": at, "text": text}]}]})
            }
        }

        let first = (13, "* 33", "1111111bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
        let rewritten = (13, "* 34", "2222222ccccccccccccccccccccccccccccccccc");
        let gone = (99, "autre chose", "3333333ddddddddddddddddddddddddddddddddd");
        let drafts = setup_composer(cx);
        let disk = Disk(std::sync::Arc::new(std::sync::Mutex::new(first)));
        let store = cx.update(|cx| {
            let mock = MockHarness::new(MockOptions::instant());
            let answer = disk.clone();
            mock.set_override("harness_changes", Some(std::sync::Arc::new(move |_, _| {
                let session = answer.session();
                Box::pin(async move { Ok(session) })
            })));
            set_harness_client(cx, Some(HarnessClient::new(mock)));
            DiffCompare::global(cx).update(cx, |d, cx| d.set_source(Some(Rc::new(disk.clone())), cx));
            let store = AgentsStore::global(cx);
            store.update(cx, |s, _| {
                s.link = HarnessLink::Ready;
                s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
                s.rpc_protocol = Some(3);
            });
            store
        });
        // Ce qu'un tour laisse dans le dossier, et le diff de session relu à sa fin.
        let now = |state: (u32, &'static str, &'static str), cx: &mut TestAppContext| -> Changes {
            *disk.0.lock().unwrap() = state;
            let data: Changes = serde_json::from_value(disk.session()).unwrap();
            store.update(cx, |s, cx| {
                s.changes.insert("a".into(), ChangesSlot::Ready { data: data.clone() });
                cx.notify();
            });
            cx.run_until_parked();
            data
        };
        let (window, composer) = cx.update(open_composer);
        let refusal = |cx: &mut TestAppContext| cx.read(|cx| composer.read(cx).refusal.clone().map(|r| r.0));
        let send = |text: &str, cx: &mut TestAppContext| {
            cx.update_window(window, |_, w, cx| {
                w.focus(&composer.focus_handle(cx), cx);
                w.render_frame(cx);
                w.input(text, cx);
            }).unwrap();
            cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
            cx.run_until_parked();
        };
        let click = |id: &'static str, cx: &mut TestAppContext| {
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                w.click((id, 0usize), cx);
            }).unwrap();
            cx.run_until_parked();
        };
        let label = |id: &'static str, cx: &mut TestAppContext| cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.try_find((id, 0usize)).and_then(|e| e.label().map(str::to_string))
        }).unwrap();
        let excerpt = |cx: &mut TestAppContext| drafts.read_with(cx, |d, _| d.excerpt_set("a").unwrap().notes().next().map(|n| (n.excerpt.clone(), n.comment.clone())));
        let sent = |cx: &mut TestAppContext| store.read_with(cx, |s, _| s.queues.get("a").map(|q| q.items.iter().map(|m| m.text.clone()).collect::<Vec<_>>()).unwrap_or_default());
        let changed = "The lines of a note changed. Reattach or remove it before sending.";
        let parted = "The lines of a note are no longer in the diff. Remove it, or add it to other lines, before sending.";

        // `shown` : une fiche de portée (« Uncommitted »), sinon une fiche aux bornes de la session.
        for shown in [true, false] {
            let line = DiffLine { kind: DiffKind::Add, a: None, b: Some(13), text: "* 33".into() };
            let note = |cx: &mut TestAppContext| {
                let session = now(first, cx);
                drafts.update(cx, |d, cx| {
                    let scope = DraftScope { profile: "kernel".into(), task: "a".into() };
                    let seen = d.excerpts_version("a");
                    if shown {
                        let anchor = Anchor { checkout: None, compared: Compared::Unstaged, repo: "/r".into(), base: String::new(), head: String::new() };
                        d.add_shown_note(&scope, seen, &anchor, "src/a.rs", None, std::slice::from_ref(&line), (0, 0), "Pourquoi ?", cx).unwrap();
                    } else {
                        d.add_note(&scope, seen, &session, "src/a.rs", (0, 0), "Pourquoi ?", cx).unwrap();
                    }
                });
            };
            let before = sent(cx).len();

            // La ligne a disparu : dit à l'envoi ou au clic, sans bouton ni perte.
            note(cx);
            now(gone, cx);
            send("Corrige", cx);
            if !shown {
                assert_eq!(refusal(cx).as_deref(), Some(changed));
                click("note-reattach", cx);
            }
            assert_eq!(label("note-detached", cx).as_deref(), Some("These lines are no longer in the diff. Your comment is kept: add it to other lines, or remove it."));
            assert_eq!(label("note-reattach", cx), None);
            assert_eq!(label("note-comment", cx).as_deref(), Some("Pourquoi ?"));
            assert_eq!(refusal(cx).as_deref(), Some(parted));
            assert!(cx.update(|cx| inser_agents::toasts::ToastsStore::global(cx).read(cx).items().is_empty()), "la fiche suffit");
            with_language(Language::French, || {
                assert_eq!(label("note-detached", cx).as_deref(), Some("Ces lignes ne sont plus dans le diff. Ton commentaire est gardé : refais-le sur d’autres lignes, ou retire-le."));
            });
            // Retirée : plus aucune remarque détachée, le message rouge part tout seul.
            click("note-remove", cx);
            assert_eq!(refusal(cx), None);

            // La ligne est récrite : son nouveau texte, vu dans la fiche avant l'envoi.
            note(cx);
            now(rewritten, cx);
            send("", cx);
            assert_eq!(refusal(cx).as_deref(), Some(changed));
            assert_eq!(excerpt(cx), Some(("* 33".into(), "Pourquoi ?".into())));
            click("note-reattach", cx);
            assert_eq!(excerpt(cx), Some(("* 34".into(), "Pourquoi ?".into())));
            assert_eq!((label("note-detached", cx), label("note-reattach", cx)), (None, None));
            assert_eq!(refusal(cx), None, "plus rien à rattacher");
            assert_eq!(sent(cx).len(), before, "rien n'est parti sans être vu");
            send("", cx);
            let messages = sent(cx);
            assert_eq!(messages.len(), before + 1, "{:?}", refusal(cx));
            assert!(messages[before].starts_with("Corrige") && messages[before].ends_with(":\n```\n* 34\n```\nPourquoi ?"), "{messages:?}");
        }

        // Un autre message n'est pas effacé par un changement des remarques.
        composer.update(cx, |c, _| c.refusal = Some(("Autre refus".into(), false)));
        drafts.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert_eq!(refusal(cx).as_deref(), Some("Autre refus"));
    }

    // Des fichiers gardés, illisibles au chargement, rejoignent le champ pendant la saisie : ni
    // l'envoi normal ni la confirmation d'un objectif ne les emportent sans un nouvel essai.
    #[gpui_kit::test]
    fn brouillon_recupere_se_relit_avant_l_envoi(cx: &mut TestAppContext) {
        use inser_agents::compose::drafts::DraftFile;
        use inser_agents::compose::storage::{LocalStore, StoreName, set_local_store};
        use inser_agents::harness::PermissionMode;

        let drafts = setup_composer(cx);
        let local = LocalStore::memory();
        let cached = DraftFile { name: "caché.txt".into(), size: 1, content: "data:,c".into() };
        let store = cx.update(|cx| {
            set_local_store(cx, local.clone());
            let store = AgentsStore::global(cx);
            store.update(cx, |s, _| {
                s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
                s.rpc_protocol = Some(3);
            });
            store
        });
        local.put(StoreName::Drafts, "a", &serde_json::json!({"text": "gardé", "files": []})).unwrap();
        local.put(StoreName::Drafts, "a#fichiers", &serde_json::json!([cached])).unwrap();
        local.add_transient(StoreName::Drafts, Some("a#fichiers"), "occupé");
        drafts.update(cx, |d, cx| {
            d.save_delay = std::time::Duration::ZERO;
            d.load(cx);
        });
        let (window, composer) = cx.update(open_composer);
        let refusal = |cx: &mut TestAppContext| cx.read(|cx| composer.read(cx).refusal.clone().map(|r| r.0));
        cx.update_window(window, |_, w, cx| {
            w.focus(&composer.focus_handle(cx), cx);
            w.render_frame(cx);
            w.input(" suite", cx);
        }).unwrap();
        assert!(drafts.update(cx, |d, cx| d.flush("a", cx)));
        cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
        assert_eq!(refusal(cx).as_deref(), Some(inser_agents::compose::drafts::unreadable_attachments_notice()));
        cx.read(|cx| assert!(store.read(cx).queues.get("a").is_none_or(|q| q.items.is_empty())));
        // Sans nouvelle frappe, Entrée suffit à relire les pièces redevenues accessibles.
        local.clear_transient();
        cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
        cx.run_until_parked();
        let expected = Draft { text: "gardé suite".into(), files: vec![cached.clone()] };
        cx.read(|cx| {
            assert_eq!(drafts.read(cx).draft("a"), expected);
            assert_eq!(composer.read(cx).text(cx), "gardé suite", "texte non dupliqué");
        });
        // La pièce retrouvée n'est pas envoyée sans relecture.
        assert_eq!(refusal(cx).as_deref(), Some(recovered_notice()));
        cx.read(|cx| assert!(store.read(cx).queues.get("a").is_none_or(|q| q.items.is_empty())));
        // Une nouvelle action explicite envoie le texte et les pièces jointes montrés.
        cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
        cx.read(|cx| {
            let queue = &store.read(cx).queues["a"].items;
            assert_eq!(queue.len(), 1);
            assert_eq!(queue[0].text, "gardé suite");
            assert_eq!(queue[0].files, std::slice::from_ref(&cached));
        });
        // Récupération pendant la confirmation d'un objectif : la confirmation est retenue une fois.
        local.put(StoreName::Drafts, "a#fichiers", &serde_json::json!([cached])).unwrap();
        drafts.update(cx, |d, cx| {
            d.set_draft("a", Draft::text("objectif"), cx);
            d.reset(cx);
            local.put(StoreName::Drafts, "a", &serde_json::json!({"text": "objectif", "files": []})).unwrap();
            local.add_transient(StoreName::Drafts, Some("a#fichiers"), "occupé");
            d.load(cx);
            d.set_draft("a", Draft::text("objectif mesurable"), cx);
        });
        local.clear_transient();
        assert!(drafts.update(cx, |d, cx| d.flush("a", cx)));
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            composer.update(cx, |c, cx| c.send("/goal objectif mesurable".into(), true, w, cx));
        }).unwrap();
        assert_eq!(refusal(cx).as_deref(), Some(recovered_notice()));
        cx.read(|cx| {
            assert_eq!(store.read(cx).queues["a"].items.len(), 1, "rien de plus en file");
            assert_eq!(drafts.read(cx).draft("a").files, std::slice::from_ref(&cached));
        });
    }

    #[test]
    fn fleches_de_la_file_depuis_le_brouillon_vide() {
        assert_eq!(queue_step(0, None, true), None);
        assert_eq!(queue_step(3, None, true), Some(2));
        assert_eq!(queue_step(3, Some(2), true), Some(1));
        assert_eq!(queue_step(3, Some(0), true), Some(0));
        assert_eq!(queue_step(3, Some(0), false), Some(1));
        assert_eq!(queue_step(3, Some(2), false), None);
        assert_eq!(queue_step(3, None, false), None);
    }

    #[gpui_kit::test]
    fn bash_meme_hors_ligne_garde_ses_modes_et_ignore_les_anciennes_commandes(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                s.bash = true;
                s
            });
            AgentsStore::set_global(cx, store.clone());
            assert_eq!(run_command(CommandId::Goal, cx), CommandEffect::None);
            assert_eq!(run_command(CommandId::Mcp, cx), CommandEffect::None);
            assert_eq!(run_command(CommandId::Default, cx), CommandEffect::OpenMode);
            assert!(mode_detail(PermissionMode::Full, true, false).contains("network blocked"));
            assert!(mode_detail(PermissionMode::Full, true, true).contains("HTTPS to npm only"));
            assert!(mode_detail(PermissionMode::Auto, true, true).contains("HTTPS on request"));
            assert!(mode_tip_for(None, None, true, false).starts_with("Choose permissions"));
        });
    }

    #[gpui_kit::test]
    fn sortie_de_plan_confirmee(cx: &mut gpui_kit::TestAppContext) {
        cx.update(|cx| {
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            assert_eq!(run_command(CommandId::Default, cx), CommandEffect::OpenMode);
            assert_eq!(run_command(CommandId::Plan, cx), CommandEffect::SetMode(PermissionMode::Plan));
        });
    }

    #[test]
    fn reprise_rpc4_choisir_le_moteur_avant_de_reouvrir() {
        let mut s = AgentsStore::empty();
        s.rpc_protocol = Some(4);
        let task = serde_json::from_value(serde_json::json!({
            "taskId": "a", "repo": "/projet", "state": "closed", "engine": "", "instance": "instance-1"
        })).unwrap();
        s.tasks.insert("a".into(), task);
        let choice = ModelChoiceState::default();
        assert_eq!(session_mode(&s, "a", &choice), ModeResolution::stopped(engine_required()));
        assert_eq!(engine_chip_tip("", "", None), "Choose an engine");
        s.engine_choice.insert("a".into(), inser_agents::store::EngineChoice { engine: "codex".into(), ..Default::default() });
        assert_eq!(session_mode(&s, "a", &choice), ModeResolution::default());
        assert_eq!(engine_chip_tip("Codex", "", None), "Engine: Codex on the next message");
    }

    #[test]
    fn dev_286_opencode_ancien_modele_refuse_avant_envoi_du_brouillon() {
        for bash in [true, false] {
            let mut s = AgentsStore::empty();
            s.bash = bash;
            s.bash_composer = true;
            s.tasks.insert("a".into(), serde_json::from_value(serde_json::json!({
                "taskId":"a","repo":"/projet","state":"closed","engine":"opencode","instance":"opencode"
            })).unwrap());
            let meta = s.meta.entry("a".into()).or_default();
            meta.mode = Some(PermissionMode::Auto);
            meta.model = Some("recette/qwen3-06b".into());
            let selected = s.task_choice("a");
            let mut choice = ModelChoiceState {
                model: selected.model.clone(),
                models: Some(serde_json::from_value(serde_json::json!([
                    {"id":"opencode/big-pickle","name":"Big Pickle"},
                    {"id":"orcharness-local/qwen3-06b","name":"Qwen","modes":["auto"]}
                ])).unwrap()),
                ..Default::default()
            };
            let blocked = session_mode(&s, "a", &choice);
            assert!(blocked.mode.is_none() && blocked.notice.is_some(), "bash={bash}");
            assert_eq!(s.task_choice("a"), selected);
            s.meta.get_mut("a").unwrap().model = None;
            choice.info = Some(choice.models.as_ref().unwrap()[0].clone());
            choice.model = Some("opencode/big-pickle".into());
            assert!(session_mode(&s, "a", &choice).mode.is_none(), "journal non relu");
            choice.info = Some(choice.models.as_ref().unwrap()[1].clone());
            choice.model = Some("orcharness-local/qwen3-06b".into());
            s.meta.get_mut("a").unwrap().model.clone_from(&choice.model);
            assert_eq!(session_mode(&s, "a", &choice), ModeResolution::of(PermissionMode::Auto));
        }
    }

    #[test]
    fn mode_du_prochain_message_suit_le_modele() {
        use PermissionMode::*;
        let mut s = AgentsStore::empty();
        let mut choice = ModelChoiceState::default();
        s.rpc_protocol = Some(4);
        assert_eq!(session_mode(&s, "a", &choice), ModeResolution::default());
        s.meta.entry("a".into()).or_default().mode = Some(Ask);
        assert_eq!(session_mode(&s, "a", &choice).mode, Some(Plan));
        choice.info = Some(serde_json::from_value(serde_json::json!({
            "id": "test", "name": "Test", "modes": ["auto"]
        })).expect("modèle"));
        let blocked = session_mode(&s, "a", &choice);
        assert_eq!(blocked.mode, None);
        assert!(blocked.notice.is_some());
        s.mode_choice.insert("a".into(), Auto);
        assert_eq!(session_mode(&s, "a", &choice), ModeResolution::of(Auto));
        s.mode_choice.insert("a".into(), Full);
        assert_eq!(session_mode(&s, "a", &choice).mode, None);
        choice.info = None;
        assert_eq!(session_mode(&s, "a", &choice).mode, Some(Full));
    }

    #[test]
    fn bash_affiche_le_mode_actif_et_les_droits_du_prochain_message() {
        use PermissionMode::*;
        assert_eq!(bash_mode_notice(None, Some(Full), false), None);
        assert_eq!(bash_mode_notice(Some(Auto), None, false), None);
        assert_eq!(bash_mode_notice(Some(Auto), Some(Auto), true), None);
        assert_eq!(bash_mode_notice(Some(Auto), Some(Full), false).as_deref(), Some("Auto is active. Next message in Yolo · Writes without asking, network blocked"));
        assert_eq!(bash_mode_notice(Some(Auto), Some(Full), true).as_deref(), Some("Auto is active. Next message in Yolo · Write access, HTTPS to npm only"));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(bash_mode_notice(Some(Full), Some(Auto), true).as_deref(), Some("Yolo est actif. Prochain message en Auto · Écriture, HTTPS sur demande"));
        });
    }

    /// Un mode choisi mais pas encore parti le dit, avec celui que tient la session.
    #[test]
    fn aide_du_mode_choisi_non_envoye() {
        let tip = mode_tip_for(Some(PermissionMode::Full), Some(PermissionMode::Plan), false, false);
        assert!(tip.starts_with("Permissions: Yolo on the next message (session still in Plan)"), "{tip}");
        assert_eq!(mode_tip_for(Some(PermissionMode::Auto), Some(PermissionMode::Auto), false, false), "Permissions: Auto. Edits without asking");
        assert!(mode_tip_for(None, None, false, false).contains("unknown"));
    }

    /// « le texte d'aide suit l'état de la session »
    #[test]
    fn texte_d_aide() {
        assert_eq!(placeholder(true, TaskState::Running, true), "Describe your goal and measurable outcomes…");
        assert_eq!(placeholder(false, TaskState::Closed, false), "Send a message to reopen the session…");
        assert_eq!(placeholder(false, TaskState::Failed, true), "Send a message to reopen the session…");
        assert_eq!(placeholder(false, TaskState::Idle, true), "Respond to the approval request above");
        assert_eq!(placeholder(false, TaskState::Running, false), "Agent working… Enter to queue, Esc to stop this turn");
        assert_eq!(placeholder(false, TaskState::Idle, false), "Ask the agent anything…");
    }

    /// « un objectif ne part pas sans texte ; rien ne part pendant une lecture »
    #[test]
    fn envoi_possible() {
        assert!(can_send("salut", false, 0, false, false));
        assert!(!can_send("  ", false, 0, false, false));
        assert!(can_send("", false, 1, false, false));
        assert!(!can_send("", true, 1, false, false));
        assert!(!can_send("x", false, 0, true, false));
        assert!(!can_send("x", false, 0, false, true));
    }

    #[test]
    fn modes_et_noms() {
        assert_eq!(MODES.map(mode_label), ["Auto", "Plan", "Yolo"]);
        assert_eq!(mode_info(PermissionMode::Plan), ("Read only, proposes a plan", Lucide::Eye));
    }

    /// « la puce du moteur dit pourquoi elle est figée, ou que le moteur change au prochain message »
    #[test]
    fn aide_de_la_puce_du_moteur() {
        assert_eq!(engine_chip_tip("Claude Code", "Claude Code", None), "Engine: Claude Code");
        assert_eq!(
            engine_chip_tip("Codex", "Claude Code", None),
            "Engine: Codex on the next message (session still using Claude Code)"
        );
        let update = inser_agents::store::engine_switch_update();
        assert_eq!(engine_chip_tip("Claude Code", "Claude Code", Some(update)), update);
        assert!(update.contains("update the harness") || update.contains("Update the harness"));
    }

    fn engine(id: &str) -> EngineDescriptor {
        EngineDescriptor {
            id: id.into(),
            name: id.to_uppercase(),
            logo: id.into(),
            provider: id.into(),
            provider_name: id.into(),
            accounts: false,
            mode_names: Default::default(),
            native: None,
            trial: false,
            isolation: inser_agents::harness::Isolation::Kernel,
            api_endpoints: vec![],
            api: None,
            enabled: None,
            login_methods: vec![],
        }
    }

    /// « le rail montre aussi les moteurs qui ne reprennent pas la session, avec la raison ; pas
    /// ceux à l'essai ni ceux coupés »
    #[test]
    fn moteurs_du_rail() {
        let native = EngineDescriptor { isolation: inser_agents::harness::Isolation::Native, ..engine("native") };
        let api = EngineDescriptor { api: Some(true), ..engine("api") };
        let trial = EngineDescriptor { trial: true, ..engine("trial") };
        let off = EngineDescriptor { enabled: Some(false), ..engine("off") };
        let all = vec![engine("claude"), engine("codex"), native, api, trial, off];
        let (shown, reasons) = rail_engines(&all, "claude");
        let ids: Vec<&str> = shown.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["claude", "codex", "native", "api"]);
        let blocked: Vec<&str> = reasons.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(blocked, ["native", "api"]);
        assert!(reasons[1].1.contains("API"));
        // Le moteur de la session reste au rail, même à l'essai.
        let (shown, reasons) = rail_engines(&all, "trial");
        assert!(shown.iter().any(|e| e.id == "trial"));
        assert!(!reasons.iter().any(|(id, _)| id == "trial"));
    }

    /// US38 · T191, rendu : un texte de prompt inséré dans le brouillon s'annonce comme contenu
    /// externe, pas une commande, rien n'est envoyé ; « Annuler l'insertion » rend le brouillon
    /// exact ; une retouche retire l'avis sans rien écraser ; FR et EN distincts.
    #[gpui_kit::test]
    fn texte_de_prompt_insere_annulable_sans_envoi(cx: &mut TestAppContext) {
        use inser_agents::compose::prompts::PromptInserts;
        use inser_core::i18n::{Language, with_language};

        let drafts = setup_composer(cx);
        drafts.update(cx, |d, cx| {
            d.save_delay = Duration::ZERO;
            d.set_draft("a", Draft::text("Mon brouillon"), cx);
        });
        let (window, composer) = cx.update(open_composer);
        let inserts = cx.update(PromptInserts::global);
        // Le geste « Insérer » de la page MCP, rejoué ici.
        inserts.update(cx, |i, cx| i.insert("a", "fixture", "hello", "Read oranges locally.", cx)).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(composer.read(cx).text(cx), "Mon brouillon\n\nRead oranges locally.");
            let label = w.find("prompt-insert-notice").label().map(str::to_string).unwrap_or_default();
            assert!(label.contains("fixture · hello") && label.contains("not a command") && label.contains("Nothing was sent"), "{label}");
            assert_eq!(w.find("prompt-insert-undo").label(), Some("Undo insertion"));
            w.click("prompt-insert-undo", cx);
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(composer.read(cx).text(cx), "Mon brouillon", "brouillon exact");
            assert!(w.try_find("prompt-insert-notice").is_none());
        }).unwrap();
        assert_eq!(drafts.read_with(cx, |d, _| d.draft("a").text), "Mon brouillon");
        // Nouvelle insertion, puis une frappe : l'avis part, l'annulation ne peut plus écraser.
        inserts.update(cx, |i, cx| i.insert("a", "fixture", "hello", "Read oranges locally.", cx)).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("prompt-insert-notice").is_some());
            w.focus(&composer.focus_handle(cx), cx);
            w.input("!", cx);
            w.render_frame(cx);
            assert!(w.try_find("prompt-insert-notice").is_none(), "retouché : plus d'avis");
        }).unwrap();
        assert!(!inserts.update(cx, |i, cx| i.undo("a", cx)));
        assert!(drafts.read_with(cx, |d, _| d.draft("a").text.contains("Read oranges locally.")));
        // Rien n'a été envoyé ni mis en file.
        let store = cx.update(AgentsStore::global);
        assert!(store.read_with(cx, |s, _| s.queues.get("a").is_none_or(|q| q.items.is_empty())));
        // FR / EN.
        let record = cx.update(|cx| {
            inserts.update(cx, |i, cx| {
                i.keep("a", cx);
                drafts.update(cx, |d, cx| d.set_draft("a", Draft::text(""), cx));
                i.insert("a", "fixture", "hello", "Lis.", cx).unwrap();
            });
            inserts.read(cx).pending("a", "Lis.").cloned().unwrap()
        });
        let fr = with_language(Language::French, || prompt_insert::notice_text(&record));
        let en = with_language(Language::English, || prompt_insert::notice_text(&record));
        assert!(fr.contains("pas une commande") && fr.contains("Rien n’a été envoyé"), "{fr}");
        assert_ne!(fr, en);
    }
}
