//! Les sous-agents d'une tâche (port de `thread/agents.ts`), reconstruits depuis son transcript
//! comme Codescape (`thread/agents.rs`) : ils n'ont pas de session à eux, seulement des blocs
//! `agent` (`started` porte la consigne, `cell` le code, `output` sa sortie, `message` ce que
//! dit le sous-agent, `finished` son rapport et `ok`). Chacun appartient à l'appel `delegate` qui
//! l'a lancé : son id est celui de l'appel suivi de `-N` ; sinon le dernier appel `delegate` fait
//! avant son départ. Pur.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use super::notices::engine_name;
use crate::harness::{Block, Entry};

// US27 : les catégories de l'onglet Agents (enfants du tour, travailleurs) et l'arrêt d'un seul
// enfant (`harness_interrupt_agent`).
mod family;
mod stop;
// Lot 05 : plusieurs enfants d'un même appel, de moteurs différents (cohorte).
mod cohort;

pub use cohort::*;
pub use family::*;
pub use stop::*;

/// En cours, terminé, en échec, ou arrêté avant son rapport (Stop, fin ou coupure de son tour).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentStatus {
    Run,
    Done,
    Err,
    Stopped,
}

impl AgentStatus {
    /// `STATUS_LABEL`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Run => tr("In progress", "En cours"),
            Self::Done => tr("Done", "Terminé"),
            Self::Err => tr("Issue", "Incident"),
            Self::Stopped => tr("Interrupted", "Interrompu"),
        }
    }
}

/// La dernière activité d'un sous-agent : du code (`code`) ou des mots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentActivity {
    pub code: bool,
    pub text: String,
}

/// Ce qu'a fait un sous-agent, avec l'heure de son départ et de sa fin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubAgent {
    pub id: String,
    pub engine: String,
    /// Une ancienne entrée peut avoir un moteur par défaut. Seule la valeur du
    /// journal de ce départ sert à annoncer les participants d’un fil.
    pub engine_reported: bool,
    pub requested: Option<RequestedModel>,
    /// L'agent déclaré qu'il incarne (`reviewer`…) ; vide pour un moteur nu.
    pub agent: String,
    pub title: String,
    pub status: AgentStatus,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub activity: Option<AgentActivity>,
}

/// Ce qui finit un tour sans que ses sous-agents aient leur mot à dire (Codescape : `CUT_OFF`).
const CUT_OFF: [&str; 3] = ["turn.interrupted", "task.reopened", "turn.failed"];

static ANSI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]").expect("regex ANSI"));

/// Retire les séquences ANSI d'une sortie de terminal.
pub fn strip_ansi(text: &str) -> String {
    ANSI.replace_all(text, "").into_owned()
}

/// Tous les sous-agents de `entries`, dans l'ordre de leur départ. Celui qui travaille encore
/// quand sa tâche ne travaille plus (`busy` faux), ou après un tour arrêté, interrompu ou en
/// échec, passe en incident.
pub fn sub_agents(entries: &[Entry], busy: bool) -> Vec<SubAgent> {
    collect(entries, busy, false).into_iter().map(|(_, a)| a).collect()
}

/// Le tour d'une entrée, s'il est connu et non nul.
fn turn_of(entry: &Entry) -> Option<u32> {
    turn_of_raw(entry.turn)
}

fn turn_of_raw(turn: Option<i64>) -> Option<u32> {
    turn.and_then(|t| u32::try_from(t).ok()).filter(|t| *t > 0)
}

