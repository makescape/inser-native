//! US22 · Les serveurs locaux attribuables à une session (FR-022, T109-T110).
//!
//! Un relevé ([`Survey`]) est éphémère : il n'est jamais persisté comme preuve d'activité.
//! Il ne regarde que les processus de la famille d'inser (terminaux, agents et ce qu'ils
//! lancent) et ne sonde aucune adresse : la table des écoutes vient du système (Windows) ou des
//! descripteurs des seuls processus de la famille (macOS, libproc). Aucune ligne de commande ni
//! variable d'environnement n'est lue.
//!
//! Attribution, de la plus sûre à la refusée :
//! - le dossier effectif du processus est dans une racine propre à la session : attribué ;
//! - son dossier est illisible : le premier ancêtre lisible de la famille décide, sauf si un
//!   autre serveur issu de ce même ancêtre travaille ailleurs (parent commun : doute) ;
//! - le port est tenu par plusieurs processus, ou seule une racine partagée (le projet commun à
//!   plusieurs worktrees) correspond : doute, rien n'est attribué par défaut ;
//! - aucun dossier lisible : rien n'est attribué, ni par numéro de processus ni par nom.
//!
//! Un clic relit la machine ([`verify_server`]) : seul un processus de même identité (PID et
//! marque de création), sur la même adresse et le même port, ouvre le lien. Une URL saisie à la
//! main ([`parse_manual_url`]) n'accepte que HTTP(S) sur une boucle locale stricte et reste
//! marquée « manuelle ».
//!
//! DEV-INS-47 (US23, aperçu intégré) : reprendre ici. L'aperçu ne doit accepter qu'un
//! [`VerifiedLink`] issu de [`verify_server`] ou [`verify_manual`] ; son origine autorisée est
//! [`VerifiedLink::origin`].

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::Serialize;

use super::Listening;
use crate::i18n::tr;
use crate::tr_format;
use crate::usage::{family, Group, Proc};

/// L'hôte des relevés de ce module : la machine d'inser.
pub const LOCAL_HOST: &str = "local";

/// Au-delà, un relevé n'est plus présenté comme actif : il doit être relu.
pub const SURVEY_FRESH_MS: i64 = 40_000;

/// Écart toléré entre l'horloge du lancement d'un terminal et la date de création du processus.
const OWNER_SLACK_MS: i64 = 1_000;

/// Profondeur maximale de la remontée vers un ancêtre lisible.
const MAX_DEPTH: usize = 32;

/// Un processus : son numéro ne suffit pas, il peut être réutilisé.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessIdentity {
    pub pid: u32,
    /// Marque de création propre à la plateforme (unités de 100 ns), comparée telle quelle.
    pub started: i64,
}

/// Le protocole d'une adresse : une écoute observée n'est jamais sondée, il reste inconnu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Protocol {
    Unknown,
    Http,
    Https,
}

/// Comment le dossier de la session a été établi.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Provenance {
    /// Le dossier effectif du processus est dans la racine.
    OwnFolder,
    /// Dossier du processus illisible : celui de son ancêtre `via` décide.
    Ancestor { via: ProcessIdentity, name: String },
}

/// Ce qu'inser détient : seul un terminal de la session peut arrêter ce qu'il a lancé.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum Ownership {
    /// Observé seulement : aucun arrêt n'est proposé.
    Observed,
    /// Descendant du terminal d'inser `owner` (clé de l'appelant).
    Terminal { owner: u64 },
}

/// Un serveur attribué à la session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub host: String,
    /// La racine effective qui contient le dossier du processus.
    pub root: String,
    pub process: ProcessIdentity,
    /// Le nom de l'exécutable (`node`, `node.exe`).
    pub name: String,
    /// L'adresse d'écoute (`127.0.0.1`, `::1`, `0.0.0.0`, `::`…).
    pub address: String,
    pub port: u16,
    pub protocol: Protocol,
    pub provenance: Provenance,
    pub ownership: Ownership,
    /// L'adresse de navigation sur la boucle locale ; absente hors boucle locale.
    pub url: Option<String>,
    pub observed_at_ms: i64,
}

/// Pourquoi une écoute liée à la session n'est pas attribuée.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Doubt {
    /// Plusieurs processus tiennent ce port.
    SharedPort,
    /// Seule une racine partagée avec d'autres sessions correspond.
    SharedRoot,
    /// Un autre serveur du même parent travaille hors de cette racine.
    CommonParent,
}

impl Doubt {
    pub fn text(self) -> &'static str {
        match self {
            Doubt::SharedPort => tr("Several processes hold this port", "Plusieurs processus tiennent ce port"),
            Doubt::SharedRoot => tr(
                "Runs in the project folder shared with other sessions",
                "Tourne dans le dossier du projet partagé avec d’autres sessions",
            ),
            Doubt::CommonParent => tr(
                "Its parent also runs a server outside this session",
                "Son parent lance aussi un serveur hors de cette session",
            ),
        }
    }
}

