//! US37 · Catalogue local révisé de connecteurs MCP : en lecture seule, il n'installe ni ne lance
//! rien. Une entrée propose une définition (provenance, révision, transport explicite, champs à
//! remplir, conditions de connexion) ; l'utilisatrice la relit avec sa portée, puis la reprend
//! dans le formulaire d'ajout manuel, qui reste le seul chemin d'écriture (`harness_mcp_add`).
//!
//! Avant toute reprise, la définition est comparée à ce que l'hôte déclare déjà (fichier de
//! l'utilisatrice et projets). Une déclaration existante n'est jamais écrasée ; un conflit, un
//! blocage du moteur ou une comparaison impossible (cible masquée, serveurs non relus) refusent.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::BTreeSet;

use crate::harness::{McpServerView, McpSettings};

use super::{McpDraft, McpTransport, PairRow, new_pair_row};

/// Révision du catalogue embarqué : à changer avec toute entrée.
pub const CATALOG_REVISION: &str = "2026-12-16";

/// Un texte en anglais puis en français (`tr`).
pub type Text = (&'static str, &'static str);

/// Une définition proposée. Jamais de valeur d'en-tête ou de variable : seulement leurs noms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogConnector {
    /// Clé stable, aussi le nom proposé pour le serveur.
    pub id: &'static str,
    /// Révision de la définition.
    pub revision: u32,
    pub title: Text,
    /// D'où vient la définition.
    pub provenance: &'static str,
    pub transport: McpTransport,
    pub command: &'static str,
    pub args: &'static [&'static str],
    pub url: &'static str,
    pub env: &'static [&'static str],
    pub headers: &'static [&'static str],
    /// Un argument que l'utilisatrice doit ajouter (dossier autorisé…).
    pub extra_arg: Option<Text>,
    /// Ce qu'il faut sur la machine ou côté service pour que la connexion aboutisse.
    pub conditions: &'static [Text],
}

const REFERENCE: &str = "github.com/modelcontextprotocol/servers";

/// Les entrées embarquées, relues avec [`CATALOG_REVISION`].
pub const CATALOG: &[CatalogConnector] = &[
    CatalogConnector {
        id: "filesystem",
        revision: 1,
        title: ("Files of chosen folders", "Fichiers de dossiers choisis"),
        provenance: REFERENCE,
        transport: McpTransport::Stdio,
        command: "npx",
        args: &["-y", "@modelcontextprotocol/server-filesystem"],
        url: "",
        env: &[],
        headers: &[],
        extra_arg: Some(("Add each allowed folder as an argument.", "Ajoute chaque dossier autorisé en argument.")),
        conditions: &[
            ("Node.js with npx on this machine.", "Node.js et npx sur cette machine."),
            ("npx downloads the package when a session first starts it.", "npx télécharge le paquet au premier lancement par une session."),
            ("The server can read and write files. Check the folders and any roots supplied by the client.", "Le serveur peut lire et écrire des fichiers. Vérifie les dossiers et les racines indiquées par le client."),
        ],
    },
    CatalogConnector {
        id: "fetch",
        revision: 1,
        title: ("Web page fetching", "Lecture de pages web"),
        provenance: REFERENCE,
        transport: McpTransport::Stdio,
        command: "uvx",
        args: &["mcp-server-fetch"],
        url: "",
        env: &[],
        headers: &[],
        extra_arg: None,
        conditions: &[
            ("uv on this machine.", "uv sur cette machine."),
            ("uvx downloads the package when a session first starts it.", "uvx télécharge le paquet au premier lancement par une session."),
            ("The server reaches web addresses requested by the session.", "Le serveur joint les adresses web demandées par la session."),
        ],
    },
    CatalogConnector {
        id: "github",
        revision: 1,
        title: ("GitHub (remote)", "GitHub (distant)"),
        provenance: "github.com/github/github-mcp-server",
        transport: McpTransport::Http,
        command: "",
        args: &[],
        url: "https://api.githubcopilot.com/mcp/",
        env: &[],
        headers: &["Authorization"],
        extra_arg: None,
        conditions: &[
            ("A GitHub account allowed to use this server.", "Un compte GitHub autorisé à utiliser ce serveur."),
            ("Use a reference to an environment variable for the Authorization header.", "Utilise une référence à une variable d’environnement pour l’en-tête Authorization."),
            ("The host may report that authorization is required.", "L’hôte peut indiquer qu’une autorisation est requise."),
        ],
    },
];

