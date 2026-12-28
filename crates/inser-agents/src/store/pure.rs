//! Fonctions pures du store (exportées par `store.ts` et testées seules).

use std::collections::HashMap;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;

use super::types::*;
use crate::catalog::{Catalog, is_hidden};
use crate::derive::{delegates, ends_delta, merge_entries_into, newest_first, task_title};
use crate::harness::*;
use crate::thread::mission::{coordinator_of, worker_titles};

/// La création appartient au travailleur lui-même. Elle demeure même si la session
/// du coordinateur disparaît. Un champ absent (journal ancien ou coupé) n’atteste rien.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum KernelRole {
    Standalone,
    Worker { coordinator: String, title: Option<String> },
    Invalid,
}

impl KernelRole {
    pub(super) fn read(task: &TaskView, event: &JournalEvent) -> Option<Self> {
        if event.kind != "task.created" || event.task_id != task.task_id
            || event.payload.get("repo").and_then(Value::as_str) != Some(task.repo.as_str())
        {
            return None;
        }
        let worker = event.payload.get("worker")?;
        if worker.is_null() {
            return Some(Self::Standalone);
        }
        let Some(coordinator) = worker["coordinator"].as_str().filter(|id| desktop_task(id) && *id != task.task_id) else {
            return Some(Self::Invalid);
        };
        let title = worker["title"].as_str().filter(|s| !s.chars().any(char::is_control)).and_then(crate::catalog::clean_title);
        Some(Self::Worker { coordinator: coordinator.into(), title })
    }
}

/// Les tâches du journal (`task.created`, la plus récente d'abord), fermées : le dossier et
/// l'instance de leur création. Seules celles de la fenêtre (`desk-…`) ; une charge coupée
/// (`truncated`) donne encore son dossier. Une tâche supprimée n'a plus d'événement.
pub fn past_tasks(events: &[JournalEvent]) -> Vec<TaskView> {
    let mut tasks = journal_tasks(events);
    for task in &mut tasks {
        legacy_engine(task);
    }
    tasks.retain(|t| !t.engine.is_empty());
    tasks
}

/// Ancien journal (RPC 1 et 2) : à défaut de moteur, l'instance en tenait lieu.
/// Avec Orcharness l'identifiant de l'instance est opaque, même s'il ressemble
/// au nom d'un moteur. Attendre la version du protocole avant ce repli.
pub(super) fn legacy_engine(task: &mut TaskView) {
    if task.engine.is_empty() {
        task.engine.clone_from(&task.instance);
    }
}

