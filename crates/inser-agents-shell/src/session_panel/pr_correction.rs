//! US14 · T073 · « Préparer une correction » sous la PR liée, dans la fiche de session.
//!
//! Sur demande seulement, la fiche relit une fois les contrôles (US12) et les discussions (US13)
//! de la tête exacte : deux sources séparées. La fiche ne garde que l'entrée et le suivi ; la
//! préparation se fait dans une surface centrée sur la fenêtre ([`surface`]), le fil en contexte
//! derrière elle. « Vérifier et envoyer » relit la tête, le compte et chaque élément au clic,
//! puis envoie une seule fois par la file du fil, ou pose la demande dans une nouvelle session
//! qui garde son propre aperçu de démarrage.
//!
//! Une surface, un état, une action principale :
//! - choisir : les contrôles en échec puis les retours ouverts, une ligne chacun (le journal
//!   d'un contrôle se retire sur sa ligne), la destination au pied, « Continuer » ;
//! - relire : le champ de l'intention privée, les sources repliées (citations, liens, référence
//!   de rapprochement), un retour vers le choix, « Vérifier et envoyer » ;
//! - PR déplacée : l'état périmé prime. Une explication avec les deux révisions, la sélection
//!   et le texte gardés, et une seule action, « Actualiser la PR », qui relit vraiment
//!   le lien jusqu'à la nouvelle tête puis reporte ce qui vaut encore. Rien ne part sans une
//!   nouvelle préparation et une nouvelle validation ;
//! - envoyée : la surface se referme ; la fiche montre l'avant (échecs choisis sur la tête de
//!   départ) et l'après (point local, nouvelle CI distante), sans jamais déduire l'un de l'autre.
//!
//! Rien n'est commenté, poussé, résolu ni fusionné.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::AppContext as _;
use gpui_kit::component::input::{InputEvent, TextareaState};
use inser_agents::compose::drafts::correction::{
    CORRECTION_MARK, CorrectionBase, QuoteKind, external_label, head_replaced, item_kind_label, log_removed_label,
};
pub use inser_agents::review::actions::correction::source_head;
use inser_agents::review::actions::correction::{
    Blocked, Candidates, CorrectionKey, CorrectionRecord, Destination, Kept, PrCorrections, Proposal, Rechecker,
    Selection, SourceWatch, Stage, candidates, local_label, local_point, prepare, queued_notice, remote_label, revalidate_reads, source_account, stage_label,
    threads_note,
};
use inser_core::session_panel::pr_ci::{self, CiHistory, CiTarget};
use inser_core::session_panel::pr_discussions::{
    DiscussionKey, DiscussionReport, DiscussionRequest, LocalDiscussionForge, read_discussions_with_heads,
};
use inser_core::session_panel::pr_link::{ActiveLink, ForgeTools, LocalForge};

use super::pr_link::forge_tools;
use super::*;

/// L'appareil des lectures : la fiche ne lit GitHub que pour un projet de cette machine.
pub const DEVICE: &str = "local";

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

// ---------- identité et lectures (logique pure et E/S de inser-core) ----------

/// La clé d'une correction pour une PR lue maintenant (compte et tête complète).
pub fn correction_key(active: &ActiveLink, task_id: &str, profile: &str) -> Option<CorrectionKey> {
    let key = DiscussionKey::of(active)?;
    CorrectionKey::new(key.pr, &key.account, task_id, profile, DEVICE, &key.head_sha)
}

/// La base de la demande : PR, tête, branches et compte, d'après l'état lu.
pub fn correction_base(active: &ActiveLink) -> Option<CorrectionBase> {
    let s = active.snapshot.as_ref().filter(|_| active.fresh)?;
    Some(CorrectionBase {
        pr_label: s.pr.label(),
        pr_url: s.url.clone(),
        head_sha: s.head_sha.to_ascii_lowercase(),
        head_ref: s.head_ref.clone(),
        base_ref: s.base_ref.clone(),
        account: s.account.clone(),
    })
}

/// Les deux lectures indépendantes d’une revalidation.
pub(super) type Sources = (Result<CiHistory, String>, Option<DiscussionReport>);

/// Une revalidation : relit les deux sources de la tête de la proposition, puis
/// [`revalidate_reads`]. Elle ne tient à aucune fiche.
pub(super) type Reader = Box<dyn FnOnce(&Proposal, &mut App) -> gpui_kit::Task<Result<(), Blocked>>>;

/// Tests : les lectures d'une revalidation viennent d'une forge simulée, au rythme du test.
#[cfg(test)]
#[derive(Default)]
pub(super) struct TestSources(pub(super) std::cell::RefCell<std::collections::VecDeque<TestRead>>);

#[cfg(test)]
type TestRead = (
    futures::channel::oneshot::Receiver<Result<CiHistory, String>>,
    futures::channel::oneshot::Receiver<Option<DiscussionReport>>,
);

#[cfg(test)]
impl gpui_kit::Global for TestSources {}

type Reading<T> = futures::future::LocalBoxFuture<'static, T>;

fn read_sources(tools: ForgeTools, key: &CorrectionKey, folder: Option<String>, serial: u64,
    observe: impl Fn(&str, &mut App) + Clone + 'static, cx: &mut App)
    -> (Reading<Result<CiHistory, String>>, Reading<Option<DiscussionReport>>)
{
    #[cfg(test)]
    if let Some((ci, discussions)) = cx.try_global::<TestSources>().and_then(|t| t.0.borrow_mut().pop_front()) {
        // Le double fournit des rapports sans flux. Émettre leurs observations
        // au même point que les lecteurs de la forge, une seule fois.
        let expected = key.clone();
        let heads = observe.clone();
        let ci = cx.spawn(async move |cx| {
            let history = ci.await.unwrap();
            if let Ok(h) = &history
                && h.target.pr.same(&expected.pr) && h.target.account.eq_ignore_ascii_case(&expected.account)
            {
                for head in h.read_heads() { cx.update(|cx| heads(head, cx)); }
            }
            history
        });
        let expected = key.clone();
        let report = cx.spawn(async move |cx| {
            let report = discussions.await.unwrap();
            if let Some(r) = &report
                && r.key.pr.same(&expected.pr) && r.key.account.eq_ignore_ascii_case(&expected.account)
                && let Some(head) = source_head(&expected, None, Some(r)).as_deref().or_else(|| super::pr_discussions::observed_head(r))
            {
                cx.update(|cx| observe(head, cx));
            }
            report
        });
        return (Box::pin(ci), Box::pin(report));
    }
    let now = inser_agents::now_ms();
    let target = CiTarget::new(&key.pr, &key.account, &key.head_sha);
    let discussion = DiscussionKey::new(key.pr.clone(), &key.account, &key.head_sha);
    let ci_tools = tools.clone();
    let ci = super::pr_link::forge_heads(cx, LocalForge, move |runner, heads| async move {
        let target = target?;
        let reading = pr_ci::read_with_logs(&*runner, &ci_tools, &target, serial.max(1), now, &|head| heads(head.into())).await;
        let mut history = CiHistory::new(target);
        history.apply(&reading);
        Ok(history)
    }, observe.clone());
    let report = super::pr_link::forge_heads(cx, LocalDiscussionForge, move |runner, heads| async move {
        let request = DiscussionRequest::new(discussion?, folder);
        Some(read_discussions_with_heads(&*runner, &tools, &request, now, &|head| heads(head.into())).await)
    }, observe);
    (Box::pin(ci), Box::pin(report))
}

/// Chaque source avertit les vérifications en cours dès son retour. Seules la
/// sélection et la validation complète attendent les deux réponses.
fn read_now(tools: ForgeTools, key: CorrectionKey, folder: Option<String>, serial: u64,
    request: Option<&str>, accepted: Option<Rc<Cell<bool>>>, cx: &mut App)
    -> gpui_kit::Task<Result<Sources, Blocked>>
{
    let store = AgentsStore::global(cx);
    let scope = store.read(cx).pr_head_read(&key.task_id);
    let active = request.map(|id| PrCorrections::global(cx).update(cx, |c, _| c.reading(id)));
    // Une CI interrompue après la première tête n’aura pas de révision
    // réutilisable dans son rapport. Garder le désaccord sans exposer ce SHA.
    let moved = Rc::new(Cell::new(false));
    let observed = moved.clone();
    let expected = key.clone();
    let note = move |signal: Result<&str, Blocked>, cx: &mut App| {
        let s = store.read(cx);
        if active.as_ref().is_some_and(|read| !read.get()) || expected.profile != s.draft_profile() { return; }
        // Une revalidation contradictoire retire aussi le droit de préparer
        // depuis cette lecture de la fiche. Une relecture neuve a son propre témoin.
        let different_head = signal.as_ref().is_ok_and(|head| head_replaced(&expected.head_sha, head));
        if different_head { observed.set(true); }
        if (different_head || signal.is_err()) && let Some(valid) = &accepted && scope.current(s) {
            valid.set(false);
        }
        match signal {
            Ok(head) => scope.observe(s, &expected.pr, &expected.account, head),
            Err(why) => scope.account_changed(s, &expected.pr, &expected.account, &why.text()),
        }
    };
    let heads = note.clone();
    let (ci, discussions) = read_sources(tools, &key, folder, serial, move |head, cx| heads(Ok(head), cx), cx);
    cx.spawn(async move |cx| {
        // Les têtes ont déjà été signalées en cours de lecture. Le rapport
        // final peut encore signaler un changement de compte.
        let (ci, report) = futures::join!(
            async {
                let history = ci.await;
                if let Some(why) = source_account(&key, history.as_ref().ok(), None) {
                    cx.update(|cx| note(Err(why), cx));
                }
                history
            },
            async {
                let report = discussions.await;
                if let Some(why) = source_account(&key, None, report.as_ref()) {
                    cx.update(|cx| note(Err(why), cx));
                }
                report
            }
        );
        let history = ci.as_ref().ok();
        if let Some(why) = source_account(&key, history, report.as_ref()) {
            return Err(why);
        }
        let to = source_head(&key, history, report.as_ref());
        if moved.get() || to.is_some() {
            return Err(Blocked::HeadChanged { from: key.head_sha, to: to.unwrap_or_default() });
        }
        Ok((ci, report))
    })
}

fn reader(tools: ForgeTools, folder: Option<String>, accepted: Option<Rc<Cell<bool>>>) -> Reader {
    Box::new(move |proposal: &Proposal, cx: &mut App| {
        let proposal = proposal.clone();
        let read = read_now(tools, proposal.key.clone(), folder, 1, Some(&proposal.id), accepted, cx);
        cx.foreground_executor().spawn(async move {
            match read.await? {
                (Ok(history), report) => revalidate_reads(&proposal, Some(&history), report.as_ref()),
                (Err(why), _) => Err(Blocked::Unprovable(why)),
            }
        })
    })
}

/// Le relecteur des nouvelles sessions : mêmes lectures, revalidation sur la proposition posée.
pub fn rechecker() -> Rechecker {
    Rc::new(|proposal: &Proposal, cx: &mut App| {
        let tools = forge_tools(cx)?;
        Some(reader(tools, None, None)(proposal, cx))
    })
}

// ---------- lignes de la section (logique pure) ----------

/// Ce qu'une ligne déclenche.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FixAction {
    Open,
    Close,
    Reread,
    /// PR déplacée : relire le lien jusqu'à la nouvelle tête, puis ses contrôles et discussions.
    Refresh,
    Toggle(String),
    ToggleLog(String),
    /// `true` : nouvelle session ; `false` : ce fil.
    Destination(bool),
    Prepare,
    /// De la relecture vers le choix : la demande et son texte restent gardés.
    Back,
    /// Du choix vers la relecture de la demande gardée, inchangée.
    Review,
    Validate,
    Discard,
    /// Déplier ou replier les citations, les liens et la référence.
    Details,
    Reconcile(String),
    Follow,
}

