//! US12 · T065 · Les contrôles de la PR liée, sous sa ligne dans la fiche. Le suivi démarre sur
//! demande, ou de lui-même après une publication faite par l'app, pour une PR fraîchement lue
//! (révision complète, compte connu) ; il s'arrête au bouton, quand la PR est fusionnée ou n'est
//! plus liée, quand le compte change ou quand la fiche
//! disparaît. La fiche montre le verdict de la tête courante, chaque contrôle (nom, état,
//! caractère requis, essai, révision évaluée), les contrôles requis attendus, l'âge de la
//! dernière lecture, le motif d'une lecture refusée, les alertes internes et les révisions
//! remplacées. Le détail d'un contrôle donne son extrait autorisé, ou un lien à copier à sa
//! place. Aucun lien n'est ouvert, rien n'est publié.

use std::rc::Rc;

use inser_agents::review::delivery::Deliveries;
use inser_agents::store::{CiDriver, CiFollow};
use inser_core::session_panel::pr_ci::{
    self, CheckOutcome, CiAlert, CiCheck, CiHistory, CiReading, CiStatus, CiSummary, CiTarget,
    HeadProbe, Required, RevisionRecord, Tested, Verdict,
};
use inser_core::session_panel::pr_link::{ActiveLink, ForgeTools, LocalForge, PrSnapshot, Resolution};

use super::pr_link::{age_label, forge_tools};
use super::*;

/// Contrôles réussis ou facultatifs montrés au plus ; les autres sont comptés.
const MAX_QUIET_ROWS: usize = 8;
/// Révisions remplacées montrées au plus.
const MAX_EARLIER_ROWS: usize = 3;

// ---------- libellés (logique pure) ----------

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Le verdict de la tête courante ; jamais « réussi » sans contrôles requis connus et lus.
pub fn verdict_label(history: &CiHistory) -> String {
    let s = history.summary();
    if s.head.is_none() {
        return tr("Checks not read yet", "Contrôles pas encore lus").into();
    }
    match s.verdict {
        Verdict::Failing if s.blocking.len() == 1 => tr_format!(
            "Checks failing · {} blocks this pull request",
            "Contrôles en échec · {} bloque cette pull request",
            s.blocking[0].name
        ),
        Verdict::Failing if !s.blocking.is_empty() => tr_format!(
            "Checks failing · {} blocking checks",
            "Contrôles en échec · {} contrôles bloquants",
            s.blocking.len()
        ),
        Verdict::Failing if !s.merge_ready => tr(
            "An optional check failed · requirements unconfirmed",
            "Un contrôle facultatif a échoué · exigences à confirmer",
        )
        .into(),
        // Sans contrôle requis, « les requis ont réussi » serait vrai mais vide de sens.
        Verdict::Failing if none_required(history) => tr(
            "An optional check failed · no check is required",
            "Un contrôle facultatif a échoué · aucun contrôle n’est requis",
        )
        .into(),
        Verdict::Failing => tr(
            "An optional check failed · required checks passed",
            "Un contrôle facultatif a échoué · les contrôles requis ont réussi",
        )
        .into(),
        Verdict::Pending => tr(
            "Checks running or expected · not green",
            "Contrôles en cours ou attendus · pas au vert",
        )
        .into(),
        Verdict::Passing if none_required(history) => match s.passed.len() {
            1 => tr(
                "No required check · 1 optional check passed",
                "Aucun contrôle requis · 1 contrôle facultatif réussi",
            )
            .into(),
            n => tr_format!(
                "No required check · {n} optional checks passed",
                "Aucun contrôle requis · {n} contrôles facultatifs réussis"
            ),
        },
        Verdict::Passing => tr("Required checks passed", "Contrôles requis réussis").into(),
        Verdict::Unknown => unknown_reason(&s, history).into(),
    }
}

/// Les règles lues n'exigent aucun contrôle (dépôt sans protection).
fn none_required(history: &CiHistory) -> bool {
    matches!(&history.required, Some(Required::Known(set)) if set.is_empty())
}

fn unknown_reason(s: &CiSummary, history: &CiHistory) -> &'static str {
    if history.current().is_none_or(|r| r.checks.is_empty()) {
        tr(
            "No check result on this revision · not green",
            "Aucun résultat sur cette révision · pas au vert",
        )
    } else if !s.complete {
        tr(
            "Check list incomplete · not green",
            "Liste des contrôles incomplète · pas au vert",
        )
    } else if !s.required_known {
        tr(
            "Required checks unknown · not green",
            "Contrôles requis inconnus · pas au vert",
        )
    } else {
        tr(
            "Checks not confirmed · not green",
            "Contrôles non confirmés · pas au vert",
        )
    }
}