pub(super) fn journal_tasks(events: &[JournalEvent]) -> Vec<TaskView> {
    let mut out: Vec<TaskView> = Vec::new();
    for e in events {
        if e.kind != "task.created" || !desktop_task(&e.task_id) || out.iter().any(|t| t.task_id == e.task_id) {
            continue;
        }
        let p = &e.payload;
        let cut = p.get("truncated").and_then(Value::as_str);
        let field = |name: &str| -> String {
            if let Some(v) = p.get(name).and_then(Value::as_str) {
                return v.to_string();
            }
            let Some(cut) = cut else { return String::new() };
            // Dans le texte coupé, la chaîne JSON qui suit `"name":` (échappements compris).
            let Ok(re) = Regex::new(&format!(r#""{}":("(?:[^"\\]|\\.)*")"#, regex::escape(name))) else {
                return String::new();
            };
            re.captures(cut)
                .and_then(|c| c.get(1))
                .and_then(|m| serde_json::from_str::<String>(m.as_str()).ok())
                .unwrap_or_default()
        };
        let repo = field("repo");
        if repo.is_empty() {
            continue;
        }
        // Une session dont le moteur n'a jamais démarré reste consultable. La reprise
        // exigera alors un choix explicite, sans lui passer l'identité de cette instance.
        let instance = field("instance");
        let engine = field("engine").trim().to_owned();
        let account = Some(field("account")).filter(|a| !a.is_empty());
        out.push(TaskView {
            task_id: e.task_id.clone(),
            repo,
            engine,
            account,
            instance,
            isolation: None,
            state: TaskState::Closed,
            error: None,
        });
    }
    out
}

/// Les sessions durables sont la liste de référence. Le journal de création ne donne que
/// les champs manquants de ses anciennes lignes, jamais une tâche absente de la liste.
pub(super) fn durable_tasks(rows: &[SessionListing], recent: Vec<TaskView>) -> (Vec<TaskView>, bool) {
    let mut created: HashMap<_, _> = recent.into_iter().map(|t| (t.task_id.clone(), t)).collect();
    let mut complete = true;
    let mut tasks = Vec::new();
    for row in rows.iter().filter(|row| desktop_task(&row.task_id)) {
        let fallback = created.remove(&row.task_id);
        let repo = row.repo.clone().filter(|v| !v.is_empty()).or_else(|| fallback.as_ref().map(|t| t.repo.clone()));
        let instance = row.instance.clone().filter(|v| !v.is_empty());
        let engine = row.engine.clone().filter(|v| !v.trim().is_empty())
            .or_else(|| fallback.filter(|t| instance.as_ref().is_none_or(|i| i == &t.instance)).map(|t| t.engine))
            .unwrap_or_default();
        let Some(repo) = repo else {
            complete = false;
            continue;
        };
        tasks.push(TaskView {
            task_id: row.task_id.clone(),
            repo,
            engine,
            account: row.account.clone(),
            instance: instance.unwrap_or_default(),
            isolation: None,
            state: TaskState::Closed,
            error: None,
        });
    }
    (tasks, complete)
}

/// Où travaille chaque tâche du journal (`task.created.inPlace`), pour celles que la fenêtre n'a
/// pas démarrées elle-même. Une charge coupée le dit encore si le champ y est.
pub fn past_placements(events: &[JournalEvent]) -> HashMap<String, Placement> {
    let mut out = HashMap::new();
    let re = Regex::new(r#""inPlace":(true|false)"#).ok();
    for e in events {
        if e.kind != "task.created" || !desktop_task(&e.task_id) || out.contains_key(&e.task_id) {
            continue;
        }
        let p = &e.payload;
        // Sans projet, Bash note un dépôt vide et `inPlace: false` : la session travaille pourtant
        // dans son propre dossier, comme au démarrage, pas dans un worktree.
        let no_project = p.get("repo").and_then(Value::as_str) == Some("");
        let in_place = match p.get("inPlace").and_then(Value::as_bool).map(|b| b || no_project) {
            Some(b) => Some(b),
            None => p
                .get("truncated")
                .and_then(Value::as_str)
                .and_then(|cut| re.as_ref()?.captures(cut))
                .and_then(|c| c.get(1))
                .map(|m| m.as_str() == "true"),
        };
        if let Some(in_place) = in_place {
            out.insert(e.task_id.clone(), if in_place { Placement::Folder } else { Placement::Worktree });
        }
    }
    out
}

/// Le mode d'une tâche d'après son journal (`journaled_mode` de termorcharness) : le dernier
/// `task.mode_changed` (`to`), sinon `permissionMode` de `task.created` (lu aussi dans un payload
/// tronqué). `None` : rien de lisible.
pub fn journaled_mode(events: &[JournalEvent]) -> Option<PermissionMode> {
    let re = Regex::new(r#""permissionMode":"([a-z]+)""#).ok();
    let mode_of = |e: &JournalEvent| -> Option<PermissionMode> {
        match e.kind.as_str() {
            "task.mode_changed" => e.payload.get("to").and_then(Value::as_str).and_then(PermissionMode::parse),
            "task.created" => match e.payload.get("permissionMode").and_then(Value::as_str) {
                Some(m) => PermissionMode::parse(m),
                None => e
                    .payload
                    .get("truncated")
                    .and_then(Value::as_str)
                    .and_then(|cut| re.as_ref()?.captures(cut))
                    .and_then(|c| c.get(1))
                    .and_then(|m| PermissionMode::parse(m.as_str())),
            },
            _ => None,
        }
    };
    let changed = events.iter().filter(|e| e.kind == "task.mode_changed").filter_map(|e| Some((e.seq, mode_of(e)?))).max_by_key(|(seq, _)| *seq);
    changed.map(|(_, m)| m).or_else(|| events.iter().filter(|e| e.kind == "task.created").find_map(mode_of))
}

/// Le modèle d'une tâche au journal (pur) : celui de l'événement le plus récent qui en porte un,
/// `task.model_selected` de son moteur (`engine`) ou `turn.queued_by_user` (`model` : `{model,
/// effort, fast}`). Un refus de restauration ultérieur annule le choix pour ce moteur.
pub fn journaled_model(events: &[JournalEvent], engine: &str) -> Option<JournaledModel> {
    let refused = format!("engine.{engine}.model_not_restored");
    let reset = events.iter().filter(|e| e.kind == refused).map(|e| e.seq).max();
    let of = |e: &JournalEvent| -> Option<JournaledModel> {
        if reset.is_some_and(|seq| e.seq <= seq) {
            return None;
        }
        let choice = match e.kind.as_str() {
            "task.model_selected" if e.payload.get("engine").and_then(Value::as_str).is_none_or(|x| x == engine) => {
                Value::Object(e.payload.clone())
            }
            "turn.queued_by_user" => e.payload.get("model").cloned().filter(|m| m.is_object())?,
            _ => return None,
        };
        let text = |k: &str| choice.get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        Some(JournaledModel { model: text("model")?, effort: text("effort"), fast: text("fast") })
    };
    events.iter().filter_map(|e| Some((e.seq, of(e)?))).max_by_key(|(seq, _)| *seq).map(|(_, m)| m)
}

/// Le modèle lu au journal ([`journaled_model`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournaledModel {
    pub model: String,
    pub effort: Option<String>,
    pub fast: Option<String>,
}

/// Le nom du checkpoint le plus récent d'un journal `checkpoint.created` (le plus récent
/// d'abord) : le tour qu'il clôt, sinon son commit ; `None` : aucun.
pub fn checkpoint_name(events: &[JournalEvent]) -> Option<String> {
    let last = events.iter().find(|e| e.kind == "checkpoint.created")?;
    if let Some(turn) = last.turn.filter(|t| *t > 0) {
        return Some(turn.to_string());
    }
    let commit = last.payload.get("commit").and_then(Value::as_str)?;
    let ok = (7..=64).contains(&commit.len()) && commit.chars().all(|c| c.is_ascii_hexdigit());
    ok.then(|| commit.to_string())
}

/// Message d'un refus, sans le secret qui vient de partir (4 caractères au moins).
pub fn scrub(text: &str, secret: Option<&str>) -> String {
    match secret.map(str::trim) {
        Some(value) if value.chars().count() >= 4 => text.split(value).collect::<Vec<_>>().join("***"),
        _ => text.to_string(),
    }
}

/// Applique une update du harness aux données (pur). Une update d'une tâche inconnue ne crée
/// pas de tâche. Rend `true` si quelque chose a changé.
pub fn apply_update(
    tasks: &mut IndexMap<String, TaskView>,
    logs: &mut HashMap<String, TaskLog>,
    cards: &mut IndexMap<String, Card>,
    u: &Update,
) -> bool {
    match u {
        Update::Entries { task_id, entries, .. } => {
            let log = logs.entry(task_id.clone()).or_default();
            if !merge_entries_into(&mut log.entries, entries) {
                return false;
            }
            let thinking = log.delta.as_ref().is_some_and(|d| d.kind == DeltaKind::Reasoning);
            if ends_delta(entries) || (thinking && delegates(entries)) {
                log.delta = None;
            }
            true
        }
        Update::Delta { task_id, kind, text } => {
            let log = match logs.get_mut(task_id) {
                Some(log) => log,
                None => logs.entry(task_id.clone()).or_default(),
            };
            match &mut log.delta {
                Some(d) if d.kind == *kind => d.text.push_str(text),
                _ => log.delta = Some(Delta { kind: *kind, text: text.clone() }),
            }
            true
        }
        Update::Status { task_id, state, error } => {
            let Some(task) = tasks.get_mut(task_id) else { return false };
            task.state = *state;
            task.error = error.clone();
            // Hors d'un tour, plus d'aperçu en cours.
            if !matches!(state, TaskState::Running | TaskState::Starting)
                && let Some(log) = logs.get_mut(task_id)
            {
                log.delta = None;
            }
            true
        }
        Update::Card { card } => {
            cards.insert(card.id.clone(), card.clone());
            true
        }
        Update::CardClosed { card_id, .. } => cards.shift_remove(card_id).is_some(),
        // Ces événements ont leur propre cycle, géré par `on_update`.
        Update::PoolChanged { .. } | Update::Question { .. } | Update::QuestionClosed { .. }
        | Update::SessionMetadataChanged { .. } | Update::TranscriptChanged { .. } => false,
    }
}

/// Ce qu'une update fait de l'écho d'une session (pur) : une entrée de l'utilisateur au-delà de
/// son départ le remplace ; un tour qui finit sans elle le retire (jamais d'écho fantôme) et le
/// rend : son message n'a pas été pris (un arrêt avant que le tour commence), il revient au
/// brouillon plutôt que de se perdre.
pub fn settle_echo(echoes: &mut HashMap<String, Echo>, u: &Update) -> Option<(String, Echo)> {
    match u {
        Update::Entries { task_id, entries, .. } => {
            if echoes.get(task_id).is_some_and(|e| entries.iter().any(|x| x.role == Role::User && x.seq > e.after_seq)) {
                echoes.remove(task_id);
            }
            None
        }
        Update::Status { task_id, state, .. } => {
            let echo = echoes.get_mut(task_id)?;
            if matches!(state, TaskState::Running | TaskState::Starting) {
                echo.running_seen |= !echo.switching || *state == TaskState::Running;
                return None;
            }
            // Le premier état publié par le Kernel peut être l'échec du lancement.
            // Seule la création a un identifiant neuf. Pour une reprise, l'échec
            // précédent peut encore être livré avant le départ du nouveau tour.
            let failed_start = *state == TaskState::Failed && echo.id.strip_prefix("start:") == Some(task_id.as_str());
            if !echo.running_seen && !failed_start {
                return None;
            }
            echoes.remove(task_id).map(|e| (task_id.clone(), e))
        }
        _ => None,
    }
}

/// Volets affichés : le premier seulement en disposition « un volet ».
pub fn shown_panes(layout: Layout, panes: &[String]) -> Vec<String> {
    if layout == Layout::One { panes.iter().take(1).cloned().collect() } else { panes.to_vec() }
}

/// Volet actif, borné aux volets affichés.
pub fn active_pane(layout: Layout, panes: &[String], active: usize) -> usize {
    let shown = shown_panes(layout, panes).len();
    active.min(shown.saturating_sub(1))
}

/// La tâche la plus récente absente des volets : de quoi remplir un nouveau volet.
pub fn another<'a>(tasks: impl IntoIterator<Item = &'a TaskView>, panes: &[String]) -> Option<String> {
    let sorted = newest_first(tasks);
    sorted
        .iter()
        .find(|t| !panes.contains(&t.task_id) && t.state != TaskState::Closed)
        .or_else(|| sorted.iter().find(|t| !panes.contains(&t.task_id)))
        .map(|t| t.task_id.clone())
}

/// La session attend une décision : une carte ouverte, session non fermée.
pub fn waiting(tasks: &IndexMap<String, TaskView>, cards: &IndexMap<String, Card>, id: &str) -> bool {
    tasks.get(id).is_none_or(|t| t.state != TaskState::Closed) && cards.values().any(|c| c.task_id == id)
}

/// Les volets sans la session `id` (archivée ou supprimée), le volet actif borné ; `None` : inchangés.
pub fn without_pane(panes: &[String], active: usize, id: &str) -> Option<(Vec<String>, usize)> {
    let at = panes.iter().position(|p| p == id)?;
    let next: Vec<String> = panes.iter().filter(|p| *p != id).cloned().collect();
    let wanted = if at < active { active.saturating_sub(1) } else { active };
    let active = wanted.min(next.len().saturating_sub(1));
    Some((next, active))
}

/// Les sessions montrées (liste, Board) : toutes sauf les archivées et les chats latéraux.
pub fn listed_tasks<'a>(tasks: &'a IndexMap<String, TaskView>, catalog: &'a Catalog) -> impl Iterator<Item = &'a TaskView> {
    tasks.values().filter(move |t| !is_hidden(catalog, &t.task_id))
}

/// Même destination : le focus et la disposition ne comptent pas.
pub fn same_place(a: &Screen, b: &Screen) -> bool {
    if a.view != b.view {
        return false;
    }
    match a.view {
        View::Board => return true,
        View::Settings => return a.settings_page == b.settings_page,
        View::Sessions => {}
    }
    let (x, y) = (shown_panes(a.layout, &a.panes), shown_panes(b.layout, &b.panes));
    if x.is_empty() && y.is_empty() {
        // Un brouillon seul peut aussi occuper le deuxième, troisième ou quatrième emplacement.
        // Le premier, implicite sur un écran vide, n'est alors pas la destination affichée.
        fn single(s: &Screen) -> Option<(DraftSlot, Option<&String>)> {
            if s.layout != Layout::One && s.draft_panes.len() > 1 {
                return None;
            }
            let slot = s.draft_panes.first().map_or(DraftSlot::Primary, |p| p.slot);
            let repo = if slot == DraftSlot::Primary { s.draft_repo.as_ref() } else { s.other_draft_repos.get(&slot) };
            Some((slot, repo))
        }
        if let (Some(a), Some(b)) = (single(a), single(b)) {
            return a == b;
        }
    }
    let drafts = |s: &Screen| if s.layout == Layout::One { 0 } else { s.draft_panes.len() };
    if drafts(a) != drafts(b) || (drafts(a) > 0 && a.draft_panes != b.draft_panes) {
        return false;
    }
    if x.is_empty() && y.is_empty() {
        return a.draft_repo == b.draft_repo;
    }
    x == y
}

/// Nombre d'écrans gardés pour le retour.
pub const HISTORY_MAX: usize = 50;

pub(super) fn valid_pane_left_ratio(ratio: f64) -> bool {
    ratio.is_finite() && ratio > 0. && ratio < 1.
}

/// L'écran gardé, revalidé champ par champ : une valeur inconnue revient au défaut, une largeur à ses bornes.
pub fn parse_screen(raw: &Value) -> StoredScreen {
    let mut out = StoredScreen::default();
    let Some(r) = raw.as_object() else { return out };
    let str_of = |k: &str| r.get(k).and_then(Value::as_str);
    out.view = match str_of("view") {
        Some("board") => Some(View::Board),
        Some("sessions") => Some(View::Sessions),
        Some("settings") => Some(View::Settings),
        _ => None,
    };
    out.last_view = match str_of("lastView") {
        Some("board") => Some(WorkView::Board),
        Some("sessions") => Some(WorkView::Sessions),
        _ => None,
    };
    if let Some(panes) = r.get("panes").and_then(Value::as_array)
        && panes.len() <= MAX_PANES
        && panes.iter().all(|p| p.as_str().is_some_and(is_task_id))
    {
        // Une même tâche ne doit jamais avoir deux compositeurs.
        let mut list: Vec<String> = Vec::new();
        for p in panes.iter().filter_map(Value::as_str) {
            if !list.iter().any(|x| x == p) {
                list.push(p.to_string());
            }
        }
        if let Some(saved) = r.get("draftPanes").and_then(Value::as_array) {
            for raw in saved.iter().take(MAX_PANES - list.len()) {
                let Ok(pane) = serde_json::from_value::<DraftPane>(raw.clone()) else { continue };
                if pane.at <= list.len() + out.draft_panes.len()
                    && out.draft_panes.last().is_none_or(|p| p.at < pane.at)
                    && out.draft_panes.iter().all(|p| p.slot != pane.slot)
                {
                    out.draft_panes.push(pane);
                }
            }
        } else if panes.len() == 1 && r.get("draftPane").and_then(Value::as_bool) == Some(true) {
            // Les versions à deux volets mémorisaient la position avec deux booléens.
            let at = usize::from(r.get("draftFirst").and_then(Value::as_bool) != Some(true));
            out.draft_panes.push(DraftPane { at, slot: DraftSlot::Primary });
        }
        out.panes = Some(list);
    }
    out.layout = match str_of("layout") {
        Some("one") => Some(Layout::One),
        Some("cols") => Some(Layout::Cols),
        Some("rows") => Some(Layout::Rows),
        Some("grid") => Some(Layout::Grid),
        Some("two-left") => Some(Layout::TwoLeft.for_pane_count(out.panes.as_ref().map_or(0, Vec::len) + out.draft_panes.len())),
        _ => None,
    };
    if let Some(repos) = r.get("otherDraftRepos").and_then(Value::as_object) {
        for (key, value) in repos {
            if let Ok(slot) = serde_json::from_value::<DraftSlot>(Value::String(key.clone()))
                && slot != DraftSlot::Primary
                && let Some(path) = value.as_str()
            {
                out.other_draft_repos.insert(slot, path.to_owned());
            }
        }
    }
    if let Some(a) = r.get("active").and_then(Value::as_f64)
        && a.fract() == 0. && (0.0..MAX_PANES as f64).contains(&a)
    {
        out.active = Some(a as usize);
    }
    match r.get("draftRepo") {
        Some(Value::Null) => out.draft_repo = Some(None),
        Some(Value::String(s)) => out.draft_repo = Some(Some(s.clone())),
        _ => {}
    }
    out.pane_project = r.get("paneProject").and_then(|p| serde_json::from_value::<PaneProject>(p.clone()).ok());
    out.nav_width = r.get("navWidth").and_then(Value::as_f64).and_then(|w| width_in(w, NAV_WIDTH));
    out.pane_left_ratio = r.get("paneLeftRatio").and_then(Value::as_f64).filter(|&r| valid_pane_left_ratio(r));
    // Présente (même écrite par une version d'avant le défaut proportionnel) : une largeur choisie.
    out.context_width = r.get("contextWidth").and_then(Value::as_f64).and_then(|w| width_in(w, CONTEXT_WIDTH));
    out.context_open = r.get("contextOpen").and_then(Value::as_bool);
    out
}

/// Seules les largeurs choisies sont gardées. Les autres s'adaptent au template et à la fenêtre.
pub fn stored_screen_json(screen: &Screen, nav_width: Option<f64>, context_width: Option<f64>, context_open: bool) -> Value {
    let mut v = serde_json::to_value(screen).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        if let Some(w) = nav_width {
            o.insert("navWidth".into(), Value::from(w));
        }
        if let Some(w) = context_width {
            o.insert("contextWidth".into(), Value::from(w));
        }
        o.insert("contextOpen".into(), Value::from(context_open));
    }
    v
}

