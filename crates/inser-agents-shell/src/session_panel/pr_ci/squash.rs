//! US17 · T085 · « Fusionner sur GitHub » dans la fiche de session, séparé d'« Appliquer au
//! projet ». Les lignes montrent le récapitulatif consenti (PR, compte, cible et base, tête,
//! nombre de commits réunis en un seul, voie directe ou file, révision des règles, message relu),
//! les touches, puis l'issue : fusionnée (commit, branche source gardée), en file (position,
//! résultat différé), en attente, à vérifier, refusée (motifs) ou non appliquée. Seule une
//! fusion confirmée par relecture dit « fusionnée ». Les textes de la forge sont des données.
//!
//! Les actions appartiennent à une seule lecture et à une seule fenêtre.

use std::rc::Rc;

use inser_agents::review::panel::squash::{Divergence, HeadCheck, HeadState, HeadWait, MergeAction, SquashIntent, Stage};
use inser_agents::zone::{LocalZone, Zone, to_local};
use inser_core::session_panel::forge::ForgeKind;
use inser_core::session_panel::pr_ci::squash::{Block, ForgeView, SendPhase, SquashConsent, SquashPath, SquashResult, Unproven};

use super::*;

mod dialog;
pub(in crate::session_panel) use dialog::SquashDialog;

/// Ce qu'une ligne active déclenche.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SquashUiAction {
    /// Ouvre l'aperçu de la fusion (lecture complète de la forge).
    Review,
    /// Confirme le squash du récapitulatif montré.
    Confirm,
    /// Abandonne le récapitulatif ; rien n'est envoyé.
    Cancel,
    /// Relit la PR (issue en attente, en file ou à vérifier).
    Reread,
}

/// Une ligne de la section, telle que rendue : identifiant, rôle, libellé et action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SquashLine {
    pub id: String,
    pub role: CiRole,
    pub label: String,
    pub tone: CiTone,
    pub action: Option<SquashUiAction>,
}

fn line(id: String, role: CiRole, label: String, tone: CiTone) -> SquashLine {
    SquashLine {
        id,
        role,
        label,
        tone,
        action: None,
    }
}

fn button(id: String, label: String, action: SquashUiAction) -> SquashLine {
    SquashLine {
        id,
        role: CiRole::Button,
        label,
        tone: CiTone::Soft,
        action: Some(action),
    }
}

// ---------- libellés (logique pure) ----------

/// Le nom de l'action.
pub fn action_label(action: MergeAction) -> &'static str {
    match action {
        MergeAction::ApplyToProject => tr("Apply to project", "Appliquer au projet"),
        MergeAction::MergeOnGitHub => tr("Merge on GitHub", "Fusionner sur GitHub"),
    }
}

/// Ce que fait l'action, pour lever toute confusion entre effet local et effet distant.
pub fn action_effect(action: MergeAction) -> &'static str {
    match action {
        MergeAction::ApplyToProject => tr(
            "Copies the session changes into the project folder. Nothing changes on GitHub.",
            "Copie les changements de la session dans le dossier du projet. Rien ne change sur GitHub.",
        ),
        MergeAction::MergeOnGitHub => tr(
            "Squashes the pull request into one commit on its target branch on GitHub. The source branch is kept.",
            "Réunit la pull request en un seul commit sur sa branche cible, sur GitHub. La branche source est gardée.",
        ),
    }
}

/// La touche d'une action du récapitulatif : Entrée confirme, Échap abandonne, R relit.
pub fn key_action(key: &str, stage: Option<&Stage>) -> Option<SquashUiAction> {
    let locked = matches!(stage, Some(Stage::Sending)) || matches!(stage, Some(Stage::Settled(r)) if r.unsettled());
    match (key, stage) {
        ("enter", Some(Stage::Previewed)) => Some(SquashUiAction::Confirm),
        ("escape", Some(Stage::Previewed)) => Some(SquashUiAction::Cancel),
        ("r", Some(Stage::Settled(r))) if r.unsettled() => Some(SquashUiAction::Reread),
        ("r", _) if !locked => Some(SquashUiAction::Review),
        _ => None,
    }
}

fn revision(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

fn path_label(path: SquashPath) -> &'static str {
    match path {
        SquashPath::Direct => tr(
            "Direct merge after checking the head and target again",
            "Fusion directe après relecture de la tête et de la cible",
        ),
        SquashPath::Queue => tr(
            "Required merge queue · GitHub merges later, squash on this head only",
            "File de fusion obligatoire · GitHub fusionnera plus tard, en squash de cette tête seulement",
        ),
    }
}

/// L'heure locale d'une lecture, « 14:05 ».
pub fn read_clock(at_ms: i64) -> String {
    clock_in(at_ms, &LocalZone)
}

fn clock_in(at_ms: i64, zone: &dyn Zone) -> String {
    to_local(zone, at_ms).format("%H:%M").to_string()
}

/// Les règles relues, nommées par leur branche et l'heure de la lecture. Leur révision
/// technique (`gh:…`) reste dans le consentement et l'infobulle, pas dans le texte. `no_rules` :
/// l'offre du dépôt n'en permet aucune.
pub fn rules_read_label(base_ref: &str, no_rules: bool, read_at_ms: i64, zone: &dyn Zone) -> String {
    let at = clock_in(read_at_ms, zone);
    if no_rules {
        return tr_format!(
            "No rule can protect branch {base_ref}: the GitHub plan of this private repository has none (read at {at})",
            "Aucune règle ne peut protéger la branche {base_ref} : l’offre GitHub de ce dépôt privé n’en a pas (lu à {at})"
        );
    }
    tr_format!(
        "Rules of branch {base_ref} read at {at}",
        "Règles de la branche {base_ref} lues à {at}"
    )
}

/// Ce que le récapitulatif dit des contrôles et des workflows sans bloquer, à lire avant de confirmer : clé, phrase, et
/// si elle se teinte en avertissement.
pub fn notice_labels(consent: &SquashConsent) -> Vec<(&'static str, String, bool)> {
    let said = consent.said();
    let files: Vec<&str> = said.iter().filter_map(|u| if let Unproven::IdleWorkflow(file) = u { Some(file.as_str()) } else { None }).collect();
    let mut out = Vec::new();
    if said.contains(&Unproven::NoCi) {
        out.push(("no-ci", tr("No checks run on this repository: nothing has verified this code.", "Aucun contrôle ne tourne sur ce dépôt : rien n’a vérifié ce code.").into(), false));
    }
    if !files.is_empty() {
        let files = files.join(", ");
        out.push(("idle-workflows", tr_format!(
            "Failed to start: {files}. GitHub ran none of its jobs, and no rule requires it.",
            "N’a pas démarré : {files}. GitHub n’a lancé aucune de ses tâches, et aucune règle ne l’exige."
        ), true));
    }
    if said.contains(&Unproven::WorkflowsUnread) {
        out.push(("workflows-unread", tr(
            "Inser could not read every workflow run of this revision: one that failed to start would not show.",
            "Inser n’a pas pu lire toutes les exécutions de workflow de cette révision : une panne au démarrage ne se verrait pas.",
        ).into(), true));
    }
    out
}

