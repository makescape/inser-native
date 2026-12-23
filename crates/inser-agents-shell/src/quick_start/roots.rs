//! US19 · dossiers supplémentaires de la nouvelle session. Le menu du projet ajoute des dossiers à
//! la racine principale ; le panneau montre, pour chaque racine, son rôle, l'accès réel, la
//! destination Git et ce que l'hôte en dit. Le départ multi-dépôt est refusé tant que la garde
//! ([`StartGate`]) n'est pas levée et que le store ne transmet pas `extraDirectories`.
//! Un seul dépôt : rien ne change.

use gpui_kit::{ElementId, Global, KeyBinding, actions};
use inser_agents::harness::{ExtraDirectories, HarnessStatus};
use inser_agents::new_session::roots::{
    GateRefusal, Probe, ProbeError, RootAttribution, RootCandidate, RootHost, RootKey, RootLine, RootPlan, RootRole, StartGate, local_probe,
    plan_roots,
};

use super::*;

actions!(
    agents_quick_start,
    [
        /// Ajouter des dossiers à la session (Ctrl+Maj+O).
        AddExtraFolder,
        /// Retirer le dernier dossier supplémentaire (Ctrl+Maj+Retour arrière).
        RemoveExtraFolder,
        /// Confirmer l'accès direct aux dossiers supplémentaires retenus (Ctrl+Maj+Y).
        AllowDirectAccess
    ]
);

/// Contexte clavier de l'écran « nouvelle session ».
pub(crate) const KEY_CONTEXT: &str = "QuickStart";

/// `NewTask` et `connect.rs` n'envoient pas encore `extraDirectories` : même une garde levée ne
/// démarre pas une session multi-dépôt (un tableau ignoré perdrait des racines sans rien dire).
const STORE_SENDS_EXTRA_DIRECTORIES: bool = false;

struct KeysBound;

impl Global for KeysBound {}

/// Raccourcis du panneau, posés une fois.
pub(crate) fn bind_keys(cx: &mut App) {
    if cx.has_global::<KeysBound>() {
        return;
    }
    cx.set_global(KeysBound);
    let ctx = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-o", AddExtraFolder, ctx),
        KeyBinding::new("ctrl-shift-backspace", RemoveExtraFolder, ctx),
        KeyBinding::new("ctrl-shift-y", AllowDirectAccess, ctx),
    ]);
}

type ReadKey = (Option<String>, Vec<String>, u32, RootHost);

#[derive(Clone)]
struct ReadDone {
    status: Result<HarnessStatus, String>,
    primary: Probe,
    extras: Vec<RootCandidate>,
}

/// Les dossiers supplémentaires choisis et ce que l'hôte en a dit, pour une clé
/// `(projet, dossiers, relecture, hôte)` : une réponse pour une autre clé n'est jamais montrée.
#[derive(Default)]
pub(super) struct ExtraRoots {
    pub(super) extras: Vec<String>,
    read: Option<(ReadKey, Option<ReadDone>)>,
    /// L'accord sur l'accès direct, lié à la liste exacte des racines retenues.
    ack: Vec<RootKey>,
    task: Option<Task<()>>,
}

/// Ce que l'écran sait des racines.
pub(crate) enum RootsView {
    /// Aucun dossier supplémentaire : le départ actuel.
    Mono,
    NoPrimary,
    Checking,
    Ready { plan: RootPlan, gate: StartGate },
}

impl QuickStart {
    fn session_host(&self, cx: &App) -> RootHost {
        if self.store.read(cx).bash_paths_remote() { RootHost::Remote } else { RootHost::Local }
    }

    fn roots_key(&self, cx: &App) -> ReadKey {
        let repo = self.store.read(cx).draft_project(self.slot).cloned();
        (repo, self.roots.extras.clone(), self.reread, self.session_host(cx))
    }

