//! Les voix locales de T3 Code : des modèles qui parlent sur cet ordinateur, et la bibliothèque
//! audio.cpp qui les fait parler. Chaque fichier est figé à une taille et une empreinte. La
//! bibliothèque, prise avec la première voix, est celle que T3 Code compile et publie ; elle n'est
//! signée par aucune équipe, seule son empreinte dit d'où elle vient.
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::store::{Failed, Pinned, Progress, Store};

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Asset { pub filename: String, pub url: String, pub size: u64, pub sha256: String }

impl Pinned for Asset {
    fn filename(&self) -> &str { &self.filename }
    fn url(&self) -> String { self.url.clone() }
    fn size(&self) -> u64 { self.size }
    fn sha256(&self) -> &str { &self.sha256 }
}

/// Un enregistrement de quelqu'un, que le modèle imite, et ce qui y est dit.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Clip { #[serde(flatten)] pub file: Asset, pub text: String }

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Voice { pub id: String, pub name: Option<String>, pub file: Option<Asset>, pub clip: Option<Clip> }

impl Voice {
    pub fn name(&self) -> &str { self.name.as_deref().unwrap_or(&self.id) }

    /// La langue que trahit son nom : `ff_siwis`, `fr_male`, `FrenchWaiter`. `None` : elle les
    /// parle toutes, ou ne le dit pas.
    pub fn language(&self) -> Option<&'static str> {
        const NAMES: [(&str, &str); 16] = [
            ("english", "en"), ("french", "fr"), ("german", "de"), ("spanish", "es"), ("italian", "it"), ("portuguese", "pt"), ("arabic", "ar"), ("chinese", "zh"),
            ("dutch", "nl"), ("hindi", "hi"), ("indonesian", "id"), ("japanese", "ja"), ("korean", "ko"), ("polish", "pl"), ("russian", "ru"), ("turkish", "tr"),
        ];
        let id = self.id.to_lowercase();
        if let Some((prefix, _)) = id.split_once('_') && let &[first, second] = prefix.as_bytes() {
            if matches!(second, b'f' | b'm') {
                return Some(match first { b'a' | b'b' => "en", b'e' => "es", b'f' => "fr", b'h' => "hi", b'i' => "it", b'j' => "ja", b'p' => "pt", b'z' => "zh", _ => return None });
            }
            return NAMES.iter().map(|n| n.1).find(|code| *code == prefix);
        }
        NAMES.iter().find(|(name, _)| id.starts_with(name)).map(|n| n.1)
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub name: String,
    pub description: String,
    pub description_fr: String,
    pub recommended: bool,
    /// Sur la carte graphique, il se tait.
    pub cpu_only: bool,
    pub file: Asset,
    pub languages: Vec<String>,
    /// Il lui faut les données d'eSpeak pour prononcer.
    pub espeak: bool,
    /// Il refuse les émojis et certains signes.
    pub plain: bool,
    pub takes_language: bool,
    pub names_voice: bool,
    /// Où lui donner le texte de l'enregistrement imité.
    pub clip_text: Option<String>,
    pub options: BTreeMap<String, String>,
    /// La première sert au départ.
    pub voices: Vec<Voice>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Runtime { #[serde(flatten)] pub file: Asset, pub library: String, pub metal: bool }

#[derive(Deserialize)]
struct Catalog { runtimes: BTreeMap<String, Runtime>, espeak: Asset, aligner: Asset, models: Vec<Model> }

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| serde_json::from_str(include_str!("voices.json")).expect("catalogue des voix"));

/// Le premier est celui de départ.
pub fn models() -> &'static [Model] { &CATALOG.models }
pub fn model(id: &str) -> Option<&'static Model> { models().iter().find(|m| m.id == id) }

/// Ce qui situe chaque mot dans un son dont le service ou le modèle ne dit rien. De Meta, sous
/// licence CC BY-NC 4.0 : sans usage commercial.
pub fn aligner() -> &'static Asset { &CATALOG.aligner }

/// `None` : aucune voix locale sur ce système.
pub fn runtime() -> Option<&'static Runtime> {
    if !cfg!(target_os = "macos") { return None }
    CATALOG.runtimes.get(if cfg!(target_arch = "aarch64") { "darwin-arm64" } else { "darwin-x64" })
}

