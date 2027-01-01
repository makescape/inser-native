//! Le paquet du harness de cette machine (Orcharness, termorcharness ou codeharness) : installé à
//! la main (paquet tiers), depuis l'archive épinglée dans inser ou le catalogue signé historique,
//! vérifié fichier par fichier, jamais rétrogradé.
//!
//! Le catalogue est une chaîne JSON signée en Ed25519 (`{"catalog", "signature"}`) ; la clé
//! publique est compilée dans `crate::catalog`, comme dans Codescape, et signe aussi le catalogue
//! d'inser (`crate::app_update`), qui partage ce téléchargement et ces vérifications. Une entrée donne la version, la build,
//! la cible, le protocole RPC, l'URL de l'archive, sa taille et son SHA-256, et, facultatifs,
//! ses notes et sa date de publication ; l'archive porte un `harness.json` qui épingle chaque
//! fichier par SHA-256. Rien n'est lancé qui n'ait passé les trois vérifications. Deux canaux
//! ([`Channel`]) : Stable et Dernière, un catalogue chacun. `INSER_HARNESS_PACKAGE` (un dossier
//! de paquet, construit par `bun scripts-package.ts` dans termorcharness) remplace le catalogue
//! pour le développement.
//!
//! Un paquet tiers (un harness construit ailleurs, termorcharness par exemple) s'installe à la
//! main depuis son archive ou son dossier ([`install_third_party`]). Il n'est pas signé : c'est
//! l'utilisateur qui le choisit, et son `harness.json` épingle ses fichiers comme les autres.
//! Tant qu'il est là, il passe avant le catalogue ; un paquet tiers `termorcharness` plus ancien
//! que la dernière version du canal se voit proposer celle-ci, qui le remplace à l'installation.
//!
//! Le paquet de repli (`fallback.txt`) est le dernier qui a démarré et répondu : si une nouvelle
//! version du catalogue ne démarre pas, inser y revient ([`fall_back`]), et le ménage ne
//! l'efface jamais.
use crate::i18n::tr;
use crate::tr_format;
use crate::catalog::{
    beneath, catalog_build, checked_extract, extract_from, hex, numeric, sha256_of, sha256_of_bytes, signed_catalog,
    unique, without_links, write_pointer, InstallLock, Layout,
};
pub(crate) use crate::catalog::Freshness;
pub(crate) use crate::catalog::newer;
pub use crate::catalog::Channel;
pub use crate::catalog::TARGET;
#[cfg(test)]
use crate::catalog::{refusal, FetchError, PUBLIC_KEYS};
#[cfg(test)]
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;
use std::fs::{self, File};
use std::path::{Path, PathBuf};

/// Où les catalogues se lisent : la branche `main` du dépôt public des releases, un fichier par
/// canal ([`Channel::catalog_url`]), à l'origine puis sur le CDN, comme celui d'inser.
const CATALOG_REPOSITORY: &str = "makescape/termorcharness-releases";
/// Où une archive du catalogue peut se trouver : le dépôt des releases, rien d'autre.
const RELEASES: &str = "https://github.com/makescape/termorcharness-releases/releases/download/";
/// Protocoles du catalogue signé : 1 (codeharness), 2 (termorcharness).
const CATALOG_PROTOCOLS: &[u64] = &[1, 2];
/// Orcharness distribue ses archives hors du catalogue historique.
pub(super) const ORCHARNESS_RPC: u64 = 4;
const ORCHARNESS_ID: &str = "orcharness";
const PINNED: &str = "épinglé";
/// Page officielle, également utilisable quand le téléchargement intégré est indisponible.
pub const KERNEL_RELEASE_URL: &str = "https://github.com/makescape/orcharness/releases/tag/v0.1.7";
pub const KERNEL_BUILD: &str = "0.1.7+5e09c64";
/// L'identifiant des paquets du catalogue signé.
pub(crate) const CATALOG_ID: &str = "termorcharness";
/// L'identifiant d'avant le renommage : un paquet déjà installé depuis l'ancien catalogue
/// (`current.txt`) reste reconnu, pour démarrer hors ligne ; le catalogue ne le propose plus.
const LEGACY_CATALOG_ID: &str = "codeharness";
/// La provenance d'un paquet tiers ([`Installed::source`]).
pub const THIRD_PARTY: &str = "tiers";
/// Le refus de démarrer quand la machine n'a aucun paquet et que le catalogue ne sert pas :
/// la fenêtre le reconnaît pour montrer « Aucun paquet installé » plutôt qu'une erreur.
pub const NO_PACKAGE: &str = "Aucun paquet de harness n'est installé.";
/// Le fichier qui désigne le paquet tiers actif : son dossier, puis l'empreinte de son
/// `harness.json` relevée à l'installation (comme `current.txt` pour le catalogue).
const THIRD_PARTY_FILE: &str = "tiers.txt";
/// Début du nom de dossier d'un paquet tiers (`tiers-termorcharness-0.2.4_f4c280f`).
const THIRD_PARTY_PREFIX: &str = "tiers-";
/// L'argument qui fait servir le daemon sur ses flux standard, les seuls qu'inser utilise.
pub(super) const STDIO_ARG: &str = "--stdio";
/// Le daemon Bash d'un paquet Orcharness (RPC 4) : le paquet offre Bash quand son `files`
/// l'épingle, vérifié comme les autres fichiers. Aucun autre champ du manifeste n'en parle.
#[cfg(windows)]
pub const BASH_PROGRAM: &str = "bin/orcharness-bash.exe";
#[cfg(not(windows))]
pub const BASH_PROGRAM: &str = "bin/orcharness-bash";
pub(super) const PACKAGE_ENV: &str = "INSER_HARNESS_PACKAGE";
/// Un catalogue porte les notes de chaque version : il reste petit, mais plus que 64 Kio.
const CATALOG_LIMIT: u64 = 1024 * 1024;
const ARCHIVE_LIMIT: u64 = 512 * 1024 * 1024;
const MANIFEST_LIMIT: u64 = 160 * 1024;
const CURRENT: &str = "current.txt";
/// Le paquet de repli : le dernier qui a démarré et répondu (sa sorte, son dossier, l'empreinte
/// de son `harness.json`).
const FALLBACK: &str = "fallback.txt";
/// L'argument qui fait imprimer son protocole à `orcharness-kerneld`, sans rien toucher.
pub(super) const PROTOCOL_ARG: &str = "--rpc-protocol";
/// Le plus long qu'inser attende cette réponse avant d'arrêter le programme.
const PROTOCOL_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);
/// Ce que le contrôle garde de chaque flux du programme : le reste est lu et jeté.
const PROTOCOL_OUTPUT_LIMIT: usize = 4096;
/// Le refus de démarrer quand le catalogue répond mais que le canal n'a aucune version pour
/// cette machine : la fenêtre le reconnaît pour proposer l'autre canal.
pub const NO_RELEASE: &str = "Le canal choisi ne propose aucune version du harness pour cette machine.";

impl Channel {
    /// Le catalogue signé de ce canal, à l'origine (l'API GitHub, sans cache CDN).
    pub fn catalog_url(self) -> String {
        self.catalog_location().origin
    }

    /// L'origine du catalogue de ce canal, et sa copie du CDN lue si l'origine ne répond pas.
    pub(crate) fn catalog_location(self) -> crate::catalog::CatalogLocation {
        let file = match self {
            Channel::Stable => "termorcharness-catalog.json",
            Channel::Latest => "termorcharness-catalog-latest.json",
        };
        crate::catalog::github_catalog(CATALOG_REPOSITORY, file)
    }
}

#[derive(Deserialize)]
struct Catalog {
    schema: u32,
    releases: Vec<Release>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: String,
    pub build: String,
    pub target: String,
    pub rpc_protocol: u64,
    pub size: u64,
    pub sha256: String,
    pub url: String,
    /// Les sujets des commits depuis la version précédente, du plus récent au plus ancien
    /// (facultatif).
    #[serde(default)]
    pub notes: Vec<String>,
    /// Sa date de publication, en RFC 3339 (facultatif).
    #[serde(default)]
    pub published_at: Option<String>,
}

/// Le seul endroit d'où une archive épinglée du Kernel se télécharge : les releases publiques
/// du dépôt officiel d'Orcharness.
const KERNEL_RELEASES: &str = "https://github.com/makescape/orcharness/releases/download/";

/// L'épingle livrée avec cette version d'inser pour `target`, et si son paquet doit aussi
/// épingler Bash ([`BASH_PROGRAM`]). L'archive RPC 4 n'a pas de signature de catalogue : l'URL,
/// la taille et l'empreinte font partie du client distribué, les mêmes pour Stable et Dernière.
/// Rien n'est résolu depuis un tag « latest » à l'exécution ; une nouvelle épingle arrive avec
/// une nouvelle version d'inser (RELEASE.md). Sans épingle pour la cible : `None`, le recours
/// est l'installation manuelle d'une archive vérifiée.
fn pinned_kernel_for(target: &str) -> Option<(Release, bool)> {
    // Sources de confiance : métadonnées et SHA256SUMS du tag public, relevés à la publication.
    let (size, sha256, bash) = match target {
        "aarch64-apple-darwin" => (61_616_871, "6dfe13d8f5706d5ee8d6b5df0c60488ba98f0b99e8e7395ee22d90ab068a91d0", true),
        "x86_64-unknown-linux-gnu" => (74_115_445, "1aa995c9384c70e4c3e01500067e863b77ca979d41f93679cdd9a9a69dc39962", true),
        "x86_64-pc-windows-msvc" => (69_501_607, "27761b5ce8bc08433f0e1b7a73d2fb74b3aaeb41143c799f5973c33d5a581972", false),
        _ => return None,
    };
    let version = KERNEL_BUILD.split('+').next().unwrap_or(KERNEL_BUILD);
    Some((
        Release {
            version: version.into(),
            build: KERNEL_BUILD.into(),
            target: target.into(),
            rpc_protocol: ORCHARNESS_RPC,
            size,
            sha256: sha256.into(),
            url: format!("{KERNEL_RELEASES}v{version}/orcharness-kernel-{target}.tar.gz"),
            notes: Vec::new(),
            published_at: None,
        },
        bash,
    ))
}

pub(crate) struct Source {
    catalog: crate::catalog::Source,
    pub(super) kernel: Option<Release>,
    /// Le paquet épinglé doit fournir Bash à côté du Kernel (Mac et Linux) : une archive qui ne
    /// l'épingle pas est incomplète et n'évince pas la paire installée.
    pub(super) kernel_bash: bool,
}

impl Default for Source {
    fn default() -> Self {
        let pin = pinned_kernel_for(TARGET);
        Self {
            catalog: crate::catalog::Source::default(),
            kernel_bash: pin.as_ref().is_some_and(|(_, bash)| *bash),
            kernel: pin.map(|(release, _)| release),
        }
    }
}

/// Le refus d'un paquet dont le protocole dépasse celui que cette version d'inser parle.
fn newer_protocol(rpc: u64) -> String {
    tr_format!(
        "This package uses RPC protocol {rpc}, newer than this version of Inser supports ({ORCHARNESS_RPC}). Update Inser to use it",
        "ce paquet utilise le protocole RPC {rpc}, plus récent que celui de cette version d'Inser ({ORCHARNESS_RPC}) : mets Inser à jour pour l'utiliser"
    )
}

/// Le paquet épinglé, vérifié fichier par fichier, avant qu'il ne remplace quoi que ce soit :
/// complet pour sa cible (Bash sur Mac et Linux), et son Kernel répond le protocole que son manifeste
/// annonce ([`confirm_protocol`], dans un dossier jetable : le daemon actif n'en voit rien).
fn pinned_ready(package: &Installed, source: &Source, limit: std::time::Duration) -> Result<(), String> {
    if source.kernel_bash && package.bash.is_none() {
        return Err(tr_format!(
            "The pinned package {} does not include Bash ({BASH_PROGRAM}) and is incomplete for {TARGET}",
            "le paquet épinglé {} ne contient pas Bash ({BASH_PROGRAM}) : il est incomplet pour {TARGET}",
            package.build
        ));
    }
    confirm_protocol(package, limit)
}

/// Les deux familles de paquets, chacune sur son propre profil de données : l'historique
/// (termorcharness ou codeharness, RPC 1 et 2) et le Kernel Orcharness (RPC 4). Passer de
/// l'une à l'autre ferait disparaître les sessions de la fenêtre : inser ne le fait jamais seul.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Family {
    Legacy,
    Kernel,
}

impl Family {
    /// La famille d'un protocole RPC : celle de son profil de données.
    pub(crate) fn of(rpc_protocol: u64) -> Self {
        if rpc_protocol == ORCHARNESS_RPC { Family::Kernel } else { Family::Legacy }
    }

    /// Le nom du harness de cette famille, dans le journal et les messages.
    pub(crate) fn label(self) -> &'static str {
        match self {
            Family::Legacy => "termorcharness",
            Family::Kernel => "Orcharness Kernel",
        }
    }

    /// Ce que le catalogue peut remplacer quand rien d'intact n'est désigné.
    pub(crate) fn base(self) -> Base {
        match self {
            Family::Legacy => Base::Installed(None),
            Family::Kernel => Base::Kernel(None),
        }
    }
}

/// Ce que le dossier des paquets prouve d'une installation passée quand `current.txt` ne désigne
/// rien d'intact, lu sans réseau ni lancement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Profile {
    /// Aucune trace d'installation : une archive restée d'un téléchargement interrompu avant la
    /// bascule (`.part`, `.staging`, cachés) ou le journal ne comptent pas.
    Fresh,
    /// Une installation de cette famille a existé : la réparer, jamais en poser une autre.
    Proven(Family),
    /// Une installation a existé, mais sa famille est inconnue ou contradictoire.
    Doubt,
}

/// La famille que déclare le `harness.json` de `dir`, sans vérifier ses fichiers : un indice pour
/// réparer, jamais de quoi lancer. Un lien, un manifeste illisible ou trop grand : rien.
fn manifest_hint(dir: &Path) -> Option<Profile> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Hint {
        id: String,
        rpc_protocol: u64,
    }
    if fs::symlink_metadata(dir).ok()?.file_type().is_symlink() {
        return None;
    }
    let path = dir.join("harness.json");
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MANIFEST_LIMIT {
        return None;
    }
    let hint: Hint = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
    // Un manifeste abîmé peut encore contenir un numéro de protocole valide
    // pour l'autre famille. Le catalogue ne connaît que ces couples précis.
    let manual = dir.file_name()?.to_str()?.starts_with(THIRD_PARTY_PREFIX);
    let valid = match hint.rpc_protocol {
        ORCHARNESS_RPC => hint.id == ORCHARNESS_ID,
        rpc if CATALOG_PROTOCOLS.contains(&rpc) => matches!(hint.id.as_str(), CATALOG_ID | LEGACY_CATALOG_ID),
        _ => return Some(Profile::Doubt),
    };
    Some(if valid || (manual && package_id(&hint.id)) {
        Profile::Proven(Family::of(hint.rpc_protocol))
    } else {
        Profile::Doubt
    })
}

/// Un nom de dossier de paquet : `0.2.4_f4c280f` (catalogue) ou `tiers-…` (paquet tiers).
fn package_folder(name: &str) -> bool {
    name.starts_with(THIRD_PARTY_PREFIX)
        || name
            .split_once('_')
            .is_some_and(|(version, revision)| numeric(version).is_some() && revision.len() == 7)
}

