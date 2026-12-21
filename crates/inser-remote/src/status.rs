//! État des machines : pastilles de la barre d'état (shell/StatusBar.tsx, partie machine) et
//! bandeaux de connexion perdue au-dessus de l'éditeur (ConnectionBanner.tsx).

use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Anchor, AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, anchored, deferred, div, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography;
use inser_ui::actions::{RemountMachine, RemoveMachineFolders, ShowRemote};
use inser_ui::primitives::Lucide;
use inser_ui::workspace::WorkspaceHandle;

use crate::model::{self, ConnStatus, Machine, MachineState, OpenMode};
use crate::store::{Remote, RemoteHandle, dispatch};
use crate::ui::{MenuEntry, SmallButton, menu_body, tooltip};

/// Au-delà, les machines SSH sont résumées en une seule pastille.
const MAX_PILLS: usize = 2;

fn with_remote(cx: &mut App, f: impl FnOnce(&mut Remote, &mut Context<Remote>)) {
    RemoteHandle::get(cx).update(cx, f);
}

/// Actions d'une machine, selon son état.
fn machine_items(m: &Machine) -> Vec<MenuEntry> {
    let machine = m.machine.clone();
    let mk = move || machine.clone();
    match m.state {
        MachineState::Connected => {
            let (a, b, c) = (mk(), mk(), mk());
            vec![
                MenuEntry::item(tr("Add remote folder to workspace…", "Ajouter un dossier distant au workspace…"), move |_, cx| {
                    with_remote(cx, |r, cx| r.pick_folder(&a, OpenMode::Add, cx))
                }),
                MenuEntry::item(tr("Open another remote folder…", "Ouvrir un autre dossier distant…"), move |_, cx| {
                    with_remote(cx, |r, cx| r.pick_folder(&b, OpenMode::Replace, cx))
                }),
                MenuEntry::item(tr("Disconnect", "Se déconnecter"), move |_, cx| with_remote(cx, |r, cx| r.disconnect(&c, cx))),
            ]
        }
        MachineState::Lost => {
            let (a, b) = (mk(), mk());
            vec![
                MenuEntry::item(tr("Reconnect", "Reconnecter"), move |_, cx| with_remote(cx, |r, cx| r.reconnect(&a, cx))),
                MenuEntry::item(tr("Disconnect", "Se déconnecter"), move |_, cx| with_remote(cx, |r, cx| r.disconnect(&b, cx))),
            ]
        }
        MachineState::Reconnecting | MachineState::Connecting => vec![MenuEntry::disabled(tr("Connecting…", "Connexion en cours…"))],
        MachineState::Offline => {
            let (a, b) = (mk(), mk());
            vec![
                MenuEntry::item(tr("Reconnect", "Reconnecter"), move |_, cx| dispatch(Box::new(RemountMachine { machine: a.clone() }), cx)),
                MenuEntry::item(tr("Remove its folders from the workspace", "Retirer ses dossiers du workspace"), move |_, cx| {
                    dispatch(Box::new(RemoveMachineFolders { machine: b.clone() }), cx)
                }),
            ]
        }
    }
}

fn show_remote() -> MenuEntry {
    MenuEntry::item(tr("Show Remote SSH", "Afficher Remote SSH"), |window, cx| window.dispatch_action(Box::new(ShowRemote), cx))
}

/// Pastilles des machines de la barre d'état : « Local », une « SSH : hôte » par machine
/// distante (avec son menu), ou une pastille résumée au-delà de deux machines.
pub struct MachineStatus {
    /// Menu ouvert : clé de la machine, ou `*` pour la pastille résumée.
    open: Option<String>,
    _subs: Vec<Subscription>,
}

