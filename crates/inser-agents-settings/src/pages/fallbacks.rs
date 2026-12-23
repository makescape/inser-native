//! Page « Repli de quota » (`settings/FallbacksPage.tsx` ; `harness_quota_fallbacks`,
//! `harness_quota_fallbacks_save`), derrière le drapeau `quota.fallback`. La politique de la
//! machine (`engine-fallbacks.json`) : pour une instance source, les instances qui prennent le
//! relais quand son quota est épuisé, dans l'ordre. Une liste vide est un refus explicite ; une
//! instance que la politique ne nomme pas n'est jamais touchée. Le fichier se remplace en entier :
//! chaque enregistrement renvoie toute la politique.

use std::collections::HashMap;

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::harness::{EngineDescriptor, InstanceView, ModuleFileState};
use inser_agents::settings::fallbacks::{
    InstanceRef, Policy, candidates, chain_summary, free_sources, instance_ref, move_item, same_chain, sources, with_chain,
};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{
    Button, FieldSelect, FlagNote, SelectOption, Tone, action_error, add_row, confirm, failed, focusable, group, inline_error, on_escape, page_head,
    pending, refused_file, row, row_icon_button, section, selectable, tag,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};

use super::providers::{autofocus_first, refresh_button};
use crate::roles;

fn help() -> &'static str {
    tr(
        "When an instance runs out of quota, its sessions move to the next fallback on its list. They return as soon as the quota resets.",
        "Quand le quota d'une instance est épuisé, ses sessions passent sur un relais de sa liste, puis reviennent dès que sa fenêtre se rouvre.",
    )
}

/// Libellé d'une instance dans un sélecteur : « Claude Code · Anthropic (claude) · désactivée ».
pub fn option_label(v: &InstanceView, engines: &[EngineDescriptor]) -> String {
    let r = instance_ref(&v.id, Some(std::slice::from_ref(v)), engines);
    let engine = engines.iter().find(|e| e.id == v.driver).map_or(v.driver.clone(), |e| e.name.clone());
    let name = if r.name == v.id { v.id.clone() } else { format!("{} ({})", r.name, v.id) };
    let skipped = match r.skipped.as_deref() {
        None => String::new(),
        Some(_) if r.disabled => tr(" · disabled", " · désactivée").into(),
        Some(_) => tr(" · unavailable", " · indisponible").into(),
    };
    format!("{engine} · {name}{skipped}")
}

/// Les sources affichées : celles de la politique, puis une source ajoutée mais pas encore
/// enregistrée (en édition).
pub fn listed_sources(policy: &Policy, editing: Option<&str>) -> Vec<String> {
    let mut out = sources(policy);
    if let Some(e) = editing.filter(|e| !policy.contains_key(*e)) {
        out.push(e.to_string());
    }
    out
}

/// Le texte du bouton d'enregistrement d'une chaîne.
pub fn save_label(busy: bool, len: usize) -> &'static str {
    if busy {
        tr("Saving…", "Enregistrement…")
    } else if len > 0 {
        tr("Save", "Enregistrer")
    } else {
        tr("Save without fallbacks", "Enregistrer : jamais de relais")
    }
}

/// Le texte du premier choix du sélecteur de relais.
pub fn add_placeholder(len: usize, max: u32, read: bool) -> String {
    if len >= max as usize {
        tr_format!("Up to {max} fallbacks", "{max} relais au plus")
    } else if read {
        tr("Select an instance…", "Choisir une instance…").into()
    } else {
        tr("Loading instances…", "Lecture des instances…").into()
    }
}

/// La chaîne d'une source en édition.
struct Editor {
    source: String,
    initial: Vec<String>,
    saved: bool,
    chain: Vec<String>,
    /// Une poignée par relais (le focus suit la ligne déplacée : même poignée).
    handles: HashMap<String, FocusHandle>,
    /// Dernier déplacement, pour l'annonce.
    said: String,
}

