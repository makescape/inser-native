//! Les réglages de la voix, gardés dans `voice.json`. Les mêmes que ceux de T3 Code.
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use inser_agents::catalog::folder_key;
use inser_agents::derive::project_folder;
use inser_voice::protocol::{Microphone, SYSTEM_MICROPHONE};
use inser_voice::service::Service;
use inser_voice::text::{MAX_HEARD, MAX_TERMS, Term, same_spelling};
use serde::{Deserialize, Serialize};

/// Où la voix devient du texte.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Transcriber {
    /// Pas de dictée : aucun micro dans les consignes.
    Off,
    #[default]
    ThisComputer,
    /// L'écoute de macOS 26, sur cet ordinateur aussi.
    Apple,
    // Les services en ligne : l'enregistrement leur est envoyé.
    Openai,
    Xai,
    Openrouter,
    Elevenlabs,
}

impl Transcriber {
    /// Le service à qui part la voix. `None` : elle reste sur cet ordinateur.
    pub fn service(self) -> Option<Service> {
        Some(match self {
            Self::Openai => Service::Openai, Self::Xai => Service::Xai, Self::Openrouter => Service::Openrouter, Self::Elevenlabs => Service::Elevenlabs,
            Self::Off | Self::ThisComputer | Self::Apple => return None,
        })
    }
    pub fn of(service: Service) -> Self {
        match service { Service::Openai => Self::Openai, Service::Xai => Self::Xai, Service::Openrouter => Self::Openrouter, Service::Elevenlabs => Self::Elevenlabs }
    }
}

/// Ce que fait le raccourci de la dictée.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShortcutMode {
    /// Un appui bref commence ou termine ; maintenu, il écoute le temps de l'appui.
    #[default]
    Auto,
    Hold,
    Toggle,
}

/// Au bout de combien de temps sans dictée la mémoire du modèle est rendue.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Unload { Never, Immediately, Min2, Min5, Min10, #[default] Min15, Hour1 }

impl Unload {
    pub const ALL: [Self; 7] = [Self::Never, Self::Immediately, Self::Min2, Self::Min5, Self::Min10, Self::Min15, Self::Hour1];

    pub fn after(self) -> Option<Duration> {
        let minutes = match self { Self::Never => return None, Self::Immediately => 0, Self::Min2 => 2, Self::Min5 => 5, Self::Min10 => 10, Self::Min15 => 15, Self::Hour1 => 60 };
        Some(Duration::from_secs(minutes * 60))
    }
}

/// Le nettoyage du texte dicté par un modèle.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CleanUp {
    pub on: bool,
    /// Tout absent : un modèle rapide, sur ton compte principal.
    pub engine: Option<String>,
    pub account: Option<String>,
    pub model: Option<String>,
    /// Tes consignes, à la place de celles d'origine.
    pub custom: bool,
    pub instructions: String,
    /// Ce que tu dis pour te reprendre.
    pub cue: String,
}

/// Les consignes gardées, en caractères ; le mot de reprise aussi.
pub const MAX_INSTRUCTIONS: usize = 10_000;
pub const MAX_CUE: usize = 50;

/// Avec quoi une réponse se lit à voix haute.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reader {
    /// Aucun bouton sous les réponses.
    #[default]
    Off,
    /// Les voix du système.
    System,
    /// Un modèle de voix téléchargé, qui parle sur cet ordinateur.
    Local,
    // Les services en ligne : le texte leur est envoyé.
    Xai,
    Openrouter,
    Elevenlabs,
}

impl Reader {
    /// Le service à qui part le texte. `None` : il reste sur cet ordinateur.
    pub fn service(self) -> Option<Service> {
        Some(match self { Self::Xai => Service::Xai, Self::Openrouter => Service::Openrouter, Self::Elevenlabs => Service::Elevenlabs, Self::Off | Self::System | Self::Local => return None })
    }
    /// OpenAI ne parle pas ici : voir [`Service::SPEAKS`].
    pub fn of(service: Service) -> Self {
        match service { Service::Xai => Self::Xai, Service::Openrouter => Self::Openrouter, Service::Elevenlabs => Self::Elevenlabs, Service::Openai => Self::Off }
    }
}

