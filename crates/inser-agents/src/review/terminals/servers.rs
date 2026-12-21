//! US22 · T111 : les serveurs locaux d'une session, tels que la fiche les montre.
//!
//! - Propriété : un serveur descendant d'un terminal d'inser de la session lui appartient
//!   ([`TaskTerminals::server_owners`]) ; tout autre serveur est seulement observé et
//!   [`stop_owner`] n'en arrête aucun. L'arrêt passe toujours par la fermeture du terminal déjà
//!   géré, jamais par le processus observé.
//! - Fiche : [`ServerBoard`] date chaque relevé, ignore les réponses dépassées ou d'une autre
//!   session, invalide le dernier relevé après un refus, un âge trop grand ou un clic refusé, et
//!   garde l'adresse saisie à la main à part des observations.
//! - Lecture : [`read_servers`], [`check_server`] et [`check_manual`] passent par `inser-core`
//!   (`session_panel::servers`), sur le runtime de `Core`.

use std::collections::HashMap;
use std::future::Future;

use gpui_kit::{App, Global};
use inser_core::i18n::tr;
use inser_core::session_panel::servers::{parse_manual_url, survey_servers, verify_manual, verify_server};
use inser_core::tr_format;

pub use inser_core::session_panel::servers::{
    Doubt, Doubtful, LinkMode, ManualCheck, ManualMatch, ManualUrl, Observation, Ownership, ProcessIdentity, Protocol,
    Provenance, Refusal, SURVEY_FRESH_MS, ServerTarget, Survey, SurveyRequest, TerminalOwner, VerifiedLink,
};

use super::TaskTerminals;
#[cfg(test)]
use super::TermSession;

// ---------- propriété ----------

impl TaskTerminals {
    /// Raccord du lancement : le processus du shell `id` et l'instant au plus tard de sa
    /// création. Sans lui, le terminal ne détient aucun serveur (rien n'est déduit du numéro).
    pub fn set_terminal_process(&mut self, id: u64, pid: u32, not_after_ms: i64) {
        if let Some(s) = self.sessions.get_mut(&id).filter(|s| !s.exited && !s.disposed) {
            s.process = Some((pid, not_after_ms));
        }
    }

    /// Les terminaux en vie de `task_id` dont le processus est connu.
    pub fn server_owners(&self, task_id: &str) -> Vec<TerminalOwner> {
        let mut owners: Vec<TerminalOwner> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.task_id == task_id && !s.exited && !s.disposed)
            .filter_map(|(id, s)| s.process.map(|(pid, not_after_ms)| TerminalOwner { key: *id, pid, not_after_ms }))
            .collect();
        owners.sort_by_key(|o| o.key);
        owners
    }
}

/// Le terminal d'inser à fermer pour arrêter ce serveur ; `None` pour un serveur observé.
pub fn stop_owner(o: &Observation) -> Option<u64> {
    match o.ownership {
        Ownership::Terminal { owner } => Some(owner),
        Ownership::Observed => None,
    }
}

// ---------- lectures ----------

/// Un relevé pour `request`, sur le runtime de `Core`.
pub fn read_servers(cx: &App, request: SurveyRequest) -> impl Future<Output = Result<Survey, String>> + 'static {
    inser_ui::core::run(cx, move |_| survey_servers(request))
}

/// La relecture d'un clic.
pub fn check_server(cx: &App, request: SurveyRequest, target: ServerTarget) -> impl Future<Output = Result<VerifiedLink, Refusal>> + 'static {
    inser_ui::core::run(cx, move |_| verify_server(request, target))
}

/// Une adresse saisie, rapprochée d'un relevé tout juste pris.
pub fn check_manual(cx: &App, request: SurveyRequest, url: ManualUrl) -> impl Future<Output = ManualCheck> + 'static {
    inser_ui::core::run(cx, move |_| verify_manual(request, url))
}

/// Les derniers relevés par session, en mémoire seulement : revenir sur une fiche montre le
/// dernier relevé daté, sans lien, jusqu'à sa relecture.
#[derive(Default)]
pub struct LastSurveys(HashMap<String, Survey>);

impl Global for LastSurveys {}

