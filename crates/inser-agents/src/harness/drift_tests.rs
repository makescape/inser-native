//! Dérive RPC. Même sans dépôt voisin, le contrat versionné s'applique au client, à ses
//! extensions et aux appels directs du transport. Avec Orcharness, on contrôle aussi les
//! sources courantes, les droits et la grille de prix.

mod snapshot;

/// Les objets du contrat recopiés tels quels dans Inser, y compris les extensions MCP.
const TYPES: &[&str] = &[
    "AnswerQuestion",
    "ApiEndpoint",
    "ApplyRecovery",
    "AuditExportEnd",
    "AuditLine",
    "AuditPage",
    "AuditStatus",
    "AttachmentInput",
    "AuditQuery",
    "Compatibility",
    "ConfiguredView",
    "DayActivity",
    "DeleteSession",
    "DeviceCode",
    "DiffLine",
    "DirEntry",
    "EndpointAdd",
    "EndpointModel",
    "ExtensionChanges",
    "ExtensionComponent",
    "ExtensionContents",
    "ExtensionEntry",
    "ExtensionFile",
    "ExtensionHook",
    "ExtensionHookDecide",
    "ExtensionIgnored",
    "ExtensionInstall",
    "ExtensionInstalled",
    "ExtensionList",
    "ExtensionRemove",
    "ExtensionRemoved",
    "ExtensionReview",
    "ExtensionReviewCall",
    "ExtensionServer",
    "ExtensionSet",
    "ExtensionVariable",
    "ExtensionWarning",
    "FileChange",
    "FlagView",
    "ForkView",
    "FreshContextGuard",
    "GoalControl",
    "GoalLimits",
    "InstanceAdd",
    "InstanceUpdate",
    "ManagedView",
    "ManifestView",
    "McpLogout",
    "McpPrompt",
    "McpPromptArgument",
    "McpServerStatus",
    "McpTaskServer",
    "McpTaskServers",
    "MemoryAdd",
    "MemoryDecide",
    "MemoryDecided",
    "MemoryForget",
    "MemoryForgotten",
    "MemoryNote",
    "MemoryOrigin",
    "MemoryQuery",
    "MemoryRecipient",
    "MemoryReplaced",
    "MemoryResume",
    "MemoryScope",
    "MemoryView",
    "NativeImport",
    "NativeImportCheck",
    "NativeImportProvider",
    "NativeImportReady",
    "NativeImportRefused",
    "OpenCodeCustomModel",
    "OpenCodeSettingsUpdate",
    "OpenCodeSettingsView",
    "OpenCodeVariableUpdate",
    "PlanAssemblyProposalView",
    "PlanControl",
    "PlanControlState",
    "PlanHold",
    "PolicyAudit",
    "PolicyProblem",
    "PolicyRules",
    "PolicyServer",
    "PolicyView",
    "ProgramView",
    "ProposedPlanDecisionCall",
    "ProviderActivity",
    "PublishCall",
    "Question",
    "QuestionOption",
    "QuestionRequest",
    "RebaseCall",
    "RestorePreview",
    "RestoredFile",
    "ResumeAfterTurn",
    "SecretIdentities",
    "SecretIdentitiesSave",
    "SecretIdentityEntry",
    "SecretIdentityView",
    "SecretValueSet",
    "SessionListing",
    "SteerResult",
    "StopTurn",
    "TaskDir",
    "TaskFile",
    "TaskView",
    "TurnAttachment",
    "TurnAttachmentsCall",
    "TurnChanges",
    "TurnChangesCall",
    "TurnChangesIndex",
    "TurnHistoryPreview",
    "TurnHistoryRefused",
    "TurnRef",
    "TurnRetentionCall",
    "TurnRetentionReceipt",
    "TurnRetentionState",
    "UpdateOutcome",
    "UpdateTarget",
    "UsageBucket",
    "UsageSummary",
    "UsageSummaryCall",
    "VariantReceiptCall",
    "VariantRefused",
    "WorkerSession",
    "WorkerSessions",
    "WorktreeProof",
];

/// Un champ d'un type objet : son nom, s'il est facultatif, si `null` est permis.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FieldShape {
    pub name: String,
    pub optional: bool,
    pub nullable: bool,
}

