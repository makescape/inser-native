//! DEV-INS-92 · Ce que la fiche montre de la publication faite par l'app : « Publier… », qui ouvre
//! la fenêtre de relecture ([`crate::delivery_dialog`]), et « Pousser », pour les commits qui
//! attendent sur une branche déjà publiée, par exemple après une correction de CI. Le résumé Git
//! du dossier de la session est relu avec les autres lectures de la machine.
//!
//! Sous une PR en brouillon, la fiche dit pourquoi elle ne se fusionne pas et propose de la marquer
//! prête pour la revue. Après un push ou ce passage, la PR est relue jusqu'à ce que GitHub montre le
//! nouvel état : sa première réponse est souvent encore l'ancienne.

use inser_agents::review::delivery::{self, Deliveries, DeliveryEvent};
use inser_core::git::deliver::Glance;
use inser_core::session_panel::pr_link::{ActiveLink, PrSnapshot};

use super::*;

/// GitHub lance la CI quelques secondes après un push : les contrôles suivis sont relus après.
const CI_AFTER_PUSH: [Duration; 4] = [Duration::from_secs(3), Duration::from_secs(15), Duration::from_secs(40), Duration::from_secs(90)];

/// Relectures de la PR après la première, tant que GitHub montre l'ancien état.
const LINK_AFTER: [Duration; 5] =
    [Duration::from_secs(2), Duration::from_secs(4), Duration::from_secs(8), Duration::from_secs(15), Duration::from_secs(30)];

/// Le résumé Git du dossier de la session, et la lecture qui l'a donné.
#[derive(Default)]
pub(super) struct DeliveryCard {
    glance: Option<Glance>,
    serial: u64,
    /// La PR attendue dans son nouvel état ; lâchée avec la fiche, ou par l'attente suivante.
    settling: Option<Task<()>>,
}

pub(crate) fn push_label(commits: usize) -> String {
    match commits {
        1 => tr("Push 1 commit", "Pousser 1 commit").into(),
        n => tr_format!("Push {n} commits", "Pousser {n} commits"),
    }
}

pub(crate) fn draft_line() -> &'static str {
    tr(
        "Draft: it can’t be merged until it is marked as ready for review.",
        "Brouillon : elle ne peut pas être fusionnée tant qu’elle n’est pas marquée prête pour la revue.",
    )
}

/// Il y a de quoi publier : des fichiers, des commits, ou une branche publiée sans PR.
pub(super) fn publishable(g: &Glance, has_pr: bool) -> bool {
    g.changed > 0 || (g.ahead > 0 && !g.pushable()) || (g.published && !g.on_default && g.branch.is_some() && !has_pr)
}

impl SessionPanelView {
    pub(super) fn observe_deliveries(cx: &mut Context<Self>) -> [Subscription; 2] {
        let deliveries = Deliveries::global(cx);
        [
            cx.observe(&deliveries, |_, _, cx| cx.notify()),
            cx.subscribe(&deliveries, |this, deliveries, event: &DeliveryEvent, cx| match event {
                DeliveryEvent::Settled(task_id) if this.card.as_ref().is_some_and(|c| c.task_id == *task_id) => {
                    this.read_glance(cx).detach();
                    let receipt = deliveries.read(cx).get(task_id.as_str()).and_then(|d| d.receipt.as_ref());
                    let Some(commit) = receipt.filter(|r| r.remote.is_some()).map(|r| r.commit.clone()) else {
                        this.read_links(cx);
                        return;
                    };
                    this.reread_link(move |s| s.head_sha.eq_ignore_ascii_case(&commit), cx);
                    this.watch_new_ci(cx);
                }
                DeliveryEvent::Ready(pr) => {
                    let shown = this.card.as_ref().is_some_and(|c| c.link.resolution().active.iter().any(|a| a.pr.same(pr)));
                    if shown {
                        let pr = pr.clone();
                        this.reread_link(move |s| s.pr.same(&pr) && !s.is_draft, cx);
                    }
                }
                DeliveryEvent::Settled(_) => {}
            }),
        ]
    }

