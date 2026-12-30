//! Port de `thread/approval.ts` — adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.),
//! projet non affilié. Une carte d'approbation termorcharness présentée comme une demande en
//! attente de T3 : « Refuser » et « Approuver » en premier, les portées plus larges dans « Plus ». Pur.

use inser_core::i18n::tr;
use inser_core::tr_format;

use crate::harness::{AnswerDecision, Card, PermissionMode, RequestKind, Scope};

/// Où va une action : bouton en ligne, ou menu « Plus ».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalPlacement {
    Primary,
    More,
}

/// Ton du bouton en ligne (T3 : `default` pour approuver, `muted` sinon).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalTone {
    Default,
    Muted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalOption {
    pub key: &'static str,
    pub label: &'static str,
    pub decision: AnswerDecision,
    pub scope: Scope,
    pub placement: ApprovalPlacement,
    pub tone: ApprovalTone,
}

/// Actions d'une carte, dans l'ordre de T3 : refuser (`deny`/`once`), approuver (`allow`/`once`) ;
/// une carte `groupable` ajoute `allow`/`turn` et `allow`/`task`.
pub fn approval_options(groupable: bool) -> Vec<ApprovalOption> {
    use ApprovalPlacement::*;
    use ApprovalTone::*;
    let mut options = vec![
        ApprovalOption { key: "deny", label: tr("Deny", "Refuser"), decision: AnswerDecision::Deny, scope: Scope::Once, placement: Primary, tone: Muted },
        ApprovalOption { key: "allow", label: tr("Approve", "Approuver"), decision: AnswerDecision::Allow, scope: Scope::Once, placement: Primary, tone: Default },
    ];
    if groupable {
        options.push(ApprovalOption {
            key: "allow-turn",
            label: tr("Allow for this turn", "Autoriser pour ce tour"),
            decision: AnswerDecision::Allow,
            scope: Scope::Turn,
            placement: More,
            tone: Muted,
        });
        options.push(ApprovalOption {
            key: "allow-task",
            label: tr("Always allow for this session", "Toujours autoriser pour cette session"),
            decision: AnswerDecision::Allow,
            scope: Scope::Task,
            placement: More,
            tone: Muted,
        });
    }
    options
}

pub fn bash_https(card: &Card) -> bool {
    card.kind == RequestKind::HostCall && card.name == "bash.https"
}

/// Un appel d'outil MCP demandé par une session Bash : le serveur tourne hors du bac à sable.
pub fn bash_mcp(card: &Card) -> bool {
    card.kind == RequestKind::HostCall && card.name == "bash.mcp"
}

/// Le démarrage d'un serveur MCP qui exécute du code du projet, hors du bac à sable (Kernel :
/// `mcp.start`, Bash : `bash.mcp.start`) : un accord vaut pour ce démarrage seulement.
pub fn mcp_start(card: &Card) -> bool {
    card.kind == RequestKind::HostCall && matches!(card.name.as_str(), "mcp.start" | "bash.mcp.start")
}

/// Une connexion HTTPS du noyau d'une session Kernel, par le proxy de l'hôte (`net.connect`) :
/// « une fois » vaut pour la cellule ou la commande en arrière-plan qui l'a demandée.
pub fn kernel_connect(card: &Card) -> bool {
    card.kind == RequestKind::HostCall && card.name == "net.connect"
}

/// Une carte du Kernel qui peut valoir pour le tour : Docker ou une connexion du noyau.
fn kernel_turn(card: &Card) -> bool {
    card.kind == RequestKind::HostCall && matches!(card.name.as_str(), "command.docker" | "net.connect")
}

/// Docker sur la machine, demandé par Bash (`bash.docker`) ou par le Kernel (`command.docker`).
pub fn docker(card: &Card) -> bool {
    card.kind == RequestKind::HostCall && matches!(card.name.as_str(), "bash.docker" | "command.docker")
}

/// La carte dit elle-même (`input.allowForTurn`) que le harness prend une réponse pour le tour,
/// et qu'il n'en prend pas de plus large. Sans ce champ (harness plus ancien), la carte garde ses
/// portées ; `groupable` seul n'étend jamais une connexion HTTPS de Bash.
pub fn turn_wide(card: &Card) -> bool {
    card.input.get("allowForTurn") == Some(&serde_json::Value::Bool(true))
        && card.kind != RequestKind::Trust
        && card.secret_request.is_none()
}

pub fn card_options(card: &Card) -> Vec<ApprovalOption> {
    // Session à plusieurs dossiers : une réponse ne couvre que sa carte.
    let once = bash_https(card) || turn_wide(card) || mcp_start(card) || card.root.is_some();
    let mut options = approval_options(card.groupable && !once);
    if once && let Some(allow) = options.iter_mut().find(|o| o.decision == AnswerDecision::Allow) {
        allow.label = tr("Allow once", "Autoriser une fois");
    }
    if turn_wide(card) {
        // Le tour devient l'action principale ; « une fois » reste à côté.
        for option in &mut options {
            option.tone = ApprovalTone::Muted;
        }
        options.push(ApprovalOption {
            key: "allow-turn",
            label: tr("Allow for this turn", "Autoriser pour ce tour"),
            decision: AnswerDecision::Allow,
            scope: Scope::Turn,
            placement: ApprovalPlacement::Primary,
            tone: ApprovalTone::Default,
        });
    }
    options
}