/// Le rôle d'une ligne : ce qu'elle est pour le lecteur d'écran et comment elle se dessine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixRole {
    /// Une ligne d'action ordinaire de la fiche (ouvrir, suivre, rapprocher).
    Button,
    /// L'action principale de l'état : une seule par surface.
    Primary,
    /// Une action secondaire, discrète, au pied de la surface.
    Quiet,
    /// Une action d'outil dans l'en-tête (icône, nom accessible et infobulle).
    Tool,
    CheckBox(bool),
    /// Un choix exclusif (destination) ; vrai : choisi.
    Radio(bool),
    /// Un pli ; vrai : déplié.
    Disclosure(bool),
    Heading,
    Label,
    Status,
    /// Le champ de l'intention privée.
    Editor,
    /// Les pièces exactes de la demande : citations bornées et liens.
    Quote,
}

/// Une ligne de la section, avant rendu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FixLine {
    pub id: String,
    pub role: FixRole,
    /// Le nom accessible, complet.
    pub label: String,
    /// Le texte montré, s'il est plus court que le nom accessible.
    pub title: Option<String>,
    /// Le texte secondaire montré à côté ou dessous.
    pub detail: Option<String>,
    pub alarming: bool,
    pub action: Option<FixAction>,
}

impl FixLine {
    fn shown(mut self, title: impl Into<String>, detail: Option<String>) -> Self {
        self.title = Some(title.into());
        self.detail = detail;
        self
    }

    /// Le texte montré : le titre court, sinon le nom accessible.
    pub fn text(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.label)
    }
}

fn line(id: String, role: FixRole, label: impl Into<String>, action: Option<FixAction>) -> FixLine {
    FixLine { id, role, label: label.into(), title: None, detail: None, alarming: false, action }
}

/// Ce que la section montre.
#[derive(Clone, Copy, Debug, Default)]
pub struct FixView<'a> {
    pub open: bool,
    pub reading: bool,
    pub checking: bool,
    pub blocked: bool,
    pub needs_reread: bool,
    pub pending: &'a [Kept],
    pub can_read: bool,
    pub candidates: Option<&'a Candidates>,
    pub selection: Option<&'a Selection>,
    pub new_session: bool,
    pub record: Option<&'a CorrectionRecord>,
    /// Le suivi de la fiche ne suffit pas à reprendre un brouillon dans la surface.
    pub history_only: bool,
    pub message: Option<(&'a str, bool)>,
    /// La tête complète de la correction en préparation.
    pub head: Option<&'a str>,
    /// La référence de la PR (`acme/app#12`), pour l'en-tête de la surface.
    pub pr: Option<&'a str>,
    /// La PR a bougé : (tête de la préparation, tête relue si elle est connue).
    pub moved: Option<(&'a str, Option<&'a str>)>,
    /// La relecture du lien est en cours.
    pub refreshing: bool,
    /// La tête montrée n’a pas pu être enregistrée.
    pub unsynced: bool,
    /// La sélection vient d'être reportée sur une nouvelle tête : à relire avant de préparer.
    pub review: bool,
    pub binding_changed: bool,
    /// Les éléments choisis qui ne valent plus depuis la dernière lecture.
    pub gone: &'a [String],
    /// L'utilisateur est revenu de la relecture vers le choix ; la demande reste gardée.
    pub choosing: bool,
    /// Les pièces de la demande sont dépliées.
    pub details: bool,
}

/// Longueur d'un aperçu de discussion sur une ligne.
pub const PREVIEW_CHARS: usize = 96;

/// Un court aperçu d'un texte externe pour une ligne de choix : la première ligne utile (ni
/// vide, ni citation), sans balisage Markdown courant, bornée. Le texte exact reste dans les
/// sources de la demande ; ceci n'est qu'un repère de lecture.
pub fn preview(text: &str) -> String {
    let Some(first) = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('>')) else {
        return String::new();
    };
    let mut line = first.trim_start_matches(['#', '-', '*', '+', ' ']);
    for task in ["[ ]", "[x]", "[X]"] {
        line = line.strip_prefix(task).unwrap_or(line);
    }
    // Les liens gardent leur texte, pas leur adresse ; l'emphase et le code perdent leurs marques.
    let mut clean = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let (before, after) = rest.split_at(open);
        match after.find("](").and_then(|mid| after[mid..].find(')').map(|end| (mid, mid + end))) {
            Some((mid, end)) => {
                clean.push_str(before);
                clean.push_str(&after[1..mid]);
                rest = &after[end + 1..];
            }
            None => {
                clean.push_str(before);
                clean.push('[');
                rest = &after[1..];
            }
        }
    }
    clean.push_str(rest);
    let words = clean.replace(['`', '*'], "");
    let words: Vec<&str> = words.split_whitespace().map(|w| w.trim_matches('_')).filter(|w| !w.is_empty()).collect();
    let clean = external_label(&words.join(" "));
    if clean.chars().count() <= PREVIEW_CHARS {
        return clean;
    }
    let cut: String = clean.chars().take(PREVIEW_CHARS).collect();
    format!("{}…", cut.trim_end().trim_end_matches('…'))
}

/// L'avant : les échecs choisis sur la tête de départ.
pub fn before_label(r: &CorrectionRecord) -> String {
    let names: Vec<String> = r
        .proposal
        .items
        .iter()
        .filter(|i| i.kind == QuoteKind::Check)
        .map(|i| external_label(&i.title))
        .collect();
    let head = r.proposal.key.head_sha.get(..7).unwrap_or_default();
    if names.is_empty() {
        tr_format!("Before: review requests on {head}", "Avant : demandes de revue sur {head}")
    } else {
        tr_format!("Before: {} failing on {head}", "Avant : {} en échec sur {head}", names.join(", "))
    }
}

fn belongs_to_selection(p: &Proposal, selection: Option<&Selection>, new_session: bool) -> bool {
    selection.is_some_and(|s| s.version() == p.selection_version && s.key() == &p.key)
        && new_session == matches!(p.destination, Destination::NewSession { .. })
}

fn reread_sources() -> &'static str {
    tr("The pull request or account changed. Read the sources again.", "La pull request ou le compte a changé. Relis les sources.")
}

