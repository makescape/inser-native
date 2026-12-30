//! Nouvelle session (`QuickStart.tsx`, AC-3.6) dans un volet ou toute la colonne :
//! « Que doit faire l'agent ? », puis au-dessus du champ la ligne qui annonce ce que fera l'envoi
//! (`new_session::announce`, d'après `harness_folder_kind`). Sans projet (le choix par défaut), la
//! session travaille dans un dossier de session du harness ; un projet se choisit dans la puce du
//! projet. À l'envoi, la session ne démarre que là où la ligne l'a annoncé. La pastille
//! « Objectif » (lot A) y vaut comme dans le compositeur : après confirmation, le départ
//! unique porte l'objectif, ses contrôles et ses limites. Un hôte plus ancien garde
//! `/goal <texte>` avec ses limites par défaut.
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié : la
//! disposition du compositeur de ChatComposer, comme `inser_agents_ui::thread::Composer`.

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, BoxShadow, Context, Entity, ExternalPaths, Focusable,
    InteractiveElement, IntoElement, ParentElement, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, img, point, px,
};
use inser_agents::model_visibility::same_engine;
use inser_agents::catalog::folder_key;
use inser_agents::compose::drafts::{DraftFile, DraftsStore, NEW_DRAFT, empty_draft};
use inser_agents::compose::mentions::{CommandState, session_command};
use inser_agents::defaults::{
    Choice, ModeResolution, Readiness, TaskDefaultsStore, account_for, initial_choice, mode_offered,
    needs_instance, offered_engines, ready_instances_of, resolve_mode, task_defaults_of, usable_engine,
};
use inser_agents::derive::{KnownRepo, place_name, repo_name, shown_project, shown_title, worktree_of};
use inser_agents::harness::{AttachmentInput, EngineDescriptor, FolderKind, FolderReason, PermissionMode, Placement, harness_client};
use inser_agents::model_choice::{ModelChoice, switch_engine};
use inser_agents::new_session::{Announce, AnnounceTone, FolderState, announce, announce_bash, oversized, placement_holds, planned, worker_worktree_issue};
use inser_agents::review::actions::correction::{Confirmed, Gate, PrCorrections, StartOptions};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::{AgentsStore, DraftSlot, EnginesRead, HarnessLink, ManagedChoice, NewTask, Standing, StartOutcome, View, link_waiting};
use inser_agents::toasts::{ToastOptions, Tone};
use inser_agents::thread::goals::{GoalDefinition, GoalRefusal as Refusal, GoalSend, GoalSendOptions, goal_send, missing_text};
use inser_agents_ui::theme::{CONTENT_MAX_REM, ThreadTheme, alpha};
use inser_agents_ui::thread::attachments::{AttachMenu, AttachmentChips, Attachments, bash_files_notice};
use inser_agents_ui::thread::composer::{
    CommandEffect, ComposerDictate, ComposerDown, ComposerEnter, ComposerEscape, ComposerTab, ComposerUp, GoalChip, ModeChip,
    bash_goal_draft_notice, open_mode_menu, policy_action, run_command, subchip,
};
use inser_agents_ui::thread::dictation::{self, dictation_button, dictation_level, dictation_notice};
use inser_agents_ui::thread::goal_confirm::{BashGoalEdit, GoalConfirm, GoalFieldInputs, GoalRefusal};
use inser_agents_ui::thread::mentions::{MentionKey, MentionList, MentionOption, Mentions, mention_sessions, options_for_harness};
use inser_agents_ui::thread::model_picker::{CatalogInstance, ModelChoiceState, ModelPicker, account_options, model_choice};
use inser_agents_ui::widgets::menu::{MenuAlign, MenuItem, MenuKey, MenuPopup, MenuState, initial_index, step_index};
use inser_core::git::worktrees;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::core::CoreHandle;
use inser_ui::primitives::{Lucide, focus_ring, kbd};
use inser_ui::typography::{self, Typography as _};

/// Ce qu'un envoi approuve : le message, ses fichiers et ses réglages, mais pas le dossier, qu'un
/// worktree change.
#[derive(Clone, PartialEq)]
struct Intended {
    start: StartOptions,
    text: String,
    files: Vec<DraftFile>,
    /// L'action de l'utilisateur, la révision du brouillon, l'abonnement et le profil.
    origin: (u64, u64, u64, String),
    model: (Option<String>, Option<String>, Option<String>),
    extras: Vec<String>,
    goal: bool,
}

/// Une création avec travailleurs relit d'abord le projet source. Une fois la copie
/// créée, l'envoi relit son propre dossier, qu'il y ait des travailleurs ou non.
struct AfterFolderRead {
    window: gpui_kit::AnyWindowHandle,
    approved: Intended,
    folder: String,
    create: Option<(String, FolderKind)>,
}

/// US14 (T072) : préremplissage d'une nouvelle session par une demande de correction.
pub(crate) mod correction;
mod continuation;
mod managed;

/// La flèche d'Envoyer (14 px), comme le compositeur.
const SEND_ARROW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 14 14" fill="none"><path d="M7 11.5V2.5M7 2.5L3 6.5M7 2.5L11 6.5" stroke="#000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

/// Où en sont les moteurs proposés à la nouvelle session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnginesShown {
    /// Le lien n'est pas prêt : la barre de titre et l'invite le disent.
    Link,
    /// Lien prêt, moteurs en cours de lecture.
    Loading,
    /// Lecture refusée ; le détail est déjà expurgé par le store.
    Failed(String),
    /// Lus, aucun proposé (voir [`EmptyRegistry`]).
    Empty(EmptyRegistry),
    Ready,
}

/// Pourquoi la liste lue ne propose aucun moteur. Réglages › Agents filtre la même liste et n'y
/// montre rien : la reprise passe par « Réessayer » et Réglages › Application (paquet du harness,
/// mise à jour, redémarrage), ou par l'installation d'un CLI pour Bash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyRegistry {
    /// Le harness ne déclare aucun moteur.
    None,
    /// Seulement des moteurs à l'essai.
    Trial,
    /// Bash : des CLI connus, aucun installé sur la machine.
    Cli,
}

/// L'état des moteurs d'après le lien et la dernière lecture : un moteur proposé suffit.
pub fn engines_shown(link: &HarnessLink, read: &EnginesRead, engines: &[EngineDescriptor]) -> EnginesShown {
    if !offered_engines(engines).is_empty() {
        return EnginesShown::Ready;
    }
    if !matches!(link, HarnessLink::Ready) {
        return EnginesShown::Link;
    }
    match read {
        EnginesRead::Pending => EnginesShown::Loading,
        EnginesRead::Failed(detail) => EnginesShown::Failed(detail.clone()),
        EnginesRead::Loaded if engines.is_empty() => EnginesShown::Empty(EmptyRegistry::None),
        // Les mêmes moteurs que `offered_engines` écarte : un CLI absent sous Bash, sinon à l'essai.
        EnginesRead::Loaded if engines.iter().any(|e| !e.trial && e.isolation == inser_agents::harness::Isolation::Bash) => {
            EnginesShown::Empty(EmptyRegistry::Cli)
        }
        EnginesRead::Loaded => EnginesShown::Empty(EmptyRegistry::Trial),
    }
}

/// La ligne qui dit pourquoi aucun moteur n'est proposé ; `None` quand il y en a, ou que le lien
/// n'est pas prêt (dit ailleurs).
pub fn engines_line(shown: &EnginesShown) -> Option<String> {
    Some(match shown {
        EnginesShown::Ready | EnginesShown::Link => return None,
        EnginesShown::Loading => tr("Reading the harness engines…", "Lecture des moteurs du harness…").into(),
        EnginesShown::Failed(detail) if detail.is_empty() => {
            tr("Couldn't read the engines. Your message is kept.", "Lecture des moteurs impossible. Ton message est conservé.").into()
        }
        EnginesShown::Failed(detail) => tr_format!(
            "Couldn't read the engines: {detail}. Your message is kept.",
            "Lecture des moteurs impossible : {detail}. Ton message est conservé."
        ),
        EnginesShown::Empty(EmptyRegistry::None) => tr(
            "The harness offers no engine. Retry, or update or reinstall the harness in Settings › Application.",
            "Le harness ne propose aucun moteur. Réessaie, ou mets à jour ou réinstalle le harness dans Réglages › Application.",
        )
        .into(),
        EnginesShown::Empty(EmptyRegistry::Trial) => tr(
            "The harness only offers trial engines. Update the harness in Settings › Application, then retry.",
            "Le harness ne propose que des moteurs à l'essai. Mets à jour le harness dans Réglages › Application, puis réessaie.",
        )
        .into(),
        EnginesShown::Empty(EmptyRegistry::Cli) => tr(
            "No engine CLI is installed where the harness runs. Install one (Codex, Claude Code…), then retry.",
            "Aucun CLI de moteur n'est installé là où tourne le harness. Installes-en un (Codex, Claude Code…), puis réessaie.",
        )
        .into(),
    })
}

/// La page des réglages qui permet de reprendre quand aucun moteur n'est proposé : celle du
/// paquet du harness (mise à jour, paquet, redémarrage). Réglages › Agents filtre la même liste
/// et n'y offre aucune action. `None` : rien à régler dans inser, seulement « Réessayer ».
pub fn engines_recovery_page(shown: &EnginesShown) -> Option<SettingsPage> {
    match shown {
        EnginesShown::Failed(_) | EnginesShown::Empty(EmptyRegistry::None | EmptyRegistry::Trial) => Some(NamedPage::Harness.into()),
        EnginesShown::Empty(EmptyRegistry::Cli) | EnginesShown::Loading | EnginesShown::Link | EnginesShown::Ready => None,
    }
}

/// Disponibilité du moteur `engine` pour le compte `account`, résolu comme le sélecteur :
/// sur les comptes qu'il propose (`session_accounts`, une fois la liste des compteurs lue) et les
/// dernières lectures des compteurs. L'envoi, l'avis et le choix d'un moteur utilisable lisent
/// tous ce même état.
pub fn readiness_in(s: &AgentsStore, engine: &EngineDescriptor, account: Option<&str>) -> Readiness {
    s.start_readiness(engine, account)
}

/// Ce que dit la page d'un moteur choisi que les réglages lus montrent inutilisable.
pub fn engine_guide(name: &str, readiness: Readiness) -> Option<String> {
    Some(match readiness {
        Readiness::Disabled => tr_format!(
            "{name} is disabled. Enable it in Settings › Agents › {name}.",
            "{name} est désactivé. Active-le dans Réglages › Agents › {name}."
        ),
        Readiness::Program => tr_format!(
            "{name} isn't installed or can't run here. Set it up in Settings › Agents › {name}.",
            "{name} n'est pas installé ou ne peut pas tourner ici. Configure-le dans Réglages › Agents › {name}."
        ),
        Readiness::SignIn => tr_format!(
            "To use {name}, choose a signed-in account or sign in from Settings › Agents › {name}.",
            "Pour utiliser {name}, choisis un compte connecté ou connecte-toi dans Réglages › Agents › {name}."
        ),
        Readiness::Pending | Readiness::Unknown | Readiness::Usable => return None,
    })
}

/// Ce que montre le champ vide : attente du harness, instance manquante, objectif, ou l'invite.
pub fn draft_placeholder(engines: &EnginesShown, link: &HarnessLink, missing_instance: Option<&str>, goal: bool) -> String {
    match engines {
        EnginesShown::Ready => {}
        EnginesShown::Link => return link_waiting(link).into(),
        EnginesShown::Loading => return tr("Reading engines…", "Lecture des moteurs…").into(),
        EnginesShown::Failed(_) => return tr("Engines unavailable", "Moteurs indisponibles").into(),
        EnginesShown::Empty(_) => return tr("No engine available", "Aucun moteur disponible").into(),
    }
    if let Some(engine) = missing_instance {
        return tr_format!(
            "No instance is ready for {engine}. Add an endpoint in Settings → Providers.",
            "Aucune instance prête pour {engine} : ajoute un point d'accès dans Réglages → Fournisseurs"
        );
    }
    if goal { tr("Describe your goal and measurable outcomes…", "Décris ton objectif et des résultats mesurables…").into() } else { tr("Ask the agent anything…", "Demande n'importe quoi à l'agent…").into() }
}

/// Les options de la puce du projet : « Sans projet », puis les dépôts connus (le projet choisi
/// s'y ajoute s'il n'y est pas). Le nom et le chemin montrés sont écrits (`shown_project`,
/// UIX-A01) ; la valeur transmise, elle, est le chemin brut.
pub fn project_options(repos: &[KnownRepo], repo: Option<&str>) -> Vec<(Option<String>, String, String)> {
    let mut out = vec![(None, tr("No project", "Sans projet").to_string(), tr("Private folder for this session", "Dossier réservé à cette session").to_string())];
    out.extend(repos.iter().map(|r| (Some(r.path.clone()), shown_project(&r.name), shown_project(&r.path))));
    if let Some(repo) = repo {
        let key = folder_key(repo);
        if let Some(option) = out.iter_mut().find(|o| o.0.as_ref().is_some_and(|p| folder_key(p) == key)) {
            // Afficher et transmettre le chemin effectivement choisi, même si sa graphie diffère.
            option.0 = Some(repo.to_string());
            option.2 = shown_project(repo);
        } else {
            out.push((Some(repo.to_string()), place_name(repo), shown_project(repo)));
        }
    }
    out
}

/// US34 : ce que la nouvelle session dit du panneau d'import, traduit au rendu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImportsNotice {
    ProfileChanged,
    DraftStarting,
}

impl ImportsNotice {
    fn label(self) -> &'static str {
        match self {
            Self::ProfileChanged => tr(
                "The profile changed: the import panel was closed. Nothing was imported or copied for the other profile.",
                "Le profil a changé : le panneau d’import a été fermé. Rien n’a été importé ni copié pour l’autre profil.",
            ),
            Self::DraftStarting => tr(
                "The excerpts are in a draft that is starting a session; open it from the session list.",
                "Les extraits sont dans un brouillon qui démarre une session ; ouvre-le depuis la liste des sessions.",
            ),
        }
    }
}

#[cfg(test)]
pub(crate) struct SondeTest(pub std::cell::RefCell<Option<futures::channel::oneshot::Receiver<inser_agents::new_session::roots::Probe>>>);
#[cfg(test)]
impl gpui_kit::Global for SondeTest {}

