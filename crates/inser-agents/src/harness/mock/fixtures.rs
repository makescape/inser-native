//! Les données de démonstration du harness simulé (début de `mock.ts`) : dépôts, registre des
//! moteurs, catalogues, comptes, programmes, instances, serveurs MCP, projets et modules.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::BTreeMap;

use indexmap::IndexMap;
use serde_json::{Value, json};

use super::modules::{MAX_FAILURES, entry_digest};
use super::redact::mcp_view;
use super::util::quoted;
use crate::harness::contract::*;

/// Un dépôt fictif : chemin, fichiers plausibles et commande de test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockRepo {
    pub path: String,
    pub name: String,
    pub base: String,
    pub files: Vec<String>,
    pub test: String,
}

fn repo(path: &str, name: &str, base: &str, files: &[&str], test: &str) -> MockRepo {
    MockRepo {
        path: path.into(),
        name: name.into(),
        base: base.into(),
        files: files.iter().map(|f| f.to_string()).collect(),
        test: test.into(),
    }
}

/// Les trois dépôts de démonstration.
pub fn mock_repos() -> Vec<MockRepo> {
    vec![
        repo(
            "C:/Projets/inser",
            "inser",
            "4f1c2a90d3e7",
            &["src/features/agents/store.ts", "src/features/agents/Board.tsx", "src/App.tsx", "src-tauri/src/lib.rs"],
            "bun test src",
        ),
        repo(
            "C:/Projets/termorcharness",
            "termorcharness",
            "a83be1077c52",
            &["host/termorcharness-host/src/hub.rs", "crates/termorcharness-core/src/permissions.rs", "host/termorcharness-rpc/src/session.rs"],
            "cargo test -p termorcharness-host",
        ),
        repo(
            "C:/Projets/atelier-api",
            "atelier-api",
            "19d0c4f2be88",
            &["app/routes/factures.py", "app/models.py", "tests/test_factures.py"],
            "pytest -q",
        ),
    ]
}

/// 29/11/2026 9 h UTC : l'horloge virtuelle part de là.
pub const EPOCH: i64 = 1795942800000;
pub const DAY: i64 = 86_400_000;

/// Le registre tel que v0.2.2 le sérialise, sans OpenRouter.
pub fn engines() -> Vec<EngineDescriptor> {
    serde_json::from_value(json!([
        {
            "id": "codex", "name": "Codex", "logo": "openai", "provider": "chatgpt", "providerName": "ChatGPT",
            "accounts": true, "modeNames": {}, "trial": false, "isolation": "kernel",
            "apiEndpoints": [
                { "id": "openai", "name": "OpenAI", "variable": "OPENAI_API_KEY" },
                { "id": "openrouter", "name": "OpenRouter", "variable": "OPENROUTER_API_KEY" }
            ]
        },
        {
            "id": "claude", "name": "Claude Code", "logo": "anthropic", "provider": "claude", "providerName": "Claude",
            "accounts": true, "modeNames": { "full": "Bypass permissions" }, "trial": false, "isolation": "kernel",
            "apiEndpoints": [
                { "id": "anthropic", "name": "Anthropic", "variable": "ANTHROPIC_API_KEY" },
                { "id": "openrouter", "name": "OpenRouter", "variable": "OPENROUTER_API_KEY" }
            ]
        },
        {
            "id": "opencode", "name": "OpenCode", "logo": "opencode", "provider": "opencode", "providerName": "OpenCode",
            "accounts": false, "modeNames": {}, "native": true, "trial": false, "isolation": "native", "apiEndpoints": []
        }
    ]))
    .unwrap_or_default()
}

/// Le moteur des instances déclaratives, hors du registre.
pub const DECLARATIVE_DRIVER: &str = "openai-compatible";
/// Sa variable de clé : toujours une référence au coffre.
pub const DECLARATIVE_KEY_VAR: &str = "OPENAI_COMPATIBLE_API_KEY";

