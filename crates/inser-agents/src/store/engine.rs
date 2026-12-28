//! Changer le moteur d'une session ouverte (termorcharness, `harness_send` avec `engine`,
//! annoncé par `engineSwitchProtocol` ≥ 1 dans `harness_status`).
//!
//! Le compositeur retient un moteur pour le PROCHAIN message de la session
//! ([`AgentsStore::engine_choice`], comme le mode d'autorisation) avec le modèle, l'effort et le
//! mode rapide de ce moteur. Règles :
//!
//! - Un moteur à plusieurs comptes se choisit avec son compte : changer de compte sur le même
//!   moteur suit exactement le même chemin (le harness relance le moteur sur l'autre compte).
//! - Un message part avec le moteur choisi au moment de SON ENVOI, pas de son écriture : un
//!   message mis en file avant le choix part sur le moteur choisi, avec le modèle et l'effort
//!   retenus pour ce moteur ; un choix annulé avant son envoi le laisse sur le moteur de la
//!   session. Un message ne porte jamais le modèle d'un autre moteur que celui sur lequel il part
//!   ([`send_target`]).
//! - Le choix tient jusqu'à ce qu'un message admis l'emporte ; un refus (tour qui démarre entre
//!   le choix et l'envoi, moteur qui ne démarre pas, …) le laisse pour le message suivant.
//! - Le moteur affiché de la tâche suit le harness : la notice `task.engine_changed` du transcript
//!   ([`observed_switch`]), le snapshot à la reconnexion ; jamais l'envoi seul.
//! - `engine` ne part que si le harness connecté annonce le protocole. Tant qu'il n'est pas lu,
//!   un message dont la session a un moteur choisi attend ; un harness qui ne l'annonce pas fait
//!   abandonner les choix, notifié, et suspend la file des sessions concernées.
//! - Tout changement du choix avance la version de l'aperçu de relais (US04,
//!   `store::relay::preview`) : un aperçu lu avant ne se confirme plus.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::collections::{BTreeMap, HashMap};

use gpui_kit::{Context, Task};
use serde_json::Value;

use super::*;
use crate::compose::queue::{Hold, with_hold};
use crate::model_choice::{ModelChoice, switch_engine};
use crate::thread::notices::engine_name;
use crate::usage::{account_target, cli_serves, usage_key};

/// Une réponse sans modèle autorise le premier du catalogue. Tant que le
/// journal n'a pas répondu, ce premier modèle peut changer de fournisseur.
#[derive(Default)]
pub(super) struct OpenCodeReads {
    pub(super) session_default: bool,
    next_ticket: Option<u64>,
    next_default: bool,
}

/// Le moteur choisi au compositeur pour le prochain message d'une session, avec le modèle,
/// l'effort et le mode rapide de ce moteur (`None` : ses défauts, ou son dernier choix dans la
/// session, que le harness retrouve).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EngineChoice {
    pub engine: String,
    /// Le compte choisi ; `None` : celui que la session a eu sur ce moteur, sinon son défaut
    /// (le harness le retrouve).
    pub account: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub fast: Option<String>,
}

impl EngineChoice {
    pub fn turn_choice(&self) -> TurnChoice {
        TurnChoice { model: self.model.clone(), effort: self.effort.clone(), fast: Some(self.fast.clone()) }
    }

    /// Ce choix change-t-il quelque chose à une session de moteur `engine` et de compte `account` ?
    pub fn changes(&self, engine: &str, account: Option<&str>) -> bool {
        self.engine != engine || self.account.as_deref().is_some_and(|a| a != account_id(account))
    }
}

/// L'identifiant d'un compte : absent ou vide, c'est le compte par défaut.
pub fn account_id(account: Option<&str>) -> &str {
    account.filter(|a| !a.is_empty()).unwrap_or("default")
}

/// Ce qu'un message emporte à son envoi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendTarget {
    /// Pas encore : un moteur est choisi et le protocole du harness connecté n'est pas lu.
    Wait,
    /// `engine` : le moteur nommé (`None` : celui de la session) ; `choice` : le modèle, l'effort
    /// et le mode rapide nommés (`None` : ceux retenus pour la session, [`TaskMeta::choice_for`]).
    /// `account` : le compte choisi, seulement avec `engine`.
    Send { engine: Option<String>, account: Option<String>, choice: Option<TurnChoice> },
}