/// Une entrée bien formée : nom utilisable, révision, provenance, conditions, et transport
/// explicite cohérent (commande seule en stdio, adresse `https` seule à distance).
pub fn entry_problem(e: &CatalogConnector) -> Option<&'static str> {
    let named = !e.id.is_empty() && e.id.len() <= 64 && e.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !named {
        return Some("id");
    }
    if e.revision == 0 || e.provenance.trim().is_empty() || e.conditions.is_empty() || e.title.0.is_empty() || e.title.1.is_empty() {
        return Some("required");
    }
    match e.transport {
        McpTransport::Stdio if e.command.trim().is_empty() || !e.url.is_empty() || !e.headers.is_empty() => Some("transport"),
        McpTransport::Http | McpTransport::Sse if !e.url.starts_with("https://") || !e.command.is_empty() || !e.args.is_empty() || !e.env.is_empty() => {
            Some("transport")
        }
        _ => None,
    }
}

/// La cible telle que l'hôte la montre : la commande et ses arguments, ou l'adresse.
pub fn entry_target(e: &CatalogConnector) -> String {
    match e.transport {
        McpTransport::Stdio => std::iter::once(e.command).chain(e.args.iter().copied()).collect::<Vec<_>>().join(" "),
        _ => e.url.to_string(),
    }
}

/// Le catalogue révisé : entrées mal formées écartées, une seule par clé (la révision la plus
/// haute), puis une seule par définition (même transport et même cible).
pub fn revised(entries: &[CatalogConnector]) -> Vec<CatalogConnector> {
    let mut best: Vec<CatalogConnector> = Vec::new();
    for e in entries.iter().filter(|e| entry_problem(e).is_none()) {
        match best.iter_mut().find(|b| b.id == e.id) {
            Some(b) if e.revision > b.revision => *b = *e,
            Some(_) => {}
            None => best.push(*e),
        }
    }
    let mut seen = BTreeSet::new();
    best.retain(|e| seen.insert((e.transport.as_str(), entry_target(e))));
    best
}

/// Le catalogue embarqué, révisé.
pub fn catalog() -> Vec<CatalogConnector> {
    revised(CATALOG)
}

/// Le formulaire d'ajout manuel prérempli : noms des variables et en-têtes, jamais de valeur.
pub fn catalog_draft(e: &CatalogConnector) -> McpDraft {
    let rows = |names: &[&str]| names.iter().map(|n| PairRow { name: n.to_string(), ..new_pair_row() }).collect();
    McpDraft {
        name: e.id.to_string(),
        transport: e.transport,
        command: e.command.to_string(),
        args: e.args.join("\n"),
        env: rows(e.env),
        url: e.url.to_string(),
        headers: rows(e.headers),
    }
}

/// Ce qui manque encore au formulaire repris d'une entrée (en plus de `mcp_form_ready`).
pub fn missing_inputs(e: &CatalogConnector, draft: &McpDraft) -> Vec<&'static str> {
    let mut out = Vec::new();
    if let Some(extra) = e.extra_arg
        && draft.args.lines().filter(|l| !l.trim().is_empty()).count() <= e.args.len()
    {
        out.push(tr(extra.0, extra.1));
    }
    let empty = |rows: &[PairRow]| rows.iter().any(|r| !r.name.trim().is_empty() && !r.filled);
    if empty(&draft.env) || empty(&draft.headers) {
        out.push(tr("Fill in each listed value.", "Remplis chaque valeur listée."));
    }
    out
}

/// D'où vient une déclaration homonyme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// Le fichier de l'utilisatrice.
    User { file: String },
    /// Un autre fichier importé, en lecture seule (source annoncée par l'hôte).
    Imported { source: String },
    /// Un projet.
    Project { project: String, trusted: bool },
}

impl Origin {
    pub fn label(&self) -> String {
        match self {
            Self::User { file } => tr_format!("your file ({file})", "ton fichier ({file})"),
            Self::Imported { source } => tr_format!("{source} (read-only)", "{source} (lecture seule)"),
            Self::Project { project, trusted: true } => tr_format!("project {project}, trusted", "projet {project}, approuvé"),
            Self::Project { project, trusted: false } => tr_format!("project {project}, untrusted", "projet {project}, non approuvé"),
        }
    }
}

/// Une différence entre la définition proposée et une déclaration existante.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Difference {
    Transport,
    Target,
    Names,
}

impl Difference {
    pub fn label(self) -> &'static str {
        match self {
            Self::Transport => tr("transport", "transport"),
            Self::Target => tr("command or address", "commande ou adresse"),
            Self::Names => tr("variables or headers", "variables ou en-têtes"),
        }
    }
}

