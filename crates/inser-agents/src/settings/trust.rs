//! Port de `settings/trust.ts` — textes de la page « Projets de confiance » (pur). Rien d'inventé :
//! seulement `ProjectTrust` et les mots du harness (`trust_card`).

use inser_core::i18n::tr;
use inser_core::tr_format;

use chrono::{Datelike, TimeZone};

use crate::harness::{Declaration, DeclarationKind, TaskState, TaskView};

fn kind_words(kind: DeclarationKind) -> [&'static str; 2] {
    match kind {
        DeclarationKind::Mcp => [tr("MCP server", "serveur MCP"), tr("MCP servers", "serveurs MCP")],
        DeclarationKind::Skill => ["skill", "skills"],
        DeclarationKind::Agent => ["agent", "agents"],
        DeclarationKind::System => [tr("orchestration system", "système d’orchestration"), tr("orchestration systems", "systèmes d’orchestration")],
    }
}

const KINDS: [DeclarationKind; 4] = [DeclarationKind::Mcp, DeclarationKind::Skill, DeclarationKind::Agent, DeclarationKind::System];

/// Le nom d'une sorte de déclaration, au singulier.
pub fn kind_label(kind: DeclarationKind) -> &'static str {
    kind_words(kind)[0]
}

/// « 2 serveurs MCP, 1 skill et 1 agent », comme la carte de confiance du harness ; « rien » sans déclaration.
pub fn coverage(declarations: &[Declaration]) -> String {
    let parts: Vec<String> = KINDS
        .iter()
        .filter_map(|&kind| {
            let n = declarations.iter().filter(|d| d.kind == kind).count();
            (n > 0).then(|| format!("{n} {}", kind_words(kind)[usize::from(n > 1)]))
        })
        .collect();
    match parts.as_slice() {
        [] => tr("nothing", "rien").into(),
        [one] => one.clone(),
        [rest @ .., last] => tr_format!("{} and {last}", "{} et {last}", rest.join(", ")),
    }
}

/// `Declaration::same` : même sorte, nom, fichier et contenu.
fn same(a: &Declaration, b: &Declaration) -> bool {
    a.kind == b.kind && a.name == b.name && a.source == b.source && a.sha256 == b.sha256
}

/// Ce qui est déclaré maintenant sans avoir été approuvé tel quel : ajouté, ou modifié depuis.
pub fn unapproved<'a>(declarations: &'a [Declaration], trusted: &[Declaration]) -> Vec<&'a Declaration> {
    declarations.iter().filter(|d| !trusted.iter().any(|t| same(t, d))).collect()
}

/// Un chemin long tronqué au milieu (« C:\Users\…\atelier-api ») ; le nom du dossier reste entier.
/// `max` : 56 dans l'original. Compté en caractères.
pub fn middle_ellipsis(path: &str, max: usize) -> String {
    let chars: Vec<char> = path.chars().collect();
    let len = chars.len();
    if len <= max {
        return path.to_string();
    }
    let sep = if path.contains('\\') { '\\' } else { '/' };
    // `lastIndexOf(sep, len - 2)` : le dernier séparateur avant le dernier caractère.
    let cut = chars[..len.saturating_sub(1)].iter().rposition(|&c| c == sep);
    let tail: String = match cut {
        Some(at) if at > 0 => chars[at..].iter().collect(),
        _ => chars[len - max / 2..].iter().collect(),
    };
    let tail_len = tail.chars().count();
    if max < tail_len + 1 + 4 {
        let end: String = chars[len - (max - 1)..].iter().collect();
        return format!("…{end}");
    }
    let room = max - tail_len - 1;
    let head: String = chars[..room].iter().collect();
    format!("{head}…{tail}")
}


/// « approuvé le 18 nov. 2026 » (heure locale).
pub fn decided_label(ms: i64) -> String {
    match chrono::Local.timestamp_millis_opt(ms).single() {
        Some(d) => tr_format!("approved on {1} {0}, {2}", "approuvé le {} {} {}", d.day(), crate::zone::months_short()[d.month0() as usize], d.year()),
        None => tr("approved", "approuvé").into(),
    }
}

