//! US21 · « Libérer la copie… » d'une session (T108, FR-021, AC-21.1 à .3) : une entrée de menu
//! distincte de « Archiver » (aucune copie touchée) et de « Supprimer… » (`harness_delete`, jamais
//! appelé d'ici), puis l'aperçu et la confirmation fraîche.
//!
//! L'aperçu montre chemin, état Git, fichiers non suivis et ignorés, points récupérables, activités
//! (celles de l'hôte et les terminaux que cette fenêtre fermera), éléments conservés, puis chaque
//! obstacle en clair. « Conserver la copie » est toujours offert ; « Libérer la copie » ne l'est
//! qu'avec un aperçu frais, sans obstacle et attesté par l'hôte (jeton et contrôle exclusif). La
//! logique vit dans `inser_agents::review::actions::release` ([`WorktreeReleases`]).
//!
//! Raccords hors de ce fichier (coordinateur) : `Dialog::ReleaseWorktree(id)` dans `dialogs.rs`,
//! rendu de [`ReleaseDialog`] par `AgentsView`, et [`super::session_items`] dans
//! `SessionList::build_menu` à la place de `menu_items(&session_entries(..))`.

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use inser_agents::harness::Placement;
use inser_agents::harness::release::{ActivityKind, ReleasePreview};
use inser_agents::review::actions::release::{Obstacle, ReleaseSlot, Step, WorktreeReleases, capability_obstacle, obstacle_text, unknown_outcome};
use inser_agents::review::terminals::TaskTerminals;
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::primitives::{Lucide, dialog, dialog_title};
use inser_ui::typography::{self, Typography as _};
use inser_workbench::MenuItem;

use crate::dialogs::Dialogs;

/// Au plus autant d'éléments par liste ; le reste est compté.
const LIST_MAX: usize = 5;

/// Le libellé de l'entrée de menu.
pub fn menu_label() -> String {
    tr("Free worktree…", "Libérer la copie…").to_string()
}

/// L'entrée « Libérer la copie… » d'une session ; `None` si la session n'existe plus. Grisée, avec
/// sa raison en info-bulle, devant un harness qui n'annonce pas les deux méthodes, un lien coupé,
/// Orcharness Bash ou un dossier direct. Un harness qui déclare les méthodes sans annoncer la
/// garantie (US54, Kernel publiés) laisse l'entrée active : la fenêtre explique pourquoi la copie
/// est conservée, sans rien demander à l'hôte. Jamais « danger » ni lettre : la suppression reste
/// « Supprimer… », et la libération ne part qu'après l'aperçu.
pub fn release_menu_item(s: &AgentsStore, id: &str, open: impl Fn(&mut Window, &mut App) + 'static) -> Option<MenuItem> {
    s.tasks.get(id)?;
    let direct = s.meta.get(id).and_then(|m| m.placement) == Some(Placement::Folder);
    let capability = capability_obstacle(s);
    let unguaranteed = capability == Some(Obstacle::Unattested);
    let refusal = capability.filter(|_| !unguaranteed).or(direct.then_some(Obstacle::DirectFolder));
    let item = MenuItem::action(menu_label(), open);
    Some(match refusal {
        Some(o) => item.disabled(true).title(obstacle_text(&o)),
        None if unguaranteed => item.title(obstacle_text(&Obstacle::Unattested)),
        None => item.title(tr(
            "Preview what freeing this worktree removes and keeps. The thread stays.",
            "Voir ce que la libération de la copie retire et garde. Le fil reste.",
        )),
    })
}

/// Une ligne de l'aperçu : libellé et valeur.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetRow {
    pub label: String,
    pub value: String,
}

/// Ce que la fenêtre de libération affiche, lu de l'état de la libération.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseSheet {
    pub heading: String,
    /// Chemin, Git, fichiers, points récupérables, activités.
    pub rows: Vec<SheetRow>,
    /// Ce qui reste après la libération (le fil et ses reçus, puis ce que l'hôte garde).
    pub kept: Vec<String>,
    /// Ce qui empêche la libération, en clair ; ce qui est su si l'issue d'un envoi est inconnue.
    pub obstacles: Vec<String>,
    /// Le titre de la liste précédente.
    pub obstacles_title: String,
    /// Le moyen de conserver le travail, s'il y a un obstacle.
    pub advice: Option<String>,
    pub notice: Option<String>,
    pub error: Option<String>,
    /// `Some` : le bouton « Libérer la copie » est actif, avec ce libellé.
    pub confirm: Option<String>,
    /// Le libellé de l'état en cours (lecture, fermeture, envoi), s'il y en a un.
    pub busy: Option<String>,
    /// La libération a eu lieu : seul « Fermer » reste.
    pub done: bool,
    /// Le libellé du bouton qui ferme sans libérer.
    pub keep: String,
}