    /// Relit le statut de l'hôte (négociation), ce qu'il dit de chaque dossier et la sonde locale.
    pub(super) fn read_roots(&mut self, cx: &mut Context<Self>) {
        if self.roots.extras.is_empty() {
            self.roots.read = None;
            self.roots.task = None;
            return;
        }
        let key = self.roots_key(cx);
        if self.roots.read.as_ref().is_some_and(|(k, _)| k == &key) {
            return;
        }
        self.roots.read = Some((key.clone(), None));
        let Some(primary) = key.0.clone() else { return };
        let client = harness_client(cx);
        let status = client.harness_status();
        let extras = key.1.clone();
        let kinds: Vec<_> = extras.iter().map(|p| client.folder_kind(p.clone())).collect();
        let paths: Vec<String> = std::iter::once(primary).chain(extras.iter().cloned()).collect();
        let probes = cx.background_executor().spawn(async move { paths.iter().map(|p| local_probe(p)).collect::<Vec<_>>() });
        self.roots.task = Some(cx.spawn(async move |this, cx| {
            let status = status.await;
            let mut views = Vec::with_capacity(kinds.len());
            for kind in kinds {
                views.push(match kind.await {
                    Ok(kind) => FolderState::Ready(kind),
                    Err(e) => FolderState::Error(e),
                });
            }
            let mut probes = probes.await.into_iter();
            let primary = probes.next().unwrap_or(Err(ProbeError::Unreadable));
            let extras = extras
                .into_iter()
                .zip(probes)
                .zip(views)
                .map(|((requested, probe), view)| RootCandidate { requested, probe, host_view: Some(view) })
                .collect();
            this.update(cx, |this, cx| {
                if this.roots.read.as_ref().is_some_and(|(k, _)| k == &key) {
                    this.roots.read = Some((key, Some(ReadDone { status, primary, extras })));
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub(crate) fn roots_view(&self, cx: &mut App) -> RootsView {
        if self.roots.extras.is_empty() {
            return RootsView::Mono;
        }
        let key = self.roots_key(cx);
        let Some(repo) = key.0.clone() else { return RootsView::NoPrimary };
        let Some((read_key, Some(done))) = &self.roots.read else { return RootsView::Checking };
        if read_key != &key {
            return RootsView::Checking;
        }
        let primary = RootCandidate { requested: repo.clone(), probe: done.primary.clone(), host_view: self.folder_state(Some(&repo), cx) };
        let plan = plan_roots(key.3, &primary, &done.extras);
        let (negotiation, attribution) = match &done.status {
            Ok(status) => (status.extra_directories(), RootAttribution::of(status)),
            Err(_) => (ExtraDirectories::Unavailable, RootAttribution::Unproven),
        };
        let gate = plan.gate(negotiation, attribution, &self.roots.ack);
        RootsView::Ready { plan, gate }
    }

    /// Rien ne part avec des dossiers supplémentaires sans garantie prouvée ni transport.
    pub(super) fn roots_allow_send(&self, cx: &mut App) -> bool {
        match self.roots_view(cx) {
            RootsView::Mono | RootsView::Ready { gate: StartGate::Mono, .. } => true,
            RootsView::Ready { gate: StartGate::Multi { .. }, .. } => STORE_SENDS_EXTRA_DIRECTORIES,
            _ => false,
        }
    }

    /// Le menu du projet le propose : un projet est choisi sur cette machine.
    pub(super) fn can_add_extra_folder(&self, cx: &App) -> bool {
        self.store.read(cx).draft_project(self.slot).is_some() && self.session_host(cx) == RootHost::Local
    }

    pub(super) fn add_extra_folder(&mut self, cx: &mut Context<Self>) {
        if !self.can_add_extra_folder(cx) {
            return;
        }
        self.intent += 1;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(tr("Add folders to this session", "Ajouter des dossiers à cette session").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            this.update(cx, |q, cx| {
                q.intent += 1;
                q.roots.extras.extend(paths.into_iter().map(|p| p.to_string_lossy().into_owned()));
                q.roots.ack.clear();
                q.read_roots(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn remove_extra_folder(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.roots.extras.len() {
            self.intent += 1;
            self.roots.extras.remove(index);
            self.roots.ack.clear();
            self.read_roots(cx);
            cx.notify();
        }
    }

    pub(super) fn keep_primary_only(&mut self, cx: &mut Context<Self>) {
        self.intent += 1;
        self.roots.extras.clear();
        self.roots.ack.clear();
        self.read_roots(cx);
        cx.notify();
    }

    /// Prépare une autre session : ce dossier devient le projet de ce brouillon, seul.
    fn use_folder_alone(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.roots.extras.get(index).cloned() else { return };
        self.keep_primary_only(cx);
        self.choose_project(Some(path), window, cx);
    }

    fn allow_direct_access(&mut self, cx: &mut Context<Self>) {
        if let RootsView::Ready { plan, gate: StartGate::Refused(why) } = self.roots_view(cx)
            && why == [GateRefusal::DirectAccessUnconfirmed]
        {
            self.intent += 1;
            self.roots.ack = plan.direct_keys();
            cx.notify();
        }
    }

    pub(super) fn on_add_extra_folder(&mut self, _: &AddExtraFolder, _: &mut Window, cx: &mut Context<Self>) {
        self.add_extra_folder(cx);
    }

    pub(super) fn on_remove_extra_folder(&mut self, _: &RemoveExtraFolder, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(last) = self.roots.extras.len().checked_sub(1) {
            self.remove_extra_folder(last, cx);
        }
    }

    pub(super) fn on_allow_direct_access(&mut self, _: &AllowDirectAccess, _: &mut Window, cx: &mut Context<Self>) {
        self.allow_direct_access(cx);
    }

    /// Le panneau des racines, au-dessus du champ ; `None` pour une session mono-dépôt.
    pub(super) fn roots_panel(&self, th: &ThreadTheme, tokens: &inser_ui::Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        let view = self.roots_view(cx);
        let size = typography::scaled(typography::size::XS, cx);
        let (fg, ring) = (tokens.fg, tokens.accent);
        fn status_note(id: &'static str, text: String, color: impl Into<gpui_kit::Hsla>, size: gpui_kit::Pixels) -> AnyElement {
            div().id(id).test_support().role(gpui_kit::Role::Status).aria_label(text.clone()).px(px(4.0)).text_size(size).text_color(color.into()).child(text).into_any_element()
        }
        let note = |id, text, color: gpui_kit::Rgba| status_note(id, text, color, size);
        let (plan, gate) = match view {
            RootsView::Mono => return None,
            RootsView::NoPrimary => {
                let text = tr("Choose the primary project first, or remove the additional folders.", "Choisis d’abord le projet principal, ou retire les dossiers supplémentaires.");
                return Some(
                    div()
                        .mb(px(10.0))
                        .flex()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(note("quick-start-roots-no-primary", text.into(), th.destructive))
                        .child(root_action("quick-start-roots-clear".into(), tr("Remove additional folders", "Retirer les dossiers supplémentaires"), fg, ring, cx.listener(|q, _, _, cx| q.keep_primary_only(cx))))
                        .into_any_element(),
                );
            }
            RootsView::Checking => {
                return Some(div().mb(px(10.0)).child(note("quick-start-roots-checking", tr("Checking the folders with the host…", "Vérification des dossiers par l’hôte…").into(), th.muted_fg)).into_any_element());
            }
            RootsView::Ready { plan, gate } => (plan, gate),
        };
        let rows: Vec<AnyElement> = plan.lines.iter().enumerate().map(|(i, line)| self.root_row(i, line, &plan, th, tokens, cx)).collect();
        let mut footer: Vec<AnyElement> = Vec::new();
        match &gate {
            StartGate::Refused(why) => {
                let text = why.iter().map(|r| r.text(&plan)).collect::<Vec<_>>().join(" ");
                footer.push(note("quick-start-roots-refusal", text, th.destructive));
                let mut actions = vec![root_action(
                    "quick-start-roots-keep-primary".into(),
                    tr("Keep only the primary project", "Garder seulement le projet principal"),
                    fg,
                    ring,
                    cx.listener(|q, _, _, cx| q.keep_primary_only(cx)),
                )];
                if why == &[GateRefusal::DirectAccessUnconfirmed] {
                    actions.push(root_action(
                        "quick-start-roots-allow-direct".into(),
                        tr("Allow direct access", "Autoriser l’accès direct"),
                        fg,
                        ring,
                        cx.listener(|q, _, _, cx| q.allow_direct_access(cx)),
                    ));
                }
                footer.push(div().flex().flex_wrap().gap(px(10.0)).px(px(4.0)).children(actions).into_any_element());
            }
            StartGate::Mono => footer.push(note(
                "quick-start-roots-mono",
                tr("Only the primary project remains. The session starts with it alone.", "Seul le projet principal reste. La session démarre avec lui seul.").into(),
                th.muted_fg,
            )),
            StartGate::Multi { .. } if !STORE_SENDS_EXTRA_DIRECTORIES => footer.push(note(
                "quick-start-roots-not-wired",
                tr(
                    "Starting with additional folders isn’t available in this version. Keep only the primary project or start one session per repository.",
                    "Le départ avec des dossiers supplémentaires n’est pas disponible dans cette version. Garde seulement le projet principal ou démarre une session par dépôt.",
                )
                .into(),
                th.destructive,
            )),
            StartGate::Multi { .. } => {}
        }
        Some(
            div()
                .id("quick-start-roots")
                .test_support()
                .role(gpui_kit::Role::Group)
                .aria_label(tr("Session folders", "Dossiers de la session"))
                .mb(px(10.0))
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(div().id("quick-start-roots-list").role(gpui_kit::Role::List).flex().flex_col().gap(px(4.0)).children(rows))
                .children(footer)
                .into_any_element(),
        )
    }

    fn root_row(&self, index: usize, line: &RootLine, plan: &RootPlan, th: &ThreadTheme, tokens: &inser_ui::Tokens, cx: &mut Context<Self>) -> AnyElement {
        let blocked = line.state.blocks();
        let name = line.name();
        let head = format!("{name} · {}", line.role_text());
        let details = [line.access_text(), line.git_text(), line.state_text(plan)];
        let label = format!("{head} · {}", details.join(" · "));
        let icon = if line.git == Some(inser_agents::new_session::roots::GitDestination::NoRepository) { Lucide::Folder } else { Lucide::FolderGit2 };
        let (fg, ring) = (tokens.fg, tokens.accent);
        let mut actions = Vec::new();
        if line.role == RootRole::Extra {
            let extra = index - 1;
            actions.push(root_action(
                ("quick-start-root-remove", index).into(),
                tr("Remove", "Retirer"),
                fg,
                ring,
                cx.listener(move |q, _, _, cx| q.remove_extra_folder(extra, cx)),
            ));
            if blocked {
                actions.push(root_action(
                    ("quick-start-root-alone", index).into(),
                    tr("Use it alone", "L’utiliser seul"),
                    fg,
                    ring,
                    cx.listener(move |q, _, w, cx| q.use_folder_alone(extra, w, cx)),
                ));
            }
        }
        div()
            .id(("quick-start-root", index))
            .test_support()
            .role(gpui_kit::Role::ListItem)
            .aria_label(label)
            .flex()
            .flex_wrap()
            .items_start()
            .gap(px(6.0))
            .px(px(4.0))
            .text_size(typography::scaled(typography::size::XS, cx))
            .text_color(if blocked { th.destructive } else { th.muted_fg })
            .child(div().mt(px(1.0)).flex_none().child(Icon::new(icon).with_size(px(14.0))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(200.0))
                    .child(div().text_color(th.foreground).child(head))
                    .children(details.into_iter().map(|d| div().child(d))),
            )
            .when(!actions.is_empty(), |d| d.child(div().flex().flex_none().gap(px(10.0)).children(actions)))
            .into_any_element()
    }
}

/// Une action en texte, focalisable au clavier (comme `text_action`, avec un identifiant indexé).
fn root_action(
    id: ElementId,
    label: &'static str,
    fg: impl Into<gpui_kit::Hsla>,
    ring: gpui_kit::Rgba,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = fg.into();
    Button::new(id)
        .accessibility_label(label)
        .focus_visible(move |d| d.shadow(vec![focus_ring(ring)]))
        // 2 px autour du texte et l'interligne qui contient les jambages : l'anneau de focus,
        // intérieur, ne passe pas sous les lettres.
        .p(px(2.0))
        .line_height(gpui_kit::relative(1.3))
        .rounded(px(4.0))
        .flex_none()
        .text_color(fg)
        .cursor_pointer()
        .hover(|d| d.underline())
        .on_click(on_click)
        .child(label)
        .into_any_element()
}
