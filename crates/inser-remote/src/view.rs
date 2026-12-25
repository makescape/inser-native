//! Vue « Remote SSH » du panneau latéral (features/remote/RemoteView.tsx) : saisie
//! `utilisateur@hôte:port`, hôtes récents et hôtes de `~/.ssh/config`. L'état d'une connexion
//! (en cours, ouverte, perdue) et ses actions se lisent sur la ligne de l'hôte, sans rien déplacer ;
//! une section « Connexions » reçoit celles dont l'hôte n'est pas dans la configuration.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::{Icon, Sizable};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, canvas, div, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_core::backend::ssh::config::HostEntry;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::Lucide;
use inser_ui::workspace::WorkspaceHandle;
use inser_ui::vscode::{self, Codicon};

use crate::model::{self, Connection, MachineState, OpenMode, Pending, Recent, Target};
use crate::store::{Remote, RemoteHandle};
use crate::ui::{list_row, row_action, tooltip};

pub struct RemoteView {
    manual: Entity<InputState>,
    last_paint: Rc<Cell<Option<Instant>>>,
    _subs: Vec<Subscription>,
}

/// Workspace ouvert mais vide : un hôte choisi ici ajoute son dossier au workspace (qui garde
/// son nom) au lieu de le remplacer.
fn empty_workspace_mode(cx: &App) -> OpenMode {
    let ws = WorkspaceHandle::get(cx).read(cx);
    if ws.id.is_some() && ws.folders.is_empty() { OpenMode::Add } else { OpenMode::Replace }
}

fn with_remote(cx: &mut App, f: impl FnOnce(&mut Remote, &mut Context<Remote>)) {
    RemoteHandle::get(cx).update(cx, f);
}

/// Un hôte et où il en est.
struct Host<'a> {
    id: SharedString,
    name: String,
    /// `utilisateur@hôte:port`.
    address: String,
    /// Cible et dernier dossier ouvert, pour s'y connecter.
    target: Target,
    root: Option<String>,
    /// Directives de la configuration qu'inser ne sait pas suivre : l'hôte est inerte.
    unsupported: &'a [String],
    /// Alias de `~/.ssh/config`, que l'on peut retirer de la liste.
    listed: bool,
    pending: Option<&'a Pending>,
    connection: Option<&'a Connection>,
}

/// Le bouton qui abandonne une connexion en cours.
fn cancel_action(pending: &Pending, cx: &App) -> AnyElement {
    let key = pending.key.clone();
    let label = tr_format!("Cancel connection to {}", "Annuler la connexion à {}", pending.label);
    row_action(SharedString::from(format!("cancel-{key}")), Codicon::Close, label, cx, move |_, _, cx| {
        with_remote(cx, |r, cx| r.cancel_connect(&key, cx))
    })
}