/// Les sous-agents avec le tour de leur départ. `by_turn` faux : un départ remplace le même id,
/// quel que soit son tour ([`sub_agents`]). `by_turn` vrai : seulement le même id du même tour,
/// deux enfants d'un même id sur deux tours restent distincts (US27, [`turn_children`]). Les
/// étapes suivantes ne peuvent modifier que le départ du même tour.
///
/// Lot 05 · reprise : un départ relivré pendant que l'enfant travaille le complète sans le remettre
/// à zéro (ni durée, ni activité, ni place) ; après son rapport (`finished`), plus rien ne le
/// modifie sauf un nouveau départ, qui est une relance. Un moteur absent au départ vaut `claude`
/// (Codescape) jusqu'à ce qu'une étape de l'hôte le donne ; un moteur déclaré au départ reste.
fn collect(entries: &[Entry], busy: bool, by_turn: bool) -> Vec<(Option<u32>, SubAgent)> {
    let mut agents: Vec<(Option<u32>, SubAgent)> = vec![];
    // (tour, id) des enfants qui ont rendu leur rapport,.
    let mut reported: HashSet<(Option<u32>, String)> = HashSet::new();
    let given = |engine: &Option<String>| engine.clone().filter(|e| !e.trim().is_empty());
    for entry in entries {
        for block in &entry.content {
            if let Block::Notice { kind, .. } = block
                && CUT_OFF.contains(&kind.as_str())
            {
                for (_, a) in agents.iter_mut().filter(|(_, a)| a.status == AgentStatus::Run) {
                    a.status = AgentStatus::Stopped;
                    a.ended_at = Some(entry.ts_ms);
                }
                continue;
            }
            let Block::Agent { agent_id, step, engine, agent, title, text, ok } = block else { continue };
            let text = text.clone().unwrap_or_default();
            if step == "started" {
                let turn = turn_of(entry);
                let k = (turn, agent_id.clone());
                if let Some((_, same)) = agents.iter_mut().find(|(t, a)| &a.id == agent_id && *t == turn && a.status == AgentStatus::Run) {
                    // Le même départ relivré : il complète, il ne remet rien à zéro.
                    if let Some(engine) = given(engine).filter(|_| !same.engine_reported) {
                        same.engine = engine;
                        same.engine_reported = true;
                    }
                    if let Some(title) = title.clone().filter(|t| !t.trim().is_empty()) {
                        same.title = title;
                    }
                    if let Some(role) = agent.clone().filter(|r| !r.trim().is_empty()) {
                        same.agent = role;
                    }
                    continue;
                }
                agents.retain(|(t, a)| &a.id != agent_id || (by_turn && *t != turn));
                reported.remove(&k);
                let reported_engine = given(engine);
                agents.push((turn, SubAgent {
                    id: agent_id.clone(),
                    requested: None,
                    engine_reported: reported_engine.is_some(),
                    engine: reported_engine.unwrap_or_else(|| "claude".into()),
                    agent: agent.clone().unwrap_or_default(),
                    title: title.clone().unwrap_or_default(),
                    status: AgentStatus::Run,
                    started_at: entry.ts_ms,
                    ended_at: None,
                    activity: None,
                }));
                continue;
            }
            let Some((started, found)) = agents.iter_mut().rev().find(|(t, a)| {
                &a.id == agent_id && (!by_turn || *t == turn_of(entry))
            }) else { continue };
            if started.zip(turn_of(entry)).is_some_and(|(a, b)| a != b) {
                continue;
            }
            let k = (*started, agent_id.clone());
            // Après son rapport, une étape relivrée ou tardive ne change plus rien.
            if reported.contains(&k) {
                continue;
            }
            if let Some(engine) = given(engine).filter(|_| !found.engine_reported) {
                found.engine = engine;
                found.engine_reported = true;
            }
            match step.as_str() {
                "cell" => found.activity = Some(AgentActivity { code: true, text }),
                "message" => found.activity = Some(AgentActivity { code: false, text }),
                "finished" => {
                    found.status = match ok {
                        Some(false) if stopped(&text) => AgentStatus::Stopped,
                        Some(false) => AgentStatus::Err,
                        _ => AgentStatus::Done,
                    };
                    found.ended_at = Some(entry.ts_ms);
                    if !text.is_empty() {
                        found.activity = Some(AgentActivity { code: false, text });
                    }
                    reported.insert(k);
                }
                // Une sortie appartient à la cellule d'avant, qui dit mieux ce qu'elle a fait.
                _ => {}
            }
        }
    }
    if !busy {
        let last = entries.last().map_or(0, |e| e.ts_ms);
        for (_, a) in agents.iter_mut().filter(|(_, a)| a.status == AgentStatus::Run) {
            a.status = AgentStatus::Stopped;
            a.ended_at = Some(last);
        }
    }
    if !agents.is_empty() {
        let calls = cohort::requested_calls(entries);
        for (turn, agent) in &mut agents {
            if agent.engine_reported {
                agent.requested = RequestedModel::resolve(&calls, *turn, agent);
            }
        }
    }
    agents
}

/// L'appel `delegate` que nomme l'id d'un sous-agent (`<appel>-N`).
fn own_call(agent_id: &str) -> Option<&str> {
    let at = agent_id.rfind('-')?;
    let (head, tail) = (&agent_id[..at], &agent_id[at + 1..]);
    (!head.is_empty() && !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit())).then_some(head)
}

