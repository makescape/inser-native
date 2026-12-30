//! Page « Application » (`settings/HarnessPage.tsx`, page `harness` du store). En tête, la section
//! « inser » : la build qui tourne (`BUILD`), sa provenance (bundle installé depuis le catalogue
//! signé, ou build de développement mise à jour par git), l'état de sa mise à jour
//! ([`AppUpdateModel`] : recherche, téléchargement, version prête, échec, retour arrière),
//! « Rechercher une mise à jour » et « Redémarrer pour mettre à jour » (build de développement :
//! les commits de l'upstream de ses sources et « Mettre à jour (git pull) »), puis le canal des versions,
//! commun à inser et au harness. Ensuite l'état du paquet
//! termorcharness installé, la version qui tourne, d'où elle vient, et celle qui attend le prochain
//! démarrage du daemon ; le canal des versions (Stable ou Dernière). inser prépare une version
//! plus récente du catalogue du canal en arrière-plan (au démarrage, puis toutes les heures), ou
//! à la demande (« Rechercher une mise à jour », `harness_package_update`) ; elle n'est prise
//! qu'au redémarrage du harness, que « Redémarrer pour mettre à jour » lance sur l'écran de
//! mise à jour (`HarnessUpdateModel`).
//!
//! Paquet tiers, le recours : un harness construit ailleurs (termorcharness…) s'installe depuis
//! son archive `.tar.gz` ou son dossier (« Installer un paquet… », `harness_package_install`). Il
//! passe avant le catalogue jusqu'à son retrait (« Retirer ») ; un paquet tiers `termorcharness`
//! plus ancien que la dernière version du canal se voit proposer celle-ci.
//!
//! Le harness, sous la ligne du paquet : Kernel ou Bash (`Segmented`, gardé dans
//! `inser.agents.harness` à côté du canal), Bash seulement quand le paquet épingle
//! `bin/orcharness-bash`. Ce qui tourne est dit (« Hôte actif · Bash 0.2.0 »),
//! et pourquoi Bash choisi a laissé la place au Kernel. Changer redémarre le harness ; des tours
//! en cours sont d'abord confirmés (« Arrêter les N agents et changer »).
//!
//! Une build de développement ajoute « Source du harness » sous le canal (`source`).

use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions,
    Render, Role, StatefulInteractiveElement as _, Styled as _, Task, Window, div, px,
};
use inser_agents::harness::core::{BASH_PROGRAM, HarnessKind, HarnessPackage, HarnessUpdate, Recovery, NO_PACKAGE, check_harness_update, harness_package};
use inser_agents::harness::source::HarnessSourceModel;
use inser_agents::harness::update::{running_sentence, stored_kind};
use inser_agents::app_update::{self as app, AppUpdateModel, BUILD, Provenance, provenance_text, rollback_sentence, state_line};
use inser_agents::harness::update::{Channel, HarnessUpdateModel, Phase, channel_note, percent};
use inser_agents::harness::AuditNoteEvent;
use inser_agents::store::{AgentsStore, HarnessLink};
use inser_core::harness::{fixed_package_reason, persistent_kernel_reason, service::Mode};
use inser_agents::review::agent_review::AgentReviews;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, failed, group, page_head, pending, row, section, toggle_named};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::Core;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};

use super::engine_setup::{icon_button, spin_icon};
use crate::controls::{segmented, segmented_enabled};
use crate::roles;

/// US39 : continuer après avoir quitté (choix du mode, hôte, arrêt contrôlé).
pub mod attachment;
mod forges;
/// Une autre copie d'Inser sur cet ordinateur : accès, association, décision, fil partagé.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod nearby;
/// MOB-02 : téléphones et tablettes associés, invitations, droits et retrait.
pub mod pairing;
pub mod service;
mod ssh;
pub(crate) use ssh::Ssh;
/// Build de développement : harness du dépôt voisin, ou celui d’un Inser publié.
mod source;

/// Provenance du paquet, en clair.
pub fn source_text(source: &str) -> String {
    match source {
        "installé" => tr("Installed from the signed catalog", "Installé depuis le catalogue signé").into(),
        "catalogue" => tr("Downloaded from the signed catalog at startup", "Téléchargé du catalogue signé à ce démarrage").into(),
        "épinglé" => tr("Orcharness verified against the checksum included in Inser", "Orcharness vérifié avec l’empreinte incluse dans Inser").into(),
        "bundled" => tr("Included in this local build of Inser", "Inclus dans cette version locale d’Inser").into(),
        "local" => tr("Local development package", "Paquet local de développement").into(),
        "tiers" => tr("Installed manually from an archive or folder", "Installé à la main, depuis son archive ou son dossier").into(),
        other => other.into(),
    }
}

/// La provenance en quelques mots, en tête du groupe « Paquet du harness » ; `None` pour une
/// provenance inconnue.
pub fn source_tag(source: &str) -> Option<&'static str> {
    match source {
        "installé" | "catalogue" => Some(tr("signed catalog", "catalogue signé")),
        "épinglé" => Some(tr("verified by Inser", "vérifié par Inser")),
        "tiers" => Some(tr("installed manually", "installé à la main")),
        "bundled" => Some(tr("bundled with Inser", "inclus dans Inser")),
        "local" => Some(tr("local package", "paquet local")),
        _ => None,
    }
}

/// Le nom du paquet tel qu'il s'affiche devant sa build : celui du manifeste, sinon « Harness ».
pub fn package_name(view: &HarnessPackage) -> &str {
    view.name.as_deref().filter(|name| !name.is_empty()).unwrap_or("Harness")
}

/// Le programme annonce soit son numéro, soit son nom suivi du numéro.
/// Le nom du paquet ne doit jamais être ajouté devant celui du processus.
pub(super) fn host_version(kind: HarnessKind, version: Option<&str>, rpc: Option<u32>) -> String {
    let name = kind.name();
    let raw = version.unwrap_or_default().trim();
    let program = match kind {
        HarnessKind::Bash => "orcharness-bash",
        HarnessKind::Kernel => "orcharness-kernel",
    };
    let number = raw.strip_prefix(program).filter(|tail| tail.is_empty() || tail.starts_with(char::is_whitespace))
        .unwrap_or(raw).trim();
    let mut line = if number.is_empty() {
        name.to_owned()
    } else if number.starts_with(|c: char| c.is_ascii_digit()) {
        format!("{name} {number}")
    } else {
        format!("{name} · {number}")
    };
    if let Some(protocol) = rpc.filter(|n| *n > 0) {
        line.push_str(&format!(" · RPC {protocol}"));
    }
    line
}

pub fn kind_running_line(view: &HarnessPackage) -> String {
    if !view.running {
        return tr("The session host is stopped.", "L'hôte des sessions est arrêté.").into();
    }
    let host = host_version(view.kind, view.daemon.as_deref(), None);
    tr_format!("Active host · {host}", "Hôte actif · {host}")
}