/// Ce qu'emporte un message écrit pour `written_for` avec `written`, sur une tâche de moteur
/// `task_engine` et de compte `task_account`, `pending` choisi pour la suite, le harness annonçant `protocol` (`None` : pas
/// encore lu). Pur.
pub fn send_target(
    task_engine: &str,
    task_account: Option<&str>,
    protocol: Option<u32>,
    pending: Option<&EngineChoice>,
    written_for: Option<&str>,
    written: TurnChoice,
) -> SendTarget {
    if let Some(choice) = pending.filter(|c| c.changes(task_engine, task_account)) {
        match protocol {
            None => return SendTarget::Wait,
            Some(p) if p >= 1 => {
                return SendTarget::Send {
                    engine: Some(choice.engine.clone()),
                    account: choice.account.clone(),
                    choice: Some(choice.turn_choice()),
                };
            }
            // Un harness qui ignorerait `engine` : jamais nommé (le choix est abandonné à la lecture du statut).
            Some(_) => {}
        }
    }
    // Écrit pour un autre moteur que celui de la session : son modèle n'y part pas.
    if written_for.is_some_and(|e| e != task_engine) {
        return SendTarget::Send { engine: None, account: None, choice: None };
    }
    SendTarget::Send { engine: None, account: None, choice: Some(written) }
}

/// Un moteur et son compte (`None` : non dit).
pub type EngineSide = (String, Option<String>);

/// `from>to` d'une notice `task.engine_changed`, chaque côté `moteur` ou `moteur:compte` :
/// (côté quitté, côté atteint).
pub fn engine_change_of(text: &str) -> Option<(EngineSide, EngineSide)> {
    let side = |text: &str| {
        let mut parts = text.splitn(2, ':');
        let engine = parts.next().unwrap_or("").trim().to_string();
        let account = parts.next().map(str::trim).filter(|a| !a.is_empty()).map(str::to_string);
        (!engine.is_empty()).then_some((engine, account))
    };
    let (from, to) = text.split_once('>')?;
    Some((side(from)?, side(to)?))
}

/// Le moteur (et son compte) que disent les notices `task.engine_changed` de `entries` pour une
/// tâche sur `engine` et `account` : chaque changement qui part du moteur connu (du compte connu,
/// s'il reste sur le même moteur) est suivi, dans l'ordre ; une notice d'un autre départ (déjà
/// appliquée, rejouée) est ignorée. `None` : rien ne change.
pub fn observed_switch(engine: &str, account: Option<&str>, entries: &[Entry]) -> Option<EngineSide> {
    let mut current = (engine.to_string(), account.map(str::to_string));
    let mut moved = false;
    for entry in entries {
        for block in &entry.content {
            let Block::Notice { kind, text } = block else { continue };
            if kind != "task.engine_changed" {
                continue;
            }
            let Some((from, to)) = engine_change_of(text) else { continue };
            let followed = if to.0 != from.0 {
                from.0 == current.0
            } else {
                // Une notice sans compte est celle de deux comptes par défaut.
                let (left, reached) = (account_id(from.1.as_deref()), account_id(to.1.as_deref()));
                from.0 == current.0 && left == account_id(current.1.as_deref()) && reached != left
            };
            if followed {
                current = to;
                moved = true;
            }
        }
    }
    moved.then_some(current)
}

/// Une entrée du transcript porte-t-elle un changement de moteur ?
pub fn has_engine_change(entries: &[Entry]) -> bool {
    entries.iter().any(|e| e.content.iter().any(|b| matches!(b, Block::Notice { kind, .. } if kind == "task.engine_changed")))
}

/// Les changements de moteur repris (`reverted`) d'un journal `task.engine_changed`, par `seq` :
/// l'erreur qui a fait revenir la session sur son moteur. Une charge coupée ne dit rien.
pub fn reverted_switches(events: &[JournalEvent]) -> BTreeMap<i64, String> {
    events
        .iter()
        .filter(|e| e.kind == "task.engine_changed" && e.payload.get("reverted").and_then(Value::as_bool) == Some(true))
        .map(|e| {
            let error = e.payload.get("error").and_then(Value::as_str).unwrap_or(tr("the new engine failed to start", "le nouveau moteur n'a pas démarré"));
            (e.seq, error.to_string())
        })
        .collect()
}