/// Les sous-agents de chaque appel `delegate`, par l'id de l'appel (un appel sans sous-agent :
/// liste vide). Ordre des appels : celui du fil.
pub fn delegate_groups(entries: &[Entry], busy: bool) -> indexmap::IndexMap<String, Vec<SubAgent>> {
    let mut groups = indexmap::IndexMap::<String, Vec<SubAgent>>::new();
    for ((_, id), agents) in turn_delegate_groups(entries, busy) {
        groups.entry(id).or_default().extend(agents);
    }
    groups
}

pub(super) fn turn_delegate_groups(entries: &[Entry], busy: bool) -> indexmap::IndexMap<(Option<i64>, String), Vec<SubAgent>> {
    let all: HashMap<_, _> = collect(entries, busy, true).into_iter().map(|(turn, a)| ((turn, a.id.clone()), a)).collect();
    let mut groups = indexmap::IndexMap::<(Option<i64>, String), Vec<SubAgent>>::new();
    // Tous les appels d'abord : un enfant journalisé avant l'appel qui le nomme le rejoint.
    for entry in entries {
        for block in &entry.content {
            if let Block::ToolUse { id, name, .. } = block
                && name == "delegate"
            {
                groups.entry((entry.turn, id.clone())).or_default();
            }
        }
    }
    let mut calls = HashMap::new();
    for entry in entries {
        let turn = entry.turn;
        for block in &entry.content {
            match block {
                Block::ToolUse { id, name, .. } if name == "delegate" => {
                    calls.insert(turn, id.clone());
                }
                Block::Agent { agent_id, step, .. } if step == "started" => {
                    let owner = own_call(agent_id)
                        .map(str::to_string)
                        .filter(|id| groups.contains_key(&(turn, id.clone())))
                        .or_else(|| calls.get(&turn).cloned());
                    if let (Some(agent), Some(owner)) = (all.get(&(turn_of(entry), agent_id.clone())), owner)
                        && let Some(group) = groups.get_mut(&(turn, owner))
                        && !group.iter().any(|a| a.id == *agent_id)
                    {
                        group.push(agent.clone());
                    }
                }
                _ => {}
            }
        }
    }
    groups
}

/// « Codex », ou « Codex · reviewer » pour un agent déclaré.
pub fn runner(a: &SubAgent) -> String {
    if a.agent.is_empty() { engine_name(&a.engine) } else { format!("{} · {}", engine_name(&a.engine), strip_ansi(&a.agent)) }
}

/// Le nom d'un sous-agent : son titre, sinon « moteur · rôle ».
pub fn agent_name(a: &SubAgent) -> String {
    if a.title.trim().is_empty() { runner(a) } else { display_title(strip_ansi(&a.title).trim()) }
}

/// Codex nomme ses sous-agents par un chemin (« ai_news », « equipe/puces ») : ses mots, avec une
/// capitale (T3 Code : `formatSubagentDisplayTitle`). Un vrai titre reste tel quel.
fn display_title(title: &str) -> String {
    let path = title.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '/'));
    let name = title.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    if !path || name.is_empty() {
        return title.to_string();
    }
    let capital = |word: &str| word.chars().next().map(|c| c.to_ascii_uppercase()).into_iter().chain(word.chars().skip(1)).collect::<String>();
    name.split('_').filter(|w| !w.is_empty()).map(capital).collect::<Vec<_>>().join(" ")
}

static STOPPED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\[Stopped before its report \((.*?)\): its engine and its cell were stopped;[^\]]*\]").expect("regex arrêt")
});
/// Ce que Bash écrit à la place du rapport d'un sous-agent que la fin du tour a coupé.
const CUT_SHORT: &str = "Stopped: the turn ended before this sub-agent.";

/// Le « rapport » d'un sous-agent arrêté : la note du harness, pas un échec.
fn stopped(text: &str) -> bool {
    text.trim() == CUT_SHORT || STOPPED.is_match(text)
}

static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").expect("regex espaces"));

/// Sa dernière activité sur une ligne : la première ligne parlante du code, sinon de ses mots.
pub fn activity_line(a: &SubAgent) -> String {
    let Some(activity) = &a.activity else { return String::new() };
    // Sa ligne dit déjà l'arrêt.
    if activity.text.trim() == CUT_SHORT {
        return String::new();
    }
    // La note anglaise du harness pour un sous-agent arrêté, dite en français.
    if let Some(m) = STOPPED.captures(&activity.text) {
        return tr_format!(
            "Stopped before reporting ({}). Only the last complete message was saved.",
            "Arrêté avant son rapport ({}) : seul son dernier message complet est gardé.",
            &m[1]
        );
    }
    if let Some(query) = searched(&activity.text).filter(|_| activity.code) {
        return tr_format!("Web search · {}", "Recherche web · {}", SPACES.replace_all(query, " "));
    }
    let clean = strip_ansi(&activity.text);
    let mut lines = clean.split('\n').map(str::trim);
    let line = if activity.code { lines.find(|l| !l.is_empty() && !l.starts_with('#')) } else { lines.find(|l| !l.is_empty()) };
    SPACES.replace_all(line.unwrap_or(""), " ").into_owned()
}