/// L'état d'un contrôle.
pub fn outcome_label(check: &CiCheck) -> &'static str {
    match (
        check.outcome,
        check.conclusion.as_deref(),
        check.status.as_str(),
    ) {
        (CheckOutcome::Failed, Some("timed_out"), _) => tr("Timed out", "Délai dépassé"),
        (CheckOutcome::Failed, Some("cancelled"), _) => tr("Cancelled", "Annulé"),
        (CheckOutcome::Failed, Some("action_required"), _) => {
            tr("Action required", "Action requise")
        }
        (CheckOutcome::Failed, _, _) => tr("Failed", "Échec"),
        (CheckOutcome::Passed, Some("skipped"), _) => tr("Skipped", "Ignoré"),
        (CheckOutcome::Passed, Some("neutral"), _) => tr("Neutral", "Neutre"),
        (CheckOutcome::Passed, _, _) => tr("Passed", "Réussi"),
        (CheckOutcome::Pending, _, "queued" | "requested" | "waiting") => tr("Queued", "En file"),
        (CheckOutcome::Pending, _, _) => tr("Running", "En cours"),
        (CheckOutcome::Unknown, _, _) => tr("Unknown", "Inconnu"),
    }
}

/// Le caractère requis, s'il est connu.
pub fn required_label(required: Option<bool>) -> &'static str {
    match required {
        Some(true) => tr("required", "requis"),
        Some(false) => tr("optional", "facultatif"),
        None => tr("required unknown", "requis inconnu"),
    }
}

/// La révision réellement évaluée.
pub fn revision_label(check: &CiCheck) -> String {
    match check.tested {
        Tested::Head => tr_format!("head {}", "tête {}", short(&check.sha)),
        Tested::Merge => tr_format!("test merge {}", "fusion provisoire {}", short(&check.sha)),
    }
}

/// Nom, état, caractère requis, essai et révision évaluée.
pub fn check_label(check: &CiCheck) -> String {
    tr_format!(
        "{} · {} · {} · attempt {}/{} · {}",
        "{} · {} · {} · essai {}/{} · {}",
        check.name,
        outcome_label(check),
        required_label(check.required),
        check.attempt,
        check.attempts,
        revision_label(check)
    )
}

/// Un contrôle requis sans aucun résultat sur la tête.
pub fn missing_label(name: &str, head: &str) -> String {
    tr_format!(
        "{name} · Expected · required · no result on head {}",
        "{name} · Attendu · requis · aucun résultat sur la tête {}",
        short(head)
    )
}

/// L'âge de la dernière lecture réussie, le compte et l'état du suivi.
pub fn freshness_line(history: &CiHistory, following: bool, now_ms: i64) -> String {
    let account = &history.target.account;
    match (history.last_read_ms, following) {
        (None, true) => tr("Not read yet · following", "Pas encore lus · suivi actif").into(),
        (None, false) => tr(
            "Not read yet · not following",
            "Pas encore lus · suivi arrêté",
        )
        .into(),
        (Some(at), true) => {
            let age = age_label(now_ms, at);
            tr_format!(
                "Read {age} as {account} · following",
                "Lus {age} avec {account} · suivi actif"
            )
        }
        (Some(at), false) => {
            let age = age_label(now_ms, at);
            tr_format!(
                "Last read {age} as {account} · not following",
                "Dernière lecture {age} avec {account} · suivi arrêté"
            )
        }
    }
}

/// Une attente lisible.
pub fn wait_label(ms: i64) -> String {
    let minutes = (ms.max(0) + 59_999) / 60_000;
    match minutes {
        0 | 1 => tr("1 min", "1 min").into(),
        2..60 => tr_format!("{minutes} min", "{minutes} min"),
        _ => tr_format!("{} h", "{} h", (minutes + 59) / 60),
    }
}