/// Le source sans ses commentaires.
fn uncomment(source: &str) -> String {
    let block = regex::Regex::new(r"(?s)/\*.*?\*/").expect("motif");
    let line = regex::Regex::new(r"//[^\n]*").expect("motif");
    line.replace_all(&block.replace_all(source, ""), "").into_owned()
}

/// Découpe `text` aux séparateurs de premier niveau (hors `{}`, `<>`, `()`, `[]`).
fn split_top(text: &str, seps: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let mut prev = ' ';
    for c in text.chars() {
        if "{<([".contains(c) {
            depth += 1;
        } else if "}>)]".contains(c) && !(c == '>' && prev == '=') {
            depth -= 1;
        } else if depth == 0 && seps.contains(c) {
            parts.push(std::mem::take(&mut current));
            prev = c;
            continue;
        }
        current.push(c);
        prev = c;
    }
    parts.push(current);
    parts.into_iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect()
}

/// Les champs de premier niveau de `export type <name> = { … }` (TypeScript) ; `None` : type absent.
pub fn fields_of(source: &str, name: &str) -> Option<Vec<FieldShape>> {
    let text = uncomment(source);
    let head = regex::Regex::new(&format!(r"export\s+type\s+{name}\s*=\s*\{{")).expect("motif").find(&text)?;
    let mut depth = 1;
    let rest = &text[head.end()..];
    let mut end = None;
    for (i, c) in rest.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let field = regex::Regex::new(r#"(?s)^"?([A-Za-z_$][\w$]*)"?\s*(\?)?\s*:\s*(.+)$"#).expect("motif");
    split_top(&rest[..end?], ",;\n")
        .iter()
        .map(|f| {
            let m = field.captures(f)?;
            Some(FieldShape {
                name: m[1].to_string(),
                optional: m.get(2).is_some(),
                nullable: split_top(m[3].trim(), "|").iter().any(|t| t == "null"),
            })
        })
        .collect()
}

/// Les noms de `export type HarnessMethod = "a" | "b" …` ; `None` : type absent.
pub fn methods_of(source: &str) -> Option<Vec<String>> {
    let text = uncomment(source);
    let found = regex::Regex::new(r"export\s+type\s+HarnessMethod\s*=\s*([^;]+);").expect("motif").captures(&text)?;
    let name = regex::Regex::new(r#"^"([a-z0-9_]+)"$"#).expect("motif");
    found[1].trim_start().trim_start_matches('|').split('|').map(|s| Some(name.captures(s.trim())?[1].to_string())).collect()
}

fn camel(snake: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in snake.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// Les champs d'une structure de `contract.rs`, tels que serde les écrit (camelCase) :
/// `Option` + `skip_serializing_if` → facultatif ; `Option` → `null` permis. `flatten` ignoré.
pub fn rust_fields_of(source: &str, name: &str) -> Option<Vec<FieldShape>> {
    let head = format!("pub struct {name} {{");
    let start = source.find(&head)? + head.len();
    let body = &source[start..start + source[start..].find("\n}")?];
    let mut out = Vec::new();
    let mut attrs = String::new();
    let rename = regex::Regex::new(r#"rename = "([^"]+)""#).expect("motif");
    for line in body.lines().map(str::trim) {
        if line.starts_with("#[") {
            attrs.push_str(line);
            continue;
        }
        let Some(rest) = line.strip_prefix("pub ") else { continue };
        let Some((field, ty)) = rest.split_once(':') else { continue };
        if !attrs.contains("flatten") {
            let option = ty.trim().starts_with("Option<");
            let name = rename
                .captures(&attrs)
                .map(|c| c[1].to_string())
                .unwrap_or_else(|| camel(field.trim()));
            let skipped = attrs.contains("skip_serializing_if") || attrs.contains("is_false");
            out.push(FieldShape { name, optional: skipped, nullable: option && !skipped });
        }
        attrs.clear();
    }
    Some(out)
}

const OURS: &str = concat!(
    include_str!("contract.rs"),
    include_str!("client/mcp.rs"),
    include_str!("client/mcp_auth.rs"),
    include_str!("extensions.rs"),
    include_str!("memory.rs"),
    include_str!("policy.rs"),
    include_str!("../../../inser-core/src/policy.rs"),
    include_str!("native_import.rs"),
    include_str!("turn_history.rs"),
    include_str!("../../../inser-core/src/harness/ssh.rs"),
);
const CORE: &str = include_str!("../../../inser-core/src/harness/mod.rs");
const SSH: &str = include_str!("../../../inser-core/src/harness/ssh.rs");

// On lit les fichiers de production avant leur module de tests, où figurent notamment des
// appels volontairement inconnus. Le transport joint deux commandes propres au daemon Bash.
fn production(source: &str) -> &str {
    source.split_once("\nmod tests {").map_or(source, |(code, _)| code)
}

fn client_sources() -> String {
    [
        include_str!("client.rs"),
        include_str!("bash/managed.rs"),
        include_str!("client/mcp.rs"),
        include_str!("client/mcp_auth.rs"),
        include_str!("extensions.rs"),
        include_str!("memory.rs"),
        include_str!("policy.rs"),
        include_str!("native_import.rs"),
        include_str!("release.rs"),
        include_str!("turn_history.rs"),
        include_str!("turn_history/conversation_fork.rs"),
        include_str!("../thread/agents/stop.rs"),
        SSH,
        // Les règles programmées, appelées par le propriétaire du service.
        include_str!("../../../inser-core/src/harness/schedule/upstream.rs"),
        include_str!("../../../inser-core/src/harness/schedule/follow.rs"),
    ].map(production).join("\n")
}

const BASH_ONLY: [&str; 2] = ["harness_mcp_serve", "harness_mcp_reply"];
use super::client::turn_history::{CONVERSATION_FORK_METHODS, CONVERSATION_METHODS};

fn bash_specific(method: &str) -> bool {
    matches!(method, super::client::TURN_CHANGES_METHOD | super::client::SET_TURN_RETENTION_METHOD)
        || method == super::client::turn_history::KEPT_COPIES_METHOD
        || super::managed::METHODS.contains(&method) || method == super::managed::RESUME
        || CONVERSATION_METHODS.contains(&method) || CONVERSATION_FORK_METHODS.contains(&method)
}

/// Les commandes propres à inser, servies par le transport lui-même : jamais transmises au daemon.
const LOCAL: [&str; 3] = [
    super::client::inser_methods::FLAGS_FILE_SET,
    super::client::inser_methods::DIAGNOSE,
    super::client::inser_methods::METHODS,
];

/// Les noms locaux qu'inser-core transmet au Kernel sous un autre nom (`HarnessState::serving`) :
/// sous Bash, les réglages lisent les moteurs et les modèles du Kernel. Le contrat doit avoir
/// le nom transmis ; le nom local n'y est pas cherché.
const RELAYED: [(&str, &str); 2] = [
    (inser_core::harness::MACHINE_ENGINES, "harness_engines"),
    (inser_core::harness::MACHINE_MODELS, "harness_models"),
];

/// Les méthodes du protocole 1 (codeharness) que le protocole 2 (termorcharness) n'a plus. Les
/// pages de réglages qui les appellent sont masquées quand le harness ne les offre pas
/// (`settings::pages::required_method`) ; l'assemblage d'un plan n'est proposé que par
/// l'orchestration, que le protocole 2 n'a pas non plus. Une méthode revenue est un écart.
const PROTOCOL_1: [&str; 9] = [
    "harness_budget_pool",
    "harness_budget_set",
    "harness_opencode_settings",
    "harness_opencode_settings_save",
    "harness_plan_assembly",
    "harness_quota_fallbacks",
    "harness_quota_fallbacks_save",
    "harness_schedules",
    "harness_schedules_save",
];

/// Les types de ces méthodes : le pilote OpenCode natif et l'assemblage d'un plan. Un type revenu
/// est de nouveau comparé.
const PROTOCOL_1_TYPES: [&str; 5] =
    ["OpenCodeCustomModel", "OpenCodeSettingsView", "OpenCodeSettingsUpdate", "OpenCodeVariableUpdate", "PlanAssemblyProposalView"];

/// La liste des travailleurs n'existe que dans les versions qui la proposent (absente du
/// protocole 2 et d'orcharness 0.4.0). inser ne la lit que si le daemon l'annonce
/// (`AgentsStore::workers_offered` : `workersProtocol` et l'inventaire). Son absence n'est
/// admise que si la méthode, les deux types et la capacité manquent ensemble.
const WORKERS: &str = "harness_workers";
const WORKER_TYPES: [&str; 2] = ["WorkerSessions", "WorkerSession"];

/// Les noms `harness_*` que `client` cite.
fn called_methods(client: &str) -> Vec<String> {
    let mut called: Vec<String> =
        regex::Regex::new(r#""(harness_[a-z0-9_]+)""#).expect("motif").captures_iter(&uncomment(client)).map(|m| m[1].to_string()).collect();
    called.sort();
    called.dedup();
    called
}

fn all_methods(client: &str) -> Vec<String> {
    let mut called = called_methods(client);
    called.extend(called_methods(production(CORE)));
    called.sort();
    called.dedup();
    called
}

/// Le nom sous lequel `method` part vers le daemon.
fn transmitted(method: &str) -> &str {
    RELAYED.iter().find(|(local, _)| *local == method).map_or(method, |(_, sent)| sent)
}

/// La version du contrat propose les travailleurs : la méthode, ou l'un de ses types.
fn offers_workers(contract: &str, methods: &[String]) -> bool {
    methods.iter().any(|m| m == WORKERS)
        || fields_of(contract, "WorkerCapabilities").is_some()
        || WORKER_TYPES.iter().any(|t| fields_of(contract, t).is_some())
}

/// Les écarts entre les méthodes que `client` appelle et celles de `contract`, sous le nom
/// transmis au daemon. Vide : aucun écart.
fn method_drift(client: &str, contract: &str) -> Vec<String> {
    let Some(methods) = methods_of(contract) else { return vec!["HarnessMethod absent du contrat généré".into()] };
    let has = |m: &str| methods.iter().any(|known| known == m);
    let called = called_methods(client);
    let mut drift: Vec<String> = PROTOCOL_1.iter().filter(|m| has(m)).map(|m| format!("{m} de nouveau dans le contrat")).collect();
    for name in BASH_ONLY {
        if has(name) || called.iter().any(|m| m == name) {
            drift.push(format!("{name} réservé au transport Bash"));
        }
    }
    for name in CONVERSATION_METHODS.into_iter().chain(CONVERSATION_FORK_METHODS)
        .chain(super::managed::METHODS)
        .chain([super::managed::RESUME])
        .chain([super::client::TURN_CHANGES_METHOD, super::client::turn_history::KEPT_COPIES_METHOD])
    {
        if has(name) || !called.iter().any(|m| m == name) || !super::client::BASH_ANNOUNCED.contains(&name) {
            drift.push(format!("{name} attendu du client Bash uniquement"));
        }
    }
    // Une exception qui n'excuse plus rien est retirée.
    for name in LOCAL.iter().chain(RELAYED.iter().map(|(local, _)| local)) {
        if !called.iter().any(|c| c == name) {
            drift.push(format!("{name} n'est plus appelé par client.rs"));
        }
    }
    for method in &all_methods(client) {
        if LOCAL.contains(&method.as_str()) || BASH_ONLY.contains(&method.as_str()) || bash_specific(method) || PROTOCOL_1.contains(&method.as_str()) {
            continue;
        }
        let sent = transmitted(method);
        if has(sent) || (sent == WORKERS && !offers_workers(contract, &methods)) {
            continue;
        }
        drift.push(if sent == method { format!("{method} absent du contrat") } else { format!("{method} (transmis {sent}) absent du contrat") });
    }
    drift
}

/// Les écarts entre les types de `ours` (contract.rs) et ceux de `contract`. Vide : aucun écart.
fn type_drift(ours: &str, contract: &str) -> Vec<String> {
    let methods = methods_of(contract).unwrap_or_default();
    let workers = offers_workers(contract, &methods);
    let mut drift = Vec::new();
    for &name in TYPES {
        let Some(mut ours) = rust_fields_of(ours, name) else {
            drift.push(format!("{name} absent de contract.rs"));
            continue;
        };
        let Some(mut theirs) = fields_of(contract, name) else {
            if !PROTOCOL_1_TYPES.contains(&name) && (workers || !WORKER_TYPES.contains(&name)) {
                drift.push(format!("{name} absent du contrat généré"));
            }
            continue;
        };
        // Un champ facultatif où le contrat permet aussi `null` (`champ?: T | null`) : serde lit
        // les deux comme `None` et n'écrit jamais `null` (`skip_serializing_if`), ce que
        // `rust_fields_of` note « facultatif » seul.
        for field in theirs.iter_mut().filter(|f| f.optional) {
            field.nullable = false;
        }
        ours.sort();
        theirs.sort();
        if ours != theirs {
            drift.push(format!("{name} : contract.rs {ours:?}, contrat généré {theirs:?}"));
        }
    }
    drift
}

#[test]
fn derive_du_contrat_types_identiques_au_contrat_genere() {
    let drift = type_drift(OURS, &snapshot::reference().typescript());
    assert!(drift.is_empty(), "{drift:#?}");
}

#[test]
fn derive_du_contrat_chaque_methode_appelee_existe() {
    let client = client_sources();
    let called = all_methods(&client);
    for m in [
        "harness_kernels", "harness_activity", "harness_opencode_settings", "harness_opencode_settings_save",
        "harness_goal_get", "harness_goal_control", "harness_plan_assembly", "harness_worktree_release",
        "harness_mcp_login", "harness_mcp_connect", "harness_mcp_gateway", "harness_engine_account_home",
        "harness_start_admission", "harness_stop_turn", "harness_resume_after_turn", "harness_interrupt_agent", "harness_turn_history", "harness_turn_attachments", "harness_fork_receipt",
    ] {
        assert!(called.iter().any(|c| c == m), "{m}");
    }
    let drift = method_drift(&client, &snapshot::reference().typescript());
    assert!(drift.is_empty(), "{drift:#?}");
}

/// Un contrat généré fictif : `methods` dans `HarnessMethod`, et `types` tels que contract.rs
/// les écrit.
fn synthetic(methods: &[&str], types: &[&str]) -> String {
    let union = methods.iter().map(|m| format!("\"{m}\"")).collect::<Vec<_>>().join(" | ");
    let mut out = format!("export const PROTOCOL_VERSION = 4;\nexport type HarnessMethod = {union};\n");
    for name in types {
        let fields: Vec<String> = rust_fields_of(OURS, name)
            .unwrap()
            .iter()
            .map(|f| format!("{}{}: string{}", f.name, if f.optional { "?" } else { "" }, if f.nullable { " | null" } else { "" }))
            .collect();
        out.push_str(&format!("export type {name} = {{ {}, }};\n", fields.join(", ")));
    }
    out
}

/// Ce qu'un contrat complet doit offrir à client.rs : les noms transmis, sans le protocole 1.
fn complete_methods() -> Vec<String> {
    let mut methods: Vec<String> = all_methods(&client_sources())
        .iter()
        .filter(|m| !LOCAL.contains(&m.as_str()) && !BASH_ONLY.contains(&m.as_str()) && !bash_specific(m) && !PROTOCOL_1.contains(&m.as_str()))
        .map(|m| transmitted(m).to_string())
        .collect();
    methods.sort();
    methods.dedup();
    methods
}

// « dérive du contrat : chaque écart est signalé, chaque exception est bornée » (mutations,
// sans dépôt).
#[test]
fn derive_du_contrat_mutations() {
    let client = client_sources();
    let all = complete_methods();
    let types: Vec<&str> = TYPES.iter().copied().filter(|t| !PROTOCOL_1_TYPES.contains(t)).collect();
    let without = |drop: &[&str]| -> Vec<&str> { all.iter().map(String::as_str).filter(|m| !drop.contains(m)).collect() };
    let no_workers: Vec<&str> = types.iter().copied().filter(|t| !WORKER_TYPES.contains(t)).collect();
    // Le contrat complet, et celui d'une version sans travailleurs (orcharness 0.4.0) : aucun écart.
    assert_eq!(method_drift(&client, &synthetic(&without(&[]), &types)), Vec::<String>::new());
    assert_eq!(type_drift(OURS, &synthetic(&without(&[]), &types)), Vec::<String>::new());
    assert_eq!(method_drift(&client, &synthetic(&without(&[WORKERS]), &no_workers)), Vec::<String>::new());
    assert_eq!(type_drift(OURS, &synthetic(&without(&[WORKERS]), &no_workers)), Vec::<String>::new());
    // Le nom local transmis sous un autre nom : seul le nom transmis compte (client.rs appelle
    // aussi `harness_engines` pour les sessions).
    let orphan = synthetic(&without(&[WORKERS]), &no_workers)
        + "export type WorkerCapabilities = { workersProtocol: number, };\n";
    assert_eq!(method_drift(&client, &orphan), ["harness_workers absent du contrat"]);
    assert_eq!(type_drift(OURS, &orphan).len(), 2);

    let mut local_only = without(&["harness_models"]);
    local_only.push(inser_core::harness::MACHINE_MODELS);
    assert_eq!(
        method_drift(&client, &synthetic(&local_only, &types)),
        ["harness_machine_models (transmis harness_models) absent du contrat", "harness_models absent du contrat"]
    );
    // Une méthode ordinaire retirée.
    assert_eq!(method_drift(&client, &synthetic(&without(&["harness_start"]), &types)), ["harness_start absent du contrat"]);
    assert_eq!(method_drift(&client, &synthetic(&without(&["harness_stop_turn"]), &types)), ["harness_stop_turn absent du contrat"]);
    assert_eq!(method_drift(&client, &synthetic(&without(&["harness_resume_after_turn"]), &types)), ["harness_resume_after_turn absent du contrat"]);
    // Une méthode du protocole 1 revenue.
    let mut back = without(&[]);
    back.push("harness_budget_set");
    assert_eq!(method_drift(&client, &synthetic(&back, &types)), ["harness_budget_set de nouveau dans le contrat"]);
    // Travailleurs à moitié : la méthode sans ses types, ou les types sans la méthode.
    assert_eq!(method_drift(&client, &synthetic(&without(&[WORKERS]), &types)), ["harness_workers absent du contrat"]);
    let half: Vec<&str> = types.iter().copied().filter(|t| *t != "WorkerSessions").collect();
    assert_eq!(type_drift(OURS, &synthetic(&without(&[]), &half)), ["WorkerSessions absent du contrat généré"]);
    // Un type ordinaire retiré, ou un champ devenu facultatif.
    let no_task: Vec<&str> = types.iter().copied().filter(|t| *t != "TaskView").collect();
    assert_eq!(type_drift(OURS, &synthetic(&without(&[]), &no_task)), ["TaskView absent du contrat généré"]);
    let loose = synthetic(&without(&[]), &types).replacen("export type TaskView = { taskId:", "export type TaskView = { taskId?:", 1);
    let drift = type_drift(OURS, &loose);
    assert!(drift.len() == 1 && drift[0].starts_with("TaskView : "), "{drift:?}");
    // Une commande locale qui n'est plus appelée n'est plus excusée.
    let client = client.replace("\"harness_diagnose\"", "\"harness_diagnostic\"");
    assert_eq!(
        method_drift(&client, &synthetic(&without(&[]), &types)),
        ["harness_diagnose n'est plus appelé par client.rs", "harness_diagnostic absent du contrat"]
    );
}

// « dérive du contrat : les mêmes mutations sur le contrat de référence sont signalées ».
#[test]
fn derive_du_contrat_mutations_du_contrat_reel() {
    let client = client_sources();
    let real = snapshot::reference().typescript();
    let engines = real.replace("\"harness_engines\"", "\"harness_engines_retire\"");
    assert!(method_drift(&client, &engines).iter().any(|i| i == "harness_engines absent du contrat"));
    assert!(method_drift(&client, &engines).iter().any(|i| i == "harness_machine_engines (transmis harness_engines) absent du contrat"));
    for name in ["harness_start", "harness_engine_account_home", "harness_mcp_gateway", "harness_mcp_statuses", "harness_mcp_login", "harness_worktree_release"] {
        let removed = real.replace(&format!("\"{name}\""), "\"harness_retire\"");
        assert_eq!(method_drift(&client, &removed), [format!("{name} absent du contrat")]);
    }
    let task = real.replace("export type TaskView =", "export type TaskViewRetire =");
    assert_eq!(type_drift(OURS, &task), ["TaskView absent du contrat généré"]);
    let required = real.replace("costEstimated?: boolean", "costEstimated: boolean");
    let drift = type_drift(OURS, &required);
    assert_eq!(drift.len(), 2);
    for name in ["UsageBucket", "ProviderActivity"] {
        assert!(drift.iter().any(|d| d.starts_with(name) && d.contains("costEstimated")), "{drift:?}");
    }
    // Une version qui propose les travailleurs ne peut pas en perdre la méthode seule.
    if methods_of(&real).unwrap_or_default().iter().any(|m| m == WORKERS) {
        let workers = real.replace("\"harness_workers\"", "\"harness_workers_retire\"");
        assert_eq!(method_drift(&client, &workers), ["harness_workers absent du contrat"]);
    }
}

#[test]
fn cout_estime_facultatif_sur_rpc_4() {
    use super::contract::{ProviderActivity, UsageBucket};
    use serde_json::json;

    let mut bucket = json!({
        "slotStartMs": 0, "provider": null, "model": null, "input": 1, "cacheRead": 0,
        "cacheWrite": 0, "cacheWriteLong": 0, "output": 1, "costUsd": null, "costSplit": "exact", "reports": 1
    });
    let mut activity = json!({
        "provider": "codex", "tasks": 1, "days": [], "hours": vec![0; 24], "costUsd": null, "costComplete": false
    });
    let legacy: UsageBucket = serde_json::from_value(bucket.clone()).expect("ancienne tranche");
    let previous: ProviderActivity = serde_json::from_value(activity.clone()).expect("ancienne activité");
    assert!(!legacy.cost_estimated && !previous.cost_estimated);
    assert_eq!(serde_json::to_value(legacy).expect("tranche"), bucket);
    assert_eq!(serde_json::to_value(previous).expect("activité"), activity);
    bucket["costEstimated"] = json!(true);
    activity["costEstimated"] = json!(true);
    assert!(serde_json::from_value::<UsageBucket>(bucket).expect("tranche estimée").cost_estimated);
    assert!(serde_json::from_value::<ProviderActivity>(activity).expect("activité estimée").cost_estimated);
}

// « dérive du contrat : le lecteur de méthodes lit l'union générée »
#[test]
fn derive_du_contrat_le_lecteur_de_methodes() {
    assert_eq!(
        methods_of("// x\nexport type HarnessMethod = \"harness_status\" | \"harness_kernels\";"),
        Some(vec!["harness_status".to_string(), "harness_kernels".to_string()])
    );
    assert_eq!(methods_of("export type Autre = 1;"), None);
    assert_eq!(methods_of("export type HarnessMethod = \"harness_status\" | inattendu;"), None);
}

// « dérive du contrat : le lecteur de champs comprend les deux écritures (ts-rs et inser) »
#[test]
fn derive_du_contrat_le_lecteur_de_champs() {
    let ts_rs = r#"export type X = { a: number, b?: string | null, "kind": "x", c: Array<{ d: number, }>, e: (y: number) => void, };"#;
    let inser = "export type X = {\n  /** a, b. */\n  a: number;\n  b?: string | null;\n  kind: \"x\";\n  c: { d: number }[];\n  e: (y: number) => void;\n};";
    let f = |name: &str, optional: bool, nullable: bool| FieldShape { name: name.into(), optional, nullable };
    let expected = vec![f("a", false, false), f("b", true, true), f("kind", false, false), f("c", false, false), f("e", false, false)];
    assert_eq!(fields_of(ts_rs, "X"), Some(expected.clone()));
    assert_eq!(fields_of(inser, "X"), Some(expected));
    assert_eq!(fields_of(inser, "Y"), None);
    assert_eq!(fields_of("export type X = { a: number, b };", "X"), None);
    assert_eq!(fields_of("export type X = { a: number,", "X"), None);
    // Notre copie se lit.
    assert!(rust_fields_of(OURS, "UsageBucket").unwrap().iter().any(|f| f.name == "costSplit"));
    assert_eq!(
        rust_fields_of(OURS, "PublishCall").unwrap().iter().find(|f| f.name == "branch").cloned(),
        Some(f("branch", true, false))
    );
}
