//! US37 · Section « Sessions » de la page MCP : la disponibilité réelle des serveurs dans une
//! session ouverte, distincte du réglage global (« Les miens ») et des projets. Une session
//! choisie relit son état ; chaque serveur montre son statut, sa raison, la date de
//! l'observation, et les seules actions que le harness annonce pour cette session.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Rgba, SharedString, StatefulInteractiveElement as _, Styled as _, div, px};
use inser_agents::derive::{shown_project, shown_title};
use inser_agents::harness::{McpServerStatus, McpStatus, McpStatusKind, TaskState};
use inser_agents::settings::mcp::auth::McpAuthCapabilities;
use inser_agents::settings::mcp::presence::{McpTaskCapabilities, PresenceSlot, TaskAction, observed_line};
use inser_agents::store::AgentsStore;
use inser_agents::thread::rows::format_timestamp;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, WithFocus, focusable_ring, group, pending, row, section, selectable, tag};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::control::Control;
use inser_ui::primitives::{FocusRing, Lucide};
use inser_ui::typography::{self, Typography as _};
use inser_ui::{Tokens, TokensExt as _};

use super::McpPage;
use super::super::providers::note;
use crate::roles;

/// Libellé d'un statut, en anglais et en français.
fn status_labels(kind: McpStatusKind) -> (&'static str, &'static str) {
    match kind {
        McpStatusKind::Connected => ("connected", "connecté"),
        McpStatusKind::Pending => ("pending", "en attente"),
        McpStatusKind::Disabled => ("disabled in this session", "désactivé dans cette session"),
        McpStatusKind::Failed => ("error", "en erreur"),
        McpStatusKind::NeedsAuth => ("authorization required", "autorisation requise"),
        McpStatusKind::Unknown => ("unknown state", "état inconnu"),
    }
}

/// Libellé d'un statut, tel qu'il se lit et s'annonce.
pub fn status_label(kind: McpStatusKind) -> &'static str {
    let (en, fr) = status_labels(kind);
    tr(en, fr)
}

/// Le texte libre que l'hôte joint à un statut (`failed`, `needs_auth`), déjà expurgé et borné
/// (`safe_reason` : une ligne, 240 caractères), s'il dit autre chose que le libellé d'inser :
/// « Authorization required. » sous « autorisation requise » n'est pas répété.
pub fn host_message(status: &McpStatus) -> Option<&str> {
    let reason = status.reason()?;
    let norm = |t: &str| t.trim().trim_end_matches(['.', '!', '…']).trim_end().to_lowercase();
    let (en, fr) = status_labels(status.kind());
    let said = norm(reason);
    (!said.is_empty() && said != norm(en) && said != norm(fr)).then_some(reason)
}

/// Le texte de l'hôte présenté comme le sien, jamais comme une phrase d'inser.
pub fn host_message_line(message: &str) -> String {
    tr_format!("Host message: {message}", "Message de l’hôte : {message}")
}

pub fn status_tone(kind: McpStatusKind, t: &Tokens) -> Rgba {
    match kind {
        McpStatusKind::Connected => t.git_added,
        McpStatusKind::Pending => t.fg_muted,
        McpStatusKind::Disabled | McpStatusKind::Unknown => t.fg_faint,
        McpStatusKind::Failed => t.diag_error,
        McpStatusKind::NeedsAuth => t.diag_warning,
    }
}

/// Le nom accessible d'une ligne : serveur et statut. Le message de l'hôte a sa propre ligne
/// ([`host_message_line`]).
pub fn status_aria(s: &McpServerStatus) -> String {
    let label = status_label(s.status.kind());
    tr_format!("{}: {label}", "{} : {label}", s.name)
}

/// Les actions proposées pour un serveur de la session : connecter et déconnecter, seulement si
/// le harness les annonce. Un état inconnu ou à autoriser n'en propose aucune (l'autorisation
/// interactive n'est pas de cette page).
pub fn offered(kind: McpStatusKind, caps: McpTaskCapabilities) -> Option<TaskAction> {
    match kind {
        McpStatusKind::Connected | McpStatusKind::Pending if caps.disconnect => Some(TaskAction::Disconnect),
        McpStatusKind::Disabled | McpStatusKind::Failed if caps.connect => Some(TaskAction::Connect),
        _ => None,
    }
}

/// Pourquoi rien n'est lu pour les sessions.
pub fn unavailable_text(store: &AgentsStore) -> &'static str {
    if store.is_bash() {
        tr(
            "Bash sessions do not report their MCP servers here.",
            "Les sessions Bash ne rendent pas ici leurs serveurs MCP.",
        )
    } else {
        tr(
            "This harness does not report MCP servers per session. Settings above still apply to new sessions.",
            "Ce harness ne rend pas les serveurs MCP par session. Les réglages ci-dessus valent toujours pour les prochaines sessions.",
        )
    }
}

/// Une session ouverte, telle que la page la nomme : son titre (celui des autres vues), son
/// projet et un suffixe tiré de son identifiant, qui distingue deux sessions homonymes. Le titre
/// et le projet sont sous leur forme montrée (`shown_title`, `shown_project`, UIX-A01).
#[derive(Clone, Debug, PartialEq)]
pub struct SessionChoice {
    pub id: String,
    /// Le titre, ou « Session sans titre ».
    pub title: String,
    pub project: String,
    pub suffix: String,
}

impl SessionChoice {
    /// Le libellé entier, tel qu'il s'annonce : « titre · projet · suffixe ».
    pub fn label(&self) -> String {
        format!("{} · {} · {}", self.title, self.project, self.suffix)
    }
}

/// Les sessions ouvertes que l'on peut choisir, triées par titre et projet, puis identifiant.
pub fn session_choices(store: &AgentsStore) -> Vec<SessionChoice> {
    /// Les `n` derniers segments de l'identifiant (séparés par « - »), ou l'identifiant entier.
    fn tail(id: &str, n: usize) -> &str {
        id.rmatch_indices('-').nth(n - 1).map_or(id, |(at, _)| &id[at + 1..])
    }
    let open: Vec<_> = store.tasks.values().filter(|t| t.state != TaskState::Closed).collect();
    // La fin de l'identifiant, allongée d'un segment à la fois tant qu'une autre session ouverte
    // finit pareil : les travailleurs `…-eb830a-w1` et `…-a7c9ca-w1` gardent une fin courte.
    let suffix = |id: &str| -> String {
        (1..=id.split('-').count())
            .map(|n| tail(id, n))
            .find(|s| !s.is_empty() && open.iter().filter(|t| tail(&t.task_id, s.split('-').count()) == *s).count() == 1)
            .unwrap_or(id)
            .to_string()
    };
    let mut choices: Vec<_> = open
        .iter()
        .map(|t| {
            // Le titre que montrent la liste des sessions, la palette et le Board (`title_of` :
            // renommage, titre de l'hôte, premier message). Un renommage s'affiche tel quel ;
            // sans titre, `title_of` rend l'identifiant, la seule absence qu'il sache dire.
            let renamed = store.catalog.get(&t.task_id).and_then(|c| c.title.clone()).filter(|s| !s.trim().is_empty());
            let title = renamed.or_else(|| Some(store.title_of(&t.task_id)).filter(|s| !s.trim().is_empty() && *s != t.task_id));
            let title = title.map_or_else(|| tr("Untitled session", "Session sans titre").to_string(), |s| s.trim().to_string());
            let project = t.repo.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or(&t.repo).to_string();
            SessionChoice { id: t.task_id.clone(), title, project, suffix: suffix(&t.task_id) }
        })
        .collect();
    // Ne change pas le sens d’un bouton quand une session disparaît ou qu’une autre s’ouvre.
    // L'ordre suit les valeurs brutes ; seul l'affichage est écrit.
    choices.sort_by_cached_key(|c| (c.title.clone(), c.project.clone(), c.id.clone()));
    choices.into_iter().map(|c| SessionChoice { title: shown_title(&c.title), project: shown_project(&c.project), ..c }).collect()
}