/// Une écoute liée à la session, sans attribution : ni lien par défaut, ni processus montré.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Doubtful {
    pub port: u16,
    pub address: String,
    pub doubt: Doubt,
}

/// Un relevé daté pour une session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Survey {
    pub host: String,
    pub task_id: String,
    pub taken_at_ms: i64,
    pub servers: Vec<Observation>,
    pub doubtful: Vec<Doubtful>,
    /// Processus de la famille dont le dossier ou les écoutes n'ont pas pu être lus.
    pub unreadable: usize,
}

/// Une racine de la session : son dossier (worktree), ou le projet partagé avec d'autres.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SurveyRoot {
    pub path: String,
    pub shared: bool,
}

/// Un terminal d'inser de la session, dont les descendants sont détenus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalOwner {
    pub key: u64,
    pub pid: u32,
    /// Le processus doit avoir été créé au plus tard à cet instant (ms Unix).
    pub not_after_ms: i64,
}

/// Ce qu'un relevé cherche.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurveyRequest {
    pub task_id: String,
    pub roots: Vec<SurveyRoot>,
    pub owners: Vec<TerminalOwner>,
    /// DEV-INS-307 : compter aussi les serveurs détachés de leur commande (macOS). L'agent en
    /// lance ainsi sous Bash ; la fiche, elle, ne les montre pas (DEV-INS-78).
    pub detached: bool,
}

impl SurveyRequest {
    /// Le dossier de la session est propre ; le projet ne l'est que si la session y travaille.
    pub fn for_session(task_id: &str, folder: Option<&str>, project: Option<&str>, owners: Vec<TerminalOwner>) -> Self {
        let folder = folder.map(str::trim).filter(|f| !f.is_empty());
        let project = project.map(str::trim).filter(|p| !p.is_empty());
        let mut roots = Vec::new();
        if let Some(f) = folder {
            roots.push(SurveyRoot { path: f.to_string(), shared: false });
        }
        // Sans dossier de session établi, le projet peut être celui d'un autre worktree.
        if let Some(p) = project.filter(|p| folder.is_none_or(|f| !same_folder(f, p))) {
            roots.push(SurveyRoot { path: p.to_string(), shared: true });
        }
        Self { task_id: task_id.to_string(), roots, owners, detached: false }
    }
}

// ---------- chemins ----------

/// Un chemin comparable : `(windows, clé)`. Windows (lettre de lecteur ou UNC) : `\`, sans
/// casse. POSIX : exact (la racine est déjà effective). Un chemin relatif ne compte pas.
fn folder_key(path: &str) -> Option<(bool, String)> {
    let path = path.trim();
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if drive || path.starts_with(r"\\") {
        let path = path.replace('/', "\\");
        return Some((true, path.trim_end_matches('\\').to_lowercase()));
    }
    let trimmed = path.trim_end_matches('/');
    (path.starts_with('/') && !trimmed.is_empty()).then(|| (false, trimmed.to_string()))
}

fn same_folder(a: &str, b: &str) -> bool {
    folder_key(a).is_some() && folder_key(a) == folder_key(b)
}

/// `dir` est `root` ou se trouve dessous, dans le même style de chemin.
pub(crate) fn under(dir: &str, root: &str) -> bool {
    match (folder_key(dir), folder_key(root)) {
        (Some((wd, d)), Some((wr, r))) if wd == wr && !r.is_empty() => {
            let separator = if wd { '\\' } else { '/' };
            d == r || d.strip_prefix(r.as_str()).is_some_and(|rest| rest.starts_with(separator))
        }
        _ => false,
    }
}

/// La racine la plus précise qui contient `dir`.
fn best_root(dir: &str, roots: &[SurveyRoot]) -> Option<usize> {
    roots
        .iter()
        .enumerate()
        .filter(|(_, r)| under(dir, &r.path))
        .max_by_key(|(_, r)| folder_key(&r.path).map_or(0, |(_, k)| k.len()))
        .map(|(i, _)| i)
}

// ---------- adresses ----------

/// L'hôte de boucle locale d'une écoute : le sien, ou celui de sa famille si elle est générique.
fn loopback_host(address: &str) -> Option<String> {
    match address.trim().parse::<IpAddr>().ok()? {
        IpAddr::V4(v4) if v4.is_unspecified() => Some(Ipv4Addr::LOCALHOST.to_string()),
        IpAddr::V4(v4) if v4.is_loopback() => Some(v4.to_string()),
        IpAddr::V4(_) => None,
        IpAddr::V6(v6) if v6.is_unspecified() || v6.is_loopback() => Some("[::1]".into()),
        IpAddr::V6(v6) => v6.to_ipv4_mapped().filter(Ipv4Addr::is_loopback).map(|v4| v4.to_string()),
    }
}

/// L'URL de navigation d'une écoute : sur la boucle locale de sa famille d'adresses. Une
/// écoute générique (`0.0.0.0`, `::`) n'est pas une URL : sa boucle locale l'est.
pub fn link_for(address: &str, port: u16) -> Option<String> {
    if port == 0 {
        return None;
    }
    loopback_host(address).map(|host| format!("http://{host}:{port}"))
}