/// Le classement de `root` quand aucun paquet intact n'y est désigné : `current.txt` (même
/// abîmé), puis le paquet de repli, puis chaque dossier de paquet.
fn profile(root: &Path) -> Profile {
    let hint = |name: &str| {
        let dir = beneath(root, name).ok()?;
        // Un dossier disparu permet de consulter le repli. Un dossier présent dont
        // on ne peut plus identifier le manifeste ne prouve jamais l'autre famille.
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => Some(Profile::Doubt),
            Ok(_) => Some(manifest_hint(&dir).unwrap_or(Profile::Doubt)),
        }
    };
    // Le choix de `current.txt` passe avant tout, même quand son paquet ne se vérifie plus.
    if let Some(profile) = current_name(root).and_then(|name| hint(&name)) {
        return profile;
    }
    let exists = |file: &str| fs::symlink_metadata(root.join(file)).is_ok();
    let mut prior = exists(CURRENT) || exists(FALLBACK);
    let mut found = Vec::new();
    if let Some((_, name, _)) = read_fallback(root) {
        found.extend(hint(&name));
    }
    match fs::read_dir(root) {
        Ok(entries) => {
            for entry in entries {
                let Ok(entry) = entry else { return Profile::Doubt };
                let name = entry.file_name().to_string_lossy().into_owned();
                if package_folder(&name) {
                    prior = true;
                    found.extend(hint(&name));
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        // Un dossier illisible ne prouve pas qu'il est vide.
        Err(_) => return Profile::Doubt,
    }
    found.dedup();
    match (found.as_slice(), prior) {
        ([profile], _) => *profile,
        ([], false) => Profile::Fresh,
        _ => Profile::Doubt,
    }
}

/// Le refus quand une installation passée existe sans qu'on sache laquelle : rien n'est posé.
pub(crate) fn doubt(root: &Path) -> String {
    tr_format!(
        "Inser found an earlier harness installation in {} that it cannot verify, and cannot tell whether it used termorcharness or the Orcharness Kernel. Nothing was installed, so that its sessions stay in their own profile. Reinstall the package you used in Settings › Application, or move this folder aside to start a new installation.",
        "Inser a trouvé dans {} une installation précédente du harness qui ne se vérifie plus, sans pouvoir dire si c'était termorcharness ou le Kernel Orcharness. Rien n'a été installé, pour que ses sessions restent dans leur profil. Réinstalle le paquet utilisé dans Réglages › Application, ou déplace ce dossier pour repartir d'une installation neuve.",
        root.display()
    )
}

/// Le refus quand le paquet installé de `family` est abîmé et que ni le repli ni le réseau ne
/// le réparent : l'autre famille n'est jamais posée à sa place.
fn repair_refused(family: Family, cause: &str) -> String {
    let label = family.label();
    let page = match family {
        Family::Kernel => format!(" ({KERNEL_RELEASE_URL})"),
        Family::Legacy => String::new(),
    };
    tr_format!(
        "The installed {label} package is damaged and could not be repaired automatically: {cause}. Inser did not switch to another harness, so that your sessions stay available. Reinstall {label}{page} in Settings › Application.",
        "le paquet {label} installé est abîmé et n'a pas pu être réparé automatiquement : {cause}. Inser n'est pas passé à un autre harness, pour que tes sessions restent disponibles. Réinstalle {label}{page} dans Réglages › Application."
    )
}

/// La numérotation du Kernel a repris à 0.0.1, puis suit celle d'Inser depuis 0.1.5 : 0.0.x et 0.1.x
/// forment une même série. Une comparaison numérique avec les anciens Kernels, aux numéros plus
/// élevés, transformerait le retour à l'ancien Inser en mise à jour.
fn kernel_series_conflict(known: &str, candidate: &str) -> Option<String> {
    let reset = |build: &str| numeric(build.split('+').next()?).map(|(major, minor, _)| (major, minor) <= (0, 1));
    (reset(known)? != reset(candidate)?).then(|| tr_format!(
        "Kernel {known} and {candidate} belong to different release series. Inser will not switch automatically. Keep or reinstall {known} to reopen your sessions.",
        "Les versions {known} et {candidate} du Kernel appartiennent à deux séries distinctes. Inser ne change pas de série automatiquement. Pour retrouver tes sessions, garde ou réinstalle {known}."
    ))
}

/// Le catalogue ne peut pas réparer une installation plus récente que lui. À relire
/// sous le verrou de publication, y compris pour la réinstallation depuis le diagnostic.
/// Les builds connues sont celle de `current.txt` et celle du paquet de repli du catalogue (le
/// dernier qui a démarré, seule trace quand `current.txt` est perdu ou illisible), sauf si son
/// manifeste le place dans l'autre famille. Un repli tiers n'en dit rien : l'utilisateur a pu
/// le retirer.
fn downgrade_reason(root: &Path, family: Family, candidate: &str) -> Option<String> {
    let fallback = read_fallback(root).and_then(|(kind, name, _)| {
        let hint = beneath(root, &name).ok().and_then(|dir| manifest_hint(&dir));
        let other = matches!(hint, Some(Profile::Proven(found)) if found != family);
        (kind == "catalogue" && !other).then_some(name)
    });
    let known = [current_name(root), fallback];
    if family == Family::Kernel {
        for name in known.iter().flatten() {
            if let Some(reason) = kernel_series_conflict(&name.replacen('_', "+", 1), candidate) {
                return Some(reason);
            }
        }
        // Sans pointeurs, le dossier qui a permis d'identifier le Kernel peut
        // encore prouver sa série, même si le programme ne se vérifie plus.
        if !known.iter().flatten().any(|name| package_folder(name)) {
            let entries = match fs::read_dir(root) {
                Ok(entries) => entries,
                Err(_) => return Some(doubt(root)),
            };
            for entry in entries {
                let Ok(entry) = entry else { return Some(doubt(root)) };
                let name = entry.file_name().to_string_lossy().into_owned();
                if package_folder(&name) && manifest_hint(&entry.path()) == Some(Profile::Proven(Family::Kernel)) {
                    if let Some(reason) = kernel_series_conflict(&name.replacen('_', "+", 1), candidate) {
                        return Some(reason);
                    }
                }
            }
        }
    }
    let damaged = known
        .into_iter()
        .flatten()
        .map(|name| name.replacen('_', "+", 1))
        .filter(|known| newer(known, candidate))
        .reduce(|a, b| if newer(&b, &a) { b } else { a })?;
    Some(repair_refused(family, &tr_format!(
        "{candidate} is older than the damaged {damaged}", "{candidate} est plus ancien que {damaged}, abîmé"
    )))
}

/// `current.txt` perdu, illisible ou désignant un paquet abîmé : le paquet de repli de
/// `family`, celui qui a démarré en dernier sur ces données, vérifié par l'empreinte de son
/// manifeste, reprend sa place sans réseau. Un repli tiers ne revient pas : l'utilisateur
/// a pu le retirer.
fn restore_fallback(root: &Path, family: Family) -> Option<Installed> {
    let _lock = InstallLock::take(root).ok()?;
    let (kind, name, manifest) = read_fallback(root)?;
    if kind != "catalogue" {
        return None;
    }
    // Une autre instance a pu réparer entre-temps.
    if let Some(current) = installed(root) {
        return (Family::of(current.rpc_protocol) == family).then_some(current);
    }
    let dir = beneath(root, &name).ok()?;
    without_links(root, &dir).ok()?;
    let mut package = verified(&dir, "installé", Some(&manifest)).ok()?;
    if Family::of(package.rpc_protocol) != family {
        return None;
    }
    if family == Family::Kernel && current_name(root)
        .and_then(|name| kernel_series_conflict(&name.replacen('_', "+", 1), &package.build)).is_some()
    {
        return None;
    }
    let restored = tr_format!(
        "The selected {} package was damaged or missing. Inser restored {} {}, the last one that started.",
        "le paquet {} choisi était abîmé ou absent : Inser a repris {} {}, le dernier qui a démarré.",
        family.label(), package.name, package.build
    );
    // Sans pointeur réécrit, le paquet sert quand même : la réparation sera retentée.
    if let Err(error) = write_pointer(root, CURRENT, &format!("{name}\n{manifest}\n")) {
        log_line(root, &tr_format!("[inser] Could not rewrite {CURRENT}: {error}", "[inser] {CURRENT} non réécrit : {error}"));
    }
    log_line(root, &format!("[inser] {restored}"));
    package.warning = Some(restored);
    Some(package)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    format: u32,
    id: String,
    #[serde(default)]
    name: Option<String>,
    version: String,
    target: String,
    rpc_protocol: u64,
    launch: Launch,
    files: std::collections::BTreeMap<String, Pinned>,
}

#[derive(Debug, Deserialize)]
struct Launch {
    protocol: u32,
    program: String,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct Pinned {
    sha256: String,
    /// Le fichier se lance : son droit d'exécution est posé à l'installation (Unix).
    #[serde(default)]
    executable: bool,
}

/// Un paquet vérifié, prêt à lancer.
#[derive(Debug, Clone)]
pub struct Installed {
    /// L'identifiant du paquet : `termorcharness` (ou `codeharness`, installé avant le
    /// renommage), ou celui d'un paquet tiers.
    pub id: String,
    /// Son nom affiché (`name` du manifeste, sinon son identifiant).
    pub name: String,
    /// La build (`0.2.3+abcdef0`), telle que le daemon la répondra à `server_version`.
    pub build: String,
    /// Protocole annoncé dans le manifeste vérifié.
    pub rpc_protocol: u64,
    pub program: PathBuf,
    pub args: Vec<String>,
    /// D'où il vient : `local` (variable de développement), `installé`, `catalogue`, `épinglé`, `tiers`.
    pub source: &'static str,
    /// Pourquoi le catalogue n'a pas pu servir, quand un paquet déjà installé a pris le relais.
    pub warning: Option<String>,
    /// Le SHA-256 de son `harness.json`, gardé dans `current.txt` à l'installation.
    pub manifest: String,
    /// Le dossier du paquet.
    pub dir: PathBuf,
    /// Le daemon Bash épinglé par un paquet RPC 4 ([`BASH_PROGRAM`]), vérifié ; `None` : le
    /// paquet n'offre que Kernel.
    pub bash: Option<PathBuf>,
}

/// Le paquet de `dir`, chaque fichier listé vérifié par son SHA-256 ; avec `manifest`,
/// `harness.json` doit en plus avoir cette empreinte (celle relevée à l'installation).
fn verified(
    dir: &Path,
    source: &'static str,
    manifest_sha: Option<&str>,
) -> Result<Installed, String> {
    let path = dir.join("harness.json");
    without_links(dir, &path)?;
    let size = fs::metadata(&path)
        .map_err(|e| format!("{} : {e}", path.display()))?
        .len();
    if size > MANIFEST_LIMIT {
        return Err(tr("harness.json is too large", "harness.json trop grand").into());
    }
    let bytes = fs::read(&path).map_err(|e| e.to_string())?;
    let digest = sha256_of_bytes(&bytes);
    if manifest_sha.is_some_and(|expected| expected != digest) {
        return Err(tr("harness.json has changed since installation", "harness.json a changé depuis son installation").into());
    }
    let text =
        String::from_utf8(bytes).map_err(|_| tr("harness.json is not UTF-8", "harness.json n'est pas en UTF-8").to_owned())?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|e| tr_format!("Could not read harness.json: {e}", "harness.json illisible : {e}"))?;
    if manifest.rpc_protocol > ORCHARNESS_RPC {
        return Err(newer_protocol(manifest.rpc_protocol));
    }
    // Un paquet choisi à la main (installé comme tiers, ou désigné par la variable de
    // développement) peut être un autre harness ; celui du catalogue signé est termorcharness.
    // Un paquet déjà installé (`installé`) peut encore venir de l'ancien catalogue codeharness :
    // le refuser empêcherait ces machines de démarrer hors ligne. Ce qui s'installe maintenant
    // depuis le catalogue (`catalogue`) doit être termorcharness.
    let third_party = source == THIRD_PARTY || source == "local";
    let kernel = manifest.id == ORCHARNESS_ID && manifest.rpc_protocol == ORCHARNESS_RPC;
    let known_id = if third_party {
        package_id(&manifest.id)
    } else if source == PINNED {
        kernel
    } else {
        manifest.id == CATALOG_ID || (source == "installé" && (manifest.id == LEGACY_CATALOG_ID || kernel))
    };
    if manifest.format != 1 || !known_id || manifest.launch.protocol != 1 {
        return Err(tr("harness.json: unknown package format", "harness.json : format de paquet inconnu").into());
    }
    if third_party && !build_name(&manifest.version) {
        return Err(tr("harness.json: invalid package version", "harness.json : version de paquet illisible").into());
    }
    if manifest.target != TARGET {
        return Err(tr_format!("Package built for {}, expected {TARGET}", "paquet pour {}, pas pour {TARGET}",
            manifest.target
        ));
    }
    let compatible = kernel || CATALOG_PROTOCOLS.contains(&manifest.rpc_protocol)
        || (third_party && manifest.rpc_protocol == ORCHARNESS_RPC);
    if !compatible {
        return Err(tr_format!("Unsupported RPC protocol {}", "protocole RPC {} non pris en charge",
            manifest.rpc_protocol
        ));
    }
    // Les deux daemons donnent priorité à --data sur le profil choisi par Inser.
    if manifest.launch.args.iter().any(|arg| arg == "--data" || arg.starts_with("--data=")) {
        let variable = if manifest.rpc_protocol == ORCHARNESS_RPC { super::KERNEL_DATA } else { "TERMORCHARNESS_DATA" };
        return Err(tr_format!(
            "harness.json: remove --data from the package arguments. Set {variable} when starting Inser to choose the data folder.",
            "harness.json : retirez --data des arguments du paquet. Pour choisir le dossier de données, définissez {variable} au lancement d'Inser."
        ));
    }
    if !manifest.files.contains_key(&manifest.launch.program) {
        return Err(tr("The package executable is not pinned", "le programme du paquet n'est pas épinglé").into());
    }
    for (relative, pinned) in &manifest.files {
        let file = beneath(dir, relative)?;
        without_links(dir, &file)?;
        if sha256_of(&file)? != pinned.sha256.to_ascii_lowercase() {
            return Err(tr_format!("{relative} does not match its checksum", "{relative} ne correspond pas à son empreinte"));
        }
    }
    // inser parle au daemon sur ses flux standard. Un paquet fait pour une fenêtre qui le
    // joint par un socket (macOS, Linux) ne porte pas l'argument : inser l'ajoute.
    let mut args = manifest.launch.args;
    if !args.iter().any(|arg| arg == STDIO_ARG) {
        args.push(STDIO_ARG.to_owned());
    }
    // Bash parle RPC 4 : un paquet d'un autre protocole qui porterait ce fichier ne l'offre pas.
    let bash = (manifest.rpc_protocol == ORCHARNESS_RPC && manifest.files.contains_key(BASH_PROGRAM))
        .then(|| beneath(dir, BASH_PROGRAM))
        .transpose()?;
    Ok(Installed {
        name: manifest.name.filter(|name| !name.trim().is_empty()).unwrap_or_else(|| manifest.id.clone()),
        id: manifest.id,
        build: manifest.version,
        rpc_protocol: manifest.rpc_protocol,
        program: beneath(dir, &manifest.launch.program)?,
        args,
        source: if kernel && source == "installé" { PINNED } else { source },
        warning: None,
        manifest: digest,
        dir: dir.to_path_buf(),
        bash,
    })
}

/// Le protocole que le programme du paquet répond à `--rpc-protocol`, en `limit`
/// au plus. Le programme tourne dans un dossier jetable, qui est aussi son profil : même s'il
/// ignorait l'argument, il ne toucherait ni au profil d'inser ni à celui d'orcli. Au-delà du
/// délai, il est arrêté (son groupe aussi sous macOS) et récolté ; une sortie bruyante est lue
/// et jetée, elle ne le bloque pas.
fn answered_protocol(program: &Path, limit: std::time::Duration) -> Result<u64, String> {
    let scratch = std::env::temp_dir().join(format!("inser-rpc-protocol-{}", unique()));
    // Ne jamais réutiliser (puis effacer) un ancien répertoire du même PID.
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&scratch).map_err(|e| format!("{} : {e}", scratch.display()))?;
    let answered = run_protocol_probe(program, &scratch, limit);
    let _ = fs::remove_dir_all(&scratch);
    answered
}

fn run_protocol_probe(program: &Path, scratch: &Path, limit: std::time::Duration) -> Result<u64, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let name = program.file_name().map_or_else(|| program.display().to_string(), |n| n.to_string_lossy().into_owned());
    // Le répertoire de travail change même si INSER_HARNESS_PACKAGE était relatif.
    let absolute = std::path::absolute(program).map_err(|e| format!("{name} : {e}"))?;
    let mut command = Command::new(absolute);
    command
        .arg(PROTOCOL_ARG)
        .current_dir(scratch)
        .env(super::KERNEL_DATA, scratch)
        .env(super::BASH_DATA, scratch)
        .env("TERMORCHARNESS_DATA", scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().map_err(|e| tr_format!(
        "Could not run {name} {PROTOCOL_ARG} to check its RPC protocol: {e}",
        "impossible de lancer {name} {PROTOCOL_ARG} pour vérifier son protocole RPC : {e}"
    ))?;
    // Chaque flux à part, gardé jusqu'à sa limite puis vidé : le programme n'est jamais bloqué
    // sur un tube plein.
    fn read(mut pipe: impl Read + Send + 'static) -> std::sync::mpsc::Receiver<(String, bool)> {
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut kept = Vec::new();
            let mut chunk = [0u8; 8192];
            let mut complete = true;
            loop {
                match pipe.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        let room = PROTOCOL_OUTPUT_LIMIT.saturating_sub(kept.len());
                        complete &= n <= room;
                        kept.extend_from_slice(&chunk[..n.min(room)]);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        complete = false;
                        break;
                    }
                }
            }
            let _ = sent.send((String::from_utf8_lossy(&kept).into_owned(), complete));
        });
        received
    }
    let stdout = read(child.stdout.take().expect("piped stdout"));
    let stderr = read(child.stderr.take().expect("piped stderr"));
    let stop = |child: &mut std::process::Child| {
        #[cfg(target_os = "macos")]
        // SAFETY : un signal envoyé au groupe que `process_group(0)` a créé pour cet enfant,
        // qui n'est pas encore récolté : son numéro ne peut pas avoir été réattribué.
        unsafe {
            libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    let deadline = std::time::Instant::now() + limit;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            Ok(None) => {
                stop(&mut child);
                return Err(tr_format!(
                    "{name} did not answer {PROTOCOL_ARG} within {} s and was stopped",
                    "{name} n'a pas répondu à {PROTOCOL_ARG} en {} s et a été arrêté",
                    limit.as_secs().max(1)
                ));
            }
            Err(e) => {
                stop(&mut child);
                return Err(tr_format!("{name} {PROTOCOL_ARG}: {e}", "{name} {PROTOCOL_ARG} : {e}"));
            }
        }
    };
    // Un descendant resté en vie peut garder les tubes ouverts : on n'attend pas sa fin.
    let remaining = || deadline.saturating_duration_since(std::time::Instant::now());
    let (output, complete) = stdout.recv_timeout(remaining()).unwrap_or_default();
    let (errors, _) = stderr.recv_timeout(remaining()).unwrap_or_default();
    let said = errors.lines().map(str::trim).find(|line| !line.is_empty()).map(|line| format!(" ({line})")).unwrap_or_default();
    if !status.success() {
        return Err(match status.code() {
            Some(code) => tr_format!(
                "{name} {PROTOCOL_ARG} ended with exit code {code}{said}",
                "{name} {PROTOCOL_ARG} s'est terminé avec le code {code}{said}"
            ),
            None => tr_format!("{name} {PROTOCOL_ARG} was interrupted{said}", "{name} {PROTOCOL_ARG} a été interrompu{said}"),
        });
    }
    output.trim().parse::<u64>().ok().filter(|_| complete).ok_or_else(|| {
        let shown: String = output.trim().chars().take(80).collect();
        tr_format!(
            "{name} gave no readable RPC protocol to {PROTOCOL_ARG} (\"{shown}\")",
            "{name} n'a pas répondu de protocole RPC lisible à {PROTOCOL_ARG} (« {shown} »)"
        )
    })
}

/// Toute nouvelle désignation manuelle est contrôlée, même si le manifeste déclare un
/// ancien protocole. Les paquets historiques déjà installés continuent de passer par
/// `server_version` au démarrage sans nécessiter cette option.
fn confirm_protocol(package: &Installed, limit: std::time::Duration) -> Result<(), String> {
    let (reported, announced) = (answered_protocol(&package.program, limit)?, package.rpc_protocol);
    if reported == announced {
        return Ok(());
    }
    Err(if reported > ORCHARNESS_RPC {
        tr_format!(
            "{}: the package program answers {reported}, its harness.json announces {announced}",
            "{} : le programme du paquet répond {reported}, son harness.json annonce {announced}",
            newer_protocol(reported)
        )
    } else if reported == ORCHARNESS_RPC || CATALOG_PROTOCOLS.contains(&reported) {
        tr_format!(
            "The package program answers RPC protocol {reported}, but its harness.json announces {announced}",
            "le programme du paquet répond le protocole RPC {reported}, mais son harness.json annonce {announced}"
        )
    } else {
        tr_format!(
            "Unsupported RPC protocol {reported}: the package program answers {reported}, its harness.json announces {announced}",
            "protocole RPC {reported} non pris en charge : le programme du paquet répond {reported}, son harness.json annonce {announced}"
        )
    })
}

/// Les entrées du catalogue signé de `channel` qui conviennent à cette machine, la plus récente
/// d'abord ; vide si le canal n'en a aucune, ou pas encore de catalogue publié (404 : le serveur
/// a répondu, rien n'est lu ni installé). Une panne réseau reste une erreur. Avec d'où vient le
/// catalogue lu : l'origine, ou le CDN quand elle n'a pas répondu (DEV-INS-5).
fn read_releases(work: &Path, channel: Channel, source: &Source) -> Result<(Vec<Release>, Freshness), String> {
    let read = crate::catalog::fetch_catalog(work, &channel.catalog_location(), CATALOG_LIMIT, &source.catalog)?;
    let found = match &read.bytes {
        Some(bytes) => parse(bytes, &source.catalog.keys)?,
        None => Vec::new(),
    };
    Ok((found, read.freshness))
}

#[cfg(test)]
fn releases(work: &Path, channel: Channel, source: &Source) -> Result<Vec<Release>, String> {
    read_releases(work, channel, source).map(|(found, _)| found)
}

/// Les deux familles ont des profils distincts. Un changement de canal ne doit jamais
/// migrer les sessions d'une installation historique, ni rétrograder un Kernel existant.
/// Seul un profil sans aucune trace d'installation reçoit le Kernel épinglé d'emblée ; un
/// profil douteux ne reçoit rien.
pub(crate) fn available(root: &Path, channel: Channel, source: &Source, base: &Base) -> Result<Vec<Release>, String> {
    available_read(root, channel, source, base).map(|(found, _)| found)
}

/// [`available`], avec d'où vient ce qui est proposé : l'épingle du Kernel et les profils hors
/// catalogue ne lisent rien ([`Freshness::Origin`]) ; le catalogue historique peut venir du CDN
/// ([`Freshness::Cache`]) : « à jour » n'est alors pas confirmé.
pub(crate) fn available_read(root: &Path, channel: Channel, source: &Source, base: &Base) -> Result<(Vec<Release>, Freshness), String> {
    match base {
        Base::OutOfCatalog | Base::Doubt => Ok((Vec::new(), Freshness::Origin)),
        Base::Kernel(Some(known)) => {
            let Some(pin) = &source.kernel else {
                return Err(tr_format!(
                    "This version of Inser has no Kernel update for {TARGET}. Kernel {known} stays installed.",
                    "Cette version d’Inser ne propose aucune mise à jour du Kernel pour {TARGET}. Le Kernel {known} reste installé."
                ));
            };
            if let Some(reason) = kernel_series_conflict(known, &pin.build) {
                return Err(reason);
            }
            Ok((vec![pin.clone()], Freshness::Origin))
        }
        Base::Kernel(None) => {
            if let Some(reason) = source.kernel.as_ref().and_then(|pin| downgrade_reason(root, Family::Kernel, &pin.build)) {
                return Err(reason);
            }
            Ok((source.kernel.iter().cloned().collect(), Freshness::Origin))
        }
        Base::Fresh if source.kernel.is_some() => Ok((source.kernel.iter().cloned().collect(), Freshness::Origin)),
        Base::Fresh | Base::Installed(_) => read_releases(root, channel, source),
    }
}

/// Les entrées d'un catalogue signé par l'une de `keys` qui conviennent à cette machine.
fn parse<K: AsRef<str>>(bytes: &[u8], keys: &[K]) -> Result<Vec<Release>, String> {
    let catalog = signed_catalog(bytes, keys, CATALOG_ID)?;
    let catalog: Catalog = serde_json::from_str(&catalog).map_err(|e| e.to_string())?;
    if catalog.schema != 1 {
        return Err(tr("Unsupported historical harness catalog format", "format de catalogue historique du harness non pris en charge").into());
    }
    let mut found: Vec<Release> = catalog
        .releases
        .into_iter()
        .filter(|release| {
            release.target == TARGET
                && CATALOG_PROTOCOLS.contains(&release.rpc_protocol)
                && catalog_build(&release.version, &release.build)
                && release.size > 0
                && release.size <= ARCHIVE_LIMIT
                && hex::<32>(&release.sha256).is_some()
                && release.url.starts_with(RELEASES)
        })
        .collect();
    found.sort_by_key(|release| std::cmp::Reverse(numeric(&release.version)));
    Ok(found)
}

/// Où en est une installation depuis le catalogue (la fenêtre en suit l'avancement).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// Lecture du catalogue, pour une première installation ou une réparation ; `kernel` : c'est
    /// le Kernel épinglé qui sera posé (la fenêtre l'annonce), sinon le catalogue historique.
    Checking { kernel: bool },
    /// Octets de l'archive reçus, sur sa taille au catalogue.
    Downloading { received: u64, total: u64 },
    /// Archive reçue : SHA-256, extraction, chaque fichier vérifié.
    Verifying,
}

