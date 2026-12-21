//! US89 · le pont stdio fourni par inser : `inser --control-mcp-bridge <voie>` relie l'entrée et
//! la sortie standard d'un client MCP (qui lance une commande) à la voie locale que montrent les
//! réglages. Aucun outil externe (`nc -U` reste un équivalent manuel).
//!
//! L'application traite cet argument **avant** GPUI, la migration et l'initialisation du profil
//! (`crates/inser-app/src/main.rs`, comme `--harness-owner`). Le pont ne lit que ses arguments :
//! ni profil, ni réglage, ni variable d'environnement, aucun fichier écrit. Il n'a aucun droit
//! de plus que la voie : l'identité du client, son périmètre et sa lecture seule sont décidés par
//! le serveur d'Inser, à chaque requête. Sa sortie standard ne porte que ce que la voie envoie ;
//! ses messages vont sur la sortie d'erreur, sans chemin.
//!
//! Codes de sortie : [`EXIT_DONE`] quand le client ferme son entrée, [`EXIT_CLOSED`] quand Inser
//! ferme la voie pendant la session, [`EXIT_UNAVAILABLE`] quand aucune voie ne répond au départ,
//! [`EXIT_USAGE`] pour des arguments incorrects.

use std::ffi::{OsStr, OsString};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::i18n::tr;
use crate::tr_format;

/// Le sous-argument du pont, premier argument de l'exécutable d'inser.
pub const BRIDGE_ARG: &str = "--control-mcp-bridge";
/// Le client a fermé son entrée standard : fin ordinaire.
pub const EXIT_DONE: i32 = 0;
/// Inser a fermé la voie pendant la session : retrait, expiration, extinction du serveur,
/// changement de profil, fermeture d'Inser ou connexion de trop.
pub const EXIT_CLOSED: i32 = 1;
/// Aucune voie ne répond au départ : retirée, jamais ouverte, profil quitté, Inser arrêté.
pub const EXIT_UNAVAILABLE: i32 = 2;
/// Arguments incorrects (`EX_USAGE`).
pub const EXIT_USAGE: i32 = 64;

/// Une ligne sur la sortie d'erreur ; une sortie d'erreur fermée n'arrête rien.
fn say(message: &str) {
    let _ = writeln!(std::io::stderr().lock(), "inser: {message}");
}

/// Le pont : `args` sont les arguments qui suivent [`BRIDGE_ARG`], soit exactement le chemin
/// de la voie, tel qu'Inser l'affiche. Un chemin relatif (Inser lancé avec un dossier temporaire
/// relatif, en développement) est résolu par le système contre le dossier courant du pont, comme
/// avec `nc -U`. Rend le code de sortie du processus.
pub fn run_bridge_command(args: impl IntoIterator<Item = OsString>) -> i32 {
    let mut args = args.into_iter();
    let socket = match (args.next(), args.next()) {
        (Some(path), None) => PathBuf::from(path),
        _ => {
            say(&tr_format!(
                "usage: inser {BRIDGE_ARG} <channel path>. Copy the whole command from Settings, MCP servers, Control Inser, after Open channel.",
                "usage : inser {BRIDGE_ARG} <chemin de la voie>. Copie la commande entière depuis Réglages, Serveurs MCP, Contrôler Inser, après Ouvrir la voie."
            ));
            return EXIT_USAGE;
        }
    };
    serve_stdio(&socket)
}

#[cfg(unix)]
fn serve_stdio(socket: &Path) -> i32 {
    use std::os::fd::AsFd as _;
    use super::transport::{relay, BridgeEnd};
    // L'entrée et la sortie standard, dupliquées et lues ou écrites par des fils bloquants de
    // tokio (`tokio::fs::File`) : le flux du processus, sans tampon de ligne ni journal.
    let std_file = |fd: std::io::Result<std::os::fd::OwnedFd>| fd.map(|fd| tokio::fs::File::from_std(std::fs::File::from(fd)));
    let stdio = std_file(std::io::stdin().as_fd().try_clone_to_owned()).and_then(|i| Ok((i, std_file(std::io::stdout().as_fd().try_clone_to_owned())?)));
    let runtime = tokio::runtime::Builder::new_current_thread().enable_io().build();
    let (runtime, (input, output)) = match (runtime, stdio) {
        (Ok(runtime), Ok(stdio)) => (runtime, stdio),
        (Err(e), _) | (_, Err(e)) => {
            say(&tr_format!("could not start the bridge ({e}).", "démarrage du pont impossible ({e})."));
            return EXIT_UNAVAILABLE;
        }
    };
    let end = runtime.block_on(async {
        let (from_server, to_server) = tokio::net::UnixStream::connect(socket).await.map_err(Some)?.into_split();
        relay(from_server, to_server, input, output).await.map_err(|_| None)
    });
    // L'entrée standard peut rester ouverte : sa lecture bloquante ne doit pas retenir la fin.
    runtime.shutdown_background();
    match end {
        Ok(BridgeEnd::InputClosed) => EXIT_DONE,
        Ok(BridgeEnd::ChannelClosed) | Err(None) => {
            say(tr(
                "Inser closed this channel (client revoked or expired, server turned off, profile changed, too many connections, or Inser quit).",
                "Inser a fermé cette voie (client retiré ou expiré, serveur éteint, profil changé, connexions trop nombreuses, ou Inser quitté).",
            ));
            EXIT_CLOSED
        }
        Err(Some(e)) => {
            say(&unavailable_text(&e, socket.is_relative()));
            EXIT_UNAVAILABLE
        }
    }
}