fn listed(items: &[String]) -> String {
    if items.is_empty() {
        return tr("none", "aucun").to_string();
    }
    let mut shown: Vec<String> = items.iter().take(LIST_MAX).cloned().collect();
    if items.len() > LIST_MAX {
        let more = items.len() - LIST_MAX;
        shown.push(tr_format!("+{more} more", "+{more} autres"));
    }
    shown.join(", ")
}

fn activity_kind(kind: ActivityKind) -> &'static str {
    match kind {
        ActivityKind::Terminal => tr("terminal", "terminal"),
        ActivityKind::Process => tr("process", "processus"),
        ActivityKind::Window => tr("window", "fenêtre"),
        ActivityKind::Preparation => tr("preparation", "préparation"),
        ActivityKind::Other => tr("activity", "activité"),
    }
}

fn preview_rows(p: &ReleasePreview, local_terminals: usize) -> Vec<SheetRow> {
    let row = |label: &str, value: String| SheetRow { label: label.to_string(), value };
    let git = match (&p.branch, &p.head) {
        (Some(b), Some(h)) => format!("{b} @ {h}"),
        (Some(b), None) => b.clone(),
        (None, Some(h)) => h.clone(),
        (None, None) => tr("unknown", "inconnu").to_string(),
    };
    let mut rows = vec![
        row(tr("Path", "Chemin"), p.path.clone()),
        row(tr("Git", "Git"), git),
        row(tr("Modified tracked files", "Fichiers suivis modifiés"), listed(&p.tracked)),
        row(tr("Untracked files", "Fichiers non suivis"), listed(&p.untracked)),
        row(tr("Ignored files (removed with the worktree)", "Fichiers ignorés (retirés avec la copie)"), listed(&p.ignored)),
    ];
    for (label, items) in [
        (tr("Submodules", "Sous-modules"), &p.submodules),
        (tr("Links", "Liens"), &p.links),
        (tr("Objects not recoverable elsewhere", "Objets non récupérables ailleurs"), &p.unrecoverable),
        (tr("Shared with", "Partagée avec"), &p.shared_with),
    ] {
        if !items.is_empty() {
            rows.push(row(label, listed(items)));
        }
    }
    let points: Vec<String> = p
        .recovery
        .iter()
        .map(|r| {
            let name = &r.name;
            if r.saved { tr_format!("{name} (saved)", "{name} (sauvegardé)") } else { tr_format!("{name} (not saved)", "{name} (non sauvegardé)") }
        })
        .collect();
    rows.push(row(tr("Recovery points", "Points récupérables"), listed(&points)));
    let mut activities: Vec<String> = p.activities.iter().map(|a| format!("{} · {}", activity_kind(a.kind), a.label)).collect();
    if local_terminals > 0 {
        let n = local_terminals;
        let s = if n > 1 { "s" } else { "" };
        activities.push(tr_format!(
            "{n} terminal{s} in this window, closed before freeing",
            "{n} terminal{s} de cette fenêtre, fermé{s} avant la libération"
        ));
    }
    rows.push(row(tr("Activities", "Activités"), listed(&activities)));
    let attested = p.preview_token.as_deref().is_some_and(|t| !t.trim().is_empty()) && p.guarantees.is_some_and(|g| g.complete());
    rows.push(row(
        tr("Check when freeing", "Contrôle à la libération"),
        if attested {
            tr("the harness rechecks this state alone, and keeps the worktree on any change", "le harness revérifie cet état, seul, et conserve la copie au moindre écart")
        } else {
            tr("not attested by the harness", "non attesté par le harness")
        }
        .to_string(),
    ));
    rows
}

