//! Une ligne JSON par message : les ordres sur l'entrée du programme, les nouvelles sur sa sortie.
//! Le son n'y passe jamais.
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Command {
    /// Charge le modèle d'écoute et, s'il est là, le détecteur de silence.
    Load { model: PathBuf, silence: Option<PathBuf> },
    Start { id: u64, device: Option<String>, language: Option<String>, vocabulary: Vec<String> },
    /// Termine l'écoute et transcrit.
    Stop { id: u64 },
    /// Jette ce qui a été dit.
    Cancel { id: u64 },
    /// Les micros branchés, et ce que macOS a décidé. N'ouvre rien, ne demande rien.
    Devices,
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
    Text { id: u64, text: String },
    /// `id` nul : le chargement du modèle.
    Failed { id: Option<u64>, why: Failure, detail: String },
    Devices { devices: Vec<Microphone>, access: Access },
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_message_is_one_readable_line() {
        let start = Command::Start { id: 3, device: None, language: Some("fr".into()), vocabulary: vec!["API REST".into()] };
        let line = serde_json::to_string(&start).unwrap();
        assert_eq!(line, r#"{"do":"start","id":3,"device":null,"language":"fr","vocabulary":["API REST"]}"#);
        assert_eq!(serde_json::from_str::<Command>(&line).unwrap(), start);
        let failed = Event::Failed { id: Some(3), why: Failure::NoSpeech, detail: "deux\nlignes".into() };
        let line = serde_json::to_string(&failed).unwrap();
        assert!(!line.contains('\n') && line.contains(r#""why":"no-speech""#), "{line}");
        assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), failed);
    }
}