/// Le bouton qui désigne une session, sur deux lignes : le titre, coupé en fin s'il ne tient
/// pas, puis « projet · suffixe », où seul le projet se coupe ; le suffixe reste entier, dans
/// le bouton. `lead` (« Insérer dans le brouillon de ») le précède sur sa propre ligne. Le nom
/// accessible est `name` (titre, projet et suffixe entiers) ; l'infobulle donne le titre entier
/// (puis `hint`). Clic, Entrée et Espace l'activent, comme le `Button` des réglages, dont il
/// reprend les tons fantôme et relevé : celui-ci a une hauteur fixe d'une seule ligne.
type OnClick = Box<dyn Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static>;

pub(super) struct SessionButton {
    id: SharedString,
    parts: SharedString,
    choice: SessionChoice,
    lead: Option<&'static str>,
    raised: bool,
    name: String,
    hint: Option<&'static str>,
    on_click: OnClick,
}

impl SessionButton {
    /// `id` : l'identifiant du bouton ; `parts` : le préfixe des identifiants de ses lignes
    /// (`{parts}-title-{session}`, `-project-`, `-suffix-`, `-lead-`).
    pub fn new(
        id: impl Into<SharedString>,
        parts: impl Into<SharedString>,
        choice: SessionChoice,
        name: String,
        on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
    ) -> Self {
        Self { id: id.into(), parts: parts.into(), choice, lead: None, raised: false, name, hint: None, on_click: Box::new(on_click) }
    }

    pub fn lead(mut self, lead: &'static str) -> Self {
        self.lead = Some(lead);
        self
    }

    pub fn raised(mut self, raised: bool) -> Self {
        self.raised = raised;
        self
    }

    pub fn hint(mut self, hint: &'static str) -> Self {
        self.hint = Some(hint);
        self
    }

    /// Ce que dit l'infobulle : le titre entier, puis l'indication éventuelle.
    pub fn tip(&self) -> String {
        match self.hint {
            Some(hint) => format!("{}\n{hint}", self.choice.title),
            None => self.choice.title.clone(),
        }
    }

    pub fn into_element(self) -> AnyElement {
        let id = gpui_kit::ElementId::Name(self.id.clone());
        WithFocus::new(id, move |focus, _, cx| {
            let t = *cx.tokens();
            let tip: SharedString = self.tip().into();
            let Self { id, parts, choice, lead, raised, name, on_click, .. } = self;
            let (bg, fg, hover_bg) = if raised {
                (Some(t.fills().strong), t.fg, t.fills().strong_hover)
            } else {
                (None, t.fg_muted, t.panel_hover)
            };
            let radius = Control::LG.or((26.0, 6.0), cx).1;
            let part = |kind: &str| SharedString::from(format!("{parts}-{kind}-{}", choice.id));
            // Choix courant à fond plein : bande du libellé (`py(4)`, libellé à 4 px du bord).
            let ring = if bg.is_some() { FocusRing::OnFill(fg) } else { FocusRing::Plain };
            focusable_ring(div().id(id), &focus, true, ring, cx)
                .role(gpui_kit::Role::Button)
                .aria_label(name)
                // Rétrécit avec sa rangée, jamais au-delà de sa largeur.
                .min_w_0()
                .max_w_full()
                .flex()
                .flex_col()
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(radius))
                .text_role(typography::BUTTON_SM, cx)
                .text_color(fg)
                .when_some(bg, |d, bg| d.bg(bg))
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg).text_color(t.fg))
                // Chaque ligne a la largeur de son texte, bornée par le bouton : coupée en fin.
                .when_some(lead, |d, lead| d.child(div().id(part("lead")).self_start().min_w_0().max_w_full().truncate().child(lead).test_support()))
                .child(div().id(part("title")).self_start().min_w_0().max_w_full().truncate().child(choice.title.clone()).test_support())
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .gap(px(4.0))
                        .child(div().id(part("project")).min_w_0().flex_shrink(1.0).truncate().child(choice.project.clone()).test_support())
                        .child(div().id(part("suffix")).flex_none().whitespace_nowrap().child(format!("· {}", choice.suffix)).test_support()),
                )
                .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                .on_click(move |e, w, cx| on_click(e, w, cx))
                .test_support()
                .into_any_element()
        })
        .into_any_element()
    }
}

