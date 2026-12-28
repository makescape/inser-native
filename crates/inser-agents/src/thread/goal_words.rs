//! Les textes d'un objectif, dits dans la langue de la fenêtre. Le Kernel les écrit en anglais
//! (`transcript/projection/harness.rs` et `harness/goal/` d'Orcharness) ; les journaux d'avant lui les
//! gardent en français. Les deux formes sont lues ; un texte du modèle ou inconnu reste tel quel.
//! L'état d'un objectif vient toujours de `GoalState`, jamais d'ici. Pur.

use std::sync::LazyLock;

use inser_core::i18n::tr;
use inser_core::tr_format;
use regex::Regex;

use super::goals::sentence;
use super::notices::{NoticeView, view};
use crate::harness::GoalStatus;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("motif d'objectif")
}

static TURN: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:Goal|Objectif) ?: (?:(first turn|premier tour)|(?:retry|relance) (\d+)(?:, (.+?))?)\.?$"));
/// La raison peut être un texte du modèle, sur plusieurs lignes.
static STATUS: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?s)^(?:Goal|Objectif) (active|actif|paused|en pause|blocked|bloqué|limit reached|limite atteinte|reached|atteint|in error|en erreur|cleared|effacé)(?: ?: (.+?))?\.?$")
});
static ALREADY: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:a goal is already in progress|un objectif est déjà en cours) \((\w+)\) ?: (?:clear it first|l’effacer d’abord)$"));
/// Une tâche inconnue, supprimée, ou d'une autre fenêtre.
static GONE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?:task desk-[\w-]+ (?:unknown in this app window|is missing from the journal)|(?:unknown task|tâche inconnue ?:?|unknown session:?|session inconnue ?:?) .*)$")
});
/// `Hold::refusal` du Kernel : la session sert à une autre opération.
static BUSY: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:task desk-[\w-]+ is |a command is running in task desk-)"));
static CHECKS_MAX: LazyLock<Regex> = LazyLock::new(|| re(r"^checks: at most (\d+) non-empty commands$"));

fn status_of(word: &str) -> GoalStatus {
    match word {
        "active" | "actif" => GoalStatus::Active,
        "paused" | "en pause" => GoalStatus::Paused,
        "blocked" | "bloqué" => GoalStatus::Blocked,
        "limit reached" | "limite atteinte" => GoalStatus::BudgetLimited,
        "reached" | "atteint" => GoalStatus::Completed,
        "in error" | "en erreur" => GoalStatus::Error,
        _ => GoalStatus::Cleared,
    }
}

fn label(status: GoalStatus) -> &'static str {
    match status {
        GoalStatus::Active => tr("Goal resumed", "Objectif repris"),
        GoalStatus::Paused => tr("Goal paused", "Objectif en pause"),
        GoalStatus::Blocked => tr("Goal blocked", "Objectif bloqué"),
        GoalStatus::BudgetLimited => tr("Goal limit reached", "Limite de l'objectif atteinte"),
        GoalStatus::Completed => tr("Goal reached", "Objectif atteint"),
        GoalStatus::Error => tr("Goal failed", "Objectif en erreur"),
        GoalStatus::Cleared => tr("Goal cleared", "Objectif effacé"),
    }
}

