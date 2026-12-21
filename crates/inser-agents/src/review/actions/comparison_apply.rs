//! US32 · T158 et T160 : choisir, relire puis appliquer localement le favori d'une comparaison.
//!
//! Le choix est gardé dans le profil (`inser.agents.comparisonChoice.<profil>.<groupe>`), à part
//! du groupe d'US30 et des preuves d'US31, qui ne sont jamais réécrits ici. Chaque écriture
//! relit le fichier sous verrou : deux fenêtres voient le même favori, et une fenêtre qui agit
//! sur un état dépassé est refusée.
//!
//! - [`ComparisonApply::select`] : réversible, n'écrit rien dans le projet.
//! - [`ComparisonApply::preview`] : relit le diff de la copie (`harness_changes`) et le projet
//!   (hôte d'application), puis fige l'aperçu ; une lecture revenue après un changement de
//!   favori est écartée.
//! - [`ComparisonApply::confirm`] : seconde décision. Relit essai, base, version, fichiers et
//!   projet ; le moindre écart invalide la confirmation et exige une nouvelle revue. Sans
//!   garantie de l'hôte ([`ApplyGuarantee::Absent`]) rien ne part et la raison est montrée.
//!   Sinon l'intention est écrite avant l'appel, une seule fois par aperçu.
//! - [`ComparisonApply::reconcile`] : après une réponse perdue (ou un arrêt pendant l'envoi),
//!   confronte le reçu de l'hôte et les fichiers du projet. Rien n'est jamais renvoyé.
//!
//! Aucune copie n'est modifiée ni supprimée, aucun commit ni push n'est demandé.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::{App, AppContext, Context, Entity, Global, Task};
use inser_core::i18n::tr;
use inser_core::tr_format;
use serde_json::Value;

use super::apply_host::{ApplyGuarantee, ApplyHost, ApplyRequest, apply_host};
use crate::new_session::comparison::{AttemptState, ComparisonGroup};
use crate::persist::{Storage, storage};
use crate::review::copy::blocked_reason;
use crate::review::missions::choice::{
    ApplyReceipt, ApplyRecord, ApplyState, CHOICE_VERSION, ChoiceFile, ChoiceRefusal, Drift, Favorite, FrozenPreview, Live, Outcome, Seen,
    TargetState, bounded, drifts, incompatibilities,
};
use crate::review::missions::proofs::ComparisonProofs;
use crate::store::{AgentsStore, ChangesSlot, HarnessLink};
use crate::thread::changes::versions::{CheckOutcome, CheckStatus};
use crate::thread::mission::lost_answer;

const PREFIX: &str = "inser.agents.comparisonChoice.";

pub fn choice_key(profile: &str, group_id: &str) -> String {
    format!("{PREFIX}{profile}.{group_id}")
}

fn unreadable() -> String {
    tr("This choice can’t be read. It was kept unchanged.", "Ce choix est illisible. Il reste inchangé.").into()
}

/// `Ok(None)` : aucun choix encore ; `Err` : illisible ou plus récent, gardé tel quel.
fn load(storage: &Storage, group: &ComparisonGroup) -> Result<Option<ChoiceFile>, String> {
    let Some(text) = storage.try_get(&choice_key(&group.profile, &group.group_id)).map_err(|_| unreadable())? else { return Ok(None) };
    let value: Value = serde_json::from_str(&text).map_err(|_| unreadable())?;
    if value.get("version").and_then(Value::as_u64).is_some_and(|v| v > u64::from(CHOICE_VERSION)) {
        return Err(tr(
            "This choice was saved by a newer version of Inser. It stays read-only.",
            "Ce choix a été enregistré par une version plus récente d’Inser. Il reste en lecture seule.",
        )
        .into());
    }
    let file: ChoiceFile = serde_json::from_value(value).map_err(|_| unreadable())?;
    if !file.consistent(group) {
        return Err(unreadable());
    }
    Ok(Some(file))
}