/// Pourquoi la dernière lecture n'a rien donné, et quand ; `None` si elle a réussi.
pub fn status_line(history: &CiHistory, following: bool, now_ms: i64) -> Option<String> {
    let age = history
        .status_at_ms
        .map(|at| age_label(now_ms, at))
        .unwrap_or_default();
    match &history.status {
        CiStatus::Pending | CiStatus::Fresh => None,
        CiStatus::Limited(reason) => {
            let wait = history.not_before_ms.filter(|at| *at > now_ms && following);
            Some(match wait {
                Some(at) => tr_format!(
                    "{reason} ({age}) · next read allowed in {}",
                    "{reason} ({age}) · prochaine lecture permise dans {}",
                    wait_label(at - now_ms)
                ),
                None => tr_format!("{reason} ({age})", "{reason} ({age})"),
            })
        }
        CiStatus::Unavailable(e) => Some(tr_format!(
            "GitHub unavailable ({age}): {e}",
            "GitHub indisponible ({age}) : {e}"
        )),
        CiStatus::Forbidden(e) => Some(tr_format!(
            "GitHub access denied ({age}): {e}",
            "Accès à GitHub refusé ({age}) : {e}"
        )),
        CiStatus::AccountChanged(other) => Some(tr_format!(
            "GitHub now reads as {other}: checks are no longer read for {}",
            "GitHub lit maintenant avec {other} : les contrôles ne sont plus lus pour {}",
            history.target.account
        )),
    }
}

/// Un échec bloquant vient d'apparaître sur la tête courante.
pub fn alert_line(alert: &CiAlert) -> String {
    tr_format!(
        "New failure: {} (attempt {}) on {}",
        "Nouvel échec : {} (essai {}) sur {}",
        alert.name,
        alert.attempt,
        short(&alert.sha)
    )
}

/// Une révision remplacée : ses résultats restent de l'historique.
pub fn earlier_line(record: &RevisionRecord) -> String {
    let latest = record.checks.iter().filter(|c| c.latest());
    let (mut passed, mut failed, mut other) = (0, 0, 0);
    for c in latest {
        match c.outcome {
            CheckOutcome::Passed => passed += 1,
            CheckOutcome::Failed => failed += 1,
            _ => other += 1,
        }
    }
    tr_format!(
        "Earlier revision {} · {passed} passed · {failed} failed · {other} other · history only",
        "Révision précédente {} · {passed} réussis · {failed} en échec · {other} autres · historique seulement",
        short(&record.sha)
    )
}

/// La tête lue par la CI n'est plus celle de la fiche.
pub fn head_moved_line(shown: &str, current: &str) -> String {
    tr_format!(
        "Checks on {} (the card shows {}). Refresh before relying on {}.",
        "Contrôles sur {} (la fiche montre {}). Actualise avant de te fier à {}.",
        short(current),
        short(shown),
        short(current)
    )
}

/// L'extrait autorisé, ou le lien qui le remplace.
pub fn excerpt_or_link(check: &CiCheck) -> String {
    match &check.excerpt {
        Some(text) => text.clone(),
        None => tr(
            "No excerpt available. Copy the run link to read it on GitHub.",
            "Aucun extrait disponible. Copie le lien du run pour le lire sur GitHub.",
        )
        .into(),
    }
}

// ---------- lignes de la fiche ----------

/// Le rôle accessible d'une ligne.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiRole {
    Button,
    Label,
    Status,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CiTone {
    Soft,
    Muted,
    Danger,
}

/// Une ligne de la section, telle que rendue : identifiant, rôle et libellé accessibles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CiLine {
    pub id: String,
    pub role: CiRole,
    pub label: String,
    pub tone: CiTone,
    /// Un contrôle : sa clé d'essai et son détail ouvert.
    pub check: Option<(String, bool)>,
    /// Le lien à copier (détail d'un contrôle).
    pub url: Option<String>,
}

fn line(id: String, role: CiRole, label: String, tone: CiTone) -> CiLine {
    CiLine {
        id,
        role,
        label,
        tone,
        check: None,
        url: None,
    }
}

