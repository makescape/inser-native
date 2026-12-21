//! Projection du service. Le curseur reçu peut devancer le store, la preuve
//! ne peut suivre que les événements effectivement appliqués à cette vue.
use super::*;
use inser_core::harness::service::{Reading, ResumeProof};

struct Saved {
    source: std::sync::Weak<dyn HarnessTransport>,
    proof: ResumeProof,
    snapshot: Snapshot,
    logs: HashMap<String, TaskLog>,
}

#[derive(Default)]
pub(in crate::store) struct Projection {
    saved: Option<Saved>,
    cursor: u64,
    proof: Option<ResumeProof>,
    wake: Option<futures::channel::oneshot::Sender<()>>,
}

impl Projection {
    pub(super) fn take_saved(&mut self) -> Self {
        Self { saved: self.saved.take(), ..Self::default() }
    }

    pub(super) fn reset(&mut self) {
        *self = self.take_saved();
    }
}

fn incomplete() -> String {
    tr("Incomplete service data. Reconnect.", "Données du service incomplètes. Reconnecte-toi.").into()
}

impl AgentsStore {
    pub(super) fn save_projection(&mut self) {
        let Some(proof) = self.rt.projection.proof.take() else { return };
        let Some(client) = &self.rt.connected_to else { return };
        // Le curseur peut déjà inclure une annulation dont les anciennes
        // entrées attendent encore leur remplacement par la transcription.
        if proof.cursor() != self.rt.projection.cursor || self.link != HarnessLink::Ready || !self.rt.transcript_resets.is_empty() {
            return;
        }
        // Avant que lose ne marque localement les tours interrompus et ne
        // retire les demandes. La preuve reste liée au profil par le propriétaire.
        self.rt.projection.saved = Some(Saved {
            source: Arc::downgrade(client.transport()),
            proof,
            snapshot: Snapshot {
                tasks: self.tasks.values().cloned().collect(),
                cards: self.cards.values().cloned().collect(),
                questions: self.questions.values().cloned().collect(),
            },
            logs: self.logs.clone(),
        });
    }

    pub(super) fn resume_proof(&self, client: &HarnessClient) -> Option<ResumeProof> {
        self.rt.projection.saved.as_ref()
            .filter(|saved| saved.source.ptr_eq(&Arc::downgrade(client.transport())))
            .map(|saved| saved.proof.clone())
    }

    pub(super) fn begin_projection(&mut self, sub: &mut Subscription) -> Result<(), String> {
        let saved = self.rt.projection.saved.take();
        if let Some(reading) = &sub.reading {
            let mut link = reading.connection()?;
            link.cursor = sub.replay_after.unwrap_or_else(|| reading.cursor());
            self.rt.projection.cursor = link.cursor;
            // Le disque a pu changer depuis le départ de cette fenêtre.
            // Une entrée en vol y sera vérifiée avant tout autre envoi.
            self.queues.clear();
            self.rt.queue_loaded = false;
            self.adopt_service_link(Some(link));
            if let Some(after) = sub.replay_after {
                let saved = saved.filter(|p| p.proof.cursor() == after).ok_or_else(incomplete)?;
                sub.snapshot = saved.snapshot;
                self.logs = saved.logs;
                // Une réécriture peut avoir invalidé une transcription pendant la coupure.
                for log in self.logs.values_mut() {
                    log.loaded = false;
                }
            }
        }
        Ok(())
    }

    pub(super) fn note_sequence(&mut self, seq: Option<u64>) -> Result<(), String> {
        if let Some(seq) = seq {
            if self.rt.projection.cursor.checked_add(1) != Some(seq) {
                return Err(incomplete());
            }
            self.rt.projection.cursor = seq;
            if let Some(wake) = self.rt.projection.wake.take() {
                let _ = wake.send(());
            }
        }
        Ok(())
    }

    /// Une seule avance en vol. Le propriétaire remplace la preuve à chaque
    /// pas. Une rupture pendant un pas impose un nouvel instantané.
    pub(super) fn advance_projection(&mut self, cx: &mut Context<Self>) {
        let Some(reading) = self.rt.subscription.as_ref().and_then(|sub| sub.reading.clone()) else { return };
        let cursor = self.rt.projection.cursor;
        let Some(proof) = self.rt.projection.proof.take_if(|p| p.cursor() < cursor) else { return };
        let generation = self.rt.generation;
        cx.spawn(async move |this, cx| {
            let result = smol::unblock(move || reading.advance(&proof, proof.cursor() + 1)).await;
            let _ = this.update(cx, |s, cx| {
                if s.rt.generation != generation { return }
                match result {
                    Ok(proof) => {
                        if let Some(link) = &mut s.service_link {
                            link.cursor = proof.cursor();
                        }
                        s.rt.projection.proof = Some(proof);
                        s.advance_projection(cx);
                    }
                    Err(reason) => s.lose(reason, None, cx),
                }
            });
        }).detach();
    }