/// Une notice d'objectif ; `None` : pas une notice d'objectif, ou d'une forme inconnue.
pub(super) fn goal_notice(kind: &str, t: &str) -> Option<NoticeView> {
    match kind {
        "turn.started" => {
            let m = TURN.captures(t)?;
            if m.get(1).is_some() {
                return Some(view(tr("First goal turn", "Premier tour de l'objectif"), "", false));
            }
            let why = match m.get(3).map_or("", |why| why.as_str()) {
                "checks failed" | "vérifications en échec" => tr("checks failed", "vérifications en échec"),
                "worktree unchanged" => tr("files unchanged", "fichiers inchangés"),
                "limit reached, wrap-up requested" | "limite atteinte, bilan demandé" => {
                    return Some(view(tr("Goal wrap-up", "Bilan de l’objectif"), tr("limit reached", "limite atteinte"), false));
                }
                other => other,
            };
            Some(view(tr_format!("Goal continuation {}", "Relance {} de l'objectif", &m[2]), why, false))
        }
        "goal.status" => {
            let m = STATUS.captures(t)?;
            let (status, reason) = (status_of(&m[1]), m.get(2).map_or("", |r| r.as_str()));
            // Une limite atteinte laisse l'objectif actif le temps d'un dernier tour : ce n'est pas une reprise.
            if status == GoalStatus::Active && let Some(spent) = limit(reason) {
                let last = tr("one last turn to sum up", "un dernier tour pour le bilan");
                return Some(view(label(GoalStatus::BudgetLimited), format!("{spent} · {last}"), false));
            }
            let danger = matches!(status, GoalStatus::Blocked | GoalStatus::Error);
            Some(view(label(status), goal_reason(status, reason).unwrap_or_default(), danger))
        }
        "goal.claimed" => matches!(
            t,
            "The model says the goal is reached." | "The model marked the goal as reached." | "Objectif déclaré atteint par le modèle."
        )
        .then(|| view(tr("The model says the goal is reached", "Le modèle déclare l'objectif atteint"), "", false)),
        "goal.checked" => Some(match t {
            "Goal checks passed." => view(tr("Goal checks passed", "Vérifications de l'objectif réussies"), "", false),
            "Goal checks failed." | "Vérifications de l’objectif en échec." => view(tr("Goal checks failed", "Vérifications de l'objectif en échec"), "", false),
            "Goal checks not run again: worktree unchanged." => {
                view(tr("Goal checks not run again", "Vérifications de l'objectif non relancées"), tr("files unchanged", "fichiers inchangés"), false)
            }
            _ => return None,
        }),
        "turn.failed" => goal_refusal(t).map(|why| view(tr("Goal rejected", "Objectif refusé"), why, true)),
        _ => None,
    }
}

/// La limite que le Kernel dit épuisée.
fn limit(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "limit reached: continuations" | "relances épuisées" => tr("all continuations used", "toutes les relances utilisées"),
        "limit reached: time" => tr("time is up", "durée écoulée"),
        "limit reached: tokens" => tr("all tokens used", "tous les jetons utilisés"),
        _ => return None,
    })
}

/// Cette raison du harness dit une limite épuisée.
pub(super) fn goal_limit_reason(reason: &str) -> bool {
    limit(reason.trim()).is_some()
}

/// La raison d'un état ; `None` : vide, ou elle ne fait que répéter l'état.
pub fn goal_reason(status: GoalStatus, reason: &str) -> Option<String> {
    let reason = reason.trim();
    match (status, reason) {
        (_, "") | (GoalStatus::Paused, "paused" | "mis en pause") | (GoalStatus::Cleared, "cleared" | "effacé") => return None,
        _ => {}
    }
    if let Some(error) = reason.strip_prefix("the turn failed: ") {
        return Some(tr_format!("the turn failed: {error}", "le tour a échoué : {error}"));
    }
    if let Some(error) = reason.strip_prefix("the turn could not start: ") {
        return Some(tr_format!("the turn could not start: {error}", "le tour n'a pas pu démarrer : {error}"));
    }
    let said = match reason {
        "session reopened: resume to continue" | "session rouverte : reprendre pour continuer" => {
            tr("session reopened, resume to continue", "session rouverte, reprends pour continuer")
        }
        "session closed: resume to continue" => tr("session closed, resume to continue", "session fermée, reprends pour continuer"),
        "turn interrupted" | "tour interrompu" => tr("turn interrupted", "tour interrompu"),
        "three turns in a row with no action and no answer" | "trois tours de suite sans action ni réponse" => {
            tr("three turns in a row with no action and no answer", "trois tours de suite sans action ni réponse")
        }
        "three turns in a row with no action" => tr("three turns in a row with no action", "trois tours de suite sans action"),
        "done, no check declared" | "terminé, sans vérification déclarée" => tr("done, no check declared", "terminé, sans vérification déclarée"),
        "checks passed" => tr("checks passed", "vérifications réussies"),
        "checks failing and worktree unchanged, three times in a row" => {
            tr("checks failing and files unchanged, three times in a row", "vérifications en échec et fichiers inchangés, trois fois de suite")
        }
        "cannot run the checks: no background commands on this machine" => {
            tr("the checks can’t run: no background commands on this machine", "vérifications impossibles : pas de commandes d'arrière-plan sur cette machine")
        }
        other => limit(other).unwrap_or(other),
    };
    Some(said.to_string())
}

