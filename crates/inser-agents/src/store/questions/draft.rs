//! Une demande, un brouillon privé. Rien ne part au moteur à l'ouverture du fichier.

use std::collections::BTreeSet;

use gpui_kit::App;
use inser_core::i18n::tr;
use serde::{Deserialize, Serialize};

use crate::compose::excerpts::digest;
use crate::harness::{Question, QuestionAnswers, QuestionRequest};
use crate::persist::{Storage, storage};
use crate::store::{AgentsStore, HarnessLink};

#[cfg(test)]
mod tests;

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    /// Le rang suivant la dernière option représente le champ libre.
    pub choices: BTreeSet<usize>,
    pub other: String,
}

impl Reply {
    pub fn choose(&mut self, q: &Question, index: usize) {
        if index > q.options.len() || self.choices.remove(&index) {
            return;
        }
        if !q.multi_select {
            self.choices.clear();
        }
        self.choices.insert(index);
    }

    pub fn values(&self, q: &Question) -> Result<Vec<String>, String> {
        let mut values = Vec::new();
        for &i in &self.choices {
            let value = match q.options.get(i) {
                Some(option) => option.label.as_str(),
                None if self.other.trim().is_empty() => return Err(tr("Enter your answer or uncheck “Other”.", "Précise ta réponse ou décoche « Autre ».").into()),
                None => self.other.trim(),
            };
            if !values.iter().any(|v| v == value) {
                values.push(value.to_string());
            }
        }
        Ok(values)
    }
}

pub struct QuestionDraft {
    pub request: QuestionRequest,
    pub page: usize,
    pub replies: Vec<Reply>,
    profile: Option<String>,
    generation: u64,
    revision: Option<u64>,
    warning: Option<Warning>,
}

impl QuestionDraft {
    pub fn new(request: QuestionRequest) -> Self {
        let replies = request.questions.iter().map(|_| Reply::default()).collect();
        Self { request, page: 0, replies, profile: None, generation: 0, revision: None, warning: None }
    }

    pub fn count(&self) -> usize {
        self.replies.iter().filter(|reply| !reply.choices.is_empty()).count()
    }

    /// Après un retour en arrière, une réponse inachevée plus loin ne bloque pas la navigation.
    pub fn answers_through(&self, page: usize) -> Result<QuestionAnswers, String> {
        let mut answers = QuestionAnswers::new();
        for (q, reply) in self.request.questions.iter().zip(&self.replies).take(page + 1) {
            let values = reply.values(q)?;
            if !values.is_empty() {
                answers.insert(q.id.clone(), values);
            }
        }
        self.request.validate_answers(&answers)?;
        Ok(answers)
    }
}

// Quatre réponses libres de 2 000 caractères, même avec l'échappement JSON.
// Une saisie plus longue reste modifiable dans la carte.
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy)]
enum Warning {
    Unavailable,
    Conflict,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    binding: String,
    revision: u64,
    page: usize,
    replies: Vec<Reply>,
}

impl Saved {
    fn fits(&self, request: &QuestionRequest) -> bool {
        self.page < request.questions.len() && self.replies.len() == request.questions.len()
            && self.replies.iter().zip(&request.questions).all(|(reply, q)| {
                (q.multi_select || reply.choices.len() <= 1) && reply.choices.iter().all(|i| *i <= q.options.len())
            })
    }
}

fn profile(s: &AgentsStore) -> Option<String> {
    // Une identité manquante ne doit jamais devenir une clé commune à deux profils.
    (s.connected && s.link == HarnessLink::Ready && s.connected_profile().is_some()
        && s.rpc_protocol == Some(4) && !s.is_bash() && s.read_only_service().is_none())
        .then(|| s.draft_profile())
}

fn key(profile: &str, task_id: &str) -> String {
    format!("question-v1-{}", digest(&format!("{profile}\0{task_id}")))
}

// L'ordre des questions et des choix compte. Ne pas recopier le texte du moteur ni le chemin.
fn binding(profile: &str, request: &QuestionRequest) -> String {
    digest(&serde_json::to_string(&(profile, request)).expect("demande sérialisable"))
}

fn read(storage: &Storage, key: &str) -> Result<Option<Saved>, Warning> {
    let text = match storage.key_path(key) {
        Some(path) => {
            if std::fs::symlink_metadata(&path).is_ok_and(|meta| !meta.is_file()) {
                return Err(Warning::Unavailable);
            }
            inser_core::backend::preview::launch::read_private(&path, MAX_BYTES as u64).map_err(|_| Warning::Unavailable)?
        }
        None => storage.try_get(key).map_err(|_| Warning::Unavailable)?,
    };
    text.map(|text| {
        if text.len() > MAX_BYTES {
            return Err(Warning::Unavailable);
        }
        serde_json::from_str(&text).map_err(|_| Warning::Unavailable)
    }).transpose()
}