/// L'archive de `release` téléchargée, vérifiée puis extraite dans `root/<build>`, son manifeste
/// vérifié, et `current.txt` pointé dessus (jamais en arrière). `on` suit l'avancement ; rendre
/// `false` pendant le téléchargement l'arrête.
pub(crate) fn install(
    root: &Path,
    release: &Release,
    source: &Source,
    on: &mut dyn FnMut(Step) -> bool,
) -> Result<Installed, String> {
    let origin = if release.rpc_protocol == ORCHARNESS_RPC {
        if source.kernel.as_ref() != Some(release) || !release.url.starts_with(KERNEL_RELEASES) {
            return Err(tr("Unrecognized Kernel release", "Version du Kernel non reconnue").into());
        }
        // Une réinstallation demandée par le diagnostic peut contourner la
        // recherche de mises à jour. Revérifier sous verrou après le transfert.
        if let Some(chosen) = third_party(root) {
            return chosen;
        }
        if profile(root) == Profile::Proven(Family::Kernel) {
            let refused = match current_name(root).filter(|name| package_folder(name)) {
                Some(name) => kernel_series_conflict(&name.replacen('_', "+", 1), &release.build),
                None => downgrade_reason(root, Family::Kernel, &release.build),
            };
            if let Some(reason) = refused {
                return Err(reason);
            }
        }
        PINNED
    } else {
        "catalogue"
    };
    let name = release.build.replace('+', "_");
    let unique = unique();
    let archive = root.join(format!(".{name}.{unique}.tar.gz.part"));
    let total = release.size;
    on(Step::Downloading { received: 0, total });
    let fetched = source.catalog.get(&release.url, &archive, release.size, 1800, &mut |received| {
        on(Step::Downloading { received: received.min(total), total })
    });
    if let Err(error) = fetched {
        let _ = fs::remove_file(&archive);
        return Err(error.into());
    }
    on(Step::Verifying);
    let staging = root.join(format!(".{name}.{unique}.staging"));
    let extracted = fs::create_dir(&staging)
        .map_err(|e| e.to_string())
        .and_then(|()| checked_extract(&archive, release.size, &release.sha256, &staging, Layout::Package))
        .and_then(|()| mark_executables(&staging));
    let _ = fs::remove_file(&archive);
    let package = extracted.and_then(|()| verified(&staging, origin, None));
    let package = match package {
        Ok(package) if package.build == release.build && package.rpc_protocol == release.rpc_protocol => package,
        Ok(package) if package.rpc_protocol != release.rpc_protocol => {
            let _ = fs::remove_dir_all(&staging);
            return Err(tr("The package uses a different RPC protocol than advertised",
                "Le protocole RPC du paquet diffère de celui annoncé").into());
        }
        Ok(package) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(tr_format!("The package reports {}, the catalog reports {}", "le paquet annonce {}, le catalogue {}",
                package.build, release.build
            ));
        }
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
    };
    // Le paquet épinglé passe le même contrôle qu'un paquet choisi à la main, avant le verrou
    // et toute substitution : un candidat incomplet ou contradictoire n'évince rien.
    if origin == PINNED {
        if let Err(error) = pinned_ready(&package, source, PROTOCOL_LIMIT) {
            let _ = fs::remove_dir_all(&staging);
            return Err(tr_format!(
                "{error}. Nothing was installed: the current harness package stays in place.",
                "{error} : rien n'a été installé, le paquet de harness actuel reste en place."
            ));
        }
    }
    // La publication, une installation à la fois : rien ne change sous elle.
    let _lock = match InstallLock::take(root) {
        Ok(lock) => lock,
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
    };
    // Une autre instance peut avoir installé un paquet pendant le téléchargement.
    if let Some(chosen) = third_party(root) {
        if origin == PINNED {
            let _ = fs::remove_dir_all(&staging);
            return chosen;
        }
    }
    let family = Family::of(release.rpc_protocol);
    match installed(root) {
        Some(current) => {
            if family == Family::Kernel && current.rpc_protocol == ORCHARNESS_RPC {
                if let Some(reason) = kernel_series_conflict(&current.build, &package.build) {
                    let _ = fs::remove_dir_all(&staging);
                    return Err(reason);
                }
            }
            if Family::of(current.rpc_protocol) != family
                || (current.build != package.build && !newer(&package.build, &current.build))
            {
                let _ = fs::remove_dir_all(&staging);
                return Ok(current);
            }
        }
        // Rien d'intact : une installation de l'autre famille, abîmée ou posée entre-temps,
        // garde son profil.
        None => {
            let refused = match profile(root) {
                Profile::Proven(found) if found != family => Some(repair_refused(found, &tr_format!(
                    "Inser will not replace it with {}", "Inser ne le remplace pas par {}", family.label()
                ))),
                Profile::Proven(found) => downgrade_reason(root, found, &package.build),
                Profile::Doubt => Some(doubt(root)),
                _ => None,
            };
            if let Some(refused) = refused {
                let _ = fs::remove_dir_all(&staging);
                return Err(refused);
            }
        }
    }
    let target = root.join(&name);
    // Déjà là, intact et du même manifeste (une autre installation l'a posé, un daemon le fait
    // peut-être tourner) : il reste tel quel.
    let package = match verified(&target, origin, Some(&package.manifest)) {
        Ok(existing) => {
            let _ = fs::remove_dir_all(&staging);
            existing
        }
        Err(_) => {
            let replaced = (|| {
                if target.exists() {
                    fs::remove_dir_all(&target)
                        .map_err(|e| format!("{} : {e}", target.display()))?;
                }
                fs::rename(&staging, &target).map_err(|e| e.to_string())
            })();
            if let Err(error) = replaced {
                let _ = fs::remove_dir_all(&staging);
                return Err(error);
            }
            verified(&target, origin, Some(&package.manifest))?
        }
    };
    write_pointer(root, CURRENT, &format!("{name}\n{}\n", package.manifest))?;
    Ok(package)
}

/// Fichiers et dossiers seulement, chacun sous `into` : un lien ou un chemin qui en sort
/// arrête tout.
#[cfg(test)]
fn extract(archive: &Path, into: &Path) -> Result<(), String> {
    extract_from(File::open(archive).map_err(|e| e.to_string())?, into, Layout::Package)
}

/// Le paquet installé dans `root` d'après `current.txt` (son dossier, puis l'empreinte de son
/// `harness.json` relevée à l'installation), s'il est intact. Un `harness.json` modifié depuis
/// ne vaut rien : le catalogue signé réinstalle le paquet.
fn installed(root: &Path) -> Option<Installed> {
    let text = fs::read_to_string(root.join(CURRENT)).ok()?;
    let mut lines = text.lines().map(str::trim);
    let (name, manifest) = (lines.next()?, lines.next()?);
    hex::<32>(manifest)?;
    let dir = beneath(root, name).ok()?;
    without_links(root, &dir).ok()?;
    verified(&dir, "installé", Some(manifest)).ok()
}

/// Le dossier que `current.txt` désigne, sans vérifier le paquet (rien n'est lancé d'après lui).
pub(crate) fn current_name(root: &Path) -> Option<String> {
    let text = fs::read_to_string(root.join(CURRENT)).ok()?;
    let name = text.lines().next()?.trim();
    beneath(root, name).ok()?;
    Some(name.to_owned())
}

/// Le nom de dossier d'une build : `0.2.4+cd73e55` → `0.2.4_cd73e55`.
fn folder_of(build: &str) -> String {
    build.replace('+', "_")
}

/// La build que `current.txt` désigne quand elle est plus récente que `running` : installée
/// depuis le démarrage du daemon, prise au prochain. Jamais une plus ancienne.
pub fn pending(root: &Path, running: &str) -> Option<String> {
    let name = current_name(root)?;
    let build = name.replacen('_', "+", 1);
    (name != folder_of(running) && newer(&build, running) && root.join(&name).is_dir())
        .then_some(build)
}

/// [`pending`] pour le paquet `running`, de sa famille seulement : un Kernel désigné par
/// `current.txt` n'est jamais la mise à jour d'un paquet termorcharness (ni l'inverse), leurs
/// profils de données sont distincts et aucune préparation ne l'annoncera prêt.
pub(crate) fn pending_in_family(root: &Path, running: &Installed) -> Option<String> {
    let build = pending(root, &running.build)?;
    if running.rpc_protocol == ORCHARNESS_RPC && kernel_series_conflict(&running.build, &build).is_some() {
        return None;
    }
    let dir = beneath(root, &current_name(root)?).ok()?;
    (manifest_hint(&dir) == Some(Profile::Proven(Family::of(running.rpc_protocol)))).then_some(build)
}

/// Retire les versions d'avant : chaque dossier de paquet qui n'est ni celui de `current.txt`,
/// ni `running` (le dossier du daemon qui tourne), ni le paquet de repli. Sous le verrou des
/// installations ; un dossier encore utilisé (un autre inser le fait tourner) ne se renomme pas
/// et reste. Le renommage d'abord : un dossier n'est jamais à moitié supprimé sous son vrai nom.
/// Sans paquet tiers désigné, les dossiers tiers restés d'une mise à jour qui l'a remplacé
/// partent aussi (sauf le repli).
pub fn prune(root: &Path, running: Option<&Path>) {
    let Ok(_lock) = InstallLock::take(root) else {
        return;
    };
    let fallback = read_fallback(root).map(|(_, name, _)| name);
    let keep: Vec<std::ffi::OsString> = [
        current_name(root).map(Into::into),
        running.and_then(|d| d.file_name()).map(ToOwned::to_owned),
        fallback.clone().map(Into::into),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !third_party_active(root) {
        clear_third_party_folders(root, fallback.as_deref());
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        let package = text
            .split_once('_')
            .is_some_and(|(version, revision)| numeric(version).is_some() && revision.len() == 7);
        let leftover = text.starts_with(".trash-");
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if !is_dir || !(package || leftover) || keep.contains(&name) {
            continue;
        }
        let trash = if leftover {
            entry.path()
        } else {
            let trash = root.join(format!(".trash-{}", unique()));
            if fs::rename(entry.path(), &trash).is_err() {
                continue;
            }
            trash
        };
        let _ = fs::remove_dir_all(trash);
    }
}

/// Un identifiant de paquet : minuscules, chiffres et tirets, 64 caractères au plus. Il entre
/// dans un nom de dossier.
fn package_id(id: &str) -> bool {
    let simple = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|b| simple(b) || b == b'-')
        && id.bytes().next().is_some_and(simple)
}

/// Une build qui entre dans un nom de dossier : `0.2.4+f4c280f`, `0.2.4+f4c280f.dirty.20261205T010203Z`.
fn build_name(build: &str) -> bool {
    !build.is_empty()
        && build.len() <= 96
        && build.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
        && build.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
}

/// Pose le droit d'exécution des fichiers que le manifeste de `dir` dit `executable` (Unix).
/// L'extraction n'écrit que des contenus : sans cela, le programme d'un paquet ne se lance
/// pas. La vérification (`verified`) vient ensuite ; ici rien n'est encore cru.
fn mark_executables(dir: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("harness.json");
        let oversized = fs::metadata(&path).map_err(|e| format!("{} : {e}", path.display()))?.len() > MANIFEST_LIMIT;
        if oversized {
            return Err(tr("harness.json is too large", "harness.json trop grand").into());
        }
        let text = fs::read_to_string(&path).map_err(|e| tr_format!("Could not read harness.json: {e}", "harness.json illisible : {e}"))?;
        let manifest: Manifest = serde_json::from_str(&text).map_err(|e| tr_format!("Could not read harness.json: {e}", "harness.json illisible : {e}"))?;
        for (relative, pinned) in &manifest.files {
            let file = beneath(dir, relative)?;
            without_links(dir, &file)?;
            let mode = if pinned.executable { 0o755 } else { 0o644 };
            fs::set_permissions(&file, fs::Permissions::from_mode(mode)).map_err(|e| format!("{relative} : {e}"))?;
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Copie dans `into` le paquet du dossier `from` : son `harness.json` et les fichiers qu'il
/// liste, rien d'autre, sans suivre aucun lien.
fn copy_package(from: &Path, into: &Path) -> Result<(), String> {
    let manifest_path = from.join("harness.json");
    let size = fs::symlink_metadata(&manifest_path)
        .map_err(|_| tr_format!(
            "{} is missing harness.json and cannot be used as a package",
            "{} n'est pas un paquet : harness.json absent", from.display()))?
        .len();
    without_links(from, &manifest_path)?;
    if size > MANIFEST_LIMIT {
        return Err(tr("harness.json is too large", "harness.json trop grand").into());
    }
    let text = fs::read_to_string(&manifest_path).map_err(|e| tr_format!("Could not read harness.json: {e}", "harness.json illisible : {e}"))?;
    let manifest: Manifest = serde_json::from_str(&text).map_err(|e| tr_format!("Could not read harness.json: {e}", "harness.json illisible : {e}"))?;
    let mut total = 0;
    for relative in manifest.files.keys().map(String::as_str).chain(["harness.json"]) {
        let source = beneath(from, relative)?;
        without_links(from, &source)?;
        let meta = fs::metadata(&source).map_err(|e| format!("{relative} : {e}"))?;
        total += meta.len();
        if !meta.is_file() || total > ARCHIVE_LIMIT {
            return Err(tr_format!("{relative}: package file rejected", "{relative} : fichier de paquet refusé"));
        }
        let target = beneath(into, relative)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::copy(&source, &target).map_err(|e| format!("{relative} : {e}"))?;
    }
    Ok(())
}

/// Le dossier d'un paquet tiers : `tiers-termorcharness-0.2.4_f4c280f`.
fn third_party_folder(package: &Installed) -> String {
    format!("{THIRD_PARTY_PREFIX}{}-{}", package.id, folder_of(&package.build))
}

/// Le paquet tiers que `tiers.txt` désigne : `None` s'il n'y en a pas, son erreur s'il ne se
/// vérifie plus (fichier modifié, dossier retiré). Une erreur ne rend jamais la main au
/// catalogue : l'utilisateur a choisi ce paquet, c'est à lui de le réinstaller ou de le retirer.
fn third_party(root: &Path) -> Option<Result<Installed, String>> {
    let path = root.join(THIRD_PARTY_FILE);
    // Un `tiers.txt` présent sous une forme ou une autre (lien, même cassé ; dossier ; fichier
    // illisible) reste un choix de l'utilisateur : jamais un profil vierge.
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(Err(tr_format!("Could not read tiers.txt: {e}", "Impossible de lire tiers.txt : {e}"))),
    };
    let found = if meta.file_type().is_symlink() {
        Err(tr("tiers.txt is a link", "tiers.txt est un lien").to_owned())
    } else {
        match fs::read_to_string(&path) {
            Err(e) => Err(tr_format!("Could not read tiers.txt: {e}", "Impossible de lire tiers.txt : {e}")),
            Ok(text) => (|| {
                let mut lines = text.lines().map(str::trim);
                let (name, manifest) = (lines.next()?, lines.next()?);
                hex::<32>(manifest)?;
                name.starts_with(THIRD_PARTY_PREFIX).then_some(())?;
                let dir = beneath(root, name).ok()?;
                without_links(root, &dir).ok()?;
                Some(verified(&dir, THIRD_PARTY, Some(manifest)))
            })()
            .unwrap_or_else(|| Err(tr("Could not read tiers.txt", "tiers.txt est illisible").to_owned())),
        }
    };
    Some(found.map_err(|error| {
        tr_format!(
            "Could not verify the manually installed package ({error}). Reinstall or remove it in Settings › Application",
            "le paquet installé à la main ne se vérifie plus ({error}) : réinstalle-le ou retire-le dans Réglages › Application"
        )
    }))
}

/// Un paquet tiers est désigné (qu'il se vérifie encore ou non) : le catalogue reste de côté.
pub fn third_party_active(root: &Path) -> bool {
    fs::symlink_metadata(root.join(THIRD_PARTY_FILE)).is_ok()
}

/// Les dossiers de paquets tiers autres que `keep`, retirés au mieux : celui qu'un daemon fait
/// encore tourner sous Windows ne se renomme pas et reste jusqu'à la prochaine installation.
fn clear_third_party_folders(root: &Path, keep: Option<&str>) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if !is_dir || !name.starts_with(THIRD_PARTY_PREFIX) || keep == Some(name.as_str()) {
            continue;
        }
        let trash = root.join(format!(".trash-{}", unique()));
        if fs::rename(entry.path(), &trash).is_ok() {
            let _ = fs::remove_dir_all(trash);
        }
    }
}

/// Installe le paquet tiers de `source` (une archive `.tar.gz`, ou un dossier de paquet) et en
/// fait le paquet d'inser : vérifié comme un paquet du catalogue (format, cible de la machine,
/// protocole RPC, chaque fichier par son SHA-256), à la signature près. Chaque paquet
/// doit en plus répondre son protocole à `--rpc-protocol` ([`confirm_protocol`]) avant que rien
/// ne soit remplacé ni désigné. Le daemon qui tourne garde le sien ; le prochain démarrage du
/// harness prend celui-ci.
pub fn install_third_party(root: &Path, source: &Path) -> Result<Installed, String> {
    install_third_party_within(root, source, PROTOCOL_LIMIT)
}

fn install_third_party_within(root: &Path, source: &Path, limit: std::time::Duration) -> Result<Installed, String> {
    fs::create_dir_all(root).map_err(|e| format!("{} : {e}", root.display()))?;
    let meta = fs::metadata(source).map_err(|e| format!("{} : {e}", source.display()))?;
    let staging = root.join(format!(".tiers.{}.staging", unique()));
    fs::create_dir(&staging).map_err(|e| e.to_string())?;
    let staged = (|| {
        if meta.is_dir() {
            copy_package(source, &staging)?;
        } else if meta.len() > ARCHIVE_LIMIT {
            return Err(tr("Archive too large for a harness package", "archive trop grande pour un paquet de harness").to_owned());
        } else {
            let file = File::open(source).map_err(|e| format!("{} : {e}", source.display()))?;
            extract_from(file, &staging, Layout::Package)
                .map_err(|e| tr_format!(
                    "{} is not a package archive (.tar.gz): {e}",
                    "{} n'est pas une archive de paquet (.tar.gz) : {e}", source.display()))?;
        }
        mark_executables(&staging)?;
        let package = verified(&staging, THIRD_PARTY, None)?;
        // Le programme vérifié, avant toute substitution (même de la même build) : un paquet
        // dont le programme contredit son manifeste ne remplace jamais le paquet actif.
        confirm_protocol(&package, limit).map_err(|e| tr_format!(
            "{e}. Nothing was installed: the current harness package stays in place.",
            "{e} : rien n'a été installé, le paquet de harness actuel reste en place."
        ))?;
        Ok(package)
    })();
    let package = match staged {
        Ok(package) => package,
        Err(error) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
    };
    let published = (|| {
        let _lock = InstallLock::take(root)?;
        if let Some(Ok(current)) = third_party(root) {
            if current.manifest == package.manifest {
                return Ok(current);
            }
        }
        // Deux manifestes distincts peuvent annoncer la même build. Ne jamais déplacer
        // le dossier encore désigné : une interruption avant l'écriture atomique de
        // tiers.txt doit laisser l'ancien paquet utilisable au prochain lancement.
        let mut name = third_party_folder(&package);
        let mut target = beneath(root, &name)?;
        if fs::symlink_metadata(&target).is_ok() {
            name = format!("{name}-{}", unique());
            target = beneath(root, &name)?;
            if fs::symlink_metadata(&target).is_ok() {
                return Err(tr("Package folder already exists", "Le dossier du paquet existe déjà").to_owned());
            }
        }
        fs::rename(&staging, &target).map_err(|e| format!("{} : {e}", target.display()))?;
        let installed = verified(&target, THIRD_PARTY, Some(&package.manifest)).and_then(|installed| {
            write_pointer(root, THIRD_PARTY_FILE, &format!("{name}\n{}\n", installed.manifest))?;
            Ok(installed)
        }).inspect_err(|_| {
            let _ = fs::remove_dir_all(&target);
        })?;
        clear_third_party_folders(root, Some(&name));
        Ok(installed)
    })();
    let _ = fs::remove_dir_all(&staging);
    published
}

/// Retire le paquet tiers : le prochain démarrage du harness reprend le paquet du catalogue.
/// Ses données (sessions, journal) sont ailleurs et restent. Sans paquet tiers, rien à faire.
pub fn remove_third_party(root: &Path) -> Result<(), String> {
    let _lock = InstallLock::take(root)?;
    // L'utilisateur retire aussi le repli manuel. Un repli du catalogue reste en place.
    // Faire ceci d'abord : en cas d'interruption le choix manuel reste encore actif.
    if read_fallback(root).is_some_and(|(kind, name, _)| kind == THIRD_PARTY && name.starts_with(THIRD_PARTY_PREFIX)) {
        fs::remove_file(root.join(FALLBACK)).map_err(|e| format!("{FALLBACK} : {e}"))?;
    }
    match fs::remove_file(root.join(THIRD_PARTY_FILE)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{THIRD_PARTY_FILE} : {e}")),
    }
    clear_third_party_folders(root, None);
    Ok(())
}

