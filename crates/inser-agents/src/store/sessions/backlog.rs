//! US35 · Raccords du backlog au store (T178) : identité de tâche séparée de la session,
//! relecture de la source juste avant le départ, intention de délégation écrite avant
//! l'appel au flux existant de création de session ([`AgentsStore::begin_task`]), puis
//! rapprochement de l'admission avec les sessions et le journal.
//!
//! Aucune relance n'est automatique : une délégation sans retour d'admission reste « à
//! vérifier » jusqu'à ce qu'une session corresponde, ou jusqu'à une relance explicite après
//! consultation des sessions et du journal. Rien n'est écrit chez le fournisseur du ticket.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{App, Context, Entity, Task};
use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::backlog::{
    AddOutcome, BacklogFile, BacklogState, BacklogStore, BacklogTask, DelegateOutcome, Delegation, DelegationChoice,
    DelegationPreview, Due, Origin, Phase, Status, TicketFailure, TicketHost, TicketOrigin, TicketRead, TicketSnapshot, VersionChoice,
    compose_consigne, external_block, proposed_text, read_backlog, read_ticket, state_of, write_backlog,
};
use crate::harness::{JournalCall, fresh_task_id};
use crate::persist::storage;
use crate::store::{AgentsStore, HarnessLink, NewTask};
use crate::toasts::Tone;

fn link_changed() -> String {
    tr(
        "The connection changed since the preview. Prepare the delegation again.",
        "La connexion a changé depuis l’aperçu. Prépare de nouveau la délégation.",
    )
    .into()
}

fn not_connected() -> String {
    tr(
        "Connect to the harness first: tasks are kept per harness profile.",
        "Connecte d’abord le harness : les tâches sont gardées par profil.",
    )
    .into()
}

fn in_progress() -> String {
    tr("A delegation of this task is already in progress.", "Une délégation de cette tâche est déjà en cours.").into()
}

fn to_verify() -> String {
    tr(
        "The previous delegation has no admission yet. Check the sessions and the log before trying again.",
        "La délégation précédente n’a pas encore de retour d’admission. Vérifie les sessions et le journal avant de réessayer.",
    )
    .into()
}

impl AgentsStore {
    /// Le profil des écritures : seul un lien prêt, dont le profil vient d'être lu, l'autorise.
    fn backlog_profile(&self) -> Result<String, String> {
        if self.connected && matches!(self.link, HarnessLink::Ready) { Ok(self.draft_profile()) } else { Err(not_connected()) }
    }

    /// Le backlog partagé, relu si le profil connecté a changé. Sans lien prêt, le dernier
    /// profil chargé reste affiché.
    pub fn backlog(&self, cx: &mut App) -> Entity<BacklogStore> {
        let entity = BacklogStore::global(cx);
        if let Ok(profile) = self.backlog_profile()
            && entity.read(cx).profile() != Some(profile.as_str())
        {
            let storage = storage(cx);
            entity.update(cx, |b, cx| {
                b.load(&storage, &profile);
                cx.notify();
            });
        }
        entity
    }

    /// Relit le fichier du profil, applique `change` et réécrit seulement s'il a changé. Une
    /// lecture en échec ou une version inconnue n'est jamais écrasée.
    fn edit_backlog<R>(&self, cx: &mut App, change: impl FnOnce(&mut BacklogFile, i64) -> Result<R, String>) -> Result<R, String> {
        let profile = self.backlog_profile()?;
        let entity = self.backlog(cx);
        let storage = storage(cx);
        let _guard = storage.guard(&crate::backlog::backlog_key(&profile)).map_err(|e| tr_format!(
            "Unable to lock the task list for editing: {e}", "Impossible de verrouiller la liste des tâches pour modification : {e}"
        ))?;
        let mut file = match read_backlog(&storage, &profile) {
            Ok(file) => file,
            Err(e) => {
                entity.update(cx, |b, cx| {
                    b.failed(&profile, e.clone());
                    cx.notify();
                });
                return Err(e);
            }
        };
        let before = file.clone();
        let out = change(&mut file, crate::now_ms())?;
        if file != before {
            write_backlog(&storage, &profile, &file)?;
        }
        entity.update(cx, |b, cx| {
            b.loaded(&profile, file);
            cx.notify();
        });
        Ok(out)
    }