#[cfg(not(unix))]
fn serve_stdio(_socket: &Path) -> i32 {
    say(tr("no local channel on this system.", "aucune voie locale sur ce système."));
    EXIT_UNAVAILABLE
}

/// Pourquoi la voie ne répond pas au départ, sans son chemin. `relative` : la voie a été donnée
/// par un chemin relatif, qui ne vaut que depuis le dossier où Inser a été lancé.
#[cfg(unix)]
fn unavailable_text(e: &std::io::Error, relative: bool) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound if relative => tr(
            "no channel at this relative path from this folder. Either the bridge was not started from the folder Inser was started from, or this channel is closed: start the bridge from that folder, or open the channel again in Settings.",
            "aucune voie à ce chemin relatif depuis ce dossier. Soit le pont n'est pas lancé depuis le dossier où Inser a été lancé, soit cette voie est fermée : lance le pont depuis ce dossier, ou ouvre de nouveau la voie dans les Réglages.",
        )
        .to_string(),
        std::io::ErrorKind::NotFound => tr(
            "this channel is closed (client revoked, server turned off, profile changed, or Inser quit). Open the channel again in Settings and copy the new command.",
            "cette voie est fermée (client retiré, serveur éteint, profil changé, ou Inser quitté). Ouvre de nouveau la voie dans les Réglages et copie la nouvelle commande.",
        )
        .to_string(),
        std::io::ErrorKind::ConnectionRefused => tr(
            "Inser is not running or no longer serves this channel. Start Inser, then open the channel again in Settings.",
            "Inser n'est pas lancé ou ne sert plus cette voie. Lance Inser, puis ouvre de nouveau la voie dans les Réglages.",
        )
        .to_string(),
        _ => {
            let kind = e.kind();
            tr_format!("could not reach the channel ({kind}).", "voie injoignable ({kind}).")
        }
    }
}

/// Le programme à lancer pour le pont : l'exécutable d'inser qui tourne.
pub fn bridge_program() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

/// Le dossier où Inser a été lancé : son dossier courant, qu'il ne change jamais. Une voie au
/// chemin relatif (dossier temporaire relatif, en développement) ne vaut que depuis ce dossier ;
/// les réglages le nomment sous la commande. `None` s'il ne se lit pas.
pub fn launch_dir() -> Option<PathBuf> {
    std::env::current_dir().ok()
}

/// Un mot cité pour un shell POSIX, seulement s'il le faut ; `None` s'il ne s'écrit pas en texte.
fn shell_word(word: &OsStr) -> Option<String> {
    let text = word.to_str()?;
    let plain = !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c));
    Some(if plain { text.to_string() } else { format!("'{}'", text.replace('\'', r"'\''")) })
}

/// La commande à coller dans un shell ou dans le champ « commande » d'un client MCP qui passe
/// par un shell : `program`, [`BRIDGE_ARG`] et `socket`, chacun cité s'il le faut (espaces,
/// apostrophes). `None` si un chemin ne s'écrit pas en texte.
///
/// Toujours la commande seule, sans `cd` ni `exec`. Voie au chemin relatif (Inser lancé avec un
/// dossier temporaire relatif, en développement) : elle ne vaut que depuis le dossier de
/// lancement d'Inser ([`launch_dir`]), que la page nomme sous la commande.
pub fn bridge_command_line(program: &Path, socket: &Path) -> Option<String> {
    Some(format!("{} {BRIDGE_ARG} {}", shell_word(program.as_os_str())?, shell_word(socket.as_os_str())?))
}

/// La même commande pour la configuration JSON d'un client MCP : `{"command": …, "args": […]}`,
/// sans citation ni shell. `None` si un chemin ne s'écrit pas en texte. Le format commun de
/// `mcpServers` n'a pas de dossier de travail : une voie au chemin relatif n'y vaut que si le
/// client lance le pont depuis le dossier de lancement d'Inser (la page le dit sous la commande).
pub fn bridge_config_json(program: &Path, socket: &Path) -> Option<String> {
    let config = serde_json::json!({ "command": program.to_str()?, "args": [BRIDGE_ARG, socket.to_str()?] });
    Some(config.to_string())
}
