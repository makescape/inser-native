//! US19 · dossiers supplémentaires de la nouvelle session. Le menu du projet ajoute des dossiers à
//! la racine principale ; le panneau montre, pour chaque racine, son rôle, l'accès réel, la
//! destination Git et ce que l'hôte en dit. Le départ multi-dépôt est refusé tant que la garde
//! ([`StartGate`]) n'est pas levée ; il emporte alors les dossiers montrés ([`Departure`]).
//! Un seul dépôt : rien ne change.

use gpui_kit::{ElementId, Global, KeyBinding, actions};
use inser_agents::harness::{ExtraDirectories, HarnessStatus};
use inser_agents::new_session::roots::{
    Departure, GateRefusal, Probe, ProbeError, RootAttribution, RootCandidate, RootHost, RootKey, RootLine, RootPlan, RootRole, StartGate, local_probe,
    RootState, plan_roots,
};

use inser_ui::TokensExt as _;

use super::*;

/// Résultat du sélecteur pour la seule fixture D34, jamais constructible depuis une touche ou du JSON.
#[cfg(feature = "automation")]
#[derive(Clone, Debug, PartialEq, gpui_kit::Action)]
#[action(namespace = agents_quick_start, no_json, no_register)]
pub(super) struct PickTestFolder {
    project_dir: std::path::PathBuf,
}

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

type ReadKey = (Option<String>, Vec<String>, u32, RootHost, u64, String);

struct OpeningDrafts {
    key: ReadKey,
    shown: RootPlan,
    intent: u64,
}

#[derive(Clone)]
struct ReadDone {
    status: Result<HarnessStatus, String>,
    primary: Probe,
    extras: Vec<RootCandidate>,
}

/// Les dossiers supplémentaires choisis et ce que l'hôte en a dit, pour une clé
/// incluant le profil et l’abonnement : une réponse pour une autre clé n'est jamais montrée.
#[derive(Default)]
pub(super) struct ExtraRoots {
    pub(super) extras: Vec<String>,
    generation: u64,
    read: Option<(ReadKey, Option<ReadDone>)>,
    /// L'accord sur l'accès direct, lié à la liste exacte des racines retenues.
    ack: Vec<RootKey>,
    task: Option<Task<()>>,
    opening: Option<OpeningDrafts>,
    error: Option<String>,
}

/// Ce que l'écran sait des racines.
pub(crate) enum RootsView {
    /// Aucun dossier supplémentaire : le départ actuel.
    Mono,
    /// La consigne a survécu à sa sélection de dossiers.
    Review,
    NoPrimary,
    Checking,
    Ready { plan: RootPlan, gate: StartGate },
}

impl QuickStart {
    fn session_host(&self, cx: &App) -> RootHost {
        if self.store.read(cx).bash_paths_remote() { RootHost::Remote } else { RootHost::Local }
    }

    fn roots_key(&self, cx: &App) -> ReadKey {
        let s = self.store.read(cx);
        (s.draft_project(self.slot).cloned(), self.roots.extras.clone(), self.reread, self.session_host(cx), s.epoch, s.draft_profile())
    }

    pub(super) fn has_folder_selection(&self, cx: &App) -> bool {
        !self.roots.extras.is_empty() || self.drafts.read(cx).needs_folder_review(self.slot.key())
    }

    /// Une sélection peut précéder la première frappe ou pièce jointe. Si le
    /// brouillon a été supprimé, le suivant ne reprend jamais l’ancienne sélection.
    pub(super) fn sync_folder_review(&mut self, cx: &mut Context<Self>) {
        if self.roots.extras.is_empty() {
            return;
        }
        let key = self.slot.key();
        let drafts = self.drafts.read(cx);
        if self.roots.generation != drafts.draft_generation(key) {
            self.roots = ExtraRoots::default();
            return;
        }
        let required = !inser_agents::compose::drafts::is_empty_draft(drafts.drafts.get(key))
            && !matches!(self.roots_view(cx), RootsView::Ready { gate: StartGate::Mono, .. });
        if required != self.drafts.read(cx).needs_folder_review(key) {
            self.drafts.update(cx, |d, cx| d.set_folder_review(key, required, cx));
        }
    }

