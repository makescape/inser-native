//! US61 · les règles programmées que ce propriétaire fait partir. Le moteur
//! ([`crate::harness::schedule`]) n'a qu'un écrivain, ce processus ; les fenêtres le lisent et le
//! modifient par `service: rules`. L'ouverture exige le départ par clé et son suivi ciblé.
//! Un registre existant reste lisible et explique pourquoi rien ne part.
//!
//! Ordre des verrous : `Host::rules`, puis `Host::state`, jamais l'inverse. Un départ peut durer
//! (préparation d'une copie) et garde `rules` ; il ne prend `state` que pour s'inscrire.
use super::*;
use crate::harness::schedule::{self, Action, Clock, FOLLOW_EVERY_MS, Follow, KernelCalls, RegistryView, Scheduler, ServiceLimits, SystemClock, UpstreamHost};

const FOLDER: &str = "schedules";
/// Un réveil au moins à ce rythme : l'horloge du poste peut changer, et une veille passer un créneau.
const TICK_EVERY_MS: i64 = 30_000;
/// L'attente d'une fenêtre pendant qu'un départ occupe le moteur.
const BUSY: Duration = Duration::from_secs(10);

/// L'heure du poste. Les tests la décalent par un fichier du profil.
#[derive(Clone)]
pub(super) struct OwnerClock {
    #[cfg(test)]
    profile: PathBuf,
}

impl OwnerClock {
    fn new(_profile: &Path) -> Self {
        Self {
            #[cfg(test)]
            profile: _profile.to_path_buf(),
        }
    }
}

impl Clock for OwnerClock {
    fn now_ms(&self) -> i64 {
        let now = SystemClock.now_ms();
        #[cfg(test)]
        let now = now + fs::read_to_string(self.profile.join("clock-offset")).ok().and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or(0);
        now
    }
}

#[derive(Default)]
pub(super) struct Rules {
    engine: Option<Scheduler<UpstreamHost, OwnerClock>>,
    errors: Vec<String>,
    /// Une fenêtre a changé une règle : l'échéance suivante est à recalculer.
    changed: bool,
}

impl Rules {
    pub(super) fn close(&mut self) {
        self.engine = None;
    }
}

/// Le Kernel de ce propriétaire, pour les seuls appels des règles.
struct Calls(Weak<Host>);

impl KernelCalls for Calls {
    fn call(&self, method: &str, params: Value) -> Result<Result<Value, String>, String> {
        let Some(host) = self.0.upgrade() else { return Ok(Err(stopping())) };
        if !is_mutation(method) {
            return host.daemon.call_within(method, params, host.limits.call);
        }
        // Compté comme une commande en cours : un arrêt demandé attend sa réponse, et une décision
        // d'arrêt prise avant lui est relue. Rien n'est écrit dans `owner.json` : le registre des
        // règles garde déjà la réservation, et sa clé dira l'effet après une coupure.
        {
            let mut state = lock(&host.state);
            if state.stopping || state.ended.is_some() {
                return Ok(Err(stopping()));
            }
            state.next_call += 1;
            state.own_calls += 1;
        }
        let outcome = host.daemon.call_within(method, params, host.limits.call);
        lock(&host.state).own_calls -= 1;
        outcome
    }
}

fn stopping() -> String {
    tr("The service is stopping. Nothing was sent.", "Le service s'arrête. Rien n'a été envoyé.").into()
}

impl Host {
    /// Ouvre le moteur d'après l'annonce du Kernel. Un registre illisible n'empêche pas le service
    /// de tourner : la raison est montrée à la place des règles.
    pub(super) fn open_rules(self: &Arc<Self>, status: &Value) {
        let dir = self.dir.join(FOLDER);
        let known = fs::symlink_metadata(&dir).is_ok();
        if !schedule::supports_scheduled_turns(status) && !known {
            return;
        }
        let generation = lock(&self.state).record.generation;
        let upstream = UpstreamHost::serving(&self.profile, generation, status, Arc::new(Calls(Arc::downgrade(self))));
        let mut rules = lock(&self.rules);
        match Scheduler::open(&dir, &self.profile, upstream, OwnerClock::new(&self.profile), ServiceLimits::default()) {
            Ok(engine) => rules.engine = Some(engine),
            Err(reason) => rules.errors = vec![reason],
        }
    }

    /// Réveille le moteur jusqu'à l'arrêt du service.
    pub(super) fn run_rules(self: &Arc<Self>) {
        let mut follow = Follow::default();
        let (mut tick_at, mut follow_at) = (i64::MIN, i64::MIN);
        while !self.ending.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
            if lock(&self.state).stopping {
                continue;
            }
            let mut rules = lock(&self.rules);
            let changed = std::mem::take(&mut rules.changed);
            let Some(engine) = rules.engine.as_mut() else { return };
            let now = engine.now_ms();
            // L'horloge du poste peut reculer : une échéance trop lointaine est recalculée.
            let due = |at: i64, every: i64| now >= at || at.saturating_sub(now) > every;
            let ticks = changed || due(tick_at, TICK_EVERY_MS);
            let follows = due(follow_at, FOLLOW_EVERY_MS);
            if !ticks && !follows {
                continue;
            }
            let mut errors = Vec::new();
            if ticks {
                errors.extend(engine.tick().errors);
                tick_at = engine.next_wake().map_or(i64::MAX, |at| at.max(now + 1)).min(now + TICK_EVERY_MS);
            }
            if follows {
                errors.extend(engine.follow(&mut follow));
                follow_at = now + FOLLOW_EVERY_MS;
            }
            if ticks || !errors.is_empty() {
                rules.errors = errors;
            }
        }
    }

    /// `service: rules` : le registre, après le geste demandé s'il y en a un. `null` quand ce
    /// Kernel ne permet pas de suivre le tour programmé et qu'aucune règle n'existe.
    pub(super) fn rules_view(&self, client: u64, call: u64, action: Option<Value>, permit: Option<&str>) -> Value {
        let deadline = std::time::Instant::now() + BUSY;
        let mut rules = loop {
            match self.rules.try_lock() {
                Ok(rules) => break rules,
                Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                Err(std::sync::TryLockError::WouldBlock) => {
                    return json!({ "id": call, "error": tr(
                        "A scheduled run is starting. Try again in a moment. Nothing was changed.",
                        "Une exécution programmée démarre. Réessaie dans un instant. Rien n'a été modifié.",
                    ) });
                }
            }
        };
        let errors = rules.errors.clone();
        let Some(engine) = rules.engine.as_mut() else {
            return match errors.first() {
                Some(reason) => json!({ "id": call, "error": reason }),
                None => json!({ "id": call, "result": null }),
            };
        };
        let changes = action.is_some();
        if let Some(action) = action {
            // Le droit d'écrire reste celui de cette décision jusqu'à la fin de l'écriture.
            let state = lock(&self.state);
            let applied = self.check_writer(&state, client, permit).and_then(|()| {
                let action: Action = serde_json::from_value(action).map_err(|_| reread())?;
                action.apply(engine).map(|_| ())
            });
            drop(state);
            if let Err(reason) = applied {
                return json!({ "id": call, "error": reason });
            }
        }
        let view = RegistryView::of(engine, errors);
        rules.changed |= changes;
        json!({ "id": call, "result": view })
    }
}
