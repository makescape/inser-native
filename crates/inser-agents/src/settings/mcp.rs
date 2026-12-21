//! Port de `settings/mcp.ts` — formulaire d'ajout d'un serveur MCP et textes des pages
//! « Serveurs MCP » et « Exécution » (pur). Le client adapte le formulaire au protocole du serveur.

use inser_core::i18n::tr;
use inser_core::tr_format;

use indexmap::IndexMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use regex::Regex;

use crate::harness::{EnginePlaces, McpProbe, McpServerConfig, TrustState};

/// US37 : catalogue local révisé, présence réelle par session et son double synthétique.
/// US38 : autorisation interactive, prompts et leur double synthétique.
pub mod auth;
pub mod auth_fixture;
#[cfg(test)]
mod auth_tests;
pub mod catalog;
pub mod fixture;
pub mod presence;
/// US42 : le serveur de lecture d'Inser (« Contrôler Inser »), distinct des serveurs consommés.
pub mod control;

/// Une ligne `NOM` + valeur (variable d'environnement ou en-tête). La valeur est un secret possible.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pair {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum McpTransport {
    #[default]
    Stdio,
    Http,
    Sse,
}

impl McpTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
            Self::Sse => "sse",
        }
    }
}

/// Ce que la fenêtre saisit pour `harness_mcp_add`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpForm {
    pub name: String,
    pub transport: McpTransport,
    pub command: String,
    /// Un argument par ligne : un argument peut contenir des espaces.
    pub args: String,
    pub env: Vec<Pair>,
    pub url: String,
    pub headers: Vec<Pair>,
}

pub fn empty_mcp_form() -> McpForm {
    McpForm::default()
}

/// Les lignes nommées, en objet dans l'ordre de saisie ; une ligne sans nom est ignorée, une
/// valeur gardée telle quelle.
fn pairs(rows: &[Pair]) -> Option<IndexMap<String, String>> {
    let named: IndexMap<String, String> =
        rows.iter().filter(|r| !r.name.trim().is_empty()).map(|r| (r.name.trim().to_string(), r.value.clone())).collect();
    (!named.is_empty()).then_some(named)
}

/// La déclaration envoyée : stdio (`command`, `args`, `env`) ou distant (`url`, `type`, `headers`).
/// Le harness la vérifie et dit ce qui ne va pas. Jamais de clé `termorcharness.network` : le
/// harness ne la lit plus que comme une déclaration ancienne, elle n'accorde aucun réseau.
pub fn build_mcp_config(form: &McpForm) -> McpServerConfig {
    if form.transport == McpTransport::Stdio {
        let args: Vec<String> = form.args.lines().map(str::trim).filter(|a| !a.is_empty()).map(str::to_string).collect();
        return McpServerConfig {
            command: Some(form.command.trim().to_string()),
            args: (!args.is_empty()).then_some(args),
            env: pairs(&form.env),
            ..Default::default()
        };
    }
    McpServerConfig {
        kind: Some(form.transport.as_str().into()),
        url: Some(form.url.trim().to_string()),
        headers: pairs(&form.headers),
        ..Default::default()
    }
}

/// De quoi envoyer : un nom, et une commande ou une URL.
pub fn mcp_form_ready(name: &str, transport: McpTransport, command: &str, url: &str) -> bool {
    !name.trim().is_empty() && if transport == McpTransport::Stdio { !command.trim().is_empty() } else { !url.trim().is_empty() }
}

/// Une ligne telle que la fenêtre la garde pendant la saisie : son nom et ce qu'on sait de sa
/// valeur, jamais la valeur elle-même (elle ne vit que dans son champ masqué, lue à l'envoi par `id`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PairRow {
    pub id: String,
    pub name: String,
    pub filled: bool,
    pub reference: bool,
}

/// Le formulaire pendant la saisie : comme `McpForm`, sans aucune valeur de variable ni d'en-tête.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpDraft {
    pub name: String,
    pub transport: McpTransport,
    pub command: String,
    pub args: String,
    pub env: Vec<PairRow>,
    pub url: String,
    pub headers: Vec<PairRow>,
}