/// Le verdict avant reprise. Seul [`Verdict::Ready`] permet de remplir le formulaire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Aucune déclaration homonyme : le formulaire peut être prérempli.
    Ready,
    /// Même définition déjà déclarée : rien à ajouter, la connexion se fait par session.
    AlreadyPresent { origin: Origin },
    /// Même nom, autre définition : rien n'est écrasé.
    Conflict { origin: Origin, differences: Vec<Difference> },
    /// Le moteur refuse la déclaration existante, ou l'ajout n'est pas offert.
    Blocked { reason: String },
    /// Comparaison impossible : refus par prudence.
    Uncertain { reason: String },
}

impl Verdict {
    pub fn allows_draft(&self) -> bool {
        matches!(self, Self::Ready)
    }

    /// L'explication affichée : origine, conflit ou blocage.
    pub fn text(&self) -> String {
        match self {
            Self::Ready => tr("No server with this name yet.", "Aucun serveur de ce nom pour l’instant.").into(),
            Self::AlreadyPresent { origin } => tr_format!(
                "Already declared in {}. Connect it from a session.",
                "Déjà déclaré dans {}. Tu peux le connecter depuis une session.",
                origin.label()
            ),
            Self::Conflict { origin, differences } => tr_format!(
                "The configuration differs ({}) in {}. The existing server is kept as is. Choose another name.",
                "La configuration diffère ({}) dans {}. Choisis un autre nom pour conserver les deux.",
                differences.iter().map(|d| d.label()).collect::<Vec<_>>().join(", "),
                origin.label()
            ),
            Self::Blocked { reason } => tr_format!("Blocked: {reason}", "Bloqué : {reason}"),
            Self::Uncertain { reason } => tr_format!("Cannot compare: {reason}", "Comparaison impossible : {reason}"),
        }
    }
}

/// Ce que la page sait au moment de relire une entrée.
#[derive(Debug, Clone, Copy)]
pub struct CatalogContext<'a> {
    /// La dernière lecture de `harness_mcp_servers` ; `None` tant qu'elle manque.
    pub settings: Option<&'a McpSettings>,
    /// `harness_mcp_add` est offert pour ce harness (et la page n'est pas réservée au Kernel).
    pub can_add: bool,
}

/// Où s'appliquera un ajout : la portée annoncée avant toute action.
pub fn scope_lines(file: Option<&str>) -> Vec<String> {
    vec![
        match file {
            Some(file) => tr_format!("Written to your file only: {file}.", "Écrit dans ton fichier seulement : {file}."),
            None => tr("Written to your file only.", "Écrit dans ton fichier seulement.").to_string(),
        },
        tr(
            "Projects keep their own declarations; adding changes none of them.",
            "Les projets gardent leurs déclarations ; l’ajout n’en modifie aucune.",
        )
        .into(),
        tr(
            "Nothing connects now: a session joins it only when you connect it there.",
            "Rien ne se connecte maintenant : une session ne le joint que si tu l’y connectes.",
        )
        .into(),
    ]
}

fn differences(e: &CatalogConnector, s: &McpServerView) -> Result<Vec<Difference>, String> {
    let mut out = Vec::new();
    if s.transport != e.transport.as_str() && !(e.transport == McpTransport::Http && s.transport == "streamable-http") {
        out.push(Difference::Transport);
    }
    let names: BTreeSet<&str> = e.env.iter().chain(e.headers.iter()).copied().collect();
    let theirs: BTreeSet<&str> = s.env.iter().chain(s.headers.iter()).map(String::as_str).collect();
    if names != theirs {
        out.push(Difference::Names);
    }
    // Une cible masquée par l'hôte ne se compare pas : seule une autre sorte de différence tranche.
    if s.target.contains("***") || s.target.contains('…') {
        return if out.is_empty() {
            Err(tr("the existing address or command is masked.", "l’adresse ou la commande existante est masquée.").into())
        } else {
            Ok(out)
        };
    }
    let target = entry_target(e);
    let same = match e.extra_arg {
        // Les dossiers ajoutés ne font pas une autre définition.
        Some(_) => s.target == target || s.target.starts_with(&format!("{target} ")),
        None => s.target == target,
    };
    if !same {
        out.push(Difference::Target);
    }
    Ok(out)
}