/// L'aperçu tel qu'affiché. `local_terminals` : les terminaux que cette fenêtre tient dans la copie.
pub fn release_sheet(slot: &ReleaseSlot, title: &str, local_terminals: usize) -> ReleaseSheet {
    let heading = tr_format!("Free the worktree of “{title}”?", "Libérer la copie de « {title} » ?");
    let mut kept = vec![tr("The thread and its receipts", "Le fil et ses reçus").to_string()];
    let rows = match &slot.preview {
        Some(p) => {
            kept.extend(p.kept.iter().cloned());
            preview_rows(p, local_terminals)
        }
        None => vec![],
    };
    let raw: Vec<String> = slot.obstacles.iter().map(obstacle_text).collect();
    // US54 · R02 : une libération envoyée dont l'issue n'a pas pu être relue. Les obstacles disent
    // « conservée », le conseil « Rien n'a été supprimé » : on ne le sait pas.
    let unknown = unknown_outcome(slot);
    let obstacles = unknown.as_ref().map_or_else(|| raw.clone(), |u| u.facts.clone());
    let advice = unknown.as_ref().map(|u| u.advice.clone());
    let advice = advice.or_else(|| (!slot.obstacles.is_empty() && slot.step != Step::Released).then(|| {
        // Un hôte qui ne garantit pas la libération ne la garantira pas davantage au prochain aperçu.
        if slot.obstacles.contains(&Obstacle::Unattested) {
            tr("Nothing was deleted. The worktree stays as it is.", "Rien n’a été supprimé. La copie reste telle quelle.")
        } else {
            tr(
                "Nothing was deleted. Keep the worktree, save or commit what you need, then preview again.",
                "Rien n’a été supprimé. Conserve la copie, enregistre ou valide ce qui compte, puis relance l’aperçu.",
            )
        }
        .to_string()
    }));
    let busy = match slot.step {
        Step::Reading if slot.uncertain => Some(tr("Reading the folder and its receipt again…", "Relecture du dossier et de son reçu…")),
        Step::Reading => Some(tr("Reading the worktree…", "Lecture de la copie…")),
        Step::Closing => Some(tr("Closing this session’s terminals…", "Fermeture des terminaux de la session…")),
        Step::Releasing => Some(tr("Freeing the worktree…", "Libération de la copie…")),
        _ => None,
    }
    .map(str::to_string);
    let ready = slot.step == Step::Ready && slot.preview.is_some() && slot.obstacles.is_empty() && !slot.uncertain;
    // Le refus local répète les obstacles (joints par « · ») : ils sont déjà listés, ou remplacés
    // par ce qui est su (avec ou sans le doute ajouté après le refus).
    let blockers: Vec<&String> = slot.obstacles.iter().zip(&raw).filter(|(o, _)| **o != Obstacle::Uncertain).map(|(_, t)| t).collect();
    let blockers = blockers.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(" · ");
    let error = slot.error.clone().filter(|e| *e != raw.join(" · ") && !raw.contains(e) && (unknown.is_none() || *e != blockers));
    let (obstacles_title, keep) = if unknown.is_some() {
        (tr("What Inser knows", "Ce que sait Inser"), tr("Close", "Fermer"))
    } else {
        (tr("Why the worktree is kept", "Pourquoi la copie est conservée"), if slot.step == Step::Released { tr("Close", "Fermer") } else { tr("Keep worktree", "Conserver la copie") })
    };
    ReleaseSheet {
        heading,
        rows,
        kept,
        obstacles,
        advice,
        notice: slot.notice.clone(),
        error,
        confirm: ready.then(|| tr("Free worktree", "Libérer la copie").to_string()),
        busy,
        done: slot.step == Step::Released,
        obstacles_title: obstacles_title.to_string(),
        keep: keep.to_string(),
    }
}

/// Les états à rendre pour les captures du coordinateur (chemins artificiels) : propre et prête,
/// modifiée, non attestée (aperçu sans jeton), hôte sans annonce (Kernel publiés, rien demandé),
/// réponse perdue, libérée.
pub fn fixtures() -> Vec<(&'static str, ReleaseSlot)> {
    use inser_agents::harness::release::{HostGuarantees, RecoveryPoint, ReleaseActivity, ReleaseReceipt};
    let clean = ReleasePreview {
        task_id: "desk-1795940000000-aaaaaa".into(),
        path: "/copies-simulees/essai-a".into(),
        managed: true,
        task_closed: true,
        branch: Some("inser/essai-a".into()),
        head: Some("c0ffee1".into()),
        tracked: vec![],
        untracked: vec![],
        ignored: vec!["target/".into()],
        submodules: vec![],
        links: vec![],
        unrecoverable: vec![],
        recovery: vec![RecoveryPoint { name: "checkpoint 3".into(), saved: true }],
        activities: vec![],
        shared_with: vec![],
        kept: vec!["branch inser/essai-a".into()],
        released: None,
        preview_token: Some("v1".into()),
        expires_at_ms: None,
        guarantees: Some(HostGuarantees { exclusive: true, revalidated: true, keeps_on_drift: true }),
    };
    let ready = ReleaseSlot { step: Step::Ready, preview: Some(clean.clone()), ..Default::default() };
    let mut dirty_preview = clean.clone();
    dirty_preview.untracked = vec!["notes.md".into()];
    dirty_preview.activities = vec![ReleaseActivity { kind: ActivityKind::Window, label: "editor".into() }];
    let dirty_obstacles = vec![Obstacle::Untracked(1), Obstacle::Activities(vec!["editor".into()])];
    let dirty = ReleaseSlot {
        step: Step::Ready,
        preview: Some(dirty_preview),
        error: Some(dirty_obstacles.iter().map(obstacle_text).collect::<Vec<_>>().join(" · ")),
        obstacles: dirty_obstacles,
        ..Default::default()
    };
    let mut current = clean.clone();
    current.preview_token = None;
    current.guarantees = None;
    let unattested = ReleaseSlot { step: Step::Ready, preview: Some(current), obstacles: vec![Obstacle::Unattested], ..Default::default() };
    let uncertain = ReleaseSlot {
        step: Step::Idle,
        uncertain: true,
        obstacles: vec![Obstacle::Uncertain],
        error: Some(tr("Could not read the worktree state: harness unreachable", "Impossible de lire l’état de la copie : harness injoignable").into()),
        ..Default::default()
    };
    let released = ReleaseSlot {
        step: Step::Released,
        notice: Some(tr(
            "Worktree freed · /copies-simulees/essai-a. The thread and its receipts stay available.",
            "Copie libérée · /copies-simulees/essai-a. Le fil et ses reçus restent disponibles.",
        )
        .into()),
        receipt: Some(ReleaseReceipt { receipt: "receipt-1".into(), path: "/copies-simulees/essai-a".into() }),
        ..Default::default()
    };
    // US54 : un Kernel publié déclare les méthodes sans annoncer la garantie ; rien n'est demandé.
    let unguaranteed = ReleaseSlot {
        step: Step::Idle,
        error: Some(obstacle_text(&Obstacle::Unattested)),
        obstacles: vec![Obstacle::Unattested],
        ..Default::default()
    };
    // US54 · R02 : la demande de libération est partie, sa réponse s'est perdue, puis l'hôte n'a
    // plus annoncé la garantie ; la relecture n'a pas eu lieu (état laissé par `release_done`).
    let lost_unguaranteed = ReleaseSlot {
        step: Step::Idle,
        uncertain: true,
        obstacles: vec![Obstacle::Unattested, Obstacle::Uncertain],
        error: Some([Obstacle::Unattested, Obstacle::Uncertain].iter().map(obstacle_text).collect::<Vec<_>>().join(" · ")),
        ..Default::default()
    };
    vec![
        ("ready", ready),
        ("dirty", dirty),
        ("unattested", unattested),
        ("unguaranteed", unguaranteed),
        ("uncertain", uncertain),
        ("lost_unguaranteed", lost_unguaranteed),
        ("released", released),
    ]
}