/// Les lignes d'un suivi : verdict, fraîcheur, motif, alertes, contrôles (bloquants d'abord),
/// détail ouvert, révisions remplacées. `shown_head` : la révision que la fiche montre.
pub fn ci_lines(
    index: usize,
    history: &CiHistory,
    following: bool,
    shown_head: Option<&str>,
    open: Option<&str>,
    now_ms: i64,
) -> Vec<CiLine> {
    let id = |what: &str| format!("agents-sp-ci-{index}-{what}");
    let summary = history.summary();
    let mut out = vec![
        line(
            id("verdict"),
            CiRole::Status,
            if summary.verdict == Verdict::Passing
                && shown_head
                    .zip(summary.head.as_deref())
                    .is_some_and(|(shown, head)| !shown.eq_ignore_ascii_case(head))
            {
                tr(
                    "Revision differs · refresh the pull request",
                    "Révision différente · actualise la pull request",
                )
                .into()
            } else {
                verdict_label(history)
            },
            if summary.verdict == Verdict::Failing {
                CiTone::Danger
            } else {
                CiTone::Soft
            },
        ),
        line(
            id("fresh"),
            CiRole::Label,
            freshness_line(history, following, now_ms),
            CiTone::Muted,
        ),
    ];
    if let Some(text) = status_line(history, following, now_ms) {
        out.push(line(id("status"), CiRole::Status, text, CiTone::Danger));
    }
    if let (Some(shown), Some(head)) = (shown_head, summary.head.as_deref())
        && !shown.eq_ignore_ascii_case(head)
    {
        out.push(line(
            id("moved"),
            CiRole::Label,
            head_moved_line(shown, head),
            CiTone::Muted,
        ));
    }
    let head = summary.head.clone().unwrap_or_default();
    for (n, alert) in history
        .alerts
        .iter()
        .rev()
        .filter(|a| a.sha == head && summary.blocking.iter().any(|c|a.key==format!("{head}|{}|failed",c.attempt_key())))
        .take(3)
        .enumerate()
    {
        out.push(line(
            id(&format!("alert-{n}")),
            CiRole::Status,
            alert_line(alert),
            CiTone::Danger,
        ));
    }
    let mut n = 0;
    let mut push_check = |out: &mut Vec<CiLine>, check: &CiCheck, tone: CiTone| {
        let key = check.attempt_key();
        let opened = open == Some(key.as_str());
        let mut row = line(
            id(&format!("check-{n}")),
            CiRole::Button,
            check_label(check),
            tone,
        );
        row.check = Some((key, opened));
        out.push(row);
        if opened {
            let tone = if check.excerpt.is_some() {
                CiTone::Soft
            } else {
                CiTone::Muted
            };
            out.push(line(
                id(&format!("check-{n}-excerpt")),
                CiRole::Label,
                excerpt_or_link(check),
                tone,
            ));
            let mut link = line(
                id(&format!("check-{n}-link")),
                CiRole::Button,
                tr_format!(
                    "Copy the run link of {}",
                    "Copier le lien du run de {}",
                    check.name
                ),
                CiTone::Muted,
            );
            link.url = Some(check.url.clone());
            out.push(link);
        }
        n += 1;
    };
    for check in &summary.blocking {
        push_check(&mut out, check, CiTone::Danger);
    }
    for check in &summary.pending {
        push_check(&mut out, check, CiTone::Soft);
    }
    for (m, name) in summary.missing_required.iter().enumerate() {
        out.push(line(
            id(&format!("missing-{m}")),
            CiRole::Label,
            missing_label(name, &head),
            CiTone::Soft,
        ));
    }
    let quiet: Vec<&CiCheck> = summary
        .failing_optional
        .iter()
        .chain(&summary.passed)
        .chain(&summary.merge)
        .collect();
    for check in quiet.iter().take(MAX_QUIET_ROWS) {
        let tone = if check.outcome == CheckOutcome::Failed {
            CiTone::Danger
        } else {
            CiTone::Muted
        };
        push_check(&mut out, check, tone);
    }
    if quiet.len() > MAX_QUIET_ROWS {
        let more = quiet.len() - MAX_QUIET_ROWS;
        out.push(line(
            id("more"),
            CiRole::Label,
            tr_format!(
                "{more} more checks on GitHub",
                "{more} autres contrôles sur GitHub"
            ),
            CiTone::Muted,
        ));
    }
    for (m, record) in history.earlier().take(MAX_EARLIER_ROWS).enumerate() {
        out.push(line(
            id(&format!("earlier-{m}")),
            CiRole::Label,
            earlier_line(record),
            CiTone::Muted,
        ));
    }
    out
}

// ---------- état de la carte ----------

/// Le suivi demandé par cette fiche.
#[derive(Default)]
pub(super) struct CiCard {
    pub(super) follow: Option<CiFollow>,
    /// Le lecteur du suivi demandé, pour le reprendre tel quel.
    driver: Option<Rc<dyn CiDriver>>,
    /// SP-A03 : le suivi lâché faute de colonne, à reprendre une fois au retour de la colonne.
    paused: Option<CiTarget>,
    /// Le contrôle dont le détail est ouvert (clé d'essai).
    pub(super) open: Option<String>,
    /// Le résultat de la dernière action ; vrai : une erreur.
    pub(super) message: Option<(String, bool)>,
    /// L'écart entre le suivi et l'en-tête de la PR déjà traité : la tête vue, PR refermée.
    seen: Option<(String, bool)>,
    /// Le suivi lâché parce que la PR n'a pas pu être relue (GitHub muet un instant) : il reprend
    /// à la prochaine lecture réussie de la même PR avec le même compte.
    lost: Option<CiTarget>,
}