/// Une écoute sur `address` répond à l'hôte saisi `host` (`localhost`, IPv4 ou `[::1]`).
fn answers(address: &str, host: &str) -> bool {
    let Ok(ip) = address.trim().parse::<IpAddr>() else { return false };
    match host {
        "localhost" => loopback_host(address).is_some(),
        "[::1]" => matches!(ip, IpAddr::V6(v6) if v6.is_loopback() || v6.is_unspecified()),
        host => match (host.parse::<Ipv4Addr>(), ip) {
            (Ok(want), IpAddr::V4(v4)) => v4 == want || v4.is_unspecified(),
            (Ok(want), IpAddr::V6(v6)) => v6.is_unspecified() || v6.to_ipv4_mapped() == Some(want),
            _ => false,
        },
    }
}

// ---------- attribution ----------

/// Ce qu'on sait du dossier d'un processus qui écoute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// Son dossier, ou celui qui décide, est hors des racines.
    Outside,
    /// Aucun dossier lisible jusqu'à inser.
    Unknown,
    /// Dans la racine `index`, établi par lui-même ou par l'ancêtre `via`.
    Root { index: usize, via: Option<u32> },
}

/// Le relevé de `request` parmi `listening` : `procs` sont les processus de la machine,
/// `root_pid` inser, `denied` les processus de la famille dont les écoutes sont illisibles.
/// Seuls les dossiers des processus de la famille d'inser sont lus, chacun une fois.
pub(crate) fn survey_of(
    procs: &[Proc],
    root_pid: u32,
    listening: &[Listening],
    denied: usize,
    request: &SurveyRequest,
    now_ms: i64,
    mut cwd: impl FnMut(u32) -> Option<String>,
) -> Survey {
    let members: HashMap<u32, (usize, Group)> =
        family(procs, root_pid).into_iter().map(|(i, g)| (procs[i].pid, (i, g))).collect();
    let session: Vec<&Listening> = listening
        .iter()
        .filter(|s| s.pid != root_pid && members.get(&s.pid).is_some_and(|(_, g)| *g != Group::App))
        .collect();
    // Les détenteurs de chaque port, dans toute la table (un tiers y compte aussi).
    let mut holders: HashMap<u16, BTreeSet<u32>> = HashMap::new();
    for s in listening {
        holders.entry(s.port).or_default().insert(s.pid);
    }
    // Le processus puis ses ancêtres dans la famille, inser exclu.
    let chain = |pid: u32| -> Vec<u32> {
        let mut out = Vec::new();
        let mut current = pid;
        while out.len() < MAX_DEPTH && current != root_pid {
            let Some(&(i, _)) = members.get(&current) else { break };
            out.push(current);
            current = procs[i].parent;
        }
        out
    };
    let mut folders: HashMap<u32, Option<String>> = HashMap::new();
    let mut verdicts: HashMap<u32, Verdict> = HashMap::new();
    let pids: BTreeSet<u32> = session.iter().map(|s| s.pid).collect();
    for &pid in &pids {
        let mut verdict = Verdict::Unknown;
        for member in chain(pid) {
            let folder = folders.entry(member).or_insert_with(|| cwd(member));
            if let Some(dir) = folder.as_deref() {
                verdict = match best_root(dir, &request.roots) {
                    Some(index) => Verdict::Root { index, via: (member != pid).then_some(member) },
                    None => Verdict::Outside,
                };
                break;
            }
        }
        verdicts.insert(pid, verdict);
    }
    // Un parent commun : l'ancêtre qui décide a aussi un serveur qui travaille ailleurs.
    let common_parent = |pid: u32, index: usize, via: u32| {
        pids.iter().filter(|&&q| q != pid).any(|&q| {
            let elsewhere = match verdicts.get(&q) {
                Some(Verdict::Outside) => true,
                Some(Verdict::Root { index: other, .. }) => *other != index,
                _ => false,
            };
            elsewhere && chain(q).contains(&via)
        })
    };
    let owner_of = |pid: u32| {
        chain(pid).into_iter().find_map(|member| {
            let started = unix_ms(procs[members[&member].0].created);
            request.owners.iter().find(|o| o.pid == member && started <= o.not_after_ms + OWNER_SLACK_MS).map(|o| o.key)
        })
    };
    let identity = |pid: u32| ProcessIdentity { pid, started: procs[members[&pid].0].created };

    let mut servers: Vec<Observation> = Vec::new();
    let mut doubtful: Vec<Doubtful> = Vec::new();
    let mut unknown: BTreeSet<u32> = BTreeSet::new();
    for s in session {
        let (index, via) = match verdicts[&s.pid] {
            Verdict::Outside => continue,
            Verdict::Unknown => {
                unknown.insert(s.pid);
                continue;
            }
            Verdict::Root { index, via } => (index, via),
        };
        let shared_port = holders.get(&s.port).is_some_and(|h| h.len() > 1);
        let doubt = if shared_port {
            Some(Doubt::SharedPort)
        } else if request.roots[index].shared {
            Some(Doubt::SharedRoot)
        } else if via.is_some_and(|via| common_parent(s.pid, index, via)) {
            Some(Doubt::CommonParent)
        } else {
            None
        };
        if let Some(doubt) = doubt {
            let entry = Doubtful { port: s.port, address: s.address.clone(), doubt };
            if !doubtful.contains(&entry) {
                doubtful.push(entry);
            }
            continue;
        }
        let process = identity(s.pid);
        if servers.iter().any(|o| o.process == process && o.port == s.port && o.address == s.address) {
            continue;
        }
        let provenance = match via {
            Some(via) => Provenance::Ancestor { via: identity(via), name: procs[members[&via].0].name.clone() },
            None => Provenance::OwnFolder,
        };
        servers.push(Observation {
            host: LOCAL_HOST.into(),
            root: request.roots[index].path.clone(),
            process,
            name: procs[members[&s.pid].0].name.clone(),
            address: s.address.clone(),
            port: s.port,
            protocol: Protocol::Unknown,
            provenance,
            ownership: owner_of(s.pid).map_or(Ownership::Observed, |owner| Ownership::Terminal { owner }),
            url: link_for(&s.address, s.port),
            observed_at_ms: now_ms,
        });
    }
    servers.sort_by(|a, b| (a.port, &a.address, a.process).cmp(&(b.port, &b.address, b.process)));
    doubtful.sort_by(|a, b| (a.port, &a.address).cmp(&(b.port, &b.address)));
    Survey {
        host: LOCAL_HOST.into(),
        task_id: request.task_id.clone(),
        taken_at_ms: now_ms,
        servers,
        doubtful,
        unreadable: denied + unknown.len(),
    }
}