/// N'annoncer un retour automatique que si un autre paquet a été vérifié.
fn recovery_line(recovery: &Recovery) -> (String, bool) {
    match recovery {
        Recovery::Manual => (tr(
            "Automatic rollback is off for this package. Keep a working copy before replacing it.",
            "Le retour automatique est désactivé pour ce paquet. Garde une copie fonctionnelle avant de le remplacer.",
        ).into(), false),
        Recovery::Current => (tr(
            "The current package is the recovery point for the next update.",
            "Le paquet actuel sert de point de reprise pour la prochaine mise à jour.",
        ).into(), false),
        Recovery::Missing => (tr(
            "Start Kernel once to save a recovery point for the next update.",
            "Démarre Kernel une fois pour garder un point de reprise avant la prochaine mise à jour.",
        ).into(), false),
        Recovery::Ready { build } => (tr_format!(
            "Verified fallback · {build}",
            "Paquet de repli vérifié · {build}"
        ), false),
        Recovery::Invalid => (tr(
            "The saved recovery package is missing or invalid. Keep a working copy and start Kernel before updating.",
            "Paquet de repli absent ou invalide. Garde une copie fonctionnelle et démarre Kernel avant la mise à jour.",
        ).into(), true),
    }
}

/// Pourquoi Bash ne se choisit pas : le paquet ne l'épingle pas.
pub fn bash_missing_reason() -> String {
    tr_format!(
        "This package does not include Bash ({BASH_PROGRAM}). Install a package that ships it to compare the two harnesses.",
        "Ce paquet ne contient pas Bash ({BASH_PROGRAM}). Installe un paquet qui le livre pour comparer les deux harnesses."
    )
}

/// Ce qu'un choix de harness déclenche.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KindStep {
    /// Déjà celui qui tourne, comme choisi : rien.
    Nothing,
    /// Des tours tournent : ils s'arrêteraient, la fenêtre demande d'abord.
    Confirm,
    /// Le harness redémarre tout de suite sur le choix.
    Switch,
}

/// Le pas d'un choix : `kept`, le harness gardé ; `running`, celui qui tourne et s'il a remplacé
/// Bash (`notice`) ; `turns`, les tours en cours. Choisir de nouveau Bash après un repli réessaie.
pub fn kind_step(chosen: HarnessKind, kept: HarnessKind, running: Option<(HarnessKind, bool)>, turns: usize) -> KindStep {
    let settled = chosen == kept && running.is_none_or(|(kind, notice)| kind == chosen && !notice);
    match (settled, turns) {
        (true, _) => KindStep::Nothing,
        (false, 0) => KindStep::Switch,
        (false, _) => KindStep::Confirm,
    }
}

/// Le bouton qui confirme un changement de harness pendant des tours en cours.
pub fn switch_label(running: usize, kind: HarnessKind) -> String {
    match running {
        0 => tr_format!("Switch to {}", "Passer à {}", kind.name()),
        1 => tr_format!("Stop the agent and switch to {}", "Arrêter l'agent et passer à {}", kind.name()),
        n => tr_format!("Stop {n} agents and switch to {}", "Arrêter les {n} agents et passer à {}", kind.name()),
    }
}

/// La recherche de mise à jour : rien encore, en cours, son résultat ou son échec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    Idle,
    Checking,
    Done(HarnessUpdate),
    Failed(String),
}

/// Ce que dit la ligne sous la provenance après une recherche : `(texte, échec)`.
pub fn check_note(check: &Check) -> Option<(String, bool)> {
    match check {
        Check::Failed(e) => Some((tr_format!("Could not check for updates: {e}", "Recherche impossible : {e}"), true)),
        Check::Done(HarnessUpdate::Unconfirmed { reason }) => Some((tr_format!(
            "Waiting for the catalog to propagate ({reason}). Check again in a few minutes.",
            "En attente de propagation du catalogue ({reason}). Réessayez dans quelques minutes."
        ), false)),
        Check::Done(HarnessUpdate::Local) => Some((tr("Local package. Catalog updates won’t replace it.", "Paquet local : le catalogue ne le remplace pas.").into(), false)),
        _ => None,
    }
}

/// La provenance d'inser en quelques mots, en tête de la section « inser ».
pub fn app_source_tag(provenance: Provenance) -> Option<&'static str> {
    match provenance {
        Provenance::Bundle => Some(tr("macOS app", "application macOS")),
        Provenance::LocalBundle => Some(tr("local build", "version locale")),
        Provenance::Development => Some(tr("development build", "build de développement")),
        Provenance::Unsupported => None,
    }
}

pub struct HarnessPage {
    update: Entity<HarnessUpdateModel>,
    app_update: Entity<AppUpdateModel>,
    view: Option<HarnessPackage>,
    link: HarnessLink,
    error: Option<String>,
    busy: bool,
    check: Check,
    /// Ce qu'a donné la dernière installation ou le dernier retrait d'un paquet tiers :
    /// `(texte, échec)`.
    third_party_note: Option<(String, bool)>,
    /// Le harness choisi (gardé), celui qui attend une confirmation (des tours tournent), et le
    /// changement en cours.
    kind: HarnessKind,
    confirm_kind: Option<HarnessKind>,
    switching: bool,
    kind_error: Option<String>,
    /// La source du harness d'une build de développement.
    source: Entity<HarnessSourceModel>,
    /// Le service en arrière-plan du profil Kernel (US39).
    service: service::ServiceState,
    /// Les hôtes Agents distants (US44).
    attachment: attachment::AttachmentState,
    ssh: Entity<Ssh>,
    forges: Entity<forges::ForgesView>,
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    nearby: Entity<nearby::NearbyView>,
    /// Les téléphones et tablettes associés à ce poste (MOB-02).
    pairing: pairing::PairingState,
    _read: Option<Task<()>>,
    _observe: gpui_kit::Subscription,
    _observe_link: gpui_kit::Subscription,
    _observe_app: gpui_kit::Subscription,
    _observe_source: gpui_kit::Subscription,
    _observe_reviews: gpui_kit::Subscription,
}

pub(super) fn core_of(cx: &App) -> Option<Arc<Core>> {
    cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone())
}