/// Son entrée, ajoutée à `harness_engines` tant que `providers.declarative` est allumé.
pub fn declarative_engine() -> EngineDescriptor {
    EngineDescriptor {
        id: DECLARATIVE_DRIVER.into(),
        name: tr("OpenAI compatible", "Compatible OpenAI").into(),
        logo: DECLARATIVE_DRIVER.into(),
        provider: DECLARATIVE_DRIVER.into(),
        provider_name: tr("OpenAI-compatible endpoint", "Point d’accès compatible OpenAI").into(),
        accounts: false,
        mode_names: BTreeMap::new(),
        native: None,
        trial: false,
        isolation: Isolation::Kernel,
        api_endpoints: vec![],
        api: Some(true),
        enabled: None,
        login_methods: vec![],
    }
}

pub const ALL_MODES: [PermissionMode; 3] = crate::defaults::PERMISSION_MODES;

fn model(id: &str, name: &str, description: &str, efforts: &[&str], default: Option<&str>, fast: Option<FastTier>, modes: &[PermissionMode]) -> ModelInfo {
    ModelInfo {
        id: id.into(),
        resolved_id: None,
        name: name.into(),
        description: description.into(),
        context_window: None,
        efforts: efforts.iter().map(|e| e.to_string()).collect(),
        default_effort: default.map(str::to_string),
        fast,
        modes: modes.to_vec(),
    }
}

/// Le catalogue de chaque moteur.
pub fn models(engine: &str) -> Option<Vec<ModelInfo>> {
    use PermissionMode::*;
    Some(match engine {
        "claude" => vec![
            model(
                "claude-opus-5-5",
                "Claude Opus 5.5",
                tr("Most capable, for long tasks", "Le plus capable, pour les tâches longues"),
                &["low", "medium", "high", "xhigh", "max"],
                Some("high"),
                Some(FastTier { id: "fast".into(), description: tr("Faster output at higher cost", "Sorties plus rapides, coût plus élevé").into() }),
                &ALL_MODES,
            ),
            model(
                "claude-sonnet-5",
                "Claude Sonnet 5",
                tr("Balanced for everyday tasks", "Équilibré, pour le travail courant"),
                &["low", "medium", "high"],
                Some("medium"),
                None,
                &ALL_MODES,
            ),
            model(
                "claude-haiku-4-5",
                "Claude Haiku 4.5",
                tr("Fast and affordable", "Rapide et économique"),
                &[],
                None,
                None,
                &[Plan, Full],
            ),
        ],
        "codex" => vec![
            model(
                "gpt-6.1-sol",
                "GPT-6.1 Sol",
                tr("Default Codex coding model", "Modèle de code par défaut de Codex"),
                &["minimal", "low", "medium", "high"],
                Some("medium"),
                None,
                &ALL_MODES,
            ),
            model(
                "gpt-6.1-mini",
                "GPT-6.1 mini",
                tr("Lightweight model for smaller tasks", "Plus léger, pour les petites tâches"),
                &["low", "medium"],
                Some("low"),
                None,
                &ALL_MODES,
            ),
        ],
        "opencode" => vec![model("glm-5", "GLM-5", tr("Model configured in OpenCode", "Modèle configuré dans OpenCode"), &[], None, None, &[Ask, Full])],
        _ => return None,
    })
}

// ---------- comptes et programmes ----------

/// Un compte de la machine : sa fiche et ce que son fournisseur en dit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRec {
    pub account: EngineAccount,
    pub connected: bool,
    pub email: Option<String>,
    pub organization: Option<String>,
    pub plan: Option<String>,
    /// Connecté, mais le fournisseur ne donne pas ses quotas : la raison, telle que le harness la rend.
    pub no_quotas: Option<String>,
}

pub fn new_account(id: &str, label: Option<&str>, created_at_ms: Option<i64>) -> EngineAccount {
    EngineAccount { id: id.into(), label: label.map(str::to_string), created_at_ms, error: None, borrowed: false }
}

fn account(id: &str, label: &str, created: Option<i64>, connected: bool, email: Option<&str>, org: Option<&str>, plan: Option<&str>) -> AccountRec {
    AccountRec {
        account: new_account(id, Some(label), created),
        connected,
        email: email.map(str::to_string),
        organization: org.map(str::to_string),
        plan: plan.map(str::to_string),
        no_quotas: None,
    }
}

