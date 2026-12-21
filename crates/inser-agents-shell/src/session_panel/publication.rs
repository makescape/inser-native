//! US15 · La publication de la session dans la fiche (T077). Le reçu du harness est montré en
//! trois étapes (commit, push, PR) ; la PR n'est annoncée qu'une fois relue sur github.com.
//!
//! Après une création échouée, seule l'étape manquante se reprend : « Retrouver la pull request »
//! lit GitHub (lecture seule, `inser_core::session_panel::publication::reconcile`), puis « Lier
//! cette pull request » la retient pour la fiche US11 par son identité complète (`choose_pr`,
//! effet local).
//!
//! AC-15.3 · Quand GitHub a prouvé l'absence de PR, « Créer la pull request brouillon » lit un
//! aperçu (lecture seule), le montre avec ses effets, garanties et limites, puis n'envoie qu'au
//! clic de confirmation distinct (`inser_core::session_panel::publication::draft::create_draft`) :
//! une requête GitHub, aucun commit, aucun push, jamais `harness_publish_changes`, jamais prête.
//! Avancer la branche et passer en prêt restent affichés indisponibles, avec la raison.

use std::path::PathBuf;

use inser_agents::review::copy::flag_state;
use inser_agents::review::publication::draft::{
    DraftPlan, DraftRequest, draft_effects, draft_outcome, draft_preview, draft_reconciled, draft_request,
};
use inser_agents::review::publication::journal::profile_journal;
use inser_agents::review::publication::{
    Admission, Pending, PublicationCommand, PublicationFacts, ReceiptLine, admit, ask, confirm,
    create_link, destination_line, receipt_lines, receipt_of,
};
use inser_core::session_panel::pr_link::{ForgeTools, LinkOrigin, LocalForge};
use inser_core::session_panel::publication::draft::{DraftOutcome, create_draft, plan_draft};
use inser_core::session_panel::publication::{PublishReceipt, ReconcileRequest, Reconciled, reconcile};

use super::*;

/// Ce que la fiche sait de la publication de sa session.
#[derive(Default)]
pub(super) struct PublicationCard {
    /// La dernière relecture de GitHub et le reçu complet correspondant.
    reconciled: Option<(PublishReceipt, Reconciled)>,
    pub(super) reading: bool,
    /// Une lecture lancée pour une génération plus ancienne est ignorée.
    serial: u64,
    /// Résultat de la dernière action ; vrai : une erreur.
    message: Option<(String, bool)>,
    /// L'aperçu de la seule création, relu et en attente de confirmation (AC-15.3).
    draft: Option<DraftPreview>,
    /// Lecture de l'aperçu en cours.
    planning: bool,
    /// Envoi en cours : aucun second clic.
    pub(super) sending: bool,
}

impl PublicationCard {
    // Une réouverture de la même fiche ne doit pas accepter une réponse de la précédente.
    fn begin(&mut self) -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.serial = NEXT.fetch_add(1, Ordering::Relaxed);
        self.serial
    }

    pub(super) fn busy(&self) -> bool {
        self.reading || self.planning || self.sending
    }
}

/// Le reçu complet, la destination et l'accord tel qu'il a été demandé.
pub(super) struct DraftPreview {
    pending: Pending,
    request: DraftRequest,
    plan: DraftPlan,
}

/// `gh` réel avec le runtime de `Core`, les doubles en démo, sinon aucune lecture (comme US11).
fn publication_tools(cx: &App) -> Option<ForgeTools> {
    if !cx.has_global::<CoreHandle>() {
        return None;
    }
    if current_harness_client(cx).is_some_and(|client| client.mock().is_some()) {
        ForgeTools::demo()
    } else {
        Some(ForgeTools::default())
    }
}

/// La garde du clic de confirmation : même reçu que l'aperçu, accord toujours valable pour la
/// seule création, profil prouvé, et les outils de la lecture (aucun basculement doubles ↔ réels).
fn draft_click(
    receipt: Option<&PublishReceipt>,
    preview: &DraftPreview,
    confirmed: Result<PublicationCommand, String>,
    journal: bool,
    tools: Option<&ForgeTools>,
) -> Result<(), String> {
    match confirmed? {
        PublicationCommand::CreatePullRequest if receipt == Some(&preview.request.receipt) => {}
        _ => {
            return Err(tr(
                "The publication changed since you opened this. Review it again before confirming.",
                "La publication a changé depuis l’ouverture. Relis-la avant de confirmer.",
            )
            .into());
        }
    }
    if !journal || tools != Some(&preview.plan.tools) {
        return Err(tr(
            "Creating needs a known profile and the same GitHub tools as the preview. Nothing was sent.",
            "La création exige un profil connu et les mêmes outils GitHub que l’aperçu. Rien n’est parti.",
        )
        .into());
    }
    Ok(())
}