/// Ce que couvre une action en ligne, dit au survol et lu par l'accessibilité.
pub fn option_help(card: &Card, option: &ApprovalOption) -> String {
    let wide = turn_wide(card);
    match (option.decision, option.scope) {
        (AnswerDecision::Allow, Scope::Turn) if wide => {
            let covered = if docker(card) {
                tr("Every Docker command until this turn ends", "Toutes les commandes Docker jusqu’à la fin du tour").to_owned()
            } else {
                match https_host(card) {
                    Some(host) => tr_format!("All connections to {host}:443 until this turn ends", "Toutes les connexions à {host}:443 jusqu’à la fin du tour"),
                    None => tr("Every such request until this turn ends", "Toutes les demandes de ce type jusqu’à la fin du tour").to_owned(),
                }
            };
            // Le Kernel redemande quand la tâche rencontre un fichier secret après l'accord.
            if kernel_turn(card) {
                tr_format!(
                    "{covered}, unless a secret file met since then requires approval again",
                    "{covered}, sauf si un fichier secret rencontré depuis impose de redemander"
                )
            } else {
                covered
            }
        }
        (AnswerDecision::Allow, Scope::Once) if kernel_connect(card) => match https_host(card) {
            Some(host) => tr_format!(
                "Connections to {host}:443 from the cell or background command that asked",
                "Les connexions à {host}:443 de la cellule ou de la commande en arrière-plan qui l’a demandée"
            ),
            None => tr(
                "Connections from the cell or background command that asked",
                "Les connexions de la cellule ou de la commande en arrière-plan qui l’a demandée",
            ).to_owned(),
        },
        // Le Kernel, et Bash pour un hôte public qui propose le tour, gardent ce refus pour le
        // reste du tour. La carte npm d'Orcharness 0.0.2 garde sa description d'origine.
        (AnswerDecision::Deny, _) if kernel_connect(card) || (wide && bash_https(card) && https_host(card) != Some(NPM_REGISTRY)) => match https_host(card) {
            Some(host) => tr_format!("Refuses {host}:443 until this turn ends", "Refuse {host}:443 jusqu’à la fin du tour"),
            None => tr("Refuses this host until this turn ends", "Refuse cet hôte jusqu’à la fin du tour").to_owned(),
        },
        // Les deux harness refusent alors Docker jusqu'à la fin du tour.
        (AnswerDecision::Deny, _) if docker(card) => {
            tr("Refuses Docker for the rest of this turn", "Refuse Docker pour le reste du tour").to_owned()
        }
        // Bash garde un tel refus jusqu'à la fin du tour : « pour cette demande » serait faux.
        (AnswerDecision::Deny, _) if wide => tr("Deny this request", "Refuser cette demande").to_owned(),
        // Une carte groupable : le harness garde l'accord pour le tour ou pour la tâche.
        (AnswerDecision::Allow, Scope::Turn) => {
            tr("Requests like this one until this turn ends", "Les demandes de ce type jusqu’à la fin du tour").to_owned()
        }
        (AnswerDecision::Allow, Scope::Task) => {
            tr("Requests like this one for the rest of this session", "Les demandes de ce type pour le reste de cette session").to_owned()
        }
        _ => tr("For this request only", "Pour cette demande uniquement").to_owned(),
    }
}

/// Le registre npm public, seul hôte dont Orcharness 0.0.2 proposait le tour.
const NPM_REGISTRY: &str = "registry.npmjs.org";

/// L'hôte d'une carte `bash.https` ou `net.connect`, s'il est lisible tel quel et sur le port 443.
fn https_host(card: &Card) -> Option<&str> {
    let host = card.input.get("host").and_then(|h| h.as_str())?;
    ((bash_https(card) || kernel_connect(card))
        && !host.is_empty()
        && !host.chars().any(|c| c.is_control() || c.is_whitespace())
        && card.input.get("port").and_then(|p| p.as_u64()) == Some(443))
    .then_some(host)
}

/// Les avertissements Docker connus des harness, traduits seulement s'ils sont mot pour mot :
/// un autre texte s'affiche tel qu'il arrive.
const DOCKER_WARNINGS: [(&str, &str); 3] = [
    (
        "Docker gives the agent your account's rights on this Mac: it can then read, change and delete your files, outside the project too, and use the network.",
        "Docker donne à l’agent les droits de ton compte sur ce Mac : il peut alors lire, modifier et supprimer tes fichiers, hors du projet aussi, et utiliser le réseau.",
    ),
    (
        "Docker gives the agent your account's rights on this machine: it can then read, change and delete your files, outside the project too, and use the network.",
        "Docker donne à l’agent les droits de ton compte sur cette machine : il peut alors lire, modifier et supprimer tes fichiers, hors du projet aussi, et utiliser le réseau.",
    ),
    (
        "Docker acts with your account's rights on this machine: a container or a build can read and change any of your files, not only this folder. Allowed for the turn, every Docker command runs without asking until the turn ends.",
        "Docker agit avec les droits de ton compte sur cette machine : un conteneur ou une construction d’image peut lire et modifier tous tes fichiers, pas seulement ce dossier. Autorisé pour le tour, chaque commande Docker s’exécute sans demander jusqu’à la fin du tour.",
    ),
];