/// Les comptes de démonstration, choisis par `INSER_MOCK_ACCOUNTS` (voir [`AccountsFixture::parse`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AccountsFixture {
    /// Codex : deux comptes connectés ; Claude Code : deux comptes, le second déconnecté.
    #[default]
    Default,
    /// Un compte connecté par moteur (`single`).
    Single,
    /// Codex : un compte ; Claude Code : le login du CLI puis « Perso », connectés (`two-claude`).
    TwoClaude,
    /// Comme `TwoClaude`, « Perso » sans quotas lisibles (`claude-unavailable`).
    ClaudeUnavailable,
}

impl AccountsFixture {
    /// `single`, `two-claude`, `claude-unavailable` ; toute autre valeur : les comptes par défaut.
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some("single") => Self::Single,
            Some("two-claude") => Self::TwoClaude,
            Some("claude-unavailable") => Self::ClaudeUnavailable,
            _ => Self::Default,
        }
    }
}

/// Le message du harness pour un compte Claude dont les quotas ne se lisent pas.
pub const NO_QUOTAS: &str = "Claude Code ne donne pas les quotas de ce compte";

/// Les comptes de la machine selon `fixture`.
pub fn account_fixtures_for(epoch: i64, fixture: AccountsFixture) -> IndexMap<String, Vec<AccountRec>> {
    let mut books = account_fixtures(epoch);
    let personal = |rec: &AccountRec| rec.account.id == "default";
    match fixture {
        AccountsFixture::Default => {}
        AccountsFixture::Single => {
            for book in books.values_mut() {
                book.retain(personal);
            }
        }
        AccountsFixture::TwoClaude | AccountsFixture::ClaudeUnavailable => {
            if let Some(book) = books.get_mut("codex") {
                book.retain(personal);
            }
            if let Some(book) = books.get_mut("claude") {
                book.retain(personal);
                if fixture == AccountsFixture::ClaudeUnavailable
                    && let Some(rec) = book.first_mut()
                {
                    rec.no_quotas = Some(NO_QUOTAS.into());
                }
                let mut cli = account("cli", "", None, true, Some("perso@exemple.fr"), None, Some("pro"));
                cli.account.label = None;
                cli.account.borrowed = true;
                book.insert(0, cli);
            }
        }
    }
    books
}

/// Codex : deux comptes connectés ; Claude Code : deux comptes, le second déconnecté.
pub fn account_fixtures(epoch: i64) -> IndexMap<String, Vec<AccountRec>> {
    let mut books = IndexMap::new();
    books.insert(
        "codex".into(),
        vec![
            account("default", tr("Personal", "Perso"), None, true, Some("perso@exemple.fr"), None, Some("plus")),
            account("travail-4k9m2x", tr("Work", "Travail"), Some(epoch - 40 * DAY), true, Some("dev@atelier.example"), None, Some("team")),
        ],
    );
    books.insert(
        "claude".into(),
        vec![
            account("default", tr("Personal", "Perso"), None, true, Some("perso@exemple.fr"), Some(tr("Personal", "Perso")), Some("max")),
            account("client-atelier-7p2x9d", "Client Atelier", Some(epoch - 12 * DAY), false, None, None, None),
        ],
    );
    books
}

/// Message de compatibilité d'une version plus récente que la validée.
pub fn unchecked(name: &str, version: &str, recommended: &str) -> String {
    tr_format!(
        "{name} {version} has not been verified with this version of termorcharness. Recommended version: {recommended}. termorcharness will run it without guaranteed compatibility.",
        "{name} {version} n’a pas été vérifié avec cette version de termorcharness. Version recommandée : {recommended}. termorcharness le fait tourner quand même, sans garantie."
    )
}

/// Note d'une mise à jour vers une version non vérifiée, que termorcharness prendra quand même.
pub fn taken_note(name: &str, version: &str) -> String {
    tr_format!(
        "{name} remains the system program. termorcharness will use version {version} even though it has not been verified with this release of termorcharness.",
        "{name} reste le programme de la machine : termorcharness fera tourner la {version} même si elle n’a pas été vérifiée avec cette version de termorcharness."
    )
}

