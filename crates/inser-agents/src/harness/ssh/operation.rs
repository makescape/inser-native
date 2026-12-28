use super::proof::{self, Admission, Birth, Delivery, Turn, incomplete};
use super::receipt::{Receipt, unavailable};
use super::{Action, Channel, HarnessKind, Inner, Phase, View, disconnected, unsupported_stop};
use futures::future::{Either, select};
use inser_core::{harness::ssh::{Connection, Failure, StopTurn}, i18n::tr};
use std::{sync::atomic::Ordering, time::Duration};

/// La vérification avant un clic doit retrouver le tour effectivement affiché.
/// Une autre fenêtre peut déjà avoir envoyé et terminé une suite.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Seen {
    task: String,
    key: String,
    birth: Option<Birth>,
    turn: Option<Turn>,
    pending: bool,
    revision: Option<u32>,
    phase: Phase,
    pub(super) resume_head: Option<i64>,
}

impl Seen {
    pub(super) fn new(record: &Receipt, phase: Phase, turn: Option<Turn>, revision: Option<u32>) -> Self {
        Self {
            task: record.task.clone(), key: record.key.clone(), birth: record.birth,
            turn, pending: record.pending.is_some(), revision, phase, resume_head: None,
        }
    }

    pub(super) fn may_reset(&self, current: &Receipt) -> bool {
        matches!(self.phase, Phase::Failed | Phase::Closed | Phase::Resumable) && current.pending.is_none()
            && self.task == current.task && self.key == current.key && self.birth == current.birth
    }

    pub(super) fn same_turn(&self, current: &Self) -> bool {
        self.task == current.task && self.key == current.key
            && self.birth.is_some() && self.birth == current.birth
            && self.revision == current.revision && !self.pending && !current.pending
            && self.turn.zip(current.turn).is_some_and(|(a, b)| {
                a.seq == b.seq && a.number == b.number && (a.end.is_none() || a.end == b.end)
            })
    }

    pub(super) fn needs_stop(&self, current: &Self) -> Result<bool, String> {
        if !self.same_turn(current) || !matches!(self.phase, Phase::Waiting | Phase::Running) {
            return Err(other_turn());
        }
        if current.phase == Phase::Idle {
            return Ok(false);
        }
        if self.phase != current.phase {
            return Err(other_turn());
        }
        Ok(current.turn.is_some_and(|t| t.end.is_none()))
    }

    pub(super) fn resume_guard(&self) -> Result<(StopTurn, i64), String> {
        let last = self.resume_head.ok_or_else(incomplete)?;
        let turn = self.turn.ok_or_else(incomplete)?;
        if self.phase != Phase::Resumable || self.pending || turn.end.is_none() || last <= turn.seq {
            return Err(incomplete());
        }
        Ok((self.observed()?, last))
    }

    pub(super) fn stop_guard(&self) -> Result<StopTurn, String> {
        if !self.needs_stop(self)? { return Err(incomplete()); }
        self.observed()
    }

    fn observed(&self) -> Result<StopTurn, String> {
        let birth = self.birth.ok_or_else(incomplete)?;
        let turn = self.turn.ok_or_else(incomplete)?;
        if birth.seq <= 0 || birth.ms <= 0 || turn.seq <= birth.seq || turn.number <= 0 {
            return Err(incomplete());
        }
        Ok(StopTurn {
            task_id: self.task.clone(), expected_created: birth.seq, expected_created_ms: birth.ms,
            expected_turn: turn.number.try_into().map_err(|_| incomplete())?,
            expected_started_seq: turn.seq,
        })
    }
}

fn other_turn() -> String {
    tr(
        "The remote turn changed. Refresh the session to check its status.",
        "Le tour distant a changé. Actualise le fil pour vérifier son état.",
    ).into()
}

pub(super) fn stop_status(view: &mut View, requested: Option<Result<bool, Failure>>) {
    if view.detail.is_some() { return; }
    let active = matches!(view.phase, Phase::Running | Phase::Waiting);
    view.detail = Some(match requested {
        None => tr("Turn already ended. No stop sent.", "Tour déjà terminé. Aucun arrêt envoyé."),
        Some(Ok(true)) if active => tr("Stop requested. Waiting for confirmation.", "Arrêt demandé. En attente de confirmation."),
        Some(Err(Failure::Refused)) => tr("The host refused the stop request.", "L’hôte a refusé la demande d’arrêt."),
        Some(Err(Failure::Lost)) if active => tr(
            "Stop response lost. The turn is still active. No automatic retry.",
            "Réponse à l’arrêt perdue. Tour encore actif. Aucun nouvel essai automatique.",
        ),
        Some(Ok(false)) if !active => tr("Turn ended. No stop applied.", "Tour terminé. Aucun arrêt appliqué."),
        Some(_) if !active => tr("Turn ended. Interruption not confirmed.", "Tour terminé. Interruption non confirmée."),
        Some(_) => tr("Stop not applied. Refresh the session.", "Arrêt non appliqué. Actualise le fil."),
    }.into());
}

