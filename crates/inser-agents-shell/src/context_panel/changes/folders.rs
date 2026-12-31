//! Les dossiers supplémentaires d'une session à droits par dossier : ce que la tâche a fait dans
//! chacun, son annulation et sa publication. Tout vient de l'hôte (`harness_changes.roots`) ; la liste
//! sous ce volet reste celle du projet seul. « Publier… » ouvre la fenêtre du projet sur ce dossier
//! ([`crate::delivery_dialog`]) : Git et `gh` y travaillent sur cette machine, sans l'hôte.

use std::collections::HashMap;

use inser_agents::derive::{repo_name, shown_project};
use inser_agents::harness::{DiffKind, FileChange, FileStatus, FolderPresence, RootChanges};
use inser_agents::review::code_lines::{CodeRow, ROW_PX};
use inser_agents::review::delivery::{Deliveries, Source};
use inser_agents::store::roots::FolderNotice;
use inser_agents_ui::review::code_lines::{CodeLine, CodeLines, RowTone};
use inser_core::session_panel::forge::ForgeKind;

use super::*;

/// Lignes d'un fichier visibles sans faire défiler son diff.
const DIFF_ROWS: usize = 14;

#[derive(Clone, PartialEq, Eq)]
struct Opened {
    root: String,
    path: String,
    seq: i64,
}

pub(super) struct FolderLanes {
    task_id: String,
    store: Entity<AgentsStore>,
    opened: Option<(Opened, Entity<CodeLines>)>,
    /// Le dossier dont l'annulation attend sa confirmation, à la révision montrée.
    confirm: Option<(String, i64)>,
    /// Le bouton de chaque dossier : le focus y revient après la question.
    undo: HashMap<String, FocusHandle>,
    ask: FocusHandle,
    deliveries: Entity<Deliveries>,
    _observe: [Subscription; 2],
}

/// Les fichiers vus pendant les appels de chaque outil, sans doublon, dans l'ordre des appels.
fn observed_tools(lane: &RootChanges) -> Vec<(String, Vec<String>, bool)> {
    let mut tools: Vec<(String, Vec<String>, bool)> = Vec::new();
    for seen in &lane.observed {
        let tool = format!("{}/{}", seen.server, seen.tool);
        let at = tools.iter().position(|(name, ..)| *name == tool).unwrap_or_else(|| {
            tools.push((tool, Vec::new(), false));
            tools.len() - 1
        });
        let (_, files, partial) = &mut tools[at];
        files.extend(seen.files.iter().filter(|path| !files.contains(path)).cloned().collect::<Vec<_>>());
        *partial |= seen.partial;
    }
    tools
}

fn lane_name(lane: &RootChanges) -> String {
    shown_project(&repo_name(&lane.root.path))
}

/// Les lignes d'un fichier, numérotées du côté qu'elles montrent.
fn code(file: &FileChange) -> Vec<CodeLine> {
    let mut last: Option<i64> = None;
    file.lines.iter().map(|line| {
        let number = line.b.or(line.a);
        let separator = matches!((last, number), (Some(last), Some(n)) if n > last + 1);
        last = number.or(last);
        CodeLine {
            row: CodeRow {
                number: number.and_then(|n| u32::try_from(n).ok()),
                text: line.text.clone(),
                prefix: Some(match line.kind { DiffKind::Add => "+ ", DiffKind::Del => "- ", _ => "  " }.into()),
                tokens: None,
                separator,
            },
            tone: match line.kind { DiffKind::Add => Some(RowTone::Inserted), DiffKind::Del => Some(RowTone::Deleted), _ => None },
        }
    }).collect()
}

impl FolderLanes {
    pub(super) fn new(task_id: String, store: Entity<AgentsStore>, cx: &mut Context<Self>) -> Self {
        let deliveries = Deliveries::global(cx);
        let observe = [cx.observe(&store, |this, _, cx| this.follow(cx)), cx.observe(&deliveries, |_, _, cx| cx.notify())];
        Self { task_id, store, opened: None, confirm: None, undo: HashMap::new(), ask: cx.focus_handle(), deliveries, _observe: observe }
    }