/// La fenêtre de libération d'une session : demande l'aperçu à l'ouverture.
pub struct ReleaseDialog {
    pub task_id: String,
    store: Entity<AgentsStore>,
    releases: Entity<WorktreeReleases>,
    terminals: Entity<TaskTerminals>,
    /// Conserver (focalisé à l'ouverture), Relancer l'aperçu, Libérer.
    keep_focus: FocusHandle,
    again_focus: FocusHandle,
    confirm_focus: FocusHandle,
    _observe: [Subscription; 3],
}

impl ReleaseDialog {
    pub fn new(task_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        let releases = WorktreeReleases::global(cx);
        let terminals = TaskTerminals::global(cx);
        let observe = [
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&releases, |_, _, cx| cx.notify()),
            cx.observe(&terminals, |_, _, cx| cx.notify()),
        ];
        let keep_focus = cx.focus_handle().tab_stop(true);
        window.focus(&keep_focus, cx);
        let id = task_id.clone();
        // Un aperçu déjà montré n'est pas réutilisé : chaque ouverture relit l'état.
        releases.update(cx, |r, cx| {
            if r.slot(&id).step != Step::Released {
                r.preview(&id, cx).detach();
            }
        });
        Self {
            task_id,
            store,
            releases,
            terminals,
            keep_focus,
            again_focus: cx.focus_handle().tab_stop(true),
            confirm_focus: cx.focus_handle().tab_stop(true),
            _observe: observe,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        Dialogs::global(cx).update(cx, |d, cx| d.close(cx));
    }

    /// « Conserver la copie » : ferme l'aperçu ; une fermeture de terminaux en cours n'envoie rien.
    fn keep(&mut self, cx: &mut Context<Self>) {
        let id = self.task_id.clone();
        self.releases.update(cx, |r, cx| r.keep(&id, cx));
        self.close(cx);
    }

    fn again(&mut self, cx: &mut Context<Self>) {
        let id = self.task_id.clone();
        self.releases.update(cx, |r, cx| r.preview(&id, cx).detach());
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let id = self.task_id.clone();
        self.releases.update(cx, |r, cx| r.confirm(&id, cx).detach());
    }

    fn sheet(&self, cx: &App) -> ReleaseSheet {
        let title = self.store.read(cx).title_of(&self.task_id);
        let terminals = self.terminals.read(cx).terminals_of(&self.task_id).len();
        release_sheet(self.releases.read(cx).slot(&self.task_id), &title, terminals)
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let sheet = self.sheet(cx);
        let again_offered = !sheet.done && sheet.busy.is_none();
        let mut order = vec![&self.keep_focus];
        if again_offered {
            order.push(&self.again_focus);
        }
        if sheet.confirm.is_some() {
            order.push(&self.confirm_focus);
        }
        match e.keystroke.key.as_str() {
            "escape" => self.keep(cx),
            "tab" => {
                let at = order.iter().position(|f| f.is_focused(window)).unwrap_or(0);
                let step = if e.keystroke.modifiers.shift { order.len() - 1 } else { 1 };
                let next = order[(at + step) % order.len()].clone();
                window.focus(&next, cx);
            }
            "enter" | "space" => {
                if self.confirm_focus.is_focused(window) && sheet.confirm.is_some() {
                    self.confirm(cx);
                } else if self.again_focus.is_focused(window) && again_offered {
                    self.again(cx);
                } else {
                    self.keep(cx);
                }
            }
            _ => {}
        }
    }
}