/// Codex de la machine (npm, plus récent que la version validée) ; Claude Code à jour, jamais
/// installé par termorcharness ; OpenCode absent, la copie de termorcharness à installer.
pub fn program_fixtures() -> IndexMap<String, EngineMaintenance> {
    let npm = "C:\\Users\\dev\\AppData\\Roaming\\npm";
    let codex = format!("{npm}\\codex.cmd");
    let claude = "C:\\Users\\dev\\.local\\bin\\claude.exe";
    let manifest = json!({ "version": 1, "updatedAt": "2026-11-08T00:00:00Z", "origin": "embedded" });
    let codex_compat = json!({
        "status": "unknown", "message": unchecked("Codex", "0.171.0", "0.164.0"),
        "recommendedVersion": "0.164.0", "recommendedRange": "=0.164.0"
    });
    let claude_compat = json!({
        "status": "unknown", "message": unchecked("Claude Code", "2.1.322", "2.1.319"),
        "recommendedVersion": "2.1.319", "recommendedRange": "=2.1.319"
    });
    let npm_command = "npm install -g --prefix C:/Users/dev/AppData/Roaming/npm --allow-scripts=@openai/codex @openai/codex@latest";
    let list = json!([
        {
            "engine": "codex", "source": "machine", "path": codex, "version": "0.171.0", "compatibility": codex_compat,
            "machine": { "path": codex, "version": "0.171.0", "compatibility": codex_compat },
            "managed": { "available": true, "installed": false, "version": "0.164.0", "path": "C:\\termorcharness\\runtime\\codex\\0.164.0-x86_64-pc-windows-msvc\\codex.exe" },
            "manifest": manifest,
            "update": {
                "owner": { "kind": "npm", "prefix": npm, "package": "@openai/codex" },
                "latestVersion": "0.176.0", "status": "behind_latest",
                "target": { "version": "0.176.0", "pinned": false, "afterwards": "taken", "note": taken_note("Codex", "0.176.0"), "confirm": false },
                "updateCommand": npm_command, "canUpdate": true, "updating": false, "manualCommand": npm_command, "blocked": null, "last": null
            }
        },
        {
            "engine": "claude", "source": "machine", "path": claude, "version": "2.1.322", "compatibility": claude_compat,
            "machine": { "path": claude, "version": "2.1.322", "compatibility": claude_compat },
            "managed": { "available": false, "installed": false, "version": null, "path": null },
            "manifest": manifest,
            "update": {
                "owner": { "kind": "native", "installer": "claude", "path": claude },
                "latestVersion": "2.1.322", "status": "current",
                "target": { "version": "2.1.322", "pinned": false, "afterwards": "taken", "note": taken_note("Claude Code", "2.1.322"), "confirm": false },
                "updateCommand": "claude update", "canUpdate": true, "updating": false, "manualCommand": "claude update", "blocked": null, "last": null
            }
        },
        {
            "engine": "opencode", "source": "missing", "path": null, "version": null,
            "compatibility": { "status": "unknown", "message": tr("OpenCode is not installed on this machine.", "OpenCode n’est pas installé sur cette machine."), "recommendedVersion": "2.2.6", "recommendedRange": "=2.2.6" },
            "machine": null,
            "managed": { "available": true, "installed": false, "version": "2.2.6", "path": "C:\\termorcharness\\runtime\\opencode\\2.2.6-x86_64-pc-windows-msvc\\bin\\opencode.exe" },
            "manifest": manifest,
            "update": null
        }
    ]);
    let programs: Vec<EngineMaintenance> = serde_json::from_value(list).unwrap_or_default();
    programs.into_iter().map(|p| (p.engine.clone(), p)).collect()
}

/// Partie lisible d'un id de compte, tirée du nom (accounts.rs, `slug`).
pub fn slug(label: &str) -> String {
    let mut out = String::new();
    for c in label.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 20 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() || out == "default" { "compte".into() } else { out }
}

// ---------- instances, MCP et places ----------

/// Dossier de données de la machine simulée.
pub const DATA_DIR: &str = "C:\\Users\\dev\\.termorcharness\\data";