/// L'offre GitHub de ce dépôt n'a pas de règles de branche, et le récapitulatif le dit.
pub fn no_rules(consent: &SquashConsent) -> bool {
    consent.said().contains(&Unproven::PlanWithoutRules)
}

// ---------- US66 · la tête relue pendant le récapitulatif (logique pure) ----------

/// Le geste qui demande de relire la tête.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadGesture {
    /// La fenêtre reprend le focus.
    Focus,
    /// « Relire la tête ».
    Button,
}

/// L'attente expliquée après un « Relire la tête » retenu : son motif et l'heure murale à
/// partir de laquelle une relecture est possible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadNotice {
    Pace { at_ms: i64 },
    Quota { at_ms: i64 },
}

/// L'attente `wait` constatée à `now` (horloge monotone) et `now_ms` (heure murale), à dire ;
/// `None` : rien à dire (relecture en vol, ou divergence déjà montrée).
pub fn head_notice(wait: HeadWait, now: std::time::Instant, now_ms: i64) -> Option<HeadNotice> {
    let wall = |at: std::time::Instant| now_ms.saturating_add(i64::try_from(at.saturating_duration_since(now).as_millis()).unwrap_or(i64::MAX));
    match wait {
        HeadWait::Pace(at) => Some(HeadNotice::Pace { at_ms: wall(at) }),
        HeadWait::Quota(at) => Some(HeadNotice::Quota { at_ms: wall(at) }),
        HeadWait::InFlight | HeadWait::Stale => None,
    }
}

fn seconds_in(at_ms: i64, zone: &dyn Zone) -> String {
    to_local(zone, at_ms).format("%H:%M:%S").to_string()
}

/// Ce que dit la ligne fixe du récapitulatif sur la tête : l'état établi, ou la relecture en vol.
pub fn head_status(check: &HeadCheck, zone: &dyn Zone) -> String {
    let head = short(check.summarized_head());
    match check.state() {
        HeadState::Stale(Divergence::Head { summarized, current }) => tr_format!(
            "Out of date · the branch head changed since this summary ({} → {}). Nothing was sent.",
            "Périmé · la tête de la branche a changé depuis ce récapitulatif ({} → {}). Rien n’est parti.",
            short(summarized),
            short(current)
        ),
        HeadState::Stale(Divergence::Pull) => tr(
            "Out of date · the pull request changed since this summary (state or branches). Nothing was sent.",
            "Périmé · la pull request a changé depuis ce récapitulatif (état ou branches). Rien n’est parti.",
        )
        .into(),
        _ if check.in_flight() => tr("Checking the branch head on GitHub…", "Relecture de la tête sur GitHub…").into(),
        HeadState::Unverified { reason } => tr_format!(
            "Not verified · {reason} · the head is checked again before sending",
            "Non vérifié · {reason} · la tête est relue avant l’envoi"
        ),
        HeadState::Verified { at_ms } => {
            let at = seconds_in(*at_ms, zone);
            tr_format!("Head {head} · unchanged at {at}", "Tête {head} · inchangée à {at}")
        }
        HeadState::AsSummarized => tr_format!("Head {head} · read for this summary", "Tête {head} · lue pour ce récapitulatif"),
    }
}

/// L'attente expliquée.
pub fn head_notice_text(notice: HeadNotice, zone: &dyn Zone) -> String {
    match notice {
        HeadNotice::Pace { at_ms } => {
            let at = seconds_in(at_ms, zone);
            tr_format!(
                "At least 30 s between two checks · next one possible from {at}",
                "Au moins 30 s entre deux relectures · la prochaine est possible à partir de {at}"
            )
        }
        HeadNotice::Quota { at_ms } => {
            let at = seconds_in(at_ms, zone);
            tr_format!(
                "GitHub asked to wait · next check possible from {at}",
                "GitHub demande d’attendre · prochaine relecture possible à partir de {at}"
            )
        }
    }
}

/// « Relire la tête ».
pub fn check_head_label() -> &'static str {
    tr("Check the branch again", "Relire la tête")
}

/// Une lecture ou une confirmation en cours. Pendant une confirmation, la phase dit ce qui est
/// parti : rien, la demande, puis l'acceptation de GitHub, jamais « fusionnée » avant la relecture.
/// Aucune touche : ni confirmation, ni nouvel aperçu tant que la confirmation n'est pas rendue.
pub fn busy_lines(index: usize, action: Option<SquashUiAction>, phase: &SendPhase) -> Vec<SquashLine> {
    let id = |what: &str| format!("agents-sp-squash-{index}-{what}");
    let status = |label: String| line(id("busy"), CiRole::Status, label, CiTone::Muted);
    if action != Some(SquashUiAction::Confirm) {
        return vec![status(tr("Checking merge status…", "Vérification de la fusion…").into())];
    }
    match phase {
        SendPhase::Checking => vec![status(
            tr(
                "Checking the pull request again before sending · nothing sent yet",
                "Relecture de la pull request avant l’envoi · rien n’est encore parti",
            )
            .into(),
        )],
        SendPhase::Sending => vec![status(
            tr(
                "Last check, then sending the squash to GitHub… · not done yet",
                "Dernière vérification puis envoi du squash à GitHub… · pas encore fait",
            )
            .into(),
        )],
        SendPhase::Accepted { commit } => vec![
            line(
                id("busy"),
                CiRole::Status,
                match commit {
                    Some(commit) => tr_format!(
                        "GitHub accepted the merge as {} · confirming by reading it again",
                        "GitHub a accepté la fusion en {} · confirmation par relecture en cours",
                        revision(commit)
                    ),
                    None => tr(
                        "GitHub accepted the merge · confirming by reading it again",
                        "GitHub a accepté la fusion · confirmation par relecture en cours",
                    )
                    .into(),
                },
                CiTone::Soft,
            ),
            line(
                id("busy-note"),
                CiRole::Label,
                tr(
                    "Not confirmed yet · do not merge again",
                    "Pas encore confirmée · ne relance pas la fusion",
                )
                .into(),
                CiTone::Muted,
            ),
        ],
    }
}

/// L'état de la PR à montrer à la place de sa dernière lecture : la fusion acceptée par GitHub
/// pendant sa confirmation, puis fusionnée une fois la relecture faite. `None` : la lecture.
pub fn squash_chip(phase: Option<&SendPhase>, result: Option<&SquashResult>) -> Option<&'static str> {
    if result.is_some_and(SquashResult::merged) {
        return Some(tr("merged", "fusionnée"));
    }
    matches!(phase, Some(SendPhase::Accepted { .. })).then(|| tr("merge accepted · confirming", "fusion acceptée · confirmation"))
}

