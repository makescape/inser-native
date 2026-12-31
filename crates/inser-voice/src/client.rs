//! Le côté Inser : lance le programme d'écoute et lui parle.
//!
//! macOS attribue le micro au programme « responsable » d'un processus, qui est d'ordinaire celui
//! qui l'a lancé. Le lancement se sépare donc d'Inser : c'est le programme d'écoute, seul, qui
//! demande et reçoit le micro.
//!
//! Sa propre identité le prive aussi des dossiers que macOS protège : rangé dans Documents,
//! Téléchargements ou sur un disque externe, il attendrait un accord avant de lire son propre
//! fichier. Il tourne donc depuis une copie dans le dossier de données d'Inser.
use std::ffi::{CString, c_char, c_int};
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::protocol::{Event, News};

type OnNews<E> = Arc<dyn Fn(News<E>) + Send + Sync>;

/// Le programme d'écoute, ou celui de lecture : `E` est ce qu'il dit.
pub struct Client<E = Event> { program: PathBuf, home: PathBuf, on_news: OnNews<E>, running: Mutex<Option<Running>> }

/// Le lâcher ferme l'entrée du programme : il s'arrête de lui-même, même en plein calcul.
struct Running { orders: File, wanted: Arc<AtomicBool> }

impl Drop for Running {
    fn drop(&mut self) { self.wanted.store(false, Ordering::Release) }
}

impl<E: DeserializeOwned + 'static> Client<E> {
    /// Ne lance rien : le programme démarre au premier ordre, depuis sa copie dans `home`.
    pub fn new(program: PathBuf, home: PathBuf, on_news: impl Fn(News<E>) + Send + Sync + 'static) -> Self {
        Self { program, home, on_news: Arc::new(on_news), running: Mutex::new(None) }
    }

    pub fn running(&self) -> bool { self.running.lock().unwrap_or_else(|e| e.into_inner()).is_some() }

    pub fn send(&self, command: &impl Serialize) -> Result<(), String> {
        let mut line = serde_json::to_vec(command).map_err(|e| e.to_string())?;
        line.push(b'\n');
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if running.is_none() { *running = Some(self.launch()?) }
        let sent = running.as_mut().map_or(Ok(()), |r| r.orders.write_all(&line)).map_err(|e| e.to_string());
        if sent.is_err() { *running = None }
        sent
    }

    /// Arrête le programme et rend sa mémoire.
    pub fn stop(&self) { *self.running.lock().unwrap_or_else(|e| e.into_inner()) = None; }

    fn launch(&self) -> Result<Running, String> {
        let (pid, orders, said) = spawn_apart(&placed(&self.program, &self.home).map_err(|e| e.to_string())?)?;
        let wanted = Arc::new(AtomicBool::new(true));
        let (on_news, still) = (self.on_news.clone(), wanted.clone());
        std::thread::Builder::new().name("voice-news".into()).spawn(move || {
            for line in BufReader::new(said).lines() {
                let Ok(line) = line else { break };
                if let Ok(event) = serde_json::from_str(&line) && still.load(Ordering::Acquire) { on_news(News::Said(event)) }
            }
            // SAFETY: notre propre enfant, attendu une seule fois.
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
            if still.load(Ordering::Acquire) { on_news(News::Gone) }
        }).map_err(|e| e.to_string())?;
        Ok(Running { orders, wanted })
    }
}

/// La copie de `program` dans `home`, refaite quand il change. Son contenu seul est repris, pas
/// ses attributs : une marque de téléchargement ferait examiner la copie comme un fichier inconnu.
fn placed(program: &Path, home: &Path) -> std::io::Result<PathBuf> {
    let name = program.file_name().unwrap_or("programme".as_ref()).to_owned();
    let (wanted, copy) = (std::fs::read(program)?, home.join(&name));
    if std::fs::read(&copy).is_ok_and(|now| now == wanted) { return Ok(copy) }
    std::fs::create_dir_all(home)?;
    let mut next = name;
    next.push(format!(".{}", std::process::id()));
    let next = home.join(next);
    let written = std::fs::write(&next, wanted)
        .and_then(|()| std::fs::set_permissions(&next, std::fs::Permissions::from_mode(0o755)))
        // Un nouveau fichier, jamais une réécriture : macOS garde en mémoire la signature de l'ancien.
        .and_then(|()| std::fs::rename(&next, &copy));
    if written.is_err() { let _ = std::fs::remove_file(&next); }
    written.map(|()| copy)
}

fn pipe() -> Result<(OwnedFd, OwnedFd), String> {
    let mut ends = [0; 2];
    // SAFETY: `ends` reçoit deux descripteurs neufs, aussitôt possédés.
    unsafe {
        if libc::pipe(ends.as_mut_ptr()) != 0 { return Err(std::io::Error::last_os_error().to_string()) }
        let (read, write) = (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1]));
        // Un terminal ou un agent lancé pendant ce temps n'en hérite pas.
        for end in [&read, &write] { libc::fcntl(end.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC); }
        // Un programme parti rend une erreur d'écriture au lieu d'un signal.
        libc::fcntl(write.as_raw_fd(), libc::F_SETNOSIGPIPE, 1);
        Ok((read, write))
    }
}