/// Ce que chaque moteur permet comme instances ; la première méthode est celle d'un compte.
pub fn instance_spec(engine: &str) -> Option<(bool, Vec<AuthMethod>)> {
    match engine {
        "codex" | "claude" => Some((true, vec![AuthMethod::Subscription, AuthMethod::ApiKey])),
        "opencode" => Some((false, vec![AuthMethod::AgentProviders])),
        _ => None,
    }
}

/// Une instance facturée à l'API, telle que `providers.json` la garde : jamais sa clé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiInstanceRec {
    pub id: String,
    pub driver: String,
    pub label: String,
    /// `None` pour une instance déclarative : son adresse est `base_url`.
    pub endpoint: Option<ApiEndpointId>,
    pub base_url: Option<String>,
    pub models: Option<Vec<EndpointModel>>,
    pub key_in_vault: bool,
    pub enabled: bool,
    pub created_at_ms: i64,
}

/// Claude : une clé Anthropic prête ; Codex : une clé OpenRouter dont le coffre n'a plus la valeur.
pub fn api_instance_fixtures(epoch: i64) -> Vec<ApiInstanceRec> {
    vec![
        ApiInstanceRec {
            id: "claude-cle-equipe".into(),
            driver: "claude".into(),
            label: tr("Team key", "Clé équipe").into(),
            endpoint: Some(ApiEndpointId::Anthropic),
            base_url: None,
            models: None,
            key_in_vault: true,
            enabled: true,
            created_at_ms: epoch - 9 * DAY,
        },
        ApiInstanceRec {
            id: "codex-openrouter".into(),
            driver: "codex".into(),
            label: "OpenRouter".into(),
            endpoint: Some(ApiEndpointId::Openrouter),
            base_url: None,
            models: None,
            key_in_vault: false,
            enabled: true,
            created_at_ms: epoch - 3 * DAY,
        },
    ]
}

/// Partie lisible d'un id d'instance, tirée du nom (providers/manage.rs, `slug` et `unaccented`).
pub fn instance_slug(label: &str) -> String {
    let plain = |c: char| match c {
        'à' | 'â' | 'ä' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'î' | 'ï' => 'i',
        'ô' | 'ö' => 'o',
        'ù' | 'û' | 'ü' => 'u',
        'ç' => 'c',
        'ÿ' => 'y',
        other => other,
    };
    let mut out = String::new();
    for c in label.to_lowercase().chars().map(plain) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 20 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() || out == "cli" { "cle".into() } else { out }
}

/// Claude passe sur son second compte puis sur Codex ; la clé OpenRouter de Codex ne bascule jamais.
pub fn fallbacks_fixture() -> BTreeMap<String, Vec<String>> {
    BTreeMap::from([
        ("claude".to_string(), vec!["claude-client-atelier-7p2x9d".to_string(), "codex".to_string()]),
        ("codex-openrouter".to_string(), vec![]),
    ])
}

/// Un créneau passé, en UTC (le vendredi 27/11/2026 à 02:30 à Paris).
pub const LAST_NIGHT_SLOT: i64 = 1795743000000;

/// Ce que la boucle a gardé d'une planification, pour l'entrée de cette empreinte.
pub type ScheduleRuns = IndexMap<String, (String, ScheduleRun)>;