static ROW_SEQ: AtomicU64 = AtomicU64::new(0);

/// Une ligne vide, d'identifiant unique (clé de vue et accès à son champ).
pub fn new_pair_row() -> PairRow {
    PairRow { id: format!("pair-{}", ROW_SEQ.fetch_add(1, Ordering::Relaxed) + 1), ..Default::default() }
}

pub fn empty_mcp_draft() -> McpDraft {
    McpDraft::default()
}

/// Ce qu'on peut dire d'une valeur sans la garder : `(filled, reference)`.
pub fn describe_value(value: &str) -> (bool, bool) {
    (!value.is_empty(), is_reference(value))
}

/// Une référence OpenCode, seule dans sa valeur. Une ancienne référence `${NOM}` serait
/// écrite littéralement par Orcharness, il ne faut donc pas l'annoncer comme résolue.
pub fn describe_orcharness_value(value: &str) -> (bool, bool) {
    static RE: OnceLock<Regex> = OnceLock::new();
    let reference = RE.get_or_init(|| Regex::new(r"^\{env:[A-Za-z_][A-Za-z0-9_]*\}$").expect("motif valide"));
    (!value.is_empty(), reference.is_match(value.trim()))
}

/// Le formulaire complet, valeurs lues dans leurs champs au moment de l'envoi seulement.
pub fn fill_values(draft: &McpDraft, value_of: impl Fn(&str) -> String) -> McpForm {
    let fill = |rows: &[PairRow]| rows.iter().map(|r| Pair { name: r.name.clone(), value: value_of(&r.id) }).collect();
    McpForm {
        name: draft.name.clone(),
        transport: draft.transport,
        command: draft.command.clone(),
        args: draft.args.clone(),
        env: fill(&draft.env),
        url: draft.url.clone(),
        headers: fill(&draft.headers),
    }
}

/// Le brouillon sans plus rien savoir des valeurs (après l'envoi, réussi ou non).
pub fn without_values(draft: &McpDraft) -> McpDraft {
    let clear = |rows: &[PairRow]| rows.iter().map(|r| PairRow { filled: false, reference: false, ..r.clone() }).collect();
    McpDraft { env: clear(&draft.env), headers: clear(&draft.headers), ..draft.clone() }
}

/// Une valeur qui n'est qu'une référence `${VAR}` (ou `${VAR:-défaut}`) : rien de secret n'est écrit.
pub fn is_reference(value: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\$\{[A-Za-z_][A-Za-z0-9_]*(:-[^}]*)?\}$").expect("motif valide")).is_match(value.trim())
}

pub fn trust_label(state: TrustState) -> &'static str {
    match state {
        TrustState::Nothing => tr("nothing declared", "rien de déclaré"),
        TrustState::Undecided => tr("no decision yet", "jamais décidé"),
        TrustState::Trusted => tr("approved", "approuvé"),
        TrustState::Changed => tr("changed since approval", "changé depuis l'approbation"),
    }
}

/// Libellé d'un transport (`stdio`, `HTTP`, `SSE`) ; un inconnu garde son nom.
pub fn transport_label(transport: &str) -> &str {
    match transport {
        "stdio" => "stdio",
        "http" => "HTTP",
        "sse" => "SSE",
        other => other,
    }
}

/// « 3 outils : a, b, c » ; la liste complète va en info-bulle. `shown` : 4 dans l'original.
pub fn tools_summary(probe: &McpProbe, shown: usize) -> String {
    let n = probe.tools.len();
    if n == 0 {
        return tr("Connected, no tools declared", "Joint, aucun outil déclaré").into();
    }
    let names: Vec<&str> = probe.tools.iter().take(shown).map(|t| t.name.as_str()).collect();
    let more = if n > shown { format!(", +{}", n - shown) } else { String::new() };
    tr_format!("{n} tool{}: {}{more}", "{n} outil{} : {}{more}", if n > 1 { "s" } else { "" }, names.join(", "))
}

