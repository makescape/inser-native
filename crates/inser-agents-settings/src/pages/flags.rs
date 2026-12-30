//! Page « Développement » (`settings/FlagsPage.tsx`, lot 5, AC-5.3 ; page `flags` du store,
//! l'ancienne « Drapeaux ») : l'état du harness et ses noyaux Python actifs ([`DevStatus`]), puis
//! les drapeaux (`harness_flags`, `harness_flag_set`) : les modules en essai de termorcharness, dans
//! l'ordre de flags.rs. Le harness les lit à son ouverture : un changement s'écrit dans
//! `flags.json` et vaut au prochain démarrage (`next`). Seuls quelques-uns se règlent depuis la
//! fenêtre ; les autres se choisissent sur la machine et s'affichent en lecture seule, sauf
//! `runtime.goal` et `plan.auto-advance` (lot A) : inser les écrit lui-même
//! (`harness_flags_file_set`) après confirmation. Seul un hôte lié peut redémarrer ici.

use inser_ui::control::{Control, ControlStyle as _};
use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::harness::{FlagFileWritten, FlagSource, FlagView, harness_client};
use inser_agents::settings::flags::{
    FILTER_THRESHOLD, can_reset, can_reset_file, file_flag_copy, file_lock_reason, filter_flags, harness_name, is_modified, is_pending, lock_reason,
    machine_sources, source_label, stage_label, summary_text, written_by_inser,
};
use inser_agents::store::{AgentsStore, HarnessLink};
use inser_agents_ui::widgets::settings_ui::{
    Button, Tone, action_error, failed, group, keyed_focus, on_escape, page_head, pending, row, row_icon_button, section, selectable, tag,
    toggle, toggle_locked,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::appearance::{FONT_MONO, FONT_SANS};
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _, leading};
use inser_agents_ui::theme::alpha;

use super::dev_status::DevStatus;
use super::providers::{autofocus, refresh_button};
use crate::roles;

fn help() -> &'static str {
    tr(
        "Check the harness status and turn experimental harness features on or off on this machine.",
        "L'état du harness, puis les drapeaux : les modules en essai du harness, à allumer ou éteindre sur cette machine.",
    )
}

/// « allumé » / « éteint ».
pub fn state(on: bool) -> &'static str {
    if on { tr("on", "allumé") } else { tr("off", "éteint") }
}

/// La phrase des changements en attente (`None` : aucun).
pub fn pending_text(n: usize, rpc: Option<u32>) -> Option<String> {
    (n > 0).then(|| {
        let s = if n > 1 { "s" } else { "" };
        let harness = harness_name(rpc);
        let de = if harness.starts_with('o') { "d'" } else { "de " };
        tr_format!(
            "{n} pending change{s}. Changes take effect the next time {harness} starts.",
            "{n} changement{s} en attente : appliqué{s} au prochain démarrage {de}{harness}.")
    })
}

/// Le compte à côté du filtre : « 3 sur 12 » pendant une recherche, sinon « 12 drapeaux ».
pub fn filter_count(shown: usize, total: usize, query: &str) -> String {
    if !query.trim().is_empty() {
        tr_format!("{shown} of {total}", "{shown} sur {total}")
    } else if total == 1 {
        tr("1 flag", "1 drapeau").to_string()
    } else {
        tr_format!("{total} flags", "{total} drapeaux")
    }
}

/// Les trois groupes de la page : réglables, écrits par inser, choisis sur la machine.
pub fn split_flags<'a>(shown: &[&'a FlagView]) -> (Vec<&'a FlagView>, Vec<&'a FlagView>, Vec<&'a FlagView>) {
    let settable = shown.iter().copied().filter(|f| f.settable).collect();
    let by_inser = shown.iter().copied().filter(|f| written_by_inser(f)).collect();
    let locked = shown.iter().copied().filter(|f| !f.settable && !written_by_inser(f)).collect();
    (settable, by_inser, locked)
}

/// Même chemin que celui vérifié par le Kernel à la confirmation. Sur Unix, un antislash
/// peut faire partie du nom d'un dossier.
pub fn flags_file(data_dir: &str) -> String {
    let dir = std::path::Path::new(data_dir);
    if dir.is_absolute() {
        return dir.join("flags.json").display().to_string();
    }
    // Le simulateur peut annoncer un chemin Windows même sur un autre système.
    let sep = if data_dir.contains('\\') || !data_dir.contains('/') { '\\' } else { '/' };
    format!("{}{sep}flags.json", data_dir.trim_end_matches(['\\', '/']))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Restart {
    Bound,
    Service,
    Unavailable,
}

impl Restart {
    /// La connexion effective compte ici. Rouvrir une fenêtre attachée laisse le même Kernel actif.
    pub(super) fn for_link(store: &AgentsStore, can_restart: bool) -> Self {
        if store.service_link.is_some() || store.read_only_service().is_some() || store.link.service_stopped() {
            Self::Service
        } else if can_restart && store.connected && store.link == HarnessLink::Ready {
            Self::Bound
        } else {
            Self::Unavailable
        }
    }

    pub(super) fn guidance(self) -> &'static str {
        match self {
            Self::Service => tr(
                "In Settings › Application › Continue after quitting, review active turns and choose Stop… if the service is running. Choose Start to apply the change.",
                "Dans Réglages › Application › Continuer après la fermeture, vérifie les tours en cours et choisis Arrêter… si le service tourne. Choisis Démarrer pour appliquer le changement.",
            ),
            Self::Bound => tr(
                "Applies the next time the harness starts. Restarting stops active sessions. Send a message to reopen them.",
                "Le changement s’applique au prochain démarrage du harness. Redémarrer arrête les sessions en cours. Envoie un message pour les rouvrir.",
            ),
            Self::Unavailable => tr(
                "The harness cannot restart here. Check its status in Settings › Application. Changes take effect at startup.",
                "Redémarrage indisponible ici. Vérifie l’état du harness dans Réglages › Application. Les changements s’appliquent au démarrage.",
            ),
        }
    }
}