/// Le récapitulatif consenti.
pub fn summary_lines(index: usize, consent: &SquashConsent, read_at_ms: i64) -> Vec<SquashLine> {
    let id = |what: &str| format!("agents-sp-squash-{index}-{what}");
    let scope = &consent.scope;
    let mut out = vec![
        line(
            id("title"),
            CiRole::Status,
            tr(
                "Merge on GitHub · squash · review before confirming",
                "Fusionner sur GitHub · squash · relis avant de confirmer",
            )
            .into(),
            CiTone::Soft,
        ),
        line(
            id("effect"),
            CiRole::Label,
            action_effect(MergeAction::MergeOnGitHub).into(),
            CiTone::Muted,
        ),
        line(
            id("pr"),
            CiRole::Label,
            tr_format!(
                "{} on {} · as {}",
                "{} sur {} · avec {}",
                scope.pr.label(),
                scope.pr.host,
                scope.account
            ),
            CiTone::Soft,
        ),
        line(
            id("revisions"),
            CiRole::Label,
            tr_format!(
                "Target {} at {} · head {} of {} · {} commits become 1",
                "Cible {} à {} · tête {} de {} · {} commits deviennent 1",
                consent.base_ref,
                revision(&consent.base_sha),
                revision(&consent.head_sha),
                consent.head_ref,
                consent.commits
            ),
            CiTone::Soft,
        ),
        line(id("path"), CiRole::Label, if consent.adds_merge { two_commits() } else { path_label(consent.path) }.into(), CiTone::Soft),
        line(
            id("rules"),
            CiRole::Label,
            tr_format!(
                "{} · squash only · no administrator bypass · no branch deleted",
                "{} · squash seulement · aucun contournement administrateur · aucune branche supprimée",
                rules_read_label(&consent.base_ref, no_rules(consent), read_at_ms, &LocalZone)
            ),
            CiTone::Muted,
        ),
        line(
            id("message-title"),
            CiRole::Label,
            if consent.message.configurable {
                tr_format!(
                    "Squash title (reviewed): {}",
                    "Titre du squash (relu) : {}",
                    consent.message.title
                )
            } else {
                tr_format!(
                    "Squash title (set by GitHub): {}",
                    "Titre du squash (fixé par GitHub) : {}",
                    consent.message.title
                )
            },
            CiTone::Soft,
        ),
    ];
    out.extend(notice_labels(consent).into_iter().map(|(key, text, _)| line(id(key), CiRole::Label, text, CiTone::Soft)));
    if !consent.message.body.is_empty() {
        out.push(line(
            id("message-body"),
            CiRole::Label,
            consent.message.body.clone(),
            CiTone::Muted,
        ));
    }
    out.push(line(
        id("keys"),
        CiRole::Label,
        tr(
            "Tab to the button, then Enter or Space · nothing is sent before confirmation",
            "Tab jusqu’au bouton, puis Entrée ou Espace · rien ne part avant la confirmation",
        )
        .into(),
        CiTone::Muted,
    ));
    out.push(button(
        id("confirm"),
        tr("Confirm squash on GitHub", "Confirmer le squash sur GitHub").into(),
        SquashUiAction::Confirm,
    ));
    out.push(button(
        id("cancel"),
        tr("Cancel · nothing is sent", "Abandonner · rien n’est envoyé").into(),
        SquashUiAction::Cancel,
    ));
    out
}

/// Les motifs d'un arrêt : aucune autre stratégie n'est tentée.
pub fn block_lines(index: usize, blocks: &[Block]) -> Vec<SquashLine> {
    let id = |what: String| format!("agents-sp-squash-{index}-{what}");
    if let [Block::Stack(why)] = blocks {
        return vec![line(
            id("stack".into()),
            CiRole::Status,
            tr_format!("Merge stopped · {why}", "Fusion arrêtée · {why}"),
            CiTone::Muted,
        )];
    }
    let mut out = vec![line(
        id("stopped".into()),
        CiRole::Status,
        tr(
            "Merge stopped · no other method is tried",
            "Fusion arrêtée · aucune autre méthode n’est tentée",
        )
        .into(),
        CiTone::Danger,
    )];
    for (n, block) in blocks.iter().enumerate() {
        out.push(line(
            id(format!("why-{n}")),
            CiRole::Label,
            block.text(),
            CiTone::Danger,
        ));
    }
    out
}

/// Ce qui permet de sortir d'un arrêt quand la PR a changé depuis la lecture du lien : un nouveau
/// récapitulatif, qui relit d'abord ce lien ([`SessionPanelView::squash_review_after_link`]).
pub fn recovery_lines(index: usize, blocks: &[Block]) -> Vec<SquashLine> {
    if !blocks.iter().any(|b| matches!(b, Block::LinkHeadMoved { .. })) {
        return Vec::new();
    }
    vec![button(format!("agents-sp-squash-{index}-review"), review_again().into(), SquashUiAction::Review)]
}

/// GitLab ajoute son commit de fusion par-dessus le squash, selon la méthode du projet.
pub fn two_commits() -> &'static str {
    tr("This project will add two commits: the squash and the merge.", "Ce projet ajoutera deux commits : le squash et la fusion.")
}

/// Un nouveau récapitulatif, après un refus, une échéance ou une tête dépassée.
fn review_again() -> &'static str {
    tr("Review a new summary", "Relire un nouveau récapitulatif")
}

/// L'issue d'une confirmation ou d'une relecture. Seule `Merged` dit « fusionnée ».
pub fn result_lines(index: usize, result: &SquashResult) -> Vec<SquashLine> {
    let id = |what: &str| format!("agents-sp-squash-{index}-{what}");
    let reread = || {
        button(
            id("reread"),
            tr("Read the pull request again", "Relire la pull request").into(),
            SquashUiAction::Reread,
        )
    };
    match result {
        SquashResult::Merged(receipt) => vec![
            line(
                id("result"),
                CiRole::Status,
                match &receipt.merge_commit {
                    Some(merge) => tr_format!(
                        "Merged on GitHub · squash {} and merge {} on {}",
                        "Fusionnée sur GitHub · squash {} et fusion {} sur {}",
                        revision(&receipt.merged_commit),
                        revision(merge),
                        receipt.base_ref
                    ),
                    None => tr_format!(
                        "Merged on GitHub as {} · one commit on {}",
                        "Fusionnée sur GitHub en {} · un commit sur {}",
                        revision(&receipt.merged_commit),
                        receipt.base_ref
                    ),
                },
                CiTone::Soft,
            ),
            line(
                id("source"),
                CiRole::Label,
                if receipt.source_kept {
                    tr_format!("Source branch {} kept", "Branche source {} gardée", receipt.source_ref)
                } else {
                    tr_format!(
                        "Source branch {} not found when read again · Inser deleted nothing",
                        "Branche source {} absente à la relecture · Inser n’a rien supprimé",
                        receipt.source_ref
                    )
                },
                CiTone::Muted,
            ),
        ],
        SquashResult::Queued { position, head_sha, .. } => vec![
            line(
                id("result"),
                CiRole::Status,
                match position {
                    Some(p) => tr_format!(
                        "In the merge queue · position {p} · head {} · the result comes later",
                        "Dans la file de fusion · position {p} · tête {} · le résultat viendra plus tard",
                        short(head_sha)
                    ),
                    None => tr_format!(
                        "In the merge queue · head {} · the result comes later",
                        "Dans la file de fusion · tête {} · le résultat viendra plus tard",
                        short(head_sha)
                    ),
                },
                CiTone::Soft,
            ),
            reread(),
        ],
        SquashResult::Pending { reason } => vec![
            line(
                id("result"),
                CiRole::Status,
                tr(
                    "Waiting for GitHub to confirm · not done yet",
                    "En attente de la confirmation de GitHub · pas encore fait",
                )
                .into(),
                CiTone::Soft,
            ),
            line(id("reason"), CiRole::Label, reason.clone(), CiTone::Muted),
            reread(),
        ],
        SquashResult::ToVerify { reason } => vec![
            line(
                id("result"),
                CiRole::Status,
                tr(
                    "Outcome unknown · read the pull request again before any other action",
                    "Issue inconnue · relis la pull request avant toute autre action",
                )
                .into(),
                CiTone::Danger,
            ),
            line(id("reason"), CiRole::Label, reason.clone(), CiTone::Muted),
            reread(),
        ],
        SquashResult::Refused(blocks) => block_lines(index, blocks),
        SquashResult::NotApplied => vec![line(
            id("result"),
            CiRole::Status,
            tr(
                "Read again: GitHub did not apply the request. Review a new summary to try again.",
                "Relue : GitHub n’a pas appliqué la demande. Relis un nouveau récapitulatif pour réessayer.",
            )
            .into(),
            CiTone::Soft,
        )],
    }
}

