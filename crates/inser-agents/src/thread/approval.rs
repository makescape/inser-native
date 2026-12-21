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
            label: tr("Always allow for this task", "Toujours autoriser pour cette tâche"),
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

/// Seul le registre public peut proposer des connexions groupées pour le tour.
/// Le champ général `groupable` ne suffit jamais à étendre un accès réseau.
pub(crate) fn bash_npm_turn(card: &Card) -> bool {
    bash_https(card)
        && card.input["host"] == "registry.npmjs.org"
        && card.input["port"] == 443
        && card.input["allowForTurn"] == true
        && card.secret_request.is_none()
}

pub fn card_options(card: &Card) -> Vec<ApprovalOption> {
    let once = bash_https(card);
    let mut options = approval_options(card.groupable && !once);
    if once && let Some(allow) = options.iter_mut().find(|o| o.decision == AnswerDecision::Allow) {
        allow.label = tr("Allow once", "Autoriser une fois");
    }
    if bash_npm_turn(card) {
        options.push(ApprovalOption {
            key: "allow-turn",
            label: tr("Allow npm this turn", "Autoriser npm pour ce tour"),
            decision: AnswerDecision::Allow,
            scope: Scope::Turn,
            placement: ApprovalPlacement::Primary,
            tone: ApprovalTone::Muted,
        });
    }
    options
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
        if let Some(host) = card.input.get("host").and_then(|h| h.as_str())
            && !host.is_empty() && !host.chars().any(|c| c.is_control() || c.is_whitespace())
            && card.input.get("port").and_then(|p| p.as_u64()) == Some(443)
        {
            return tr_format!("{host}:443\nBash can send project data to this host.", "{host}:443\nBash peut transmettre des données du projet à cet hôte.");
        }
        if !card.summary.trim().is_empty() {
            return card.summary.clone();
        }
    }
    if bash_mcp(card) {
        let field = |name: &str| card.input.get(name).and_then(|v| v.as_str()).unwrap_or_default();
        let arguments = card.input.get("arguments").filter(|a| a.as_object().is_some_and(|a| !a.is_empty()));
        let arguments = arguments.and_then(|a| serde_json::to_string_pretty(a).ok()).unwrap_or_default();
        return format!("{} · {}\n{arguments}", field("server"), field("tool")).trim_end().to_owned();
    }
    let text = super::rows::input_text(&card.input);
    if text.is_empty() { card.summary.clone() } else { text }
}

/// Les fichiers de verrouillage qu'Auto écrit sans carte (`AUTO_WRITTEN` de termorcharness).
const AUTO_WRITTEN: [&str; 2] = ["Cargo.lock", "bun.lock"];

/// La carte `card` est-elle de celles que le mode `mode` n'aurait pas demandées ? Miroir de
/// `PermissionMode::apply` de termorcharness, prudent : passer à ce mode pendant que la carte
/// attend l'approuve au nom de l'utilisateur (le mode ne change côté harness qu'au tour
/// suivant). Plan et Ask n'en lèvent aucune ; Auto lève le code (`run_code`, `delegate`, tâches
/// de fond), les travailleurs, un appel web propre et l'écriture d'un fichier de verrouillage ;
/// Full lève tout. Jamais : la confiance d'un projet, un appel qui porte un secret, une carte
/// d'une tâche contaminée (son motif dit pourquoi elle est posée à part).
pub fn lifted_by(mode: PermissionMode, card: &Card) -> bool {
    if card.kind == RequestKind::Trust || card.secret_request.is_some() || card.taint.is_some() {
        return false;
    }
    let name = super::mission::bare_tool(&card.name);
    let host = card.kind == RequestKind::HostCall;
    if host && matches!(name, "secret.call" | "bash.https" | "bash.mcp") {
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

    #[test]
    fn bash_npm_exige_la_portee_annoncee_et_le_registre_exact() {
        let input = json!({"host":"registry.npmjs.org","port":443,"allowForTurn":true});
        let card = request(RequestKind::HostCall, "bash.https", false, input);
        let options = card_options(&card);
        assert_eq!(options.iter().map(|o| o.scope).collect::<Vec<_>>(), [Scope::Once, Scope::Once, Scope::Turn]);
        assert_eq!(options[2].decision, AnswerDecision::Allow);
        assert!(!lifted_by(PermissionMode::Full, &card));
        for input in [
            json!({"host":"registry.npmjs.org","port":443}),
            json!({"host":"registry.npmjs.org.example","port":443,"allowForTurn":true}),
            json!({"host":"registry.npmjs.org","port":80,"allowForTurn":true}),
        ] {
            let other = request(RequestKind::HostCall, "bash.https", true, input);
            assert!(card_options(&other).iter().all(|o| o.scope == Scope::Once));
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