/// Lance `program` responsable de lui-même. Jamais autrement : rattaché à Inser, c'est Inser qui
/// demanderait le micro.
fn spawn_apart(program: &Path) -> Result<(libc::pid_t, File, File), String> {
    type Disclaim = unsafe extern "C" fn(*mut libc::posix_spawnattr_t, c_int) -> c_int;
    let path = CString::new(program.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let (orders_in, orders) = pipe()?;
    let (said, said_out) = pipe()?;
    let check = |code: c_int| if code == 0 { Ok(()) } else { Err(std::io::Error::from_raw_os_error(code).to_string()) };
    // SAFETY: attributs et actions initialisés puis détruits ici ; les chaînes vivent jusqu'au
    // retour ; le symbole, s'il existe, a cette signature depuis macOS 10.14.
    unsafe {
        let found = libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_spawnattrs_setdisclaim".as_ptr());
        if found.is_null() { return Err("responsibility_spawnattrs_setdisclaim".into()) }
        let disclaim: Disclaim = std::mem::transmute(found);
        let (mut attributes, mut actions) = (std::mem::zeroed(), std::mem::zeroed());
        check(libc::posix_spawnattr_init(&mut attributes))?;
        check(libc::posix_spawn_file_actions_init(&mut actions))?;
        let argv: [*mut c_char; 2] = [path.as_ptr().cast_mut(), std::ptr::null_mut()];
        let mut pid = 0;
        let spawned = check(disclaim(&mut attributes, 1))
            // Aucun fichier d'Inser ne passe au programme, hors les trois donnés ici.
            .and_then(|()| check(libc::posix_spawnattr_setflags(&mut attributes, libc::POSIX_SPAWN_CLOEXEC_DEFAULT as libc::c_short)))
            .and_then(|()| check(libc::posix_spawn_file_actions_adddup2(&mut actions, orders_in.as_raw_fd(), 0)))
            .and_then(|()| check(libc::posix_spawn_file_actions_adddup2(&mut actions, said_out.as_raw_fd(), 1)))
            .and_then(|()| check(libc::posix_spawn_file_actions_addopen(&mut actions, 2, c"/dev/null".as_ptr(), libc::O_WRONLY, 0)))
            .and_then(|()| check(libc::posix_spawn(&mut pid, path.as_ptr(), &actions, &attributes, argv.as_ptr(), *_NSGetEnviron())));
        libc::posix_spawn_file_actions_destroy(&mut actions);
        libc::posix_spawnattr_destroy(&mut attributes);
        spawned.map(|()| (pid, orders.into(), said.into()))
    }
}

unsafe extern "C" { fn _NSGetEnviron() -> *mut *const *mut c_char; }

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use super::*;
    use crate::protocol::Command;

    /// macOS examine un programme neuf avant de le lancer : plusieurs secondes sur une machine chargée.
    const SOON: Duration = Duration::from_secs(30);

    fn program(dir: &tempfile::TempDir, script: &str) -> PathBuf {
        let path = dir.path().join("écoute");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        path
    }

    #[test]
    fn it_runs_from_a_copy_that_follows_the_program() {
        let dir = tempfile::tempdir().unwrap();
        let (home, path) = (dir.path().join("données"), program(&dir, "un"));
        let copy = placed(&path, &home).unwrap();
        assert_eq!((copy.parent(), std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777), (Some(home.as_path()), 0o755));
        let before = std::fs::metadata(&copy).unwrap().modified().unwrap();
        assert_eq!(std::fs::metadata(placed(&path, &home).unwrap()).unwrap().modified().unwrap(), before, "inchangé");
        program(&dir, "deux");
        assert!(std::fs::read_to_string(placed(&path, &home).unwrap()).unwrap().contains("deux"));
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 1);
    }

    #[test]
    fn it_starts_at_the_first_order_and_starts_again_after_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        // Répond une fois, puis tombe.
        let path = program(&dir, r#"read order; echo '{"is":"listening","id":4}'; echo pas du json"#);
        let (tx, rx) = channel();
        let client: Client = Client::new(path, dir.path().join("données"), move |n| tx.send(n).unwrap());
        assert!(!client.running());
        for _ in 0..2 {
            client.send(&Command::Devices).unwrap();
            assert_eq!(rx.recv_timeout(SOON), Ok(News::Said(Event::Listening { id: 4 })));
            assert_eq!(rx.recv_timeout(SOON), Ok(News::Gone));
            client.stop();
        }
    }

    #[test]
    fn stopping_closes_its_input_and_says_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (left, path) = (dir.path().join("parti"), program(&dir, r#"while read order; do echo '{"is":"listening","id":1}'; done; touch "$(dirname "$0")/../parti""#));
        let (tx, rx) = channel();
        let client: Client = Client::new(path, dir.path().join("données"), move |n| tx.send(n).unwrap());
        client.send(&Command::Devices).unwrap();
        rx.recv_timeout(SOON).unwrap();
        client.stop();
        for _ in 0..100 { if left.exists() { break } std::thread::sleep(Duration::from_millis(20)); }
        assert!(left.exists() && rx.try_recv().is_err());
    }

    #[test]
    fn a_missing_program_is_an_error() {
        let client = Client::<Event>::new("/absent/écoute".into(), std::env::temp_dir().join("inser-voix-absente"), |_| {});
        assert!(client.send(&Command::Devices).is_err() && !client.running());
    }
}