impl McpPage {
    fn server_status_row(&self, task: &str, s: &McpServerStatus, caps: McpTaskCapabilities, slot: &PresenceSlot, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let kind = s.status.kind();
        let busy = slot.action.is_some() || slot.loading;
        let current = slot.read.as_ref().is_some_and(|r| r.current());
        let action = offered(kind, caps).filter(|_| current);
        let (task_id, server_id) = (task.to_string(), s.id.clone());
        let button = action.map(|a| {
            let (label, icon) = match a {
                TaskAction::Connect => (tr("Connect in this session", "Connecter dans cette session"), Lucide::Plug),
                TaskAction::Disconnect => (tr("Disconnect from this session", "Déconnecter de cette session"), Lucide::Unplug),
            };
            let running = slot.action.as_ref().is_some_and(|(_, id)| id == &s.id);
            Button::new(SharedString::from(format!("mcp-session-{}-{}", a_key(a), s.id)))
                .tone(Tone::Ghost)
                .icon(icon)
                .label(if running { tr("In progress…", "En cours…") } else { label })
                .name(format!("{label} · {}", s.name))
                .title(tr(
                    "Only this session. The setting for new sessions does not change.",
                    "Cette session seulement. Le réglage des prochaines sessions ne change pas.",
                ))
                .disabled(busy)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let (task, id) = (task_id.clone(), server_id.clone());
                    this.presence.update(cx, |p, cx| match a {
                        TaskAction::Connect => p.connect(&task, &id, cx),
                        TaskAction::Disconnect => p.disconnect(&task, &id, cx),
                    })
                    .detach();
                }))
        });
        let aria = status_aria(s);
        // US38 : autoriser (à autoriser) ou révoquer (connecté), si le harness l'annonce.
        let auth_caps = McpAuthCapabilities::of(self.store.read(cx));
        let auth_buttons = self.auth_buttons(task, s, auth_caps, current, cx);
        let auth_offered = auth_caps.login;
        row()
            .items_start()
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .id(SharedString::from(format!("mcp-session-server-{}", s.id)))
                            .role(gpui_kit::Role::Label)
                            .aria_label(aria)
                            .flex()
                            .flex_wrap()
                            .items_baseline()
                            .gap_x(px(8.0))
                            .child(div().min_w_0().truncate().text_color(t.fg).child(s.name.clone()))
                            .when(s.name != s.id, |d| d.child(div().text_role(roles::MONO_CAPTION, cx).text_color(t.fg_faint).child(s.id.clone())))
                            .child(div().text_role(typography::DESCRIPTION, cx).text_color(status_tone(kind, &t)).child(status_label(kind)))
                            .test_support(),
                    )
                    .when_some(host_message(&s.status).map(host_message_line), |d, line| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("mcp-session-host-message-{}", s.id)))
                                .role(gpui_kit::Role::Label)
                                .aria_label(line.clone())
                                .mt(px(1.0))
                                .text_role(typography::DESCRIPTION, cx)
                                .text_color(t.fg_muted)
                                .child(selectable(SharedString::from(format!("mcp-session-reason-{}", s.id)), &line, cx))
                                .test_support(),
                        )
                    })
                    .when(kind == McpStatusKind::NeedsAuth && !auth_offered, |d| {
                        d.child(note(tr("This harness does not offer authorization from this page.", "Ce harness ne propose pas l’autorisation depuis cette page."), cx).mt(px(1.0)))
                    }),
            )
            .children(auth_buttons.into_iter().map(|b| div().flex_none().self_center().child(b)))
            .children(button.map(|b| div().flex_none().self_center().child(b)))
            .into_any_element()
    }

    pub(super) fn sessions_section(&mut self, window: &mut gpui_kit::Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let store = self.store.read(cx);
        let caps = McpTaskCapabilities::of(store);
        let choices = session_choices(store);
        let unavailable = caps.none().then(|| unavailable_text(store));
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(text) = unavailable {
            rows.push(pending(text, cx));
            return section("agents-mcp-sessions", tr("In sessions", "Dans les sessions"), None, false, group(rows, cx), cx).into_any_element();
        }
        if choices.is_empty() {
            rows.push(pending(tr("No open session.", "Aucune session ouverte."), cx));
        }
        let selected = self.session.clone().filter(|s| choices.iter().any(|c| &c.id == s));
        rows.push(
            div()
                .id("mcp-session-picks")
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .px(px(14.0))
                .py(px(10.0))
                .children(choices.into_iter().map(|choice| {
                    let on = selected.as_deref() == Some(choice.id.as_str());
                    let (task, label) = (choice.id.clone(), choice.label());
                    let name = if on { tr_format!("{label}, selected", "{label}, choisie") } else { label };
                    SessionButton::new(format!("mcp-session-pick-{task}"), "mcp-session-pick", choice, name, cx.listener(move |this, _, _, cx| this.pick_session(task.clone(), cx)))
                        .raised(on)
                        .into_element()
                }))
                .test_support()
                .into_any_element(),
        );
        if let Some(task) = &selected {
            let slot = self.presence.read(cx).slot(task).cloned().unwrap_or_default();
            let mut head = div().flex().items_center().gap(px(8.0)).px(px(14.0)).py(px(8.0));
            if let Some(read) = &slot.read {
                let now = inser_agents::now_ms();
                let line = observed_line(read, |ms| format_timestamp(ms, now));
                let project = shown_project(&read.project);
                head = head
                    .child(
                        div()
                            .id("mcp-session-observed")
                            .role(gpui_kit::Role::Label)
                            .aria_label(line.clone())
                            .flex_1()
                            .text_role(typography::DESCRIPTION, cx)
                            .text_color(if read.current() { t.fg_muted } else { t.diag_warning })
                            .child(line),
                    )
                    .child(tag(project.clone(), cx).id("mcp-session-project").role(gpui_kit::Role::Label).aria_label(project).test_support());
            } else {
                head = head.child(div().flex_1());
            }
            let reload_task = task.clone();
            head = head.child(
                Button::new("mcp-session-reload")
                    .tone(Tone::Ghost)
                    .icon(Lucide::RefreshCw)
                    .label(if slot.loading { tr("Reading…", "Lecture…") } else { tr("Read again", "Relire") })
                    .disabled(slot.loading || slot.action.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let task = reload_task.clone();
                        this.presence.update(cx, |p, cx| p.load(&task, cx)).detach();
                    })),
            );
            rows.push(head.into_any_element());
            if slot.unsupported {
                rows.push(pending(unavailable_text(self.store.read(cx)), cx));
            }
            if let Some(e) = &slot.error {
                rows.push(
                    row()
                        .text_color(t.diag_error)
                        .child(selectable("mcp-session-error", &tr_format!("Could not read this session: {e}", "Lecture de la session impossible : {e}"), cx))
                        .into_any_element(),
                );
            }
            if let Some(e) = &slot.action_error {
                rows.push(row().text_color(t.diag_warning).child(selectable("mcp-session-action-error", e, cx)).into_any_element());
            }
            match &slot.read {
                None if slot.loading => rows.push(pending(tr("Reading this session…", "Lecture de cette session…"), cx)),
                Some(read) if read.servers.is_empty() => {
                    rows.push(pending(tr("No MCP server in this session.", "Aucun serveur MCP dans cette session."), cx))
                }
                Some(read) => {
                    // L’hôte actuel ne donne aucun inventaire d’outils par tâche.
                    let hint = inser_agents::settings::mcp::presence::ToolsKnowledge::Unknown.text();
                    rows.push(row().child(note(hint, cx)).into_any_element());
                    for s in read.servers.clone() {
                        rows.push(self.server_status_row(task, &s, caps, &slot, cx));
                    }
                }
                None => {}
            }
            // US38 : la tentative d'autorisation et les prompts de cette session.
            rows.extend(self.auth_rows(task, window, cx));
        }
        section(
            "agents-mcp-sessions",
            tr("In sessions", "Dans les sessions"),
            Some(div().child(tr("what each open session really has", "ce que chaque session ouverte a réellement")).into_any_element()),
            false,
            group(rows, cx),
            cx,
        )
        .into_any_element()
    }

    /// Choisir une session relit son état sur le harness connecté (jamais une sonde).
    /// La confirmation d'insertion nomme la session où elle a eu lieu : changer de session la vide.
    pub(super) fn pick_session(&mut self, task: String, cx: &mut Context<Self>) {
        if self.session.as_deref() != Some(task.as_str()) {
            self.inserted = None;
        }
        self.session = Some(task.clone());
        self.presence.update(cx, |p, cx| p.load(&task, cx)).detach();
        cx.notify();
    }
}