impl HarnessPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ssh = cx.new(|_| Ssh::default());
        Self::with_ssh(ssh, cx)
    }

    pub(crate) fn with_ssh(ssh: Entity<Ssh>, cx: &mut Context<Self>) -> Self {
        // Le lien sait déjà qu'aucun paquet n'est installé : pas de nouvelle lecture (elle relirait
        // le catalogue pour rien), « Relire » ou une installation la refont.
        let missing = AgentsStore::global(cx).read(cx).link.missing_package();
        let error = missing.then(|| NO_PACKAGE.to_owned());
        let update = HarnessUpdateModel::global(cx);
        // Une version prête, un redémarrage fini : la ligne du paquet relit ce qu'elle montre.
        let observe = cx.observe(&update, |this: &mut Self, update, cx| {
            let phase = update.read(cx).status.as_ref().map(|s| s.phase.clone());
            if matches!(phase, Some(Phase::Ready | Phase::Idle)) && this.view.is_some() {
                let pending = this.view.as_ref().and_then(|v| v.pending.clone());
                let ready = phase == Some(Phase::Ready);
                if ready != pending.is_some() {
                    this.read(cx);
                }
            }
            cx.notify();
        });
        // Sans paquet, un changement de canal relance l'installation : la page relit le paquet dès
        // que le lien n'est plus « aucun paquet » (la lecture attend la fin du démarrage).
        let store = AgentsStore::global(cx);
        let observe_link = cx.observe(&store, |this: &mut Self, store, cx| {
            let link = &store.read(cx).link;
            if this.link != *link {
                this.link = link.clone();
                match link {
                    HarnessLink::Ready => this.read(cx),
                    HarnessLink::Lost { reason, .. } => {
                        // Une lecture lancée avant la perte ne peut plus annoncer un hôte actif.
                        this._read = None;
                        this.view = None;
                        this.error = Some(if link.missing_package() { NO_PACKAGE.into() } else { reason.clone() });
                        this.confirm_kind = None;
                        cx.notify();
                    }
                    HarnessLink::Connecting { .. } => {
                        this._read = None;
                        this.view = None;
                        this.error = None;
                        cx.notify();
                    }
                }
            }
            this.track_shown(cx);
        });
        let app_update = AppUpdateModel::global(cx);
        let observe_app = cx.observe(&app_update, |_, _, cx| cx.notify());
        let source = HarnessSourceModel::global(cx);
        let observe_source = cx.observe(&source, |_, _, cx| cx.notify());
        let reviews = AgentReviews::global(cx);
        let observe_reviews = cx.observe(&reviews, |_, _, cx| cx.notify());
        let mut this = Self {
            update,
            app_update,
            view: None,
            link: store.read(cx).link.clone(),
            error,
            busy: false,
            check: Check::Idle,
            third_party_note: None,
            kind: stored_kind(&inser_agents::persist::storage(cx)),
            confirm_kind: None,
            switching: false,
            kind_error: None,
            source,
            service: service::ServiceState::shown(service::page_shown(cx)),
            attachment: attachment::AttachmentState::default(),
            ssh,
            forges: cx.new(forges::ForgesView::new),
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            nearby: cx.new(nearby::NearbyView::new),
            pairing: pairing::PairingState::default(),
            _read: None,
            _observe: observe,
            _observe_link: observe_link,
            _observe_app: observe_app,
            _observe_source: observe_source,
            _observe_reviews: observe_reviews,
        };
        if !missing {
            this.read(cx);
        }
        this
    }

    fn real(cx: &App) -> bool {
        AgentsStore::is_real_harness(cx) && core_of(cx).is_some()
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        if !Self::real(cx) {
            return;
        }
        let Some(core) = core_of(cx) else { return };
        self.error = None;
        cx.notify();
        self.read_service(cx);
        let read = harness_package(&core);
        self._read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(v) => this.view = Some(v),
                    Err(e) => {
                        this.view = None;
                        this.error = Some(e);
                    }
                }
                cx.notify();
            });
        }));
    }

    /// « Redémarrer pour mettre à jour » : l'écran de mise à jour suit le redémarrage.
    fn restart(&mut self, cx: &mut Context<Self>) {
        self.check = Check::Idle;
        HarnessUpdateModel::start(cx);
    }

    /// Le canal des versions, commun à inser et au harness : Stable ou Dernière. En changer relit
    /// les deux catalogues du canal.
    fn channel_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let model = self.update.read(cx);
        let channel = model.channel;
        // Ce que le canal laisse au harness (version plus récente gardée, paquet hors catalogue).
        let note = model.status.as_ref().filter(|s| s.channel == channel).and_then(channel_note).map(|n| tr_format!("Harness: {n}", "Harness : {n}"));
        row()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_color(t.fg).child(tr("Update channel", "Canal des mises à jour")))
                    .child(
                        div()
                            .mt(px(4.0))
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.fg_muted)
                            .child(tr(
                                "Applies to Inser and the harness. Stable provides tested releases. Latest gets each new release sooner. Neither channel downgrades installed versions.",
                                "Pour Inser et le harness. Stable : les versions éprouvées. Dernière : chaque version publiée, plus tôt. Jamais de retour à une version plus ancienne.",
                            )),
                    )
                    .when_some(note, |d, note| {
                        d.child(
                            div()
                                .id("harness-channel-note")
                                .role(Role::Label)
                                .aria_label(note.clone())
                                .mt(px(4.0))
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(t.fg_soft)
                                .child(note),
                        )
                    }),
            )
            .child(segmented(
                "harness-channel",
                &channel,
                vec![(Channel::Stable, "Stable".into()), (Channel::Latest, tr("Latest", "Dernière").into())],
                |channel, _, cx| HarnessUpdateModel::set_channel(channel, cx),
                cx,
            ))
            .into_any_element()
    }

    /// Le sélecteur de fichiers du système : une archive `.tar.gz` ou un dossier de paquet.
    fn choose_package(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some(tr("Install", "Installer").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(source) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| this.install(source, cx));
        })
        .detach();
    }

    /// Installe le paquet choisi et redémarre le harness dessus.
    pub fn install(&mut self, source: std::path::PathBuf, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.third_party_note = None;
        cx.notify();
        let install = AgentsStore::install_harness_package(source, cx);
        cx.spawn(async move |this, cx| {
            let result = install.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.check = Check::Idle;
                this.third_party_note = Some(match result {
                    Ok(p) => (tr_format!("{} {} installed.", "{} {} installé.", p.name, p.build), false),
                    Err(e) => (tr_format!("Installation rejected: {e}", "Installation refusée : {e}"), true),
                });
                this.read(cx);
            });
        })
        .detach();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.third_party_note = None;
        cx.notify();
        let remove = AgentsStore::remove_harness_package(cx);
        cx.spawn(async move |this, cx| {
            let result = remove.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.check = Check::Idle;
                this.third_party_note = Some(match result {
                    Ok(()) => (tr("Package removed.", "Paquet retiré.").into(), false),
                    Err(e) => (tr_format!("Could not remove package: {e}", "Retrait impossible : {e}"), true),
                });
                this.read(cx);
            });
        })
        .detach();
    }

    /// Un choix de harness : tout de suite sans tour en cours, sinon après confirmation.
    fn choose_kind(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        if self.switching {
            return;
        }
        self.kind_error = None;
        let running = self.view.as_ref().filter(|v| v.running).map(|v| (v.kind, v.notice.is_some()));
        let turns = AgentsStore::global(cx).read(cx).running_turns();
        match kind_step(kind, self.kind, running, turns) {
            KindStep::Nothing => self.confirm_kind = None,
            KindStep::Confirm => self.confirm_kind = Some(kind),
            KindStep::Switch => return self.switch_kind(kind, cx),
        }
        cx.notify();
    }

    /// Garde le harness choisi et redémarre le harness dessus, puis relit ce qui tourne.
    fn switch_kind(&mut self, kind: HarnessKind, cx: &mut Context<Self>) {
        self.confirm_kind = None;
        self.switching = true;
        cx.notify();
        let switch = AgentsStore::switch_harness_kind(kind, cx);
        cx.spawn(async move |this, cx| {
            let result = switch.await;
            let _ = this.update(cx, |this, cx| {
                this.switching = false;
                this.kind = stored_kind(&inser_agents::persist::storage(cx));
                if let Err(e) = result {
                    this.kind_error = Some(e);
                }
                this.read(cx);
            });
        })
        .detach();
    }

    /// La ligne « Harness » : Kernel ou Bash, ce qui tourne, et pourquoi Bash n'est pas là.
    fn kind_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let view = self.view.as_ref();
        let offered = view.is_some_and(|v| v.bash);
        // Bash gardé sans paquet qui l'offre : le retour au Kernel reste possible.
        let reserved = self.service.summary.as_ref().is_some_and(|s| {
            s.as_ref().is_ok_and(|s| s.view.mode == Ok(Mode::Persistent))
        });
        let enabled = !self.switching && (self.kind == HarnessKind::Bash || (offered && !reserved));
        let turns = AgentsStore::global(cx).read(cx).running_turns();
        let small = |s: String, c| div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(c).child(s);
        let running = view.map(kind_running_line);
        let notice = view.and_then(|v| v.notice.clone());
        let missing = if reserved {
            Some(persistent_kernel_reason().into())
        } else {
            view.filter(|v| !v.bash).map(|_| bash_missing_reason())
        };
        let confirm = self.confirm_kind.map(|kind| {
            div()
                .mt(px(8.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .id("harness-kind-confirm-text")
                        .role(Role::Label)
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.diag_warning)
                        .child(running_sentence(turns).unwrap_or_else(|| tr("No agent is running anymore.", "Plus aucun agent ne tourne.").into())),
                )
                .child(
                    Button::new("harness-kind-confirm")
                        .tone(Tone::Warn)
                        .label(switch_label(turns, kind))
                        .on_click(cx.listener(move |this, _, _, cx| this.switch_kind(kind, cx))),
                )
                .child(
                    Button::new("harness-kind-cancel")
                        .tone(Tone::Ghost)
                        .label(tr("Cancel", "Annuler"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.confirm_kind = None;
                            cx.notify();
                        })),
                )
        });
        row()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_color(t.fg).child(tr("Session host", "Hôte des sessions")))
                    .child(small(
                        tr(
                            "Kernel provides the full toolset. Bash provides one shell tool. Each host keeps its own sessions and version. Switching restarts the host.",
                            "Kernel propose tous les outils. Bash propose uniquement le terminal. Chaque hôte a ses propres sessions et sa propre version. Changer d’hôte le redémarre.",
                        )
                        .into(),
                        t.fg_muted,
                    ))
                    .when_some(running, |d, line| {
                        d.child(
                            div()
                                .id("harness-kind-running")
                                .role(Role::Status)
                                .aria_label(line.clone())
                                .child(small(line, t.fg_soft)),
                        )
                    })
                    .when_some(notice, |d, notice| {
                        d.child(div().id("harness-kind-notice").role(Role::Label).aria_label(notice.clone()).child(small(notice, t.diag_warning)))
                    })
                    .when_some(missing, |d, reason| {
                        d.child(div().id("harness-kind-missing").role(Role::Label).aria_label(reason.clone()).child(small(reason, t.fg_muted)))
                    })
                    .when_some(self.kind_error.clone(), |d, e| d.child(small(tr_format!("Could not switch: {e}", "Changement impossible : {e}"), t.diag_error)))
                    .when_some(confirm, |d, confirm| d.child(confirm)),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(self.switching, |d| d.child(spin_icon("harness-kind-spin", Lucide::LoaderCircle, 12.0, true)))
                    .child(segmented_enabled(
                        "harness-kind",
                        &self.kind,
                        vec![(HarnessKind::Kernel, "Kernel".into()), (HarnessKind::Bash, "Bash".into())],
                        enabled,
                        {
                            let page = cx.entity().downgrade();
                            move |kind, _, cx| {
                                let _ = page.update(cx, |this, cx| this.choose_kind(kind, cx));
                            }
                        },
                    )),
            )
            .into_any_element()
    }

    /// Aucun paquet sur la machine : un état, pas une panne (rien à réessayer).
    fn no_package(&self) -> bool {
        self.error.as_deref() == Some(NO_PACKAGE)
    }

    /// La ligne « Paquet tiers » : installer un harness construit ailleurs, ou le retirer.
    fn third_party_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let active = self.view.as_ref().is_some_and(|view| view.source == "tiers");
        let (title, help) = if active {
            (tr("Manually installed package", "Paquet installé à la main"), tr(
                "Removing the package stops the harness. Its sessions stay on disk.",
                "Le retirer arrête le harness ; ses sessions restent sur le disque.",
            ))
        } else if self.no_package() {
            (tr("Install manually", "Installer à la main"), tr(
                "Choose the official Orcharness Kernel .tar.gz for your computer or its extracted folder.",
                "Choisis l’archive .tar.gz officielle d’Orcharness Kernel pour ta machine ou son dossier extrait.",
            ))
        } else {
            (tr("Install manually", "Installer à la main"), tr(
                "Choose a verified .tar.gz archive or folder. Installing it restarts the harness.",
                "Choisis une archive .tar.gz ou un dossier de provenance vérifiée. L’installation redémarre le harness.",
            ))
        };
        row()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_color(t.fg).child(title))
                    .child(div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(help))
                    .child(div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr(
                        "Versions identify the package and each program separately. Sessions stay in their original profile.",
                        "Le paquet et chaque programme ont leur propre numéro de version. Les sessions restent dans leur profil d’origine.",
                    )))
                    .child(inser_agents_ui::widgets::no_harness::official_package_link(cx))
                    .when_some(self.third_party_note.clone(), |d, (note, failed)| {
                        d.child(
                            div()
                                .id("harness-third-party-note")
                                .role(Role::Label)
                                .aria_label(note.clone())
                                .mt(px(4.0))
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(if failed { t.diag_error } else { t.fg_muted })
                                .child(note),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(active, |d| {
                        d.child(
                            Button::new("harness-third-party-remove")
                                .tone(Tone::Danger)
                                .disabled(self.busy)
                                .label(tr("Remove", "Retirer"))
                                .on_click(cx.listener(|this, _, _, cx| this.remove(cx))),
                        )
                    })
                    .child(
                        Button::new("harness-third-party-install")
                            .disabled(self.busy)
                            .child(spin_icon("harness-third-party-spin", Lucide::PackagePlus, 12.0, self.busy))
                            .name(tr("Install package…", "Installer un paquet…"))
                            .child(if self.busy { tr("Installing…", "Installation…") } else { tr("Install package…", "Installer un paquet…") })
                            .on_click(cx.listener(|this, _, window, cx| this.choose_package(window, cx))),
                    ),
            )
            .into_any_element()
    }

    // La version trouvée s'installe à côté : la relecture fait paraître « Mettre à jour vers … ».
    fn check_update(&mut self, cx: &mut Context<Self>) {
        let Some(core) = core_of(cx) else { return };
        self.check = Check::Checking;
        cx.notify();
        let requested_channel = self.update.read(cx).channel;
        let noted = AgentsStore::global(cx).update(cx, |s, cx| s.note_update(AuditNoteEvent::UpdateChecked, None, cx));
        cx.spawn(async move |this, cx| {
            let result = match noted.await {
                Ok(()) => check_harness_update(&core).await,
                Err(reason) => Err(reason),
            };
            let _ = this.update(cx, |this, cx| {
                this.check = match result {
                    _ if this.update.read(cx).channel != requested_channel => Check::Idle,
                    // Le canal affiche déjà cet avertissement et le retire à la prochaine lecture.
                    Ok(HarnessUpdate::Unconfirmed { .. }) if this.update.read(cx).status.is_some() => Check::Idle,
                    Ok(r) => Check::Done(r),
                    Err(e) => Check::Failed(e),
                };
                this.read(cx);
            });
        })
        .detach();
    }

    /// La ligne d'inser : la build qui tourne, sa provenance, l'état de sa mise à jour, un retour
    /// arrière s'il y en a eu un ; à droite, l'action du moment.
    fn app_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let lock = AgentsStore::global(cx).read(cx).updates_lock();
        let m = self.app_update.read(cx);
        let status = m.status.clone();
        let checking = m.checking;
        let (line, tone) = state_line(&status, m.check_error.as_deref());
        let color = match tone {
            app::Tone::Muted => t.fg_muted,
            app::Tone::Warning => t.diag_warning,
            app::Tone::Error => t.diag_error,
        };
        let small = |s: String, c| div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(c).child(s);
        let rollback = status.rollback.as_ref().map(|r| match r.reason.trim() {
            "" => tr_format!("Rollback: {}", "Retour arrière : {}", rollback_sentence(r)),
            reason => tr_format!("Rollback: {} ({reason})", "Retour arrière : {} ({reason})", rollback_sentence(r)),
        });
        let bundle = status.provenance == Provenance::Bundle;
        // Build de développement dont les sources sont là : mise à jour par git.
        let sources = status.sources.clone();
        let pulling = m.pulling || (sources.is_some() && status.phase == Phase::Installing);
        let action: Option<AnyElement> = match &status.phase {
            Phase::Ready if sources.is_some() => {
                let dirty = sources.as_ref().is_some_and(|s| s.dirty);
                Some(
                    Button::new("app-update-pull")
                        .locked(lock.clone())
                        .tone(Tone::Warn)
                        .disabled(dirty || pulling)
                        .name(if pulling { tr("Pulling Inser source code (git pull)…", "git pull des sources d'Inser…") } else { tr(
                            "Update Inser source code (git pull)",
                            "Mettre à jour les sources d'Inser (git pull)",
                        ) })
                        .child(spin_icon("app-update-pull-icon", if pulling { Lucide::LoaderCircle } else { Lucide::GitPullRequestArrow }, 12.0, pulling))
                        .child(if pulling { "git pull…" } else { tr("Update (git pull)", "Mettre à jour (git pull)") })
                        .on_click(|_, _, cx| AppUpdateModel::pull(cx))
                        .into_any_element(),
                )
            }
            Phase::Installing if sources.is_some() => Some(
                Button::new("app-update-pull")
                    .disabled(true)
                    .name(tr("Pulling Inser source code (git pull)…", "git pull des sources d'Inser…"))
                    .child(spin_icon("app-update-pull-icon", Lucide::LoaderCircle, 12.0, true))
                    .child("git pull…")
                    .into_any_element(),
            ),
            _ if !bundle && sources.is_none() => None,
            Phase::Ready => Some(
                Button::new("app-update-apply")
                    .locked(lock.clone())
                    .tone(Tone::Warn)
                    .name(tr("Restart Inser to update", "Redémarrer Inser pour mettre à jour"))
                    .child(spin_icon("app-update-apply-icon", Lucide::RotateCw, 12.0, false))
                    .child(tr("Restart to update", "Redémarrer pour mettre à jour"))
                    .on_click(|_, _, cx| AppUpdateModel::start(cx))
                    .into_any_element(),
            ),
            Phase::Downloading { received, total } => {
                let label = tr_format!("Downloading… {}%", "Téléchargement… {} %", percent(*received, *total));
                Some(
                    Button::new("app-update-preparing")
                        .disabled(true)
                        .name(label.clone())
                        .child(spin_icon("app-update-preparing-icon", Lucide::LoaderCircle, 12.0, true))
                        .child(label)
                        .into_any_element(),
                )
            }
            Phase::Verifying | Phase::Installing => {
                let label = if status.phase == Phase::Verifying { tr("Verifying…", "Vérification…") } else { tr("Restarting…", "Redémarrage…") };
                Some(
                    Button::new("app-update-preparing")
                        .disabled(true)
                        .name(label)
                        .child(spin_icon("app-update-preparing-icon", Lucide::LoaderCircle, 12.0, true))
                        .child(label)
                        .into_any_element(),
                )
            }
            _ => {
                let busy = checking || status.phase == Phase::Checking;
                Some(
                    Button::new("app-update-check")
                        .locked(lock.clone())
                        .disabled(busy)
                        .name(if busy { tr("Checking for Inser updates…", "Recherche d'une mise à jour d'Inser…") } else { tr("Check for Inser updates", "Rechercher une mise à jour d'Inser") })
                        .child(spin_icon("app-update-check-icon", Lucide::RefreshCw, 12.0, busy))
                        .child(if busy { tr("Checking…", "Recherche…") } else { tr("Check for updates", "Rechercher une mise à jour") })
                        .on_click(|_, _, cx| AppUpdateModel::check(cx))
                        .into_any_element(),
                )
            }
        };
        row()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .id("app-build")
                            .role(Role::Label)
                            .aria_label(format!("Inser {BUILD}"))
                            .text_role(roles::MONO, cx)
                            .text_color(t.fg)
                            .child(format!("Inser {BUILD}")),
                    )
                    .child(small(
                        match (&sources, sources.as_ref().and_then(|s| s.branch.as_deref())) {
                            (Some(s), Some(branch)) => format!("{} · {} ({branch})", provenance_text(status.provenance), s.root),
                            (Some(s), None) => format!("{} · {}", provenance_text(status.provenance), s.root),
                            (None, _) => provenance_text(status.provenance).to_owned(),
                        },
                        t.fg_muted,
                    ))
                    .child(div().id("app-update-state").role(Role::Status).aria_label(line.clone()).child(small(line, color)))
                    .when_some(rollback, |d, r| {
                        // Dit jusqu'à « Masquer » ou jusqu'à une version plus récente installée.
                        d.child(
                            div()
                                .flex()
                                .items_start()
                                .gap(px(8.0))
                                .child(div().id("app-update-rollback").role(Role::Label).aria_label(r.clone()).min_w_0().flex_1().child(small(r, t.diag_warning)))
                                .child(
                                    Button::new("app-update-rollback-hide")
                                        .tone(Tone::Ghost)
                                        .name(tr("Hide rollback", "Masquer le retour arrière"))
                                        .child(tr("Dismiss", "Masquer"))
                                        .on_click(|_, _, cx| AppUpdateModel::dismiss_rollback(cx)),
                                ),
                        )
                    }),
            )
            .child(div().flex_none().flex().items_center().children(action))
            .into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        if !Self::real(cx) {
            return vec![pending(tr(
                "Simulated harness outside the app. No package installed.",
                "Harness simulé (hors de l'application) : aucun paquet installé.",
            ), cx)];
        }
        // Le harness de développement choisi impose aussi son paquet.
        let fixed = core_of(cx).map_or_else(fixed_package_reason, |core| core.harness.fixed_package_reason());
        if self.no_package() {
            return vec![match fixed {
                Some(reason) => pending(reason, cx),
                None => self.third_party_row(cx),
            }];
        }
        if let Some(err) = &self.error {
            // Sans harness qui démarre (aucun paquet pour cette machine, par exemple), installer
            // un paquet tiers est la sortie : la ligne reste à portée.
            let mut rows = vec![failed("harness-retry", tr("Harness stopped", "Harness arrêté"), err, cx.listener(|this, _, _, cx| this.read(cx)), cx)];
            // Bash choisi et plus rien ne démarre : le retour au Kernel reste à portée.
            if self.kind == HarnessKind::Bash {
                rows.push(self.kind_row(cx));
            }
            if let Some(reason) = fixed {
                rows.push(pending(reason, cx));
            } else {
                rows.push(self.third_party_row(cx));
            }
            return rows;
        }
        let Some(view) = &self.view else { return vec![pending(tr("Loading harness details…", "Lecture du harness…"), cx)] };
        let checking = self.check == Check::Checking;
        let lock = AgentsStore::global(cx).read(cx).updates_lock();
        let small = |s: String, c| div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(c).child(s);
        let status = self.update.read(cx).status.clone();
        let out_of_catalog = matches!(view.source.as_str(), "local" | "bundled") || status.as_ref().is_some_and(|s| s.out_of_catalog);
        // Une préparation en cours (téléchargement, vérification) : son avancement à la place.
        let preparing = status.as_ref().and_then(|s| match s.phase {
            Phase::Downloading { received, total } => Some(tr_format!("Downloading… {}%", "Téléchargement… {} %", percent(received, total))),
            Phase::Verifying => Some(tr("Verifying…", "Vérification…").to_owned()),
            _ => None,
        });
        // L'échec de la dernière préparation de fond (hors ligne…), quand aucune recherche n'est dite.
        let background_failure = match (&self.check, status.as_ref().map(|s| &s.phase)) {
            (Check::Idle, Some(Phase::Failed { reason })) => Some(tr_format!(
                "Last update preparation failed: {reason}",
                "Dernière préparation impossible : {reason}")),
            _ => None,
        };

        let action: Option<AnyElement> = if view.pending.is_some() {
            Some(
                Button::new("harness-update")
                    .locked(lock.clone())
                    .tone(Tone::Warn)
                    .disabled(self.busy)
                    .name(tr("Restart harness to update", "Redémarrer le harness pour mettre à jour"))
                    .child(spin_icon("harness-update-spin", Lucide::RotateCw, 12.0, false))
                    .child(tr("Restart to update", "Redémarrer pour mettre à jour"))
                    .on_click(cx.listener(|this, _, _, cx| this.restart(cx)))
                    .into_any_element(),
            )
        } else if let Some(preparing) = preparing {
            Some(
                Button::new("harness-preparing")
                    .disabled(true)
                    .name(preparing.clone())
                    .child(spin_icon("harness-preparing-spin", Lucide::LoaderCircle, 12.0, true))
                    .child(preparing)
                    .into_any_element(),
            )
        } else if !out_of_catalog {
            let up_to_date = self.check == Check::Done(HarnessUpdate::UpToDate)
                && status.as_ref().is_some_and(|s| s.phase == Phase::Idle && s.unconfirmed.is_none());
            Some(
                div()
                    .flex()
                    .items_center()
                    .when(up_to_date, |d| d.child(div().mr(px(10.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr("Up to date", "À jour"))))
                    .child(
                        Button::new("harness-check")
                            .locked(lock.clone())
                            .disabled(checking)
                            .name(if checking { tr("Checking for harness updates…", "Recherche d'une mise à jour du harness…") } else { tr("Check for harness updates", "Rechercher une mise à jour du harness") })
                            .child(spin_icon("harness-check-spin", Lucide::RefreshCw, 12.0, checking))
                            .child(if checking { tr("Checking…", "Recherche…") } else { tr("Check for updates", "Rechercher une mise à jour") })
                            .on_click(cx.listener(|this, _, _, cx| this.check_update(cx))),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let package_label = match view.package_rpc.filter(|n| *n > 0) {
            Some(rpc) => format!("{} {} · RPC {rpc}", package_name(view), view.build),
            None => format!("{} {}", package_name(view), view.build),
        };
        let mut rows = vec![
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .flex()
                                .min_w_0()
                                .flex_wrap()
                                .items_center()
                                .gap_x(px(8.0))
                                .gap_y(px(4.0))
                                .child(
                                    div()
                                        .id("harness-build")
                                        .role(Role::Label)
                                        .aria_label(package_label.clone())
                                        .text_role(roles::MONO, cx)
                                        .text_color(t.fg)
                                        .child(package_label),
                                ),
                        )
                        .child(small(source_text(&view.source), t.fg_muted))
                        .when_some(view.recovery.as_ref().map(recovery_line), |d, (line, warning)| {
                            d.child(div().id("harness-recovery").role(Role::Status).aria_label(line.clone())
                                .child(small(line, if warning { t.diag_warning } else { t.fg_muted })))
                        })
                        .when_some(view.warning.clone(), |d, w| d.child(small(w, t.diag_warning)))
                        .when_some(check_note(&self.check), |d, (n, failed)| d.child(small(n, if failed { t.diag_error } else { t.fg_muted })))
                        .when_some(background_failure, |d, n| d.child(small(n, t.diag_warning))),
                )
                .child(div().flex_none().flex().items_center().children(action))
                .into_any_element(),
        ];
        rows.push(self.kind_row(cx));
        if view.running && Self::real(cx) {
            let store = AgentsStore::global(cx);
            let host = store.read(cx);
            let masked = matches!(host.link, HarnessLink::Ready)
                .then_some(host.session_protocols.host_identity_masked).flatten();
            rows.push(identity_row("harness-host-identity", masked, cx));
        }
        if let Some(build) = &view.pending {
            rows.push(
                row()
                    .py(px(10.0))
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.fg_soft)
                    .child(div().id("harness-pending").role(Role::Label).aria_label(pending_sentence(build)).min_w_0().flex_1().child(pending_sentence(build)))
                    .into_any_element(),
            );
        }
        if fixed.is_none() && !matches!(view.source.as_str(), "bundled" | "local") {
            rows.push(self.third_party_row(cx));
        }
        rows
    }
}