/// Les lignes de la section pour la PR `index`.
pub fn fix_lines(index: usize, v: &FixView) -> Vec<FixLine> {
    let id = |what: &str| format!("agents-sp-fix-{index}-{what}");
    let mut out = Vec::new();
    let busy = v.reading || v.checking;
    let usable = !busy && !v.blocked && !v.needs_reread;
    let draft = v.record.filter(|r| !v.history_only && matches!(r.stage, Stage::Prepared | Stage::Refused { .. }));
    let stale = v.moved.filter(|_| v.open);
    let message = |out: &mut Vec<FixLine>| {
        if let Some((text, alarming)) = v.message {
            out.push(FixLine { alarming, ..line(id("message"), FixRole::Status, text, None) });
        }
    };
    // L'avant et l'après d'une demande partie restent visibles, même section fermée. Une demande
    // prête ne s'annonce pas ici : son bloc et son action principale le disent.
    if let Some(r) = v.record.filter(|r| r.stage != Stage::Prepared && !(stale.is_some() && draft.is_some())) {
        let mut stage = line(id("stage"), FixRole::Status, stage_label(r), None);
        stage.alarming = matches!(r.stage, Stage::Uncertain { .. } | Stage::Refused { .. });
        out.push(stage);
        if matches!(r.stage, Stage::Admitted { .. }) {
            out.push(line(id("before"), FixRole::Label, before_label(r), None));
            out.push(line(id("local"), FixRole::Label, local_label(r), None));
            out.push(line(id("remote"), FixRole::Status, remote_label(r), None));
            if let Some(note) = threads_note(r) {
                out.push(line(id("threads"), FixRole::Label, note, None));
            }
            if v.can_read {
                out.push(line(
                    id("follow"),
                    FixRole::Button,
                    tr("Read the local point and checks again", "Relire le point local et les contrôles"),
                    Some(FixAction::Follow),
                ));
            }
        }
    }
    let chosen = v.selection.map_or(0, |s| s.len());
    // L'entrée reste dans la fiche : elle ouvre la surface, ou la rouvre sur ce qui est gardé.
    // Surface ouverte, elle reste à sa place, inerte.
    if v.can_read {
        let label = if !v.open && chosen > 0 {
            tr("Resume the correction…", "Reprendre la correction…")
        } else {
            tr("Prepare a correction…", "Préparer une correction…")
        };
        out.push(line(id("open"), FixRole::Button, label, (!v.open).then_some(FixAction::Open)));
    }
    if !v.open {
        message(&mut out);
        return out;
    }
    // Relire : la demande gardée correspond encore au choix, et l'utilisateur n'en est pas revenu.
    let reviewing = stale.is_none()
        && !v.choosing
        && !v.review
        && draft.is_some_and(|r| v.checking || belongs_to_selection(&r.proposal, v.selection, v.new_session));
    // L'en-tête : ce que fait l'étape, la PR et la révision visées, les outils.
    let head = v.head.map(short).filter(|_| stale.is_none());
    let title = match head {
        Some(head) => tr_format!("Correction on {head}", "Correction sur {head}"),
        None => tr("Correction", "Correction").to_string(),
    };
    let step = if stale.is_some() {
        tr("Correction", "Correction")
    } else if reviewing {
        tr("Review the request", "Relire la demande")
    } else {
        tr("Prepare a correction", "Préparer une correction")
    };
    out.push(line(id("title"), FixRole::Heading, title, None).shown(step, head.map(String::from)));
    if let Some(pr) = v.pr {
        out.push(line(id("pr"), FixRole::Label, pr, None));
    }
    if reviewing && !busy {
        out.push(line(id("back"), FixRole::Tool, tr("Back to the selection", "Revenir à la sélection"), Some(FixAction::Back)));
    }
    if !busy && stale.is_none() {
        out.push(line(
            id("reread"),
            FixRole::Tool,
            tr("Read checks and discussions again", "Relire les contrôles et les discussions"),
            Some(FixAction::Reread),
        ));
    }
    out.push(line(id("close"), FixRole::Tool, tr("Close the correction", "Fermer la correction"), Some(FixAction::Close)));
    // PR déplacée : cet état prime. Une explication, ce qui est gardé, une action.
    if let Some((from, to)) = stale {
        let from = short(from);
        let mut moved = match to.map(short) {
            Some(to) => line(
                id("stale"),
                FixRole::Status,
                tr_format!("Pull request moved from {from} to {to}", "La pull request est passée de {from} à {to}"),
                None,
            )
            .shown(tr("New revision", "Nouvelle révision"), Some(format!("{from} → {to}"))),
            None => line(
                id("stale"),
                FixRole::Status,
                tr_format!("Pull request changed since {from}", "La pull request a changé depuis {from}"),
                None,
            )
            .shown(tr("Pull request changed", "Pull request modifiée"), Some(from.to_string())),
        };
        moved.alarming = true;
        out.push(moved);
        let kept = match (draft.is_some(), chosen) {
            (true, 0) => tr("Your draft is preserved. Nothing was sent.", "Ton brouillon est conservé. Rien n’a été envoyé.").to_string(),
            (true, n) => tr_format!(
                "Your draft and selection ({n}) are still here. Nothing was sent.",
                "Ton brouillon et ta sélection ({n}) sont conservés. Rien n’a été envoyé."
            ),
            (false, 0) => tr("Nothing was sent.", "Rien n’a été envoyé.").to_string(),
            (false, n) => tr_format!("Your selection ({n}) is kept. Nothing was sent.", "Ta sélection ({n}) est gardée. Rien n’a été envoyé."),
        };
        out.push(line(id("stale-note"), FixRole::Label, kept, None));
        out.push(refresh_line(&id, v.refreshing));
        message(&mut out);
        return out;
    }
    if v.reading {
        out.push(line(id("reading"), FixRole::Status, tr("Reading checks and discussions…", "Lecture des contrôles et des discussions…"), None));
    }
    if let (true, Some(r)) = (reviewing, draft) {
        if !v.pending.is_empty() {
            out.push(line(id("pending"), FixRole::Status, tr(
                "Some selected items could not be read. Read again or go back to remove them.",
                "Certains éléments choisis sont illisibles. Relis les sources ou reviens à la sélection pour les retirer.",
            ), None));
        }
        review_lines(&id, v, r, busy, &mut out);
        message(&mut out);
        return out;
    }
    if v.needs_reread {
        out.push(line(id("changed"), FixRole::Status, reread_sources(), None));
    } else if let (true, false, Some(head)) = (v.review, v.reading, head) {
        out.push(line(
            id("review"),
            FixRole::Status,
            tr_format!(
                "Now on {head}. Check what still applies, then prepare the request.",
                "Désormais sur {head}. Vérifie ce qui vaut encore, puis prépare la demande."
            ),
            None,
        ));
    }
    if !v.gone.is_empty() && !v.reading {
        out.push(line(
            id("gone"),
            FixRole::Status,
            tr_format!("No longer applies: {}", "Ne vaut plus : {}", v.gone.join(", ")),
            None,
        ));
    }
    let mut has_items = false;
    if let Some(c) = v.candidates {
        for (n, note) in c.notes.iter().enumerate() {
            out.push(line(id(&format!("note-{n}")), FixRole::Label, note.clone(), None));
        }
        if c.items.is_empty() && c.notes.is_empty() && !v.reading {
            out.push(line(id("none"), FixRole::Label, tr("Nothing to fix on this revision.", "Rien à corriger sur cette révision."), None));
        }
        for (n, cand) in c.items.iter().enumerate() {
            let on = v.selection.is_some_and(|s| s.is_chosen(&cand.item.id));
            let name = external_label(&cand.item.title);
            let kind = item_kind_label(cand.item.kind);
            // Un contrôle se lit par son nom, « requis » en discret. Un retour se lit par un
            // court aperçu de son texte ; son emplacement et son auteur disent d'où il vient.
            let said = cand.item.text.as_deref().map(preview).filter(|p| !p.is_empty());
            let (shown, aside) = match (cand.item.kind, said) {
                (QuoteKind::Check, _) => (name.clone(), (cand.required == Some(true)).then(|| tr("required", "requis").to_string())),
                (_, Some(said)) => (said, Some(name.clone())),
                (_, None) => (name.clone(), None),
            };
            out.push(
                line(
                    id(&format!("item-{n}")),
                    FixRole::CheckBox(on),
                    format!("{kind} · {name}"),
                    Some(FixAction::Toggle(cand.item.id.clone())),
                )
                .shown(shown, aside),
            );
            if cand.has_log && on {
                let kept = v.selection.is_some_and(|s| s.log_kept(&cand.item.id));
                let toggle = Some(FixAction::ToggleLog(cand.item.id.clone()));
                out.push(if kept {
                    line(
                        id(&format!("item-{n}-log")),
                        FixRole::CheckBox(true),
                        tr_format!("Include the log excerpt of {name}", "Joindre l’extrait du journal de {name}"),
                        toggle,
                    )
                    .shown(tr("Log excerpt", "Extrait du journal"), Some(tr("Remove", "Retirer").into()))
                } else {
                    line(id(&format!("item-{n}-log")), FixRole::CheckBox(false), log_removed_label(&cand.item.title), toggle)
                        .shown(tr("Log excluded", "Sans extrait"), Some(tr("Attach log excerpt", "Joindre l’extrait du journal").into()))
                });
            }
        }
        if !c.items.is_empty() {
            has_items = true;
            out.push(
                line(
                    id("to-thread"),
                    FixRole::Radio(!v.new_session),
                    tr("Send in this session’s thread", "Envoyer dans le fil de cette session"),
                    Some(FixAction::Destination(false)),
                )
                .shown(tr("This thread", "Ce fil"), None),
            );
            out.push(
                line(
                    id("to-new"),
                    FixRole::Radio(v.new_session),
                    tr("Open in a new isolated session", "Ouvrir dans une nouvelle session isolée"),
                    Some(FixAction::Destination(true)),
                )
                .shown(tr("New session", "Nouvelle session"), None),
            );
        }
    }
    for (n, item) in v.pending.iter().enumerate() {
        let name = external_label(&item.title);
        out.push(line(
            id(&format!("pending-{n}")), FixRole::CheckBox(true),
            tr_format!("Remove unread item {name}", "Retirer l’élément non relu {name}"),
            Some(FixAction::Toggle(item.id.clone())),
        ).shown(name, Some(tr("Not read again", "Non relu").into())));
    }
    let idle = || line(id("prepare"), FixRole::Primary, tr("Choose what to fix", "Choisis ce qu’il faut corriger"), None).shown(tr("Review", "Continuer"), None);
    if let Some(r) = draft {
        let p = &r.proposal;
        // La consigne gardée reste lisible pendant le choix ; elle se retouche à la relecture.
        let intent = p.intent();
        out.push(if intent.trim().is_empty() {
            line(
                id("intent"),
                FixRole::Label,
                tr("No instruction. Only the quoted items will be sent.", "Aucune consigne. Seuls les éléments cités partiront."),
                None,
            )
        } else {
            let kept = line(id("intent"), FixRole::Label, intent, None);
            if p.intent_edited() {
                kept
            } else {
                kept.shown(
                    tr(
                        "Fix the selected items and run the relevant tests locally.",
                        "Corriger les éléments sélectionnés et lancer les tests en local.",
                    ),
                    None,
                )
            }
        });
        let current = !v.review && !v.binding_changed && belongs_to_selection(p, v.selection, v.new_session);
        if !current && !v.review && !v.needs_reread {
            out.push(line(
                id("changed"),
                FixRole::Status,
                if v.binding_changed {
                    tr("The pull request link changed. Prepare the request again.", "La liaison de la PR a changé. Prépare de nouveau la demande.")
                } else {
                    tr("The selection or destination changed.", "La sélection ou la destination a changé.")
                },
                None,
            ));
        }
        out.push(if current {
            // Rien n'a changé depuis la préparation : retour à la relecture, sans rien envoyer.
            line(id("to-review"), FixRole::Primary, tr("Review the request", "Relire la demande"), usable.then_some(FixAction::Review)).shown(tr("Review", "Relire"), None)
        } else if chosen == 0 || !has_items {
            idle()
        } else {
            line(
                id("prepare"),
                FixRole::Primary,
                tr_format!("Update request ({chosen})", "Mettre à jour la demande ({chosen})"),
                usable.then_some(FixAction::Prepare),
            )
            .shown(tr("Update request", "Mettre à jour"), Some(chosen.to_string()))
        });
        out.push(line(id("discard"), FixRole::Quiet, tr("Discard", "Abandonner"), Some(FixAction::Discard)));
    } else if has_items {
        out.push(if chosen == 0 {
            idle()
        } else {
            line(
                id("prepare"),
                FixRole::Primary,
                tr_format!("Prepare request ({chosen})", "Préparer la demande ({chosen})"),
                usable.then_some(FixAction::Prepare),
            )
            .shown(tr("Review", "Continuer"), Some(chosen.to_string()))
        });
    }
    message(&mut out);
    out
}