/// `gh` sur le runtime de Core, et les attentes de l'exécuteur de la fenêtre.
struct LiveDriver {
    tools: ForgeTools,
}

impl CiDriver for LiveDriver {
    fn read(&self, target: CiTarget, seq: u64, now_ms: i64, cx: &mut App) -> Task<CiReading> {
        let tools = self.tools.clone();
        let store = AgentsStore::global(cx);
        let watched = target.clone();
        super::pr_link::forge_heads(cx, LocalForge, move |runner, heads| async move {
            pr_ci::read_with_logs(&*runner, &tools, &target, seq, now_ms, &|head| heads(head.into())).await
        }, move |head, cx| store.update(cx, |s, _| s.observe_ci_head(&watched, seq, head)))
    }

    fn wait(&self, ms: u64, cx: &mut App) -> Task<()> {
        let timer = cx.background_executor().timer(Duration::from_millis(ms));
        cx.foreground_executor().spawn(async move {
            timer.await;
        })
    }

    fn reads_head(&self) -> bool {
        true
    }

    fn read_head(&self, target: CiTarget, now_ms: i64, cx: &mut App) -> Option<Task<HeadProbe>> {
        let tools = self.tools.clone();
        let read = super::pr_link::forge_read(cx, LocalForge, move |runner| async move { pr_ci::read_head(&*runner, &tools, &target, now_ms).await });
        Some(cx.spawn(async move |_| read.await))
    }

    fn now_ms(&self) -> i64 {
        inser_agents::now_ms()
    }
}

/// La cible d'un suivi : une PR lue à l'instant, sa révision complète et son compte.
pub fn ci_target(active: &ActiveLink) -> Result<CiTarget, String> {
    match (&active.snapshot, active.fresh) {
        (Some(s), true) => CiTarget::new(&active.pr, &s.account, &s.head_sha),
        _ => Err(tr(
            "Read the pull request again to follow its checks",
            "Relis la pull request pour suivre ses contrôles",
        )
        .into()),
    }
}

impl SessionPanelView {
    /// Le suivi s'arrête quand sa PR n'est plus montrée, quand le compte lu change ou quand le
    /// profil change : aucune donnée d'une autre liaison ou d'un autre compte ne reste à l'écran.
    pub(super) fn sync_ci(&mut self, resolution: &Resolution, cx: &mut Context<Self>) {
        let Some(card) = &self.card else { return };
        let Some(follow) = &card.ci.follow else {
            return self.follow_delivered(resolution, cx);
        };
        let target = follow.target();
        let keep = resolution.active.iter().any(|a| {
            a.pr.same(&target.pr)
                && a.fresh
                && !self.merged(a)
                && a.snapshot
                    .as_ref()
                    .is_some_and(|s| s.account.eq_ignore_ascii_case(&target.account))
        }) && resolution
            .account
            .as_deref()
            .is_some_and(|a| a.eq_ignore_ascii_case(&target.account))
            && self.store.read(cx).ci_key(target) == follow.key();
        if !keep {
            let unread = resolution.active.iter().any(|a| a.pr.same(&target.pr) && !a.fresh && !self.merged(a));
            let lost = unread.then(|| target.clone());
            self.stop_checks(false, cx);
            if let Some(card) = &mut self.card {
                card.ci.lost = lost;
            }
        } else {
            self.reconcile_head(resolution, cx);
        }
    }