fn step_icon(line: &ReceiptLine) -> Lucide {
    match line.done {
        Some(true) => Lucide::Check,
        Some(false) => Lucide::X,
        None => Lucide::CircleDashed,
    }
}

impl SessionPanelView {
    /// Le reçu de publication de cette tâche, lu au journal par la colonne.
    fn publication_receipt(&self, task_id: &str, cx: &App) -> Option<PublishReceipt> {
        slot_of(&self.actions.read(cx).slots, task_id).published.as_ref().and_then(|e| receipt_of(e, task_id))
    }

    /// La relecture, si elle vise ce reçu.
    fn publication_reconciled(&self, receipt: &PublishReceipt) -> Option<Reconciled> {
        let card = self.card.as_ref()?;
        card.publication.reconciled.as_ref().filter(|(seen, _)| seen == receipt).map(|(_, r)| r.clone())
    }

    /// Une création reprise peut avoir réussi malgré le premier échec du harness.
    pub(super) fn recovered_pull_request(&self, task_id: &str, cx: &App) -> Option<inser_core::session_panel::pr_link::PrRef> {
        let card = self.card.as_ref()?;
        let receipt = self.publication_receipt(task_id, cx)?;
        let checked = self.publication_reconciled(&receipt)?;
        let pr = checked.verified()?;
        let account = card.link.report.as_ref().and_then(|r| r.forge.account());
        if card.task_id != task_id || self.store.read(cx).epoch != card.epoch || account.is_some_and(|a| a != pr.account) {
            return None;
        }
        Some(pr.pr.clone())
    }

    /// Les faits qui décident d'une commande, lus maintenant.
    fn publication_facts_parts(&self, task_id: &str, cx: &App) -> (FlagState, bool, bool, bool) {
        let s = self.store.read(cx);
        let flag = flag_state(s.flags.flags.as_deref(), "changes.publish");
        let diff_ready = matches!(s.changes.get(task_id), Some(ChangesSlot::Ready { data })
            if data.state == inser_agents::harness::ChangesState::Ready && !data.files.is_empty());
        let linked = self.card.as_ref().is_some_and(|card| {
            let receipt = self.publication_receipt(task_id, cx);
            let verified = receipt.as_ref().and_then(|r| self.publication_reconciled(r));
            let pr = verified.as_ref().and_then(|r| r.verified()).map(|s| s.pr.clone());
            matches!((&card.link.saved, pr), (Some(Ok(saved)), Some(pr)) if saved.links.iter().any(|l| l.pr.same(&pr)))
        });
        // Écrire exige un profil prouvé (journal durable) et les outils de cette fenêtre : `gh`
        // réel hors simulation, doubles seulement sous simulation (`publication_tools`).
        let writer = publication_tools(cx).is_some()
            && Self::local(cx)
            && self.project(task_id, cx).is_some()
            && profile_journal(s, cx).is_some();
        (flag, diff_ready, linked, writer)
    }

    /// Les faits complets de `task_id`, lus maintenant.
    fn publication_now(&self, task_id: &str, cx: &App) -> (Option<PublishReceipt>, Option<Reconciled>, (FlagState, bool, bool, bool)) {
        let receipt = self.publication_receipt(task_id, cx);
        let reconciled = receipt.as_ref().and_then(|r| self.publication_reconciled(r));
        (receipt, reconciled, self.publication_facts_parts(task_id, cx))
    }

    /// Le compte de la dernière lecture de la fiche : un autre compte ne réutilisera rien.
    fn publication_account(&self) -> Option<String> {
        let card = self.card.as_ref()?;
        card.publication
            .reconciled
            .as_ref()
            .and_then(|(_, r)| r.account().map(str::to_string))
            .or_else(|| card.link.report.as_ref().and_then(|r| r.forge.account()).map(str::to_string))
    }