fn identity_line(masked: Option<bool>) -> &'static str {
    match masked {
        Some(true) => tr(
            "Known host identifiers are masked in tool results. Check messages and attachments before sending.",
            "Les identifiants connus de l’hôte sont masqués dans les sorties d’outils. Vérifie tes messages et pièces jointes avant l’envoi.",
        ),
        Some(false) => tr(
            "Host identity masking is off. Tool results may include a name, email or home path.",
            "Masquage désactivé. Les sorties d’outils peuvent contenir un nom, un courriel ou un chemin personnel.",
        ),
        None => tr(
            "Identity masking in tool results has not been confirmed by the host.",
            "L’hôte n’a pas confirmé le masquage des identifiants dans les sorties d’outils.",
        ),
    }
}

fn identity_row(id: &'static str, masked: Option<bool>, cx: &App) -> AnyElement {
    let line = identity_line(masked);
    let t = cx.tokens();
    let color = if masked == Some(true) { t.fg_soft } else { t.diag_warning };
    row().child(div().flex_1().min_w_0().id(id).role(Role::Status)
        .aria_label(line).text_role(typography::DESCRIPTION, cx).text_color(color)
        .child(line)).into_any_element()
}

/// La version du harness prête : une seule phrase, la build dedans (jamais une ligne à part qui
/// laisserait la suite commencer par une espace).
pub fn pending_sentence(build: &str) -> String {
    tr_format!(
        "{} {build} is ready and will be installed when the harness restarts. Restarting stops active turns. Sessions stay in the log.",
        "{} {build} est prêt et attend le prochain démarrage du harness. Redémarrer arrête les tours en cours. Le journal garde les sessions.",
        inser_agents::harness::update::package_label(build))
}