/// Relit, modifie et réécrit sous verrou ; rien n'est écrit si rien n'a changé.
fn update_file<R>(storage: &Storage, group: &ComparisonGroup, change: impl FnOnce(&mut ChoiceFile) -> Result<R, String>) -> Result<R, String> {
    let key = choice_key(&group.profile, &group.group_id);
    let _lock = storage.guard(&key)?;
    let before = load(storage, group)?;
    let mut file = before.clone().unwrap_or_else(|| ChoiceFile::new(group));
    let out = change(&mut file)?;
    if before.as_ref() != Some(&file) {
        storage.set_durable(&key, &file)?;
    }
    Ok(out)
}

/// L'étape en cours pour un groupe, dans ce processus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Previewing,
    Confirming,
    Applying,
    Reconciling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeTone {
    Info,
    Success,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub tone: NoticeTone,
}

/// Ce qu'une confirmation a produit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirmed {
    Applied,
    Refused,
    Uncertain,
    /// Un écart avec la revue : la confirmation est invalidée.
    Drifted,
    /// Rien n'est parti (hôte sans garantie, application non réconciliée, refus local).
    Blocked,
    Cancelled,
    /// Une étape est déjà en cours : double clic sans effet.
    Ignored,
}

/// Ce que la vue montre du choix d'un groupe.
#[derive(Debug, Clone, PartialEq)]
pub struct ChoiceView {
    pub group_id: String,
    pub project: String,
    pub revision: u64,
    pub favorite: Option<Favorite>,
    pub preview: Option<FrozenPreview>,
    /// Pourquoi le projet relu ne peut pas recevoir l'aperçu.
    pub incompatible: Vec<String>,
    pub guarantee: ApplyGuarantee,
    /// L'application dont l'effet reste inconnu ; `in_flight` : envoyée par ce processus.
    pub open: Option<ApplyRecord>,
    pub in_flight: bool,
    pub last: Option<ApplyRecord>,
    /// Le dernier état d'application de chaque essai qui en a un.
    pub states: std::collections::BTreeMap<String, ApplyState>,
    pub busy: Option<Step>,
    pub notice: Option<Notice>,
    /// Les écarts qui ont invalidé la dernière confirmation.
    pub drifts: Vec<String>,
}

static NEXT_PREVIEW: AtomicU64 = AtomicU64::new(1);

/// Le choix et l'application des groupes comparés.
#[derive(Debug, Default)]
pub struct ComparisonApply {
    busy: HashMap<String, Step>,
    cancelled: HashSet<String>,
    /// Les clés envoyées par ce processus dont la réponse est attendue.
    sending: HashSet<String>,
    notices: HashMap<String, Notice>,
    drifts: HashMap<String, Vec<String>>,
    /// Les groupes dont l'application incertaine a été confrontée depuis l'ouverture.
    checked: HashSet<String>,
}

struct ApplyGlobal(Entity<ComparisonApply>);
impl Global for ApplyGlobal {}

fn project_name(repo: &str) -> String {
    repo.split(['\\', '/']).rfind(|p| !p.is_empty()).unwrap_or(repo).to_string()
}

