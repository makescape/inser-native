//! Le dossier où ouvrir le terminal d'une session (port de `review/folder.ts`, lot 4, AC-4.2).
//! Le worktree n'est pas dans la tâche : il se lit au journal (`task.created`, champ `worktree`,
//! aussi dans une charge coupée au-delà de 4 Kio). Sinon il se déduit : session sur place ou sans
//! projet, le dossier de la tâche (`repo`) ; worktree, `<données du harness>/worktrees/<tâche>`.
//! Les accès locaux sous Bash exigent une preuve du démon, sans déduction de chemin.

use inser_core::i18n::tr;

use regex::Regex;
use serde_json::{Map, Value};

use crate::harness::{HarnessClient, JournalCall, JournalEvent, Placement, TaskCall, VerifiedSessionFolder, WorktreeProof, current_harness_client};
use crate::harness::core::{HarnessKind, launched_harness};
use crate::store::{AgentsStore, HarnessLink};

pub(crate) fn local_folder_path(s: &str) -> bool {
    std::path::Path::new(s).is_absolute() && !s.chars().any(char::is_control)
        && s.split('/').skip(1).all(|p| !matches!(p, "" | "." | ".."))
}

/// Une preuve de copie liée n'est valable que sur le lien local qui l'a fournie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionCheckout {
    pub(crate) proof: WorktreeProof,
    epoch: u64,
    connection: u64,
}

pub(crate) fn unverified_checkout() -> String {
    tr(
        "The local Kernel could not verify this session’s copy. Reconnect or use the Session diff.",
        "Le Kernel local n’a pas pu vérifier cette copie. Reconnecte-le ou consulte le diff Session.",
    ).into()
}

pub(crate) fn kernel_host(task: &str, repo: &str, cx: &gpui_kit::App) -> Option<(HarnessClient, u64, u64)> {
    let s = AgentsStore::try_global(cx)?;
    if s.read(cx).changes.get(task)?.data()?.repo != repo {
        return None;
    }
    kernel_session_host(task, repo, cx)
}

/// Le terminal et le chat latéral n’exigent pas de relevé Git. L'hôte et le rattachement, eux, sont les mêmes.
fn kernel_session_host(task: &str, repo: &str, cx: &gpui_kit::App) -> Option<(HarnessClient, u64, u64)> {
    let s = AgentsStore::try_global(cx)?;
    let s = s.read(cx);
    let view = s.tasks.get(task)?;
    if s.is_bash() || !s.connected || !s.session_connected(task) || !s.can_move_session(task) || s.switching_harness()
        || s.service_link.is_some() || s.read_only_service().is_some() || s.released_copy(task).is_some()
        || !s.connected_profile().is_some_and(local_folder_path) || !local_folder_path(repo)
        || view.task_id != task || view.repo != repo
    {
        return None;
    }
    let client = current_harness_client(cx)?;
    let launch = s.harness_launch.as_ref()?;
    let core = &cx.try_global::<inser_ui::core::CoreHandle>()?.0;
    (client.is_real() && s.same_session_source(&client) && launch.kind == HarnessKind::Kernel
        && launched_harness(core).as_ref() == Some(launch)).then_some((client, s.epoch, s.connection_generation()))
}

fn checked_creation(task: &str, repo: &str, event: &JournalEvent, proof: &WorktreeProof) -> bool {
    let p = &event.payload;
    let cut = p.get("truncated");
    let admin = std::path::Path::new(&proof.admin_dir);
    proof.task_id == task && event.task_id == task && event.kind == "task.created"
        && proof.created > 0 && proof.created == event.seq && proof.created_ms > 0 && proof.created_ms == event.ts_ms
        && proof.generation >= proof.created && !proof.identity.trim().is_empty()
        && proof.origin == repo && local_folder_path(repo) && proof.folder != repo && local_folder_path(&proof.folder)
        && proof.admin_dir != proof.folder && proof.admin_dir != repo
        && local_folder_path(&proof.admin_dir) && admin.parent().is_some_and(|p| p.ends_with("worktrees"))
        && p.get("repo").and_then(Value::as_str) == Some(repo) && p.get("inPlace") == Some(&Value::Bool(false))
        && p.get("worktree").and_then(Value::as_str) == Some(proof.folder.as_str()) && p.get("gitDir") == Some(&Value::Null)
        && cut.is_none_or(|v| v.is_string() && p.get("sessionPathsComplete") == Some(&Value::Bool(true)))
}