impl Model {
    fn files(&self) -> Vec<&'static dyn Pinned> where Self: 'static {
        // Le catalogue vit autant que le programme.
        let model = model(&self.id).expect("un modèle du catalogue");
        let mut files: Vec<&'static dyn Pinned> = vec![&model.file];
        for voice in &model.voices {
            if let Some(file) = &voice.file { files.push(file) }
            if let Some(clip) = &voice.clip { files.push(&clip.file) }
        }
        if model.espeak { files.push(&CATALOG.espeak) }
        files
    }
    /// Celle qu'on a choisie, sinon la première qui parle cette langue, sinon la première.
    pub fn voice_for(&self, chosen: Option<&str>, language: &str) -> &Voice {
        self.voices.iter().find(|v| Some(v.id.as_str()) == chosen).or_else(|| self.voices.iter().find(|v| v.language() == Some(language))).unwrap_or(&self.voices[0])
    }
    pub fn voice(&self, id: Option<&str>) -> &Voice { self.voices.iter().find(|v| Some(v.id.as_str()) == id).unwrap_or(&self.voices[0]) }
}

/// Ce que le programme de lecture doit ouvrir pour parler.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Paths {
    pub library: PathBuf,
    pub metal: bool,
    pub model: PathBuf,
    /// Les données d'eSpeak, et le dossier où audio.cpp les déplie.
    pub espeak: Option<(PathBuf, PathBuf)>,
    pub voice: Option<PathBuf>,
}

/// À prendre : une voix, ou ce qui situe les mots.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wanted { Model(&'static Model), Timing }

impl Wanted {
    fn files(self) -> Vec<&'static dyn Pinned> { match self { Self::Model(m) => m.files(), Self::Timing => vec![aligner()] } }
}

#[derive(Debug, Clone)]
pub struct Shelf { store: Store, home: PathBuf }

/// Écrit en dernier : un dossier sans lui est une extraction interrompue.
const COMPLETE: &str = ".complet";