    /// Une tâche locale : aucune session, aucun worktree, aucun quota.
    pub fn add_backlog_task(&mut self, project: &str, title: &str, description: &str, cx: &mut Context<Self>) -> Result<String, String> {
        if title.trim().is_empty() {
            return Err(tr("A task needs a title", "Une tâche demande un titre").into());
        }
        self.edit_backlog(cx, |file, now| Ok(file.add(BacklogTask::local(project, title, description, now))))
    }

    /// Un ticket lu devient une tâche du projet. Une seule tâche active par origine qualifiée et
    /// projet, sauf duplication voulue (`duplicate`).
    pub fn add_ticket_task(&mut self, project: &str, snapshot: &TicketSnapshot, duplicate: bool, cx: &mut Context<Self>) -> Result<AddOutcome, String> {
        self.edit_backlog(cx, |file, now| Ok(file.add_ticket(project, snapshot, duplicate, now)))
    }

    /// La ligne d'import conserve le projet de la lecture même si le sélecteur a changé.
    pub fn add_read_ticket(&mut self, read: &TicketRead, snapshot: &TicketSnapshot, duplicate: bool, cx: &mut Context<Self>) -> Result<AddOutcome, String> {
        let changed = || tr("Reload the tickets before adding.", "Recharge les tickets avant l’ajout.").to_string();
        let backlog = BacklogStore::global(cx);
        let b = backlog.read(cx);
        if !read.current(self, b) || b.cache.get(&snapshot.account, &snapshot.reference) != Some(snapshot) {
            return Err(changed());
        }
        let local = TicketHost::current(self, cx).is_some();
        self.edit_backlog(cx, |file, now| {
            // Sous le verrou du profil, après relecture du fichier et avant toute modification.
            if !read.same_folder() {
                return Err(changed());
            }
            let added = file.add_ticket(read.project(), snapshot, duplicate, now);
            if local && let AddOutcome::Added(id) = &added {
                read.bind_task(file.task_mut(id)?, snapshot, now);
            }
            Ok(added)
        })
    }

    fn edit_task(&self, id: &str, cx: &mut App, change: impl FnOnce(&mut BacklogTask) -> Result<(), String>) -> Result<(), String> {
        let profile = self.backlog_profile()?;
        if BacklogStore::global(cx).read(cx).is_in_flight(&profile, id) {
            return Err(in_progress());
        }
        self.edit_backlog(cx, |file, now| {
            let task = file.task_mut(id)?;
            change(task)?;
            task.updated_ms = now;
            Ok(())
        })
    }

    /// Date ou retire l'échéance (instant UTC et zone). Rien ne part.
    pub fn set_backlog_due(&mut self, id: &str, due: Option<Due>, cx: &mut Context<Self>) -> Result<(), String> {
        self.edit_task(id, cx, |task| {
            task.due = due;
            Ok(())
        })
    }

    /// « Terminée » : distincte de « Déléguée ». Le ticket externe n'est pas touché.
    pub fn complete_backlog_task(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        self.edit_task(id, cx, |task| {
            task.status = Status::Done;
            Ok(())
        })
    }

    /// Fermer localement ne ferme jamais un ticket externe.
    pub fn close_backlog_task(&mut self, id: &str, cx: &mut Context<Self>) -> Result<(), String> {
        self.edit_task(id, cx, |task| {
            task.status = Status::Closed;
            Ok(())
        })
    }

    /// Rattache un fil existant : aucun tour n'est déclenché. Une délégation à vérifier est
    /// alors écartée par ce choix explicite.
    pub fn attach_backlog_session(&mut self, id: &str, session: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let selected = self.tasks.get(session).filter(|v| v.task_id == session && !self.rt.starting.contains(session));
        if selected.is_none() {
            return Err(tr("This session is not available", "Cette session n’est pas disponible").into());
        }
        self.edit_task(id, cx, |task| {
            if !task.active() {
                return Err(tr("This task is closed", "Cette tâche est fermée").into());
            }
            if !selected.is_some_and(|v| crate::derive::same_project(&v.repo, &task.project)) {
                return Err(tr("The session is in another project.", "La session appartient à un autre projet.").into());
            }
            if let Some(d) = task.delegation.as_mut().filter(|d| d.pending()) {
                d.phase = Phase::Dismissed;
            }
            task.session = Some(session.to_string());
            task.status = Status::Delegated;
            Ok(())
        })
    }