impl HarnessPage {
    /// Les projets dont chaque nouveau commit de PR est relu par un agent, et ce qui retient chacun.
    fn review_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let profile = AgentsStore::global(cx).read(cx).draft_profile();
        let reviews = AgentReviews::global(cx);
        let rules = reviews.update(cx, |r, _| r.rules(&profile));
        if rules.is_empty() {
            let text = tr(
                "Off. Turn it on for a project from “Have it reviewed…”, under a pull request.",
                "Désactivée. Active-la pour un projet depuis « Faire relire… », sous une pull request.",
            );
            return vec![row().child(div().id("agents-reviews-none").role(Role::Label).aria_label(text).text_color(t.fg_muted).child(text)).into_any_element()];
        }
        rules.into_iter().enumerate().map(|(i, (rule, holds))| {
            let name = inser_agents::derive::repo_name(&rule.folder);
            let state = if holds.is_empty() {
                tr("No open pull request in this project's sessions.", "Aucune pull request ouverte dans les sessions de ce projet.").to_string()
            } else {
                holds.iter().map(|(pr, hold)| tr_format!("{pr}: {}", "{pr} : {}", hold.label())).collect::<Vec<_>>().join(" · ")
            };
            let (view, profile, folder, paused) = (reviews.clone(), profile.clone(), rule.folder.clone(), rule.paused());
            let resume = (view.clone(), profile.clone(), folder.clone());
            row()
                .child(
                    div().id(("agents-review-rule", i)).role(Role::Label).aria_label(format!("{name}. {state}")).flex_1().min_w_0()
                        .child(div().text_color(t.fg).child(name.clone()))
                        .child(div().text_role(typography::META, cx).text_color(t.fg_muted).child(state)),
                )
                .when(paused, |d| d.child(Button::new(("agents-review-resume", i)).label(tr("Resume", "Reprendre")).on_click(move |_, _, cx| {
                    let (view, profile, folder) = resume.clone();
                    view.update(cx, |r, cx| { let _ = r.set_rule(&profile, &folder, None, true, cx); });
                })))
                .child(toggle_named(("agents-review-toggle", i), tr_format!("Automatic review of {name}", "Relecture automatique de {name}"), true, false, None, move |on, _, cx| {
                    view.update(cx, |r, cx| { let _ = r.set_rule(&profile, &folder, None, on, cx); });
                }, cx))
                .into_any_element()
        }).collect()
    }
}