/// Les vitesses proposées, en pour cent.
pub const SPEEDS: [u16; 4] = [75, 100, 125, 150];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReadAloud {
    pub with: Reader,
    /// Le modèle qui parle, chez un service ou sur cet ordinateur. `None` : celui de départ.
    pub model: Option<String>,
    /// `None` : la voix du système, ou la première du modèle.
    pub voice: Option<String>,
    pub speed: u16,
    pub skip_code: bool,
}

impl Default for ReadAloud { fn default() -> Self { Self { with: Reader::default(), model: None, voice: None, speed: 100, skip_code: true } } }

/// Un micro de la liste. L'identifiant vide est celui du système.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chosen { pub id: String, pub name: String }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct VoiceSettings {
    pub transcriber: Transcriber,
    /// `None` : le modèle conseillé.
    pub model: Option<String>,
    /// Le modèle d'OpenRouter. `None` : celui de départ.
    pub openrouter_model: Option<String>,
    /// Joindre le son au message au lieu de le transcrire, quand le modèle de l'agent écoute.
    pub raw_audio: bool,
    /// `None` : le modèle reconnaît la langue.
    pub language: Option<String>,
    pub translate: bool,
    /// Le premier micro branché sert. Le micro du système y est toujours : [`Self::order`].
    pub microphones: Vec<Chosen>,
    pub shortcut: ShortcutMode,
    pub terms: Vec<Term>,
    /// Les termes propres à un projet, par dossier.
    pub project_terms: BTreeMap<String, Vec<Term>>,
    pub live: bool,
    pub skip_silence: bool,
    pub skip_hesitations: bool,
    /// `auto`, `cpu`, ou `gpu:` et l'identifiant d'une carte.
    pub hardware: String,
    pub unload: Unload,
    pub read_aloud: ReadAloud,
    pub clean_up: CleanUp,
}

pub const AUTO: &str = "auto";
pub const CPU: &str = "cpu";

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            transcriber: Transcriber::default(), model: None, openrouter_model: None, raw_audio: false, language: None, translate: false, microphones: Vec::new(), shortcut: ShortcutMode::default(),
            terms: Vec::new(), project_terms: BTreeMap::new(), live: true, skip_silence: true, skip_hesitations: true, hardware: AUTO.into(), unload: Unload::default(), read_aloud: ReadAloud::default(), clean_up: CleanUp::default(),
        }
    }
}

/// Le dossier d'un projet, le même depuis toutes ses copies de travail.
pub fn project_key(project: &str) -> String { folder_key(&project_folder(project)) }