impl ComparisonApply {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<ApplyGlobal>().is_none() {
            let entity = cx.new(|_| Self::default());
            cx.set_global(ApplyGlobal(entity));
        }
        cx.global::<ApplyGlobal>().0.clone()
    }

    pub fn try_global(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<ApplyGlobal>().map(|g| g.0.clone())
    }

    /// Le choix persisté du groupe ; aucun encore : un choix vide.
    pub fn file(group_id: &str, cx: &App) -> Result<(ComparisonGroup, ChoiceFile), String> {
        let store = AgentsStore::try_global(cx).ok_or_else(unreadable)?;
        let group = store.read(cx).comparison_group(group_id, cx)?;
        let file = load(&storage(cx), &group)?.unwrap_or_else(|| ChoiceFile::new(&group));
        Ok((group, file))
    }

    /// Ce que la vue montre : favori, aperçu, garantie de l'hôte, reçus, étape et écarts.
    pub fn view(group_id: &str, cx: &mut App) -> Result<ChoiceView, String> {
        let (group, file) = Self::file(group_id, cx)?;
        let store = AgentsStore::global(cx);
        let guarantee = store.update(cx, |s, cx| apply_host(s, cx)).guarantee();
        let this = Self::try_global(cx);
        let state = this.as_ref().map(|t| t.read(cx));
        let open = file.open_record().cloned();
        let in_flight = open.as_ref().is_some_and(|r| state.is_some_and(|a| a.sending.contains(&r.apply_id)));
        let incompatible = file
            .preview
            .as_ref()
            .map(|p| incompatibilities(&p.base_revision, &p.files, &p.target).iter().map(|i| i.text()).collect())
            .unwrap_or_default();
        Ok(ChoiceView {
            group_id: group.group_id.clone(),
            project: group.base.repo.clone(),
            revision: file.revision,
            favorite: file.favorite.clone(),
            preview: file.preview.clone(),
            incompatible,
            guarantee,
            open,
            in_flight,
            last: file.applications.last().cloned(),
            states: file.applications.iter().map(|r| (r.attempt_id.clone(), r.state)).collect(),
            busy: state.and_then(|a| a.busy.get(group_id).copied()),
            notice: state.and_then(|a| a.notices.get(group_id).cloned()),
            drifts: state.and_then(|a| a.drifts.get(group_id).cloned()).unwrap_or_default(),
        })
    }

    pub fn busy(&self, group_id: &str) -> Option<Step> {
        self.busy.get(group_id).copied()
    }

    pub fn notice(&self, group_id: &str) -> Option<&Notice> {
        self.notices.get(group_id)
    }

    pub fn drifts_of(&self, group_id: &str) -> &[String] {
        self.drifts.get(group_id).map(Vec::as_slice).unwrap_or_default()
    }

    /// Les preuves et la vue se redessinent (le tableau observe les preuves).
    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if let Some(p) = ComparisonProofs::try_global(cx) {
            p.update(cx, |_, cx| cx.notify());
        }
    }

    fn say(&mut self, group_id: &str, tone: NoticeTone, text: String, cx: &mut Context<Self>) {
        self.notices.insert(group_id.to_string(), Notice { text, tone });
        self.changed(cx);
    }

    fn set_busy(&mut self, group_id: &str, step: Option<Step>, cx: &mut Context<Self>) {
        match step {
            Some(s) => self.busy.insert(group_id.to_string(), s),
            None => self.busy.remove(group_id),
        };
        self.changed(cx);
    }

    fn group(group_id: &str, cx: &App) -> Result<ComparisonGroup, String> {
        let store = AgentsStore::try_global(cx).ok_or_else(unreadable)?;
        store.read(cx).comparison_group(group_id, cx)
    }

    /// Retient `attempt_id` sur l'état `seen` affiché par la fenêtre. `Ok(false)` : déjà retenu.
    pub fn select(&mut self, group_id: &str, attempt_id: &str, seen: u64, cx: &mut Context<Self>) -> Result<bool, String> {
        let result = Self::group(group_id, cx).and_then(|group| {
            if self.busy(group_id) == Some(Step::Applying) {
                return Err(ChoiceRefusal::InFlight.text());
            }
            update_file(&storage(cx), &group, |f| {
                let changed = f.select(&group, attempt_id, seen, crate::now_ms()).map_err(|e| e.text())?;
                Ok((changed, f.favorite.as_ref().map(|f| f.label.clone()).unwrap_or_default()))
            })
        });
        match result {
            Ok((changed, label)) => {
                if changed {
                    self.drifts.remove(group_id);
                    let text = tr_format!(
                        "{label} is the favorite. Choosing doesn’t change the project: review its diff, then apply it as a separate decision.",
                        "{label} est le favori. Ce choix ne modifie pas le projet : relis son diff, puis applique-le par une décision distincte."
                    );
                    self.say(group_id, NoticeTone::Info, text, cx);
                }
                Ok(changed)
            }
            Err(e) => {
                self.say(group_id, NoticeTone::Warning, e.clone(), cx);
                Err(e)
            }
        }
    }

    /// Retire le favori (réversible) sur l'état `seen` affiché.
    pub fn clear(&mut self, group_id: &str, seen: u64, cx: &mut Context<Self>) -> Result<bool, String> {
        let result = Self::group(group_id, cx).and_then(|group| {
            if self.busy(group_id) == Some(Step::Applying) {
                return Err(ChoiceRefusal::InFlight.text());
            }
            update_file(&storage(cx), &group, |f| f.clear(seen).map_err(|e| e.text()))
        });
        match result {
            Ok(changed) => {
                if changed {
                    self.drifts.remove(group_id);
                    let text = tr("No favorite. Every trial stays as it is.", "Aucun favori. Chaque essai reste tel quel.").into();
                    self.say(group_id, NoticeTone::Info, text, cx);
                }
                Ok(changed)
            }
            Err(e) => {
                self.say(group_id, NoticeTone::Warning, e.clone(), cx);
                Err(e)
            }
        }
    }

    /// Ce qui est relu maintenant pour l'essai : état, base prouvée, version, fichiers.
    fn live(group: &ComparisonGroup, attempt_id: &str, task_id: &str, target: Result<TargetState, String>, cx: &App) -> (Live, Option<CheckFacts>) {
        let store = AgentsStore::try_global(cx);
        let s = store.as_ref().map(|s| s.read(cx));
        let board = ComparisonProofs::board(&group.group_id, cx);
        let column = board.as_ref().ok().and_then(|b| b.column(attempt_id).cloned());
        let trial = match (&board, &column, s) {
            (Err(e), _, _) => Err(e.clone()),
            (_, None, _) => Err(tr("it is no longer the current attempt of its variant.", "ce n’est plus la tentative courante de sa variante.").into()),
            (_, Some(c), _) if c.state != AttemptState::Started || c.task_id.as_deref() != Some(task_id) => {
                Err(tr("it hasn’t started or belongs to another session.", "il n’a pas démarré ou appartient à une autre session.").into())
            }
            (_, _, None) => Err(unreadable()),
            (_, _, Some(s)) if s.link != HarnessLink::Ready => {
                Err(tr("the link with the harness is interrupted.", "le lien avec le harness est interrompu.").into())
            }
            (_, _, Some(s)) => match s.tasks.get(task_id) {
                None => Err(tr("its session is no longer available.", "sa session n’est plus disponible.").into()),
                Some(task) => {
                    let state = format!("{:?}", task.state).to_lowercase();
                    match blocked_reason(Some(&state), s.pending_requests(task_id), false) {
                        Some(why) => Err(why.to_string()),
                        None => Ok(()),
                    }
                }
            },
        };
        let changes = s.and_then(|s| match s.changes.get(task_id) {
            Some(ChangesSlot::Ready { data }) => Some(data.clone()),
            _ => None,
        });
        let files = changes.as_ref().map(|c| c.files.iter().map(|f| f.path.clone()).collect());
        let facts = column.as_ref().map(|c| CheckFacts {
            copy_root: c.live.as_ref().map(|l| l.root.clone()),
            current: c.status == CheckStatus::Current,
            passed: c.check.as_ref().map(|r| r.outcome == CheckOutcome::Passed),
            add_del: changes.as_ref().map(|c| crate::derive::totals(&c.files)).unwrap_or_default(),
        });
        let live = Live {
            trial,
            base_revision: column.as_ref().and_then(|c| c.base_revision.clone()),
            diff_version: column.as_ref().and_then(|c| c.live.as_ref().map(|l| l.key().to_string())),
            files,
            target,
        };
        (live, facts)
    }

    /// Relit le diff du favori et le projet, puis fige l'aperçu. Un second appel pendant la
    /// lecture est sans effet ; une lecture revenue après un changement de favori est écartée.
    pub fn preview(&mut self, group_id: &str, cx: &mut Context<Self>) -> Task<Result<bool, String>> {
        if self.busy.contains_key(group_id) {
            return Task::ready(Ok(false));
        }
        let (group, file) = match Self::file(group_id, cx) {
            Ok(x) => x,
            Err(e) => return Task::ready(Err(e)),
        };
        let Some(favorite) = file.favorite.clone() else {
            let e: String = tr("Choose a favorite first.", "Retiens d’abord un favori.").into();
            self.say(group_id, NoticeTone::Warning, e.clone(), cx);
            return Task::ready(Err(e));
        };
        let store = AgentsStore::global(cx);
        let host = store.update(cx, |s, cx| apply_host(s, cx));
        let changes = store.update(cx, |s, cx| s.load_changes(&favorite.task_id, cx));
        let target = host.read_target(&group.base.repo);
        let revision = file.revision;
        self.cancelled.remove(group_id);
        self.set_busy(group_id, Some(Step::Previewing), cx);
        cx.spawn(async move |this, cx| {
            changes.await;
            let target = target.await;
            this.update(cx, |a, cx| {
                a.set_busy(&group.group_id, None, cx);
                a.freeze(&group, &favorite, revision, target, cx)
            })
            .map_err(|e| e.to_string())?
        })
    }

    fn freeze(
        &mut self,
        group: &ComparisonGroup,
        favorite: &Favorite,
        revision: u64,
        target: Result<TargetState, String>,
        cx: &mut Context<Self>,
    ) -> Result<bool, String> {
        let id = group.group_id.as_str();
        if self.cancelled.remove(id) {
            self.say(id, NoticeTone::Info, tr("Review cancelled. Nothing was frozen.", "Revue annulée : rien n’a été figé.").into(), cx);
            return Ok(false);
        }
        let file = load(&storage(cx), group)?.unwrap_or_else(|| ChoiceFile::new(group));
        if file.revision != revision || file.favorite.as_ref().is_none_or(|f| f.attempt_id != favorite.attempt_id) {
            let text = tr(
                "The favorite changed during the reading. Nothing was frozen: review the current favorite.",
                "Le favori a changé pendant la lecture. Rien n’a été figé : relis le favori actuel.",
            );
            self.say(id, NoticeTone::Warning, text.into(), cx);
            return Ok(false);
        }
        let fail = |a: &mut Self, text: String, cx: &mut Context<Self>| {
            a.say(id, NoticeTone::Warning, text.clone(), cx);
            Err(text)
        };
        let target = match target {
            Ok(t) => t,
            Err(e) => return fail(self, Drift::TargetUnreadable(e).text(), cx),
        };
        let (live, facts) = Self::live(group, &favorite.attempt_id, &favorite.task_id, Ok(target.clone()), cx);
        if let Err(why) = &live.trial {
            return fail(self, Drift::TrialUnavailable(why.clone()).text(), cx);
        }
        let (Some(base_revision), Some(diff_version), Some(files), Some(facts)) = (live.base_revision, live.diff_version, live.files, facts) else {
            return fail(
                self,
                tr("The trial’s base or diff couldn’t be read on its copy.", "La base ou le diff de l’essai n’a pas pu être relu sur sa copie.").into(),
                cx,
            );
        };
        if files.is_empty() {
            return fail(self, tr("Nothing to apply: this trial hasn’t changed any files.", "Rien à appliquer : cet essai n’a modifié aucun fichier.").into(), cx);
        }
        let (files, files_cut) = bounded(files);
        let n = NEXT_PREVIEW.fetch_add(1, Ordering::Relaxed);
        let preview = FrozenPreview {
            preview_id: format!("pv{revision}-{}-{n}", crate::now_ms()),
            selection: revision,
            attempt_id: favorite.attempt_id.clone(),
            task_id: favorite.task_id.clone(),
            variant: favorite.variant,
            label: favorite.label.clone(),
            copy_root: facts.copy_root.unwrap_or_default(),
            base_revision,
            diff_version,
            files,
            files_cut,
            add: facts.add_del.0,
            del: facts.add_del.1,
            check_current: facts.current,
            check_passed: facts.passed,
            target,
            frozen_at_ms: crate::now_ms(),
        };
        let frozen = update_file(&storage(cx), group, |f| f.freeze(preview).map_err(|e| e.text()));
        match frozen {
            Ok(changed) => {
                self.drifts.remove(id);
                let text = tr(
                    "Review frozen. Applying it to the project is a separate decision.",
                    "Revue figée. L’appliquer au projet est une décision distincte.",
                );
                self.say(id, NoticeTone::Info, text.into(), cx);
                Ok(changed)
            }
            Err(e) => fail(self, e, cx),
        }
    }

    /// Annule l'étape en cours avant tout envoi. Rend `false` si l'application est déjà partie.
    pub fn cancel(&mut self, group_id: &str, cx: &mut Context<Self>) -> bool {
        match self.busy(group_id) {
            Some(Step::Previewing | Step::Confirming) => {
                self.cancelled.insert(group_id.to_string());
                self.changed(cx);
                true
            }
            Some(Step::Applying) => {
                let text = tr(
                    "The application was already sent: its result will be recorded.",
                    "L’application est déjà partie : son résultat sera enregistré.",
                );
                self.say(group_id, NoticeTone::Warning, text.into(), cx);
                false
            }
            _ => false,
        }
    }

    /// Seconde décision : applique l'aperçu `preview_id` après avoir tout relu.
    pub fn confirm(&mut self, group_id: &str, preview_id: &str, cx: &mut Context<Self>) -> Task<Result<Confirmed, String>> {
        if self.busy.contains_key(group_id) {
            return Task::ready(Ok(Confirmed::Ignored));
        }
        let (group, file) = match Self::file(group_id, cx) {
            Ok(x) => x,
            Err(e) => return Task::ready(Err(e)),
        };
        let store = AgentsStore::global(cx);
        let host = store.update(cx, |s, cx| apply_host(s, cx));
        if let ApplyGuarantee::Absent(why) = host.guarantee() {
            self.say(group_id, NoticeTone::Warning, why, cx);
            return Task::ready(Ok(Confirmed::Blocked));
        }
        if let Some(open) = file.open_record().filter(|r| !self.sending.contains(&r.apply_id)) {
            let text = ChoiceRefusal::Unresolved { label: open.label.clone() }.text();
            self.say(group_id, NoticeTone::Warning, text, cx);
            return Task::ready(Ok(Confirmed::Blocked));
        }
        if file.applications.iter().any(|r| r.preview_id == preview_id && r.state == ApplyState::Applied) {
            self.say(group_id, NoticeTone::Info, ChoiceRefusal::AlreadyApplied.text(), cx);
            return Task::ready(Ok(Confirmed::Blocked));
        }
        let Some(preview) = file.preview.clone().filter(|p| p.preview_id == preview_id) else {
            let mut shown = Vec::new();
            if let Some(f) = &file.favorite {
                shown.push(Drift::FavoriteChanged { now: Some(f.label.clone()) }.text());
            }
            shown.push(ChoiceRefusal::StalePreview.text());
            self.drifts.insert(group_id.to_string(), shown);
            let text = tr(
                "This confirmation is no longer valid. Review the current favorite’s diff again.",
                "Cette confirmation n’est plus valable. Relis à nouveau le diff du favori actuel.",
            );
            self.say(group_id, NoticeTone::Warning, text.into(), cx);
            return Task::ready(Ok(Confirmed::Drifted));
        };
        let changes = store.update(cx, |s, cx| s.load_changes(&preview.task_id, cx));
        let target = host.read_target(&group.base.repo);
        self.cancelled.remove(group_id);
        self.set_busy(group_id, Some(Step::Confirming), cx);
        cx.spawn(async move |this, cx| {
            changes.await;
            let target = target.await;
            let step = this.update(cx, |a, cx| a.recheck(&group, &preview, target, cx)).map_err(|e| e.to_string())?;
            let record = match step {
                Ok(record) => record,
                Err(done) => return Ok(done),
            };
            let request = ApplyRequest {
                apply_id: record.apply_id.clone(),
                group_id: group.group_id.clone(),
                attempt_id: record.attempt_id.clone(),
                task_id: record.task_id.clone(),
                copy_root: preview.copy_root.clone(),
                diff_version: record.diff_version.clone(),
                files: record.files.clone(),
                target: record.target_before.clone(),
            };
            let answer = host.apply(request).await;
            this.update(cx, |a, cx| a.settled(&group, &record, answer, cx)).map_err(|e| e.to_string())
        })
    }

    /// La relecture d'avant l'envoi : un écart invalide la confirmation ; sinon l'intention
    /// est écrite avant l'appel.
    fn recheck(
        &mut self,
        group: &ComparisonGroup,
        preview: &FrozenPreview,
        target: Result<TargetState, String>,
        cx: &mut Context<Self>,
    ) -> Result<ApplyRecord, Confirmed> {
        let id = group.group_id.as_str();
        if self.cancelled.remove(id) {
            self.busy.remove(id);
            let text = tr("Cancelled before sending. Nothing was applied.", "Annulée avant l’envoi : rien n’a été appliqué.");
            self.say(id, NoticeTone::Info, text.into(), cx);
            return Err(Confirmed::Cancelled);
        }
        let file = match load(&storage(cx), group) {
            Ok(f) => f.unwrap_or_else(|| ChoiceFile::new(group)),
            Err(e) => {
                self.busy.remove(id);
                self.say(id, NoticeTone::Warning, e, cx);
                return Err(Confirmed::Blocked);
            }
        };
        let (live, _) = Self::live(group, &preview.attempt_id, &preview.task_id, target.clone(), cx);
        let mut shown: Vec<String> = drifts(preview, &file, &live).iter().map(Drift::text).collect();
        if let Ok(t) = &target {
            shown.extend(incompatibilities(&preview.base_revision, &preview.files, t).iter().map(|i| i.text()));
        }
        if !shown.is_empty() {
            self.busy.remove(id);
            let _ = update_file(&storage(cx), group, |f| Ok(f.invalidate(&preview.preview_id)));
            self.drifts.insert(id.to_string(), shown);
            let text = tr(
                "The project or the trial changed since your review. The confirmation was cancelled: review the diff again.",
                "Le projet ou l’essai a changé depuis ta revue. La confirmation est annulée : relis à nouveau le diff.",
            );
            self.say(id, NoticeTone::Warning, text.into(), cx);
            return Err(Confirmed::Drifted);
        }
        match update_file(&storage(cx), group, |f| f.begin(&preview.preview_id, crate::now_ms()).map_err(|e| e.text())) {
            Ok(record) => {
                self.sending.insert(record.apply_id.clone());
                self.drifts.remove(id);
                self.notices.remove(id);
                self.set_busy(id, Some(Step::Applying), cx);
                Ok(record)
            }
            Err(e) => {
                self.busy.remove(id);
                self.say(id, NoticeTone::Warning, e, cx);
                Err(Confirmed::Blocked)
            }
        }
    }

    fn settled(&mut self, group: &ComparisonGroup, record: &ApplyRecord, answer: Result<ApplyReceipt, String>, cx: &mut Context<Self>) -> Confirmed {
        let id = group.group_id.as_str();
        self.sending.remove(&record.apply_id);
        self.busy.remove(id);
        let link_lost = AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).link != HarnessLink::Ready);
        let outcome = match answer {
            Ok(receipt) => Outcome::Applied(receipt),
            Err(e) if lost_answer(&e) || link_lost => Outcome::Lost(e),
            Err(e) => Outcome::Refused(e),
        };
        let saved = update_file(&storage(cx), group, |f| Ok(f.settle(&record.apply_id, outcome.clone(), crate::now_ms())));
        if let Err(e) = saved {
            self.checked.remove(id);
            let text = tr_format!(
                "The answer couldn’t be saved ({e}). The files and the receipt will be compared before anything else.",
                "La réponse n’a pas pu être enregistrée ({e}). Les fichiers et le reçu seront confrontés avant toute autre action."
            );
            self.say(id, NoticeTone::Warning, text, cx);
            return Confirmed::Uncertain;
        }
        let project = project_name(&group.base.repo);
        match outcome {
            Outcome::Applied(receipt) => {
                let n = receipt.files.len();
                let text = tr_format!(
                    "{} applied to {project}: {n} file(s) written, without commit or push. The other trials stay available.",
                    "{} appliqué à {project} : {n} fichier(s) écrit(s), sans commit ni push. Les autres essais restent disponibles.",
                    record.label
                );
                self.say(id, NoticeTone::Success, text, cx);
                Confirmed::Applied
            }
            Outcome::Refused(why) => {
                let text = tr_format!(
                    "The host refused: {why}. Nothing was written and every trial stays as it is.",
                    "L’hôte a refusé : {why}. Rien n’a été écrit et chaque essai reste tel quel."
                );
                self.say(id, NoticeTone::Warning, text, cx);
                Confirmed::Refused
            }
            Outcome::Lost(_) => {
                self.checked.remove(id);
                let text = tr(
                    "No answer from the host. The files and the receipt will be compared before anything else. Nothing will be sent again.",
                    "Pas de réponse de l’hôte. Les fichiers et le reçu seront confrontés avant toute autre action. Rien ne sera renvoyé.",
                );
                self.say(id, NoticeTone::Warning, text.into(), cx);
                Confirmed::Uncertain
            }
        }
    }

    /// À l'ouverture : confronte une fois l'application restée sans résultat. Sans effet sinon.
    pub fn ensure_checked(&mut self, group_id: &str, cx: &mut Context<Self>) {
        if self.checked.contains(group_id) || self.busy.contains_key(group_id) {
            return;
        }
        let open = Self::file(group_id, cx).ok().and_then(|(_, f)| f.open_record().map(|r| r.apply_id.clone()));
        if open.is_some_and(|id| !self.sending.contains(&id)) {
            self.reconcile(group_id, cx).detach();
        } else {
            self.checked.insert(group_id.to_string());
        }
    }

    /// Confronte le reçu de l'hôte et les fichiers du projet pour l'application sans résultat.
    /// Lecture seule : rien n'est renvoyé, aucune copie n'est touchée.
    pub fn reconcile(&mut self, group_id: &str, cx: &mut Context<Self>) -> Task<Result<Option<ApplyState>, String>> {
        if self.busy.contains_key(group_id) {
            return Task::ready(Ok(None));
        }
        let (group, file) = match Self::file(group_id, cx) {
            Ok(x) => x,
            Err(e) => return Task::ready(Err(e)),
        };
        self.checked.insert(group_id.to_string());
        let Some(record) = file.open_record().filter(|r| !self.sending.contains(&r.apply_id)).cloned() else {
            return Task::ready(Ok(None));
        };
        let store = AgentsStore::global(cx);
        let host: Rc<dyn ApplyHost> = store.update(cx, |s, cx| apply_host(s, cx));
        let receipt = host.receipt(&record.apply_id);
        let target = host.read_target(&record.target_before.repo);
        self.set_busy(group_id, Some(Step::Reconciling), cx);
        cx.spawn(async move |this, cx| {
            let receipt = receipt.await;
            let target = target.await;
            let seen = match (receipt, target) {
                (Ok(Some(r)), _) => Seen::Receipt(r),
                (Ok(None), Ok(t)) => Seen::NoReceipt(t),
                (Ok(None), Err(e)) | (Err(e), _) => Seen::Unknown(e),
            };
            this.update(cx, |a, cx| {
                let id = group.group_id.as_str();
                a.busy.remove(id);
                let state = update_file(&storage(cx), &group, |f| Ok(f.reconcile(&record.apply_id, seen, crate::now_ms())));
                let state = match state {
                    Ok(s) => s,
                    Err(e) => {
                        a.say(id, NoticeTone::Warning, e.clone(), cx);
                        return Err(e);
                    }
                };
                let reason = Self::file(id, cx).ok().and_then(|(_, f)| f.record(&record.apply_id).and_then(|r| r.reason.clone())).unwrap_or_default();
                let (tone, text) = match state {
                    Some(ApplyState::Applied) => (
                        NoticeTone::Success,
                        tr_format!(
                            "Checked: {} was applied (receipt found). Nothing was sent again.",
                            "Vérifié : {} a été appliqué (reçu retrouvé). Rien n’a été renvoyé.",
                            record.label
                        ),
                    ),
                    Some(ApplyState::NotApplied) => (
                        NoticeTone::Info,
                        tr(
                            "Checked: nothing was applied and the project is unchanged. Review the diff again before applying.",
                            "Vérifié : rien n’a été appliqué et le projet est inchangé. Relis à nouveau le diff avant d’appliquer.",
                        )
                        .into(),
                    ),
                    _ => (
                        NoticeTone::Warning,
                        tr_format!(
                            "Still uncertain: {reason} Nothing will be sent again before it is resolved. Open the diff to compare; every trial stays intact.",
                            "Toujours incertain : {reason} Rien ne repartira avant d’avoir tranché. Ouvre le diff pour comparer ; chaque essai reste intact."
                        ),
                    ),
                };
                a.say(id, tone, text, cx);
                Ok(state)
            })
            .map_err(|e| e.to_string())?
        })
    }
}

/// Ce que l'aperçu dit du test et de la copie, relu au tableau des preuves.
struct CheckFacts {
    copy_root: Option<String>,
    current: bool,
    passed: Option<bool>,
    add_del: (u64, u64),
}

#[cfg(test)]
#[path = "comparison_apply_tests.rs"]
mod tests;