/// Création d'un processus en ms Unix.
#[cfg(windows)]
pub(crate) fn unix_ms(created: i64) -> i64 {
    // FILETIME : unités de 100 ns depuis 1601.
    (created - 116_444_736_000_000_000) / 10_000
}

#[cfg(not(windows))]
pub(crate) fn unix_ms(created: i64) -> i64 {
    created / 10_000
}

// ---------- relecture au clic ----------

/// Le serveur qu'un clic veut ouvrir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerTarget {
    pub process: ProcessIdentity,
    pub port: u16,
    pub address: String,
    pub ownership: Ownership,
}

impl ServerTarget {
    pub fn of(o: &Observation) -> Self {
        Self { process: o.process, port: o.port, address: o.address.clone(), ownership: o.ownership }
    }
}

/// Vérifiée par un relevé, ou saisie à la main.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LinkMode {
    Verified,
    Manual,
}

/// Une adresse qu'on peut ouvrir, avec ce qui l'a établie.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifiedLink {
    pub url: String,
    pub mode: LinkMode,
    pub task_id: String,
    pub process: Option<ProcessIdentity>,
    pub checked_at_ms: i64,
}

impl VerifiedLink {
    /// `schéma://hôte:port`, l'origine autorisée de l'aperçu (DEV-INS-47).
    pub fn origin(&self) -> String {
        let rest = self.url.split_once("://").map_or("", |(_, r)| r);
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        let scheme = self.url.split_once("://").map_or("", |(s, _)| s);
        format!("{scheme}://{authority}")
    }
}

/// Pourquoi un clic n'ouvre rien.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// La lecture du système a échoué ou a été refusée.
    Unreadable(String),
    /// Ce processus n'écoute plus là.
    Gone,
    /// Un autre processus tient désormais cette adresse.
    Replaced,
    /// L'attribution est devenue douteuse.
    Doubtful(Doubt),
    /// Aucune adresse de boucle locale.
    NoUrl,
}

impl Refusal {
    pub fn text(&self) -> String {
        match self {
            Refusal::Unreadable(e) => tr_format!(
                "Could not check the server again: {e}",
                "Impossible de revérifier le serveur : {e}"
            ),
            Refusal::Gone => tr("This server has stopped", "Ce serveur s’est arrêté").into(),
            Refusal::Replaced => tr(
                "Another process now uses this address",
                "Un autre processus utilise désormais cette adresse",
            )
            .into(),
            Refusal::Doubtful(d) => tr_format!("Not opened: {}", "Non ouvert : {}", d.text()),
            Refusal::NoUrl => tr(
                "This server does not listen on a local loopback address",
                "Ce serveur n’écoute pas sur une adresse de boucle locale",
            )
            .into(),
        }
    }
}