impl Render for HarnessPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let aside = Self::real(cx).then(|| {
            icon_button(
                "harness-reread",
                spin_icon("harness-reread-icon", Lucide::RefreshCw, 13.0, false),
                tr("Refresh harness details", "Relire le harness"),
                24.0,
                false,
                cx.listener(|this, _, _, cx| this.read(cx)),
                cx,
            )
        });
        let preview = inser_core::LOCAL_PREVIEW;
        let head = page_head(
            "Application",
            if preview {
                fixed_package_reason().unwrap_or_else(inser_core::app_update::local_update_line)
            } else { tr(
                "Inser uses a signed update catalog. On Apple silicon, new installations use the Orcharness version verified by Inser. Updates take effect when you restart the app or the harness.",
                "Inser utilise un catalogue signé. Sur Mac Apple Silicon, les nouvelles installations utilisent la version d’Orcharness vérifiée par Inser. Les mises à jour prennent effet au redémarrage de l’app ou du harness.",
            ) },
            aside,
            cx,
        );
        let mut app_rows = vec![self.app_row(cx)];
        if !preview {
            app_rows.push(self.channel_row(cx));
        }
        // Hors du groupe du paquet, vide quand le harness ne démarre pas : c'est là qu'on en sort.
        app_rows.extend(self.source_row(cx));
        let app_tag = app_source_tag(self.app_update.read(cx).status.provenance);
        let body = self.body(cx);
        // Le harness simulé n'a ni profil ni service : la section n'apparaît qu'avec le vrai.
        let service_rows = Self::real(cx).then(|| self.service_rows(cx));
        let ssh = Self::real(cx).then(|| self.ssh.clone());
        // L’association des appareils est indépendante du fil SSH.
        let attachment_rows = self.attachment_rows(window,cx);
        // Téléphones et tablettes : toujours présent, pour dire ce qui est servi ou non (MOB-02).
        let pairing_rows = self.pairing_rows(cx);
        let review_rows = self.review_rows(cx);
        // La provenance du paquet lu, seulement : ni pendant la lecture, ni sans paquet.
        let tag = self.view.as_ref().filter(|_| self.error.is_none()).and_then(|v| source_tag(&v.source));
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let nearby = Some(self.nearby.clone());
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let nearby: Option<gpui_kit::AnyView> = None;
        div()
            .text_role(typography::BODY, cx)
            .child(head)
            .child(section(
                "agents-application-inser",
                "Inser",
                app_tag.map(|tag| div().id("app-source-tag").role(Role::Label).aria_label(tag).child(tag).into_any_element()),
                true,
                group(app_rows, cx),
                cx,
            ))
            .child(section(
                "agents-application-package",
                tr("Installed package", "Paquet installé"),
                tag.map(|tag| div().id("harness-source-tag").role(Role::Label).aria_label(tag).child(tag).into_any_element()),
                false,
                group(body, cx),
                cx,
            ))
            .when_some(service_rows, |d, rows| {
                d.child(section(
                    "agents-application-service",
                    tr("Continue after quitting", "Continuer après la fermeture"),
                    None,
                    false,
                    group(rows, cx),
                    cx,
                ))
            })
            .when_some(ssh, |d, ssh| d.child(ssh))
            .children(nearby)
            .child(self.forges.clone())
            .child(section(
                "agents-application-reviews",
                tr("Automatic review of pull requests", "Relecture automatique des pull requests"),
                None,
                false,
                group(review_rows, cx),
                cx,
            ))
            .child(section(
                "agents-application-remote",
                tr("Other computers and devices", "Autres postes et appareils"),
                None,
                false,
                group(attachment_rows, cx),
                cx,
            ))
            .child(section(
                "agents-application-devices",
                tr("Paired phones and tablets", "Téléphones et tablettes associés"),
                None,
                false,
                group(pairing_rows, cx),
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// La version prête tient dans une phrase, sans espace en tête ni ligne à part.
    #[test]
    fn version_prete_en_une_phrase() {
        let s = pending_sentence("0.2.15+cbf7c0d");
        assert!(s.starts_with("Harness 0.2.15+cbf7c0d is ready and will be installed when the harness restarts."), "{s}");
        assert!(!s.contains('\n') && !s.starts_with(' '));
    }

    #[test]
    fn provenance() {
        assert_eq!(source_text("installé"), "Installed from the signed catalog");
        assert_eq!(source_text("bundled"), "Included in this local build of Inser");
        assert_eq!(source_tag("bundled"), Some("bundled with Inser"));
        assert_eq!(source_text("local"), "Local development package");
        assert_eq!(source_text("tiers"), "Installed manually from an archive or folder");
        assert_eq!(source_text("autre"), "autre");
    }

    #[test]
    fn etiquette_de_provenance() {
        // Un paquet du catalogue n'est jamais dit « installé à la main ».
        assert_eq!(source_tag("catalogue"), Some("signed catalog"));
        assert_eq!(source_tag("installé"), Some("signed catalog"));
        assert_eq!(source_tag("tiers"), Some("installed manually"));
        assert_eq!(source_tag("local"), Some("local package"));
        assert_eq!(source_tag("autre"), None);
    }

    #[test]
    fn etiquette_de_provenance_d_inser() {
        assert_eq!(app_source_tag(Provenance::Bundle), Some("macOS app"));
        assert_eq!(app_source_tag(Provenance::LocalBundle), Some("local build"));
        assert_eq!(app_source_tag(Provenance::Development), Some("development build"));
        assert_eq!(app_source_tag(Provenance::Unsupported), None);
    }

    fn view(running: bool, kind: HarnessKind, daemon: Option<&str>, bash: bool) -> HarnessPackage {
        HarnessPackage {
            name: Some("Orcharness".into()),
            build: "0.5.5+abcdef0".into(),
            source: "tiers".into(),
            package_rpc: Some(4),
            recovery: None,
            warning: None,
            running,
            pending: None,
            kind,
            daemon: daemon.map(Into::into),
            notice: None,
            bash,
        }
    }

    #[test]
    fn un_point_de_reprise_est_distinct_d_un_second_paquet() {
        assert!(recovery_line(&Recovery::Invalid).1);
        assert!(recovery_line(&Recovery::Manual).0.contains("off"));
        assert!(recovery_line(&Recovery::Current).0.contains("next update"));
        assert!(recovery_line(&Recovery::Ready { build: "0.0.1+abc".into() }).0.contains("0.0.1+abc"));
    }

    #[gpui_kit::test]
    fn disconnect_clears_the_previous_active_host_and_pending_switch(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, _| s.link = HarnessLink::Ready);
        let (page, cx) = cx.add_window_view(HarnessPage::new);
        page.update(cx, |p, _| {
            p.view = Some(view(true, HarnessKind::Bash, Some("orcharness-bash 0.5.2"), true));
            p.confirm_kind = Some(HarnessKind::Kernel);
        });
        store.update(cx, |s, cx| {
            s.link = HarnessLink::Lost { reason: "disconnected".into(), attempts: None };
            cx.notify();
        });
        cx.run_until_parked();
        page.read_with(cx, |p, _| {
            assert_eq!(p.error.as_deref(), Some("disconnected"));
            assert!(p.view.is_none());
            assert!(p.confirm_kind.is_none());
        });
    }

    #[test]
    fn protection_hote_inconnue_reste_distincte_d_un_refus() {
        use inser_core::i18n::{Language, with_language};
        for language in [Language::French, Language::English] {
            with_language(language, || {
                assert_ne!(identity_line(None), identity_line(Some(false)));
                assert_ne!(identity_line(None), identity_line(Some(true)));
                assert_ne!(identity_line(Some(false)), identity_line(Some(true)));
            });
        }
    }

    #[test]
    fn le_harness_en_service_se_dit_avec_sa_version() {
        assert_eq!(host_version(HarnessKind::Bash, Some("orcharness-bash 0.5.2"), Some(4)), "Bash 0.5.2 · RPC 4");
        assert_eq!(host_version(HarnessKind::Kernel, Some("0.6.8+9a6a084"), Some(4)), "Kernel 0.6.8+9a6a084 · RPC 4");
        assert_eq!(host_version(HarnessKind::Kernel, Some("termorcharness 0.1.9"), Some(3)), "Kernel · termorcharness 0.1.9 · RPC 3");
        assert_eq!(host_version(HarnessKind::Kernel, None, None), "Kernel");
        assert_eq!(kind_running_line(&view(true, HarnessKind::Bash, Some("orcharness-bash 0.2.0"), true)), "Active host · Bash 0.2.0");
        assert_eq!(kind_running_line(&view(true, HarnessKind::Kernel, None, false)), "Active host · Kernel");
        assert_eq!(kind_running_line(&view(true, HarnessKind::Kernel, Some("0.5.5"), true)), "Active host · Kernel 0.5.5");
        assert_eq!(kind_running_line(&view(false, HarnessKind::Bash, Some("orcharness-bash 0.2.0"), true)), "The session host is stopped.");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(kind_running_line(&view(true, HarnessKind::Kernel, Some("orcharness-kernel 0.5.5"), true)), "Hôte actif · Kernel 0.5.5");
        });
        assert!(bash_missing_reason().contains(BASH_PROGRAM));
        // Un ancien inser-core sans ces champs : Kernel, sans Bash.
        let old: HarnessPackage = serde_json::from_value(serde_json::json!({"build": "0.5.5+abcdef0", "source": "tiers", "running": true})).unwrap();
        assert_eq!((old.kind, old.bash, old.daemon, old.notice), (HarnessKind::Kernel, false, None, None));
    }

    #[test]
    fn changer_de_harness_pendant_des_tours_demande_une_confirmation_explicite() {
        use HarnessKind::{Bash, Kernel};
        // Sans tour en cours, le harness redémarre tout de suite ; avec, la fenêtre demande.
        assert_eq!(kind_step(Bash, Kernel, Some((Kernel, false)), 0), KindStep::Switch);
        assert_eq!(kind_step(Bash, Kernel, Some((Kernel, false)), 2), KindStep::Confirm);
        assert_eq!(kind_step(Kernel, Bash, Some((Bash, false)), 1), KindStep::Confirm);
        // Le choix déjà en service : rien, même pendant un tour.
        assert_eq!(kind_step(Kernel, Kernel, Some((Kernel, false)), 3), KindStep::Nothing);
        assert_eq!(kind_step(Bash, Bash, Some((Bash, false)), 0), KindStep::Nothing);
        // Bash gardé mais le Kernel tourne à sa place : le choisir de nouveau réessaie.
        assert_eq!(kind_step(Bash, Bash, Some((Kernel, true)), 0), KindStep::Switch);
        assert_eq!(kind_step(Bash, Bash, Some((Kernel, true)), 1), KindStep::Confirm);
        // Harness arrêté : le choix gardé suffit.
        assert_eq!(kind_step(Bash, Bash, None, 0), KindStep::Nothing);
        assert_eq!(switch_label(0, HarnessKind::Bash), "Switch to Bash");
        assert_eq!(switch_label(1, HarnessKind::Bash), "Stop the agent and switch to Bash");
        assert_eq!(switch_label(3, HarnessKind::Kernel), "Stop 3 agents and switch to Kernel");
    }

    #[test]
    fn note_de_recherche() {
        assert_eq!(check_note(&Check::Idle), None);
        assert_eq!(check_note(&Check::Done(HarnessUpdate::UpToDate)), None);
        let note = check_note(&Check::Done(HarnessUpdate::Unconfirmed { reason: "HTTP 429".into() })).unwrap();
        assert!(note.0.contains("propagate") && note.0.contains("429"));
        assert!(!note.1);
        assert_eq!(check_note(&Check::Failed("hors ligne".into())), Some(("Could not check for updates: hors ligne".into(), true)));
        assert!(check_note(&Check::Done(HarnessUpdate::Local)).is_some_and(|(n, f)| !f && n.starts_with("Local package")));
    }
}