/// L'avertissement de la carte (`input.warning`), à montrer en entier.
pub fn approval_warning(card: &Card) -> Option<String> {
    let warning = card.input.get("warning").and_then(|w| w.as_str()).map(str::trim).filter(|w| !w.is_empty())?;
    Some(match DOCKER_WARNINGS.iter().find(|(english, _)| *english == warning) {
        Some((english, french)) => tr(english, french).to_owned(),
        None => warning.to_owned(),
    })
}

/// Un argument lisible tel quel dans une ligne de commande, sinon entre apostrophes.
fn shell_word(arg: &str) -> String {
    let plain = !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c));
    if plain { arg.to_owned() } else { format!("'{}'", arg.replace('\'', r"'\''")) }
}

/// La commande Docker et son dossier : `command` et `folder` chez Bash, `argv` et `cwd` chez le Kernel.
fn docker_text(card: &Card) -> Option<String> {
    let field = |name: &str| card.input.get(name).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
    let command = match field("command") {
        Some(command) => command.to_owned(),
        None => {
            let argv = card.input.get("argv")?.as_array()?;
            let words: Option<Vec<String>> = argv.iter().map(|a| a.as_str().map(shell_word)).collect();
            let command = words?.join(" ");
            if command.is_empty() {
                return None;
            }
            command
        }
    };
    let mut text = match field("folder").or_else(|| field("cwd")) {
        Some(folder) => tr_format!("{command}\nin {folder}", "{command}\ndans {folder}"),
        None => command,
    };
    // Le Kernel nomme aussi le programme résolu, le motif de l'agent et le délai.
    if let Some(program) = field("program") {
        text += &tr_format!("\nprogram: {program}", "\nprogramme : {program}");
    }
    if let Some(reason) = field("reason") {
        text += &tr_format!("\nreason: {reason}", "\nmotif : {reason}");
    }
    if let Some(timeout) = card.input.get("timeout").and_then(|t| t.as_u64()) {
        text += &tr_format!("\ntimeout: {timeout} s", "\ndélai : {timeout} s");
    }
    Some(text)
}

/// Icône d'une demande (noms Lucide).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalIcon {
    Terminal,
    SquarePen,
    Wrench,
    Hammer,
}

/// Icône et libellés d'une demande (T3 : `APPROVAL_PRESENTATION`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalPresentation {
    pub icon: ApprovalIcon,
    pub label: &'static str,
    pub detail_label: &'static str,
}

pub fn approval_presentation(kind: RequestKind, name: &str) -> ApprovalPresentation {
    let p = |icon, label, detail_label| ApprovalPresentation { icon, label, detail_label };
    if kind == RequestKind::Trust {
        return p(ApprovalIcon::Wrench, tr("Trust approval", "Autorisation de confiance"), tr("Permission request", "Demande d'autorisation"));
    }
    if name == "run_code" {
        return p(ApprovalIcon::Terminal, tr("Code approval", "Approbation de code"), "Code");
    }
    if name.starts_with("fs.") {
        return p(ApprovalIcon::SquarePen, tr("Edit approval", "Approbation de modification"), tr("Edit", "Modification"));
    }
    if kind == RequestKind::HostCall && name == "bash.https" {
        return p(ApprovalIcon::Terminal, tr("Bash · HTTPS connection", "Bash · Connexion HTTPS"), "Destination");
    }
    if kind == RequestKind::HostCall && name == "bash.mcp" {
        return p(ApprovalIcon::Wrench, tr("Bash · MCP tool", "Bash · Outil MCP"), tr("Call", "Appel"));
    }
    if kind == RequestKind::HostCall && matches!(name, "mcp.start" | "bash.mcp.start") {
        return p(ApprovalIcon::Terminal, tr("MCP server start", "Démarrage d’un serveur MCP"), tr("Command", "Commande"));
    }
    if kind == RequestKind::HostCall && name == "net.connect" {
        return p(ApprovalIcon::Terminal, tr("Kernel · HTTPS connection", "Kernel · Connexion HTTPS"), "Destination");
    }
    if kind == RequestKind::HostCall && name == "bash.docker" {
        return p(ApprovalIcon::Terminal, tr("Bash · Docker", "Bash · Docker"), tr("Command", "Commande"));
    }
    if kind == RequestKind::HostCall && name == "command.docker" {
        return p(ApprovalIcon::Terminal, tr("Docker approval", "Approbation Docker"), tr("Command", "Commande"));
    }
    if kind == RequestKind::HostCall {
        return p(ApprovalIcon::Hammer, tr("Access approval", "Approbation d'accès"), tr("Access request", "Demande d'accès"));
    }
    p(ApprovalIcon::Wrench, tr("Tool approval", "Approbation d'outil"), tr("Tool", "Outil"))
}

/// [`approval_presentation`] d'une carte.
pub fn card_presentation(card: &Card) -> ApprovalPresentation {
    approval_presentation(card.kind, &card.name)
}

/// Une carte `secret.call` dont l'identité n'a pas de valeur au coffre (`secretRequest`) : la
/// valeur saisie part au coffre (`harness_secret_value_set`) AVANT l'approbation, et seulement pour
/// une approbation ; refuser jette la valeur sans la faire partir (logique de `PendingApproval.tsx`).
pub fn stores_value_first(card: &Card, decision: AnswerDecision, typed: Option<&str>) -> bool {
    card.secret_request.is_some() && decision == AnswerDecision::Allow && typed.is_some()
}