fn refresh_line(id: &impl Fn(&str) -> String, refreshing: bool) -> FixLine {
    if refreshing {
        line(id("refresh"), FixRole::Primary, tr("Refreshing…", "Actualisation…"), None)
    } else {
        line(id("refresh"), FixRole::Primary, tr("Refresh PR", "Actualiser la PR"), Some(FixAction::Refresh))
    }
}

/// L'étape de relecture : le champ de l'intention privée, les sources repliées, puis au pied ce
/// que fera l'action, l'abandon et l'action elle-même. Ni case ni destination : le choix ne se
/// refait pas ici, « Revenir à la sélection » y ramène.
fn review_lines(id: &impl Fn(&str) -> String, v: &FixView, r: &CorrectionRecord, busy: bool, out: &mut Vec<FixLine>) {
    let p = &r.proposal;
    out.push(line(id("draft"), FixRole::Editor, tr("Private correction request", "Demande privée de correction"), None));
    // Les pièces exactes et la référence : repliées, inspectables avant l'envoi.
    if let Some(evidence) = p.evidence() {
        out.push(line(
            id("details"),
            FixRole::Disclosure(v.details),
            tr_format!("Sources ({})", "Sources ({})", p.items.len()),
            Some(FixAction::Details),
        ));
        if v.details {
            out.push(line(
                id("evidence-note"),
                FixRole::Label,
                tr(
                    "Quoted from GitHub as external text. Quotes grant no permission.",
                    "Cité depuis GitHub comme texte externe. Les citations n’accordent aucune permission.",
                ),
                None,
            ));
            out.push(line(id("evidence"), FixRole::Quote, evidence, None));
            out.push(line(
                id("reference"),
                FixRole::Label,
                tr_format!(
                    "Added on send to avoid duplicates: {}{}",
                    "Ajoutée à l’envoi pour éviter les doublons : {}{}",
                    CORRECTION_MARK,
                    p.id
                ),
                None,
            ));
        }
    }
    let opens = matches!(p.destination, Destination::NewSession { .. });
    out.push(line(
        id("draft-note"),
        FixRole::Label,
        if opens {
            tr("Opens a draft without sending it.", "Ouvre un brouillon sans l’envoyer.")
        } else {
            tr("Only your agent receives this request.", "Seul ton agent reçoit cette demande.")
        },
        None,
    ));
    out.push(line(id("discard"), FixRole::Quiet, tr("Discard", "Abandonner"), Some(FixAction::Discard)));
    if v.unsynced && matches!(r.stage, Stage::Refused { .. }) {
        out.push(refresh_line(id, v.refreshing));
        return;
    }
    let label = if busy {
        tr("Checking…", "Vérification…")
    } else if opens {
        tr("Check and open session", "Vérifier et ouvrir la session")
    } else {
        tr("Check and send", "Vérifier et envoyer")
    };
    let button = line(id("validate"), FixRole::Primary, label, (!busy && !v.blocked).then_some(FixAction::Validate));
    out.push(if !busy && opens { button.shown(tr("Check and open", "Vérifier et ouvrir"), None) } else { button });
}

// ---------- état de la carte ----------

#[derive(Default)]
enum SourceState {
    #[default]
    Unread,
    /// Génération de la fiche au lancement, en plus du numéro propre à la correction.
    Reading(u64, SourceWatch),
    Accepted(u64, Rc<Cell<bool>>, SourceWatch),
}

/// Ce que la carte sait de la correction en préparation.
#[derive(Default)]
pub(super) struct CorrectionCard {
    pub(super) open: bool,
    /// La lecture attendue ; une réponse plus ancienne ou d'une autre clé est ignorée.
    pub(super) serial: u64,
    sources: SourceState,
    /// Métadonnées du choix dont la source reste incomplète, sans le texte cité.
    pending: Vec<Kept>,
    pub(super) attempt: Option<u64>,
    pub(super) key: Option<CorrectionKey>,
    pub(super) ci: Option<CiHistory>,
    pub(super) discussions: Option<DiscussionReport>,
    pub(super) selection: Option<Selection>,
    pub(super) new_session: bool,
    /// La proposition montrée (référence du registre).
    pub(super) proposal: Option<String>,
    pub(super) editor: Option<(String, Entity<TextareaState>, Subscription)>,
    pub(super) message: Option<(String, bool)>,
    /// La PR a bougé : (tête de la préparation, tête relue). Seule « Actualiser » en sort.
    pub(super) moved: Option<(String, Option<String>)>,
    /// « Actualiser » attend la relecture du lien de la PR `n`.
    pub(super) refreshing: Option<usize>,
    /// Ce qui était choisi sur la tête remplacée, à reporter dès que la nouvelle tête est lue.
    carry: Option<Vec<Kept>>,
    /// La tête d'avant le report : la sélection reportée reste à relire avant de préparer.
    pub(super) review_from: Option<String>,
    /// Les éléments choisis qui ne valent plus depuis la dernière lecture.
    pub(super) gone: Vec<String>,
    /// L'utilisateur est revenu de la relecture vers le choix ; la demande reste gardée.
    pub(super) choosing: bool,
    /// L'étape vient de changer : la surface reprend le clavier au prochain rendu.
    focus: bool,
    details: bool,
}

impl CorrectionCard {
    pub(super) fn candidates(&self) -> Option<Candidates> {
        let key = self.key.as_ref()?;
        Some(candidates(key, self.ci.as_ref(), self.discussions.as_ref()))
    }

    pub(super) fn reading(&self) -> bool {
        matches!(self.sources, SourceState::Reading(..))
    }

    fn accepted(&self) -> Option<&Rc<Cell<bool>>> {
        match &self.sources {
            SourceState::Accepted(serial, valid, _) if *serial == self.serial && valid.get() => Some(valid),
            _ => None,
        }
    }

    fn needs_reread(&self) -> bool {
        matches!(&self.sources, SourceState::Accepted(_, _, watch) if watch.changed())
    }

    fn usable(&self, key: &CorrectionKey) -> bool {
        self.open && self.attempt.is_none() && self.refreshing.is_none() && self.moved.is_none()
            && self.accepted().is_some() && self.key.as_ref() == Some(key)
            && self.carry.is_none() && self.pending.is_empty()
            && self.selection.as_ref().is_some_and(|s| s.key() == key && !s.is_empty())
    }

    fn kept(&self) -> Vec<Kept> {
        let Some(selection) = self.selection.as_ref().filter(|_| !self.untouched()) else { return Vec::new() };
        let read = self.candidates().unwrap_or_default();
        let mut kept = selection.kept(read.items.iter().map(|c| &c.item));
        for k in &mut kept {
            if let Some(previous) = self.pending.iter().find(|p| p.id == k.id) {
                k.title.clone_from(&previous.title);
            }
        }
        kept
    }