impl Render for ReleaseDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let sheet = self.sheet(cx);
        let ring = |focus: &FocusHandle| focus.is_focused(window);
        let (keep_ring, again_ring, confirm_ring) = (ring(&self.keep_focus), ring(&self.again_focus), ring(&self.confirm_focus));
        let small = typography::scaled(typography::size::XS, cx);
        let bullets = |lines: Vec<String>, color| {
            div().flex().flex_col().pl(px(8.0)).text_color(color).children(lines.into_iter().map(|line| {
                div().flex().gap(px(8.0)).child(div().flex_none().child("•")).child(div().min_w_0().child(line))
            }))
        };
        let rows = div().flex().flex_col().gap(px(4.0)).children(sheet.rows.iter().enumerate().map(|(i, r)| {
            let spoken = format!("{} : {}", r.label, r.value);
            div()
                .id(("agents-release-row", i))
                .role(gpui_kit::Role::Label)
                .aria_label(spoken)
                .flex()
                .gap(px(8.0))
                .child(div().flex_none().w(px(150.0)).text_color(t.fg_muted).child(r.label.clone()))
                .child(div().min_w_0().text_color(t.fg_soft).child(r.value.clone()))
        }));
        let button = |id: &'static str, label: String, focused: bool| {
            div()
                .id(id)
                .role(gpui_kit::Role::Button)
                .aria_label(label.clone())
                .h(px(28.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .rounded(px(6.0))
                .border_1()
                .border_color(if focused { t.accent_line } else { t.hairline })
                .text_role(typography::BUTTON, cx)
                .text_color(t.fg_soft)
                .cursor_pointer()
                .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                .child(SharedString::from(label))
        };
        let footer = div()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(t.hairline)
            .child(div().mr_auto().text_size(small).text_color(t.fg_faint).child(tr(
                "Archive and Delete are separate.",
                "Archiver et Supprimer sont des actions distinctes.",
            )))
            .child(button("agents-release-keep", sheet.keep.clone(), keep_ring).track_focus(&self.keep_focus).on_click(cx.listener(|this, _, _, cx| this.keep(cx))))
            .when(!sheet.done && sheet.busy.is_none(), |d| {
                d.child(
                    button("agents-release-again", tr("Preview again", "Relancer l’aperçu").to_string(), again_ring)
                        .track_focus(&self.again_focus)
                        .on_click(cx.listener(|this, _, _, cx| this.again(cx))),
                )
            })
            .when_some(sheet.confirm.clone(), |d, label| {
                d.child(
                    div()
                        .id("agents-release-confirm")
                        .role(gpui_kit::Role::Button)
                        .aria_label(label.clone())
                        .track_focus(&self.confirm_focus)
                        .h(px(28.0))
                        .px(px(12.0))
                        .flex()
                        .items_center()
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(if confirm_ring { t.accent_line } else { t.danger })
                        .bg(t.danger)
                        .text_color(t.on_danger)
                        .text_role(typography::BUTTON_PRIMARY, cx)
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.danger_strong))
                        .on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                        .child(SharedString::from(label)),
                )
            });
        let status = |id: &'static str, text: String, color| div().id(id).role(gpui_kit::Role::Label).aria_label(text.clone()).text_color(color).child(text);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(12.0))
            .text_role(typography::ROW_TITLE, cx)
            .text_color(t.fg_soft)
            .when_some(sheet.busy.clone(), |d, b| d.child(status("agents-release-busy", b, t.fg_muted)))
            .when(!sheet.rows.is_empty(), |d| d.child(rows))
            .when(!sheet.obstacles.is_empty(), |d| {
                d.child(sheet.obstacles_title.clone())
                    .child(div().id("agents-release-obstacles").role(gpui_kit::Role::Label).aria_label(sheet.obstacles.join(". ")).child(bullets(sheet.obstacles.clone(), t.diag_error)))
            })
            .when_some(sheet.advice.clone(), |d, a| d.child(status("agents-release-advice", a, t.fg_muted)))
            .child(tr("What stays", "Ce qui reste"))
            .child(bullets(sheet.kept.clone(), t.fg_muted))
            .when_some(sheet.error.clone(), |d, e| d.child(status("agents-release-error", e, t.diag_error)))
            .when_some(sheet.notice.clone(), |d, n| d.child(status("agents-release-notice", n, t.fg_soft)));
        crate::view::beside_nav(div(), 520.0, window, cx)
            .id("agents-release-dialog")
            .key_context("AgentsOverlay")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.keep(cx)))
            .child(
                dialog(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(Lucide::FolderOpen).with_size(px(15.0))))
                        .child(
                            dialog_title(sheet.heading.clone(), cx)
                                .id("agents-release-title")
                                .role(gpui_kit::Role::Heading)
                                .aria_label(sheet.heading.clone()),
                        ),
                    div().flex().flex_col().child(body).child(footer),
                    cx,
                )
                .id("agents-release-card")
                .w(px(520.0))
                .max_w_full()
                .mx(px(16.0))
                .text_role(typography::BODY, cx)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(Self::on_key)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::{TaskState, TaskView};
    use inser_agents::harness::release::{PREVIEW_METHOD, RELEASE_METHOD};
    use inser_agents::review::actions::release::RELEASE_PROTOCOL;
    use inser_agents::store::{HarnessLink, TaskMeta};

    const A: &str = "desk-1795940000000-aaaaaa";

    fn store(placement: Placement, announced: bool) -> AgentsStore {
        let mut s = AgentsStore::empty();
        s.tasks.insert(
            A.into(),
            TaskView {
                task_id: A.into(),
                repo: "/copies-simulees/essai-a".into(),
                engine: "claude".into(),
                account: None,
                instance: "claude".into(),
                isolation: None,
                state: TaskState::Closed,
                error: None,
            },
        );
        s.meta.insert(A.into(), TaskMeta { placement: Some(placement), ..Default::default() });
        s.link = HarnessLink::Ready;
        if announced {
            s.harness_methods = Some([PREVIEW_METHOD, RELEASE_METHOD].into_iter().map(String::from).collect());
            s.session_protocols.worktree_release_protocol = Some(RELEASE_PROTOCOL);
        }
        s
    }

    /// Un Kernel publié (0.6.1, 0.6.8) : les deux méthodes déclarées, aucune annonce de garantie.
    fn published(placement: Placement) -> AgentsStore {
        let mut s = store(placement, true);
        s.session_protocols.worktree_release_protocol = None;
        s
    }

    fn fixture(name: &str) -> ReleaseSlot {
        fixtures().into_iter().find(|(n, _)| *n == name).expect("fixture").1
    }

    fn state(item: &MenuItem) -> (String, bool, Option<String>, bool) {
        match item {
            MenuItem::Action { label, disabled, title, danger, .. } => (label.to_string(), *disabled, title.as_ref().map(|t| t.to_string()), *danger),
            _ => panic!("entrée attendue"),
        }
    }

    /// L'entrée existe, distincte, active seulement sur une copie gérée d'un harness qui annonce
    /// les deux méthodes ; sinon grisée avec la raison. Jamais « danger ».
    #[test]
    fn release_l_entree_de_menu_explique_son_refus() {
        let open = |_: &mut Window, _: &mut App| {};
        let (label, disabled, title, danger) = state(&release_menu_item(&store(Placement::Worktree, true), A, open).expect("entrée"));
        assert_eq!((label.as_str(), disabled, danger), ("Free worktree…", false, false));
        assert!(title.is_some_and(|t| t.contains("The thread stays")));
        let (_, disabled, title, _) = state(&release_menu_item(&store(Placement::Worktree, false), A, open).expect("entrée"));
        assert!(disabled && title.as_deref() == Some(obstacle_text(&Obstacle::Unsupported).as_str()));
        let (_, disabled, title, _) = state(&release_menu_item(&store(Placement::Folder, true), A, open).expect("entrée"));
        assert!(disabled && title.is_some_and(|t| t.contains("Only a managed worktree")));
        let mut down = store(Placement::Worktree, true);
        down.link = HarnessLink::Connecting { attempt: 1 };
        assert!(state(&release_menu_item(&down, A, open).expect("entrée")).1);
        assert!(release_menu_item(&AgentsStore::empty(), A, open).is_none());
    }

    /// US54 · AC-54.3 : devant un Kernel publié, l'entrée reste active et dit déjà pourquoi la
    /// copie est conservée ; la fenêtre montre l'explication actuelle, « Rien n'a été supprimé »,
    /// aucun bouton « Libérer » ni ligne d'aperçu, aucun texte technique, en anglais et en français.
    /// Un dossier direct reste grisé avec sa propre raison.
    #[test]
    fn release_un_hote_sans_annonce_explique_sans_rien_demander() {
        use inser_core::i18n::{Language, with_language};
        let open = |_: &mut Window, _: &mut App| {};
        let check = |language: Language, explanation: &str, advice: &str| {
            with_language(language, || {
                let (label, disabled, title, danger) = state(&release_menu_item(&published(Placement::Worktree), A, open).expect("entrée"));
                assert_eq!((label, disabled, danger), (menu_label(), false, false));
                assert_eq!(title.as_deref(), Some(explanation));
                let (_, disabled, title, _) = state(&release_menu_item(&published(Placement::Folder), A, open).expect("entrée"));
                assert!(disabled && title.is_some_and(|t| t != explanation));
                let sheet = release_sheet(&fixture("unguaranteed"), "Essai A", 0);
                assert_eq!(sheet.obstacles, [explanation]);
                assert_eq!(sheet.advice.as_deref(), Some(advice));
                assert!(sheet.error.is_none() && sheet.confirm.is_none() && sheet.busy.is_none() && sheet.rows.is_empty() && !sheet.done);
                let shown = [sheet.obstacles.join(" "), sheet.advice.unwrap_or_default()].join(" ");
                for technical in ["taskId", "missing field", "harness_", "Could not read", "Impossible de lire", "illisible", "unreadable"] {
                    assert!(!shown.contains(technical), "{technical} : {shown}");
                }
            })
        };
        check(
            Language::English,
            "The harness does not attest that it rechecks this worktree exclusively when freeing it. The worktree is kept.",
            "Nothing was deleted. The worktree stays as it is.",
        );
        check(
            Language::French,
            "Le harness n’atteste pas qu’il revérifie cette copie, seul, au moment de la libérer. La copie est conservée.",
            "Rien n’a été supprimé. La copie reste telle quelle.",
        );
    }

    /// FR-021 : chemin, Git, non suivis, ignorés, points récupérables, activités (terminaux de la
    /// fenêtre compris), contrôle attesté, éléments conservés ; « Libérer » offert.
    #[test]
    fn release_l_apercu_montre_tout_ce_que_demande_fr021() {
        let sheet = release_sheet(&fixture("ready"), "Essai A", 2);
        assert_eq!(sheet.heading, "Free the worktree of “Essai A”?");
        let value = |label: &str| sheet.rows.iter().find(|r| r.label == label).map(|r| r.value.clone()).unwrap_or_else(|| panic!("{label}"));
        assert_eq!(value("Path"), "/copies-simulees/essai-a");
        assert_eq!(value("Git"), "inser/essai-a @ c0ffee1");
        assert_eq!(value("Untracked files"), "none");
        assert_eq!(value("Ignored files (removed with the worktree)"), "target/");
        assert_eq!(value("Recovery points"), "checkpoint 3 (saved)");
        assert_eq!(value("Activities"), "2 terminals in this window, closed before freeing");
        assert!(value("Check when freeing").starts_with("the harness rechecks"));
        assert_eq!(sheet.kept, ["The thread and its receipts", "branch inser/essai-a"]);
        assert!(sheet.obstacles.is_empty() && sheet.advice.is_none() && !sheet.done);
        assert_eq!(sheet.confirm.as_deref(), Some("Free worktree"));
    }

    /// AC-21.2 et contrat actuel : obstacles en clair, moyen de conserver, aucun bouton « Libérer ».
    #[test]
    fn release_un_obstacle_retire_la_confirmation_et_dit_comment_conserver() {
        let dirty = release_sheet(&fixture("dirty"), "Essai A", 0);
        assert_eq!(dirty.obstacles, ["1 untracked file", "Still in use: editor"]);
        assert_eq!((dirty.obstacles_title.as_str(), dirty.keep.as_str()), ("Why the worktree is kept", "Keep worktree"));
        assert!(dirty.advice.as_deref().is_some_and(|a| a.contains("Nothing was deleted")));
        assert!(dirty.error.is_none(), "l'erreur qui répète les obstacles n'est pas doublée");
        assert_eq!(dirty.confirm, None);
        let current = release_sheet(&fixture("unattested"), "Essai A", 0);
        assert!(current.obstacles[0].contains("does not attest"));
        assert_eq!(current.confirm, None);
        assert!(current.rows.iter().any(|r| r.value == "not attested by the harness"));
        let doubt = release_sheet(&fixture("uncertain"), "Essai A", 0);
        assert!(doubt.obstacles[0].contains("answer was lost"));
        assert!(doubt.error.is_some() && doubt.confirm.is_none());
        // Un aperçu en cours de relecture ou d'envoi n'offre rien.
        for step in [Step::Reading, Step::Closing, Step::Releasing] {
            let slot = ReleaseSlot { step, ..fixture("ready") };
            let sheet = release_sheet(&slot, "Essai A", 0);
            assert!(sheet.busy.is_some() && sheet.confirm.is_none(), "{step:?}");
        }
    }

    /// US54 · R02 : une demande partie dont l'issue n'a pas pu être relue. La fenêtre dit ce qui
    /// est su (demande partie, réponse perdue, état inconnu d'inser) et comment le savoir ; elle
    /// n'affirme ni « conservée » ni « supprimée », en anglais comme en français.
    #[test]
    fn release_issue_inconnue_dit_ce_qui_est_su_sans_conserver_ni_supprimer() {
        use inser_core::i18n::{Language, with_language};
        let check = |language: Language, facts: [&str; 2], advice: &str, other_advice: &str, (title, close): (&str, &str)| {
            with_language(language, || {
                let sheet = release_sheet(&fixture("lost_unguaranteed"), "Essai A", 0);
                assert_eq!((sheet.obstacles_title.as_str(), sheet.keep.as_str()), (title, close));
                assert_eq!(sheet.obstacles, facts);
                assert_eq!(sheet.advice.as_deref(), Some(advice));
                assert_eq!(sheet.error, None, "le refus brut (« conservée ») n'est pas montré");
                assert!(sheet.confirm.is_none() && sheet.busy.is_none() && sheet.rows.is_empty() && !sheet.done);
                // Relecture impossible pour une autre raison (lien) : mêmes faits, autre moyen.
                let doubt = release_sheet(&fixture("uncertain"), "Essai A", 0);
                assert_eq!(doubt.obstacles, [facts[1]]);
                assert_eq!(doubt.advice.as_deref(), Some(other_advice));
                for sheet in [&sheet, &doubt] {
                    let shown = [sheet.obstacles.join(" "), sheet.advice.clone().unwrap_or_default(), sheet.error.clone().unwrap_or_default()].join(" ");
                    for claim in ["is kept", "was kept", "Nothing was deleted", "stays as it is", "est conservée", "Rien n’a été supprimé", "reste telle quelle"] {
                        assert!(!shown.contains(claim), "{claim} : {shown}");
                    }
                }
            })
        };
        check(
            Language::English,
            [
                "The harness doesn’t announce the release guarantee right now, so Inser can’t read the folder and its receipt again.",
                "A request to free this worktree was sent and its answer was lost. Inser doesn’t know whether the worktree is still there.",
            ],
            "To find out, look in the worktree folder. Once the harness announces the guarantee again, Preview again reads the folder and its receipt.",
            "To find out, look in the worktree folder, or use Preview again to read the folder and its receipt.",
            ("What Inser knows", "Close"),
        );
        check(
            Language::French,
            [
                "Le harness n’annonce pas la garantie de libération pour l’instant : Inser ne peut pas relire le dossier et son reçu.",
                "Une demande de libération de cette copie est partie et sa réponse s’est perdue. Inser ne sait pas si la copie est encore là.",
            ],
            "Pour le savoir, regarde dans le dossier de la copie. Quand le harness annoncera de nouveau la garantie, « Relancer l’aperçu » relira le dossier et son reçu.",
            "Pour le savoir, regarde dans le dossier de la copie, ou relance l’aperçu pour relire le dossier et son reçu.",
            ("Ce que sait Inser", "Fermer"),
        );
    }

    #[test]
    fn release_apres_liberation_le_fil_reste_annonce() {
        let done = release_sheet(&fixture("released"), "Essai A", 0);
        assert!(done.done && done.confirm.is_none() && done.advice.is_none());
        assert_eq!(done.keep, "Close");
        assert!(done.notice.as_deref().is_some_and(|n| n.contains("The thread and its receipts stay available")));
        assert_eq!(done.kept, ["The thread and its receipts"]);
    }

    /// Les mêmes écrans en français : entrée, titre, lignes, obstacles, conservation, bouton.
    #[test]
    fn release_l_apercu_et_le_menu_existent_en_francais() {
        use inser_core::i18n::{Language, with_language};
        with_language(Language::French, || {
            assert_eq!(menu_label(), "Libérer la copie…");
            let ready = release_sheet(&fixture("ready"), "Essai A", 1);
            assert_eq!(ready.heading, "Libérer la copie de « Essai A » ?");
            let labels: Vec<&str> = ready.rows.iter().map(|r| r.label.as_str()).collect();
            assert_eq!(
                labels,
                [
                    "Chemin", "Git", "Fichiers suivis modifiés", "Fichiers non suivis", "Fichiers ignorés (retirés avec la copie)",
                    "Points récupérables", "Activités", "Contrôle à la libération"
                ]
            );
            assert!(ready.rows.iter().any(|r| r.value == "1 terminal de cette fenêtre, fermé avant la libération"));
            assert_eq!(ready.kept[0], "Le fil et ses reçus");
            assert_eq!(ready.confirm.as_deref(), Some("Libérer la copie"));
            let dirty = release_sheet(&fixture("dirty"), "Essai A", 0);
            assert_eq!(dirty.obstacles, ["1 fichier non suivi", "Encore utilisée : editor"]);
            assert!(dirty.advice.is_some_and(|a| a.starts_with("Rien n’a été supprimé")));
            let current = release_sheet(&fixture("unattested"), "Essai A", 0);
            assert!(current.obstacles[0].contains("n’atteste pas"));
        });
    }

    #[test]
    fn release_les_listes_longues_sont_comptees() {
        let items: Vec<String> = (1..=7).map(|i| format!("f{i}")).collect();
        assert_eq!(listed(&items), "f1, f2, f3, f4, f5, +2 more");
        assert_eq!(listed(&[]), "none");
    }
}
