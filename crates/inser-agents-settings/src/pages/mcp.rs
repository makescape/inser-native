//! Page « Serveurs MCP » (`settings/McpPage.tsx`, termorcharness v0.2.2, « Réglages → MCP ») : ceux
//! du fichier de l'utilisateur (`harness_mcp_servers`), à activer, tester (`_probe`), ajouter
//! (`_add`) ou retirer (`_remove`) ; ceux des projets en lecture seule, avec leur confiance. Le
//! harness ne rend jamais la valeur d'un en-tête ou d'une variable : seulement leurs noms, et la
//! cible avec ce qui ressemble à un secret masqué.

/// US42 : « Contrôler Inser », le serveur de lecture d'Inser, sous les serveurs consommés.
pub mod control;

use std::collections::HashSet;

use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Rgba,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::harness::{McpServerView, ProjectMcpServers, TrustState};
use inser_agents::settings::mcp::catalog::{CatalogConnector, missing_inputs, scope_lines, verdict};
use inser_agents::settings::mcp::auth::McpAuth;
use inser_agents::settings::mcp::presence::McpPresence;
use inser_agents::settings::mcp::{
    McpDraft, McpTransport, PairRow, build_mcp_config, describe_orcharness_value, describe_value, fill_values, mcp_form_ready, new_pair_row, tools_summary,
    transport_label, trust_label, without_values,
};
use inser_agents::settings::pages::{NamedPage, SettingsPage};
use inser_agents::store::{AgentsStore, McpOp, ProbeSlot};
use inser_agents_ui::widgets::settings_ui::{
    Button, Confirm, RowActions, Tone, action_error, add_row, failed, focusable, group, keyed_focus, on_escape, page_head, pending,
    row, row_icon_button, section, selectable, tag, toggle,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};
use inser_ui::{Tokens, TokensExt as _};

use super::providers::{Fields, NAME_MAX, mono_area, mono_field, note, refresh_button, tag_with_title};
use crate::controls::segmented;
use crate::roles;

pub(super) mod authorize;
mod catalog;
mod sessions;

/// Teinte de l'état de confiance d'un projet (aussi sur « Projets de confiance »).
pub(crate) fn trust_tone(state: TrustState, t: &Tokens) -> Rgba {
    match state {
        TrustState::Nothing => t.fg_faint,
        TrustState::Undecided | TrustState::Changed => t.diag_warning,
        TrustState::Trusted => t.fg_muted,
    }
}

/// Info-bulle d'une déclaration qui porte l'ancienne clé `termorcharness.network` : lue telle
/// quelle, sans annoncer un réseau que le harness n'accorde plus. inser ne l'écrit plus.
fn network_title(rpc: Option<u32>) -> &'static str {
    if rpc != Some(4) {
        return tr("Network access declared for this stdio server", "Accès au réseau déclaré pour ce serveur stdio");
    }
    tr(
        "The legacy termorcharness.network key does not grant network access.",
        "L’ancienne clé termorcharness.network ne donne aucun accès au réseau.",
    )
}

/// « Variables : A, B » ou « En-têtes : … » : les noms seulement, jamais les valeurs.
pub fn names_line(s: &McpServerView) -> Option<(&'static str, String)> {
    let names: Vec<&str> = s.env.iter().chain(s.headers.iter()).map(String::as_str).collect();
    (!names.is_empty()).then(|| (if s.env.is_empty() { tr("Headers", "En-têtes") } else { "Variables" }, names.join(", ")))
}

/// « Absente sur cette machine : … » / « Absentes … ».
pub fn missing_line(missing: &[String]) -> Option<String> {
    (!missing.is_empty()).then(|| {
        let names = missing.join(", ");
        if missing.len() == 1 {
            tr_format!("Missing on this machine: {names}", "Absente sur cette machine : {names}")
        } else {
            tr_format!("Missing on this machine: {names}", "Absentes sur cette machine : {names}")
        }
    })
}

/// Le dernier test d'un serveur, en une ligne : texte et sorte (en cours, échec, réussite).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeText {
    Running,
    Failed(String),
    Tools { summary: String, detail: String },
}