    /// Le moteur, le compte et le mode effectifs proposés pour une délégation.
    fn delegation_target(&self, engine: Option<String>, cx: &mut App) -> Result<(String, Option<String>, crate::harness::PermissionMode, crate::harness::Placement), String> {
        let defaults = crate::defaults::TaskDefaultsStore::global(cx).read(cx).defaults.clone();
        let known = |e: &str| self.engines.iter().any(|d| d.id == e);
        let engine = engine
            .filter(|e| known(e))
            .or_else(|| defaults.engine.clone().filter(|e| known(e)))
            .or_else(|| self.engines.first().map(|e| e.id.clone()))
            .ok_or_else(|| tr("No engine is available", "Aucun moteur n’est disponible").to_string())?;
        let accounts = self.session_accounts(&engine);
        let account = crate::defaults::account_for(None, defaults.accounts.get(&engine), &accounts);
        let placement = self.start_placement(&engine, Some(defaults.mode), defaults.workers);
        Ok((engine, account, defaults.mode, placement))
    }

    /// L'aperçu d'une délégation : la source est relue, la consigne externe reste à part, le
    /// texte est modifiable. Rien ne part.
    pub fn prepare_delegation(&mut self, id: &str, engine: Option<String>, cx: &mut Context<Self>) -> Task<Result<DelegationPreview, String>> {
        let profile = match self.backlog_profile() {
            Ok(p) => p,
            Err(e) => return Task::ready(Err(e)),
        };
        let entity = self.backlog(cx);
        if let Some(e) = entity.read(cx).error() {
            return Task::ready(Err(e.to_string()));
        }
        let Some(task) = entity.read(cx).task(id).cloned() else {
            return Task::ready(Err(tr("This task no longer exists", "Cette tâche n’existe plus").into()));
        };
        if !task.active() {
            return Task::ready(Err(tr("This task is closed", "Cette tâche est fermée").into()));
        }
        let (engine, account, mode, placement) = match self.delegation_target(engine, cx) {
            Ok(t) => t,
            Err(e) => return Task::ready(Err(e)),
        };
        let state = state_of(&task, entity.read(cx).in_flight(id));
        let mut preview = DelegationPreview {
            original: Box::new(task.clone()),
            placement,
            task_id: task.id.clone(),
            profile,
            epoch: self.epoch,
            project: task.project.clone(),
            title: task.title.clone(),
            text: proposed_text(&task),
            external: None,
            engine,
            account,
            mode,
            stored_revision: task.ticket().map(|t| t.revision.clone()),
            remote: None,
            divergence: false,
            unreadable: None,
            linked: task.session.clone(),
            pending: matches!(state, BacklogState::ToVerify | BacklogState::Delegating).then_some(state),
        };
        let Some(origin) = task.ticket().cloned() else {
            return Task::ready(Ok(preview));
        };
        let read = read_ticket(&origin.reference, cx);
        cx.spawn(async move |_, _| {
            match read.await {
                Ok(remote) => {
                    preview.divergence = remote.revision != origin.revision || remote.account != origin.account;
                    preview.external = Some(external_block(&TicketOrigin::of(&remote), &remote.title, &remote.body));
                    preview.remote = Some(remote);
                }
                Err(e) => {
                    preview.unreadable = Some(e.to_string());
                    preview.external = Some(external_block(&origin, &task.title, &task.description));
                }
            }
            Ok(preview)
        })
    }