    /// Les destinations sur disque sont lues sans amorcer la reprise de file.
    pub(in crate::store) fn destinations(&self, cx: &mut Context<Self>) -> Result<HashSet<String>, String> {
        use crate::compose::storage::{StoreName, local_store};
        if self.service_link.is_some_and(|link| !link.writer) { return Ok(HashSet::new()) }
        if self.rt.queue_loaded { return Ok(self.queues.keys().cloned().collect()) }
        let unreadable = || tr("Cannot read the saved queue. Reconnect.", "File gardée illisible. Reconnecte-toi.").to_owned();
        let store = local_store(cx);
        let profile = self.draft_profile();
        let mut ids = HashSet::new();
        let mut foreign = HashSet::new();
        for name in [StoreName::Queue, StoreName::Corrections] {
            let rows = store.read(name).map_err(|_| unreadable())?;
            if !rows.broken.is_empty() { return Err(unreadable()) }
            for (key, raw) in rows.entries {
                let m = queue::saved_message(name, &key, raw).ok_or_else(unreadable)?;
                if !desktop_task(&m.task_id) { return Err(unreadable()) }
                if queue::foreign_message(&m, &profile) {
                    foreign.insert(m.task_id);
                } else {
                    ids.insert(m.task_id);
                }
            }
        }
        // Les suspensions sont communes par identifiant. En cas de collision
        // entre les profils, ne pas s'approprier celle d'une autre session.
        if !ids.is_disjoint(&foreign) || foreign.iter().any(|id| self.tasks.contains_key(id)) {
            return Err(incomplete());
        }
        Ok(ids)
    }

    fn required_reads(&mut self, destinations: &HashSet<String>, cx: &mut Context<Self>) -> Vec<Shared<Task<()>>> {
        let mut ids = destinations.clone();
        ids.extend(self.shown_panes());
        ids.extend(self.rt.detached.keys().cloned());
        ids.extend(self.rt.reveals.keys().cloned());
        ids.extend(self.cards.values().map(|c| c.task_id.clone()));
        ids.extend(self.questions.values().map(|q| q.task_id.clone()));
        ids.extend(self.plans.keys().cloned());
        ids.extend(self.queues.keys().cloned());
        for id in ids {
            if self.tasks.contains_key(&id) && !self.logs.get(&id).is_some_and(|l| l.loaded)
                && !self.rt.loading_transcripts.contains_key(&id)
            {
                self.load_transcript(&id, false, cx).detach();
            }
        }
        let mut reads = std::mem::take(&mut self.rt.pending_reads);
        reads.extend(self.rt.loading_transcripts.values().map(|(_, task)| task.clone()));
        reads.extend(self.rt.plan_reads.values().map(|(_, task)| task.clone()));
        reads
    }

    pub(super) async fn apply_projection(
        this: &WeakEntity<Self>, generation: u64, reading: Arc<Reading>, cx: &mut AsyncApp,
    ) -> Result<(), String> {
        let destinations = this.update(cx, |s, cx| s.destinations(cx)).map_err(|_| incomplete())??;
        let mut applied: Option<ResumeProof> = None;
        loop {
            let step = this.update(cx, |s, cx| {
                if s.rt.generation != generation { return Err(incomplete()) }
                let mut link = reading.connection()?;
                let requests = s.cards.values().map(|c| &c.task_id).chain(s.questions.values().map(|q| &q.task_id));
                if requests.chain(destinations.iter()).any(|id| !s.tasks.contains_key(id)) {
                    return Err(incomplete());
                }
                let reads = s.required_reads(&destinations, cx);
                let cursor = s.rt.projection.cursor;
                let mut wait = None;
                if cursor < link.cursor {
                    // Les événements sont déjà sur le canal GPUI. Reprendre au
                    // prochain dépilage, sans sondage et sans délai arbitraire.
                    let (send, receive) = futures::channel::oneshot::channel();
                    s.rt.projection.wake = Some(send);
                    wait = Some(receive);
                } else if reads.is_empty() && applied.as_ref().is_some_and(|p| p.cursor() == cursor) {
                    link.cursor = cursor;
                    s.adopt_service_link(Some(link));
                    s.rt.projection.proof = applied.take();
                    s.mark_ready(generation, cx);
                    s.changed(cx);
                    return Ok(None);
                }
                Ok(Some((cursor, reads, wait)))
            }).map_err(|_| incomplete())??;
            let Some((cursor, reads, wait)) = step else { return Ok(()) };
            if !reads.is_empty() || wait.is_some() {
                futures::future::join_all(reads).await;
                if let Some(wait) = wait { let _ = wait.await; }
                continue;
            }
            let handle = reading.clone();
            if let Some(proof) = applied.take() {
                applied = Some(smol::unblock(move || handle.advance(&proof, proof.cursor() + 1)).await?);
            } else {
                match smol::unblock(move || handle.applied(cursor)).await {
                    Ok(proof) => applied = Some(proof),
                    // Un événement a précédé l'attestation sous le verrou du propriétaire.
                    Err(_) if reading.connection()?.cursor > cursor => continue,
                    Err(reason) => return Err(reason),
                }
            }
        }
    }
}