/// Les lignes d'une intention ; sans intention, l'entrée « Fusionner sur GitHub ».
pub fn squash_lines(index: usize, intent: Option<&SquashIntent>) -> Vec<SquashLine> {
    let id = |what: &str| format!("agents-sp-squash-{index}-{what}");
    match intent.map(|i| &i.stage) {
        None => vec![
            button(id("review"), entry_label().into(), SquashUiAction::Review),
            line(
                id("effect"),
                CiRole::Label,
                action_effect(MergeAction::MergeOnGitHub).into(),
                CiTone::Muted,
            ),
        ],
        Some(Stage::Previewed) => {
            let intent = intent.expect("intention");
            summary_lines(index, &intent.consent, intent.updated_at_ms)
        }
        Some(Stage::Sending) => vec![line(
            id("result"),
            CiRole::Status,
            tr(
                "Sending the squash to GitHub… · not done yet",
                "Envoi du squash à GitHub… · pas encore fait",
            )
            .into(),
            CiTone::Soft,
        )],
        Some(Stage::Settled(result)) => {
            let mut out = result_lines(index, result);
            if !result.unsettled() && !result.merged() {
                out.push(button(
                    id("review"),
                    review_again().into(),
                    SquashUiAction::Review,
                ));
            }
            out
        }
    }
}

// ---------- rendu ----------

/// Le libellé de l'entrée « Fusionner sur GitHub » (son nom accessible).
fn entry_label() -> &'static str {
    // Le nom accessible commence par le libellé visible (« Préparer le squash… ») : un lecteur
    // d'écran ou une commande vocale retrouve le bouton par ce qu'il voit.
    tr("Review squash… — merge on GitHub after review", "Préparer le squash… — fusionner sur GitHub après relecture")
}

/// Le texte montré par le bouton d'aperçu de libellé `label` (son nom accessible) : l'entrée
/// garde son texte court, toute reprise (« Relire un nouveau récapitulatif ») montre son nom.
fn visible_label(label: &str) -> SharedString {
    if label == entry_label() {
        tr("Review squash…", "Préparer le squash…").into()
    } else {
        SharedString::from(label.to_owned())
    }
}

/// Ce que déclenche l'activation d'une ligne.
type OnAction = Rc<dyn Fn(SquashUiAction, &mut App)>;

/// Les lignes rendues : un bouton accessible (clavier : Tab puis Entrée ou Espace) par action,
/// une note lue comme état ou texte sinon.
pub fn render_squash_lines(
    lines: Vec<SquashLine>,
    on_action: OnAction,
    cx: &App,
) -> Vec<AnyElement> {
    lines
        .into_iter()
        .map(|l| render_squash_line(l, on_action.clone(), cx))
        .collect()
}

fn render_squash_line(l: SquashLine, on_action: OnAction, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let color = match l.tone {
        CiTone::Soft => t.fg_soft,
        CiTone::Muted => t.fg_muted,
        CiTone::Danger => t.danger,
    };
    match l.action {
        Some(action) => {
            let label: SharedString = l.label.into();
            if action == SquashUiAction::Review && l.id.ends_with("-review") {
                let tip = SharedString::from(action_effect(MergeAction::MergeOnGitHub));
                let text = visible_label(&label);
                return gpui_kit::base::Button::new(SharedString::from(l.id))
                    .accessibility_label(label)
                    .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(6.0))
                    .h(px(30.0))
                    .rounded(px(5.0))
                    .text_color(t.fg_soft)
                    .cursor_pointer()
                    .hover(move |d| d.bg(t.chrome_hover))
                    .child(icon(Lucide::GitMerge, cx))
                    .child(div().min_w_0().flex_1().truncate().child(text))
                    .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
                    .on_click(move |_, _, cx| on_action(action, cx))
                    .into_any_element();
            }
            gpui_kit::base::Button::new(SharedString::from(l.id))
                .accessibility_label(label.clone())
                .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                .flex()
                .items_center()
                .gap(px(5.0))
                .px(px(6.0))
                .py(px(3.0))
                .rounded(px(5.0))
                .text_role(typography::CAPTION, cx)
                .text_color(color)
                .cursor_pointer()
                .hover(move |d| d.bg(t.chrome_hover))
                .on_click(move |_, _, cx| on_action(action, cx))
                .child(div().min_w_0().flex_1().child(label))
                .into_any_element()
        }
        None => ci_note(
            l.id,
            match l.role {
                CiRole::Status => gpui_kit::Role::Status,
                _ => gpui_kit::Role::Label,
            },
            l.label,
            color,
            cx,
        ),
    }
}

use inser_agents::review::panel::squash::journal::Journal;
use inser_core::session_panel::pr_link::ForgeObservation;
use super::super::pr_link::observe_forge;
use inser_core::session_panel::pr_ci::squash::{self as protocol, ObservingForge, PhasedForge, SquashForge, SquashScope};
use std::sync::{Arc, Mutex};

#[derive(Clone, PartialEq, Eq)]
struct Frame {
    serial: u64,
    link: ActiveLink,
    step: u64,
}