impl MachineStatus {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::dialogs::ensure_host(window, cx);
        let remote = RemoteHandle::get(cx);
        let workspace = WorkspaceHandle::get(cx);
        Self { open: None, _subs: vec![cx.observe(&remote, |_, _, cx| cx.notify()), cx.observe(&workspace, |_, _, cx| cx.notify())] }
    }

    pub fn machines(cx: &App) -> Vec<Machine> {
        let remote = RemoteHandle::get(cx).read(cx);
        let ws = WorkspaceHandle::get(cx).read(cx);
        model::machines(&remote.connections, &ws.folders)
    }

    /// Rôle « bouton » ; l'appelant donne le nom (`aria_label`) : le texte de la pastille.
    fn pill(&self, id: SharedString, live: bool, title: String, children: Vec<AnyElement>, cx: &mut Context<Self>) -> gpui_kit::Stateful<gpui_kit::Div> {
        let t = *cx.tokens();
        let accent = inser_ui::tokens::mix(t.accent, 0.6, t.chrome);
        div()
            .id(id)
            .role(gpui_kit::Role::Button)
            .aria_description(title.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .h(px(20.0))
            .px(px(8.0))
            .rounded_full()
            .border_1()
            .border_color(if live { accent } else { t.hairline })
            .when(live, |d| d.text_color(t.fg))
            .cursor_pointer()
            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
            .tooltip(tooltip(title))
            .children(children)
    }

    fn icon(m_down: bool, live: bool, cx: &App) -> AnyElement {
        let t = *cx.tokens();
        if m_down {
            div().flex_none().text_color(t.danger).child(Icon::new(Lucide::WifiOff).with_size(px(12.0))).into_any_element()
        } else {
            div()
                .flex_none()
                .when(live, |d| d.text_color(t.accent))
                .child(Icon::new(Lucide::Server).with_size(px(12.0)))
                .into_any_element()
        }
    }

    fn with_menu(&self, key: &str, trigger: AnyElement, entries: Vec<MenuEntry>, cx: &mut Context<Self>) -> AnyElement {
        let open = self.open.as_deref() == Some(key);
        let weak = cx.entity().downgrade();
        let menu = open.then(|| {
            let close = move |_: &mut Window, cx: &mut App| {
                if let Some(e) = weak.upgrade() {
                    e.update(cx, |this, cx| {
                        this.open = None;
                        cx.notify();
                    });
                }
            };
            let close_out = close.clone();
            div().absolute().top_0().left_0().child(deferred(
                anchored().anchor(Anchor::BottomLeft).snap_to_window().child(
                    menu_body(SharedString::from(format!("machine-menu-{key}")), entries, close, cx)
                        .mb(px(4.0))
                        .on_mouse_down_out(move |_, window, cx| close_out(window, cx)),
                ),
            ))
        });
        div().relative().child(trigger).children(menu).into_any_element()
    }

    fn toggle(&mut self, key: String, cx: &mut Context<Self>) {
        self.open = if self.open.as_deref() == Some(key.as_str()) { None } else { Some(key) };
        cx.notify();
    }
}

impl Render for MachineStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let machines = Self::machines(cx);
        let row = div().flex().items_center().gap(px(6.0)).text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_muted);
        if machines.is_empty() {
            let pill = self
                .pill(
                    "machine-local".into(),
                    false,
                    tr("Local workspace — Connect to a remote machine (Remote SSH)", "Workspace local — se connecter à une machine distante (Remote SSH)").into(),
                    vec![Icon::new(Lucide::Monitor).with_size(px(12.0)).into_any_element(), "Local".into_any_element()],
                    cx,
                )
                .aria_label("Local")
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowRemote), cx));
            return row.child(pill);
        }
        if machines.len() > MAX_PILLS {
            // « SSH : N hôtes » (et combien sont hors ligne), un menu par machine.
            let down = machines.iter().filter(|m| m.state.is_down()).count();
            let all_live = machines.iter().all(|m| m.state == MachineState::Connected);
            let title = machines.iter().map(|m| tr_format!("{} ({}): {}", "{} ({}) : {}", m.label, m.detail, m.state.text())).collect::<Vec<_>>().join("\n");
            let name = tr_format!("SSH: {} hosts", "SSH : {} hôtes", machines.len());
            let mut children = vec![Self::icon(down > 0, all_live, cx), name.clone().into_any_element()];
            if down > 0 {
                children.push(div().text_color(t.fg_muted).child(tr_format!("· {down} offline", "· {down} hors ligne")).into_any_element());
            }
            let trigger = self
                .pill("machine-all".into(), all_live, title, children, cx)
                .aria_label(name)
                .aria_expanded(self.open.as_deref() == Some("*"))
                .on_click(cx.listener(|this, _, _, cx| this.toggle("*".into(), cx)))
                .into_any_element();
            let mut entries = Vec::new();
            for m in &machines {
                entries.push(MenuEntry::Heading(format!("{} — {}", m.label, m.state.text()).into()));
                entries.extend(machine_items(m));
            }
            entries.push(MenuEntry::Separator);
            entries.push(show_remote());
            return row.child(self.with_menu("*", trigger, entries, cx));
        }
        let mut pills = Vec::new();
        for m in &machines {
            let live = m.state == MachineState::Connected;
            let key = m.machine.clone();
            let name = tr_format!("SSH: {}", "SSH : {}", m.label);
            let trigger = self
                .pill(
                    SharedString::from(format!("machine-{}", m.machine)),
                    live,
                    tr_format!("Remote machine: {} — {}", "Machine distante : {} — {}", m.detail, m.state.text()),
                    vec![
                        Self::icon(m.state.is_down(), live, cx),
                        div().max_w(px(192.0)).truncate().child(name.clone()).into_any_element(),
                    ],
                    cx,
                )
                .aria_label(name)
                .aria_expanded(self.open.as_deref() == Some(m.machine.as_str()))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(key.clone(), cx)))
                .into_any_element();
            let mut entries = machine_items(m);
            entries.push(MenuEntry::Separator);
            entries.push(show_remote());
            pills.push(self.with_menu(&m.machine.clone(), trigger, entries, cx));
        }
        row.children(pills)
    }
}