    /// Cherche puis relit la PR du couple de branches du reçu. Lecture seule.
    fn find_publication_pr(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &self.card else { return };
        if card.bash || card.publication.busy() {
            return;
        }
        let task_id = card.task_id.clone();
        let Some(receipt) = self.publication_receipt(&task_id, cx) else { return };
        let readable = Self::local(cx) && self.project(&task_id, cx).is_some();
        let Some(tools) = publication_tools(cx).filter(|_| readable) else {
            if let Some(card) = &mut self.card {
                card.publication.message =
                    Some((tr("GitHub can’t be read from this window", "GitHub n’est pas lisible depuis cette fenêtre").into(), true));
                cx.notify();
            }
            return;
        };
        let request = ReconcileRequest {
            folder: self.card.as_ref().and_then(|c| value_of(&c.folder)).map(PathBuf::from),
            receipt: receipt.clone(),
            account: self.publication_account(),
        };
        let Some(card) = &mut self.card else { return };
        let (serial, epoch) = (card.publication.begin(), card.epoch);
        card.publication.draft = None;
        card.publication.reading = true;
        card.publication.message = None;
        let now = inser_agents::now_ms();
        let read = inser_ui::core::run(cx, move |_| async move { reconcile(&LocalForge, &tools, &request, now).await });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let current = this.store.read(cx).epoch == epoch && this.publication_receipt(&task_id, cx).as_ref() == Some(&receipt);
                let Some(card) = this.card.as_mut().filter(|c| c.task_id == task_id && c.epoch == epoch && c.publication.serial == serial) else { return };
                card.publication.reading = false;
                if current {
                    card.publication.reconciled = Some((receipt, result));
                } else {
                    // Le reçu ou la connexion a changé pendant la lecture : rien n'est affirmé.
                    card.publication.reconciled = None;
                    card.publication.message = Some((
                        tr("The publication changed while reading. Find it again.", "La publication a changé pendant la lecture. Relance la recherche.").into(),
                        true,
                    ));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Retient la PR relue pour la fiche, si l'état vu au rendu est toujours celui-ci.
    fn link_publication_pr(&mut self, pending: Pending, cx: &mut Context<Self>) {
        let Some(card) = &self.card else { return };
        let task_id = card.task_id.clone();
        let receipt = self.publication_receipt(&task_id, cx);
        let reconciled = receipt.as_ref().and_then(|r| self.publication_reconciled(r));
        let (flag, diff_ready, linked, writer) = self.publication_facts_parts(&task_id, cx);
        let facts = PublicationFacts { flag, diff_ready, receipt: receipt.as_ref(), reconciled: reconciled.as_ref(), linked, writer };
        let outcome = match confirm(&pending, &facts) {
            Err(e) => Err(e),
            Ok(_) => match reconciled.as_ref().and_then(|r| r.verified()) {
                Some(snapshot) => {
                    let label = snapshot.pr.label();
                    self.store
                        .update(cx, |s, cx| s.choose_pr(&task_id, snapshot, LinkOrigin::Published, cx))
                        .map(|_| tr_format!("{label} linked to this session. Nothing changed on GitHub.", "{label} liée à cette session. Rien n’a changé sur GitHub."))
                        // Échec du stockage : la liaison reste à faire, l'état distant n'est pas touché.
                        .map_err(|e| tr_format!("Not linked: {e}. Nothing changed on GitHub.", "Non liée : {e}. Rien n’a changé sur GitHub."))
                }
                None => Err(tr("Find the pull request on GitHub first.", "Retrouve d’abord la pull request sur GitHub.").into()),
            },
        };
        let linked_now = outcome.is_ok();
        if let Some(card) = &mut self.card {
            card.publication.message = Some(match outcome {
                Ok(text) => (text, false),
                Err(text) => (text, true),
            });
        }
        if linked_now {
            self.sync_link_choice(cx);
            self.read_links(cx);
        }
        cx.notify();
    }

    /// AC-15.3 · Lit l'aperçu de la seule création (lecture seule), si l'état vu au rendu est
    /// toujours celui-ci. Rien n'est envoyé ici.
    fn preview_publication_draft(&mut self, pending: Pending, cx: &mut Context<Self>) {
        let Some(card) = &self.card else { return };
        if card.bash || card.publication.busy() || card.epoch != self.store.read(cx).epoch {
            return;
        }
        let task_id = card.task_id.clone();
        let folder = value_of(&card.folder).map(PathBuf::from);
        let (receipt, reconciled, (flag, diff_ready, linked, writer)) = self.publication_now(&task_id, cx);
        let facts = PublicationFacts { flag, diff_ready, receipt: receipt.as_ref(), reconciled: reconciled.as_ref(), linked, writer };
        let title = self.store.read(cx).title_of(&task_id);
        let prepared = confirm(&pending, &facts).and_then(|_| {
            let tools = publication_tools(cx).ok_or_else(|| tr("GitHub can’t be read from this window", "GitHub n’est pas lisible depuis cette fenêtre").to_string())?;
            let (Some(receipt), Some(reconciled)) = (receipt.clone(), reconciled.as_ref()) else {
                return Err(tr("Find the pull request on GitHub first.", "Retrouve d’abord la pull request sur GitHub.").into());
            };
            let request = draft_request(folder, &receipt, reconciled, &title)
                .ok_or_else(|| tr("Find the pull request on GitHub first.", "Retrouve d’abord la pull request sur GitHub.").to_string())?;
            Ok((tools, receipt, request))
        });
        let Some(card) = &mut self.card else { return };
        let (tools, receipt, request) = match prepared {
            Ok(ready) => ready,
            Err(e) => {
                card.publication.draft = None;
                card.publication.message = Some((e, true));
                cx.notify();
                return;
            }
        };
        let (serial, epoch) = (card.publication.begin(), card.epoch);
        card.publication.planning = true;
        card.publication.draft = None;
        card.publication.message = None;
        let asked = request.clone();
        let read = inser_ui::core::run(cx, move |_| async move { plan_draft(&LocalForge, &tools, &asked).await });
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let current = this.store.read(cx).epoch == epoch && this.publication_receipt(&task_id, cx).as_ref() == Some(&receipt);
                let Some(card) = this.card.as_mut().filter(|c| c.task_id == task_id && c.epoch == epoch && c.publication.serial == serial) else { return };
                card.publication.planning = false;
                match (current, result) {
                    (true, Ok(plan)) => card.publication.draft = Some(DraftPreview { pending, request, plan }),
                    (true, Err(refusal)) => card.publication.message = Some((refusal.text(), true)),
                    (false, _) => {
                        card.publication.message = Some((
                            tr("The publication changed while reading. Find it again.", "La publication a changé pendant la lecture. Relance la recherche.").into(),
                            true,
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// AC-15.3 · Le clic de confirmation : l'état vu à l'ouverture de l'aperçu est revérifié ici,
    /// puis tout est relu sur GitHub avant l'unique envoi (`create_draft`).
    fn confirm_publication_draft(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &self.card else { return };
        if card.bash || card.publication.busy() || card.epoch != self.store.read(cx).epoch {
            return;
        }
        let task_id = card.task_id.clone();
        let (receipt, reconciled, (flag, diff_ready, linked, writer)) = self.publication_now(&task_id, cx);
        let facts = PublicationFacts { flag, diff_ready, receipt: receipt.as_ref(), reconciled: reconciled.as_ref(), linked, writer };
        let journal = profile_journal(self.store.read(cx), cx);
        let tools = publication_tools(cx);
        let Some(card) = &mut self.card else { return };
        let Some(preview) = card.publication.draft.take() else { return };
        let checked = draft_click(receipt.as_ref(), &preview, confirm(&preview.pending, &facts), journal.is_some(), tools.as_ref());
        let (Ok(()), Some(receipt), Some(journal), Some(tools)) = (checked.clone(), receipt, journal, tools) else {
            card.publication.message = Some((checked.err().unwrap_or_default(), true));
            cx.notify();
            return;
        };
        card.publication.sending = true;
        card.publication.message = None;
        let (serial, epoch) = (card.publication.begin(), card.epoch);
        let now = inser_agents::now_ms();
        let DraftPreview { request, plan, .. } = preview;
        let sent = inser_ui::core::run(cx, move |_| async move {
            create_draft(&LocalForge, &tools, &journal, &request, &plan, now).await
        });
        cx.spawn(async move |this, cx| {
            let outcome = sent.await;
            let _ = this.update(cx, |this, cx| {
                let current = this.store.read(cx).epoch == epoch && this.publication_receipt(&task_id, cx).as_ref() == Some(&receipt);
                let Some(card) = this.card.as_mut().filter(|c| c.task_id == task_id && c.epoch == epoch && c.publication.serial == serial) else { return };
                card.publication.sending = false;
                if !current {
                    card.publication.reconciled = None;
                    card.publication.message = Some((tr(
                        "The publication changed during creation. Check GitHub before retrying.",
                        "La publication a changé pendant la création. Vérifie GitHub avant de réessayer."
                    ).into(), true));
                    cx.notify();
                    return;
                }
                card.publication.message = Some(draft_outcome(&outcome));
                // Seule une PR relue alimente la fiche ; sinon l'absence n'est plus crue : relire.
                card.publication.reconciled = match draft_reconciled(&outcome, &receipt) {
                    Some(verified) => Some((receipt, verified)),
                    _ if matches!(outcome, DraftOutcome::Busy) => card.publication.reconciled.take(),
                    _ => None,
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cancel_publication_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.card {
            card.publication.draft = None;
            card.publication.message = Some((tr("Nothing was sent.", "Rien n’est parti.").into(), false));
            cx.notify();
        }
    }

    /// Le geste « Créer la pull request brouillon », puis l'aperçu, ses effets et l'accord distinct.
    fn draft_rows(
        &self,
        rows: &mut Vec<AnyElement>,
        facts: &PublicationFacts,
        preview: Option<&(Vec<inser_agents::review::publication::draft::PreviewLine>, Vec<String>)>,
        planning: bool,
        sending: bool,
        cx: &mut Context<Self>,
    ) {
        let t = *cx.tokens();
        let me = cx.entity().downgrade();
        if sending {
            rows.push(row("agents-sp-publish-draft-sending", Lucide::LoaderCircle, tr("Creating the draft on GitHub…", "Création du brouillon sur GitHub…"), None, None, None, cx));
            return;
        }
        if planning {
            rows.push(row("agents-sp-publish-draft-reading", Lucide::Search, tr("Reading GitHub…", "Lecture de GitHub…"), None, None, None, cx));
            return;
        }
        let Some((lines, effects)) = preview else {
            let Ok(pending) = ask(PublicationCommand::CreatePullRequest, facts) else { return };
            rows.push(row(
                "agents-sp-publish-create",
                Lucide::GitPullRequest,
                tr("Create the draft pull request", "Créer la pull request brouillon"),
                Some(muted(tr("preview", "aperçu"), cx)),
                Some(tr("Read the destination and show what would be sent. Nothing is sent yet.", "Lit la destination et montre ce qui serait envoyé. Rien n’est encore envoyé.").into()),
                Some(Box::new(move |_, cx| {
                    let pending = pending.clone();
                    me.update(cx, |this, cx| this.preview_publication_draft(pending, cx)).ok();
                })),
                cx,
            ));
            return;
        };
        for (index, line) in lines.iter().enumerate() {
            let label: SharedString = format!("{} · {}", line.label, line.text).into();
            rows.push(row(format!("agents-sp-publish-draft-line-{index}"), Lucide::CircleDashed, label, None, None, None, cx));
        }
        for effect in effects {
            rows.push(note(effect.clone(), t.fg_muted, cx));
        }
        let confirm_me = me.clone();
        rows.push(row(
            "agents-sp-publish-draft-confirm",
            Lucide::ShieldCheck,
            tr("Confirm: create one draft on GitHub", "Confirmer : créer un brouillon sur GitHub"),
            Some(muted(tr("public", "public"), cx)),
            Some(tr("Sends one request to GitHub after reading everything again. No commit, no push.", "Envoie une requête à GitHub après avoir tout relu. Aucun commit, aucun push.").into()),
            Some(Box::new(move |_, cx| {
                confirm_me.update(cx, |this, cx| this.confirm_publication_draft(cx)).ok();
            })),
            cx,
        ));
        rows.push(row(
            "agents-sp-publish-draft-cancel",
            Lucide::X,
            tr("Cancel", "Annuler"),
            None,
            None,
            Some(Box::new(move |_, cx| {
                me.update(cx, |this, cx| this.cancel_publication_draft(cx)).ok();
            })),
            cx,
        ));
    }

    /// La section « Publication » (US15), seulement quand la session a publié.
    pub(super) fn publication(&mut self, task_id: &str, readable: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let receipt = self.publication_receipt(task_id, cx)?;
        let t = *cx.tokens();
        let reconciled = self.publication_reconciled(&receipt);
        let (flag, diff_ready, linked, writer) = self.publication_facts_parts(task_id, cx);
        let facts = PublicationFacts { flag, diff_ready, receipt: Some(&receipt), reconciled: reconciled.as_ref(), linked, writer };
        let card = self.card.as_ref()?;
        let (reading, message) = (card.publication.reading, card.publication.message.clone());
        let (planning, sending) = (card.publication.planning, card.publication.sending);
        let preview = card
            .publication
            .draft
            .as_ref()
            .filter(|d| d.request.receipt == receipt)
            .map(|d| (draft_preview(&d.plan), draft_effects(&d.plan)));
        let me = cx.entity().downgrade();
        let mut rows = vec![note(destination_line(&receipt), t.fg_muted, cx)];
        for (index, line) in receipt_lines(&receipt, reconciled.as_ref()).into_iter().enumerate() {
            let label: SharedString = format!("{} · {}", line.step, line.text).into();
            rows.push(row(format!("agents-sp-publish-step-{index}"), step_icon(&line), label, None, None, None, cx));
        }
        if let Some((text, error)) = message {
            rows.push(super::pr_link::pr_note("publish-outcome", 0, text, if error { t.danger } else { t.fg_muted }, cx));
        }
        if let Some(url) = create_link(&receipt, reconciled.as_ref()) {
            let copy = self.copy_button(
                "publish-create",
                url,
                tr("Copy the link to create the pull request on GitHub", "Copier le lien pour créer la pull request sur GitHub"),
                cx,
            );
            rows.push(row(
                "agents-sp-publish-create-link",
                Lucide::ExternalLink,
                tr("Creation link · not a pull request", "Lien de création · pas une pull request"),
                Some(copy),
                None,
                None,
                cx,
            ));
        }
        // Retrouver : une lecture, permise tant que la PR n'est pas vérifiée et liée.
        let verified = reconciled.as_ref().and_then(|r| r.verified()).is_some();
        if readable && publication_tools(cx).is_some() && !(verified && linked) && !planning && !sending && preview.is_none() {
            if reading {
                rows.push(row("agents-sp-publish-find", Lucide::Search, tr("Reading GitHub…", "Lecture de GitHub…"), None, None, None, cx));
            } else {
                let me = me.clone();
                rows.push(row(
                    "agents-sp-publish-find",
                    Lucide::Search,
                    tr("Find the pull request on GitHub", "Retrouver la pull request sur GitHub"),
                    Some(muted(tr("read only", "lecture seule"), cx)),
                    Some(tr("Search the pull request of this branch and read it again. Nothing is written.", "Cherche la pull request de cette branche et la relit. Rien n’est écrit.").into()),
                    Some(Box::new(move |_, cx| {
                        me.update(cx, |this, cx| this.find_publication_pr(cx)).ok();
                    })),
                    cx,
                ));
            }
        }
        if !reading && let Ok(pending) = ask(PublicationCommand::LinkFound, &facts) {
            let me = me.clone();
            rows.push(row(
                "agents-sp-publish-link",
                Lucide::Link2,
                tr("Link this pull request to the session", "Lier cette pull request à la session"),
                Some(muted(tr("local", "local"), cx)),
                Some(tr("Kept for this session only. GitHub is not changed.", "Gardée pour cette session seulement. GitHub n’est pas modifié.").into()),
                Some(Box::new(move |_, cx| {
                    let pending = pending.clone();
                    me.update(cx, |this, cx| this.link_publication_pr(pending, cx)).ok();
                })),
                cx,
            ));
        }
        // Les accords publics : chacun distinct, montré avec ce qui le retient.
        let commands: &[PublicationCommand] = if verified {
            &[PublicationCommand::UpdateBranch, PublicationCommand::MarkReady]
        } else {
            &[PublicationCommand::CreatePullRequest]
        };
        for command in commands {
            let (id, title) = match command {
                PublicationCommand::CreatePullRequest => ("agents-sp-publish-create", tr("Create the pull request", "Créer la pull request")),
                PublicationCommand::UpdateBranch => ("agents-sp-publish-update", tr("Update the published branch", "Mettre à jour la branche publiée")),
                _ => ("agents-sp-publish-ready", tr("Mark ready for review", "Passer en prête pour la revue")),
            };
            let reason = match admit(*command, &facts) {
                // AC-15.3 · Seule la création est jamais admise ici : aperçu, puis accord distinct.
                Admission::Allowed if *command == PublicationCommand::CreatePullRequest => {
                    if !reading { self.draft_rows(&mut rows, &facts, preview.as_ref(), planning, sending, cx); }
                    continue;
                }
                Admission::Allowed => continue,
                Admission::Refused(e) | Admission::Deferred(e) => e,
            };
            rows.push(row(
                id,
                Lucide::Ban,
                title,
                Some(muted(tr("unavailable", "indisponible"), cx)),
                Some(reason.clone().into()),
                None,
                cx,
            ));
            rows.push(note(reason, t.fg_faint, cx));
        }
        Some(section(tr("Publication", "Publication"), rows, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::review::publication::ReceiptLine;

    #[test]
    fn icones_des_etapes() {
        let line = |done| ReceiptLine { step: "Commit", text: String::new(), done };
        assert!(matches!(step_icon(&line(Some(true))), Lucide::Check));
        assert!(matches!(step_icon(&line(Some(false))), Lucide::X));
        assert!(matches!(step_icon(&line(None)), Lucide::CircleDashed));
    }

    fn preview(tools: ForgeTools) -> DraftPreview {
        use inser_core::session_panel::pr_link::PublishedLink;
        let receipt = PublishReceipt {
            seq: 7,
            ts_ms: 1,
            task_id: "desk-p".into(),
            branch: "orcharness/remise".into(),
            commit: "c0ffee1234567890c0ffee1234567890c0ffee12".into(),
            base: "4f1c2a90d3e7".into(),
            checkpoint: "aaaaaaa1111".into(),
            remote: "origin".into(),
            files: 2,
            link: PublishedLink::Failed("gh: HTTP 502".into()),
        };
        let plan = DraftPlan {
            task_id: "desk-p".into(),
            receipt_seq: 7,
            owner: "acme".into(),
            repo: "app".into(),
            head: receipt.branch.clone(),
            base: "main".into(),
            commit: receipt.commit.clone(),
            merge_base: "4f1c2a90d3e70000000000000000000000000000".into(),
            ahead_by: 1,
            files: 2,
            title: "Remise".into(),
            body: "Corps".into(),
            account: "synth-user".into(),
            visibility: "private".into(),
            tools,
        };
        let request = DraftRequest { folder: Some("/synth/w".into()), receipt, account: "synth-user".into(), title: "Remise".into(), body: "Corps".into() };
        DraftPreview { pending: Pending { command: PublicationCommand::CreatePullRequest, fingerprint: "vu".into() }, request, plan }
    }

    /// AC-15.3 · Le clic de confirmation n'envoie que pour le reçu, l'accord, le profil et les
    /// outils de l'aperçu : un basculement doubles ↔ réels, un profil inconnu ou un accord
    /// périmé n'envoient rien.
    #[test]
    fn la_confirmation_exige_le_meme_recu_le_profil_et_les_memes_outils() {
        let real = ForgeTools::default();
        let doubles = ForgeTools { gh: "inser-test:gh".into(), git: "inser-test:git".into() };
        let p = preview(real.clone());
        let ok = || Ok(PublicationCommand::CreatePullRequest);
        assert_eq!(draft_click(Some(&p.request.receipt), &p, ok(), true, Some(&real)), Ok(()));
        assert!(draft_click(Some(&p.request.receipt), &p, ok(), true, Some(&doubles)).is_err());
        assert!(draft_click(Some(&p.request.receipt), &preview(doubles.clone()), ok(), true, Some(&real)).is_err());
        assert!(draft_click(Some(&p.request.receipt), &p, ok(), true, None).is_err());
        assert!(draft_click(Some(&p.request.receipt), &p, ok(), false, Some(&real)).is_err());
        let mut current = p.request.receipt.clone();
        current.seq += 1;
        assert!(draft_click(Some(&current), &p, ok(), true, Some(&real)).is_err());
        current.seq -= 1;
        current.branch = "inser/other".into();
        assert!(draft_click(Some(&current), &p, ok(), true, Some(&real)).is_err(), "rang identique, autre branche");
        assert!(draft_click(None, &p, ok(), true, Some(&real)).is_err());
        assert!(draft_click(Some(&p.request.receipt), &p, Ok(PublicationCommand::MarkReady), true, Some(&real)).is_err());
        assert_eq!(draft_click(Some(&p.request.receipt), &p, Err("périmé".into()), true, Some(&real)), Err("périmé".into()));
    }

    #[test]
    fn deux_lectures_de_deux_fiches_distinctes_ne_partagent_pas_de_generation() {
        let mut a = PublicationCard::default();
        let mut b = PublicationCard::default();
        let pending = a.begin();
        assert_ne!(pending, b.begin());
        assert_ne!(pending, a.begin());
    }
}
