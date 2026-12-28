//! US30 · T150 et T151 : le groupe d'essais comparés, gardé dans le profil.
//!
//! Une clé par groupe (`inser.agents.comparison.<profil>.<groupe>`) et un index par profil
//! (`inser.agents.comparisons.<profil>`). Chaque transition relit le fichier, l'applique et le
//! réécrit dans la même frame : deux vues ou un double clic voient le même état. Un fichier
//! illisible ou plus récent n'est jamais remplacé.
//!
//! Ordre des écritures : le groupe avant tout lancement, la prise de chaque tentative avant sa
//! copie, son passage à « démarrage » avant l'appel, l'identifiant de la tâche avant toute
//! réponse. La copie est demandée à [`comparison_host`] ; sans garantie, rien ne part.
//! L'admission reprend `begin_task_identified` (placement `folder` sur la racine de la copie).

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::{App, Context, Global, Task};
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde_json::Value;

use super::super::panes::Pane;
use crate::compose::mentions::session_command;
use crate::defaults::{needs_instance, offered_engines, ready_instances_of};
use crate::harness::{FolderKind, Isolation, Placement};
use crate::new_session::comparison::host::{CopyRequest, comparison_host};
use crate::new_session::comparison::{
    Admission, ComparisonGroup, ComparisonRequest, CopyProof, EngineFacts, GROUP_VERSION, Guarantee, Preparation, Seen,
    StartRefusal, VariantChoice, diverges, prepare, session_command_refusal,
};
use crate::persist::{Storage, storage};
use crate::store::{AgentsStore, DraftSlot, Layout, MAX_PANES, NewTask, OnError, View};
use crate::thread::mission::lost_answer;

pub fn comparison_refusal(slot: DraftSlot, cx: &mut App) -> Option<&'static str> {
    let copy = AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).has_managed_choice(slot));
    draft_obstacle(slot, copy, cx)
}

fn draft_obstacle(slot: DraftSlot, copy: bool, cx: &mut App) -> Option<&'static str> {
    if copy {
        return Some(tr(
            "Cancel the session worktree choice before comparing engines.",
            "Annule le choix de la copie de session avant de comparer des moteurs.",
        ));
    }
    let drafts = crate::compose::drafts::DraftsStore::global(cx);
    let drafts = drafts.read(cx);
    if drafts.needs_folder_review(slot.key()) {
        return Some(tr(
            "Review the folders in this draft before comparing engines.",
            "Vérifie les dossiers de ce brouillon avant de comparer des moteurs.",
        ));
    }
    if drafts.drafts.get(slot.key()).is_some_and(|d| session_command(&d.text).is_some()) {
        return Some(session_command_refusal());
    }
    drafts.correction_id(slot.key()).map(|_| tr(
        "A correction starts one session. Compare engines is unavailable.",
        "Une correction démarre une seule session. Comparer des moteurs est indisponible.",
    ))
}

// Une variante par volet : la limite suit le nombre de volets.
const _: () = assert!(crate::new_session::comparison::MAX_VARIANTS == MAX_PANES);

const GROUP_PREFIX: &str = "inser.agents.comparison.";
const INDEX_PREFIX: &str = "inser.agents.comparisons.";

pub(crate) fn group_key(profile: &str, group_id: &str) -> String {
    format!("{GROUP_PREFIX}{profile}.{group_id}")
}

fn index_key(profile: &str) -> String {
    format!("{INDEX_PREFIX}{profile}")
}

fn unreadable() -> String {
    tr(
        "This comparison can’t be read. It was kept unchanged.",
        "Cette comparaison est illisible. Elle reste inchangée.",
    )
    .into()
}

fn missing() -> String {
    tr("This comparison no longer exists on this profile.", "Cette comparaison n’existe plus sur ce profil.").into()
}