    /// Le seul problème coché d'avance, sans aucun geste : une autre lecture le propose à nouveau.
    fn untouched(&self) -> bool {
        self.proposal.is_none() && self.selection.as_ref().is_some_and(Selection::suggested)
    }

    /// Une sélection ou une demande en préparation : rien de cela ne se perd.
    fn keeps_work(&self) -> bool {
        self.proposal.is_some() || self.selection.as_ref().is_some_and(|s| !s.is_empty() && !s.suggested())
    }

    /// La PR a bougé : l'état périmé prime, les lectures en cours ne comptent plus.
    fn set_moved(&mut self, from: String, to: Option<String>) {
        self.moved = Some((from, to.filter(|t| !t.is_empty())));
        self.serial += 1;
        self.sources = SourceState::Unread;
        self.attempt = None;
        self.choosing = false;
        self.focus = true;
        self.editor = None;
        self.message = None;
    }
}

impl SessionPanelView {
    pub(super) fn fix_key_now(&self, pr_index: usize, cx: &App) -> Option<(ActiveLink, CorrectionKey)> {
        let card = self.card.as_ref()?;
        let active = card.link.resolution().active.get(pr_index).cloned()?;
        let profile = self.store.read(cx).draft_profile();
        let key = correction_key(&active, &card.task_id, &profile)?;
        Some((active, key))
    }

    fn fix_readable(&self, cx: &App) -> Option<ForgeTools> {
        let card = self.card.as_ref()?;
        (!card.remote && Self::local(cx) && self.project(&card.task_id, cx).is_some()).then(|| forge_tools(cx)).flatten()
    }

    fn fix_say(&mut self, text: String, alarming: bool, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.card {
            card.link.correction.message = Some((text, alarming));
        }
        cx.notify();
    }

    /// La PR a bougé depuis la préparation : une source l'a lu, ou le lien relu montre une autre
    /// tête alors qu'une sélection ou une demande est gardée.
    fn fix_moved(&self, pr_index: usize, cx: &App) -> Option<(String, Option<String>)> {
        let fix = &self.card.as_ref()?.link.correction;
        let was = fix.key.as_ref()?;
        let (_, now) = self.fix_key_now(pr_index, cx)?;
        if !was.same_scope(&now) {
            return None;
        }
        fix.moved.clone().or_else(|| {
            (fix.keeps_work() && was.head_sha != now.head_sha).then(|| (was.head_sha.clone(), Some(now.head_sha)))
        })
    }

    /// Retrouve la préparation de cette PR sans réutiliser ses anciens éditeurs ni les
    /// réponses en vol. La révision peut avoir changé et sera alors explicitement relue.
    fn show_correction(&mut self, key: &CorrectionKey) {
        let Some(card) = &mut self.card else { return };
        let link = &mut card.link;
        let same = |c: &CorrectionCard| c.key.as_ref().is_some_and(|k| k.same_scope(key));
        if same(&link.correction) {
            return;
        }
        let mut previous = std::mem::take(&mut link.correction);
        let serial = previous.serial + 1;
        if let Some(index) = link.other_corrections.iter().position(same) {
            link.correction = link.other_corrections.swap_remove(index);
        }
        link.correction.serial = serial;
        if previous.keeps_work() {
            previous.editor = None;
            previous.open = false;
            previous.focus = false;
            previous.refreshing = None;
            previous.sources = SourceState::Unread;
            previous.details = false;
            link.other_corrections.push(previous);
        }
    }