/// L'instance et le compte atteints par le dernier changement de moteur lisible du journal, s'il
/// mène à `engine` : (instance, compte).
pub fn switched_instance(events: &[JournalEvent], engine: &str) -> Option<(String, Option<String>)> {
    let last = events.iter().filter(|e| e.kind == "task.engine_changed").max_by_key(|e| e.seq)?;
    let p = &last.payload;
    if p.get("to").and_then(Value::as_str) != Some(engine) {
        return None;
    }
    let instance = p.get("toInstance").and_then(Value::as_str).filter(|i| !i.is_empty())?;
    let account = p.get("toAccount").and_then(Value::as_str).filter(|a| !a.is_empty()).map(str::to_string);
    Some((instance.to_string(), account))
}

/// Les moteurs vers lesquels une session ouverte peut passer : ni à l'essai, ni désactivés, ni
/// natifs (le harness refuse un agent natif de part et d'autre), ni pilotes d'API (il leur faut
/// une instance, qu'inser ne connaît pas de façon sûre). Le moteur de la session reste listé.
pub fn switchable_engines(engines: &[EngineDescriptor], current: &str) -> Vec<EngineDescriptor> {
    engines
        .iter()
        .filter(|e| {
            e.id == current || (!e.trial && e.enabled != Some(false) && e.isolation != Isolation::Native && !e.is_api())
        })
        .cloned()
        .collect()
}

/// Pourquoi la puce du moteur d'une session ne s'ouvre pas ; `None` : elle s'ouvre. Une session
/// fermée s'ouvre aussi : son prochain message la rouvre (`harness_resume`) sur le moteur choisi.
/// Protocole inconnu (`None` : harness arrêté, liaison coupée, statut pas encore relu) : rien ne
/// dit que le harness est ancien, seulement qu'il n'est pas joint.
pub fn engine_locked_reason(protocol: Option<u32>, engine: Option<&EngineDescriptor>) -> Option<&'static str> {
    match protocol {
        None => return Some(engine_switch_unreachable()),
        Some(p) if p < 1 => return Some(engine_switch_update()),
        Some(_) => {}
    }
    engine.is_some_and(|e| e.isolation == Isolation::Native).then_some(engine_native())
}

/// L'aide d'un moteur figé parce que la session tourne sur un agent natif.
pub fn engine_native() -> &'static str {
    tr(
        "For a native agent, close the session and resume it with a different engine",
        "Agent natif : pour changer de moteur, ferme la session puis reprends-la sur l'autre",
    )
}

/// L'aide d'un moteur figé faute de protocole (harness trop ancien).
pub fn engine_switch_update() -> &'static str {
    tr("Update the harness to switch engines during a session", "Mets à jour le harness pour changer de moteur en cours de session")
}

/// L'aide d'un moteur figé faute de harness joint (arrêté, liaison coupée, statut pas encore relu).
pub fn engine_switch_unreachable() -> &'static str {
    tr("Waiting for the harness: engine switching is unavailable for now", "En attente du harness : changement de moteur indisponible pour l’instant")
}

/// Le message d'un harness qui n'annonce pas le protocole alors qu'un moteur était choisi.
fn dropped_text(names: &[String]) -> String {
    tr_format!(
        "Update the harness to switch engines during a session. The next message will no longer use the selected engine ({}). The queue is paused. Choose “Resume” to send it with the current engine.",
        "Le harness connecté ne sait pas changer de moteur en cours de session (mets-le à jour) : le moteur choisi pour le prochain message ({}) est abandonné. La file de la session reste suspendue : « Reprendre » l'envoie sur son moteur actuel.",
        names.join(", ")
    )
}

impl AgentsStore {
    /// Le harness connecté sait changer le moteur d'une session ouverte.
    pub fn engine_switch_offered(&self) -> bool {
        self.engine_switch_protocol.unwrap_or(0) >= 1
    }

    /// Le moteur (ou le compte) choisi pour le prochain message de `task_id`, s'il diffère du sien.
    pub fn pending_engine(&self, task_id: &str) -> Option<&EngineChoice> {
        let task = self.tasks.get(task_id)?;
        self.engine_choice.get(task_id).filter(|c| c.changes(&task.engine, task.account.as_deref()))
    }