impl LastSurveys {
    pub fn remember(cx: &mut App, survey: &Survey) {
        cx.default_global::<LastSurveys>().0.insert(survey.task_id.clone(), survey.clone());
    }

    pub fn last(cx: &App, task_id: &str) -> Option<Survey> {
        cx.try_global::<LastSurveys>()?.0.get(task_id).cloned()
    }
}

// ---------- la fiche ----------

/// Une ligne de serveur.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerRow {
    pub key: String,
    pub observation: Observation,
    /// Le lien peut être proposé : relevé actuel, adresse de boucle locale, aucun clic en cours.
    pub openable: bool,
    /// Le terminal d'inser qui détient ce serveur, sur un relevé actuel seulement.
    pub stop: Option<u64>,
}

/// La clé d'une ligne : l'identité du processus, pas seulement son numéro.
pub fn row_key(o: &Observation) -> String {
    format!("{}-{}-{}-{}", o.process.pid, o.process.started, o.port, o.address)
}

/// Les serveurs d'une fiche : dernier relevé, sa validité, les clics et l'adresse saisie.
#[derive(Debug, Default)]
pub struct ServerBoard {
    task_id: String,
    survey: Option<Survey>,
    /// Le relevé gardé a été lu ou confirmé par cette fiche, et rien ne l'a remis en cause.
    confirmed: bool,
    /// Raison de la dernière lecture refusée ; le relevé gardé n'est plus actuel.
    failure: Option<String>,
    generation: u64,
    reading: Option<u64>,
    checking: Option<(String, u64)>,
    manual: Option<ManualCheck>,
    manual_checking: Option<u64>,
    /// Résultat du dernier clic ; vrai : une erreur.
    pub message: Option<(String, bool)>,
}