/// Une revue chaque nuit de semaine, une veille suspendue, un intervalle arrêté après trois
/// échecs, et une planification proposée par un agent et approuvée.
pub fn schedules_fixture(epoch: i64) -> (Vec<ScheduleEntry>, ScheduleRuns) {
    let entries: Vec<ScheduleEntry> = serde_json::from_value(json!([
        {
            "id": "revue-nocturne", "enabled": true, "rule": { "times": ["02:30"], "days": ["mon", "tue", "wed", "thu", "fri"] },
            "project": "C:\\Projets\\inser",
            "prompt": tr(
                "Review yesterday’s commits and list risky changes, including each file and line.",
                "Relis les commits d'hier et liste les changements risqués, avec le fichier et la ligne de chacun.",
            ),
            "engine": "codex", "instance": "codex", "mode": "auto", "model": "gpt-6.1-sol", "effort": "medium"
        },
        {
            "id": "veille-dependances", "enabled": false, "rule": { "times": ["09:00"], "days": ["mon"] },
            "project": "C:\\Projets\\atelier-api",
            "prompt": tr(
                "List dependencies that are a major version behind and what upgrading would break.",
                "Liste les dépendances qui ont une version majeure de retard et ce que la mise à jour casserait.",
            ),
            "engine": "claude", "mode": "plan"
        },
        {
            "id": "tests-instables", "enabled": true, "rule": { "everyMinutes": 240 },
            "project": "D:\\Archives\\ancien-site",
            "prompt": tr(
                "Run the test suite three times and report any tests that don’t pass every time.",
                "Relance la suite de tests trois fois et signale les tests qui ne passent pas à chaque fois.",
            ),
            "engine": "claude", "mode": "auto"
        },
        {
            "id": "point-hebdo", "enabled": true, "rule": { "times": ["17:30"], "days": ["fri"] },
            "project": "C:\\Projets\\termorcharness",
            "prompt": tr(
                "Summarize tasks closed this week and what remains open in each repository.",
                "Résume les tâches fermées de la semaine et ce qui reste ouvert, par dépôt.",
            ),
            "engine": "claude", "mode": "plan",
            "approval": { "coordinator": "desk-1795600000000-c0ffee", "commonDir": null, "system": null, "systemDigest": null }
        }
    ]))
    .unwrap_or_default();
    let mut runs = ScheduleRuns::new();
    let mut seen = |entry: &ScheduleEntry, run: ScheduleRun| {
        runs.insert(entry.id.clone(), (entry_digest(entry), run));
    };
    let flaky = epoch - DAY / 4;
    if entries.len() == 4 {
        seen(
            &entries[0],
            ScheduleRun {
                since_ms: epoch - 20 * DAY,
                last_slot_ms: Some(LAST_NIGHT_SLOT),
                last_task: Some(format!("desk-sched-revue-nocturne-{}", LAST_NIGHT_SLOT / 1000)),
                failures: 0,
                disabled: None,
                starting: None,
                start_reason: None,
            },
        );
        seen(
            &entries[2],
            ScheduleRun {
                since_ms: epoch - 3 * DAY,
                last_slot_ms: Some(flaky),
                last_task: Some(format!("desk-sched-tests-instables-{}", flaky / 1000)),
                failures: MAX_FAILURES,
                disabled: Some(tr(
                    "3 consecutive start failures. Last failure in D:\\Archives\\ancien-site: The system cannot find the path specified. (os error 3)",
                    "3 démarrages échoués de suite, le dernier : dossier D:\\Archives\\ancien-site : Le chemin d’accès spécifié est introuvable. (os error 3)",
                ).into()),
                starting: None,
                start_reason: None,
            },
        );
        seen(
            &entries[3],
            ScheduleRun {
                since_ms: epoch - 9 * DAY,
                last_slot_ms: Some(epoch - DAY - 59_400_000),
                last_task: None,
                failures: 0,
                disabled: None,
                starting: None,
                start_reason: None,
            },
        );
    }
    (entries, runs)
}

/// GitHub (valeur au coffre) et une API interne sur deux hôtes à port explicite, sans valeur.
pub fn identities_fixture() -> (Vec<SecretIdentityEntry>, Vec<String>) {
    (
        vec![
            SecretIdentityEntry {
                name: "gh".into(),
                hosts: vec!["api.github.com".into()],
                header: "Authorization: Bearer {secret}".into(),
            },
            SecretIdentityEntry {
                name: "corp-api".into(),
                hosts: vec!["api.corp.example:8443".into(), "staging.corp.example:8443".into()],
                header: "X-Api-Key: {secret}".into(),
            },
        ],
        vec!["gh".into()],
    )
}

/// Un serveur du `mcp.json` de l'utilisateur : son nom et sa déclaration telle qu'écrite.
#[derive(Debug, Clone, PartialEq)]
pub struct McpUserRec {
    pub name: String,
    pub config: Value,
}