/// Un lot : « 3 sous-agents » et « 1 en cours · 1 en échec », ou « Terminés ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchSummary {
    pub title: String,
    pub running: usize,
    pub failed: usize,
    pub interrupted: usize,
    pub status: String,
}

pub fn batch_summary(agents: &[SubAgent]) -> BatchSummary {
    batch_summary_with_stops(agents, |_| false)
}

/// Un arrêt confirmé peut précéder le dernier bloc. Le Kernel le termine avec ok=false,
/// donc le statut du bloc seul ne permet pas de le distinguer d’un incident.
pub fn batch_summary_with_stops(agents: &[SubAgent], interrupted_by_user: impl Fn(&SubAgent) -> bool) -> BatchSummary {
    let (mut running, mut failed, mut interrupted) = (0, 0, 0);
    for agent in agents {
        if interrupted_by_user(agent) {
            interrupted += 1;
        } else {
            match agent.status {
                AgentStatus::Run => running += 1,
                AgentStatus::Err => failed += 1,
                AgentStatus::Stopped => interrupted += 1,
                AgentStatus::Done => {}
            }
        }
    }
    let mut parts = vec![];
    if running > 0 {
        parts.push(tr_format!("{running} in progress", "{running} en cours"));
    }
    if failed > 0 {
        parts.push(tr_format!("{failed} failed", "{failed} en échec"));
    }
    if interrupted > 0 {
        parts.push(if interrupted == 1 {
            tr("1 interrupted", "1 interrompu").to_string()
        } else {
            tr_format!("{interrupted} interrupted", "{interrupted} interrompus")
        });
    }
    BatchSummary {
        interrupted,
        title: if agents.len() == 1 { tr("1 subagent", "1 sous-agent").into() } else { tr_format!("{} subagents", "{} sous-agents", agents.len()) },
        running,
        failed,
        status: if !parts.is_empty() {
            parts.join(" · ")
        } else if agents.len() == 1 {
            tr("Completed", "Terminé").into()
        } else {
            tr("Completed", "Terminés").into()
        },
    }
}

/// Les sous-agents de l'onglet Agents, les plus récents d'abord : en cours, puis les précédents.
pub fn roster(agents: &[SubAgent]) -> (Vec<SubAgent>, Vec<SubAgent>) {
    let recent = agents.iter().rev();
    let active = recent.clone().filter(|a| a.status == AgentStatus::Run).cloned().collect();
    let previous = recent.filter(|a| a.status != AgentStatus::Run).cloned().collect();
    (active, previous)
}

/// Une étape de la fiche d'un sous-agent : son nom, son texte coupé à 4000 caractères.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentStep {
    pub key: String,
    pub step: String,
    pub label: &'static str,
    pub text: String,
    pub cut: bool,
}

/// La requête d'une recherche web, telle que Bash l'écrit dans les étapes de ses sous-agents.
fn searched(text: &str) -> Option<&str> {
    text.strip_prefix("Web search: ").map(str::trim).filter(|query| !query.is_empty())
}

fn step_label(step: &str) -> &'static str {
    match step {
        "started" => tr("Prompt", "Consigne"),
        "cell" => "Code",
        "output" => tr("Output", "Sortie"),
        "message" => tr("Activity", "Activité"),
        _ => tr("Result", "Résultat"),
    }
}

/// Au plus `max` caractères (Codescape : `bounded`), sans séquence ANSI ; `true` : coupé.
pub fn bounded(text: &str, max: usize) -> (String, bool) {
    let clean = strip_ansi(text);
    if clean.chars().count() > max {
        (format!("{}…", clean.chars().take(max).collect::<String>()), true)
    } else {
        (clean, false)
    }
}

/// Les étapes d'un sous-agent qui ont un texte, dans l'ordre du journal.
pub fn agent_steps(entries: &[Entry], id: &str) -> Vec<AgentStep> {
    steps(entries.iter(), id)
}