/// Confirme `target` dans un relevé tout juste pris.
pub fn confirm(survey: &Survey, target: &ServerTarget) -> Result<VerifiedLink, Refusal> {
    let here = |port: u16, address: &str| port == target.port && address == target.address;
    if let Some(o) = survey.servers.iter().find(|o| {
        o.process == target.process && o.ownership == target.ownership && here(o.port, &o.address)
    }) {
        let url = o.url.clone().ok_or(Refusal::NoUrl)?;
        return Ok(VerifiedLink {
            url,
            mode: LinkMode::Verified,
            task_id: survey.task_id.clone(),
            process: Some(o.process),
            checked_at_ms: survey.taken_at_ms,
        });
    }
    if let Some(d) = survey.doubtful.iter().find(|d| here(d.port, &d.address)) {
        return Err(Refusal::Doubtful(d.doubt));
    }
    if survey.servers.iter().any(|o| here(o.port, &o.address)) {
        return Err(Refusal::Replaced);
    }
    Err(Refusal::Gone)
}

// ---------- adresse manuelle ----------

/// Une adresse saisie, sur la boucle locale.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualUrl {
    /// Normalisée (schéma et hôte en minuscules).
    pub url: String,
    pub protocol: Protocol,
    /// `localhost`, `127.0.0.1`, `[::1]`…
    pub host: String,
    pub port: u16,
}

/// Pourquoi une saisie est refusée.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManualRefusal {
    Empty,
    Scheme,
    Credentials,
    NotLoopback,
    Port,
    Malformed,
}

impl ManualRefusal {
    pub fn text(self) -> &'static str {
        match self {
            ManualRefusal::Empty => tr("Enter a local address", "Saisis une adresse locale"),
            ManualRefusal::Scheme => tr(
                "Only http:// and https:// addresses are accepted",
                "Seules les adresses http:// et https:// sont acceptées",
            ),
            ManualRefusal::Credentials => tr(
                "Remove the user name or password from the address",
                "Retire l’identifiant ou le mot de passe de l’adresse",
            ),
            ManualRefusal::NotLoopback => tr(
                "Only this computer is accepted: localhost, 127.0.0.1 or [::1]",
                "Seul cet ordinateur est accepté : localhost, 127.0.0.1 ou [::1]",
            ),
            ManualRefusal::Port => tr("The port must be between 1 and 65535", "Le port doit être compris entre 1 et 65535"),
            ManualRefusal::Malformed => tr("This address is not valid", "Cette adresse n’est pas valide"),
        }
    }
}

/// Une URL HTTP(S) de boucle locale, strictement : ni identifiants, ni nom qui ressemble à
/// `localhost`, ni adresse générique, ni forme numérique abrégée.
pub fn parse_manual_url(text: &str) -> Result<ManualUrl, ManualRefusal> {
    let text = text.trim();
    if text.is_empty() {
        return Err(ManualRefusal::Empty);
    }
    // `\` vaut `/` pour un navigateur : il déplacerait la fin de l'hôte.
    if text.chars().any(|c| c.is_whitespace() || c.is_control() || c == '\\') {
        return Err(ManualRefusal::Malformed);
    }
    let Some((scheme, rest)) = text.split_once("://") else { return Err(ManualRefusal::Scheme) };
    let scheme = scheme.to_ascii_lowercase();
    let protocol = match scheme.as_str() {
        "http" => Protocol::Http,
        "https" => Protocol::Https,
        _ => return Err(ManualRefusal::Scheme),
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return Err(ManualRefusal::Credentials);
    }
    let (host, port_text) = if let Some(inner) = authority.strip_prefix('[') {
        let Some((address, after)) = inner.split_once(']') else { return Err(ManualRefusal::Malformed) };
        if address.parse::<Ipv6Addr>().ok() != Some(Ipv6Addr::LOCALHOST) {
            return Err(ManualRefusal::NotLoopback);
        }
        let port = match after {
            "" => None,
            after => Some(after.strip_prefix(':').ok_or(ManualRefusal::Port)?),
        };
        ("[::1]".to_string(), port)
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        let host = host.to_ascii_lowercase();
        // La forme pointée complète seulement : ni `127.1`, ni décimal, ni zéros en tête.
        if host != "localhost" && !host.parse::<Ipv4Addr>().is_ok_and(|ip| ip.is_loopback()) {
            return Err(ManualRefusal::NotLoopback);
        }
        (host, port)
    };
    let port = match port_text {
        None if protocol == Protocol::Https => 443,
        None => 80,
        Some(p) if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) => return Err(ManualRefusal::Port),
        Some(p) => match p.parse::<u32>() {
            Ok(n @ 1..=65_535) => n as u16,
            _ => return Err(ManualRefusal::Port),
        },
    };
    let path = match tail {
        "" => "/".to_string(),
        t if t.starts_with('/') => t.to_string(),
        t => format!("/{t}"),
    };
    let shown_port = port_text.map(|_| format!(":{port}")).unwrap_or_default();
    Ok(ManualUrl { url: format!("{scheme}://{host}{shown_port}{path}"), protocol, host, port })
}

/// Ce qu'un relevé dit d'une adresse saisie.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ManualMatch {
    /// Un serveur attribué à la session écoute là.
    Session { process: ProcessIdentity, name: String },
    /// Une écoute de la session, sans attribution.
    Doubtful { doubt: Doubt },
    /// Aucun serveur de la session n'écoute là d'après le relevé.
    NotObserved,
    /// Le relevé n'a pas pu être fait.
    Unverified { reason: String },
}