/// Le titre qu'un coordinateur a donné à son travailleur `id` (sa notice `worker.spawned`).
pub fn worker_title(logs: &HashMap<String, TaskLog>, id: &str) -> Option<String> {
    let coordinator = id.rsplit_once("-w").filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))?.0;
    worker_titles(logs.get(coordinator).map(|l| l.entries.as_slice())?).get(id).cloned()
}

/// Titre d'une tâche : celui choisi (« Renommer »), sinon celui du coordinateur, sinon celui
/// tiré du transcript.
pub fn title_of(catalog: &Catalog, logs: &HashMap<String, TaskLog>, id: &str) -> String {
    if let Some(title) = catalog.get(id).and_then(|e| e.title.clone()) {
        return title;
    }
    worker_title(logs, id).unwrap_or_else(|| task_title(id, logs.get(id).map(|l| l.entries.as_slice())))
}

/// Le titre que donnerait le message `text` de l'utilisateur (`task_title` : première ligne,
/// sans `/goal`).
pub fn echo_title(id: &str, text: &str) -> String {
    let entry = Entry { v: 1, seq: 0, ts_ms: 0, turn: None, role: Role::User, message: None, content: vec![Block::text(text)], origin: None };
    task_title(id, Some(std::slice::from_ref(&entry)))
}

/// Le coordinateur de `id` parmi les tâches connues, si `id` est l'un de ses travailleurs.
pub fn coordinator_in(tasks: &IndexMap<String, TaskView>, id: &str) -> Option<String> {
    coordinator_of(id, |c| tasks.contains_key(c))
}

#[test]
fn dev_ins_301_seule_une_proportion_choisie_et_valide_survit_a_la_relance() {
    use serde_json::json;
    assert_eq!(parse_screen(&json!({})).pane_left_ratio, None);
    for raw in [json!(null), json!("0.3"), json!(-0.2), json!(0), json!(1), json!(2)] {
        assert_eq!(parse_screen(&json!({"paneLeftRatio": raw})).pane_left_ratio, None);
    }
    for ratio in [0.001, 0.5, 0.999] {
        assert_eq!(parse_screen(&json!({"paneLeftRatio": ratio})).pane_left_ratio, Some(ratio));
    }
    for invalid in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(!valid_pane_left_ratio(invalid));
    }
}