    /// Valide une délégation : relit la source juste avant le départ, écrit l'intention, puis
    /// utilise le flux existant de création de session. Deux validations identiques produisent
    /// au plus une session.
    pub fn confirm_delegation(&mut self, preview: DelegationPreview, choice: DelegationChoice, cx: &mut Context<Self>) -> Task<DelegateOutcome> {
        if let Err(outcome) = self.delegation_gate(&preview, &choice, cx) {
            return Task::ready(outcome);
        }
        let entity = self.backlog(cx);
        let profile = preview.profile.clone();
        entity.update(cx, |b, cx| {
            b.set_in_flight(&profile, &preview.task_id, true);
            cx.notify();
        });
        let origin = entity.read(cx).task(&preview.task_id).and_then(|t| t.ticket().cloned());
        let reread = origin.as_ref().map(|o| read_ticket(&o.reference, cx));
        cx.spawn(async move |this, cx| {
            let remote = match reread {
                Some(read) => Some(read.await),
                None => None,
            };
            let outcome = this.update(cx, |s, cx| {
                let decided = s.decide_version(&preview, &choice, origin.as_ref(), remote);
                match decided {
                    Ok(version) => s.dispatch_delegation(preview.clone(), choice.clone(), version, cx),
                    Err(outcome) => {
                        BacklogStore::global(cx).update(cx, |b, cx| {
                            b.set_in_flight(&preview.profile, &preview.task_id, false);
                            cx.notify();
                        });
                        Task::ready(outcome)
                    }
                }
            });
            match outcome {
                Ok(task) => task.await,
                Err(_) => DelegateOutcome::Refused(link_changed()),
            }
        })
    }

    /// Les contrôles immédiats : lien et profil de l'aperçu, tâche, état, choix explicites.
    fn delegation_gate(&self, preview: &DelegationPreview, choice: &DelegationChoice, cx: &mut App) -> Result<(), DelegateOutcome> {
        let profile = self.backlog_profile().map_err(DelegateOutcome::Refused)?;
        if preview.profile != profile || preview.epoch != self.epoch || self.rt.generation != self.epoch {
            return Err(DelegateOutcome::Refused(link_changed()));
        }
        let entity = self.backlog(cx);
        let b = entity.read(cx);
        if let Some(e) = b.error() {
            return Err(DelegateOutcome::Refused(e.to_string()));
        }
        let Some(task) = b.task(&preview.task_id) else {
            return Err(DelegateOutcome::Refused(tr("This task no longer exists", "Cette tâche n’existe plus").into()));
        };
        if b.in_flight(&task.id) {
            return Err(DelegateOutcome::Refused(in_progress()));
        }
        match state_of(task, false) {
            BacklogState::Done | BacklogState::Closed => {
                return Err(DelegateOutcome::Refused(tr("This task is closed", "Cette tâche est fermée").into()));
            }
            BacklogState::ToVerify if !choice.relaunch => return Err(DelegateOutcome::Refused(to_verify())),
            BacklogState::ToVerify => {
                if !b.checked.as_ref().is_some_and(|(d, epoch)| *epoch == self.epoch && task.delegation.as_ref() == Some(d)) {
                    return Err(DelegateOutcome::NeedsChoice(to_verify()));
                }
            }
            BacklogState::Delegated if !choice.second_thread => {
                return Err(DelegateOutcome::NeedsChoice(tr_format!(
                    "This task is already linked to {}. Choose explicitly to open a second thread.",
                    "Cette tâche est déjà liée à {}. Choisis explicitement d’ouvrir un deuxième fil.",
                    self.title_of(task.session.as_deref().unwrap_or_default())
                )));
            }
            _ => {}
        }
        if (preview.divergence || preview.unreadable.is_some()) && choice.version.is_none() {
            return Err(DelegateOutcome::NeedsChoice(diverged()));
        }
        Ok(())
    }