impl QuestionDraft {
    pub fn open(request: QuestionRequest, s: &AgentsStore, cx: &App) -> Self {
        let mut d = Self::new(request);
        d.profile = profile(s);
        d.generation = s.rt.generation;
        if let Some(profile) = &d.profile && d.current(s) {
            match read(&storage(cx), &key(profile, &d.request.task_id)) {
                Ok(Some(saved)) => {
                    d.revision = Some(saved.revision);
                    if saved.binding == binding(profile, &d.request) {
                        if saved.fits(&d.request) {
                            d.page = saved.page;
                            d.replies = saved.replies;
                        } else {
                            d.warning = Some(Warning::Unavailable);
                        }
                    }
                }
                Ok(None) => {}
                Err(error) => d.warning = Some(error),
            }
        }
        d
    }

    pub fn current(&self, s: &AgentsStore) -> bool {
        self.generation == s.rt.generation && s.questions.get(&self.request.id) == Some(&self.request)
            && self.profile == profile(s)
    }

    pub fn warning(&self) -> Option<&'static str> {
        self.warning.map(|error| match error {
            Warning::Unavailable => tr(
                "Local saving unavailable. Keep this question open until you answer.",
                "Sauvegarde locale indisponible. Garde cette question ouverte jusqu’à l’envoi.",
            ),
            Warning::Conflict => tr(
                "Another window saved a newer answer. Your changes here are not saved.",
                "Une autre fenêtre a enregistré une réponse plus récente. Ta saisie ici n’est pas enregistrée.",
            ),
        })
    }

    pub fn save(&mut self, s: &AgentsStore, cx: &App) {
        if !self.current(s) || s.answering_question(&self.request.id) {
            return;
        }
        let Some(profile) = &self.profile else { return };
        match self.write(&storage(cx), profile) {
            Ok(revision) => {
                self.revision = Some(revision);
                self.warning = None;
            }
            Err(error) => self.warning = Some(error),
        }
    }

    fn write(&self, storage: &Storage, profile: &str) -> Result<u64, Warning> {
        let key = key(profile, &self.request.task_id);
        let _guard = storage.guard(&key).map_err(|_| Warning::Unavailable)?;
        // Les fenêtres GPUI partagent la même entité. Deux processus peuvent avoir lu
        // deux révisions différentes avant le transfert du rôle d'écriture.
        if read(storage, &key)?.map(|saved| saved.revision) != self.revision {
            return Err(Warning::Conflict);
        }
        if self.replies.iter().any(|r| r.other.len() > MAX_BYTES) {
            return Err(Warning::Unavailable);
        }
        let saved = Saved {
            binding: binding(profile, &self.request),
            revision: rand::random(),
            page: self.page,
            replies: self.replies.clone(),
        };
        if serde_json::to_vec(&saved).map_err(|_| Warning::Unavailable)?.len() > MAX_BYTES {
            return Err(Warning::Unavailable);
        }
        storage.set_private_durable(&key, &saved).map_err(|_| Warning::Unavailable)?;
        Ok(saved.revision)
    }
}

impl AgentsStore {
    /// Sans demande précise, seule la suppression confirmée de la session peut tout retirer.
    pub(in crate::store) fn forget_question_draft(&self, task_id: &str, request: Option<&QuestionRequest>, cx: &mut App) {
        let Some(profile) = profile(self) else { return };
        let storage = storage(cx);
        let key = key(&profile, task_id);
        // Une session qui n'a jamais eu de brouillon n'a pas besoin de fichier de verrou.
        if storage.key_path(&key).is_some_and(|path| matches!(path.try_exists(), Ok(false))) {
            return;
        }
        let remove = || -> Result<(), Warning> {
            let _guard = storage.guard(&key).map_err(|_| Warning::Unavailable)?;
            if let Some(request) = request && read(&storage, &key)?.is_none_or(|r| r.binding != binding(&profile, request)) {
                return Ok(());
            }
            storage.remove(&key).map_err(|_| Warning::Unavailable)
        };
        if remove().is_err() {
            Self::toast(cx, tr("Could not remove the saved answer.", "Impossible d’effacer la réponse enregistrée."), crate::toasts::Tone::Warning);
        }
    }
}