    /// La PR que l'app vient d'ouvrir ou de mettre à jour est suivie sans clic, jusqu'à ce que
    /// l'utilisateur arrête le suivi. Un suivi perdu faute de lecture reprend de même.
    fn follow_delivered(&mut self, resolution: &Resolution, cx: &mut Context<Self>) {
        let Some(card) = self.card.as_ref().filter(|c| c.ci.paused.is_none() && !c.link.busy()) else { return };
        if let (Some(lost), Some(driver)) = (&card.ci.lost, &card.ci.driver) {
            let again = resolution
                .active
                .iter()
                .filter(|a| a.pr.same(&lost.pr) && !self.merged(a))
                .find_map(|a| ci_target(a).ok())
                .filter(|t| t.account.eq_ignore_ascii_case(&lost.account));
            if let Some(target) = again
                && self.shown(cx)
            {
                let driver = driver.clone();
                self.follow_checks_with(target, driver, cx);
            }
            return;
        }
        let deliveries = Deliveries::global(cx);
        let Some(branch) = deliveries.read(cx).watched_branch(&card.task_id) else { return };
        let pushed = |s: &PrSnapshot| s.head_ref == branch && s.state.eq_ignore_ascii_case("open");
        let target = resolution
            .active
            .iter()
            .filter(|a| a.snapshot.as_ref().is_some_and(pushed) && !self.merged(a))
            .find_map(|a| ci_target(a).ok());
        if let Some(target) = target
            && forge_tools(cx).is_some()
            && self.shown(cx)
        {
            self.follow_checks(target, cx);
        }
    }

    /// Le suivi et l'en-tête de la PR ne montrent pas la même tête : le plus ancien des deux se
    /// relit, une fois par écart. Un récapitulatif de fusion, une correction ou une saisie en cours
    /// passent d'abord.
    fn reconcile_head(&mut self, resolution: &Resolution, cx: &mut Context<Self>) {
        let Some(card) = &self.card else { return };
        let Some(follow) = &card.ci.follow else { return };
        let (key, pr) = (follow.key().to_string(), follow.target().pr.clone());
        let store = self.store.read(cx);
        let Some(history) = store.ci_history(&key) else { return };
        let Some(shown) = resolution.active.iter().filter(|a| a.pr.same(&pr)).find_map(|a| a.snapshot.as_ref()) else { return };
        let (Some(head), Some(read_at)) = (history.head.clone(), history.last_read_ms) else { return };
        let closed = store.ci_closed(&key) && shown.state.eq_ignore_ascii_case("open");
        let moved = history.status == CiStatus::Fresh && !head.eq_ignore_ascii_case(&shown.head_sha);
        let gap = Some((head.clone(), closed));
        if !(moved || closed) {
            // L'écart est comblé : le prochain, même identique, se traitera.
            if let Some(card) = &mut self.card {
                card.ci.seen = None;
            }
            return;
        }
        if card.ci.seen == gap || store.ci_reading(&key) {
            return;
        }
        if closed || read_at > shown.observed_at_ms {
            if self.active(cx) || card.link.editing || card.link.picked.is_some() || self.correction_leaving(&pr, cx) {
                return;
            }
            let wanted = pr.clone();
            self.reread_link(
                move |s| s.pr.same(&wanted) && if closed { !s.state.eq_ignore_ascii_case("open") } else { s.head_sha.eq_ignore_ascii_case(&head) },
                cx,
            );
        } else if read_at == shown.observed_at_ms || !self.store.update(cx, |s, cx| s.refresh_ci(&key, cx)) {
            return;
        }
        if let Some(card) = &mut self.card {
            card.ci.seen = gap;
        }
    }

    /// Démarre le suivi avec `gh` (application) ; sans lecteur, rien ne part.
    pub(super) fn follow_checks(&mut self, target: CiTarget, cx: &mut Context<Self>) {
        self.speak();
        let Some(tools) = forge_tools(cx) else {
            if let Some(card) = &mut self.card {
                card.ci.message = Some((
                    tr(
                        "GitHub can’t be read from this window",
                        "GitHub n’est pas lisible depuis cette fenêtre",
                    )
                    .into(),
                    true,
                ));
            }
            cx.notify();
            return;
        };
        self.follow_checks_with(target, Rc::new(LiveDriver { tools }), cx);
    }

    pub(super) fn follow_checks_with(
        &mut self,
        target: CiTarget,
        driver: Rc<dyn CiDriver>,
        cx: &mut Context<Self>,
    ) {
        let Some(card) = &self.card else { return };
        let task_id = card.task_id.clone();
        self.stop_checks(false, cx);
        let follow = self
            .store
            .update(cx, |s, cx| s.follow_ci_for(Some(&task_id), target, driver.clone(), cx));
        if let Some(card) = &mut self.card {
            card.ci.follow = Some(follow);
            card.ci.driver = Some(driver);
            card.ci.paused = None;
            card.ci.message = None;
        }
        cx.notify();
    }

    /// SP-A03 : la colonne manque. Le suivi de cette fiche est lâché auprès du store, sans
    /// message : sa boucle et son minuteur s'arrêtent si aucune autre fenêtre ne le suit.
    pub(super) fn pause_checks(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        let Some(follow) = card.ci.follow.take() else {
            return;
        };
        card.ci.paused = Some(follow.target().clone());
        self.store.update(cx, |s, cx| s.unfollow_ci(follow, cx));
    }

