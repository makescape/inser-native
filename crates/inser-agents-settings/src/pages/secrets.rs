//! Page « Secrets » (`settings/SecretsPage.tsx`, `harness_secret_identities` et suivantes),
//! derrière le drapeau `secrets.broker`. Une identité : un nom, les hôtes qu'elle peut atteindre,
//! l'en-tête qui porte sa valeur. De la valeur, la fenêtre ne sait que sa présence : elle se saisit
//! dans un champ masqué, lue à l'envoi puis vidée, part au coffre de la machine et n'est gardée
//! nulle part ici (ni état, ni erreur, ni stockage), ni jamais réaffichée.

use gpui_kit::component::input::InputEvent;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::harness::{ModuleFileState, SecretIdentityEntry, SecretIdentityView};
use inser_agents::settings::secrets::{
    DEFAULT_HEADER, ValueTone, already_listed, entries_of, hosts_of, remove_identity_warning, remove_value_warning, value_state,
    vault_label, with_host, with_identity, without_host, without_identity,
};
use inser_agents::settings::setup::StatusDot;
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{
    Button, FlagNote, Tone, action_error, add_row, confirm, dot, failed, form_field, group, inline_error, on_escape, page_head, pending,
    focusable, keyed_focus, refused_file, row, row_icon_button, section, selectable,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::appearance::FONT_MONO;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};

use super::providers::{Fields, inline_panel, mono_field, note, refresh_button};
use crate::roles;

/// Au plus 16 hôtes par identité.
pub const MAX_HOSTS: usize = 16;

/// La saisie ouverte (une seule à la fois) : valeur, hôte ou en-tête d'une identité, ou un ajout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Open {
    Add,
    Host(String),
    Header(String),
    Value(String),
    Unset(String),
    Delete(String),
}

impl Open {
    /// L'identité concernée (`None` : l'ajout).
    pub fn name(&self) -> Option<&str> {
        match self {
            Self::Add => None,
            Self::Host(n) | Self::Header(n) | Self::Value(n) | Self::Unset(n) | Self::Delete(n) => Some(n),
        }
    }
}

/// L'ajout est prêt : un nom libre, au moins un hôte, un en-tête.
pub fn identity_ready(name: &str, hosts: &str, header: &str, all: &[SecretIdentityView]) -> bool {
    let name = name.trim();
    !name.is_empty() && !hosts_of(hosts).is_empty() && !header.trim().is_empty() && !all.iter().any(|i| i.entry.name == name)
}

pub struct SecretsPage {
    store: Entity<AgentsStore>,
    fields: Fields,
    open: Option<Open>,
    _subscriptions: Vec<Subscription>,
}