fn uncertain() -> String {
    tr(
        "No matching receipt yet. Reconnect to check. Nothing will be resent automatically.",
        "Aucun reçu correspondant pour l’instant. Reconnecte-toi pour vérifier. Aucun renvoi automatique.",
    ).into()
}

fn changed() -> String {
    tr(
        "The session or account changed. Refresh the remote session before sending.",
        "Le fil ou le compte a changé. Actualise la session distante avant l’envoi.",
    ).into()
}

impl Channel {
    async fn refresh_connection(&mut self, inner: &Inner) -> Result<(), String> {
        if inner.closed.load(Ordering::Acquire) { return Err(disconnected()); }
        let fresh = Connection::connect(&inner.target, Some(self.connection.seal())).await?;
        if !fresh.seal().complete() || fresh.build() != inner.build || fresh.machine() != inner.machine {
            return Err(incomplete());
        }
        // Une reconnexion automatique ne peut pas changer la protection affichée au moment de la saisie.
        if fresh.host_identity_masked() != inner.host_identity_masked {
            return Err(tr(
                "The server’s identity masking setting changed. Disconnect and reconnect to review it.",
                "Le masquage des identifiants a changé sur le serveur. Déconnecte-toi puis reconnecte-toi pour le vérifier.",
            ).into());
        }
        inner.stop_turn.store(fresh.can_stop_turn(), Ordering::Release);
        self.connection = fresh;
        Ok(())
    }

    pub(super) async fn perform(&mut self, inner: &Inner, action: Action) -> Result<View, String> {
        let target = &inner.target;
        let mut saved = Receipt::load(&inner.storage, target)?;
        if saved.as_ref().is_some_and(|r| &r.seal != self.connection.seal()) {
            return Err(incomplete());
        }
        let previous = self.seen.clone();
        if previous.is_some() && saved.is_none() {
            return Err(incomplete());
        }
        if matches!(action, Action::Read) {
            return self.read(inner, saved.as_mut()).await;
        }
        if let Action::Start(text, _) | Action::Send(text, _) | Action::Resume(text, _, _) = &action
            && let Some(reason) = super::message_error(text)
        {
            return Err(reason.into());
        }
        // Relever à nouveau l'identité du répertoire au clic, même si le serveur
        // répond encore sur le canal ouvert avant un déplacement du projet.
        if let Action::Stop(clicked) = &action {
            if !self.connection.can_stop_turn() { return Err(unsupported_stop()); }
            if previous.as_ref() != Some(clicked) { return Err(other_turn()); }
        }
        let resume = if let Action::Resume(_, _, clicked) = &action {
            if previous.as_ref() != Some(clicked) { return Err(other_turn()); }
            Some(clicked.resume_guard()?)
        } else { None };
        self.refresh_connection(inner).await?;
        let mut current = self.read(inner, saved.as_mut()).await?;
        if inner.closed.load(Ordering::Acquire) {
            return Err(disconnected());
        }
        if let Action::Stop(before) = &action {
            let record = saved.as_mut().ok_or_else(incomplete)?;
            if self.connection.account() != Some(&record.account) || self.connection.account() != inner.account.as_deref() {
                return Err(changed());
            }
            let now = self.seen.as_ref().ok_or_else(incomplete)?;
            if !before.needs_stop(now)? {
                stop_status(&mut current, None);
                return Ok(current);
            }
            if !self.connection.can_stop_turn() {
                current.detail = Some(unsupported_stop());
                return Ok(current);
            }
            let requested = self.connection.stop_turn(&before.stop_guard()?).await;
            let mut observed = self.read_after_stop(inner, record, before, requested).await?;
            stop_status(&mut observed, Some(requested));
            return Ok(observed);
        }
        if previous != self.seen {
            return Err(changed());
        }
        if matches!(action, Action::Reset) {
            let record = saved.as_ref().ok_or_else(incomplete)?;
            if !previous.is_some_and(|s| s.may_reset(record)) {
                return Err(changed());
            }
            inner.storage.remove(&Receipt::name(target)).map_err(|_| unavailable())?;
            self.seen = None;
            return Ok(View::default());
        }
        let account = self.connection.account()
            .filter(|id| inner.account.as_deref() == Some(id))
            .filter(|id| saved.as_ref().is_none_or(|r| r.account == *id))
            .ok_or_else(changed)?;
        let (mut record, text, first, key, revision) = match action {
            Action::Start(text, key) if current.phase == Phase::Empty && saved.is_none() => {
                let r = Receipt::first(target, self.connection.seal(), account, &key);
                (r, text, true, key, None)
            }
            Action::Send(text, key) | Action::Resume(text, key, _)
                if current.phase == if resume.is_some() { Phase::Resumable } else { Phase::Idle } =>
            {
                let mut r = saved.ok_or_else(incomplete)?;
                let seen = self.seen.as_ref().ok_or_else(incomplete)?;
                let modes = self.connection.permissions(&r.task).await?;
                proof::auto_mode(modes, target.kind, &r.task, r.birth.ok_or_else(incomplete)?)?;
                r.follow(seen.turn.ok_or_else(incomplete)?.seq, &key);
                (r, text, false, key, seen.revision)
            }
            _ => return Err(changed()),
        };
        // Aucune demande sans reçu durable et aucun renvoi sur coupure. Le
        // profil en mémoire des exemples ne peut pas garantir cette propriété.
        if inner.storage.key_path(&Receipt::name(target)).is_none() {
            return Err(unavailable());
        }
        record.save(&inner.storage, target)?;
        if inner.closed.load(Ordering::Acquire) {
            return Err(disconnected());
        }
        let response = match resume {
            Some((turn, last)) => self.connection.resume_after_turn(&turn, last, key, text, revision).await,
            None => self.connection.submit(&record.task, &key, &text, first, revision).await,
        };
        match response {
            Err(Failure::Lost) => return Err(Failure::Lost.explain()),
            Err(Failure::Refused) if self.refused(inner, &mut record).await? => {
                return Err(Failure::Refused.explain());
            }
            Ok(reply) if first && reply["taskId"] != record.task => return Err(incomplete()),
            _ => {}
        }
        self.read(inner, Some(&mut record)).await
    }