impl ServerBoard {
    /// `previous` : le dernier relevé de la session, repris daté et sans lien.
    pub fn new(task_id: &str, previous: Option<Survey>) -> Self {
        Self { task_id: task_id.to_string(), survey: previous.filter(|s| s.task_id == task_id), ..Self::default() }
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    fn next(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    pub fn reading(&self) -> bool {
        self.reading.is_some()
    }

    /// Une lecture part ; seule sa réponse sera appliquée.
    pub fn begin_read(&mut self) -> u64 {
        let generation = self.next();
        self.reading = Some(generation);
        generation
    }

    /// La réponse de la lecture `generation` ; `false` : dépassée ou d'une autre session.
    pub fn apply_read(&mut self, generation: u64, result: Result<Survey, String>) -> bool {
        if self.reading != Some(generation) {
            return false;
        }
        match result {
            Ok(survey) if survey.task_id != self.task_id => return false,
            Ok(survey) => {
                self.survey = Some(survey);
                self.confirmed = true;
                self.failure = None;
                self.message = None;
            }
            Err(error) => self.failure = Some(error),
        }
        self.reading = None;
        self.checking = None;
        true
    }

    /// Le relevé peut encore ouvrir un lien.
    pub fn current(&self, now_ms: i64) -> bool {
        self.confirmed
            && self.failure.is_none()
            && self.survey.as_ref().is_some_and(|s| now_ms - s.taken_at_ms <= SURVEY_FRESH_MS)
    }

    pub fn rows(&self, now_ms: i64) -> Vec<ServerRow> {
        let current = self.current(now_ms);
        let Some(survey) = &self.survey else { return Vec::new() };
        survey
            .servers
            .iter()
            .map(|o| {
                let key = row_key(o);
                let checking = self.checking.as_ref().is_some_and(|(k, _)| *k == key);
                ServerRow {
                    openable: current && o.url.is_some() && !checking,
                    stop: stop_owner(o).filter(|_| current),
                    observation: o.clone(),
                    key,
                }
            })
            .collect()
    }

    pub fn doubtful(&self) -> &[Doubtful] {
        self.survey.as_ref().map_or(&[], |s| s.doubtful.as_slice())
    }

    pub fn unreadable(&self) -> usize {
        self.survey.as_ref().map_or(0, |s| s.unreadable)
    }

    /// L'état du relevé ; vrai : une alerte.
    pub fn status(&self, now_ms: i64) -> Option<(String, bool)> {
        let Some(survey) = &self.survey else {
            return Some(match &self.failure {
                Some(error) =>(tr_format!("Could not read local servers: {error}", "Serveurs locaux illisibles : {error}"), true),
                None => (tr("Reading local servers…", "Lecture des serveurs locaux…").into(), false),
            });
        };
        let age = age_label(now_ms, survey.taken_at_ms);
        if let Some(error) = &self.failure {
            return Some((tr_format!("Last read {age} · no longer current: {error}", "Dernier relevé {age} · invalidé : {error}"), true));
        }
        if !self.confirmed {
            return Some((tr_format!("Last read {age} · not checked since", "Dernier relevé {age} · non revérifié depuis"), false));
        }
        if !self.current(now_ms) {
            return Some((tr_format!("Last read {age} · refresh to check again", "Dernier relevé {age} · actualise pour revérifier"), false));
        }
        if survey.servers.is_empty() && survey.doubtful.is_empty() {
            return Some((tr("No local server found for this session", "Aucun serveur local trouvé pour cette session").into(), false));
        }
        Some((tr_format!("Read {age}", "Relevé {age}"), false))
    }

    /// Un clic sur `key` : la cible à revérifier, si le relevé est actuel et rien n'est en cours.
    pub fn begin_check(&mut self, key: &str) -> Option<(u64, ServerTarget)> {
        if self.checking.is_some() || !self.confirmed || self.failure.is_some() {
            return None;
        }
        let target = self.survey.as_ref()?.servers.iter().find(|o| row_key(o) == key && o.url.is_some()).map(ServerTarget::of)?;
        let generation = self.next();
        self.checking = Some((key.to_string(), generation));
        self.message = None;
        Some((generation, target))
    }

    /// La réponse d'un clic : l'adresse à ouvrir, ou rien. Un refus remet tout le relevé en
    /// cause jusqu'à la prochaine lecture.
    ///
    /// Limite connue, antérieure à SP-A02 et non corrigée (relevée par la revue RSP-R01) : la
    /// génération repart de zéro avec chaque tableau ([`ServerBoard::new`]). Si la fiche est
    /// recréée (fermée puis rouverte, changement de session puis retour) pendant qu'une
    /// vérification est en vol, la réponse de l'ancien tableau porte une génération que le
    /// nouveau peut avoir réutilisée, et elle est acceptée. Même fenêtre pour
    /// [`ServerBoard::apply_manual`]. Depuis SP-A02, la perte de la colonne ne recrée plus la
    /// fiche ; la correction (identifier chaque ouverture) reste à faire.
    pub fn apply_check(&mut self, generation: u64, result: Result<VerifiedLink, Refusal>) -> Option<String> {
        if self.checking.as_ref().map(|(_, g)| *g) != Some(generation) {
            return None;
        }
        self.checking = None;
        match result {
            Ok(link) if link.task_id == self.task_id && link.mode == LinkMode::Verified => Some(link.url),
            Ok(_) => {
                self.confirmed = false;
                self.message = Some((Refusal::Gone.text(), true));
                None
            }
            Err(refusal) => {
                self.confirmed = false;
                if let Refusal::Unreadable(error) = &refusal {
                    self.failure = Some(error.clone());
                }
                self.message = Some((refusal.text(), true));
                None
            }
        }
    }

    /// Une adresse saisie : refusée avec sa raison, ou à vérifier.
    pub fn submit_manual(&mut self, text: &str) -> Result<(u64, ManualUrl), String> {
        let url = parse_manual_url(text).map_err(|r| r.text().to_string())?;
        let generation = self.next();
        self.manual_checking = Some(generation);
        Ok((generation, url))
    }

    pub fn manual_pending(&self) -> bool {
        self.manual_checking.is_some()
    }

    /// La vérification `generation` d'une adresse saisie ; `false` : dépassée.
    pub fn apply_manual(&mut self, generation: u64, check: ManualCheck) -> bool {
        if self.manual_checking != Some(generation) || check.link.mode != LinkMode::Manual {
            return false;
        }
        self.manual_checking = None;
        self.manual = Some(check);
        true
    }

    pub fn manual(&self) -> Option<&ManualCheck> {
        self.manual.as_ref()
    }

    pub fn clear_manual(&mut self) {
        self.manual = None;
        self.manual_checking = None;
    }
}

// ---------- libellés ----------

/// L'âge d'un relevé.
pub fn age_label(now_ms: i64, at_ms: i64) -> String {
    let seconds = (now_ms - at_ms).max(0) / 1000;
    match seconds {
        0..60 => tr("just now", "à l’instant").into(),
        60..3600 => tr_format!("{} min ago", "il y a {} min", seconds / 60),
        _ => tr_format!("{} h ago", "il y a {} h", seconds / 3600),
    }
}

/// `hôte:port` du lien, sans schéma.
pub fn link_label(o: &Observation) -> String {
    o.url.as_deref().and_then(|u| u.split_once("://")).map_or_else(|| endpoint(&o.address, o.port), |(_, rest)| rest.to_string())
}

fn endpoint(address: &str, port: u16) -> String {
    if address.contains(':') { format!("[{address}]:{port}") } else { format!("{address}:{port}") }
}

/// L'adresse d'écoute réelle et le protocole, jamais sondé.
pub fn address_line(o: &Observation) -> String {
    let at = endpoint(&o.address, o.port);
    let generic = matches!(o.address.as_str(), "0.0.0.0" | "::");
    match (generic, o.protocol) {
        (true, Protocol::Unknown) => tr_format!(
            "Listens on {at} (all interfaces) · protocol not checked",
            "Écoute sur {at} (toutes les interfaces) · protocole non vérifié"
        ),
        (false, Protocol::Unknown) => tr_format!("Listens on {at} · protocol not checked", "Écoute sur {at} · protocole non vérifié"),
        (true, _) => tr_format!("Listens on {at} (all interfaces)", "Écoute sur {at} (toutes les interfaces)"),
        (false, _) => tr_format!("Listens on {at}", "Écoute sur {at}"),
    }
}

/// D'où vient l'attribution, et le processus.
pub fn provenance_line(o: &Observation) -> String {
    let process = tr_format!("{} (PID {})", "{} (PID {})", o.name, o.process.pid);
    match (&o.ownership, &o.provenance) {
        (Ownership::Terminal { owner }, _) => {
            tr_format!("Started from terminal {owner} of this session · {process}", "Lancé depuis le terminal {owner} de cette session · {process}")
        }
        (Ownership::Observed, Provenance::OwnFolder) => {
            tr_format!("Observed in this session’s folder · {process}", "Observé dans le dossier de la session · {process}")
        }
        (Ownership::Observed, Provenance::Ancestor { via, name }) => tr_format!(
            "Observed through its parent {name} (PID {}) · {process}",
            "Observé par son parent {name} (PID {}) · {process}",
            via.pid
        ),
    }
}

/// Une écoute de la session sans attribution.
pub fn doubt_line(d: &Doubtful) -> String {
    let at = endpoint(&d.address, d.port);
    tr_format!("{at} · not attributed: {}", "{at} · non attribué : {}", d.doubt.text())
}

/// Les processus que le relevé n'a pas pu lire.
pub fn unreadable_line(count: usize) -> Option<String> {
    (count > 0).then(|| match count {
        1 => tr("1 process could not be read: it is not attributed", "1 processus illisible : il n’est pas attribué").into(),
        n => tr_format!("{n} processes could not be read: none is attributed", "{n} processus illisibles : aucun n’est attribué"),
    })
}

/// Ce que le relevé dit d'une adresse saisie.
pub fn manual_line(check: &ManualCheck) -> String {
    match &check.matched {
        ManualMatch::Session { process, name } => tr_format!(
            "Entered manually · {name} (PID {}) of this session listens there",
            "Saisie manuelle · {name} (PID {}) de cette session y écoute",
            process.pid
        ),
        ManualMatch::Doubtful { doubt } => tr_format!("Entered manually · not attributed: {}", "Saisie manuelle · non attribuée : {}", doubt.text()),
        ManualMatch::NotObserved => tr(
            "Entered manually · no server of this session was found there",
            "Saisie manuelle · aucun serveur de cette session n’y a été trouvé",
        )
        .into(),
        ManualMatch::Unverified { reason } => tr_format!("Entered manually · not checked: {reason}", "Saisie manuelle · non vérifiée : {reason}"),
    }
}

#[cfg(test)]
#[path = "servers_tests.rs"]
mod tests;