    /// Le compte que montre le compositeur de `task_id` : le choisi, sinon celui sur lequel la
    /// session tourne ([`effective_account`]). `None` : compte inconnu, ou moteur sans comptes.
    pub fn shown_account(&self, task_id: &str) -> Option<&ListedAccount> {
        match self.pending_engine(task_id) {
            Some(c) => self.account_on(&c.engine, c.account.as_deref()),
            None => self.session_account(task_id),
        }
    }

    /// Le compte sur lequel la session tourne, sans le choix en attente.
    pub fn session_account(&self, task_id: &str) -> Option<&ListedAccount> {
        let task = self.tasks.get(task_id)?;
        self.account_on(&task.engine, task.account.as_deref())
    }

    /// Le compte dont la session consomme le quota : celui qui la sert, pas forcément celui que
    /// son journal nomme. `None` : moteur sans comptes.
    pub fn session_usage(&self, task_id: &str) -> Option<UsageTarget> {
        let task = self.tasks.get(task_id)?;
        if self.is_bash() {
            // Le compte choisi, sinon le login du CLI, que les réglages lisent chez le Kernel.
            let provider = &self.engines.iter().find(|e| e.id == task.engine)?.provider;
            let engine = self.settings_engines().iter().find(|e| e.provider == *provider && e.accounts && !e.is_api())?;
            let account = self.session_account(task_id).map_or("cli", |a| a.account.id.as_str());
            self.meter_accounts.get(&engine.id)?.iter().find(|a| a.account.id == account)?;
            return Some(account_target(engine, Some(account)));
        }
        let target = task_account(task, &self.engines)?;
        let of = |id: &str| UsageTarget { account: Some(id.to_string()), ..target.clone() };
        Some(match self.session_account(task_id).map(|a| a.account.id.as_str()) {
            Some("default") | None => target,
            Some(id) => of(id),
        })
    }

    /// Le compte `account` de `engine` (`None` : par défaut), tel qu'il sert.
    pub fn account_on(&self, engine: &str, account: Option<&str>) -> Option<&ListedAccount> {
        effective_account(&self.session_accounts(engine), account)
    }

    /// Les comptes sur lesquels une session de `engine` peut tourner. Bash prend ceux du Kernel
    /// pour Claude et pour les moteurs qu'il annonce, le login de son CLI pour les autres.
    pub fn session_accounts(&self, engine: &str) -> Vec<&ListedAccount> {
        if !self.is_bash() {
            return self.accounts_of(engine);
        }
        let own = crate::model_visibility::same_engine(engine);
        let served = own == "claude" || self.bash_account_engines.iter().any(|e| e == engine);
        if self.bash_composer && served { self.accounts_of(own) } else { Vec::new() }
    }

    /// Les comptes de `engine` entre lesquels on choisit (lus avec les compteurs d'usage). Le compte
    /// principal que le login du CLI sert n'en est pas un : c'est ce login qu'on choisit.
    pub fn accounts_of(&self, engine: &str) -> Vec<&ListedAccount> {
        let mut accounts = choosable_accounts(self.meter_accounts.get(engine));
        if let Some(e) = self.settings_engines().iter().find(|e| e.id == engine)
            && accounts.iter().any(|a| a.account.id == "cli")
        {
            let view = |id: &str| self.usage.get(&usage_key(&account_target(e, Some(id)))).and_then(|u| u.view.as_ref());
            if cli_serves(view("default"), view("cli")) {
                accounts.retain(|a| a.account.id != "default");
            }
        }
        accounts
    }

    /// Le moteur que montre le compositeur de `task_id` : le choisi, sinon le sien.
    pub fn shown_engine(&self, task_id: &str) -> Option<String> {
        match self.pending_engine(task_id) {
            Some(c) => Some(c.engine.clone()),
            None => self.tasks.get(task_id).map(|t| t.engine.clone()),
        }
    }