pub fn probe_text(probe: &ProbeSlot) -> ProbeText {
    match probe {
        ProbeSlot::Running => ProbeText::Running,
        ProbeSlot::Error(e) => ProbeText::Failed(tr_format!("Test rejected: {e}", "Test refusé : {e}")),
        ProbeSlot::Done(p) => match &p.error {
            Some(e) => ProbeText::Failed(tr_format!("Unreachable: {e}", "Injoignable : {e}")),
            None => ProbeText::Tools {
                summary: tools_summary(p, 4),
                detail: p.tools.iter().map(|t| tr_format!("{}: {}", "{} : {}", t.name, t.description)).collect::<Vec<_>>().join("\n"),
            },
        },
    }
}

fn transports() -> [(McpTransport, &'static str); 3] {
    [
        (McpTransport::Stdio, tr("Command (stdio)", "Commande (stdio)")),
        (McpTransport::Http, "HTTP"),
        (McpTransport::Sse, "SSE"),
    ]
}

pub struct McpPage {
    store: Entity<AgentsStore>,
    fields: Fields,
    adding: bool,
    /// Le formulaire d'ajout : sans aucune valeur (elles ne vivent que dans leurs champs masqués).
    draft: McpDraft,
    args: Option<(Entity<TextareaState>, Subscription)>,
    removing: HashSet<String>,
    /// US37 : la présence réelle par session, la session choisie, l'entrée du catalogue relue et
    /// celle reprise dans le formulaire.
    presence: Entity<McpPresence>,
    session: Option<String>,
    reviewing: Option<&'static str>,
    from_catalog: Option<CatalogConnector>,
    /// US42 : le serveur de lecture d'Inser, à part des serveurs consommés.
    control: Entity<control::ControlSection>,
    /// US38 : autorisation et prompts par session ; champs d'arguments à part (jamais vidés par
    /// le formulaire d'ajout), le prompt ouvert, l'ouvreur de liens et les derniers avis.
    auth: Entity<McpAuth>,
    prompt_fields: Fields,
    prompt_pick: Option<authorize::PromptPick>,
    opener: authorize::LinkOpener,
    link_note: Option<&'static str>,
    inserted: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl McpPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| s.load_mcp(false, cx).detach());
        let presence = McpPresence::global(cx);
        let auth = McpAuth::global(cx);
        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&presence, |_, _, cx| cx.notify()),
            cx.observe(&auth, |_, _, cx| cx.notify()),
        ];
        let control = cx.new(|cx| control::ControlSection::new(window, cx));
        Self {
            store,
            fields: Fields::new(),
            adding: false,
            draft: McpDraft::default(),
            args: None,
            removing: HashSet::new(),
            presence,
            session: None,
            reviewing: None,
            from_catalog: None,
            control,
            auth,
            prompt_fields: Fields::new(),
            prompt_pick: None,
            opener: authorize::system_opener(),
            link_note: None,
            inserted: None,
            _subscriptions: subscriptions,
        }
    }

    /// La zone des arguments, neuve, avec sa valeur de départ.
    fn new_args(&mut self, initial: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let area = cx.new(|cx| {
            let mut s = TextareaState::new(window, cx).rows(3).placeholder(tr(
                "Arguments, one per line\n-y\n@modelcontextprotocol/server-github",
                "Arguments, un par ligne\n-y\n@modelcontextprotocol/server-github",
            ));
            if let Some(v) = initial {
                s.set_value(v, window, cx);
            }
            s
        });
        let sub = cx.subscribe(&area, |_, _, _: &InputEvent, cx| cx.notify());
        self.args = Some((area, sub));
    }

    /// Ce qui retient encore un formulaire repris du catalogue : conflit apparu depuis, champ à
    /// remplir. Vide pour un ajout manuel ou une entrée renommée.
    fn catalog_hold(&self, cx: &App) -> Vec<String> {
        let Some(entry) = self.from_catalog else { return vec![] };
        let draft = self.current_draft(cx);
        if draft.name.trim() != entry.id {
            return vec![];
        }
        let settings = self.store.read(cx).mcp.settings.clone();
        let v = verdict(&entry, self.catalog_context(settings.as_ref(), cx));
        let mut out: Vec<String> = if v.allows_draft() { vec![] } else { vec![v.text()] };
        out.extend(missing_inputs(&entry, &draft).into_iter().map(String::from));
        out
    }

    fn on_field(&mut self, key: &str, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Change => {
                // Nom du serveur : 64 caractères (`maxLength={64}`).
                if key == "name" {
                    self.fields.cap(key, NAME_MAX, window, cx);
                }
                // D'une valeur, on ne garde que « remplie » et « référence ».
                if let Some(id) = key.strip_prefix("pv:") {
                    let describe = if self.store.read(cx).rpc_protocol == Some(4) { describe_orcharness_value } else { describe_value };
                    let (filled, reference) = describe(&self.fields.value(key, cx));
                    for r in self.draft.env.iter_mut().chain(self.draft.headers.iter_mut()).filter(|r| r.id == id) {
                        r.filled = filled;
                        r.reference = reference;
                    }
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => self.submit(window, cx),
            _ => {}
        }
    }

    /// Le brouillon avec les textes des champs (noms, commande, URL), sans les valeurs.
    fn current_draft(&self, cx: &App) -> McpDraft {
        let named = |rows: &[PairRow]| rows.iter().map(|r| PairRow { name: self.fields.value(&format!("pn:{}", r.id), cx), ..r.clone() }).collect();
        McpDraft {
            name: self.fields.value("name", cx),
            command: self.fields.value("command", cx),
            url: self.fields.value("url", cx),
            args: self.args.as_ref().map(|(a, _)| a.read(cx).value().to_string()).unwrap_or_default(),
            env: named(&self.draft.env),
            headers: named(&self.draft.headers),
            ..self.draft.clone()
        }
    }

    fn ready(&self, cx: &App) -> bool {
        let d = self.current_draft(cx);
        mcp_form_ready(&d.name, d.transport, &d.command, &d.url)
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = false;
        self.fields.drop_prefix("", window, cx);
        self.draft = McpDraft::default();
        self.args = None;
        self.from_catalog = None;
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) || self.store.read(cx).mcp.op.is_some() || !self.catalog_hold(cx).is_empty() {
            return;
        }
        let draft = self.current_draft(cx);
        let config = build_mcp_config(&fill_values(&draft, |id| self.fields.value(&format!("pv:{id}"), cx)));
        // Les valeurs quittent leurs champs avant la réponse.
        self.fields.drop_prefix("pv:", window, cx);
        self.draft = without_values(&self.draft);
        let name = draft.name.trim().to_string();
        let task = self.store.update(cx, |s, cx| s.add_mcp_server(&name, config, cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            if task.await {
                let _ = this.update_in(cx, |this, window, cx| this.close(window, cx));
            }
        })
        .detach();
    }

    fn remove(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.store.update(cx, |s, cx| s.remove_mcp_server(&name, cx));
        cx.spawn_in(window, async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |this, cx| {
                // Retiré : la ligne disparaît ; refusé : la confirmation se ferme.
                let _ = done;
                this.removing.remove(&name);
                cx.notify();
            });
        })
        .detach();
    }

    fn reload(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.load_mcp(true, cx)).detach();
    }

    // ---------- rendu ----------

    fn facts(s: &McpServerView, cx: &App) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let mut out = Vec::new();
        if !s.target.is_empty() {
            let target: SharedString = s.target.clone().into();
            out.push(
                div()
                    .id(SharedString::from(format!("mcp-target-{}-{}", s.source, s.name)))
                    .mt(px(1.0))
                    .truncate()
                    .text_role(roles::MONO_CAPTION, cx)
                    .text_color(t.fg_muted)
                    .child(target.clone())
                    .tooltip(move |w, cx| tooltip(target.clone(), w, cx))
                    .into_any_element(),
            );
        }
        if let Some((what, names)) = names_line(s) {
            out.push(
                div()
                    .mt(px(1.0))
                    .flex()
                    .gap(px(4.0))
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.fg_faint)
                    .child(tr_format!("{what}:", "{what} :"))
                    .child(div().text_role(roles::MONO_CAPTION, cx).child(names))
                    .into_any_element(),
            );
        }
        if let Some(missing) = missing_line(&s.missing) {
            out.push(
                div()
                    .id(SharedString::from(format!("mcp-{}-{}-missing", s.source, s.name)))
                    .role(gpui_kit::Role::Label)
                    .aria_label(missing.clone())
                    .mt(px(1.0))
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.diag_warning)
                    .child(missing)
                    .into_any_element(),
            );
        }
        if let Some(why) = AgentsStore::try_global(cx).and_then(|store| store.read(cx).mcp_lock(&s.name)) {
            out.push(div().mt(px(1.0)).child(super::providers::said(format!("mcp-{}-{}-ruled", s.source, s.name), why, t.fg_muted, cx)).into_any_element());
        }
        if let Some(e) = &s.error {
            let eid = SharedString::from(format!("mcp-{}-{}-error", s.source, s.name));
            out.push(div().mt(px(1.0)).text_role(typography::DESCRIPTION, cx).text_color(t.diag_error).child(selectable(eid, e, cx)).into_any_element());
        }
        out
    }

    fn transport_tags(&self, s: &McpServerView, cx: &App) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if !s.transport.is_empty() {
            out.push(tag(transport_label(&s.transport).to_string(), cx).into_any_element());
        }
        if s.network {
            out.push(tag_with_title(
                SharedString::from(format!("mcp-net-{}-{}", s.source, s.name)),
                tr("network", "réseau"),
                network_title(self.store.read(cx).rpc_protocol),
                cx,
            ));
        }
        out
    }

    fn probe_line(probe: Option<&ProbeSlot>, name: &str, cx: &App) -> Option<AnyElement> {
        let t = *cx.tokens();
        let line = div().mt(px(4.0)).text_role(typography::DESCRIPTION, cx);
        Some(match probe_text(probe?) {
            ProbeText::Running => line.text_color(t.fg_muted).child(tr("Testing…", "Test en cours…")).into_any_element(),
            ProbeText::Failed(e) => line.text_color(t.diag_error).child(selectable(SharedString::from(format!("mcp-probe-{name}-error")), &e, cx)).into_any_element(),
            ProbeText::Tools { summary, detail } => {
                let detail: SharedString = detail.into();
                line.id(SharedString::from(format!("mcp-probe-{name}")))
                    .text_color(t.git_added)
                    .child(summary)
                    .when(!detail.is_empty(), |d| d.tooltip(move |w, cx| tooltip(detail.clone(), w, cx)))
                    .into_any_element()
            }
        })
    }

    fn user_server(&mut self, s: &McpServerView, op: Option<&McpOp>, probe: Option<&ProbeSlot>, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let busy = op.is_some();
        let testing = probe == Some(&ProbeSlot::Running);
        let name = s.name.clone();
        let group_name: SharedString = format!("mcp-{name}").into();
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
                    .gap_y(px(4.0))
                    .child(div().min_w_0().truncate().text_color(t.fg).child(name.clone()))
                    .children(self.transport_tags(s, cx))
                    .when(s.disabled, |d| d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(tr("disabled", "coupé")))),
            )
            .children(Self::facts(s, cx))
            .children(Self::probe_line(probe, &name, cx));

        // Les serveurs importés ont un fichier propre. Une modification par nom ne vise que
        // mcp.json et pourrait toucher une autre déclaration homonyme.
        if self.store.read(cx).rpc_protocol == Some(4) && s.source != "user" {
            return row().items_start().child(left).child(tag(tr_format!("{} · read-only", "{} · lecture seule", s.source), cx)).into_any_element();
        }
        let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
        let enable = cx.listener(move |this, on: &bool, _, cx| {
            if this.store.read(cx).mcp.op.is_none() {
                let n = n3.clone();
                this.store.update(cx, |s, cx| s.enable_mcp_server(&n, *on, cx)).detach();
            }
        });
        let right = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .child(
                RowActions::new(SharedString::from(format!("mcp-{name}-actions")), group_name.clone()).child(row_icon_button(
                    SharedString::from(format!("mcp-{name}-remove")),
                    Lucide::Trash,
                    tr_format!("Remove {name}", "Retirer {name}"),
                    busy,
                    cx.listener(move |this, _, _, cx| {
                        this.removing.insert(n1.clone());
                        cx.notify();
                    }),
                    cx,
                )),
            )
            .child(
                Button::new(SharedString::from(format!("mcp-{name}-test")))
                    .icon(Lucide::FlaskConical)
                    .label(if testing { tr("Testing…", "Test…") } else { tr("Test", "Tester") })
                    .disabled(testing || s.error.is_some())
                    .title(if s.disabled {
                        tr("Disabled. The harness will report that the server is disabled", "Coupé : le harness répondra « serveur coupé »")
                    } else {
                        tr("Connect outside a session to list the server’s tools", "Joindre le serveur hors session pour lister ses outils")
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let n = n2.clone();
                        this.store.update(cx, |s, cx| s.probe_mcp_server(&n, cx)).detach();
                    })),
            )
            .child(toggle(
                SharedString::from(format!("mcp-{name}-on")),
                !s.disabled,
                false,
                Some(if s.disabled { tr("Disabled for new sessions", "Coupé pour les prochaines sessions") } else { tr("Enabled for new sessions", "Actif pour les prochaines sessions") }.into()),
                move |on, w, cx| enable(&on, w, cx),
                cx,
            ));

        let removing = self.removing.contains(&name).then(|| {
            let (c, d) = (name.clone(), name.clone());
            let weak = cx.entity().downgrade();
            // Le focus va au bouton « Retirer » (`autoFocus` de l'original).
            Confirm::new(&format!("mcp-{name}-remove"), tr_format!(
                "Remove “{name}” from the file? Its plain text values will be removed too.",
                "Retirer « {name} » du fichier ? Ses valeurs écrites en clair partent avec lui."), tr("Remove", "Retirer"))
                .icon(Lucide::Trash)
                .busy(busy)
                .focus_action(true)
                .on_cancel(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.removing.remove(&c);
                        cx.notify();
                    });
                })
                .on_confirm(cx.listener(move |this, _, w, cx| this.remove(d.clone(), w, cx)))
        });

        div().group(group_name).child(row().items_start().child(left).child(right.self_center())).children(removing).into_any_element()
    }

    fn project(&self, p: &ProjectMcpServers, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let project: SharedString = p.project.clone().into();
        let mut rows: Vec<AnyElement> = vec![
            row()
                .min_h(px(40.0))
                .child(
                    div()
                        .id(SharedString::from(format!("mcp-project-{}", p.project)))
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_role(roles::MONO_CAPTION, cx)
                        .text_color(t.fg_soft)
                        .child(project.clone())
                        .tooltip(move |w, cx| tooltip(project.clone(), w, cx)),
                )
                .when(!p.present, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("mcp-project-absent-{}", p.project)))
                            .role(gpui_kit::Role::Label)
                            .aria_label(tr("folder missing", "dossier absent"))
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(t.diag_warning)
                            .child(tr("folder missing", "dossier absent")),
                    )
                })
                .child(div().text_role(typography::DESCRIPTION, cx).text_color(trust_tone(p.state, &t)).child(trust_label(p.state)))
                .child(
                    Button::new(SharedString::from(format!("mcp-project-trust-{}", p.project)))
                        .tone(Tone::Ghost)
                        .icon(Lucide::ArrowUpRight)
                        .label(tr("Trust", "Confiance"))
                        .title(tr(
                            "Grant or revoke trust under Trusted projects",
                            "Approuver ce projet ou lui retirer la confiance, dans « Projets de confiance »",
                        ))
                        .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.show_settings_page(SettingsPage::Named(NamedPage::Trust), cx)))),
                )
                .into_any_element(),
        ];
        for s in &p.servers {
            let v = &s.server;
            rows.push(
                row()
                    .items_start()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .flex()
                                    .min_w_0()
                                    .flex_wrap()
                                    .items_baseline()
                                    .gap_x(px(8.0))
                                    .gap_y(px(4.0))
                                    .child(div().min_w_0().truncate().text_color(t.fg).child(v.name.clone()))
                                    .children(self.transport_tags(v, cx))
                                    .child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(v.source.clone())),
                            )
                            .children(Self::facts(v, cx)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .self_center()
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(if s.trusted { t.fg_muted } else { t.diag_warning })
                            .child(if s.trusted { tr("trusted", "approuvé") } else { tr("untrusted", "non approuvé") }),
                    )
                    .into_any_element(),
            );
        }
        group(rows, cx).into_any_element()
    }

    fn pairs(&mut self, env: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let (what, add, placeholder) =
            if env { (tr("Environment variable", "Variable d'environnement"), tr("Add variable", "Ajouter une variable"), "GITHUB_TOKEN") } else { (tr("Header", "En-tête"), tr("Add header", "Ajouter un en-tête"), "Authorization") };
        let rows = if env { self.draft.env.clone() } else { self.draft.headers.clone() };
        let mut lines: Vec<AnyElement> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let name = self.fields.get(&format!("pn:{}", r.id), None, false, |s| s.placeholder(placeholder), Self::on_field, window, cx);
            let hint = if self.store.read(cx).rpc_protocol == Some(4) { tr("{env:NAME} or value", "{env:NOM} ou valeur") } else { tr("${NAME} or value", "${NOM} ou valeur") };
            let value = self.fields.get(&format!("pv:{}", r.id), None, false, |s| s.masked(true).placeholder(hint), Self::on_field, window, cx);
            let id = r.id.clone();
            lines.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(mono_field(&name, window, cx).w(px(176.0)))
                    .child(mono_field(&value, window, cx).flex_1())
                    .when(r.filled, |d| {
                        d.child(div().w(px(64.0)).flex_none().text_role(typography::CAPTION, cx).text_color(t.fg_faint).child(if r.reference { tr("reference", "référence") } else { tr("plain text", "en clair") }))
                    })
                    .child(row_icon_button(
                        SharedString::from(format!("{}-x", r.id)),
                        Lucide::X,
                        tr_format!("Remove {} {}", "Retirer {} {}", what.to_lowercase(), i + 1),
                        false,
                        cx.listener(move |this, _, w, cx| {
                            // La ligne retirée : son champ de valeur est vidé.
                            this.fields.drop_field(&format!("pv:{id}"), w, cx);
                            this.fields.drop_field(&format!("pn:{id}"), w, cx);
                            let list = if env { &mut this.draft.env } else { &mut this.draft.headers };
                            list.retain(|x| x.id != id);
                            cx.notify();
                        }),
                        cx,
                    ))
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .children(lines)
            .child({
                let aid = ElementId::from(if env { "mcp-add-env" } else { "mcp-add-header" });
                let focus = keyed_focus(&aid, window, cx);
                focusable(div().id(aid), &focus, true, cx)
                    .role(gpui_kit::Role::Button)
                    .aria_label(add)
                    .flex()
                    .h(px(24.0))
                    .items_center()
                    .gap(px(6.0))
                    .rounded(px(6.0))
                    .px(px(6.0))
                    .text_role(typography::BUTTON_SM, cx)
                    .text_color(t.fg_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let list = if env { &mut this.draft.env } else { &mut this.draft.headers };
                        list.push(new_pair_row());
                        cx.notify();
                    }))
                    .child(Icon::new(Lucide::Plus).with_size(px(12.0)))
                    .child(add)
            })
            .into_any_element()
    }

    fn add_server(&mut self, busy: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let name = self.fields.get("name", None, true, |s| s.placeholder(tr("Name, e.g. github", "Nom, ex. github")), Self::on_field, window, cx);
        let command = self.fields.get("command", None, false, |s| s.placeholder(tr("Command, e.g. npx", "Commande, ex. npx")), Self::on_field, window, cx);
        let sse = self.draft.transport == McpTransport::Sse;
        let url = self.fields.get("url", None, false, |s| s.placeholder(tr("https://example.dev/mcp", "https://exemple.dev/mcp")), Self::on_field, window, cx);
        url.update(cx, |s, cx| s.set_placeholder(if sse { tr("https://example.dev/sse", "https://exemple.dev/sse") } else { tr("https://example.dev/mcp", "https://exemple.dev/mcp") }, window, cx));
        if self.args.is_none() {
            self.new_args(None, window, cx);
        }
        let stdio = self.draft.transport == McpTransport::Stdio;
        let orcharness = self.store.read(cx).rpc_protocol == Some(4);
        let hold = self.catalog_hold(cx);
        let ready = self.ready(cx) && hold.is_empty();
        let t = *cx.tokens();
        // Repris du catalogue : la portée et ce qui retient encore l'ajout.
        let origin = self.from_catalog.map(|entry| {
            let file = self.store.read(cx).mcp.settings.as_ref().map(|s| s.file.clone());
            div()
                .id("mcp-add-origin")
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(note(tr_format!("From the catalog: {} (rev. {})", "Depuis le catalogue : {} (rév. {})", entry.id, entry.revision), cx))
                .children(scope_lines(file.as_deref()).into_iter().map(|l| note(l, cx)))
                .children(hold.iter().enumerate().map(|(i, h)| {
                    div()
                        .id(SharedString::from(format!("mcp-add-hold-{i}")))
                        .role(gpui_kit::Role::Label)
                        .aria_label(h.clone())
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(t.diag_warning)
                        .child(h.clone())
                }))
        });
        let on_transport = cx.listener(|this, v: &McpTransport, _, cx| {
            this.draft.transport = *v;
            cx.notify();
        });
        let esc = cx.entity().downgrade();
        let env_pairs = self.pairs(true, window, cx);
        let header_pairs = self.pairs(false, window, cx);
        let args = self.args.as_ref().map(|(a, _)| mono_area(a, cx));
        // Les deux blocs restent montés : changer de transport ne perd pas les valeurs saisies.
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .px(px(14.0))
            .py(px(12.0))
            .on_key_down(on_escape(move |w, cx| {
                let _ = esc.update(cx, |this, cx| this.close(w, cx));
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(12.0))
                    .gap_y(px(8.0))
                    .child(mono_field(&name, window, cx).w(px(192.0)))
                    .child(segmented(
                        "agents-mcp-add",
                        &self.draft.transport,
                        transports().iter().map(|(v, l)| (*v, SharedString::from(*l))).collect(),
                        move |v, w, cx| on_transport(&v, w, cx),
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .when(!stdio, |d| d.hidden())
                    .child(mono_field(&command, window, cx))
                    .children(args)
                    .child(env_pairs),
            )
            .child(div().flex().flex_col().gap(px(12.0)).when(stdio, |d| d.hidden()).child(mono_field(&url, window, cx)).child(header_pairs))
            .children(origin)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        note(
                            div()
                                .flex()
                                .flex_wrap()
                                .child(tr("Use ", "Écris "))
                                .child(div().text_role(roles::MONO_CAPTION, cx).child(if orcharness { tr("{env:NAME}", "{env:NOM}") } else { tr("${NAME}", "${NOM}") }))
                                .child(tr(
                                    " to read an environment variable when a session starts. Plain text values stay in the file.",
                                    " pour lire une variable à l’ouverture de la session. Une valeur en clair reste dans le fichier.",
                                )),
                            cx,
                        )
                        .mr_auto()
                        .flex_1(),
                    )
                    .child(Button::new("mcp-add-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, w, cx| this.close(w, cx))))
                    .child(
                        Button::new("mcp-add-do")
                            .tone(Tone::Raised)
                            .label(tr("Add", "Ajouter"))
                            .disabled(busy || !ready)
                            .on_click(cx.listener(|this, _, w, cx| this.submit(w, cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for McpPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let slot = self.store.read(cx).mcp.clone();
        let busy = slot.op.is_some();

        let aside = slot.settings.as_ref().map(|_| {
            refresh_button("mcp-reload", tr("Refresh servers", "Relire les serveurs"), slot.loading, slot.loading || busy, cx.listener(Self::reload), cx)
        });

        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(settings) = &slot.settings {
            if let Some(e) = &settings.error {
                rows.push(
                    row()
                        .text_color(t.diag_error)
                        .child(selectable("mcp-file-error", &tr_format!(
                            "Could not read the file: {e}. Nothing was loaded or overwritten.",
                            "Fichier illisible : {e}. Rien n'en est chargé, rien n'est écrit par-dessus."), cx))
                        .into_any_element(),
                );
            }
            if let Some(e) = &slot.error {
                rows.push(failed("mcp-refetch", tr("Refresh failed", "Relecture en échec"), e, cx.listener(Self::reload), cx));
            }
        }
        match &slot.settings {
            None => rows.push(match &slot.error {
                Some(e) => failed("mcp-retry", tr("Could not load servers", "Serveurs illisibles"), e, cx.listener(Self::reload), cx),
                None => pending(tr("Loading servers…", "Lecture des serveurs…"), cx),
            }),
            Some(settings) if settings.servers.is_empty() && !self.adding => rows.push(pending(tr("No servers in this file.", "Aucun serveur dans ce fichier."), cx)),
            Some(settings) => {
                for s in &settings.servers {
                    rows.push(self.user_server(s, slot.op.as_ref(), slot.probes.get(&s.name), cx));
                }
            }
        }
        if slot.settings.is_some() {
            if self.adding {
                rows.push(self.add_server(busy, window, cx));
            } else {
                rows.push(add_row(
                    "mcp-add",
                    tr("Add server", "Ajouter un serveur"),
                    busy,
                    cx.listener(|this, _, _, cx| {
                        this.adding = true;
                        cx.notify();
                    }),
                    cx,
                ));
            }
        }

        let file_aside = slot.settings.as_ref().map(|s| {
            let file: SharedString = s.file.clone().into();
            div()
                .id("mcp-file")
                .text_role(roles::MONO_CAPTION, cx)
                .truncate()
                .child(file.clone())
                .tooltip(move |w, cx| tooltip(file.clone(), w, cx))
                .into_any_element()
        });

        let projects: Vec<AnyElement> = slot.settings.as_ref().map(|s| s.projects.iter().map(|p| self.project(p, cx)).collect()).unwrap_or_default();
        let catalog = slot.settings.as_ref().map(|_| self.catalog_section(cx));
        let sessions = self.sessions_section(window, cx);

        div()
            .child(page_head(
                tr("MCP servers", "Serveurs MCP"),
                tr(
                    "Sessions can use tools from these servers according to their permissions. Changes apply to new sessions.",
                    "Les sessions utilisent les outils de ces serveurs selon leurs autorisations. Les changements s’appliquent aux prochaines sessions.",
                ),
                aside,
                cx,
            ))
            .children(action_error("mcp-error", slot.action_error.as_deref(), cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.dismiss_mcp_error(cx))), cx))
            .child(section("agents-mcp-user", tr("My servers", "Les miens"), file_aside, true, group(rows, cx), cx))
            .children(catalog)
            .when(!projects.is_empty(), |d| {
                d.child(section(
                    "agents-mcp-projects",
                    tr("Projects", "Projets"),
                    Some(div().child(tr("read-only. Servers never run from Settings", "lecture seule : jamais lancés depuis les réglages")).into_any_element()),
                    false,
                    div().flex().flex_col().gap(px(12.0)).children(projects),
                    cx,
                ))
            })
            .child(sessions)
            .child(self.control.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::{McpProbe, McpTool};

    fn server() -> McpServerView {
        McpServerView {
            name: "github".into(),
            source: "user".into(),
            transport: "stdio".into(),
            target: "npx -y …".into(),
            network: false,
            disabled: false,
            headers: vec![],
            env: vec!["GITHUB_TOKEN".into()],
            variables: vec![],
            missing: vec![],
            error: None,
        }
    }

    #[test]
    fn noms_jamais_valeurs() {
        let mut s = server();
        assert_eq!(names_line(&s), Some(("Variables", "GITHUB_TOKEN".to_string())));
        s.env.clear();
        s.headers = vec!["Authorization".into()];
        assert_eq!(names_line(&s), Some(("Headers", "Authorization".to_string())));
        s.headers.clear();
        assert_eq!(names_line(&s), None);
        assert_eq!(missing_line(&["A".into()]).as_deref(), Some("Missing on this machine: A"));
        assert_eq!(missing_line(&["A".into(), "B".into()]).as_deref(), Some("Missing on this machine: A, B"));
        assert_eq!(missing_line(&[]), None);
    }

    /// DEV-INS-14 : l'ancienne clé se lit, sans promettre un réseau sortant.
    #[test]
    fn ancienne_cle_reseau_sans_droit_annonce() {
        assert!(network_title(Some(2)).contains("declared for this stdio server"));
        let title = network_title(Some(4));
        assert!(title.contains("termorcharness.network") && title.contains("does not grant network access"), "{title}");
        assert!(!title.contains("with outbound network access"), "{title}");
    }

    /// US42 : la page des serveurs consommés porte, à part, la section « Contrôler Inser » ;
    /// rendue dans les deux langues, sans `Core` elle dit son indisponibilité.
    #[gpui_kit::test]
    fn page_avec_section_controler_inser(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;
        let _store = crate::test_support::fresh(cx);
        let (window, page) = cx.update(|cx| gpui_kit::open_window(gpui_kit::WindowOptions::default(), cx, |w, cx| cx.new(|cx| McpPage::new(w, cx))).unwrap());
        cx.update_window(window, |_, w, cx| {
            for lang in inser_core::i18n::Language::ALL {
                inser_core::i18n::with_language(lang, || w.render_frame(cx));
            }
            // Pas de `Core` dans ce test : la section montée le sait et ne propose rien.
            let control = page.read(cx).control.clone();
            assert!(!control.read(cx).available());
        })
        .unwrap();
    }

    #[test]
    fn ligne_du_test() {
        assert_eq!(probe_text(&ProbeSlot::Running), ProbeText::Running);
        assert_eq!(probe_text(&ProbeSlot::Error("non".into())), ProbeText::Failed("Test rejected: non".into()));
        let down = McpProbe { name: "github".into(), tools: vec![], error: Some("délai".into()) };
        assert_eq!(probe_text(&ProbeSlot::Done(down)), ProbeText::Failed("Unreachable: délai".into()));
        let up = McpProbe { name: "github".into(), tools: vec![McpTool { name: "search".into(), description: "Cherche".into() }], error: None };
        match probe_text(&ProbeSlot::Done(up)) {
            ProbeText::Tools { summary, detail } => {
                assert_eq!(summary, "1 tool: search");
                assert_eq!(detail, "search: Cherche");
            }
            other => panic!("{other:?}"),
        }
    }
}