// ---------- places (« Exécution ») ----------

/// « 1 tour en cours sur 3 · 2 en file », ou « Aucun tour en cours ».
pub fn occupancy(p: &EnginePlaces) -> String {
    let running = p.running.len();
    let mut parts = vec![if running > 0 {
        let of = p.limit.map(|l| tr_format!(" of {l}", " sur {l}")).unwrap_or_default();
        tr_format!("{running} active turn{}{of}", "{running} tour{} en cours{of}", if running > 1 { "s" } else { "" })
    } else {
        tr("No active turns", "Aucun tour en cours").into()
    }];
    if !p.queued.is_empty() {
        parts.push(tr_format!("{} queued", "{} en file", p.queued.len()));
    }
    parts.join(" · ")
}

/// Une limite dans les bornes du harness, entière.
pub fn clamp_limit(n: f64, min: u32, max: u32) -> u32 {
    (n.round().max(min as f64).min(max as f64)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{McpTool, QueuedTurn};

    fn pair(name: &str, value: &str) -> Pair {
        Pair { name: name.into(), value: value.into() }
    }

    /// « stdio : commande, un argument par ligne, variables nommées ; jamais de clé termorcharness »
    #[test]
    fn stdio() {
        let form = McpForm {
            name: "github".into(),
            command: " npx ".into(),
            args: "-y\n@modelcontextprotocol/server-github\n\n".into(),
            env: vec![pair("GITHUB_TOKEN", "${GITHUB_TOKEN}"), pair(" ", "ignorée")],
            ..empty_mcp_form()
        };
        let sent = serde_json::to_value(build_mcp_config(&form)).unwrap();
        assert_eq!(
            sent,
            serde_json::json!({
                "command": "npx",
                "args": ["-y", "@modelcontextprotocol/server-github"],
                "env": { "GITHUB_TOKEN": "${GITHUB_TOKEN}" },
            })
        );
        assert!(!sent.to_string().contains("termorcharness") && !sent.to_string().contains("network"), "{sent}");
        let bare = McpForm { args: String::new(), env: vec![], ..form };
        assert_eq!(serde_json::to_value(build_mcp_config(&bare)).unwrap(), serde_json::json!({ "command": "npx" }));
    }

    /// DEV-INS-14 : une déclaration existante qui porte l'ancienne clé reste lisible, et la vue
    /// d'un serveur qui l'annonce aussi.
    #[test]
    fn ancienne_cle_reseau_lisible() {
        let old: McpServerConfig =
            serde_json::from_value(serde_json::json!({ "command": "uvx", "args": ["mcp-server-fetch"], "termorcharness": { "network": true } })).unwrap();
        assert_eq!(old.command.as_deref(), Some("uvx"));
        assert_eq!(old.termorcharness.and_then(|t| t.network), Some(true));
        let view: crate::harness::McpServerView = serde_json::from_value(serde_json::json!({
            "name": "fetch", "source": "user", "transport": "stdio", "target": "uvx mcp-server-fetch", "network": true, "disabled": false
        }))
        .unwrap();
        assert!(view.network);
    }

    /// Les clés partent dans l'ordre tapé, pas triées (un objet JS garde l'ordre d'insertion).
    #[test]
    fn ordre_de_saisie() {
        let form = McpForm { command: "npx".into(), env: vec![pair("ZED", "1"), pair("ALPHA", "2"), pair("ZED", "3")], ..empty_mcp_form() };
        let sent = serde_json::to_string(&build_mcp_config(&form)).unwrap();
        assert!(sent.contains(r#""env":{"ZED":"3","ALPHA":"2"}"#), "{sent}");
    }

    /// « distant : type, URL et en-têtes ; prêt à envoyer avec un nom et une cible »
    #[test]
    fn distant() {
        let form = McpForm {
            name: "docs".into(),
            transport: McpTransport::Sse,
            url: " https://h/sse ".into(),
            headers: vec![pair("Authorization", "Bearer ${T}")],
            ..empty_mcp_form()
        };
        assert_eq!(
            serde_json::to_value(build_mcp_config(&form)).unwrap(),
            serde_json::json!({ "type": "sse", "url": "https://h/sse", "headers": { "Authorization": "Bearer ${T}" } })
        );
        let http = McpForm { transport: McpTransport::Http, headers: vec![], ..form.clone() };
        assert_eq!(serde_json::to_value(build_mcp_config(&http)).unwrap(), serde_json::json!({ "type": "http", "url": "https://h/sse" }));
        assert!(mcp_form_ready(&form.name, form.transport, &form.command, &form.url));
        assert!(!mcp_form_ready(&form.name, form.transport, &form.command, " "));
        assert!(!mcp_form_ready("", form.transport, &form.command, &form.url));
    }

    /// « le brouillon ne garde que des métadonnées ; les valeurs sont lues à l'envoi ; une référence n'est pas un secret écrit »
    #[test]
    fn brouillon_sans_valeurs() {
        let row = |name: &str, value: &str| {
            let (filled, reference) = describe_value(value);
            PairRow { name: name.into(), filled, reference, ..new_pair_row() }
        };
        let a = row("A", "secret");
        let b = row("B", "${T}");
        assert_ne!(a.id, b.id);
        assert!(a.filled && !a.reference);
        assert!(b.filled && b.reference);
        let draft = McpDraft { env: vec![a.clone()], headers: vec![b.clone()], ..empty_mcp_draft() };
        assert!(!format!("{draft:?}").contains("secret"));
        let form = fill_values(&draft, |id| if id == a.id { "secret".into() } else { "${T}".into() });
        assert_eq!(form.env, [pair("A", "secret")]);
        assert_eq!(form.headers, [pair("B", "${T}")]);
        let cleared = without_values(&draft);
        assert_eq!(cleared.env, [PairRow { filled: false, reference: false, ..a }]);
        assert_eq!(cleared.headers, [PairRow { filled: false, reference: false, ..b }]);
        assert!(is_reference("${GITHUB_TOKEN}"));
        assert!(is_reference("${T:-none}"));
        assert!(!is_reference("Bearer ${T}"));
        assert!(!is_reference("ghp_x"));
        assert_eq!(describe_orcharness_value("{env:NOM}"), (true, true));
        assert_eq!(describe_orcharness_value("${NOM}"), (true, false));
        assert_eq!(describe_orcharness_value("valeur {env:NOM}"), (true, false));
        assert_eq!(describe_orcharness_value(""), (false, false));
    }

    /// « résultat d'un test et occupation des places »
    #[test]
    fn resultat_et_occupation() {
        let tools = ["a", "b", "c", "d", "e"].map(|name| McpTool { name: name.into(), description: String::new() }).to_vec();
        assert_eq!(tools_summary(&McpProbe { name: "x".into(), tools, error: None }, 4), "5 tools: a, b, c, d, +1");
        assert_eq!(tools_summary(&McpProbe { name: "x".into(), tools: vec![], error: None }, 4), "Connected, no tools declared");
        let places = |limit, running: &[&str], queued: usize| EnginePlaces {
            engine: "codex".into(),
            limit,
            running: running.iter().map(|s| s.to_string()).collect(),
            queued: (0..queued).map(|_| QueuedTurn { task: "c".into(), since_ms: 0 }).collect(),
        };
        assert_eq!(occupancy(&places(None, &[], 0)), "No active turns");
        assert_eq!(occupancy(&places(Some(3), &["t"], 0)), "1 active turn of 3");
        assert_eq!(occupancy(&places(Some(2), &["a", "b"], 1)), "2 active turns of 2 · 1 queued");
        assert_eq!(clamp_limit(12.0, 1, 8), 8);
        assert_eq!(clamp_limit(0.0, 1, 8), 1);
    }
}