impl SecretsPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| s.load_secrets(false, cx).detach());
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        Self { store, fields: Fields::new(), open: None, _subscriptions: subscriptions }
    }

    fn on_field(&mut self, _key: &str, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => self.submit(window, cx),
            _ => {}
        }
    }

    fn reload(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.load_secrets(true, cx)).detach();
    }

    fn busy(&self, cx: &App) -> bool {
        self.store.read(cx).secrets.op.is_some()
    }

    fn all(&self, cx: &App) -> Vec<SecretIdentityView> {
        self.store.read(cx).secrets.view.as_ref().map(|v| v.identities.clone()).unwrap_or_default()
    }

    /// Ouvre une saisie (ou ferme) ; les champs de la précédente sont vidés.
    fn set_open(&mut self, open: Option<Open>, window: &mut Window, cx: &mut Context<Self>) {
        self.fields.drop_prefix("", window, cx);
        self.open = open;
        cx.notify();
    }

    /// Envoie, puis ferme la saisie si le harness accepte.
    fn after(&mut self, task: gpui_kit::Task<bool>, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            if task.await {
                let _ = this.update_in(cx, |this, window, cx| this.set_open(None, window, cx));
            }
        })
        .detach();
    }

    fn save(&mut self, entries: Vec<SecretIdentityEntry>, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let name = name.to_string();
        let task = self.store.update(cx, |s, cx| s.save_secret_identities(entries, &name, cx));
        self.after(task, window, cx);
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        let all = self.all(cx);
        match self.open.clone() {
            Some(Open::Value(name)) => {
                // La valeur quitte le champ au moment où l'appel part.
                let Some(value) = self.fields.take(&format!("value:{name}"), false, window, cx) else { return };
                let task = self.store.update(cx, |s, cx| s.set_secret_value(&name, value, cx));
                self.after(task, window, cx);
            }
            Some(Open::Host(name)) => {
                let host = self.fields.value(&format!("host:{name}"), cx);
                let Some(i) = all.iter().find(|i| i.entry.name == name) else { return };
                if host.trim().is_empty() || already_listed(&i.entry.hosts, &host) {
                    return;
                }
                self.save(with_host(&entries_of(&all), &name, &host), &name, window, cx);
            }
            Some(Open::Header(name)) => {
                let header = self.fields.value(&format!("header:{name}"), cx);
                let Some(i) = all.iter().find(|i| i.entry.name == name) else { return };
                if header == i.entry.header {
                    return self.set_open(None, window, cx);
                }
                if header.trim().is_empty() {
                    return;
                }
                let entry = SecretIdentityEntry { header, ..i.entry.clone() };
                self.save(with_identity(&entries_of(&all), entry, None), &name, window, cx);
            }
            Some(Open::Add) => {
                let (name, hosts, header) = (self.fields.value("add-name", cx), self.fields.value("add-hosts", cx), self.fields.value("add-header", cx));
                if !identity_ready(&name, &hosts, &header, &all) {
                    return;
                }
                let entry = SecretIdentityEntry { name: name.trim().to_string(), hosts: hosts_of(&hosts), header };
                self.save(with_identity(&entries_of(&all), entry, None), "", window, cx);
            }
            _ => {}
        }
    }

    // ---------- rendu ----------

    /// Une ligne de formulaire en ligne : champ, Annuler, l'action ; puis une note.
    #[allow(clippy::too_many_arguments)]
    fn inline_form(
        &mut self,
        key: &str,
        initial: Option<&str>,
        masked: bool,
        placeholder: &str,
        action: &str,
        ready: impl Fn(&str) -> bool,
        hint: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let placeholder = placeholder.to_string();
        let input = self.fields.get(key, initial, true, |s| s.masked(masked).placeholder(placeholder), Self::on_field, window, cx);
        // Un champ secret ne se lit pas : seule sa présence compte.
        let ok = if masked { self.fields.filled(key, false, cx) } else { ready(&self.fields.value(key, cx)) };
        let busy = self.busy(cx);
        let esc = cx.entity().downgrade();
        inline_panel(cx)
            .mb(px(10.0))
            .on_key_down(on_escape(move |w, cx| {
                let _ = esc.update(cx, |this, cx| this.set_open(None, w, cx));
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(mono_field(&input, window, cx).flex_1())
                    .child(Button::new(SharedString::from(format!("{key}-cancel"))).tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, w, cx| this.set_open(None, w, cx))))
                    .child(
                        Button::new(SharedString::from(format!("{key}-do")))
                            .tone(Tone::Raised)
                            .label(action.to_string())
                            .disabled(busy || !ok)
                            .on_click(cx.listener(|this, _, w, cx| this.submit(w, cx))),
                    ),
            )
            .child(hint)
            .into_any_element()
    }

    fn identity_row(&mut self, i: &SecretIdentityView, all: &[SecretIdentityView], refused: Option<&str>, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let name = i.entry.name.clone();
        let state = value_state(i.stored, i.vault_error.as_deref());
        let (tone_color, tone_dot) = match state.tone {
            ValueTone::Ok => (t.fg_muted, StatusDot::Ok),
            ValueTone::Missing => (t.diag_warning, StatusDot::Warn),
            ValueTone::Error => (t.diag_error, StatusDot::Warn),
        };
        let header_tip: SharedString = tr(
            "Header added by the harness. It replaces {secret} with the value",
            "En-tête ajouté par le harness ; {secret} y prend la valeur",
        ).into();
        let last = i.entry.hosts.len() == 1;
        let mine = self.open.as_ref().and_then(|o| o.name()) == Some(name.as_str());

        let hosts = i.entry.hosts.iter().map(|h| {
            let (n, host) = (name.clone(), h.clone());
            let tip: SharedString = if last { tr("Each identity requires at least one host", "Une identité garde au moins un hôte").into() } else { tr_format!("Remove {h}", "Retirer {h}").into() };
            let disabled = busy || last;
            div()
                .flex()
                .h(px(22.0))
                .items_center()
                .gap(px(2.0))
                .rounded(px(5.0))
                .bg(t.fills().field)
                .pr(px(2.0))
                .pl(px(6.0))
                .text_role(roles::MONO_CAPTION, cx)
                .text_color(t.fg_soft)
                .child(h.clone())
                .child({
                    let hid = ElementId::Name(format!("secret-{name}-host-{h}").into());
                    let focus = keyed_focus(&hid, window, cx);
                    focusable(div().id(hid), &focus, !disabled, cx)
                        .role(gpui_kit::Role::Button)
                        .aria_label(tr_format!("Remove {h} · {name}", "Retirer {h} · {name}"))
                        // Dernier hôte : l'info-bulle dit pourquoi le bouton est inactif.
                        .when(last, |d| d.aria_description(tip.clone()))
                        .flex()
                        .size(px(18.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .text_color(t.fg_faint)
                        .when(disabled, |d| d.opacity(0.4))
                        .when(!disabled, |d| {
                            d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)).on_click(cx.listener(move |this, _, w, cx| {
                                let entries = without_host(&entries_of(&this.all(cx)), &n, &host);
                                this.save(entries, &n, w, cx);
                            }))
                        })
                        .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                        .child(Icon::new(Lucide::X).with_size(px(11.0)))
                })
                .into_any_element()
        });
        let hosts: Vec<AnyElement> = hosts.collect();
        let host_open = self.open == Some(Open::Host(name.clone()));
        let add_host = (!host_open).then(|| {
            let n = name.clone();
            let disabled = busy || i.entry.hosts.len() >= MAX_HOSTS;
            let aid = ElementId::Name(format!("secret-{name}-add-host").into());
            let focus = keyed_focus(&aid, window, cx);
            focusable(div().id(aid), &focus, !disabled, cx)
                .role(gpui_kit::Role::Button)
                .aria_label(tr_format!("Host · {name}", "Hôte · {name}"))
                .flex()
                .h(px(22.0))
                .items_center()
                .gap(px(4.0))
                .rounded(px(5.0))
                .px(px(6.0))
                .text_role(typography::BUTTON_SM, cx)
                .text_color(t.fg_muted)
                .when(disabled, |d| d.opacity(0.5))
                .when(!disabled, |d| {
                    d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)).on_click(cx.listener(move |this, _, w, cx| this.set_open(Some(Open::Host(n.clone())), w, cx)))
                })
                .child(Icon::new(Lucide::Plus).with_size(px(11.0)))
                .child(tr("Host", "Hôte"))
        });

        let left = div()
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .flex_wrap()
                    .items_baseline()
                    .gap_x(px(8.0))
                    .child(div().text_role(roles::MONO, cx).text_color(t.fg).child(name.clone()))
                    .child(
                        div()
                            .id(SharedString::from(format!("secret-{name}-header")))
                            .min_w_0()
                            .truncate()
                            .text_role(roles::MONO_CAPTION, cx)
                            .text_color(t.fg_faint)
                            .child(i.entry.header.clone())
                            .tooltip(move |w, cx| tooltip(header_tip.clone(), w, cx)),
                    ),
            )
            .child(
                div()
                    .mt(px(2.0))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(tone_color)
                    .child(dot(tone_dot, cx))
                    .child(div().min_w_0().child(selectable(SharedString::from(format!("secret-{name}-state")), &state.label, cx))),
            )
            .child(div().mt(px(6.0)).flex().flex_wrap().items_center().gap(px(4.0)).children(hosts).children(add_host));

        let (nv, nu, nh, nd) = (name.clone(), name.clone(), name.clone(), name.clone());
        let right = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .child(
                Button::new(SharedString::from(format!("secret-{name}-value")))
                    .icon(Lucide::KeyRound)
                    .label(if i.stored { tr("Replace value", "Remplacer la valeur") } else { tr("Set value", "Définir la valeur") })
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, w, cx| this.set_open(Some(Open::Value(nv.clone())), w, cx))),
            )
            .when(i.stored, |d| {
                d.child(
                    Button::new(SharedString::from(format!("secret-{name}-unset")))
                        .tone(Tone::Ghost)
                        .label(tr("Remove value", "Retirer la valeur"))
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, w, cx| this.set_open(Some(Open::Unset(nu.clone())), w, cx))),
                )
            })
            .child(row_icon_button(
                SharedString::from(format!("secret-{name}-edit-header")),
                Lucide::Pencil,
                tr_format!("Edit header for {name}", "Modifier l'en-tête de {name}"),
                busy,
                cx.listener(move |this, _, w, cx| this.set_open(Some(Open::Header(nh.clone())), w, cx)),
                cx,
            ))
            .child(row_icon_button(
                SharedString::from(format!("secret-{name}-delete")),
                Lucide::Trash,
                tr_format!("Remove identity {name}", "Retirer l'identité {name}"),
                busy,
                cx.listener(move |this, _, w, cx| this.set_open(Some(Open::Delete(nd.clone())), w, cx)),
                cx,
            ));

        let below: Option<AnyElement> = match self.open.clone() {
            Some(Open::Host(n)) if n == name => {
                let key = format!("host:{name}");
                let hosts = i.entry.hosts.clone();
                let typed = self.fields.value(&key, cx);
                let twice = !typed.trim().is_empty() && already_listed(&hosts, &typed);
                let hint = div()
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(if twice { t.diag_warning } else { t.fg_faint })
                    .child(if twice {
                        tr("This host is already allowed.", "Cet hôte est déjà autorisé.")
                    } else {
                        tr(
                            "Enter the exact hostname or IPv4 address. Add :port for ports other than 443. Omit schemes, paths and wildcards. Up to 16 hosts.",
                            "Nom d'hôte exact ou IPv4, :port si ce n'est pas 443 ; ni schéma, ni chemin, ni joker. 16 hôtes au plus.",
                        )
                    })
                    .into_any_element();
                Some(self.inline_form(
                    &key,
                    None,
                    false,
                    tr("api.example.com or api.example.com:8443", "api.exemple.com ou api.exemple.com:8443"),
                    tr("Add", "Ajouter"),
                    move |v| !v.trim().is_empty() && !already_listed(&hosts, v),
                    hint,
                    window,
                    cx,
                ))
            }
            Some(Open::Header(n)) if n == name => {
                let hint = note(
                    div()
                        .flex()
                        .flex_wrap()
                        .child(div().font_family(FONT_MONO).child(tr("Name: text{secret}text", "Nom: texte{secret}texte")))
                        .child(tr(", with ", ", avec "))
                        .child(div().font_family(FONT_MONO).child("{secret}"))
                        .child(tr(
                            " exactly once. Don’t use Host, Content-Length, User-Agent, Proxy-Authorization or other headers set by the HTTP client.",
                            " une seule fois ; jamais Host, Content-Length, User-Agent, Proxy-Authorization… (le client HTTP les écrit).",
                        )),
                    cx,
                )
                .into_any_element();
                Some(self.inline_form(&format!("header:{name}"), Some(&i.entry.header), false, "", tr("Save", "Enregistrer"), |v| !v.trim().is_empty(), hint, window, cx))
            }
            Some(Open::Value(n)) if n == name => {
                let replace = i.stored;
                let label = tr_format!("{} for {name}", "{} de {name}", if replace { tr("New value", "Nouvelle valeur") } else { tr("Value", "Valeur") });
                let hint = note(
                    tr_format!(
                        "Use at least 8 characters on one line with no leading or trailing spaces. The value is stored in this machine’s vault and won’t be shown again{}.",
                        "8 caractères au moins, sur une ligne, sans espace au début ni à la fin. Elle part au coffre de la machine et n'est plus jamais affichée{}.",
                        if replace { tr(". This replaces the previous value", " ; l'ancienne est remplacée") } else { "" }
                    ),
                    cx,
                )
                .into_any_element();
                let action = if busy { tr("Sending…", "Envoi…") } else { tr("Save to vault", "Enregistrer dans le coffre") };
                Some(self.inline_form(&format!("value:{name}"), None, true, &label, action, |_| true, hint, window, cx))
            }
            Some(Open::Unset(n)) if n == name => {
                let weak = cx.entity().downgrade();
                Some(confirm(
                    &format!("secret-{name}-unset"),
                    remove_value_warning(&name),
                    tr("Remove value", "Retirer la valeur"),
                    busy,
                    None,
                    move |w, cx| {
                        let _ = weak.update(cx, |this, cx| this.set_open(None, w, cx));
                    },
                    cx.listener(move |this, _, w, cx| {
                        let n = n.clone();
                        let task = this.store.update(cx, |s, cx| s.remove_secret_value(&n, cx));
                        this.after(task, w, cx);
                    }),
                    cx,
                ))
            }
            Some(Open::Delete(n)) if n == name => {
                let weak = cx.entity().downgrade();
                Some(confirm(
                    &format!("secret-{name}-delete"),
                    remove_identity_warning(&name, i.stored),
                    tr("Remove identity", "Retirer l'identité"),
                    busy,
                    None,
                    move |w, cx| {
                        let _ = weak.update(cx, |this, cx| this.set_open(None, w, cx));
                    },
                    cx.listener(move |this, _, w, cx| {
                        let entries = without_identity(&entries_of(&this.all(cx)), &n);
                        this.save(entries, &n, w, cx);
                    }),
                    cx,
                ))
            }
            _ => None,
        };
        let _ = all;

        let refused = refused.filter(|_| mine).and_then(|e| {
            inline_error(
                SharedString::from(format!("secret-{name}-refused")),
                Some(e),
                cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_secrets_error(cx))),
                cx,
            )
        });

        div()
            .child(row().items_start().py(px(10.0)).child(left).child(right))
            .children(below)
            .children(refused.map(|e| div().mx(px(14.0)).mb(px(10.0)).child(e)))
            .into_any_element()
    }

    fn add_identity(&mut self, all: &[SecretIdentityView], refused: Option<&str>, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let name = self.fields.get("add-name", None, true, |s| s.placeholder("gh"), Self::on_field, window, cx);
        let hosts = self.fields.get("add-hosts", None, false, |s| s.placeholder("api.github.com"), Self::on_field, window, cx);
        let header = self.fields.get("add-header", Some(DEFAULT_HEADER), false, |s| s, Self::on_field, window, cx);
        let typed = self.fields.value("add-name", cx);
        let taken = all.iter().any(|i| i.entry.name == typed.trim());
        let ready = identity_ready(&typed, &self.fields.value("add-hosts", cx), &self.fields.value("add-header", cx), all);
        let esc = cx.entity().downgrade();
        let hint = |s: &'static str| Some(div().child(s).into_any_element());
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .px(px(14.0))
            .py(px(12.0))
            .on_key_down(on_escape(move |w, cx| {
                let _ = esc.update(cx, |this, cx| this.set_open(None, w, cx));
            }))
            .child(form_field(
                tr("Name", "Nom"),
                hint(if taken {
                    tr("This name is already in use.", "Ce nom est déjà déclaré.")
                } else {
                    tr(
                        "Start with a letter. Use lowercase letters, digits, hyphens and underscores, up to 64 characters. The agent uses this name to make requests.",
                        "Minuscules, chiffres, - et _, une lettre d'abord, 64 caractères au plus. L'agent appelle par ce nom.",
                    )
                }),
                taken,
                mono_field(&name, window, cx).w_full(),
                cx,
            ))
            .child(form_field(
                tr("Allowed hosts", "Hôtes autorisés"),
                hint(tr(
                    "Enter 1 to 16 exact hostnames separated by commas. Include :port for ports other than 443.",
                    "Séparés par des virgules : noms d'hôte exacts, :port si ce n'est pas 443 ; 1 à 16.",
                )),
                false,
                mono_field(&hosts, window, cx).w_full(),
                cx,
            ))
            .child(form_field(
                tr("Header", "En-tête"),
                hint(tr(
                    "The harness adds the header to each request and replaces {secret} with the value once.",
                    "Le harness l'ajoute à chaque appel ; {secret} y prend la valeur, une seule fois.",
                )),
                false,
                mono_field(&header, window, cx).w_full(),
                cx,
            ))
            .children(inline_error("secret-add-refused", refused, cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_secrets_error(cx))), cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(Button::new("secret-add-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, w, cx| this.set_open(None, w, cx))))
                    .child(
                        Button::new("secret-add-do")
                            .tone(Tone::Raised)
                            .label(if busy { tr("Saving…", "Enregistrement…") } else { tr("Add", "Déclarer") })
                            .disabled(busy || !ready)
                            .on_click(cx.listener(|this, _, w, cx| this.submit(w, cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for SecretsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let slot = self.store.read(cx).secrets.clone();
        let busy = slot.op.is_some();

        let aside = slot.view.as_ref().map(|_| refresh_button("secrets-reload", tr("Refresh identities", "Relire les identités"), slot.loading, slot.loading || busy, cx.listener(Self::reload), cx));

        let mut rows: Vec<AnyElement> = Vec::new();
        match &slot.view {
            None => rows.push(match &slot.error {
                Some(e) => failed("secrets-retry", tr("Identities rejected", "Identités refusées"), e, cx.listener(Self::reload), cx),
                None => pending(tr("Loading identities…", "Lecture des identités…"), cx),
            }),
            Some(view) => {
                if let Some(e) = &slot.error {
                    rows.push(failed("secrets-refetch", tr("Refresh failed", "Relecture en échec"), e, cx.listener(Self::reload), cx));
                }
                if view.state == ModuleFileState::Refused {
                    rows.push(refused_file(view.reason.as_deref(), &view.file, cx));
                }
                if view.identities.is_empty() && view.state != ModuleFileState::Refused {
                    rows.push(pending(tr("No identities configured on this machine.", "Aucune identité déclarée sur cette machine."), cx));
                }
                for i in &view.identities {
                    rows.push(self.identity_row(i, &view.identities, slot.action_error.as_deref(), busy, window, cx));
                }
                if self.open == Some(Open::Add) {
                    rows.push(self.add_identity(&view.identities, slot.action_error.as_deref(), busy, window, cx));
                } else {
                    rows.push(add_row("secrets-add", tr("Add identity", "Déclarer une identité"), busy, cx.listener(|this, _, w, cx| this.set_open(Some(Open::Add), w, cx)), cx));
                }
            }
        }

        let vault = slot.view.as_ref().map(|v| div().child(tr_format!("values: {}", "valeurs : {}", vault_label(v.vault))).into_any_element());
        let file = slot.view.as_ref().map(|v| {
            div()
                .mx(px(2.0))
                .mt(px(8.0))
                .flex()
                .flex_wrap()
                .text_role(typography::DESCRIPTION, cx)
                .text_color(t.fg_faint)
                .child(tr("File: ", "Fichier : "))
                .child(div().font_family(FONT_MONO).child(selectable("secrets-file", &v.file, cx)))
                .child(tr(". Values are never written to this file.", ". Les valeurs n'y sont jamais écrites."))
        });

        div()
            .child(page_head(
                "Secrets",
                tr(
                    "An identity lets an agent call an HTTPS service without seeing the secret stored in this machine’s vault. Each request requires your approval.",
                    "Une identité laisse un agent appeler un service HTTPS sans voir son secret, gardé au coffre de la machine. Chaque appel demande ton approbation.",
                ),
                aside,
                cx,
            ))
            .child(FlagNote::new("secrets.broker", tr("The secrets broker", "Le courtier de secrets")))
            .when(self.open.is_none(), |d| {
                d.children(action_error("secrets-error", slot.action_error.as_deref(), cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_secrets_error(cx))), cx))
            })
            .child(section("agents-secrets-identities", tr("Identities", "Identités"), vault, true, div().child(group(rows, cx)).children(file), cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(name: &str) -> SecretIdentityView {
        SecretIdentityView {
            entry: SecretIdentityEntry { name: name.into(), hosts: vec!["api.github.com".into()], header: DEFAULT_HEADER.into() },
            stored: false,
            vault_error: None,
        }
    }

    #[test]
    fn ajout_pret() {
        let all = [identity("gh")];
        assert!(identity_ready("linear", "api.linear.app", DEFAULT_HEADER, &all));
        assert!(!identity_ready(" gh ", "api.github.com", DEFAULT_HEADER, &all), "nom déjà déclaré");
        assert!(!identity_ready("x", " , ", DEFAULT_HEADER, &all), "sans hôte");
        assert!(!identity_ready("x", "h", "  ", &all), "sans en-tête");
        assert!(!identity_ready("  ", "h", DEFAULT_HEADER, &all), "sans nom");
    }

    #[test]
    fn saisie_ouverte() {
        assert_eq!(Open::Add.name(), None);
        assert_eq!(Open::Value("gh".into()).name(), Some("gh"));
        assert_eq!(Open::Delete("gh".into()).name(), Some("gh"));
    }
}