/// Une fiche ancienne garde les seules étapes de son tour, même après réutilisation de l’id.
pub fn turn_agent_steps(entries: &[Entry], id: &str, turn: Option<u32>) -> Vec<AgentStep> {
    steps(entries.iter().filter(|e| turn_of(e) == turn), id)
}

fn steps<'a>(entries: impl Iterator<Item = &'a Entry>, id: &str) -> Vec<AgentStep> {
    let mut steps = vec![];
    for entry in entries {
        for (k, block) in entry.content.iter().enumerate() {
            let Block::Agent { agent_id, step, text: Some(text), .. } = block else { continue };
            if agent_id != id || text.trim().is_empty() {
                continue;
            }
            // Une recherche web de Bash : sa requête, pas du code.
            let query = searched(text).filter(|_| step == "cell");
            let (step, label) = if query.is_some() { ("search", tr("Web search", "Recherche web")) } else { (step.as_str(), step_label(step)) };
            let (text, cut) = bounded(query.unwrap_or(text), 4000);
            steps.push(AgentStep { key: format!("{}:{k}", entry.seq), step: step.into(), label, text, cut });
        }
    }
    steps
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::harness::{Executor, Role};

    pub(crate) fn at(seq: i64, ts: i64, role: Role, content: Vec<Block>) -> Entry {
        Entry { v: 1, seq, ts_ms: ts, turn: None, role, message: None, content, origin: None }
    }

    fn delegate(seq: i64, id: &str, ts: i64) -> Entry {
        at(seq, ts, Role::Assistant, vec![Block::ToolUse { id: id.into(), name: "delegate".into(), input: serde_json::json!({}), executor: Executor::Harness }])
    }

    #[derive(Default)]
    struct A<'a> {
        id: &'a str,
        step: &'a str,
        engine: Option<&'a str>,
        title: Option<&'a str>,
        text: Option<&'a str>,
        ok: Option<bool>,
    }

    fn agent(seq: i64, ts: i64, a: A) -> Entry {
        at(
            seq,
            ts,
            Role::System,
            vec![Block::Agent {
                agent_id: a.id.into(),
                step: a.step.into(),
                engine: a.engine.map(Into::into),
                agent: None,
                title: a.title.map(Into::into),
                text: a.text.map(Into::into),
                ok: a.ok,
            }],
        )
    }

    fn notice(seq: i64, kind: &str, ts: i64) -> Entry {
        at(seq, ts, Role::System, vec![Block::Notice { kind: kind.into(), text: String::new() }])
    }

    /// Le journal du test de Codescape.
    fn journal() -> Vec<Entry> {
        vec![
            delegate(1, "d1", 1000),
            agent(2, 2000, A { id: "a", step: "started", engine: Some("codex"), title: Some("Revue"), text: Some("Relis"), ..Default::default() }),
            agent(3, 2500, A { id: "b", step: "started", engine: Some("claude"), title: Some("Audit"), ..Default::default() }),
            agent(4, 3000, A { id: "a", step: "cell", text: Some("print(2)"), ..Default::default() }),
            agent(5, 4000, A { id: "a", step: "finished", ok: Some(true), text: Some("Rien à redire."), ..Default::default() }),
        ]
    }

    /// « les sous-agents sont regroupés sous leur appel delegate et coupés quand la tâche s'arrête »
    #[test]
    fn regroupes_sous_leur_appel() {
        let groups = delegate_groups(&journal(), true);
        let group = &groups["d1"];
        assert_eq!(group.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(group[0].status, AgentStatus::Done);
        assert_eq!(group[0].activity, Some(AgentActivity { code: false, text: "Rien à redire.".into() }));
        assert_eq!((group[0].started_at, group[0].ended_at), (2000, Some(4000)));
        assert_eq!(group[1].status, AgentStatus::Run);
        assert_eq!(runner(&group[0]), "Codex");
        let settled = delegate_groups(&journal(), false);
        assert_eq!((settled["d1"][1].status, settled["d1"][1].ended_at), (AgentStatus::Stopped, Some(4000)));
    }

    /// « l'id du sous-agent nomme son appel, même quand un autre appel a suivi »
    #[test]
    fn id_nomme_son_appel() {
        let groups = delegate_groups(
            &[
                delegate(1, "toolu_1", 0),
                delegate(2, "toolu_2", 10),
                agent(3, 20, A { id: "toolu_1-1", step: "started", engine: Some("codex"), title: Some("Premier"), ..Default::default() }),
                agent(4, 30, A { id: "toolu_2-1", step: "started", engine: Some("claude"), title: Some("Second"), ..Default::default() }),
            ],
            true,
        );
        assert_eq!(groups["toolu_1"].iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["Premier"]);
        assert_eq!(groups["toolu_2"].iter().map(|a| a.title.as_str()).collect::<Vec<_>>(), ["Second"]);
    }

    /// Un tour arrêté, interrompu ou en échec coupe ses sous-agents encore en cours : interrompus,
    /// comme dans T3 Code, pas en échec (AC-2.3).
    #[test]
    fn tour_arrete_interrompt_ses_sous_agents() {
        for kind in ["turn.failed", "turn.interrupted", "task.reopened"] {
            let mut e = journal();
            e.push(notice(6, kind, 5000));
            let agents = sub_agents(&e, true);
            assert_eq!(
                agents.iter().map(|a| (a.status, a.ended_at)).collect::<Vec<_>>(),
                [(AgentStatus::Done, Some(4000)), (AgentStatus::Stopped, Some(5000))]
            );
        }
        let mut e = journal();
        e.push(notice(6, "turn.finished", 5000));
        assert_eq!(sub_agents(&e, true)[1].status, AgentStatus::Run);
        let mut e = journal();
        e.push(agent(6, 6000, A { id: "a", step: "started", engine: Some("codex"), title: Some("Revue 2"), ..Default::default() }));
        let again = sub_agents(&e, true);
        assert_eq!(
            again.iter().map(|a| (a.id.as_str(), a.title.as_str(), a.status)).collect::<Vec<_>>(),
            [("b", "Audit", AgentStatus::Run), ("a", "Revue 2", AgentStatus::Run)]
        );
    }

    /// « un échec rendu par le harness est un incident ; un moteur absent est Claude »
    #[test]
    fn echec_est_un_incident() {
        let agents = sub_agents(
            &[
                agent(1, 0, A { id: "x", step: "started", title: Some(""), ..Default::default() }),
                agent(2, 10, A { id: "x", step: "finished", ok: Some(false), text: Some("cell_limit"), ..Default::default() }),
            ],
            true,
        );
        let a = &agents[0];
        assert_eq!((a.engine.as_str(), a.status, a.ended_at), ("claude", AgentStatus::Err, Some(10)));
        assert_eq!(a.status.label(), "Issue");
        assert_eq!(agent_name(a), "Claude Code");
        assert_eq!(agent_name(&SubAgent { agent: "reviewer".into(), ..a.clone() }), "Claude Code · reviewer");
        assert_eq!(agent_name(&SubAgent { title: "  Revue  ".into(), ..a.clone() }), "Revue");
    }

    #[test]
    fn une_recherche_d_un_sous_agent_n_est_pas_du_code() {
        let step = |step: &str, text: &str| Block::Agent {
            agent_id: "agents-1-1-1".into(), step: step.into(), engine: Some("codex".into()), agent: None,
            title: (step == "started").then(|| "chips".into()), text: (!text.is_empty()).then(|| text.into()), ok: None,
        };
        let log = [
            delegate(1, "agents-1-1", 1),
            at(2, 2, Role::System, vec![step("started", "")]),
            at(3, 3, Role::System, vec![step("cell", "Web search: puces  IA")]),
            at(4, 4, Role::System, vec![step("cell", "ls -la")]),
        ];
        let steps = agent_steps(&log, "agents-1-1-1");
        let seen: Vec<_> = steps.iter().map(|s| (s.step.as_str(), s.label, s.text.as_str())).collect();
        assert_eq!(seen, [("search", "Web search", "puces  IA"), ("cell", "Code", "ls -la")]);
        assert_eq!(activity_line(&delegate_groups(&log[..3], true)["agents-1-1"][0]), "Web search · puces IA");
        assert_eq!(activity_line(&delegate_groups(&log, true)["agents-1-1"][0]), "ls -la");
    }

    #[test]
    fn un_chemin_de_codex_devient_un_nom() {
        for (title, shown) in [("ai_news", "Ai News"), ("equipe/puces_ia", "Puces Ia"), ("Audit distant", "Audit distant"), ("Run sleep command", "Run sleep command"), ("", "")] {
            assert_eq!(display_title(title), shown, "{title}");
        }
    }

    /// « la dernière activité : le code d'une cellule, sinon les mots, sur une ligne »
    #[test]
    fn derniere_activite() {
        let agents = sub_agents(
            &[
                agent(1, 0, A { id: "a", step: "started", engine: Some("codex"), title: Some("T"), ..Default::default() }),
                agent(2, 1, A { id: "a", step: "cell", text: Some("# lire\n\nprint(open('a').read())"), ..Default::default() }),
                agent(3, 2, A { id: "a", step: "output", text: Some("contenu"), ..Default::default() }),
            ],
            true,
        );
        let a = &agents[0];
        assert_eq!(activity_line(a), "print(open('a').read())");
        let with = |text: &str| SubAgent { activity: Some(AgentActivity { code: false, text: text.into() }), ..a.clone() };
        assert_eq!(activity_line(&with("\n\x1b[1mJe   relis\x1b[0m le diff\nensuite")), "Je relis le diff");
        let stopped = "dernier mot\n\n[Stopped before its report (interrompu par l'utilisateur): its engine and its cell were stopped; only its last complete message is kept, and any text it had not completed is lost.]";
        assert_eq!(activity_line(&with(stopped)), "Stopped before reporting (interrompu par l'utilisateur). Only the last complete message was saved.");
        assert_eq!(activity_line(&SubAgent { activity: None, ..a.clone() }), "");
    }

    /// Un « rapport » qui n'est que la note d'arrêt du harness n'est pas un échec ; tout autre texte, si.
    #[test]
    fn un_arret_n_est_pas_un_echec() {
        let ended = |text: &str| {
            let log = [
                delegate(1, "agents-1-1", 1),
                agent(2, 2, A { id: "agents-1-1-1", step: "started", engine: Some("claude"), title: Some("Lint"), ..Default::default() }),
                agent(3, 3, A { id: "agents-1-1-1", step: "finished", text: Some(text), ok: Some(false), ..Default::default() }),
            ];
            sub_agents(&log, true)[0].clone()
        };
        let cut = ended(CUT_SHORT);
        assert_eq!((cut.status, cut.status.label(), activity_line(&cut).as_str()), (AgentStatus::Stopped, "Interrupted", ""));
        assert_eq!(ended("[Stopped before its report (interrupted): its engine and its cell were stopped; lost.]").status, AgentStatus::Stopped);
        assert_eq!(ended("cell_limit").status, AgentStatus::Err);
    }

    /// « un lot dit combien travaillent et combien ont échoué, sinon « Terminés » »
    #[test]
    fn lot() {
        let base = sub_agents(&journal(), true)[0].clone();
        let of = |s: &[AgentStatus]| s.iter().enumerate().map(|(i, s)| SubAgent { id: i.to_string(), status: *s, ..base.clone() }).collect::<Vec<_>>();
        use AgentStatus::*;
        for current in [Run, Err] {
            let group = batch_summary_with_stops(&of(&[current, Run, Err]), |a| a.id == "0");
            assert_eq!(group.status, "1 in progress · 1 failed · 1 interrupted");
            assert_eq!((group.running, group.failed, group.interrupted), (1, 1, 1));
        }
        assert_eq!(
            batch_summary(&of(&[Run, Run, Err])),
            BatchSummary { title: "3 subagents".into(), running: 2, failed: 1, interrupted: 0, status: "2 in progress · 1 failed".into() }
        );
        assert_eq!(batch_summary(&of(&[Done, Err])).status, "1 failed");
        assert_eq!(batch_summary(&of(&[Done, Done])).status, "Completed");
    }

    /// « l'onglet Agents : en cours puis précédents, les plus récents d'abord »
    #[test]
    fn onglet_agents() {
        let (active, previous) = roster(&sub_agents(&journal(), true));
        assert_eq!(active.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["b"]);
        assert_eq!(previous.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["a"]);
    }

    fn in_turn(mut entry: Entry, turn: i64) -> Entry {
        entry.turn = Some(turn);
        entry
    }

    /// « un événement en double ne remet pas un enfant à zéro, son rapport reste final, et le
    /// moteur absent au départ est pris à l'étape de l'hôte qui le donne »
    #[test]
    fn doublons_rapport_final_et_moteur_de_l_hote() {
        let e = vec![
            in_turn(delegate(1, "d1", 1000), 3),
            in_turn(agent(2, 2000, A { id: "d1-1", step: "started", engine: Some("codex"), title: Some("Recherche"), ..Default::default() }), 3),
            in_turn(agent(3, 2100, A { id: "d1-2", step: "started", title: Some("Recherche"), ..Default::default() }), 3),
            in_turn(agent(4, 2500, A { id: "d1-1", step: "cell", text: Some("print(1)"), ..Default::default() }), 3),
            // Le même départ relivré : ni la durée ni l'activité ne repartent.
            in_turn(agent(5, 2600, A { id: "d1-1", step: "started", engine: Some("claude"), title: Some("Recherche"), ..Default::default() }), 3),
            in_turn(agent(6, 3000, A { id: "d1-1", step: "finished", ok: Some(true), text: Some("Rapport"), ..Default::default() }), 3),
            // Le rapport relivré, puis une activité tardive : rien ne change après le rapport.
            in_turn(agent(7, 3500, A { id: "d1-1", step: "finished", ok: Some(false), text: Some("Autre"), ..Default::default() }), 3),
            in_turn(agent(8, 3600, A { id: "d1-1", step: "message", text: Some("tardif"), ..Default::default() }), 3),
            in_turn(agent(9, 4000, A { id: "d1-2", step: "finished", engine: Some("opencode"), ok: Some(false), text: Some("cell_limit"), ..Default::default() }), 3),
        ];
        for agents in [sub_agents(&e, true), turn_children(&e, true).into_iter().map(|c| c.agent).collect(), delegate_groups(&e, true)["d1"].clone()] {
            let seen: Vec<_> = agents.iter().map(|a| (a.id.as_str(), a.engine.as_str(), a.status, a.started_at, a.ended_at)).collect();
            assert_eq!(seen, [("d1-1", "codex", AgentStatus::Done, 2000, Some(3000)), ("d1-2", "opencode", AgentStatus::Err, 2100, Some(4000))]);
            assert_eq!(activity_line(&agents[0]), "Rapport");
        }
        // Un moteur déclaré au départ n'est jamais remplacé par une étape suivante.
        let mut kept = e.clone();
        kept.push(in_turn(agent(10, 4100, A { id: "d1-1", step: "output", engine: Some("grok"), ..Default::default() }), 3));
        assert_eq!(sub_agents(&kept, true)[0].engine, "codex");
        // Un nouveau départ après le rapport reste une relance : il repart de zéro.
        let mut again = e;
        again.push(in_turn(agent(10, 5000, A { id: "d1-1", step: "started", engine: Some("codex"), title: Some("Recherche"), ..Default::default() }), 3));
        let a = &sub_agents(&again, true)[1];
        assert_eq!((a.id.as_str(), a.status, a.started_at, a.ended_at), ("d1-1", AgentStatus::Run, 5000, None));
    }

    /// « un enfant journalisé avant l'appel delegate qui le nomme reste dans son groupe »
    #[test]
    fn enfant_journalise_avant_son_appel() {
        let e = vec![
            in_turn(agent(1, 10, A { id: "d7-1", step: "started", engine: Some("codex"), title: Some("Astra"), ..Default::default() }), 2),
            in_turn(delegate(2, "d7", 20), 2),
            in_turn(agent(3, 30, A { id: "d7-2", step: "started", engine: Some("claude"), title: Some("Opus"), ..Default::default() }), 2),
        ];
        let groups = delegate_groups(&e, true);
        assert_eq!(groups["d7"].iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["d7-1", "d7-2"]);
        // Un id qui ne nomme aucun appel du tour, sans appel avant lui, ne rejoint aucun groupe.
        let orphan = delegate_groups(&[in_turn(agent(1, 10, A { id: "x-1", step: "started", ..Default::default() }), 2), in_turn(delegate(2, "d8", 20), 2)], true);
        assert!(orphan["d8"].is_empty());
    }

    /// « la fiche : les étapes qui ont un texte, nommées et coupées à 4000 caractères »
    #[test]
    fn fiche() {
        let long = "é".repeat(4001);
        let mut e = journal();
        e.push(agent(6, 4100, A { id: "a", step: "output", text: Some(""), ..Default::default() }));
        e.push(agent(7, 4200, A { id: "a", step: "message", text: Some("Je regarde"), ..Default::default() }));
        e.push(agent(8, 4300, A { id: "a", step: "output", text: Some(&long), ..Default::default() }));
        let steps = agent_steps(&e, "a");
        assert_eq!(
            steps.iter().map(|s| (s.label, s.text.chars().count(), s.cut)).collect::<Vec<_>>(),
            [("Prompt", 5, false), ("Code", 8, false), ("Result", 14, false), ("Activity", 10, false), ("Output", 4001, true)]
        );
        assert!(steps[4].text.ends_with('…'));
        assert_eq!(bounded("\x1b[31mrouge\x1b[0m", 4000), ("rouge".into(), false));
    }
}