pub(in crate::session_panel) struct SquashCard {
    frame: Frame,
    journal: Journal,
    forge: Arc<dyn SquashForge>,
    intent: Option<SquashIntent>,
    busy: bool,
    /// L'action en cours pendant `busy`, et la progression que son transport signale.
    action: Option<SquashUiAction>,
    phase: Arc<Mutex<SendPhase>>,
    blocks: Vec<Block>,
    reload: bool,
    /// Le lien vient d'être relu pour ouvrir un récapitulatif : il s'ouvre dès que le journal est
    /// relu, et une tête encore différente se dit au lieu de relire le lien en boucle.
    relinked: bool,
    /// US66 · La relecture de la tête du récapitulatif montré ; `None` hors récapitulatif.
    head: Option<HeadWatch>,
}

/// US66 · La relecture de la tête d'un récapitulatif précis (instant `step`, empreinte), et
/// l'attente expliquée après un « Relire la tête » retenu.
struct HeadWatch {
    step: u64,
    fingerprint: String,
    check: HeadCheck,
    notice: Option<HeadNotice>,
}

impl SquashCard {
    fn phase(&self) -> Option<SendPhase> {
        (self.busy && self.action == Some(SquashUiAction::Confirm))
            .then(|| self.phase.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    /// Le récapitulatif montré, s'il y en a un : un aperçu, aucune action en cours.
    fn preview(&self) -> Option<&SquashIntent> {
        self.intent.as_ref().filter(|i| !self.busy && !self.reload && i.stage == Stage::Previewed)
    }

    /// SP-A04 : une action est en cours (revue, relecture, envoi) ou un récapitulatif est montré.
    /// Sans colonne, seule cette fusion-là fait relire la carte gardée. Une liaison changée depuis
    /// (`serial` : celle d'aujourd'hui) a périmé l'action : sa réponse sera ignorée.
    pub(in crate::session_panel) fn engaged(&self, serial: u64) -> bool {
        self.frame.serial == serial && (self.busy || self.preview().is_some())
    }

    /// La relecture de tête du récapitulatif montré : neuve pour un nouveau récapitulatif,
    /// lâchée sans récapitulatif.
    fn follow_head(&mut self) {
        let Some((step, fingerprint, consent)) = self.preview().map(|i| (self.frame.step, i.consent.fingerprint.clone(), i.consent.clone())) else {
            self.head = None;
            return;
        };
        if self.head.as_ref().is_none_or(|h| h.step != step || h.fingerprint != fingerprint) {
            self.head = Some(HeadWatch { step, fingerprint, check: HeadCheck::new(&consent), notice: None });
        }
    }

    /// La relecture de tête de cet instant précis.
    fn head_of(&self, frame: &Frame) -> Option<&HeadWatch> {
        self.head.as_ref().filter(|h| self.frame == *frame && h.step == frame.step)
    }

    /// La tête relue n'interdit pas la confirmation (aucune divergence constatée).
    fn head_allows_confirm(&self) -> bool {
        self.head_of(&self.frame).is_none_or(|h| h.check.allows_confirm())
    }

    /// Le lien garde une tête que GitHub a déjà dite dépassée : un récapitulatif demandé
    /// maintenant serait refusé.
    fn outdated(&self) -> bool {
        let settled = self.intent.as_ref();
        let refused = match settled.and_then(SquashIntent::result) {
            Some(SquashResult::Refused(blocks)) => blocks.as_slice(),
            _ => &[],
        };
        let link_on = |head: &str| self.frame.link.snapshot.as_ref().is_some_and(|s| s.head_sha.eq_ignore_ascii_case(head));
        self.head_stale()
            || self.blocks.iter().chain(refused).any(|block| match block {
                Block::LinkHeadMoved { .. } => true,
                Block::HeadChanged { consented, .. } => link_on(consented),
                Block::Forge(protocol::ForgeRefusal::HeadMismatch) => settled.is_some_and(|i| link_on(&i.consent.head_sha)),
                _ => false,
            })
    }

    /// Une divergence de tête est constatée pour le récapitulatif montré.
    fn head_stale(&self) -> bool {
        self.head_of(&self.frame).is_some_and(|h| h.check.stale())
    }
}

/// Ce que la ligne fixe du récapitulatif montre de la tête relue.
struct HeadLine {
    status: String,
    notice: Option<String>,
    stale: bool,
    unverified: bool,
}

impl HeadWatch {
    fn line(&self) -> HeadLine {
        HeadLine {
            status: head_status(&self.check, &LocalZone),
            notice: self.notice.filter(|_| !self.check.stale()).map(|n| head_notice_text(n, &LocalZone)),
            stale: self.check.stale(),
            unverified: matches!(self.check.state(), HeadState::Unverified { .. }),
        }
    }

    #[cfg(test)]
    pub(super) fn check(&self) -> &HeadCheck {
        &self.check
    }
}

/// Lance `job` sur le runtime du cœur (les transports en ont besoin). Dans les tests de la
/// coquille, sans cœur, sur l'exécuteur de GPUI, dont l'horloge est simulée.
fn run_job<T: Send + 'static>(cx: &App, job: impl std::future::Future<Output = T> + Send + 'static) -> futures::future::LocalBoxFuture<'static, T> {
    use futures::FutureExt as _;
    let job = forge::keep(job);
    #[cfg(test)]
    if !cx.has_global::<CoreHandle>() {
        return cx.background_executor().spawn(job).boxed_local();
    }
    inser_ui::core::run(cx, move |_| job).boxed_local()
}

fn enabled(view: &SessionPanelView, cx: &App) -> bool {
    let store = view.store.read(cx);
    store.connected
        && store.read_only_service().is_none()
        && view.card.as_ref().is_some_and(|card| !card.link.busy() && !card.remote)
        && (protocol::recette_requested()
            // La fusion ne passe que par `gh` : seul un profil réel et connu, Kernel ou Bash, compte.
            || (AgentsStore::is_real_harness(cx) && known_profile(&store.draft_profile()))
            || forced_for_test(view))
}

/// Le profil est identifié : une fusion en suspens s'y retrouve après un redémarrage.
fn known_profile(profile: &str) -> bool {
    ["kernel-", "bash-"].iter().any(|kind| profile.starts_with(kind))
}

/// Les tests de la coquille ouvrent la fusion sur le harness simulé, transport double compris.
#[cfg(test)]
fn forced_for_test(view: &SessionPanelView) -> bool {
    view.squash_dialog.forced
}

#[cfg(not(test))]
fn forced_for_test(_: &SessionPanelView) -> bool {
    false
}

/// L'aperçu montré se confirme encore à `now_ms` : il appartient à la lecture du lien et n'a pas
/// atteint son échéance.
fn confirmable(preview: Option<&SquashIntent>, link: &ActiveLink, now_ms: i64) -> bool {
    preview.is_some_and(|i| matches_snapshot(link, &i.consent) && !i.expired(now_ms))
}

fn matches_snapshot(link: &ActiveLink, consent: &SquashConsent) -> bool {
    snapshot_blocks(link, consent).is_empty()
}