/// Bandeaux non bloquants au-dessus de l'éditeur, un par machine SSH perdue : les onglets
/// (modifications comprises) restent intacts.
pub struct ConnectionBanner {
    _subs: Vec<Subscription>,
}

impl ConnectionBanner {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::dialogs::ensure_host(window, cx);
        let remote = RemoteHandle::get(cx);
        let workspace = WorkspaceHandle::get(cx);
        Self { _subs: vec![cx.observe(&remote, |_, _, cx| cx.notify()), cx.observe(&workspace, |_, _, cx| cx.notify())] }
    }

    /// Y a-t-il un bandeau à montrer ?
    pub fn visible(cx: &App) -> bool {
        !RemoteHandle::get(cx).read(cx).lost_connections().is_empty()
    }
}

impl Render for ConnectionBanner {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let lost = RemoteHandle::get(cx).read(cx).lost_connections();
        let ws = WorkspaceHandle::get(cx).read(cx);
        let banners: Vec<AnyElement> = lost
            .iter()
            .map(|c| {
                // Dossiers de cette machine : le bandeau dit lesquels sont touchés (AC-3.7).
                let labels: Vec<String> = ws.folders.iter().filter(|f| f.root.machine == c.machine).map(|f| f.name.clone()).collect();
                let touched = if labels.is_empty() { String::new() } else { format!(" ({})", labels.join(", ")) };
                let reconnecting = c.status == ConnStatus::Reconnecting;
                let machine = c.machine.clone();
                let message = tr_format!("Lost connection to {}{touched}.", "Connexion à {} perdue{touched}.", model::session_label(&c.info));
                div()
                    .id(SharedString::from(format!("banner-{}", c.machine)))
                    .mb(px(6.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.0))
                    .min_h(px(32.0))
                    .py(px(4.0))
                    .pr(px(4.0))
                    .pl(px(12.0))
                    .rounded(px(8.0))
                    .bg(t.raised)
                    .when_some(c.lost_message.clone(), |d, m| d.tooltip(tooltip(m)))
                    .child(div().flex_none().text_color(t.danger).child(Icon::new(Lucide::WifiOff).with_size(px(15.0))))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(
                                div()
                                    .id("banner-text")
                                    .role(gpui_kit::Role::Label)
                                    .aria_label(message.clone())
                                    .flex_none()
                                    .text_color(t.fg)
                                    .child(message),
                            )
                            .child(div().min_w_0().truncate().text_color(t.fg_muted).child(
                                tr(
                                    "Your open files and edits are preserved. Save them after reconnecting.",
                                    "Vos fichiers ouverts et leurs modifications sont conservés ; enregistrez après la reconnexion.",
                                ),
                            )),
                    )
                    .child(
                        SmallButton::new(SharedString::from(format!("banner-reconnect-{}", c.machine)), Lucide::RefreshCw, if reconnecting { tr("Reconnecting…", "Reconnexion…") } else { tr("Reconnect", "Reconnecter") })
                            .disabled(reconnecting)
                            .on_chrome()
                            .on_click(move |_, _, cx| with_remote(cx, |r, cx| r.reconnect(&machine, cx)))
                            .render(cx),
                    )
                    .into_any_element()
            })
            .collect();
        div().flex().flex_col().text_size(typography::scaled(typography::size::CONTROL, cx)).children(banners)
    }
}
