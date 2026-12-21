//! Vérifier sur simulateur iOS ou émulateur Android (US26, T130) : le panneau.
//!
//! Une étape à la fois, jamais un formulaire accumulé : chercher les appareils (seul ce geste
//! interroge les outils) → choisir une cible libre → la réserver → la démarrer si elle est
//! éteinte → choisir une application déjà présente → confirmer son ouverture → capturer →
//! joindre l'image qualifiée au seul brouillon visé, ou la retirer → libérer la réservation,
//! sans aucune commande à l'appareil. « Éteindre cet appareil » est un geste distinct, après une
//! question nominative : le service mène l'arrêt sur sa propre tâche (la vue peut disparaître) et
//! rend la réservation si l'arrêt est constaté. « Relire l'état » relit la cible réservée, sans
//! rien démarrer ni arrêter. Un refus montre son motif et les choix possibles, jamais d'installation
//! ni de réinitialisation.
//!
//! Chaque session (profil + fil) a son propre parcours ; la réservation reste dans le journal
//! d'`inser-core` quand on change de session. Au retour, elle doit être relue avant toute
//! action (`device-review-resume`). Chaque bouton qui écrit ou commande est lié à ce que montrait
//! sa trame ([`Shown`] : la session et, pour « Éteindre », la réservation de la question) : un clic
//! traité après un changement de session ou une perte de connexion est refusé, rien n'est envoyé.
//! Leur identité GPUI porte aussi la session et l'appareil : un appui commencé sur l'un ne se
//! termine pas sur l'autre après un nouveau rendu.
//!
//! Le service ([`set_device_bench`]) est fourni par l'application : adaptateurs `simctl` et
//! `adb`, ou doublures synthétiques en mode `automation`. Sans lui, seuls la capture de
//! fenêtre (US25) et l'ajout manuel sont proposés, par [`DeviceReviewEvent`].
//!
//! Hébergement par la colonne de revue (onglet Appareils, I50-A02) : [`DeviceReview::for_session`]
//! suit la session ; l'hôte route `CaptureWindow` vers [`start_window_capture`] (la prise du
//! compositeur ouvert du fil, enregistré par [`register_composer`]) et `AddManually` vers
//! [`add_manually`].

use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, Context, Entity, EventEmitter, FocusHandle, Global, Image, ImageFormat, ImageSource, InteractiveElement as _, IntoElement, KeyDownEvent, ObjectFit, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription, WeakEntity, Window, div, img, px,
};
use inser_agents::attention::LOCAL_HOST;
use inser_agents::compose::drafts::{DraftFile, DraftsStore};
use inser_agents::device_review::{availability_label, can_reserve, list_label, twin_id, remove_exact, stop_target, DeviceFlow, Step};
use inser_agents::review::tabs::set_devices_offered;
use inser_agents::store::{AgentsStore, HarnessLink};
use inser_agents::thread::images::capture::{encode_png, render_final, Destination};
use inser_core::backend::devices::{
    AppId, Choice, DeviceBench, DeviceError, DeviceId, Holder, Platform, Reservation, StartOrigin, ToolState, ToolStatus,
};
use inser_core::backend::window_capture::UserGesture;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::typography::{self, Typography as _};
use inser_ui::TokensExt as _;

use crate::thread::attachments::Attachments;
use crate::thread::composer::Composer;
use crate::thread::excerpt_inbox::current_profile;
use crate::widgets::settings_ui::{Button, Tone};

/// Aperçu de la capture au plus de cette taille, en px de l'interface.
const SHOT_MAX: (f32, f32) = (280.0, 360.0);

struct BenchGlobal(Arc<DeviceBench>);
impl Global for BenchGlobal {}

/// Installe (ou retire) le service des appareils virtuels de l'application. L'onglet Appareils
/// de la colonne de revue n'est proposé que pendant qu'un service est installé.
pub fn set_device_bench(bench: Option<Arc<DeviceBench>>, cx: &mut App) {
    set_devices_offered(bench.is_some(), cx);
    match bench {
        Some(bench) => cx.set_global(BenchGlobal(bench)),
        None if cx.has_global::<BenchGlobal>() => drop(cx.remove_global::<BenchGlobal>()),
        None => {}
    }
}

/// Les compositeurs ouverts, pour y démarrer la capture de fenêtre (US25) d'un fil.
#[derive(Default)]
struct ComposerHosts(Vec<WeakEntity<Composer>>);
impl Global for ComposerHosts {}

/// Rend le compositeur joignable depuis la colonne de revue (« Capturer une fenêtre à la
/// place »). À appeler à sa création ; un compositeur fermé est oublié de lui-même. Le fil est
/// relu au moment de la demande : un compositeur passé à un autre fil n'est plus visé.
pub fn register_composer(composer: &Entity<Composer>, cx: &mut App) {
    let hosts = cx.default_global::<ComposerHosts>();
    hosts.0.retain(|w| w.upgrade().is_some());
    if !hosts.0.iter().any(|w| w.entity_id() == composer.entity_id()) {
        hosts.0.push(composer.downgrade());
    }
}

/// Le brouillon visé par `destination` est-il toujours celui qu'on montre (profil, génération) ?
fn check_destination(destination: &Destination, cx: &mut App) -> Result<(), SharedString> {
    if AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).text_only()) {
        return Err(tr("Bash only accepts text.", "Bash accepte uniquement du texte.").into());
    }
    let known = AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).tasks.contains_key(&destination.task));
    let version = DraftsStore::global(cx).read(cx).draft_generation(&destination.task);
    if !known || destination.host != LOCAL_HOST || destination.profile != current_profile(cx) || destination.draft_version != version {
        return Err(tr("The thread or its draft changed. Nothing was added.", "Le fil ou son brouillon a changé. Rien n’a été ajouté.").into());
    }
    Ok(())
}

/// « Capturer une fenêtre à la place » : démarre la prise (US25) du compositeur ouvert du fil
/// de `destination`, sur ce même brouillon. Elle y joint l'image elle-même, à la confirmation.
/// `Err` : le motif à montrer ; aucune prise n'a été ouverte.
pub fn start_window_capture(destination: Destination, label: impl Into<SharedString>, cx: &mut App) -> Result<(), SharedString> {
    check_destination(&destination, cx)?;
    let composer = cx
        .try_global::<ComposerHosts>()
        .and_then(|hosts| hosts.0.iter().filter_map(WeakEntity::upgrade).find(|c| c.read(cx).task_id() == destination.task));
    let Some(composer) = composer else {
        return Err(tr("Open this thread to capture a window.", "Ouvre ce fil pour capturer une fenêtre.").into());
    };
    let capture = composer.read(cx).window_capture().clone();
    let label = label.into();
    capture.update(cx, |c, cx| c.start(destination, label, UserGesture::explicit(), cx));
    Ok(())
}