impl Shelf {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        Self { store: Store::new(home.join("models")), home }
    }

    fn runtime_dir(&self, runtime: &Runtime) -> PathBuf { self.home.join("runtime").join(runtime.file.filename.trim_end_matches(".tar.gz")) }

    fn library(&self) -> Option<PathBuf> {
        let runtime = runtime()?;
        let dir = self.runtime_dir(runtime);
        let library = dir.join(&runtime.library);
        (dir.join(COMPLETE).is_file() && library.is_file()).then_some(library)
    }

    fn missing(&self, wanted: Wanted) -> Vec<&'static dyn Pinned> { wanted.files().into_iter().filter(|f| self.store.installed(*f).is_none()).collect() }

    pub fn ready(&self, wanted: Wanted) -> bool { self.library().is_some() && self.missing(wanted).is_empty() }

    /// Les octets à télécharger, bibliothèque comprise si elle manque.
    pub fn to_fetch(&self, wanted: Wanted) -> u64 {
        self.missing(wanted).iter().map(|f| f.size()).sum::<u64>() + if self.library().is_none() { runtime().map_or(0, |r| r.file.size) } else { 0 }
    }

    pub fn size(&self, wanted: Wanted) -> u64 { wanted.files().iter().map(|f| f.size()).sum() }

    /// `None` : pas encore téléchargé.
    pub fn paths(&self, model: &Model, voice: Option<&str>) -> Option<Paths> {
        let installed = |f: &Asset| self.store.installed(f);
        let voice = model.voice(voice);
        let voice = match voice.file.as_ref().or(voice.clip.as_ref().map(|c| &c.file)) { Some(file) => Some(installed(file)?), None => None };
        Some(Paths {
            library: self.library()?, metal: runtime()?.metal && !model.cpu_only, model: installed(&model.file)?,
            espeak: if model.espeak { Some((installed(&CATALOG.espeak)?, self.cache())) } else { None }, voice,
        })
    }

    /// Le modèle qui situe les mots, s'il est là.
    pub fn timing(&self) -> Option<Paths> {
        Some(Paths { library: self.library()?, metal: runtime()?.metal, model: self.store.installed(aligner())?, espeak: None, voice: None })
    }

    /// eSpeak coupe un chemin de plus de 160 octets, et audio.cpp allonge encore le nôtre.
    fn cache(&self) -> PathBuf {
        let usual = self.home.join("cache");
        if usual.as_os_str().len() + 60 < 160 { usual } else { std::env::temp_dir().join("inser-espeak") }
    }

    /// Bloquant. `progress` : les octets reçus sur ceux à recevoir, et si un fichier se vérifie.
    pub fn install(&self, wanted: Wanted, cancel: &AtomicBool, mut progress: impl FnMut(u64, u64, bool)) -> Result<(), Failed> {
        let runtime = runtime().ok_or_else(|| Failed::Disk("audio.cpp".into()))?;
        let total = self.to_fetch(wanted);
        let mut done = 0;
        let mut fetch = |file: &dyn Pinned, done: u64| self.store.download(file, cancel, |p| match p {
            Progress::Received(n) => progress(done + n, total, false),
            Progress::Checking => progress(done + file.size(), total, true),
        });
        if self.library().is_none() {
            let archive = fetch(&runtime.file, done)?;
            done += runtime.file.size;
            self.unpack(runtime, &archive).map_err(|e| Failed::Disk(e.to_string()))?;
            let _ = self.store.remove(&runtime.file);
        }
        for file in self.missing(wanted) {
            fetch(file, done)?;
            done += file.size();
        }
        Ok(())
    }

    /// Le tar du système ; le dossier n'apparaît sous son nom qu'entier.
    fn unpack(&self, runtime: &Runtime, archive: &Path) -> io::Result<()> {
        let dir = self.runtime_dir(runtime);
        let staging = dir.with_extension(format!("{}.part", std::process::id()));
        fs::create_dir_all(&staging)?;
        let done = Command::new("/usr/bin/tar").arg("-xf").arg(archive).arg("-C").arg(&staging).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status()
            .and_then(|s| if s.success() && staging.join(&runtime.library).is_file() { Ok(()) } else { Err(io::Error::other("tar")) })
            .and_then(|()| fs::write(staging.join(COMPLETE), ""))
            .and_then(|()| match fs::remove_dir_all(&dir) { Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e), _ => fs::rename(&staging, &dir) });
        if done.is_err() { let _ = fs::remove_dir_all(&staging); }
        done?;
        // Une version précédente ne servira plus.
        for old in fs::read_dir(self.home.join("runtime"))?.flatten().filter(|e| e.path() != dir) { let _ = fs::remove_dir_all(old.path()); }
        Ok(())
    }

    /// Efface une voix, mais pas ce dont une autre se sert ; la bibliothèque part avec la dernière.
    pub fn remove(&self, wanted: Wanted) -> io::Result<()> {
        let others: Vec<Wanted> = models().iter().map(Wanted::Model).chain([Wanted::Timing]).filter(|w| *w != wanted && self.store.installed(w.files()[0]).is_some()).collect();
        let shared: Vec<&str> = others.iter().flat_map(|w| w.files()).map(|f| f.filename()).collect();
        for file in wanted.files() { if !shared.contains(&file.filename()) { self.store.remove(file)? } }
        if others.is_empty() {
            for dir in ["runtime", "cache"] { match fs::remove_dir_all(self.home.join(dir)) { Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e), _ => {} } }
        }
        Ok(())
    }

    /// Prend les voix d'un fichier ou d'un dossier de ce disque, et rend les modèles trouvés.
    pub fn adopt(&self, source: &Path, cancel: &AtomicBool) -> Result<Vec<&'static Model>, Failed> {
        let files: Vec<&dyn Pinned> = models().iter().flat_map(|m| m.files()).collect();
        let taken = self.store.take(source, &files, cancel)?;
        Ok(models().iter().filter(|m| taken.iter().any(|i| files[*i].filename() == m.file.filename)).collect())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn every_voice_is_pinned_and_keeps_its_own_file() {
        let mut seen: HashMap<&str, &str> = HashMap::new();
        for m in models() {
            assert!(!m.voices.is_empty() && !m.languages.is_empty() && !m.description.is_empty() && !m.description_fr.is_empty(), "{}", m.id);
            assert!(m.voices.iter().filter(|v| v.clip.is_some()).count() % m.voices.len() == 0, "{}", m.id);
            for f in m.files() {
                assert!(f.url().starts_with("https://") && !f.url().contains("/main/") && f.sha256().len() == 64 && f.size() > 0, "{}", f.url());
                assert!(!f.filename().contains(['/', '\\']), "{}", f.filename());
                assert_eq!(*seen.entry(f.filename()).or_insert(f.sha256()), f.sha256(), "{} : deux fichiers, un nom", f.filename());
            }
        }
        assert_eq!((models().len(), models()[0].id.as_str()), (42, "kokoro-82m"));
        assert!(models().iter().filter(|m| m.languages.iter().any(|l| l == "fr")).count() > 10);
        assert!(CATALOG.runtimes.values().all(|r| r.file.filename.ends_with(".tar.gz") && r.file.url.starts_with("https://github.com/pingdotgg/audio.cpp/releases/")));
    }

    #[test]
    fn a_reply_is_read_by_a_voice_of_its_language() {
        let first = |id: &str, chosen, language| model(id).unwrap().voice_for(chosen, language).id.clone();
        assert_eq!((first("kokoro-82m", None, "fr"), first("kokoro-82m", None, "en"), first("kokoro-82m", None, "de")), ("ff_siwis".into(), "af_heart".into(), "af_heart".into()));
        assert_eq!(first("kokoro-82m", Some("am_puck"), "fr"), "am_puck");
        assert!(first("voxtral-4b", None, "fr").starts_with("fr_") && first("kitten-tts-2", None, "fr").starts_with("French"));
        assert_eq!((first("supertonic-3", None, "fr"), first("kokoro-82m", Some("partie"), "it")), ("F1".into(), "if_sara".into()));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_voice_leaves_only_with_what_nobody_else_needs() {
        let dir = tempfile::tempdir().unwrap();
        let shelf = Shelf::new(dir.path());
        let (kokoro, piper, qwen) = (model("kokoro-82m").unwrap(), model("piper-lessac").unwrap(), model("qwen3-tts-0.6b").unwrap());
        let put = |wanted: Wanted| for f in wanted.files() {
            fs::create_dir_all(dir.path().join("models")).unwrap();
            fs::File::create(dir.path().join("models").join(f.filename())).unwrap().set_len(f.size()).unwrap();
        };
        put(Wanted::Model(kokoro));
        assert!(!shelf.ready(Wanted::Model(kokoro)) && shelf.paths(kokoro, None).is_none(), "sans la bibliothèque, rien ne parle");
        let runtime = runtime().unwrap();
        assert_eq!(shelf.to_fetch(Wanted::Model(kokoro)), runtime.file.size);
        let library = shelf.runtime_dir(runtime).join(&runtime.library);
        fs::create_dir_all(library.parent().unwrap()).unwrap();
        fs::write(&library, "").unwrap();
        assert!(!shelf.ready(Wanted::Model(kokoro)), "une extraction interrompue ne compte pas");
        fs::write(shelf.runtime_dir(runtime).join(COMPLETE), "").unwrap();
        assert!(shelf.ready(Wanted::Model(kokoro)));
        let paths = shelf.paths(kokoro, Some("ff_siwis")).unwrap();
        assert!(paths.espeak.is_some() && paths.voice.is_none());
        put(Wanted::Model(piper));
        put(Wanted::Model(qwen));
        assert!(shelf.paths(qwen, Some("male-1")).unwrap().voice.unwrap().ends_with("audio-t3-2026.11.17-voice-male-1.wav"));
        shelf.remove(Wanted::Model(kokoro)).unwrap();
        assert!(!shelf.ready(Wanted::Model(kokoro)) && shelf.ready(Wanted::Model(piper)), "eSpeak reste pour Piper");
        shelf.remove(Wanted::Model(piper)).unwrap();
        assert!(shelf.library().is_some());
        shelf.remove(Wanted::Model(qwen)).unwrap();
        assert!(shelf.library().is_none() && fs::read_dir(dir.path().join("models")).unwrap().count() == 0);
    }

    /// Avec le vrai réseau, à la demande : `INSER_VOICES_HOME` dit où, `INSER_VOICES` lesquelles.
    #[cfg(target_os = "macos")]
    #[test]
    fn real_voices_install_when_asked() {
        let (Some(home), Ok(wanted)) = (std::env::var_os("INSER_VOICES_HOME"), std::env::var("INSER_VOICES")) else { return };
        let shelf = Shelf::new(PathBuf::from(home));
        for id in wanted.split(',') {
            let wanted = if id == "timing" { Wanted::Timing } else { Wanted::Model(model(id).unwrap()) };
            let mut last = 0;
            shelf.install(wanted, &AtomicBool::new(false), |got, total, _| { assert!(got >= last && got <= total, "{got} {last} {total}"); last = got }).unwrap();
            assert!(shelf.ready(wanted) && shelf.to_fetch(wanted) == 0);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_broken_archive_installs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let shelf = Shelf::new(dir.path());
        let archive = dir.path().join("abîmée");
        fs::write(&archive, "pas une archive").unwrap();
        assert!(shelf.unpack(runtime().unwrap(), &archive).is_err() && shelf.library().is_none());
        assert_eq!(fs::read_dir(dir.path().join("runtime")).unwrap().count(), 0);
    }
}
