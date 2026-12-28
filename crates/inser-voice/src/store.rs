//! Les modèles sur le disque : téléchargement repris là où il s'est arrêté, empreinte vérifiée
//! avant tout usage.
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::catalog::Model;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    Cancelled,
    /// Le réseau ou le serveur ; ce qui est arrivé reste, la prochaine fois reprend là.
    Network(String),
    /// Ni la taille ni l'empreinte attendues : le fichier est jeté.
    Altered,
    Disk(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress { Received(u64), Checking }

#[derive(Debug, Clone)]
pub struct Store { dir: PathBuf }

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self { Self { dir: dir.into() } }

    fn path(&self, model: &Model) -> PathBuf { self.dir.join(model.file) }
    fn partial(&self, model: &Model) -> PathBuf { self.dir.join(format!("{}.part", model.file)) }

    /// Le fichier vérifié. Il n'arrive sous ce nom qu'après son empreinte ; sa taille dit s'il a
    /// été abîmé depuis.
    pub fn installed(&self, model: &Model) -> Option<PathBuf> {
        let path = self.path(model);
        fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == model.size).then_some(path)
    }

    /// Déjà reçu d'un téléchargement interrompu.
    pub fn received(&self, model: &Model) -> u64 {
        fs::metadata(self.partial(model)).map_or(0, |m| m.len()).min(model.size)
    }

    pub fn remove(&self, model: &Model) -> io::Result<()> {
        for path in [self.path(model), self.partial(model)] {
            match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    /// Bloquant : à appeler hors du fil de l'interface.
    pub fn download(&self, model: &Model, cancel: &AtomicBool, progress: impl FnMut(Progress)) -> Result<PathBuf, Failed> {
        self.download_from(&model.url(), model, cancel, progress)
    }

    fn download_from(&self, url: &str, model: &Model, cancel: &AtomicBool, mut progress: impl FnMut(Progress)) -> Result<PathBuf, Failed> {
        if let Some(path) = self.installed(model) { return Ok(path) }
        let disk = |e: io::Error| Failed::Disk(e.to_string());
        fs::create_dir_all(&self.dir).map_err(disk)?;
        let partial = self.partial(model);
        if fs::metadata(&partial).is_ok_and(|m| m.len() > model.size) { fs::remove_file(&partial).map_err(disk)? }
        let mut idle = 0;
        while self.received(model) < model.size {
            let before = self.received(model);
            let error = match fetch(url, &partial, model.size, cancel, &mut progress) {
                Ok(()) => String::new(),
                Err(Failed::Network(error)) => error,
                Err(other) => return Err(other),
            };
            if self.received(model) >= model.size { break }
            // Tant que des octets arrivent, une coupure n'est pas un échec.
            idle = if self.received(model) > before { 0 } else { idle + 1 };
            if idle >= 3 { return Err(Failed::Network(error)) }
        }
        progress(Progress::Checking);
        let good = fs::metadata(&partial).is_ok_and(|m| m.len() == model.size) && digest(&partial, cancel)? == model.sha256;
        if !good {
            let _ = fs::remove_file(&partial);
            return Err(Failed::Altered);
        }
        let path = self.path(model);
        fs::rename(&partial, &path).map_err(disk)?;
        Ok(path)
    }
}

/// Le curl du système, par son chemin complet.
fn curl() -> PathBuf {
    #[cfg(windows)]
    { PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32").join("curl.exe") }
    #[cfg(not(windows))]
    { PathBuf::from("/usr/bin/curl") }
}

fn fetch(url: &str, output: &Path, size: u64, cancel: &AtomicBool, progress: &mut impl FnMut(Progress)) -> Result<(), Failed> {
    let mut command = Command::new(curl());
    command
        .args(["--disable", "--fail", "--silent", "--show-error", "--location", "--proto-redir", "=https"])
        .args(["--proto", if cfg!(test) { "=file" } else { "=https" }])
        // Pas de durée totale : 700 Mo sur une petite ligne. Une ligne morte s'arrête en 30 s.
        .args(["--connect-timeout", "20", "--speed-limit", "1", "--speed-time", "30", "--continue-at", "-"])
        .arg("--max-filesize").arg(size.to_string())
        .arg("--output").arg(output).arg(url)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().map_err(|e| Failed::Network(e.to_string()))?;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Failed::Cancelled);
        }
        progress(Progress::Received(fs::metadata(output).map_or(0, |m| m.len())));
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(150)),
            Err(e) => return Err(Failed::Network(e.to_string())),
        }
    };
    if status.success() { return Ok(()) }
    let mut said = String::new();
    if let Some(pipe) = child.stderr.take() { let _ = pipe.take(400).read_to_string(&mut said); }
    let said = said.trim().trim_start_matches("curl: ").to_owned();
    // 23 : écriture refusée (disque plein, dossier protégé).
    Err(if status.code() == Some(23) { Failed::Disk(said) } else { Failed::Network(said) })
}