/// `Ok(None)` : absent ; `Err` : illisible ou trop récent, gardé tel quel.
fn load(storage: &Storage, profile: &str, group_id: &str) -> Result<Option<ComparisonGroup>, String> {
    if !valid_group_id(group_id) { return Err(unreadable()); }
    let Some(text) = storage.try_get(&group_key(profile, group_id)).map_err(|_| unreadable())? else { return Ok(None) };
    let value: Value = serde_json::from_str(&text).map_err(|_| unreadable())?;
    if value.get("version").and_then(Value::as_u64).is_some_and(|v| v > u64::from(GROUP_VERSION)) {
        return Err(tr(
            "This comparison was saved by a newer version of Inser. It stays read-only.",
            "Cette comparaison a été enregistrée par une version plus récente d’Inser. Elle reste en lecture seule.",
        )
        .into());
    }
    let group: ComparisonGroup = serde_json::from_value(value).map_err(|_| unreadable())?;
    if group.profile != profile || group.group_id != group_id || !group.consistent() {
        return Err(unreadable());
    }
    Ok(Some(group))
}

fn save(storage: &Storage, group: &ComparisonGroup) -> Result<(), String> {
    storage.set_durable(&group_key(&group.profile, &group.group_id), group)
}

/// Les groupes du profil, dans l'ordre de création. Une erreur de lecture interdit de modifier la liste.
fn index(storage: &Storage, profile: &str) -> Result<Vec<String>, String> {
    let Some(text) = storage.try_get(&index_key(profile))? else { return Ok(Vec::new()) };
    let ids: Vec<String> = serde_json::from_str(&text).map_err(|_| unreadable())?;
    if ids.iter().any(|id| !valid_group_id(id)) {
        return Err(unreadable());
    }
    Ok(ids)
}