/// Info-bulle de l'étiquette « modifié ».
fn modified_title(f: &FlagView, rpc: Option<u32>) -> String {
    if f.source == FlagSource::Default {
        tr("Changed in flags.json since the harness started", "Changé dans flags.json depuis l'ouverture du harness").into()
    } else {
        tr_format!("Value set by {}", "Valeur fixée par {}", source_label(f.source, rpc))
    }
}

/// L'état d'une ligne écrite par inser : confirmation ouverte, résultat de l'écriture.
#[derive(Default)]
struct FileFlagState {
    /// Confirmation et client ayant lu le chemin (`on: None` = remettre au défaut).
    ask: Option<(Option<bool>, Rc<inser_agents::harness::HarnessClient>)>,
    /// Résultat et connexion ayant confirmé l'écriture. Une autre connexion ne doit pas redémarrer.
    written: Option<(FlagFileWritten, u64)>,
    /// Le chemin de `flags.json`, lu dans `harness_status` à l'ouverture de la confirmation.
    file: Option<String>,
    lookup_error: Option<String>,
    restarting: bool,
    /// Le cadre ouvert sous la ligne reste à amener en vue, jusqu'à sa hauteur finale.
    reveal: bool,
}

impl FileFlagState {
    fn written_at(&self, epoch: u64) -> Option<&FlagFileWritten> {
        self.written.as_ref().and_then(|(result, e)| (*e == epoch).then_some(result))
    }
}