    /// SP-A03 : la colonne revenue, le suivi suspendu reprend une fois, avec le même lecteur ;
    /// le rendu de la fiche l'arrête ensuite si sa PR n'est plus liée et lue ([`Self::sync_ci`]).
    pub(super) fn resume_checks(&mut self, cx: &mut Context<Self>) {
        let Some(card) = &mut self.card else { return };
        let Some(target) = card.ci.paused.take() else {
            return;
        };
        let Some(driver) = card.ci.driver.clone() else {
            return;
        };
        self.follow_checks_with(target, driver, cx);
    }

    /// Arrête le suivi de cette fiche ; `said` : l'annoncer.
    pub(super) fn stop_checks(&mut self, said: bool, cx: &mut Context<Self>) {
        self.speak();
        let Some(card) = &mut self.card else { return };
        // Arrêté (bouton, liaison retirée, compte changé) : rien à reprendre.
        card.ci.paused = None;
        card.ci.seen = None;
        card.ci.lost = None;
        if said {
            let task_id = card.task_id.clone();
            Deliveries::global(cx).update(cx, |d, _| d.unwatch(&task_id));
        }
        let Some(follow) = card.ci.follow.take() else {
            return;
        };
        card.ci.message = said.then(|| {
            (
                tr(
                    "Checks are no longer followed. Nothing changed on GitHub.",
                    "Les contrôles ne sont plus suivis. Rien n’a changé sur GitHub.",
                )
                .into(),
                false,
            )
        });
        self.store.update(cx, |s, cx| s.unfollow_ci(follow, cx));
        cx.notify();
    }

    fn refresh_checks(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self
            .card
            .as_ref()
            .and_then(|c| c.ci.follow.as_ref())
            .map(|f| f.key().to_string())
        else {
            return;
        };
        let started = self.store.update(cx, |s, cx| s.refresh_ci(&key, cx));
        if let Some(card) = &mut self.card {
            card.ci.message = (!started).then(|| {
                (
                    tr(
                        "A read is running or GitHub asked to wait",
                        "Une lecture est en cours ou GitHub demande d’attendre",
                    )
                    .into(),
                    false,
                )
            });
        }
        cx.notify();
    }

    fn toggle_check(&mut self, key: String, cx: &mut Context<Self>) {
        if let Some(card) = &mut self.card {
            card.ci.open = if card.ci.open.as_deref() == Some(key.as_str()) {
                None
            } else {
                Some(key)
            };
            cx.notify();
        }
    }