/// Ce que dit la carte quand le coffre n'a pas pris la valeur et que le store n'en donne pas la raison.
pub fn vault_busy() -> &'static str {
    tr(
        "The vault could not save the value. Another operation on secrets is in progress.",
        "Le coffre n'a pas pris la valeur : une autre opération sur les secrets est en cours.",
    )
}

/// Le texte d'une demande : le code ou l'entrée de la carte, sinon son résumé.
pub fn approval_text(card: &Card) -> String {
    if bash_https(card) {
        if let Some(host) = https_host(card) {
            return tr_format!("{host}:443\nBash can send project data to this host.", "{host}:443\nBash peut transmettre des données du projet à cet hôte.");
        }
        if !card.summary.trim().is_empty() {
            return card.summary.clone();
        }
    }
    if kernel_connect(card) {
        if let Some(host) = https_host(card) {
            return tr_format!(
                "{host}:443\nThe code of this session can send project data to this host.",
                "{host}:443\nLe code de cette session peut transmettre des données du projet à cet hôte."
            );
        }
        if !card.summary.trim().is_empty() {
            return card.summary.clone();
        }
    }
    // L'avertissement se montre à part (`approval_warning`) : ici, la commande et son dossier.
    if docker(card) && let Some(text) = docker_text(card) {
        return text;
    }
    if bash_mcp(card) {
        let field = |name: &str| card.input.get(name).and_then(|v| v.as_str()).unwrap_or_default();
        let arguments = card.input.get("arguments").filter(|a| a.as_object().is_some_and(|a| !a.is_empty()));
        let arguments = arguments.and_then(|a| serde_json::to_string_pretty(a).ok()).unwrap_or_default();
        return format!("{} · {}\n{arguments}", field("server"), field("tool")).trim_end().to_owned();
    }
    if mcp_start(card) {
        let server = card.input.get("server").and_then(|v| v.as_str()).unwrap_or_default();
        let words = card.input.get("command").and_then(|v| v.as_array()).into_iter().flatten();
        let command = words.filter_map(|w| w.as_str().map(shell_word)).collect::<Vec<_>>().join(" ");
        if !server.is_empty() && !command.is_empty() {
            return tr_format!(
                "{server}\n{command}\nThis server can run code from this project, which the agent may have changed. It runs outside the sandbox, with your account’s rights.",
                "{server}\n{command}\nCe serveur peut exécuter du code de ce projet, que l’agent a pu modifier. Il tourne hors du bac à sable, avec les droits de ton compte."
            );
        }
    }
    let text = super::rows::input_text(&card.input);
    if text.is_empty() { card.summary.clone() } else { text }
}

/// Le résumé d'une écriture, avec le fichier qu'elle vise.
pub fn write_summary(card: &Card) -> String {
    let path = card.input.get("path").and_then(|v| v.as_str()).unwrap_or_default();
    if !path.is_empty() && card.summary.strip_prefix("protected path: ") == Some(path) {
        return tr_format!("protected path: {path}", "Chemin protégé : {path}");
    }
    if path.is_empty() || card.summary.contains(path) {
        card.summary.clone()
    } else if card.summary.is_empty() {
        path.to_owned()
    } else {
        format!("{}\n{path}", card.summary)
    }
}

/// La demande en une ligne, pour qui la lit d'un autre appareil : son détail est donné à part.
pub fn told_afar(card: &Card) -> String {
    let text = if bash_https(card) || kernel_connect(card) { approval_text(card) } else { write_summary(card) };
    text.lines().collect::<Vec<_>>().join(" · ")
}

/// Les fichiers de verrouillage qu'Auto écrit sans carte (`AUTO_WRITTEN` de termorcharness).
const AUTO_WRITTEN: [&str; 2] = ["Cargo.lock", "bun.lock"];