    /// Le modèle, l'effort et le mode rapide que montre le compositeur de `task_id` : ceux du
    /// moteur choisi, sinon ceux retenus pour la session (s'ils sont de son moteur).
    pub fn task_choice(&self, task_id: &str) -> TurnChoice {
        if let Some(c) = self.pending_engine(task_id) {
            return c.turn_choice();
        }
        let Some(task) = self.tasks.get(task_id) else { return TurnChoice::default() };
        self.meta.get(task_id).map(|m| m.choice_for(&task.engine)).unwrap_or_default()
    }

    /// Sans modèle explicite, attendre d'avoir distingué une lecture impossible
    /// d'une session sans préférence. Le menu reste utilisable dans les deux cas.
    pub fn opencode_read_notice(&self, id: &str) -> Option<&'static str> {
        let task = self.tasks.get(id)?;
        let reads = self.rt.opencode_reads.get(id);
        let loading = if let Some(pick) = self.pending_engine(id) {
            if pick.engine != "opencode" || pick.model.is_some() || reads.is_some_and(|r| r.next_default) {
                return None;
            }
            reads.is_some_and(|r| r.next_ticket.is_some())
        } else {
            if task.engine != "opencode" || self.text_only() || reads.is_some_and(|r| r.session_default)
                || self.meta.get(id).is_some_and(|m| m.model.is_some() && m.engine.as_deref().is_none_or(|e| e == "opencode"))
            {
                return None;
            }
            self.rt.mode_reads.contains_key(id) || self.rt.loading_transcripts.contains_key(id)
        };
        Some(if loading {
            tr("Checking the thread’s OpenCode model…", "Vérification du modèle OpenCode du fil…")
        } else {
            tr("Could not verify this thread’s OpenCode model. Choose a model.", "Impossible de vérifier le modèle OpenCode du fil. Choisis un modèle.")
        })
    }

    fn cancel_next_model_read(&mut self, id: &str) {
        if let Some(r) = self.rt.opencode_reads.get_mut(id) {
            r.next_ticket = None;
            r.next_default = false;
        }
    }

    /// Retient `engine` pour le prochain message de `task_id` ; le moteur de la session annule le
    /// choix. `account` : le compte choisi (`None` : celui que le harness retrouve) ; celui de la
    /// session, sur son moteur, annule aussi. `leaving` : le modèle et l'effort que montrait le compositeur pour le moteur quitté,
    /// retrouvés si l'on y revient (`switch_engine`). Sans protocole, rien ne change.
    pub fn choose_engine(&mut self, task_id: &str, engine: &str, account: Option<&str>, leaving: ModelChoice, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.get(task_id).cloned() else { return };
        if !self.engine_switch_offered() || engine.is_empty() {
            return;
        }
        let from = self.shown_engine(task_id).unwrap_or_default();
        self.cancel_next_model_read(task_id);
        // Le compte par défaut sans connexion se montre sous celui qui le sert : le choisir, c'est
        // rester dessus.
        let stays = engine == task.engine
            && account.is_none_or(|a| a == account_id(task.account.as_deref()) || self.session_account(task_id).is_some_and(|s| s.account.id == a));
        let shown_fast = self.task_choice(task_id).fast.flatten();
        let picks = self.rt.engine_picks.entry(task_id.to_string()).or_default();
        let back = switch_engine(picks, &from, leaving, engine);
        if stays {
            self.engine_choice.remove(task_id);
        } else {
            // Le mode rapide suit un changement de compte, jamais un changement de moteur.
            let fast = if from == engine { shown_fast } else { None };
            self.engine_choice.insert(
                task_id.to_string(),
                EngineChoice {
                    engine: engine.to_string(),
                    account: account.map(str::to_string),
                    model: back.model.clone(),
                    effort: back.effort.clone(),
                    fast,
                },
            );
            self.load_models(engine, false, None, cx).detach();
            // Rien de retenu ici pour ce moteur : son dernier choix dans la session, s'il y en a un.
            if back.model.is_none() {
                self.read_engine_model(task_id, engine, cx).detach();
            }
        }
        // Un aperçu de relais lu avant ce choix ne se confirme plus (US04).
        self.touch_relay(task_id);
        self.changed(cx);
    }

    pub(super) fn begin_opencode_pick(&mut self, id: &str) -> u64 {
        self.rt.next_mode_read += 1;
        let reads = self.rt.opencode_reads.entry(id.into()).or_default();
        reads.next_ticket = Some(self.rt.next_mode_read);
        reads.next_default = false;
        self.rt.next_mode_read
    }

    /// Le dernier modèle que la session a choisi sur `engine` (`task.model_selected` de ce
    /// moteur), posé dans le choix s'il n'en a toujours pas.
    fn read_engine_model(&mut self, task_id: &str, engine: &str, cx: &mut Context<Self>) -> Task<()> {
        let generation = self.rt.generation;
        let ticket = (engine == "opencode").then(|| self.begin_opencode_pick(task_id));
        let read = Self::client(cx).journal(JournalCall {
            limit: 200,
            kinds: Some(vec!["task.model_selected".into(), format!("engine.{engine}.model_not_restored")]),
            task_id: Some(task_id.to_string()),
            ..Default::default()
        });
        let (task_id, engine) = (task_id.to_string(), engine.to_string());
        cx.spawn(async move |this, cx| {
            let result = read.await.ok();
            let _ = this.update(cx, |s, cx| {
                if s.finish_engine_model(&task_id, &engine, generation, ticket, result) {
                    s.changed(cx);
                }
            });
        })
    }

    pub(super) fn finish_engine_model(
        &mut self, id: &str, engine: &str, generation: u64, ticket: Option<u64>, result: Option<Vec<JournalEvent>>,
    ) -> bool {
        if generation != self.rt.generation {
            return false;
        }
        let mut events = if let Some(ticket) = ticket {
            let Some(r) = self.rt.opencode_reads.get_mut(id).filter(|r| r.next_ticket == Some(ticket)) else { return false };
            r.next_ticket = None;
            let Some(events) = result.filter(|events| events.iter().all(|e| e.task_id == id)) else { return true };
            r.next_default = !events.iter().any(|e| e.kind == "engine.opencode.model_not_restored");
            events
        } else if let Some(events) = result {
            events
        } else {
            return false;
        };
        let Some(choice) = self.engine_choice.get_mut(id).filter(|c| c.engine == engine && c.model.is_none()) else { return false };
        // Seuls les choix de ce moteur : un événement sans moteur nommé ne compte pas.
        events.retain(|e| e.kind != "task.model_selected" || e.payload.get("engine").and_then(Value::as_str) == Some(engine));
        let Some(found) = journaled_model(&events, engine) else { return ticket.is_some() };
        choice.model = Some(found.model);
        choice.effort = found.effort;
        choice.fast = found.fast;
        true
    }

    /// Le modèle, l'effort ou le mode rapide choisis au compositeur pour le moteur choisi ;
    /// `false` : aucun moteur choisi (ils vont alors à la session, `choose`).
    pub(crate) fn choose_for_engine(&mut self, task_id: &str, choice: &TurnChoice) -> bool {
        let Some(engine) = self.pending_engine(task_id).map(|c| c.engine.clone()) else { return false };
        let Some(c) = self.engine_choice.get_mut(task_id).filter(|c| c.engine == engine) else { return false };
        c.model = choice.model.clone();
        c.effort = choice.effort.clone();
        if let Some(fast) = &choice.fast {
            c.fast = fast.clone();
        }
        true
    }

    /// Un message parti sur `engine` (et `account`) a été admis : ce choix est consommé.
    pub(crate) fn settle_engine_choice(&mut self, task_id: &str, engine: &str, account: Option<&str>) {
        if self.engine_choice.get(task_id).is_some_and(|c| c.engine == engine && c.account.as_deref().is_none_or(|a| a == account_id(account))) {
            self.cancel_next_model_read(task_id);
            self.engine_choice.remove(task_id);
            self.touch_relay(task_id);
        }
    }

    /// Le protocole lu dans `harness_status` (`0` : absent, ou statut illisible). Sans lui, les
    /// moteurs choisis sont abandonnés et leurs files suspendues, notifié ; dans tous les cas, les
    /// files qui attendaient sa lecture reprennent.
    pub(crate) fn set_engine_switch_protocol(&mut self, protocol: u32, cx: &mut Context<Self>) {
        self.engine_switch_protocol = Some(protocol);
        let waiting: Vec<String> =
            self.engine_choice.keys().filter(|id| self.pending_engine(id).is_some()).cloned().collect();
        if protocol < 1 && !waiting.is_empty() {
            let names: Vec<String> =
                waiting.iter().filter_map(|id| self.engine_choice.get(id)).map(|c| engine_name(&c.engine)).collect();
            for id in &waiting {
                self.cancel_next_model_read(id);
                self.engine_choice.remove(id);
                self.touch_relay(id);
                // Écrits pour le moteur choisi : ils attendent « Reprendre », un envoi direct
                // (`urgent`) compris, plutôt que de partir seuls sur un moteur non choisi.
                let held = |q: &SessionQueue| {
                    let q = with_hold(q, Hold::Failed);
                    if q.hold.is_some() { SessionQueue { urgent: None, ..q } } else { q }
                };
                if let Err(e) = self.change_queue(id, cx, held) {
                    Self::fail(cx, e);
                }
            }
            Self::toast(cx, dropped_text(&names), Tone::Warning);
        }
        self.changed(cx);
        for id in waiting {
            self.advance_queue(&id, cx).detach();
        }
    }

    /// Des entrées reçues pour `task_id` : un changement de moteur qu'elles disent devient le
    /// moteur de la tâche (le harness l'a fait, ou défait), et ses changements repris sont relus.
    pub(crate) fn observe_engine_change(&mut self, task_id: &str, entries: &[Entry], cx: &mut Context<Self>) {
        if !has_engine_change(entries) {
            return;
        }
        let Some(task) = self.tasks.get(task_id).cloned() else { return };
        if let Some((engine, account)) = observed_switch(&task.engine, task.account.as_deref(), entries) {
            let descriptor = self.engines.iter().find(|e| e.id == engine);
            let isolation = descriptor.map(|e| e.isolation).or(task.isolation);
            let accounts = descriptor.is_some_and(|e| e.accounts);
            if let Some(view) = self.tasks.get_mut(task_id) {
                view.engine = engine;
                // L'instance n'est pas dans la notice : le journal la dit (`load_engine_switches`),
                // le harness la résout d'ici là.
                view.instance = String::new();
                view.account = account.or_else(|| accounts.then(|| "default".to_string()));
                view.isolation = isolation;
            }
            self.changed(cx);
            // Le modèle retenu pour le moteur atteint (le compositeur ne garde pas celui de l'autre).
            self.read_mode(task_id, cx).detach();
        }
        self.load_engine_switches(task_id, cx).detach();
    }

    /// Relit les `task.engine_changed` de `task_id` : ceux repris (et leur erreur) pour le fil,
    /// l'instance atteinte par le dernier.
    pub(crate) fn load_engine_switches(&mut self, task_id: &str, cx: &mut Context<Self>) -> Task<()> {
        let generation = self.rt.generation;
        let read = Self::client(cx).journal(JournalCall {
            limit: 100,
            kinds: Some(vec!["task.engine_changed".to_string()]),
            task_id: Some(task_id.to_string()),
            ..Default::default()
        });
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            let events = match read.await {
                Ok(events) => events,
                // Illisible : les lignes de changement restent, sans l'erreur d'un retour.
                Err(_) => return,
            };
            let _ = this.update(cx, |s, cx| {
                if generation != s.rt.generation || !s.tasks.contains_key(&task_id) {
                    return;
                }
                let reverts = reverted_switches(&events);
                if reverts.is_empty() {
                    s.engine_reverts.remove(&task_id);
                } else {
                    s.engine_reverts.insert(task_id.clone(), reverts);
                }
                if let Some(view) = s.tasks.get_mut(&task_id)
                    && view.instance.is_empty()
                    && let Some((instance, account)) = switched_instance(&events, &view.engine)
                {
                    view.instance = instance;
                    if account.is_some() {
                        view.account = account;
                    }
                }
                s.changed(cx);
            });
        })
    }

    /// Les choix de moteur d'une session qui quitte la fenêtre.
    pub(crate) fn forget_engine_choice(&mut self, task_id: &str) {
        self.engine_choice.remove(task_id);
        self.engine_reverts.remove(task_id);
        self.rt.engine_picks.remove(task_id);
        self.rt.opencode_reads.remove(task_id);
    }
}

/// Les modèles retenus par moteur pour chaque session (`switch_engine`).
pub(crate) type EnginePicks = HashMap<String, HashMap<String, ModelChoice>>;
