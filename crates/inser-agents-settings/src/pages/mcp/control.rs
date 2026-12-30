//! US42 · section « Contrôler Inser » de la page MCP : le serveur de **lecture** d'Inser, à part
//! des serveurs qu'Inser consomme (« Les miens », « Projets »). Éteint au lancement ; des clients
//! nommés, chacun avec ses projets, ce qu'il peut lire et une durée ; leurs accès, leur voie
//! locale, leur retrait ; le journal local des refus. Rien n'est écrit dans un fichier.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::InputEvent;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, px,
};
use inser_agents::settings::mcp::control::{
    DurationChoice, GrantDraft, LIMIT_CHOICES, action_help, action_label, category_help, category_label, connect_command, connect_config, expiry_text,
    grant_error_text, grant_ready, grant_request, install_external, install_publisher, limit_label, read_only_note, refusal_rows, relative_note,
    revoke_question, shown_client, shown_place, right_error_text, rights_line, scope_line, status_label, usage_line,
};
use inser_core::control_mcp::ActionKind;
use inser_agents_ui::widgets::settings_ui::{
    Button, Confirm, CopyLine, Tone, form_field, group, pending, row, row_icon_button, section, tag, toggle_locked, toggle_named,
};
use inser_core::control_mcp::{Category, ClientId, ClientStatus, ClientView, ControlMcp, NAME_MAX};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, Typography as _};
use inser_ui::TokensExt as _;

use super::super::providers::{Fields, mono_field};
use crate::controls::segmented;

/// Ouvre la voie locale d'un client ; absent : pas de voie dans cette fenêtre (fixture, système
/// sans socket Unix).
pub type Opener = Rc<dyn Fn(&ClientId) -> std::io::Result<PathBuf>>;

/// Refus montrés (les plus récents ; le serveur en garde davantage, bornés).
const LOG_SHOWN: usize = 20;
/// Les durées restantes et « il y a » se rafraîchissent à ce rythme.
const REFRESH: Duration = Duration::from_secs(15);

pub struct ControlSection {
    server: Option<Arc<ControlMcp>>,
    opener: Option<Opener>,
    /// US89 · l'exécutable d'inser qui sert de pont dans la commande de la voie.
    program: Option<PathBuf>,
    /// US89 · le dossier où Inser a été lancé, nommé sous la commande d'une voie au chemin relatif.
    launch_dir: Option<PathBuf>,
    /// Le serveur d'Inser : l'instantané vient du store. Faux pour une fixture.
    live: bool,
    fields: Fields,
    adding: bool,
    form_profile: Option<String>,
    draft: GrantDraft,
    error: Option<String>,
    revoking: Option<ClientId>,
    /// US43 · le client dont les droits d'action sont ouverts.
    acting: Option<ClientId>,
    _refresh: Task<()>,
}