/// Une doc distante dont la variable manque, un fetch coupé avec réseau, GitHub par variable.
pub fn mcp_user_fixtures() -> Vec<McpUserRec> {
    vec![
        McpUserRec {
            name: "docs".into(),
            config: json!({ "type": "http", "url": "https://mcp.docs.exemple.dev/mcp", "headers": { "Authorization": "Bearer ${DOCS_TOKEN}" } }),
        },
        McpUserRec {
            name: "fetch".into(),
            config: json!({ "command": "uvx", "args": ["mcp-server-fetch"], "termorcharness": { "network": true }, "disabled": true }),
        },
        McpUserRec {
            name: "github".into(),
            config: json!({ "command": "npx", "args": ["-y", "@modelcontextprotocol/server-github"], "env": { "GITHUB_TOKEN": "${GITHUB_TOKEN}" } }),
        },
    ]
}

/// Ce qu'un projet déclare : un serveur MCP avec sa configuration, un skill ou un agent avec sa description.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclRec {
    pub kind: DeclarationKind,
    pub name: String,
    pub source: String,
    pub detail: Option<String>,
    pub config: Option<Value>,
}

/// Une décision gardée : les déclarations approuvées, et quand.
#[derive(Debug, Clone, PartialEq)]
pub struct TrustRec {
    pub decided_at_ms: i64,
    pub declarations: Vec<Declaration>,
}

/// Un projet de la machine simulée : ses déclarations, ce qui est présent sans être lu, la décision.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectRec {
    pub project: String,
    pub present: bool,
    pub declared: Vec<DeclRec>,
    pub skipped: Vec<SkippedDeclaration>,
    pub trust: Option<TrustRec>,
}

/// Empreinte simulée d'une déclaration : 64 caractères hexadécimaux, stables pour un même contenu
/// (FNV-1a sur huit graines). Ce n'est pas un sha256 : le mock ne compare que des égalités.
pub fn simulated_digest(text: &str) -> String {
    let mut out = String::new();
    for k in 0..8u32 {
        let mut h = 0x811c9dc5u32 ^ (k + 1).wrapping_mul(0x9e3779b9);
        for ch in text.chars() {
            h ^= ch as u32;
            h = h.wrapping_mul(0x01000193);
        }
        out.push_str(&format!("{h:08x}"));
    }
    out
}

/// La vue d'une déclaration : nom, fichier, empreinte de son contenu, détail pour l'utilisateur.
pub fn declaration(d: &DeclRec) -> Declaration {
    let detail = match d.kind {
        DeclarationKind::Mcp => mcp_view(&d.name, &d.source, d.config.as_ref().unwrap_or(&Value::Null)).target,
        _ => d.detail.clone().unwrap_or_default(),
    };
    let content = d.config.clone().or_else(|| d.detail.clone().map(Value::String)).unwrap_or(Value::String(String::new()));
    let kind = serde_json::to_value(d.kind).unwrap_or(Value::Null);
    let text = serde_json::to_string(&json!([kind, d.source, d.name, content])).unwrap_or_default();
    Declaration { kind: d.kind, name: d.name.clone(), source: d.source.clone(), sha256: simulated_digest(&text), detail }
}

/// `Declaration::same` : même sorte, nom, fichier et contenu.
pub fn same_declaration(a: &Declaration, b: &Declaration) -> bool {
    a.kind == b.kind && a.name == b.name && a.source == b.source && a.sha256 == b.sha256
}

fn mcp_decl(source: &str, name: &str, config: Value) -> DeclRec {
    DeclRec { kind: DeclarationKind::Mcp, name: name.into(), source: source.into(), detail: None, config: Some(config) }
}

fn text_decl(kind: DeclarationKind, source: &str, name: &str, detail: &str) -> DeclRec {
    DeclRec { kind, name: name.into(), source: source.into(), detail: Some(detail.into()), config: None }
}