/// Un chemin de la machine comparé sans la casse, séparateurs `\`.
fn norm(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// Les tâches ouvertes dans le projet (non fermées) : celles que retirer la confiance arrête.
pub fn open_tasks_in(project: &str, tasks: &[TaskView]) -> usize {
    let root = norm(project);
    let under = format!("{root}\\");
    tasks
        .iter()
        .filter(|t| t.state != TaskState::Closed && {
            let repo = norm(&t.repo);
            repo == root || repo.starts_with(&under)
        })
        .count()
}

/// Ce que fait « Retirer la confiance », dit avant de confirmer.
pub fn distrust_warning(trusted: &[Declaration], open_tasks: usize) -> String {
    let what = if trusted.is_empty() { tr("its declarations", "ses déclarations").to_string() } else { coverage(trusted) };
    let sessions = match open_tasks {
        0 => tr("No sessions are open in this project.", "Aucune session n'est ouverte sur ce projet.").to_string(),
        1 => tr("1 open session in this project will be stopped and closed.", "1 session ouverte sur ce projet sera arrêtée et fermée.").to_string(),
        n => tr_format!("{n} open sessions in this project will be stopped and closed.", "{n} sessions ouvertes sur ce projet seront arrêtées et fermées."),
    };
    tr_format!(
        "The harness will stop loading {what} from this project. {sessions} The next message will prompt you to review project trust again.",
        "Le harness ne chargera plus {what} de ce projet. {sessions} La question de confiance reviendra au prochain message."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decl(kind: DeclarationKind, name: &str, sha: char) -> Declaration {
        Declaration { kind, name: name.into(), source: ".mcp.json".into(), sha256: sha.to_string().repeat(64), detail: String::new() }
    }
    use DeclarationKind::*;

    /// « ce que la confiance couvre, dans les mots de la carte du harness »
    #[test]
    fn couverture() {
        assert_eq!(coverage(&[]), "nothing");
        assert_eq!(coverage(&[decl(Mcp, "a", 'a')]), "1 MCP server");
        assert_eq!(
            coverage(&[decl(Mcp, "a", 'a'), decl(Skill, "s", 'a'), decl(Mcp, "b", 'a'), decl(Agent, "r", 'a')]),
            "2 MCP servers, 1 skill and 1 agent"
        );
        assert_eq!(coverage(&[decl(System, "x", 'a'), decl(System, "y", 'a')]), "2 orchestration systems");
    }

    /// « non approuvé : ajouté, ou même déclaration au contenu changé »
    #[test]
    fn non_approuve() {
        let trusted = [decl(Mcp, "a", 'a'), decl(Agent, "r", 'a')];
        let now = [decl(Mcp, "a", 'a'), decl(Mcp, "b", 'a'), decl(Agent, "r", 'b')];
        assert_eq!(unapproved(&now, &trusted).iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["b", "r"]);
    }

    /// « chemin long tronqué au milieu, le dossier gardé entier »
    #[test]
    fn chemin_tronque() {
        assert_eq!(middle_ellipsis("C:\\Projets\\inser", 56), "C:\\Projets\\inser");
        let long = "C:\\Users\\quelquun\\Documents\\Clients\\Nova\\Depots\\2026\\atelier-api";
        let shown = middle_ellipsis(long, 40);
        assert_eq!(shown.chars().count(), 40);
        assert!(shown.ends_with("\\atelier-api"));
        assert!(shown.starts_with("C:\\Users"));
        assert!(shown.contains('…'));
    }

    /// « retirer la confiance : sessions du projet comptées, conséquence dite avant de confirmer »
    #[test]
    fn retirer_la_confiance() {
        let t = |repo: &str, state| TaskView {
            task_id: "desk-abc".into(),
            repo: repo.into(),
            engine: "codex".into(),
            account: None,
            instance: String::new(),
            isolation: None,
            state,
            error: None,
        };
        let tasks = [
            t("C:/Projets/inser", TaskState::Running),
            t("C:\\Projets\\inser\\sous", TaskState::Idle),
            t("C:/Projets/inser", TaskState::Closed),
            t("C:/Projets/inser-bis", TaskState::Idle),
        ];
        assert_eq!(open_tasks_in("C:\\Projets\\inser", &tasks), 2);
        assert_eq!(
            distrust_warning(&[decl(Mcp, "a", 'a')], 2),
            "The harness will stop loading 1 MCP server from this project. 2 open sessions in this project will be stopped and closed. The next message will prompt you to review project trust again."
        );
        assert!(distrust_warning(&[], 0).contains("No sessions are open in this project."));
    }
}