impl SessionCheckout {
    pub(crate) fn advertised(cx: &gpui_kit::App) -> bool {
        cfg!(any(target_os = "linux", target_os = "macos")) && AgentsStore::try_global(cx).is_some_and(|s| {
            let s = s.read(cx);
            s.rpc_protocol == Some(4) && s.harness_announces("harness_worktree_proof")
        })
    }

    pub(crate) fn new(
        task: &str, repo: &str, event: &JournalEvent, proof: WorktreeProof, epoch: u64, connection: u64,
    ) -> Option<Self> {
        checked_creation(task, repo, event, &proof).then_some(Self { proof, epoch, connection })
    }

    pub fn folder(&self) -> &str {
        &self.proof.folder
    }

    pub(super) async fn session(
        task: &str, repo: &str, event: &JournalEvent, client: &HarnessClient,
        epoch: u64, connection: u64, cx: &gpui_kit::AsyncApp,
    ) -> Option<Self> {
        let current = || cx.update(|cx| Self::advertised(cx) && kernel_session_host(task, repo, cx)
            .is_some_and(|(host, e, c)| e == epoch && c == connection && host.same(client)));
        if !current() {
            return None;
        }
        let proof = client.worktree_proof(TaskCall::new(task)).await.ok()?;
        if !current() {
            return None;
        }
        Self::new(task, repo, event, proof, epoch, connection)
    }

    pub(crate) fn session_current(&self, cx: &gpui_kit::App) -> bool {
        Self::advertised(cx) && kernel_session_host(&self.proof.task_id, &self.proof.origin, cx)
            .is_some_and(|(_, epoch, connection)| self.epoch == epoch && self.connection == connection)
    }

    fn client(&self, cx: &gpui_kit::App) -> Option<HarnessClient> {
        let (client, epoch, connection) = kernel_host(&self.proof.task_id, &self.proof.origin, cx)?;
        (self.epoch == epoch && self.connection == connection && Self::advertised(cx)).then_some(client)
    }

    pub fn current(&self, cx: &gpui_kit::App) -> bool {
        self.client(cx).is_some()
    }

    pub(crate) async fn verify(&self, cx: &gpui_kit::AsyncApp) -> Result<(), String> {
        let client = cx.update(|cx| self.client(cx)).ok_or_else(unverified_checkout)?;
        let proof = client.worktree_proof(TaskCall::new(&self.proof.task_id)).await;
        if proof.as_ref().ok() != Some(&self.proof) || !cx.update(|cx| self.current(cx)) {
            return Err(unverified_checkout());
        }
        Ok(())
    }
}

/// Seul le Bash lancé sur cette machine et toujours abonné peut attester
/// le dossier du terminal ou celui d’une lecture Git locale.
pub(crate) fn local_bash_host(s: &AgentsStore, cx: &gpui_kit::App) -> Option<HarnessClient> {
    if !cfg!(any(target_os = "linux", target_os = "macos")) || !s.is_bash()
        || !s.connected || s.link != HarnessLink::Ready || s.switching_harness()
        || s.rpc_protocol != Some(4) || s.session_protocols.verified_session_folder_protocol != Some(1)
        || s.service_link.is_some() || s.read_only_service().is_some()
        || !s.connected_profile().is_some_and(local_folder_path)
    {
        return None;
    }
    let client = current_harness_client(cx)?;
    let launch = s.harness_launch.as_ref()?;
    let core = &cx.try_global::<inser_ui::core::CoreHandle>()?.0;
    (client.is_real() && s.same_session_source(&client)
        && launch.kind == HarnessKind::Bash && launch.bash
        && launched_harness(core).as_ref() == Some(launch)).then_some(client)
}