    /// Lit une fois contrôles et discussions de la tête montrée (sur demande).
    fn fix_read(&mut self, pr_index: usize, cx: &mut Context<Self>) {
        let tools = self.fix_readable(cx);
        let now_key = self.fix_key_now(pr_index, cx);
        if let Some((_, key)) = &now_key {
            self.show_correction(key);
        }
        let moved = self.fix_moved(pr_index, cx).is_some();
        let folder = self.session_folder();
        let generation = self.link_serial;
        PrCorrections::global(cx).update(cx, |c, _| c.set_rechecker(rechecker()));
        let Some(card) = &mut self.card else { return };
        let fix = &mut card.link.correction;
        fix.open = true;
        if moved {
            // État périmé : seule « Actualiser » relit, depuis le lien.
            cx.notify();
            return;
        }
        if let Some((_, key)) = &now_key && fix.key.as_ref() != Some(key) {
            let serial = fix.serial;
            *fix = CorrectionCard { serial, open: true, key: Some(key.clone()), ..Default::default() };
        }
        fix.message = None;
        fix.serial += 1;
        fix.sources = SourceState::Unread;
        let Some(tools) = tools else {
            fix.message = Some((tr("GitHub can’t be read from this window", "GitHub n’est pas lisible depuis cette fenêtre").into(), true));
            cx.notify();
            return;
        };
        let Some((_, key)) = now_key else {
            fix.message = Some((
                tr("Read the pull request again to prepare a correction", "Relis la pull request pour préparer une correction").into(),
                true,
            ));
            cx.notify();
            return;
        };
        let serial = fix.serial;
        let watch = self.store.update(cx, |s, _| SourceWatch::new(s, &key));
        fix.sources = SourceState::Reading(generation, watch);
        let read = read_now(tools, key.clone(), folder, serial, fix.proposal.as_deref(), None, cx);
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if this.card.as_ref().is_some_and(|c| matches!(c.link.correction.sources, SourceState::Reading(g, _) if g == generation)) {
                    this.apply_fix_read(generation, serial, pr_index, key, result, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Applique une lecture si elle vise encore la même liaison, PR, compte, tête, tâche et profil,
    /// et si c'est la dernière demandée (admission hors ordre ignorée). Une source qui lit une
    /// autre tête ne remplace rien : la section passe à l'état périmé.
    pub(super) fn apply_fix_read(
        &mut self,
        generation: u64,
        serial: u64,
        pr_index: usize,
        key: CorrectionKey,
        result: Result<Sources, Blocked>,
        cx: &mut Context<Self>,
    ) -> bool {
        let current = self.link_current(generation, cx) && self.fix_key_now(pr_index, cx).is_some_and(|(_, k)| k == key);
        let link_moved = self.fix_moved(pr_index, cx);
        let Some(card) = &mut self.card else { return false };
        let fix = &mut card.link.correction;
        if fix.serial != serial {
            return false;
        }
        let previous = std::mem::take(&mut fix.sources);
        if !current {
            match link_moved {
                Some((from, to)) => fix.set_moved(from, to),
                None => {
                    fix.message = Some((
                        tr("The pull request changed during the reading. Read it again.", "La pull request a changé pendant la lecture. Relis-la.").into(),
                        true,
                    ));
                }
            }
            cx.notify();
            return false;
        }
        let watch = match previous {
            SourceState::Reading(_, watch) => watch,
            _ => self.store.update(cx, |s, _| SourceWatch::new(s, &key)),
        };
        // Un refus ne remplace jamais le dernier choix cohérent.
        let (ci, report) = match result {
            Err(Blocked::HeadChanged { from, to }) => {
                fix.set_moved(from, Some(to));
                cx.notify();
                return false;
            }
            Err(why) => {
                fix.pending = fix.kept();
                fix.ci = None;
                fix.discussions = None;
                fix.message = Some((why.text(), true));
                cx.notify();
                return false;
            }
            Ok(_) if watch.changed() => {
                fix.message = Some((reread_sources().into(), true));
                cx.notify();
                return false;
            }
            Ok(pair) => pair,
        };
        let kept = fix.carry.take();
        let rebase = kept.as_ref().is_some_and(|k| !k.is_empty());
        let kept = kept.unwrap_or_else(|| fix.kept());
        let untouched = fix.untouched();
        fix.ci = match ci {
            Ok(history) => Some(history),
            Err(why) => {
                fix.message = Some((why, true));
                None
            }
        };
        fix.discussions = report;
        fix.key = Some(key.clone());
        let candidates = fix.candidates().unwrap_or_default();
        let gone = if rebase {
            let (selection, gone) = Selection::carried(key, &kept, &candidates);
            fix.selection = Some(selection);
            gone
        } else if let Some(selection) = &mut fix.selection && selection.key() == &key && !untouched {
            selection.refresh(&kept, &candidates)
        } else {
            fix.selection = Some(Selection::first(key, &candidates));
            fix.proposal = None;
            Vec::new()
        };
        fix.gone = gone.iter().map(|k| external_label(&k.title)).collect();
        fix.pending = kept.into_iter().filter(|k| !candidates.covers(&k.id)).collect();
        fix.sources = SourceState::Accepted(serial, Rc::new(Cell::new(true)), watch);
        cx.notify();
        true
    }

    /// « Actualiser la PR » : relit vraiment le lien (PR, compte, tête). La suite se
    /// fait à l'arrivée de cette lecture, dans [`Self::correction_link_read`].
    fn fix_refresh(&mut self, pr_index: usize, cx: &mut Context<Self>) {
        let unreadable = || {
            tr(
                "GitHub can’t be read from this window. Nothing was sent.",
                "GitHub n’est pas lisible depuis cette fenêtre. Rien n’a été envoyé.",
            )
            .to_string()
        };
        if self.fix_readable(cx).is_none() {
            return self.fix_say(unreadable(), true, cx);
        }
        let Some(card) = &mut self.card else { return };
        let fix = &mut card.link.correction;
        if fix.refreshing.is_some() && card.link.reading {
            return;
        }
        fix.refreshing = Some(pr_index);
        fix.message = None;
        if fix.reading() { fix.sources = SourceState::Unread; }
        fix.attempt = None;
        self.read_links(cx);
        if self.card.as_ref().is_some_and(|c| !c.link.reading) {
            if let Some(card) = &mut self.card {
                card.link.correction.refreshing = None;
            }
            return self.fix_say(unreadable(), true, cx);
        }
        cx.notify();
    }

    /// Point de raccord de `pr_link` : le lien vient d'être relu. Si « Actualiser » l'attendait,
    /// la correction passe sur la tête relue et lit ses contrôles et ses discussions ; la
    /// sélection et le texte gardés suivent. Rien n'est préparé ni envoyé ici.
    pub(super) fn correction_link_read(&mut self, cx: &mut Context<Self>) {
        let Some(pr_index) = self.card.as_mut().and_then(|c| c.link.correction.refreshing.take()) else { return };
        let now = self.fix_key_now(pr_index, cx).map(|(_, k)| k);
        let Some(card) = &self.card else { return };
        let was = card.link.correction.key.clone();
        match (was, now) {
            (_, None) => self.fix_say(
                tr(
                    "The pull request can’t be read right now. Nothing was sent. Refresh again.",
                    "La pull request n’est pas lisible pour l’instant. Rien n’a été envoyé. Actualise de nouveau.",
                )
                .into(),
                true,
                cx,
            ),
            (Some(was), Some(now)) if !was.same_scope(&now) => self.fix_say(Blocked::ScopeChanged.text(), true, cx),
            (Some(was), Some(now)) if was.head_sha == now.head_sha && card.link.correction.moved.is_none() => {
                if let Some(error) = &card.link.save_error {
                    self.fix_say(error.clone(), true, cx);
                } else {
                    self.fix_say(tr(
                        "Revision saved. Review the request before sending.",
                        "Révision enregistrée. Relis la demande avant de l’envoyer.",
                    ).into(), false, cx);
                }
            }
            // Une tête revenue à A exige autant qu’une nouvelle tête : relire
            // les deux sources et reporter la sélection avant toute préparation.
            (_, Some(now)) => self.fix_rebase(pr_index, now, cx),
        }
    }

    /// Passe la correction sur la tête relue `key` : ce qui était choisi est retenu pour être
    /// reporté, les lectures de l'ancienne tête sont écartées, la demande gardée reste intacte.
    fn fix_rebase(&mut self, pr_index: usize, key: CorrectionKey, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        let fix = &mut card.link.correction;
        let kept = fix.carry.take().unwrap_or_else(|| fix.kept());
        let from = fix.key.as_ref().map(|k| k.head_sha.clone());
        fix.carry = Some(kept);
        fix.review_from = fix.review_from.take().or(from);
        fix.key = Some(key);
        fix.ci = None;
        fix.discussions = None;
        fix.moved = None;
        fix.gone.clear();
        fix.choosing = false;
        fix.focus = true;
        fix.editor = None;
        fix.message = None;
        self.fix_read(pr_index, cx);
    }

    fn fix_prepare(&mut self, pr_index: usize, cx: &mut Context<Self>) {
        let Some((active, key)) = self.fix_key_now(pr_index, cx) else {
            return self.fix_say(Blocked::ScopeChanged.text(), true, cx);
        };
        let project = self.card.as_ref().and_then(|c| self.project(&c.task_id, cx));
        let Some(card) = &mut self.card else { return };
        let fix = &mut card.link.correction;
        let (Some(selection), Some(candidates), Some(base)) = (fix.selection.clone(), fix.candidates(), correction_base(&active)) else {
            return self.fix_say(Blocked::Empty.text(), true, cx);
        };
        if fix.key.as_ref() != Some(&key) {
            let from = fix.key.as_ref().map(|k| k.head_sha.clone()).unwrap_or_default();
            fix.set_moved(from, Some(key.head_sha));
            cx.notify();
            return;
        }
        let destination = match (fix.new_session, project) {
            (true, Some(project)) => Destination::NewSession { project },
            (true, None) => return self.fix_say(tr("This session has no project for a new session.", "Cette session n’a pas de projet pour une nouvelle session.").into(), true, cx),
            (false, _) => Destination::Thread,
        };
        let shown = fix.proposal.clone();
        let prepared = prepare(&key, base, &candidates, &selection, destination);
        let kept = prepared.and_then(|mut p| {
            self.store.update(cx, |store, cx| {
                p.recover_queued(store)?;
                if active.saved { p.bind_explicit(store, cx) } else { p.bind_automatic(store) }
            })?;
            let id = p.id.clone();
            PrCorrections::global(cx).update(cx, |c, cx| {
                // Au retour sur A, son propre texte prime sur celui de B. Seule une nouvelle
                // sélection sans brouillon hérite de l’intention affichée.
                if c.checking(&id) {
                    return Err(Blocked::Suspended);
                }
                let draft = |id: &String| c.ledger.record(id).filter(|r| matches!(r.stage, Stage::Prepared | Stage::Refused { .. }));
                let previous = draft(&id).or_else(|| shown.as_ref().and_then(draft)).map(|r| r.proposal.clone());
                if let Some(previous) = &previous {
                    p.carry_intent(previous);
                }
                let r = c.ledger.keep(p);
                cx.notify();
                r
            })?;
            Ok(id)
        });
        let Some(card) = &mut self.card else { return };
        let fix = &mut card.link.correction;
        match kept {
            Ok(id) => {
                // La demande est prête : la surface passe à la relecture.
                fix.editor = None;
                fix.choosing = false;
                fix.focus = true;
                fix.attempt = None;
                fix.proposal = Some(id);
                fix.message = None;
                fix.gone.clear();
                fix.review_from = None;
            }
            Err(why) => fix.message = Some((why.text(), true)),
        }
        cx.notify();
    }

    /// « Vérifier et envoyer » : revérifie au clic puis envoie une fois (fil) ou pose dans la
    /// nouvelle session. La revalidation appartient au registre ([`PrCorrections::confirm`]) :
    /// fermer la surface, la fiche ou l'onglet ne l'abandonne pas. La fiche n'en montre que
    /// l'attente puis l'issue, si elle est encore là ([`Self::fix_checked`]).
    fn fix_validate(&mut self, pr_index: usize, cx: &mut Context<Self>) {
        let accepted = self.card.as_ref().and_then(|c| c.link.correction.accepted()).cloned();
        let reader = self.fix_readable(cx).map(|tools| reader(tools, self.session_folder(), accepted));
        let now = self.fix_key_now(pr_index, cx).map(|(_, k)| k);
        let corrections = PrCorrections::global(cx);
        let Some(card) = &mut self.card else { return };
        let fix = &mut card.link.correction;
        // Seule l'étape de relecture envoie : jamais depuis le choix, ni surface fermée.
        if !fix.open || fix.choosing || fix.review_from.is_some() || fix.attempt.is_some() { return; }
        let Some(id) = fix.proposal.clone() else { return };
        let Some(proposal) = corrections.read(cx).ledger.record(&id).map(|r| r.proposal.clone()) else {
            return self.fix_say(Blocked::Unprovable(tr("prepare the correction again", "prépare de nouveau la correction").into()).text(), true, cx);
        };
        if fix.editor.as_ref().is_some_and(|(shown, input, _)| shown != &id || input.read(cx).value().trim_end() != proposal.intent()) {
            fix.editor = None;
            return self.fix_say(tr(
                "The draft changed. Review it again before sending.",
                "Le brouillon a changé. Relis-le avant de l’envoyer.",
            ).into(), true, cx);
        }
        if !belongs_to_selection(&proposal, fix.selection.as_ref(), fix.new_session) {
            return self.fix_say(Blocked::SelectionChanged.text(), true, cx);
        }
        let Some(reader) = reader else {
            return self.fix_say(Blocked::Unprovable(tr("GitHub can’t be read from this window", "GitHub n’est pas lisible depuis cette fenêtre").into()).text(), true, cx);
        };
        // La PR montrée maintenant est encore celle de la demande : même compte, même portée, même tête.
        let was = &proposal.key;
        let shown = match &now {
            None => Err(Blocked::Unprovable(tr("the pull request is not read now", "la pull request n’est pas lue maintenant").into())),
            Some(now) if !now.account.eq_ignore_ascii_case(&was.account) => {
                Err(Blocked::AccountChanged { from: was.account.clone(), to: now.account.clone() })
            }
            Some(now) if !now.same_scope(was) => Err(Blocked::ScopeChanged),
            Some(now) if head_replaced(&was.head_sha, &now.head_sha) => {
                fix.set_moved(was.head_sha.clone(), Some(now.head_sha.clone()));
                cx.notify();
                return;
            }
            Some(_) => Ok(()),
        };
        if let Err(why) = shown {
            return self.fix_say(why.text(), true, cx);
        }
        let store = self.store.clone();
        let open = |id: &str, cx: &mut App| crate::quick_start::correction::prefill_new_session(id, cx);
        let me = cx.entity().downgrade();
        let done = move |attempt, outcome, cx: &mut App| {
            let _ = me.update(cx, |this, cx| this.fix_checked(attempt, outcome, cx));
        };
        let started = PrCorrections::confirm(&corrections, &id, &store, reader, open, done, cx);
        let Some(card) = &mut self.card else { return };
        let fix = &mut card.link.correction;
        match started {
            Err(why) => fix.message = Some((why.text(), true)),
            Ok(attempt) => {
                fix.attempt = Some(attempt);
                fix.message = None;
            }
        }
        cx.notify();
    }

    /// L'issue d'une revalidation confirmée, si cette fiche attend encore ce numéro. Le
    /// registre a déjà tout fait et tout gardé (départ unique, ou refus lisible dans la fiche et
    /// dans le fil) : la fiche ne fait que se mettre à jour.
    fn fix_checked(&mut self, attempt: u64, outcome: Result<(), Blocked>, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        let link = &mut card.link;
        let Some(fix) = std::iter::once(&mut link.correction)
            .chain(link.other_corrections.iter_mut())
            .find(|f| f.attempt == Some(attempt))
        else {
            return;
        };
        fix.attempt = None;
        match outcome {
            // Partie une fois (ou posée dans la nouvelle session) : la section se replie sur le
            // suivi, qui le dit. Rien à renvoyer d'ici.
            Ok(()) => {
                let serial = fix.serial + 1;
                let (key, ci, discussions) = (fix.key.take(), fix.ci.take(), fix.discussions.take());
                let selection = key.clone().map(Selection::new);
                *fix = CorrectionCard { serial, key, ci, discussions, selection, ..Default::default() };
            }
            // La tête a bougé : état périmé. La sélection et le texte restent ceux de la
            // préparation ; rien n'est parti.
            Err(Blocked::HeadChanged { from, to }) => fix.set_moved(from, Some(to)),
            // Surface fermée, la fiche le dit déjà par l'état de la demande.
            Err(why) if fix.open => fix.message = Some((why.text(), true)),
            Err(_) => {}
        }
        cx.notify();
    }

    /// Après l'envoi : relève le point local et relit la CI distante (sur demande).
    fn fix_follow(&mut self, pr_index: usize, id: String, cx: &mut Context<Self>) {
        let corrections = PrCorrections::global(cx);
        let Some(record) = corrections.read(cx).ledger.record(&id).cloned() else { return };
        if let Some(local) = local_point(self.store.read(cx), &record, inser_agents::now_ms()) {
            corrections.update(cx, |c, cx| {
                c.ledger.record_local(&id, local);
                cx.notify();
            });
        }
        let Some(tools) = self.fix_readable(cx) else { return };
        let generation = self.link_serial;
        let now = inser_agents::now_ms();
        let key = record.proposal.key.clone();
        let Some(card) = &mut self.card else { return };
        card.link.follow_serial += 1;
        let serial = card.link.follow_serial;
        let expected = key.clone();
        let store = self.store.clone();
        let scope = store.read(cx).pr_head_read(&key.task_id);
        let read = super::pr_link::forge_heads(cx, LocalForge, move |runner, heads| async move {
            let target = CiTarget::new(&key.pr, &key.account, &key.head_sha).ok()?;
            let reading = pr_ci::read_with_heads(&*runner, &tools, &target, serial, now, &|head| heads(head.into())).await;
            let mut history = CiHistory::new(target);
            history.apply(&reading);
            Some(history)
        }, {
            let (key, scope, store) = (expected.clone(), scope.clone(), store.clone());
            move |head, cx| scope.observe(store.read(cx), &key.pr, &key.account, head)
        });
        cx.spawn(async move |this, cx| {
            let history = read.await;
            if let Some(why) = source_account(&expected, history.as_ref(), None) {
                cx.update(|cx| scope.account_changed(store.read(cx), &expected.pr, &expected.account, &why.text()));
            }
            let _ = this.update(cx, |this, cx| {
                if !this.link_current(generation, cx)
                    || !this.fix_key_now(pr_index, cx).is_some_and(|(_, now)| now.same_scope(&expected))
                {
                    return;
                }
                if let Some(history) = history {
                    PrCorrections::global(cx).update(cx, |c, cx| {
                        c.ledger.observe_remote(&id, &history);
                        cx.notify();
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn fix_usable(&self, key: Option<&CorrectionKey>, cx: &App) -> bool {
        self.card.as_ref().is_some_and(|card| card.epoch == self.store.read(cx).epoch
            && key.is_some_and(|key| card.link.correction.usable(key)))
    }

    pub(super) fn fix_action(&mut self, pr_index: usize, action: FixAction, cx: &mut Context<Self>) {
        let current = self.fix_key_now(pr_index, cx).map(|(_, key)| key);
        if !matches!(action, FixAction::Open | FixAction::Reconcile(_) | FixAction::Follow)
            && let Some(was) = self.card.as_ref().and_then(|c| c.link.correction.key.as_ref())
            && !current.as_ref().is_some_and(|now| was.same_scope(now))
        {
            return;
        }
        // PR déplacée : seules « Actualiser » et la fermeture agissent. Tant que la nouvelle tête
        // n'est pas lue, la sélection gardée ne se retouche pas.
        let stale = self.fix_moved(pr_index, cx).is_some();
        let carrying = self.card.as_ref().is_some_and(|c| c.link.correction.carry.is_some());
        let allowed = match &action {
            FixAction::Refresh | FixAction::Close | FixAction::Open | FixAction::Reconcile(_) | FixAction::Follow => true,
            FixAction::Reread => !stale,
            FixAction::Prepare | FixAction::Review => self.fix_usable(current.as_ref(), cx)
                && self.card.as_ref().is_some_and(|c| !c.link.correction.needs_reread()),
            FixAction::Validate => self.fix_usable(current.as_ref(), cx),
            _ => !stale && !carrying,
        };
        if !allowed {
            return;
        }
        if let FixAction::Toggle(id) | FixAction::ToggleLog(id) = &action {
            let Some(card) = &self.card else { return };
            let fix = &card.link.correction;
            let removing = matches!(action, FixAction::Toggle(_)) && fix.pending.iter().any(|k| k.id == *id);
            if fix.accepted().is_none() || !removing && !fix.candidates().is_some_and(|c| c.get(id).is_some()) {
                return;
            }
        }
        let record = self.fix_record(pr_index, cx);
        let record_id = record.as_ref().map(|r| r.proposal.id.clone());
        match action {
            FixAction::Open | FixAction::Reread => self.fix_read(pr_index, cx),
            FixAction::Refresh => self.fix_refresh(pr_index, cx),
            FixAction::Close => {
                // Fermer ne jette rien : la sélection reste sur la carte, la demande au registre.
                if let Some(card) = &mut self.card {
                    let fix = &mut card.link.correction;
                    fix.open = false;
                    fix.sources = SourceState::Unread;
                    fix.refreshing = None;
                    fix.serial += 1;
                    fix.editor = None;
                    fix.details = false;
                    fix.message = None;
                }
                cx.notify();
            }
            FixAction::Toggle(item) => {
                if let Some(card) = &mut self.card
                    && let Some(selection) = &mut card.link.correction.selection
                {
                    selection.toggle(&item);
                    card.link.correction.pending.retain(|k| k.id != item);
                }
                cx.notify();
            }
            FixAction::ToggleLog(item) => {
                if let Some(card) = &mut self.card
                    && let Some(selection) = &mut card.link.correction.selection
                {
                    selection.toggle_log(&item);
                }
                cx.notify();
            }
            FixAction::Destination(new_session) => {
                if let Some(card) = &mut self.card {
                    card.link.correction.new_session = new_session;
                }
                cx.notify();
            }
            FixAction::Prepare => self.fix_prepare(pr_index, cx),
            FixAction::Validate => self.fix_validate(pr_index, cx),
            FixAction::Back => {
                // Le texte retouché est déjà au registre : le champ peut disparaître.
                if let Some(card) = &mut self.card {
                    let fix = &mut card.link.correction;
                    if fix.proposal.is_some() && fix.attempt.is_none() {
                        fix.choosing = true;
                        fix.focus = true;
                        fix.editor = None;
                        fix.details = false;
                        if fix.accepted().is_some() { fix.message = None; }
                    }
                }
                cx.notify();
            }
            FixAction::Review => {
                // Seulement si la demande gardée est encore celle du choix montré.
                if let Some(card) = &mut self.card {
                    let fix = &mut card.link.correction;
                    let current = record.as_ref().is_some_and(|r| {
                        fix.proposal.as_ref() == Some(&r.proposal.id) && !r.proposal.binding_changed(self.store.read(cx))
                            && belongs_to_selection(&r.proposal, fix.selection.as_ref(), fix.new_session)
                    });
                    if current && fix.review_from.is_none() {
                        fix.choosing = false;
                        fix.focus = true;
                        fix.message = None;
                    }
                }
                cx.notify();
            }
            FixAction::Details => {
                if let Some(card) = &mut self.card {
                    card.link.correction.details ^= true;
                }
                cx.notify();
            }
            FixAction::Discard => {
                if let Some(id) = record_id {
                    PrCorrections::global(cx).update(cx, |c, cx| {
                        if c.discard(&id) { cx.notify(); }
                    });
                }
                if let Some(card) = &mut self.card {
                    let fix = &mut card.link.correction;
                    if fix.reading() { fix.sources = SourceState::Unread; }
                    fix.attempt = None;
                    fix.proposal = None;
                    fix.editor = None;
                    fix.choosing = false;
                    fix.focus = true;
                    fix.details = false;
                    fix.review_from = None;
                    fix.message = Some((
                        tr("Request discarded. Nothing was sent.", "Demande abandonnée. Rien n’a été envoyé.").into(),
                        false,
                    ));
                }
                cx.notify();
            }
            FixAction::Reconcile(id) => {
                // Le reçu vient du harness. La fiche en cache suffit à en borner la portée.
                if let Some(key) = current.or_else(|| record.map(|r| r.proposal.key)) {
                    let store = self.store.clone();
                    PrCorrections::global(cx).update(cx, |c, cx| {
                        if c.ledger.uncertain_for(&key).any(|r| r.proposal.id == id) {
                            c.reconcile(&id, &store, cx);
                        }
                    });
                }
                cx.notify();
            }
            FixAction::Follow => {
                if let Some(id) = record_id {
                    self.fix_follow(pr_index, id, cx);
                }
            }
        }
    }

    /// La demande de cette fiche pour la PR `pr_index` : celle en préparation, sinon la dernière
    /// connue pour cette tâche, cette PR et ce profil (retour sur la fiche, reconnexion).
    pub(super) fn fix_record(&self, pr_index: usize, cx: &mut App) -> Option<CorrectionRecord> {
        let card = self.card.as_ref()?;
        let mut resolution = card.link.resolution();
        let active = resolution.active.get_mut(pr_index)?;
        let pr = &active.pr;
        let profile = self.store.read(cx).draft_profile();
        let snapshot = active.snapshot.take()?;
        // La nouvelle CI se lit dans le suivi déjà en cours, sans attendre une relecture demandée.
        let watched = CiTarget::new(pr, &snapshot.account, &snapshot.head_sha).ok().map(|t| self.store.read(cx).ci_key(&t));
        let shown = active.fresh.then(|| snapshot.head_sha.clone());
        let current = CorrectionKey::new(snapshot.pr, &snapshot.account, &card.task_id, &profile, DEVICE, &snapshot.head_sha)?;
        let corrections = PrCorrections::global(cx);
        let ledger = &corrections.read(cx).ledger;
        card.link
            .correction
            .proposal
            .as_deref()
            .and_then(|id| ledger.record(id))
            .filter(|r| r.proposal.key.task_id == card.task_id && r.proposal.key.pr.same(pr) && r.proposal.key.profile == profile)
            // Une demande refusée se relit aussi sur une fiche rouverte : rien ne disparaît sans le dire.
            .or_else(|| ledger.latest_for(&card.task_id, pr, &profile))
            .filter(|r| r.proposal.key.same_scope(&current))
            .cloned()
            .map(|r| r.with_remote(watched.as_deref().and_then(|key| self.store.read(cx).ci_history(key)), shown.as_deref()))
    }

    /// Une correction de `pr` attend son départ ou part : relire la PR d'office la périmerait.
    pub(super) fn correction_leaving(&self, pr: &inser_core::session_panel::pr_link::PrRef, cx: &mut Context<Self>) -> bool {
        let Some(card) = &self.card else { return false };
        let profile = self.store.read(cx).draft_profile();
        PrCorrections::global(cx)
            .read(cx)
            .ledger
            .latest_for(&card.task_id, pr, &profile)
            .is_some_and(|r| matches!(r.stage, Stage::Prefilled { .. } | Stage::Admitting))
    }

    /// Le champ de l'intention naît au rendu (il lui faut la fenêtre), seulement à l'étape de
    /// relecture : surface ouverte, demande gardée, ni retour au choix, ni PR déplacée, ni report
    /// à relire. Chaque frappe remplace l'intention de la proposition au registre, jamais ses
    /// pièces ni un brouillon du fil : revenir au choix ou fermer la surface ne perd rien.
    pub(super) fn ensure_correction_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        // La surface du rendu précédent ne vaut plus : `correction_rows` la repose s'il y a lieu.
        card.link.correction_surface.clear();
        let fix = &mut card.link.correction;
        if !fix.open || fix.choosing || fix.moved.is_some() || fix.review_from.is_some() {
            fix.editor = None;
            return;
        }
        let Some(id) = fix.proposal.clone() else { return };
        if fix.editor.as_ref().is_some_and(|(shown, ..)| *shown == id) {
            return;
        }
        let corrections = PrCorrections::global(cx);
        let Some(text) = corrections
            .read(cx)
            .ledger
            .record(&id)
            .filter(|r| matches!(r.stage, Stage::Prepared | Stage::Refused { .. }))
            .map(|r| r.proposal.intent().to_string())
        else {
            return;
        };
        let input = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).auto_grow(3, 10);
            state.set_value(text, window, cx);
            state
        });
        let edited = id.clone();
        let events = cx.subscribe_in(&input, window, move |_, input, e: &InputEvent, _, cx| {
            if let InputEvent::Change = e {
                let text = input.read(cx).value().to_string();
                PrCorrections::global(cx).update(cx, |c, _| c.ledger.edit_intent(&edited, &text));
            }
        });
        let Some(card) = &mut self.card else { return };
        card.link.correction.editor = Some((id, input, events));
    }

    /// Les lignes de la section pour la PR `pr_index`, d'après l'état de la carte.
    pub(super) fn fix_view_lines(&mut self, pr_index: usize, readable: bool, cx: &mut Context<Self>) -> Vec<FixLine> {
        let current = self.fix_key_now(pr_index, cx).map(|(_, k)| k);
        let can_read = readable && current.is_some() && self.fix_readable(cx).is_some();
        let record = self.fix_record(pr_index, cx);
        let moved = self.fix_moved(pr_index, cx);
        // Une revalidation confirmée se poursuit sans la fiche : rouverte, celle-ci l'attend aussi.
        let in_flight = record.as_ref().is_some_and(|r| PrCorrections::global(cx).read(cx).checking(&r.proposal.id));
        let Some(card) = &self.card else { return Vec::new() };
        if card.remote || current.is_none() && record.is_none() {
            return Vec::new();
        }
        let pr = card.link.resolution().active.get(pr_index).map(|active| active.pr.label());
        let fix = &card.link.correction;
        let visible = fix.key.is_none() || current.as_ref() == fix.key.as_ref() || moved.is_some();
        let admitted = visible && fix.accepted().is_some();
        let candidates = admitted.then(|| fix.candidates()).flatten();
        // Un message d'avant le déplacement ne vaut plus : l'état périmé est la seule explication.
        let message = fix.message.clone().filter(|_| visible && (moved.is_none() || fix.moved.is_some()));
        // Une autre confirmation peut être devenue la dernière de la fiche.
        // Chaque rapprochement garde sa propre référence, même après réouverture.
        let mut lines = Vec::new();
        if let Some(key) = current.as_ref().or_else(|| record.as_ref().map(|r| &r.proposal.key)) {
            let corrections = PrCorrections::global(cx);
            for r in corrections.read(cx).ledger.uncertain_for(key) {
                let id = &r.proposal.id;
                if record.as_ref().is_none_or(|shown| shown.proposal.id != *id) {
                    lines.push(FixLine { alarming: true, ..line(format!("agents-sp-fix-{pr_index}-stage-{id}"),
                        FixRole::Status, stage_label(r), None) });
                }
                lines.push(line(format!("agents-sp-fix-{pr_index}-reconcile-{id}"), FixRole::Button,
                    tr_format!("Check the thread · {id}", "Vérifier le fil · {id}"), Some(FixAction::Reconcile(id.clone()))));
            }
        }
        // Une admission durable peut encore attendre une relecture ou un reçu.
        let record = record.filter(|r| {
            if matches!(r.stage, Stage::Admitted { .. })
                && let Some(q) = self.store.read(cx).queues.get(&card.task_id)
                && let Some(m) = q.items.iter().find(|m| m.correction.as_ref().is_some_and(|c| c.id == r.proposal.id))
                && let Some(notice) = queued_notice(m)
            {
                lines.push(FixLine { alarming: true, ..line(format!("agents-sp-fix-{pr_index}-stage"),
                    FixRole::Status, notice, None) });
                return false;
            }
            true
        });
        lines.extend(fix_lines(
            pr_index,
            &FixView {
                open: fix.open && visible,
                reading: fix.reading(),
                blocked: !self.fix_usable(current.as_ref(), cx),
                needs_reread: fix.needs_reread(),
                pending: if admitted { &fix.pending } else { &[] },
                checking: fix.attempt.is_some() || in_flight,
                can_read,
                candidates: candidates.as_ref().filter(|_| fix.open && visible),
                selection: fix.selection.as_ref(),
                new_session: fix.new_session,
                history_only: record.as_ref().is_some_and(|r| fix.proposal.as_ref() != Some(&r.proposal.id)),
                record: record.as_ref().filter(|r| (fix.open && visible) || r.stage != Stage::Prepared),
                message: message.as_ref().map(|(t, a)| (t.as_str(), *a)),
                head: fix.key.as_ref().map(|k| k.head_sha.as_str()),
                pr: pr.as_deref(),
                moved: moved.as_ref().map(|(from, to)| (from.as_str(), to.as_deref())),
                refreshing: fix.refreshing.is_some() && card.link.reading,
                unsynced: card.link.save_error.is_some() && current.as_ref().is_some_and(|key| {
                    card.link.saved.as_ref().and_then(|r| r.as_ref().ok()).and_then(|s| s.cached(&key.pr))
                        .is_none_or(|s| head_replaced(&key.head_sha, &s.head_sha))
                }),
                review: fix.review_from.is_some(),
                binding_changed: record.as_ref().is_some_and(|r| r.proposal.binding_changed(self.store.read(cx))),
                gone: &fix.gone,
                choosing: fix.choosing,
                details: fix.details,
            },
        ));
        lines
    }

}

mod surface;
pub(super) use surface::Surface;

#[cfg(test)]
mod tests;