    /// La version à reprendre, d'après la relecture faite juste avant le départ.
    fn decide_version(
        &self,
        preview: &DelegationPreview,
        choice: &DelegationChoice,
        origin: Option<&TicketOrigin>,
        remote: Option<Result<TicketSnapshot, TicketFailure>>,
    ) -> Result<Option<TicketSnapshot>, DelegateOutcome> {
        let (Some(origin), Some(remote)) = (origin, remote) else { return Ok(None) };
        match remote {
            Ok(snap) => {
                // Changé depuis l'aperçu (ou redevenu lisible) : l'aperçu ne décrit plus ce qui partirait.
                let still_current = preview.remote.as_ref().is_some_and(|shown| {
                    let mut normalized = shown.clone();
                    normalized.observed_at_ms = snap.observed_at_ms;
                    normalized == snap
                });
                if !still_current || snap.reference != origin.reference {
                    return Err(DelegateOutcome::NeedsChoice(tr(
                        "The ticket changed again since the preview. Review it before delegating.",
                        "Le ticket a encore changé depuis l’aperçu. Relis-le avant de déléguer.",
                    ).into()));
                }
                let diverges = snap.revision != origin.revision || snap.account != origin.account;
                match choice.version {
                    None if diverges => Err(DelegateOutcome::NeedsChoice(diverged())),
                    Some(VersionChoice::Remote) => Ok(Some(snap)),
                    _ => Ok(None),
                }
            }
            Err(e) if choice.version == Some(VersionChoice::Stored) => {
                let _ = e;
                Ok(None)
            }
            Err(e) => Err(DelegateOutcome::NeedsChoice(tr_format!(
                "The ticket can’t be read ({e}). Choose to delegate the saved version or wait.",
                "Le ticket est illisible ({e}). Choisis de déléguer la version gardée ou attends."
            ))),
        }
    }

