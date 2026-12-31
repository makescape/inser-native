//! US11 · Ce que le profil garde de la PR de chaque tâche (T060) : le choix explicite, le
//! retrait local et le dernier état lu, daté et rattaché à son compte. Une clé par tâche
//! (`inser.agents.prLinks.<profil>.<tâche>`) : une écriture ne touche jamais les autres sessions.
//!
//! Un fichier illisible ou écrit par une version plus récente n'est jamais remplacé : la
//! liaison reste alors en lecture seule. Rien ici ne contacte GitHub.

use std::cell::OnceCell;
use std::rc::Rc;

use gpui_kit::{App, Context};
use inser_core::session_panel::forge::tr;
use inser_core::session_panel::pr_link::{
    LINKS_VERSION, LinkOrigin, LinkReport, Lookup, PrRef, PrSnapshot, PublishedLink, PublishedPr, TaskPrLinks,
    published_link, resolve,
};

use crate::harness::{JournalEvent, PullRequestKind};
use crate::persist::{Storage, storage};
use crate::review::actions::correction::CorrectionKey;
use crate::review::copy::as_published;
use crate::review::panel::pr_state;
use crate::store::{AgentsStore, PrHeadChange, PrHeadCheck, PrHeadRead};

const KEY_PREFIX: &str = "inser.agents.prLinks.";

fn key(profile: &str, task_id: &str) -> String {
    format!("{KEY_PREFIX}{profile}.{task_id}")
}

fn unreadable() -> String {
    tr(
        "The saved pull request link can’t be read. It was kept unchanged.",
        "La liaison de pull request enregistrée est illisible. Elle reste inchangée.",
    )
    .into()
}

fn read(storage: &Storage, profile: &str, task_id: &str) -> Result<TaskPrLinks, String> {
    let Some(text) = storage.try_get(&key(profile, task_id)).map_err(|_| unreadable())? else {
        return Ok(TaskPrLinks::default());
    };
    let links: TaskPrLinks = serde_json::from_str(&text).map_err(|_| unreadable())?;
    if links.version > LINKS_VERSION {
        return Err(tr(
            "This pull request link was saved by a newer version of Inser. It stays read-only.",
            "Cette liaison a été enregistrée par une version plus récente d’Inser. Elle reste en lecture seule.",
        )
        .into());
    }
    if links.links.iter().any(|link| !link.pr.is_valid())
        || links
            .last
            .iter()
            .any(|snap| !snap.pr.is_valid() || snap.url != snap.pr.url())
    {
        return Err(unreadable());
    }
    Ok(links)
}

/// Le dernier reçu `task.changes_published` de la tâche, interprété. Une URL de comparaison
/// n'est jamais une PR.
pub(crate) fn published_of(event: &JournalEvent) -> Option<PublishedPr> {
    if event.kind != "task.changes_published" {
        return None;
    }
    let p = as_published(event)?;
    let pr = p.pull_request.as_ref();
    let link = published_link(
        pr.is_some_and(|r| r.kind == PullRequestKind::Compare),
        pr.map(|r| r.url.as_str()),
        p.pull_request_error.as_deref(),
    );
    Some(PublishedPr {
        seq: event.seq,
        ts_ms: event.ts_ms,
        branch: p.branch,
        commit: p.commit,
        remote: p.remote,
        link,
    })
}

/// L'état d'une PR tel que la liste des sessions le dessine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrMarkState {
    Open,
    Draft,
    Merged,
    Closed,
    /// Liée, jamais relue avec ce compte.
    Unread,
}

/// La dernière PR connue d'une session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrMark {
    pub number: u64,
    pub state: PrMarkState,
}

impl PrMark {
    fn of(links: &TaskPrLinks) -> Option<Self> {
        let (pr, snapshot) = links.known()?;
        let state = match snapshot {
            None => PrMarkState::Unread,
            Some(s) => match s.state.as_str() {
                "MERGED" => PrMarkState::Merged,
                "CLOSED" => PrMarkState::Closed,
                _ if s.is_draft => PrMarkState::Draft,
                _ => PrMarkState::Open,
            },
        };
        Some(Self { number: pr.number, state })
    }

