//! Une requête chez un service, par le curl du système : pas de pile TLS de plus. Le corps passe
//! par son entrée et les en-têtes, clé comprise, par un tuyau : rien ne se lit dans `ps`.
use std::sync::atomic::AtomicBool;

#[derive(Debug, Default)]
pub struct Request {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    /// Présent : la requête est un POST.
    pub body: Option<Vec<u8>>,
    /// Durée la plus longue, en secondes.
    pub seconds: u32,
    /// Abandonner une réponse qui n'avance plus. Un service qui réfléchit n'envoie rien non plus :
    /// à garder pour un son qui arrive au fil de l'eau.
    pub flows: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head { pub status: u16, pub kind: String }

#[derive(Debug, PartialEq, Eq)]
pub enum Broken {
    Cancelled,
    /// Pas de réponse : réseau coupé, adresse injoignable, délai dépassé.
    Network(String),
}

#[cfg(unix)]
pub use curl::stream;

/// La dictée n'existe encore que sur Mac : aucun service n'est appelé ailleurs.
#[cfg(not(unix))]
pub fn stream(_: &Request, _: &AtomicBool, _: impl FnMut(&Head, &[u8]) -> bool) -> Result<Head, Broken> { Err(Broken::Network("curl".into())) }

#[cfg(unix)]
mod curl {
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;

    use super::{Broken, Head, Request};

    const CONFIG: i32 = 3;

    /// Les en-têtes, comme le fichier de configuration de curl les attend.
    fn config(headers: &[(&str, String)]) -> String {
        let quoted = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        headers.iter().map(|(name, value)| format!("header = \"{name}: {}\"\n", quoted(value))).collect()
    }

    fn pipe() -> std::io::Result<(OwnedFd, OwnedFd)> {
        let mut ends = [0; 2];
        // SAFETY: `ends` reçoit deux descripteurs neufs, aussitôt possédés ; un programme lancé pendant
        // ce temps n'en hérite pas.
        unsafe {
            if libc::pipe(ends.as_mut_ptr()) != 0 { return Err(std::io::Error::last_os_error()) }
            for end in ends { libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC); }
            Ok((OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])))
        }
    }

    /// Sépare un en-tête de réponse de ce qui le suit. `None` : il n'est pas encore entier.
    fn head(received: &[u8]) -> Option<(Head, usize)> {
        let end = received.windows(4).position(|w| w == b"\r\n\r\n")?;
        let text = String::from_utf8_lossy(&received[..end]);
        let mut lines = text.split("\r\n");
        let status = lines.next().and_then(|l| l.split(' ').nth(1)).and_then(|s| s.parse().ok()).unwrap_or(0);
        let kind = lines.filter_map(|l| l.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            .map_or_else(String::new, |(_, value)| value.trim().to_ascii_lowercase());
        Some((Head { status, kind }, end + 4))
    }

    /// Envoie la requête et donne la réponse au fil de l'eau. `on_bytes` reçoit l'en-tête à chaque fois
    /// et rend faux pour s'arrêter là.
    pub fn stream(request: &Request, cancel: &AtomicBool, mut on_bytes: impl FnMut(&Head, &[u8]) -> bool) -> Result<Head, Broken> {
        let broken = |e: std::io::Error| Broken::Network(e.to_string());
        let (settings, write) = pipe().map_err(broken)?;
        std::fs::File::from(write).write_all(config(&request.headers).as_bytes()).map_err(broken)?;
        // Un essai parle à un serveur de ce Mac, sans TLS ; le vrai Inser, jamais.
        let protocols = if cfg!(debug_assertions) { "=https,http" } else { "=https" };
        let mut command = Command::new("/usr/bin/curl");
        command.args(["--disable", "--silent", "--show-error", "--include", "--suppress-connect-headers", "--no-buffer", "--max-redirs", "0", "--proto", protocols])
            .args(["--connect-timeout", "20", "--max-time"]).arg(request.seconds.to_string())
            .args(["--header", "Expect:", "--config", "/dev/fd/3"]);
        if request.flows { command.args(["--speed-limit", "1", "--speed-time", "30"]); }
        if request.body.is_some() { command.args(["--data-binary", "@-"]); }
        command.arg("--url").arg(&request.url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let from = settings.as_raw_fd();
        // SAFETY: entre fork et exec, deux appels sûrs ; `dup2` vers lui-même garderait la fermeture à l'exec.
        unsafe {
            command.pre_exec(move || {
                let ready = if from == CONFIG { libc::fcntl(CONFIG, libc::F_SETFD, 0) } else { libc::dup2(from, CONFIG) };
                if ready < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
            });
        }
        let mut child = command.spawn().map_err(broken)?;
        drop(settings);
        if let (Some(mut stdin), Some(body)) = (child.stdin.take(), request.body.clone()) {
            // Sur son propre fil : un service qui répond avant d'avoir tout lu ne bloque rien.
            std::thread::spawn(move || { let _ = stdin.write_all(&body); });
        }
        let (tx, rx) = channel();
        let mut stdout = child.stdout.take().expect("sortie de curl");
        std::thread::spawn(move || {
            let mut buffer = vec![0; 1 << 16];
            while let Ok(n @ 1..) = stdout.read(&mut buffer) { if tx.send(buffer[..n].to_vec()).is_err() { break } }
        });
        let (mut waiting, mut known): (Vec<u8>, Option<Head>) = (Vec::new(), None);
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Broken::Cancelled);
            }
            let more = match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(bytes) => bytes,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            waiting.extend(more);
            while known.is_none() {
                let Some((found, end)) = head(&waiting) else { break };
                waiting.drain(..end);
                // 1xx : la vraie réponse suit.
                if found.status >= 200 { known = Some(found) }
            }
            if let Some(head) = &known && !waiting.is_empty() {
                if !on_bytes(head, &waiting) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(head.clone());
                }
                waiting.clear();
            }
        }
        let status = child.wait().map_err(broken)?;
        let mut said = String::new();
        if let Some(pipe) = child.stderr.take() { let _ = pipe.take(400).read_to_string(&mut said); }
        match known {
            Some(head) if status.success() => Ok(head),
            _ => Err(Broken::Network(said.trim().trim_start_matches("curl: ").to_owned())),
        }
    }
}

/// Ce qu'une réponse ordinaire ne dépasse pas.
const LARGEST: usize = 8 << 20;

pub fn send(request: &Request, cancel: &AtomicBool) -> Result<(Head, Vec<u8>), Broken> {
    let mut body = Vec::new();
    let head = stream(request, cancel, |_, bytes| {
        body.extend_from_slice(bytes);
        body.len() <= LARGEST
    })?;
    if body.len() > LARGEST { return Err(Broken::Network("too large".into())) }
    Ok((head, body))
}