impl ControlSection {
    /// Le serveur d'Inser (`Core::control_mcp`) ; sans `Core` (tests de vue), la section le dit.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let core = cx.try_global::<inser_ui::core::CoreHandle>().map(|c| c.0.clone());
        let server = core.as_ref().map(|c| c.control_mcp.clone());
        #[cfg(unix)]
        let opener: Option<Opener> = core.map(|core| {
            let opener: Opener = Rc::new(move |id: &ClientId| {
                core.control_mcp.open_endpoint(id, core.runtime(), &inser_core::control_mcp::default_endpoint_dir())
            });
            opener
        });
        #[cfg(not(unix))]
        let opener: Option<Opener> = None;
        let mut this = Self::with_server(server, opener, window, cx);
        // Le serveur d'Inser lit le store, réduit (`install_publisher`).
        this.live = true;
        this.publish(cx);
        this
    }

    /// Une section branchée sur `server`, qui garde l'instantané qu'il a déjà (fixture : données
    /// et horloge synthétiques).
    pub fn with_server(server: Option<Arc<ControlMcp>>, opener: Option<Opener>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let refresh = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self {
            server,
            opener,
            program: inser_core::control_mcp::bridge_program(),
            launch_dir: inser_core::control_mcp::launch_dir(),
            live: false,
            fields: Fields::new(),
            adding: false,
            form_profile: None,
            draft: GrantDraft::new(),
            error: None,
            revoking: None,
            acting: None,
            _refresh: refresh,
        }
    }

    /// Un serveur est branché (sinon la section le dit et ne propose rien).
    pub fn available(&self) -> bool {
        self.server.is_some()
    }

    /// Republie l'état courant du store (serveur d'Inser seulement).
    fn publish(&self, cx: &mut Context<Self>) {
        if let (true, Some(server)) = (self.live, &self.server) {
            install_publisher(server.clone(), cx);
            install_external(server.clone(), cx);
        }
    }

    /// US43 · ouvre ou ferme les droits d'action d'un client.
    pub fn toggle_rights(&mut self, id: &ClientId, cx: &mut Context<Self>) {
        self.acting = if self.acting.as_ref() == Some(id) { None } else { Some(id.clone()) };
        cx.notify();
    }

    /// US43 · accorde (`Some(plafond)`) ou retire (`None`) un droit d'action. Ce qui attend sous
    /// l'ancien droit est refusé par le serveur.
    pub fn set_right(&mut self, id: &ClientId, project: &str, action: ActionKind, limit: Option<u32>, cx: &mut Context<Self>) {
        if let Some(server) = &self.server {
            self.error = server.set_action_right(id, project, action, limit).err().map(|e| right_error_text(e).to_string());
        }
        cx.notify();
    }

    /// US43 · la grille des droits d'un client : un interrupteur par projet lu et action,
    /// éteint au départ, et son plafond.
    fn rights_editor(&self, server: &ControlMcp, c: &ClientView, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let key = c.id.as_str().to_string();
        let projects = server.projects();
        let mut blocks: Vec<AnyElement> = Vec::new();
        for (pi, project) in c.projects.iter().enumerate() {
            let name = projects.iter().find(|p| &p.key == project).map(|p| shown_place(&p.label)).unwrap_or_else(|| tr("removed project", "projet retiré").into());
            let mut rows: Vec<AnyElement> = Vec::new();
            for action in ActionKind::ALL {
                let right = c.rights.iter().find(|r| &r.project == project && r.action == action);
                let on = right.is_some();
                let (id, p) = (c.id.clone(), project.clone());
                let flip = cx.listener(move |this, v: &bool, _, cx| this.set_right(&id, &p, action, v.then_some(LIMIT_CHOICES[0]), cx));
                let toggle_label = SharedString::from(tr_format!("{} in {name}", "{} dans {name}", action_label(action)));
                let mut line = div()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .child(toggle_named(
                        SharedString::from(format!("control-{key}-right-{pi}-{}", action.tool())),
                        toggle_label,
                        on,
                        false,
                        None,
                        move |v, w, cx| flip(&v, w, cx),
                        cx,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_baseline()
                                    .gap_x(px(8.0))
                                    .text_color(t.fg_soft)
                                    .child(action_label(action))
                                    .when_some(right, |d, r| {
                                        d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(format!("{}/{}", r.used, r.limit)))
                                    }),
                            )
                            .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(action_help(action))),
                    );
                if let Some(r) = right {
                    let (id, p) = (c.id.clone(), project.clone());
                    let pick = cx.listener(move |this, v: &u32, _, cx| this.set_right(&id, &p, action, Some(*v), cx));
                    line = line.child(div().flex_none().child(segmented(
                        SharedString::from(format!("control-{key}-limit-{pi}-{}", action.tool())),
                        &r.limit,
                        LIMIT_CHOICES.iter().map(|n| (*n, SharedString::from(limit_label(*n)))).collect(),
                        move |v, w, cx| pick(&v, w, cx),
                        cx,
                    )));
                }
                rows.push(line.into_any_element());
            }
            blocks.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(name))
                    .children(rows)
                    .into_any_element(),
            );
        }
        div()
            .id(SharedString::from(format!("control-{key}-rights")))
            .px(px(14.0))
            .pb(px(10.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr(
                "Choose which actions the client may request. Changing a permission cancels its pending requests.",
                "Choisis ce que le client peut demander. Modifier un droit annule les demandes associées en attente.",
            )))
            .children(blocks)
            .into_any_element()
    }

    fn on_field(&mut self, key: &str, ev: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            InputEvent::Change => {
                self.fields.cap(key, NAME_MAX, window, cx);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => self.submit(window, cx),
            _ => {}
        }
    }

    fn current_draft(&self, cx: &App) -> GrantDraft {
        GrantDraft { name: self.fields.value("control-name", cx), ..self.draft.clone() }
    }

    pub fn set_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(server) = &self.server {
            server.set_enabled(on);
        }
        // Allumé : l'état courant part aussitôt.
        self.publish(cx);
        cx.notify();
    }

    pub fn start_adding(&mut self, cx: &mut Context<Self>) {
        // Les projets proposés sont ceux d'Inser à cet instant.
        self.publish(cx);
        self.form_profile = self.live.then(|| inser_agents::store::AgentsStore::global(cx).read(cx).draft_profile());
        self.adding = true;
        self.error = None;
        self.draft = GrantDraft::new();
        cx.notify();
    }

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = false;
        self.form_profile = None;
        self.draft = GrantDraft::new();
        self.fields.drop_prefix("control-", window, cx);
        cx.notify();
    }

    pub fn toggle_project(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.draft.projects.remove(key) {
            self.draft.projects.insert(key.to_string());
        }
        cx.notify();
    }

    /// Autorise le client du formulaire ; une erreur reste affichée, le formulaire ouvert.
    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = self.server.clone() else { return };
        if self.form_profile.as_ref().is_some_and(|profile| {
            inser_agents::store::AgentsStore::global(cx).read(cx).draft_profile() != *profile
        }) {
            self.close_form(window, cx);
            self.error = Some(tr("Profile changed. Select projects again.", "Profil modifié. Choisis à nouveau les projets.").into());
            return;
        }
        let draft = self.current_draft(cx);
        if !grant_ready(&draft) {
            return;
        }
        match server.grant(grant_request(&draft)) {
            Ok(_) => {
                self.error = None;
                self.close_form(window, cx);
            }
            Err(e) => {
                self.error = Some(grant_error_text(e).into());
                cx.notify();
            }
        }
    }

    pub fn open_channel(&mut self, id: &ClientId, cx: &mut Context<Self>) {
        let Some(open) = self.opener.clone() else { return };
        match open(id) {
            Ok(_) => self.error = None,
            Err(e) => self.error = Some(tr_format!("Could not open the local channel: {e}", "Voie locale impossible à ouvrir : {e}")),
        }
        cx.notify();
    }

    pub fn ask_revoke(&mut self, id: ClientId, cx: &mut Context<Self>) {
        self.revoking = Some(id);
        cx.notify();
    }

    /// Retire le client : ses lectures et pages en cours sont refusées, les sessions continuent.
    pub fn revoke(&mut self, id: &ClientId, cx: &mut Context<Self>) {
        if let Some(server) = &self.server {
            server.revoke(id);
        }
        self.revoking = None;
        cx.notify();
    }

    // ---------- rendu ----------

    fn server_row(&self, server: &ControlMcp, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let on = server.enabled();
        let title = tr("Local MCP server", "Serveur MCP local");
        let toggle = cx.listener(|this, on: &bool, _, cx| this.set_enabled(*on, cx));
        row()
            .items_start()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(title))
                    .child(div().mt(px(2.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(read_only_note())),
            )
            .child(div().flex_none().self_center().child(match inser_agents::store::AgentsStore::global(cx).read(cx).remote_lock() {
                Some(why) => toggle_locked("control-mcp-on", title, on, &why),
                None => toggle_named(
                "control-mcp-on",
                title,
                on,
                false,
                Some(if on { tr("On: authorized clients can read", "Allumé : les clients autorisés peuvent lire") } else { tr("Off: no client can read", "Éteint : aucun client ne peut lire") }.into()),
                move |on, w, cx| toggle(&on, w, cx),
                cx,
                ),
            }))
            .into_any_element()
    }

    fn client_row(&self, server: &ControlMcp, c: &ClientView, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let key = c.id.as_str().to_string();
        let projects = server.projects();
        let label = |k: &str| projects.iter().find(|p| p.key == k).map(|p| shown_place(&p.label)).unwrap_or_else(|| tr("removed project", "projet retiré").into());
        let can_open = self.opener.is_some() && server.enabled() && c.status == ClientStatus::Active && c.endpoint.is_none();
        let open_title = if self.opener.is_none() {
            tr("No local channel in this window", "Aucune voie locale dans cette fenêtre")
        } else if !server.enabled() {
            tr("Turn the server on first", "Allume d’abord le serveur")
        } else {
            tr("Create the local channel this client connects to", "Créer la voie locale à laquelle ce client se connecte")
        };
        let (open_id, revoke_id, rights_id) = (c.id.clone(), c.id.clone(), c.id.clone());
        let rights_open = self.acting.as_ref() == Some(&c.id);
        let name = shown_client(&c.name);
        let left = div()
            .min_w_0()
            .flex_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap_x(px(8.0))
                    .child(div().min_w_0().truncate().text_color(t.fg).child(name.clone()))
                    .child(tag(status_label(c), cx))
                    .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(expiry_text(c.expires_at_ms, now))),
            )
            .child(div().mt(px(2.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(scope_line(c, label)))
            .when(!rights_open, |d| d.child(div().mt(px(1.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(rights_line(c, label))))
            .child(div().mt(px(1.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(usage_line(c, now)));
        let right = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .when(c.endpoint.is_none(), |d| {
                d.child(
                    Button::new(SharedString::from(format!("control-{key}-open")))
                        .icon(Lucide::Plug)
                        .label(tr("Open channel", "Ouvrir la voie"))
                        .title(open_title)
                        .disabled(!can_open)
                        .on_click(cx.listener(move |this, _, _, cx| this.open_channel(&open_id, cx))),
                )
            })
            .child(
                Button::new(SharedString::from(format!("control-{key}-actions")))
                    .tone(Tone::Ghost)
                    .icon(if rights_open { Lucide::ChevronUp } else { Lucide::ChevronDown })
                    .label(tr("Actions", "Actions"))
                    .title(tr("Choose which actions this client may propose, per project", "Choisir les actions que ce client peut proposer, par projet"))
                    .disabled(c.status != ClientStatus::Active)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_rights(&rights_id, cx))),
            )
            .child(row_icon_button(
                SharedString::from(format!("control-{key}-revoke")),
                Lucide::ShieldOff,
                tr_format!("Revoke {name}", "Retirer {name}"),
                false,
                cx.listener(move |this, _, _, cx| this.ask_revoke(revoke_id.clone(), cx)),
                cx,
            ));
        let confirm = (self.revoking.as_ref() == Some(&c.id)).then(|| {
            let (keep, gone) = (c.id.clone(), c.id.clone());
            let weak = cx.entity().downgrade();
            Confirm::new(&format!("control-{key}-revoke"), revoke_question(&c.name), tr("Revoke", "Retirer"))
                .icon(Lucide::ShieldOff)
                .focus_action(true)
                .on_cancel(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        if this.revoking.as_ref() == Some(&keep) {
                            this.revoking = None;
                        }
                        cx.notify();
                    });
                })
                .on_confirm(cx.listener(move |this, _, _, cx| this.revoke(&gone, cx)))
        });
        div()
            .child(row().items_start().child(left).child(right))
            .children(confirm)
            .when(rights_open && c.status == ClientStatus::Active, |d| d.child(self.rights_editor(server, c, cx)))
            .when_some(c.endpoint.as_ref(), |d, path| d.child(channel_block(&key, self.program.as_deref(), self.launch_dir.as_deref(), path, cx)))
            .into_any_element()
    }

    fn form(&mut self, server: &ControlMcp, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let name = self.fields.get("control-name", None, true, |s| s.placeholder(tr("Name, e.g. Desktop assistant", "Nom, ex. Assistant de bureau")), Self::on_field, window, cx);
        let ready = grant_ready(&self.current_draft(cx));
        let projects = server.projects();
        let project_toggles: Vec<AnyElement> = projects
            .iter()
            .map(|p| {
                let key = p.key.clone();
                let on = self.draft.projects.contains(&key);
                let full: SharedString = shown_place(&p.key).into();
                let label = shown_place(&p.label);
                let pick = cx.listener(move |this, _: &bool, _, cx| this.toggle_project(&key, cx));
                div()
                    .id(SharedString::from(format!("control-project-{}", p.key)))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(toggle_named(SharedString::from(format!("control-project-on-{}", p.key)), label.clone(), on, false, None, move |v, w, cx| pick(&v, w, cx), cx))
                    .child(div().min_w_0().truncate().text_color(t.fg_soft).child(label))
                    .tooltip(move |w, cx| tooltip(full.clone(), w, cx))
                    .into_any_element()
            })
            .collect();
        let category = |this: &Self, c: Category, on: bool, disabled: bool, cx: &mut Context<Self>| {
            let _ = this;
            let flip = cx.listener(move |this, v: &bool, _, cx| {
                match c {
                    Category::Sessions => this.draft.sessions = *v,
                    Category::Activity => this.draft.activity = *v,
                    Category::Projects => {}
                }
                cx.notify();
            });
            div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .child(toggle_named(SharedString::from(format!("control-cat-{}", c.code())), category_label(c), on, disabled, None, move |v, w, cx| flip(&v, w, cx), cx))
                .child(
                    div()
                        .min_w_0()
                        .child(div().text_color(t.fg_soft).child(category_label(c)))
                        .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(category_help(c))),
                )
                .into_any_element()
        };
        let sessions = category(self, Category::Sessions, self.draft.sessions, false, cx);
        let activity = category(self, Category::Activity, self.draft.sessions && self.draft.activity, !self.draft.sessions, cx);
        let on_duration = cx.listener(|this, v: &DurationChoice, _, cx| {
            this.draft.duration = *v;
            cx.notify();
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .px(px(14.0))
            .py(px(12.0))
            .child(form_field(tr("Client", "Client"), None, false, mono_field(&name, window, cx).w(px(240.0)), cx))
            .child(form_field(
                tr("Projects", "Projets"),
                projects.is_empty().then(|| div().child(tr("No project known to Inser yet.", "Aucun projet connu d’Inser pour l’instant.")).into_any_element()),
                projects.is_empty(),
                div().flex().flex_col().gap(px(6.0)).children(project_toggles),
                cx,
            ))
            .child(form_field(
                tr("May read", "Peut lire"),
                Some(div().child(category_help(Category::Projects)).into_any_element()),
                false,
                div().flex().flex_col().gap(px(8.0)).child(sessions).child(activity),
                cx,
            ))
            .child(form_field(
                tr("Duration", "Durée"),
                None,
                false,
                segmented(
                    "control-duration",
                    &self.draft.duration,
                    DurationChoice::ALL.iter().map(|d| (*d, SharedString::from(d.label()))).collect(),
                    move |v, w, cx| on_duration(&v, w, cx),
                    cx,
                ),
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(Button::new("control-add-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, w, cx| this.close_form(w, cx))))
                    .child(
                        Button::new("control-add-do")
                            .tone(Tone::Raised)
                            .icon(Lucide::Eye)
                            .label(tr("Authorize reading", "Autoriser la lecture"))
                            .disabled(!ready)
                            .on_click(cx.listener(|this, _, w, cx| this.submit(w, cx))),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ControlSection {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let title = tr("Control Inser", "Contrôler Inser");
        let aside = Some(div().child(tr("Access ends when Inser closes", "Accès révoqués à la fermeture d’Inser")).into_any_element());
        let Some(server) = self.server.clone() else {
            return div().child(section("agents-mcp-control", title, aside, false, group([pending(tr("Unavailable in this window.", "Indisponible dans cette fenêtre."), cx)], cx), cx));
        };
        let now = server.now_ms();
        let mut rows = vec![self.server_row(&server, cx)];
        if let Some(e) = &self.error {
            rows.push(row().text_role(typography::DESCRIPTION, cx).text_color(t.diag_error).child(e.clone()).into_any_element());
        }
        let clients = server.clients();
        for c in &clients {
            rows.push(self.client_row(&server, c, now, cx));
        }
        if self.adding {
            rows.push(self.form(&server, window, cx));
        } else {
            rows.push(inser_agents_ui::widgets::settings_ui::add_row(
                "control-add",
                tr("Authorize a client", "Autoriser un client"),
                false,
                cx.listener(|this, _, _, cx| this.start_adding(cx)),
                cx,
            ));
        }

        let log = refusal_rows(&server.refusals(), now, LOG_SHOWN);
        let log_rows: Vec<AnyElement> = if log.is_empty() {
            vec![pending(tr("No refusals.", "Aucun refus."), cx)]
        } else {
            log.into_iter()
                .map(|r| {
                    row()
                        .gap(px(12.0))
                        .text_role(typography::DESCRIPTION, cx)
                        .child(div().w(px(96.0)).flex_none().text_color(t.fg_faint).child(r.when))
                        .child(div().w(px(140.0)).flex_none().truncate().text_color(t.fg_soft).child(r.client))
                        .child(div().min_w_0().flex_1().text_color(t.fg_muted).child(r.what))
                        .into_any_element()
                })
                .collect()
        };
        let clear = Button::new("control-log-clear")
            .tone(Tone::Ghost)
            .label(tr("Clear", "Effacer"))
            .disabled(server.refusals().is_empty())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(s) = &this.server {
                    s.clear_refusals();
                }
                cx.notify();
            }));
        div()
            .child(section("agents-mcp-control", title, aside, false, group(rows, cx), cx))
            .child(section(
                "agents-mcp-control-log",
                tr("Refusals", "Refus"),
                Some(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(tr("kept on this computer until Inser closes", "gardés sur cet ordinateur jusqu’à la fermeture d’Inser"))
                        .child(clear)
                        .into_any_element(),
                ),
                false,
                group(log_rows, cx),
                cx,
            ))
    }
}

/// Fixture de recette (coordinateur) : un serveur allumé, trois projets fictifs, deux clients
/// sur des projets disjoints, des lectures et des refus. Horloge et données synthétiques ;
/// aucune voie ouverte.
pub fn fixture_server() -> Arc<ControlMcp> {
    use inser_core::control_mcp::{ActivitySummary, ControlSnapshot, GrantDuration, GrantRequest, ProjectRecord, SessionRecord, SessionState};
    struct Fixed;
    impl inser_core::control_mcp::Clock for Fixed {
        fn now_ms(&self) -> i64 {
            1_800_000_000_000
        }
    }
    let server = Arc::new(ControlMcp::with_clock(Arc::new(Fixed), [3u8; 32]));
    let project = |k: &str| ProjectRecord { key: format!("/fixture/{k}"), label: format!("/fixture/{k}") };
    let session = |id: &str, p: &str, state| SessionRecord {
        key: id.into(),
        project: format!("/fixture/{p}"),
        state,
        updated_at_ms: Some(1_800_000_000_000 - 60_000),
        activity: ActivitySummary { pending_approvals: 1, pending_questions: 0, changed_files: Some(2) },
        turn: (state == SessionState::Running).then_some(4),
        stop_target: None,
        steerable: state == SessionState::Running,
    };
    server.publish(ControlSnapshot {
        projects: vec![project("alpha"), project("beta"), project("gamma")],
        sessions: vec![session("f-1", "alpha", SessionState::Running), session("f-2", "beta", SessionState::Waiting), session("f-3", "alpha", SessionState::Idle)],
        complete: true,
        profile: Some("fixture".into()),
    });
    server.set_enabled(true);
    let grant = |name: &str, p: &str, cats: &[Category], duration| {
        server
            .grant(GrantRequest { name: name.into(), projects: [format!("/fixture/{p}")].into(), categories: cats.iter().copied().collect(), duration })
            .expect("fixture")
    };
    let a = grant("Assistant A", "alpha", &[Category::Projects, Category::Sessions, Category::Activity], GrantDuration::Minutes(60));
    let _b = grant("Assistant B", "beta", &[Category::Projects, Category::Sessions], GrantDuration::UntilClose);
    // US43 · A peut proposer une création et un guidage dans alpha ; B ne peut que lire.
    server.set_action_right(&a, "/fixture/alpha", ActionKind::CreateSession, Some(3)).expect("fixture");
    server.set_action_right(&a, "/fixture/alpha", ActionKind::GuideTurn, Some(1)).expect("fixture");
    let mut ch = server.channel(&a);
    let _ = ch.handle_line(r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{}}"#);
    let _ = ch.handle_line(r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"list_sessions","arguments":{}}}"#);
    let _ = ch.handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"send_message","arguments":{}}}"#);
    let _ = ch.handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"list_sessions","arguments":{"project":"p_0000000000000000"}}}"#);
    server
}