fn a_key(a: TaskAction) -> &'static str {
    match a {
        TaskAction::Connect => "connect",
        TaskAction::Disconnect => "disconnect",
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use inser_agents::harness::McpStatus;
    use inser_core::i18n::{Language, with_language};

    fn caps(connect: bool, disconnect: bool) -> McpTaskCapabilities {
        McpTaskCapabilities { statuses: true, connect, disconnect }
    }

    /// SC-037 : cinq libellés distincts, en anglais et en français.
    #[test]
    fn cinq_libelles_distincts_fr_en() {
        let kinds = [McpStatusKind::Connected, McpStatusKind::Pending, McpStatusKind::Disabled, McpStatusKind::Failed, McpStatusKind::NeedsAuth];
        for lang in [Language::English, Language::French] {
            let labels: std::collections::HashSet<&str> = with_language(lang, || kinds.iter().map(|k| status_label(*k)).collect());
            assert_eq!(labels.len(), 5, "{lang:?}");
        }
        assert_eq!(with_language(Language::French, || status_label(McpStatusKind::NeedsAuth)), "autorisation requise");
        let s = McpServerStatus { id: "m1".into(), name: "docs".into(), status: McpStatus::Failed { error: "Arrêt.".into() } };
        assert_eq!(with_language(Language::French, || status_aria(&s)), "docs : en erreur");
        assert_eq!(with_language(Language::English, || status_aria(&s)), "docs: error");
        assert_eq!(with_language(Language::French, || host_message(&s.status).map(host_message_line)).as_deref(), Some("Message de l’hôte : Arrêt."));
    }

    /// Le texte de l'hôte qui redit l'état (dans l'une ou l'autre langue) n'est pas répété ; un
    /// détail utile reste, à part ; les états sans texte n'en ont pas.
    #[test]
    fn message_de_l_hote_sans_doublon() {
        let auth = |e: &str| McpStatus::NeedsAuth { error: e.into() };
        for same in ["Authorization required.", "authorization required", "Autorisation requise.", "  AUTHORIZATION REQUIRED!  ", ""] {
            assert_eq!(host_message(&auth(same)), None, "{same:?}");
        }
        assert_eq!(host_message(&auth("Token expired for docs.example.com")), Some("Token expired for docs.example.com"));
        assert_eq!(host_message(&McpStatus::Failed { error: "Error.".into() }), None);
        assert_eq!(host_message(&McpStatus::Failed { error: "The server exited.".into() }), Some("The server exited."));
        for s in [McpStatus::Connected, McpStatus::Pending, McpStatus::Disabled, McpStatus::Unknown] {
            assert_eq!(host_message(&s), None);
        }
        assert_eq!(with_language(Language::English, || host_message_line("x")), "Host message: x");
    }

    pub(crate) mod rendu {
        use super::super::super::McpPage;
        use gpui_kit::{Entity, TestAppContext, VisualTestContext};
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{HarnessClient, set_harness_client};
        use inser_agents::settings::mcp::catalog::{CATALOG, CatalogConnector, Difference, Verdict, verdict};
        use inser_agents::harness::{HarnessTransport as _, McpStatus, McpStatusKind, TaskState, TaskView, harness_client};
        use inser_agents::settings::mcp::fixture::{PresenceFixture, five_states, server};
        use inser_agents::store::{AgentsStore, HarnessLink};
        use serde_json::Value;

        use crate::test_support::fresh;

        const A: &str = "desk-1795940000000-aaaaaa";
        const B: &str = "desk-1795941000000-bbbbbb";

        fn task(id: &str, repo: &str) -> TaskView {
            TaskView {
                task_id: id.into(),
                repo: repo.into(),
                engine: "claude".into(),
                account: Some("compte-1".into()),
                instance: "claude".into(),
                isolation: None,
                state: TaskState::Idle,
                error: None,
            }
        }

        fn settle(cx: &mut VisualTestContext) {
            for _ in 0..4 {
                cx.run_until_parked();
                cx.update(|w, _| w.refresh());
                cx.run_until_parked();
            }
        }

        /// La fixture rendable du coordinateur : la page MCP dans une fenêtre de test, deux
        /// sessions (projets A et B) sur le harness simulé muni du double par tâche.
        pub(crate) fn page(cx: &mut TestAppContext) -> (Entity<AgentsStore>, Entity<McpPage>, MockHarness, PresenceFixture, VisualTestContext) {
            let store = fresh(cx);
            // Le simulateur de démonstration (serveurs `fetch`, `github`, `docs`), qui sert son
            // inventaire de méthodes (`INSER_MOCK_PLAN_DECISION=1`).
            let mock = MockHarness::new(MockOptions { plan_decision: true, fixtures: true, ..MockOptions::instant() });
            cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(mock.clone()))));
            assert!(cx.update(|cx| harness_client(cx).mock().is_some()));
            let fixture = PresenceFixture::install(&mock, &[(A, five_states()), (B, vec![server("docs", McpStatus::Pending)])]);
            let methods: Vec<String> = serde_json::from_value(MockHarness::block_on(mock.call("harness_methods", Value::Null)).unwrap()).unwrap();
            store.update(cx, |s, cx| {
                s.connected = true;
                s.link = HarnessLink::Ready;
                s.harness_methods = Some(methods.into_iter().collect());
                s.tasks.insert(A.into(), task(A, "/projets/a"));
                s.tasks.insert(B.into(), task(B, "/projets/b"));
                cx.notify();
            });
            let (page, vcx) = cx.add_window_view(McpPage::new);
            let mut vcx = vcx.clone();
            settle(&mut vcx);
            mock.clear_calls();
            (store, page, mock, fixture, vcx)
        }

        #[gpui_kit::test]
        fn distingue_les_sessions_homonymes(cx: &mut TestAppContext) {
            let (store, _page, _mock, _fixture, mut vcx) = page(cx);
            let one = "desk-17-a41c09";
            let two = "desk-18-a41c09";
            store.update(&mut vcx, |store, _| {
                store.tasks.insert(one.into(), task(one, "/tmp/test"));
                store.tasks.insert(two.into(), task(two, "/tmp/test"));
            });
            let choices = store.read_with(&vcx, |store, _| super::super::session_choices(store));
            let label = |id: &str| choices.iter().find(|c| c.id == id).unwrap().label();
            assert_ne!(label(one), label(two));
            // Même fin d'identifiant : un segment de plus ; sinon sa fin seule, toujours présente.
            assert!(label(one).ends_with(" · test · 17-a41c09"), "{}", label(one));
            assert!(label(two).ends_with(" · test · 18-a41c09"), "{}", label(two));
            assert!(label(A).ends_with(" · a · aaaaaa"), "{}", label(A));
        }

        /// UIX-A01 · Point 3 (recette RCSP, défaut 4). La vraie page : le choix de session montre
        /// le titre (`escape_invisible_message`) et le projet (`escape_invisible_text`) sous leur
        /// forme écrite, dans le bouton et son nom accessible ; le titre enregistré reste brut.
        /// En anglais puis en français. Doubles : harness simulé, plateforme GPUI de test.
        #[gpui_kit::test]
        fn uix_a01_choix_de_session_aux_noms_ecrits(cx: &mut TestAppContext) {
            use inser_agents::harness::{escape_invisible_message, escape_invisible_text};
            use inser_core::i18n::{Language, with_language};
            const ODD: &str = "desk-1797700000000-c0ffee";
            const TITLE: &str = "Supprime\u{202E}eriaf\u{200B} le\u{2800} fichier";
            let (store, _page, _mock, _fixture, mut vcx) = page(cx);
            store.update(&mut vcx, |s, cx| {
                s.tasks.insert(ODD.into(), task(ODD, "/synth/al\u{202E}\u{2800}ahp"));
                s.catalog = inser_agents::catalog::set_title(&s.catalog, ODD, Some(TITLE));
                cx.notify();
            });
            let (title, project) = (escape_invisible_message(TITLE), escape_invisible_text("al\u{202E}\u{2800}ahp"));
            assert!(title.contains("\\u{2800}") && project.contains("\\u{2800}"));
            for language in [Language::English, Language::French] {
                with_language(language, || settle(&mut vcx));
                let name = with_language(language, || label(&mut vcx, &format!("mcp-session-pick-{ODD}"))).expect("bouton de la session");
                assert_eq!(name, format!("{title} · {project} · c0ffee"), "{language:?}");
                assert!(!name.contains('\u{202E}') && !name.contains('\u{200B}'), "{language:?}");
            }
            store.read_with(&vcx, |s, _| assert_eq!(s.title_of(ODD), TITLE, "titre enregistré brut"));
        }

        #[gpui_kit::test]
        fn uix_a03_projet_de_la_session_choisie(cx: &mut TestAppContext) {
            use gpui_kit::test::TestWindowExt as _;
            use inser_core::i18n::{Language, with_language};
            let (store, page, _mock, _fixture, mut vcx) = page(cx);
            let path = "/synth/A\u{2800}B\u{202e}C";
            vcx.simulate_resize(gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(4000.)));
            store.update(&mut vcx, |s, cx| {
                s.tasks.get_mut(A).unwrap().repo = path.into();
                cx.notify();
            });
            for language in [Language::English, Language::French] {
                with_language(language, || {
                    settle(&mut vcx);
                    vcx.update(|w, cx| w.click(format!("mcp-session-pick-{A}"), cx));
                    settle(&mut vcx);
                    assert_eq!(label(&mut vcx, "mcp-session-project"), Some(inser_agents::derive::shown_project(path)));
                    page.read_with(&vcx, |p, cx| {
                        assert_eq!(p.presence.read(cx).slot(A).unwrap().read.as_ref().unwrap().project, path);
                    });
                });
            }
        }

        /// Revue RU86C-R01 : deux coordinateurs ayant chacun un travailleur `-w1`. La fin reste
        /// courte et distincte, et entière dans le bouton à 268 px, au plus grand texte permis.
        #[gpui_kit::test]
        fn travailleurs_de_meme_rang_au_plus_grand_texte(cx: &mut TestAppContext) {
            let (store, _page, _mock, _fixture, mut vcx) = page(cx);
            let workers = ["desk-1797600000000-eb830a-w1", "desk-1797600001000-a7c9ca-w1"];
            store.update(&mut vcx, |s, cx| {
                for (id, title) in workers.iter().zip(["Écrire les tests", "Relire le code"]) {
                    s.tasks.insert((*id).into(), task(id, &format!("/home/dev/src/{LONG_PROJECT}")));
                    s.catalog = inser_agents::catalog::set_title(&s.catalog, id, Some(title));
                }
                cx.notify();
            });
            let choices = store.read_with(&vcx, |store, _| super::super::session_choices(store));
            let suffix = |id: &str| choices.iter().find(|c| c.id == id).unwrap().suffix.clone();
            assert_eq!(workers.map(suffix), ["eb830a-w1", "a7c9ca-w1"]);
            vcx.update(|_, cx| inser_ui::appearance::set(cx, |a| a.font_size = 17));
            resize(&mut vcx, inser_ui::tokens::Density::Standard, 1280.0);
            let natural = workers.map(|id| natural(&mut vcx, "mcp-session-pick", id));
            for (density, width) in WIDTHS {
                resize(&mut vcx, density, width);
                for (id, w) in workers.iter().zip(natural) {
                    two_lines(&mut vcx, &format!("mcp-session-pick-{id}"), "mcp-session-pick", id, Some(w), &format!("{density:?} {width} {id}"));
                }
            }
        }

        /// Les cas de la décision « deux lignes » (US86, DEV-INS-122), réunis dans une même page.
        pub(crate) const LONG_PROJECT: &str = "plateforme-gestion-commandes-clients-web";
        pub(crate) const API_A: &str = "desk-1797600000000-eb830a";
        pub(crate) const API_B: &str = "desk-1797600001000-a7c9ca";
        const BARE_1: &str = "desk-1797600002000-c0ffee";
        const BARE_2: &str = "desk-1797600003000-d00d1e";
        pub(crate) const LONG_TITLE: &str = "desk-1797600004000-11aa22";
        const PROJECT_80: &str = "desk-1797600005000-33bb44";
        const ACCENTS: &str = "desk-1797600006000-55cc66";
        pub(crate) const ACCENTED: &str = "Réécrire l’accès « Préférences » — été 🌞 👩‍💻";

        /// Titre de 200 caractères (le maximum d'un renommage), accentué.
        pub(crate) fn title_200() -> String {
            "Élément après élément, vérifie l’accessibilité de la fenêtre ".chars().cycle().take(200).collect()
        }

        /// Projet de 80 caractères.
        fn project_80() -> String {
            "projet-tres-long-".chars().cycle().take(80).collect()
        }

        /// Ajoute les sessions des cas : « API A » et « API B » dans un projet long, deux sans
        /// titre du même projet, un titre de 200 caractères, un projet de 80 caractères, un
        /// titre accentué avec emoji (tiré de la première consigne, comme ailleurs), et A
        /// (projet d'une lettre, sans titre) déjà là.
        pub(crate) fn add_cases(store: &Entity<AgentsStore>, cx: &mut VisualTestContext) {
            use inser_agents::harness::Entry;
            use inser_agents::store::TaskLog;
            let long_project = format!("/home/dev/src/{LONG_PROJECT}");
            let first: Entry =
                serde_json::from_value(serde_json::json!({"seq": 1, "tsMs": 0, "role": "user", "content": [{"type": "text", "text": ACCENTED}]})).unwrap();
            store.update(cx, |s, cx| {
                for (id, repo) in [
                    (API_A, long_project.clone()),
                    (API_B, long_project.clone()),
                    (BARE_1, "/tmp/meme-projet".to_string()),
                    (BARE_2, "/tmp/meme-projet".to_string()),
                    (LONG_TITLE, long_project.clone()),
                    (PROJECT_80, format!("/tmp/{}", project_80())),
                    (ACCENTS, "/tmp/élan".to_string()),
                ] {
                    s.tasks.insert(id.into(), task(id, &repo));
                }
                for (id, title) in [(API_A, "API A".to_string()), (API_B, "API B".to_string()), (LONG_TITLE, title_200()), (PROJECT_80, "Court".to_string())] {
                    s.catalog = inser_agents::catalog::set_title(&s.catalog, id, Some(&title));
                }
                s.logs.insert(ACCENTS.into(), TaskLog { entries: vec![first], delta: None, loaded: true });
                cx.notify();
            });
        }

        /// Les largeurs réelles du groupe : minimum en densité standard (280 px), minimum en
        /// densité aérée (268 px), et une largeur ordinaire (le maximum de la page, 720 px).
        pub(crate) const WIDTHS: [(inser_ui::tokens::Density, f32); 3] =
            [(inser_ui::tokens::Density::Standard, 280.0), (inser_ui::tokens::Density::Comfortable, 268.0), (inser_ui::tokens::Density::Standard, 720.0)];

        pub(crate) type Bounds = gpui_kit::Bounds<gpui_kit::Pixels>;

        /// Les limites d'un élément, qui doit être unique dans la page.
        pub(crate) fn only(cx: &mut VisualTestContext, id: &str) -> Bounds {
            use gpui_kit::test::TestWindowExt as _;
            let id = id.to_string();
            cx.update(|w, cx| {
                w.render_frame(cx);
                let all = w.find_all(gpui_kit::SharedString::from(id.clone()));
                assert_eq!(all.len(), 1, "{id} : identifiant présent une seule fois");
                assert!(all[0].visible(), "{id} : visible");
                all[0].bounds()
            })
        }

        pub(crate) fn within(inner: Bounds, outer: Bounds) -> bool {
            inner.left() >= outer.left() - gpui_kit::px(0.5)
                && inner.right() <= outer.right() + gpui_kit::px(0.5)
                && inner.top() >= outer.top() - gpui_kit::px(0.5)
                && inner.bottom() <= outer.bottom() + gpui_kit::px(0.5)
        }

        /// Fenêtre de `width` px (la page y occupe toute la largeur, comme le groupe dans le
        /// panneau des réglages), à la densité donnée.
        pub(crate) fn resize(cx: &mut VisualTestContext, density: inser_ui::tokens::Density, width: f32) {
            cx.update(|_, cx| inser_ui::appearance::set(cx, |a| a.density = density));
            cx.simulate_resize(gpui_kit::size(gpui_kit::px(width), gpui_kit::px(6000.0)));
            settle(cx);
        }

        /// Un bouton de session à deux lignes, mesuré : le titre commence en haut à gauche du
        /// bouton et y reste, aussi large que quand rien ne presse ou coupé au bord du bouton ;
        /// « projet · suffixe » est dessous ; le suffixe est entier (sa largeur est celle qu'il
        /// a quand rien ne presse) et dans le bouton ; le projet s'arrête avant lui. `natural` :
        /// largeurs du titre et du suffixe à 1 280 px. Rend les limites du bouton.
        pub(crate) fn two_lines(cx: &mut VisualTestContext, button: &str, parts: &str, id: &str, natural: Option<(gpui_kit::Pixels, gpui_kit::Pixels)>, what: &str) -> Bounds {
            let (title_w, suffix_w) = (natural.map(|n| n.0), natural.map(|n| n.1));
            let b = only(cx, button);
            let title = only(cx, &format!("{parts}-title-{id}"));
            let project = only(cx, &format!("{parts}-project-{id}"));
            let suffix = only(cx, &format!("{parts}-suffix-{id}"));
            assert!(within(title, b), "{what} : titre {title:?} hors du bouton {b:?}");
            assert!(title.left() - b.left() <= gpui_kit::px(12.0) && title.size.width >= gpui_kit::px(20.0), "{what} : début du titre visible {title:?} dans {b:?}");
            if let Some(w) = title_w {
                // Entier s'il tient ; sinon coupé au bord (à un caractère et l'ellipse près).
                let room = b.size.width - gpui_kit::px(20.0);
                let ok = if w <= room { (title.size.width - w).abs() < gpui_kit::px(0.5) } else { title.size.width <= room && title.size.width >= room - gpui_kit::px(24.0) };
                assert!(ok, "{what} : titre de {:?}, attendu {w:?} borné par {b:?}", title.size.width);
            }
            assert!(within(suffix, b), "{what} : suffixe {suffix:?} hors du bouton {b:?}");
            assert!(suffix.top() >= title.bottom() - gpui_kit::px(0.5) && project.top() >= title.bottom() - gpui_kit::px(0.5), "{what} : deuxième ligne {project:?} {suffix:?} sous le titre {title:?}");
            assert!(project.left() >= b.left() && project.right() <= suffix.left(), "{what} : projet {project:?} avant le suffixe {suffix:?}");
            assert!(project.size.width >= gpui_kit::px(6.0), "{what} : début du projet visible {project:?}");
            if let Some(w) = suffix_w {
                assert!((suffix.size.width - w).abs() < gpui_kit::px(0.5), "{what} : suffixe coupé ({:?} au lieu de {w:?})", suffix.size.width);
            }
            b
        }

        /// Les largeurs (titre, suffixe) d'un bouton de session quand rien ne presse.
        pub(crate) fn natural(cx: &mut VisualTestContext, parts: &str, id: &str) -> (gpui_kit::Pixels, gpui_kit::Pixels) {
            (only(cx, &format!("{parts}-title-{id}")).size.width, only(cx, &format!("{parts}-suffix-{id}")).size.width)
        }

        /// US86 (DEV-INS-122), décision « deux lignes » : la vraie page rendue, FR et EN, aux
        /// largeurs réelles (280 px standard, 268 px aérée, 720 px). Chaque session : titre en
        /// ligne 1 (début visible), « projet · suffixe » en ligne 2, suffixe entier dans le
        /// bouton, bouton dans le groupe, nom accessible entier, identifiants uniques.
        #[gpui_kit::test]
        fn deux_lignes_aux_largeurs_reelles(cx: &mut TestAppContext) {
            use inser_core::i18n::{Language, with_language};
            let (store, page, _mock, _fixture, mut vcx) = page(cx);
            add_cases(&store, &mut vcx);
            page.update(&mut vcx, |p, cx| p.pick_session(API_A.into(), cx));
            settle(&mut vcx);
            let ids = [API_A, API_B, BARE_1, BARE_2, LONG_TITLE, PROJECT_80, ACCENTS, A, B];
            for (lang, untitled, selected) in [(Language::French, "Session sans titre", ", choisie"), (Language::English, "Untitled session", ", selected")] {
                // Les largeurs du titre et du suffixe quand rien ne presse, dans cette langue.
                resize(&mut vcx, inser_ui::tokens::Density::Standard, 1280.0);
                let natural: Vec<_> = with_language(lang, || ids.iter().map(|id| natural(&mut vcx, "mcp-session-pick", id)).collect());
                for (density, width) in WIDTHS {
                    with_language(lang, || {
                        resize(&mut vcx, density, width);
                        let picks = only(&mut vcx, "mcp-session-picks");
                        assert!((picks.size.width - gpui_kit::px(width)).abs() < gpui_kit::px(0.5), "le groupe mesure {width} px : {picks:?}");
                        for (id, w) in ids.iter().zip(&natural) {
                            let what = format!("{lang:?} {density:?} {width} {id}");
                            let b = two_lines(&mut vcx, &format!("mcp-session-pick-{id}"), "mcp-session-pick", id, Some(*w), &what);
                            assert!(within(b, picks), "{what} : bouton {b:?} hors du groupe {picks:?}");
                        }
                        let name = |vcx: &mut VisualTestContext, id: &str| label(vcx, &format!("mcp-session-pick-{id}")).unwrap();
                        assert_eq!(name(&mut vcx, API_A), format!("API A · {LONG_PROJECT} · eb830a{selected}"));
                        assert_eq!(name(&mut vcx, API_B), format!("API B · {LONG_PROJECT} · a7c9ca"));
                        assert_eq!(name(&mut vcx, BARE_1), format!("{untitled} · meme-projet · c0ffee"));
                        assert_eq!(name(&mut vcx, BARE_2), format!("{untitled} · meme-projet · d00d1e"));
                        assert_eq!(name(&mut vcx, LONG_TITLE), format!("{} · {LONG_PROJECT} · 11aa22", title_200()));
                        assert_eq!(name(&mut vcx, PROJECT_80), format!("Court · {} · 33bb44", project_80()));
                        assert_eq!(name(&mut vcx, ACCENTS), format!("{ACCENTED} · élan · 55cc66"));
                        assert_eq!(name(&mut vcx, A), format!("{untitled} · a · aaaaaa"));
                    });
                }
            }
            // Entre deux tailles, rien ne se perd : choisir B reste possible à 268 px.
            vcx.update(|w, cx| {
                use gpui_kit::test::TestWindowExt as _;
                w.render_frame(cx);
                w.click(gpui_kit::SharedString::from(format!("mcp-session-pick-{API_B}")), cx);
            });
            settle(&mut vcx);
            assert_eq!(page.read_with(&vcx, |p, _| p.session.clone()).as_deref(), Some(API_B));
        }

        fn kinds(page: &Entity<McpPage>, cx: &mut VisualTestContext, task: &str) -> Vec<McpStatusKind> {
            let presence = page.read_with(cx, |p, _| p.presence.clone());
            presence.read_with(cx, |p, _| p.slot(task).and_then(|s| s.read.as_ref()).map(|r| r.servers.iter().map(|s| s.status.kind()).collect()).unwrap_or_default())
        }

        /// Rendue : choisir A relit ses cinq états ; connecter `docs` dans A le rend connecté ; B,
        /// choisie ensuite, reste en attente ; reprendre une entrée du catalogue ne fait que
        /// remplir le formulaire. Aucune écriture du fichier, aucune sonde.
        #[gpui_kit::test]
        fn page_rendue_deux_sessions(cx: &mut TestAppContext) {
            let (_store, page, mock, fixture, mut vcx) = page(cx);
            page.update(&mut vcx, |p, cx| p.pick_session(A.into(), cx));
            settle(&mut vcx);
            assert_eq!(kinds(&page, &mut vcx, A).len(), 5);
            let presence = page.read_with(&vcx, |p, _| p.presence.clone());
            presence.update(&mut vcx, |p, cx| p.connect(A, "docs", cx).detach());
            settle(&mut vcx);
            assert_eq!(kinds(&page, &mut vcx, A)[0], McpStatusKind::Connected);
            page.update(&mut vcx, |p, cx| p.pick_session(B.into(), cx));
            settle(&mut vcx);
            assert_eq!(kinds(&page, &mut vcx, B), [McpStatusKind::Pending]);
            assert_eq!(fixture.statuses(B), [server("docs", McpStatus::Pending)]);
            for m in ["harness_mcp_add", "harness_mcp_remove", "harness_mcp_enable", "harness_mcp_probe"] {
                assert!(mock.calls_to(m).is_empty(), "{m}");
            }
        }

        fn entry(id: &str) -> CatalogConnector {
            CATALOG.iter().find(|e| e.id == id).copied().unwrap()
        }

        fn verdict_of(page: &Entity<McpPage>, cx: &mut VisualTestContext, id: &str) -> Verdict {
            page.read_with(cx, |p, cx| {
                let settings = p.store.read(cx).mcp.settings.clone();
                verdict(&entry(id), p.catalog_context(settings.as_ref(), cx))
            })
        }

        /// AC-37.1 et AC-37.2, rendus : le simulateur déclare déjà `fetch` (même définition) et
        /// un `github` stdio (autre définition). Le premier est « déjà présent », le second en
        /// conflit, rien n'est repris ni écrasé ; `filesystem` se reprend dans le formulaire,
        /// l'ajout attend le dossier, puis seul « Ajouter » écrit.
        #[gpui_kit::test]
        fn page_rendue_catalogue(cx: &mut TestAppContext) {
            let (store, page, mock, _fixture, mut vcx) = page(cx);
            let fetch = verdict_of(&page, &mut vcx, "fetch");
            assert!(matches!(fetch, Verdict::AlreadyPresent { .. }), "{fetch:?}");
            let conflict = verdict_of(&page, &mut vcx, "github");
            assert!(matches!(&conflict, Verdict::Conflict { differences, .. } if differences.contains(&Difference::Transport)), "{conflict:?}");
            for id in ["fetch", "github", "filesystem"] {
                page.update(&mut vcx, |p, cx| {
                    p.reviewing = Some(CATALOG.iter().find(|e| e.id == id).unwrap().id);
                    cx.notify();
                });
                settle(&mut vcx);
            }
            // Refus : une entrée en conflit ne remplit rien.
            page.update_in(&mut vcx, |p, w, cx| p.use_entry(entry("github"), w, cx));
            assert!(page.read_with(&vcx, |p, _| !p.adding && p.from_catalog.is_none()));
            let before = store.read_with(&vcx, |s, _| s.mcp.settings.clone());
            page.update_in(&mut vcx, |p, w, cx| p.use_entry(entry("filesystem"), w, cx));
            settle(&mut vcx);
            page.read_with(&vcx, |p, cx| {
                assert!(p.adding && p.from_catalog == Some(entry("filesystem")));
                let d = p.current_draft(cx);
                assert_eq!((d.name.as_str(), d.command.as_str()), ("filesystem", "npx"));
                assert_eq!(p.catalog_hold(cx), ["Add each allowed folder as an argument."]);
            });
            // Sans dossier : « Ajouter » ne part pas.
            page.update_in(&mut vcx, |p, w, cx| p.submit(w, cx));
            settle(&mut vcx);
            assert!(mock.calls_to("harness_mcp_add").is_empty());
            assert_eq!(store.read_with(&vcx, |s, _| s.mcp.settings.clone()), before);
            let area = page.read_with(&vcx, |p, _| p.args.as_ref().map(|(a, _)| a.clone())).unwrap();
            area.update_in(&mut vcx, |a, w, cx| a.set_value("-y\n@modelcontextprotocol/server-filesystem\n/projets/a".to_string(), w, cx));
            settle(&mut vcx);
            assert!(page.read_with(&vcx, |p, cx| p.catalog_hold(cx).is_empty()));
            page.update_in(&mut vcx, |p, w, cx| p.submit(w, cx));
            settle(&mut vcx);
            let sent = mock.calls_to("harness_mcp_add");
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0]["name"], "filesystem");
            assert!(mock.calls_to("harness_mcp_enable").is_empty() && mock.calls_to("harness_mcp_remove").is_empty());
            // Relu : désormais « déjà présent », les autres déclarations sont intactes.
            assert!(matches!(verdict_of(&page, &mut vcx, "filesystem"), Verdict::AlreadyPresent { .. }));
            let after = store.read_with(&vcx, |s, _| s.mcp.settings.clone()).unwrap();
            for name in ["fetch", "github", "docs"] {
                let old = before.as_ref().unwrap().servers.iter().find(|s| s.name == name);
                assert_eq!(after.servers.iter().find(|s| s.name == name), old, "{name}");
            }
        }

        fn label(cx: &mut VisualTestContext, id: &str) -> Option<String> {
            use gpui_kit::test::TestWindowExt as _;
            let id = id.to_string();
            cx.update(|w, cx| {
                w.render_frame(cx);
                w.try_find(gpui_kit::SharedString::from(id)).and_then(|e| e.label().map(str::to_string))
            })
        }

        /// US86 (DEV-INS-122/123) : la vraie page rendue, en français et en anglais, à partir de
        /// statuts sous leur forme sur le fil (`harness_mcp_statuses`). `disabled` est la réponse
        /// relevée telle quelle sur le Kernel 0.6.8 (`proofs/V06-A01/mcp-kernel-068.json`) ;
        /// `needs_auth` et `failed` suivent la forme du contrat (le Kernel réel ne les a pas
        /// rendus pendant la recette). Un état traduit n'est jamais suivi du texte libre de
        /// l'hôte : s'il redit l'état, il n'apparaît pas ; s'il apporte un détail, il s'affiche
        /// à part, comme message de l'hôte.
        #[gpui_kit::test]
        fn page_rendue_message_de_l_hote(cx: &mut TestAppContext) {
            use inser_agents::harness::McpServerStatus;
            use inser_core::i18n::{Language, with_language};
            use serde_json::json;

            const T: &str = "desk-1797540000000-aaa001";
            let (store, page, _mock, fixture, mut vcx) = page(cx);
            // Toute la page tient dans la fenêtre : la section des sessions est en bas.
            vcx.simulate_resize(gpui_kit::size(gpui_kit::px(1280.0), gpui_kit::px(4000.0)));
            store.update(&mut vcx, |s, cx| {
                s.tasks.insert(T.into(), task(T, "/tmp/repo-0"));
                cx.notify();
            });
            let wire = |v: serde_json::Value| -> McpServerStatus { serde_json::from_value(v).unwrap() };
            fixture.add(T, wire(json!({"id": "mcp:9cf95f8768a2401fd50a768785ab7614dbe46a03", "name": "temoin", "status": {"status": "disabled"}})));
            fixture.add(T, wire(json!({"id": "mcp:locked", "name": "locked", "status": {"status": "needs_auth", "error": "Authorization required."}})));
            fixture.add(T, wire(json!({"id": "mcp:broken", "name": "broken", "status": {"status": "failed", "error": "The server exited."}})));
            page.update(&mut vcx, |p, cx| p.pick_session(T.into(), cx));
            settle(&mut vcx);
            let read = |vcx: &mut VisualTestContext| {
                [
                    "mcp-session-server-mcp:locked",
                    "mcp-session-host-message-mcp:locked",
                    "mcp-session-server-mcp:broken",
                    "mcp-session-host-message-mcp:broken",
                    "mcp-session-server-mcp:9cf95f8768a2401fd50a768785ab7614dbe46a03",
                    "mcp-session-host-message-mcp:9cf95f8768a2401fd50a768785ab7614dbe46a03",
                ]
                .map(|id| label(vcx, id))
            };
            let fr = with_language(Language::French, || read(&mut vcx));
            assert_eq!(fr[0].as_deref(), Some("locked : autorisation requise"), "pas de « Authorization required. » à la suite");
            assert_eq!(fr[1], None, "le texte de l'hôte qui redit l'état n'est pas répété");
            assert_eq!(fr[2].as_deref(), Some("broken : en erreur"));
            assert_eq!(fr[3].as_deref(), Some("Message de l’hôte : The server exited."));
            assert_eq!(fr[4].as_deref(), Some("temoin : désactivé dans cette session"));
            assert_eq!(fr[5], None);
            let en = with_language(Language::English, || read(&mut vcx));
            assert_eq!(en[0].as_deref(), Some("locked: authorization required"));
            assert_eq!(en[1], None);
            assert_eq!(en[2].as_deref(), Some("broken: error"));
            assert_eq!(en[3].as_deref(), Some("Host message: The server exited."));
            assert_eq!(en[4].as_deref(), Some("temoin: disabled in this session"));
            assert_eq!(en[5], None);
        }

        /// Sans les opérations par tâche annoncées, la section le dit et rien ne part.
        #[gpui_kit::test]
        fn page_rendue_sans_protocole(cx: &mut TestAppContext) {
            let (store, page, mock, _fixture, mut vcx) = page(cx);
            store.update(&mut vcx, |s, cx| {
                s.harness_methods = None;
                cx.notify();
            });
            page.update(&mut vcx, |p, cx| p.pick_session(A.into(), cx));
            settle(&mut vcx);
            assert!(mock.calls_to("harness_mcp_statuses").is_empty());
            let presence = page.read_with(&vcx, |p, _| p.presence.clone());
            assert!(presence.read_with(&vcx, |p, _| p.slot(A).is_some_and(|s| s.unsupported)));
        }
    }

    /// L'infobulle d'un bouton de session donne le titre entier (puis l'indication du geste).
    #[test]
    fn infobulle_titre_entier() {
        let title: String = "Élément très long 🌞 ".chars().cycle().take(200).collect();
        let choice = SessionChoice { id: "desk-1-aaaaaa".into(), title: title.clone(), project: "p".into(), suffix: "aaaaaa".into() };
        assert_eq!(choice.label(), format!("{title} · p · aaaaaa"));
        let button = SessionButton::new("b", "b", choice.clone(), choice.label(), |_, _, _| {});
        assert_eq!(button.tip(), title);
        assert_eq!(button.hint("Rien n’est envoyé.").tip(), format!("{title}\nRien n’est envoyé."));
    }

    /// Les actions suivent l'annonce du harness ; ni l'inconnu ni l'autorisation n'en proposent.
    #[test]
    fn actions_proposees() {
        assert_eq!(offered(McpStatusKind::Connected, caps(true, true)), Some(TaskAction::Disconnect));
        assert_eq!(offered(McpStatusKind::Failed, caps(true, true)), Some(TaskAction::Connect));
        assert_eq!(offered(McpStatusKind::Disabled, caps(false, true)), None);
        assert_eq!(offered(McpStatusKind::Connected, caps(true, false)), None);
        assert_eq!(offered(McpStatusKind::NeedsAuth, caps(true, true)), None);
        assert_eq!(offered(McpStatusKind::Unknown, caps(true, true)), None);
    }
}