pub struct FlagsPage {
    store: Entity<AgentsStore>,
    dev: Entity<DevStatus>,
    filter: Entity<InputState>,
    query: String,
    files: HashMap<String, FileFlagState>,
    /// Le drapeau demandé ailleurs (« Ouvrir Développement ») : à amener en vue, puis repéré
    /// jusqu'à ce qu'on y touche.
    reveal: Option<String>,
    marked: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl FlagsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| s.load_flags(false, cx)).detach();
        let dev = cx.new(|cx| DevStatus::new(window, cx));
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Filter by name or description", "Filtrer par nom ou description")));
        let subscriptions = vec![
            cx.observe_in(&store, window, |this: &mut Self, _, window, cx| {
                this.take_asked(window, cx);
                cx.notify();
            }),
            // Son état arrive après la page et la décale : la ligne demandée se replace.
            cx.observe(&dev, |this: &mut Self, _, cx| {
                if this.reveal.is_some() {
                    cx.notify();
                }
            }),
            cx.subscribe(&filter, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.query = input.read(cx).value().to_string();
                    cx.notify();
                }
            }),
        ];
        let mut this = Self { store, dev, filter, query: String::new(), files: HashMap::new(), reveal: None, marked: None, _subscriptions: subscriptions };
        this.take_asked(window, cx);
        this
    }

    /// Prend le drapeau à montrer, s'il y en a un ; un filtre pourrait le cacher.
    fn take_asked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.read(cx).settings_flag.is_none() {
            return;
        }
        let asked = self.store.update(cx, |s, _| s.settings_flag.take());
        self.reveal = asked.clone();
        self.marked = asked;
        self.query.clear();
        self.filter.update(cx, |f, cx| f.set_value("", window, cx));
    }

    /// La ligne d'un drapeau, repérée et amenée en vue si une autre page l'a demandée.
    fn flag_line(&self, name: &str, row: AnyElement, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let is = |asked: &Option<String>| asked.as_deref() == Some(name);
        div()
            .id(SharedString::from(format!("flag-row-{name}")))
            .role(gpui_kit::Role::Group)
            .aria_label(name.to_string())
            .relative()
            .when(is(&self.marked), |d| {
                d.aria_description(tr("The flag to turn on", "Le drapeau à allumer")).child(
                    div().absolute().inset(px(4.0)).rounded(px(8.0)).border_1().border_color(alpha(t.accent, 0.5)).bg(alpha(t.accent, 0.1)),
                )
            })
            .when(is(&self.reveal), |d| d.child(crate::reveal::here(px(96.0))))
            .child(row)
            .test_support()
            .into_any_element()
    }

    fn set_flag(&self, name: &str, on: Option<bool>, cx: &mut App) {
        let name = name.to_string();
        self.store.update(cx, |s, cx| s.set_flag(&name, on, cx)).detach();
    }

    /// Ouvre la confirmation d'un drapeau écrit par inser, et lit le chemin du fichier.
    fn ask_file(&mut self, name: &str, on: Option<bool>, cx: &mut Context<Self>) {
        let state = self.files.entry(name.to_string()).or_default();
        state.written = None;
        state.file = None;
        state.lookup_error = None;
        state.reveal = true;
        self.marked = None;
        let client = Rc::new(harness_client(cx));
        let status = client.settings_status();
        state.ask = Some((on, client.clone()));
        let name = name.to_string();
        cx.spawn(async move |this, cx| {
            let file = status.await.and_then(|s| {
                let ready = s.available && !s.is_bash();
                s.data_dir.filter(|d| {
                    let absolute = std::path::Path::new(d).is_absolute()
                        || (client.mock().is_some() && matches!(d.as_bytes(), [b'a'..=b'z' | b'A'..=b'Z', b':', b'/' | b'\\', ..]));
                    ready && absolute && !d.chars().any(char::is_control)
                }).map(|dir| flags_file(&dir)).ok_or_else(|| tr(
                    "The Kernel settings folder is unavailable. Check the host in Settings › Application and try again.",
                    "Dossier de réglages du Kernel indisponible. Vérifie l’hôte dans Réglages › Application et réessaie.",
                ).to_owned())
            });
            this.update(cx, |this, cx| {
                if let Some(st) = this.files.get_mut(&name)
                    && st.ask.as_ref().is_some_and(|(_, current)| Rc::ptr_eq(current, &client))
                {
                    match file {
                        Ok(path) => st.file = Some(path),
                        Err(error) => st.lookup_error = Some(error),
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn confirm_file(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(state) = self.files.get(&name) else { return };
        let (Some((on, client)), Some(file)) = (state.ask.clone(), state.file.as_deref()) else { return };
        let epoch = self.store.read(cx).epoch;
        let task = self.store.update(cx, |s, cx| s.confirm_flag_file_at(&client, &name, on, Some(file), cx));
        cx.spawn(async move |this, cx| {
            let written = task.await;
            this.update(cx, |this, cx| {
                if let Some(w) = written
                    && let Some(st) = this.files.get_mut(&name)
                    && st.ask.as_ref().is_some_and(|(_, current)| Rc::ptr_eq(current, &client))
                {
                    st.ask = None;
                    st.written = Some((w, epoch));
                    st.reveal = true;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn restart_kind(&self, cx: &App) -> Restart {
        Restart::for_link(self.store.read(cx), AgentsStore::is_real_harness(cx) && cx.try_global::<inser_ui::core::CoreHandle>().is_some())
    }

    /// La connexion ou l'état des écritures peut avoir changé depuis le rendu du bouton.
    fn restart(&mut self, name: String, cx: &mut Context<Self>) {
        if self.restart_kind(cx) != Restart::Bound {
            return;
        }
        let store = self.store.read(cx);
        let Some(st) = self.files.get_mut(&name) else { return };
        if st.restarting || store.flags.saving.is_some() || st.written_at(store.epoch).is_none() {
            return;
        }
        st.restarting = true;
        let task = self.store.update(cx, |s, cx| s.restart_harness(cx));
        cx.spawn(async move |this, cx| {
            task.await;
            this.update(cx, |this, cx| {
                if let Some(st) = this.files.get_mut(&name) {
                    st.restarting = false;
                    st.written = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Nom, stade, « modifié » et d'où, description du harness, et ce que vaudra le prochain démarrage.
    fn info(f: &FlagView, rpc: Option<u32>, cx: &App) -> AnyElement {
        let t = cx.tokens();
        let title: SharedString = modified_title(f, rpc).into();
        let modified = if f.source != FlagSource::Default { tr_format!("modified · {}", "modifié · {}", source_label(f.source, rpc)) } else { tr("modified", "modifié").into() };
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
                    .child(div().text_role(roles::MONO, cx).text_color(t.fg).child(f.name.clone()))
                    .child(tag(stage_label(f.stage), cx))
                    .when(is_modified(f), |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("flag-modified-{}", f.name)))
                                .tooltip(move |w, cx| tooltip(title.clone(), w, cx))
                                .child(tag(modified, cx)),
                        )
                    }),
            )
            .child(div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(summary_text(&f.summary)))
            .when(is_pending(f), |d| {
                let pending = tr_format!("Next launch: {} (currently {}).", "Au prochain démarrage : {} (actuellement {}).", state(f.next), state(f.on));
                d.child(
                    div()
                        .id(SharedString::from(format!("flag-pending-{}", f.name)))
                        .role(gpui_kit::Role::Label)
                        .aria_label(pending.clone())
                        .mt(px(4.0))
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.diag_warning)
                        .child(pending),
                )
            })
            .into_any_element()
    }

    /// État en lecture seule : cadenas, allumé ou éteint, la raison en info-bulle.
    fn locked(name: &str, next: bool, reason: &'static str, cx: &App) -> AnyElement {
        let t = cx.tokens();
        div()
            .id(SharedString::from(format!("flag-lock-{name}")))
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_role(typography::DESCRIPTION, cx)
            .text_color(t.fg_faint)
            .tooltip(move |w, cx| tooltip(reason, w, cx))
            .child(Icon::new(Lucide::Lock).with_size(px(12.0)))
            .child(state(next))
            .into_any_element()
    }

    fn flag_row(&self, f: &FlagView, saving: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let busy = saving.is_some();
        let mine = saving == Some(f.name.as_str());
        let name = f.name.clone();
        let rpc = self.store.read(cx).rpc_protocol;
        let ruled = self.store.read(cx).flag_lock(&f.name);
        let control = match lock_reason(f, rpc) {
            _ if ruled.is_some() => toggle_locked(SharedString::from(format!("flag-toggle-{name}")), &f.name, f.next, ruled.as_deref().unwrap_or_default()),
            Some(reason) => Self::locked(&f.name, f.next, reason, cx),
            None => {
                let this = cx.entity().downgrade();
                let n = name.clone();
                div()
                    .when(mine, |d| d.opacity(0.6))
                    .child(toggle(
                        SharedString::from(format!("flag-toggle-{name}")),
                        f.next,
                        false,
                        Some(tr("Saved in flags.json. Takes effect on next launch", "Écrit dans flags.json, appliqué au prochain démarrage").into()),
                        move |on, _, cx| {
                            if !busy {
                                this.update(cx, |this, cx| this.set_flag(&n, Some(on), cx)).ok();
                            }
                        },
                        cx,
                    ))
                    .into_any_element()
            }
        };
        let reset = (ruled.is_none() && can_reset(f)).then(|| {
            let n = name.clone();
            row_icon_button(
                SharedString::from(format!("flag-reset-{name}")),
                Lucide::RotateCcw,
                tr_format!("Reset {name} to default", "Remettre {name} à son défaut"),
                busy,
                cx.listener(move |this, _, _, cx| this.set_flag(&n, None, cx)),
                cx,
            )
        });
        row()
            .items_start()
            .py(px(10.0))
            .child(Self::info(f, rpc, cx))
            .child(div().flex().flex_none().items_center().gap(px(6.0)).self_center().children(reset).child(control))
            .into_any_element()
    }

    fn file_flag_row(&self, f: &FlagView, saving: Option<&str>, restart: Restart, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let name = f.name.clone();
        let st = self.files.get(&name);
        let busy = saving.is_some() || st.is_some_and(|s| s.restarting);
        let asking = st.is_some_and(|s| s.ask.is_some());
        let rpc = self.store.read(cx).rpc_protocol;
        let lock = file_lock_reason(f.source, rpc);
        let ruled = self.store.read(cx).flag_lock(&name);
        let reset = (ruled.is_none() && lock.is_none() && can_reset_file(f)).then(|| {
            let n = name.clone();
            row_icon_button(
                SharedString::from(format!("flag-reset-{name}")),
                Lucide::RotateCcw,
                tr_format!("Reset {name} to default", "Remettre {name} à son défaut"),
                busy || asking,
                cx.listener(move |this, _, _, cx| this.ask_file(&n, None, cx)),
                cx,
            )
        });
        let control = match lock {
            _ if ruled.is_some() => toggle_locked(SharedString::from(format!("flag-toggle-{name}")), &name, f.next, ruled.as_deref().unwrap_or_default()),
            Some(reason) => Self::locked(&name, f.next, reason, cx),
            None => {
                let this = cx.entity().downgrade();
                let n = name.clone();
                div()
                    .when(saving == Some(name.as_str()), |d| d.opacity(0.6))
                    .child(toggle(
                        SharedString::from(format!("flag-toggle-{name}")),
                        f.next,
                        false,
                        Some(tr(
                            "Inser writes to flags.json after confirmation. Takes effect on next launch",
                            "Écrit par Inser dans flags.json, après confirmation ; appliqué au prochain démarrage",
                        ).into()),
                        move |on, _, cx| {
                            if !busy && !asking {
                                this.update(cx, |this, cx| this.ask_file(&n, Some(on), cx)).ok();
                            }
                        },
                        cx,
                    ))
                    .into_any_element()
            }
        };

        // Rôles pris ici : les fermetures ci-dessous ne peuvent pas emprunter `cx`.
        let (box_size, box_leading, mono_size) = (typography::LABEL.text_size(cx), typography::scaled(leading::ROW_PX, cx), roles::MONO.text_size(cx));
        let reveal = st.is_some_and(|s| s.reveal);
        let box_ = || {
            div()
                .relative()
                .when(reveal, |d| d.child(crate::reveal::here(px(16.0))))
                .mx(px(14.0))
                .mb(px(10.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .rounded(px(8.0))
                .bg(t.panel)
                .px(px(12.0))
                .py(px(10.0))
                .text_size(box_size)
                .line_height(box_leading)
        };
        let mono = |s: String| div().font_family(FONT_MONO).text_size(mono_size).child(s);

        // La confirmation : ce qu'inser écrit, dans quel fichier, la copie gardée, et le redémarrage à prévoir.
        let confirm = st.and_then(|s| s.ask.as_ref().map(|(on, _)| (*on, s.file.clone()))).map(|(on, file)| {
            let copy = file_flag_copy(&name, on, file.as_deref());
            let waiting = file.is_none();
            let effect = if waiting {
                st.and_then(|s| s.lookup_error.clone()).unwrap_or_else(|| tr("Checking the Kernel settings folder…", "Vérification du dossier de réglages du Kernel…").into())
            } else {
                copy.effect
            };
            let mine = saving == Some(name.as_str());
            let n_cancel = name.clone();
            let n_ok = name.clone();
            // « Annuler » prend le focus à l'ouverture (`autoFocus`).
            let cancel_focus = keyed_focus(&ElementId::Name(format!("flag-confirm-cancel-{name}").into()), window, cx);
            autofocus(SharedString::from(format!("flag-confirm-open-{name}")), &cancel_focus, window, cx);
            let label = if mine {
                tr("Writing…", "Écriture…")
            } else if on.is_none() {
                tr("Reset to default", "Remettre au défaut")
            } else {
                tr("Write to flags.json", "Écrire dans flags.json")
            };
            box_()
                .id(SharedString::from(format!("flag-confirm-{name}")))
                .test_support()
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        if let Some(s) = this.files.get_mut(&n_cancel) {
                            s.ask = None;
                        }
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("flag-confirm-title-{name}")))
                                .role(gpui_kit::Role::Heading)
                                .aria_label(copy.title.clone())
                                .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                                .text_color(t.fg)
                                .child(copy.title),
                        )
                        .child(div().text_color(t.fg_soft).child(selectable(SharedString::from(format!("flag-effect-{name}")), &effect, cx)))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .text_color(t.fg_muted)
                                .child(tr(
                                    "Other settings stay unchanged. A copy of the previous file is saved next to it (",
                                    "Le reste du fichier ne change pas ; l'ancien est d'abord copié à côté (",
                                ))
                                .child(mono("flags.json.bak".into()))
                                .child(tr("). Unreadable files are never overwritten.", "). Un fichier illisible est refusé, jamais écrasé.")),
                        )
                        .child(
                            div()
                                .text_color(t.fg_muted)
                                .child(if restart == Restart::Service {
                                    tr(
                                        "The background Kernel reads this file when the service starts. Reopening Inser keeps the same service running.",
                                        "Le Kernel en arrière-plan lit ce fichier au démarrage du service. Rouvrir Inser laisse le même service actif.",
                                    )
                                } else {
                                    tr(
                                        "The harness reads this file at startup. The change takes effect the next time it starts.",
                                        "Le harness lit ce fichier au démarrage. Le changement s’applique au prochain démarrage.",
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.0))
                        .child({
                            let n = name.clone();
                            Button::new(SharedString::from(format!("flag-confirm-cancel-{name}")))
                                .tone(Tone::Ghost)
                                .label(tr("Cancel", "Annuler"))
                                .track_focus(&cancel_focus)
                                .disabled(mine)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.files.get_mut(&n) {
                                        s.ask = None;
                                    }
                                    cx.notify();
                                }))
                        })
                        .child(
                            Button::new(SharedString::from(format!("flag-confirm-do-{name}")))
                                .label(label)
                                .disabled(mine || waiting || saving.is_some())
                                .on_click(cx.listener(move |this, _, _, cx| this.confirm_file(n_ok.clone(), cx))),
                        ),
                )
                .into_any_element()
        });

        let epoch = self.store.read(cx).epoch;
        let written = st.and_then(|s| s.written_at(epoch).map(|w| (w, s.restarting))).map(|(w, restarting)| {
            let restart = if restarting { Restart::Bound } else { restart };
            let said = if w.changed {
                div()
                    .flex()
                    .flex_wrap()
                    .text_color(t.fg)
                    .child(tr("Saved to ", "Écrit dans "))
                    .child(mono(w.file.clone()))
                    .when_some(w.backup.clone(), |d, b| d.child(tr(". Previous version saved to ", " ; l'ancien est gardé dans ")).child(mono(b)))
                    .child(".")
            } else {
                div().text_color(t.fg).child(tr(
                    "flags.json already had this value. No changes were made.",
                    "flags.json le disait déjà : rien n'a été réécrit.",
                ))
            };
            let n_later = name.clone();
            let n_restart = name.clone();
            let n_esc = name.clone();
            let can_restart = restart == Restart::Bound;
            let action = if can_restart { "restart" } else { "later" };
            let focus = keyed_focus(&ElementId::Name(format!("flag-{action}-{name}").into()), window, cx);
            autofocus(SharedString::from(format!("flag-{action}-open-{name}")), &focus, window, cx);
            let dismiss = Button::new(SharedString::from(format!("flag-later-{name}")))
                .label(if can_restart { tr("Later", "Plus tard") } else { tr("Close", "Fermer") })
                .disabled(restarting)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.files.get_mut(&n_later) {
                        s.written = None;
                    }
                    cx.notify();
                }));
            let actions = div().flex().items_center().justify_end().gap(px(8.0));
            let guidance = restart.guidance();
            box_()
                .id(SharedString::from(format!("flag-written-{name}")))
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" && !this.files.get(&n_esc).is_some_and(|s| s.restarting) {
                        cx.stop_propagation();
                        if let Some(s) = this.files.get_mut(&n_esc) {
                            s.written = None;
                        }
                        cx.notify();
                    }
                }))
                .child(div().flex().flex_col().gap(px(4.0)).child(said).child(
                    div()
                        .id(SharedString::from(format!("flag-guidance-{name}")))
                        .role(gpui_kit::Role::Label)
                        .aria_label(guidance)
                        .test_support()
                        .text_color(t.fg_muted)
                        .child(guidance),
                ))
                .child(if can_restart {
                    actions
                        .child(dismiss.tone(Tone::Ghost))
                        .child(
                            Button::new(SharedString::from(format!("flag-restart-{name}")))
                                .label(if restarting { tr("Restarting…", "Redémarrage…") } else { tr("Restart harness", "Redémarrer le harness") })
                                .track_focus(&focus)
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, _, cx| this.restart(n_restart.clone(), cx))),
                        )
                } else {
                    actions.child(dismiss.track_focus(&focus))
                })
                .into_any_element()
        });

        div()
            .child(
                row()
                    .items_start()
                    .py(px(10.0))
                    .child(Self::info(f, rpc, cx))
                    .child(div().flex().flex_none().items_center().gap(px(6.0)).self_center().children(reset).child(control)),
            )
            .children(confirm)
            .children(written)
            .into_any_element()
    }
}