    /// Relit le résumé Git du dossier de la session. Rien ne part vers le dépôt distant.
    pub(crate) fn read_glance(&mut self, cx: &mut Context<Self>) -> Task<()> {
        if !self.on_this_machine(cx) {
            return Task::ready(());
        }
        let Some(card) = &mut self.card else { return Task::ready(()) };
        let Some(folder) = value_of(&card.folder) else { return Task::ready(()) };
        card.delivery.serial += 1;
        let (task_id, serial) = (card.task_id.clone(), card.delivery.serial);
        let read = delivery::glance(&folder, cx);
        cx.spawn(async move |this, cx| {
            let glance = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(card) = this.card.as_mut().filter(|c| c.task_id == task_id && c.delivery.serial == serial)
                    && card.delivery.glance != glance
                {
                    card.delivery.glance = glance;
                    cx.notify();
                }
            });
        })
    }

    /// Relit la PR liée maintenant, puis jusqu'à ce que GitHub la montre dans l'état attendu.
    pub(super) fn reread_link(&mut self, settled: impl Fn(&PrSnapshot) -> bool + 'static, cx: &mut Context<Self>) {
        self.read_links(cx);
        let Some(task_id) = self.card.as_ref().map(|c| c.task_id.clone()) else { return };
        let wait = cx.spawn(async move |this, cx| {
            for wait in LINK_AFTER {
                cx.background_executor().timer(wait).await;
                let done = this.update(cx, |this, cx| {
                    let Some(card) = this.card.as_ref().filter(|c| c.task_id == task_id) else { return true };
                    let active = card.link.resolution().active;
                    if active.is_empty() || active.iter().filter_map(|a| a.snapshot.as_ref()).any(&settled) {
                        return true;
                    }
                    // Une lecture en cours, ou une liaison que l'utilisateur modifie, passe d'abord.
                    if !card.link.busy() && !card.link.editing {
                        this.read_links(cx);
                    }
                    false
                });
                if !matches!(done, Ok(false)) {
                    return;
                }
            }
        });
        if let Some(card) = &mut self.card {
            card.delivery.settling = Some(wait);
        }
    }

    /// Sous un brouillon ouvert : pourquoi la fusion n'est pas proposée, et de quoi la permettre.
    pub(super) fn ready_rows(&self, index: usize, active: &ActiveLink, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let Some(shown) = active.snapshot.as_ref().filter(|s| active.fresh && s.is_draft && s.state == "OPEN") else { return Vec::new() };
        if delivery::tools(cx).is_none() {
            return Vec::new();
        }
        let deliveries = Deliveries::global(cx);
        let state = deliveries.read(cx).readying(&shown.pr).map(|s| s.map(str::to_owned));
        let id = format!("agents-sp-ready-{index}");
        let mut rows = vec![super::pr_link::pr_note("ready", index * 2, draft_line(), t.fg_muted, cx)];
        if state == Some(None) {
            rows.push(row(id, Lucide::LoaderCircle, tr("Marking as ready for review…", "Passage en prête pour la revue…"), None, None, None, cx));
            return rows;
        }
        let snapshot = shown.clone();
        rows.push(row(
            id,
            Lucide::GitPullRequest,
            tr("Mark as ready for review", "Marquer comme prête pour la revue"),
            None,
            Some(tr("GitHub notifies the reviewers. Nothing is merged.", "GitHub prévient les relecteurs. Rien n’est fusionné.").into()),
            Some(Box::new(move |_, cx| deliveries.update(cx, |d, cx| d.mark_ready(snapshot.clone(), cx)))),
            cx,
        ));
        if let Some(Some(why)) = state {
            rows.push(super::pr_link::pr_note("ready", index * 2 + 1, why, t.danger, cx));
        }
        rows
    }

    /// Un push vient de partir : les contrôles suivis montrent la nouvelle révision sans attendre
    /// la prochaine lecture périodique. Le suivi d'une PR neuve démarre après sa première lecture.
    fn watch_new_ci(&self, cx: &mut Context<Self>) {
        let Some(task_id) = self.card.as_ref().map(|c| c.task_id.clone()) else { return };
        cx.spawn(async move |this, cx| {
            for wait in CI_AFTER_PUSH {
                cx.background_executor().timer(wait).await;
                let shown = this.update(cx, |this, cx| {
                    let Some(card) = this.card.as_ref().filter(|c| c.task_id == task_id) else { return false };
                    if let Some(key) = card.ci.follow.as_ref().map(|f| f.key().to_string()) {
                        this.store.update(cx, |s, cx| s.refresh_ci(&key, cx));
                    }
                    true
                });
                if !matches!(shown, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Les lignes « Pousser » et « Publier… », et l'issue du dernier envoi.
    pub(super) fn delivery_rows(&self, task_id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = *cx.tokens();
        let card = self.card.as_ref()?;
        let s = self.store.read(cx);
        if !s.delivery_offered(task_id) {
            return None;
        }
        let deliveries = Deliveries::global(cx);
        let d = deliveries.read(cx);
        let slot = d.get(task_id);
        let store = self.store.clone();
        let id = task_id.to_string();
        let open = self.leave(move |_, cx| store.update(cx, |s, cx| s.open_delivery(&id, cx)));
        if let Some(work) = slot.and_then(|s| s.work) {
            return Some(plain(vec![row("agents-sp-deliver", Lucide::LoaderCircle, work.label(), None, None, Some(open), cx)]));
        }
        let glance = card.delivery.glance.as_ref()?;
        let mut rows = Vec::new();
        if glance.pushable() {
            let target = format!("{}/{}", glance.remote.as_deref().unwrap_or_default(), glance.branch.as_deref().unwrap_or_default());
            let folder = value_of(&card.folder)?;
            let (deliveries, id) = (deliveries.clone(), task_id.to_string());
            rows.push(row(
                "agents-sp-push",
                Lucide::CloudUpload,
                push_label(glance.ahead),
                Some(muted(target.clone(), cx)),
                Some(tr_format!("Push to {target}. Never forced.", "Pousse vers {target}. Jamais forcé.").into()),
                Some(Box::new(move |_, cx| deliveries.update(cx, |d, cx| d.push(&id, &folder, cx)))),
                cx,
            ));
        }
        // Avant la première lecture, proposer d'ouvrir une PR se tromperait de mot, ou en doublerait une.
        let unknown = card.link.unknown_yet();
        let has_pr = unknown || !card.link.resolution().active.is_empty();
        if publishable(glance, has_pr) {
            let only_pr = glance.changed == 0 && glance.ahead == 0;
            rows.push(row(
                "agents-sp-deliver",
                if only_pr { Lucide::GitPullRequest } else { Lucide::CloudUpload },
                if only_pr { tr("Open a pull request…", "Ouvrir une pull request…") } else { tr("Publish…", "Publier…") },
                (!only_pr && !unknown).then(|| muted(tr("commit, push, PR", "commit, push, PR"), cx)),
                Some(
                    tr(
                        "Choose the files, review the branch, title and target. Nothing is sent before you confirm.",
                        "Choisis les fichiers, relis la branche, le titre et la cible. Rien ne part avant ta confirmation.",
                    )
                    .into(),
                ),
                Some(open),
                cx,
            ));
        }
        if let Some(problem) = slot.and_then(|s| s.problem.as_ref()) {
            rows.push(super::pr_link::pr_note("deliver-problem", 0, problem.text.clone(), t.danger, cx));
        } else if let Some(receipt) = slot.and_then(|s| s.receipt.as_ref()) {
            rows.push(super::pr_link::pr_note("deliver-done", 0, receipt.text(), t.fg_muted, cx));
        }
        (!rows.is_empty()).then(|| plain(rows))
    }
}

/// Essais de la fenêtre « Publier » : la fiche lit la PR avec le même faux `gh`.
#[cfg(test)]
pub(crate) fn set_forge(cx: &mut App, forge: std::sync::Arc<dyn inser_core::session_panel::pr_link::ForgeRunner>) {
    cx.set_global(super::pr_link::TestForge(forge));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glance() -> Glance {
        Glance { branch: Some("inser/a".into()), remote: Some("origin".into()), on_default: false, published: true, changed: 0, ahead: 0 }
    }

    #[test]
    fn pousser_et_publier_se_montrent_quand_ils_servent() {
        assert!(!publishable(&glance(), true), "branche à jour, PR ouverte : rien à faire");
        assert!(publishable(&glance(), false), "publiée sans PR");
        assert!(publishable(&Glance { changed: 1, ..glance() }, true));
        // Des commits de l'agent sur une branche publiée : un push suffit.
        let ahead = Glance { ahead: 2, ..glance() };
        assert!(ahead.pushable() && !publishable(&ahead, true));
        assert_eq!((push_label(1).as_str(), push_label(2).as_str()), ("Push 1 commit", "Push 2 commits"));
        // Sur la branche par défaut, ou jamais publiée : la fenêtre, pas un push direct.
        for g in [Glance { ahead: 1, on_default: true, ..glance() }, Glance { ahead: 1, published: false, ..glance() }] {
            assert!(!g.pushable() && publishable(&g, true), "{g:?}");
        }
        assert!(!publishable(&Glance { on_default: true, ..glance() }, false), "main propre et à jour");
    }
}