/// Pourquoi le récapitulatif n'appartient pas à la lecture en cours du lien ; vide : il lui
/// appartient. Un lien ancien, d'une autre PR ou sans lecture est un refus d'identité.
fn snapshot_blocks(link: &ActiveLink, consent: &SquashConsent) -> Vec<Block> {
    match link.snapshot.as_ref() {
        Some(s) if link.fresh && link.pr.same(&consent.scope.pr) && s.pr.same(&link.pr) => {
            protocol::summary_link_blocks(s, consent)
        }
        _ => vec![Block::ScopeChanged],
    }
}

/// Le refus d'un récapitulatif (`blocks`) rapproché de la lecture du lien : si la forge a été
/// lue (`observed`), les motifs du lien passent d'abord ([`protocol::observed_link_blocks`]),
/// pour qu'un refus de la forge ne masque pas une tête poussée depuis la lecture du lien.
fn denied_blocks(link: &ActiveLink, observed: Option<&ForgeView>, blocks: Vec<Block>) -> Vec<Block> {
    let Some(view) = observed else { return blocks };
    let first = match link.snapshot.as_ref() {
        Some(s) if link.fresh && s.pr.same(&link.pr) && link.pr.same(&view.pr) => protocol::observed_link_blocks(s, view),
        _ => vec![Block::ScopeChanged],
    };
    protocol::link_blocks_first(first, blocks)
}

// Valeur de passage, une par action, construite via `.map(Outcome::Read)` : la mettre en boîte alourdirait huit sites sans gain.
#[allow(clippy::large_enum_variant)]
enum Outcome {
    Read(Option<SquashIntent>),
    Denied(Vec<Block>),
    Failed(String),
}

impl SessionPanelView {
    // Une action appartient à un instant précis de la même fiche et de la même PR.
    // Un clic conservé par une autre fenêtre ou par un ancien résumé est caduc.
    fn squash_current(&self, frame: &Frame, cx: &App) -> bool {
        enabled(self, cx)
            && self.link_current(frame.serial, cx)
            && self.card.as_ref().is_some_and(|card| {
                card.link.resolution().active.contains(&frame.link)
                    && card
                        .squash
                        .get(&frame.link.pr.key())
                        .is_some_and(|entry| &entry.frame == frame)
            })
    }

    /// Un geste de l'utilisateur. Un récapitulatif demandé sur une tête dépassée relit d'abord le
    /// lien : un seul clic suffit.
    fn squash_action(&mut self, frame: &Frame, action: Option<SquashUiAction>, cx: &mut Context<Self>) {
        let outdated = action == Some(SquashUiAction::Review)
            && self.squash_current(frame, cx)
            && self.card.as_ref().and_then(|c| c.squash.get(&frame.link.pr.key())).is_some_and(|entry| !entry.busy && entry.outdated());
        if outdated {
            self.squash_review_after_link(&frame.link.pr, cx);
        } else {
            self.squash_run(frame, action, cx);
        }
    }

    /// Relit la PR liée, puis ouvre le récapitulatif sur la tête lue ([`SquashCard::relinked`]).
    fn squash_review_after_link(&mut self, pr: &inser_core::session_panel::pr_link::PrRef, cx: &mut Context<Self>) {
        self.read_links(cx);
        let serial = self.link_serial;
        if let Some(card) = &mut self.card {
            card.link.review_next = Some((serial, pr.key()));
        }
        cx.notify();
    }

