//! Les modèles sur le disque : téléchargement repris là où il s'est arrêté, empreinte vérifiée
//! avant tout usage.
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::catalog::Model;

/// Un fichier à prendre, figé à une taille et une empreinte.
pub trait Pinned {
    /// Son nom ici, sans dossier.
    fn filename(&self) -> &str;
    fn url(&self) -> String;
    fn size(&self) -> u64;
    fn sha256(&self) -> &str;
}

impl<P: Pinned> Pinned for std::sync::LazyLock<P> {
    fn filename(&self) -> &str { (**self).filename() }
    fn url(&self) -> String { (**self).url() }
    fn size(&self) -> u64 { (**self).size() }
    fn sha256(&self) -> &str { (**self).sha256() }
}

impl Pinned for Model {
    fn filename(&self) -> &str { &self.filename }
    fn url(&self) -> String { Model::url(self) }
    fn size(&self) -> u64 { self.size }
    fn sha256(&self) -> &str { &self.sha256 }
}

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

    fn path(&self, file: &dyn Pinned) -> PathBuf { self.dir.join(file.filename()) }
    fn partial(&self, file: &dyn Pinned) -> PathBuf { self.dir.join(format!("{}.part", file.filename())) }

    /// Le fichier vérifié. Il n'arrive sous ce nom qu'après son empreinte ; sa taille dit s'il a
    /// été abîmé depuis.
    pub fn installed(&self, file: &dyn Pinned) -> Option<PathBuf> {
        let path = self.path(file);
        fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == file.size()).then_some(path)
    }

    /// Déjà reçu d'un téléchargement interrompu.
    pub fn received(&self, file: &dyn Pinned) -> u64 {
        fs::metadata(self.partial(file)).map_or(0, |m| m.len()).min(file.size())
    }

    pub fn remove(&self, file: &dyn Pinned) -> io::Result<()> {
        for path in [self.path(file), self.partial(file)] {
            match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    /// Bloquant : à appeler hors du fil de l'interface.
    pub fn download(&self, file: &dyn Pinned, cancel: &AtomicBool, progress: impl FnMut(Progress)) -> Result<PathBuf, Failed> {
        if let Some(found) = hugging_face_copy(&file.url()) && self.take(&found, &[file], cancel).is_ok_and(|taken| !taken.is_empty()) {
            return Ok(self.path(file));
        }
        self.download_from(&file.url(), file, cancel, progress)
    }

    /// Prend les modèles de `source`, un fichier ou un dossier où les chercher, et rend ceux
    /// qu'il a pris. L'original reste en place ; sur le même disque, la copie n'occupe rien.
    pub fn adopt(&self, source: &Path, models: &[Model], cancel: &AtomicBool) -> Result<Vec<String>, Failed> {
        let files: Vec<&dyn Pinned> = models.iter().map(|m| m as &dyn Pinned).collect();
        Ok(self.take(source, &files, cancel)?.into_iter().map(|i| models[i].id.clone()).collect())
    }

    /// Le rang de chaque fichier pris parmi `files`.
    pub fn take(&self, source: &Path, files: &[&dyn Pinned], cancel: &AtomicBool) -> Result<Vec<usize>, Failed> {
        let disk = |e: io::Error| Failed::Disk(e.to_string());
        fs::metadata(source).map_err(disk)?;
        fs::create_dir_all(&self.dir).map_err(disk)?;
        let mut taken = Vec::new();
        for (file, size) in files_under(source) {
            for (i, wanted) in files.iter().enumerate().filter(|(_, f)| f.size() == size) {
                let wanted = *wanted;
                if self.installed(wanted).is_some() || taken.contains(&i) { continue }
                let copy = self.dir.join(format!("{}.copy", wanted.filename()));
                // C'est la copie qui est vérifiée : l'original peut changer entre-temps.
                let good = fs::copy(&file, &copy).map_err(disk).and_then(|_| digest(&copy, cancel));
                if good.as_ref().is_ok_and(|sum| sum == wanted.sha256()) {
                    fs::rename(&copy, self.path(wanted)).map_err(disk)?;
                    let _ = fs::remove_file(self.partial(wanted));
                    taken.push(i);
                } else {
                    let _ = fs::remove_file(&copy);
                    good?;
                }
            }
        }
        Ok(taken)
    }

    fn download_from(&self, url: &str, file: &dyn Pinned, cancel: &AtomicBool, mut progress: impl FnMut(Progress)) -> Result<PathBuf, Failed> {
        if let Some(path) = self.installed(file) { return Ok(path) }
        let disk = |e: io::Error| Failed::Disk(e.to_string());
        fs::create_dir_all(&self.dir).map_err(disk)?;
        let partial = self.partial(file);
        if fs::metadata(&partial).is_ok_and(|m| m.len() > file.size()) { fs::remove_file(&partial).map_err(disk)? }
        let mut idle = 0;
        while self.received(file) < file.size() {
            let before = self.received(file);
            let error = match fetch(url, &partial, file.size(), cancel, &mut progress) {
                Ok(()) => String::new(),
                Err(Failed::Network(error)) => error,
                Err(other) => return Err(other),
            };
            if self.received(file) >= file.size() { break }
            // Tant que des octets arrivent, une coupure n'est pas un échec.
            idle = if self.received(file) > before { 0 } else { idle + 1 };
            if idle >= 3 { return Err(Failed::Network(error)) }
        }
        progress(Progress::Checking);
        let good = fs::metadata(&partial).is_ok_and(|m| m.len() == file.size()) && digest(&partial, cancel)? == file.sha256();
        if !good {
            let _ = fs::remove_file(&partial);
            return Err(Failed::Altered);
        }
        let path = self.path(file);
        fs::rename(&partial, &path).map_err(disk)?;
        Ok(path)
    }
}

/// Les fichiers d'un dossier, sans se perdre dans un disque entier.
fn files_under(source: &Path) -> Vec<(PathBuf, u64)> {
    let (mut found, mut left, mut waiting) = (Vec::new(), 5_000, vec![(source.to_owned(), 0)]);
    while let Some((path, depth)) = waiting.pop() {
        // Suit les liens : le cache de Hugging Face n'est fait que de liens.
        let Ok(about) = fs::metadata(&path) else { continue };
        if about.is_file() { found.push((path, about.len())) }
        else if about.is_dir() && depth < 5 {
            for entry in fs::read_dir(&path).into_iter().flatten().flatten() {
                if left == 0 { return found }
                left -= 1;
                waiting.push((entry.path(), depth + 1));
            }
        }
    }
    found
}

/// Le même fichier, déjà pris par un autre outil dans le cache de Hugging Face.
fn hugging_face_copy(url: &str) -> Option<PathBuf> {
    let mut parts = url.strip_prefix("https://huggingface.co/")?.splitn(5, '/');
    let (author, repository, _resolve, revision, file) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let cache = std::env::var_os("HF_HOME").map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?).join(".cache/huggingface")))?;
    let file = cache.join("hub").join(format!("models--{author}--{repository}")).join("snapshots").join(revision).join(file);
    file.is_file().then_some(file)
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
        .args(["--proto", if cfg!(test) { "=file,https" } else { "=https" }])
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
        let sha256 = digest(&source, &AtomicBool::new(false)).unwrap();
        let model = Model { filename: "essai.gguf".into(), size: content.len() as u64, sha256, ..SILENCE.clone() };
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
        model.sha256 = SILENCE.sha256.clone();
        assert_eq!(store.download_from(&url, &model, &GO, |_| {}), Err(Failed::Altered));
        assert_eq!((store.installed(&model), store.received(&model)), (None, 0));
    }

    #[test]
    fn a_model_already_on_the_disk_is_taken_after_its_check() {
        let (dir, store, model, _) = lab(&[3; 4000]);
        let other = Model { id: "autre".into(), filename: "autre.gguf".into(), sha256: SILENCE.sha256.clone(), ..model.clone() };
        let folder = dir.path().join("ailleurs/profond");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("sans rapport.bin"), [3; 4001]).unwrap();
        let wanted = [other, model.clone()];
        assert_eq!(store.adopt(&folder, &wanted, &GO), Ok(vec![]));
        fs::write(folder.join("renommé"), [3; 4000]).unwrap();
        assert_eq!(store.adopt(&dir.path().join("ailleurs"), &wanted, &GO), Ok(vec![model.id.clone()]));
        assert_eq!(fs::read(store.installed(&model).unwrap()).unwrap(), [3; 4000]);
        assert!(folder.join("renommé").exists(), "l'original reste");
        assert_eq!(fs::read_dir(&store.dir).unwrap().count(), 1, "aucune copie refusée ne traîne");
        assert_eq!(store.adopt(&folder, &wanted, &GO), Ok(vec![]), "déjà installé");
        assert!(matches!(store.adopt(Path::new("/absent"), &wanted, &GO), Err(Failed::Disk(_))));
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