/// « Réessayer » / « Relire les drapeaux ».
fn reload(cx: &mut Context<FlagsPage>) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(|this: &mut FlagsPage, _, _, cx| this.store.update(cx, |s, cx| s.load_flags(true, cx)).detach())
}

impl Render for FlagsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let slot = self.store.read(cx).flags.clone();
        let saving = slot.saving.clone();
        let restart = self.restart_kind(cx);
        let mut service_hint = restart == Restart::Service;

        let body: AnyElement = match &slot.flags {
            None => group(
                [match &slot.error {
                    Some(e) => failed("flags-retry", tr("Could not load flags", "Drapeaux illisibles"), e, reload(cx), cx),
                    None => pending(tr("Loading flags…", "Lecture des drapeaux…"), cx),
                }],
                cx,
            )
            .into_any_element(),
            Some(flags) if flags.is_empty() => group([pending(tr("The harness lists no flags.", "Le harness ne déclare aucun drapeau."), cx)], cx).into_any_element(),
            Some(flags) => {
                let shown = filter_flags(flags, &self.query);
                if shown.is_empty() {
                    group([pending(tr_format!("No flags match “{}”.", "Aucun drapeau ne correspond à « {} ».", self.query.trim()), cx)], cx).into_any_element()
                } else {
                    let (settable, by_inser, locked) = split_flags(&shown);
                    let mut out = div();
                    let mut first = true;
                    let s = saving.as_deref();
                    if !settable.is_empty() {
                        let rows: Vec<_> = settable.iter().map(|f| { let row = self.flag_row(f, s, cx); self.flag_line(&f.name, row, cx) }).collect();
                        out = out.child(section(
                            "agents-flags-settable",
                            tr("Flags you can change here", "Drapeaux réglables depuis la fenêtre"),
                            Some(div().child(tr("saved in flags.json", "écrits dans flags.json")).into_any_element()),
                            first,
                            group(rows, cx),
                            cx,
                        ));
                        first = false;
                    }
                    if !by_inser.is_empty() {
                        // Le mode d'emploi reste visible après fermeture de la confirmation ou filtrage.
                        let epoch = self.store.read(cx).epoch;
                        if by_inser.iter().any(|f| self.files.get(&f.name).and_then(|s| s.written_at(epoch)).is_some()) {
                            service_hint = false;
                        }
                        let rows: Vec<_> = by_inser.iter().map(|f| { let row = self.file_flag_row(f, s, restart, window, cx); self.flag_line(&f.name, row, cx) }).collect();
                        out = out.child(section(
                            "agents-flags-file",
                            tr("Goals and missions", "Objectifs et missions"),
                            Some(div().child(tr("written to flags.json by Inser", "écrits par Inser dans flags.json")).into_any_element()),
                            first,
                            group(rows, cx),
                            cx,
                        ));
                        first = false;
                    }
                    if !locked.is_empty() {
                        let rows: Vec<_> = locked.iter().map(|f| { let row = self.flag_row(f, s, cx); self.flag_line(&f.name, row, cx) }).collect();
                        out = out.child(section(
                            "agents-flags-locked",
                            tr("Flags set on this machine", "Drapeaux choisis sur la machine"),
                            Some(div().child(machine_sources(self.store.read(cx).rpc_protocol)).into_any_element()),
                            first,
                            group(rows, cx),
                            cx,
                        ));
                    }
                    out.into_any_element()
                }
            }
        };

        // Montrés à leur place finale : la molette redevient libre.
        if slot.flags.is_some() && self.dev.read(cx).settled() {
            self.reveal = None;
        }
        for st in self.files.values_mut().filter(|st| st.ask.is_none() || st.file.is_some() || st.lookup_error.is_some()) {
            st.reveal = false;
        }

        let pending_n = slot.flags.as_ref().map_or(0, |f| f.iter().filter(|f| is_pending(f)).count());
        let pending = pending_text(pending_n, self.store.read(cx).rpc_protocol).map(|mut line| {
            if service_hint {
                line.push(' ');
                line.push_str(restart.guidance());
            }
            line
        });
        let aside = slot.flags.is_some().then(|| {
            refresh_button("flags-reload", tr("Refresh flags", "Relire les drapeaux"), slot.loading, slot.loading || saving.is_some(), reload(cx), cx)
        });
        let dismiss = cx.listener(|this: &mut Self, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_flags_error(cx)));
        let total = slot.flags.as_ref().map_or(0, Vec::len);
        let filter = (total > FILTER_THRESHOLD).then(|| {
            let shown = slot.flags.as_ref().map_or(0, |f| filter_flags(f, &self.query).len());
            let has_query = !self.query.is_empty();
            let filter_input = self.filter.clone();
            div()
                .mb(px(24.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .flex_1()
                        .control(Control::LG, (30.0, 6.0), cx)
                        .items_center()
                        .gap(px(6.0))
                        .bg(t.fills().field)
                        .pl(px(10.0))
                        .pr(px(4.0))
                        .text_role(typography::INPUT, cx)
                        .when(has_query, |d| {
                            d.capture_key_down(on_escape(move |w, cx| filter_input.update(cx, |f, cx| f.set_value("", w, cx))))
                        })
                        .child(div().flex_none().text_color(t.fg_faint).child(Icon::new(Lucide::Search).with_size(px(13.0))))
                        .child(div().min_w_0().flex_1().child(inser_ui::field::bare_input(&self.filter, typography::INPUT, cx))),
                )
                .child(div().flex_none().text_role(typography::CAPTION.tabular(), cx).text_color(t.fg_faint).child(filter_count(shown, total, &self.query)))
        });

        div()
            .child(page_head(tr("Development", "Développement"), help(), aside, cx))
            .child(self.dev.clone())
            .child(
                div()
                    .id("agents-flags-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(tr("Feature flags", "Drapeaux"))
                    .mx(px(2.0))
                    .mt(px(32.0))
                    .mb(px(10.0))
                    .text_role(typography::SECTION_HEADER, cx)
                    .text_color(t.fg)
                    .child(tr("Feature flags", "Drapeaux")),
            )
            .child(
                div()
                    .mb(px(24.0))
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .rounded(px(12.0))
                    .bg(t.group)
                    .px(px(14.0))
                    .py(px(10.0))
                    .child(div().mt(px(2.0)).flex_none().text_color(t.diag_warning).child(Icon::new(Lucide::TriangleAlert).with_size(px(15.0))))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_role(typography::LABEL, cx)
                            .text_color(t.fg_soft)
                            .child(tr(
                                "Experimental flags can change without warning or break a session. Enable only the ones you want to try.",
                                "Expérimental : un drapeau peut changer sans prévenir ou casser une session. N'allume que ce que tu veux essayer.",
                            ))
                            .when_some(pending, |d, p| {
                                d.child(div().id("flags-pending-count").role(gpui_kit::Role::Label).aria_label(p.clone()).test_support().mt(px(4.0)).text_color(t.fg).child(p))
                            }),
                    ),
            )
            .children(action_error("flags-action-error", slot.action_error.as_deref(), dismiss, cx))
            .when(slot.flags.is_some() && slot.error.is_some(), |d| {
                let e = slot.error.clone().unwrap_or_default();
                d.child(div().mb(px(24.0)).child(group([failed("flags-reread", tr("Refresh failed", "Relecture en échec"), &e, reload(cx), cx)], cx)))
            })
            .children(filter)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::FlagStage;

    fn flag(name: &str, settable: bool) -> FlagView {
        FlagView { name: name.into(), summary: String::new(), stage: FlagStage::Experimental, on: false, source: FlagSource::Default, next: false, settable }
    }

    #[test]
    fn trois_groupes() {
        let flags = [flag("schedules", true), flag("runtime.goal", false), flag("orchestration.pool", false), flag("plan.auto-advance", false)];
        let shown: Vec<&FlagView> = flags.iter().collect();
        let (settable, by_inser, locked) = split_flags(&shown);
        let names = |v: Vec<&FlagView>| v.iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(settable), ["schedules"]);
        assert_eq!(names(by_inser), ["runtime.goal", "plan.auto-advance"]);
        assert_eq!(names(locked), ["orchestration.pool"]);
    }

    #[test]
    fn textes() {
        assert_eq!(pending_text(0, Some(4)), None);
        assert_eq!(pending_text(1, None).as_deref(), Some("1 pending change. Changes take effect the next time termorcharness starts."));
        assert_eq!(pending_text(2, Some(2)).as_deref(), Some("2 pending changes. Changes take effect the next time termorcharness starts."));
        assert_eq!(pending_text(2, Some(4)).as_deref(), Some("2 pending changes. Changes take effect the next time orcharness starts."));
        assert_eq!(filter_count(3, 12, " "), "12 flags");
        assert_eq!(filter_count(3, 12, "goal"), "3 of 12");
        assert_eq!(state(true), "on");
    }

    #[test]
    fn chemin_du_fichier() {
        assert_eq!(flags_file("C:\\Users\\kev\\AppData\\termorcharness\\"), "C:\\Users\\kev\\AppData\\termorcharness\\flags.json");
        assert_eq!(flags_file("/home/kev/.termorcharness"), "/home/kev/.termorcharness/flags.json");
        assert_eq!(flags_file("donnees"), "donnees\\flags.json");
    }

    #[cfg(unix)]
    #[test]
    fn chemin_natif_avec_antislash() {
        assert_eq!(flags_file(r"/tmp/team\local"), r"/tmp/team\local/flags.json");
        assert_eq!(flags_file(r"/tmp/team\"), r"/tmp/team\/flags.json");
        assert_eq!(flags_file("/tmp/team//"), "/tmp/team//flags.json");
    }

    #[test]
    fn modifie_et_sa_source() {
        assert_eq!(modified_title(&flag("x", true), Some(4)), "Changed in flags.json since the harness started");
        let env = FlagView { source: FlagSource::Env, ..flag("x", true) };
        assert_eq!(modified_title(&env, Some(2)), "Value set by TERMORCHARNESS_FLAGS");
        assert_eq!(modified_title(&env, None), "Value set by TERMORCHARNESS_FLAGS");
        assert_eq!(modified_title(&env, Some(4)), "Value set by ORCHARNESS_KERNEL_FLAGS");
    }
}

#[cfg(test)]
mod service_tests {
    use super::*;
    use gpui_kit::test::TestWindowExt as _;
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use inser_core::harness::service::Connection;
    use inser_core::i18n::{Language, with_language};

    fn service(writer: bool) -> Connection {
        Connection { writer, generation: 1, cursor: 9, interrupted: false, uncertain: 0 }
    }

    #[gpui_kit::test]
    fn redemarrage_reserve_au_lien_actif_sans_service(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        store.update(cx, |s, _| {
            s.connected = true;
            s.link = HarnessLink::Ready;
            assert_eq!(Restart::for_link(s, true), Restart::Bound);
            assert_eq!(Restart::for_link(s, false), Restart::Unavailable);
            for writer in [true, false] {
                s.service_link = Some(service(writer));
                assert_eq!(Restart::for_link(s, true), Restart::Service);
            }
            s.connected = false;
            s.link = HarnessLink::Connecting { attempt: 1 };
            assert_eq!(Restart::for_link(s, true), Restart::Service);
            s.service_link = None;
            assert_eq!(Restart::for_link(s, true), Restart::Unavailable);
            s.link = HarnessLink::Lost { reason: "indisponible".into(), attempts: None };
            assert_eq!(Restart::for_link(s, true), Restart::Unavailable);
        });
    }

    #[gpui_kit::test]
    fn guidage_service_apres_ecriture_et_hote_indisponible(cx: &mut gpui_kit::TestAppContext) {
        let store = crate::test_support::fresh(cx);
        let (page, cx) = cx.add_window_view(FlagsPage::new);
        let name = "runtime.goal";
        store.update(cx, |s, _| {
            s.link = HarnessLink::Ready;
            s.rpc_protocol = Some(4);
            s.service_link = Some(service(true));
        });
        page.update(cx, |p, cx| {
            p.query = name.into();
            p.ask_file(name, Some(true), cx);
        });
        cx.run_until_parked();
        page.update(cx, |p, cx| p.confirm_file(name.into(), cx));
        cx.run_until_parked();
        for (lang, path, active, close, unavailable) in [
            (Language::English, "Settings › Application › Continue after quitting", "active turns", "Close", "cannot restart"),
            (Language::French, "Réglages › Application › Continuer après la fermeture", "tours en cours", "Fermer", "indisponible"),
        ] {
            with_language(lang, || {
                for link in [Some(service(true)), Some(service(false)), None] {
                    store.update(cx, |s, _| s.service_link = link);
                    cx.update(|w, cx| {
                        w.render_frame(cx);
                        assert!(w.try_find("flag-restart-runtime.goal").is_none());
                        assert_eq!(w.find("flag-later-runtime.goal").label(), Some(close));
                        let guide = w.find("flag-guidance-runtime.goal");
                        let text = guide.label().unwrap();
                        if link.is_some() {
                            assert!(text.contains(path) && text.contains(active), "{text}");
                            assert!(!w.find("flags-pending-count").label().unwrap().contains(path));
                        } else {
                            assert!(text.contains(unavailable), "{text}");
                        }
                    });
                    page.update(cx, |p, cx| p.restart(name.into(), cx));
                    cx.run_until_parked();
                    assert!(page.read_with(cx, |p, _| p.files[name].written.is_some()));
                }
            });
        }
        store.update(cx, |s, _| {
            s.service_link = Some(service(true));
            s.epoch += 1;
        });
        cx.update(|w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("flag-later-runtime.goal").is_none());
            assert!(w.find("flags-pending-count").label().unwrap().contains("Continue after quitting"));
        });
    }

    #[gpui_kit::test]
    fn gtr_confirmation_liee_au_client_affiche(cx: &mut gpui_kit::TestAppContext) {
        for (language, reason) in [(Language::English, "The harness changed"), (Language::French, "Le harness a changé")] {
            with_language(language, || {
                let store = crate::test_support::fresh(cx);
                let (page, cx) = cx.add_window_view(FlagsPage::new);
                let name = "runtime.goal";
                page.update(cx, |p, cx| p.ask_file(name, Some(true), cx));
                cx.run_until_parked();
                let next = MockHarness::new(MockOptions::instant());
                page.update(cx, |p, cx| {
                    set_harness_client(cx, Some(HarnessClient::new(next.clone())));
                    p.confirm_file(name.into(), cx);
                });
                cx.run_until_parked();
                assert!(store.read_with(cx, |s, _| s.flags.action_error.as_ref().unwrap().contains(reason)));
                assert!(next.calls_to("harness_flags_file_set").is_empty());
                page.update(cx, |p, cx| {
                    p.ask_file(name, Some(true), cx);
                    p.confirm_file(name.into(), cx);
                });
                cx.run_until_parked();
                assert!(next.calls_to("harness_flags_file_set").is_empty(), "pas d'écriture avant lecture du chemin");
                page.update(cx, |p, cx| p.confirm_file(name.into(), cx));
                cx.run_until_parked();
                let writes = next.calls_to("harness_flags_file_set");
                assert_eq!(writes.len(), 1);
                assert!(writes[0]["expectedFile"].as_str().unwrap().ends_with("flags.json"));
                assert!(page.read_with(cx, |p, _| p.files[name].written.is_some()));
            });
        }
    }
}
