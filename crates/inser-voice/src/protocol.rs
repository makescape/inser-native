//! Une ligne JSON par message : les ordres sur l'entrée du programme, les nouvelles sur sa sortie.
//! Le son n'y passe jamais.
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Command {
    /// Charge le modèle d'écoute et, s'il est là, le détecteur de silence. `hardware` : `auto`,
    /// `cpu` ou `gpu:` suivi de l'identifiant d'une carte.
    Load { model: PathBuf, silence: Option<PathBuf>, hardware: String },
    Start { id: u64, microphones: Vec<String>, speech: Speech },
    /// Essaie le micro : dix secondes au plus, à réécouter. Rien n'est transcrit.
    Test { id: u64, microphones: Vec<String> },
    /// Termine l'écoute et transcrit.
    Stop { id: u64 },
    /// Jette ce qui a été dit.
    Cancel { id: u64 },
    /// Fait entendre l'essai du micro, depuis cette seconde.
    Play { from: f32 },
    Pause,
    /// Oublie l'essai du micro.
    Forget,
    /// Les micros et les cartes graphiques, et ce que macOS a décidé. N'ouvre rien, ne demande rien.
    Devices,
}

/// Comment transcrire une dictée.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Speech {
    /// `None` : le modèle la reconnaît.
    pub language: Option<String>,
    pub vocabulary: Vec<String>,
    /// Écrire en anglais ce qui est dit dans une autre langue.
    pub translate: bool,
    /// Transcrire pendant l'écoute, sans attendre Stop.
    pub live: bool,
    pub skip_silence: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "kebab-case")]
pub enum Event {
    Loaded { backend: String },
    Listening { id: u64 },
    /// Le volume, de 0 à 1.
    Level { id: u64, value: f32 },
    /// L'écoute a atteint sa durée maximale : la transcription commence.
    Full { id: u64 },
    /// Ce qui est déjà entendu : une part sûre, et une que la suite peut changer.
    Heard { id: u64, sure: String, maybe: String },
    Text { id: u64, text: String },
    /// `id` nul : le chargement du modèle.
    Failed { id: Option<u64>, why: Failure, detail: String },
    /// L'essai du micro est prêt à être réécouté.
    Recorded { id: u64, seconds: f32 },
    /// Où en est la réécoute.
    Playing { at: f32, on: bool },
    Devices { devices: Vec<Microphone>, access: Access, cards: Vec<Card> },
}

/// Ce qu'Inser apprend du programme.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    Said(Event),
    /// Il s'est arrêté sans qu'on le lui demande.
    Gone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Failure {
    MicrophoneBlocked,
    MicrophoneMissing,
    MicrophoneDisconnected,
    MicrophoneFailed,
    PlaybackFailed,
    ModelFailed,
    TranscriptionFailed,
    NoSpeech,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Access { Granted, Blocked, Unknown }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Microphone {
    /// L'identifiant stable de CoreAudio, pas un numéro de session.
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// Une carte graphique qui peut transcrire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card { pub id: String, pub name: String }

/// Le micro du système, dans une liste de micros.
pub const SYSTEM_MICROPHONE: &str = "";

/// Le premier micro branché de la liste. `None` : celui du système, qui l'est toujours.
pub fn first_connected<'a>(wanted: &'a [String], connected: &[Microphone]) -> Option<&'a str> {
    wanted.iter().map(String::as_str)
        .find(|id| *id == SYSTEM_MICROPHONE || connected.iter().any(|m| m.id == *id))
        .filter(|id| *id != SYSTEM_MICROPHONE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_message_is_one_readable_line() {
        let start = Command::Start { id: 3, microphones: vec!["usb".into(), "".into()], speech: Speech { language: Some("fr".into()), vocabulary: vec!["API REST".into()], ..Default::default() } };
        let line = serde_json::to_string(&start).unwrap();
        assert!(line.starts_with(r#"{"do":"start","id":3,"microphones":["usb",""],"speech":{"language":"fr","vocabulary":["API REST"],"#), "{line}");
        assert_eq!(serde_json::from_str::<Command>(&line).unwrap(), start);
        assert_eq!(serde_json::from_str::<Command>(r#"{"do":"pause"}"#).unwrap(), Command::Pause);
        let failed = Event::Failed { id: Some(3), why: Failure::NoSpeech, detail: "deux\nlignes".into() };
        let line = serde_json::to_string(&failed).unwrap();
        assert!(!line.contains('\n') && line.contains(r#""why":"no-speech""#), "{line}");
        assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), failed);
    }

    #[test]
    fn the_first_connected_microphone_is_used() {
        let plugged = [Microphone { id: "intégré".into(), name: "Mac".into(), default: true }, Microphone { id: "usb".into(), name: "USB".into(), default: false }];
        let of = |ids: &[&str]| first_connected(&ids.iter().map(|i| i.to_string()).collect::<Vec<_>>(), &plugged).map(str::to_owned);
        assert_eq!(of(&["casque", "usb", ""]).as_deref(), Some("usb"));
        assert_eq!(of(&["casque", "", "usb"]), None, "celui du système passe avant");
        assert_eq!((of(&["casque"]), of(&[])), (None, None));
    }
}