impl VoiceSettings {
    /// Absent : les réglages de départ. Illisible aussi, mais le fichier est d'abord mis de côté :
    /// le prochain choix l'écraserait, dictionnaire compris.
    pub fn read(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else { return Self::default() };
        serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            let _ = std::fs::copy(path, path.with_extension("json.illisible"));
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)? }
        let next = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&next, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&next, path).inspect_err(|_| { let _ = std::fs::remove_file(&next); })
    }

    /// La liste des micros, le préféré d'abord, celui du système compris une seule fois.
    pub fn order(&self) -> Vec<Chosen> {
        let mut order: Vec<Chosen> = Vec::new();
        for m in &self.microphones {
            if !order.iter().any(|known| known.id == m.id) { order.push(m.clone()) }
        }
        if !order.iter().any(|m| m.id == SYSTEM_MICROPHONE) { order.push(Chosen { id: SYSTEM_MICROPHONE.into(), name: String::new() }) }
        order
    }

    /// Ajoute les micros vus pour la première fois sous celui du système, et reprend leurs noms.
    pub fn remember(&mut self, connected: &[Microphone]) {
        let mut order = self.order();
        let mut at = order.iter().position(|m| m.id == SYSTEM_MICROPHONE).map_or(0, |i| i + 1);
        for m in connected {
            match order.iter_mut().find(|known| known.id == m.id) {
                Some(known) => known.name.clone_from(&m.name),
                None => {
                    order.insert(at, Chosen { id: m.id.clone(), name: m.name.clone() });
                    at += 1;
                }
            }
        }
        self.microphones = order;
    }

    pub fn prefer_microphone(&mut self, id: &str) {
        let mut order = self.order();
        if let Some(from) = order.iter().position(|m| m.id == id) {
            let first = order.remove(from);
            order.insert(0, first);
            self.microphones = order;
        }
    }

    pub fn move_microphone(&mut self, id: &str, up: bool) {
        let mut order = self.order();
        if let Some(from) = order.iter().position(|m| m.id == id) {
            let to = if up { from.saturating_sub(1) } else { (from + 1).min(order.len() - 1) };
            order.swap(from, to);
            self.microphones = order;
        }
    }

    /// Les termes d'une dictée : ceux du projet, puis les tiens. Une écriture n'y est qu'une fois.
    pub fn terms_for(&self, project: Option<&str>) -> Vec<Term> {
        let own = project.and_then(|p| self.project_terms.get(&project_key(p)));
        let mut all = Vec::new();
        for term in own.into_iter().flatten().chain(&self.terms) { let _ = add_term(&mut all, term.clone(), false); }
        all
    }
}

/// Ce qui empêche d'ajouter un terme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused { Known, Full }

fn known(terms: &[Term], word: &str) -> bool {
    terms.iter().any(|t| std::iter::once(&t.term).chain(&t.heard).any(|w| same_spelling(w, word)))
}

/// Ajoute un terme. Déjà là, il reçoit ses nouvelles variantes. Une écriture qui sert déjà
/// ailleurs est refusée, ou retirée si `strict` est faux : elle aurait deux corrections.
pub fn add_term(terms: &mut Vec<Term>, mut term: Term, strict: bool) -> Result<(), Refused> {
    if let Some(at) = terms.iter().position(|t| same_spelling(&t.term, &term.term)) {
        if term.heard.is_empty() { return Err(Refused::Known) }
        for heard in term.heard { add_variant(terms, at, heard)?; }
        return Ok(());
    }
    if known(terms, &term.term) { return Err(Refused::Known) }
    let before = term.heard.len();
    term.heard.retain(|h| !known(terms, h) && !same_spelling(h, &term.term));
    if strict && term.heard.len() < before { return Err(Refused::Known) }
    if terms.len() >= MAX_TERMS { return Err(Refused::Full) }
    terms.push(term);
    Ok(())
}