impl RemoteView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::dialogs::ensure_host(window, cx);
        let manual = cx.new(|cx| InputState::new(window, cx).placeholder(tr("user@host:port", "utilisateur@hôte:port")));
        let remote = RemoteHandle::get(cx);
        let workspace = WorkspaceHandle::get(cx);
        let subs = vec![
            cx.observe(&remote, |_, _, cx| cx.notify()),
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.subscribe_in(&manual, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.submit(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        with_remote(cx, |r, cx| r.loaded_hosts(cx));
        Self { manual, last_paint: Rc::default(), _subs: subs }
    }

    /// Focalise le champ `utilisateur@hôte:port` (la coquille l'appelle quand la vue Remote
    /// est montrée, comme Ctrl+Maj+G focalise le message de commit).
    pub fn focus_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.manual.update(cx, |s, cx| s.focus(window, cx));
    }

    fn submit(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let value = self.manual.read(cx).value().trim().to_string();
        if value.is_empty() {
            return;
        }
        let mode = empty_workspace_mode(cx);
        with_remote(cx, |r, cx| r.connect(Target::host(value.clone()), value, None, mode, cx));
    }

    /// La ligne d'un hôte, puis les dossiers du workspace ouverts dessus.
    fn render_host(host: Host, mode: OpenMode, cx: &App) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let state = model::host_state(host.connection.map(|c| c.status), host.pending.is_some());
        let waiting = state.is_some_and(MachineState::is_waiting);
        let blocked = !host.unsupported.is_empty();
        let ws = WorkspaceHandle::get(cx).read(cx);

        let mut actions: Vec<AnyElement> = Vec::new();
        if let (true, Some(pending)) = (waiting, host.pending) {
            actions.push(cancel_action(pending, cx));
        } else if let Some(c) = host.connection.filter(|_| !waiting) {
            let id = |name: &str| SharedString::from(format!("{name}-{}", c.session));
            if state == Some(MachineState::Lost) {
                let m = c.machine.clone();
                actions.push(row_action(id("reconnect"), Codicon::Refresh, tr("Reconnect", "Reconnecter"), cx, move |_, _, cx| {
                    with_remote(cx, |r, cx| r.reconnect(&m, cx))
                }));
            } else {
                let m = c.machine.clone();
                actions.push(row_action(id("other"), Codicon::FolderOpened, tr("Another folder…", "Autre dossier…"), cx, move |_, _, cx| {
                    with_remote(cx, |r, cx| r.pick_folder(&m, OpenMode::Replace, cx))
                }));
                // Un workspace ouvert, même vide (AC-1.6), accueille un dossier de plus.
                if ws.id.is_some() || !ws.folders.is_empty() {
                    let m = c.machine.clone();
                    actions.push(row_action(id("add"), Codicon::Add, tr("Add to workspace…", "Ajouter au workspace…"), cx, move |_, _, cx| {
                        with_remote(cx, |r, cx| r.pick_folder(&m, OpenMode::Add, cx))
                    }));
                }
            }
            let m = c.machine.clone();
            actions.push(row_action(id("disconnect"), Codicon::DebugDisconnect, tr("Disconnect", "Se déconnecter"), cx, move |_, _, cx| {
                with_remote(cx, |r, cx| r.disconnect(&m, cx))
            }));
        } else if host.listed && !waiting {
            let alias = host.target.host.clone();
            let label = tr_format!("Remove {}", "Supprimer {}", host.name);
            actions.push(row_action(SharedString::from(format!("delete-{}", host.id)), Codicon::Trash, label, cx, move |_, _, cx| {
                with_remote(cx, |r, cx| r.remove_host(&alias, cx))
            }));
        }

        let icon = match state {
            _ if waiting => vscode::spinner(16.0).into_any_element(),
            Some(MachineState::Connected) => Icon::from(Codicon::VmActive).with_size(px(16.0)).text_color(t.accent).into_any_element(),
            Some(_) => Icon::new(Lucide::WifiOff).with_size(px(16.0)).text_color(t.danger).into_any_element(),
            None => Icon::from(Codicon::Vm).with_size(px(16.0)).into_any_element(),
        };
        // Une attente ou une perte se dit à la place de l'adresse, que l'info-bulle garde.
        let (detail, color) = match state {
            Some(s) if s != MachineState::Connected => (s.text().to_string(), if waiting { t.fg_muted } else { t.danger }),
            // Un hôte saisi à la main a son adresse pour nom.
            _ if host.address == host.name => (String::new(), t.fg_faint),
            _ => (host.address.clone(), t.fg_faint),
        };
        let tip = match state {
            _ if blocked => {
                tr_format!("Unsupported by Inser: {}", "{} : non pris en charge par Inser pour l'instant", host.unsupported.join(", "))
            }
            Some(s) => {
                let lost = host.connection.and_then(|c| c.lost_message.as_ref()).filter(|_| s == MachineState::Lost);
                format!("{} — {}{}", host.address, s.text(), lost.map(|m| format!("\n{m}")).unwrap_or_default())
            }
            None => tr_format!("Connect to {}", "Se connecter à {}", host.address),
        };
        let (target, name, root) = (host.target.clone(), host.name.clone(), host.root.clone());
        let lost = host.connection.filter(|_| state == Some(MachineState::Lost)).map(|c| c.machine.clone());
        let mut rows = vec![
            list_row(host.id.clone(), actions, waiting || lost.is_some(), cx)
                .role(gpui_kit::Role::Button)
                .aria_label(host.name.clone())
                .aria_description(tip.clone())
                .tooltip(tooltip(tip))
                .when(!blocked && !waiting, |d| {
                    d.cursor_pointer().on_click(move |_, _, cx| {
                        let (target, name, root) = (target.clone(), name.clone(), root.clone());
                        with_remote(cx, |r, cx| match &lost {
                            Some(machine) => r.reconnect(machine, cx),
                            None => r.connect(target, name, root, mode, cx),
                        });
                    })
                })
                .child(div().flex_none().text_color(t.fg_muted).child(icon))
                .child(div().min_w_0().truncate().text_color(if blocked { t.fg_muted } else { t.fg }).child(host.name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_size(typography::scaled(typography::size::XS, cx)).text_color(color).child(detail))
                .when_some(host.unsupported.first(), |d, directive| {
                    d.child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.0))
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .text_color(t.fg_muted)
                            .child(Icon::from(Codicon::Warning).with_size(px(14.0)))
                            .child(directive.clone()),
                    )
                })
                .into_any_element(),
        ];
        let folders = ws.folders.iter().filter(|f| host.connection.is_some_and(|c| c.machine == f.root.machine));
        rows.extend(folders.map(|f| {
            div()
                .id(SharedString::from(format!("folder-{}", f.id)))
                .role(gpui_kit::Role::Label)
                .aria_label(f.root.path.clone())
                .mx(px(4.0))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.0))
                .h(px(vscode::ROW))
                .min_w_0()
                // Sous le nom de l'hôte : après son icône.
                .pl(px(30.0))
                .pr(px(8.0))
                .tooltip(tooltip(f.root.path.clone()))
                .child(div().flex_none().text_color(t.fg_muted).child(Icon::from(Codicon::Folder).with_size(px(16.0))))
                .child(div().min_w_0().truncate().child(f.name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(f.root.path.clone()))
                .into_any_element()
        }));
        rows
    }

    fn render_manual(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let empty = self.manual.read(cx).value().trim().is_empty();
        let entity = cx.entity().downgrade();
        let connect_tip = tr("Connect (Enter)", "Se connecter (Entrée)");
        div()
            .flex_none()
            .px(px(12.0))
            .pt(px(6.0))
            .pb(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .h(px(26.0))
                    .pl(px(6.0))
                    .pr(px(2.0))
                    .rounded(px(vscode::RADIUS_SMALL))
                    .bg(cx.workbench().input)
                    .border_1()
                    .border_color(cx.workbench().input_border)
                    .child(div().flex_1().min_w_0().child(inser_ui::field::bare_input(&self.manual, typography::BODY, cx)))
                    .child(
                        div()
                            .id("remote-connect")
                            .role(gpui_kit::Role::Button)
                            .aria_label(connect_tip)
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(20.0))
                            .rounded(px(3.0))
                            .text_color(if empty { t.fg_faint } else { t.fg_muted })
                            .when(!empty, |d| {
                                d.cursor_pointer().hover(move |s| s.bg(t.chrome_hover).text_color(t.fg)).on_click(
                                    move |_, window, cx| {
                                        if let Some(e) = entity.upgrade() {
                                            e.update(cx, |this, cx| this.submit(window, cx));
                                        }
                                    },
                                )
                            })
                            .tooltip(tooltip(connect_tip))
                            .child(Icon::from(Codicon::ArrowRight).with_size(px(16.0))),
                    ),
            )
            .into_any_element()
    }

    fn section(id: &'static str, title: &'static str, children: Vec<AnyElement>, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        div()
            .mt(px(8.0))
            .flex()
            .flex_col()
            .child(
                div()
                    // L’identifiant historique reste stable dans les deux langues.
                    .id(id)
                    .role(gpui_kit::Role::Heading)
                    .aria_label(title.to_string())
                    .flex()
                    .items_center()
                    .h(px(vscode::PANE_HEADER))
                    .px(px(12.0))
                    .text_role(typography::SECTION_HEADER.weight(FontWeight::SEMIBOLD), cx)
                    .text_color(t.fg)
                    .child(SharedString::from(title.to_string())),
            )
            .child(div().flex().flex_col().children(children))
            .into_any_element()
    }

    fn render_recent(recent: &Recent, index: usize, pending: Option<&Pending>, mode: OpenMode, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let r = recent.clone();
        let title = match &recent.root {
            Some(root) => format!("{} — {root}", recent.target.text()),
            None => recent.target.text(),
        };
        // Nom accessible : le texte de la ligne (libellé, puis dossier).
        let name = match &recent.root {
            Some(root) => format!("{} {root}", recent.label),
            None => recent.label.clone(),
        };
        let action = match pending {
            Some(pending) => cancel_action(pending, cx),
            None => {
                let target = recent.target.clone();
                row_action(("recent-delete", index), Codicon::Trash, tr_format!("Remove {}", "Supprimer {}", recent.label), cx, move |_, _, cx| {
                    with_remote(cx, |remote, cx| remote.forget_recent(&target, cx))
                })
            }
        };
        let waiting = pending.is_some();
        let icon = if waiting { vscode::spinner(16.0).into_any_element() } else { Icon::new(Lucide::Clock).with_size(px(16.0)).into_any_element() };
        let detail = if waiting { Some(MachineState::Connecting.text().to_string()) } else { recent.root.clone() };
        list_row(format!("recent-{index}"), vec![action], waiting, cx)
            .role(gpui_kit::Role::Button)
            .aria_label(name)
            .tooltip(tooltip(title))
            .when(!waiting, |d| {
                d.cursor_pointer().on_click(move |_, _, cx| {
                    let r = r.clone();
                    with_remote(cx, |remote, cx| remote.connect(r.target, r.label, r.root, mode, cx));
                })
            })
            .child(div().flex_none().text_color(t.fg_muted).child(icon))
            .child(div().min_w_0().truncate().text_color(t.fg).child(recent.label.clone()))
            .when_some(detail, |d, detail| {
                d.child(div().flex_1().min_w_0().truncate().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(detail))
            })
            .into_any_element()
    }
}