    /// Relit le statut de l'hôte (négociation), ce qu'il dit de chaque dossier et la sonde locale.
    pub(super) fn read_roots(&mut self, cx: &mut Context<Self>) {
        if self.roots.extras.is_empty() {
            self.roots.read = None;
            self.roots.task = None;
            self.roots.opening = None;
            self.roots.error = None;
            return;
        }
        let key = self.roots_key(cx);
        if let Some((previous, _)) = &self.roots.read {
            if previous.0 != key.0 || previous.3 != key.3 || previous.5 != key.5 {
                // Ne pas même transmettre un ancien chemin au nouvel hôte.
                self.roots = ExtraRoots::default();
                return;
            }
            if previous.4 != key.4 {
                self.roots.ack.clear();
            }
        }
        if self.roots.read.as_ref().is_some_and(|(k, _)| k == &key) {
            return;
        }
        self.roots.error = None;
        if self.roots.opening.as_ref().is_some_and(|request| request.key != key) {
            self.roots.opening = None;
        }
        self.roots.read = Some((key.clone(), None));
        self.sync_folder_review(cx);
        if self.roots.extras.is_empty() {
            return;
        }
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
                    this.sync_folder_review(cx);
                    this.finish_repository_drafts(cx);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn can_open_repository_drafts(&self, plan: &RootPlan, cx: &App) -> bool {
        let store = self.store.read(cx);
        !self.busy && self.send_when_read.is_none() && self.imports.is_none() && self.comparison.is_none()
            && store.connected && store.link == HarnessLink::Ready && !store.switching_harness() && store.read_only_service().is_none()
            && self.roots.read.as_ref().is_some_and(|(_, done)| done.as_ref().is_some_and(|d| d.status.as_ref().is_ok_and(|s| s.available)))
            && plan.session_host == RootHost::Local
            && plan.lines.iter().all(|l| !l.state.blocks() && l.identity.as_ref().is_some_and(|id| id.repository.is_some()))
            && plan.lines.iter().skip(1).any(|l| l.state == RootState::Retained)
    }

    fn open_repository_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let RootsView::Ready { plan, gate: StartGate::Refused(_) } = self.roots_view(cx) else { return };
        if self.roots.opening.is_some() || !self.can_open_repository_drafts(&plan, cx) {
            return;
        }
        self.focus(window, cx);
        self.intent += 1;
        self.reread = self.reread.wrapping_add(1);
        self.read_folder(cx);
        self.roots.opening = Some(OpeningDrafts { key: self.roots_key(cx), shown: plan, intent: self.intent });
        self.read_roots(cx);
        cx.notify();
    }

    /// La sonde locale et les lectures du dossier principal et des autres dossiers se terminent
    /// dans n’importe quel ordre. Seule la dernière réponse de cette sélection peut ouvrir les volets.
    pub(super) fn finish_repository_drafts(&mut self, cx: &mut Context<Self>) {
        if self.roots.opening.is_none() {
            return;
        }
        let RootsView::Ready { plan, gate } = self.roots_view(cx) else { return };
        if plan.lines.iter().any(|line| line.state == RootState::Checking) {
            return;
        }
        let Some(request) = self.roots.opening.take() else { return };
        if request.key != self.roots_key(cx) || self.intent != request.intent {
            return;
        }
        if let Some(reason) = request.shown.holds(&plan) {
            self.roots.error = Some(reason);
            return;
        }
        if !matches!(gate, StartGate::Refused(_)) || !self.can_open_repository_drafts(&plan, cx) || plan != request.shown {
            self.roots.error = Some(tr(
                "The folders or connection changed. Review them before opening the drafts.",
                "Les dossiers ou la connexion ont changé. Vérifie-les avant d’ouvrir les brouillons.",
            ).into());
            return;
        }
        let projects = plan.extra_directories();
        let result = self.store.update(cx, |s, cx| s.open_repository_drafts(self.slot, &plan.lines[0].requested, &projects, cx));
        match result {
            Ok(()) => self.keep_primary_only(cx),
            Err(reason) => self.roots.error = Some(reason.into()),
        }
    }