/// Compare une entrée à ce que l'hôte déclare déjà sous le même nom. Rien n'est écrit.
pub fn verdict(e: &CatalogConnector, cx: CatalogContext) -> Verdict {
    if !cx.can_add {
        return Verdict::Blocked { reason: tr("this harness does not offer adding servers.", "ce harness ne propose pas l’ajout de serveurs.").into() };
    }
    let Some(settings) = cx.settings else {
        return Verdict::Uncertain { reason: tr("servers not read yet.", "serveurs pas encore relus.").into() };
    };
    if let Some(error) = &settings.error {
        return Verdict::Blocked { reason: tr_format!("your file is unreadable ({error}).", "ton fichier est illisible ({error}).") };
    }
    let mut found: Vec<(Origin, &McpServerView)> = settings
        .servers
        .iter()
        .filter(|s| s.name == e.id)
        .map(|s| {
            let origin = if s.source == "user" { Origin::User { file: settings.file.clone() } } else { Origin::Imported { source: s.source.clone() } };
            (origin, s)
        })
        .collect();
    for p in &settings.projects {
        for s in p.servers.iter().filter(|s| s.server.name == e.id) {
            found.push((Origin::Project { project: p.project.clone(), trusted: s.trusted }, &s.server));
        }
    }
    let mut present = None;
    for (origin, s) in found {
        if let Some(error) = &s.error {
            return Verdict::Blocked {
                reason: tr_format!("the engine rejects the declaration in {}: {error}", "le moteur refuse la déclaration de {} : {error}", origin.label()),
            };
        }
        match differences(e, s) {
            Err(reason) => return Verdict::Uncertain { reason },
            Ok(d) if !d.is_empty() => return Verdict::Conflict { origin, differences: d },
            Ok(_) => present = present.or(Some(origin)),
        }
    }
    match present {
        Some(origin) => Verdict::AlreadyPresent { origin },
        None => Verdict::Ready,
    }
}

/// Une ligne du catalogue telle que la page la montre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogRow {
    pub entry: CatalogConnector,
    pub verdict: Verdict,
}