impl Render for RemoteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        // Relu à chaque affichage (y compris à la réouverture du panneau) : la config a pu changer.
        if self.last_paint.get().is_some_and(|p| p.elapsed() > Duration::from_secs(2)) {
            self.last_paint.set(Some(Instant::now()));
            cx.defer_in(window, |_, _, cx| with_remote(cx, |r, cx| r.loaded_hosts(cx)));
        }
        let mode = empty_workspace_mode(cx);
        let remote = RemoteHandle::get(cx).read(cx);
        let connections = remote.connections.clone();
        let recents = remote.recents.clone();
        let hidden_hosts = remote.hidden_hosts.clone();
        let hosts_error = remote.hosts_error.clone();
        let hosts = remote.hosts.as_ref().map(|h| (h.hosts.clone(), h.config_path.clone(), h.warnings.clone()));
        let pending = remote.pending();

        let manual = self.render_manual(window, cx);
        let recent_rows: Vec<AnyElement> = recents
            .iter()
            .enumerate()
            .map(|(i, r)| Self::render_recent(r, i, pending.iter().find(|p| p.key == r.target.key()), mode, cx))
            .collect();
        // Relu toutes les 2 s : le filtre se refait à chaque rendu, un supprimé le reste.
        let listed: Vec<&HostEntry> = match (&hosts_error, &hosts) {
            (None, Some((list, _, _))) => model::visible_hosts(list, |h| h.alias.as_str(), &hidden_hosts),
            _ => Vec::new(),
        };
        let in_list = |alias: &str| listed.iter().any(|h| model::same_host(&h.alias, alias));
        // Ce que ni la configuration ni les récents ne montrent déjà.
        let mut other_rows: Vec<AnyElement> = Vec::new();
        for c in connections.iter().filter(|c| !in_list(&c.info.alias)) {
            let (label, address) = (model::session_label(&c.info), model::detail(&c.info.user, &c.info.host, c.info.port));
            other_rows.extend(Self::render_host(
                Host {
                    id: format!("conn-{}", c.session).into(),
                    name: if address.starts_with(&label) { address.clone() } else { label },
                    address,
                    target: c.target.clone(),
                    root: None,
                    unsupported: &[],
                    listed: false,
                    pending: model::pending_for(&pending, &c.info.alias),
                    connection: Some(c),
                },
                mode,
                cx,
            ));
        }
        for p in &pending {
            let host = &p.target.host;
            let shown = in_list(host)
                || recents.iter().any(|r| r.target.key() == p.key)
                || connections.iter().any(|c| model::same_host(&c.info.alias, host));
            if !shown {
                other_rows.extend(Self::render_host(
                    Host {
                        id: format!("pending-{}", p.key).into(),
                        name: p.label.clone(),
                        address: p.target.text(),
                        target: p.target.clone(),
                        root: None,
                        unsupported: &[],
                        listed: false,
                        pending: Some(p),
                        connection: None,
                    },
                    mode,
                    cx,
                ));
            }
        }
        let mut host_rows: Vec<AnyElement> = Vec::new();
        let note = |text: String, color| {
            div().id("hosts-note").role(gpui_kit::Role::Label).aria_label(text.clone()).px(px(12.0)).py(px(4.0)).text_color(color).child(text).into_any_element()
        };
        match (&hosts_error, &hosts) {
            (Some(e), _) => host_rows.push(note(e.clone(), t.danger)),
            (None, None) => host_rows.push(note(tr("Loading configuration…", "Lecture de la configuration…").into(), t.fg_muted)),
            (None, Some((list, config_path, _))) if list.is_empty() => host_rows.push(
                div()
                    .id("hosts-empty")
                    .role(gpui_kit::Role::Label)
                    .aria_label(tr(
                        "No hosts configured. Enter an address above or add Host blocks to your SSH configuration.",
                        "Aucun hôte déclaré. Saisissez une adresse ci-dessus, ou ajoutez des blocs Host à votre configuration SSH.",
                    ))
                    .px(px(12.0))
                    .py(px(4.0))
                    .flex()
                    .flex_wrap()
                    .text_color(t.fg_muted)
                    .tooltip(tooltip(config_path.clone()))
                    .child(tr(
                        "No hosts configured. Enter an address above or add\u{a0}",
                        "Aucun hôte déclaré. Saisissez une adresse ci-dessus, ou ajoutez des blocs\u{a0}",
                    ))
                    .child(div().text_role(typography::CODE_INLINE, cx).child("Host"))
                    .child(tr("\u{a0}blocks to your SSH configuration.", "\u{a0}à votre configuration SSH."))
                    .into_any_element(),
            ),
            (None, Some(_)) => {
                for host in &listed {
                    let user = host.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
                    let port = host.port.map(|p| format!(":{p}")).unwrap_or_default();
                    host_rows.extend(Self::render_host(
                        Host {
                            id: format!("host-{}", host.alias).into(),
                            name: host.alias.clone(),
                            address: format!("{user}{}{port}", host.host_name.as_deref().unwrap_or(&host.alias)),
                            target: Target::host(host.alias.clone()),
                            root: recents.iter().find(|r| r.target.host == host.alias).and_then(|r| r.root.clone()),
                            unsupported: &host.unsupported,
                            listed: true,
                            pending: model::pending_for(&pending, &host.alias),
                            connection: connections.iter().find(|c| model::same_host(&c.info.alias, &host.alias)),
                        },
                        mode,
                        cx,
                    ));
                }
            }
        }
        if let Some((_, _, warnings)) = &hosts {
            for (i, w) in warnings.iter().enumerate() {
                host_rows.push(
                    div()
                        .id(("hosts-warning", i))
                        .role(gpui_kit::Role::Label)
                        .aria_label(w.clone())
                        .px(px(12.0))
                        .py(px(4.0))
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .text_color(t.fg_faint)
                        .child(w.clone())
                        .into_any_element(),
                );
            }
        }
        let last_paint = self.last_paint.clone();
        div()
            .id("remote-view")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .pb(px(8.0))
            .text_role(typography::BODY, cx)
            .text_color(t.fg)
            .child(vscode::view_title("remote-title", tr("Remote Explorer", "Explorateur distant"), cx))
            .child(manual)
            .when(!other_rows.is_empty(), |d| d.child(Self::section("section-Connexions", tr("Connections", "Connexions"), other_rows, cx)))
            .when(!recent_rows.is_empty(), |d| d.child(Self::section("section-Récents", tr("Recent", "Récents"), recent_rows, cx)))
            .child(Self::section("section-Hôtes de ~/.ssh/config", tr("Hosts in ~/.ssh/config", "Hôtes de ~/.ssh/config"), host_rows, cx))
            .child(canvas(|_, _, _| {}, move |_, _, _, _| last_paint.set(Some(Instant::now()))).size_0())
    }
}