/// Ce que la fenêtre dit d'un appel d'objectif refusé ou perdu : une phrase dans sa langue, jamais
/// le texte brut du harness quand il est connu. Un texte inconnu suit une phrase qui le présente.
pub fn goal_call_error(text: &str) -> String {
    let t = text.trim();
    let whole = |s: &str| {
        let s = sentence(s);
        if s.ends_with(['.', '!', '?']) { s } else { format!("{s}.") }
    };
    if let Some(known) = goal_refusal(t.strip_suffix('.').unwrap_or(t)).filter(|said| said != t.trim_start_matches("goal: ")) {
        return whole(&known);
    }
    if let Some(said) = session_refusal(t) {
        return said.into();
    }
    if t == MASKED {
        return tr(
            "The harness refused this request without saying why. Send a message to the session, then set the goal again.",
            "Le harness a refusé cette demande sans dire pourquoi. Envoie un message à la session, puis redéfinis l'objectif.",
        )
        .into();
    }
    tr_format!("The goal request failed: {}", "La demande d'objectif a échoué : {}", whole(t))
}

/// La raison est masquée par un harness d'avant `goalProtocol: 2` : dire quoi faire.
const MASKED: &str = "request refused: the diagnostic contained client data";

/// Pourquoi le harness ne rouvre pas une session, ou n'y fait rien pour l'instant ; `None` : un
/// autre refus.
pub fn session_refusal(text: &str) -> Option<&'static str> {
    let t = text.trim();
    if GONE.is_match(t) {
        return Some(tr("This session no longer exists in the harness.", "Cette session n'existe plus dans le harness."));
    }
    if BUSY.is_match(t) {
        return Some(tr("Another operation is running on this session. Try again in a moment.", "Une autre opération est en cours sur cette session. Réessaie dans un instant."));
    }
    Some(match t {
        "this task is prepared: send its first message through harness_start" | "no engine has run for this task yet: send it a message first" => {
            tr("This session hasn't started yet: send it a message first.", "Cette session n'a pas encore démarré : envoie-lui d'abord un message.")
        }
        "the task did not start: open a new session" => tr("This session never started: open a new one.", "Cette session n'a jamais démarré : ouvre-en une nouvelle."),
        "a worker launched in another project no longer reopens" => tr(
            "This session was started by another one in a different project: it can't be reopened.",
            "Cette session a été lancée par une autre dans un autre projet : elle ne se rouvre plus.",
        ),
        "the session is closing: try again in a moment" | "the task is over" => tr("The session is closing. Try again in a moment.", "La session se ferme. Réessaie dans un instant."),
        "the task is already working" => tr("A turn is already running in this session.", "Un tour est déjà en cours dans cette session."),
        "an operation is running between turns" => tr("Another operation is running on this session. Try again in a moment.", "Une autre opération est en cours sur cette session. Réessaie dans un instant."),
        _ => return None,
    })
}

/// Une session fermée, sur un harness qui ne la rouvre pas lui-même pour un objectif.
pub fn goal_needs_open_session() -> &'static str {
    tr(
        "This session is closed. Send it a message to reopen it, then set the goal.",
        "Cette session est fermée. Envoie-lui un message pour la rouvrir, puis définis l'objectif.",
    )
}

/// Un objectif refusé par le harness, préfixé (`goal: …`) ou non ; `None` : une autre erreur.
pub fn goal_refusal(text: &str) -> Option<String> {
    let t = text.trim();
    let (named, t) = t.strip_prefix("goal: ").map_or((false, t), |rest| (true, rest));
    let t = t.strip_suffix('.').unwrap_or(t);
    if let Some(m) = ALREADY.captures(t) {
        let state = match &m[1] {
            "active" => tr("in progress", "en cours"),
            "paused" => tr("paused", "en pause"),
            "blocked" => tr("blocked", "bloqué"),
            "budget_limited" => tr("limit reached", "limite atteinte"),
            other => other,
        };
        return Some(tr_format!("this session already has a goal ({state}). Clear it first", "cette session a déjà un objectif ({state}). Efface-le d'abord"));
    }
    if let Some(m) = CHECKS_MAX.captures(t) {
        return Some(tr_format!("{} checks at most, none empty", "{} vérifications au plus, aucune vide", &m[1]));
    }
    if let Some(error) = t.strip_prefix("unreadable worktree state: ") {
        return Some(tr_format!("the worktree can’t be read: {error}", "worktree illisible : {error}"));
    }
    let said = match t {
        "the goal loop is disabled (runtime.goal)" | "la boucle d’objectif est désactivée (runtime.goal)" => {
            tr("goals are disabled on this harness (runtime.goal)", "les objectifs sont coupés sur ce harness (runtime.goal)")
        }
        "empty objective" | "objectif vide" => tr("the goal is empty", "l'objectif est vide"),
        "goal limits: positive values only" => tr("the limits must be above 0", "les limites doivent dépasser 0"),
        "no goal in progress" | "aucun objectif en cours" => tr("no goal in progress", "aucun objectif en cours"),
        "the goal changed" => tr(
            "the goal changed. Check the current goal before trying again",
            "l’objectif a changé. Vérifie l’objectif actuel avant de réessayer",
        ),
        "goal limit reached: create another one to continue" | "limite de l’objectif atteinte : en créer un autre pour continuer" => {
            tr("its limit is reached. Set another goal to continue", "sa limite est atteinte. Définis un autre objectif pour continuer")
        }
        "goal unreadable once created" | "unreadable goal" => tr("the goal can’t be read", "l'objectif est illisible"),
        other if named => other,
        _ => return None,
    };
    Some(said.to_string())
}