    // Même un refus peut signifier que le tour vient de se terminer. En cas
    // de coupure, autoriser une unique relecture bornée, jamais un second ordre.
    async fn read_after_stop(
        &mut self, inner: &Inner, record: &mut Receipt, before: &Seen, answer: Result<bool, Failure>,
    ) -> Result<View, String> {
        let verify = async {
            if answer == Err(Failure::Lost) {
                self.refresh_connection(inner).await?;
            }
            if inner.closed.load(Ordering::Acquire) || &record.seal != self.connection.seal()
                || self.connection.account() != Some(&record.account)
                || self.connection.account() != inner.account.as_deref()
            {
                return Err(incomplete());
            }
            let view = self.read(inner, Some(record)).await?;
            Ok((view, self.seen.as_ref().is_some_and(|seen| before.same_turn(seen))))
        };
        let timeout = smol::Timer::after(Duration::from_secs(45));
        if let Either::Left((Ok((view, same_turn)), _)) = select(Box::pin(verify), timeout).await {
            if same_turn { return Ok(view); }
            if answer != Err(Failure::Lost) { return Err(other_turn()); }
        }
        self.reconnect = true;
        Err(tr(
            "Could not verify the stop. Reconnect to check the turn. No automatic retry.",
            "Arrêt non vérifié. Reconnecte-toi pour vérifier le tour. Aucun nouvel essai automatique.",
        ).into())
    }

    /// Une erreur RPC seule n'atteste pas du refus. Ne rendre la main qu'après
    /// relecture et uniquement si le serveur a bien répondu à cet envoi.
    async fn refused(&mut self, inner: &Inner, record: &mut Receipt) -> Result<bool, String> {
        if record.pending.is_some() {
            if matches!(self.delivery(inner, record).await?, Delivery::Queued | Delivery::Dispatched) {
                return Ok(false);
            }
            record.pending = None;
            record.save(&inner.storage, &inner.target)?;
        } else {
            let admission = self.connection.admission(&record.key).await?;
            if !matches!(proof::admission(&admission, &record.task)?, Admission::Unknown | Admission::Ended) {
                return Ok(false);
            }
            if admission["turnStarted"] == true {
                return Ok(false);
            }
            inner.storage.remove(&Receipt::name(&inner.target)).map_err(|_| unavailable())?;
        }
        Ok(true)
    }

    async fn delivery(&mut self, inner: &Inner, record: &Receipt) -> Result<Delivery, String> {
        let pending = record.pending.as_ref().ok_or_else(incomplete)?;
        let kind = inner.target.kind;
        let rows = self.connection.admissions(&record.task).await?;
        proof::acknowledged(rows, kind, &record.task, &pending.key, pending.after)
    }