/// atelier-api : approuvé ; inser : changé depuis l'approbation ; termorcharness : jamais décidé ;
/// ancien-site : décidé, dossier disparu.
pub fn project_fixtures(epoch: i64) -> Vec<ProjectRec> {
    let postgres = mcp_decl(".mcp.json", "postgres", json!({ "command": "npx", "args": ["-y", "@modelcontextprotocol/server-postgres", "${DATABASE_URL}"] }));
    let playwright = mcp_decl(".mcp.json", "playwright", json!({ "command": "npx", "args": ["@playwright/mcp@latest"] }));
    let sentry = mcp_decl(".claude/settings.json", "sentry", json!({ "type": "sse", "url": "https://mcp.sentry.dev/sse?token=${SENTRY_TOKEN}" }));
    let migrations = text_decl(
        DeclarationKind::Skill,
        ".claude/skills/migrations/SKILL.md",
        "migrations",
        "Écrit une migration Alembic et la rejoue sur une base vide avant de conclure",
    );
    let relecteur = text_decl(DeclarationKind::Agent, ".claude/agents/relecteur.md", "relecteur", "Relit un diff et signale ce qui casse l'existant");
    let release = text_decl(DeclarationKind::Skill, ".agents/skills/release/SKILL.md", "release", "Prépare une version : changelog, étiquette, vérifications");
    let figma = mcp_decl(".mcp.json", "figma", json!({ "type": "http", "url": "https://mcp.figma.com/mcp" }));
    let decided = |days_ago: i64, items: &[&DeclRec]| TrustRec {
        decided_at_ms: epoch - days_ago * DAY,
        declarations: items.iter().map(|d| declaration(d)).collect(),
    };
    vec![
        ProjectRec {
            project: "C:\\Projets\\atelier-api".into(),
            present: true,
            trust: Some(decided(6, &[&postgres, &migrations])),
            declared: vec![postgres.clone(), migrations.clone()],
            skipped: vec![],
        },
        ProjectRec {
            project: "C:\\Projets\\inser".into(),
            present: true,
            trust: Some(decided(12, &[&playwright, &relecteur])),
            declared: vec![playwright.clone(), sentry, relecteur.clone()],
            skipped: vec![SkippedDeclaration { source: ".claude/skills/ancien".into(), reason: "lien, non suivi".into() }],
        },
        ProjectRec { project: "C:\\Projets\\termorcharness".into(), present: true, declared: vec![release], skipped: vec![], trust: None },
        ProjectRec {
            project: "C:\\Projets\\ancien-site".into(),
            present: false,
            trust: Some(decided(40, &[&figma])),
            declared: vec![figma.clone()],
            skipped: vec![],
        },
    ]
}

/// Limites de places de la machine simulée : Claude Code à trois tours à la fois.
pub const LIMITS_FIXTURE: [(&str, u32); 1] = [("claude", 3)];
pub const MIN_LIMIT: u32 = 1;
pub const MAX_LIMIT: u32 = 8;

/// Outils que rend un serveur atteint (`tools/list`).
pub fn mcp_tools(name: &str) -> Option<Vec<McpTool>> {
    let tool = |n: &str, d: &str| McpTool { name: n.into(), description: d.into() };
    match name {
        "github" => Some(vec![
            tool("create_issue", "Create a new issue in a GitHub repository"),
            tool("get_pull_request", "Get details of a specific pull request"),
            tool("search_code", "Search for code across GitHub repositories"),
        ]),
        "fetch" => Some(vec![tool("fetch", "Fetches a URL from the internet and extracts its contents as markdown")]),
        _ => None,
    }
}

/// Le commit actuel de chaque projet simulé : `inser` et `atelier-api` ont avancé depuis leur base.
pub fn project_head(name: &str) -> Option<&'static str> {
    match name {
        "inser" => Some("b7e0d51c94aa"),
        "atelier-api" => Some("6c2f9a01d7e3"),
        _ => None,
    }
}

/// Les fichiers que le projet simulé a changés depuis la base, en conflit avec la tâche.
pub fn project_conflicts(name: &str) -> &'static [&'static str] {
    match name {
        "atelier-api" => &["app/routes/factures.py", "app/models.py"],
        _ => &[],
    }
}

/// `api::task_id` : refus d'un identifiant de tâche invalide.
pub fn invalid_task_id(value: &str) -> String {
    format!("identifiant de tâche invalide : {}", quoted(value))
}