fn valid_group_id(id: &str) -> bool {
    id.starts_with("cmp-") && (5..=96).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn context_changed() -> String {
    tr("The profile or request changed. Prepare the trials again.", "Le profil ou la demande a changé. Prépare à nouveau les essais.").into()
}

fn run_key(profile: &str, id: &str) -> String {
    format!("{}.run", group_key(profile, id))
}

/// Tentatives dont la copie ou le démarrage est en cours dans ce processus : aucune relecture
/// ne les déclare absentes, aucune reprise ne les double.
#[derive(Default)]
struct InFlight(Rc<RefCell<HashSet<String>>>);
impl Global for InFlight {}

struct Active(Rc<RefCell<HashSet<String>>>, String);

impl Active {
    fn new(cx: &mut App, attempt: &str) -> Self {
        let set = cx.default_global::<InFlight>().0.clone();
        set.borrow_mut().insert(attempt.into());
        Self(set, attempt.into())
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        self.0.borrow_mut().remove(&self.1);
    }
}

fn is_in_flight(cx: &mut App, attempt: &str) -> bool {
    cx.default_global::<InFlight>().0.borrow().contains(attempt)
}

type Starting = (Task<Option<String>>, Rc<RefCell<Option<String>>>);

impl AgentsStore {
    /// Les groupes de ce profil, du plus ancien au plus récent.
    pub fn comparison_ids(&self, cx: &App) -> Vec<String> {
        self.comparison_history(cx).unwrap_or_default()
    }

    pub fn comparison_history(&self, cx: &App) -> Result<Vec<String>, String> {
        let storage = storage(cx);
        let profile = self.draft_profile();
        Ok(index(&storage, &profile)?.into_iter().filter(|id| matches!(load(&storage, &profile, id), Ok(Some(_)) | Err(_))).collect())
    }

    pub fn comparison_group(&self, group_id: &str, cx: &App) -> Result<ComparisonGroup, String> {
        load(&storage(cx), &self.draft_profile(), group_id)?.ok_or_else(missing)
    }

    /// US32 : le groupe et la tentative dont `task_id` est la tâche, sur ce profil. Lecture seule.
    pub fn comparison_of_task(&self, task_id: &str, cx: &App) -> Option<(String, String)> {
        let storage = storage(cx);
        let profile = self.draft_profile();
        index(&storage, &profile).ok()?.into_iter().find_map(|id| {
            let group = load(&storage, &profile, &id).ok().flatten()?;
            group.attempt_of_task(task_id).map(|a| (id, a.attempt_id.clone()))
        })
    }

    /// Relit, modifie et réécrit le groupe dans la même frame.
    fn update_comparison<R>(
        &mut self,
        group_id: &str,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut ComparisonGroup) -> R,
    ) -> Result<(R, ComparisonGroup), String> {
        let storage = storage(cx);
        let _lock = storage.guard(&group_key(&self.draft_profile(), group_id))?;
        let mut group = load(&storage, &self.draft_profile(), group_id)?.ok_or_else(missing)?;
        let out = change(&mut group);
        save(&storage, &group)?;
        self.changed_volatile(cx);
        Ok((out, group))
    }

    fn variant_facts(&self, choice: &VariantChoice) -> EngineFacts {
        let offered = offered_engines(&self.engines);
        let engine = offered.iter().find(|e| e.id == choice.engine);
        let instances = self.providers.instances.as_deref();
        let endpoint = match &choice.instance {
            Some(id) => ready_instances_of(&choice.engine, instances).iter().any(|i| &i.id == id),
            None => needs_instance(engine.copied(), instances) == Some(false),
        };
        let account = choice.account.as_ref().is_none_or(|id| self.session_accounts(&choice.engine).iter().any(|a| &a.account.id == id));
        let key = crate::store::catalog_key(&choice.engine, choice.instance.as_deref());
        let model = choice.model.as_ref().is_none_or(|id| {
            self.models.get(&key).is_none_or(|models| models.iter().any(|m| &m.id == id))
        });
        EngineFacts {
            name: engine.map_or_else(|| choice.engine.clone(), |e| e.name.clone()),
            usable: endpoint && account && model && engine.is_some_and(|e| e.enabled != Some(false)),
            isolation: engine.map(|e| e.isolation),
            accepts_pieces: !self.text_only() && engine.is_some_and(|e| e.isolation != Isolation::Bash),
        }
    }

    /// Le récapitulatif de `request` : révision, exclusions, pièces, limites et refus. Le
    /// projet n'est lu que si l'hôte garantit la base.
    pub fn prepare_comparison(&mut self, request: ComparisonRequest, decision: &str, cx: &mut Context<Self>) -> Task<Preparation> {
        let host = comparison_host(self, cx);
        let guarantee = host.guarantee();
        let facts: Vec<(VariantChoice, EngineFacts)> = request.variants.iter().map(|v| (v.clone(), self.variant_facts(v))).collect();
        let read = match (&guarantee, &request.repo) {
            (Guarantee::BeforeAdmission, Some(repo)) => Some(host.read_repo(repo)),
            _ => None,
        };
        let profile = self.draft_profile();
        let decision = decision.to_string();
        cx.spawn(async move |_, _| {
            let repo = match read {
                Some(read) => Some(read.await),
                None => None,
            };
            let fact = |c: &VariantChoice| {
                facts.iter().find(|(v, _)| v == c).map(|(_, f)| f.clone()).unwrap_or(EngineFacts {
                    name: c.engine.clone(),
                    usable: false,
                    isolation: None,
                    accepts_pieces: false,
                })
            };
            let mut prepared = prepare(&request, fact, repo, &guarantee, &decision);
            prepared.profile = Some(profile);
            prepared
        })
    }

    /// Confirme `shown` une seule fois : relit les conditions, exige qu'elles n'aient pas
    /// changé, écrit le groupe puis lance chaque essai. Un double clic retrouve le même groupe.
    pub fn start_comparison(
        &mut self,
        shown: Preparation,
        request: ComparisonRequest,
        cx: &mut Context<Self>,
    ) -> Task<Result<ComparisonGroup, StartRefusal>> {
        self.start_draft_comparison(shown, request, None, cx)
    }

    pub(crate) fn draft_comparison_refusal(&self, slot: DraftSlot, cx: &mut App) -> Option<&'static str> {
        draft_obstacle(slot, self.has_managed_choice(slot), cx)
    }

    pub fn start_draft_comparison(
        &mut self, shown: Preparation, request: ComparisonRequest, slot: Option<DraftSlot>, cx: &mut Context<Self>,
    ) -> Task<Result<ComparisonGroup, StartRefusal>> {
        if let Some(reason) = slot.and_then(|slot| self.draft_comparison_refusal(slot, cx)) {
            return Task::ready(Err(StartRefusal::Storage(reason.into())));
        }
        let group_id = shown.group_id();
        if !shown.ready() {
            return Task::ready(Err(StartRefusal::Blocked(shown.blockers)));
        }
        let original = self.draft_profile();
        let generation = self.rt.generation;
        if shown.profile.as_ref() != Some(&original) || !shown.matches_request(&request) {
            return Task::ready(Err(StartRefusal::Storage(context_changed())));
        }
        match load(&storage(cx), &original, &group_id) {
            Ok(Some(group)) if group.fingerprint == shown.fingerprint => {
                let launch = self.launch_trials(&group_id, slot, cx);
                return cx.spawn(async move |_, _| launch.await.map_err(StartRefusal::Storage));
            }
            Ok(Some(_)) => return Task::ready(Err(StartRefusal::Storage(context_changed()))),
            Err(e) => return Task::ready(Err(StartRefusal::Storage(e))),
            Ok(None) => {}
        }
        let now = self.prepare_comparison(request.clone(), &shown.decision, cx);
        cx.spawn(async move |this, cx| {
            let now = now.await;
            if !now.ready() {
                return Err(StartRefusal::Blocked(now.blockers));
            }
            let changed = diverges(&shown, &now);
            if !changed.is_empty() {
                return Err(StartRefusal::Diverged(changed));
            }
            let launch = this
                .update(cx, |s, cx| -> Result<Task<Result<ComparisonGroup, String>>, StartRefusal> {
                    if let Some(reason) = slot.and_then(|slot| s.draft_comparison_refusal(slot, cx)) {
                        return Err(StartRefusal::Storage(reason.into()));
                    }
                    let storage = storage(cx);
                    let profile = s.draft_profile();
                    if profile != original || s.rt.generation != generation {
                        return Err(StartRefusal::Storage(context_changed()));
                    }
                    {
                        let key = index_key(&profile);
                        let _index = storage.guard(&key).map_err(StartRefusal::Storage)?;
                        let _group = storage.guard(&group_key(&profile, &group_id)).map_err(StartRefusal::Storage)?;
                        let existing = load(&storage, &profile, &group_id).map_err(StartRefusal::Storage)?;
                        if existing.as_ref().is_some_and(|g| g.fingerprint != now.fingerprint) {
                            return Err(StartRefusal::Storage(context_changed()));
                        }
                        // Un index interrompu peut pointer vers une entrée absente, jamais l’inverse.
                        let mut ids = index(&storage, &profile).map_err(StartRefusal::Storage)?;
                        if !ids.contains(&group_id) {
                            ids.push(group_id.clone());
                            storage.set_durable(&key, &ids).map_err(StartRefusal::Storage)?;
                        }
                        if existing.is_none() {
                            let group = ComparisonGroup::new(&now, &request, &profile, crate::now_ms()).map_err(StartRefusal::Blocked)?;
                            save(&storage, &group).map_err(StartRefusal::Storage)?;
                        }
                    }
                    Ok(s.launch_trials(&group_id, slot, cx))
                })
                .map_err(|e| StartRefusal::Storage(e.to_string()))??;
            launch.await.map_err(StartRefusal::Storage)
        })
    }

    /// Démarre les tentatives encore réservées, et seulement elles. La prise est écrite avant
    /// toute demande : un second appel ne trouve plus rien à lancer.
    pub fn launch_comparison(&mut self, group_id: &str, cx: &mut Context<Self>) -> Task<Result<ComparisonGroup, String>> {
        self.launch_trials(group_id, None, cx)
    }

    fn launch_trials(&mut self, group_id: &str, slot: Option<DraftSlot>, cx: &mut Context<Self>) -> Task<Result<ComparisonGroup, String>> {
        let host = comparison_host(self, cx);
        if let Guarantee::Absent(why) = host.guarantee() {
            return Task::ready(Err(why));
        }
        let at = crate::now_ms();
        let original = self.draft_profile();
        let generation = self.rt.generation;
        match self.comparison_group(group_id, cx) {
            Ok(g) if g.reserved().is_empty() => return Task::ready(Ok(g)),
            Ok(g) if session_command(&g.consigne).is_some() => return Task::ready(Err(session_command_refusal().into())),
            Err(e) => return Task::ready(Err(e)),
            _ => {}
        }
        let lease = match storage(cx).guard(&run_key(&original, group_id)) {
            Ok(lease) => Rc::new(lease),
            Err(e) => return Task::ready(Err(e)),
        };
        let claimed = self.update_comparison(group_id, cx, |g| g.reserved().into_iter().filter(|a| g.claim(a, at)).collect::<Vec<_>>());
        let (claimed, group) = match claimed {
            Ok(done) => done,
            Err(e) => return Task::ready(Err(e)),
        };
        let runs: Vec<_> = claimed
            .into_iter()
            .map(|attempt| {
                let active = Active::new(cx, &attempt);
                let lease = lease.clone();
                let original = original.clone();
                let copy = host.prepare_copy(CopyRequest {
                    group_id: group.group_id.clone(),
                    attempt_id: attempt.clone(),
                    repo: group.base.repo.clone(),
                    revision: group.base.revision.clone(),
                });
                let group_id = group_id.to_string();
                cx.spawn(async move |this, cx| {
                    let _ownership = (active, lease);
                    let proof = copy.await;
                    let admitted = this.update(cx, |s, cx| {
                        if s.draft_profile() != original || s.rt.generation != generation {
                            return Err(context_changed());
                        }
                        s.admit_attempt(&group_id, &attempt, proof, slot, cx)
                    }).map_err(|e| e.to_string())??;
                    let outcome = match admitted {
                        Some((start, error)) => {
                            let started = start.await;
                            let error = error.borrow_mut().take();
                            Some(match (started, error) {
                                (Some(_), _) => Admission::Started,
                                (None, Some(e)) if lost_answer(&e) => Admission::Lost(e),
                                (None, Some(e)) => Admission::Refused(e),
                                // Sans réponse ni refus : la fenêtre a quitté le démarrage.
                                (None, None) => Admission::Lost(
                                    tr("The start ended without an answer.", "Le démarrage s’est terminé sans réponse.").into(),
                                ),
                            })
                        }
                        None => None,
                    };
                    this.update(cx, |s, cx| {
                        if s.draft_profile() != original || s.rt.generation != generation {
                            return Err(context_changed());
                        }
                        if let Some(outcome) = outcome {
                            s.update_comparison(&group_id, cx, |g| g.settle(&attempt, outcome, crate::now_ms()))?;
                        }
                        Ok::<_, String>(())
                    }).map_err(|e| e.to_string())?
                })
            })
            .collect();
        let group_id = group_id.to_string();
        cx.spawn(async move |this, cx| {
            // Les autres copies continuent même si une transition échoue sur disque.
            let outcomes = futures::future::join_all(runs).await;
            for result in outcomes {
                result?;
            }
            this.update(cx, |s, cx| {
                if s.draft_profile() != original || s.rt.generation != generation { return Err(context_changed()); }
                s.comparison_group(&group_id, cx)
            }).map_err(|e| e.to_string())?
        })
    }

    /// Vérifie la copie, écrit le départ puis l'identifiant de la tâche, et démarre.
    fn admit_attempt(
        &mut self,
        group_id: &str,
        attempt: &str,
        proof: Result<CopyProof, String>,
        slot: Option<DraftSlot>,
        cx: &mut Context<Self>,
    ) -> Result<Option<Starting>, String> {
        let at = crate::now_ms();
        let proof = match proof {
            Ok(proof) => proof,
            Err(e) => {
                // Une copie seule ne démarre pas de session.
                let reason = tr_format!("Its copy couldn’t be prepared ({e}).", "Sa copie n’a pas pu être préparée ({e}).");
                self.update_comparison(group_id, cx, |g| g.fail(attempt, reason, false, at))?;
                return Ok(None);
            }
        };
        // Les copies peuvent prendre du temps. Revoir la cible avant chaque départ et reprise.
        let group = self.comparison_group(group_id, cx)?;
        let (variant, _) = group.find(attempt).ok_or_else(unreadable)?;
        let facts = self.variant_facts(&group.variants[variant].choice);
        if !facts.usable || facts.isolation != Some(Isolation::Kernel) || (!group.pieces.is_empty() && !facts.accepts_pieces) {
            let why = tr("Engine, model or account no longer available for this trial.", "Moteur, modèle ou compte indisponible pour cet essai.");
            self.update_comparison(group_id, cx, |g| g.fail(attempt, why.into(), false, at))?;
            return Ok(None);
        }
        let task_id = crate::harness::fresh_task_id();
        let (ready, group) = self.update_comparison(group_id, cx, |g| {
            g.accept_copy(attempt, proof, at).is_ok() && g.admitting(attempt, at) && g.bind_task(attempt, &task_id, at)
        })?;
        if !ready {
            return Ok(None);
        }
        let (variant, recorded) = group.find(attempt).ok_or_else(unreadable)?;
        let copy = recorded.copy.as_ref().ok_or_else(unreadable)?;
        let choice = group.variants[variant].choice.clone();
        let error = Rc::new(RefCell::new(None));
        let sink = error.clone();
        let on_error: OnError = Rc::new(move |e: String, _: &mut App| *sink.borrow_mut() = Some(e));
        let task = NewTask {
            roots: None,
            continuation: None,
            repo: Some(copy.root.clone()),
            engine: choice.engine,
            placement: Some(Placement::Folder),
            mode: Some(group.mode),
            consigne: group.consigne.clone(),
            goal: None,
            model: choice.model,
            effort: choice.effort,
            instance: choice.instance,
            account: choice.account,
            attachments: group.pieces.clone(),
            fast: None,
            // La copie est travaillée sur place : un autre placement est refusé, jamais substitué.
            announced: Some(Some(FolderKind { kind: Placement::Folder, branch: None, reason: None, worker_worktree: None, worktree_refused: None })),
            side_of: None,
            side_checkout: None,
            on_error: Some(on_error),
            origin: None,
            external: false,
        };
        let check = comparison_host(self, cx).verify(&group.base.repo, copy);
        let (_, start) = self.begin_checked_task(task, None, task_id, Some((check, slot)), cx);
        Ok(Some((start, error)))
    }

    /// Rouvre le groupe : chaque tentative interrompue est relue par l'identifiant de sa tâche
    /// et la base de sa copie, avant toute nouvelle action. Rien n'est relancé.
    pub fn reopen_comparison(&mut self, group_id: &str, cx: &mut Context<Self>) -> Task<Result<ComparisonGroup, String>> {
        let group = match self.comparison_group(group_id, cx) {
            Ok(g) => g,
            Err(e) => return Task::ready(Err(e)),
        };
        let pending: Vec<String> = group.interrupted().into_iter().filter(|a| !is_in_flight(cx, a)).collect();
        let host = comparison_host(self, cx);
        if pending.is_empty() || matches!(host.guarantee(), Guarantee::Absent(_)) {
            return Task::ready(Ok(group));
        }
        let lease = match storage(cx).guard(&run_key(&group.profile, group_id)) {
            Ok(lease) => lease,
            Err(e) => return Task::ready(Err(e)),
        };
        let generation = self.rt.generation;
        let listing = self.harness_offers("harness_sessions").then(|| Self::client(cx).sessions());
        let group_id = group_id.to_string();
        cx.spawn(async move |this, cx| {
            let _lease = lease;
            let rows = match listing {
                Some(list) => list.await,
                None => Err(tr("This harness can’t list its sessions.", "Ce harness ne sait pas lister ses sessions.").into()),
            };
            for attempt in pending {
                let Some((i, a)) = group.find(&attempt) else { continue };
                let seen = match (&a.task_id, &rows) {
                    (None, _) => Seen::Absent,
                    (Some(_), Err(e)) => Seen::Unknown(e.clone()),
                    (Some(task), Ok(rows)) if rows.iter().any(|r| &r.task_id == task) => {
                        let matched = rows.iter().any(|r| &r.task_id == task
                            && r.repo.as_deref() == a.copy.as_ref().map(|c| c.root.as_str())
                            && r.engine.as_ref().is_none_or(|e| e == &group.variants[i].choice.engine));
                        if !matched {
                            Seen::Unknown(tr("The session belongs to another trial.", "La session correspond à un autre essai.").into())
                        } else { match a.copy.as_ref().map(|c| host.copy_base(&c.root)) {
                            Some(read) => match read.await {
                                Ok(base) => Seen::Listed { base },
                                Err(e) => Seen::Unknown(e),
                            },
                            None => Seen::Listed { base: None },
                        } }
                    }
                    (Some(_), Ok(_)) => Seen::Absent,
                };
                this.update(cx, |s, cx| {
                    if s.draft_profile() != group.profile || s.rt.generation != generation { return Err(context_changed()); }
                    if !is_in_flight(cx, &attempt) {
                        s.update_comparison(&group_id, cx, |g| g.reconcile(&attempt, seen, crate::now_ms()))?;
                    }
                    Ok::<_, String>(())
                })
                .map_err(|e| e.to_string())??;
            }
            this.update(cx, |s, cx| s.comparison_group(&group_id, cx)).map_err(|e| e.to_string())?
        })
    }

    /// Relance uniquement la variante `variant`, sur la base figée, liée à sa tentative
    /// précédente. Refusée tant que la courante peut encore exister.
    pub fn retry_comparison(&mut self, group_id: &str, variant: usize, cx: &mut Context<Self>) -> Task<Result<ComparisonGroup, String>> {
        if let Guarantee::Absent(why) = comparison_host(self, cx).guarantee() {
            return Task::ready(Err(why));
        }
        let at = crate::now_ms();
        match self.update_comparison(group_id, cx, |g| g.retry(variant, at)) {
            Ok((Ok(_), _)) => self.launch_comparison(group_id, cx),
            Ok((Err(refusal), _)) => Task::ready(Err(refusal.text())),
            Err(e) => Task::ready(Err(e)),
        }
    }

    /// Ouvre les essais démarrés dans les volets, dans l'ordre des variantes. Rend leur nombre.
    pub fn open_comparison(&mut self, group_id: &str, cx: &mut Context<Self>) -> usize {
        let Ok(group) = self.comparison_group(group_id, cx) else { return 0 };
        let tasks: Vec<String> = group
            .started_tasks()
            .into_iter()
            .filter(|t| self.tasks.contains_key(t) && !self.is_detached(t))
            .take(MAX_PANES)
            .collect();
        if tasks.is_empty() {
            return 0;
        }
        let count = tasks.len();
        let items: Vec<Pane> = tasks.iter().cloned().map(Pane::Task).collect();
        self.navigate(cx, |s| {
            s.view = View::Sessions;
            s.layout = match count {
                1 => Layout::One,
                2 => Layout::Cols,
                _ => Layout::Grid,
            };
            s.install_panes(items, 0);
        });
        for task in &tasks {
            self.load_transcript(task, false, cx).detach();
        }
        count
    }
}