    fn squash_run(&mut self, frame: &Frame, action: Option<SquashUiAction>, cx: &mut Context<Self>) {
        if !self.squash_current(frame, cx) {
            return;
        }
        // Un récapitulatif expiré (lu sur l'heure, comme au rendu) ne se confirme plus ; il se relit.
        let now = self.squash_dialog.now_ms();
        let key = frame.link.pr.key();
        let Some(card) = &mut self.card else { return };
        let Some(entry) = card.squash.get_mut(&key) else { return };
        if entry.busy {
            return;
        }
        let preview = entry.intent.as_ref().filter(|i| i.stage == Stage::Previewed);
        let expired = preview.is_some_and(|i| i.expired(now));
        match action {
            Some(SquashUiAction::Cancel) if preview.is_some() => {
                entry.frame.step += 1;
                entry.intent = None;
                entry.blocks.clear();
                cx.notify();
                return;
            }
            // US66 : une divergence constatée par la relecture de la tête refuse aussi la confirmation.
            Some(SquashUiAction::Confirm) if confirmable(preview, &frame.link, now) && !entry.reload && entry.head_allows_confirm() => {}
            Some(SquashUiAction::Review)
                if !entry.reload
                    && (expired
                        || entry
                            .intent
                            .as_ref()
                            .is_none_or(|i| !i.locked() && i.result().is_some_and(|r| !r.merged()))) => {}
            Some(SquashUiAction::Reread) if entry.reload || entry.intent.as_ref().is_some_and(SquashIntent::locked) => {
            }
            None if entry.frame.step == 0 => {}
            _ => return,
        }
        let preview_read = (action == Some(SquashUiAction::Review)).then(|| self.store.read(cx).pr_head_read(&card.task_id));
        let journal = entry.journal.clone();
        let shown = entry.intent.clone();
        let reopen = entry.reload;
        // Une confirmation montre ce qui est parti dès que le transport le sait : l'envoi, puis
        // l'acceptation de GitHub, avant la relecture qui seule dira « fusionnée ».
        let phase = Arc::new(Mutex::new(SendPhase::Checking));
        let (wake, mut woken) = futures::channel::mpsc::unbounded::<()>();
        let forge: Arc<dyn SquashForge> = if action == Some(SquashUiAction::Confirm) {
            let seen = phase.clone();
            Arc::new(PhasedForge::new(entry.forge.clone(), move |p| {
                *seen.lock().unwrap_or_else(|e| e.into_inner()) = p;
                let _ = wake.unbounded_send(());
            }))
        } else {
            drop(wake);
            entry.forge.clone()
        };
        let link = frame.link.clone();
        entry.phase = phase;
        entry.action = action;
        entry.busy = true;
        entry.frame.step += 1;
        entry.blocks.clear();
        let expected = entry.frame.clone();
        let needs_gate = matches!(action, Some(SquashUiAction::Review | SquashUiAction::Confirm)) && frame.link.pr.kind() == ForgeKind::GitHub;
        let gate = needs_gate.then(|| self.pr_stack_gate(&frame.link, cx).and_then(|(desk, stack, scope)| {
            self.stack_job(stack, move |stack| async move {
                inser_agents::review::pr_stack::squash_gate_fresh(desk.mutex(), &*stack, &scope, inser_agents::now_ms()).await
            }, cx)
        }));
        let job = |observations: Option<inser_core::Sink<ForgeObservation>>| async move {
            if let Some(gate) = gate {
                let Some(read) = gate else {
                    return Outcome::Denied(vec![Block::ScopeChanged]);
                };
                if let Err(blocks) = read.await {
                    let why = blocks.first().map(|b| b.text()).unwrap_or_else(||
                        tr("Check the stack again", "Vérifie à nouveau la pile").into()
                    );
                    return Outcome::Denied(vec![Block::Stack(why)]);
                }
            }
            // Le délai de l’accord inclut la relecture de la pile.
            let time = inser_agents::now_ms();
            match action {
                None => journal.reopen(time).map(Outcome::Read),
                Some(SquashUiAction::Review) => {
                    let Some(sink) = observations else { return Outcome::Denied(vec![Block::ScopeChanged]) };
                    let observing = ObservingForge::with_observations(forge, sink);
                    Ok(match journal.review(&observing, time).await {
                        Ok(i) => Outcome::Read(Some(i)),
                        Err(blocks) => Outcome::Denied(denied_blocks(&link, observing.last_view().as_ref(), blocks)),
                    })
                }
                Some(SquashUiAction::Reread) if reopen => journal.reopen(time).map(Outcome::Read),
                Some(SquashUiAction::Reread) => journal.reread(&*forge, time).await.map(|i| Outcome::Read(Some(i))),
                Some(SquashUiAction::Confirm) => match shown {
                    Some(i) => journal.send(&*forge, &i, time).await.map(|i| Outcome::Read(Some(i))),
                    None => Ok(Outcome::Denied(vec![Block::FingerprintMismatch])),
                },
                Some(SquashUiAction::Cancel) => Ok(Outcome::Read(None)),
            }
            .unwrap_or_else(Outcome::Failed)
        };
        use futures::FutureExt as _;
        let job = if let Some(scope) = preview_read {
            observe_forge(cx, self.store.clone(), scope, |cx, sink| run_job(cx, job(Some(sink)))).boxed_local()
        } else {
            run_job(cx, job(None))
        };
        // Le rendu suit chaque phase ; la boucle s'arrête quand le transport de l'action est rendu.
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while woken.next().await.is_some() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                if !view.squash_current(&expected, cx) {
                    return;
                }
                let Some(entry) = view.card.as_mut().and_then(|card| card.squash.get_mut(&key)) else {
                    return;
                };
                // La PR a changé depuis la lecture du lien : il se relit, puis le récapitulatif
                // s'ouvre sans autre geste. Une seule fois.
                let behind = action == Some(SquashUiAction::Review)
                    && !entry.relinked
                    && match &result {
                        Outcome::Read(Some(i)) => i.stage == Stage::Previewed && !matches_snapshot(&expected.link, &i.consent),
                        Outcome::Denied(blocks) => blocks.iter().any(|b| matches!(b, Block::LinkHeadMoved { .. } | Block::ScopeChanged)),
                        _ => false,
                    };
                if behind {
                    view.squash_review_after_link(&expected.link.pr, cx);
                    return;
                }
                entry.busy = false;
                entry.action = None;
                entry.reload = false;
                entry.frame.step += 1;
                entry.intent = None;
                match result {
                    Outcome::Read(Some(i))
                        if i.stage == Stage::Previewed && !matches_snapshot(&expected.link, &i.consent) =>
                    {
                        entry.blocks = snapshot_blocks(&expected.link, &i.consent);
                    }
                    Outcome::Read(intent) => entry.intent = intent,
                    Outcome::Denied(blocks) => {
                        entry.reload = blocks.contains(&Block::MustReconcile);
                        entry.blocks = blocks;
                    }
                    Outcome::Failed(reason) => {
                        entry.reload = true;
                        entry.blocks.push(Block::Unavailable(reason));
                    }
                }
                let (relinked, frame) = (entry.relinked, entry.frame.clone());
                let merged = entry.intent.as_ref().and_then(SquashIntent::result).is_some_and(SquashResult::merged);
                if action.is_none() && relinked {
                    view.squash_run(&frame, Some(SquashUiAction::Review), cx);
                } else if action.is_some() && merged {
                    // La fiche et la liste des sessions gardent la PR ouverte tant qu'elle n'est
                    // pas relue.
                    let pr = expected.link.pr.clone();
                    view.reread_link(move |s| s.pr.same(&pr) && !s.state.eq_ignore_ascii_case("open"), cx);
                }
                cx.notify();
            });
        })
        .detach();
        if action.is_some() {
            cx.notify();
        }
    }

    /// US66 · Relit la tête du récapitulatif `frame` sur un geste : retour du focus de la fenêtre
    /// ou « Relire la tête ». Une lecture légère ([`SquashForge::read_head`]), une en vol au plus,
    /// 30 s entre deux, l'attente de GitHub respectée ; jamais de minuteur. La lecture ne rend
    /// pas la carte occupée (le récapitulatif reste montré) et n'écrit rien. Sa réponse ne vaut
    /// que pour ce récapitulatif : ignorée après annulation, remplacement, confirmation ou
    /// changement de session ou de lien.
    fn squash_check_head(&mut self, frame: &Frame, gesture: HeadGesture, cx: &mut Context<Self>) {
        if !self.squash_current(frame, cx) {
            return;
        }
        let wall = self.squash_dialog.now_ms();
        let now = cx.background_executor().now();
        let key = frame.link.pr.key();
        let Some(entry) = self.card.as_mut().and_then(|card| card.squash.get_mut(&key)) else {
            return;
        };
        // Un récapitulatif expiré se relit en entier ; rien à faire ici.
        let Some((scope, fingerprint)) = entry.preview().filter(|i| !i.expired(wall)).map(|i| (i.consent.scope.clone(), i.consent.fingerprint.clone())) else {
            return;
        };
        let forge = entry.forge.clone();
        let Some(head) = entry.head.as_mut().filter(|h| h.step == frame.step && h.fingerprint == fingerprint) else {
            return;
        };
        let ticket = match head.check.begin(now) {
            Ok(ticket) => ticket,
            Err(wait) => {
                // Le retour du focus attend sans rien dire ; le bouton explique l'attente.
                if gesture == HeadGesture::Button && let Some(notice) = head_notice(wait, now, wall) {
                    head.notice = Some(notice);
                    cx.notify();
                }
                return;
            }
        };
        head.notice = None;
        let expected = frame.clone();
        let read = self.store.read(cx).pr_head_read(&scope.session);
        let job = observe_forge(cx, self.store.clone(), read, |cx, sink| run_job(cx, async move {
            let reply = forge.read_head(&scope).await;
            if let Ok(head) = &reply && pr_ci::full_sha(&head.head_sha) {
                sink(ForgeObservation::Head(scope.pr, scope.account, head.head_sha.clone()));
            }
            reply
        }));
        cx.spawn(async move |this, cx| {
            let reply = job.await;
            let _ = this.update(cx, |view, cx| {
                if !view.squash_current(&expected, cx) {
                    return;
                }
                let received = cx.background_executor().now();
                let wall = view.squash_dialog.now_ms();
                let Some(entry) = view.card.as_mut().and_then(|card| card.squash.get_mut(&key)) else {
                    return;
                };
                if entry.preview().is_none_or(|i| i.consent.fingerprint != fingerprint) {
                    return;
                }
                let Some(head) = entry.head.as_mut().filter(|h| h.step == expected.step && h.fingerprint == fingerprint) else {
                    return;
                };
                if head.check.finish(ticket, reply, received, wall) {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Le reçu de la fusion faite d'ici, tant que la fiche montre le même compte.
    fn squash_receipt(&self, active: &ActiveLink) -> Option<&SquashResult> {
        let entry = self.card.as_ref()?.squash.get(&active.pr.key()).filter(|e| !e.busy)?;
        let result = entry.intent.as_ref()?.result().filter(|r| r.merged())?;
        let same = |s: &inser_core::session_panel::pr_link::PrSnapshot| entry.frame.link.snapshot.as_ref().is_some_and(|f| f.account.eq_ignore_ascii_case(&s.account));
        active.snapshot.as_ref().is_none_or(same).then_some(result)
    }

    /// Le reçu dit déjà la cible, la branche source et le commit.
    pub(in crate::session_panel) fn squash_told(&self, active: &ActiveLink) -> bool {
        self.squash_receipt(active).is_some()
    }

    /// La PR est fusionnée : GitHub le dit, ou la fusion faite d'ici, relue, que le lien ne montre
    /// pas encore. Il ne reste alors rien à suivre, à corriger ni à relire.
    pub(in crate::session_panel) fn merged(&self, active: &ActiveLink) -> bool {
        active.snapshot.as_ref().is_some_and(|s| s.state.eq_ignore_ascii_case("merged")) || self.squash_told(active)
    }

    /// L'état de la PR que la fusion en cours ou relue impose à sa puce ([`squash_chip`]).
    pub(in crate::session_panel) fn squash_chip_for(&self, pr: &inser_core::session_panel::pr_link::PrRef) -> Option<&'static str> {
        let entry = self.card.as_ref()?.squash.get(&pr.key())?;
        let result = if entry.busy { None } else { entry.intent.as_ref().and_then(SquashIntent::result) };
        squash_chip(entry.phase().as_ref(), result)
    }

    pub(in crate::session_panel) fn squash_rows(
        &mut self,
        index: usize,
        active: &ActiveLink,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let serial = self.link_serial;
        // Fusionnée d'ici : le reçu reste montré pendant que la PR est relue.
        if let Some(result) = self.squash_receipt(active) {
            return render_squash_lines(result_lines(index, result), Rc::new(|_, _| {}), cx);
        }
        let key = active.pr.key();
        if !enabled(self, cx) || !self.link_current(serial, cx) {
            let current = self.link_current(serial, cx);
            let Some(card) = self.card.as_mut() else { return Vec::new() };
            if !current {
                card.squash.clear();
                return Vec::new();
            }
            card.squash.remove(&key);
            // Le récapitulatif demandé attend la relecture du lien : la fiche le dit.
            if card.link.reading && card.link.review_next.as_ref().is_some_and(|(at, pr)| *at == serial && *pr == key) {
                return render_squash_lines(busy_lines(index, Some(SquashUiAction::Review), &SendPhase::default()), Rc::new(|_, _| {}), cx);
            }
            return Vec::new();
        }
        let Some(snapshot) = active
            .snapshot
            .as_ref()
            .filter(|s| active.fresh && s.pr.same(&active.pr))
        else {
            return Vec::new();
        };
        let profile = self.store.read(cx).draft_profile();
        let stack_blocked = self.stack_stops_squash(active, cx);
        let Some(card) = &mut self.card else { return Vec::new() };
        let Ok(scope) = SquashScope::new(&active.pr, &snapshot.account, &card.task_id, &profile) else {
            return Vec::new();
        };
        if card
            .squash
            .get(&key)
            .is_none_or(|item| item.frame.serial != serial || item.frame.link != *active)
        {
            let frame = Frame {
                serial,
                link: active.clone(),
                step: 0,
            };
            let relinked = card.link.review_next.take().is_some_and(|(at, pr)| at == serial && pr == key);
            #[cfg(not(test))]
            let forge = protocol::squash_forge_for(active);
            #[cfg(test)]
            let forge = self.squash_dialog.forge.clone().unwrap_or_else(|| protocol::squash_forge_for(active));
            card.squash.insert(
                key.clone(),
                SquashCard {
                    frame: frame.clone(),
                    journal: Journal::new(inser_agents::persist::storage(cx), scope),
                    forge,
                    relinked,
                    busy: false,
                    action: None,
                    phase: Arc::default(),
                    reload: false,
                    blocks: Vec::new(),
                    intent: None,
                    head: None,
                },
            );
            self.squash_run(&frame, None, cx);
        }
        if let Some(entry) = self.card.as_mut().and_then(|c| c.squash.get_mut(&key)) {
            entry.follow_head();
        }
        let Some(entry) = self.card.as_ref().and_then(|c| c.squash.get(&key)) else {
            return Vec::new();
        };
        let frame = entry.frame.clone();
        let me = cx.entity().downgrade();
        let id = |suffix: &str| format!("agents-sp-squash-{index}-{suffix}");
        if !entry.busy && !entry.reload && let Some(i) = entry.intent.as_ref().filter(|i| i.stage == Stage::Previewed) {
            if !stack_blocked && let Some(expires_at_ms) = i.expires_at_ms() {
                self.squash_dialog.stage(index, frame.clone(), i.consent.clone(), i.updated_at_ms, expires_at_ms, entry.forge.capabilities().atomic_base);
            }
            return Vec::new();
        }
        let mut lines = if entry.busy {
            busy_lines(index, entry.action, &entry.phase().unwrap_or_default())
        } else if entry.reload {
            let mut rows = block_lines(index, &entry.blocks);
            rows.push(button(
                id("reload"),
                tr("Reopen the merge record", "Relire le reçu de fusion").into(),
                SquashUiAction::Reread,
            ));
            rows
        } else if snapshot.state.eq_ignore_ascii_case("merged") {
            // Fusionnée hors d'ici : seule une demande sans issue connue reste à relire.
            entry.intent.as_ref().filter(|i| i.locked()).map(|i| squash_lines(index, Some(i))).unwrap_or_default()
        } else {
            let mut rows = Vec::new();
            if !entry.blocks.is_empty() {
                rows.extend(block_lines(index, &entry.blocks));
            }
            let recovery = recovery_lines(index, &entry.blocks);
            if !recovery.is_empty() {
                rows.extend(recovery);
            } else if entry.intent.is_some() || snapshot.state.eq_ignore_ascii_case("open") && !snapshot.is_draft {
                rows.extend(squash_lines(index, entry.intent.as_ref()));
            }
            rows
        };
        // Une seule cause visible. La pile indique le détail dès qu’elle est connue.
        if stack_blocked {
            lines.retain(|l| l.id != id("stack") && !matches!(l.action, Some(SquashUiAction::Review | SquashUiAction::Confirm)));
        }
        if entry.intent.is_none() {
            lines.retain(|l| l.id != id("effect"));
        }
        render_squash_lines(
            lines,
            Rc::new(move |action, cx| {
                let _ = me.update(cx, |view, cx| view.squash_action(&frame, Some(action), cx));
            }),
            cx,
        )
    }
}

#[cfg(test)]
mod tests;