/// Une adresse saisie, toujours ouvrable par geste explicite, et ce que le relevé en dit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManualCheck {
    pub link: VerifiedLink,
    pub matched: ManualMatch,
    /// Écoute précise dont la revérification a permis l'aperçu. Reste dans le processus.
    #[serde(skip)]
    pub target: Option<ServerTarget>,
}

/// Rapproche une adresse saisie d'un relevé (sans aucune connexion).
pub fn match_manual(survey: &Survey, url: &ManualUrl, now_ms: i64) -> ManualCheck {
    let link = VerifiedLink { url: url.url.clone(), mode: LinkMode::Manual, task_id: survey.task_id.clone(), process: None, checked_at_ms: now_ms };
    let here = |port: u16, address: &str| port == url.port && answers(address, &url.host);
    if let Some(d) = survey.doubtful.iter().find(|d| here(d.port, &d.address)) {
        return ManualCheck { link, matched: ManualMatch::Doubtful { doubt: d.doubt }, target: None };
    }
    let found: Vec<&Observation> = survey.servers.iter().filter(|o| here(o.port, &o.address)).collect();
    let mut target = None;
    let matched = match found.as_slice() {
        [] => ManualMatch::NotObserved,
        [first, rest @ ..] if rest.iter().all(|o| o.process == first.process) => {
            target = Some(ServerTarget::of(first));
            ManualMatch::Session { process: first.process, name: first.name.clone() }
        }
        _ => ManualMatch::Doubtful { doubt: Doubt::SharedPort },
    };
    ManualCheck { link, matched, target }
}

/// Une adresse saisie, sans relevé possible (lecture refusée, démonstration).
pub fn unverified_manual(task_id: &str, url: &ManualUrl, reason: String, now_ms: i64) -> ManualCheck {
    ManualCheck {
        link: VerifiedLink { url: url.url.clone(), mode: LinkMode::Manual, task_id: task_id.into(), process: None, checked_at_ms: now_ms },
        matched: ManualMatch::Unverified { reason },
        target: None,
    }
}

// ---------- lecture de la machine ----------

/// Ce que la machine donne pour un relevé.
struct Machine {
    procs: Vec<Proc>,
    listening: Vec<Listening>,
    /// Processus de la famille dont les écoutes sont illisibles.
    denied: usize,
}

/// Windows : la table des écoutes du système, filtrée ensuite sur la famille d'inser.
#[cfg(windows)]
fn machine(_detached: bool) -> Result<Machine, String> {
    let listening = super::listening()?;
    let procs = crate::usage::processes()?;
    Ok(Machine { procs, listening, denied: 0 })
}

/// macOS : seulement les descripteurs des processus de la famille d'inser.
#[cfg(target_os = "macos")]
fn machine(detached: bool) -> Result<Machine, String> {
    let mut procs = crate::usage::processes()?;
    let me = std::process::id();
    if detached {
        adopt(&mut procs, me, mac::coalition);
    }
    let mut listening = Vec::new();
    let mut denied = 0;
    for (i, group) in family(&procs, me) {
        let pid = procs[i].pid;
        if pid == me || group == Group::App {
            continue;
        }
        match mac::listening_of(pid) {
            Some(mut found) => listening.append(&mut found),
            None => denied += 1,
        }
    }
    Ok(Machine { procs, listening, denied })
}