/// La carte `card` est-elle de celles que le mode `mode` n'aurait pas demandées ? Miroir de
/// `PermissionMode::apply` de termorcharness, prudent : passer à ce mode pendant que la carte
/// attend l'approuve au nom de l'utilisateur (le mode ne change côté harness qu'au tour
/// suivant). Plan et Ask n'en lèvent aucune ; Auto lève le code (`run_code`, `delegate`, tâches
/// de fond), les travailleurs, un appel web propre et l'écriture d'un fichier de verrouillage ;
/// Full lève tout. Jamais : la confiance d'un projet, un appel qui porte un secret, une commande
/// sur la machine (Docker compris, `ALWAYS_ASKED` du Kernel), une carte d'une tâche contaminée
/// (son motif dit pourquoi elle est posée à part).
pub fn lifted_by(mode: PermissionMode, card: &Card) -> bool {
    if card.kind == RequestKind::Trust || card.secret_request.is_some() || card.taint.is_some()
        // Une écriture hors du projet se décide toujours à la main.
        || card.root.as_ref().is_some_and(|root| !root.primary)
    {
        return false;
    }
    let name = super::mission::bare_tool(&card.name);
    let host = card.kind == RequestKind::HostCall;
    if host && matches!(name, "secret.call" | "bash.https" | "bash.mcp" | "bash.mcp.start" | "bash.docker" | "command.once" | "command.docker") {
        return false;
    }
    match mode {
        PermissionMode::Plan | PermissionMode::Ask => false,
        PermissionMode::Full => true,
        PermissionMode::Auto => {
            let code = if host {
                matches!(name, "rlm.job_start" | "rlm.job_cancel")
            } else {
                matches!(name, "run_code" | "delegate" | "spawn_task" | "plan_tasks")
            };
            let web = host && matches!(name, "web.fetch" | "web.search") && card.groupable;
            let lockfile = host
                && name == "fs.write"
                && !card.groupable
                && card.input.get("path").and_then(serde_json::Value::as_str).is_some_and(|p| AUTO_WRITTEN.iter().any(|l| p.eq_ignore_ascii_case(l)));
            code || web || lockfile
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::SecretRequest;
    use serde_json::json;

    fn card(secret: bool) -> Card {
        Card {
            root: None,
            id: "card-1".into(),
            task_id: "desk-abc".into(),
            turn: 1,
            kind: RequestKind::HostCall,
            name: "secret.call".into(),
            summary: "appel".into(),
            input: json!({"code": "x = 1"}),
            groupable: false,
            taint: None,
            secret_request: secret.then(|| SecretRequest { identity: "github".into(), hosts: vec!["api.github.com".into()] }),
        }
    }

    /// PendingApproval.test.ts : la valeur part au coffre avant `allow`, jamais pour `deny` ni sans saisie.
    #[test]
    fn valeur_au_coffre_d_abord() {
        assert!(stores_value_first(&card(true), AnswerDecision::Allow, Some("s3cr3t-value")));
        assert!(!stores_value_first(&card(true), AnswerDecision::Deny, Some("s3cr3t-value")));
        assert!(!stores_value_first(&card(true), AnswerDecision::Allow, None));
        assert!(!stores_value_first(&card(false), AnswerDecision::Allow, Some("x")));
        assert_eq!(approval_text(&card(false)), "x = 1");
        assert_eq!(approval_text(&Card { input: serde_json::Value::Null, ..card(false) }), "appel");
    }

    fn request(kind: RequestKind, name: &str, groupable: bool, input: serde_json::Value) -> Card {
        Card { kind, name: name.into(), groupable, input, ..card(false) }
    }

    #[test]
    fn libelles_francais_et_portees_du_protocole() {
        let bash = request(RequestKind::HostCall, "bash.https", true, json!({"host":"example.org", "port":443}));
        let kernel = request(RequestKind::Tool, "run_code", true, json!({"code":"print(1)"}));
        let actions = |card: &Card| card_options(card).into_iter().map(|o| (o.key, o.decision, o.scope)).collect::<Vec<_>>();
        let original = (actions(&bash), actions(&kernel));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(card_presentation(&bash).label, "Bash · Connexion HTTPS");
            assert!(approval_text(&bash).contains("données du projet"));
            assert_eq!(card_options(&bash)[1].label, "Autoriser une fois");
            assert_eq!(card_presentation(&kernel).label, "Approbation de code");
            assert_eq!(card_options(&kernel)[2].label, "Autoriser pour ce tour");
            assert_eq!((actions(&bash), actions(&kernel)), original);
        });
    }

    /// Une carte groupable qui n'annonce pas le tour (outil MCP de Bash, code du Kernel) : ses
    /// portées plus larges disent ce que le harness garde, jamais « cette demande uniquement ».
    #[test]
    fn portees_d_une_carte_groupable_decrites() {
        let mcp = request(RequestKind::HostCall, "bash.mcp", true, json!({"server":"notion", "tool":"create-page"}));
        let code = request(RequestKind::Tool, "run_code", true, json!({"code":"print(1)"}));
        for card in [&mcp, &code] {
            let helps = card_options(card).iter().map(|o| (o.key, option_help(card, o))).collect::<Vec<_>>();
            assert_eq!(helps, [
                ("deny", "For this request only".to_string()),
                ("allow", "For this request only".to_string()),
                ("allow-turn", "Requests like this one until this turn ends".to_string()),
                ("allow-task", "Requests like this one for the rest of this session".to_string()),
            ], "{}", card.name);
        }
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            let helps = card_options(&mcp).iter().map(|o| option_help(&mcp, o)).collect::<Vec<_>>();
            assert_eq!(helps[2..], ["Les demandes de ce type jusqu’à la fin du tour", "Les demandes de ce type pour le reste de cette session"]);
        });
    }

    /// DEV-INS-322 : la carte d'un démarrage montre le serveur, sa commande et le risque ; l'accord
    /// ne vaut qu'une fois, et passer en Auto ne le donne pas.
    #[test]
    fn a_server_start_shows_its_command_and_is_allowed_once() {
        use inser_core::i18n::{Language, with_language};
        for name in ["mcp.start", "bash.mcp.start"] {
            let card = request(RequestKind::HostCall, name, false, json!({"server": "outils", "command": ["node", "./mon serveur.js"]}));
            assert_eq!(card_presentation(&card).label, "MCP server start");
            let text = approval_text(&card);
            assert!(text.starts_with("outils\nnode './mon serveur.js'\nThis server can run code from this project"), "{text}");
            with_language(Language::French, || {
                assert_eq!(card_presentation(&card).label, "Démarrage d’un serveur MCP");
                assert!(approval_text(&card).contains("hors du bac à sable, avec les droits de ton compte"));
            });
            let allow: Vec<_> = card_options(&card).into_iter().filter(|o| o.decision == AnswerDecision::Allow).collect();
            assert_eq!(allow.iter().map(|o| (o.label, o.scope)).collect::<Vec<_>>(), [("Allow once", Scope::Once)]);
            assert!(!lifted_by(PermissionMode::Auto, &card));
            assert!(crate::store::approvals::device::approved_here_only(&card), "jamais depuis un autre appareil");
        }
        assert!(lifted_by(PermissionMode::Full, &request(RequestKind::HostCall, "mcp.start", false, json!({}))));
        assert!(!lifted_by(PermissionMode::Full, &request(RequestKind::HostCall, "bash.mcp.start", false, json!({}))));
    }

    #[test]
    fn bash_mcp_montre_l_appel_et_offre_les_portees_sans_jamais_etre_leve_par_le_mode() {
        let input = json!({"server":"notion", "tool":"create-page", "arguments":{"title":"A"}});
        let card = request(RequestKind::HostCall, "bash.mcp", true, input);
        assert_eq!(approval_text(&card), "notion · create-page\n{\n  \"title\": \"A\"\n}");
        assert_eq!(card_presentation(&card).label, "Bash · MCP tool");
        assert_eq!(card_options(&card).iter().map(|o| o.key).collect::<Vec<_>>(), ["deny", "allow", "allow-turn", "allow-task"]);
        for mode in [PermissionMode::Auto, PermissionMode::Full] {
            assert!(!lifted_by(mode, &card), "une carte MCP attend l'utilisateur");
        }
    }

    fn bash_docker() -> Card {
        let input = json!({
            "command": "docker compose up -d postgres", "folder": "/Users/moi/shop-api",
            "warning": DOCKER_WARNINGS[0].0, "allowForTurn": true,
        });
        request(RequestKind::HostCall, "bash.docker", false, input)
    }

    fn kernel_docker() -> Card {
        let input = json!({
            "argv": ["docker", "run", "-e", "POSTGRES_PASSWORD=dev pass", "postgres:17"], "cwd": "/Users/moi/shop-api",
            "program": "/usr/local/bin/docker", "reason": "base de test", "timeout": 600,
            "warning": DOCKER_WARNINGS[2].0, "allowForTurn": true,
        });
        request(RequestKind::HostCall, "command.docker", true, input)
    }

    /// La carte de connexion du Kernel intégré (`net.connect`, groupable, `allowForTurn`).
    fn net_connect(allow_for_turn: bool) -> Card {
        let mut input = json!({"host": "api.stripe.com", "port": 443});
        if allow_for_turn {
            input["allowForTurn"] = json!(true);
        }
        Card {
            summary: "Connect to api.stripe.com:443. The code of this session can send project data there.".into(),
            ..request(RequestKind::HostCall, "net.connect", true, input)
        }
    }

    fn turn_card(host: &str) -> Card {
        request(RequestKind::HostCall, "bash.https", false, json!({"host": host, "port": 443, "allowForTurn": true}))
    }

    /// Une carte qui annonce le tour : trois actions en ligne, le tour en action principale, et
    /// jamais la tâche, même sur une carte groupable du Kernel.
    #[test]
    fn carte_pour_le_tour_trois_actions_par_type() {
        let actions = |card: &Card| {
            card_options(card).into_iter().map(|o| (o.key, o.decision, o.scope, o.placement, o.tone)).collect::<Vec<_>>()
        };
        use {AnswerDecision::*, ApprovalPlacement::Primary, ApprovalTone::*};
        let expected = [
            ("deny", Deny, Scope::Once, Primary, Muted),
            ("allow", Allow, Scope::Once, Primary, Muted),
            ("allow-turn", Allow, Scope::Turn, Primary, Default),
        ];
        for card in [turn_card("api.stripe.com"), turn_card("registry.npmjs.org"), bash_docker(), kernel_docker(), net_connect(true)] {
            assert!(turn_wide(&card), "{}", card.name);
            assert_eq!(actions(&card), expected, "{}", card.name);
            let labels = card_options(&card).iter().map(|o| o.label).collect::<Vec<_>>();
            assert_eq!(labels, ["Deny", "Allow once", "Allow for this turn"]);
            inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
                let labels = card_options(&card).iter().map(|o| o.label).collect::<Vec<_>>();
                assert_eq!(labels, ["Refuser", "Autoriser une fois", "Autoriser pour ce tour"]);
            });
        }
        let help = |card: &Card, key: &str| {
            let option = card_options(card).into_iter().find(|o| o.key == key).unwrap_or_else(|| panic!("{key}"));
            option_help(card, &option)
        };
        assert_eq!(help(&turn_card("api.stripe.com"), "allow-turn"), "All connections to api.stripe.com:443 until this turn ends");
        assert_eq!(help(&bash_docker(), "allow-turn"), "Every Docker command until this turn ends");
        assert_eq!(help(&kernel_docker(), "allow"), "For this request only");
        assert_eq!(help(&bash_docker(), "deny"), "Refuses Docker for the rest of this turn");
        assert_eq!(help(&turn_card("api.stripe.com"), "deny"), "Refuses api.stripe.com:443 until this turn ends");
        assert_eq!(help(&turn_card("registry.npmjs.org"), "deny"), "Deny this request", "carte npm d'Orcharness 0.0.2");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(help(&turn_card("api.stripe.com"), "allow-turn"), "Toutes les connexions à api.stripe.com:443 jusqu’à la fin du tour");
            assert_eq!(
                help(&kernel_docker(), "allow-turn"),
                "Toutes les commandes Docker jusqu’à la fin du tour, sauf si un fichier secret rencontré depuis impose de redemander"
            );
            assert_eq!(help(&bash_docker(), "allow-turn"), "Toutes les commandes Docker jusqu’à la fin du tour");
            assert_eq!(help(&kernel_docker(), "deny"), "Refuse Docker pour le reste du tour");
            assert_eq!(help(&turn_card("api.stripe.com"), "deny"), "Refuse api.stripe.com:443 jusqu’à la fin du tour");
            assert_eq!(help(&turn_card("registry.npmjs.org"), "deny"), "Refuser cette demande");
        });
    }

    /// La connexion du Kernel nomme l'hôte exact et ce que couvre chaque réponse : « une fois »,
    /// la cellule ou la commande en arrière-plan qui l'a demandée ; le tour ; un refus, le tour.
    #[test]
    fn net_connect_nomme_l_hote_et_la_portee_effective() {
        let card = net_connect(true);
        let help = |card: &Card, key: &str| {
            let option = card_options(card).into_iter().find(|o| o.key == key).unwrap_or_else(|| panic!("{key}"));
            option_help(card, &option)
        };
        assert_eq!(card_presentation(&card).label, "Kernel · HTTPS connection");
        assert_eq!(approval_text(&card), "api.stripe.com:443\nThe code of this session can send project data to this host.");
        assert_eq!(help(&card, "allow"), "Connections to api.stripe.com:443 from the cell or background command that asked");
        assert_eq!(
            help(&card, "allow-turn"),
            "All connections to api.stripe.com:443 until this turn ends, unless a secret file met since then requires approval again"
        );
        assert_eq!(help(&card, "deny"), "Refuses api.stripe.com:443 until this turn ends");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(card_presentation(&card).label, "Kernel · Connexion HTTPS");
            assert_eq!(approval_text(&card), "api.stripe.com:443\nLe code de cette session peut transmettre des données du projet à cet hôte.");
            assert_eq!(help(&card, "allow"), "Les connexions à api.stripe.com:443 de la cellule ou de la commande en arrière-plan qui l’a demandée");
            assert_eq!(
                help(&card, "allow-turn"),
                "Toutes les connexions à api.stripe.com:443 jusqu’à la fin du tour, sauf si un fichier secret rencontré depuis impose de redemander"
            );
            assert_eq!(help(&card, "deny"), "Refuse api.stripe.com:443 jusqu’à la fin du tour");
        });
        // Un Kernel qui n'annonce pas le tour : ses portées restent, la portée de « une fois » aussi.
        let older = net_connect(false);
        assert_eq!(card_options(&older).iter().map(|o| o.key).collect::<Vec<_>>(), ["deny", "allow", "allow-turn", "allow-task"]);
        assert_eq!(help(&older, "allow"), "Connections to api.stripe.com:443 from the cell or background command that asked");
        // Un hôte illisible : le résumé du harness, jamais un hôte inventé.
        let odd = Card { input: json!({"host": "bad host", "port": 443, "allowForTurn": true}), ..card };
        assert_eq!(approval_text(&odd), odd.summary);
        assert_eq!(help(&odd, "allow-turn"), "Every such request until this turn ends, unless a secret file met since then requires approval again");
    }

    /// L'avertissement en entier, à part ; puis la commande et son dossier, des deux harness.
    #[test]
    fn docker_montre_l_avertissement_la_commande_et_le_dossier() {
        let bash = bash_docker();
        assert_eq!(card_presentation(&bash).label, "Bash · Docker");
        assert_eq!(approval_warning(&bash).as_deref(), Some(DOCKER_WARNINGS[0].0));
        assert_eq!(approval_text(&bash), "docker compose up -d postgres\nin /Users/moi/shop-api");
        let kernel = kernel_docker();
        assert_eq!(card_presentation(&kernel).label, "Docker approval");
        assert_eq!(approval_warning(&kernel).as_deref(), Some(DOCKER_WARNINGS[2].0));
        assert_eq!(
            approval_text(&kernel),
            "docker run -e 'POSTGRES_PASSWORD=dev pass' postgres:17\nin /Users/moi/shop-api\nprogram: /usr/local/bin/docker\nreason: base de test\ntimeout: 600 s"
        );
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(card_presentation(&kernel).label, "Approbation Docker");
            assert_eq!(approval_warning(&bash).as_deref(), Some(DOCKER_WARNINGS[0].1));
            assert_eq!(approval_warning(&kernel).as_deref(), Some(DOCKER_WARNINGS[2].1));
            assert_eq!(approval_text(&bash), "docker compose up -d postgres\ndans /Users/moi/shop-api");
            assert!(approval_text(&kernel).ends_with("\nprogramme : /usr/local/bin/docker\nmotif : base de test\ndélai : 600 s"));
            // Un texte que la table ne connaît pas s'affiche tel qu'il arrive, jamais réécrit.
            let other = Card { input: json!({"warning": "  Docker sees everything.  ", "command": "docker ps"}), ..bash.clone() };
            assert_eq!(approval_warning(&other).as_deref(), Some("Docker sees everything."));
            assert_eq!(approval_text(&other), "docker ps");
        });
        assert_eq!(shell_word("it's"), r"'it'\''s'");
        assert_eq!(shell_word(""), "''");
        // Sans commande lisible, l'entrée entière plutôt qu'une carte vide.
        let bare = Card { input: json!({"argv": [1, 2]}), ..kernel.clone() };
        assert!(approval_text(&bare).contains("argv"));
        assert_eq!(approval_warning(&Card { input: json!({"warning": " "}), ..kernel }), None);
    }

    /// Docker et les commandes sur la machine gardent leur carte dans tout mode, comme
    /// `ALWAYS_ASKED` du Kernel : choisir Yolo ne répond jamais à leur place.
    #[test]
    fn docker_garde_sa_carte_dans_tout_mode() {
        let once = request(RequestKind::HostCall, "command.once", false, json!({"argv": ["make"], "cwd": "/p"}));
        for card in [bash_docker(), kernel_docker(), once, turn_card("api.stripe.com")] {
            for mode in [PermissionMode::Plan, PermissionMode::Ask, PermissionMode::Auto, PermissionMode::Full] {
                assert!(!lifted_by(mode, &card), "{} {mode:?}", card.name);
            }
        }
    }

    /// Un harness plus ancien n'envoie pas `allowForTurn` : ses cartes gardent leurs portées.
    #[test]
    fn carte_d_un_harness_plus_ancien() {
        let keys = |card: &Card| card_options(card).into_iter().map(|o| (o.key, o.scope, o.placement)).collect::<Vec<_>>();
        use ApprovalPlacement::*;
        for groupable in [false, true] {
            let https = request(RequestKind::HostCall, "bash.https", groupable, json!({"host":"example.org","port":443}));
            assert!(!turn_wide(&https));
            assert_eq!(keys(&https), [("deny", Scope::Once, Primary), ("allow", Scope::Once, Primary)]);
        }
        let code = request(RequestKind::Tool, "run_code", true, json!({"code":"print(1)"}));
        assert_eq!(keys(&code), [
            ("deny", Scope::Once, Primary), ("allow", Scope::Once, Primary),
            ("allow-turn", Scope::Turn, More), ("allow-task", Scope::Task, More),
        ]);
        let host_command = request(RequestKind::HostCall, "command.once", false, json!({"argv": ["make"]}));
        assert_eq!(keys(&host_command), [("deny", Scope::Once, Primary), ("allow", Scope::Once, Primary)]);
        // Un champ approché, une confiance ou un secret ne font pas une carte pour le tour.
        for card in [
            request(RequestKind::HostCall, "bash.https", false, json!({"host":"example.org","port":443,"allowForTurn":"true"})),
            request(RequestKind::Trust, "run_code", false, json!({"allowForTurn": true})),
            Card { input: json!({"code": "x", "allowForTurn": true}), ..card(true) },
        ] {
            assert!(!turn_wide(&card));
            assert!(card_options(&card).iter().all(|o| o.scope != Scope::Turn || o.placement == More));
        }
    }

    #[test]
    fn bash_https_demande_un_accord_explicite_pour_chaque_connexion() {
        let card = request(RequestKind::HostCall, "bash.https", true, json!({"host":"example.org", "port":443}));
        assert_eq!(card_presentation(&card).label, "Bash · HTTPS connection");
        assert!(approval_text(&card).contains("example.org:443"));
        assert!(approval_text(&card).contains("project data"));
        let options = card_options(&card);
        assert_eq!(options.len(), 2);
        assert!(options.iter().all(|o| o.scope == Scope::Once));
        assert_eq!(options[1].label, "Allow once");
        for mode in [PermissionMode::Plan, PermissionMode::Auto, PermissionMode::Full] {
            assert!(!lifted_by(mode, &card));
        }
        assert_eq!(approval_text(&Card { input: json!({"host":"bad\nhost", "port":443}), ..card }), "appel");
    }

    /// Passer à un mode pendant qu'une carte attend : seules les demandes que ce mode n'aurait pas
    /// posées sont levées, comme `PermissionMode::apply` de termorcharness.
    #[test]
    fn ce_qu_un_mode_leve() {
        use PermissionMode::*;
        let code = request(RequestKind::Tool, "run_code", true, json!({"code": "print(1)"}));
        let web = request(RequestKind::HostCall, "web.search", true, json!({"query": "météo"}));
        let write = request(RequestKind::HostCall, "fs.write", false, json!({"path": ".env"}));
        let lock = request(RequestKind::HostCall, "fs.write", false, json!({"path": "Cargo.lock"}));
        let mcp = request(RequestKind::HostCall, "mcp.call", true, json!({}));
        for c in [&code, &web, &write, &lock, &mcp] {
            assert!(!lifted_by(Plan, c) && !lifted_by(Ask, c), "{}", c.name);
            assert!(lifted_by(Full, c), "{}", c.name);
        }
        assert!(lifted_by(Auto, &code) && lifted_by(Auto, &web) && lifted_by(Auto, &lock));
        assert!(lifted_by(Auto, &request(RequestKind::Tool, "mcp__kernel__spawn_task", true, json!({}))));
        // Un chemin protégé autre qu'un fichier de verrouillage, un outil MCP : leur carte reste.
        assert!(!lifted_by(Auto, &write) && !lifted_by(Auto, &mcp));
        // Jamais levées : un secret, une tâche contaminée, la confiance d'un projet.
        assert!(!lifted_by(Full, &card(false)) && !lifted_by(Full, &card(true)));
        assert!(!lifted_by(Full, &Card { taint: Some("contexte contaminé par .env".into()), ..code.clone() }));
        assert!(!lifted_by(Full, &request(RequestKind::Trust, "run_code", false, json!({}))));
        // Un appel web contaminé arrive en carte non groupable : Auto la garde.
        assert!(!lifted_by(Auto, &Card { groupable: false, ..web }));
    }
}