    /// Écrit l'intention avant le départ puis démarre par le flux existant.
    fn dispatch_delegation(
        &mut self,
        preview: DelegationPreview,
        choice: DelegationChoice,
        remote: Option<TicketSnapshot>,
        cx: &mut Context<Self>,
    ) -> Task<DelegateOutcome> {
        let id = preview.task_id.clone();
        let release = {
            let (profile, id) = (preview.profile.clone(), id.clone());
            move |cx: &mut App| {
                BacklogStore::global(cx).update(cx, |b, cx| {
                    b.set_in_flight(&profile, &id, false);
                    cx.notify();
                })
            }
        };
        // Relu juste avant le départ : lien, profil, moteur et capacité de démarrage.
        let current = self.backlog_profile().ok();
        if current.as_deref() != Some(preview.profile.as_str()) || preview.epoch != self.epoch || self.rt.generation != self.epoch {
            release(cx);
            return Task::ready(DelegateOutcome::Refused(link_changed()));
        }
        if !self.engines.iter().any(|e| e.id == preview.engine) || !self.harness_offers("harness_start") {
            release(cx);
            return Task::ready(DelegateOutcome::Refused(tr(
                "This engine can’t start a session on the current harness.",
                "Ce moteur ne peut pas démarrer de session sur le harness actuel.",
            ).into()));
        }
        let (engine, account, mode, placement) = match self.delegation_target(Some(preview.engine.clone()), cx) {
            Ok(t) => t,
            Err(e) => {
                release(cx);
                return Task::ready(DelegateOutcome::Refused(e));
            }
        };
        if engine != preview.engine || account != preview.account || mode != preview.mode || placement != preview.placement {
            release(cx);
            return Task::ready(DelegateOutcome::Refused(link_changed()));
        }
        let entity = self.backlog(cx);
        let checked = entity.read(cx).checked.clone();
        let lease = match storage(cx).guard(&lease_key(&preview.profile, &id)) {
            Ok(lease) => lease,
            Err(e) => {
                release(cx);
                return Task::ready(DelegateOutcome::Refused(tr_format!(
                    "Cannot reserve this task: {e}", "Impossible de réserver cette tâche : {e}"
                )));
            }
        };
        // Une relance explicite après absence constatée garde l'identité de la même demande.
        // Si un premier envoi est encore en transit, il ne peut pas créer un deuxième fil.
        let pending = preview.original.delegation.as_ref().filter(|d| d.pending());
        let reserved = pending.map(|d| d.session.clone().unwrap_or_else(|| d.reserved.clone())).unwrap_or_else(fresh_task_id);
        if self.tasks.contains_key(&reserved) || self.logs.contains_key(&reserved) || self.rt.starting.contains(&reserved) {
            release(cx);
            return Task::ready(DelegateOutcome::Refused(to_verify()));
        }
        let epoch = self.epoch;
        let mut consigne = String::new();
        // L'intention est écrite avant tout départ ; le fichier relu ne doit montrer aucune
        // autre délégation en cours (autre fenêtre, autre processus).
        let written = self.edit_backlog(cx, |file, now| {
            let task = file.task_mut(&id)?;
            if *task != *preview.original || task.project != preview.project || task.session != preview.linked {
                return Err(tr("The task changed. Review it again.", "La tâche a changé. Vérifie-la à nouveau.").into());
            }
            match state_of(task, false) {
                BacklogState::Open => {}
                BacklogState::Delegated if choice.second_thread => {}
                BacklogState::ToVerify if choice.relaunch
                    && checked.as_ref().is_some_and(|(d, at)| *at == epoch && task.delegation.as_ref() == Some(d)) => {}
                _ => return Err(in_progress()),
            }
            if let Some(snap) = &remote {
                task.take_remote(snap);
            }
            let external = match (&task.origin, choice.omit_external) {
                (Origin::Ticket(o), false) => Some(external_block(o, &task.title, &task.description)),
                _ => None,
            };
            consigne = compose_consigne(&preview.text, external.as_deref());
            if consigne.trim().is_empty() {
                return Err(tr("The request is empty", "La demande est vide").into());
            }
            let mut previous = Vec::new();
            if let Some(old) = &task.delegation {
                previous.clone_from(&old.previous);
                for prior in old.candidates() {
                    if prior != reserved && !previous.contains(&prior) {
                        previous.push(prior);
                    }
                }
            }
            task.delegation = Some(Delegation {
                request: crate::compose::excerpts::digest(&format!("{id}\u{0}{}\u{0}{consigne}", preview.engine)),
                reserved: reserved.clone(),
                session: None,
                engine: preview.engine.clone(),
                account: preview.account.clone(),
                mode: preview.mode,
                revision: task.ticket().map(|t| t.revision.clone()),
                profile: preview.profile.clone(),
                epoch,
                at_ms: now,
                phase: Phase::Dispatched,
                error: None,
                previous,
            });
            task.updated_ms = now;
            Ok(task.delegation.clone())
        });
        let receipt = match written {
            Ok(receipt) => receipt,
            Err(e) => {
                release(cx);
                return Task::ready(DelegateOutcome::Refused(e));
            }
        };
        entity.update(cx, |b, _| b.checked = None);
        let refusal: Rc<RefCell<Option<String>>> = Rc::default();
        let caught = refusal.clone();
        let new_task = NewTask {
            repo: Some(preview.project.clone()),
            engine: preview.engine.clone(),
            placement: Some(placement),
            mode: Some(preview.mode),
            consigne,
            account: preview.account.clone(),
            on_error: Some(Rc::new(move |e, _| *caught.borrow_mut() = Some(e))),
            ..Default::default()
        };
        let (session, started) = self.begin_task_identified(new_task, None, reserved, cx);
        cx.spawn(async move |this, cx| {
            let _lease = lease;
            let admitted = started.await;
            let error = refusal.borrow_mut().take();
            this.update(cx, |s, cx| {
                release(cx);
                if s.epoch != epoch || s.rt.generation != epoch || s.backlog_profile().as_ref() != Ok(&preview.profile) {
                    return DelegateOutcome::Uncertain(session.clone());
                }
                let admitted = admitted.filter(|key| s.matching_admission(&preview.original.project, &preview.engine, key));
                let (phase, outcome) = match (admitted, error) {
                    (Some(started), _) => (Phase::Admitted, DelegateOutcome::Started(started)),
                    (None, Some(e)) if !crate::thread::mission::lost_answer(&e) => (Phase::Refused, DelegateOutcome::Refused(e)),
                    (None, _) => (Phase::Uncertain, DelegateOutcome::Uncertain(session.clone())),
                };
                let saved = s.edit_backlog(cx, |file, now| {
                    let task = file.task_mut(&id)?;
                    if task.delegation != receipt || task.session != preview.linked || state_of(task, false) != BacklogState::ToVerify {
                        return Err(link_changed());
                    }
                    if let Some(d) = task.delegation.as_mut() {
                        d.phase = phase;
                        d.session = Some(session.clone());
                        d.error = match &outcome {
                            DelegateOutcome::Refused(e) => Some(e.clone()),
                            _ => None,
                        };
                    }
                    if phase == Phase::Admitted {
                        task.session = Some(session.clone());
                        task.status = Status::Delegated;
                    }
                    task.updated_ms = now;
                    Ok(())
                });
                match (&outcome, saved) {
                    (_, Err(e)) => {
                        Self::toast(cx, tr_format!("Delegation state not saved: {e}", "État de la délégation non enregistré : {e}"), Tone::Warning);
                        return DelegateOutcome::Uncertain(session.clone());
                    }
                    (DelegateOutcome::Uncertain(_), _) => Self::toast(cx, to_verify(), Tone::Warning),
                    (DelegateOutcome::Refused(e), _) => Self::fail(cx, e.clone()),
                    _ => {}
                }
                outcome
            })
            .unwrap_or(DelegateOutcome::Uncertain(session))
        })
    }