/// « Ajouter manuellement » : le sélecteur de fichiers du système, pour le seul brouillon de
/// `destination`. `Err` : le motif à montrer ; rien n'a été ouvert.
pub fn add_manually(destination: Destination, cx: &mut App) -> Result<(), SharedString> {
    check_destination(&destination, cx)?;
    let attachments = cx.new(|cx| Attachments::new(destination.task.clone(), cx));
    Attachments::pick(&attachments, cx);
    Ok(())
}

/// Le service installé, s'il y en a un.
pub fn device_bench(cx: &App) -> Option<Arc<DeviceBench>> {
    cx.try_global::<BenchGlobal>().map(|g| g.0.clone())
}

pub fn device_bench_available(cx: &App) -> bool {
    cx.has_global::<BenchGlobal>()
}

/// Ce que le panneau demande à son hôte.
pub enum DeviceReviewEvent {
    /// L'image qualifiée a été jointe au brouillon `destination`.
    Attached { destination: Destination, file: DraftFile },
    /// Elle en a été retirée.
    Removed { destination: Destination, file: DraftFile },
    /// Capturer une fenêtre (US25) pour ce brouillon, à la place.
    CaptureWindow(Destination),
    /// Ajouter une image du disque à ce brouillon.
    AddManually(Destination),
}

/// La taille d'affichage d'une capture de `size` pixels.
pub fn shot_display(size: (u32, u32)) -> (f32, f32) {
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let scale = (SHOT_MAX.0 / w).min(SHOT_MAX.1 / h);
    ((w * scale).max(1.0), (h * scale).max(1.0))
}

fn origin_label(origin: StartOrigin) -> &'static str {
    match origin {
        StartOrigin::NotStarted => tr("Off when reserved.", "Éteint à la réservation."),
        StartOrigin::StartedElsewhere => tr("Already running when reserved.", "Déjà allumé à la réservation."),
        StartOrigin::ThisSession => tr("Start requested by this session.", "Démarrage demandé par cette session."),
        StartOrigin::Uncertain => tr("Who started it can’t be confirmed.", "Impossible de confirmer qui l’a démarré."),
    }
}

fn tool_line(tool: &ToolStatus) -> String {
    let state = match tool.state {
        ToolState::Available => tr("available", "disponible"),
        ToolState::Missing => tr("missing", "absent"),
        ToolState::Unsupported => tr("not supported on this computer", "non pris en charge sur cet ordinateur"),
    };
    if tool.purpose.is_empty() {
        format!("{} · {} · {state}", tool.tool, tool.platform.kind_label())
    } else {
        format!("{} · {} · {state} ({})", tool.tool, tool.platform.kind_label(), tool.purpose)
    }
}

fn choice_id(choice: Choice) -> &'static str {
    match choice {
        Choice::ChooseAnother => "device-review-choice-another",
        Choice::CheckAgain => "device-review-choice-check",
        Choice::TakeOverExpired { .. } => "device-review-choice-take-over",
        Choice::CaptureWindow => "device-review-choice-window",
        Choice::AddManually => "device-review-choice-manual",
    }
}

/// « Éteindre cet appareil » : offert sur la cible réservée relue allumée ou en démarrage. Sa
/// question prend le focus, qui revient à ce bouton si elle est annulée.
fn shutdown(focus: &FocusHandle, cx: &mut Context<DeviceReview>) -> Button {
    Button::new("device-review-shutdown").tone(Tone::Warn).label(tr("Shut down this device", "Éteindre cet appareil")).track_focus(focus).on_click(cx.listener(|this: &mut DeviceReview, _, window, cx| {
        this.stop(cx);
        this.asked(this.shutdown_focus.clone(), window, cx);
    }))
}

/// À la place d'« Éteindre » sur un émulateur Android allumé : Inser ne l'éteint pas.
fn shutdown_elsewhere(color: gpui_kit::Rgba) -> impl IntoElement {
    said(
        "device-review-shutdown-elsewhere",
        tr(
            "Inser doesn’t shut down Android emulators: shut it down from its own window, then choose “Refresh state” or “Release”.",
            "Inser n’éteint pas les émulateurs Android : éteins-le depuis sa propre fenêtre, puis choisis « Relire l’état » ou « Libérer ».",
        ),
        color,
    )
}

/// Ce que montrait la trame d'un bouton : la session et sa réservation, capturées au rendu. Un clic
/// peut être traité après un changement de session ou une perte de connexion, avant la trame
/// suivante : son gestionnaire compare cet affichage à l'état courant au lieu de relire celui-ci.
#[derive(Clone)]
struct Shown {
    key: Option<String>,
    reservation: Option<Reservation>,
    /// La réservation expirée que « Reprendre » vise dans cette trame.
    expired: Option<(Platform, DeviceId, u64)>,
}

/// L'identité GPUI `prefix` sous la session et l'appareil réservé de la trame `shown`. GPUI garde un
/// appui par identifiant et, après un nouveau rendu, appelle le gestionnaire du bouton qui porte le
/// même identifiant au relâchement : sous ces conteneurs, un appui commencé sous une session ou un
/// appareil ne peut pas se terminer sous un autre, même si un bouton de même nom occupe la place.
fn scoped(prefix: &str, shown: &Shown) -> gpui_kit::ElementId {
    let device = match (&shown.reservation, &shown.expired) {
        (Some(r), _) => format!("{:?}\u{1f}{}", r.platform, r.device.as_str()),
        (None, Some((platform, device, generation))) => format!("{platform:?}\u{1f}{}\u{1f}{generation}", device.as_str()),
        (None, None) => String::new(),
    };
    gpui_kit::ElementId::Name(format!("{prefix}\u{1f}{}\u{1f}{device}", shown.key.as_deref().unwrap_or_default()).into())
}

/// L'identité GPUI du conteneur d'une ligne de la liste : son appareil.
fn device_row(platform: Platform, device: &DeviceId) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("device-review-row\u{1f}{platform:?}\u{1f}{}", device.as_str()).into())
}

/// Le motif d'un clic refusé parce que l'affichage a changé avant son traitement.
fn view_changed() -> SharedString {
    tr("The view changed before your click was handled. Nothing was sent or changed.", "L’affichage a changé avant que ton clic soit traité. Rien n’a été envoyé ni modifié.").into()
}