pub struct FallbacksPage {
    store: Entity<AgentsStore>,
    editor: Option<Editor>,
    adding: bool,
    confirming: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl FallbacksPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| {
            s.load_fallbacks(false, cx).detach();
            s.load_providers(false, cx).detach();
        });
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        Self { store, editor: None, adding: false, confirming: None, _subscriptions: subscriptions }
    }

    fn edit(&mut self, source: &str, policy: &Policy, cx: &mut Context<Self>) {
        let initial = policy.get(source).cloned().unwrap_or_default();
        self.adding = false;
        self.editor = Some(Editor {
            source: source.to_string(),
            saved: policy.contains_key(source),
            chain: initial.clone(),
            initial,
            handles: HashMap::new(),
            said: String::new(),
        });
        cx.notify();
    }

    fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        cx.notify();
    }

    fn shift(&mut self, i: usize, delta: isize, cx: &mut Context<Self>) {
        let (instances, engines) = {
            let s = self.store.read(cx);
            (s.providers.instances.clone(), s.engines.clone())
        };
        let Some(ed) = self.editor.as_mut() else { return };
        let next = move_item(&ed.chain, i, delta);
        if next == ed.chain {
            return;
        }
        let name = instance_ref(&ed.chain[i], instances.as_deref(), &engines).name;
        ed.said = tr_format!("{name}: position {} of {}", "{name} : position {} sur {}", i as isize + delta + 1, ed.chain.len());
        ed.chain = next;
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = self.editor.as_ref() else { return };
        let policy = self.store.read(cx).fallbacks.view.as_ref().map(|v| v.fallbacks.clone()).unwrap_or_default();
        let next = with_chain(&policy, &ed.source, Some(&ed.chain));
        let source = ed.source.clone();
        let task = self.store.update(cx, |s, cx| s.save_fallbacks(next, &source, cx));
        cx.spawn(async move |this, cx| {
            if task.await {
                this.update(cx, |this, cx| this.close_editor(cx)).ok();
            }
        })
        .detach();
    }

    fn remove(&mut self, source: String, cx: &mut Context<Self>) {
        let policy = self.store.read(cx).fallbacks.view.as_ref().map(|v| v.fallbacks.clone()).unwrap_or_default();
        let next = with_chain(&policy, &source, None);
        let task = self.store.update(cx, |s, cx| s.save_fallbacks(next, &source, cx));
        cx.spawn(async move |this, cx| {
            if task.await {
                this.update(cx, |this, cx| {
                    this.confirming = None;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    /// Une instance : son nom, son id, et son état ; pour un relais (`strong` faux), ce que le
    /// harness en fera au moment du relais (passée avec sa raison).
    fn label(r: &InstanceRef, strong: bool, cx: &App) -> AnyElement {
        let t = cx.tokens();
        let passed = if strong { "" } else { tr(": skipped", " : passée") };
        let skipped = r.skipped.clone().map(|reason| {
            let shown = if r.disabled { tr("disabled", "désactivée") } else { tr("unavailable", "indisponible") };
            div()
                .id(SharedString::from(format!("fallback-skipped-{}-{strong}", r.id)))
                .role(gpui_kit::Role::Label)
                .aria_label(format!("{shown}{passed}"))
                .aria_description(reason.clone())
                .text_role(typography::DESCRIPTION, cx)
                .text_color(t.diag_warning)
                .tooltip(move |w, cx| tooltip(reason.clone(), w, cx))
                .child(format!("{shown}{passed}"))
        });
        div()
            .flex()
            .min_w_0()
            .flex_wrap()
            .items_baseline()
            .gap_x(px(6.0))
            .child(div().text_color(if strong { t.fg } else { t.fg_soft }).child(r.name.clone()))
            .when(r.name != r.id, |d| d.child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(r.id.clone())))
            .when(r.unknown, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("fallback-unknown-{}-{strong}", r.id)))
                        .role(gpui_kit::Role::Label)
                        .aria_label(tr_format!("unknown on this machine{passed}", "inconnue sur cette machine{passed}"))
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.diag_warning)
                        .child(tr_format!("unknown on this machine{passed}", "inconnue sur cette machine{passed}")),
                )
            })
            .children(skipped)
            .into_any_element()
    }

    fn chain_row(&self, source: &str, chain: &[String], busy: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let instances = s.providers.instances.clone();
        let engines = s.engines.clone();
        let policy = s.fallbacks.view.as_ref().map(|v| v.fallbacks.clone()).unwrap_or_default();
        let me = instance_ref(source, instances.as_deref(), &engines);
        let relays: Vec<AnyElement> = chain
            .iter()
            .enumerate()
            .map(|(i, id)| {
                div()
                    .flex()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(8.0))
                    .text_role(typography::DESCRIPTION, cx)
                    .child(div().w(px(16.0)).flex_none().text_right().font_family(FONT_MONO).text_color(t.fg_faint).child((i + 1).to_string()))
                    .child(Self::label(&instance_ref(id, instances.as_deref(), &engines), false, cx))
                    .into_any_element()
            })
            .collect();
        let src_edit = source.to_string();
        let src_ask = source.to_string();
        let src_cancel = source.to_string();
        let src_do = source.to_string();
        let confirming = self.confirming.as_deref() == Some(source);
        let name = me.name.clone();
        div()
            .child(
                row()
                    .items_start()
                    .py(px(10.0))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(Self::label(&me, true, cx))
                            .when(!relays.is_empty(), |d| d.child(div().mt(px(4.0)).flex().flex_col().gap(px(2.0)).children(relays)))
                            .child(div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(chain_summary(chain))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                Button::new(SharedString::from(format!("fallback-edit-{source}")))
                                    .icon(Lucide::Pencil)
                                    .label(tr("Edit", "Modifier"))
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| this.edit(&src_edit, &policy, cx))),
                            )
                            .child(row_icon_button(
                                SharedString::from(format!("fallback-remove-{source}")),
                                Lucide::Trash,
                                tr_format!("Remove {name} from the policy", "Retirer {name} de la politique"),
                                busy,
                                cx.listener(move |this, _, _, cx| {
                                    this.confirming = Some(src_ask.clone());
                                    cx.notify();
                                }),
                                cx,
                            )),
                    ),
            )
            .when(confirming, |d| {
                let this = cx.entity().downgrade();
                d.child(confirm(
                    &format!("fallback-{source}"),
                    tr_format!(
                        "Sessions on {name} will no longer switch to a fallback. Sessions already on a fallback will return when the quota resets.",
                        "Les sessions de {name} ne basculeront plus sur un relais ; celles déjà basculées reviennent dès que sa fenêtre se rouvre."
                    ),
                    tr("Remove", "Retirer"),
                    busy,
                    None,
                    move |_, cx| {
                        let _ = &src_cancel;
                        this.update(cx, |this, cx| {
                            this.confirming = None;
                            cx.notify();
                        })
                        .ok();
                    },
                    cx.listener(move |this, _, _, cx| this.remove(src_do.clone(), cx)),
                    cx,
                ))
            })
            .into_any_element()
    }

    /// La chaîne d'une source en édition : liste ordonnée (Alt+↑/↓ sur une poignée, ou les
    /// flèches), ajout parmi les instances de la machine (ni la source, ni un doublon, `max` au
    /// plus), retrait. Une liste vide s'enregistre comme un refus explicite.
    fn editor_view(&mut self, max: u32, busy: bool, refused: Option<String>, _window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let (instances, engines) = {
            let s = self.store.read(cx);
            (s.providers.instances.clone(), s.engines.clone())
        };
        let Some(ed) = self.editor.as_mut() else { return div().into_any_element() };
        for id in &ed.chain {
            if !ed.handles.contains_key(id) {
                // La poignée est un arrêt de Tab : Alt+↑/↓ marche sans clic.
                ed.handles.insert(id.clone(), cx.focus_handle().tab_stop(true));
            }
        }
        let source = instance_ref(&ed.source, instances.as_deref(), &engines);
        let chain = ed.chain.clone();
        let changed = !ed.saved || !same_chain(Some(&ed.initial), &chain);
        let saved = ed.saved;
        let said = ed.said.clone();
        let handles = ed.handles.clone();
        let offer: Vec<InstanceView> =
            instances.as_deref().map(|all| candidates(&source.id, &chain, all).into_iter().cloned().collect()).unwrap_or_default();
        let len = chain.len();

        let items: Vec<AnyElement> = chain
            .iter()
            .enumerate()
            .map(|(i, id)| {
                let r = instance_ref(id, instances.as_deref(), &engines);
                let handle = handles.get(id).cloned();
                let remove_id = id.clone();
                div()
                    .flex()
                    .min_h(px(36.0))
                    .items_center()
                    .gap(px(8.0))
                    .rounded(px(8.0))
                    .bg(t.panel)
                    .pr(px(4.0))
                    .pl(px(6.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("fallback-handle-{id}")))
                            .when_some(handle.as_ref(), |d, h| focusable(d, h, true, cx))
                            .aria_label(tr_format!("{}, fallback {} of {len}", "{}, relais {} sur {len}", r.name, i + 1))
                            .flex()
                            .h(px(24.0))
                            .flex_none()
                            .items_center()
                            .gap(px(4.0))
                            .rounded(px(4.0))
                            .px(px(4.0))
                            .text_color(t.fg_faint)
                            .hover(move |s| s.text_color(t.fg))
                            .tooltip(|w, cx| tooltip(tr("Move with Alt+↑ or Alt+↓", "Alt+↑ ou Alt+↓ pour déplacer"), w, cx))
                            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                                let k = &e.keystroke;
                                if !k.modifiers.alt || (k.key != "up" && k.key != "down") {
                                    return;
                                }
                                cx.stop_propagation();
                                this.shift(i, if k.key == "up" { -1 } else { 1 }, cx);
                            }))
                            .child(Icon::new(Lucide::GripVertical).with_size(px(13.0)))
                            .child(div().w(px(16.0)).text_right().text_role(roles::MONO, cx).child((i + 1).to_string())),
                    )
                    .child(div().min_w_0().flex_1().text_role(typography::LABEL, cx).child(Self::label(&r, false, cx)))
                    .child(row_icon_button(
                        SharedString::from(format!("fallback-up-{id}")),
                        Lucide::ArrowUp,
                        tr_format!("Move {} up", "Monter {}", r.name),
                        i == 0,
                        cx.listener(move |this, _, _, cx| this.shift(i, -1, cx)),
                        cx,
                    ))
                    .child(row_icon_button(
                        SharedString::from(format!("fallback-down-{id}")),
                        Lucide::ArrowDown,
                        tr_format!("Move {} down", "Descendre {}", r.name),
                        i + 1 == len,
                        cx.listener(move |this, _, _, cx| this.shift(i, 1, cx)),
                        cx,
                    ))
                    .child(row_icon_button(
                        SharedString::from(format!("fallback-drop-{id}")),
                        Lucide::X,
                        tr_format!("Remove {} from fallbacks", "Retirer {} des relais", r.name),
                        false,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(ed) = this.editor.as_mut() {
                                ed.chain.retain(|x| *x != remove_id);
                            }
                            cx.notify();
                        }),
                        cx,
                    ))
                    .into_any_element()
            })
            .collect();

        let options: Vec<SelectOption> = offer.iter().map(|v| SelectOption::new(v.id.clone(), option_label(v, &engines))).collect();
        let full = len >= max as usize;
        let this = cx.entity().downgrade();
        let add = FieldSelect::new(SharedString::from(format!("fallback-add-{}", source.id)), options, None, move |value, _, cx| {
            let value = value.to_string();
            this.update(cx, |this, cx| {
                if let Some(ed) = this.editor.as_mut()
                    && !value.is_empty()
                    && !ed.chain.contains(&value)
                {
                    ed.chain.push(value);
                }
                cx.notify();
            })
            .ok();
        })
        .placeholder(add_placeholder(len, max, instances.is_some()))
        .disabled(full || offer.is_empty())
        .width(px(320.0));

        let dismiss = cx.listener(|this: &mut Self, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_fallbacks_error(cx)));
        let close = cx.listener(|this: &mut Self, _: &ClickEvent, _, cx| this.close_editor(cx));
        let esc = cx.entity().downgrade();
        div()
            .id(SharedString::from(format!("fallback-editor-{}", source.id)))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .on_key_down(on_escape(move |_, cx| {
                esc.update(cx, |this, cx| this.close_editor(cx)).ok();
            }))
            .child(div().flex().items_baseline().gap(px(8.0)).child(Self::label(&source, true, cx)).when(!saved, |d| d.child(tag(tr("new source", "nouvelle source"), cx))))
            .child(
                div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(
                    tr(
                        "Fallbacks are tried in order. Move a row with Alt+↑ or Alt+↓. Leave the list empty to keep sessions on this instance.",
                        "Essayés dans l'ordre, du premier au dernier. Alt+↑ ou Alt+↓ sur une ligne la déplace. Une liste vide : cette instance ne bascule jamais.",
                    ),
                ),
            )
            .when(!items.is_empty(), |d| d.child(div().flex().flex_col().gap(px(4.0)).children(items)))
            // Le déplacement annoncé (`sr-only`, `aria-live`) : pour le lecteur d'écran, jamais affiché.
            .when(!said.is_empty(), |d| d.aria_description(said))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr("Add fallback", "Ajouter un relais")))
                    .child(add),
            )
            .children(inline_error("fallback-refused", refused.as_deref(), dismiss, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(Button::new("fallback-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(close))
                    .child(
                        Button::new("fallback-save")
                            .tone(Tone::Raised)
                            .label(save_label(busy, len))
                            .disabled(busy || !changed)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
            .into_any_element()
    }

    /// Choisir l'instance source d'une nouvelle chaîne : une instance de la machine que la
    /// politique ne nomme pas.
    fn add_source(&self, policy: &Policy, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let instances = s.providers.instances.clone();
        let engines = s.engines.clone();
        let free: Vec<SelectOption> = instances
            .as_deref()
            .map(|all| free_sources(policy, all).into_iter().map(|v| SelectOption::new(v.id.clone(), option_label(v, &engines))).collect())
            .unwrap_or_default();
        let policy = policy.clone();
        let this = cx.entity().downgrade();
        let esc = cx.entity().downgrade();
        // La liste des instances prend le focus à l'ouverture (`autoFocus`) ; Échap referme.
        let container = window.use_keyed_state("fallback-add-source-focus", cx, |_, cx| cx.focus_handle()).read(cx).clone();
        autofocus_first("fallback-add-source-open", &container, window, cx);
        div()
            .id("fallback-add-source")
            .track_focus(&container)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .px(px(14.0))
            .py(px(10.0))
            .on_key_down(on_escape(move |_, cx| {
                esc.update(cx, |this, cx| {
                    this.adding = false;
                    cx.notify();
                })
                .ok();
            }))
            .child(div().text_role(typography::LABEL, cx).text_color(t.fg_muted).child(tr("Instance that may run out of quota", "Instance dont le quota peut s'épuiser")))
            .child(
                FieldSelect::new("fallback-source", free, None, move |value, _, cx| {
                    let value = value.to_string();
                    if value.is_empty() {
                        return;
                    }
                    let policy = policy.clone();
                    this.update(cx, |this, cx| this.edit(&value, &policy, cx)).ok();
                })
                .placeholder(if instances.is_some() { tr("Select an instance…", "Choisir une instance…") } else { tr("Loading instances…", "Lecture des instances…") })
                .width(px(320.0)),
            )
            .child(
                Button::new("fallback-add-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, _, cx| {
                    this.adding = false;
                    cx.notify();
                })),
            )
            .into_any_element()
    }

    /// `quota.wait` : un autre drapeau, indépendant du relais ; seulement son état et le renvoi.
    fn wait_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let flag = self.store.read(cx).flags.flags.as_ref().and_then(|f| f.iter().find(|f| f.name == "quota.wait").cloned());
        let store = self.store.clone();
        row()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_color(t.fg).child(tr("Wait for quota on the same account", "Attendre le quota sur le même compte")))
                    .child(
                        div()
                            .mt(px(1.0))
                            .text_role(typography::DESCRIPTION, cx)
                            .child(inser_ui::text::with_mono(
                                &[
                                    (tr("The ", "Drapeau "), false),
                                    ("quota.wait", true),
                                    (tr(
                                        " flag works independently. A turn blocked by quota waits for the quota to reset, then resumes on the same account.",
                                        ", à part : un tour refusé pour quota attend son retour, puis repart sur le même compte.",
                                    ), false),
                                ],
                                t.fg_muted.into(),
                            )),
                    ),
            )
            .when_some(flag, |d, f| {
                d.child(tag(
                    if f.on {
                        tr("on", "allumé")
                    } else if f.next {
                        tr("on next launch", "au prochain démarrage")
                    } else {
                        tr("off", "éteint")
                    },
                    cx,
                ))
            })
            .child(Button::new("fallback-flags").tone(Tone::Ghost).icon(Lucide::ArrowUpRight).label(tr("Feature flags", "Drapeaux")).on_click(move |_, _, cx| {
                store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Flags), cx));
            }))
            .into_any_element()
    }
}