/// Un dossier de travail peut différer du projet. Il doit correspondre à
/// l’unique création de cette session et au dossier attesté par le démon.
pub(crate) async fn verified_bash_folder(client: &HarnessClient, id: &str, repo: &str) -> Option<VerifiedSessionFolder> {
    let log = client.bash_journal(JournalCall {
        limit: 2, kind: Some("task.created".into()), task_id: Some(id.into()), ..Default::default()
    }).await.ok()?;
    let [event] = log.as_slice() else { return None };
    let reply = client.verified_session_folder(id).await.ok()?;
    matches_creation(id, repo, event, &reply).then_some(reply)
}

/// Le terminal, les comparaisons Git et les exclusions du moteur d’aperçu
/// partagent cette preuve. Le chemin du projet seul ne suffit pas.
pub(crate) fn matches_creation(task: &str, repo: &str, event: &JournalEvent, reply: &VerifiedSessionFolder) -> bool {
    let payload = &event.payload;
    if reply.task_id != task || event.task_id != task || event.kind != "task.created"
        || reply.created <= 0 || reply.created_ms <= 0 || reply.created != event.seq || reply.created_ms != event.ts_ms
        || !local_folder_path(repo) || !local_folder_path(&reply.folder) || reply.origin != repo || reply.identity.is_empty()
        || payload.get("repo").and_then(|v| v.as_str()) != Some(repo) || payload.contains_key("truncated")
    {
        return false;
    }
    match payload.get("inPlace").and_then(|v| v.as_bool()) {
        Some(true) => reply.folder == repo && payload.get("worktree").is_some_and(|v| v.is_null())
            && payload.get("base").is_some_and(|v| v.is_null()),
        Some(false) => reply.folder != repo && payload.get("worktree").and_then(|v| v.as_str()) == Some(reply.folder.as_str())
            && payload.get("base").and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty()),
        None => false,
    }
}

/// Le dossier du terminal, ou pourquoi il est introuvable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalFolder {
    Folder(String),
    Error(String),
}

/// Un champ texte ou booléen d'une charge du journal, même coupée (`{ truncated }`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    Text(String),
    Flag(bool),
}