    pub(crate) fn roots_view(&self, cx: &mut App) -> RootsView {
        if self.roots.extras.is_empty() {
            return if self.has_folder_selection(cx) { RootsView::Review } else { RootsView::Mono };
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
        matches!(self.roots_view(cx), RootsView::Mono | RootsView::Ready { gate: StartGate::Mono | StartGate::Multi { .. }, .. })
    }

    /// Les dossiers que l'envoi emporte, tels qu'ils sont montrés et confirmés.
    pub(super) fn departing_roots(&self, cx: &mut App) -> Option<Departure> {
        match self.roots_view(cx) {
            RootsView::Ready { plan, gate: StartGate::Multi { .. } } => plan.departure(),
            _ => None,
        }
    }

    /// Le menu du projet le propose : un projet est choisi sur cette machine.
    pub(super) fn can_add_extra_folder(&self, cx: &App) -> bool {
        let s = self.store.read(cx);
        !self.busy && !s.has_managed_choice(self.slot) && s.draft_project(self.slot).is_some() && self.session_host(cx) == RootHost::Local
    }

    pub(super) fn add_extra_folder(&mut self, cx: &mut Context<Self>) {
        if !self.can_add_extra_folder(cx) {
            return;
        }
        self.intent += 1;
        let key = self.roots_key(cx);
        let intent = self.intent;
        let revision = self.drafts.read(cx).edit_revision(self.slot.key());
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(tr("Add folders to this session", "Ajouter des dossiers à cette session").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update(cx, |q, cx| {
                if key != q.roots_key(cx) || intent != q.intent || !q.can_add_extra_folder(cx)
                    || q.drafts.read(cx).edit_revision(q.slot.key()) != revision
                {
                    q.refusal = Some((tr(
                        "The draft or project changed. No folders were added. Choose them again.",
                        "Le brouillon ou le projet a changé. Aucun dossier ajouté. Sélectionne-les de nouveau.",
                    ).into(), false));
                    cx.notify();
                    return;
                }
                q.accept_picked_folders(paths, cx);
            });
        })
        .detach();
    }

    fn accept_picked_folders(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() || !self.can_add_extra_folder(cx) {
            return;
        }
        // Une conversion avec remplacement pourrait désigner un autre dossier réel.
        let Ok(paths) = paths.into_iter().map(|p| p.into_os_string().into_string()).collect::<Result<Vec<_>, _>>() else {
            self.refusal = Some((tr(
                "A folder name cannot be displayed exactly. Choose folders with UTF-8 names. Nothing was added.",
                "Un nom de dossier ne peut pas être affiché à l’identique. Choisis des noms en UTF-8. Aucun dossier ajouté.",
            ).into(), false));
            cx.notify();
            return;
        };
        self.refusal = None;
        self.intent += 1;
        self.roots.generation = self.drafts.read(cx).draft_generation(self.slot.key());
        self.roots.extras.extend(paths);
        self.roots.ack.clear();
        self.read_roots(cx);
        cx.notify();
    }

    #[cfg(feature = "automation")]
    pub fn pick_test_folder(project_dir: std::path::PathBuf, window: &mut Window, cx: &mut App) -> Result<(), String> {
        let action = PickTestFolder { project_dir };
        if !window.is_action_available(&action, cx) {
            return Err("D34 · placer le focus dans le champ de la nouvelle session".into());
        }
        window.dispatch_action(Box::new(action), cx);
        Ok(())
    }