/// « Réessayer » / « Relire la politique ».
fn reload(cx: &mut Context<FallbacksPage>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    cx.listener(|this: &mut FallbacksPage, _, _, cx| this.store.update(cx, |s, cx| s.load_fallbacks(true, cx)).detach())
}

impl Render for FallbacksPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let s = self.store.read(cx);
        let slot = s.fallbacks.clone();
        // Les flags du store servent à la ligne `quota.wait` : la note les demande déjà.
        let instances_read = s.providers.instances.clone();
        let busy = slot.op.is_some();
        let form_open = self.editor.is_some();

        let mut rows: Vec<AnyElement> = Vec::new();
        match &slot.view {
            None => rows.push(match &slot.error {
                Some(e) => failed("fallbacks-retry", tr("Policy rejected", "Politique refusée"), e, reload(cx), cx),
                None => pending(tr("Loading policy…", "Lecture de la politique…"), cx),
            }),
            Some(view) => {
                let policy = view.fallbacks.clone();
                let editing = self.editor.as_ref().map(|e| e.source.clone());
                let listed = listed_sources(&policy, editing.as_deref());
                if let Some(e) = &slot.error {
                    rows.push(failed("fallbacks-reread", tr("Refresh failed", "Relecture en échec"), e, reload(cx), cx));
                }
                if view.state == ModuleFileState::Refused {
                    rows.push(refused_file(view.reason.as_deref(), &view.file, cx));
                }
                if listed.is_empty() && view.state != ModuleFileState::Refused {
                    rows.push(pending(tr(
                        "No instance has a fallback. Sessions stay on their original instance when the quota runs out.",
                        "Aucune instance n'a de relais : une session dont le quota est épuisé reste sur son instance.",
                    ), cx));
                }
                for source in &listed {
                    if editing.as_deref() == Some(source.as_str()) {
                        rows.push(self.editor_view(view.max_fallbacks, busy, slot.action_error.clone(), window, cx));
                    } else {
                        let chain = policy.get(source).cloned().unwrap_or_default();
                        rows.push(self.chain_row(source, &chain, busy, cx));
                    }
                }
                if self.adding {
                    rows.push(self.add_source(&policy, window, cx));
                } else {
                    let none_free = instances_read.as_deref().is_some_and(|all| free_sources(&policy, all).is_empty());
                    rows.push(add_row(
                        "fallbacks-add",
                        tr("Add source instance", "Ajouter une instance source"),
                        busy || form_open || none_free,
                        cx.listener(|this, _, _, cx| {
                            this.adding = true;
                            cx.notify();
                        }),
                        cx,
                    ));
                }
            }
        }

        let aside = slot
            .view
            .is_some()
            .then(|| refresh_button("fallbacks-reload", tr("Refresh policy", "Relire la politique"), slot.loading, slot.loading || busy, reload(cx), cx));
        let dismiss = cx.listener(|this: &mut Self, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_fallbacks_error(cx)));
        let chains_aside = slot.view.as_ref().map(|v| div().child(tr_format!("Up to {} fallbacks per instance", "{} relais au plus par instance", v.max_fallbacks)).into_any_element());
        let file = slot.view.as_ref().map(|v| v.file.clone());

        div()
            .child(page_head(tr("Quota fallback", "Repli de quota"), help(), aside, cx))
            .child(FlagNote::new("quota.fallback", tr("Quota fallback", "Le repli de quota")))
            .when(!form_open, |d| d.children(action_error("fallbacks-action-error", slot.action_error.as_deref(), dismiss, cx)))
            .child(section(
                "agents-fallbacks-chains",
                tr("Fallbacks by instance", "Relais par instance"),
                chains_aside,
                true,
                div().child(group(rows, cx)).when_some(file, |d, file| {
                    d.child(
                        div()
                            .mx(px(2.0))
                            .mt(px(8.0))
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.fg_faint)
                            .child(tr(
                                "Unavailable fallbacks and those on the same subscription are skipped. The session log shows why. File: ",
                                "Un relais indisponible ou sur le même abonnement est passé, avec sa raison au journal de la session. Fichier : ",
                            ))
                            .child(div().font_family(FONT_MONO).child(selectable("fallbacks-file", &file, cx))),
                    )
                }),
                cx,
            ))
            .child(section("agents-fallbacks-wait", tr("Waiting in the session", "Attente dans la session"), None, false, group([self.wait_row(cx)], cx), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_affichees() {
        let mut policy = Policy::new();
        policy.insert("claude".into(), vec!["codex".into()]);
        assert_eq!(listed_sources(&policy, None), ["claude"]);
        assert_eq!(listed_sources(&policy, Some("claude")), ["claude"]);
        assert_eq!(listed_sources(&policy, Some("codex")), ["claude", "codex"]);
    }

    #[test]
    fn textes_de_l_editeur() {
        assert_eq!(save_label(false, 0), "Save without fallbacks");
        assert_eq!(save_label(false, 2), "Save");
        assert_eq!(save_label(true, 2), "Saving…");
        assert_eq!(add_placeholder(3, 3, true), "Up to 3 fallbacks");
        assert_eq!(add_placeholder(1, 3, false), "Loading instances…");
        assert_eq!(add_placeholder(1, 3, true), "Select an instance…");
    }
}
