//! Vue « Remote SSH » du panneau latéral (features/remote/RemoteView.tsx) : connexions en
//! cours, saisie `utilisateur@hôte:port`, hôtes récents et hôtes de `~/.ssh/config`.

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
use inser_ui::appearance::FONT_SANS;
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::Lucide;
use inser_ui::workspace::WorkspaceHandle;

use crate::model::{self, ConnStatus, Connection, OpenMode, Recent, Target};
use crate::store::{Remote, RemoteHandle};
use crate::ui::{SmallButton, row_action, tooltip};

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

    fn render_connection(&self, connection: &Connection, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let machine = connection.machine.clone();
        let info = &connection.info;
        let lost = connection.status != ConnStatus::Connected;
        let ws = WorkspaceHandle::get(cx).read(cx);
        // Dossiers du workspace sur cette machine.
        let roots: Vec<String> = ws.folders.iter().filter(|f| f.root.machine == machine).map(|f| f.root.path.clone()).collect();
        // Un workspace ouvert, même vide (AC-1.6), accueille un dossier de plus.
        let has_workspace = ws.id.is_some() || !ws.folders.is_empty();
        let status = match connection.status {
            ConnStatus::Connected => tr("Connected", "Connecté"),
            ConnStatus::Reconnecting => tr("Reconnecting…", "Reconnexion…"),
            ConnStatus::Lost => tr("Connection lost", "Connexion perdue"),
        };
        let port = if info.port != 22 { format!(":{}", info.port) } else { String::new() };
        let detail = format!("{status} · {}@{}{port}", info.user, info.host);
        let full = format!("{}@{}:{}", info.user, info.host, info.port);
        let mut buttons: Vec<AnyElement> = Vec::new();
        let m = machine.clone();
        if lost {
            buttons.push(
                SmallButton::new(("reconnect", connection.session as usize), Lucide::RefreshCw, tr("Reconnect", "Reconnecter"))
                    .disabled(connection.status == ConnStatus::Reconnecting)
                    .on_click(move |_, _, cx| with_remote(cx, |r, cx| r.reconnect(&m, cx)))
                    .render(cx),
            );
        } else {
            let m = machine.clone();
            buttons.push(
                SmallButton::new(("other", connection.session as usize), Lucide::FolderOpen, tr("Another folder…", "Autre dossier…"))
                    .on_click(move |_, _, cx| with_remote(cx, |r, cx| r.pick_folder(&m, OpenMode::Replace, cx)))
                    .render(cx),
            );
            if has_workspace {
                let m = machine.clone();
                buttons.push(
                    SmallButton::new(("add", connection.session as usize), Lucide::FolderPlus, tr("Add to workspace…", "Ajouter au workspace…"))
                        .on_click(move |_, _, cx| with_remote(cx, |r, cx| r.pick_folder(&m, OpenMode::Add, cx)))
                        .render(cx),
                );
            }
        }
        let m = machine.clone();
        buttons.push(
            SmallButton::new(("disconnect", connection.session as usize), Lucide::LogOut, tr("Disconnect", "Se déconnecter"))
                .on_click(move |_, _, cx| with_remote(cx, |r, cx| r.disconnect(&m, cx)))
                .render(cx),
        );
        div()
            // Carte nommée : situe ses boutons (« Se déconnecter »…) parmi ceux des autres connexions.
            .id(("conn", connection.session as usize))
            .role(gpui_kit::Role::Group)
            .aria_label(model::session_label(info))
            .mx(px(8.0))
            .mt(px(10.0))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(t.hairline)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_none()
                            .text_color(if lost { t.danger } else { t.accent })
                            .child(Icon::new(if lost { Lucide::WifiOff } else { Lucide::Server }).with_size(px(15.0))),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                            .text_color(t.fg)
                            .child(model::session_label(info)),
                    ),
            )
            .child(
                div()
                    .id(("conn-detail", connection.session as usize))
                    .role(gpui_kit::Role::Label)
                    .aria_label(detail.clone())
                    .mt(px(4.0))
                    .truncate()
                    .text_size(typography::scaled(typography::size::XS, cx))
                    .text_color(t.fg_muted)
                    .tooltip(tooltip(full))
                    .child(detail),
            )
            .children(roots.into_iter().map(|root| {
                div()
                    .mt(px(2.0))
                    .truncate()
                    .text_role(typography::CODE_INLINE, cx)
                    .text_color(t.fg_faint)
                    .child(root)
            }))
            .child(div().mt(px(10.0)).flex().flex_wrap().gap(px(6.0)).children(buttons))
            .into_any_element()
    }

    fn render_manual(&self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let empty = self.manual.read(cx).value().trim().is_empty();
        let entity = cx.entity().downgrade();
        let connect_tip = tr("Connect (Enter)", "Se connecter (Entrée)");
        div()
            .flex_none()
            .px(px(8.0))
            .pt(px(10.0))
            .pb(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .h(px(28.0))
                    .pl(px(8.0))
                    .pr(px(2.0))
                    .rounded(px(6.0))
                    .bg(t.fills().field)
                    .border_1()
                    .border_color(t.hairline)
                    .text_role(typography::CODE_INLINE, cx)
                    .child(div().flex_1().min_w_0().child(inser_ui::field::bare_input(&self.manual, typography::CODE_INLINE, cx)))
                    .child(
                        div()
                            .id("remote-connect")
                            .role(gpui_kit::Role::Button)
                            .aria_label(connect_tip)
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(22.0))
                            .rounded(px(4.0))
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
                            .child(Icon::new(Lucide::ArrowRight).with_size(px(14.0))),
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
                    .h(px(24.0))
                    .px(px(12.0))
                    .text_role(typography::SECTION_HEADER, cx)
                    .text_color(t.fg_muted)
                    .child(SharedString::from(title.to_string())),
            )
            .child(div().flex().flex_col().children(children))
            .into_any_element()
    }

    fn render_recent(recent: &Recent, index: usize, mode: OpenMode, cx: &App) -> AnyElement {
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
        let group = SharedString::from(format!("recent-{index}"));
        let target = recent.target.clone();
        let delete = row_action(("recent-delete", index), group.clone(), Lucide::Trash, tr_format!("Remove {}", "Supprimer {}", recent.label), cx, move |_, _, cx| {
            with_remote(cx, |remote, cx| remote.forget_recent(&target, cx))
        });
        div()
            .id(("recent", index))
            .role(gpui_kit::Role::Button)
            .aria_label(name)
            .group(group)
            .mx(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(26.0))
            .min_w_0()
            .px(px(6.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(t.panel_hover))
            .tooltip(tooltip(title))
            .on_click(move |_, _, cx| {
                let r = r.clone();
                with_remote(cx, |remote, cx| remote.connect(r.target, r.label, r.root, mode, cx));
            })
            .child(div().flex_none().text_color(t.fg_faint).child(Icon::new(Lucide::Clock).with_size(px(14.0))))
            .child(div().flex_none().truncate().text_color(t.fg).child(recent.label.clone()))
            .when_some(recent.root.clone(), |d, root| {
                d.child(div().min_w_0().truncate().text_role(typography::CODE_INLINE, cx).text_color(t.fg_faint).child(root))
            })
            .child(div().ml_auto().flex_none().child(delete))
            .into_any_element()
    }

    fn render_host(host: &HostEntry, root: Option<String>, mode: OpenMode, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        let blocked = !host.unsupported.is_empty();
        let user = host.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
        let port = host.port.map(|p| format!(":{p}")).unwrap_or_default();
        let detail = format!("{user}{}{port}", host.host_name.as_deref().unwrap_or(&host.alias));
        let reason = if blocked {
            tr_format!("Unsupported by Inser: {}", "{} : non pris en charge par Inser pour l'instant", host.unsupported.join(", "))
        } else {
            tr_format!("Connect to {detail}", "Se connecter à {detail}")
        };
        let alias = host.alias.clone();
        let group = SharedString::from(format!("host-{}", host.alias));
        let a = host.alias.clone();
        let delete = row_action(SharedString::from(format!("host-delete-{}", host.alias)), group.clone(), Lucide::Trash, tr_format!("Remove {}", "Supprimer {}", host.alias), cx, move |_, _, cx| {
            with_remote(cx, |r, cx| r.remove_host(&a, cx))
        });
        div()
            .id(group.clone())
            .role(gpui_kit::Role::Button)
            .aria_label(host.alias.clone())
            .aria_description(reason.clone())
            .group(group)
            .mx(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .h(px(26.0))
            .min_w_0()
            .px(px(6.0))
            .rounded(px(6.0))
            .tooltip(tooltip(reason))
            .when(!blocked, |d| {
                d.cursor_pointer().hover(move |s| s.bg(t.panel_hover)).on_click(move |_, _, cx| {
                    let (alias, root) = (alias.clone(), root.clone());
                    with_remote(cx, |r, cx| r.connect(Target::host(alias.clone()), alias, root, mode, cx));
                })
            })
            .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::Server).with_size(px(14.0))))
            .child(div().flex_none().truncate().text_color(if blocked { t.fg_muted } else { t.fg }).child(host.alias.clone()))
            .child(div().flex_1().min_w_0().truncate().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_faint).child(detail))
            .when(blocked, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(typography::scaled(typography::size::XS, cx))
                        .text_color(t.fg_muted)
                        .child(Icon::new(Lucide::TriangleAlert).with_size(px(12.0)))
                        .child(host.unsupported[0].clone()),
                )
            })
            .child(delete)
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

        let cards: Vec<AnyElement> = connections.iter().map(|c| self.render_connection(c, cx)).collect();
        let manual = self.render_manual(window, cx);
        let recent_rows: Vec<AnyElement> =
            recents.iter().enumerate().map(|(i, r)| Self::render_recent(r, i, mode, cx)).collect();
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
            (None, Some((list, _, _))) => {
                // Relu toutes les 2 s : le filtre se refait à chaque rendu, un supprimé le reste.
                for host in model::visible_hosts(list, |h| h.alias.as_str(), &hidden_hosts) {
                    let root = recents.iter().find(|r| r.target.host == host.alias).and_then(|r| r.root.clone());
                    host_rows.push(Self::render_host(host, root, mode, cx));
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
            .text_role(typography::SIDEBAR_ROW, cx)
            .text_color(t.fg)
            .children(cards)
            .child(manual)
            .when(!recent_rows.is_empty(), |d| d.child(Self::section("section-Récents", tr("Recent", "Récents"), recent_rows, cx)))
            .child(Self::section("section-Hôtes de ~/.ssh/config", tr("Hosts in ~/.ssh/config", "Hôtes de ~/.ssh/config"), host_rows, cx))
            .child(canvas(|_, _, _| {}, move |_, _, _, _| last_paint.set(Some(Instant::now()))).size_0())
    }
}