/// Le paquet à lancer, sans attendre le réseau quand c'est possible : celui de
/// `INSER_HARNESS_PACKAGE`, sinon le paquet tiers, sinon celui déjà installé (le catalogue est
/// relu à part), sinon la version la plus récente du catalogue de `channel`, installée
/// maintenant (`on` en suit l'avancement). Catalogue injoignable : [`NO_PACKAGE`] ; aucune
/// version du canal pour cette machine, ou canal sans catalogue publié (404) : [`NO_RELEASE`].
pub(crate) fn ensure_with(
    root: &Path,
    channel: Channel,
    source: &Source,
    on: &mut dyn FnMut(Step) -> bool,
) -> Result<Installed, String> {
    if let Some(dir) = local_dir() {
        return local_package(&dir, PROTOCOL_LIMIT);
    }
    if bundled() {
        let installed = bundled_package()?;
        confirm_protocol(&installed, PROTOCOL_LIMIT)?;
        return Ok(installed);
    }
    fs::create_dir_all(root).map_err(|e| format!("{} : {e}", root.display()))?;
    if let Some(third_party) = third_party(root) {
        return third_party;
    }
    if let Some(current) = installed(root) {
        return Ok(current);
    }
    // Rien d'intact n'est désigné : première installation (ou téléchargement interrompu avant
    // la bascule), réparation d'une famille prouvée, ou doute.
    let repair = match profile(root) {
        Profile::Fresh => None,
        Profile::Proven(family) => Some(family),
        Profile::Doubt => {
            let refused = doubt(root);
            log_line(root, &format!("[inser] {refused}"));
            return Err(refused);
        }
    };
    if let Some(restored) = repair.and_then(|family| restore_fallback(root, family)) {
        return Ok(restored);
    }
    if let Err(reason) = crate::policy::updates() {
        let refused = tr_format!(
            "{reason} Orcharness is not installed: add its package from a folder in Settings › Application.",
            "{reason} Orcharness n’est pas installé : ajoute son paquet depuis un dossier dans Réglages › Application."
        );
        log_line(root, &format!("[inser] {refused}"));
        return Err(refused);
    }
    let base = repair.map_or(Base::Fresh, Family::base);
    let target = match (&base, &source.kernel) {
        (Base::Kernel(_), _) | (Base::Fresh, Some(_)) => Family::Kernel,
        _ => Family::Legacy,
    };
    on(Step::Checking { kernel: target == Family::Kernel && source.kernel.is_some() });
    let found = available(root, channel, source, &base).map_err(|e| {
        if target == Family::Kernel {
            log_line(root, &format!("[inser] {e}"));
            return e;
        }
        // La fenêtre dit seulement qu'il manque un paquet, la raison technique va au journal.
        log_line(root, &tr_format!("[inser] Could not reach the historical harness catalog: {e}", "[inser] catalogue historique du harness injoignable : {e}"));
        match repair {
            Some(family) => repair_refused(family, &e),
            None => NO_PACKAGE.to_owned(),
        }
    })?;
    match found.into_iter().next() {
        Some(latest) => {
            // Le Kernel a déjà vérifié la série et la version en lisant l'épingle.
            if let Some(refused) = repair.filter(|family| *family == Family::Legacy)
                .and_then(|family| downgrade_reason(root, family, &latest.build))
            {
                log_line(root, &format!("[inser] {refused}"));
                return Err(refused);
            }
            let installed = install(root, &latest, source, on)
                .inspect_err(|e| log_line(root, &tr_format!(
                    "[inser] Could not install {} {}: {e}", "[inser] installation de {} {} impossible : {e}",
                    target.label(), latest.build
                )))
                .map_err(|e| match repair {
                    // Le profil prouve toujours la même famille : l'échec est celui de la
                    // réparation. Sinon (doute, autre famille apparue), le refus le dit déjà.
                    Some(family) if profile(root) == Profile::Proven(family) => repair_refused(family, &e),
                    _ => e,
                })?;
            // Un paquet tiers choisi pendant le téléchargement passe avant.
            if let Some(chosen) = third_party(root) {
                return chosen;
            }
            Ok(installed)
        }
        None => {
            log_line(root, &match target {
                Family::Kernel => tr_format!(
                    "[inser] No Orcharness Kernel archive is pinned for {TARGET}",
                    "[inser] aucune archive du Kernel Orcharness épinglée pour {TARGET}"
                ),
                Family::Legacy => tr_format!(
                    "[inser] The historical harness catalog ({channel:?}) has no release for {TARGET}",
                    "[inser] le catalogue historique du harness ({channel:?}) ne propose aucune version pour {TARGET}"
                ),
            });
            match repair {
                Some(family) => Err(repair_refused(family, &tr_format!(
                    "no {} release for {TARGET}", "aucune version {} pour {TARGET}", family.label()
                ))),
                None => Err(NO_RELEASE.to_owned()),
            }
        }
    }
}

/// Le paquet de `INSER_HARNESS_PACKAGE` (`dir`) : jamais « installé », il est vérifié, et son
/// programme répond son protocole ([`confirm_protocol`]), avant chaque lancement.
fn local_package(dir: &Path, limit: std::time::Duration) -> Result<Installed, String> {
    let local = verified(dir, "local", None)?;
    confirm_protocol(&local, limit)
        .map_err(|e| tr_format!("{e} ({PACKAGE_ENV}={})", "{e} ({PACKAGE_ENV}={})", dir.display()))?;
    Ok(local)
}

/// Un paquet local désigné autrement que par la variable, contrôlé de même avant un lancement.
pub(super) fn checked_local(dir: &Path) -> Result<Installed, String> {
    let local = inspect_local(dir)?;
    confirm_protocol(&local, PROTOCOL_LIMIT)?;
    Ok(local)
}

/// Le paquet local de `dir`, vérifié sans rien lancer.
pub(super) fn inspect_local(dir: &Path) -> Result<Installed, String> {
    verified(dir, "local", None)
}

/// La build que déclare le `harness.json` de `dir`, sans rien vérifier : de quoi la nommer.
pub(super) fn declared_build(dir: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct Hint {
        version: String,
    }
    let path = dir.join("harness.json");
    if fs::symlink_metadata(&path).ok().filter(|m| m.is_file())?.len() > MANIFEST_LIMIT {
        return None;
    }
    let hint: Hint = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
    build_name(&hint.version).then_some(hint.version)
}

/// [`ensure_with`] sur le catalogue public, canal Stable.
#[cfg(test)]
pub(crate) fn ensure(root: &Path) -> Result<Installed, String> {
    ensure_with(root, Channel::Stable, &Source::default(), &mut |_| true)
}

/// Le paquet que [`ensure`] lancerait, en lecture seule : ni catalogue, ni installation, ni
/// dossier créé (le diagnostic de la fenêtre).
pub fn probe(root: &Path) -> Result<Installed, String> {
    if let Some(dir) = local_dir() {
        return verified(&dir, "local", None);
    }
    if bundled() {
        return bundled_package();
    }
    if let Some(third_party) = third_party(root) {
        return third_party;
    }
    installed(root).ok_or_else(|| match profile(root) {
        Profile::Fresh => tr("No harness package is installed on this computer", "aucun paquet de harness n'est installé sur cette machine").to_owned(),
        Profile::Doubt => doubt(root),
        Profile::Proven(family) => tr_format!(
            "The installed {} package cannot be verified. Retry the installation from Settings › Application.",
            "Le paquet {} installé ne peut pas être vérifié. Réessaie l’installation depuis Réglages › Application.",
            family.label()
        ),
    })
}

/// Une ligne au journal du daemon, à côté des paquets ; un journal inaccessible ne bloque rien.
pub(crate) fn log_line(root: &Path, line: &str) {
    use std::io::Write;
    if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(root.join(super::LOG)) {
        let _ = writeln!(log, "{line}");
    }
}

/// Le dossier de `INSER_HARNESS_PACKAGE`, qui prime sur tout. Le lien de `make dev-harness` est
/// un choix de l'état du harness (`super::dev_link`), soumis aux mêmes contrôles.
pub fn local_dir() -> Option<PathBuf> {
    std::env::var_os(PACKAGE_ENV).map(PathBuf::from)
}

pub(super) fn bundled() -> bool {
    crate::LOCAL_PREVIEW && local_dir().is_none()
}

fn preview_dir(exe: &Path) -> Result<PathBuf, String> {
    crate::app_update::bundle_of(exe)
        .map(|app| app.join("Contents/Resources/orcharness"))
        .ok_or_else(|| tr("Open the local Inser.app bundle.", "Ouvre la copie locale d’Inser.app.").into())
}

/// Une copie incomplète doit être réparée, jamais complétée par un téléchargement
/// implicite d'une ancienne version du catalogue.
fn bundled_package() -> Result<Installed, String> {
    let dir = preview_dir(&std::env::current_exe().map_err(|e| e.to_string())?)?;
    verified_preview(&dir, option_env!("INSER_PREVIEW_MANIFEST_SHA256")).map_err(|e| tr_format!(
        "Cannot verify the bundled Orcharness package. Rebuild the local app. {e}",
        "Le paquet Orcharness intégré est invérifiable. Recompile la copie locale. {e}"
    ))
}

// L'outil de construction vérifie version, protocole, hôtes et composition.
// Épingler ce manifeste exact empêche aussi de substituer un autre paquet valide.
fn verified_preview(dir: &Path, digest: Option<&str>) -> Result<Installed, String> {
    let digest = digest.ok_or_else(|| tr(
        "Missing build receipt. Run packaging/preview-macos.ts.",
        "Empreinte de compilation absente. Lance packaging/preview-macos.ts.",
    ).to_owned())?;
    verified(dir, "local", Some(digest))
}

/// Le catalogue ne remplace ni un paquet explicite ni celui de la préversion.
pub fn local() -> bool {
    crate::LOCAL_PREVIEW || local_dir().is_some()
}

#[test]
fn the_preview_resolves_only_inside_its_own_bundle_even_if_moved() {
    let app = Path::new("other folder/Inser.app");
    assert_eq!(
        preview_dir(&app.join("Contents/MacOS/inser")).unwrap(),
        app.join("Contents/Resources/orcharness")
    );
    assert!(preview_dir(Path::new("target/release/inser")).is_err());
    assert!(preview_dir(Path::new("assets/Contents/MacOS/inser")).is_err());
}


/// Ce que le catalogue peut remplacer.
#[derive(Debug, PartialEq)]
pub(crate) enum Base {
    /// Rien : paquet local (`INSER_HARNESS_PACKAGE`), ou paquet tiers d'un autre harness (ou
    /// qui ne se vérifie plus : c'est à l'utilisateur de le réinstaller ou de le retirer).
    OutOfCatalog,
    /// Un Kernel installé automatiquement suit les versions épinglées dans inser ; `None` : le
    /// Kernel désigné est abîmé ou perdu, à réparer.
    Kernel(Option<String>),
    /// La version installée la plus récente (catalogue, ou paquet tiers `termorcharness`), à
    /// laquelle comparer le catalogue ; `None` : le paquet historique désigné est abîmé ou perdu.
    Installed(Option<String>),
    /// Aucune trace d'installation : le Kernel épinglé quand cette machine en a un.
    Fresh,
    /// Une installation passée de famille inconnue : rien n'est proposé ([`doubt`]).
    Doubt,
}

/// Ce que le catalogue peut remplacer sur cette machine (lu sans réseau).
pub(crate) fn catalog_base(root: &Path) -> Base {
    if local() {
        return Base::OutOfCatalog;
    }
    let current = installed(root);
    if let Some(kernel) = current.as_ref().filter(|p| p.rpc_protocol == ORCHARNESS_RPC) {
        return if third_party_active(root) { Base::OutOfCatalog } else { Base::Kernel(Some(kernel.build.clone())) };
    }
    let current = current.map(|p| p.build);
    match third_party(root) {
        None if current.is_some() => Base::Installed(current),
        None => match profile(root) {
            Profile::Fresh => Base::Fresh,
            Profile::Proven(family) => family.base(),
            Profile::Doubt => Base::Doubt,
        },
        Some(Ok(tiers)) if tiers.id == CATALOG_ID => Base::Installed(Some(match current {
            Some(current) if newer(&current, &tiers.build) => current,
            _ => tiers.build,
        })),
        Some(_) => Base::OutOfCatalog,
    }
}

/// Le paquet tiers n'est plus désigné, son dossier reste (il est peut-être le repli) : une
/// version du catalogue prend sa place au prochain démarrage.
pub(crate) fn detach_third_party(root: &Path) -> Result<(), String> {
    let _lock = InstallLock::take(root)?;
    match fs::remove_file(root.join(THIRD_PARTY_FILE)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("{THIRD_PARTY_FILE} : {e}")),
    }
}

/// Un paquet venu du catalogue (installé avant, ou à ce démarrage).
pub(crate) fn catalogued(source: &str) -> bool {
    matches!(source, "installé" | "catalogue" | PINNED)
}

/// Le paquet de repli : sa sorte (`catalogue` ou `tiers`), son dossier, l'empreinte de son manifeste.
fn read_fallback(root: &Path) -> Option<(String, String, String)> {
    let pointer = root.join(FALLBACK);
    let meta = fs::symlink_metadata(&pointer).ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let text = fs::read_to_string(pointer).ok()?;
    let mut lines = text.lines().map(str::trim);
    let (kind, name, manifest) = (lines.next()?, lines.next()?, lines.next()?);
    if lines.any(|line| !line.is_empty()) || Path::new(name).components().count() != 1 {
        return None;
    }
    hex::<32>(manifest)?;
    beneath(root, name).ok()?;
    matches!(kind, "catalogue" | THIRD_PARTY).then(|| (kind.to_owned(), name.to_owned(), manifest.to_owned()))
}

/// Retient `package` comme paquet de repli : il vient de démarrer et de répondre. Un paquet
/// local n'en est jamais un ; une écriture refusée garde le repli d'avant.
pub(crate) fn remember_fallback(root: &Path, package: &Installed) {
    let kind = match package.source {
        THIRD_PARTY => THIRD_PARTY,
        source if catalogued(source) => "catalogue",
        _ => return,
    };
    let Some(name) = package.dir.file_name().and_then(|n| n.to_str()) else { return };
    let text = format!("{kind}\n{name}\n{}\n", package.manifest);
    if read_fallback(root).is_some_and(|(source, dir, digest)| {
        source == kind && dir == name && digest == package.manifest
    }) {
        return;
    }
    if let Ok(_lock) = InstallLock::take(root) {
        // Le démarrage a pu finir après le retrait ou le remplacement du paquet manuel.
        if kind == THIRD_PARTY && !fs::read_to_string(root.join(THIRD_PARTY_FILE))
            .is_ok_and(|pointer| pointer.lines().map(str::trim).eq([name, package.manifest.as_str()]))
        {
            return;
        }
        let _ = write_pointer(root, FALLBACK, &text);
    }
}

/// `failed`, un paquet du catalogue, n'a pas démarré (ou pas répondu) : le paquet de repli
/// reprend sa place (`current.txt`, ou `tiers.txt` pour un paquet tiers), vérifié. Le seul
/// retour en arrière permis : le repli a tourné sur ces données juste avant.
pub(crate) fn fall_back(root: &Path, failed: &Installed) -> Result<Installed, String> {
    if !catalogued(failed.source) {
        return Err(tr("Only a catalog package can be rolled back", "seul un paquet du catalogue revient au paquet de repli").into());
    }
    let _lock = InstallLock::take(root)?;
    let (kind, name, manifest) = read_fallback(root).ok_or(tr("No fallback package", "aucun paquet de repli"))?;
    if failed.dir.file_name().is_some_and(|failed| failed == name.as_str()) {
        return Err(tr("The fallback package is the one that failed to start", "le paquet de repli est celui qui ne démarre pas").into());
    }
    let (package, pointer) = verified_fallback(root, failed, &kind, &name, &manifest)?;
    write_pointer(root, pointer, &format!("{name}\n{manifest}\n"))?;
    Ok(package)
}

