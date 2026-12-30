//! Ce qu'Inser et le programme de lecture se disent, une ligne de JSON par message. Ce programme
//! ne connaît pas le micro : il reçoit un texte, le fait dire et dit où il en est.
use serde::{Deserialize, Serialize};

use crate::protocol::Failure;
use crate::secret::Secret;
use crate::service::Service;
use crate::voices::Paths;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "kebab-case")]
pub enum Order {
    /// Dit `text` à la place de ce qui se disait. `speed` : en pour cent. `timing` : le modèle qui
    /// situe les mots, quand rien d'autre ne le fait.
    Say { run: u64, text: String, with: Mouth, speed: u16, timing: Option<Paths> },
    /// Charge un modèle local sans rien dire : le pointeur arrive sur le bouton.
    Warm { with: Mouth },
    Pause,
    Resume,
    /// Change la vitesse de ce qui se dit, sans le reprendre.
    Speed { speed: u16 },
    Stop,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "who", rename_all = "kebab-case")]
pub enum Mouth {
    /// Un modèle du catalogue, sur ce Mac.
    Local { model: String, voice: Option<String>, paths: Paths },
    /// Un service en ligne : le texte lui est envoyé, morceau par morceau.
    Service { service: Service, model: Option<String>, voice: Option<String>, key: Secret },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "is", rename_all = "kebab-case")]
pub enum Told {
    /// Les premiers mots s'entendent.
    Started { run: u64 },
    /// Le mot qui commence, en unités UTF-16 du texte donné.
    Word { run: u64, at: usize },
    Done { run: u64 },
    Failed { run: u64, why: Failure, detail: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_order_never_shows_its_key() {
        let say = Order::Say { run: 1, text: "Oui.\nNon.".into(), with: Mouth::Service { service: Service::Xai, model: None, voice: Some("eve".into()), key: Secret::parse("cle-d-essai").unwrap() }, speed: 125, timing: None };
        let line = serde_json::to_string(&say).unwrap();
        assert!(!line.contains('\n') && line.contains("cle-d-essai") && !format!("{say:?}").contains("cle-d-essai"));
        assert_eq!(serde_json::from_str::<Order>(&line).unwrap(), say);
        assert_eq!(serde_json::to_string(&Told::Word { run: 1, at: 4 }).unwrap(), r#"{"is":"word","run":1,"at":4}"#);
    }
}