/// Rend à `me` les processus de sa famille dont le parent est mort, que launchd a repris : nés après
/// lui, ils gardent son groupe de lancement (`coalition`), que rien ne change ensuite. Un groupe
/// illisible ne rattache rien.
#[cfg(target_os = "macos")]
fn adopt(procs: &mut [Proc], me: u32, coalition: impl Fn(u32) -> Option<u64>) {
    let Some(born) = procs.iter().find(|p| p.pid == me).map(|p| p.created) else { return };
    let Some(ours) = coalition(me) else { return };
    for p in procs.iter_mut().filter(|p| p.parent == 1 && p.pid != me && p.created >= born) {
        if coalition(p.pid) == Some(ours) {
            p.parent = me;
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn machine(_detached: bool) -> Result<Machine, String> {
    super::listening().map(|listening| Machine { procs: Vec::new(), listening, denied: 0 })
}

/// Les racines effectives : liens symboliques résolus (`/tmp` → `/private/tmp` sur macOS),
/// comme le dossier courant que donne le système. Windows garde ses chemins tels quels.
fn effective(request: &SurveyRequest) -> SurveyRequest {
    let mut request = request.clone();
    if cfg!(unix) {
        for root in &mut request.roots {
            if let Ok(real) = std::fs::canonicalize(root.path.trim()) {
                root.path = real.to_string_lossy().into_owned();
            }
        }
    }
    request
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn take(request: &SurveyRequest) -> Result<Survey, String> {
    let machine = machine(request.detached)?;
    let request = effective(request);
    Ok(survey_of(&machine.procs, std::process::id(), &machine.listening, machine.denied, &request, now_ms(), super::cwd_of))
}

/// Un relevé de la machine pour `request` (FR-022). Hors de Windows 64 bits et de macOS, la
/// lecture échoue avec une raison.
pub async fn survey_servers(request: SurveyRequest) -> Result<Survey, String> {
    tokio::task::spawn_blocking(move || take(&request)).await.map_err(|e| e.to_string())?
}

/// Relecture au clic : `target` n'ouvre que s'il est toujours le même processus de la session.
pub async fn verify_server(request: SurveyRequest, target: ServerTarget) -> Result<VerifiedLink, Refusal> {
    let survey = survey_servers(request).await.map_err(Refusal::Unreadable)?;
    confirm(&survey, &target)
}

/// Une adresse saisie, rapprochée d'un relevé tout juste pris ; sans relevé, elle reste
/// ouvrable mais non vérifiée.
pub async fn verify_manual(request: SurveyRequest, url: ManualUrl) -> ManualCheck {
    let task_id = request.task_id.clone();
    match survey_servers(request).await {
        Ok(survey) => match_manual(&survey, &url, now_ms()),
        Err(reason) => unverified_manual(&task_id, &url, reason, now_ms()),
    }
}

/// libproc : écoutes TCP et dossier courant d'un processus de la famille d'inser.
#[cfg(target_os = "macos")]
pub(crate) mod mac {
    use std::ffi::c_int;
    use std::net::{Ipv4Addr, Ipv6Addr};

    use super::Listening;

    // `sys/proc_info.h`, absent de la crate libc : `socket_fdinfo` et ce qu'on y lit.
    const PROC_PIDFDSOCKETINFO: c_int = 3;
    pub(super) const SOCKINFO_TCP: i32 = 2;
    pub(super) const TSI_S_LISTEN: i32 = 1;
    pub(super) const INI_IPV4: u8 = 0x1;
    pub(super) const INI_IPV6: u8 = 0x2;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct ProcFileInfo {
        openflags: u32,
        status: u32,
        offset: i64,
        kind: i32,
        guardflags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct SockbufInfo {
        cc: u32,
        hiwat: u32,
        mbcnt: u32,
        mbmax: u32,
        lowat: u32,
        flags: i16,
        timeo: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct InSockV6 {
        hlim: u8,
        cksum: i32,
        ifindex: u16,
        hops: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct InSockInfo {
        pub(super) fport: i32,
        /// Ordre du réseau, dans les 16 bits de poids faible.
        pub(super) lport: i32,
        gencnt: u64,
        flags: u32,
        flow: u32,
        pub(super) vflag: u8,
        ip_ttl: u8,
        rfu: u32,
        faddr: [u8; 16],
        /// `in4in6_addr` (IPv4 dans les 4 derniers octets) ou `in6_addr`.
        pub(super) laddr: [u8; 16],
        v4_tos: u8,
        v6: InSockV6,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct TcpSockInfo {
        pub(super) ini: InSockInfo,
        pub(super) state: i32,
        timer: [i32; 4],
        mss: i32,
        flags: u32,
        rfu: u32,
        tp: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct SocketInfo {
        /// `vinfo_stat`.
        stat: [u64; 17],
        so: u64,
        pcb: u64,
        kind_type: i32,
        protocol: i32,
        family: i32,
        options: i16,
        linger: i16,
        state: i16,
        qlen: i16,
        incqlen: i16,
        qlimit: i16,
        timeo: i16,
        error: u16,
        oobmark: u32,
        rcv: SockbufInfo,
        snd: SockbufInfo,
        pub(super) kind: i32,
        rfu: u32,
        /// L'union `soi_proto` ; sa plus grande variante (`un_sockinfo`) fait 528 octets.
        pub(super) proto: [u64; 66],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct SocketFdInfo {
        pfi: ProcFileInfo,
        pub(super) psi: SocketInfo,
    }

    // Les tailles et positions de `sys/proc_info.h` (macOS 64 bits).
    const _: () = {
        assert!(std::mem::size_of::<ProcFileInfo>() == 24);
        assert!(std::mem::size_of::<SockbufInfo>() == 24);
        assert!(std::mem::size_of::<InSockInfo>() == 80);
        assert!(std::mem::offset_of!(InSockInfo, vflag) == 24);
        assert!(std::mem::offset_of!(InSockInfo, laddr) == 48);
        assert!(std::mem::size_of::<TcpSockInfo>() == 120);
        assert!(std::mem::offset_of!(TcpSockInfo, state) == 80);
        assert!(std::mem::offset_of!(SocketInfo, oobmark) == 180);
        assert!(std::mem::offset_of!(SocketInfo, kind) == 232);
        assert!(std::mem::offset_of!(SocketInfo, proto) == 240);
        assert!(std::mem::size_of::<SocketInfo>() == 768);
        assert!(std::mem::size_of::<SocketFdInfo>() == 792);
    };

    /// Le port et l'adresse d'une socket TCP en écoute ; `None` pour toute autre socket.
    pub(super) fn listening_socket(info: &SocketFdInfo) -> Option<(u16, String)> {
        if info.psi.kind != SOCKINFO_TCP {
            return None;
        }
        let tcp: TcpSockInfo = unsafe { std::ptr::read_unaligned(info.psi.proto.as_ptr().cast()) };
        if tcp.state != TSI_S_LISTEN {
            return None;
        }
        let ini = tcp.ini;
        let port = u16::from_be(ini.lport as u16);
        let l = ini.laddr;
        // Une écoute IPv6 générique accepte aussi IPv4 : elle porte les deux marques.
        let address = if ini.vflag & INI_IPV6 != 0 {
            Ipv6Addr::from(l).to_string()
        } else if ini.vflag & INI_IPV4 != 0 {
            Ipv4Addr::new(l[12], l[13], l[14], l[15]).to_string()
        } else {
            return None;
        };
        (port != 0).then_some((port, address))
    }

    fn clear_errno() {
        unsafe { *libc::__error() = 0 };
    }

    fn errno() -> i32 {
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }

    /// Les sockets TCP en écoute de `pid` ; `None` : lecture refusée.
    pub(crate) fn listening_of(pid: u32) -> Option<Vec<Listening>> {
        let Ok(id) = c_int::try_from(pid) else { return Some(Vec::new()) };
        let unit = std::mem::size_of::<libc::proc_fdinfo>();
        let mut capacity = 128usize;
        let fds = loop {
            let mut fds: Vec<libc::proc_fdinfo> = vec![unsafe { std::mem::zeroed() }; capacity];
            let bytes = c_int::try_from(capacity * unit).ok()?;
            clear_errno();
            let read = unsafe { libc::proc_pidinfo(id, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), bytes) };
            if read <= 0 {
                // Disparu depuis la liste, ou sans descripteur : rien à lire. Sinon : refusé.
                return match errno() {
                    0 | libc::ESRCH => Some(Vec::new()),
                    _ => None,
                };
            }
            let count = read as usize / unit;
            if count < capacity || capacity >= 1 << 16 {
                fds.truncate(count);
                break fds;
            }
            capacity *= 4;
        };
        let mut out = Vec::new();
        // Le noyau copie sa propre taille de `socket_fdinfo` ; il faut au moins jusqu'à `pri_tcp`.
        let needed = (std::mem::offset_of!(SocketFdInfo, psi) + std::mem::offset_of!(SocketInfo, proto) + std::mem::size_of::<TcpSockInfo>()) as c_int;
        for fd in fds.iter().filter(|fd| fd.proc_fdtype as i64 == libc::PROX_FDTYPE_SOCKET as i64) {
            let mut info: SocketFdInfo = unsafe { std::mem::zeroed() };
            let size = std::mem::size_of::<SocketFdInfo>() as c_int;
            let read = unsafe { libc::proc_pidfdinfo(id, fd.proc_fd, PROC_PIDFDSOCKETINFO, (&mut info as *mut SocketFdInfo).cast(), size) };
            // Fermé entre-temps, ou réponse plus courte qu'attendu : ignoré.
            if read < needed || read > size {
                continue;
            }
            if let Some((port, address)) = listening_socket(&info) {
                out.push(Listening { pid, port, address });
            }
        }
        Some(out)
    }

    /// Le groupe de lancement de `pid` : une app ouverte par launchd a le sien, dont ses descendants
    /// héritent. `None` : lecture refusée, ou absente de ce macOS.
    pub(super) fn coalition(pid: u32) -> Option<u64> {
        // `PROC_PIDCOALITIONINFO` et `struct proc_pidcoalitioninfo` (XNU), absents du crate `libc`.
        const FLAVOR: c_int = 20;
        let mut info = [0u64; 5];
        let size = std::mem::size_of_val(&info) as c_int;
        let read = unsafe { libc::proc_pidinfo(c_int::try_from(pid).ok()?, FLAVOR, 0, info.as_mut_ptr().cast(), size) };
        (read == size && info[0] != 0).then_some(info[0])
    }

    /// Le dossier courant de `pid` ; `None` : processus disparu ou lecture refusée.
    pub(crate) fn cwd_of(pid: u32) -> Option<String> {
        let id = c_int::try_from(pid).ok()?;
        let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as c_int;
        let read = unsafe { libc::proc_pidinfo(id, libc::PROC_PIDVNODEPATHINFO, 0, (&mut info as *mut libc::proc_vnodepathinfo).cast(), size) };
        if read != size {
            return None;
        }
        let raw = &info.pvi_cdir.vip_path;
        let bytes = unsafe { std::slice::from_raw_parts(raw.as_ptr().cast::<u8>(), std::mem::size_of_val(raw)) };
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        (end > 0).then(|| String::from_utf8_lossy(&bytes[..end]).into_owned())
    }
}

#[cfg(test)]
#[path = "servers_tests.rs"]
mod tests;