#[cfg(test)]
mod tests {
    use crate::thread::notices::describe_notice;
    use inser_core::i18n::{Language, with_language};

    fn say(kind: &str, text: &str) -> (String, String, bool) {
        describe_notice(kind, text).map(|v| (v.label, v.detail, v.danger)).unwrap_or_else(|| panic!("{kind} masqué : {text}"))
    }

    fn check(kind: &str, text: &str, en: (&str, &str), fr: (&str, &str), danger: bool) {
        for (language, (label, detail)) in [(Language::English, en), (Language::French, fr)] {
            with_language(language, || assert_eq!(say(kind, text), (label.into(), detail.into(), danger), "{kind} {text} ({language:?})"));
        }
    }

    /// `goal_turn` du Kernel, chaque branche, et la forme d'avant.
    #[test]
    fn un_tour_d_objectif() {
        for text in ["Goal: first turn.", "Objectif : premier tour."] {
            check("turn.started", text, ("First goal turn", ""), ("Premier tour de l'objectif", ""), false);
        }
        for (text, en, fr) in [
            ("Goal: retry 2.", "", ""),
            ("Objectif : relance 2.", "", ""),
            ("Goal: retry 2, checks failed.", "checks failed", "vérifications en échec"),
            ("Objectif : relance 2, vérifications en échec.", "checks failed", "vérifications en échec"),
            ("Goal: retry 2, worktree unchanged.", "files unchanged", "fichiers inchangés"),
        ] {
            check("turn.started", text, ("Goal continuation 2", en), ("Relance 2 de l'objectif", fr), false);
        }
    }

    #[test]
    fn dev_ins_202_le_bilan_ne_recompte_pas_une_relance() {
        for text in ["Goal: retry 2, limit reached, wrap-up requested.", "Objectif : relance 2, limite atteinte, bilan demandé."] {
            check("turn.started", text, ("Goal wrap-up", "limit reached"), ("Bilan de l’objectif", "limite atteinte"), false);
        }
    }