/// Lit `name` dans la charge, ou dans son texte coupé ; `None` : absent ou illisible.
pub fn field(payload: &Map<String, Value>, name: &str) -> Option<Field> {
    match payload.get(name) {
        Some(Value::String(s)) => return Some(Field::Text(s.clone())),
        Some(Value::Bool(b)) => return Some(Field::Flag(*b)),
        _ => {}
    }
    let cut = payload.get("truncated")?.as_str()?;
    let key = regex::escape(name);
    let text = Regex::new(&format!(r#""{key}":("(?:[^"\\]|\\.)*")"#)).ok()?;
    if let Some(m) = text.captures(cut) {
        return serde_json::from_str::<String>(&m[1]).ok().map(Field::Text);
    }
    let flag = Regex::new(&format!(r#""{key}":(true|false)"#)).ok()?;
    flag.captures(cut).map(|m| Field::Flag(&m[1] == "true"))
}

/// Le champ texte `name` (même coupé) ; `None` sinon.
pub fn text_field(payload: &Map<String, Value>, name: &str) -> Option<String> {
    match field(payload, name) {
        Some(Field::Text(s)) => Some(s),
        _ => None,
    }
}

/// Le champ booléen `name` (même coupé) ; `None` sinon.
pub fn flag_field(payload: &Map<String, Value>, name: &str) -> Option<bool> {
    match field(payload, name) {
        Some(Field::Flag(b)) => Some(b),
        _ => None,
    }
}

/// Le séparateur du chemin du harness : `\` s'il en contient, sinon `/`.
fn join(dir: &str, parts: &[&str]) -> String {
    let sep = if dir.contains('\\') { "\\" } else { "/" };
    let mut out = vec![dir.trim_end_matches(['\\', '/']).to_string()];
    out.extend(parts.iter().map(|p| p.to_string()));
    out.join(sep)
}

/// La copie gérée du projet travaille sur place dans le dossier reçu du Kernel.
/// L’identifiant sert à reconnaître le propriétaire, jamais à fabriquer un chemin.
pub(crate) fn own_kernel_copy(task_id: &str, repo: &str) -> bool {
    crate::derive::worktree_of(repo).is_some_and(|(_, name)| name.strip_prefix("kernel-") == Some(task_id))
}

pub(crate) fn unverified_folder() -> String {
    tr(
        "The session folder could not be verified. Reopen this session.",
        "Vérification du dossier impossible. Rouvre cette session.",
    ).into()
}

/// `created` : l'événement `task.created` de la tâche (ou `None`) ; `placement` : celui connu de
/// la fenêtre ; `data_dir` : celui de `harness_status`.
pub fn terminal_folder(
    task_id: &str,
    repo: &str,
    created: Option<&JournalEvent>,
    placement: Option<Placement>,
    data_dir: Option<&str>,
) -> TerminalFolder {
    let empty = Map::new();
    let payload = created.map_or(&empty, |c| &c.payload);
    if created.is_some_and(|event| event.task_id != task_id || event.kind != "task.created") {
        return TerminalFolder::Error(unverified_folder());
    }
    if own_kernel_copy(task_id, repo) {
        // Le résumé de forkedFrom peut couper la charge avant les chemins.
        // Seuls les champs de premier niveau peuvent confirmer ou contredire le reçu.
        if payload.get("inPlace").is_some_and(|v| v.as_bool() != Some(true))
            || ["repo", "worktree"].into_iter().any(|key| payload.get(key).is_some_and(|v| v.as_str() != Some(repo)))
        {
            return TerminalFolder::Error(unverified_folder());
        }
        return TerminalFolder::Folder(repo.into());
    }
    if let Some(Field::Text(worktree)) = field(payload, "worktree")
        && !worktree.is_empty()
    {
        return TerminalFolder::Folder(worktree);
    }
    let in_place = flag_field(payload, "inPlace");
    if in_place == Some(true) || (in_place.is_none() && placement == Some(Placement::Folder)) {
        return if repo.is_empty() {
            TerminalFolder::Error(
                tr(
                    "Session folder not found. The session does not specify a folder.",
                    "dossier de la session introuvable : la session ne nomme pas son dossier",
                )
                .into(),
            )
        } else {
            TerminalFolder::Folder(repo.into())
        };
    }
    if in_place == Some(false) || placement == Some(Placement::Worktree) {
        return match data_dir {
            Some(dir) => TerminalFolder::Folder(join(dir, &["worktrees", task_id])),
            None => TerminalFolder::Error(
                tr(
                    "Session worktree not found in the log or the harness data folder.",
                    "worktree de la session introuvable : ni le journal ni le dossier de données du harness ne le donnent",
                )
                .into(),
            ),
        };
    }
    // Placement inconnu : une session sans projet a son dossier dans les données du harness.
    if let Some(dir) = data_dir {
        let sessions = join(dir, &["sessions"]).replace('\\', "/").to_lowercase();
        if repo.replace('\\', "/").to_lowercase().starts_with(&format!("{sessions}/")) {
            return TerminalFolder::Folder(repo.into());
        }
    }
    TerminalFolder::Error(
        tr(
            "Session folder not found. The log does not specify one.",
            "dossier de la session introuvable : le journal ne dit pas où elle travaille",
        )
        .into(),
    )
}

/// Un nom de branche Git sûr à montrer et à chercher (règles de `git check-ref-format
/// --branch`) : ni espace ni caractère de contrôle, ni `~^:?*[\`, `..`, `@{`, `//`, ni `-` au
/// début, ni `/`, `.` ou `.lock` à la fin ; ni `HEAD` ni `@`.
fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "HEAD"
        && name != "@"
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains("//")
        && !name.contains("/.")
        && !name.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\'))
}

/// US75 · La branche d'où vient le worktree de la session : le champ `branch` **de premier
/// niveau** de son `task.created`, seulement pour cette tâche, un worktree du harness nommé au
/// journal (`worktree`, `inPlace: false`) et ouvert dans ce même dossier (`folder`). Jamais lue
/// dans une charge coupée ni déduite d'ailleurs : rien de sûr, `None`.
pub fn origin_branch(task_id: &str, created: Option<&JournalEvent>, folder: &str) -> Option<String> {
    let created = created.filter(|c| c.kind == "task.created" && c.task_id == task_id)?;
    let payload = &created.payload;
    let worktree = payload.get("worktree")?.as_str()?;
    if worktree.is_empty() || worktree != folder || payload.get("inPlace")?.as_bool()? {
        return None;
    }
    let branch = payload.get("branch")?.as_str()?;
    valid_branch(branch).then(|| branch.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dev_ins_199_lier_la_preuve_a_la_seule_creation_de_la_session() {
        let folder = "/profil/worktrees/desk-w1";
        let mut event = created(json!({
            "repo":"/projet", "inPlace":false, "worktree":folder, "gitDir":null,
            "sessionPathsComplete":true, "truncated":"{..."
        }));
        event.ts_ms = 23;
        let proof = WorktreeProof {
            task_id: ID.into(), origin: "/projet".into(), folder: folder.into(),
            created: 1, created_ms: 23, generation: 1, identity: "1:2:3".into(),
            admin_dir: "/projet/.git/worktrees/desk-w1".into(),
        };
        let valid = |reply: &WorktreeProof, event: &JournalEvent| checked_creation(ID, "/projet", event, reply);
        assert!(valid(&proof, &event));
        assert!(valid(&WorktreeProof { generation: 17, identity: "2:3:4".into(), ..proof.clone() }, &event));
        for reply in [
            WorktreeProof { task_id: "desk-w2".into(), ..proof.clone() },
            WorktreeProof { origin: "/autre".into(), ..proof.clone() },
            WorktreeProof { folder: "/projet".into(), ..proof.clone() },
            WorktreeProof { folder: "/profil/worktrees/desk-w2".into(), ..proof.clone() },
            WorktreeProof { admin_dir: folder.into(), ..proof.clone() },
            WorktreeProof { admin_dir: "worktrees/desk-w1".into(), ..proof.clone() },
            WorktreeProof { identity: String::new(), ..proof.clone() },
            WorktreeProof { created: 2, ..proof.clone() },
            WorktreeProof { created_ms: 24, ..proof.clone() },
            WorktreeProof { generation: 0, ..proof.clone() },
        ] {
            assert!(!valid(&reply, &event));
        }
        for (key, value) in [
            ("sessionPathsComplete", Value::Bool(false)), ("truncated", Value::Bool(true)),
            ("gitDir", json!("/prive")), ("inPlace", Value::Bool(true)), ("repo", json!("/autre")),
        ] {
            let mut other = event.clone();
            other.payload.insert(key.into(), value);
            assert!(!valid(&proof, &other));
        }
        event.payload.remove("gitDir");
        assert!(!valid(&proof, &event));
    }

    /// US75 · la branche d'origine ne vient que du `task.created` de premier niveau de la tâche,
    /// d'un worktree identifié et ouvert ; tout le reste ne donne rien.
    #[test]
    fn branche_d_origine_seulement_du_premier_niveau_d_un_worktree_identifie() {
        const WT: &str = "/donnees/orcharness/worktrees/desk-1";
        // Charge relevée sous Kernel 0.6.1 (relevé fr2 du lot 03), chemins remplacés.
        let real = created(json!({"repo": "/p/recette-wt", "worktree": WT, "inPlace": false, "branch": "suivi-worktree", "base": "d03e4de"}));
        assert_eq!(origin_branch(ID, Some(&real), WT).as_deref(), Some("suivi-worktree"));
        assert_eq!(origin_branch(ID, Some(&created(json!({"worktree": WT, "inPlace": false, "branch": "correctif/écran"}))), WT).as_deref(), Some("correctif/écran"));
        // Autre tâche, autre événement, autre dossier ouvert.
        let mut other = real.clone();
        other.task_id = "desk-autre".into();
        assert_eq!(origin_branch(ID, Some(&other), WT), None);
        let mut kind = real.clone();
        kind.kind = "task.changes_published".into();
        assert_eq!(origin_branch(ID, Some(&kind), WT), None);
        assert_eq!(origin_branch(ID, Some(&real), "/p/recette-wt"), None);
        assert_eq!(origin_branch(ID, None, WT), None);
        // Sur place, placement inconnu, worktree absent ou vide.
        for payload in [
            json!({"worktree": WT, "inPlace": true, "branch": "b"}),
            json!({"worktree": WT, "branch": "b"}),
            json!({"worktree": WT, "inPlace": "false", "branch": "b"}),
            json!({"inPlace": false, "branch": "b"}),
            json!({"worktree": "", "inPlace": false, "branch": "b"}),
        ] {
            assert_eq!(origin_branch(ID, Some(&created(payload.clone())), WT), None, "{payload}");
        }
        // Charge coupée : jamais d'expression régulière, même si le texte nomme une branche.
        let cut = created(json!({"truncated": format!("{{\"worktree\":\"{WT}\",\"inPlace\":false,\"branch\":\"suivi\",\"system\":\"…")}));
        assert_eq!(origin_branch(ID, Some(&cut), WT), None);
        // Branche imbriquée, absente, vide, non textuelle ou illisible pour Git.
        for branch in [json!(null), json!(""), json!(3), json!("HEAD"), json!("-x"), json!("a..b"), json!("a@{1}"), json!("a b"), json!("a:b"), json!("a.lock"), json!("a/"), json!("x\u{7}")] {
            let payload = json!({"worktree": WT, "inPlace": false, "branch": branch});
            assert_eq!(origin_branch(ID, Some(&created(payload)), WT), None, "{branch}");
        }
        let nested = created(json!({"worktree": WT, "inPlace": false, "worker": {"branch": "b"}}));
        assert_eq!(origin_branch(ID, Some(&nested), WT), None);
    }

    const ID: &str = "desk-1795942800000-abc123";
    const REPO: &str = "C:\\Projets\\inser";
    const DATA: &str = "C:\\Users\\kev\\.termorcharness\\data";

    fn created(payload: Value) -> JournalEvent {
        JournalEvent { seq: 1, ts_ms: 0, task_id: ID.into(), turn: None, kind: "task.created".into(), payload: payload.as_object().cloned().unwrap_or_default() }
    }

    fn folder(s: &str) -> TerminalFolder {
        TerminalFolder::Folder(s.into())
    }

    /// « le worktree du journal d'abord, même dans une charge coupée »
    #[test]
    fn worktree_du_journal_d_abord() {
        assert_eq!(terminal_folder(ID, REPO, Some(&created(json!({"worktree": "D:\\wt\\a", "inPlace": false}))), None, Some(DATA)), folder("D:\\wt\\a"));
        let cut = created(json!({"truncated": "{\"repo\":\"C:\\\\Projets\\\\inser\",\"worktree\":\"D:\\\\wt\\\\b\",\"system\":\"…"}));
        assert_eq!(terminal_folder(ID, REPO, Some(&cut), None, None), folder("D:\\wt\\b"));
    }

    /// « sans worktree au journal : sur place, le projet ; en worktree, le dossier de données »
    #[test]
    fn sans_worktree_au_journal() {
        assert_eq!(terminal_folder(ID, REPO, Some(&created(json!({"inPlace": true}))), None, None), folder(REPO));
        assert_eq!(terminal_folder(ID, REPO, None, Some(Placement::Folder), None), folder(REPO));
        assert_eq!(terminal_folder(ID, REPO, Some(&created(json!({"inPlace": false}))), None, Some(DATA)), folder(&format!("{DATA}\\worktrees\\{ID}")));
        assert_eq!(terminal_folder(ID, REPO, None, Some(Placement::Worktree), Some("/data/")), folder(&format!("/data/worktrees/{ID}")));
        let cut = created(json!({"truncated": "{\"repo\":\"x\",\"inPlace\":true,\"system\":\"…"}));
        assert_eq!(terminal_folder(ID, REPO, Some(&cut), Some(Placement::Worktree), Some(DATA)), folder(REPO));
    }

    #[test]
    fn dev_ins_187_variante_en_copie_du_projet_et_creation_coupee_avant_les_chemins() {
        let repo = format!("/projet.worktrees/kernel-{ID}/interface");
        let long = format!(r#"{{"forkedFrom":{{"recap":"{}"}},"inPlace":true,"repo":"{repo}","worktree":"{repo}"}}"#, "é".repeat(5978));
        let cut = created(json!({"truncated": long.chars().take(4096).collect::<String>()}));
        let full = created(json!({"repo":repo,"worktree":repo,"inPlace":true}));
        let mut projected = full.clone();
        projected.payload.extend(cut.payload.clone());
        projected.payload.insert("sessionPathsComplete".into(), json!(true));
        for event in [Some(&cut), None, Some(&full), Some(&projected)] {
            for placement in [Some(Placement::Worktree), None, Some(Placement::Folder)] {
                assert_eq!(terminal_folder(ID, &repo, event, placement, Some("/profil")), folder(&repo));
            }
        }
        // Les actions manuelles peuvent viser cette copie exacte. Rien ne part automatiquement.
        use crate::review::terminals::project_actions::{session_roots, created_roots};
        assert_eq!(session_roots(&repo, Some(&projected)).unwrap().copy, repo);
        assert!(created_roots(ID, &repo, Some(&projected)).is_err());
        // Nom ressemblant, mais cette copie ne désigne pas la session demandée.
        let other = format!("/projet.worktrees/kernel-{ID}-autre/interface");
        assert!(matches!(terminal_folder(ID, &other, Some(&cut), None, Some("/profil")), TerminalFolder::Error(_)));
    }

    #[test]
    fn dev_ins_187_divergence_de_la_copie_confirmee() {
        let repo = format!("/projet.worktrees/kernel-{ID}");
        let mut other = created(json!({"repo":repo,"worktree":repo,"inPlace":true}));
        other.task_id = "desk-autre".into();
        assert!(matches!(terminal_folder(ID, &repo, Some(&other), None, Some("/profil")), TerminalFolder::Error(_)));
        for payload in [
            json!({"repo":repo,"worktree":"/ailleurs","inPlace":true}),
            json!({"repo":"/autre","worktree":repo,"inPlace":true}),
            json!({"repo":repo,"worktree":repo,"inPlace":false}),
        ] {
            assert!(matches!(terminal_folder(ID, &repo, Some(&created(payload)), Some(Placement::Worktree), Some("/profil")),
                TerminalFolder::Error(_)));
        }
    }

    /// « sans projet : le dossier de la session ; rien de sûr : introuvable »
    #[test]
    fn sans_projet() {
        let own = format!("{DATA}\\sessions\\{ID}");
        assert_eq!(terminal_folder(ID, &own, None, None, Some(DATA)), folder(&own));
        assert!(matches!(terminal_folder(ID, REPO, None, None, Some(DATA)), TerminalFolder::Error(_)));
        assert!(matches!(terminal_folder(ID, REPO, None, Some(Placement::Worktree), None), TerminalFolder::Error(_)));
    }
}