/// Le diagnostic est en lecture seule. La reprise vérifie à nouveau les mêmes
/// éléments sous verrou avant d'écrire le pointeur.
fn verified_fallback(
    root: &Path,
    active: &Installed,
    kind: &str,
    name: &str,
    manifest: &str,
) -> Result<(Installed, &'static str), String> {
    let dir = beneath(root, name)?;
    without_links(root, &dir)?;
    let (source, pointer) = if kind == THIRD_PARTY {
        if !name.starts_with(THIRD_PARTY_PREFIX) {
            return Err(tr("Could not read the fallback package", "paquet de repli illisible").into());
        }
        (THIRD_PARTY, THIRD_PARTY_FILE)
    } else {
        ("installé", CURRENT)
    };
    let package = verified(&dir, source, Some(manifest))?;
    let family = Family::of(active.rpc_protocol);
    if Family::of(package.rpc_protocol) != family {
        return Err(tr_format!(
            "The fallback package would use a different session profile. Reinstall {} to keep using your sessions.",
            "Le paquet de repli utiliserait un autre profil de sessions. Réinstalle {} pour retrouver tes sessions.",
            family.label()
        ));
    }
    if family == Family::Kernel {
        if let Some(reason) = kernel_series_conflict(&active.build, &package.build) {
            return Err(reason);
        }
    }
    Ok((package, pointer))
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Recovery {
    /// Le catalogue ne gère pas le paquet choisi.
    Manual,
    /// Premier démarrage, pas encore de paquet connu.
    Missing,
    /// Le point de reprise est le paquet actuel.
    Current,
    /// Le dossier ou son empreinte ne correspond plus au pointeur.
    Invalid,
    Ready { build: String },
}

/// Réservé à la page Application, jamais au rafraîchissement périodique.
pub(crate) fn recovery(root: &Path, active: &Installed) -> Recovery {
    if active.source == "local" {
        return Recovery::Manual;
    }
    let managed = catalogued(active.source);
    let Some((kind, name, manifest)) = read_fallback(root) else {
        return match fs::symlink_metadata(root.join(FALLBACK)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if managed { Recovery::Missing } else { Recovery::Manual }
            }
            _ => Recovery::Invalid,
        };
    };
    let Ok((package, _)) = verified_fallback(root, active, &kind, &name, &manifest) else {
        return Recovery::Invalid;
    };
    if !managed {
        Recovery::Manual
    } else if active.dir == package.dir {
        Recovery::Current
    } else {
        Recovery::Ready { build: package.build }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_path_stays_beneath_its_folder() {
        let dir = Path::new(r"C:\paquet");
        assert!(beneath(dir, "bin/termorcharnessd.exe").is_ok());
        for refused in ["", "../x", "bin/../../x", r"C:\x", "/x", r"\\srv\x"] {
            assert!(beneath(dir, refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn versions_compare_as_numbers_and_never_go_back() {
        assert!(newer("0.2.10+abcdef0", "0.2.9+1234567"));
        assert!(!newer("0.2.2+abcdef0", "0.2.3+1234567"));
        assert!(!newer("0.2.3+abcdef0", "0.2.3+1234567"));
        assert!(!newer("0.3.0-rc.1+abcdef0", "0.2.3+1234567"));
    }

    #[test]
    fn a_signed_catalog_is_checked_against_the_compiled_key() {
        assert!(PUBLIC_KEYS.iter().all(|key| hex::<32>(key).is_some()));
        let key = hex::<32>(PUBLIC_KEYS[0]).unwrap();
        let catalog = br#"{"schema":1,"releases":[]}"#;
        let forged = [0u8; 64];
        assert!(UnparsedPublicKey::new(&ED25519, key)
            .verify(catalog, &forged)
            .is_err());
    }

    /// Contre une release préparée par `scripts-release.ts` (clé jetable comprise) :
    /// `INSER_RELEASE_DIR=<dossier> INSER_RELEASE_KEY=<hex> cargo test --lib -- --ignored`.
    #[test]
    #[ignore = "demande une release préparée (INSER_RELEASE_DIR, INSER_RELEASE_KEY)"]
    fn a_prepared_release_is_read_extracted_and_verified() {
        let dir = PathBuf::from(std::env::var("INSER_RELEASE_DIR").unwrap());
        let key = std::env::var("INSER_RELEASE_KEY").unwrap();
        let name = ["termorcharness-catalog.json", "termorcharness-catalog-latest.json"]
            .into_iter()
            .find(|name| dir.join(name).exists())
            .unwrap();
        let bytes = fs::read(dir.join(name)).unwrap();
        assert!(
            parse(&bytes, &[&"0".repeat(64)]).is_err(),
            "signé par une autre clé"
        );
        let found = parse(&bytes, &[key.as_str()]).unwrap();
        assert!(parse(&bytes, PUBLIC_KEYS).is_ok() || key != PUBLIC_KEYS[0]);
        let release = &found[0];
        assert_eq!(release.target, TARGET);
        let archive = dir.join(release.url.rsplit('/').next().unwrap());
        assert_eq!(fs::metadata(&archive).unwrap().len(), release.size);
        assert_eq!(sha256_of(&archive).unwrap(), release.sha256);
        let staging = std::env::temp_dir().join(format!("inser-release-{}", std::process::id()));
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging).unwrap();
        extract(&archive, &staging).unwrap();
        let package = verified(&staging, "catalogue", None).unwrap();
        assert_eq!(package.build, release.build);
        assert!(package.program.ends_with("bin/termorcharnessd"));
        let _ = fs::remove_dir_all(&staging);
    }

    /// Le vrai catalogue public, comme au premier lancement d'inser : `cargo test --lib -- --ignored`.
    #[test]
    #[ignore = "réseau : le catalogue publié et son archive"]
    fn the_published_catalog_installs_this_machine_s_package() {
        if std::env::var_os(PACKAGE_ENV).is_some() {
            return;
        }
        let source = Source::default();
        for channel in [Channel::Stable, Channel::Latest] {
            let work = tempfile::tempdir().unwrap();
            let root = work.path();
            let installed = ensure_with(root, channel, &source, &mut |_| true).unwrap();
            if let Some(kernel) = &source.kernel {
                assert_eq!(installed.source, PINNED);
                assert_eq!(installed.build, kernel.build);
                assert_eq!(installed.bash.is_some(), source.kernel_bash);
                assert_eq!(installed.rpc_protocol, ORCHARNESS_RPC);
            } else {
                assert_eq!(installed.source, "catalogue");
            }
            assert!(installed.program.is_file());
            assert_eq!(installed.args, ["--stdio"]);
            let again = ensure_with(root, channel, &source, &mut |_| panic!("retéléchargement")).unwrap();
            assert_eq!(again.build, installed.build);
        }
    }

    #[test]
    fn a_folder_package_is_verified_file_by_file() {
        let dir = std::env::temp_dir().join(format!("inser-paquet-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin/termorcharnessd"), b"programme").unwrap();
        let digest = sha256_of(&dir.join("bin/termorcharnessd")).unwrap();
        let manifest = |sha: &str| {
            format!(
                r#"{{"format":1,"id":"termorcharness","name":"Termorcharness","version":"0.2.3+abcdef0",
                "target":"{TARGET}","launch":{{"protocol":1,"program":"bin/termorcharnessd","args":["--stdio"]}},
                "rpcProtocol":2,"capabilities":[],"components":{{}},
                "files":{{"bin/termorcharnessd":{{"sha256":"{sha}","executable":true}}}}}}"#
            )
        };
        fs::write(dir.join("harness.json"), manifest(&digest)).unwrap();
        let package = verified(&dir, "local", None).unwrap();
        assert_eq!(package.build, "0.2.3+abcdef0");
        assert_eq!(package.args, ["--stdio"]);
        assert!(verified(&dir, "installé", Some(&package.manifest)).is_ok());
        // Un manifeste réécrit (même cohérent) n'est plus celui de l'installation.
        let rewritten = manifest(&digest).replace("--stdio", "--autre");
        fs::write(dir.join("harness.json"), rewritten).unwrap();
        assert!(verified(&dir, "installé", Some(&package.manifest))
            .unwrap_err()
            .contains("has changed"));
        fs::write(dir.join("harness.json"), manifest(&"0".repeat(64))).unwrap();
        assert!(verified(&dir, "local", None)
            .unwrap_err()
            .contains("checksum"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_versions_go_but_the_current_and_the_running_one_stay() {
        let root = std::env::temp_dir().join(format!("inser-menage-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for name in [
            "0.2.2_aaaaaaa",
            "0.2.3_bbbbbbb",
            "0.2.4_ccccccc",
            ".trash-1-0",
            "autre",
        ] {
            fs::create_dir_all(root.join(name).join("bin")).unwrap();
        }
        fs::write(root.join(CURRENT), "0.2.4_ccccccc\n").unwrap();
        // Le daemon tourne sur 0.2.3 ; 0.2.4 l'attend.
        assert_eq!(
            pending(&root, "0.2.3+bbbbbbb").as_deref(),
            Some("0.2.4+ccccccc")
        );
        assert_eq!(pending(&root, "0.2.4+ccccccc"), None);
        // Un daemon plus récent que `current.txt` n'attend rien.
        assert_eq!(pending(&root, "0.2.5+ddddddd"), None);
        prune(&root, Some(&root.join("0.2.3_bbbbbbb")));
        let mut left: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        // Ce qui n'est pas un paquet (« autre ») ne se touche pas.
        assert_eq!(left, ["0.2.3_bbbbbbb", "0.2.4_ccccccc", "autre", CURRENT]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn current_txt_without_its_manifest_digest_is_not_trusted() {
        let root = std::env::temp_dir().join(format!("inser-current-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("0.2.3_abcdef0/bin")).unwrap();
        fs::write(root.join(CURRENT), "0.2.3_abcdef0").unwrap();
        assert!(installed(&root).is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_archive_entry_is_never_written_twice_nor_into_a_stream() {
        assert!(beneath(Path::new(r"C:\paquet"), "bin/x.exe:flux").is_err());
        let dir = std::env::temp_dir().join(format!("inser-archive-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("out")).unwrap();
        let archive = dir.join("a.tar.gz");
        {
            let gz =
                flate2::write::GzEncoder::new(File::create(&archive).unwrap(), Default::default());
            let mut tar = tar::Builder::new(gz);
            for content in [&b"un"[..], &b"deux"[..]] {
                let mut header = tar::Header::new_gnu();
                header.set_size(content.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, "bin/x.exe", content).unwrap();
            }
            tar.into_inner().unwrap().finish().unwrap();
        }
        assert!(extract(&archive, &dir.join("out")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Un paquet tiers jetable dans `dir` : `bin/termorcharnessd` et son manifeste, que
    /// `change` retouche (cible, protocole, identifiant…).
    fn third_party_package(dir: &Path, version: &str, change: impl Fn(String) -> String) {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin/termorcharnessd"), super::testing::manual_program(2, version)).unwrap();
        fs::write(dir.join("LICENSE"), b"licence").unwrap();
        fs::write(dir.join("hors-manifeste.txt"), b"jamais copie").unwrap();
        let manifest = format!(
            r#"{{"format":1,"id":"termorcharness","name":"Termorcharness","version":"{version}",
            "target":"{TARGET}","launch":{{"protocol":1,"program":"bin/termorcharnessd"}},
            "rpcProtocol":2,"capabilities":["factory-reset"],"components":{{}},
            "files":{{"bin/termorcharnessd":{{"sha256":"{}","executable":true}},
            "LICENSE":{{"sha256":"{}","executable":false}}}}}}"#,
            sha256_of(&dir.join("bin/termorcharnessd")).unwrap(),
            sha256_of(&dir.join("LICENSE")).unwrap(),
        );
        fs::write(dir.join("harness.json"), change(manifest)).unwrap();
    }

    /// L'archive du paquet de `dir`, comme `scripts-package.ts --archive` la fait.
    fn archive_of(dir: &Path, archive: &Path) {
        let gz = flate2::write::GzEncoder::new(File::create(archive).unwrap(), Default::default());
        let mut tar = tar::Builder::new(gz);
        for name in ["harness.json", "bin/termorcharnessd", "LICENSE"] {
            tar.append_path_with_name(dir.join(name), name).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn a_third_party_package_installs_from_a_folder_or_an_archive_and_replaces_the_catalog() {
        if std::env::var_os(PACKAGE_ENV).is_some() {
            return;
        }
        let work = tempfile::tempdir().unwrap();
        let (root, source) = (work.path().join("paquets"), work.path().join("source"));
        // Sans paquet tiers, rien n'est désigné.
        assert!(third_party(&root).is_none());
        assert!(!third_party_active(&root));

        third_party_package(&source, "0.2.4+f4c280f", |m| m);
        let installed = install_third_party(&root, &source).unwrap();
        assert_eq!(
            (installed.source, installed.id.as_str(), installed.name.as_str(), installed.build.as_str()),
            (THIRD_PARTY, "termorcharness", "Termorcharness", "0.2.4+f4c280f")
        );
        // Le manifeste d'un paquet macOS ne dit pas `--stdio` : inser l'ajoute.
        assert_eq!(installed.args, ["--stdio"]);
        assert_eq!(installed.dir, root.join("tiers-termorcharness-0.2.4_f4c280f"));
        assert!(installed.program.is_file());
        // Seuls les fichiers du manifeste sont copiés.
        assert!(!installed.dir.join("hors-manifeste.txt").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&installed.program), 0o755);
            assert_eq!(mode(&installed.dir.join("LICENSE")), 0o644);
        }
        // Il est le paquet d'inser, sans réseau ; termorcharness, le catalogue le compare à sa
        // dernière version.
        assert!(third_party_active(&root));
        assert_eq!(ensure(&root).unwrap().dir, installed.dir);
        assert_eq!(probe(&root).unwrap().build, "0.2.4+f4c280f");
        assert_eq!(catalog_base(&root), Base::Installed(Some("0.2.4+f4c280f".into())));
        // Le nettoyage des versions du catalogue ne le prend pas pour l'une d'elles.
        prune(&root, None);
        assert!(installed.program.is_file());

        // Une autre version, depuis son archive : elle prend la place, l'ancienne s'en va.
        third_party_package(&source, "0.2.5+0a1b2c3", |m| m);
        let archive = work.path().join("termorcharness.tar.gz");
        archive_of(&source, &archive);
        let newer = install_third_party(&root, &archive).unwrap();
        assert_eq!(newer.build, "0.2.5+0a1b2c3");
        assert_eq!(ensure(&root).unwrap().dir, newer.dir);
        assert!(!installed.dir.exists());
        // Réinstaller le même paquet le garde tel quel.
        assert_eq!(install_third_party(&root, &archive).unwrap().manifest, newer.manifest);

        // Retiré : plus rien de tiers, et le retirer deux fois ne casse rien.
        remove_third_party(&root).unwrap();
        remove_third_party(&root).unwrap();
        assert!(third_party(&root).is_none());
        assert!(!newer.dir.exists());
        assert!(probe(&root).unwrap_err().contains("No harness package is installed"));
    }

    #[test]
    fn le_manifeste_ne_peut_pas_imposer_le_profil_rpc_2_ou_4() {
        let work = tempfile::tempdir().unwrap();
        let source = work.path().join("source");
        for args in [r#"["--data","/profil"]"#, r#"["--data=/profil"]"#] {
            for protocol in [2, 4] {
                third_party_package(&source, "0.4.7+c0ef106", |m| {
                    m.replace(r#""rpcProtocol":2"#, &format!(r#""rpcProtocol":{protocol}"#))
                        .replace(r#""launch":{"#, &format!(r#""launch":{{"args":{args},"#))
                });
                let error = verified(&source, "local", None).unwrap_err();
                let expected = if protocol == 4 { "ORCHARNESS_KERNEL_DATA" } else { "TERMORCHARNESS_DATA" };
                assert!(error.contains("--data") && error.contains(expected), "{error}");
            }
        }
    }

    // L'installation lance le programme (`--rpc-protocol`) : un script `sh` ici.
    #[cfg(unix)]
    #[test]
    fn orcharness_rpc_4_is_verified_and_stays_outside_the_legacy_catalog() {
        let work = tempfile::tempdir().unwrap();
        let (root, source) = (work.path().join("paquets"), work.path().join("source"));
        // Son programme répond 4 à `--rpc-protocol` ; son manifeste ne dit pas `--stdio`.
        super::testing::orcharness_package(&source, "0.4.7+c0ef106", "kernel", None);
        let manifest = fs::read_to_string(source.join("harness.json")).unwrap().replace(r#","args":["--stdio"]"#, "");
        fs::write(source.join("harness.json"), manifest).unwrap();
        let local = verified(&source, "local", None).unwrap();
        assert_eq!(local.rpc_protocol, 4);
        assert_eq!(local.args, ["--stdio"]);
        assert!(verified(&source, "catalogue", None).is_err());
        let installed = install_third_party(&root, &source).unwrap();
        assert_eq!(installed.id, "orcharness");
        assert_eq!(catalog_base(&root), Base::OutOfCatalog);
        fs::write(installed.program, b"modifie").unwrap();
        assert!(third_party(&root).unwrap().unwrap_err().contains("checksum"));
    }

    #[cfg(unix)]
    #[test]
    fn a_package_offers_bash_only_when_it_pins_the_bash_daemon() {
        use super::testing::orcharness_package;
        let work = tempfile::tempdir().unwrap();
        let (root, source) = (work.path().join("paquets"), work.path().join("source"));
        // Kernel seul : pas de Bash, même si un fichier du même nom traîne hors du manifeste.
        orcharness_package(&source, "0.5.5+abcdef0", "kernel", None);
        assert_eq!(verified(&source, "local", None).unwrap().bash, None);
        fs::write(source.join(BASH_PROGRAM), b"hors manifeste").unwrap();
        assert_eq!(verified(&source, "local", None).unwrap().bash, None);
        // Épinglé : offert, copié avec le paquet et rendu exécutable à l'installation.
        orcharness_package(&source, "0.5.5+abcdef0", "kernel", Some("bash"));
        let local = verified(&source, "local", None).unwrap();
        assert_eq!(local.bash.as_deref(), Some(source.join(BASH_PROGRAM).as_path()));
        assert_eq!(local.program, source.join("bin/orcharness-kerneld"));
        let installed = install_third_party(&root, &source).unwrap();
        let bash = installed.bash.clone().unwrap();
        assert!(bash.starts_with(&installed.dir) && bash.is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&bash).unwrap().permissions().mode() & 0o777, 0o755);
        }
        assert_eq!(probe(&root).unwrap().bash, Some(bash.clone()));
        // Un binaire Bash altéré après l'installation : le paquet entier ne se vérifie plus.
        fs::write(&bash, b"modifie").unwrap();
        let error = third_party(&root).unwrap().unwrap_err();
        assert!(error.contains(BASH_PROGRAM) && error.contains("checksum"), "{error}");
        // Un paquet d'un autre protocole qui épinglerait ce fichier ne l'offre pas.
        orcharness_package(&source, "0.5.5+abcdef0", "kernel", Some("bash"));
        let manifest = fs::read_to_string(source.join("harness.json")).unwrap().replace(r#""rpcProtocol":4"#, r#""rpcProtocol":2"#);
        fs::write(source.join("harness.json"), manifest).unwrap();
        assert_eq!(verified(&source, "local", None).unwrap().bash, None);
    }

    #[test]
    fn a_third_party_package_that_does_not_fit_is_refused_and_leaves_nothing() {
        let work = tempfile::tempdir().unwrap();
        let (root, source) = (work.path().join("paquets"), work.path().join("source"));
        let refused = |change: &dyn Fn(String) -> String| {
            third_party_package(&source, "0.2.4+f4c280f", change);
            let error = install_third_party(&root, &source).unwrap_err();
            // Rien n'est désigné, aucun dossier de travail ne reste.
            assert!(!third_party_active(&root), "{error}");
            let left: Vec<_> = fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name()).collect();
            assert!(left.is_empty(), "{left:?}");
            error
        };
        assert!(refused(&|m| m.replace(TARGET, "riscv64-unknown-none")).contains("riscv64-unknown-none"));
        assert!(refused(&|m| m.replace(r#""rpcProtocol":2"#, r#""rpcProtocol":3"#)).contains("RPC protocol 3"));
        assert!(refused(&|m| m.replace(r#""id":"termorcharness""#, r#""id":"../ailleurs""#)).contains("unknown package format"));
        assert!(refused(&|m| m.replace("0.2.4+f4c280f", "0.2.4 f4c280f")).contains("version"));
        assert!(refused(&|m| m.replace(r#""program":"bin/termorcharnessd""#, r#""program":"bin/absent""#)).contains("not pinned"));
        // Un fichier qui ne correspond plus à son empreinte.
        third_party_package(&source, "0.2.4+f4c280f", |m| m);
        fs::write(source.join("bin/termorcharnessd"), b"autre programme").unwrap();
        assert!(install_third_party(&root, &source).unwrap_err().contains("checksum"));
        // Ni un dossier sans manifeste, ni un fichier qui n'est pas une archive.
        assert!(install_third_party(&root, work.path()).unwrap_err().contains("missing harness.json"));
        let text = work.path().join("notes.txt");
        fs::write(&text, b"pas une archive").unwrap();
        assert!(install_third_party(&root, &text).unwrap_err().contains("is not a package archive"));
        assert!(install_third_party(&root, &work.path().join("absent")).is_err());
    }

    #[test]
    fn a_third_party_package_altered_after_its_install_never_falls_back_to_the_catalog() {
        if std::env::var_os(PACKAGE_ENV).is_some() {
            return;
        }
        let work = tempfile::tempdir().unwrap();
        let (root, source) = (work.path().join("paquets"), work.path().join("source"));
        third_party_package(&source, "0.2.4+f4c280f", |m| m);
        let installed = install_third_party(&root, &source).unwrap();
        fs::write(&installed.program, b"programme remplace").unwrap();
        // Ni lancé, ni remplacé en silence par le catalogue (qui demanderait le réseau).
        let error = ensure(&root).unwrap_err();
        assert!(error.contains("Could not verify") && error.contains("checksum"), "{error}");
        assert!(probe(&root).unwrap_err().contains("Could not verify"));
        assert_eq!(catalog_base(&root), Base::OutOfCatalog);
        // Un `tiers.txt` qui sort du dossier des paquets n'est pas suivi.
        fs::write(root.join(THIRD_PARTY_FILE), format!("../source\n{}\n", installed.manifest)).unwrap();
        assert!(ensure(&root).unwrap_err().contains("Could not read tiers.txt"));
        // Réinstaller répare.
        third_party_package(&source, "0.2.4+f4c280f", |m| m);
        install_third_party(&root, &source).unwrap();
        assert_eq!(ensure(&root).unwrap().build, "0.2.4+f4c280f");
    }

    #[test]
    fn the_catalog_accepts_termorcharness_and_keeps_an_installed_codeharness() {
        let work = tempfile::tempdir().unwrap();
        let codeharness = |m: String| m.replace(r#""id":"termorcharness""#, r#""id":"codeharness""#);
        // Du catalogue, termorcharness en protocole 2 est reconnu, installé ou à installer.
        third_party_package(work.path(), "0.2.4+f4c280f", |m| m);
        assert_eq!(verified(work.path(), "catalogue", None).unwrap().id, "termorcharness");
        assert_eq!(verified(work.path(), "installé", None).unwrap().id, "termorcharness");
        // Le protocole 1 aussi ; un protocole qu'inser ne parle pas, non.
        third_party_package(work.path(), "0.2.4+f4c280f", |m| m.replace(r#""rpcProtocol":2"#, r#""rpcProtocol":1"#));
        assert!(verified(work.path(), "catalogue", None).is_ok());
        third_party_package(work.path(), "0.2.4+f4c280f", |m| m.replace(r#""rpcProtocol":2"#, r#""rpcProtocol":3"#));
        assert!(verified(work.path(), "catalogue", None).unwrap_err().contains("RPC protocol 3"));
        // Un codeharness déjà installé depuis l'ancien catalogue démarre encore, en protocole 1
        // comme les anciens paquets ; le catalogue n'en installe plus.
        third_party_package(work.path(), "0.2.3+abcdef0", |m| codeharness(m).replace(r#""rpcProtocol":2"#, r#""rpcProtocol":1"#));
        assert_eq!(verified(work.path(), "installé", None).unwrap().id, "codeharness");
        assert!(verified(work.path(), "catalogue", None).unwrap_err().contains("unknown package format"));
        // Un identifiant inconnu n'est reconnu ni du catalogue, ni comme paquet installé.
        let other = |m: String| m.replace(r#""id":"termorcharness""#, r#""id":"autre-harness""#);
        third_party_package(work.path(), "0.2.4+f4c280f", other);
        assert!(verified(work.path(), "catalogue", None).unwrap_err().contains("unknown package format"));
        assert!(verified(work.path(), "installé", None).unwrap_err().contains("unknown package format"));
        // La variable de développement désigne ce qu'elle veut, un autre harness compris.
        assert_eq!(verified(work.path(), "local", None).unwrap().id, "autre-harness");
    }

    /// Revue du 15 décembre (DEV-INS-12) : A, bon, est le paquet tiers actif ; B annonce RPC 4
    /// dans son manifeste mais son programme répond 2 à `--rpc-protocol`. B est refusé avant
    /// toute bascule : `tiers.txt` et le dossier de A restent tels quels.
    #[cfg(unix)]
    #[test]
    fn a_package_whose_program_answers_another_protocol_never_replaces_the_active_one() {
        use super::testing::{orcharness_package, protocol_answer};
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        let (a, b) = (work.path().join("a"), work.path().join("b"));
        orcharness_package(&a, "0.6.1+aaaaaaa", &protocol_answer("4"), None);
        let first = install_third_party(&root, &a).unwrap();
        let pointer = fs::read(root.join(THIRD_PARTY_FILE)).unwrap();
        orcharness_package(&b, "0.6.2+bbbbbbb", &protocol_answer("2"), None);
        let error = install_third_party(&root, &b).unwrap_err();
        assert!(error.contains("RPC protocol 2") && error.contains("announces 4"), "{error}");
        assert_eq!(fs::read(root.join(THIRD_PARTY_FILE)).unwrap(), pointer);
        let active = third_party(&root).unwrap().unwrap();
        assert_eq!((active.build.as_str(), active.manifest.as_str()), ("0.6.1+aaaaaaa", first.manifest.as_str()));
        let mut left: Vec<String> = fs::read_dir(&root).unwrap().flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["tiers-orcharness-0.6.1_aaaaaaa", THIRD_PARTY_FILE]);
    }
}

/// Le contrôle `--rpc-protocol` d'un paquet Orcharness avant qu'il ne soit désigné (DEV-INS-12).
/// Les programmes sont des scripts `sh` : Unix seulement.
#[cfg(all(test, unix))]
mod protocol_tests {
    use super::testing::*;
    use super::*;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// `script`, exécutable, dans `dir`.
    fn program(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(dir).unwrap();
        let path = dir.join("orcharness-kerneld");
        fs::write(&path, script).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Le processus `pid` n'existe plus (arrêté et récolté).
    fn gone(pid: &str) -> bool {
        !std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    /// Les entrées de `root`, triées.
    fn entries(root: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(root).unwrap().flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Un script qui laisse une trace s'il est lancé : rien ne doit l'avoir lancé.
    fn tracing(marker: &Path) -> String {
        format!("#!/bin/sh\nprintf '%s' \"$*\" > '{}'\nexit 9\n", marker.display())
    }

    /// Le paquet A, bon, installé comme paquet tiers actif : `(paquet, tiers.txt)`.
    fn active(root: &Path, work: &Path) -> (Installed, Vec<u8>) {
        let a = work.join("a");
        orcharness_package(&a, "0.6.1+aaaaaaa", "a", None);
        let first = install_third_party(root, &a).unwrap();
        (first, fs::read(root.join(THIRD_PARTY_FILE)).unwrap())
    }

    /// A reste le paquet désigné, intact, et rien d'autre ne traîne.
    fn still_active(root: &Path, first: &Installed, pointer: &[u8]) {
        assert_eq!(fs::read(root.join(THIRD_PARTY_FILE)).unwrap(), pointer);
        let chosen = third_party(root).unwrap().unwrap();
        assert_eq!((chosen.dir.as_path(), chosen.manifest.as_str()), (first.dir.as_path(), first.manifest.as_str()));
        assert_eq!(entries(root), ["tiers-orcharness-0.6.1_aaaaaaa", THIRD_PARTY_FILE]);
    }

    #[test]
    fn the_program_answers_in_a_throwaway_folder_that_is_its_profile() {
        let work = tempfile::tempdir().unwrap();
        let seen = work.path().join("vu");
        let script = format!(
            "#!/bin/sh\n[ \"$1\" = --rpc-protocol ] || exit 9\n{{ pwd -P; printf '%s\\n' \"$ORCHARNESS_KERNEL_DATA\"; }} > '{}'\nprintf x > \"$ORCHARNESS_KERNEL_DATA/trace\"\nprintf ' 4 \\n'\n",
            seen.display()
        );
        let p = program(work.path(), &script);
        assert_eq!(answered_protocol(&p, crate::test_wait::PATIENCE), Ok(4));
        let text = fs::read_to_string(&seen).unwrap();
        let (cwd, data) = (Path::new(text.lines().next().unwrap()), Path::new(text.lines().nth(1).unwrap()));
        // Ni le profil d'inser ni celui d'orcli : un dossier jetable, retiré une fois la réponse lue.
        assert!(data.file_name().unwrap().to_string_lossy().starts_with("inser-rpc-protocol-"), "{text}");
        assert_eq!(cwd.file_name(), data.file_name());
        assert!(!data.exists(), "{text}");
    }

    #[test]
    fn a_silent_program_is_stopped_and_reaped_within_the_limit() {
        let work = tempfile::tempdir().unwrap();
        let (pid, child) = (work.path().join("pid"), work.path().join("enfant"));
        let script = format!(
            "#!/bin/sh\nsleep 30 &\nprintf '%s' $! > '{}'\nprintf '%s' $$ > '{}'\nwait\n",
            child.display(), pid.display()
        );
        let p = program(work.path(), &script);
        // Sur une machine chargée, laisser au shell le temps de démarrer ses deux
        // processus. Le programme attendrait 30 s si la borne ne fonctionnait pas.
        let started = Instant::now();
        let error = answered_protocol(&p, Duration::from_secs(4)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(12), "{:?}", started.elapsed());
        assert!(error.contains("did not answer --rpc-protocol within 4 s and was stopped"), "{error}");
        assert!(gone(&fs::read_to_string(&pid).unwrap()), "le programme est récolté");
        // Sous macOS, son groupe aussi : rien ne lui survit.
        #[cfg(target_os = "macos")]
        assert!(gone(&fs::read_to_string(&child).unwrap()), "son enfant est arrêté");
    }

    #[test]
    fn a_valid_prefix_cannot_authorize_an_incomplete_protocol_response() {
        let work = tempfile::tempdir().unwrap();
        let p = program(work.path(), "#!/bin/sh\nprintf 4; printf '%5000s' x; printf 2\n");
        assert!(answered_protocol(&p, Duration::from_secs(2)).is_err());
    }

    #[test]
    fn the_active_directory_is_not_reused_for_another_manifest() {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        let (first, _) = active(&root, work.path());
        let next = work.path().join("b");
        orcharness_package(&next, "0.6.1+aaaaaaa", "other", None);
        let installed = install_third_party(&root, &next).unwrap();
        assert_ne!(installed.dir, first.dir);
        assert_eq!(third_party(&root).unwrap().unwrap().manifest, installed.manifest);
        assert_eq!(install_third_party(&root, &next).unwrap().dir, installed.dir);
    }

    #[test]
    fn a_noisy_program_never_blocks_the_check() {
        let work = tempfile::tempdir().unwrap();
        // Sans fin, sur l'un ou l'autre flux : arrêté au délai, jamais bloqué sur un tube plein.
        for (i, script) in ["#!/bin/sh\nexec yes bruit\n", "#!/bin/sh\nexec yes bruit >&2\n"].into_iter().enumerate() {
            let p = program(&work.path().join(i.to_string()), script);
            let started = Instant::now();
            let error = answered_protocol(&p, Duration::from_secs(1)).unwrap_err();
            assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
            assert!(error.contains("within 1 s"), "{error}");
        }
        // Des mégaoctets puis la fin : lus et jetés, refusés tout de suite comme illisibles.
        let flood = program(
            &work.path().join("flot"),
            "#!/bin/sh\nhead -c 3000000 /dev/zero | tr '\\0' x\nhead -c 3000000 /dev/zero | tr '\\0' y >&2\nexit 0\n",
        );
        let started = Instant::now();
        let error = answered_protocol(&flood, Duration::from_secs(30)).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(15), "{:?}", started.elapsed());
        assert!(error.contains("gave no readable RPC protocol"), "{}", &error[..200.min(error.len())]);
        assert!(error.len() < 400, "{}", error.len());
    }

    #[test]
    fn a_refusing_or_missing_program_says_why_in_both_languages() {
        let work = tempfile::tempdir().unwrap();
        let refusing = program(work.path(), "#!/bin/sh\necho 'error: unexpected argument --rpc-protocol' >&2\nexit 2\n");
        let error = answered_protocol(&refusing, crate::test_wait::PATIENCE).unwrap_err();
        assert!(error.contains("ended with exit code 2") && error.contains("unexpected argument"), "{error}");
        let missing = answered_protocol(&work.path().join("absent"), crate::test_wait::PATIENCE).unwrap_err();
        assert!(missing.starts_with("Could not run absent --rpc-protocol"), "{missing}");
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let error = answered_protocol(&refusing, crate::test_wait::PATIENCE).unwrap_err();
            assert!(error.contains("s'est terminé avec le code 2"), "{error}");
            let silent = program(&work.path().join("muet"), "#!/bin/sh\nexec sleep 30\n");
            let error = answered_protocol(&silent, Duration::from_secs(1)).unwrap_err();
            assert!(error.contains("n'a pas répondu à --rpc-protocol en 1 s et a été arrêté"), "{error}");
        });
    }

    #[test]
    fn rpc_3_is_refused_whether_announced_or_answered() {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        let source = work.path().join("source");
        let marker = work.path().join("lance");
        // Annoncé par le manifeste (termorch-kernel 0.3.0) : refusé sans rien lancer.
        orcharness_package(&source, "0.3.0+abcdef0", &tracing(&marker), None);
        let manifest = fs::read_to_string(source.join("harness.json")).unwrap().replace(r#""rpcProtocol":4"#, r#""rpcProtocol":3"#);
        fs::write(source.join("harness.json"), manifest).unwrap();
        assert!(install_third_party(&root, &source).unwrap_err().contains("Unsupported RPC protocol 3"));
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let error = install_third_party(&root, &source).unwrap_err();
            assert!(error.contains("protocole RPC 3 non pris en charge"), "{error}");
        });
        assert!(!marker.exists());
        // Répondu par un programme dont le manifeste annonce 4 : refusé, les deux valeurs dites.
        orcharness_package(&source, "0.6.2+bbbbbbb", &protocol_answer("3"), None);
        let error = install_third_party(&root, &source).unwrap_err();
        assert!(error.starts_with("Unsupported RPC protocol 3: the package program answers 3, its harness.json announces 4"), "{error}");
        assert!(error.contains("current harness package stays in place"), "{error}");
        crate::i18n::with_language(crate::i18n::Language::French, || {
            let error = install_third_party(&root, &source).unwrap_err();
            assert!(error.starts_with("protocole RPC 3 non pris en charge : le programme du paquet répond 3, son harness.json annonce 4"), "{error}");
            assert!(error.contains("le paquet de harness actuel reste en place"), "{error}");
        });
        assert!(!third_party_active(&root));
        assert!(entries(&root).is_empty(), "{:?}", entries(&root));
    }

    #[test]
    fn every_contradicting_candidate_leaves_the_active_package_then_a_good_one_still_installs() {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        let (first, pointer) = active(&root, work.path());
        let b = work.path().join("b");
        let refused = |build: &str, kernel: &str, limit: Duration| {
            orcharness_package(&b, build, kernel, None);
            let error = install_third_party_within(&root, &b, limit).unwrap_err();
            still_active(&root, &first, &pointer);
            error
        };
        // Même build que A, même dossier de destination : rien n'est substitué.
        let same = refused("0.6.1+aaaaaaa", &protocol_answer("2"), crate::test_wait::PATIENCE);
        assert!(same.contains("answers RPC protocol 2") && same.contains("announces 4"), "{same}");
        assert!(refused("0.6.2+bbbbbbb", &protocol_answer("quatre"), crate::test_wait::PATIENCE).contains("no readable RPC protocol"));
        // (Ces programmes citent l'argument : la fixture ne leur ajoute pas de réponse.)
        assert!(refused("0.6.2+bbbbbbb", "#!/bin/sh\n# --rpc-protocol inconnu\nexit 4\n", crate::test_wait::PATIENCE).contains("exit code 4"));
        // Interrompu au délai : arrêté, refusé, rien de désigné.
        let started = Instant::now();
        assert!(refused("0.6.2+bbbbbbb", "#!/bin/sh\n# --rpc-protocol ignoré\nexec sleep 30\n", Duration::from_secs(1)).contains("within 1 s"));
        assert!(started.elapsed() < Duration::from_secs(5));
        // Reprise : un bon paquet s'installe ensuite normalement.
        orcharness_package(&b, "0.6.3+ccccccc", "c", None);
        let next = install_third_party(&root, &b).unwrap();
        assert_eq!(third_party(&root).unwrap().unwrap().manifest, next.manifest);
        // Réinstaller le même paquet, déjà vérifié, le garde tel quel.
        assert_eq!(install_third_party(&root, &b).unwrap().manifest, next.manifest);
    }

    #[test]
    fn broken_candidates_are_refused_with_their_reason_before_anything_runs() {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        let (first, pointer) = active(&root, work.path());
        let (b, marker) = (work.path().join("b"), work.path().join("lance"));
        let candidate = || {
            orcharness_package(&b, "0.6.2+bbbbbbb", &tracing(&marker), None);
        };
        let refused = |from: &Path| {
            let error = install_third_party(&root, from).unwrap_err();
            still_active(&root, &first, &pointer);
            assert!(!marker.exists(), "lancé : {error}");
            error
        };
        // Archive tronquée.
        candidate();
        let archive = work.path().join("b.tar.gz");
        let gz = flate2::write::GzEncoder::new(File::create(&archive).unwrap(), Default::default());
        let mut tar = tar::Builder::new(gz);
        for name in ["harness.json", "bin/orcharness-kerneld"] {
            tar.append_path_with_name(b.join(name), name).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
        let bytes = fs::read(&archive).unwrap();
        fs::write(&archive, &bytes[..bytes.len() / 2]).unwrap();
        assert!(refused(&archive).contains("is not a package archive"));
        // Un fichier qui ne correspond pas à son empreinte.
        candidate();
        fs::write(b.join("bin/orcharness-kerneld"), "#!/bin/sh\nprintf '4\\n'\n").unwrap();
        assert!(refused(&b).contains("does not match its checksum"));
        // Une cible d'une autre machine.
        candidate();
        let manifest = fs::read_to_string(b.join("harness.json")).unwrap().replace(TARGET, "riscv64-unknown-none");
        fs::write(b.join("harness.json"), manifest).unwrap();
        assert!(refused(&b).contains("riscv64-unknown-none"));
        // Le programme absent.
        candidate();
        fs::remove_file(b.join("bin/orcharness-kerneld")).unwrap();
        assert!(refused(&b).contains("orcharness-kerneld"));
    }

    #[test]
    fn a_failed_publication_of_the_same_build_puts_the_previous_folder_back() {
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        let (first, _) = active(&root, work.path());
        // Le pointeur ne peut plus s'écrire (un dossier non vide à sa place).
        fs::remove_file(root.join(THIRD_PARTY_FILE)).unwrap();
        fs::create_dir_all(root.join(THIRD_PARTY_FILE).join("bloque")).unwrap();
        let b = work.path().join("b");
        orcharness_package(&b, "0.6.1+aaaaaaa", "autre contenu", None);
        assert!(install_third_party(&root, &b).is_err());
        // A est revenu sous son nom, intact ; ni B, ni dossier de travail ne restent.
        assert!(verified(&first.dir, THIRD_PARTY, Some(&first.manifest)).is_ok());
        assert_eq!(entries(&root), ["tiers-orcharness-0.6.1_aaaaaaa", THIRD_PARTY_FILE]);
        // Reprise : le pointeur réparé, B s'installe.
        fs::remove_dir_all(root.join(THIRD_PARTY_FILE)).unwrap();
        let second = install_third_party(&root, &b).unwrap();
        assert_ne!(second.manifest, first.manifest);
        assert_eq!(third_party(&root).unwrap().unwrap().manifest, second.manifest);
    }

    #[test]
    fn a_new_rpc_2_package_must_also_answer_its_protocol() {
        let work = tempfile::tempdir().unwrap();
        let (root, source) = (work.path().join("paquets"), work.path().join("source"));
        let (first, pointer) = active(&root, work.path());
        package(&source, "0.2.23+25599fd", protocol_answer("4"));
        for error in [
            install_third_party(&root, &source).unwrap_err(),
            local_package(&source, crate::test_wait::PATIENCE).unwrap_err(),
        ] {
            assert!(error.contains("RPC protocol 4") && error.contains("announces 2"), "{error}");
        }
        still_active(&root, &first, &pointer);
        package(&source, "0.2.23+25599fd", protocol_answer("2"));
        assert_eq!(install_third_party(&root, &source).unwrap().rpc_protocol, 2);
        assert_eq!(local_package(&source, crate::test_wait::PATIENCE).unwrap().rpc_protocol, 2);
    }

    #[test]
    fn legacy_manifest_cannot_override_the_data_folder() {
        let work = tempfile::tempdir().unwrap();
        let (root, source) = (work.path().join("paquets"), work.path().join("source"));
        let (first, pointer) = active(&root, work.path());
        let marker = work.path().join("lance");
        package(&source, "0.2.23+25599fd", tracing(&marker));
        let path = source.join("harness.json");
        let text = fs::read_to_string(&path).unwrap().replace(r#""protocol":1"#, r#""protocol":1,"args":["--data","/tmp/ailleurs"]"#);
        fs::write(&path, text).unwrap();
        let error = install_third_party(&root, &source).unwrap_err();
        assert!(error.contains("--data") && error.contains("TERMORCHARNESS_DATA"), "{error}");
        still_active(&root, &first, &pointer);
        assert!(!marker.exists());
    }

    #[test]
    fn a_local_orcharness_package_answers_its_protocol_before_each_launch() {
        let work = tempfile::tempdir().unwrap();
        let dir = work.path().join("local");
        orcharness_package(&dir, "0.6.1+aaaaaaa", "kernel", None);
        let local = local_package(&dir, crate::test_wait::PATIENCE).unwrap();
        assert_eq!((local.source, local.rpc_protocol, local.id.as_str()), ("local", 4, "orcharness"));
        orcharness_package(&dir, "0.6.1+aaaaaaa", &protocol_answer("2"), None);
        let error = local_package(&dir, crate::test_wait::PATIENCE).unwrap_err();
        assert!(error.contains("answers RPC protocol 2") && error.contains("announces 4"), "{error}");
        assert!(error.contains(&format!("{PACKAGE_ENV}={}", dir.display())), "{error}");
        let manifest = fs::read_to_string(dir.join("harness.json")).unwrap().replace(r#""rpcProtocol":4"#, r#""rpcProtocol":3"#);
        fs::write(dir.join("harness.json"), manifest).unwrap();
        assert!(local_package(&dir, crate::test_wait::PATIENCE).unwrap_err().contains("Unsupported RPC protocol 3"));
    }

    #[test]
    fn an_installed_termorcharness_keeps_starting_offline_and_stays_the_fallback() {
        let fake = Arc::new(Fake::default());
        *fake.offline.lock().unwrap() = true;
        let source = source(&fake);
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("paquets");
        fs::create_dir_all(&root).unwrap();
        install_current(&root, "0.2.4+aaaaaaa", "ancien");
        let legacy = installed(&root).unwrap();
        remember_fallback(&root, &legacy);
        let (current, fallback) = (fs::read(root.join(CURRENT)).unwrap(), fs::read(root.join(FALLBACK)).unwrap());
        let offline = || ensure_with(&root, Channel::Stable, &source, &mut |_| panic!("réseau"));
        // Un Orcharness contradictoire est refusé : rien ne change pour termorcharness.
        let b = work.path().join("b");
        orcharness_package(&b, "0.6.2+bbbbbbb", &protocol_answer("2"), None);
        assert!(install_third_party(&root, &b).is_err());
        assert_eq!((fs::read(root.join(CURRENT)).unwrap(), fs::read(root.join(FALLBACK)).unwrap()), (current.clone(), fallback.clone()));
        let started = offline().unwrap();
        assert_eq!((started.build.as_str(), started.source, started.rpc_protocol), ("0.2.4+aaaaaaa", "installé", 2));
        // Un Orcharness valide prend la main, hors canal et sans erreur (critère 5, en attendant l'US du canal).
        orcharness_package(&b, "0.6.2+bbbbbbb", "kernel", None);
        let tiers = install_third_party(&root, &b).unwrap();
        assert_eq!(offline().unwrap().dir, tiers.dir);
        assert_eq!(catalog_base(&root), Base::OutOfCatalog);
        assert_eq!(available(&root, Channel::Stable, &source, &catalog_base(&root)), Ok(Vec::new()));
        // Retiré : le termorcharness installé reprend hors ligne, toujours le repli.
        remove_third_party(&root).unwrap();
        assert_eq!(offline().unwrap().manifest, legacy.manifest);
        assert_eq!((fs::read(root.join(CURRENT)).unwrap(), fs::read(root.join(FALLBACK)).unwrap()), (current, fallback));
        assert!(fake.asked().is_empty());
    }
}

/// Outils des tests du paquet et de la mise à jour : un catalogue signé par une clé de test, un
/// faux réseau, des paquets dont le programme est un script.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    pub use crate::catalog::testing::*;

    pub fn source(fake: &std::sync::Arc<Fake>) -> Source {
        Source { catalog: crate::catalog::testing::source(fake), kernel: None, kernel_bash: false }
    }

    /// L'épingle de test du Kernel `build` : l'archive d'un paquet Orcharness de cette machine
    /// (`kernel` : le corps de son programme ; `bash` : Bash épinglé à côté), servie par `fake`
    /// à l'URL qu'aurait sa release publique.
    pub fn kernel_pin(fake: &std::sync::Arc<Fake>, build: &str, kernel: &str, bash: Option<&str>) -> Release {
        let dir = tempfile::tempdir().unwrap();
        orcharness_package(dir.path(), build, kernel, bash);
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), Default::default()));
        for path in ["harness.json", "bin/orcharness-kerneld"].into_iter().chain(bash.map(|_| BASH_PROGRAM)) {
            tar.append_path_with_name(dir.path().join(path), path).unwrap();
        }
        let bytes = tar.into_inner().unwrap().finish().unwrap();
        let version = build.split('+').next().unwrap();
        let pin = Release {
            version: version.into(), build: build.into(), target: TARGET.into(), rpc_protocol: ORCHARNESS_RPC,
            url: format!("{KERNEL_RELEASES}v{version}/orcharness-kernel-{TARGET}.tar.gz"), size: bytes.len() as u64,
            sha256: sha256_of_bytes(&bytes), notes: Vec::new(), published_at: None,
        };
        fake.serve(&pin.url, bytes);
        pin
    }

    /// La source d'une version d'inser qui épingle `pin` ; `bash` : le paquet doit fournir Bash.
    pub fn pinned(fake: &std::sync::Arc<Fake>, pin: &Release, bash: bool) -> Source {
        Source { kernel: Some(pin.clone()), kernel_bash: bash, ..source(fake) }
    }

    /// Une source dont le Kernel épinglé (0.6.1) est une archive de test servie par `fake`.
    pub fn kernel_fixture(fake: &std::sync::Arc<Fake>) -> (Source, Release) {
        let pin = kernel_pin(fake, "0.6.1+7ce6881", "kernel", None);
        (pinned(fake, &pin, false), pin)
    }

    /// Un catalogue (schéma 1) de ces entrées.
    pub fn catalog(entries: Vec<serde_json::Value>) -> String {
        serde_json::json!({ "schema": 1, "releases": entries }).to_string()
    }

    /// L'entrée de `build` pour cette machine, son archive servie à son URL ; `extra` ajoute des
    /// champs (notes, date).
    pub fn entry(build: &str, archive: &[u8], extra: serde_json::Value) -> (serde_json::Value, String) {
        let version = build.split('+').next().unwrap();
        let url = format!("{RELEASES}v{version}/termorcharness-{TARGET}.tar.gz");
        let mut entry = serde_json::json!({
            "version": version, "build": build, "target": TARGET, "rpcProtocol": 2,
            "size": archive.len(), "sha256": sha256_of_bytes(archive), "url": url,
        });
        if let (Some(entry), Some(extra)) = (entry.as_object_mut(), extra.as_object()) {
            entry.extend(extra.clone());
        }
        (entry, url)
    }

    /// Un programme qui répond à chaque appel par `build` (sur ses flux standard).
    pub fn answering(build: &str) -> String {
        r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  printf '{"id":%s,"result":"BUILD"}\n' "$id"
done
"#
        .replace("BUILD", build)
    }

    /// Un programme Orcharness qui répond `answer` à `--rpc-protocol`, et sinon s'arrête : de
    /// quoi éprouver le contrôle d'avant l'installation sans démarrer de daemon.
    pub fn protocol_answer(answer: &str) -> String {
        format!("#!/bin/sh\n[ \"$1\" = \"--rpc-protocol\" ] && {{ printf '%s\\n' '{answer}'; exit 0; }}\nexit 9\n")
    }

    /// Sous Unix, garder le comportement du double sur --stdio et sa réponse explicite
    /// au contrôle, s'il en fournit une. Le texte libre distingue les paquets.
    #[cfg(unix)]
    pub fn manual_program(protocol: u64, body: &str) -> Vec<u8> {
        if body.contains(PROTOCOL_ARG) {
            return body.as_bytes().to_vec();
        }
        let answer = format!("[ \"$1\" = \"--rpc-protocol\" ] && {{ printf '{protocol}\\n'; exit 0; }}\n");
        match body.strip_prefix("#!/bin/sh\n") {
            Some(script) => format!("#!/bin/sh\n{answer}{script}"),
            None => format!("#!/bin/sh\n{answer}# {}\nexit 9\n", body.replace('\n', " ")),
        }.into_bytes()
    }

    /// Sur Windows le contrôle doit pouvoir exécuter un programme natif, sans shell.
    #[cfg(windows)]
    pub fn manual_program(protocol: u64, body: &str) -> Vec<u8> {
        static LEGACY: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        static KERNEL: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let executable = if protocol == 2 { &LEGACY } else { &KERNEL };
        let mut bytes = executable.get_or_init(|| {
            let tmp = tempfile::tempdir().unwrap();
            let src = tmp.path().join("probe.rs");
            let exe = tmp.path().join("probe.exe");
            fs::write(&src, format!(
                r#"fn main() {{ assert_eq!(std::env::args().nth(1).as_deref(), Some("--rpc-protocol")); println!("{protocol}"); }}"#
            )).unwrap();
            assert!(std::process::Command::new("rustc").arg(&src).arg("-o").arg(&exe).status().unwrap().success());
            fs::read(exe).unwrap()
        }).clone();
        bytes.extend_from_slice(body.as_bytes());
        bytes
    }

    /// Un programme qui s'arrête au démarrage, une ligne au journal.
    pub const FAILING: &str = "#!/bin/sh\necho 'panique : base verrouillée' >&2\nexit 3\n";

    /// Un paquet termorcharness de `build` dans `dir`, dont le programme est `program` ; rend
    /// l'empreinte de son `harness.json`.
    pub fn package(dir: &Path, build: &str, program: impl AsRef<[u8]>) -> String {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        let path = dir.join("bin/termorcharnessd");
        fs::write(&path, program).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let manifest = format!(
            r#"{{"format":1,"id":"termorcharness","name":"Termorcharness","version":"{build}",
            "target":"{TARGET}","launch":{{"protocol":1,"program":"bin/termorcharnessd"}},
            "rpcProtocol":2,"files":{{"bin/termorcharnessd":{{"sha256":"{}","executable":true}}}}}}"#,
            sha256_of(&path).unwrap()
        );
        fs::write(dir.join("harness.json"), &manifest).unwrap();
        sha256_of_bytes(manifest.as_bytes())
    }

    /// Un paquet Orcharness RPC 4 de `build` dans `dir` : `bin/orcharness-kerneld` (`kernel`) et,
    /// avec `bash`, le daemon Bash épinglé à [`BASH_PROGRAM`]. Rend l'empreinte de son `harness.json`.
    pub fn orcharness_package(dir: &Path, build: &str, kernel: &str, bash: Option<&str>) -> String {
        let _ = fs::remove_dir_all(dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        let mut files = Vec::new();
        let kernel = manual_program(4, kernel);
        for (relative, program) in [("bin/orcharness-kerneld", Some(kernel.as_slice())), (BASH_PROGRAM, bash.map(str::as_bytes))] {
            let Some(program) = program else { continue };
            let path = dir.join(relative);
            fs::write(&path, program).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
            files.push(format!(r#""{relative}":{{"sha256":"{}","executable":true}}"#, sha256_of(&path).unwrap()));
        }
        let manifest = format!(
            r#"{{"format":1,"id":"orcharness","name":"Orcharness","version":"{build}",
            "target":"{TARGET}","launch":{{"protocol":1,"program":"bin/orcharness-kerneld","args":["--stdio"]}},
            "rpcProtocol":4,"files":{{{}}}}}"#,
            files.join(",")
        );
        fs::write(dir.join("harness.json"), &manifest).unwrap();
        sha256_of_bytes(manifest.as_bytes())
    }

    /// `build` installé depuis le catalogue dans `root` (son dossier et `current.txt`).
    pub fn install_current(root: &Path, build: &str, program: &str) -> PathBuf {
        let name = folder_of(build);
        let dir = root.join(&name);
        let manifest = package(&dir, build, program);
        fs::write(root.join(CURRENT), format!("{name}\n{manifest}\n")).unwrap();
        dir
    }

    /// L'archive `.tar.gz` d'un paquet de `build`.
    pub fn archive(build: &str, program: &str) -> Vec<u8> {
        let dir = tempfile::tempdir().unwrap();
        package(dir.path(), build, program);
        let gz = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        let mut tar = tar::Builder::new(gz);
        for name in ["harness.json", "bin/termorcharnessd"] {
            tar.append_path_with_name(dir.path().join(name), name).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    /// Le canal `channel` de `fake` propose ces versions (build, programme, champs de plus).
    pub fn publish(fake: &Fake, channel: Channel, versions: &[(&str, &str, serde_json::Value)]) {
        let entries = versions
            .iter()
            .map(|(build, program, extra)| {
                let bytes = archive(build, program);
                let (entry, url) = entry(build, &bytes, extra.clone());
                fake.serve(&url, bytes);
                entry
            })
            .collect();
        fake.serve(&channel.catalog_url(), signed(&catalog(entries)));
    }
}

#[cfg(test)]
mod pin_tests;

#[cfg(test)]
mod update_tests {
    use super::testing::*;
    use super::*;
    use std::sync::Arc;

    fn no_local() -> bool {
        !local()
    }

    #[test]
    fn fresh_profiles_install_the_pinned_kernel_and_restart_offline_on_either_channel() {
        if !no_local() { return; }
        for channel in [Channel::Stable, Channel::Latest] {
            let fake = Arc::new(Fake::default());
            let (source, pin) = kernel_fixture(&fake);
            let work = tempfile::tempdir().unwrap();
            let root = work.path();
            let first = ensure_with(root, channel, &source, &mut |_| true).unwrap();
            assert_eq!(first.id, ORCHARNESS_ID);
            assert_eq!(first.source, PINNED);
            assert_eq!(first.rpc_protocol, ORCHARNESS_RPC);
            assert_eq!(catalog_base(root), Base::Kernel(Some(pin.build.clone())));
            *fake.offline.lock().unwrap() = true;
            let again = ensure_with(root, channel, &source, &mut |_| panic!("réseau")).unwrap();
            assert_eq!(again.manifest, first.manifest);
            assert_eq!(again.source, PINNED);
            assert_eq!(available(root, channel, &source, &catalog_base(root)).unwrap(), std::slice::from_ref(&pin));
            assert_eq!(fake.asked(), [pin.url]);
        }
    }

    #[test]
    fn unverified_or_interrupted_kernel_downloads_leave_nothing_active_and_can_retry() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        let mut different = pin.clone();
        different.url.push_str(".other");
        assert!(install(root, &different, &source, &mut |_| true).is_err());
        assert!(fake.asked().is_empty());
        let attempt = || ensure_with(root, Channel::Stable, &source, &mut |_| true);
        *fake.cut.lock().unwrap() = Some(pin.url.clone());
        assert!(attempt().is_err());
        *fake.cut.lock().unwrap() = None;
        let original = fake.files.lock().unwrap()[&pin.url].clone();
        let mut damaged = original.clone();
        damaged[0] ^= 1;
        fake.serve(&pin.url, damaged);
        assert!(attempt().is_err());
        // Rien que le journal : ni archive, ni dossier, ni pointeur. Le profil reste vierge.
        let left: Vec<_> = fs::read_dir(root).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from(super::super::LOG)]);
        assert_eq!(profile(root), Profile::Fresh);
        let log = fs::read_to_string(root.join(super::super::LOG)).unwrap();
        assert!(log.contains("Orcharness Kernel 0.6.1+7ce6881") && !log.contains("termorcharness"), "{log}");
        fake.serve(&pin.url, original);
        assert_eq!(attempt().unwrap().build, pin.build);
    }

    #[cfg(unix)]
    #[test]
    fn a_kernel_pin_does_not_replace_an_existing_legacy_or_manual_installation() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        let legacy = install_current(root, "0.2.3+1234567", "legacy");
        let existing = ensure_with(root, Channel::Stable, &source, &mut |_| panic!("réseau")).unwrap();
        assert_eq!(existing.dir, legacy);
        assert!(available(root, Channel::Stable, &source, &catalog_base(root)).unwrap().is_empty());
        assert_eq!(fake.asked(), [Channel::Stable.catalog_url()]);
        // Une autre instance a pu terminer l'installation du paquet historique entre-temps.
        assert_eq!(install(root, &pin, &source, &mut |_| true).unwrap().dir, legacy);
        let manual = tempfile::tempdir().unwrap();
        orcharness_package(manual.path(), "0.5.4+aaaaaaa", "custom", None);
        let third = install_third_party(root, manual.path()).unwrap();
        assert_eq!(ensure_with(root, Channel::Stable, &source, &mut |_| panic!("réseau")).unwrap().dir, third.dir);
        assert_eq!(catalog_base(root), Base::OutOfCatalog);
        fs::write(root.join(THIRD_PARTY_FILE), [0xff]).unwrap();
        assert!(ensure_with(root, Channel::Stable, &source, &mut |_| panic!("réseau")).is_err());
    }

    /// Un programme du paquet modifié : il ne se vérifie plus, son manifeste reste lisible.
    fn damage(dir: &Path) {
        for program in ["bin/termorcharnessd", "bin/orcharness-kerneld"] {
            if dir.join(program).is_file() {
                fs::write(dir.join(program), "altéré").unwrap();
            }
        }
    }

    fn offline(root: &Path, source: &Source) -> Result<Installed, String> {
        ensure_with(root, Channel::Stable, source, &mut |_| panic!("réseau"))
    }

    #[test]
    fn contradictory_catalog_ids_and_protocols_never_switch_the_session_profile() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, _) = kernel_fixture(&fake);
        for (id, rpc) in [(CATALOG_ID, 4), (LEGACY_CATALOG_ID, 4), (ORCHARNESS_ID, 2), ("autre", 1)] {
            let work = tempfile::tempdir().unwrap();
            let root = work.path();
            let dir = install_current(root, "0.2.3+1234567", "legacy");
            let path = dir.join("harness.json");
            let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            manifest["id"] = id.into();
            manifest["rpcProtocol"] = rpc.into();
            fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
            let pointer = fs::read(root.join(CURRENT)).unwrap();
            assert_eq!(profile(root), Profile::Doubt);
            assert_eq!(catalog_base(root), Base::Doubt);
            assert!(offline(root, &source).is_err());
            assert_eq!(fs::read(root.join(CURRENT)).unwrap(), pointer);
            // Une autre version intacte ne tranche pas un indice contradictoire.
            fs::remove_file(root.join(CURRENT)).unwrap();
            package(&root.join("0.2.2_abcdef0"), "0.2.2+abcdef0", "autre");
            assert_eq!(profile(root), Profile::Doubt);
        }
        assert!(fake.asked().is_empty());
    }

    #[test]
    fn an_unreadable_selected_manifest_never_hands_sessions_to_a_different_package() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        for selected_kernel in [false, true] {
            for fallback in [false, true] {
                let work = tempfile::tempdir().unwrap();
                let root = work.path();
                let legacy = install_current(root, "0.2.3+1234567", "legacy");
                let kernel = root.join("0.6.1_7ce6881");
                let digest = orcharness_package(&kernel, "0.6.1+7ce6881", "kernel", None);
                let old = fs::read_to_string(root.join(CURRENT)).unwrap();
                let new = format!("0.6.1_7ce6881\n{digest}\n");
                let (selected, other, dir) = if selected_kernel { (new, old, kernel) } else { (old, new, legacy) };
                fs::write(root.join(CURRENT), &selected).unwrap();
                if fallback {
                    fs::write(root.join(FALLBACK), format!("catalogue\n{other}")).unwrap();
                }
                for truncated in [true, false] {
                    let manifest = dir.join("harness.json");
                    if truncated {
                        fs::write(&manifest, "{").unwrap();
                    } else {
                        fs::remove_file(&manifest).unwrap();
                    }
                    assert_eq!(profile(root), Profile::Doubt);
                    assert_eq!(catalog_base(root), Base::Doubt);
                    assert_eq!(offline(root, &source).unwrap_err(), doubt(root));
                    assert!(install(root, &pin, &source, &mut |_| true).is_err());
                    assert_eq!(fs::read_to_string(root.join(CURRENT)).unwrap(), selected);
                    assert!(dir.exists());
                }
            }
        }
    }

    #[test]
    fn a_damaged_legacy_installation_is_repaired_in_its_family_never_replaced_by_the_kernel() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        let legacy = install_current(root, "0.2.3+1234567", "legacy");
        damage(&legacy);
        let pointer = fs::read(root.join(CURRENT)).unwrap();
        assert_eq!(catalog_base(root), Base::Installed(None));
        let diagnosis = probe(root).unwrap_err();
        assert!(diagnosis.contains("termorcharness") && diagnosis.contains("Settings › Application"), "{diagnosis}");
        // Le catalogue historique répond 404 : un refus utile, jamais le Kernel.
        let mut steps = Vec::new();
        let refused = ensure_with(root, Channel::Stable, &source, &mut |s| { steps.push(s); true }).unwrap_err();
        assert!(refused.contains("termorcharness") && refused.contains("damaged"), "{refused}");
        assert_eq!(steps, [Step::Checking { kernel: false }]);
        assert!(!fake.asked().contains(&pin.url));
        assert_eq!(fs::read(root.join(CURRENT)).unwrap(), pointer);
        assert!(available(root, Channel::Latest, &source, &catalog_base(root)).unwrap().is_empty());
        // Une version plus ancienne que celle abîmée n'est jamais posée.
        publish(&fake, Channel::Stable, &[("0.2.2+aaaaaaa", "vieux", serde_json::json!({}))]);
        let older = ensure_with(root, Channel::Stable, &source, &mut |_| true).unwrap_err();
        assert!(older.contains("older"), "{older}");
        assert_eq!(fs::read(root.join(CURRENT)).unwrap(), pointer);
        // Le catalogue de la famille répare.
        publish(&fake, Channel::Stable, &[("0.2.4+bbbbbbb", "neuf", serde_json::json!({}))]);
        let repaired = ensure_with(root, Channel::Stable, &source, &mut |_| true).unwrap();
        assert_eq!((repaired.build.as_str(), Family::of(repaired.rpc_protocol)), ("0.2.4+bbbbbbb", Family::Legacy));
        assert!(!fake.asked().contains(&pin.url));
    }

    #[test]
    fn a_lost_or_unreadable_pointer_restores_the_last_started_package_offline_in_its_family() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, _) = kernel_fixture(&fake);
        for kernel in [false, true] {
            let work = tempfile::tempdir().unwrap();
            let root = work.path();
            let first = if kernel {
                ensure_with(root, Channel::Stable, &source, &mut |_| true).unwrap()
            } else {
                install_current(root, "0.2.3+1234567", "legacy");
                offline(root, &source).unwrap()
            };
            remember_fallback(root, &first);
            let asked = fake.asked().len();
            let current = root.join(CURRENT);
            for breakage in 0..4 {
                fs::remove_file(&current).unwrap();
                match breakage {
                    // Perdu.
                    0 => {}
                    // Illisible.
                    1 => fs::write(&current, [0xff, 0xfe]).unwrap(),
                    // Désigne un dossier disparu.
                    2 => fs::write(&current, format!("0.9.9_fffffff\n{}\n", "a".repeat(64))).unwrap(),
                    // Un lien cassé.
                    _ => {
                        #[cfg(unix)]
                        std::os::unix::fs::symlink(root.join("ailleurs"), &current).unwrap();
                    }
                }
                let restored = offline(root, &source).unwrap();
                assert_eq!((&restored.dir, &restored.manifest), (&first.dir, &first.manifest), "{breakage}");
                assert_eq!(Family::of(restored.rpc_protocol), Family::of(first.rpc_protocol));
                assert!(restored.warning.as_deref().is_some_and(|w| w.contains(&first.build)), "{breakage}");
                assert_eq!(installed(root).map(|p| p.manifest), Some(first.manifest.clone()));
            }
            assert_eq!(fake.asked().len(), asked, "aucun téléchargement");
        }
    }

    #[test]
    fn a_damaged_kernel_is_downloaded_again_from_its_pin_never_from_the_legacy_catalog() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        let first = ensure_with(root, Channel::Latest, &source, &mut |_| true).unwrap();
        damage(&first.dir);
        assert_eq!(catalog_base(root), Base::Kernel(None));
        let mut steps = Vec::new();
        let repaired = ensure_with(root, Channel::Latest, &source, &mut |s| { steps.push(s); true }).unwrap();
        assert_eq!((repaired.manifest.as_str(), repaired.source), (first.manifest.as_str(), PINNED));
        assert_eq!(steps.first(), Some(&Step::Checking { kernel: true }));
        assert_eq!(fake.asked(), [pin.url.clone(), pin.url.clone()]);
        // Pointeur perdu, paquet abîmé, ni repli ni réseau : le refus nomme le Kernel et sa page.
        fs::remove_file(root.join(CURRENT)).unwrap();
        damage(&first.dir);
        *fake.offline.lock().unwrap() = true;
        let refused = ensure_with(root, Channel::Latest, &source, &mut |_| true).unwrap_err();
        assert!(refused.contains("Orcharness Kernel") && refused.contains(KERNEL_RELEASE_URL), "{refused}");
        assert!(fake.asked().iter().all(|url| url == &pin.url));
        // Une version plus récente que l'épinglée, abîmée : jamais remplacée par l'épinglée.
        let newer_dir = root.join("0.6.2_abcdef0");
        let manifest = orcharness_package(&newer_dir, "0.6.2+abcdef0", "kernel", None);
        fs::write(root.join(CURRENT), format!("0.6.2_abcdef0\n{manifest}\n")).unwrap();
        damage(&newer_dir);
        *fake.offline.lock().unwrap() = false;
        assert!(ensure_with(root, Channel::Latest, &source, &mut |_| true).unwrap_err().contains("older"));
        // Réinstaller depuis le diagnostic appelle directement install, sans passer par ensure_with.
        let error = install(root, &pin, &source, &mut |_| true).unwrap_err();
        assert!(error.contains("older") && error.contains("0.6.2+abcdef0"), "{error}");
        assert!(fs::read_to_string(root.join(CURRENT)).unwrap().starts_with("0.6.2_abcdef0"));
    }

    #[test]
    fn a_damaged_newer_fallback_still_forbids_the_older_pin_when_the_pointer_is_lost() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        for unreadable in [false, true] {
            let work = tempfile::tempdir().unwrap();
            let root = work.path();
            // Un Kernel 0.6.2 a démarré (le repli), puis son programme s'est abîmé et
            // `current.txt` s'est perdu : seul le repli garde la build connue.
            let newer_dir = root.join("0.6.2_abcdef0");
            let manifest = orcharness_package(&newer_dir, "0.6.2+abcdef0", "kernel", None);
            fs::write(root.join(FALLBACK), format!("catalogue\n0.6.2_abcdef0\n{manifest}\n")).unwrap();
            damage(&newer_dir);
            if unreadable {
                fs::write(root.join(CURRENT), [0xff, 0xfe]).unwrap();
            }
            assert_eq!(profile(root), Profile::Proven(Family::Kernel));
            let asked = fake.asked().len();
            let refused = ensure_with(root, Channel::Latest, &source, &mut |_| true).unwrap_err();
            assert!(refused.contains("older") && refused.contains("0.6.2+abcdef0"), "{refused}");
            assert!(refused.contains(KERNEL_RELEASE_URL), "{refused}");
            assert_eq!(fake.asked().len(), asked, "aucun téléchargement");
            // Sous le verrou aussi : la réinstallation depuis le diagnostic ne rétrograde pas.
            let error = install(root, &pin, &source, &mut |_| true).unwrap_err();
            assert!(error.contains("older") && error.contains("0.6.2+abcdef0"), "{error}");
            assert!(!root.join("0.6.1_7ce6881").exists());
            assert_eq!(fs::read(root.join(CURRENT)).ok(), unreadable.then(|| vec![0xff, 0xfe]));
            assert!(read_fallback(root).is_some_and(|(_, name, _)| name == "0.6.2_abcdef0"));
        }
        // Un repli plus ancien que l'épinglé, abîmé : l'épinglé le répare.
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        let older_dir = root.join("0.6.0_abcdef0");
        let manifest = orcharness_package(&older_dir, "0.6.0+abcdef0", "kernel", None);
        fs::write(root.join(FALLBACK), format!("catalogue\n0.6.0_abcdef0\n{manifest}\n")).unwrap();
        damage(&older_dir);
        let repaired = ensure_with(root, Channel::Latest, &source, &mut |_| true).unwrap();
        assert_eq!((repaired.build.as_str(), repaired.source), (pin.build.as_str(), PINNED));
        // `current.txt` plus ancien que le repli : la build la plus récente l'emporte.
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        let manifest = orcharness_package(&root.join("0.6.2_abcdef0"), "0.6.2+abcdef0", "kernel", None);
        fs::write(root.join(FALLBACK), format!("catalogue\n0.6.2_abcdef0\n{manifest}\n")).unwrap();
        fs::write(root.join(CURRENT), format!("0.6.0_abcdef0\n{}\n", "a".repeat(64))).unwrap();
        assert!(downgrade_reason(root, Family::Kernel, &pin.build).is_some_and(|r| r.contains("0.6.2+abcdef0")));
        // Le manifeste du repli le place dans l'autre famille : il ne compte pas.
        fs::remove_file(root.join(CURRENT)).unwrap();
        assert_eq!(downgrade_reason(root, Family::Legacy, "0.2.4+bbbbbbb"), None);
        // Un repli tiers ne compte pas : l'utilisateur a pu le retirer.
        let name = "tiers-orcharness-0.6.2_abcdef0";
        orcharness_package(&root.join(name), "0.6.2+abcdef0", "kernel", None);
        fs::write(root.join(FALLBACK), format!("tiers\n{name}\n{manifest}\n")).unwrap();
        assert_eq!(downgrade_reason(root, Family::Kernel, &pin.build), None);
    }

    #[cfg(unix)]
    #[test]
    fn removing_a_manual_install_allows_automatic_installation_and_keeps_catalog_fallbacks() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        let manual = tempfile::tempdir().unwrap();
        orcharness_package(manual.path(), "0.6.0+aaaaaaa", "kernel", None);
        let selected = install_third_party(root, manual.path()).unwrap();
        remember_fallback(root, &selected);
        assert_eq!(read_fallback(root).unwrap().0, THIRD_PARTY);
        remove_third_party(root).unwrap();
        // Le daemon de la version retirée peut finir son démarrage après le retrait.
        remember_fallback(root, &selected);
        assert!(!root.join(FALLBACK).exists());
        assert_eq!(profile(root), Profile::Fresh);
        let automatic = ensure_with(root, Channel::Stable, &source, &mut |_| true).unwrap();
        assert_eq!(automatic.build, pin.build);
        remember_fallback(root, &automatic);
        let saved = fs::read(root.join(FALLBACK)).unwrap();
        install_third_party(root, manual.path()).unwrap();
        remove_third_party(root).unwrap();
        assert_eq!(fs::read(root.join(FALLBACK)).unwrap(), saved);
        assert_eq!(probe(root).unwrap().build, pin.build);
    }

    #[test]
    fn traces_of_both_families_or_of_an_unknown_one_are_a_doubt_and_install_nothing() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        package(&root.join("0.2.3_1234567"), "0.2.3+1234567", "legacy");
        orcharness_package(&root.join("0.6.1_7ce6881"), "0.6.1+7ce6881", "kernel", None);
        assert_eq!(profile(root), Profile::Doubt);
        assert_eq!(probe(root).unwrap_err(), doubt(root));
        let refused = offline(root, &source).unwrap_err();
        assert!(refused.contains("cannot tell") && refused.contains("Settings › Application"), "{refused}");
        assert_eq!(catalog_base(root), Base::Doubt);
        assert!(available(root, Channel::Stable, &source, &Base::Doubt).unwrap().is_empty());
        assert!(fake.asked().is_empty());
        // Le même refus sous le verrou, pour une installation décidée avant ces traces.
        assert!(install(root, &pin, &source, &mut |_| true).unwrap_err().contains("cannot tell"));
        assert!(!root.join(CURRENT).exists());
        // Seul un repli vers un paquet disparu : une installation a existé, sa famille est inconnue.
        let other = tempfile::tempdir().unwrap();
        fs::write(other.path().join(FALLBACK), format!("catalogue\n0.2.9_abcdef0\n{}\n", "a".repeat(64))).unwrap();
        assert_eq!(profile(other.path()), Profile::Doubt);
        assert!(offline(other.path(), &source).is_err());
        // Les restes d'un téléchargement interrompu avant la bascule ne comptent pas.
        let fresh = tempfile::tempdir().unwrap();
        fs::write(fresh.path().join(".0.6.1_7ce6881.1-0.tar.gz.part"), b"x").unwrap();
        fs::create_dir(fresh.path().join(".0.6.1_7ce6881.1-0.staging")).unwrap();
        fs::write(fresh.path().join(super::super::LOG), "[inser] interrompu\n").unwrap();
        assert_eq!(profile(fresh.path()), Profile::Fresh);
        assert_eq!(catalog_base(fresh.path()), Base::Fresh);
        let installed = ensure_with(fresh.path(), Channel::Stable, &source, &mut |_| true).unwrap();
        assert_eq!((installed.build.as_str(), installed.source), (pin.build.as_str(), PINNED));
    }

    #[test]
    fn a_kernel_download_never_lands_over_a_legacy_installation_that_appeared_meanwhile() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        assert_eq!(profile(root), Profile::Fresh);
        // Une autre instance pose un paquet historique, abîmé depuis, pendant le téléchargement.
        let legacy = install_current(root, "0.2.3+1234567", "legacy");
        damage(&legacy);
        let pointer = fs::read(root.join(CURRENT)).unwrap();
        let refused = install(root, &pin, &source, &mut |_| true).unwrap_err();
        assert!(refused.contains("termorcharness") && refused.contains("Orcharness Kernel"), "{refused}");
        assert!(!root.join(folder_of(&pin.build)).exists());
        assert_eq!(fs::read(root.join(CURRENT)).unwrap(), pointer);
        let hidden: Vec<_> = fs::read_dir(root).unwrap().flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".0.6.1")).collect();
        assert!(hidden.is_empty(), "{hidden:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_or_unreadable_manual_choice_is_never_taken_for_a_fresh_profile() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        std::os::unix::fs::symlink(root.join("ailleurs"), root.join(THIRD_PARTY_FILE)).unwrap();
        assert!(third_party_active(root));
        assert_eq!(catalog_base(root), Base::OutOfCatalog);
        let refused = offline(root, &source).unwrap_err();
        assert!(refused.contains("Settings › Application"), "{refused}");
        assert!(install(root, &pin, &source, &mut |_| true).is_err());
        assert!(!root.join(CURRENT).exists());
        assert!(!root.join(folder_of(&pin.build)).exists());
    }

    #[test]
    fn a_kernel_in_current_txt_is_never_pending_for_an_older_manual_termorcharness() {
        if !no_local() { return; }
        let fake = Arc::new(Fake::default());
        let (source, pin) = kernel_fixture(&fake);
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        let kernel = ensure_with(root, Channel::Stable, &source, &mut |_| true).unwrap();
        let manual = tempfile::tempdir().unwrap();
        package(manual.path(), "0.2.5+ccccccc", manual_program(2, "manuel"));
        let tiers = install_third_party(root, manual.path()).unwrap();
        // L'ancien calcul l'aurait annoncé ; la famille l'écarte.
        assert_eq!(pending(root, &tiers.build).as_deref(), Some(pin.build.as_str()));
        assert_eq!(pending_in_family(root, &tiers), None);
        assert_eq!(catalog_base(root), Base::OutOfCatalog);
        // Dans sa famille, une version prête reste annoncée.
        let older = Installed { build: "0.6.0+0000000".into(), ..kernel };
        assert_eq!(pending_in_family(root, &older).as_deref(), Some(pin.build.as_str()));
    }

    #[test]
    fn a_catalog_reads_with_or_without_notes_and_publication_date() {
        let (with, _) = entry(
            "0.2.5+abcdef0",
            b"archive",
            serde_json::json!({ "notes": ["Corrige la reprise", "Ajoute les canaux"], "publishedAt": "2026-12-05T10:00:00Z", "inconnu": 1 }),
        );
        let (without, _) = entry("0.2.4+1234567", b"archive", serde_json::json!({}));
        let bytes = signed(&catalog(vec![without, with]));
        let found = parse(&bytes, &[test_key()]).unwrap();
        // La plus récente d'abord.
        assert_eq!(found[0].build, "0.2.5+abcdef0");
        assert_eq!(found[0].notes, ["Corrige la reprise", "Ajoute les canaux"]);
        assert_eq!(found[0].published_at.as_deref(), Some("2026-12-05T10:00:00Z"));
        assert!(found[1].notes.is_empty());
        assert_eq!(found[1].published_at, None);
        // Signé par une autre clé : refusé ; les clés compilées ne le reconnaissent pas.
        assert!(parse(&bytes, PUBLIC_KEYS).unwrap_err().contains("signature"));
    }

    #[test]
    fn each_channel_reads_its_own_catalog() {
        assert_eq!(
            Channel::Stable.catalog_url(),
            "https://api.github.com/repos/makescape/termorcharness-releases/contents/termorcharness-catalog.json?ref=main"
        );
        assert_eq!(
            Channel::Latest.catalog_url(),
            "https://api.github.com/repos/makescape/termorcharness-releases/contents/termorcharness-catalog-latest.json?ref=main"
        );
        assert_eq!(
            Channel::Latest.catalog_location().cache,
            "https://raw.githubusercontent.com/makescape/termorcharness-releases/main/termorcharness-catalog-latest.json"
        );
        assert_eq!(Channel::default(), Channel::Stable);
        assert_eq!(serde_json::to_value(Channel::Latest).unwrap(), "latest");
        let fake = Arc::new(Fake::default());
        publish(&fake, Channel::Latest, &[("0.2.6+bbbbbbb", "x", serde_json::json!({}))]);
        fake.serve(&Channel::Stable.catalog_url(), signed(&catalog(Vec::new())));
        let work = tempfile::tempdir().unwrap();
        let source = source(&fake);
        assert!(releases(work.path(), Channel::Stable, &source).unwrap().is_empty());
        assert_eq!(releases(work.path(), Channel::Latest, &source).unwrap()[0].build, "0.2.6+bbbbbbb");
        assert_eq!(fake.asked(), [Channel::Stable.catalog_url(), Channel::Latest.catalog_url()]);
        // Rien ne reste du catalogue lu.
        assert_eq!(fs::read_dir(work.path()).unwrap().count(), 0);
    }

    /// DEV-INS-5 : le catalogue du harness suit la même règle que celui d'inser. L'origine fait
    /// foi (nouvelle version, ou 404) ; sans elle, la copie du CDN est marquée ; l'épingle du
    /// Kernel ne lit toujours aucun catalogue.
    #[test]
    fn the_harness_catalog_reads_the_origin_then_a_marked_cache() {
        let fake = Arc::new(Fake::default());
        let at = Channel::Latest.catalog_location();
        let work = tempfile::tempdir().unwrap();
        let source = source(&fake);
        publish(&fake, Channel::Latest, &[("0.2.7+ccccccc", "x", serde_json::json!({}))]);
        let entries = vec![entry("0.2.6+bbbbbbb", b"ancienne", serde_json::json!({})).0];
        fake.serve(&at.cache, signed(&catalog(entries)));
        let installed = Base::Installed(Some("0.2.6+bbbbbbb".into()));
        let (found, freshness) = available_read(work.path(), Channel::Latest, &source, &installed).unwrap();
        assert_eq!((found[0].build.as_str(), freshness), ("0.2.7+ccccccc", Freshness::Origin));
        assert_eq!(fake.asked(), std::slice::from_ref(&at.origin));
        // L'origine limite les requêtes : la copie du CDN, marquée, jamais tenue pour confirmée.
        fake.fail(&at.origin, "429");
        let (found, freshness) = available_read(work.path(), Channel::Latest, &source, &installed).unwrap();
        assert_eq!(found[0].build, "0.2.6+bbbbbbb");
        assert!(matches!(&freshness, Freshness::Cache(reason) if reason.contains("HTTP 429")), "{freshness:?}");
        // Le CDN en panne aussi : une erreur, pas un canal vide.
        fake.fail(&at.cache, "503");
        assert!(available(work.path(), Channel::Latest, &source, &installed).unwrap_err().contains("503"));
        // Un vrai 404 de l'origine : canal vide, sans lire le CDN.
        fake.heal(&at.origin);
        fake.files.lock().unwrap().remove(&at.origin);
        let asked = fake.asked().len();
        assert_eq!(available_read(work.path(), Channel::Latest, &source, &installed), Ok((Vec::new(), Freshness::Origin)));
        assert_eq!(&fake.asked()[asked..], std::slice::from_ref(&at.origin));
        // L'épingle du Kernel, inchangée : aucune requête de catalogue.
        let (pinned_source, pin) = kernel_fixture(&fake);
        let asked = fake.asked().len();
        for base in [Base::Fresh, Base::Kernel(Some(pin.build.clone()))] {
            let read = available_read(work.path(), Channel::Latest, &pinned_source, &base).unwrap();
            assert_eq!(read, (vec![pin.clone()], Freshness::Origin));
        }
        assert_eq!(fake.asked().len(), asked);
        assert_eq!(fs::read_dir(work.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_channel_without_a_catalog_is_empty_but_a_network_failure_is_an_error() {
        // Le code HTTP de curl : seul 404 dit que le fichier manque.
        let missing = |code| matches!(refusal("u", code, "e"), FetchError::Missing(_));
        assert!(missing("404"));
        assert!(!missing("000") && !missing("503") && !missing("403") && !missing(""));
        let fake = Arc::new(Fake::default());
        let work = tempfile::tempdir().unwrap();
        let source = source(&fake);
        // Stable n'a pas de catalogue publié : le serveur répond 404, le canal est vide.
        assert!(releases(work.path(), Channel::Stable, &source).unwrap().is_empty());
        // Sans réponse (DNS, TLS, délai) : une erreur, jamais un canal vide.
        *fake.offline.lock().unwrap() = true;
        assert!(releases(work.path(), Channel::Stable, &source).unwrap_err().contains("resolve host"));
        // Une archive absente (404) reste une erreur d'installation.
        *fake.offline.lock().unwrap() = false;
        publish(&fake, Channel::Latest, &[("0.2.6+bbbbbbb", "x", serde_json::json!({}))]);
        let release = releases(work.path(), Channel::Latest, &source).unwrap().remove(0);
        fake.files.lock().unwrap().remove(&release.url);
        assert!(install(work.path(), &release, &source, &mut |_| true).unwrap_err().contains("404"));
        // Un catalogue servi mais mal signé n'est pas pris pour un canal vide.
        fake.serve(&Channel::Stable.catalog_url(), b"{\"catalog\":\"{}\",\"signature\":\"00\"}".to_vec());
        assert!(releases(work.path(), Channel::Stable, &source).unwrap_err().contains("signature"));
    }

    #[test]
    fn an_install_reports_its_download_then_its_verification() {
        let fake = Arc::new(Fake::default());
        publish(&fake, Channel::Stable, &[("0.2.5+abcdef0", "programme", serde_json::json!({}))]);
        let work = tempfile::tempdir().unwrap();
        let source = source(&fake);
        let release = releases(work.path(), Channel::Stable, &source).unwrap().remove(0);
        let mut steps = Vec::new();
        let installed = install(work.path(), &release, &source, &mut |step| {
            steps.push(step);
            true
        })
        .unwrap();
        assert_eq!(installed.build, "0.2.5+abcdef0");
        let total = release.size;
        assert_eq!(steps.first(), Some(&Step::Downloading { received: 0, total }));
        assert_eq!(steps.last(), Some(&Step::Verifying));
        let received: Vec<u64> = steps
            .iter()
            .filter_map(|s| match s {
                Step::Downloading { received, .. } => Some(*received),
                _ => None,
            })
            .collect();
        assert!(received.windows(2).all(|w| w[0] <= w[1]), "{received:?}");
        assert_eq!(received.last(), Some(&total));
        assert_eq!(current_name(work.path()).as_deref(), Some("0.2.5_abcdef0"));
    }

    #[test]
    fn a_startup_failure_never_falls_back_to_another_session_profile() {
        if !no_local() { return; }
        for fail_kernel in [false, true] {
            let work = tempfile::tempdir().unwrap();
            let root = work.path();
            let select = |kernel: bool| {
                if kernel {
                    let name = "0.6.1_7ce6881";
                    let manifest = orcharness_package(&root.join(name), "0.6.1+7ce6881", "kernel", None);
                    fs::write(root.join(CURRENT), format!("{name}\n{manifest}\n")).unwrap();
                } else {
                    install_current(root, "0.2.4+aaaaaaa", "legacy");
                }
                installed(root).unwrap()
            };
            let other = select(!fail_kernel);
            remember_fallback(root, &other);
            let mut failed = select(fail_kernel);
            if fail_kernel { failed.source = PINNED; }
            let before = fs::read(root.join(CURRENT)).unwrap();
            let err = fall_back(root, &failed).unwrap_err();
            assert!(err.contains("different session profile"), "{err}");
            assert_eq!(fs::read(root.join(CURRENT)).unwrap(), before);
            assert_eq!(installed(root).unwrap().build, failed.build);
            assert!(other.dir.exists());
        }
    }

    #[test]
    fn a_preview_requires_the_exact_manifest_it_was_built_with() {
        let work = tempfile::tempdir().unwrap();
        install_current(work.path(), "0.2.4+aaaaaaa", "ancien");
        let p = installed(work.path()).unwrap();
        assert!(verified_preview(&p.dir, None).is_err());
        assert!(verified_preview(&p.dir, Some(&"0".repeat(64))).is_err());
        assert_eq!(verified_preview(&p.dir, Some(&p.manifest)).unwrap().manifest, p.manifest);
        let path = p.dir.join("harness.json");
        let mut bytes = fs::read(&path).unwrap();
        bytes.push(b' ');
        fs::write(&path, bytes).unwrap();
        assert!(verified_preview(&p.dir, Some(&p.manifest)).is_err());
    }

    #[test]
    fn recovery_never_promises_a_missing_or_malformed_copy() {
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        install_current(root, "0.2.4+aaaaaaa", "ancien");
        let active = installed(root).unwrap();
        let pointer = root.join(FALLBACK);
        for value in [
            format!("tiers\ntiers-orcharness-0.6.3_aeba345\n{}\n", active.manifest),
            format!("catalogue\n../bad\n{}\n", active.manifest),
            format!("catalogue\nold\n{}\nexcess\n", active.manifest),
            "a".repeat(4097),
        ] {
            fs::write(&pointer, value).unwrap();
            assert_eq!(recovery(root, &active), Recovery::Invalid);
            assert!(fall_back(root, &active).is_err());
            assert_eq!(installed(root).unwrap().build, active.build);
        }
        #[cfg(unix)]
        {
            fs::remove_file(&pointer).unwrap();
            let copy = root.join("copy");
            fs::write(&copy, format!("catalogue\nold\n{}\n", active.manifest)).unwrap();
            std::os::unix::fs::symlink(&copy, &pointer).unwrap();
            assert!(read_fallback(root).is_none());
        }
    }

    #[test]
    fn the_fallback_is_kept_by_the_cleanup_and_restored_when_the_new_one_fails() {
        if !no_local() {
            return;
        }
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        install_current(root, "0.2.4+aaaaaaa", "ancien");
        let old = installed(root).unwrap();
        assert_eq!(recovery(root, &old), Recovery::Missing);
        remember_fallback(root, &old);
        assert_eq!(recovery(root, &old), Recovery::Current);
        // Une version plus récente prend `current.txt` ; l'ancienne, repli, reste au ménage.
        install_current(root, "0.2.5+bbbbbbb", "nouveau");
        let new = installed(root).unwrap();
        prune(root, Some(&new.dir));
        assert!(old.dir.is_dir());
        assert_eq!(recovery(root, &new), Recovery::Ready { build: old.build.clone() });
        assert_eq!(installed(root).unwrap().build, new.build);
        // La nouvelle ne démarre pas : l'ancienne reprend `current.txt`.
        let restored = fall_back(root, &new).unwrap();
        assert_eq!(restored.build, "0.2.4+aaaaaaa");
        assert_eq!(installed(root).unwrap().build, "0.2.4+aaaaaaa");
        // Le repli n'est jamais celui qui ne démarre pas, et un paquet local ou tiers n'y revient pas.
        assert!(fall_back(root, &restored).unwrap_err().contains("failed to start"));
        let tiers = Installed { source: THIRD_PARTY, ..new.clone() };
        assert!(fall_back(root, &tiers).is_err());
        assert_eq!(recovery(root, &tiers), Recovery::Manual);
        // Un repli altéré ne se reprend pas.
        fs::write(old.dir.join("bin/termorcharnessd"), "autre").unwrap();
        assert_eq!(recovery(root, &new), Recovery::Invalid);
        assert_eq!(recovery(root, &tiers), Recovery::Invalid);
        assert!(fall_back(root, &new).unwrap_err().contains("checksum"));
    }

    #[test]
    fn an_older_third_party_termorcharness_is_compared_to_the_catalog() {
        if !no_local() {
            return;
        }
        let work = tempfile::tempdir().unwrap();
        let (root, source) = (work.path().join("paquets"), work.path().join("source"));
        package(&source, "0.2.4+f4c280f", manual_program(2, "tiers"));
        let tiers = install_third_party(&root, &source).unwrap();
        assert_eq!(catalog_base(&root), Base::Installed(Some("0.2.4+f4c280f".into())));
        // Une version du catalogue installée à côté : la plus récente compte.
        install_current(&root, "0.2.6+ccccccc", "x");
        assert_eq!(catalog_base(&root), Base::Installed(Some("0.2.6+ccccccc".into())));
        assert_eq!(pending(&root, &tiers.build).as_deref(), Some("0.2.6+ccccccc"));
        // Son pointeur retiré, son dossier reste (repli), et le catalogue prend la main.
        remember_fallback(&root, &tiers);
        detach_third_party(&root).unwrap();
        assert!(!third_party_active(&root) && tiers.dir.is_dir());
        assert_eq!(ensure(&root).unwrap().build, "0.2.6+ccccccc");
        // La nouvelle ne démarre pas : le paquet tiers revient.
        let failed = installed(&root).unwrap();
        assert_eq!(fall_back(&root, &failed).unwrap().source, THIRD_PARTY);
        assert!(third_party_active(&root));
        assert_eq!(ensure(&root).unwrap().build, "0.2.4+f4c280f");
        // Un paquet tiers d'un autre harness reste hors catalogue.
        let other = work.path().join("autre");
        package(&other, "1.0.0+abcdef0", manual_program(2, "autre"));
        let manifest = fs::read_to_string(other.join("harness.json")).unwrap().replace(r#""id":"termorcharness""#, r#""id":"autre-harness""#);
        fs::write(other.join("harness.json"), manifest).unwrap();
        install_third_party(&root, &other).unwrap();
        assert_eq!(catalog_base(&root), Base::OutOfCatalog);
    }
}