    #[cfg(feature = "automation")]
    pub(super) fn on_pick_test_folder(&mut self, action: &PickTestFolder, _: &mut Window, cx: &mut Context<Self>) {
        let api = action.project_dir.join("api");
        if self.store.read(cx).draft_project(self.slot).map(std::path::Path::new) == Some(api.as_path()) && self.roots.extras.is_empty() {
            self.accept_picked_folders(vec![action.project_dir.join("client")], cx);
        }
    }

    fn remove_extra_folder(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.roots.extras.len() {
            if self.roots.extras.len() == 1 {
                self.keep_primary_only(cx);
                return;
            }
            self.intent += 1;
            self.roots.extras.remove(index);
            self.roots.ack.clear();
            self.read_roots(cx);
            cx.notify();
        }
    }

    pub(super) fn keep_primary_only(&mut self, cx: &mut Context<Self>) {
        self.intent += 1;
        self.roots = ExtraRoots::default();
        self.drafts.update(cx, |d, cx| d.set_folder_review(self.slot.key(), false, cx));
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
            RootsView::Review => {
                let key = self.roots_key(cx);
                let revision = self.drafts.read(cx).edit_revision(self.slot.key());
                let label = if key.0.is_some() {
                    tr("Keep only the primary project", "Garder seulement le projet principal")
                } else {
                    tr("Remove additional folders", "Retirer les dossiers supplémentaires")
                };
                let mut actions = div().flex().flex_wrap().gap(px(10.0));
                if self.can_add_extra_folder(cx) {
                    actions = actions.child(root_action(
                        "quick-start-roots-reselect".into(),
                        tr("Choose folders again…", "Resélectionner les dossiers…"),
                        None, fg, ring,
                        cx.listener(|q, _, _, cx| q.add_extra_folder(cx)),
                    ));
                }
                let keep = root_action(
                    "quick-start-roots-keep-primary".into(), label, None, fg, ring,
                    cx.listener(move |q, _, w, cx| {
                        if q.roots_key(cx) == key && q.drafts.read(cx).edit_revision(q.slot.key()) == revision {
                            q.keep_primary_only(cx);
                            q.focus(w, cx);
                        }
                    }),
                );
                let text = tr(
                    "This draft included other folders. Choose them again or remove them before sending.",
                    "Ce brouillon concernait plusieurs dossiers. Resélectionne-les ou retire-les avant l’envoi.",
                );
                return Some(div().mb(px(10.0)).flex().flex_col().gap(px(6.0))
                    .child(note("quick-start-roots-review", text.into(), th.destructive))
                    .child(actions.child(keep))
                    .into_any_element());
            }
            RootsView::NoPrimary => {
                let text = tr("Choose the primary project first, or remove the additional folders.", "Choisis d’abord le projet principal, ou retire les dossiers supplémentaires.");
                return Some(
                    div()
                        .mb(px(10.0))
                        .flex()
                        .flex_wrap()
                        .gap(px(10.0))
                        .child(note("quick-start-roots-no-primary", text.into(), th.destructive))
                        .child(root_action("quick-start-roots-clear".into(), tr("Remove additional folders", "Retirer les dossiers supplémentaires"), None, fg, ring, cx.listener(|q, _, _, cx| q.keep_primary_only(cx))))
                        .into_any_element(),
                );
            }
            RootsView::Checking => {
                return Some(div().mb(px(10.0)).child(note("quick-start-roots-checking", tr("Checking the folders with the host…", "Vérification des dossiers par l’hôte…").into(), th.muted_fg)).into_any_element());
            }
            RootsView::Ready { plan, gate } => (plan, gate),
        };
        let rows: Vec<AnyElement> = plan.lines.iter().enumerate().map(|(i, line)| self.root_row(i, line, &plan, matches!(gate, StartGate::Multi { .. }), th, cx)).collect();
        let mut footer: Vec<AnyElement> = Vec::new();
        match &gate {
            StartGate::Refused(why) => {
                let text = why.iter().map(|r| r.text(&plan)).collect::<Vec<_>>().join(" ");
                footer.push(note("quick-start-roots-refusal", text, th.destructive));
                let mut actions = vec![root_action(
                    "quick-start-roots-keep-primary".into(),
                    tr("Keep only the primary project", "Garder seulement le projet principal"),
                    None,
                    fg,
                    ring,
                    cx.listener(|q, _, _, cx| q.keep_primary_only(cx)),
                )];
                if self.roots.opening.is_none() && self.can_open_repository_drafts(&plan, cx) {
                    actions.push(root_action(
                        "quick-start-roots-drafts".into(),
                        tr("Open a draft per repository", "Ouvrir un brouillon par dépôt"),
                        None,
                        fg,
                        ring,
                        cx.listener(|q, _, w, cx| q.open_repository_drafts(w, cx)),
                    ));
                    footer.push(note(
                        "quick-start-roots-drafts-help",
                        tr(
                            "Your draft stays here. Each other repository opens with an empty draft and its own settings. Nothing is sent.",
                            "Ton brouillon reste ici. Chaque autre dépôt s’ouvre avec un brouillon vide et ses propres réglages. Rien n’est envoyé.",
                        ).into(),
                        th.muted_fg,
                    ));
                }
                if let Some(reason) = &self.roots.error {
                    footer.push(note("quick-start-roots-drafts-error", reason.clone(), th.destructive));
                }
                if why == &[GateRefusal::DirectAccessUnconfirmed] {
                    actions.push(root_action(
                        "quick-start-roots-allow-direct".into(),
                        tr("Allow direct access", "Autoriser l’accès direct"),
                        None,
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
            StartGate::Multi { .. } => footer.push(note(
                "quick-start-roots-ready",
                tr(
                    "The agent reads these folders. Each file it writes outside the project asks you first, for that folder only.",
                    "L’agent lit ces dossiers. Chaque fichier écrit hors du projet te demande d’abord, pour ce dossier seulement.",
                ).into(),
                th.muted_fg,
            )),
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

    fn root_row(&self, index: usize, line: &RootLine, plan: &RootPlan, granted: bool, th: &ThreadTheme, cx: &mut Context<Self>) -> AnyElement {
        let tokens = *cx.tokens();
        let blocked = line.state.blocks();
        let name = plan.display_name(index);
        let qualifier = (line.name() != name).then_some(name.as_str());
        let head = format!("{name} · {}", line.role_text());
        let access = if granted && line.role == RootRole::Extra {
            tr("Read freely · each write asks you first", "Lecture libre · chaque écriture te demande d’abord").to_owned()
        } else {
            line.access_text()
        };
        let details = [access, line.git_text(), line.state_text(plan)];
        let label = format!("{head} · {}", details.join(" · "));
        let icon = if line.git == Some(inser_agents::new_session::roots::GitDestination::NoRepository) { Lucide::Folder } else { Lucide::FolderGit2 };
        let (fg, ring) = (tokens.fg, tokens.accent);
        let mut actions = Vec::new();
        if line.role == RootRole::Extra {
            let extra = index - 1;
            let intent = self.intent;
            actions.push(root_action(
                ("quick-start-root-remove", index).into(),
                tr("Remove", "Retirer"),
                qualifier,
                fg,
                ring,
                cx.listener(move |q, _, _, cx| {
                    if q.intent == intent { q.remove_extra_folder(extra, cx); }
                }),
            ));
            if blocked {
                actions.push(root_action(
                    ("quick-start-root-alone", index).into(),
                    tr("Use it alone", "L’utiliser seul"),
                    qualifier,
                    fg,
                    ring,
                    cx.listener(move |q, _, w, cx| {
                        if q.intent == intent { q.use_folder_alone(extra, w, cx); }
                    }),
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
    qualifier: Option<&str>,
    fg: impl Into<gpui_kit::Hsla>,
    ring: gpui_kit::Rgba,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = fg.into();
    Button::new(id)
        .accessibility_label(qualifier.map_or_else(|| label.to_owned(), |name| format!("{label} · {name}")))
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