    fn lanes(&self, cx: &App) -> Vec<RootChanges> {
        self.store.read(cx).root_changes(&self.task_id).unwrap_or_default().to_vec()
    }

    /// Une nouvelle lecture ferme une question ou un diff qui ne montrent plus l'état actuel.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let lanes = self.lanes(cx);
        let seq = |root: &str| lanes.iter().find(|l| l.root.root_id == root).map(|l| l.seq);
        if self.confirm.as_ref().is_some_and(|(root, shown)| seq(root) != Some(*shown)) {
            self.confirm = None;
        }
        if self.opened.as_ref().is_some_and(|(at, _)| seq(&at.root) != Some(at.seq)) {
            self.opened = None;
        }
        cx.notify();
    }

    fn toggle(&mut self, lane: &RootChanges, file: &FileChange, window: &mut Window, cx: &mut Context<Self>) {
        let at = Opened { root: lane.root.root_id.clone(), path: file.path.clone(), seq: lane.seq };
        self.opened = if self.opened.as_ref().is_some_and(|(open, _)| *open == at) {
            None
        } else {
            let name = lane_name(lane);
            let path = &file.path;
            let label = tr_format!("Changes to {path} in {name}", "Changements de {path} dans {name}");
            Some((at, cx.new(|cx| CodeLines::new(code(file), label, window, cx))))
        };
        cx.notify();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((root, _)) = self.confirm.take()
            && let Some(focus) = self.undo.get(&root)
        {
            window.focus(focus, cx);
        }
        cx.notify();
    }

    fn accept(&mut self, lane: &RootChanges, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm.as_ref() != Some(&(lane.root.root_id.clone(), lane.seq)) {
            return;
        }
        self.cancel(window, cx);
        // Une publication a pu partir pendant la question.
        if self.publishing(&lane.root.root_id, cx) {
            return;
        }
        self.store.update(cx, |s, cx| s.restore_folder(&self.task_id, lane, cx)).detach();
    }

    /// Une publication de ce dossier est en cours.
    fn publishing(&self, root: &str, cx: &App) -> bool {
        self.deliveries.read(cx).get(Source::folder(&self.task_id, root)).is_some_and(|d| d.work.is_some())
    }

    /// Où en est la publication de ce dossier : l'étape, ce qui l'a arrêtée, ce qui est parti, ou la PR
    /// gardée d'un lancement précédent.
    fn published(&self, at: usize, name: &str, root: &str, cx: &App) -> Option<AnyElement> {
        let t = *cx.tokens();
        let source = Source::folder(&self.task_id, root);
        let deliveries = self.deliveries.read(cx);
        let d = deliveries.get(&source);
        let receipt = d.and_then(|d| d.last_receipt());
        let pr = deliveries.shown_pr(&source, cx);
        let (text, color, role) = match (d.and_then(|d| d.work), d.and_then(|d| d.problem.as_ref()), receipt) {
            (Some(work), ..) => (work.label().to_owned(), t.fg_muted, Role::Status),
            (None, Some(problem), _) => (problem.text.clone(), t.diag_warning, Role::Alert),
            (None, None, Some(receipt)) => (receipt.text(), t.fg_muted, Role::Status),
            (None, None, None) => {
                let pr = &pr.as_ref()?.pr;
                (format!("{} {}", pr.kind().words("Pull request"), pr.label()), t.fg_muted, Role::Status)
            }
        };
        Some(div().flex().items_center().min_w_0().gap(px(6.0))
            .child(div().id(("folder-published", at)).role(role).aria_label(text.clone()).flex_1().min_w_0()
                .text_role(typography::META, cx).text_color(color).child(text).test_support())
            .when_some(pr, |d, pr| {
                let (label, text) = match pr.pr.kind() {
                    ForgeKind::GitHub => (tr_format!("Open the pull request of {name} on GitHub", "Ouvrir la pull request de {name} sur GitHub"), tr("Open on GitHub", "Ouvrir sur GitHub")),
                    ForgeKind::GitLab => (tr_format!("Open the merge request of {name} on GitLab", "Ouvrir la merge request de {name} sur GitLab"), tr("Open on GitLab", "Ouvrir sur GitLab")),
                };
                d.child(Self::action(("folder-open-pr", at), label, text, false, cx).on_click(move |_, _, cx| cx.open_url(&pr.url)))
            })
            .into_any_element())
    }

    fn action(id: impl Into<gpui_kit::ElementId>, label: String, text: &'static str, strong: bool, cx: &App) -> Button {
        let t = *cx.tokens();
        Button::new(id)
            .accessibility_label(label)
            .control(Control::LG, (24.0, 7.0), cx)
            .flex_none()
            .px(px(8.0))
            .border_1()
            .border_color(if strong { t.accent } else { t.hairline })
            .cursor_pointer()
            .hover(move |d| d.bg(t.chrome_hover).text_color(t.fg))
            .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
            .child(text)
    }

    fn question(&self, at: usize, lane: &RootChanges, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let name = lane_name(lane);
        let count = lane.files.len();
        let text = if count == 1 {
            tr_format!(
                "Undo the agent’s change to 1 file in {name}? The project and the other folders stay as they are.",
                "Annuler la modification de l’agent sur 1 fichier dans {name} ? Le projet et les autres dossiers restent en l’état."
            )
        } else {
            tr_format!(
                "Undo the agent’s changes to {count} files in {name}? The project and the other folders stay as they are.",
                "Annuler les modifications de l’agent sur {count} fichiers dans {name} ? Le projet et les autres dossiers restent en l’état."
            )
        };
        let shown = lane.clone();
        div().id(("folder-undo-question", at)).role(Role::Group).aria_label(text.clone()).track_focus(&self.ask)
            .flex().flex_col().gap(px(6.0)).text_role(typography::CAPTION, cx).text_color(t.fg_soft)
            .child(text)
            .child(div().flex().flex_wrap().gap(px(6.0))
                .child(Self::action(("folder-undo-cancel", at), tr("Keep changes", "Garder les changements").into(), tr("Keep changes", "Garder les changements"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))))
                .child(Self::action(("folder-undo-confirm", at), tr_format!("Undo in {name}", "Annuler les changements dans {name}"), tr("Undo changes", "Annuler les changements"), true, cx)
                    .on_click(cx.listener(move |this, _, window, cx| this.accept(&shown, window, cx)))))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel(window, cx);
                }
            }))
            .test_support().into_any_element()
    }

    fn file(&self, id: usize, lane: &RootChanges, file: &FileChange, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let name = lane_name(lane);
        let drifted = lane.drifted.contains(&file.path);
        let open = self.opened.as_ref().filter(|(at, _)| at.root == lane.root.root_id && at.path == file.path);
        let what = if file.status == FileStatus::A { tr("Added", "Ajouté") } else { tr("Modified", "Modifié") };
        let count = if file.binary { tr("Binary", "Binaire").to_owned() } else { format!("+{} −{}", file.add, file.del) };
        let mut label = format!("{}, {name}, {what}, {count}", file.path);
        if drifted {
            label = format!("{label}, {}", tr("changed since", "modifié depuis"));
        }
        let (shown_lane, shown) = (lane.clone(), file.clone());
        let has_lines = !file.lines.is_empty();
        let row = Button::new(("folder-file", id))
            .accessibility_label(label.clone())
            .aria_expanded(open.is_some())
            .w_full().min_w_0().h(px(26.0)).px(px(6.0)).gap(px(6.0)).rounded(px(6.0))
            .text_role(typography::CAPTION, cx).text_color(t.fg_soft)
            .when(has_lines, |d| d.cursor_pointer().hover(move |d| d.bg(t.panel_hover)))
            .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
            .tooltip(move |w, cx| tooltip(label.clone(), w, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if has_lines { this.toggle(&shown_lane, &shown, window, cx); }
            }))
            .child(Icon::new(if open.is_some() { Lucide::ChevronDown } else { Lucide::ChevronRight }).with_size(px(12.0)).text_color(t.fg_muted).flex_none())
            .child(div().flex_1().min_w_0().truncate().text_ellipsis_start().child(file.path.clone()))
            .when(drifted, |d| d.child(div().flex_none().text_color(t.diag_warning).child(tr("Changed since", "Modifié depuis"))))
            .child(div().flex_none().text_color(t.fg_muted).child(count));
        div().flex().flex_col().min_w_0()
            .child(row)
            .when_some(open, |d, (_, code)| {
                let rows = code.read(cx).len().min(DIFF_ROWS);
                d.child(div().w_full().min_w_0().h(px(rows as f32 * ROW_PX)).overflow_hidden().child(code.clone()))
            })
            .into_any_element()
    }

    /// Une ligne par outil MCP : ce qui a bougé pendant ses appels, sans dire qui a écrit.
    fn observed(&self, at: usize, lane: &RootChanges, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        observed_tools(lane).into_iter().enumerate().map(|(i, (tool, files, partial))| {
            let listed = files.join(", ");
            let text = tr_format!("During an MCP call · {tool}: {listed}", "Pendant un appel MCP · {tool} : {listed}");
            let text = if partial { format!("{text} {}", tr("(partial list)", "(liste incomplète)")) } else { text };
            let hint = tr(
                "MCP servers run outside the sandbox. Inser can’t tell who wrote these files, and can’t undo them.",
                "Un serveur MCP agit hors du bac à sable. Inser ne sait pas qui a écrit ces fichiers et ne peut pas les annuler.",
            );
            div().id(("folder-observed", at * 100 + i)).role(Role::Label).aria_label(text.clone())
                .min_w_0().text_role(typography::META, cx).text_color(t.diag_warning).child(text)
                .tooltip(move |w, cx| tooltip(hint, w, cx)).test_support().into_any_element()
        }).collect()
    }

    fn lane(&mut self, at: usize, first: usize, lane: &RootChanges, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let name = lane_name(lane);
        let root = lane.root.root_id.clone();
        let store = self.store.read(cx);
        let running = store.restoring_folder(&self.task_id, &root);
        let publishing = self.publishing(&root, cx);
        let refusal = store.restore_folder_refusal(&self.task_id, lane)
            .or_else(|| publishing.then(|| tr("This folder is being published.", "Ce dossier est en cours de publication.")));
        // Rien à publier tant que rien n'y a changé pendant la session.
        let publishable = !(lane.files.is_empty() && lane.observed.is_empty()) && store.folder_to_publish(&self.task_id, &root).is_ok() && !running;
        let notice = store.folder_notice(&self.task_id, &root).cloned();
        let status = match lane.root.state {
            // Un serveur MCP a pu y écrire : « aucun changement » serait faux.
            FolderPresence::Present if lane.files.is_empty() && !lane.observed.is_empty() => {
                tr("No change by the agent", "Aucun changement de l’agent").to_owned()
            }
            FolderPresence::Present if lane.files.is_empty() => tr("No changes", "Aucun changement").to_owned(),
            FolderPresence::Present => match lane.files.len() {
                1 => tr("1 file", "1 fichier").to_owned(),
                n => tr_format!("{n} files", "{n} fichiers"),
            },
            FolderPresence::Missing => tr("Folder not found", "Dossier introuvable").to_owned(),
            FolderPresence::Replaced => tr("Another folder is at this path", "Un autre dossier occupe ce chemin").to_owned(),
        };
        let lost = lane.root.state != FolderPresence::Present;
        let path = lane.root.path.clone();
        let label = format!("{name}, {path}, {status}");
        let focus = self.undo.entry(root.clone()).or_insert_with(|| cx.focus_handle().tab_stop(true)).clone();
        let asking = self.confirm.as_ref().is_some_and(|(open, seq)| *open == root && *seq == lane.seq);
        let seq = lane.seq;
        let text = if running {
            tr("Undoing…", "Annulation…")
        } else if lane.restoring {
            tr("Finish undoing", "Terminer l’annulation")
        } else {
            tr("Undo", "Annuler")
        };
        let hint = refusal.unwrap_or(tr("Undo the agent’s changes in this folder only", "Annuler les changements de l’agent dans ce seul dossier"));
        let blocked = refusal.is_some() || running;
        let show_undo = !lane.files.is_empty() || lane.restoring;
        let head = div().flex().items_center().min_w_0().gap(px(6.0))
            .child(Icon::new(Lucide::Folder).with_size(px(14.0)).text_color(t.fg_muted).flex_none())
            .child(div().id(("folder-lane-name", at)).role(Role::Label).aria_label(label).flex_1().min_w_0().truncate()
                .text_role(typography::THREAD_META, cx).text_color(t.fg).child(name.clone())
                .tooltip(move |w, cx| tooltip(path.clone(), w, cx)).test_support())
            .child(div().flex_none().text_role(typography::META, cx).text_color(if lost { t.diag_warning } else { t.fg_muted }).child(status))
            .when(publishable && !asking, |d| {
                let root = lane.root.root_id.clone();
                let hint = tr("Commit, push and open a pull request for this folder only, after you confirm", "Commiter, pousser et ouvrir une pull request pour ce seul dossier, après confirmation");
                d.child(Self::action(("folder-publish", at), tr_format!("Publish {name}", "Publier {name}"), tr("Publish…", "Publier…"), false, cx)
                    .tooltip(move |w, cx| tooltip(hint, w, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |s, cx| s.open_folder_delivery(&this.task_id, &root, cx));
                    })))
            })
            // La question a ses deux réponses : pas de troisième bouton du même nom.
            .when(show_undo && !asking, |d| d.child(
                Self::action(("folder-undo", at), tr_format!("Undo changes in {name}", "Annuler les changements dans {name}"), text, false, cx)
                    .track_focus(&focus)
                    .disabled(blocked)
                    .when(blocked, |d| d.text_color(t.fg_muted))
                    .tooltip(move |w, cx| tooltip(hint, w, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm = Some((root.clone(), seq));
                        window.focus(&this.ask, cx);
                        cx.notify();
                    })),
            ));
        let files: Vec<_> = lane.files.iter().enumerate().map(|(i, file)| self.file(first + i, lane, file, cx)).collect();
        div().id(("folder-lane", at)).role(Role::Group).aria_label(name.clone())
            .flex().flex_col().min_w_0().gap(px(4.0)).p(px(8.0)).rounded(px(8.0)).border_1().border_color(t.hairline)
            .child(head)
            .when_some(notice, |d, notice| {
                let (text, color, role) = match notice {
                    FolderNotice::Done(text) => (text, t.fg_muted, Role::Status),
                    FolderNotice::Refused(text) => (text, t.diag_warning, Role::Alert),
                };
                d.child(div().id(("folder-notice", at)).role(role).aria_label(text.clone())
                    .text_role(typography::META, cx).text_color(color).child(text).test_support())
            })
            .children(self.published(at, &name, &lane.root.root_id, cx))
            .when(asking, |d| d.child(self.question(at, lane, cx)))
            .children(files)
            .children(self.observed(at, lane, cx))
            .when(lane.truncated, |d| d.child(div().text_role(typography::META, cx).text_color(t.diag_warning).child(partial_text())))
            .test_support().into_any_element()
    }
}

impl Render for FolderLanes {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lanes = self.lanes(cx);
        if lanes.is_empty() {
            return div().into_any_element();
        }
        let t = *cx.tokens();
        let project = self.store.read(cx).tasks.get(&self.task_id).map(|task| shown_project(&repo_name(&task.repo))).unwrap_or_default();
        let title = tr("Additional folders", "Dossiers supplémentaires");
        let mut first = 0;
        let rows: Vec<_> = lanes.iter().enumerate().map(|(at, lane)| {
            let row = self.lane(at, first, lane, cx);
            first += lane.files.len();
            row
        }).collect();
        div().flex().flex_col().flex_none().min_w_0().max_h(relative(0.55)).px(px(12.0)).pb(px(8.0)).gap(px(6.0))
            .child(div().flex_none().text_role(typography::META, cx).text_color(t.fg_muted).child(title))
            .child(div().id("folder-lanes").role(Role::List).aria_label(title).flex().flex_col().min_h_0().min_w_0().gap(px(6.0)).overflow_y_scroll().children(rows).test_support())
            .child(div().flex_none().truncate().text_role(typography::META, cx).text_color(t.fg_muted).child(tr_format!("Project · {project}", "Projet · {project}")))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