    /// « PR #148 ouverte », pour l'infobulle et la description accessible.
    pub fn spoken(self) -> String {
        let number = self.number;
        let state = match self.state {
            PrMarkState::Unread => return format!("PR #{number}"),
            PrMarkState::Open => pr_state("OPEN", false),
            PrMarkState::Draft => pr_state("OPEN", true),
            PrMarkState::Merged => pr_state("MERGED", false),
            PrMarkState::Closed => pr_state("CLOSED", false),
        };
        format!("PR #{number} {state}")
    }
}

impl AgentsStore {
    /// La dernière PR connue de `task_id`, pour la liste. Lue une fois sur disque, puis gardée
    /// jusqu'à la prochaine écriture de sa liaison : la liste se redessine à chaque image d'un
    /// tour en cours et ne doit rien relire. Une liaison illisible ne montre rien ici, la fiche
    /// de la session dit pourquoi.
    pub fn pr_mark(&self, task_id: &str, cx: &App) -> Option<PrMark> {
        let scope = (self.draft_profile(), task_id.to_string());
        if let Some(known) = self.rt.pr_marks.borrow().get(&scope) {
            return *known;
        }
        let mark = self.pr_links(task_id, cx).ok().as_ref().and_then(PrMark::of);
        self.rt.pr_marks.borrow_mut().insert(scope, mark);
        mark
    }

    /// Ce que le profil garde pour `task_id` ; `Err` : illisible ou trop récent, gardé tel quel.
    pub fn pr_links(&self, task_id: &str, cx: &App) -> Result<TaskPrLinks, String> {
        read(&storage(cx), &self.draft_profile(), task_id)
    }

    pub fn pr_link_revision(&self, task_id: &str) -> u64 {
        self.rt.pr_bindings.get(&(self.draft_profile(), task_id.into())).map_or(0, |b| b.revision)
    }

    pub(crate) fn automatic_pr_revision(&self, key: &CorrectionKey) -> Option<u64> {
        let binding = self.rt.pr_bindings.get(&(key.profile.clone(), key.task_id.clone()))?;
        let (pr, account, _) = binding.automatic.as_ref()?;
        (*pr == key.pr.key() && account.eq_ignore_ascii_case(&key.account)).then_some(binding.revision)
    }

    fn change_pr_choice(&mut self, task_id: &str) {
        let profile = self.draft_profile();
        let binding = self.rt.pr_bindings.entry((profile, task_id.into())).or_default();
        binding.automatic = None;
        binding.revision += 1;
        binding.last_choice = binding.revision;
    }

    /// Une suggestion ne remplace ni un choix explicite ni un reçu prioritaire.
    /// Même sans sauvegarde, le retour de Q à P est une deuxième transition.
    fn note_resolution(&mut self, task_id: &str, saved: &TaskPrLinks, published: Option<&PublishedPr>, report: &LinkReport) {
        if !saved.links.is_empty() || (report.suggestion.is_none() && report.published.is_none()) { return; }
        let Some(account) = report.forge.account() else { return };
        let resolution = resolve(saved, published, Some(report));
        let next = match resolution.active.first() {
            Some(link) => {
                if link.snapshot.as_ref().is_some_and(|s| !s.account.eq_ignore_ascii_case(account) || !s.pr.same(&link.pr)) {
                    return;
                }
                Some((link.pr.key(), account.to_ascii_lowercase(), link.origin))
            }
            None => None,
        };
        let profile = self.draft_profile();
        let binding = self.rt.pr_bindings.entry((profile, task_id.into())).or_default();
        if binding.automatic != next {
            binding.automatic = next;
            binding.revision += 1;
        }
    }

    /// Le reçu prime dès son arrivée. Seule la relecture de la forge
    /// pourra installer une nouvelle résolution utilisable.
    pub(crate) fn note_publication(&mut self, task_id: &str, published: &PublishedPr, cx: &App) {
        let scope = (self.draft_profile(), task_id.to_string());
        let Some((pr, _, origin)) = self.rt.pr_bindings.get(&scope).and_then(|b| b.automatic.as_ref()) else { return };
        if self.pr_links(task_id, cx).is_ok_and(|saved| !saved.links.is_empty() || saved.masks(published)) {
            return;
        }
        let changed = match &published.link {
            PublishedLink::Pull(next) => next.key() != *pr || *origin != LinkOrigin::Published,
            _ => *origin == LinkOrigin::Published,
        };
        if changed && let Some(binding) = self.rt.pr_bindings.get_mut(&scope) {
            binding.automatic = None;
            binding.revision += 1;
        }
    }