    fn matching_admission(&self, project: &str, engine: &str, id: &str) -> bool {
        !self.rt.starting.contains(id) && self.tasks.get(id).is_some_and(|view| {
            view.task_id == id && view.engine == engine && view.repo == project
        })
    }

    /// Rapproche les délégations à vérifier des sessions connues : la session existe, la tâche
    /// est déléguée. Rien n'est jamais relancé. Rend le nombre de tâches rapprochées.
    pub fn reconcile_backlog(&mut self, cx: &mut Context<Self>) -> usize {
        if self.backlog_profile().is_err() {
            return 0;
        }
        let entity = self.backlog(cx);
        let found: Vec<_> = entity
            .read(cx)
            .tasks()
            .iter()
            .filter(|t| state_of(t, entity.read(cx).in_flight(&t.id)) == BacklogState::ToVerify)
            .filter_map(|t| {
                let d = t.delegation.as_ref()?;
                let hit = d.candidates().into_iter().find(|c| self.matching_admission(&t.project, &d.engine, c))?;
                Some((t.clone(), hit))
            })
            .collect();
        if found.is_empty() {
            return 0;
        }
        let done = self.edit_backlog(cx, |file, now| {
            let mut count = 0;
            for (expected, session) in &found {
                let task = file.task_mut(&expected.id)?;
                if task == expected {
                    admit(task, session, now);
                    count += 1;
                }
            }
            Ok(count)
        });
        done.unwrap_or_else(|e| {
            Self::toast(cx, tr_format!("Unable to match the task: {e}", "Rapprochement de la tâche impossible : {e}"), Tone::Warning);
            0
        })
    }