/// US89 · la voie ouverte d'un client : l'exécutable d'inser en pont, sans outil externe, sous
/// deux formes, la commande pour un shell et la même pour la configuration JSON d'un client MCP.
/// Chacune porte son texte comme nom accessible, à côté de son bouton « Copier ». Voie au chemin
/// relatif (Inser lancé avec un dossier temporaire relatif, en développement) : la commande reste
/// seule, et une ligne dessous dit qu'elle ne vaut que depuis `launch_dir`, le dossier de
/// lancement d'Inser ([`relative_note`]).
fn channel_block(key: &str, program: Option<&Path>, launch_dir: Option<&Path>, path: &Path, cx: &App) -> gpui_kit::Div {
    let t = *cx.tokens();
    let command = program.and_then(|p| connect_command(p, path));
    let config = program.and_then(|p| connect_config(p, path));
    let copy = |id: String, value: String, label: &'static str| {
        div()
            .id(SharedString::from(format!("{id}-text")))
            .role(gpui_kit::Role::Label)
            .aria_label(SharedString::from(value.clone()))
            .child(CopyLine::new(SharedString::from(id), value, label))
            .test_support()
    };
    let missing = command.is_none() || config.is_none();
    let relative = if missing { None } else { relative_note(path, launch_dir) };
    div()
        .px(px(14.0))
        .pb(px(10.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(tr(
            "Keep this stdio command private to this client. Paste it in a shell or as the client's command; JSON configs take the second line.",
            "Commande stdio réservée à ce client. À coller dans un shell ou comme commande du client ; une configuration JSON prend la seconde ligne.",
        )))
        .when_some(command, |d, command| d.child(copy(format!("control-{key}-command"), command, tr("Copy command", "Copier la commande"))))
        .when_some(config, |d, config| d.child(copy(format!("control-{key}-config"), config, tr("Copy JSON config", "Copier la configuration JSON"))))
        .when_some(relative, |d, note| {
            d.child(
                div()
                    .id(SharedString::from(format!("control-{key}-relative")))
                    .role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(note.clone()))
                    .text_role(typography::DESCRIPTION, cx)
                    .text_color(t.fg_faint)
                    .child(note)
                    .test_support(),
            )
        })
        .when(missing, |d| {
            d.child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_faint).child(tr(
                "Inser's location cannot be written as a command on this computer.",
                "L’emplacement d’Inser ne peut pas s’écrire en commande sur cet ordinateur.",
            )))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, WindowOptions};
    use inser_core::i18n::{Language, with_language};

    /// La section se rend en anglais et en français, sur la fixture : deux clients, refus
    /// consignés ; autoriser un troisième client, puis le retirer, sans toucher aux autres.
    #[gpui_kit::test]
    fn section_rendue_autoriser_et_retirer(cx: &mut gpui_kit::TestAppContext) {
        let _store = crate::test_support::fresh(cx);
        let server = fixture_server();
        let (window, section) = cx.update(|cx| {
            let s = server.clone();
            gpui_kit::open_window(WindowOptions::default(), cx, move |w, cx| cx.new(|cx| ControlSection::with_server(Some(s), None, w, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            for lang in Language::ALL {
                with_language(lang, || w.render_frame(cx));
            }
            assert_eq!(server.clients().len(), 2);
            assert!(server.refusals().len() >= 2);

            // Autoriser « Assistant C » sur gamma, lecture des sessions seulement.
            section.update(cx, |s, cx| s.start_adding(cx));
            w.render_frame(cx);
            section.update(cx, |s, cx| {
                s.fields.set("control-name", "Assistant C", w, cx);
                s.toggle_project("/fixture/gamma", cx);
                s.submit(w, cx);
            });
            w.render_frame(cx);
            assert!(!section.read(cx).adding, "formulaire refermé");
            let c = server.clients().into_iter().find(|c| c.name == "Assistant C").expect("client C");
            assert_eq!(c.projects, ["/fixture/gamma"]);
            assert_eq!(c.categories, [Category::Projects, Category::Sessions]);

            // Même nom : refusé, message affiché, formulaire gardé.
            section.update(cx, |s, cx| s.start_adding(cx));
            w.render_frame(cx);
            section.update(cx, |s, cx| {
                s.fields.set("control-name", "assistant c", w, cx);
                s.toggle_project("/fixture/alpha", cx);
                s.submit(w, cx);
            });
            w.render_frame(cx);
            assert_eq!(section.read(cx).error.as_deref(), Some("A client already has this name."));
            assert!(section.read(cx).adding);

            // Retirer C : demande de confirmation, puis retrait ; A et B restent.
            section.update(cx, |s, cx| s.ask_revoke(c.id.clone(), cx));
            with_language(Language::French, || w.render_frame(cx));
            section.update(cx, |s, cx| s.revoke(&c.id, cx));
            w.render_frame(cx);
            let names: Vec<String> = server.clients().into_iter().map(|c| c.name).collect();
            assert_eq!(names, ["Assistant A", "Assistant B"]);

            // Éteindre depuis la section : plus aucune lecture possible.
            section.update(cx, |s, cx| s.set_enabled(false, cx));
            w.render_frame(cx);
            assert!(!server.enabled());
        })
        .unwrap();
    }

    /// US43 · les droits d'action se rendent en anglais et en français, un par projet et
    /// action, éteints pour un client neuf ; en accorder un, changer son plafond, le retirer.
    #[gpui_kit::test]
    fn droits_d_action_par_client_projet_action(cx: &mut gpui_kit::TestAppContext) {
        let _store = crate::test_support::fresh(cx);
        let server = fixture_server();
        let (window, section) = cx.update(|cx| {
            let s = server.clone();
            gpui_kit::open_window(WindowOptions::default(), cx, move |w, cx| cx.new(|cx| ControlSection::with_server(Some(s), None, w, cx))).unwrap()
        });
        cx.update_window(window, |_, w, cx| {
            let b = server.clients().into_iter().find(|c| c.name == "Assistant B").expect("B");
            assert!(b.rights.is_empty(), "aucun droit d'agir par défaut");
            let a = server.clients().into_iter().find(|c| c.name == "Assistant A").expect("A");
            assert_eq!(a.rights.len(), 2);
            for id in [&a.id, &b.id] {
                section.update(cx, |s, cx| s.toggle_rights(id, cx));
                for lang in Language::ALL {
                    with_language(lang, || w.render_frame(cx));
                }
            }
            // B : arrêter dans beta, plafond 3, puis retiré.
            section.update(cx, |s, cx| s.set_right(&b.id, "/fixture/beta", ActionKind::StopTurn, Some(1), cx));
            section.update(cx, |s, cx| s.set_right(&b.id, "/fixture/beta", ActionKind::StopTurn, Some(3), cx));
            w.render_frame(cx);
            let rights = server.clients().into_iter().find(|c| c.id == b.id).unwrap().rights;
            assert_eq!((rights.len(), rights[0].action, rights[0].limit), (1, ActionKind::StopTurn, 3));
            // Un projet que B ne lit pas : refusé, dit dans la section.
            section.update(cx, |s, cx| s.set_right(&b.id, "/fixture/alpha", ActionKind::CreateSession, Some(1), cx));
            assert_eq!(section.read(cx).error.as_deref(), Some("Allow reading this project first."));
            section.update(cx, |s, cx| s.set_right(&b.id, "/fixture/beta", ActionKind::StopTurn, None, cx));
            w.render_frame(cx);
            assert!(server.clients().into_iter().find(|c| c.id == b.id).unwrap().rights.is_empty());
        })
        .unwrap();
    }

    /// US89 · la voie ouverte montre la commande du pont (l'exécutable d'inser, sans outil
    /// externe) et sa forme JSON, chemins à espace et apostrophe cités ; chacune est exposée à
    /// l'accessibilité par son texte (rôle d'étiquette), en anglais et en français. Sans
    /// exécutable connu, aucune commande déformée n'est montrée.
    #[gpui_kit::test]
    fn voie_ouverte_commande_et_configuration_accessibles(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestQueryExt as _;
        struct Voie(Option<PathBuf>);
        impl Render for Voie {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                channel_block("x_1", self.0.as_deref(), Some(Path::new("/Users/dev")), Path::new("/tmp/l'a b/0123456789abcdef.sock"), cx)
            }
        }
        let _store = crate::test_support::fresh(cx);
        let program = PathBuf::from("/Users/quelqu'un/Mes apps/Inser.app/Contents/MacOS/inser");
        let (window, view) = cx.update(|cx| {
            let p = program.clone();
            gpui_kit::open_window(WindowOptions::default(), cx, move |_, cx| cx.new(|_| Voie(Some(p)))).unwrap()
        });
        let command = r"'/Users/quelqu'\''un/Mes apps/Inser.app/Contents/MacOS/inser' --control-mcp-bridge '/tmp/l'\''a b/0123456789abcdef.sock'";
        let socket = Path::new("/tmp/l'a b/0123456789abcdef.sock");
        assert_eq!(connect_command(&program, socket).as_deref(), Some(command));
        let config = connect_config(&program, socket).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&config).unwrap();
        assert_eq!(parsed, serde_json::json!({ "command": program.to_str().unwrap(), "args": ["--control-mcp-bridge", socket.to_str().unwrap()] }));
        let config = config.as_str();
        cx.update_window(window, |_, w, cx| {
            for lang in Language::ALL {
                with_language(lang, || w.render_frame(cx));
                assert_eq!(w.find_by_label(command).role(), Some(gpui_kit::Role::Label), "{lang:?}");
                assert_eq!(w.find_by_label(config).role(), Some(gpui_kit::Role::Label), "{lang:?}");
            }
            view.update(cx, |v, _| v.0 = None);
            w.render_frame(cx);
            assert!(w.try_find_by_label(command).is_none() && w.try_find_by_label(config).is_none());
        })
        .unwrap();
    }

    /// US89 · voie au chemin relatif (dossier temporaire relatif, en développement) : la commande
    /// reste seule (ni `cd` ni `exec`) et une ligne dessous dit qu'elle ne vaut que depuis le
    /// dossier de lancement d'Inser, nommé s'il est connu, sans nom s'il est inconnu, relatif ou
    /// non UTF-8, en anglais et en français. Voie absolue : aucune ligne de plus.
    #[gpui_kit::test]
    fn voie_relative_dite_sous_la_commande(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::test::TestQueryExt as _;
        use inser_core::i18n::Language::{English as En, French as Fr};
        struct Voie(PathBuf, Option<PathBuf>);
        impl Render for Voie {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                channel_block("x_1", Some(Path::new("/opt/inser")), self.1.as_deref(), &self.0, cx)
            }
        }
        let _store = crate::test_support::fresh(cx);
        let socket = PathBuf::from("./tmp/inser-control/0123456789abcdef.sock");
        let home = PathBuf::from("/Users/quelqu'un/dev profond/inser");
        let (window, view) = cx.update(|cx| {
            let (s, h) = (socket.clone(), home.clone());
            gpui_kit::open_window(WindowOptions::default(), cx, move |_, cx| cx.new(|_| Voie(s, Some(h)))).unwrap()
        });
        let command = connect_command(Path::new("/opt/inser"), &socket).unwrap();
        assert_eq!(command, "/opt/inser --control-mcp-bridge ./tmp/inser-control/0123456789abcdef.sock");
        assert!(!command.contains("cd ") && !command.contains("exec") && !command.contains('('), "{command}");
        let known = |lang| with_language(lang, || relative_note(&socket, Some(&home)).unwrap());
        assert_eq!(known(En), "This channel path is relative: the command and the JSON config work only when started from the folder Inser was started from, /Users/quelqu'un/dev profond/inser.");
        assert_eq!(known(Fr), "Le chemin de cette voie est relatif : la commande et la configuration JSON ne marchent que lancées depuis le dossier où Inser a été lancé, /Users/quelqu'un/dev profond/inser.");
        let unknown = |lang| with_language(lang, || relative_note(&socket, None).unwrap());
        assert_eq!(unknown(En), "This channel path is relative: the command and the JSON config work only when started from the folder Inser was started from, which Inser cannot name here.");
        assert_eq!(unknown(Fr), "Le chemin de cette voie est relatif : la commande et la configuration JSON ne marchent que lancées depuis le dossier où Inser a été lancé, qu’Inser ne peut pas nommer ici.");
        // Un dossier relatif n'est pas nommé : la ligne n'affirme rien qu'elle ne sait pas.
        assert_eq!(with_language(En, || relative_note(&socket, Some(Path::new("dev")))), Some(unknown(En)));
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt as _;
            let odd = Path::new(std::ffi::OsStr::from_bytes(b"/Users/d\xe9v"));
            assert_eq!(with_language(Fr, || relative_note(&socket, Some(odd))), Some(unknown(Fr)));
        }
        for note in [known(En), known(Fr), unknown(En), unknown(Fr)] {
            assert!(!note.contains("goes there") && !note.contains("s’y rend"), "{note}");
        }
        let absolute = PathBuf::from("/tmp/inser-control/0123456789abcdef.sock");
        assert_eq!(relative_note(&absolute, Some(&home)), None);
        assert_eq!(relative_note(&absolute, None), None);
        let all = [known(En), known(Fr), unknown(En), unknown(Fr)];
        let shown = |w: &mut Window| all.iter().filter(|n| w.try_find_by_label(n.as_str()).is_some()).cloned().collect::<Vec<_>>();
        cx.update_window(window, |_, w, cx| {
            for lang in [En, Fr] {
                with_language(lang, || w.render_frame(cx));
                assert_eq!(w.find_by_label(&known(lang)).role(), Some(gpui_kit::Role::Label), "{lang:?}");
                assert_eq!(w.find_by_label(command.as_str()).role(), Some(gpui_kit::Role::Label), "{lang:?}");
                assert_eq!(shown(w), [known(lang)], "{lang:?}");
            }
            view.update(cx, |v, _| v.1 = None);
            for lang in [En, Fr] {
                with_language(lang, || w.render_frame(cx));
                assert_eq!(shown(w), [unknown(lang)], "{lang:?}");
            }
            view.update(cx, |v, _| *v = Voie(absolute.clone(), Some(home.clone())));
            for lang in [En, Fr] {
                with_language(lang, || w.render_frame(cx));
                assert!(shown(w).is_empty(), "{lang:?}");
                assert!(w.find_by_label("/opt/inser --control-mcp-bridge /tmp/inser-control/0123456789abcdef.sock").role().is_some());
            }
        })
        .unwrap();
    }

    /// Sans `Core` ni serveur, la section le dit et ne propose rien.
    #[gpui_kit::test]
    fn section_sans_serveur(cx: &mut gpui_kit::TestAppContext) {
        let _store = crate::test_support::fresh(cx);
        let (window, section) =
            cx.update(|cx| gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| cx.new(|cx| ControlSection::new(w, cx))).unwrap());
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(section.read(cx).server.is_none());
            section.update(cx, |s, cx| s.submit(w, cx));
        })
        .unwrap();
    }
}