    pub(crate) fn watch_pr_head(&mut self, key: &CorrectionKey) -> Rc<OnceCell<PrHeadChange>> {
        let refusal = Rc::new(OnceCell::new());
        self.rt.pr_head_checks.retain(|check| check.refusal.strong_count() > 0);
        let scope = self.pr_head_read(&key.task_id);
        self.rt.pr_head_checks.push(PrHeadCheck { scope, key: key.clone(), refusal: Rc::downgrade(&refusal) });
        refusal
    }

    pub fn pr_head_read(&self, task_id: &str) -> PrHeadRead {
        PrHeadRead {
            task_id: task_id.to_string(),
            project: self.tasks.get(task_id).map(|t| t.repo.clone()),
            profile: self.draft_profile(),
            epoch: self.epoch,
            revision: self.pr_link_revision(task_id),
        }
    }

    /// Une seconde lecture de A ne peut effacer B, même si B n’a pas pu être enregistrée.
    fn note_pr_change(&self, task_id: &str, pr: &PrRef, account: &str, head: Option<&str>, reason: impl Fn() -> PrHeadChange) {
        self.invalidate_pr(task_id, |key| key.pr.same(pr) && key.account.eq_ignore_ascii_case(account)
            && head.is_none_or(|sha| !key.head_sha.eq_ignore_ascii_case(sha)), reason);
    }

    fn invalidate_pr(&self, task_id: &str, affected: impl Fn(&CorrectionKey) -> bool, reason: impl Fn() -> PrHeadChange) {
        for check in &self.rt.pr_head_checks {
            let key = &check.key;
            if key.task_id == task_id && key.profile == check.scope.profile && affected(key)
                && let Some(refusal) = check.refusal.upgrade()
                && check.scope.current(self) && self.session_connected(task_id)
            {
                refusal.get_or_init(&reason);
            }
        }
    }

    fn note_lookup(&self, task_id: &str, lookup: &Lookup, account: Option<&str>) {
        let snapshots = match lookup {
            Lookup::Found(snapshot) => std::slice::from_ref(snapshot),
            Lookup::Candidates(list) => list.as_slice(),
            _ => return,
        };
        for s in snapshots {
            if account.is_none_or(|a| a.eq_ignore_ascii_case(&s.account)) {
                self.note_pr_change(task_id, &s.pr, &s.account, Some(&s.head_sha), || PrHeadChange::Moved);
            }
        }
    }

    pub fn note_pr_heads(&self, task_id: &str, report: &LinkReport) {
        let Some(account) = report.forge.account() else { return };
        for result in report.links.iter().map(|(_, l)| l).chain(&report.published).chain(&report.suggestion) {
            self.note_lookup(task_id, result, Some(account));
        }
    }

    /// Le reçu de publication lu au journal, s'il décrit une publication.
    pub fn published_pr(event: Option<&JournalEvent>) -> Option<PublishedPr> {
        published_of(event?)
    }