/// Le gestionnaire d'un bouton qui écrit ou commande : il agit seulement si la session de la trame
/// cliquée est toujours celle montrée, et relue ; sinon le motif s'affiche et rien n'est envoyé.
fn acting<E: ?Sized>(shown: &Shown, cx: &mut Context<DeviceReview>, act: impl Fn(&mut DeviceReview, &mut Context<DeviceReview>) + 'static) -> impl Fn(&E, &mut Window, &mut App) + 'static {
    let shown = shown.clone();
    cx.listener(move |this: &mut DeviceReview, _: &E, _, cx| {
        if this.still_shown(&shown, true, cx) {
            act(this, cx);
        }
    })
}

/// Un choix proposé après un refus. « Reprendre » écrit le journal, et les deux replis visent le
/// brouillon de la session : liés à la trame cliquée.
fn choice_button(choice: Choice, shown: &Shown, cx: &mut Context<DeviceReview>) -> Button {
    let shown = shown.clone();
    Button::new(choice_id(choice)).label(choice.label()).on_click(cx.listener(move |this: &mut DeviceReview, _, _, cx| {
        let guarded = !matches!(choice, Choice::ChooseAnother | Choice::CheckAgain);
        let take_over = matches!(choice, Choice::TakeOverExpired { .. });
        if guarded && !this.still_shown(&shown, take_over, cx) {
            return;
        }
        // « Reprendre » vise l'appareil et la génération affichés, jamais ceux d'un refus suivant.
        if take_over && this.flow().and_then(DeviceFlow::expired_target) != shown.expired {
            this.notice = Some(view_changed());
            return cx.notify();
        }
        this.choose(choice, cx);
    }))
}

fn release_button(focus: &FocusHandle, cx: &mut Context<DeviceReview>) -> Button {
    Button::new("device-review-release").tone(Tone::Ghost).label(tr("Release", "Libérer")).track_focus(focus).on_click(cx.listener(|this: &mut DeviceReview, _, window, cx| {
        this.release(cx);
        this.asked(this.release_focus.clone(), window, cx);
    }))
}

/// « Annuler » d'une question (« Éteindre », « Libérer », « Ouvrir ») : la poignée partagée, qui a
/// le focus dès l'ouverture ; annulée, le focus revient au bouton qui l'a ouverte.
fn cancel_button(id: &'static str, tone: Tone, focus: &FocusHandle, cancel: fn(&mut DeviceReview, &mut Context<DeviceReview>), cx: &mut Context<DeviceReview>) -> Button {
    Button::new(id).tone(tone).label(tr("Cancel", "Annuler")).track_focus(focus).on_click(cx.listener(move |this: &mut DeviceReview, _, window, cx| {
        cancel(this, cx);
        this.dismissed(window, cx);
    }))
}

/// « Relire l'état » : offert partout où la réservation est montrée, quel que soit l'état relu. La
/// relecture peut renouveler la réservation : liée à la trame cliquée.
fn refresh_state(shown: &Shown, cx: &mut Context<DeviceReview>) -> Button {
    Button::new("device-review-refresh-state").tone(Tone::Ghost).label(tr("Refresh state", "Relire l’état")).on_click(acting(shown, cx, |this, cx| this.refresh_state(cx)))
}

/// Le sélecteur du `index`-ième élément d'une liste : `device-review-device-0`…
fn nth(prefix: &str, index: usize) -> gpui_kit::ElementId {
    gpui_kit::ElementId::Name(format!("{prefix}-{index}").into())
}

/// Une ligne de texte annoncée telle quelle aux lecteurs d'écran.
fn said(id: impl Into<gpui_kit::ElementId>, text: impl Into<SharedString>, color: gpui_kit::Rgba) -> impl IntoElement {
    let text: SharedString = text.into();
    div().id(id.into()).role(gpui_kit::Role::Label).aria_label(text.clone()).min_w_0().text_color(color).child(text).test_support()
}

#[derive(Clone)]
struct Session {
    key: String,
    destination: Destination,
    label: SharedString,
}

/// La session suivie quand la colonne de revue héberge le panneau ([`DeviceReview::for_session`]).
struct Followed {
    task: String,
    /// La connexion du harness était perdue au dernier relevé.
    lost: bool,
    _subscriptions: Vec<Subscription>,
}

fn link_lost(cx: &App) -> bool {
    AgentsStore::try_global(cx).is_some_and(|s| matches!(s.read(cx).link, HarnessLink::Lost { .. }))
}

/// Le panneau de vérification sur appareil virtuel, pour le panneau de revue d'une session.
pub struct DeviceReview {
    flows: HashMap<String, DeviceFlow>,
    session: Option<Session>,
    tools: Vec<ToolStatus>,
    /// Aucun service installé : capture de fenêtre et ajout manuel seulement.
    unavailable: bool,
    notice: Option<SharedString>,
    /// La capture en attente, encodée pour l'aperçu, et sa taille.
    shown: Option<(Arc<Image>, (u32, u32))>,
    followed: Option<Followed>,
    /// « Annuler » de la question ouverte : le focus y va dès l'ouverture, jamais sur le bouton
    /// qui agit.
    cancel_focus: FocusHandle,
    /// Les boutons qui ouvrent une question, pour y rendre le focus : « Éteindre cet appareil »,
    /// « Libérer », et chaque application de la liste (« Ouvrir »).
    shutdown_focus: FocusHandle,
    release_focus: FocusHandle,
    app_focus: Vec<FocusHandle>,
    /// Le bouton qui a ouvert la question en cours.
    origin: Option<FocusHandle>,
}

impl EventEmitter<DeviceReviewEvent> for DeviceReview {}

impl DeviceReview {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            flows: HashMap::new(),
            session: None,
            tools: Vec::new(),
            unavailable: false,
            notice: None,
            shown: None,
            followed: None,
            cancel_focus: cx.focus_handle(),
            shutdown_focus: cx.focus_handle(),
            release_focus: cx.focus_handle(),
            app_focus: Vec::new(),
            origin: None,
        }
    }

    /// Une question est montrée : « Éteindre », « Libérer » ou « Ouvrir ». Un parcours à relire
    /// cache la sienne.
    fn asking(&self) -> bool {
        self.flow().is_some_and(|f| !f.is_stale() && matches!(f.step(), Step::ConfirmStop | Step::ConfirmRelease | Step::ConfirmOpen(_)))
    }

    /// Après le geste de `origin` : si une question s'est ouverte, le focus va à son « Annuler »
    /// (aucun bouton qui agit n'est armé d'avance), et reviendra à `origin` si elle est annulée.
    fn asked(&mut self, origin: FocusHandle, window: &mut Window, cx: &mut App) {
        if self.asking() {
            self.origin = Some(origin);
            window.focus(&self.cancel_focus, cx);
        }
    }

    /// La question annulée (« Annuler » ou Échap) : le focus revient au bouton qui l'a ouverte.
    fn dismissed(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(origin) = self.origin.take() {
            window.focus(&origin, cx);
        }
    }

    /// Échap annule la question ouverte, comme « Annuler » ; sans question, rien.
    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.key != "escape" || e.keystroke.modifiers.modified() || !self.asking() {
            return;
        }
        cx.stop_propagation();
        match self.flow().map(|f| f.step().clone()) {
            Some(Step::ConfirmStop) => self.cancel_stop(cx),
            Some(Step::ConfirmRelease) => self.cancel_release(cx),
            Some(Step::ConfirmOpen(_)) => self.cancel_open(cx),
            _ => {}
        }
        self.dismissed(window, cx);
    }

    /// Le panneau de la session `task` dans la colonne de revue. Il suit lui-même son brouillon
    /// (machine locale, profil connecté, génération), son titre et la connexion du harness :
    /// [`set_session`](Self::set_session) à chaque changement, [`connection_lost`](Self::connection_lost)
    /// quand la connexion se perd.
    pub fn for_session(task: impl Into<String>, cx: &mut Context<Self>) -> Self {
        let mut this = Self::new(cx);
        let drafts = DraftsStore::global(cx);
        let mut subscriptions = vec![cx.observe(&drafts, |this: &mut Self, _, cx| this.follow(cx))];
        if let Some(store) = AgentsStore::try_global(cx) {
            subscriptions.push(cx.observe(&store, |this: &mut Self, _, cx| this.follow(cx)));
        }
        this.followed = Some(Followed { task: task.into(), lost: link_lost(cx), _subscriptions: subscriptions });
        this.follow(cx);
        this
    }

    /// Relit la session suivie : connexion, profil, brouillon et titre.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let lost = link_lost(cx);
        let Some(followed) = self.followed.as_mut() else { return };
        let was_lost = std::mem::replace(&mut followed.lost, lost);
        let task = followed.task.clone();
        if lost && !was_lost {
            self.connection_lost(cx);
        }
        let profile = current_profile(cx);
        let draft_version = DraftsStore::global(cx).read(cx).draft_generation(&task);
        let destination = Destination { host: LOCAL_HOST.into(), profile: profile.clone(), task: task.clone(), draft_version };
        let label: SharedString = AgentsStore::try_global(cx).map_or_else(|| task.clone(), |s| s.read(cx).title_of(&task)).into();
        if self.session.as_ref().is_some_and(|s| s.destination == destination && s.label == label) {
            return;
        }
        self.set_session(destination, Holder::new(&profile, &task), label, cx);
    }

    /// Le brouillon visé par la session montrée.
    pub fn destination(&self) -> Option<&Destination> {
        self.session.as_ref().map(|s| &s.destination)
    }

    /// Un motif donné par l'hôte (une demande qu'il n'a pas pu satisfaire).
    pub fn show_notice(&mut self, notice: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice = Some(notice.into());
        cx.notify();
    }

    /// Le parcours de la session montrée.
    pub fn flow(&self) -> Option<&DeviceFlow> {
        self.session.as_ref().and_then(|s| self.flows.get(&s.key))
    }

    fn flow_mut(&mut self) -> Option<&mut DeviceFlow> {
        let key = self.session.as_ref()?.key.clone();
        self.flows.get_mut(&key)
    }

    /// Ce que la trame en cours de rendu montre.
    fn shown(&self) -> Shown {
        Shown {
            key: self.session.as_ref().map(|s| s.key.clone()),
            reservation: self.flow().and_then(|f| f.reservation().cloned()),
            expired: self.flow().and_then(DeviceFlow::expired_target),
        }
    }

    /// Le clic de la trame `shown` vaut-il encore : même session montrée et, si `fresh`, parcours
    /// relu (pas à relire après un changement de session ou une perte de connexion) ? Sinon, rien
    /// n'est envoyé ni écrit, et le motif le dit.
    fn still_shown(&mut self, shown: &Shown, fresh: bool, cx: &mut Context<Self>) -> bool {
        let same = self.session.as_ref().map(|s| &s.key) == shown.key.as_ref() && !(fresh && self.flow().is_some_and(DeviceFlow::is_stale));
        if !same {
            self.notice = Some(view_changed());
            cx.notify();
        }
        same
    }

    /// La session montrée change (ou son brouillon) : chaque session garde son parcours ; une
    /// session quittée avec une réservation devra la relire à son retour.
    pub fn set_session(&mut self, destination: Destination, holder: Holder, label: impl Into<SharedString>, cx: &mut Context<Self>) {
        let key = format!("{}\u{1f}{}", holder.profile, holder.session);
        let previous = self.session.as_ref().map(|s| s.key.clone());
        if previous.as_deref() != Some(key.as_str()) {
            if let Some(flow) = previous.and_then(|k| self.flows.get_mut(&k))
                && (flow.reservation().is_some() || flow.is_working())
            {
                flow.mark_stale();
            }
            self.notice = None;
            self.unavailable = false;
            // Le bouton d'origine appartient à la session quittée.
            self.origin = None;
        }
        let flow = self.flows.entry(key.clone()).or_insert_with(|| DeviceFlow::new(holder));
        flow.destination_changed(&destination);
        self.session = Some(Session { key, destination, label: label.into() });
        self.refresh();
        cx.notify();
    }

    /// La connexion de la session montrée a été perdue : sa réservation devra être relue au
    /// retour, et une réponse encore attendue ne vaudra plus.
    pub fn connection_lost(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.flow_mut()
            && (flow.reservation().is_some() || flow.is_working())
        {
            flow.mark_stale();
            self.refresh();
            cx.notify();
        }
    }

    /// Lance `work` sur le service et applique sa réponse au parcours qui l'a demandée.
    fn run<T: Send + 'static>(
        &mut self,
        work: impl std::future::Future<Output = T> + Send + 'static,
        apply: impl FnOnce(&mut DeviceFlow, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.session.as_ref().map(|s| s.key.clone()) else { return };
        self.notice = None;
        let task = cx.background_executor().spawn(work);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let out = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(flow) = this.flows.get_mut(&key) {
                    apply(flow, out);
                }
                this.refresh();
                cx.notify();
            });
        })
        .detach();
    }

    fn bench(&mut self, cx: &mut Context<Self>) -> Option<Arc<DeviceBench>> {
        let bench = device_bench(cx);
        self.unavailable = bench.is_none();
        if bench.is_none() {
            cx.notify();
        }
        bench
    }

    /// « Chercher les appareils virtuels » : seul ce geste interroge les outils.
    pub fn list(&mut self, cx: &mut Context<Self>) {
        let Some(bench) = self.bench(cx) else { return };
        let Some(ticket) = self.flow_mut().and_then(DeviceFlow::begin_list) else { return };
        // Présence des fichiers d'outils seulement : rien n'est exécuté pour la vérifier.
        self.tools = bench.tools();
        let gesture = UserGesture::explicit();
        self.run(async move { bench.list(&gesture).await }, move |flow, listing| flow.listed(ticket, listing), cx);
    }

    pub fn reserve(&mut self, platform: Platform, device: DeviceId, cx: &mut Context<Self>) {
        let Some(bench) = self.bench(cx) else { return };
        let Some(flow) = self.flow_mut() else { return };
        let holder = flow.holder().clone();
        let Some(ticket) = flow.begin_reserve(platform, device.clone()) else { return };
        self.run(async move { bench.reserve(&holder, platform, &device).await }, move |flow, r| flow.reserved(ticket, r), cx);
    }

    /// Reprendre une réservation expirée d'une autre session : seulement depuis son refus.
    pub fn take_over(&mut self, cx: &mut Context<Self>) {
        let Some(bench) = self.bench(cx) else { return };
        let Some(flow) = self.flow_mut() else { return };
        let holder = flow.holder().clone();
        let Some((ticket, platform, device, generation)) = flow.begin_take_over() else { return };
        self.run(async move { bench.take_over_expired(&holder, platform, &device, generation).await }, move |flow, r| flow.reserved(ticket, r), cx);
    }

    pub fn boot(&mut self, cx: &mut Context<Self>) {
        let Some(bench) = self.bench(cx) else { return };
        let Some((ticket, lease)) = self.flow_mut().and_then(DeviceFlow::begin_boot) else { return };
        let gesture = UserGesture::explicit();
        self.run(async move { bench.boot(&lease, &gesture).await }, move |flow, r| flow.booted(ticket, r), cx);
    }

    pub fn load_apps(&mut self, cx: &mut Context<Self>) {
        let Some(bench) = self.bench(cx) else { return };
        let Some((ticket, lease)) = self.flow_mut().and_then(DeviceFlow::begin_apps) else { return };
        self.run(async move { bench.apps(&lease).await }, move |flow, r| flow.apps_loaded(ticket, r), cx);
    }

    pub fn choose_app(&mut self, app: &AppId, cx: &mut Context<Self>) {
        if self.flow_mut().is_some_and(|f| f.choose_app(app)) {
            cx.notify();
        }
    }

    pub fn cancel_open(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.flow_mut() {
            flow.cancel_open();
            cx.notify();
        }
    }

    /// L'accord donné par le clic « Ouvrir » : pour cette application, sur cette cible.
    pub fn confirm_open(&mut self, cx: &mut Context<Self>) {
        self.origin = None;
        let Some(bench) = self.bench(cx) else { return };
        let Some((ticket, lease, consent)) = self.flow_mut().and_then(DeviceFlow::confirm_open) else { return };
        self.run(async move { bench.open(&lease, consent).await }, move |flow, r| flow.opened(ticket, r), cx);
    }

    pub fn capture(&mut self, cx: &mut Context<Self>) {
        let Some(bench) = self.bench(cx) else { return };
        let Some(destination) = self.session.as_ref().map(|s| s.destination.clone()) else { return };
        let Some((ticket, lease)) = self.flow_mut().and_then(|f| f.begin_capture(destination)) else { return };
        let gesture = UserGesture::explicit();
        self.run(async move { bench.capture(&lease, &gesture).await }, move |flow, r| flow.captured(ticket, r), cx);
    }

    /// Le brouillon montré maintenant, à sa génération actuelle.
    fn current_destination(&self, cx: &mut App) -> Option<Destination> {
        let session = self.session.as_ref()?;
        let version = DraftsStore::global(cx).read(cx).draft_generation(&session.destination.task);
        Some(Destination { draft_version: version, ..session.destination.clone() })
    }

    pub fn use_current_thread(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.current_destination(cx) else { return };
        if let Some(flow) = self.flow_mut() {
            flow.confirm_destination(current);
            self.notice = None;
            cx.notify();
        }
    }

    /// Joint l'image qualifiée au seul brouillon visé, s'il est toujours celui-là.
    pub fn attach(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.current_destination(cx) else { return };
        if AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).text_only()) {
            self.notice = Some(tr("Bash only accepts text.", "Bash accepte uniquement du texte.").into());
            cx.notify();
            return;
        }
        let drafts = DraftsStore::global(cx);
        let sizes: Vec<u64> = drafts.read(cx).drafts.get(&current.task).map(|d| d.files.iter().map(|f| f.size).collect()).unwrap_or_default();
        let Some(flow) = self.flow_mut() else { return };
        flow.destination_changed(&current);
        match flow.attach(&current, &sizes) {
            Ok(proof) => {
                let (task, file) = (proof.destination.task.clone(), proof.file.clone());
                drafts.update(cx, |d, cx| {
                    let mut draft = d.draft(&task);
                    draft.files.push(file);
                    d.set_draft(&task, draft, cx);
                });
                cx.emit(DeviceReviewEvent::Attached { destination: proof.destination, file: proof.file });
            }
            Err(refusal) => self.notice = Some(refusal.message().into()),
        }
        self.refresh();
        cx.notify();
    }

    /// Écarte la capture sans rien joindre.
    pub fn discard(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.flow_mut() {
            flow.discard_shot();
        }
        self.refresh();
        cx.notify();
    }

    /// Retire du brouillon la seule pièce jointe par ce parcours.
    pub fn remove(&mut self, cx: &mut Context<Self>) {
        let Some((target, file)) = self.flow().and_then(DeviceFlow::removal) else { return };
        let drafts = DraftsStore::global(cx);
        let same = drafts.read(cx).draft_generation(&target.task) == target.draft_version;
        let removed = same
            && drafts.update(cx, |d, cx| {
                let mut draft = d.draft(&target.task);
                let found = remove_exact(&mut draft.files, &file);
                if found {
                    d.set_draft(&target.task, draft, cx);
                }
                found
            });
        if let Some(flow) = self.flow_mut() {
            flow.removed();
        }
        if removed {
            cx.emit(DeviceReviewEvent::Removed { destination: target, file });
        } else {
            self.notice = Some(tr("The image is no longer in that draft.", "L’image n’est plus dans ce brouillon.").into());
        }
        cx.notify();
    }

    /// « Relire l'état » : la réservation et l'état de la cible, relus sur ce geste seulement.
    /// Rien n'est démarré ni arrêté.
    pub fn refresh_state(&mut self, cx: &mut Context<Self>) {
        let Some(bench) = self.bench(cx) else { return };
        let Some((ticket, lease)) = self.flow_mut().and_then(DeviceFlow::begin_refresh) else { return };
        let gesture = UserGesture::explicit();
        self.run(async move { bench.refresh(&lease, &gesture).await }, move |flow, r| flow.refreshed(ticket, r), cx);
    }

    /// « Libérer » : la confirmation, sans rien demander au service.
    pub fn release(&mut self, cx: &mut Context<Self>) {
        if self.flow_mut().is_some_and(DeviceFlow::begin_release) {
            self.notice = None;
            cx.notify();
        }
    }

    /// La libération confirmée : le bail est vérifié dans le journal et la réservation rendue.
    /// Aucun outil n'est appelé ; l'appareil reste dans l'état où il est.
    pub fn confirm_release(&mut self, cx: &mut Context<Self>) {
        self.origin = None;
        let Some(bench) = self.bench(cx) else { return };
        let Some((ticket, lease)) = self.flow_mut().and_then(DeviceFlow::confirm_release) else { return };
        self.run(async move { bench.release(&lease) }, move |flow, r| flow.released(ticket, r), cx);
    }

    pub fn cancel_release(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.flow_mut() {
            flow.cancel_release();
            cx.notify();
        }
    }

    /// « Éteindre cet appareil » : la question nominative, sans rien demander au service.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.flow_mut().is_some_and(DeviceFlow::begin_stop) {
            self.notice = None;
            cx.notify();
        }
    }

    /// L'arrêt confirmé par ce clic, lié à ce que montrait la question cliquée (`shown`) : sa
    /// session, et sa réservation (appareil, UDID, nom, bail, génération). Si la session montrée a
    /// changé, si le parcours doit être relu, ou si sa réservation n'est plus celle montrée : refus
    /// sans commande, motif de confirmation périmée. Sinon le service prend le verrou de
    /// l'appareil et mène l'arrêt sur sa propre tâche : fermer la vue ou changer de session ne
    /// l'interrompt pas.
    fn confirm_stop(&mut self, shown: &Shown, cx: &mut Context<Self>) {
        self.origin = None;
        let Some(bench) = self.bench(cx) else { return };
        let same_session = self.session.as_ref().map(|s| &s.key) == shown.key.as_ref();
        let accepted = match (same_session, shown.reservation.as_ref(), self.flow_mut()) {
            (true, Some(displayed), Some(flow)) => flow.confirm_stop(displayed),
            _ => Err(DeviceError::StaleConsent),
        };
        match accepted {
            Ok((ticket, lease, consent)) => {
                let gesture = UserGesture::explicit();
                self.run(async move { bench.shutdown(&lease, consent, &gesture).await }, move |flow, r| flow.stopped(ticket, r), cx);
            }
            Err(refusal) => {
                self.notice = Some(refusal.message().into());
                cx.notify();
            }
        }
    }

    pub fn cancel_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(flow) = self.flow_mut() {
            flow.cancel_stop();
            cx.notify();
        }
    }

    /// Relire la réservation de cette session à son retour.
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        let Some(bench) = self.bench(cx) else { return };
        let Some(flow) = self.flow_mut() else { return };
        let holder = flow.holder().clone();
        let Some(ticket) = flow.begin_resume() else { return };
        self.run(async move { bench.resume(&holder).await }, move |flow, r| flow.resumed(ticket, r), cx);
    }

    /// Fermer un refus ou le compte rendu de libération.
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.unavailable = false;
        if let Some(flow) = self.flow_mut() {
            flow.dismiss_refusal();
        }
        cx.notify();
    }

    /// Un choix proposé après un refus.
    pub fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let destination = self.session.as_ref().map(|s| s.destination.clone());
        match choice {
            Choice::ChooseAnother | Choice::CheckAgain => {
                self.dismiss(cx);
                self.list(cx);
            }
            Choice::TakeOverExpired { .. } => self.take_over(cx),
            Choice::CaptureWindow => {
                if let Some(d) = destination {
                    cx.emit(DeviceReviewEvent::CaptureWindow(d));
                }
            }
            Choice::AddManually => {
                if let Some(d) = destination {
                    cx.emit(DeviceReviewEvent::AddManually(d));
                }
            }
        }
    }

    fn refresh(&mut self) {
        self.shown = self.flow().filter(|f| *f.step() == Step::Preview).and_then(DeviceFlow::shot).map(|shot| {
            let image = render_final(&shot.frame, None, &[]);
            let size = (image.width(), image.height());
            (Arc::new(Image::from_bytes(ImageFormat::Png, encode_png(&image))), size)
        });
    }
}