    /// Les lignes « Contrôles » d'une PR montrée : bouton de suivi, puis l'état du suivi.
    pub(super) fn ci_rows(
        &mut self,
        index: usize,
        active: &ActiveLink,
        readable: bool,
        now: i64,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let Some(card) = &self.card else {
            return Vec::new();
        };
        let follow = card
            .ci
            .follow
            .as_ref()
            .filter(|f| f.target().pr.same(&active.pr));
        let following_key = follow.map(|f| f.key().to_string());
        let message = card.ci.message.clone();
        let open = card.ci.open.clone();
        let target = ci_target(active);
        let can_read = readable && forge_tools(cx).is_some();
        if follow.is_none() && !can_read {
            return Vec::new();
        }
        let store = self.store.read(cx);
        // L'état montré : celui du suivi de cette fiche, ou le dernier d'une lecture fraîche.
        let key = following_key
            .clone()
            .or_else(|| target.as_ref().ok().map(|t| store.ci_key(t)));
        let history = key.as_deref().and_then(|k| store.ci_history(k)).cloned();
        let watching = following_key
            .as_deref()
            .is_some_and(|k| store.ci_watching(k));
        let reading = following_key
            .as_deref()
            .is_some_and(|k| store.ci_reading(k));
        let generation = self.link_serial;
        let me = cx.entity().downgrade();

        let mut trailing: Vec<AnyElement> = Vec::new();
        if follow.is_some() {
            let (refresh, stop) = (me.clone(), me.clone());
            trailing.push(small(
                SharedString::from(format!("agents-sp-ci-{index}-refresh")),
                Lucide::RefreshCw,
                12.0,
                tr("Read checks now", "Relire les contrôles maintenant").into(),
                move |_, cx| {
                    refresh.update(cx, |this, cx| this.refresh_checks(cx)).ok();
                },
                cx,
            ));
            trailing.push(small(
                SharedString::from(format!("agents-sp-ci-{index}-stop")),
                Lucide::X,
                12.0,
                tr("Stop following checks", "Arrêter le suivi des contrôles").into(),
                move |_, cx| {
                    stop.update(cx, |this, cx| this.stop_checks(true, cx)).ok();
                },
                cx,
            ));
        } else if let Ok(target) = target.clone() {
            trailing.push(small(
                SharedString::from(format!("agents-sp-ci-{index}-follow")),
                Lucide::Eye,
                12.0,
                tr("Follow checks", "Suivre les contrôles").into(),
                move |_, cx| {
                    me.update(cx, |this, cx| {
                        if this.link_current(generation, cx) {
                            this.follow_checks(target.clone(), cx);
                        }
                    })
                    .ok();
                },
                cx,
            ));
        }
        let title = if reading {
            tr("Checks · reading GitHub…", "Contrôles · lecture de GitHub…")
        } else {
            tr("Checks", "Contrôles")
        };
        let mut rows = vec![row(
            SharedString::from(format!("agents-sp-ci-{index}")),
            Lucide::ListChecks,
            title,
            Some(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .children(trailing)
                    .into_any_element(),
            ),
            None,
            None,
            cx,
        )];
        if follow.is_none()
            && let Err(why) = &target
        {
            rows.push(ci_note(
                format!("agents-sp-ci-{index}-why"),
                gpui_kit::Role::Label,
                why.clone(),
                t.fg_muted,
                cx,
            ));
        }
        if let Some(history) = &history {
            let shown = active.snapshot.as_ref().map(|s| s.head_sha.as_str());
            for l in ci_lines(index, history, watching, shown, open.as_deref(), now) {
                rows.push(self.ci_line(l, cx));
            }
        }
        if let Some((text, error)) = message {
            rows.push(ci_note(
                format!("agents-sp-ci-{index}-message"),
                gpui_kit::Role::Status,
                text,
                if error { t.danger } else { t.fg_muted },
                cx,
            ));
        }
        rows
    }

    fn ci_line(&mut self, l: CiLine, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let color = match l.tone {
            CiTone::Soft => t.fg_soft,
            CiTone::Muted => t.fg_muted,
            CiTone::Danger => t.danger,
        };
        if let Some(url) = l.url {
            let copy = self.copy_button(&l.id, url.clone(), format!("{} · {url}", l.label), cx);
            return div()
                .id(SharedString::from(format!("{}-row", l.id)))
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(18.0))
                .pb(px(4.0))
                .text_role(typography::CAPTION, cx)
                .text_color(color)
                .child(div().min_w_0().flex_1().truncate().child(url))
                .child(copy)
                .into_any_element();
        }
        match (l.role, l.check) {
            (CiRole::Button, Some((key, opened))) => {
                let me = cx.entity().downgrade();
                let label: SharedString = l.label.into();
                gpui_kit::base::Button::new(SharedString::from(l.id))
                    .accessibility_label(label.clone())
                    .aria_expanded(opened)
                    .focus_visible(move |d| {
                        d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)])
                    })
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
                    .on_click(move |_, _, cx| {
                        me.update(cx, |this, cx| this.toggle_check(key.clone(), cx))
                            .ok();
                    })
                    .child(
                        Icon::new(if opened {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        })
                        .with_size(px(11.0)),
                    )
                    .child(div().min_w_0().flex_1().child(label))
                    .into_any_element()
            }
            (role, _) => ci_note(
                l.id,
                match role {
                    CiRole::Status => gpui_kit::Role::Status,
                    _ => gpui_kit::Role::Label,
                },
                l.label,
                color,
                cx,
            ),
        }
    }
}

fn ci_note(
    id: String,
    role: gpui_kit::Role,
    text: impl Into<SharedString>,
    color: gpui_kit::Rgba,
    cx: &App,
) -> AnyElement {
    let text = text.into();
    div()
        .id(SharedString::from(id))
        .role(role)
        .test_support()
        .aria_label(text.clone())
        .px(px(6.0))
        .pb(px(4.0))
        .text_role(typography::CAPTION, cx)
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// US17 : « Fusionner sur GitHub » (squash sur une tête vérifiée), séparé d'« Appliquer au projet ».
/// Le raccord à la fiche (état de carte, transport, clavier) reste au coordinateur.
#[cfg_attr(not(test), allow(dead_code))]
pub mod squash;

#[cfg(test)]
mod tests;