    fn update_pr_links(
        &mut self,
        task_id: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Self, &mut TaskPrLinks) -> bool,
    ) -> Result<TaskPrLinks, String> {
        if !self.tasks.contains_key(task_id) {
            return Err(tr(
                "This session no longer exists",
                "Cette session n’existe plus",
            )
            .into());
        }
        let storage = storage(cx);
        let profile = self.draft_profile();
        let mut links = read(&storage, &profile, task_id)?;
        if change(self, &mut links) {
            storage.set_json(&key(&profile, task_id), &links)?;
            self.rt.pr_marks.borrow_mut().remove(&(profile, task_id.to_string()));
            cx.notify();
        }
        Ok(links)
    }

    /// Retient `snapshot` pour la tâche (une PR par dépôt de base) et lève le masque d'un retrait.
    pub fn choose_pr(
        &mut self,
        task_id: &str,
        snapshot: &PrSnapshot,
        origin: LinkOrigin,
        cx: &mut Context<Self>,
    ) -> Result<TaskPrLinks, String> {
        let at = crate::now_ms();
        let saved = self.update_pr_links(task_id, cx, |_, links| {
            links.choose(snapshot, origin, at);
            true
        })?;
        self.change_pr_choice(task_id);
        Ok(saved)
    }

    /// Retrait local : la PR n'est ni fermée ni modifiée. Reçu antérieur et suggestion restent
    /// masqués jusqu'au prochain choix.
    pub fn unlink_pr(
        &mut self,
        task_id: &str,
        pr: &PrRef,
        cx: &mut Context<Self>,
    ) -> Result<TaskPrLinks, String> {
        let at = crate::now_ms();
        let saved = self.update_pr_links(task_id, cx, |_, links| {
            links.unlink(pr, at);
            true
        })?;
        self.change_pr_choice(task_id);
        Ok(saved)
    }

    /// Garde ce qu'une lecture a donné ; un autre compte invalide les états gardés. Une lecture
    /// en échec n'efface rien.
    pub fn observe_pr_report(
        &mut self,
        task_id: &str,
        report: &LinkReport,
        cx: &mut Context<Self>,
    ) -> Result<TaskPrLinks, String> {
        self.observe_pr_resolution(task_id, None, report, cx)
    }

    pub fn observe_pr_resolution(
        &mut self, task_id: &str, published: Option<&PublishedPr>, report: &LinkReport, cx: &mut Context<Self>,
    ) -> Result<TaskPrLinks, String> {
        if let Some(account) = report.forge.account() {
            self.pr_head_read(task_id).observe_account(self, account);
        }
        self.note_pr_heads(task_id, report);
        self.save_pr_resolution(task_id, published, report, cx)
    }

    /// Les observations ont déjà été distribuées à réception. Les rejouer
    /// ici pourrait invalider une préparation née entre deux réponses.
    pub fn save_pr_resolution(
        &mut self, task_id: &str, published: Option<&PublishedPr>, report: &LinkReport, cx: &mut Context<Self>,
    ) -> Result<TaskPrLinks, String> {
        self.update_pr_links(task_id, cx, |store, links| {
            store.note_resolution(task_id, links, published, report);
            links.observe(report)
        })
    }

    /// La tâche a été supprimée : sa liaison locale aussi.
    pub(crate) fn forget_pr_links(&self, task_id: &str, cx: &App) {
        let profile = self.draft_profile();
        let _ = storage(cx).remove(&key(&profile, task_id));
        crate::review::delivery::forget_folder_prs(&profile, task_id, cx);
        self.rt.pr_marks.borrow_mut().remove(&(profile, task_id.to_string()));
    }
}

impl PrHeadRead {
    pub(crate) fn same_session(&self, store: &AgentsStore) -> bool {
        self.epoch == store.epoch && self.profile == store.draft_profile()
            && store.tasks.get(&self.task_id).map(|t| &t.repo) == self.project.as_ref()
    }

    /// Une suggestion intermédiaire invalide la correction sans annuler
    /// l’actualisation la plus récente de la fiche. Un choix explicite prime.
    pub fn choice_current(&self, store: &AgentsStore) -> bool {
        self.same_session(store) && store.rt.pr_bindings.get(&(self.profile.clone(), self.task_id.clone()))
            .is_none_or(|binding| binding.last_choice <= self.revision)
    }

    pub fn current(&self, store: &AgentsStore) -> bool {
        self.same_session(store) && self.revision == store.pr_link_revision(&self.task_id)
    }

    pub fn observe(&self, store: &AgentsStore, pr: &PrRef, account: &str, head: &str) {
        if self.current(store) {
            store.note_pr_change(&self.task_id, pr, account, Some(head), || PrHeadChange::Moved);
        }
    }