    async fn read(&mut self, inner: &Inner, saved: Option<&mut Receipt>) -> Result<View, String> {
        let Some(record) = saved else {
            self.connection.subscribe().await?;
            return Ok(View::default());
        };
        let mut view = View { task_id: Some(record.task.clone()), ..Default::default() };
        if record.birth.is_none() {
            let admission = self.connection.admission(&record.key).await?;
            self.seen = None;
            match proof::admission(&admission, &record.task)? {
                Admission::Unknown => {
                    view.phase = Phase::Uncertain;
                    view.detail = Some(uncertain());
                    return Ok(view);
                }
                Admission::Preparing => {
                    view.phase = Phase::Starting;
                    return Ok(view);
                }
                Admission::Ended => {
                    view.phase = Phase::Failed;
                    view.detail = Some(tr(
                        "The remote start failed, was interrupted or was deleted on the host.",
                        "Le départ distant a échoué, a été interrompu ou a été supprimé sur l’hôte.",
                    ).into());
                    self.seen = Some(Seen::new(record, view.phase, None, None));
                    return Ok(view);
                }
                Admission::Started => {}
            }
        }
        let target = &inner.target;
        let task = &record.task;
        let rows = self.connection.journal(task, "task.created", 2).await?;
        let birth = proof::creation(rows, target, task)?;
        if record.birth.is_some_and(|old| old != birth) {
            return Err(incomplete());
        }
        let state = proof::state(&self.connection.subscribe().await?, target, task)?;
        // Le transcript peut être volumineux. Vérifier le départ du tour en
        // dernier, pour rapprocher cette vérification du clic d'arrêt.
        let transcript = self.connection.transcript(task).await?;
        view.messages = proof::messages(&transcript)?;
        let rows = self.connection.latest_turn(task).await?;
        let mut turn = proof::last_start(rows, task, birth, target.kind)?;
        if target.kind == HarnessKind::Bash {
            let notice = proof::bash_end(&transcript, turn.number)?;
            if turn.end.zip(notice).is_some_and(|(event, notice)| event != notice) {
                return Err(incomplete());
            }
            // Seule la fin du journal lie le numéro physique à la séquence de départ.
            if !state.resume_candidate || !self.connection.can_resume_after_turn() {
                turn.end = turn.end.or(notice);
            } else if turn.end.is_none() {
                view.detail = notice.and_then(proof::End::detail);
            }
        }
        view.phase = state.phase;
        let mut save = record.birth.is_none();
        record.birth = Some(birth);
        if let Some(pending) = &record.pending {
            match self.delivery(inner, record).await? {
                Delivery::Unknown => {
                    view.phase = Phase::Uncertain;
                    view.detail = Some(uncertain());
                }
                Delivery::Dispatched if turn.seq > pending.after => {
                    record.confirm_follow()?;
                    save = true;
                }
                Delivery::Refused => {
                    record.pending = None;
                    save = true;
                    view.detail = Some(Failure::Refused.explain());
                }
                _ if matches!(view.phase, Phase::Running | Phase::Waiting) => {}
                _ => view.phase = Phase::Starting,
            }
        }
        if save {
            record.save(&inner.storage, target)?;
        }
        if view.detail.is_none() && record.pending.is_none() {
            view.detail = turn.end.and_then(proof::End::detail);
        }
        let mut resume_head = None;
        if state.resume_candidate && view.phase == Phase::Closed && turn.end.is_some()
            && record.pending.is_none() && self.connection.can_resume_after_turn()
            && self.connection.account() == Some(&record.account)
            && self.connection.account() == inner.account.as_deref()
            && (target.kind == HarnessKind::Bash || (proof::kernel_listing(
                &self.connection.session_list().await?, target, &record.task, birth,
            )? && match turn.end {
                Some(proof::End::Finished) => true,
                Some(proof::End::Interrupted) => proof::kernel_interruption(
                    self.connection.kernel_interruption(&record.task).await?, &record.task, birth, turn,
                ),
                _ => false,
            }))
        {
            let modes = self.connection.permissions(&record.task).await?;
            match proof::auto_mode(modes, target.kind, &record.task, birth) {
                Ok(()) => {
                    let rows = self.connection.journal_head(&record.task).await?;
                    resume_head = Some(proof::head(rows, &record.task, turn)?);
                    view.phase = Phase::Resumable;
                }
                Err(reason) => view.detail = Some(reason),
            }
        }
        view.accepted = record.accepted();
        let mut seen = Seen::new(record, view.phase, Some(turn), state.revision);
        seen.resume_head = resume_head;
        self.seen = Some(seen);
        Ok(view)
    }
}