    /// `goal_status` du Kernel avec chaque raison de `harness/goal/{mod,checks}.rs`, et la forme d'avant.
    /// Bloqué ou en erreur : en rouge ; rien d'autre.
    #[test]
    fn un_etat_d_objectif_et_sa_raison() {
        type Case = (&'static str, (&'static str, &'static str), (&'static str, &'static str), bool);
        let cases: &[Case] = &[
            ("Goal active.", ("Goal resumed", ""), ("Objectif repris", ""), false),
            ("Objectif actif.", ("Goal resumed", ""), ("Objectif repris", ""), false),
            ("Goal paused: paused", ("Goal paused", ""), ("Objectif en pause", ""), false),
            ("Objectif en pause : mis en pause", ("Goal paused", ""), ("Objectif en pause", ""), false),
            ("Goal cleared: cleared", ("Goal cleared", ""), ("Objectif effacé", ""), false),
            ("Objectif effacé : effacé", ("Goal cleared", ""), ("Objectif effacé", ""), false),
            ("Goal paused: session reopened: resume to continue", ("Goal paused", "session reopened, resume to continue"), ("Objectif en pause", "session rouverte, reprends pour continuer"), false),
            ("Objectif en pause : session rouverte : reprendre pour continuer", ("Goal paused", "session reopened, resume to continue"), ("Objectif en pause", "session rouverte, reprends pour continuer"), false),
            ("Goal paused: turn interrupted", ("Goal paused", "turn interrupted"), ("Objectif en pause", "tour interrompu"), false),
            ("Goal paused: the turn failed: boom: x", ("Goal paused", "the turn failed: boom: x"), ("Objectif en pause", "le tour a échoué : boom: x"), false),
            ("Goal paused: the turn could not start: boom", ("Goal paused", "the turn could not start: boom"), ("Objectif en pause", "le tour n'a pas pu démarrer : boom"), false),
            ("Goal active: limit reached: time", ("Goal limit reached", "time is up · one last turn to sum up"), ("Limite de l'objectif atteinte", "durée écoulée · un dernier tour pour le bilan"), false),
            ("Goal limit reached: limit reached: continuations", ("Goal limit reached", "all continuations used"), ("Limite de l'objectif atteinte", "toutes les relances utilisées"), false),
            ("Goal limit reached: limit reached: tokens", ("Goal limit reached", "all tokens used"), ("Limite de l'objectif atteinte", "tous les jetons utilisés"), false),
            ("Objectif limite atteinte : relances épuisées", ("Goal limit reached", "all continuations used"), ("Limite de l'objectif atteinte", "toutes les relances utilisées"), false),
            ("Goal limit reached.", ("Goal limit reached", ""), ("Limite de l'objectif atteinte", ""), false),
            ("Goal reached: done, no check declared", ("Goal reached", "done, no check declared"), ("Objectif atteint", "terminé, sans vérification déclarée"), false),
            ("Objectif atteint : terminé, sans vérification déclarée", ("Goal reached", "done, no check declared"), ("Objectif atteint", "terminé, sans vérification déclarée"), false),
            ("Goal reached: checks passed", ("Goal reached", "checks passed"), ("Objectif atteint", "vérifications réussies"), false),
            ("Goal blocked: checks failing and worktree unchanged, three times in a row", ("Goal blocked", "checks failing and files unchanged, three times in a row"), ("Objectif bloqué", "vérifications en échec et fichiers inchangés, trois fois de suite"), true),
            ("Goal blocked: three turns in a row with no action", ("Goal blocked", "three turns in a row with no action"), ("Objectif bloqué", "trois tours de suite sans action"), true),
            // Le modèle dit lui-même ce qui le bloque : ses mots, même sur plusieurs lignes.
            ("Goal blocked: Need the API key.\nAsk Ana: she has it.", ("Goal blocked", "Need the API key.\nAsk Ana: she has it"), ("Objectif bloqué", "Need the API key.\nAsk Ana: she has it"), true),
            ("Objectif bloqué : il faut le réseau", ("Goal blocked", "il faut le réseau"), ("Objectif bloqué", "il faut le réseau"), true),
            ("Goal in error: three turns in a row with no action and no answer", ("Goal failed", "three turns in a row with no action and no answer"), ("Objectif en erreur", "trois tours de suite sans action ni réponse"), true),
            ("Goal in error: cannot run the checks: no background commands on this machine", ("Goal failed", "the checks can’t run: no background commands on this machine"), ("Objectif en erreur", "vérifications impossibles : pas de commandes d'arrière-plan sur cette machine"), true),
            ("Objectif en erreur : trois tours de suite sans action ni réponse", ("Goal failed", "three turns in a row with no action and no answer"), ("Objectif en erreur", "trois tours de suite sans action ni réponse"), true),
        ];
        for (text, en, fr, danger) in cases {
            check("goal.status", text, *en, *fr, *danger);
        }
        // Un état que cette version ne connaît pas : le texte du harness, entier.
        assert_eq!(say("goal.status", "Goal archived: x"), ("Goal archived: x".into(), String::new(), false));
    }

    /// `goal.claimed` et `goal.checked` du Kernel, et les phrases d'avant.
    #[test]
    fn une_declaration_et_ses_verifications() {
        for text in ["The model says the goal is reached.", "Objectif déclaré atteint par le modèle."] {
            check("goal.claimed", text, ("The model says the goal is reached", ""), ("Le modèle déclare l'objectif atteint", ""), false);
        }
        check("goal.checked", "Goal checks passed.", ("Goal checks passed", ""), ("Vérifications de l'objectif réussies", ""), false);
        for text in ["Goal checks failed.", "Vérifications de l’objectif en échec."] {
            check("goal.checked", text, ("Goal checks failed", ""), ("Vérifications de l'objectif en échec", ""), false);
        }
        check(
            "goal.checked",
            "Goal checks not run again: worktree unchanged.",
            ("Goal checks not run again", "files unchanged"),
            ("Vérifications de l'objectif non relancées", "fichiers inchangés"),
            false,
        );
    }

    /// Chaque refus de `set_goal` et `control_goal_said`, avec le préfixe de `HarnessError::Goal`.
    #[test]
    fn un_objectif_refuse() {
        for (text, en, fr) in [
            ("the goal loop is disabled (runtime.goal)", "goals are disabled on this harness (runtime.goal)", "les objectifs sont coupés sur ce harness (runtime.goal)"),
            ("la boucle d’objectif est désactivée (runtime.goal)", "goals are disabled on this harness (runtime.goal)", "les objectifs sont coupés sur ce harness (runtime.goal)"),
            ("empty objective", "the goal is empty", "l'objectif est vide"),
            ("checks: at most 8 non-empty commands", "8 checks at most, none empty", "8 vérifications au plus, aucune vide"),
            ("goal limits: positive values only", "the limits must be above 0", "les limites doivent dépasser 0"),
            ("a goal is already in progress (active): clear it first", "this session already has a goal (in progress). Clear it first", "cette session a déjà un objectif (en cours). Efface-le d'abord"),
            ("a goal is already in progress (budget_limited): clear it first", "this session already has a goal (limit reached). Clear it first", "cette session a déjà un objectif (limite atteinte). Efface-le d'abord"),
            ("un objectif est déjà en cours (paused) : l’effacer d’abord", "this session already has a goal (paused). Clear it first", "cette session a déjà un objectif (en pause). Efface-le d'abord"),
            ("no goal in progress", "no goal in progress", "aucun objectif en cours"),
            ("goal limit reached: create another one to continue", "its limit is reached. Set another goal to continue", "sa limite est atteinte. Définis un autre objectif pour continuer"),
            ("unreadable goal", "the goal can’t be read", "l'objectif est illisible"),
            ("goal unreadable once created", "the goal can’t be read", "l'objectif est illisible"),
            ("unreadable worktree state: boom", "the worktree can’t be read: boom", "worktree illisible : boom"),
        ] {
            for text in [text.to_string(), format!("goal: {text}")] {
                check("turn.failed", &text, ("Goal rejected", en), ("Objectif refusé", fr), true);
            }
        }
        // Un refus inconnu garde ses mots ; un tour en échec sans rapport n'est pas un objectif refusé.
        check("turn.failed", "goal: unknown task desk-1", ("Goal rejected", "unknown task desk-1"), ("Objectif refusé", "unknown task desk-1"), true);
        check("turn.failed", "deadline", ("Turn failed", "deadline"), ("Échec du tour", "deadline"), true);
    }

    /// Les refus de `harness_goal_set` et `harness_goal_control` : une phrase entière, dans la
    /// langue de la fenêtre, sans l'identifiant de la tâche ni le texte masqué du Kernel.
    #[test]
    fn un_appel_refuse_se_lit_dans_la_langue_de_la_fenetre() {
        use super::goal_call_error;
        for (text, en, fr) in [
            ("task desk-1798224300000-169797603a7c unknown in this app window", "This session no longer exists in the harness.", "Cette session n'existe plus dans le harness."),
            ("task desk-1798224300000-169797603a7c is missing from the journal", "This session no longer exists in the harness.", "Cette session n'existe plus dans le harness."),
            ("goal: a goal is already in progress (paused): clear it first", "This session already has a goal (paused). Clear it first.", "Cette session a déjà un objectif (en pause). Efface-le d'abord."),
            ("the session is closing: try again in a moment", "The session is closing. Try again in a moment.", "La session se ferme. Réessaie dans un instant."),
            ("the task did not start: open a new session", "This session never started: open a new one.", "Cette session n'a jamais démarré : ouvre-en une nouvelle."),
            ("no such account", "The goal request failed: No such account.", "La demande d'objectif a échoué : No such account."),
            ("goal: disk full", "The goal request failed: Goal: disk full.", "La demande d'objectif a échoué : Goal: disk full."),
            ("goal: the goal changed", "The goal changed. Check the current goal before trying again.", "L’objectif a changé. Vérifie l’objectif actuel avant de réessayer."),
        ] {
            for (language, said) in [(Language::English, en), (Language::French, fr)] {
                with_language(language, || assert_eq!(goal_call_error(text), said, "{text} ({language:?})"));
            }
        }
        let masked = "request refused: the diagnostic contained client data";
        for language in [Language::English, Language::French] {
            with_language(language, || assert!(!goal_call_error(masked).contains("client data")));
        }
    }
}