    /// /user qualifie la lecture entière de cette tâche, avant même la première PR.
    pub fn observe_account(&self, store: &AgentsStore, account: &str) {
        if self.current(store) {
            store.invalidate_pr(&self.task_id, |key| !key.account.eq_ignore_ascii_case(account),
                || PrHeadChange::Unreadable(tr("GitHub account changed", "Le compte GitHub a changé").into()));
        }
    }

    pub fn account_changed(&self, store: &AgentsStore, pr: &PrRef, account: &str, why: &str) {
        if self.current(store) {
            store.note_pr_change(&self.task_id, pr, account, None, || PrHeadChange::Unreadable(why.into()));
        }
    }

    /// Le rapport peut encore attendre une autre PR. Une liaison illisible
    /// n’efface pas le déplacement et reste le motif à présenter.
    pub fn observe_link(&self, store: &AgentsStore, pr: &PrRef, account: &str, head: &str, cx: &App) {
        if self.current(store) {
            store.note_pr_change(&self.task_id, pr, account, Some(head), || match store.pr_links(&self.task_id, cx) {
                Ok(_) => PrHeadChange::Moved,
                Err(why) => PrHeadChange::Unreadable(why),
            });
        }
    }

    /// Une recherche peut retrouver une PR déjà suivie. Rien n’est choisi ici.
    pub fn observe_lookup(&self, store: &AgentsStore, lookup: &Lookup) {
        if self.current(store) {
            store.note_lookup(&self.task_id, lookup, None);
        }
    }