fn digest(path: &Path, cancel: &AtomicBool) -> Result<String, Failed> {
    let disk = |e: io::Error| Failed::Disk(e.to_string());
    let mut file = File::open(path).map_err(disk)?;
    let mut context = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = vec![0; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) { return Err(Failed::Cancelled) }
        let n = file.read(&mut buffer).map_err(disk)?;
        if n == 0 { break }
        context.update(&buffer[..n]);
    }
    Ok(context.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::catalog::SILENCE;

    fn lab(content: &[u8]) -> (tempfile::TempDir, Store, Model, String) {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::write(&source, content).unwrap();
        let sha: &'static str = digest(&source, &AtomicBool::new(false)).unwrap().leak();
        let model = Model { file: "essai.gguf", size: content.len() as u64, sha256: sha, ..SILENCE };
        let store = Store::new(dir.path().join("modèles"));
        (dir, store, model, format!("file://{}", source.display()))
    }
    static GO: AtomicBool = AtomicBool::new(false);

    #[test]
    fn a_download_is_checked_then_found_again() {
        let (_dir, store, model, url) = lab(&[7; 5000]);
        assert_eq!(store.installed(&model), None);
        let mut seen = Vec::new();
        let path = store.download_from(&url, &model, &GO, |p| seen.push(p)).unwrap();
        assert_eq!(fs::read(&path).unwrap(), [7; 5000]);
        assert_eq!(seen.last(), Some(&Progress::Checking));
        assert_eq!(store.installed(&model), Some(path));
        // Déjà là : aucun transfert, même sans réseau.
        assert!(store.download_from("file:///absent", &model, &GO, |_| panic!("rien à recevoir")).is_ok());
        store.remove(&model).unwrap();
        store.remove(&model).unwrap();
        assert_eq!(store.installed(&model), None);
    }

    #[test]
    fn an_interrupted_download_resumes() {
        let content: Vec<u8> = (0..9000u32).map(|i| i as u8).collect();
        let (_dir, store, model, url) = lab(&content);
        fs::create_dir_all(&store.dir).unwrap();
        fs::write(store.partial(&model), &content[..4000]).unwrap();
        assert_eq!(store.received(&model), 4000);
        let path = store.download_from(&url, &model, &GO, |_| {}).unwrap();
        assert_eq!(fs::read(path).unwrap(), content);
    }

    #[test]
    fn an_altered_file_is_never_installed() {
        let (_dir, store, mut model, url) = lab(&[1; 3000]);
        model.sha256 = SILENCE.sha256;
        assert_eq!(store.download_from(&url, &model, &GO, |_| {}), Err(Failed::Altered));
        assert_eq!((store.installed(&model), store.received(&model)), (None, 0));
    }

    #[test]
    fn a_failure_or_a_cancel_keeps_what_arrived() {
        let (_dir, store, model, url) = lab(&[2; 3000]);
        fs::create_dir_all(&store.dir).unwrap();
        fs::write(store.partial(&model), [2; 1000]).unwrap();
        assert!(matches!(store.download_from("file:///absent", &model, &GO, |_| {}), Err(Failed::Network(why)) if !why.is_empty()));
        assert_eq!(store.download_from(&url, &model, &AtomicBool::new(true), |_| {}), Err(Failed::Cancelled));
        assert_eq!(store.received(&model), 1000);
    }
}