    /// Consulte les sessions puis le journal pour une délégation à vérifier. `Ok(true)` : la
    /// session existe (la tâche est rapprochée) ; `Ok(false)` : aucune trace sur ce lien, une
    /// relance explicite devient possible.
    pub fn verify_delegation(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Result<bool, String>> {
        if let Err(e) = self.backlog_profile() {
            return Task::ready(Err(e));
        }
        let entity = self.backlog(cx);
        let Some(task) = entity.read(cx).task(id).cloned() else {
            return Task::ready(Err(tr("This task no longer exists", "Cette tâche n’existe plus").into()));
        };
        let Some(delegation) = task.delegation.clone().filter(|_| state_of(&task, entity.read(cx).in_flight(id)) == BacklogState::ToVerify) else {
            return Task::ready(Err(tr("Nothing to verify for this task", "Rien à vérifier pour cette tâche").into()));
        };
        if self.reconcile_backlog(cx) > 0 && self.backlog(cx).read(cx).state_of(id) == Some(BacklogState::Delegated) {
            return Task::ready(Ok(true));
        }
        let lease = match storage(cx).guard(&lease_key(&delegation.profile, id)) {
            Ok(lease) => lease,
            Err(e) => return Task::ready(Err(tr_format!("Unable to check this task: {e}", "Vérification de la tâche impossible : {e}"))),
        };
        entity.update(cx, |b, _| b.checked = None);
        if !self.harness_offers("harness_journal") {
            return Task::ready(Err(tr(
                "The log can’t be read on this harness: the delegation stays to verify.",
                "Le journal est illisible sur ce harness : la délégation reste à vérifier.",
            ).into()));
        }
        let client = Self::client(cx);
        let sessions = client.sessions();
        let candidates = delegation.candidates();
        let key = self.preview.task_key();
        let reads: Vec<_> = candidates
            .iter()
            .map(|c| client.journal(JournalCall { kind: Some("task.created".into()), limit: 1, task_id: Some(c.clone()), ..Default::default() }))
            .collect();
        let epoch = self.epoch;
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let _lease = lease;
            let reads = reads.into_iter().map(|read| {
                let key = key.clone();
                let store = this.clone();
                cx.spawn(async move |cx| {
                    let result = read.await;
                    if let Ok(events) = &result
                        && let Ok(write) = store.update(cx, |s, cx| s.preview.remember_page(key, events, cx))
                    {
                        write.await;
                    }
                    result
                })
            });
            let (durable, results) = futures::join!(sessions, futures::future::join_all(reads));
            let durable = durable?;
            let mut hit = None;
            for (candidate, result) in candidates.iter().zip(results) {
                let events = result?;
                let listed = durable.iter().find(|entry| &entry.task_id == candidate);
                if listed.is_some_and(|entry| entry.repo.as_ref() != Some(&task.project)) {
                    return Err(to_verify());
                }
                let created = match events.as_slice() {
                    [] => false,
                    [event] if &event.task_id == candidate && event.kind == "task.created"
                        && event.payload.get("repo").and_then(|v| v.as_str()) == Some(task.project.as_str())
                        && match event.payload.get("engine") {
                            Some(value) => value.as_str() == Some(delegation.engine.as_str()),
                            // Kernel 0.6.1 peut ne nommer que l'instance dans task.created.
                            None => event.payload.get("instance").and_then(|v| v.as_str()) == Some(delegation.engine.as_str())
                                || listed.is_some_and(|entry| entry.engine.as_ref() == Some(&delegation.engine)),
                        } => true,
                    _ => return Err(to_verify()),
                };
                if created || listed.is_some_and(|entry| entry.engine.as_ref() == Some(&delegation.engine)) {
                    if hit.replace(candidate.clone()).is_some() {
                        return Err(to_verify());
                    }
                } else if listed.is_some() {
                    return Err(to_verify());
                }
            }
            this.update(cx, |s, cx| {
                if s.epoch != epoch || s.rt.generation != epoch || s.backlog_profile()? != delegation.profile {
                    return Err(link_changed());
                }
                if hit.is_none() && candidates.iter().any(|c| s.tasks.contains_key(c) || s.rt.starting.contains(c)) {
                    return Err(to_verify());
                }
                s.edit_backlog(cx, |file, now| {
                    let current = file.task_mut(&id)?;
                    if *current != task || state_of(current, false) != BacklogState::ToVerify {
                        return Err(link_changed());
                    }
                    if let Some(session) = &hit {
                        admit(current, session, now);
                    }
                    Ok(())
                })?;
                if hit.is_none() {
                    entity.update(cx, |b, _| b.checked = Some((delegation, epoch)));
                }
                Ok(hit.is_some())
            })
            .map_err(|e| e.to_string())?
        })
    }
}

fn lease_key(profile: &str, id: &str) -> String {
    format!("{}.{}", crate::backlog::backlog_key(profile), crate::compose::excerpts::digest(id))
}

fn diverged() -> String {
    tr(
        "The ticket differs from the saved version or can’t be read. Choose which version to delegate.",
        "Le ticket diffère de la version gardée ou est illisible. Choisis la version à déléguer.",
    )
    .into()
}

/// La session de l'intention est connue : la tâche est déléguée.
fn admit(task: &mut BacklogTask, session: &str, now: i64) {
    if let Some(d) = task.delegation.as_mut() {
        d.phase = Phase::Admitted;
        d.session = Some(session.to_string());
        d.error = None;
    }
    task.session = Some(session.to_string());
    task.status = Status::Delegated;
    task.updated_ms = now;
}