    /// Le cache ne peut plus être mis à jour. Une panne de lecture ne vaut pas
    /// confirmation de la liaison et son rétablissement n’annule pas le refus.
    pub fn observe_links(&self, store: &mut AgentsStore, before: &TaskPrLinks, published: Option<&PublishedPr>, report: &LinkReport, cx: &App) {
        if !self.current(store) { return; }
        match store.pr_links(&self.task_id, cx) {
            Ok(now) if now.links != before.links || now.unlinked_at_ms != before.unlinked_at_ms => {}
            Ok(now) => store.note_resolution(&self.task_id, &now, published, report),
            Err(_) => store.note_resolution(&self.task_id, before, published, report),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use inser_core::session_panel::pr_link::{ForgeState, Lookup, PublishedLink};
    use serde_json::json;

    use crate::harness::TaskView;
    use crate::persist::set_storage;

    const TASK: &str = "desk-1795940000000-aaaaaa";
    const NOW: i64 = 1_800_000_000_000;

    fn snapshot(owner: &str, number: u64, account: &str, at: i64) -> PrSnapshot {
        PrSnapshot {
            pr: PrRef::github(owner, "app", number).unwrap(),
            title: format!("PR {number}"),
            url: format!("https://github.com/{owner}/app/pull/{number}"),
            state: "OPEN".into(),
            is_draft: false,
            base_ref: "main".into(),
            base_sha: Some("b0b0b0b".into()),
            head_owner: Some(owner.into()),
            head_repo: Some("app".into()),
            head_ref: "inser/task-a".into(),
            head_sha: "1212aaa".into(),
            observed_at_ms: at,
            account: account.into(),
        }
    }

    fn fresh(cx: &mut TestAppContext) -> (Entity<AgentsStore>, Storage) {
        cx.update(|cx| {
            let storage = Storage::memory();
            set_storage(cx, storage.clone());
            let store = cx.new(|_| {
                let mut s = AgentsStore::empty();
                let task: TaskView = serde_json::from_value(json!({
                    "taskId": TASK, "repo": "/synth/inser", "engine": "codex", "state": "idle"
                }))
                .unwrap();
                s.tasks.insert(TASK.into(), task);
                s
            });
            (store, storage)
        })
    }

    /// La liste montre le dernier choix, sinon la dernière PR vue, sauf après un retrait ; elle ne
    /// relit le stockage qu'après une écriture.
    #[gpui_kit::test]
    fn la_pr_de_la_liste_suit_les_ecritures_sans_relire(cx: &mut TestAppContext) {
        let (store, storage) = fresh(cx);
        store.update(cx, |s, cx| {
            assert_eq!(s.pr_mark(TASK, cx), None);
            let mut pr = snapshot("kev", 12, "synth-user", NOW);
            s.choose_pr(TASK, &pr, LinkOrigin::Manual, cx).unwrap();
            assert_eq!(s.pr_mark(TASK, cx), Some(PrMark { number: 12, state: PrMarkState::Open }));
            // Le fichier modifié dans le dos du store ne change rien : la liste ne relit pas.
            storage.remove(&key(&s.draft_profile(), TASK)).unwrap();
            assert_eq!(s.pr_mark(TASK, cx).map(|m| m.number), Some(12));
            pr.state = "MERGED".into();
            s.choose_pr(TASK, &pr, LinkOrigin::Manual, cx).unwrap();
            assert_eq!(s.pr_mark(TASK, cx).map(|m| m.state), Some(PrMarkState::Merged));
            s.forget_pr_links(TASK, cx);
            assert_eq!(s.pr_mark(TASK, cx), None);
        });
    }

    #[test]
    fn la_pr_connue_et_son_etat() {
        use inser_core::i18n::{Language, with_language};
        let mut links = TaskPrLinks::default();
        assert_eq!(PrMark::of(&links), None);
        let (mut old, new) = (snapshot("kev", 7, "synth-user", NOW), snapshot("autre", 9, "synth-user", NOW + 1));
        old.is_draft = true;
        links.last = vec![new.clone(), old.clone()];
        assert_eq!(PrMark::of(&links), Some(PrMark { number: 9, state: PrMarkState::Open }));
        links.unlinked_at_ms = Some(NOW);
        assert_eq!(PrMark::of(&links), None, "un retrait masque ce qui n'a été que vu");
        links.choose(&old, LinkOrigin::Manual, NOW);
        let mark = PrMark::of(&links).unwrap();
        assert_eq!(mark, PrMark { number: 7, state: PrMarkState::Draft });
        with_language(Language::French, || assert_eq!(mark.spoken(), "PR #7 brouillon"));
        assert_eq!(mark.spoken(), "PR #7 draft");
        links.last.clear();
        assert_eq!(PrMark::of(&links), Some(PrMark { number: 7, state: PrMarkState::Unread }));
        let state = |state: &str| PrMark::of(&TaskPrLinks { last: vec![PrSnapshot { state: state.into(), ..new.clone() }], ..TaskPrLinks::default() }).unwrap().state;
        assert_eq!((state("CLOSED"), state("MERGED")), (PrMarkState::Closed, PrMarkState::Merged));
    }

    #[gpui_kit::test]
    fn crv_a03_une_candidate_ne_concerne_que_le_projet_de_la_confirmation(cx: &mut TestAppContext) {
        let (store, _) = fresh(cx);
        store.update(cx, |s, _| {
            s.link = crate::store::HarnessLink::Ready;
            let mut next = snapshot("kev", 12, "synth-user", NOW);
            next.head_sha = "b".repeat(40);
            let key = CorrectionKey::new(next.pr.clone(), &next.account, TASK, &s.draft_profile(), "local", &"a".repeat(40)).unwrap();
            let refusal = s.watch_pr_head(&key);
            let candidates = Lookup::Candidates(vec![next]);
            let project = std::mem::replace(&mut s.tasks.get_mut(TASK).unwrap().repo, "/autre/projet".into());
            s.pr_head_read(TASK).observe_lookup(s, &candidates);
            assert!(refusal.get().is_none());
            s.tasks.get_mut(TASK).unwrap().repo = project;
            s.pr_head_read(TASK).observe_lookup(s, &candidates);
            assert!(matches!(refusal.get(), Some(PrHeadChange::Moved)));
        });
    }

    #[gpui_kit::test]
    fn crs_a03_identite_limitee_a_la_lecture_valable(cx: &mut TestAppContext) {
        let (store, _) = fresh(cx);
        store.update(cx, |s, cx| {
            s.link = crate::store::HarnessLink::Ready;
            let a = snapshot("kev", 12, "synth-user", NOW);
            let key = CorrectionKey::new(a.pr.clone(), &a.account, TASK, &s.draft_profile(), "local", &"a".repeat(40)).unwrap();
            let old = s.pr_head_read(TASK);
            s.epoch += 1;
            let previous = s.pr_head_read(TASK);
            s.choose_pr(TASK, &a, LinkOrigin::Manual, cx).unwrap();
            let watch = s.watch_pr_head(&key);
            for scope in [old, previous, s.pr_head_read("autre")] {
                scope.observe_account(s, "autre");
            }
            let now = s.pr_head_read(TASK);
            now.observe_account(s, "Synth-User");
            now.observe(s, &a.pr, "autre", &"b".repeat(40));
            now.observe(s, &snapshot("fork", 12, &a.account, NOW).pr, &a.account, &"b".repeat(40));
            assert!(watch.get().is_none());
            now.observe_account(s, "autre");
            now.observe_account(s, &a.account);
            assert!(matches!(watch.get(), Some(PrHeadChange::Unreadable(_))));
        });
    }

    fn event(payload: serde_json::Value) -> JournalEvent {
        JournalEvent {
            seq: 4,
            ts_ms: NOW,
            task_id: TASK.into(),
            turn: None,
            kind: "task.changes_published".into(),
            payload: payload.as_object().cloned().unwrap_or_default(),
        }
    }

    #[test]
    fn le_recu_de_publication_distingue_pr_comparaison_et_echec() {
        let base = json!({"branch": "inser/task-a", "commit": "1212aaa", "remote": "origin", "files": ["a.rs"]});
        let with = |extra: serde_json::Value| {
            let mut p = base.clone();
            for (k, v) in extra.as_object().unwrap() {
                p[k] = v.clone();
            }
            AgentsStore::published_pr(Some(&event(p))).unwrap()
        };
        let draft = with(
            json!({"pullRequest": {"kind": "draft", "url": "https://github.com/acme/app/pull/12"}}),
        );
        assert_eq!(
            draft.link,
            PublishedLink::Pull(PrRef::github("acme", "app", 12).unwrap())
        );
        assert_eq!(
            (
                draft.seq,
                draft.ts_ms,
                draft.branch.as_str(),
                draft.remote.as_str()
            ),
            (4, NOW, "inser/task-a", "origin")
        );
        let compare = with(
            json!({"pullRequest": {"kind": "compare", "url": "https://github.com/acme/app/compare/main...inser/task-a"}}),
        );
        assert_eq!(compare.link, PublishedLink::Compare);
        let failed = with(json!({"pullRequest": null, "pullRequestError": "gh: HTTP 422"}));
        assert_eq!(failed.link, PublishedLink::Failed("gh: HTTP 422".into()));
        assert_eq!(with(json!({})).link, PublishedLink::Missing);
        // Un autre événement, ou une charge incomplète, n'est pas un reçu.
        let mut other = event(base.clone());
        other.kind = "task.rebased".into();
        assert_eq!(AgentsStore::published_pr(Some(&other)), None);
        assert_eq!(
            AgentsStore::published_pr(Some(&event(json!({"branch": "x"})))),
            None
        );
        assert_eq!(AgentsStore::published_pr(None), None);
    }

    #[gpui_kit::test]
    fn le_choix_explicite_survit_a_la_relance_et_le_retrait_reste_local(cx: &mut TestAppContext) {
        let (store, storage) = fresh(cx);
        let a12 = snapshot("acme", 12, "synth-user", NOW);
        let saved = store
            .update(cx, |s, cx| s.choose_pr(TASK, &a12, LinkOrigin::Manual, cx))
            .unwrap();
        assert_eq!(saved.links.len(), 1);
        // Relance : un nouveau store relit le même profil.
        let reread = cx
            .update(|cx| AgentsStore::empty().pr_links(TASK, cx))
            .unwrap();
        assert_eq!(reread, saved);
        assert!(read(&storage, "legacy", TASK).unwrap().links.is_empty());
        assert!(
            read(&storage, "kernel-other", TASK)
                .unwrap()
                .links
                .is_empty()
        );
        assert!(read(&storage, "bash", TASK).unwrap().links.is_empty());
        assert_eq!(reread.cached(&a12.pr).map(|s| s.observed_at_ms), Some(NOW));

        // Lecture coupée : rien n'est effacé ni réécrit.
        let down = LinkReport { host: None, unread: None,
            read_at_ms: NOW + 1,
            forge: ForgeState::Unavailable("offline".into()),
            remotes: vec![],
            links: vec![],
            published: None,
            suggestion: None,
        };
        let before = storage.get(&key("kernel", TASK));
        let kept = store
            .update(cx, |s, cx| s.observe_pr_report(TASK, &down, cx))
            .unwrap();
        assert_eq!(kept, saved);
        assert_eq!(storage.get(&key("kernel", TASK)), before);

        // Autre compte : la projection gardée est invalidée, le choix reste.
        let other = LinkReport { host: None, unread: None,
            forge: ForgeState::Ready("other-user".into()),
            links: vec![(a12.pr.clone(), Lookup::Unavailable("timeout".into()))],
            ..down.clone()
        };
        let switched = store
            .update(cx, |s, cx| s.observe_pr_report(TASK, &other, cx))
            .unwrap();
        assert!(switched.last.is_empty());
        assert_eq!(switched.links.len(), 1);
        let renewed = LinkReport { host: None, unread: None,
            forge: ForgeState::Ready("other-user".into()),
            links: vec![(
                a12.pr.clone(),
                Lookup::Found(snapshot("acme", 12, "other-user", NOW + 2)),
            )],
            ..down.clone()
        };
        let renewed = store
            .update(cx, |s, cx| s.observe_pr_report(TASK, &renewed, cx))
            .unwrap();
        assert_eq!(
            renewed.cached(&a12.pr).map(|s| s.account.as_str()),
            Some("other-user")
        );

        // Délier : seule la clé locale change.
        let unlinked = store
            .update(cx, |s, cx| s.unlink_pr(TASK, &a12.pr, cx))
            .unwrap();
        assert!(unlinked.links.is_empty() && unlinked.unlinked_at_ms.is_some());
        assert_eq!(
            cx.update(|cx| AgentsStore::empty().pr_links(TASK, cx))
                .unwrap(),
            unlinked
        );

        // Une tâche inconnue n'écrit rien.
        assert!(
            store
                .update(cx, |s, cx| s.choose_pr(
                    "absente",
                    &a12,
                    LinkOrigin::Manual,
                    cx
                ))
                .is_err()
        );
        assert_eq!(storage.get(&key("kernel", "absente")), None);

        cx.update(|cx| store.read(cx).forget_pr_links(TASK, cx));
        assert_eq!(storage.get(&key("kernel", TASK)), None);
    }

    #[gpui_kit::test]
    fn un_fichier_illisible_ou_plus_recent_n_est_jamais_ecrase(cx: &mut TestAppContext) {
        let (store, storage) = fresh(cx);
        let a12 = snapshot("acme", 12, "synth-user", NOW);
        storage.set(&key("kernel", TASK), "{ pas du json").unwrap();
        assert!(
            store
                .update(cx, |s, cx| s.choose_pr(TASK, &a12, LinkOrigin::Manual, cx))
                .is_err()
        );
        assert_eq!(
            storage.get(&key("kernel", TASK)).as_deref(),
            Some("{ pas du json")
        );

        let newer =
            json!({"version": LINKS_VERSION + 1, "links": [], "future": {"x": 1}}).to_string();
        storage.set(&key("kernel", TASK), &newer).unwrap();
        assert!(cx.update(|cx| store.read(cx).pr_links(TASK, cx)).is_err());
        assert!(
            store
                .update(cx, |s, cx| s.unlink_pr(TASK, &a12.pr, cx))
                .is_err()
        );
        assert_eq!(storage.get(&key("kernel", TASK)), Some(newer));

        // Stockage en écriture refusée : l'erreur remonte, rien n'est annoncé comme gardé.
        storage.remove(&key("kernel", TASK)).unwrap();
        storage.set_failing(Some("disque plein"));
        assert_eq!(
            store.update(cx, |s, cx| s.choose_pr(TASK, &a12, LinkOrigin::Manual, cx)),
            Err("disque plein".into())
        );
        storage.set_failing(None);
        assert_eq!(storage.get(&key("kernel", TASK)), None);
    }
}