pub struct QuickStart {
    comparison: Option<Entity<comparison::ComparisonSheet>>,
    /// US34 : le panneau d'import, ouvert à la demande depuis le menu du projet ; il prend la
    /// place du champ, qui revient tel quel à la fermeture (Échap ou « Fermer »).
    imports: Option<(Entity<imports::ImportHistoryPanel>, Subscription)>,
    imports_focus: gpui_kit::FocusHandle,
    /// Ce qui a refermé le panneau sans action de l'utilisateur (profil changé).
    imports_notice: Option<ImportsNotice>,
    slot: DraftSlot,
    store: Entity<AgentsStore>,
    input: Entity<TextareaState>,
    composition: inser_agents_ui::thread::composition::Composition,
    pane: Option<gpui_kit::Size<gpui_kit::Pixels>>,
    attach: Entity<Attachments>,
    mentions: Mentions,
    /// Ce que le harness dit du dossier, pour la clé `(projet, relecture)` ; une réponse pour un
    /// autre dossier n'est jamais montrée.
    folder: Option<(Option<String>, u32, FolderState)>,
    reread: u32,
    /// L'abonnement qui a décrit le dossier : un autre harness n'y travaille pas de la même façon.
    folder_epoch: u64,
    engine: String,
    /// Compte choisi pour cette session, par moteur ; absent : le compte principal des réglages.
    accounts: std::collections::HashMap<String, String>,
    picked: ModelChoice,
    /// Le dernier modèle et effort choisis pour chaque moteur quitté : repasser par un autre
    /// moteur puis revenir les retrouve (le temps de cette composition).
    per_engine: std::collections::HashMap<String, ModelChoice>,
    /// Moteur ou compte choisi sur cet écran : il n'est plus jamais remplacé d'office.
    engine_picked: bool,
    /// Programmes et comptes déjà demandés, par abonnement (`epoch`) et moteur.
    setup_asked: std::collections::HashSet<(u64, String)>,
    mode: Option<PermissionMode>,
    /// Trop de fichiers pour que le Kernel travaille sur place : il garde alors sa propre copie.
    oversized: bool,
    send_when_read: Option<AfterFolderRead>,
    fast_on: bool,
    drafts: Entity<DraftsStore>,
    asked: Option<(String, String)>,
    /// US29 : les contrôles et limites du dialogue, seulement si l'hôte sait définir l'objectif.
    goal_inputs: Option<GoalFieldInputs>,
    goal_error: Option<String>,
    refusal: Option<(String, bool)>,
    bash_goal_edit: Option<BashGoalEdit>,
    busy: bool,
    placeholder: String,
    picker: Entity<MenuState>,
    mode_menu: Entity<MenuState>,
    project_menu: Entity<MenuState>,
    syncing: bool,
    /// Lignes minimales du champ, selon le template.
    field_rows: usize,
    /// Un nouveau geste interrompt la relecture, même si les options reviennent à l’identique.
    intent: u64,
    /// US19 · dossiers supplémentaires choisis et leur vérification par l'hôte.
    roots: roots::ExtraRoots,
    _read: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// Ce que le démarrage d'une session fait de l'objectif.
enum GoalStart {
    /// Message ordinaire, sans objectif.
    Plain,
    /// `/goal <texte>` confirmé (ancien transport) : le premier objectif est accordé au démarrage.
    Confirmed,
    /// La définition accordée accompagne la création de la session.
    Define(GoalDefinition),
}

/// Bash peut faire une copie Git de ce dossier : un dépôt avec au moins un commit.
fn copyable(kind: &FolderKind) -> bool {
    !matches!(kind.reason, Some(FolderReason::Missing | FolderReason::NoRepository | FolderReason::NoCommit))
}

impl QuickStart {
    pub fn new(slot: DraftSlot, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let drafts = DraftsStore::global(cx);
        let text = drafts.read(cx).draft(slot.key()).text;
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).auto_grow(2, 9);
            let end = text.len();
            state.set_value(text, window, cx);
            state.set_selected_range(end..end, cx);
            state
        });
        let attach = cx.new(|cx| Attachments::new(slot.key(), cx));
        let preferences = TaskDefaultsStore::global(cx);
        let defaults = task_defaults_of(&preferences.read(cx).defaults);
        let mode = preferences.read(cx).mode_preference();
        let (engine, model, effort) = initial_choice(
            &Choice { engine: defaults.engine.clone(), model: defaults.model.clone(), effort: defaults.effort.clone() },
            &store.read(cx).engines,
        );
        let mode_menu = cx.new(|cx| MenuState::new(cx));
        let corrections = PrCorrections::global(cx);
        let subscriptions = vec![
            cx.observe(&corrections, |_, _, cx| cx.notify()),
            cx.observe(&preferences, |_, _, cx| cx.notify()),
            cx.observe(&mode_menu, |_, _, cx| cx.notify()),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::Change = event {
                    this.on_text_changed(cx);
                }
            }),
            cx.observe(&input, |this, input, cx| {
                let followed = this.composition.follow(input.read(cx).is_composing());
                if followed.save {
                    this.on_text_changed(cx);
                }
                if followed.ended {
                    cx.spawn(async move |this, cx| {
                        let _ = this.update(cx, |this, _| this.composition.settle());
                    }).detach();
                }
                cx.notify();
            }),
            cx.observe(&attach, |_, _, cx| cx.notify()),
            cx.observe(&store, |this, _, cx| {
                this.on_store(cx);
                cx.notify();
            }),
            cx.observe_in(&drafts, window, move |this, drafts, window, cx| {
                this.sync_folder_review(cx);
                if drafts.read(cx).correction_id(slot.key()).is_none()
                    && corrections.read(cx).ledger.by_slot(slot.key()).is_some_and(|r| r.recovery.is_none())
                {
                    corrections.update(cx, |c, cx| {
                        c.ledger.release_slot(slot.key());
                        cx.notify();
                    });
                }
                let text = drafts.read(cx).draft(slot.key()).text;
                if this.input.read(cx).value().as_ref() != text {
                    this.syncing = true;
                    this.input.update(cx, |s, cx| {
                        let end = text.len();
                        s.set_value(text, window, cx);
                        s.set_selected_range(end..end, cx);
                    });
                    this.syncing = false;
                }
                cx.notify();
            }),
        ];
        let mut this = Self {
            comparison: None,
            imports: None,
            imports_focus: cx.focus_handle(),
            imports_notice: None,
            slot,
            store,
            input,
            composition: Default::default(),
            pane: None,
            attach,
            mentions: Mentions::default(),
            folder: None,
            reread: 0,
            folder_epoch: 0,
            engine,
            accounts: Default::default(),
            picked: ModelChoice { model, effort },
            per_engine: Default::default(),
            engine_picked: false,
            setup_asked: Default::default(),
            mode,
            oversized: false,
            send_when_read: None,
            fast_on: false,
            drafts,
            asked: None,
            goal_inputs: None,
            goal_error: None,
            refusal: None,
            bash_goal_edit: None,
            busy: false,
            placeholder: String::new(),
            picker: cx.new(|cx| MenuState::new(cx)),
            mode_menu,
            project_menu: cx.new(|cx| MenuState::new(cx)),
            syncing: false,
            field_rows: 2,
            intent: 0,
            roots: Default::default(),
            _read: None,
            _subscriptions: subscriptions,
        };
        roots::bind_keys(cx);
        this.on_store(cx);
        this
    }

    /// Les moteurs arrivent après la connexion : celui des réglages dès qu'il est là ; les
    /// instances d'un pilote d'API se lisent ; le dossier choisi se relit.
    fn on_store(&mut self, cx: &mut Context<Self>) {
        self.sync_imports(cx);
        let s = self.store.read(cx);
        let offered: Vec<_> = offered_engines(&s.engines).into_iter().cloned().collect();
        if s.is_bash() {
            self.asked = None;
            self.goal_inputs = None;
        }
        if !offered.is_empty() && !offered.iter().any(|e| e.id == self.engine) {
            let defaults = task_defaults_of(&TaskDefaultsStore::global(cx).read(cx).defaults);
            let (engine, model, effort) = initial_choice(
                &Choice { engine: defaults.engine, model: defaults.model, effort: defaults.effort },
                &self.store.read(cx).engines,
            );
            self.engine = engine;
            self.picked = ModelChoice { model, effort };
        }
        // Sans choix ni réglage, le premier moteur permis : un moteur interdit n'est pas un départ.
        if !self.explicit_engine(&offered, cx) && self.input.read(cx).value().is_empty()
            && let Some(allowed) = self.store.read(cx).allowed_instead(&self.engine)
        {
            self.engine = allowed;
            self.picked = ModelChoice::default();
        }
        self.read_setups(&offered, cx);
        self.prefer_usable(&offered, cx);
        self.follow_continuation(&offered, cx);
        let s = self.store.read(cx);
        if offered.iter().any(|e| e.is_api()) && s.providers.instances.is_none() && !s.providers.loading && s.providers.error.is_none() {
            let store = self.store.clone();
            cx.defer(move |cx| store.update(cx, |s, cx| s.load_providers(false, cx)).detach());
        }
        self.read_folder(cx);
        self.read_roots(cx);
    }

    /// Le moteur vient d'un choix : celui de cet écran, ou celui des réglages s'il est encore proposé.
    fn explicit_engine(&self, offered: &[EngineDescriptor], cx: &mut App) -> bool {
        let kept = TaskDefaultsStore::global(cx).read(cx).defaults.engine.clone();
        self.engine_picked || kept.is_some_and(|kept| offered.iter().any(|e| same_engine(&e.id) == same_engine(&kept)))
    }

    /// Programme et comptes, lus une fois par abonnement : ceux de tous les moteurs proposés tant
    /// que rien n'est choisi (pour en préférer un utilisable), sinon ceux du moteur choisi.
    fn read_setups(&mut self, offered: &[EngineDescriptor], cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        // Sous Bash, les réglages décrivent les moteurs du Kernel d'à côté, sous d'autres noms.
        if offered.is_empty() || !matches!(s.link, HarnessLink::Ready) || s.is_bash() {
            return;
        }
        let epoch = s.epoch;
        let explicit = self.explicit_engine(offered, cx);
        let s = self.store.read(cx);
        let wanted: Vec<String> = offered
            .iter()
            .filter(|e| !e.is_api() && e.enabled != Some(false) && (!explicit || e.id == self.engine))
            .map(|e| e.id.clone())
            .filter(|id| s.setup.get(id).is_none_or(|st| !st.program_read() && !st.loading))
            .filter(|id| self.setup_asked.insert((epoch, id.clone())))
            .collect();
        if wanted.is_empty() {
            return;
        }
        let store = self.store.clone();
        cx.defer(move |cx| {
            store.update(cx, |s, cx| {
                for id in wanted {
                    s.load_setup(&id, false, cx).detach();
                }
            })
        });
    }

    /// Profil sans choix de moteur : si les réglages lus montrent le moteur proposé inutilisable
    /// (programme absent ou compte destinataire déconnecté) et un autre utilisable, celui-ci le remplace.
    /// Jamais sur un choix explicite, ni sur un état inconnu.
    fn prefer_usable(&mut self, offered: &[EngineDescriptor], cx: &mut Context<Self>) {
        if offered.is_empty() || self.store.read(cx).is_bash() || self.explicit_engine(offered, cx) {
            return;
        }
        // Une réponse tardive des compteurs ne change pas le destinataire
        // d'une consigne ou d'une pièce jointe déjà préparée.
        let attachments = self.attach.read(cx);
        if self.busy || self.asked.is_some() || !self.input.read(cx).value().is_empty()
            || attachments.reading() || attachments.has_files(cx)
        {
            return;
        }
        let prefs = TaskDefaultsStore::global(cx);
        let defaults = &prefs.read(cx).defaults;
        let s = self.store.read(cx);
        let refs: Vec<&EngineDescriptor> = offered.iter().filter(|e| s.engine_lock(&e.id, None).is_none()).collect();
        let readiness = |e: &EngineDescriptor| {
            // Une lecture achevée en erreur est inconnue. Une lecture qui n'a pas encore
            // répondu garde la priorité du moteur, quel que soit l'ordre des réponses.
            if !e.is_api() && e.enabled != Some(false)
                && s.setup.get(&e.id).is_none_or(|st| st.loading || !st.program_read())
            {
                return Readiness::Pending;
            }
            let account = self.account_for_engine(&e.id, defaults, s);
            // La dernière lecture des compteurs compte : une connexion faite dans le CLI s'y voit.
            readiness_in(s, e, account.as_deref())
        };
        if let Some(engine) = usable_engine(&self.engine, &refs, readiness) {
            self.engine = engine;
            self.picked = ModelChoice::default();
        }
    }

    /// Relit les moteurs sans toucher au lien, aux conversations ni au brouillon.
    fn retry_engines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.reload_engines(cx)).detach();
        self.focus(window, cx);
        cx.notify();
    }

    /// Ouvre la page des réglages qui règle le problème ; le brouillon reste dans son emplacement.
    fn open_settings_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.open_settings(Some(page), cx));
    }

    /// Relit le dossier choisi quand le projet (ou la relecture) change.
    fn read_folder(&mut self, cx: &mut Context<Self>) {
        let s = self.store.read(cx);
        let repo = s.draft_project(self.slot).cloned();
        let connected = !offered_engines(&s.engines).is_empty();
        let Some(path) = repo.clone() else {
            (self.folder, self.oversized) = (None, false);
            return;
        };
        if !connected {
            return;
        }
        if s.epoch != self.folder_epoch && std::env::var_os("FS07").is_none() {
            self.folder_epoch = s.epoch;
            self.reread = self.reread.wrapping_add(1);
        }
        if self.folder.as_ref().is_some_and(|(r, n, _)| r == &repo && *n == self.reread) {
            return;
        }
        let reread = self.reread;
        self.folder = Some((repo.clone(), reread, FolderState::Loading));
        let kernel = !s.is_bash();
        let read = harness_client(cx).folder_kind(path.clone());
        self._read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let count = match &result {
                Ok(kind) if kernel => Some(cx.update(|cx| oversized(kind, &path, cx))),
                _ => None,
            };
            let oversized = match count {
                Some(count) => count.await,
                None => false,
            };
            let send = this
                .update(cx, |this, cx| {
                    if !this.folder.as_ref().is_some_and(|(r, n, _)| r == &repo && *n == reread) {
                        return None;
                    }
                    let state = match result {
                        Ok(kind) => FolderState::Ready(kind),
                        Err(e) => FolderState::Error(e),
                    };
                    // Un autre dossier choisi entre-temps n'est pas celui de l'envoi.
                    let send = this.send_when_read.take().filter(|next| repo.as_ref() == Some(&next.folder));
                    this.folder = Some((repo, reread, state));
                    this.oversized = oversized;
                    this.sync_folder_review(cx);
                    this.finish_repository_drafts(cx);
                    cx.notify();
                    send
                })
                .ok()
                .flatten();
            if let Some(next) = send {
                let _ = cx.update_window(next.window, |_, w, cx| this.update(cx, |this, cx| this.after_folder_read(next, w, cx)));
            }
        }));
    }

    fn after_folder_read(&mut self, next: AfterFolderRead, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.read(cx).draft_project(self.slot) != Some(&next.folder) {
            return;
        }
        let unchanged = self.intended(cx) == next.approved;
        let Some((name, shown)) = next.create else {
            if unchanged { self.submit(window, cx) } else { self.draft_moved(cx) }
            return;
        };
        if !unchanged || self.store.read(cx).staged_worktree(self.slot) != Some(&name) {
            self.refusal = Some((tr(
                "The draft changed. Review it before creating the worktree.",
                "Le brouillon a changé. Relis-le avant de créer le worktree.",
            ).into(), false));
            cx.notify();
            return;
        }
        let Some(FolderState::Ready(now)) = self.folder_state(Some(&next.folder), cx) else { return };
        let choice = self.choice(cx);
        let mode = self.resolution(&choice, cx);
        if !self.can_send(&mode, cx) {
            return;
        }
        if let Some(reason) = placement_holds(Some(&shown), &now) {
            self.refusal = Some((reason, false));
            cx.notify();
            return;
        }
        self.create_worktree(name, window, cx);
    }

    /// Le dossier tel que la session le trouvera : sur place, sauf copie du Kernel.
    fn folder_state(&self, repo: Option<&str>, cx: &mut App) -> Option<FolderState> {
        repo?;
        match &self.folder {
            Some((r, n, FolderState::Ready(kind))) if r.as_deref() == repo && *n == self.reread => {
                Some(FolderState::Ready(planned(kind.clone(), self.placement(cx))))
            }
            Some((r, n, state)) if r.as_deref() == repo && *n == self.reread => Some(state.clone()),
            _ => Some(FolderState::Loading),
        }
    }

    fn text(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    pub(crate) fn set_pane(&mut self, pane: Option<gpui_kit::Size<gpui_kit::Pixels>>, cx: &mut Context<Self>) {
        if self.pane != pane {
            self.pane = pane;
            cx.notify();
        }
    }

    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |s, cx| s.focus(window, cx));
    }

    fn caret(&self, cx: &App) -> Option<usize> {
        let range = self.input.read(cx).selected_range();
        range.is_empty().then_some(range.start)
    }

    fn on_text_changed(&mut self, cx: &mut Context<Self>) {
        self.intent += 1;
        self.refusal = None;
        self.bash_goal_edit = None;
        let caret = self.caret(cx);
        self.mentions.track(caret);
        if self.syncing {
            return;
        }
        let text = self.text(cx);
        DraftsStore::global(cx).update(cx, |d, cx| {
            let mut draft = d.draft(self.slot.key());
            if draft.text != text {
                draft.text = text;
                d.set_draft(self.slot.key(), draft, cx);
            }
        });
        cx.notify();
    }

    fn set_text(&mut self, text: &str, caret: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |s, cx| {
            s.set_value(text.to_string(), window, cx);
            if let Some(at) = caret {
                s.set_selected_range(at..at, cx);
            }
        });
        // set_value n'émet pas InputEvent::Change. Enregistrer même si la commande
        // choisie quitte immédiatement la vue.
        self.on_text_changed(cx);
    }

    /// L'instance à lier : `(liée, l'instance choisie)` ; `liée` vaut `None` pendant la lecture.
    fn instance(&self, cx: &App) -> (Option<bool>, Option<String>) {
        let s = self.store.read(cx);
        let instances = s.providers.instances.as_deref();
        let bound = needs_instance(s.engines.iter().find(|e| e.id == self.engine), instances);
        let chosen = if bound == Some(true) { ready_instances_of(&self.engine, instances).first().map(|i| i.id.clone()) } else { None };
        (bound, chosen)
    }

    /// Le compte de la session à venir : celui choisi ici, celui des réglages, sinon le principal.
    fn account_for_engine(&self, engine: &str, defaults: &inser_agents::defaults::TaskDefaults, s: &AgentsStore) -> Option<String> {
        let kept = defaults.accounts.get(same_engine(engine));
        let picked = self.accounts.get(engine).map(String::as_str);
        // Le destinataire reste celui montré, même si le compteur indique une limite atteinte.
        account_for(picked, kept, &s.session_accounts(engine))
    }

    fn account(&self, cx: &mut App) -> Option<String> {
        let prefs = TaskDefaultsStore::global(cx);
        self.account_for_engine(&self.engine, &prefs.read(cx).defaults, self.store.read(cx))
    }

    /// Change de moteur en gardant le modèle et l'effort choisis pour chacun. Les réglages du
    /// moteur choisi se lisent tout de suite (une fois par abonnement) : avec un moteur retenu
    /// dans les réglages, seuls ceux de ce moteur l'avaient été, et aucun changement du store ne
    /// viendrait forcément les demander.
    fn pick_engine(&mut self, engine: &str, cx: &mut Context<Self>) {
        if self.continuation_holds_engine(engine, cx) {
            return;
        }
        self.intent += 1;
        self.engine_picked = true;
        if engine != self.engine {
            let from = std::mem::replace(&mut self.engine, engine.to_string());
            let picked = std::mem::take(&mut self.picked);
            self.picked = switch_engine(&mut self.per_engine, &from, picked, engine);
        }
        let offered: Vec<_> = offered_engines(&self.store.read(cx).engines).into_iter().cloned().collect();
        self.read_setups(&offered, cx);
        cx.notify();
    }

    fn choice(&self, cx: &mut App) -> ModelChoiceState {
        let (bound, chosen) = self.instance(cx);
        let instance = match (bound, chosen) {
            (Some(false), _) => CatalogInstance::Default,
            (_, Some(i)) => CatalogInstance::Instance(i),
            _ => CatalogInstance::Off,
        };
        model_choice(&self.engine, &self.picked, &instance, cx)
    }

    fn fast(&self, choice: &ModelChoiceState) -> Option<String> {
        if self.fast_on { choice.info.as_ref().and_then(|i| i.fast.as_ref()).map(|f| f.id.clone()) } else { None }
    }

    fn resolution(&self, choice: &ModelChoiceState, cx: &App) -> ModeResolution {
        // Une préférence OpenCode de l’autre hôte n’autorise pas encore la création d’une copie.
        if let Some(notice) = choice.opencode_notice(&self.engine) {
            return ModeResolution::stopped(notice);
        }
        let modes = choice.info.as_ref().map(|m| m.modes.as_slice());
        let s = self.store.read(cx);
        let instance = self.instance(cx).1;
        let asked = self.mode.unwrap_or(PermissionMode::Auto);
        if let Some(refused) = s.policy_block().or_else(|| s.engine_lock(&self.engine, instance.as_deref())) {
            return ModeResolution { held_back: Some(asked), ..ModeResolution::stopped(refused) };
        }
        // La préférence reste écrite : la session part dans le mode le plus large permis, et on le dit.
        match s.mode_lock(asked).zip(s.mode_instead(asked)) {
            Some((refused, instead)) => {
                let resolved = resolve_mode(Some(instead), modes);
                ModeResolution { notice: resolved.notice.clone().or(Some(refused.into())), ..resolved }
            }
            None => resolve_mode(self.mode, modes),
        }
    }

    fn goal_mode(&self, cx: &App) -> bool {
        self.drafts.read(cx).goal_mode(self.slot.key())
    }

    fn set_goal_mode(&self, armed: bool, cx: &mut App) {
        self.drafts.update(cx, |d, cx| d.set_goal_mode(self.slot.key(), armed, cx));
    }

    fn command_state(&self, cx: &mut App) -> CommandState {
        let choice = self.choice(cx);
        let s = self.store.read(cx);
        let offered = s.goal_protocol.unwrap_or(0) >= 1;
        CommandState {
            plan: self.resolution(&choice, cx).mode == Some(PermissionMode::Plan),
            plan_offered: mode_offered(PermissionMode::Plan, choice.info.as_ref().map(|m| m.modes.as_slice())),
            fast: choice.info.as_ref().and_then(|i| i.fast.as_ref()).map(|_| self.fast(&choice).is_some()),
            goal: (!s.is_bash()).then_some((offered, self.goal_mode(cx))),
            worktrees: s.worktrees_offered(s.draft_project(self.slot).map(String::as_str)),
        }
    }

    fn mention_options(&self, cx: &mut App) -> Vec<MentionOption> {
        let text = self.text(cx);
        let Some(found) = self.mentions.found(&text) else { return vec![] };
        let state = self.command_state(cx);
        let s = self.store.read(cx);
        let mut options = options_for_harness(&found, &mention_sessions(s), s.draft_project(self.slot).map(String::as_str), None, &state, s.bash_commands_only());
        if self.mentions.asks_skills(&text) && let Some(folder) = s.draft_project(self.slot).cloned() {
            let key = (folder, self.engine.clone());
            self.mentions.append_skills(&text, &found, s.catalog_skills(&key), &mut options);
            self.store.update(cx, |s, cx| s.load_catalog(&key, cx));
        }
        options
    }

    fn pick_mode(&mut self, mode: PermissionMode) {
        self.intent += 1;
        self.mode = Some(mode);
        self.refusal = None;
    }

    fn apply(&mut self, effect: CommandEffect, window: &mut Window, cx: &mut Context<Self>) {
        self.intent += 1;
        match effect {
            CommandEffect::None => {}
            CommandEffect::SetMode(m) => self.pick_mode(m),
            CommandEffect::ToggleFast => self.fast_on = !self.fast_on,
            CommandEffect::ArmGoal => self.set_goal_mode(true, cx),
            CommandEffect::OpenMode => open_mode_menu(&self.mode_menu, window, cx),
            CommandEffect::OpenWorktrees => self.open_worktrees(cx),
            CommandEffect::OpenModel => self.picker.update(cx, |m, cx| {
                m.open(None, window, cx);
                cx.notify();
            }),
        }
        cx.notify();
    }

    fn choose_mention(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let options = self.mention_options(cx);
        let Some(option) = options.get(index) else { return };
        let text = self.text(cx);
        let Some(chosen) = self.mentions.choose(&text, option) else { return };
        self.set_text(&chosen.text, Some(chosen.caret), window, cx);
        self.focus(window, cx);
        if let Some(id) = chosen.command {
            let effect = run_command(id, cx);
            self.apply(effect, window, cx);
        }
        cx.notify();
    }

    fn mention_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.text(cx);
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

    fn correcting(&self, cx: &mut App) -> bool {
        DraftsStore::global(cx).read(cx).correction_id(self.slot.key()).is_some()
    }

    /// Dans le dossier du projet. Une correction de PR, qui se relit contre un commit figé, a sa
    /// propre copie, avec le Kernel comme avec Bash. Le Kernel en garde aussi une pour les
    /// travailleurs et pour un dépôt trop gros.
    fn placement(&self, cx: &mut App) -> Placement {
        if self.store.read(cx).has_managed_choice(self.slot) || self.correcting(cx) || (!self.store.read(cx).is_bash() && self.oversized) {
            return Placement::Worktree;
        }
        let choice = self.choice(cx);
        let mode = self.resolution(&choice, cx).mode;
        let workers = TaskDefaultsStore::global(cx).read(cx).defaults.workers;
        self.store.read(cx).start_placement(&self.engine, mode, workers)
    }

    fn wants_workers(&self, mode: Option<PermissionMode>, cx: &mut App) -> bool {
        TaskDefaultsStore::global(cx).read(cx).defaults.workers
            && self.store.read(cx).worker_start_issue(&self.engine, Placement::Worktree, mode).is_none()
    }

    /// `/wt` : les worktrees du dépôt de ce brouillon.
    fn open_worktrees(&mut self, cx: &mut Context<Self>) {
        if self.store.read(cx).has_managed_choice(self.slot) {
            self.refusal = Some((tr(
                "Cancel the session copy in the project menu before using /wt.",
                "Annule la copie de session dans le menu du projet avant d’utiliser /wt.",
            ).into(), false));
            cx.notify();
            return;
        }
        let slot = self.slot;
        self.store.update(cx, |s, cx| {
            if let Some(folder) = s.draft_project(slot).cloned() {
                s.open_worktrees(folder, Some(slot), cx);
            }
        });
    }

    fn intended(&self, cx: &mut App) -> Intended {
        let choice = self.choice(cx);
        let mode = self.resolution(&choice, cx).mode;
        let (_, instance) = self.instance(cx);
        let account = self.account(cx);
        let start = self.store.update(cx, |s, cx| {
            StartOptions::capture(s, &self.engine, account.as_deref(), instance.as_deref(), choice.model.as_deref(), mode, cx)
        });
        let revision = DraftsStore::global(cx).read(cx).edit_revision(self.slot.key());
        let store = self.store.read(cx);
        Intended {
            start,
            text: self.text(cx),
            files: self.attach.read(cx).files(cx),
            origin: (self.intent, revision, store.epoch, store.draft_profile()),
            model: (self.fast(&choice), choice.model, choice.effort),
            extras: self.roots.extras.clone(),
            goal: self.goal_mode(cx),
        }
    }

    /// Ce qu'Envoyer approuve pendant une dictée : le message et ses réglages, mais aussi le dossier.
    fn approved(&self, cx: &mut App) -> (Intended, Option<String>, Option<String>, Placement) {
        let (intended, placement) = (self.intended(cx), self.placement(cx));
        let store = self.store.read(cx);
        (intended, store.draft_project(self.slot).cloned(), store.staged_worktree(self.slot).cloned(), placement)
    }

    /// Le worktree est prêt, mais ce qui partirait n'est plus ce qui a été envoyé.
    fn draft_moved(&mut self, cx: &mut Context<Self>) {
        self.refusal = Some((tr(
            "The worktree is ready, but the draft changed. Review it, then send.",
            "Le worktree est prêt, mais le brouillon a changé. Relis-le, puis envoie.",
        ).into(), false));
        cx.notify();
    }

    /// Crée le worktree annoncé, puis envoie le brouillon dans son dossier s'il est resté tel
    /// quel. Le projet du brouillon suit même si l'écran a changé entre-temps : rien n'est créé
    /// deux fois.
    fn create_worktree(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let slot = self.slot;
        let Some(from) = self.store.read(cx).draft_project(slot).cloned() else { return };
        if !cx.has_global::<CoreHandle>() {
            self.refusal = Some((tr("Git is unavailable here.", "Git est indisponible ici.").into(), false));
            cx.notify();
            return;
        }
        self.busy = true;
        self.refusal = None;
        let approved = self.intended(cx);
        let made = {
            let (from, name) = (from.clone(), name.clone());
            inser_ui::core::run(cx, |_| async move { worktrees::create(&from, &name).await })
        };
        let (window, store) = (window.window_handle(), self.store.clone());
        cx.spawn(async move |this, cx| {
            let made = made.await;
            let folder = made.as_ref().ok().map(|made| made.folder.clone());
            let current = store.update(cx, |s, cx| {
                let current = s.draft_project(slot) == Some(&from) && s.staged_worktree(slot) == Some(&name);
                if current && let Some(folder) = folder {
                    s.set_draft_project(slot, Some(folder), cx);
                }
                current
            });
            let _ = this.update(cx, |q, cx| {
                q.busy = false;
                match made {
                    Err(error) => q.refusal = Some((error, false)),
                    Ok(made) => {
                        if !made.skipped.is_empty() {
                            let paths = made.skipped.join(", ");
                            let text = tr_format!("Not copied into the worktree: {paths}", "Pas copiés dans le worktree : {paths}");
                            inser_agents::toasts::toast(cx, text, Tone::Warning, ToastOptions::default());
                        }
                        if current && q.intended(cx) == approved {
                            q.send_when_read = Some(AfterFolderRead { window, approved, folder: made.folder.clone(), create: None });
                            q.read_folder(cx);
                        } else if current {
                            q.draft_moved(cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(crate) fn launch_pending(&self) -> bool {
        self.busy
    }

    fn announcement(&self, repo: Option<&str>, folder: Option<&FolderState>, mode: Option<PermissionMode>, cx: &mut App) -> Announce {
        if let Some(line) = self.copy_line(cx) { return line; }
        if self.store.read(cx).is_bash() && (repo.is_some() || !self.store.read(cx).bash_no_project) {
            // Bash décrit toujours le dossier lui-même ; la copie d'une correction se demande.
            if let Some(FolderState::Ready(kind)) = folder.filter(|_| self.correcting(cx)) && copyable(kind) {
                let copy = FolderKind { kind: Placement::Worktree, ..kind.clone() };
                return announce(repo, Some(&FolderState::Ready(copy)));
            }
            let remote = self.store.read(cx).bash_paths_remote();
            announce_bash(repo, folder, remote)
        } else {
            let line = announce(repo, folder);
            if line.ready && self.wants_workers(mode, cx) && let Some(FolderState::Ready(kind)) = folder {
                let staged = self.store.read(cx).staged_worktree(self.slot).is_some();
                let reason = worker_worktree_issue(kind).or_else(|| {
                    (staged && kind.kind == Placement::Folder).then(|| tr(
                        "Workers need a Git repository with a commit. Choose another repository or cancel the worktree.",
                        "Les travailleurs exigent un dépôt Git avec un commit. Choisis un autre dépôt ou annule le worktree.",
                    ))
                });
                if let Some(reason) = reason {
                    return Announce { text: reason.into(), tone: AnnounceTone::Error, ready: false };
                }
            }
            line
        }
    }

    /// Rien ne part tant que la ligne au-dessus du champ n'a pas dit ce que fera l'envoi.
    fn can_send(&self, resolution: &ModeResolution, cx: &mut App) -> bool { self.can_send_once(false, resolution, cx) }

    /// `spoken` : ce qui se dicte encore remplira le brouillon, qu'Envoyer termine d'abord.
    fn can_send_once(&self, spoken: bool, resolution: &ModeResolution, cx: &mut App) -> bool {
        let repo = self.store.read(cx).draft_project(self.slot).cloned();
        let folder = self.folder_state(repo.as_deref(), cx);
        let line = self.announcement(repo.as_deref(), folder.as_ref(), resolution.mode, cx);
        let text = self.text(cx);
        let has_files = self.attach.read(cx).has_files(cx);
        let reading = self.attach.read(cx).reading();
        let (bound, chosen) = self.instance(cx);
        let account = self.account(cx);
        let store = self.store.read(cx);
        let Some(engine) = offered_engines(&store.engines).into_iter().find(|e| e.id == self.engine) else { return false };
        // Un échec certain de démarrage laisserait une session en erreur.
        // Un ancien harness qui n'annonce pas les réglages reste utilisable.
        if !store.is_bash()
            && matches!(readiness_in(store, engine, account.as_deref()), Readiness::Program | Readiness::Disabled | Readiness::SignIn)
        {
            return false;
        }
        // US19 : des dossiers supplémentaires ne partent qu'avec leurs garanties prouvées.
        let roots_ok = self.roots_allow_send(cx);
        let drafts = DraftsStore::global(cx);
        let store = self.store.read(cx);
        !drafts.read(cx).picking_folder(self.slot.key())
            && line.ready
            && store.read_only_service().is_none()
            && roots_ok
            && matches!(store.link, HarnessLink::Ready)
            && resolution.mode.is_some()
            && (!store.text_only() || !has_files)
            && !(store.is_bash() && self.goal_mode(cx))
            && (spoken || !text.trim().is_empty() || (!self.goal_mode(cx) && has_files))
            && !self.busy
            && !reading
            && (bound == Some(false) || chosen.is_some())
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
        if keys { dictation::press(self.slot.key(), insert, window, cx) } else { dictation::toggle(self.slot.key(), insert, window, cx) }
    }

    fn on_dictate(&mut self, _: &ComposerDictate, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dictate(true, window, cx) {
            cx.propagate();
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // La dernière phrase dictée n'est pas encore dans le champ. Elle ne part que si rien d'autre
        // n'a changé en l'attendant : cet appui n'a approuvé que ce qui était là.
        let (this, approved) = (cx.weak_entity(), self.approved(cx));
        let asked = this.clone();
        if dictation::finish_then(self.slot.key(), cx, move |cx| asked.update(cx, |q, cx| q.approved(cx) == approved).unwrap_or(false), move |same, w, cx| {
            let _ = this.update(cx, |q, cx| {
                if same { return q.submit(w, cx) }
                q.refusal = Some((dictation::held_back().into(), false));
                cx.notify();
            });
        }) {
            return;
        }
        self.submit_checked(None, None, None, window, cx);
    }

    /// Le catalogue et les capacités peuvent changer pendant la confirmation de l'objectif.
    fn submit_checked(
        &mut self, confirmed: Option<&str>, definition: Option<GoalDefinition>, checked: Option<Confirmed>,
        window: &mut Window, cx: &mut Context<Self>,
    ) {
        // L’accord n’existe que dans cette continuation. Chaque retour le consomme.
        self.intent += 1;
        self.bash_goal_edit = None;
        if session_command(&self.text(cx)).is_some() {
            self.refusal = Some((Self::session_command_notice().into(), false));
            cx.notify();
            return;
        }
        let choice = self.choice(cx);
        let resolution = self.resolution(&choice, cx);
        if !self.can_send(&resolution, cx) {
            cx.notify();
            return;
        }
        // Un brouillon gardé vient d'être joint au champ (avant ou pendant la confirmation de
        // l'objectif) : cet essai s'arrête une fois sur l'avis, une nouvelle action relance.
        let key = self.slot.key();
        if let Some(notice) = DraftsStore::global(cx).update(cx, |d, cx| d.send_notice(key, cx)) {
            self.refusal = Some((notice.into(), false));
            cx.notify();
            return;
        }
        let Some(mode) = resolution.mode else { return };
        if confirmed.is_none() && checked.is_none() && let Some(name) = self.store.read(cx).staged_worktree(self.slot).cloned() {
            if self.wants_workers(Some(mode), cx) {
                let Some(folder) = self.store.read(cx).draft_project(self.slot).cloned() else { return };
                let Some(FolderState::Ready(shown)) = self.folder_state(Some(&folder), cx) else { return };
                self.send_when_read = Some(AfterFolderRead {
                    window: window.window_handle(), approved: self.intended(cx), folder, create: Some((name, shown)),
                });
                self.reread = self.reread.wrapping_add(1);
                self.read_folder(cx);
                cx.notify();
            } else {
                self.create_worktree(name, window, cx);
            }
            return;
        }
        let text = self.text(cx);
        // US14 : une demande de correction ne démarre qu'après une nouvelle lecture de la PR.
        let gate = correction::gate(self.slot, &text, cx);
        if matches!(gate, Gate::Recheck(_)) {
            let repo = self.store.read(cx).draft_project(self.slot).cloned();
            if DraftsStore::global(cx).read(cx).reading_attachments(key) {
                cx.notify();
                return;
            }
            let bash = self.store.read(cx).is_bash();
            if !matches!(self.folder_state(repo.as_deref(), cx), Some(FolderState::Ready(kind)) if kind.kind == Placement::Worktree || bash && copyable(&kind)) {
                self.refusal = Some((if bash {
                    tr(
                        "This correction needs its own copy of the repository. Choose a Git project with at least one commit.",
                        "Cette correction demande sa propre copie du dépôt. Choisis un projet Git avec au moins un commit.",
                    )
                } else {
                    tr(
                        "This correction needs its own copy of the repository, and the Kernel can’t make one from this folder. Type /wt to create a worktree.",
                        "Cette correction demande sa propre copie du dépôt, et le Kernel ne peut pas la faire depuis ce dossier. Tape /wt pour créer un worktree.",
                    )
                }.into(), false));
                cx.notify();
                return;
            }
        }
        match gate {
            Gate::Plain if checked.is_none() => {}
            Gate::Plain => {
                self.refusal = Some((correction::unprovable(), false));
                cx.notify();
                return;
            }
            Gate::Blocked(why) => {
                self.refusal = Some((why.text(), false));
                cx.notify();
                return;
            }
            Gate::Recheck(id) if checked.as_ref().is_some_and(|watch| watch.id() == id) => {}
            Gate::Recheck(id) => {
                self.recheck_correction(id, text, confirmed.map(str::to_string), definition, window, cx);
                return;
            }
        }
        let bash = self.store.read(cx).is_bash();
        let offered = !bash && self.store.read(cx).goal_protocol.unwrap_or(0) >= 1;
        let said = goal_send(&text, GoalSendOptions { goal_mode: self.goal_mode(cx), plan: mode == PermissionMode::Plan, offered });
        self.refusal = None;
        match said {
            GoalSend::Refused { reason: Refusal::Unavailable, .. } if bash => {
                self.bash_goal_edit = BashGoalEdit::refused(self.slot.key(), &text, cx);
                self.refusal = Some((inser_agents::thread::goals::bash_goal_unavailable().into(), false));
            }
            GoalSend::Refused { reason, message } => self.refusal = Some((message.to_string(), reason == Refusal::Unavailable)),
            GoalSend::Set { message, .. } if confirmed == Some(message.as_str()) => match definition {
                Some(definition) if self.store.read(cx).goal_start_offered() =>
                    self.launch(message, GoalStart::Define(definition), (choice, mode), checked, window, cx),
                Some(_) => self.refusal = Some((AgentsStore::goal_start_unavailable().into(), false)),
                None => self.launch(message, GoalStart::Confirmed, (choice, mode), checked, window, cx),
            },
            _ if confirmed.is_some() => self.refusal = Some((tr(
                "The draft changed. Review it before sending again.",
                "Le brouillon a changé. Vérifie-le avant de le renvoyer.",
            ).into(), false)),
            GoalSend::Arm => {
                self.set_goal_mode(true, cx);
                self.set_text("", Some(0), window, cx);
            }
            // Une session neuve n'a aucun objectif à mettre en pause, reprendre ou effacer.
            GoalSend::Control { .. } => self.refusal = Some((tr("A new session doesn’t have a goal yet.", "Une nouvelle session n'a pas encore d'objectif.").into(), false)),
            GoalSend::Set { message, objective } => {
                let bounded = self.store.read(cx).goal_start_offered();
                self.goal_error = (!bounded && self.store.read(cx).goal_support().define.is_ok())
                    .then(|| AgentsStore::goal_start_unavailable().to_string());
                self.goal_inputs = bounded.then(|| GoalFieldInputs::new(window, cx));
                self.asked = Some((message, objective));
            }
            GoalSend::Plain { message } => self.launch(message, GoalStart::Plain, (choice, mode), checked, window, cx),
        }
        cx.notify();
    }

    fn resume_correction(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.busy { return; }
        self.intent += 1;
        let corrections = PrCorrections::global(cx);
        match PrCorrections::renew(&corrections, id, self.slot, &self.store, cx) {
            Err(why) => self.refusal = Some((why.text(), false)),
            Ok(read) => {
                self.busy = true;
                self.refusal = Some((tr("Checking the pull request…", "Vérification de la pull request…").into(), false));
                cx.spawn(async move |this, cx| {
                    let result = read.await;
                    let _ = this.update(cx, |view, cx| {
                        view.busy = false;
                        view.refusal = Some((match result {
                            Err(why) => why.text(),
                            Ok(()) => tr("Draft checked. Review it before sending.", "Brouillon vérifié. Relis-le avant l’envoi.").into(),
                        }, false));
                        cx.notify();
                    });
                }).detach();
            }
        }
        cx.notify();
    }

    /// US14 : relit la PR de la demande `id` puis reprend l'envoi si elle vaut toujours pour la
    /// tête relue ; pendant la lecture rien ne part (`busy`), un refus reste affiché.
    fn recheck_correction(&mut self, id: String, text: String, confirmed: Option<String>, definition: Option<GoalDefinition>, window: &mut Window, cx: &mut Context<Self>) {
        let corrections = PrCorrections::global(cx);
        let Some((mut watch, check)) = PrCorrections::recheck(&corrections, &id, &self.store, cx) else {
            self.refusal = Some((correction::unprovable(), false));
            cx.notify();
            return;
        };
        self.busy = true;
        self.refusal = Some((correction::checking().into(), false));
        // Une relecture tardive ne confirme ni un autre brouillon ni des droits modifiés.
        let request = |view: &Self, cx: &mut App| {
            let choice = view.choice(cx);
            let mode = view.resolution(&choice, cx).mode;
            let fast = view.fast(&choice);
            let drafts = DraftsStore::global(cx);
            let draft = (view.intent, drafts.read(cx).edit_revision(view.slot.key()));
            let options = (view.roots.extras.clone(), view.placement(cx), view.fast_on, view.mode);
            let instance = view.instance(cx);
            let account = view.account(cx);
            let start = view.store.update(cx, |s, cx| StartOptions::capture(s, &view.engine,
                account.as_deref(), instance.1.as_deref(), choice.model.as_deref(), mode, cx));
            let repo = view.store.read(cx).draft_project(view.slot).cloned();
            let folder = view.folder_state(repo.as_deref(), cx);
            let store = view.store.read(cx);
            let origin = (view.slot, store.epoch, store.draft_profile(), folder, repo, draft, options);
            (start, origin, instance, choice.model, choice.effort, fast, mode, view.goal_mode(cx), view.attach.read(cx).files(cx))
        };
        let approved = request(self, cx);
        watch.approve_start(approved.0.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = check.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.busy = false;
                let verdict = corrections.read(cx).verify(&watch, result, this.store.read(cx), cx);
                if this.text(cx) != text || request(this, cx) != approved
                    || correction::gate(this.slot, &text, cx) != Gate::Recheck(id.clone()) {
                    this.refusal = Some((tr(
                        "The draft or session changed. Check the start preview again.",
                        "Le brouillon ou la session a changé. Relis l’aperçu de démarrage.",
                    ).into(), false));
                    cx.notify();
                    return;
                }
                match verdict {
                    Ok(()) => {
                        this.refusal = None;
                        this.submit_checked(confirmed.as_deref(), definition, Some(watch), window, cx);
                    }
                    Err(why) => this.refusal = Some((why.text(), false)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Démarre la session sur `consigne`, avec ce que `goal` dit de l'objectif.
    /// Dans la frame de l'appui : le brouillon se vide et le fil s'ouvre sur la bulle du message
    /// (vue provisoire du store) ; un refus du harness retire ce fil et rend le brouillon.
    fn launch(
        &mut self,
        consigne: String,
        goal: GoalStart,
        (choice, mode): (ModelChoiceState, PermissionMode),
        watch: Option<Confirmed>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // US14 : la demande revalidée pour ce texte exact part une fois, jamais deux.
        let correction = watch.as_ref().map(|w| {
            let store = self.store.read(cx);
            CorrectionDraft { id: w.id().to_owned(), profile: store.draft_profile(), epoch: store.epoch }
        });
        if let Some(fix) = &correction
            && let Err(why) = correction::launching(&fix.id, cx)
        {
            self.refusal = Some((why.text(), false));
            cx.notify();
            return;
        }
        self.busy = true;
        let files = self.attach.read(cx).files(cx);
        let fast = self.fast(&choice);
        let (bound, chosen) = self.instance(cx);
        let repo = self.store.read(cx).draft_project(self.slot).cloned();
        // Ce que la ligne a annoncé : la session ne démarre pas si le harness dit autre chose maintenant.
        let announced: Option<Option<FolderKind>> = repo.as_ref().map(|_| match self.folder_state(repo.as_deref(), cx) {
            Some(FolderState::Ready(kind)) => Some(kind),
            _ => None,
        });
        let task = NewTask {
            repo: repo.clone(),
            engine: self.engine.clone(),
            placement: Some(self.placement(cx)),
            mode: Some(mode),
            consigne,
            goal: match &goal {
                GoalStart::Define(definition) => Some(definition.clone()),
                _ => None,
            },
            model: choice.model,
            effort: choice.effort,
            instance: if bound == Some(true) { chosen } else { None },
            account: self.account(cx),
            attachments: files.iter().map(|f| AttachmentInput { name: f.name.clone(), content: f.content.clone() }).collect(),
            fast,
            announced,
            roots: self.departing_roots(cx),
            continuation: self.store.read(cx).continuation(self.slot).cloned(),
            ..Default::default()
        };
        if self.store.read(cx).has_managed_choice(self.slot) {
            self.launch_copy(task, files, cx);
            return;
        }
        let slot = self.slot;
        let armed = self.goal_mode(cx);
        let goal_confirmed = matches!(goal, GoalStart::Confirmed);
        let defining = matches!(goal, GoalStart::Define(_));
        let (id, start) = self.store.update(cx, |s, cx| s.begin_draft_start(task, slot, watch, cx));
        // La dernière frappe peut précéder son événement Change. Garder la valeur du champ
        // pour un éventuel refus et le vider avant que cet événement relise le texte envoyé.
        let drafts = DraftsStore::global(cx);
        let kept = inser_agents::compose::drafts::Draft { text: self.text(cx), files };
        self.input.update(cx, |input, cx| input.set_value(String::new(), window, cx));
        drafts.update(cx, |d, cx| {
            d.set_goal_mode(slot.key(), false, cx);
            d.set_draft(slot.key(), empty_draft(), cx);
        });
        let s = self.store.read(cx);
        // Un refus immédiat ne crée aucune ligne : le volet garde le brouillon, pas une session inconnue.
        let target = s.draft_index(slot)
            .filter(|_| s.view == View::Sessions && s.draft_project(slot) == repo.as_ref() && s.tasks.contains_key(&id));
        let opened = target.is_some();
        if let Some(index) = target {
            self.store.update(cx, |s, cx| {
                s.focus_pane(index, cx);
                s.set_draft_project(slot, None, cx);
                s.open_session(&id, false, cx);
            });
        }
        // Le démarrage continue même si la fenêtre quitte cet écran entre-temps.
        cx.spawn(async move |this, cx| {
            let outcome = start.await;
            cx.update(|cx| {
                if let Some(fix) = &correction {
                    correction::started(&fix.id, slot, &outcome, cx);
                }
                let started = match &outcome {
                    StartOutcome::Admitted { task, current: true } => Some(task.clone()),
                    _ => None,
                };
                let _ = this.update(cx, |this, cx| {
                    this.busy = false;
                    // Refusé : la ligne relit le dossier et dit ce qui vaut maintenant.
                    if started.is_none() {
                        this.reread += 1;
                        this.read_folder(cx);
                    }
                    cx.notify();
                });
                // Un accusé tardif vaut envoi, sans action sur la nouvelle connexion.
                if (correction.is_some() || defining || goal_confirmed) && matches!(outcome, StartOutcome::Admitted { current: false, .. }) {
                    return;
                }
                let store = AgentsStore::global(cx);
                match started {
                    Some(id) if goal_confirmed => store.update(cx, |s, cx| s.confirm_goal(&id, cx)),
                    // L'objectif part avec la création. On ne fait que relire son état.
                    Some(id) => {
                        if let GoalStart::Define(definition) = goal {
                            store
                                .update(cx, |s, cx| {
                                    s.agree_goal(&id, definition, cx);
                                    s.refresh_goal(&id, cx)
                                })
                                .detach();
                        }
                    }
                    None => {
                        // Ne jamais remettre le texte refusé dans le projet d'une autre demande.
                        let drafts = DraftsStore::global(cx);
                        let now = drafts.read(cx).draft(slot.key());
                        let s = store.read(cx);
                        let changed_project = s.draft_project(slot).is_some_and(|p| Some(p) != repo.as_ref());
                        if changed_project || !now.text.is_empty() || !now.files.is_empty() || drafts.read(cx).goal_mode(slot.key())
                            || correction.as_ref().is_some_and(|fix| !fix.can_restore(slot, s, drafts.read(cx)))
                        {
                            let kept = std::rc::Rc::new(kept);
                            if let Some(fix) = &correction {
                                PrCorrections::global(cx).update(cx, |c, cx| {
                                    c.ledger.save_draft(&fix.id, kept.clone());
                                    cx.notify();
                                });
                            }
                            offer_unsent(kept, repo, correction, armed, cx);
                            return;
                        }
                        drafts.update(cx, |d, cx| {
                            if let Some(fix) = &correction { d.mark_correction(slot.key(), &fix.id); }
                            d.set_goal_mode(slot.key(), armed, cx);
                            d.set_draft(slot.key(), kept, cx);
                        });
                        // Texte et projet restent liés même si le volet a été masqué ou fermé entre-temps.
                        if opened && store.read(cx).draft_project(slot).is_none() {
                            store.update(cx, |s, cx| s.set_draft_project(slot, repo, cx));
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn on_enter(&mut self, _: &ComposerEnter, window: &mut Window, cx: &mut Context<Self>) {
        if self.mention_key("enter", window, cx) {
            return;
        }
        self.submit(window, cx);
    }

    fn on_up(&mut self, _: &ComposerUp, window: &mut Window, cx: &mut Context<Self>) {
        if !self.mention_key("up", window, cx) {
            cx.propagate();
        }
    }

    fn on_down(&mut self, _: &ComposerDown, window: &mut Window, cx: &mut Context<Self>) {
        if !self.mention_key("down", window, cx) {
            cx.propagate();
        }
    }

    fn on_tab(&mut self, _: &ComposerTab, window: &mut Window, cx: &mut Context<Self>) {
        if !self.mention_key("tab", window, cx) {
            cx.propagate();
        }
    }

    fn on_escape(&mut self, _: &ComposerEscape, window: &mut Window, cx: &mut Context<Self>) {
        let ended = self.composition.takes_escape(&self.input, window, cx);
        if !dictation::escape(self.slot.key(), cx) && !ended && !self.mention_key("escape", window, cx) {
            cx.propagate();
        }
    }

    fn session_command_notice() -> &'static str {
        tr("Open an existing session to use this command.", "Ouvre une session existante pour utiliser cette commande.")
    }

    fn send_button(&self, enabled: bool, th: &ThreadTheme, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.busy;
        // Une commande réservée ne lance rien. Son refus reste accessible au clic
        // même si le moteur ou le dossier du nouveau fil n’est pas encore choisi.
        let reserved = session_command(&self.text(cx)).is_some();
        let enabled = !busy && (reserved || enabled);
        let label: SharedString = if busy {
            tr("Starting session", "Lancement de la session")
        } else if reserved {
            Self::session_command_notice()
        } else {
            tr("Send (Enter)", "Envoyer (Entrée)")
        }.into();
        let (bg, fg) = if enabled { (th.message_action, th.message_action_fg) } else { (alpha(th.foreground, 0.12), th.muted_fg) };
        let hover = inser_ui::tokens::mix(th.message_action, 0.9, th.background);
        let icon = if busy {
            crate::ui::spinning("quick-start-send-spin", Lucide::LoaderCircle, 14.0)
        } else {
            Icon::default().data(SEND_ARROW.as_bytes()).with_size(px(14.0)).into_any_element()
        };
        div()
            .id("quick-start-send")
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
                d.cursor_pointer()
                    .when(!th.studio, |d| d.shadow(vec![BoxShadow {
                        color: alpha(th.message_action, 0.24).into(),
                        offset: point(px(0.0), px(1.0)),
                        blur_radius: px(2.0),
                        spread_radius: px(0.0),
                        inset: false,
                    }]))
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if !reserved || session_command(&this.text(cx)).is_some() {
                            this.submit(w, cx);
                        }
                    }))
            })
            .tooltip(move |w, cx| inser_ui::primitives::tooltip(label.clone(), w, cx))
            .child(icon)
            .into_any_element()
    }

    /// Puce du projet et son menu vers le haut : « Sans projet », puis les dépôts connus, puis
    /// « Choisir un dossier… ».
    fn project_chip(&self, repos: &[KnownRepo], th: &ThreadTheme, cx: &mut Context<Self>) -> AnyElement {
        let repo = self.store.read(cx).draft_project(self.slot).cloned();
        let bash = self.store.read(cx).is_bash();
        let remote = self.store.read(cx).bash_paths_remote();
        let mut options = project_options(repos, repo.as_deref());
        // Un Bash d'avant la 0.3.0 exige un projet.
        let bash = bash && !self.store.read(cx).bash_no_project;
        if bash {
            options.retain(|option| option.0.is_some());
        }
        let current = repo.as_ref().and_then(|r| options.iter().find(|o| o.0.as_deref() == Some(r.as_str())));
        let label = current.map(|c| c.1.clone()).unwrap_or_else(|| if bash { tr("Choose a project", "Choisir un projet") } else { tr("No project", "Sans projet") }.into());
        let tip: SharedString = match current {
            Some(c) => tr_format!("Project · {}", "Projet : {}", c.2).into(),
            None if remote => tr("Select a folder on the Linux machine", "Sélectionner un dossier sur la machine Linux").into(),
            None if bash => tr("Select the project folder", "Sélectionner le dossier du projet").into(),
            None => tr("No project · Private folder for this session", "Sans projet · Dossier réservé à cette session").into(),
        };
        let staged = self.store.read(cx).staged_worktree(self.slot).cloned();
        let label = match &staged {
            // La ligne au-dessus du message dit qu'il reste à créer.
            Some(name) => format!("{label} · {name}"),
            None => label,
        };
        let copy = self.copy_action(cx);
        let has_copy = self.store.read(cx).has_managed_choice(self.slot);
        let icon = if has_copy || staged.is_some() || repo.as_deref().and_then(worktree_of).is_some() {
            Lucide::GitBranch
        } else if current.is_some() {
            Lucide::FolderGit2
        } else {
            Lucide::Folder
        };
        let menu = self.project_menu.clone();
        let (open, active, focus) = (menu.read(cx).open, menu.read(cx).active, menu.read(cx).focus.clone());
        // Les projets, « Choisir un dossier… », puis l'import d'historiques (US34), puis (US19)
        // des dossiers supplémentaires, seulement autour d'un projet de cette machine.
        let pick_at = options.len();
        let import_at = options.len() + 1;
        let add_extra = self.can_add_extra_folder(cx);
        let extra_at = options.len() + 2;
        // Garder les actions du projet ensemble, avant le fil distant indépendant.
        let offers_worktrees = !has_copy && self.store.read(cx).worktrees_offered(repo.as_deref());
        let copy_at = extra_at + usize::from(add_extra);
        let worktrees_at = copy_at + usize::from(copy.is_some());
        let ssh_at = worktrees_at + usize::from(offers_worktrees);
        let offers_ssh = inser_agents_ui::ssh::available(cx);
        let count = ssh_at + usize::from(offers_ssh);
        let enabled = vec![true; count];
        let checked = options.iter().position(|o| o.0 == repo);
        let hover = th.accent;
        let th = *th;
        let this = cx.entity();
        let toggle = menu.clone();
        let toggle_enabled = enabled.clone();
        div()
            .relative()
            .flex()
            .flex_none()
            .child(
                subchip("project-chip", &th)
                    .test_support()
                    // `subchip` ne pose que la forme : le rôle et le nom se donnent ici, comme pour les autres puces.
                    .role(gpui_kit::Role::Button)
                    .aria_label(label.clone())
                    .aria_description(tip.clone())
                    .aria_expanded(open)
                    .cursor_pointer()
                    .when(open, |d| d.bg(hover))
                    .hover(move |s| s.bg(hover))
                    .when(current.is_some() && !open, |d| d.tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx)))
                    .on_click(move |_, w, cx| {
                        let start = initial_index(&toggle_enabled, checked);
                        toggle.update(cx, |m, cx| {
                            m.toggle(start, w, cx);
                            cx.notify();
                        })
                    })
                    .child(Icon::new(icon).with_size(th.rem(0.875)))
                    .child(div().max_w(th.rem(12.0)).truncate().child(label))
                    .child(Icon::new(Lucide::ChevronDown).with_size(th.rem(0.75))),
            )
            .when(open, |d| {
                let (key_menu, close_menu) = (menu.clone(), menu.clone());
                let key_this = this.clone();
                let key_options = options.clone();
                let mut items: Vec<AnyElement> = options
                    .iter()
                    .enumerate()
                    .map(|(i, (value, name, detail))| {
                        let loose = value.is_none();
                        let (menu, this, value) = (menu.clone(), this.clone(), value.clone());
                        MenuItem::new(("project", i))
                            .name(name.clone())
                            .checked(Some(i) == checked)
                            .active(Some(i) == active)
                            .on_select(move |_, w, cx| {
                                menu.update(cx, |m, cx| {
                                    m.close(None, w, cx);
                                    cx.notify();
                                });
                                this.update(cx, |q, cx| q.choose_project(value.clone(), w, cx));
                            })
                            .child(option_icon(if loose { Lucide::Folder } else { Lucide::FolderGit2 }, &th))
                            .child(option_text(name.clone(), detail.clone(), &th))
                            .into_any_element()
                    })
                    .collect();
                let (pick_menu, pick_this) = (menu.clone(), this.clone());
                items.push(
                    MenuItem::new(("project", options.len()))
                        .name(tr("Choose a folder…", "Choisir un dossier…"))
                        .active(active == Some(options.len()))
                        .on_select(move |_, w, cx| {
                            pick_menu.update(cx, |m, cx| {
                                m.close(None, w, cx);
                                cx.notify();
                            });
                            pick_this.update(cx, |q, cx| q.pick_folder(cx));
                        })
                        .child(option_icon(Lucide::FolderOpen, &th))
                        .child(option_text(tr("Choose a folder…", "Choisir un dossier…").into(), if remote {
                            tr("Absolute path on the Linux machine", "Chemin absolu sur la machine Linux")
                        } else {
                            tr("A Git repository or a regular folder", "Un dépôt git ou un simple dossier")
                        }.into(), &th))
                        .into_any_element(),
                );
                let (import_menu, import_this) = (menu.clone(), this.clone());
                items.push(
                    MenuItem::new(("project", import_at))
                        .name(tr("Import a Codex or Claude history…", "Importer un historique Codex ou Claude…"))
                        .active(active == Some(import_at))
                        .on_select(move |_, w, cx| {
                            import_menu.update(cx, |m, cx| {
                                m.close(None, w, cx);
                                cx.notify();
                            });
                            import_this.update(cx, |q, cx| q.open_imports(w, cx));
                        })
                        .child(option_icon(Lucide::FileInput, &th))
                        .child(option_text(
                            tr("Import a Codex or Claude history…", "Importer un historique Codex ou Claude…").into(),
                            tr("Read-only archive, nothing is sent", "Archive en lecture seule, rien n’est envoyé").into(),
                            &th,
                        ))
                        .into_any_element(),
                );
                if add_extra {
                    let (add_menu, add_this) = (menu.clone(), this.clone());
                    items.push(
                        MenuItem::new(("project", extra_at))
                            .name(tr("Add folders to this session…", "Ajouter des dossiers à cette session…"))
                            .active(active == Some(extra_at))
                            .on_select(move |_, w, cx| {
                                add_menu.update(cx, |m, cx| {
                                    m.close(None, w, cx);
                                    cx.notify();
                                });
                                add_this.update(cx, |q, cx| q.add_extra_folder(cx));
                            })
                            .child(option_icon(Lucide::FolderPlus, &th))
                            .child(option_text(
                                tr("Add folders to this session…", "Ajouter des dossiers à cette session…").into(),
                                tr("Direct access on this computer, without isolation", "Accès direct sur cet ordinateur, sans isolation").into(),
                                &th,
                            ))
                            .into_any_element(),
                    );
                }
                if offers_worktrees {
                    let (wt_menu, wt_this) = (menu.clone(), this.clone());
                    items.push(
                        MenuItem::new(("project", worktrees_at))
                            .name("Worktrees…")
                            .active(active == Some(worktrees_at))
                            .on_select(move |_, w, cx| {
                                wt_menu.update(cx, |m, cx| {
                                    m.close(None, w, cx);
                                    cx.notify();
                                });
                                wt_this.update(cx, |q, cx| q.open_worktrees(cx));
                            })
                            .child(option_icon(Lucide::GitBranch, &th))
                            .child(option_text("Worktrees…".into(), tr("Work in a separate Git copy · /wt", "Travailler dans une copie Git à part · /wt").into(), &th))
                            .into_any_element(),
                    );
                }
                if let Some(action) = copy.clone() {
                    let (copy_menu, copy_this) = (menu.clone(), this.clone());
                    let (name, detail) = action.labels();
                    items.insert(
                        copy_at,
                        MenuItem::new(("project", copy_at))
                            .name(name)
                            .active(active == Some(copy_at))
                            .on_select(move |_, w, cx| {
                                copy_menu.update(cx, |m, cx| {
                                    m.close(None, w, cx);
                                    cx.notify();
                                });
                                copy_this.update(cx, |q, cx| q.apply_copy_action(&action, w, cx));
                            })
                            .child(option_icon(Lucide::GitBranch, &th))
                            .child(option_text(name.into(), detail.into(), &th))
                            .into_any_element(),
                    );
                }
                if offers_ssh {
                    let (ssh_menu, ssh_this) = (menu.clone(), this.clone());
                    let label = tr("SSH thread…", "Fil SSH…");
                    items.push(
                        MenuItem::new("project-ssh")
                            .name(label)
                            .active(active == Some(ssh_at))
                            .on_select(move |_, w, cx| {
                                // À faible hauteur, l'option peut recouvrir une autre commande.
                                cx.stop_propagation();
                                ssh_menu.update(cx, |m, cx| {
                                    m.close(None, w, cx);
                                    cx.notify();
                                });
                                ssh_this.update(cx, |q, cx| q.open_ssh(w, cx));
                            })
                            .child(option_icon(Lucide::Monitor, &th))
                            .child(option_text(label.into(), tr("Linux server · manual connection", "Serveur Linux · connexion manuelle").into(), &th))
                            .into_any_element(),
                    );
                }
                d.child(
                    MenuPopup::localized("project-menu", "Project", "Projet")
                        .align(MenuAlign::Start)
                        .active_index(active)
                        .width(th.rem(18.0))
                        .max_height(th.rem(if copy.is_some() { 26.0 } else { 22.0 }))
                        .track_focus(&focus)
                        .on_key(move |key, w, cx| match key {
                            MenuKey::Close => key_menu.update(cx, |m, cx| {
                                m.close(None, w, cx);
                                cx.notify();
                            }),
                            MenuKey::Step(step) => key_menu.update(cx, |m, cx| {
                                m.active = step_index(&enabled, m.active, step);
                                cx.notify();
                            }),
                            MenuKey::Activate => {
                                let Some(i) = key_menu.read(cx).active else { return };
                                key_menu.update(cx, |m, cx| {
                                    m.close(None, w, cx);
                                    cx.notify();
                                });
                                match key_options.get(i) {
                                    Some((value, ..)) => {
                                        let value = value.clone();
                                        key_this.update(cx, |q, cx| q.choose_project(value, w, cx));
                                    }
                                    None if i == pick_at => key_this.update(cx, |q, cx| q.pick_folder(cx)),
                                    None if i == import_at => key_this.update(cx, |q, cx| q.open_imports(w, cx)),
                                    None if add_extra && i == extra_at => key_this.update(cx, |q, cx| q.add_extra_folder(cx)),
                                    None if offers_worktrees && i == worktrees_at => key_this.update(cx, |q, cx| q.open_worktrees(cx)),
                                    None if offers_ssh && i == ssh_at => key_this.update(cx, |q, cx| q.open_ssh(w, cx)),
                                    None if i == copy_at => {
                                        if let Some(action) = &copy { key_this.update(cx, |q, cx| q.apply_copy_action(action, w, cx)); }
                                    }
                                    None => {}
                                }
                            }
                        })
                        .on_close(move |w, cx| {
                            close_menu.update(cx, |m, cx| {
                                m.close(None, w, cx);
                                cx.notify();
                            })
                        })
                        .children(items),
                )
            })
            .into_any_element()
    }

    fn open_ssh(&self, window: &mut Window, cx: &mut Context<Self>) {
        // Les réglages rendent le focus à leur point de départ. Le menu vient de disparaître.
        self.focus(window, cx);
        inser_agents_ui::ssh::open(window, cx);
    }

    fn choose_project(&mut self, repo: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.intent += 1;
        DraftsStore::global(cx).update(cx, |d, cx| d.end_folder_pick(self.slot.key(), None, cx));
        self.store.update(cx, |s, cx| s.set_draft_project(self.slot, repo, cx));
        self.focus(window, cx);
    }

    /// Un dossier de la machine, choisi dans la fenêtre du système.
    fn pick_folder(&mut self, cx: &mut Context<Self>) {
        self.intent += 1;
        if self.store.read(cx).bash_paths_remote() {
            self.store.update(cx, |s, cx| {
                if let Some(i) = s.draft_index(self.slot) {
                    s.focus_pane(i, cx);
                }
                s.set_adding_project(true, cx);
            });
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Choose the project folder", "Choisir le dossier du projet").into()),
        });
        let slot = self.slot;
        let intent = self.intent;
        let drafts = DraftsStore::global(cx);
        let corrections = PrCorrections::global(cx);
        let marked = drafts.read(cx).correction_id(slot.key()).map(str::to_owned);
        let generation = drafts.read(cx).draft_generation(slot.key());
        let request = marked.as_ref().map(|_| drafts.update(cx, |d, cx| d.begin_folder_pick(slot.key(), cx)));
        let store = self.store.clone();
        let before = self.store.read(cx).draft_project(slot).cloned();
        let profile = self.store.read(cx).draft_profile();
        cx.notify();
        let project = marked.as_deref().and_then(|id| {
            let record = corrections.read(cx).ledger.record(id)?;
            let inser_agents::review::actions::correction::Destination::NewSession { project } = &record.proposal.destination else { return None };
            (record.proposal.key.profile == self.store.read(cx).draft_profile()).then(|| project.clone())
        });
        let background = cx.background_executor().clone();
        #[cfg(test)]
        let probe = cx.try_global::<SondeTest>().and_then(|p| p.0.borrow_mut().take());
        cx.spawn(async move |this, cx| {
            let choice = match picked.await {
                Ok(Ok(paths)) => Ok(paths.and_then(|paths| paths.into_iter().next())),
                _ => Err(tr("Couldn’t open the folder picker. Try again.", "Impossible d’ouvrir le sélecteur de dossier. Réessaie.")),
            };
            let choice = match choice {
                Ok(Some(path)) => match path.into_os_string().into_string() {
                    Ok(path) => Ok(Some(path)),
                    Err(path) if marked.is_none() => Ok(Some(path.to_string_lossy().into_owned())),
                    Err(_) => Err(tr(
                        "Can’t read this folder’s name. Choose the original project.",
                        "Le nom du dossier est illisible. Choisis le projet d’origine.",
                    )),
                },
                Ok(None) => Ok(None),
                Err(why) => Err(why),
            };
            let choice = match (choice, project) {
                (Ok(Some(path)), Some(project)) if path != project => background.spawn(async move {
                    #[cfg(test)]
                    if let Some(wait) = probe {
                        let result = wait.await.unwrap();
                        return correction::picked_project(path, &project, |_| result.clone());
                    }
                    correction::picked_project(path, &project, inser_agents::new_session::roots::local_probe)
                }).await.map(Some).map_err(|_| tr(
                    "Couldn’t verify this folder. The selected project hasn’t changed.",
                    "Impossible de vérifier ce dossier. Le projet sélectionné reste inchangé.",
                )),
                (choice, _) => choice,
            };
            if let Some(request) = request {
                cx.update(|cx| {
                    if !drafts.update(cx, |d, cx| d.end_folder_pick(slot.key(), Some(request), cx)) { return; }
                    let d = drafts.read(cx);
                    let s = store.read(cx);
                    if d.draft_generation(slot.key()) != generation || d.correction_id(slot.key()) != marked.as_deref()
                        || s.draft_profile() != profile || s.draft_project(slot) != before.as_ref() { return; }
                    match choice {
                        Ok(Some(path)) => store.update(cx, |s, cx| s.set_draft_project(slot, Some(path), cx)),
                        Ok(None) => {}
                        Err(why) => {
                            let _ = this.update(cx, |view, cx| {
                                view.refusal = Some((why.into(), false));
                                cx.notify();
                            });
                        }
                    }
                });
                return;
            }
            let _ = this.update(cx, |this, cx| {
                if this.intent != intent || drafts.read(cx).correction_id(slot.key()).is_some() { return; }
                match choice {
                    Ok(Some(path)) => this.store.update(cx, |s, cx| s.set_draft_project(slot, Some(path), cx)),
                    Ok(None) => {}
                    Err(why) => {
                        this.refusal = Some((why.into(), false));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// US34 : le panneau d'import est ouvert.
    pub fn imports_open(&self) -> bool {
        self.imports.is_some()
    }

    pub fn import_panel(&self) -> Option<Entity<imports::ImportHistoryPanel>> {
        self.imports.as_ref().map(|(panel, _)| panel.clone())
    }

    /// US34 : ouvre le panneau d'import pour le profil en service, avec les libellés des comptes
    /// déjà connus (aucun profil ni secret n'est lu) ; le focus passe au panneau.
    pub fn open_imports(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.imports.is_none() {
            let s = self.store.read(cx);
            let profile = s.draft_profile();
            let offered: Vec<_> = offered_engines(&s.engines).into_iter().cloned().collect();
            let mut accounts: Vec<String> = account_options(s, &offered).into_iter().map(|a| a.label).collect();
            accounts.sort();
            accounts.dedup();
            let busy = s.reserved_draft_slots();
            let picked = self.accounts.clone();
            let storage = inser_agents::persist::storage(cx);
            let panel = cx.new(|cx| {
                let mut panel = imports::ImportHistoryPanel::new(storage, profile, accounts, cx);
                panel.set_busy_slots(busy);
                panel.set_picked_accounts(picked);
                panel
            });
            let events = cx.subscribe_in(&panel, window, |q, _, event: &imports::ImportPanelEvent, window, cx| q.on_import_event(event, window, cx));
            self.imports = Some((panel, events));
            self.imports_notice = None;
        }
        window.focus(&self.imports_focus, cx);
        cx.notify();
    }

    /// Referme le panneau d'import ; le champ reprend le focus, le brouillon est intact. Un import
    /// en cours continue jusqu'au bout et reste reconnu à la prochaine ouverture.
    pub fn close_imports(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.imports.take().is_some() {
            self.focus(window, cx);
            cx.notify();
        }
    }

    /// Le panneau suit le store : volets en cours de démarrage, et fermeture si le profil change
    /// (rien n'est alors écrit ni copié pour l'ancien profil).
    fn sync_imports(&mut self, cx: &mut Context<Self>) {
        let Some((panel, _)) = &self.imports else { return };
        let s = self.store.read(cx);
        let (profile, busy) = (s.draft_profile(), s.reserved_draft_slots());
        if panel.read(cx).profile() != profile {
            self.imports = None;
            self.imports_notice = Some(ImportsNotice::ProfileChanged);
            return;
        }
        panel.update(cx, |p, _| p.set_busy_slots(busy));
    }

    /// Des extraits viennent d'être copiés dans un brouillon libre : il s'ouvre avec le projet du
    /// fil, sans rien envoyer. Un volet qui démarre entre-temps n'est pas pris.
    fn on_import_event(&mut self, event: &imports::ImportPanelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let imports::ImportPanelEvent::OpenDraft { slot, project } = event;
        let (slot, project) = (*slot, project.clone());
        let opened = self.store.update(cx, |s, cx| s.open_draft(slot, Some(project), cx));
        if opened {
            self.close_imports(window, cx);
        } else {
            self.imports_notice = Some(ImportsNotice::DraftStarting);
            cx.notify();
        }
    }
}

#[derive(Clone)]
struct CorrectionDraft {
    id: String,
    profile: String,
    epoch: u64,
}

impl CorrectionDraft {
    fn same_profile(&self, s: &AgentsStore) -> bool {
        // La coupure oublie le profil du lien. Seul un nouvel abonnement
        // peut changer de profil et il change aussi l’époque.
        self.profile == s.draft_profile() || (s.epoch == self.epoch && s.link != HarnessLink::Ready)
    }

    fn can_restore(&self, slot: DraftSlot, s: &AgentsStore, drafts: &DraftsStore) -> bool {
        self.same_profile(s) && !s.starting_draft_slots().contains(&slot) && drafts.correction_free(slot.key()).is_ok()
    }
}

/// Un deuxième brouillon a été commencé pendant l'attente. La récupération est explicite et
/// reste disponible si la place est encore occupée. Aucune consigne ne repart à ce stade.
fn offer_unsent(
    kept: std::rc::Rc<inser_agents::compose::drafts::Draft>, repo: Option<String>, correction: Option<CorrectionDraft>,
    armed: bool, cx: &mut App,
) {
    use inser_agents::toasts::{ToastAction, ToastOptions, Tone, toast};
    let project = repo.as_deref().map(|p| shown_project(&repo_name(p))).unwrap_or_else(|| tr("No project", "Sans projet").into());
    let store = AgentsStore::global(cx);
    let other_profile = correction.as_ref().is_some_and(|fix| !fix.same_profile(store.read(cx)));
    let is_correction = correction.is_some();
    let action = ToastAction::new(tr("Restore", "Récupérer"), move |cx| {
        restore_unsent(kept.clone(), repo.clone(), correction.clone(), armed, cx);
    });
    let message = if other_profile {
        tr("Correction draft. Return to the original profile to restore it.",
            "Brouillon de correction. Reviens au profil d’origine pour le récupérer.").into()
    } else if is_correction {
        tr_format!("Correction draft · {project}. Clear the new session field to restore it.",
            "Brouillon de correction · {project}. Libère le champ de la nouvelle session pour le récupérer.")
    } else {
        tr_format!(
            "Unsent draft · {project}. Clear the new session field to restore it.",
            "Brouillon non envoyé · {project}. Libère le champ de la nouvelle session pour le récupérer."
        )
    };
    toast(cx, message, Tone::Warning, ToastOptions { action: Some(action), duration: Some(0) });
}

fn restore_unsent(
    kept: std::rc::Rc<inser_agents::compose::drafts::Draft>, repo: Option<String>, correction: Option<CorrectionDraft>,
    armed: bool, cx: &mut App,
) {
    let store = AgentsStore::global(cx);
    let drafts = DraftsStore::global(cx);
    let now = drafts.read(cx).draft(NEW_DRAFT);
    if !now.text.is_empty() || !now.files.is_empty() || drafts.read(cx).goal_mode(NEW_DRAFT)
        || correction.as_ref().is_some_and(|fix| !fix.can_restore(correction::SLOT, store.read(cx), drafts.read(cx)))
    {
        offer_unsent(kept, repo, correction, armed, cx);
        return;
    }
    if let Some(fix) = &correction && !PrCorrections::global(cx).update(cx, |c, cx| {
        let restored = c.ledger.restore_draft(&fix.id, &kept, NEW_DRAFT);
        if restored { cx.notify(); }
        restored
    }) {
        return;
    }
    drafts.update(cx, |d, cx| {
        if let Some(fix) = &correction { d.mark_correction(NEW_DRAFT, &fix.id); }
        d.set_goal_mode(NEW_DRAFT, armed, cx);
        d.set_draft(NEW_DRAFT, (*kept).clone(), cx);
    });
    store.update(cx, |s, cx| s.new_session(repo, cx));
}

/// Une ligne d'avis au-dessus du champ (12 px, comme la ligne du dossier) : icône, texte, actions,
/// qui passent à la ligne dans une fenêtre étroite.
fn notice_row(
    id: &'static str,
    icon: AnyElement,
    color: impl Into<gpui_kit::Hsla>,
    text: String,
    actions: Vec<AnyElement>,
    cx: &App,
) -> AnyElement {
    div()
        .mb(px(10.0))
        .flex()
        .flex_wrap()
        .min_w_0()
        .items_start()
        .gap(px(6.0))
        .px(px(4.0))
        .text_size(typography::scaled(typography::size::XS, cx))
        .text_color(color.into())
        .child(div().mt(px(1.0)).flex_none().child(icon))
        // Une largeur minimale au texte : faute de place, les actions passent à la ligne au lieu
        // de l'écraser en colonne.
        .child(div().id(id).test_support().role(gpui_kit::Role::Label).aria_label(text.clone()).flex_1().min_w(px(200.0)).child(text))
        .when(!actions.is_empty(), |d| d.child(div().flex().flex_none().gap(px(10.0)).children(actions)))
        .into_any_element()
}

/// Une action en texte, focalisable au clavier.
fn text_action(
    id: &'static str,
    label: &'static str,
    description: &'static str,
    fg: impl Into<gpui_kit::Hsla>,
    ring: gpui_kit::Rgba,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = fg.into();
    Button::new(id)
        .accessibility_label(label)
        .aria_description(description)
        .focus_visible(move |d| d.shadow(vec![focus_ring(ring)]))
        // 2 px autour du texte et l'interligne qui contient les jambages : l'anneau de focus,
        // intérieur, ne passe pas sous les lettres.
        .p(px(2.0))
        .line_height(gpui_kit::relative(1.3))
        .rounded(px(4.0))
        .flex_none()
        .text_color(fg)
        .cursor_pointer()
        .hover(|d| d.underline())
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

fn option_icon(icon: Lucide, th: &ThreadTheme) -> impl IntoElement {
    div().mt(px(2.0)).flex_none().text_color(th.muted_fg).child(Icon::new(icon).with_size(th.rem(1.0)))
}

fn option_text(name: String, detail: String, th: &ThreadTheme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .child(div().text_size(th.text(typography::size::BODY)).child(name))
        .child(div().truncate().text_size(th.text(typography::size::XS)).text_color(th.muted_fg).child(detail))
}

impl Render for QuickStart {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        inser_agents_ui::ssh::resume_draft(self.slot, &self.input, window, cx);
        let th = ThreadTheme::get(cx);
        if self.field_rows != th.composer_rows() {
            self.field_rows = th.composer_rows();
            self.input.update(cx, |input, cx| input.set_auto_grow(th.composer_rows(), 9, cx));
        }
        let room = self.pane.unwrap_or_else(|| window.viewport_size());
        let compact = self.pane.is_some() && room.width < px(360.);
        let t = *inser_ui::TokensExt::tokens(&**cx);
        if let Some((panel, _)) = &self.imports {
            return self.imports_view(panel.clone(), compact, &th, cx);
        }
        let s = self.store.read(cx);
        let repo = s.draft_project(self.slot).cloned();
        let link = s.link.clone();
        let engines = s.engines.clone();
        let offered: Vec<_> = offered_engines(&engines).into_iter().cloned().collect();
        let arrived = !offered.is_empty();
        let engines_pending = s.engines_pending();
        let shown = engines_shown(&link, &s.engines_read, &engines);
        let repos = s.known_repos(cx);
        let bash = s.is_bash();
        let goal = self.goal_mode(cx);
        let staged = s.staged_worktree(self.slot).cloned();
        let working = repo.as_deref().filter(|_| staged.is_none()).and_then(|r| s.working_in(r)).map(|t| shown_title(&s.title_of(&t.task_id)));
        let folder = self.folder_state(repo.as_deref(), cx);
        let descriptor = engines.iter().find(|e| e.id == self.engine).cloned();
        let (bound, chosen) = self.instance(cx);
        let choice = self.choice(cx);
        let resolution = self.resolution(&choice, cx);
        let mut line = self.announcement(repo.as_deref(), folder.as_ref(), resolution.mode, cx);
        let sendable = self.can_send_once(dictation::awaited(self.slot.key(), goal, cx), &resolution, cx);
        let account = self.account(cx);
        let accounts = account_options(self.store.read(cx), &offered);
        let shown_account = self.store.read(cx).account_on(&self.engine, account.as_deref()).map(|a| a.account.id.clone());
        if !bash && line.ready && arrived && TaskDefaultsStore::global(cx).read(cx).defaults.workers {
            let kind = match &folder {
                Some(FolderState::Ready(kind)) if repo.is_some() => Some(kind),
                _ => None,
            };
            let s = self.store.read(cx);
            let detail = s.worker_start_issue(&self.engine, Placement::Worktree, resolution.mode)
                .or_else(|| {
                    let kind = kind.filter(|kind| kind.kind == Placement::Folder);
                    (kind.is_some() || repo.is_none())
                        .then(|| s.worker_start_issue(&self.engine, Placement::Folder, resolution.mode)).flatten()
                })
                .unwrap_or(tr("Workers allowed. Each worker uses quota.", "Travailleurs autorisés. Chacun consomme du quota."));
            line.text.push(' ');
            line.text.push_str(detail);
        }
        if line.ready && self.oversized && !bash {
            line.text.push(' ');
            line.text.push_str(tr("This project is too large for the Kernel to work in place.", "Ce projet est trop gros pour que le Kernel travaille sur place."));
        }
        if line.ready && let (Some(name), Some(repo)) = (&staged, &repo) {
            let place = place_name(repo);
            line.text = if self.busy {
                tr_format!("Creating worktree {name}…", "Création du worktree {name}…")
            } else {
                tr_format!("Sending creates worktree {name} from {place}, on branch wt/{name}.", "L'envoi crée le worktree {name} depuis {place}, sur la branche wt/{name}.")
            };
        }
        let files = self.attach.read(cx).files(cx);
        let text_only = self.store.read(cx).text_only();
        if text_only && !files.is_empty() {
            line.text = bash_files_notice().into();
        }
        let reading = self.attach.read(cx).reading();
        // Un modèle qui écoute peut recevoir le son lui-même, si l'hôte prend des fichiers.
        dictation::reads(self.slot.key(), &self.engine, choice.info.as_ref().map(|i| i.id.as_str()).filter(|_| !text_only), cx);
        let text = self.text(cx);

        let caret = self.caret(cx);
        self.mentions.track(caret);
        let options = self.mention_options(cx);
        let highlighted = self.mentions.highlighted(&text, &options);
        let list_open = self.input.focus_handle(cx).is_focused(window) && self.mentions.is_open(&text, &options);

        let engine_name = descriptor.as_ref().map(|d| d.name.clone()).unwrap_or_else(|| self.engine.clone());
        let missing = (bound == Some(true) && chosen.is_none()).then_some(engine_name.as_str());
        let hint = if compact && arrived && missing.is_none() {
            inser_agents_ui::thread::composer::compact_placeholder(goal, inser_agents::harness::TaskState::Idle, false).to_owned()
        } else {
            draft_placeholder(&shown, &link, missing, goal)
        };
        // Le moteur choisi, quand les réglages lus le montrent inutilisable : la page qui le règle.
        let guide: Option<(String, SettingsPage)> = if let Some(engine) = missing {
            Some((
                tr_format!("No instance is ready for {engine}.", "Aucune instance prête pour {engine}."),
                SettingsPage::Named(NamedPage::Providers),
            ))
        } else if arrived && !bash && let Some(d) = descriptor.as_ref() {
            let s = self.store.read(cx);
            let readiness = readiness_in(s, d, account.as_deref());
            let own_providers = !d.accounts && s.setup.get(&d.id)
                .and_then(|setup| setup.views.get(inser_agents::store::ONLY_ACCOUNT))
                .is_some_and(|view| view.connections.is_some());
            let hint = if readiness == Readiness::SignIn && own_providers {
                let name = &d.name;
                Some(tr_format!(
                    "To start a session with {name}, connect a provider in Settings › Agents › {name}.",
                    "Pour démarrer une session avec {name}, connecte un fournisseur dans Réglages › Agents › {name}."
                ))
            } else {
                engine_guide(&d.name, readiness)
            };
            hint.map(|text| (text, SettingsPage::engine(d.id.clone())))
        } else {
            None
        };
        if hint != self.placeholder {
            self.placeholder = hint.clone();
            self.input.update(cx, |s, cx| s.set_placeholder(hint, window, cx));
        }

        let this = cx.entity();
        let attach = self.attach.clone();
        let dragging_bg = th.accent;

        // La ligne qui annonce ce que fera l'envoi.
        let copy = self.store.read(cx).managed_choice(self.slot);
        let loading = copy.as_ref().map_or_else(
            || repo.is_some() && !matches!(folder, Some(FolderState::Ready(_)) | Some(FolderState::Error(_))),
            |choice| *choice == ManagedChoice::Checking,
        );
        let error = line.tone == AnnounceTone::Error;
        let line_icon = if loading {
            crate::ui::spinning("quick-start-reading", Lucide::LoaderCircle, 14.0)
        } else {
            let icon = if error {
                Lucide::CircleAlert
            } else if repo.is_none() {
                Lucide::SquareDashed
            } else if copy.is_some() || staged.is_some() || repo.as_deref().and_then(worktree_of).is_some()
                || matches!(&folder, Some(FolderState::Ready(kind)) if kind.kind == Placement::Worktree) {
                Lucide::GitBranch
            } else {
                Lucide::Folder
            };
            Icon::new(icon).with_size(px(14.0)).into_any_element()
        };
        let announce_line = div()
            .mb(px(10.0))
            .flex()
            .min_w_0()
            .items_start()
            .gap(px(6.0))
            .px(px(4.0))
            .text_size(typography::scaled(typography::size::XS, cx))
            .text_color(if error { th.destructive } else { th.muted_fg })
            .child(div().mt(px(1.0)).flex_none().child(line_icon))
            .child(
                div()
                    .id("quick-start-announce")
                    .test_support()
                    .role(gpui_kit::Role::Label)
                    .aria_label(line.text.clone())
                    .min_w_0()
                    .child(line.text.clone()),
            )
            .when(error && self.store.read(cx).can_retry_copy(self.slot), |d| {
                d.child(
                    div()
                        .id("quick-start-retry")
                        .role(gpui_kit::Role::Button)
                        .aria_label(tr("Reload project", "Réessayer la lecture du projet"))
                        .flex_none()
                        .text_color(t.fg)
                        .cursor_pointer()
                        .hover(|s| s.underline())
                        .on_click(cx.listener(|q, _, w, cx| {
                            if q.store.read(cx).has_managed_choice(q.slot) {
                                let slot = q.slot;
                                q.refusal = q.store.update(cx, |s, cx| s.choose_managed_copy(slot, cx)).err()
                                    .filter(|message| !matches!(q.store.read(cx).managed_choice(slot), Some(ManagedChoice::Blocked(ref e)) if e == message))
                                    .map(|message| (message, false));
                            } else {
                                q.reread = q.reread.wrapping_add(1);
                                q.read_folder(cx);
                            }
                            q.focus(w, cx);
                            cx.notify();
                        }))
                        .child(tr("Retry", "Réessayer")),
                )
            });

        // Les moteurs : lecture, refus ou liste vide ; à la place de la ligne du dossier, sans
        // rien retirer du champ. « Réessayer » relit les moteurs sur le même lien.
        let engines_notice = engines_line(&shown).map(|text| {
            let loading = shown == EnginesShown::Loading;
            let failed = matches!(shown, EnginesShown::Failed(_));
            let icon = if loading {
                crate::ui::spinning("quick-start-engines-spin", Lucide::LoaderCircle, 14.0)
            } else {
                Icon::new(Lucide::CircleAlert).with_size(px(14.0)).into_any_element()
            };
            let color = if failed { th.destructive } else if loading { th.muted_fg } else { th.warning_fg };
            let mut actions = Vec::new();
            if !loading {
                actions.push(text_action(
                    "quick-start-engines-retry",
                    tr("Retry", "Réessayer"),
                    tr("Read the engines again", "Relire les moteurs"),
                    t.fg,
                    t.accent,
                    cx.listener(|q, _, w, cx| q.retry_engines(w, cx)),
                ));
            }
            // Réglages › Agents n'a rien à proposer sans moteur : la page du paquet du harness.
            if let Some(page) = engines_recovery_page(&shown) {
                actions.push(text_action(
                    "quick-start-engines-settings",
                    tr("Settings › Application", "Réglages › Application"),
                    tr("Open Settings › Application to update or reinstall the harness", "Ouvrir Réglages › Application pour mettre à jour ou réinstaller le harness"),
                    t.fg,
                    t.accent,
                    cx.listener(move |q, _, _, cx| q.open_settings_page(page.clone(), cx)),
                ));
            }
            notice_row("quick-start-engines", icon, color, text, actions, cx)
        });
        let guide_notice = guide.map(|(text, page)| {
            let action = text_action(
                "quick-start-engine-settings",
                tr("Open settings", "Ouvrir les réglages"),
                if matches!(page, SettingsPage::Engine(_)) {
                    tr("Open this engine's settings", "Ouvrir les réglages de ce moteur")
                } else {
                    tr("Open Settings › Providers", "Ouvrir Réglages › Fournisseurs")
                },
                t.fg,
                t.accent,
                cx.listener(move |q, _, _, cx| q.open_settings_page(page.clone(), cx)),
            );
            notice_row("quick-start-engine-guide", Icon::new(Lucide::TriangleAlert).with_size(px(14.0)).into_any_element(), th.warning_fg, text, vec![action], cx)
        });

        let resume = if !self.busy && let Gate::Recheck(id) = correction::gate(self.slot, &self.text(cx), cx) {
            let action = text_action("correction-resume", tr("Check again", "Revérifier"),
                tr("Check this draft against the current link without sending", "Revérifier la liaison de ce brouillon sans envoyer"),
                t.fg, t.accent, cx.listener(move |q, _, w, cx| {
                    q.focus(w, cx);
                    q.resume_correction(&id, cx);
                }));
            Some(notice_row("correction-link", Icon::new(Lucide::Info).with_size(px(14.0)).into_any_element(),
                t.fg_muted, tr("Resume this correction after reconnecting or linking again.",
                    "Reprendre cette correction après une reconnexion ou une nouvelle liaison.").into(), vec![action], cx))
        } else { None };

        let recovery = (self.slot == correction::SLOT).then(|| {
            let fixes = PrCorrections::global(cx);
            let store = self.store.read(cx);
            let profile = store.draft_profile();
            let record = fixes.read(cx).ledger.recoverable(&profile)?;
            let inser_agents::review::actions::correction::Destination::NewSession { project } = &record.proposal.destination else { return None };
            let repo = project.clone();
            let project = shown_project(&repo_name(project));
            let fix = CorrectionDraft { id: record.proposal.id.clone(), profile, epoch: store.epoch };
            let kept = record.recovery.clone()?;
            let action = text_action("correction-restore", tr("Restore", "Récupérer"),
                tr("Restore the draft without sending", "Récupérer le brouillon sans envoyer"), t.fg, t.accent,
                cx.listener(move |q, _, w, cx| {
                    q.focus(w, cx);
                    restore_unsent(kept.clone(), Some(repo.clone()), Some(fix.clone()), false, cx);
                }));
            let label = tr_format!(
                "Correction draft · {project}. Clear this field to restore it.",
                "Brouillon de correction · {project}. Libère le champ pour le récupérer."
            );
            Some(notice_row("correction-recovery", Icon::new(Lucide::Info).with_size(px(14.0)).into_any_element(),
                th.warning_fg, label, vec![action], cx))
        }).flatten();

        // Deux agents dans le même dossier mêleraient leurs changements : proposer un worktree.
        let worktrees = self.store.read(cx).worktrees_offered(repo.as_deref());
        let working_notice = working.filter(|_| line.ready && copy.is_none()).map(|title| {
            let action = || text_action(
                "quick-start-worktree",
                "/wt",
                tr("Choose or create a worktree for this session", "Choisir ou créer un worktree pour cette session"),
                t.fg,
                t.accent,
                cx.listener(|q, _, _, cx| q.open_worktrees(cx)),
            );
            let mut text = tr_format!("“{title}” is already working in this folder.", "« {title} » travaille déjà dans ce dossier.");
            // Sur un hôte distant, rien ne crée de worktree d'ici.
            if worktrees {
                text.push_str(tr(" Use a worktree to keep the changes apart.", " Un worktree garde les changements à part."));
            }
            notice_row("quick-start-working", Icon::new(Lucide::TriangleAlert).with_size(px(14.0)).into_any_element(), th.warning_fg, text, worktrees.then(action).into_iter().collect(), cx)
        });

        // US34 : ce qui a refermé le panneau d'import sans action (profil changé, volet occupé).
        let imports_notice = self.imports_notice.map(|notice| {
            notice_row("quick-start-imports-notice", Icon::new(Lucide::Info).with_size(px(14.0)).into_any_element(), th.warning_fg, notice.label().into(), vec![], cx)
        });

        let continuation_notice = self.continuation_notice(&th, cx);

        let model_empty = match bound {
            None => Some(tr("Loading instances…", "Lecture des instances…")),
            Some(true) if chosen.is_none() => Some(tr("No instance is ready. The catalog is unavailable.", "Aucune instance prête : pas de catalogue")),
            _ => None,
        };

        let (inset_x, inset_top, inset_bottom) = th.composer_inset();
        let surface = div()
            .id("quick-start-surface")
            .test_support()
            .relative()
            .w_full()
            .rounded(th.composer_radius())
            .bg(alpha(th.composer_glass, 0.8))
            .border_1()
            .border_color(th.composer_outline)
            .shadow(vec![BoxShadow {
                color: th.composer_highlight.into(),
                offset: point(px(0.0), px(1.0)),
                blur_radius: px(0.0),
                spread_radius: px(0.0),
                inset: true,
            }])
            .p(px(1.0))
            .children(dictation_level(self.slot.key(), px(8.0), &th, cx))
            .child(
                div()
                    .id("quick-start-drop")
                    .rounded(th.composer_radius())
                    .when(!text_only, |d| d.drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(dragging_bg))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        let paths = paths.paths().to_vec();
                        this.attach.update(cx, |a, cx| a.add_paths(paths, cx));
                    })))
                    .child(AttachmentChips::for_draft(&attach, files, reading, cx))
                    .child(
                        div()
                            .relative()
                            .px(px(inset_x))
                            .pt(px(inset_top))
                            .pb(px(inset_bottom))
                            .when(list_open, |d| {
                                let this = this.clone();
                                d.child(MentionList::new("quick-start-mentions", options.clone(), highlighted, move |i, w, cx| {
                                    this.update(cx, |c, cx| c.choose_mention(i, w, cx))
                                }))
                            })
                            .child(
                                div().text_role(typography::composer(cx), cx).text_color(th.foreground).child(
                                    inser_ui::field::flush_textarea(
                                        Textarea::new(&self.input)
                                            .appearance(false)
                                            .aria_label(if goal { tr("Goal", "Objectif à atteindre") } else { tr("Message the agent", "Message à l'agent") })
                                            .on_paste({
                                                let attach = attach.clone();
                                                move |item, _, cx| attach.update(cx, |a, cx| a.paste(item, cx))
                                            }),
                                        typography::composer(cx),
                                        cx,
                                    ),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(th.composer_gap())
                            .px(px(8.0))
                            .pb(px(8.0))
                            .when(!text_only, |d| d.child(AttachMenu::new("quick-start-attach", {
                                let attach = attach.clone();
                                move |_, cx| Attachments::pick(&attach, cx)
                            })))
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .min_w_0()
                                    .flex_1()
                                    .items_center()
                                    .justify_end()
                                    .gap(th.composer_gap())
                                    .children(dictation_notice(self.slot.key(), &th, window, cx))
                                    .when(engines_pending, |d| d.child(inser_agents_ui::thread::composer::picker_skeleton(cx)))
                                    .when(arrived, |d| {
                                        let (on_change, on_engine, on_account, on_fast) = (this.clone(), this.clone(), this.clone(), this.clone());
                                        d.child(
                                            ModelPicker::new("quick-start-model", offered.clone(), self.engine.clone(), &choice, move |c, _, cx| {
                                                on_change.update(cx, |q, cx| {
                                                    q.intent += 1;
                                                    q.engine_picked = true;
                                                    q.picked = c;
                                                    cx.notify();
                                                })
                                            })
                                            .for_new_session(self.store.clone())
                                            .on_engine(move |e, _, cx| on_engine.update(cx, |q, cx| q.pick_engine(&e, cx)))
                                            .accounts(accounts.clone(), shown_account.clone(), move |engine, account, _, cx| {
                                                on_account.update(cx, |q, cx| {
                                                    q.accounts.insert(engine.clone(), account);
                                                    q.pick_engine(&engine, cx);
                                                })
                                            })
                                            .fast(self.fast_on, move |on, _, cx| {
                                                on_fast.update(cx, |q, cx| {
                                                    q.intent += 1;
                                                    q.fast_on = on;
                                                    cx.notify();
                                                })
                                            })
                                            // En largeur réduite, laisser la place au nom du modèle.
                                            // Le nom de l’agent reste dans son infobulle et son libellé accessible.
                                            .engine_icon_only(!self.engine.is_empty() && room.width < th.rem(54.0))
                                            .compact(compact)
                                            .menu(self.picker.clone())
                                            .when_some(model_empty, |p, text| p.empty(text)),
                                        )
                                    })
                                    .children(dictation_button("quick-start-dictate", self.slot.key(), &th, window, cx)
                                        .map(|b| b.on_click(cx.listener(|q, _, w, cx| { q.dictate(false, w, cx); })).test_support()))
                                    .child(self.send_button(sendable, &th, cx)),
                            ),
                    ),
            );

        // US30 : seulement si un hôte de comparaison garantit la base. US19 : la comparaison ne
        // démarre que sur le projet principal ; des dossiers supplémentaires choisis y seraient
        // perdus sans le dire, elle n'est donc pas proposée tant qu'il y en a.
        let compare = !bash && !goal && staged.is_none() && copy.is_none()
            && resolution.mode.is_some() && !self.has_folder_selection(cx) && comparison::offered(cx);
        let blocked = compare.then(|| comparison::comparison_refusal(self.slot, cx)).flatten();
        if !compare || self.comparison.as_ref().is_some_and(|sheet| !sheet.read(cx).current(resolution.mode, cx)
            || (blocked.is_some() && !sheet.read(cx).consulting())) {
            self.comparison = None;
        }
        let comparison_sheet = self.comparison.clone();

        // Sous la surface : le projet (la barre d'environnement d'un nouveau thread de T3) et le mode.
        let subbar = div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .gap(px(4.0))
            .px(px(4.0))
            .pt(px(6.0))
            .pb(px(8.0))
            .text_size(typography::scaled(typography::size::XS, cx))
            .line_height(typography::scaled(typography::leading::COMPACT_PX, cx))
            .text_color(th.muted_fg)
            .child(self.project_chip(&repos, &th, cx))
            .when(compare && blocked.is_none(), |d| d.child(self.comparison_chip(&th, cx)))
            .when_some(blocked, |d, reason| d.child(div().id("correction-no-compare").test_support()
                .role(gpui_kit::Role::Label).aria_label(reason).text_color(th.warning_fg).child(reason)))
            .child(ModeChip::new(
                "quick-start-mode",
                resolution.shown(),
                choice.info.as_ref().map(|i| i.modes.clone()),
                choice.info.as_ref().map(|i| i.name.clone()),
                {
                    let this = this.clone();
                    move |m, w, cx| {
                        this.update(cx, |q, cx| {
                            q.pick_mode(m);
                            q.focus(w, cx);
                            cx.notify();
                        })
                    }
                },
            ).menu(self.mode_menu.clone()))
            .when(goal, |d| {
                let this = this.clone();
                d.child(GoalChip::new(move |w, cx| {
                    this.update(cx, |q, cx| {
                        q.intent += 1;
                        q.set_goal_mode(false, cx);
                        q.refusal = None;
                        q.focus(w, cx);
                        cx.notify();
                    })
                }))
            })
            .child(div().flex_1())
            .when(!compact, |d| d.child(
                subchip("quick-start-palette", &th)
                    .role(gpui_kit::Role::Button)
                    .aria_label(tr("Open the command palette", "Ouvrir la palette de commandes"))
                    .cursor_pointer()
                    .hover(move |d| d.bg(th.accent).text_color(th.foreground))
                    .on_click(cx.listener(|q, _, _, cx| q.store.update(cx, |s, cx| s.set_palette_open(true, cx))))
                    .when(self.pane.is_none() || room.width >= th.rem(32.0), |d| d.child(tr("Command palette", "Palette")))
                    .child(kbd("Ctrl+K", cx)),
            ));

        let roots_panel = self.roots_panel(&th, &t, cx);
        let ruled = resolution.notice.is_some() && self.store.read(cx).policy_standing() != Standing::Free;
        let policy_action = policy_action("quick-start", &resolution, self.store.read(cx), |_, _, _| {});
        let composer = div()
            .id("quick-start-composer")
            .key_context(inser_agents_ui::thread::composer::KEY_CONTEXT)
            .on_action(cx.listener(Self::on_enter))
            .on_action(cx.listener(Self::on_up))
            .on_action(cx.listener(Self::on_down))
            .on_action(cx.listener(Self::on_tab))
            .on_action(cx.listener(Self::on_escape))
            .on_action(cx.listener(Self::on_dictate))
            .w_full()
            .max_w(th.rem(CONTENT_MAX_REM))
            .mx_auto()
            .flex()
            .flex_none()
            .flex_col()
            .when(bash && goal, |d| {
                let message = bash_goal_draft_notice();
                d.child(div().id("goal-bash-draft").test_support().role(gpui_kit::Role::Label)
                    .aria_label(message).mb(px(6.)).text_size(th.text(typography::size::XS)).text_color(th.warning_fg).child(message))
            })
            .when_some(self.refusal.clone(), |d, (message, unavailable)| {
                let editor = this.clone();
                let this = this.clone();
                d.child(GoalRefusal::new(message, unavailable, move |_, cx| {
                    this.update(cx, |q, cx| {
                        q.refusal = None;
                        q.bash_goal_edit = None;
                        cx.notify();
                    })
                }).with_bash_edit(self.bash_goal_edit.as_ref().filter(|edit| edit.message(&text, cx).is_some()), move |shown, w, cx| {
                    editor.update(cx, |q, cx| {
                        if q.bash_goal_edit.as_ref() != Some(shown) || q.syncing || q.busy { return; }
                        if let Some(body) = shown.message(&q.text(cx), cx) {
                            q.set_text(body, Some(body.len()), w, cx);
                            q.focus(w, cx);
                        }
                    })
                }))
            })
            .when_some(self.asked.clone(), |d, (message, objective)| {
                let (cancel, confirm) = (this.clone(), this.clone());
                let goal_text = objective.clone();
                let mut dialog = GoalConfirm::new(
                    "quick-start-goal-confirm",
                    objective,
                    move |w, cx| {
                        confirm.update(cx, |q, cx| {
                            // US29 : la définition saisie, relue au clic ; un refus garde le dialogue.
                            let definition = if let Some(inputs) = q.goal_inputs.clone() {
                                if q.attach.read(cx).has_files(cx) || !matches!(correction::gate(q.slot, &q.text(cx), cx), Gate::Plain) {
                                    q.goal_error = Some(tr(
                                        "Start a goal separately from attachments or corrections. Cancel to edit the draft.",
                                        "Lance l’objectif séparément des pièces jointes ou des corrections. Annule pour modifier le brouillon.",
                                    ).into());
                                    cx.notify();
                                    return;
                                }
                                let definition = match inputs.fields(cx).definition(&goal_text) {
                                    Ok(definition) => definition,
                                    Err(error) => {
                                        q.goal_error = Some(error);
                                        cx.notify();
                                        return;
                                    }
                                };
                                // Le harness a pu changer pendant la saisie : aucun repli silencieux vers `/goal`.
                                if let Err(missing) = q.store.read(cx).goal_support().define {
                                    q.goal_error = Some(missing_text(&missing));
                                    cx.notify();
                                    return;
                                }
                                if !q.store.read(cx).goal_start_offered() {
                                    q.goal_error = Some(AgentsStore::goal_start_unavailable().into());
                                    cx.notify();
                                    return;
                                }
                                Some(definition)
                            } else { None };
                            q.asked = None;
                            q.goal_inputs = None;
                            q.goal_error = None;
                            q.focus(w, cx);
                            q.submit_checked(Some(&message), definition, None, w, cx);
                        })
                    },
                    move |w, cx| {
                        cancel.update(cx, |q, cx| {
                            q.asked = None;
                            q.goal_inputs = None;
                            q.goal_error = None;
                            q.focus(w, cx);
                            cx.notify();
                        })
                    },
                );
                if let Some(inputs) = self.goal_inputs.clone() {
                    dialog = dialog.fields(inputs);
                }
                d.child(dialog.error(self.goal_error.clone()))
            })
            .when_some(resume, |d, notice| d.child(notice))
            .when_some(recovery, |d, notice| d.child(notice))
            .when_some(guide_notice, |d, notice| d.child(notice))
            .when_some(imports_notice, |d, notice| d.child(notice))
            .when_some(continuation_notice, |d, notice| d.child(notice))
            .when_some(working_notice, |d, notice| d.child(notice))
            .map(|d| match engines_notice {
                Some(notice) => d.child(notice),
                None => d.child(announce_line),
            })
            .when_some(roots_panel, |d, panel| d.child(panel))
            .when_some(comparison_sheet, |d, sheet| d.child(sheet))
            .child(surface)
            .child(subbar)
            .when_some(resolution.notice.clone(), |d, notice| {
                d.child(
                    div()
                        .id("quick-start-mode-notice")
                        .role(gpui_kit::Role::Label)
                        .aria_label(notice.clone())
                        .px(px(4.0))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .text_color(if ruled { th.muted_fg } else { th.warning_fg })
                        .child(notice)
                        .children(policy_action)
                        .test_support(),
                )
            });

        // L'invite et la saisie forment un seul bloc. Les espaces se rétractent d'abord
        // quand le brouillon grandit ou qu'une confirmation doit tenir dans une petite fenêtre.
        div()
            .id("quick-start")
            .test_support()
            .key_context(roots::KEY_CONTEXT)
            .on_action(cx.listener(Self::on_add_extra_folder))
            .map(|d| {
                #[cfg(feature = "automation")]
                let d = d.on_action(cx.listener(Self::on_pick_test_folder));
                d
            })
            .on_action(cx.listener(Self::on_remove_extra_folder))
            .on_action(cx.listener(Self::on_allow_direct_access))
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .overflow_y_scroll()
            .map(|d| start_page(d, self.pane, window, cx))
            .child(composer)
            .child(div().flex_1())
            .into_any_element()
    }
}

/// La page d'accueil jusqu'à sa saisie, dans un volet de taille `pane` (`None` : la fenêtre) : son
/// cadre, le logo et l'invite, tant que la hauteur les permet. L'attente du harness la montre aussi,
/// pour que rien ne saute à la connexion.
pub(crate) fn start_page<E: Styled + ParentElement>(page: E, pane: Option<gpui_kit::Size<gpui_kit::Pixels>>, window: &Window, cx: &App) -> E {
    let (th, t) = (ThreadTheme::get(cx), *inser_ui::TokensExt::tokens(cx));
    let room = pane.unwrap_or_else(|| window.viewport_size());
    let title = tr("What should the agent do?", "Que doit faire l'agent ?");
    let invite = (pane.is_none() || room.height >= th.rem(21.0)).then(|| {
        div()
            .flex()
            .flex_none()
            .flex_col()
            .items_center()
            .gap(px(14.0))
            .mb(px(28.0))
            .when(room.height > th.rem(34.0), |d| d.child(img(inser_ui::fonts::logo()).size(th.rem(2.5)).flex_none()))
            .child(
                div()
                    .id("quick-start-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(title)
                    .text_center()
                    .text_role(typography::SETTINGS_TITLE, cx)
                    .text_color(th.foreground)
                    .child(title),
            )
    });
    let page = page.flex().flex_col().px(px(if pane.is_some() && room.width < px(360.) { 12. } else { 18. })).py(px(12.0));
    // Dans un volet, le fond et ses coins ronds sont les siens.
    let page = if pane.is_none() { page.rounded(px(10.0)).border_1().border_color(t.hairline).bg(th.background) } else { page };
    page.child(div().flex_1()).children(invite)
}

impl QuickStart {
    /// US34 : le panneau d'import à la place du champ, sur toute la hauteur du volet ou de la
    /// colonne (il défile seul, sa largeur suit celle du compositeur). Échap ou « Fermer »
    /// rend le champ ; les raccourcis du mode Agents restent masqués tant qu'il est ouvert.
    fn imports_view(&self, panel: Entity<imports::ImportHistoryPanel>, compact: bool, th: &ThreadTheme, cx: &mut Context<Self>) -> AnyElement {
        let t = *inser_ui::TokensExt::tokens(&**cx);
        let title = tr("Import a Codex or Claude history", "Importer un historique Codex ou Claude");
        let header = div()
            .flex()
            .flex_none()
            .min_w_0()
            .items_center()
            .gap(px(8.0))
            .px(px(4.0))
            .pb(px(8.0))
            .child(
                div()
                    .id("quick-start-imports-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(title)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_role(typography::SETTINGS_TITLE, cx)
                    .text_color(th.foreground)
                    .child(title),
            )
            .child(text_action(
                "quick-start-imports-close",
                tr("Close", "Fermer"),
                tr("Close the import and return to the new session (Esc)", "Fermer l’import et revenir à la nouvelle session (Échap)"),
                t.fg,
                t.accent,
                cx.listener(|q, _, w, cx| q.close_imports(w, cx)),
            ));
        div()
            .id("quick-start")
            .test_support()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .when(self.pane.is_none(), |d| d.rounded(px(10.0)).border_1().border_color(t.hairline).bg(th.background))
            .px(px(if compact { 8. } else { 18. }))
            .py(px(12.0))
            .child(
                div()
                    .id("quick-start-imports")
                    .test_support()
                    .role(gpui_kit::Role::Dialog)
                    .aria_label(title)
                    .track_focus(&self.imports_focus)
                    .map(|d| {
                        #[cfg(feature = "automation")]
                        let d = d.on_action(cx.listener(Self::on_pick_test_histories));
                        d
                    })
                    // Les raccourcis du mode Agents ne s'appliquent pas sous ce panneau.
                    .key_context("AgentsOverlay")
                    .capture_key_down(cx.listener(|q, e: &gpui_kit::KeyDownEvent, w, cx| {
                        if e.keystroke.key == "escape" && !e.keystroke.modifiers.modified() {
                            cx.stop_propagation();
                            if !q.import_panel().is_some_and(|p| p.update(cx, |p, cx| p.cancel_recent(w, cx))) {
                                q.close_imports(w, cx);
                            }
                        }
                    }))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .max_w(th.rem(CONTENT_MAX_REM))
                    .mx_auto()
                    .child(header)
                    .when_some(self.imports_notice, |d, notice| {
                        d.child(notice_row("quick-start-imports-notice", Icon::new(Lucide::Info).with_size(px(14.0)).into_any_element(), th.warning_fg, notice.label().into(), vec![], cx))
                    })
                    .child(div().flex().flex_col().flex_1().min_h_0().min_w_0().child(panel)),
            )
            .into_any_element()
    }
}

/// US30 : comparer une consigne sur plusieurs moteurs.
pub mod comparison;
/// US34 : importer un historique Codex ou Claude (panneau autonome, à poser par l'hôte).
pub mod imports;
/// US19 : des dossiers supplémentaires autour du projet principal, vérifiés par l'hôte.
mod roots;

#[cfg(test)]
mod roots_tests;

#[cfg(test)]
mod paste_tests;

#[cfg(test)]
mod dictation_tests;

#[cfg(test)]
mod engines_tests;

#[cfg(test)]
mod goal_tests;

#[cfg(test)]
mod harness_switch_tests;

#[cfg(test)]
mod ssh_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn dev_ins_218_commande_reservee_sans_session(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        let mock = MockHarness::new(MockOptions::instant());
        let (window, quick) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            crate::init(cx);
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            store.update(cx, |s, cx| s.new_session(None, cx));
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| QuickStart::new(DraftSlot::Primary, w, cx))).unwrap()
        });
        for text in ["/FORK", "/side question", "/btw", "/ClEaR", "/clear question"] {
            cx.update_window(window, |_, w, cx| quick.update(cx, |q, cx| {
                q.refusal = None;
                q.set_text(text, Some(text.len()), w, cx);
                assert!(comparison::comparison_refusal(q.slot, cx).is_some_and(|why| why.contains("several engines")));
                q.submit(w, cx);
                assert!(q.refusal.is_some(), "{text}");
                assert_eq!(q.text(cx), text);
            })).unwrap();
        }
        for click in [false, true] {
            cx.update_window(window, |_, w, cx| {
                quick.update(cx, |q, cx| {
                    q.refusal = None;
                    q.set_text("/clear", Some(6), w, cx);
                    q.focus(w, cx);
                });
                w.render_frame(cx);
                if click {
                    assert_eq!(w.find("quick-start-send").label(), Some(QuickStart::session_command_notice()));
                    w.click("quick-start-send", cx);
                } else {
                    w.press("enter", cx);
                }
                w.render_frame(cx);
                assert!(w.find("goal-refusal").label().unwrap_or_default().contains("existing session"));
                assert_eq!(quick.read(cx).text(cx), "/clear");
            }).unwrap();
        }
        cx.update_window(window, |_, w, cx| {
            w.press("secondary-enter", cx);
            assert_eq!(quick.read(cx).text(cx).trim(), "/clear");
        }).unwrap();
        assert!(mock.calls_to("harness_start").is_empty());
        assert!(mock.calls_to("harness_send_fresh").is_empty());
    }

    /// DEV-INS-309 : une dictée en cours survit à un autre brouillon, et Échap ne fait que la finir.
    #[gpui_kit::test]
    fn dev_ins_309_une_composition_survit_dans_une_nouvelle_session(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{EntityInputHandler as _, test::TestWindowExt as _};
        use inser_agents::compose::drafts::Draft;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        let mock = MockHarness::new(MockOptions::instant());
        let (window, quick) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_agents_ui::init(cx);
            crate::init(cx);
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            store.update(cx, |s, cx| s.new_session(None, cx));
            gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| QuickStart::new(DraftSlot::Primary, w, cx))).unwrap()
        });
        let input = cx.update_window(window, |_, w, cx| {
            quick.update(cx, |q, cx| q.focus(w, cx));
            w.render_frame(cx);
            w.input("Corrige ", cx);
            quick.read(cx).input.clone()
        }).unwrap();
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| input.update(cx, |s, cx| s.replace_and_mark_text_in_range(None, "le formulaire", None, w, cx))).unwrap();
        cx.run_until_parked();
        let drafts = cx.update(DraftsStore::global);
        drafts.update(cx, |d, cx| d.set_draft("autre", Draft::text("ailleurs"), cx));
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(input.read(cx).value(), "Corrige le formulaire");
            assert!(input.read(cx).is_composing(), "la dictée continue");
        });
        cx.update_window(window, |_, w, cx| {
            assert!(w.try_find("quick-start-dictate").is_none(), "aucune dictée sur ce système");
            struct Silent;
            impl dictation::Listener for Silent {
                fn send(&self, _: &inser_voice::protocol::Command) -> Result<(), String> { Ok(()) }
                fn stop(&self) {}
            }
            let nowhere = inser_voice::store::Store::new(std::env::temp_dir().join("inser-sans-modele"));
            dictation::init(std::rc::Rc::new(Silent), futures::channel::mpsc::unbounded().1, nowhere, None, cx);
            w.render_frame(cx);
            w.click("quick-start-dictate", cx);
            assert!(input.focus_handle(cx).is_focused(w));
            w.render_frame(cx);
            assert!(dictation::setting_up(cx), "le modèle est proposé");
        }).unwrap();
        cx.update_window(window, |_, w, cx| w.press("escape", cx)).unwrap();
        cx.run_until_parked();
        cx.read(|cx| {
            assert!(!input.read(cx).is_composing());
            assert_eq!(input.read(cx).value(), "Corrige le formulaire");
            assert_eq!(drafts.read(cx).draft(NEW_DRAFT).text, "Corrige le formulaire");
        });
        assert!(mock.calls_to("harness_start").is_empty(), "rien ne part seul");
    }

    #[gpui_kit::test]
    fn recuperer_un_refus_ne_remplace_pas_un_autre_brouillon(cx: &mut gpui_kit::TestAppContext) {
        use inser_agents::compose::drafts::Draft;
        use inser_agents::compose::storage::{LocalStore, set_local_store};
        use inser_agents::persist::{Storage, set_storage};
        use inser_agents::toasts::{ToastsStore, activate_toast};
        cx.update(|cx| {
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            let store = cx.new(|_| AgentsStore::empty());
            AgentsStore::set_global(cx, store.clone());
            let drafts = DraftsStore::global(cx);
            let toasts = ToastsStore::global(cx);
            store.update(cx, |s, cx| s.new_session(Some("/autre".into()), cx));
            drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, Draft::text("Texte en cours"), cx));
            offer_unsent(Draft::text("À récupérer").into(), Some("/origine".into()), None, false, cx);
            let id = toasts.read(cx).stack.items.last().unwrap().id;
            activate_toast(cx, id);
            assert_eq!(drafts.read(cx).draft(NEW_DRAFT), Draft::text("Texte en cours"));
            assert_eq!(store.read(cx).draft_repo.as_deref(), Some("/autre"));
            drafts.update(cx, |d, cx| d.set_draft(NEW_DRAFT, empty_draft(), cx));
            let id = toasts.read(cx).stack.items.last().unwrap().id;
            activate_toast(cx, id);
            assert_eq!(drafts.read(cx).draft(NEW_DRAFT), Draft::text("À récupérer"));
            assert_eq!(store.read(cx).draft_repo.as_deref(), Some("/origine"));
            assert!(toasts.read(cx).stack.items.is_empty());
        });
    }

    // Des fichiers gardés, illisibles au chargement, rejoignent le champ de la nouvelle session
    // pendant la saisie : le premier envoi est retenu avec l'avis, le suivant part avec eux.
    #[gpui_kit::test]
    fn brouillon_recupere_retient_le_premier_envoi(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        use inser_agents::compose::drafts::{DraftFile, recovered_notice};
        use inser_agents::compose::storage::{LocalStore, StoreName, set_local_store};
        use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
        use inser_agents::persist::{Storage, set_storage};
        use serde_json::json;

        let mock = MockHarness::new(MockOptions::instant());
        let local = LocalStore::memory();
        let cached = DraftFile { name: "caché.txt".into(), size: 1, content: "data:,c".into() };
        local.put(StoreName::Drafts, NEW_DRAFT, &json!({"text": "Bonjour", "files": []})).unwrap();
        local.put(StoreName::Drafts, "new#fichiers", &json!([cached])).unwrap();
        local.add_transient(StoreName::Drafts, Some("new#fichiers"), "occupé");
        let settle = |cx: &mut gpui_kit::TestAppContext| {
            for _ in 0..4 {
                cx.run_until_parked();
                mock.settle();
            }
            cx.run_until_parked();
        };
        let (window, store) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, local.clone());
            set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
            inser_ui::mode::AppMode::set_agents(cx, true);
            inser_agents_ui::init(cx);
            crate::init(cx);
            DraftsStore::global(cx).update(cx, |d, cx| {
                d.save_delay = std::time::Duration::ZERO;
                d.load(cx);
            });
            let (window, view) = gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| crate::AgentsView::new(w, cx))).unwrap();
            (window, view.read(cx).store().clone())
        });
        settle(cx);
        store.update(cx, |s, cx| {
            s.nav_open = false;
            s.context_open = false;
            s.new_session(None, cx);
        });
        settle(cx);
        let drafts = cx.update(DraftsStore::global);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(drafts.read(cx).draft(NEW_DRAFT), inser_agents::compose::drafts::Draft::text("Bonjour"));
            w.input(" à tous", cx);
        }).unwrap();
        assert!(drafts.update(cx, |d, cx| d.flush(NEW_DRAFT, cx)));
        cx.update_window(window, |_, w, cx| w.press("enter", cx)).unwrap();
        settle(cx);
        assert!(mock.calls_to("harness_start").is_empty(), "pièces toujours illisibles");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("goal-refusal").label().unwrap_or_default().to_string(), inser_agents::compose::drafts::unreadable_attachments_notice());
        }).unwrap();
        local.clear_transient();
        assert!(drafts.update(cx, |d, cx| d.flush(NEW_DRAFT, cx)));
        settle(cx);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let draft = drafts.read(cx).draft(NEW_DRAFT);
            assert_eq!((draft.text.as_str(), draft.files.as_slice()), ("Bonjour à tous", std::slice::from_ref(&cached)));
            w.press("enter", cx);
        }).unwrap();
        settle(cx);
        assert!(mock.calls_to("harness_start").is_empty(), "rien ne part au premier essai");
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("goal-refusal").label().unwrap_or_default().to_string(), recovered_notice());
            w.press("enter", cx);
        }).unwrap();
        settle(cx);
        let starts = mock.calls_to("harness_start");
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0]["consigne"], "Bonjour à tous");
        assert!(starts[0].to_string().contains("caché.txt"), "{}", starts[0]);
    }

    /// B04 : repasser par un autre moteur puis revenir retrouve le modèle et l'effort choisis.
    #[test]
    fn revenir_a_un_moteur_retrouve_son_choix() {
        let mut per = std::collections::HashMap::new();
        let opus = ModelChoice { model: Some("opus".into()), effort: Some("high".into()) };
        let back = switch_engine(&mut per, "claude", opus.clone(), "codex");
        assert_eq!(back, ModelChoice::default(), "un moteur jamais choisi : son défaut");
        let sol = ModelChoice { model: Some("gpt-6.1-sol".into()), effort: Some("low".into()) };
        assert_eq!(switch_engine(&mut per, "codex", sol.clone(), "claude"), opus);
        assert_eq!(switch_engine(&mut per, "claude", opus.clone(), "codex"), sol);
        assert_eq!(switch_engine(&mut per, "codex", sol.clone(), "codex"), sol);
    }

    #[test]
    fn l_invite_dit_ce_qui_manque() {
        let link = HarnessLink::Connecting { attempt: 1 };
        let ready = EnginesShown::Ready;
        assert_eq!(draft_placeholder(&EnginesShown::Link, &link, None, false), "Connecting to the harness…");
        assert_eq!(draft_placeholder(&ready, &HarnessLink::Ready, None, false), "Ask the agent anything…");
        assert_eq!(draft_placeholder(&ready, &HarnessLink::Ready, None, true), "Describe your goal and measurable outcomes…");
        assert!(draft_placeholder(&ready, &HarnessLink::Ready, Some("OpenAI"), false).starts_with("No instance is ready for OpenAI"));
        // Lien prêt sans moteur : jamais « Connexion au harness… ».
        for shown in [EnginesShown::Loading, EnginesShown::Failed("x".into()), EnginesShown::Empty(EmptyRegistry::None)] {
            assert_ne!(draft_placeholder(&shown, &HarnessLink::Ready, None, false), "Connecting to the harness…");
        }
    }

    #[test]
    fn les_etats_des_moteurs_sont_distincts() {
        use inser_core::i18n::{Language, with_language};
        let codex: EngineDescriptor = inser_agents::harness::mock::fixtures::engines().remove(0);
        let mut trial = codex.clone();
        trial.trial = true;
        let ready = HarnessLink::Ready;
        let connecting = HarnessLink::Connecting { attempt: 1 };
        assert_eq!(engines_shown(&connecting, &EnginesRead::Pending, &[]), EnginesShown::Link);
        assert_eq!(engines_shown(&ready, &EnginesRead::Pending, &[]), EnginesShown::Loading);
        assert_eq!(engines_shown(&ready, &EnginesRead::Failed("refus".into()), &[]), EnginesShown::Failed("refus".into()));
        assert_eq!(engines_shown(&ready, &EnginesRead::Loaded, &[]), EnginesShown::Empty(EmptyRegistry::None));
        assert_eq!(engines_shown(&ready, &EnginesRead::Loaded, std::slice::from_ref(&trial)), EnginesShown::Empty(EmptyRegistry::Trial));
        let mut absent = codex.clone();
        absent.isolation = inser_agents::harness::Isolation::Bash;
        absent.enabled = Some(false);
        assert_eq!(engines_shown(&ready, &EnginesRead::Loaded, &[trial.clone(), absent.clone()]), EnginesShown::Empty(EmptyRegistry::Cli));
        assert_eq!(engines_shown(&ready, &EnginesRead::Loaded, std::slice::from_ref(&codex)), EnginesShown::Ready);
        // Des moteurs déjà là valent mieux qu'une relecture refusée.
        assert_eq!(engines_shown(&ready, &EnginesRead::Failed("refus".into()), std::slice::from_ref(&codex)), EnginesShown::Ready);
        assert_eq!(engines_line(&EnginesShown::Ready), None);
        assert_eq!(engines_line(&EnginesShown::Link), None);
        let lines = [
            EnginesShown::Loading,
            EnginesShown::Failed("refus".into()),
            EnginesShown::Empty(EmptyRegistry::None),
            EnginesShown::Empty(EmptyRegistry::Trial),
            EnginesShown::Empty(EmptyRegistry::Cli),
        ]
        .map(|s| engines_line(&s).expect("une ligne"));
        assert_eq!(lines.iter().collect::<std::collections::HashSet<_>>().len(), 5, "cinq textes distincts");
        assert!(lines[1].contains("refus") && lines[1].contains("kept"));
        // Réglages › Agents filtre la même liste et n'a aucune action sans moteur : jamais conseillé.
        for line in &lines {
            assert!(!line.contains("Settings › Agents"), "{line}");
        }
        assert!(lines[2].contains("Settings › Application") && lines[3].contains("Settings › Application"));
        assert!(lines[4].contains("Install one") && !lines[4].contains("Settings"), "Bash : installer un CLI, puis réessayer");
        // La page proposée existe et sait réparer le harness ; rien pendant la lecture ni sans action dans inser.
        let application = Some(SettingsPage::Named(NamedPage::Harness));
        assert_eq!(engines_recovery_page(&EnginesShown::Empty(EmptyRegistry::None)), application);
        assert_eq!(engines_recovery_page(&EnginesShown::Empty(EmptyRegistry::Trial)), application);
        assert_eq!(engines_recovery_page(&EnginesShown::Failed("refus".into())), application);
        assert_eq!(inser_agents::settings::pages::required_method(NamedPage::Harness), None, "page offerte par tout harness");
        for shown in [EnginesShown::Empty(EmptyRegistry::Cli), EnginesShown::Loading, EnginesShown::Link, EnginesShown::Ready] {
            assert_eq!(engines_recovery_page(&shown), None, "{shown:?}");
        }
        with_language(Language::French, || {
            assert_eq!(engines_line(&EnginesShown::Failed(String::new())).as_deref(), Some("Lecture des moteurs impossible. Ton message est conservé."));
            assert!(engines_line(&EnginesShown::Empty(EmptyRegistry::None)).unwrap().contains("Réglages › Application"));
            assert!(engines_line(&EnginesShown::Empty(EmptyRegistry::Trial)).unwrap().contains("moteurs à l'essai"));
            assert!(engines_line(&EnginesShown::Empty(EmptyRegistry::Cli)).unwrap().contains("Aucun CLI de moteur"));
            assert_eq!(draft_placeholder(&EnginesShown::Loading, &ready, None, false), "Lecture des moteurs…");
            assert!(engine_guide("Codex", Readiness::SignIn).unwrap().contains("Réglages › Agents › Codex"));
        });
        assert!(engine_guide("Codex", Readiness::Program).unwrap().contains("Settings › Agents › Codex"));
        assert_eq!(engine_guide("Codex", Readiness::Unknown), None, "rien de lu : aucun avis");
        assert_eq!(engine_guide("Codex", Readiness::Pending), None);
        assert!(engine_guide("OpenCode", Readiness::Disabled).unwrap().contains("Enable it"));
        assert_eq!(engine_guide("Codex", Readiness::Usable), None);
    }

    #[test]
    fn la_langue_du_formulaire_preserve_les_noms_du_projet_et_du_moteur() {
        use inser_core::i18n::{Language, with_language};
        let repos = [KnownRepo { path: "/home/équipe/Projet".into(), name: "Projet".into() }];
        assert_eq!(project_options(&repos, None)[1].1, "Projet");
        let ready = EnginesShown::Ready;
        assert!(draft_placeholder(&ready, &HarnessLink::Ready, Some("Réglages"), false).starts_with("No instance is ready for Réglages."));
        with_language(Language::French, || {
            let options = project_options(&repos, None);
            assert_eq!(options[0].1, "Sans projet");
            assert_eq!(options[1].2, "/home/équipe/Projet");
            assert_eq!(draft_placeholder(&ready, &HarnessLink::Ready, None, false), "Demande n'importe quoi à l'agent…");
            assert!(draft_placeholder(&ready, &HarnessLink::Ready, Some("Settings"), false).starts_with("Aucune instance prête pour Settings"));
        });
    }

    #[test]
    fn les_options_du_projet() {
        let repos = vec![KnownRepo { path: "C:/dev/a".into(), name: "a".into() }];
        let options = project_options(&repos, None);
        assert_eq!(options.len(), 2);
        assert_eq!(options[0].0, None);
        assert_eq!(options[0].1, "No project");
        assert_eq!(options[1].0.as_deref(), Some("C:/dev/a"));
        // Un projet choisi hors de la liste s'y ajoute.
        let options = project_options(&repos, Some("C:/dev/b"));
        assert_eq!(options.len(), 3);
        assert_eq!(options[2].2, "C:/dev/b");
        assert_eq!(project_options(&repos, Some("C:/dev/a")).len(), 2);
        let variant = project_options(&repos, Some("C:\\Dev\\a\\"));
        assert_eq!(variant.len(), 2);
        assert_eq!(variant[1].0.as_deref(), Some("C:\\Dev\\a\\"));
        assert_eq!(variant[1].2, "C:\\Dev\\a\\");
    }
}