/// Le catalogue révisé, chaque entrée avec son verdict.
pub fn catalog_rows(cx: CatalogContext) -> Vec<CatalogRow> {
    catalog().into_iter().map(|entry| CatalogRow { verdict: verdict(&entry, cx), entry }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{ProjectMcpServer, ProjectMcpServers, TrustState};

    fn view(name: &str, source: &str, transport: &str, target: &str) -> McpServerView {
        McpServerView {
            name: name.into(),
            source: source.into(),
            transport: transport.into(),
            target: target.into(),
            network: false,
            disabled: false,
            headers: vec![],
            env: vec![],
            variables: vec![],
            missing: vec![],
            error: None,
        }
    }

    fn settings(servers: Vec<McpServerView>, projects: Vec<ProjectMcpServers>) -> McpSettings {
        McpSettings { file: "/profil/mcp.json".into(), servers, error: None, projects }
    }

    fn ctx(s: &McpSettings) -> CatalogContext<'_> {
        CatalogContext { settings: Some(s), can_add: true }
    }

    fn entry(id: &'static str) -> CatalogConnector {
        *CATALOG.iter().find(|e| e.id == id).unwrap()
    }

    /// Le catalogue embarqué est révisé : champs requis, transport explicite, aucune valeur.
    #[test]
    fn catalogue_embarque_bien_forme() {
        assert!(CATALOG.iter().all(|e| entry_problem(e).is_none()), "{:?}", CATALOG.iter().map(entry_problem).collect::<Vec<_>>());
        assert_eq!(catalog().len(), CATALOG.len());
        assert!(!CATALOG_REVISION.is_empty());
        for e in CATALOG {
            let draft = catalog_draft(e);
            assert!(draft.env.iter().chain(draft.headers.iter()).all(|r| !r.filled && !r.reference), "{}", e.id);
        }
    }

    /// Déduplication : même clé, la révision la plus haute ; même définition sous deux clés, une
    /// seule ; entrée sans transport cohérent ou sans provenance, écartée.
    #[test]
    fn deduplication() {
        let base = entry("fetch");
        let newer = CatalogConnector { revision: 2, title: ("Fetch v2", "Fetch v2"), ..base };
        let clone = CatalogConnector { id: "fetch-copy", ..base };
        let broken = CatalogConnector { id: "broken", command: "", ..base };
        let anonymous = CatalogConnector { id: "anon", provenance: " ", command: "other", ..base };
        let remote_http = CatalogConnector { id: "plain", transport: McpTransport::Http, url: "http://h/mcp", command: "", args: &[], ..base };
        let out = revised(&[base, newer, clone, broken, anonymous, remote_http]);
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].id, out[0].revision), ("fetch", 2));
        assert_eq!(entry_problem(&broken), Some("transport"));
        assert_eq!(entry_problem(&anonymous), Some("required"));
        assert_eq!(entry_problem(&remote_http), Some("transport"));
    }

    /// AC-37.1 : une entrée inconnue de l'hôte est prête, sa portée dite avant toute action.
    #[test]
    fn apercu_et_portee() {
        let s = settings(vec![], vec![]);
        assert_eq!(verdict(&entry("fetch"), ctx(&s)), Verdict::Ready);
        let lines = scope_lines(Some(&s.file));
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("/profil/mcp.json") && lines[2].starts_with("Nothing connects now"), "{lines:?}");
        let d = catalog_draft(&entry("filesystem"));
        assert_eq!((d.name.as_str(), d.command.as_str(), d.args.as_str()), ("filesystem", "npx", "-y\n@modelcontextprotocol/server-filesystem"));
        assert_eq!(missing_inputs(&entry("filesystem"), &d), ["Add each allowed folder as an argument."]);
        let with_folder = McpDraft { args: format!("{}\n/tmp/projet", d.args), ..d };
        assert!(missing_inputs(&entry("filesystem"), &with_folder).is_empty());
        let gh = catalog_draft(&entry("github"));
        assert_eq!(gh.headers.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Authorization"]);
        assert_eq!(missing_inputs(&entry("github"), &gh), ["Fill in each listed value."]);
    }

    /// AC-37.2 : déjà présent, conflit d'un projet, refus du moteur, cible masquée, ajout absent,
    /// serveurs non relus, fichier illisible. Seul « prêt » permet de préremplir.
    #[test]
    fn conflits_blocages_et_incertitudes() {
        let fetch = entry("fetch");
        let same = settings(vec![view("fetch", "user", "stdio", "uvx mcp-server-fetch")], vec![]);
        let v = verdict(&fetch, ctx(&same));
        assert_eq!(v, Verdict::AlreadyPresent { origin: Origin::User { file: "/profil/mcp.json".into() } });
        assert!(!v.allows_draft() && v.text().contains("your file (/profil/mcp.json)"), "{}", v.text());

        let project = ProjectMcpServers {
            project: "/p/a".into(),
            state: TrustState::Trusted,
            present: true,
            servers: vec![ProjectMcpServer { server: view("fetch", ".mcp.json", "stdio", "python -m fetch"), trusted: true }],
        };
        let v = verdict(&fetch, ctx(&settings(vec![], vec![project])));
        assert_eq!(v, Verdict::Conflict { origin: Origin::Project { project: "/p/a".into(), trusted: true }, differences: vec![Difference::Target] });
        assert!(v.text().contains("project /p/a, trusted") && v.text().contains("kept as is"), "{}", v.text());

        let mut rejected = view("fetch", "user", "stdio", "uvx mcp-server-fetch");
        rejected.error = Some("commande vide".into());
        let v = verdict(&fetch, ctx(&settings(vec![rejected], vec![])));
        assert!(matches!(&v, Verdict::Blocked { reason } if reason.contains("commande vide")), "{v:?}");

        let masked = settings(vec![view("github", "user", "http", "https://***@api.githubcopilot.com/mcp/")], vec![]);
        let mut gh_masked = masked.clone();
        gh_masked.servers[0].headers = vec!["Authorization".into()];
        assert!(matches!(verdict(&entry("github"), ctx(&gh_masked)), Verdict::Uncertain { .. }));
        // Masquée mais d'un autre transport : le conflit est sûr.
        let other = settings(vec![view("github", "user", "sse", "https://***@h/sse")], vec![]);
        assert!(matches!(verdict(&entry("github"), ctx(&other)), Verdict::Conflict { .. }));

        assert!(matches!(verdict(&fetch, CatalogContext { settings: None, can_add: true }), Verdict::Uncertain { .. }));
        assert!(matches!(verdict(&fetch, CatalogContext { settings: Some(&same), can_add: false }), Verdict::Blocked { .. }));
        let unreadable = McpSettings { error: Some("JSON invalide".into()), ..settings(vec![], vec![]) };
        assert!(matches!(verdict(&fetch, ctx(&unreadable)), Verdict::Blocked { .. }));
        // Les dossiers ajoutés à `filesystem` restent la même définition.
        let fs = settings(vec![view("filesystem", "user", "stdio", "npx -y @modelcontextprotocol/server-filesystem /tmp/a")], vec![]);
        assert!(matches!(verdict(&entry("filesystem"), ctx(&fs)), Verdict::AlreadyPresent { .. }));
        // Rien d'autre qu'un prêt ne permet le préremplissage.
        assert_eq!(catalog_rows(ctx(&same)).iter().filter(|r| r.verdict.allows_draft()).count(), CATALOG.len() - 1);
    }
}