pub fn add_variant(terms: &mut [Term], at: usize, heard: String) -> Result<(), Refused> {
    if known(terms, &heard) { return Err(Refused::Known) }
    let Some(term) = terms.get_mut(at) else { return Ok(()) };
    if term.heard.len() >= MAX_HEARD { return Err(Refused::Full) }
    term.heard.push(heard);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_voice::text::parse_term;

    fn mic(id: &str, name: &str) -> Microphone { Microphone { id: id.into(), name: name.into(), default: false } }
    fn ids(s: &VoiceSettings) -> Vec<String> { s.order().into_iter().map(|m| m.id).collect() }

    #[test]
    fn dev_ins_309_les_micros_gardent_leur_ordre() {
        let mut s = VoiceSettings::default();
        assert_eq!(ids(&s), [""]);
        s.remember(&[mic("mac", "Mac"), mic("usb", "USB")]);
        assert_eq!(ids(&s), ["", "mac", "usb"], "un micro découvert ne passe pas devant celui du système");
        s.move_microphone("usb", true);
        s.move_microphone("usb", true);
        s.move_microphone("usb", true);
        assert_eq!(ids(&s), ["usb", "", "mac"]);
        s.remember(&[mic("mac", "MacBook"), mic("casque", "Casque")]);
        assert_eq!(ids(&s), ["usb", "", "casque", "mac"], "débranché, il garde sa place");
        assert_eq!(s.order()[3].name, "MacBook");
        s.prefer_microphone("mac");
        assert_eq!(ids(&s), ["mac", "usb", "", "casque"]);
        s.prefer_microphone("");
        s.microphones.retain(|m| m.id != "usb");
        assert_eq!(ids(&s), ["", "mac", "casque"]);
        s.microphones.clear();
        assert_eq!(ids(&s), [""]);
    }

    #[test]
    fn dev_ins_309_une_ecriture_n_a_qu_une_correction() {
        let term = |s: &str| parse_term(s).unwrap();
        let mut terms = vec![term("API REST = appli rest")];
        assert_eq!(add_term(&mut terms, term("api rest"), true), Err(Refused::Known));
        assert_eq!(add_term(&mut terms, term("Appli Rest"), true), Err(Refused::Known));
        assert_eq!(add_term(&mut terms, term("Autre = appli rest"), true), Err(Refused::Known));
        assert_eq!(add_term(&mut terms, term("API REST = après-reste"), true), Ok(()));
        assert_eq!((terms.len(), terms[0].heard.len()), (1, 2));
        for i in 0..6 { add_variant(&mut terms, 0, format!("v{i}")).unwrap(); }
        assert_eq!(add_variant(&mut terms, 0, "de trop".into()), Err(Refused::Full));
        for i in 1..MAX_TERMS { add_term(&mut terms, term(&format!("terme {i}")), true).unwrap(); }
        assert_eq!(add_term(&mut terms, term("de trop"), true), Err(Refused::Full));
    }

    #[test]
    fn dev_ins_309_le_dictionnaire_du_projet_passe_d_abord() {
        let term = |s: &str| parse_term(s).unwrap();
        let mut s = VoiceSettings { terms: vec![term("Kernel = colonel"), term("Facture")], ..Default::default() };
        s.project_terms.insert(project_key("/dev/atelier"), vec![term("Colonel"), term("Alembic = alambic")]);
        let of = |p| s.terms_for(p).into_iter().map(|t| (t.term, t.heard)).collect::<Vec<_>>();
        assert_eq!(of(None), [("Kernel".into(), vec!["colonel".into()]), ("Facture".into(), vec![])]);
        let project = of(Some("/dev/atelier"));
        assert_eq!(project.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["Colonel", "Alembic", "Kernel", "Facture"]);
        assert!(project[2].1.is_empty(), "« colonel » est un vrai mot de ce projet");
    }

    #[test]
    fn dev_ins_309_les_reglages_se_relisent() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("profil/voice.json");
        assert_eq!(VoiceSettings::read(&file), VoiceSettings::default());
        // Un choix fait avant les services en ligne garde son sens.
        assert_eq!(serde_json::from_str::<VoiceSettings>(r#"{"transcriber":"this-computer"}"#).unwrap(), VoiceSettings::default());
        assert!(Service::ALL.iter().all(|s| Transcriber::of(*s).service() == Some(*s)) && Transcriber::Apple.service().is_none());
        let s = VoiceSettings { transcriber: Transcriber::Openrouter, raw_audio: true, unload: Unload::Min2, shortcut: ShortcutMode::Hold, model: Some("x".into()), ..Default::default() };
        s.save(&file).unwrap();
        assert_eq!(VoiceSettings::read(&file), s);
        std::fs::write(&file, "{ abîmé").unwrap();
        assert_eq!(VoiceSettings::read(&file), VoiceSettings::default());
        assert_eq!(std::fs::read_to_string(dir.path().join("profil/voice.json.illisible")).unwrap(), "{ abîmé");
        assert_eq!((Unload::Never.after(), Unload::Immediately.after(), Unload::default().after()), (None, Some(Duration::ZERO), Some(Duration::from_secs(900))));
    }
}