impl Render for DeviceReview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let title = tr("Virtual device", "Appareil virtuel");
        // Une poignée par application listée : « Ouvrir » annulé rend le focus à la sienne.
        let apps = self.flow().and_then(DeviceFlow::apps).map_or(0, <[_]>::len);
        while self.app_focus.len() < apps {
            self.app_focus.push(cx.focus_handle());
        }
        // Ce que cette trame montre : ses boutons qui écrivent ou commandent y sont liés, par leur
        // gestionnaire et par leur identité GPUI (session et appareil, voir [`scoped`]).
        let shown = self.shown();
        let mut body = div().id(scoped("device-review-body", &shown)).flex().flex_col().gap(px(8.0)).min_w_0();
        let text = |s: SharedString| div().text_role(typography::DIALOG_DESCRIPTION, cx).text_color(t.fg_soft).child(s);
        let mut buttons = div().id(scoped("device-review-buttons", &shown)).flex().flex_wrap().items_center().gap(px(8.0));
        let session_label = self.session.as_ref().map(|s| s.label.clone()).unwrap_or_default();
        let flow = self.session.as_ref().and_then(|s| self.flows.get(&s.key));

        if self.unavailable {
            body = body.child(said(
                "device-review-error",
                tr(
                    "Virtual devices aren’t available here. Nothing was installed. You can capture a window or add an image manually.",
                    "Les appareils virtuels ne sont pas disponibles ici. Rien n’a été installé. Tu peux capturer une fenêtre ou ajouter une image manuellement.",
                ),
                t.diag_error,
            ));
            for choice in [Choice::CaptureWindow, Choice::AddManually] {
                buttons = buttons.child(choice_button(choice, &shown, cx));
            }
            buttons = buttons.child(Button::new("device-review-done").tone(Tone::Ghost).label(tr("Close", "Fermer")).on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))));
        } else if let Some(flow) = flow {
            let reservation = flow.reservation();
            let target = reservation.map(|r| {
                let os = if r.hold.os_version.is_empty() { String::new() } else { format!(" {}", r.hold.os_version) };
                format!("{} · {}{os} · {} · {}", r.hold.device_name, r.platform.label(), r.power.label(), availability_label(inser_core::backend::devices::Availability::Mine))
            });
            if flow.is_stale() {
                body = body.child(said(
                    "device-review-stale",
                    tr(
                        "This session’s reservation must be read again before any action. Nothing was changed meanwhile.",
                        "La réservation de cette session doit être relue avant toute action. Rien n’a été modifié entre-temps.",
                    ),
                    t.diag_warning,
                ));
                buttons = buttons.child(
                    Button::new("device-review-resume").tone(Tone::Raised).label(tr("Read the reservation again", "Relire la réservation")).on_click({
                        // La relecture peut renouveler : seulement pour la session montrée (à relire, par définition).
                        let shown = shown.clone();
                        cx.listener(move |this, _, _, cx| {
                            if this.still_shown(&shown, false, cx) {
                                this.resume(cx);
                            }
                        })
                    }),
                );
            } else {
                match flow.step().clone() {
                    Step::Idle => {
                        body = body.child(text(
                            tr(
                                "Check a native app on an iOS Simulator or an Android Emulator. Nothing is looked up until you ask, and nothing is installed.",
                                "Vérifie une application native sur un simulateur iOS ou un émulateur Android. Rien n’est recherché avant ta demande, et rien n’est installé.",
                            )
                            .into(),
                        ));
                        buttons = buttons.child(
                            Button::new("device-review-list").tone(Tone::Raised).label(tr("Find virtual devices", "Chercher les appareils virtuels")).on_click(cx.listener(|this, _, _, cx| this.list(cx))),
                        );
                    }
                    Step::Working(work) => {
                        body = body.child(said("device-review-working", work.label(), t.fg_soft));
                    }
                    Step::Choose => {
                        let mut tools = div().id("device-review-tools").flex().flex_col().gap(px(2.0));
                        for (i, tool) in self.tools.iter().enumerate() {
                            let color = if tool.state == ToolState::Available { t.fg_soft } else { t.diag_warning };
                            tools = tools.child(said(nth("device-review-tool", i), tool_line(tool), color));
                        }
                        body = body.child(tools);
                        for (i, (_, error)) in flow.listing().refusals.iter().enumerate() {
                            body = body.child(said(nth("device-review-refusal", i), error.message(), t.diag_warning));
                        }
                        let holder = flow.holder().clone();
                        let mut devices: Vec<_> = flow.listing().devices.iter().collect();
                        devices.sort_by(|a, b| (a.device.platform, &a.device.name, &a.device.id).cmp(&(b.device.platform, &b.device.name, &b.device.id)));
                        if devices.is_empty() {
                            body = body.child(text(tr("No virtual device found. Inser doesn’t create or install any.", "Aucun appareil virtuel trouvé. Inser n’en crée ni n’en installe aucun.").into()));
                        }
                        let mut list = div().id("device-review-devices").role(gpui_kit::Role::List).aria_label(tr("Virtual devices", "Appareils virtuels")).flex().flex_col().gap(px(4.0));
                        // Deux homonymes de même version montrent la fin de leur identifiant, sous
                        // leur ligne : une colonne étroite ne la rogne pas, la disponibilité non plus.
                        let all: Vec<_> = devices.iter().map(|l| &l.device).collect();
                        for (i, listed) in devices.iter().enumerate() {
                            let availability = listed.availability_for(&holder);
                            let d = &listed.device;
                            let (label, name) = (list_label(d, availability, &[d]), list_label(d, availability, &all));
                            let twin = twin_id(d, &all);
                            let (platform, id) = (d.platform, d.id.clone());
                            // L'appareil de la ligne fait partie de l'identité de son bouton : un appui
                            // sur une ligne ne se termine pas sur l'appareil qui la remplace.
                            list = list.child(
                                div().id(device_row(platform, &id)).flex().flex_col().child(
                                    Button::new(nth("device-review-device", i))
                                        .tone(Tone::Ghost)
                                        .label(label)
                                        .name(name)
                                        .disabled(!can_reserve(availability))
                                        .on_click(acting(&shown, cx, move |this, cx| this.reserve(platform, id.clone(), cx))),
                                )
                                .children(twin.map(|id| div().px(px(10.0)).child(said(nth("device-review-device-id", i), id, t.fg_soft)))),
                            );
                        }
                        body = body.child(list);
                        buttons = buttons.child(Button::new("device-review-refresh").tone(Tone::Ghost).label(tr("Check again", "Vérifier de nouveau")).on_click(cx.listener(|this, _, _, cx| this.list(cx))));
                    }
                    Step::Reserved => {
                        if let (Some(target), Some(r)) = (target.clone(), reservation) {
                            body = body.child(said("device-review-target", target, t.fg)).child(said("device-review-origin", origin_label(r.hold.origin), t.fg_soft));
                            if r.power == inser_core::backend::devices::Power::Off {
                                buttons = buttons.child(
                                    Button::new("device-review-boot").tone(Tone::Raised).label(tr("Start this device", "Démarrer cet appareil")).on_click(acting(&shown, cx, |this, cx| this.boot(cx))),
                                );
                            } else if let Some(listed) = flow.apps() {
                                // Une liste lue, même vide, se montre comme une liste : la ligne
                                // « aucune application » remplace ses lignes, rien d'autre ne change.
                                let mut apps = div().id("device-review-app-list").role(gpui_kit::Role::List).aria_label(tr("Apps already on the device", "Applications déjà présentes")).flex().flex_col().gap(px(4.0));
                                if listed.is_empty() {
                                    apps = apps.child(said(
                                        "device-review-apps-empty",
                                        tr("No user-installed app on this device.", "Aucune application installée par l’utilisateur sur cet appareil."),
                                        t.fg_soft,
                                    ));
                                }
                                for (i, app) in listed.iter().enumerate() {
                                    let version = app.version.as_deref().map(|v| format!(" {v}")).unwrap_or_default();
                                    let id = app.id.clone();
                                    apps = apps.child(
                                        Button::new(nth("device-review-app", i))
                                            .tone(Tone::Ghost)
                                            .label(format!("{}{version} · {}", app.name, app.id.as_str()))
                                            .track_focus(&self.app_focus[i])
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.choose_app(&id, cx);
                                                this.asked(this.app_focus[i].clone(), window, cx);
                                            })),
                                    );
                                }
                                body = body.child(apps.test_support());
                                // Relire relance la même lecture : la nouvelle liste remplace
                                // l'ancienne ; un échec la garde (le modèle n'écrit que le succès).
                                // Proposé seulement sur un appareil en marche : `begin_apps` ne lit
                                // pas sinon (`Booting`, `Unknown` relus à la libération).
                                if r.power == inser_core::backend::devices::Power::Running {
                                    buttons = buttons.child(
                                        Button::new("device-review-apps-reload").tone(Tone::Ghost).label(tr("Reload apps", "Relire les applications")).on_click(acting(&shown, cx, |this, cx| this.load_apps(cx))),
                                    );
                                }
                            } else {
                                buttons = buttons.child(
                                    Button::new("device-review-apps").tone(Tone::Raised).label(tr("Show the apps on this device", "Voir les applications de cet appareil")).on_click(acting(&shown, cx, |this, cx| this.load_apps(cx))),
                                );
                            }
                        }
                        if flow.can_stop() {
                            buttons = buttons.child(shutdown(&self.shutdown_focus, cx));
                        } else if flow.shuts_down_elsewhere() {
                            body = body.child(shutdown_elsewhere(t.fg_soft));
                        }
                        buttons = buttons.child(refresh_state(&shown, cx)).child(release_button(&self.release_focus, cx));
                    }
                    Step::ConfirmOpen(app) => {
                        let device = reservation.map(|r| r.hold.device_name.clone()).unwrap_or_default();
                        let question = tr_format!(
                            "Open {} ({}) on {device}? Only this app on this reserved device. Nothing is installed.",
                            "Ouvrir {} ({}) sur {device} ? Seulement cette application, sur cet appareil réservé. Rien n’est installé.",
                            app.name,
                            app.id.as_str()
                        );
                        body = body.child(said("device-review-confirm-text", question, t.fg));
                        buttons = buttons
                            .child(cancel_button("device-review-open-cancel", Tone::Default, &self.cancel_focus, Self::cancel_open, cx))
                            .child(Button::new("device-review-open-confirm").tone(Tone::Raised).label(tr("Open", "Ouvrir")).on_click(acting(&shown, cx, |this, cx| this.confirm_open(cx))));
                    }
                    Step::Ready | Step::Attached => {
                        if let (Some(target), Some(r)) = (target.clone(), reservation) {
                            body = body.child(said("device-review-target", target, t.fg)).child(said("device-review-origin", origin_label(r.hold.origin), t.fg_soft));
                        }
                        if let Some(app) = flow.app() {
                            body = body.child(said("device-review-app", tr_format!("Open app · {}", "Application ouverte · {}", app.name), t.fg_soft));
                        }
                        if let Some((destination, file, _)) = flow.attached() {
                            let _ = destination;
                            body = body.child(said("device-review-attached", tr_format!("Added to {}: {}", "Ajoutée à {} : {}", session_label, file.name), t.fg));
                            buttons = buttons.child(Button::new("device-review-remove").tone(Tone::Warn).label(tr("Remove from draft", "Retirer du brouillon")).on_click(acting(&shown, cx, |this, cx| this.remove(cx))));
                        }
                        buttons = buttons.child(Button::new("device-review-capture").tone(Tone::Raised).label(tr("Capture the device screen", "Capturer l’écran de l’appareil")).on_click(acting(&shown, cx, |this, cx| this.capture(cx))));
                        if flow.can_stop() {
                            buttons = buttons.child(shutdown(&self.shutdown_focus, cx));
                        } else if flow.shuts_down_elsewhere() {
                            body = body.child(shutdown_elsewhere(t.fg_soft));
                        }
                        buttons = buttons.child(refresh_state(&shown, cx)).child(release_button(&self.release_focus, cx));
                    }
                    Step::Preview => {
                        if let (Some(shot), Some((image, size))) = (flow.shot(), self.shown.clone()) {
                            let summary = shot.provenance.summary();
                            let (w, h) = shot_display(size);
                            let name: SharedString = tr_format!("Capture of {summary}, {} × {} pixels", "Capture de {summary}, {} × {} pixels", size.0, size.1).into();
                            body = body
                                .child(
                                    div()
                                        .id("device-review-shot")
                                        .role(gpui_kit::Role::Image)
                                        .aria_label(name)
                                        .flex_none()
                                        .w(px(w))
                                        .h(px(h))
                                        .border_1()
                                        .border_color(t.hairline)
                                        .child(img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Fill))
                                        .test_support(),
                                )
                                .child(said("device-review-provenance", summary, t.fg))
                                .child(said("device-review-destination", tr_format!("Will be added to {}", "Destination · {}", session_label), t.fg_soft));
                        }
                        let needs = flow.needs_confirmation();
                        if needs {
                            body = body.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().min_w_0().flex_1().child(said(
                                        "device-review-changed",
                                        tr_format!("The thread changed. Add this image to {} instead?", "Le fil a changé. Ajouter plutôt cette image à {} ?", session_label),
                                        t.diag_warning,
                                    )))
                                    .child(Button::new("device-review-use-thread").tone(Tone::Warn).label(tr("Use this thread", "Utiliser ce fil")).on_click(acting(&shown, cx, |this, cx| this.use_current_thread(cx)))),
                            );
                        }
                        buttons = buttons
                            .child(Button::new("device-review-discard").label(tr("Discard", "Écarter")).on_click(acting(&shown, cx, |this, cx| this.discard(cx))))
                            .child(Button::new("device-review-attach").tone(Tone::Raised).label(tr("Add to draft", "Ajouter au brouillon")).disabled(needs).on_click(acting(&shown, cx, |this, cx| this.attach(cx))));
                    }
                    Step::ConfirmRelease => {
                        let device = reservation.map(|r| r.hold.device_name.clone()).unwrap_or_default();
                        // Rien n'a été relu pour ce dialogue : il ne dit pas si l'appareil est allumé.
                        body = body.child(said(
                            "device-review-release-text",
                            tr_format!(
                                "Release {device}? Another session can then reserve it. Inser won’t shut it down.",
                                "Libérer {device} ? Une autre session pourra ensuite le réserver. Inser ne l’éteindra pas."
                            ),
                            t.fg,
                        ));
                        buttons = buttons
                            .child(cancel_button("device-review-release-cancel", Tone::Ghost, &self.cancel_focus, Self::cancel_release, cx))
                            .child(Button::new("device-review-release-confirm").tone(Tone::Raised).label(tr("Release", "Libérer")).on_click(acting(&shown, cx, |this, cx| this.confirm_release(cx))));
                    }
                    Step::ConfirmStop => {
                        // Nom, version du système et fin de l'UDID : deux homonymes se distinguent.
                        // L'accord porte cet UDID et ce nom ; un nom relu différent le périme.
                        let device = reservation.map(stop_target).unwrap_or_default();
                        body = body.child(said(
                            "device-review-shutdown-text",
                            tr_format!(
                                "Shut down {device}? It will be shut down even if you or another program started it. The reservation will be released.",
                                "Éteindre {device} ? Il sera éteint même si toi ou un autre programme l’avez démarré. La réservation sera rendue."
                            ),
                            t.fg,
                        ));
                        buttons = buttons
                            .child(cancel_button("device-review-shutdown-cancel", Tone::Ghost, &self.cancel_focus, Self::cancel_stop, cx))
                            .child(Button::new("device-review-shutdown-confirm").tone(Tone::Warn).label(tr("Shut down", "Éteindre")).on_click({
                                // Lié à la question montrée par cette trame, jamais relu au clic.
                                let shown = shown.clone();
                                cx.listener(move |this, _, _, cx| this.confirm_stop(&shown, cx))
                            }));
                    }
                    Step::Stopped(outcome) => {
                        let kept = outcome.reservation().is_some();
                        body = body.child(said("device-review-stopped", outcome.message(), if kept { t.diag_warning } else { t.fg }));
                        if kept {
                            // Gardée : relire l'état ou libérer, jamais une seconde commande d'ici.
                            if let Some(target) = target.clone() {
                                body = body.child(said("device-review-target", target, t.fg));
                            }
                            buttons = buttons
                                .child(refresh_state(&shown, cx))
                                .child(release_button(&self.release_focus, cx))
                                .child(Button::new("device-review-back").tone(Tone::Ghost).label(tr("Back", "Retour")).on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))));
                        } else {
                            buttons = buttons.child(Button::new("device-review-done").label(tr("Done", "Terminé")).on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))));
                        }
                    }
                    Step::Released(done) => {
                        body = body.child(said("device-review-released", done.message(), t.fg));
                        buttons = buttons.child(Button::new("device-review-done").label(tr("Done", "Terminé")).on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))));
                    }
                    Step::Refused(error) => {
                        body = body.child(said("device-review-error", error.message(), t.diag_error));
                        for choice in error.choices() {
                            buttons = buttons.child(choice_button(choice, &shown, cx));
                        }
                        if reservation.is_some() || error.choices().is_empty() || matches!(error, DeviceError::Lost) {
                            buttons = buttons.child(Button::new("device-review-back").tone(Tone::Ghost).label(tr("Back", "Retour")).on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))));
                        }
                    }
                }
            }
        }
        if let Some(notice) = self.notice.clone() {
            body = body.child(said("device-review-notice", notice, t.diag_warning));
        }
        div()
            .id("device-review")
            .role(gpui_kit::Role::Group)
            .aria_label(title)
            // Échap annule la question ouverte (le focus est sur l'un de ses boutons).
            .on_key_down(cx.listener(Self::on_key))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .p(px(12.0))
            .min_w_0()
            .child(div().id("device-review-title").role(gpui_kit::Role::Heading).aria_label(title).text_role(typography::DIALOG_DESCRIPTION, cx).text_color(t.fg).child(title))
            .child(body)
            .when(true, |d| d.child(buttons))
            .test_support()
    }
}

#[cfg(test)]
mod tests;
