//! Double strict d'hôte et horloge contrôlée, pour les essais et le parcours visuel `automation`
//! (`INSER_HARNESS=mock` et `INSER_MOCK_SCHEDULE=us40`). Il ne lance aucun travail : il compte
//! les admissions par clé, rend le même reçu à une clé répétée et peut simuler un refus, un reçu
//! perdu ou un effet inconnu. Il n'a aucun moyen de répondre à une demande d'accord.
use super::{Admission, AdmissionRequest, AdmitError, Clock, Host, HostCapability, Lookup};
use crate::harness::service::Mode;
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

/// Une horloge que l'essai règle ; ses copies partagent la même heure.
#[derive(Debug, Clone)]
pub struct ManualClock(Arc<AtomicI64>);

impl ManualClock {
    pub fn at(ms: i64) -> Self {
        Self(Arc::new(AtomicI64::new(ms)))
    }
    pub fn set(&self, ms: i64) {
        self.0.store(ms, Ordering::SeqCst);
    }
    pub fn advance(&self, ms: i64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// La prochaine réponse anormale de l'hôte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Refus certain, sans effet.
    Refuse(String),
    /// Admis, mais la réponse se perd.
    LoseReceipt,
    /// Rien n'est admis et la réponse se perd.
    Uncertain,
}

#[derive(Debug, Default)]
struct State {
    admitted: BTreeMap<String, String>,
    requests: Vec<AdmissionRequest>,
    repeated: usize,
    faults: VecDeque<Fault>,
    lookup_unknown: bool,
    next: u64,
}

/// L'hôte simulé. Ses copies partagent le même état (un redémarrage du moteur garde l'hôte).
#[derive(Debug, Clone)]
pub struct DoubleHost {
    capability: HostCapability,
    state: Rc<RefCell<State>>,
}

impl DoubleHost {
    /// Propriétaire persistant présent, écrivain, admission garantie.
    pub fn persistent(profile: &Path) -> Self {
        Self {
            capability: HostCapability {
                profile: std::path::absolute(profile).unwrap_or_else(|_| profile.to_path_buf()),
                mode: Mode::Persistent,
                generation: Some(1),
                writer: true,
                admission: Admission::Guaranteed,
            },
            state: Rc::default(),
        }
    }

    /// Profil lié à la fenêtre.
    pub fn bound(profile: &Path) -> Self {
        let mut host = Self::persistent(profile);
        host.capability.mode = Mode::Bound;
        host.capability.generation = None;
        host
    }

    pub fn without_owner(mut self) -> Self {
        self.capability.generation = None;
        self
    }

    pub fn reader(mut self) -> Self {
        self.capability.writer = false;
        self
    }

    pub fn without_guarantee(mut self) -> Self {
        self.capability.admission = Admission::Unavailable(super::no_upstream_guarantee());
        self
    }

    pub fn fault(&self, fault: Fault) {
        self.state.borrow_mut().faults.push_back(fault);
    }

    /// L'hôte ne sait plus dire si une clé a été admise.
    pub fn set_lookup_unknown(&self, unknown: bool) {
        self.state.borrow_mut().lookup_unknown = unknown;
    }

    /// Les clés admises et leur reçu.
    pub fn admitted(&self) -> BTreeMap<String, String> {
        self.state.borrow().admitted.clone()
    }

    pub fn requests(&self) -> Vec<AdmissionRequest> {
        self.state.borrow().requests.clone()
    }

    /// Demandes répétées d'une clé déjà admise (doit rester à zéro).
    pub fn repeated(&self) -> usize {
        self.state.borrow().repeated
    }

    /// Décisions humaines rendues par l'hôte au nom du moteur : toujours zéro, aucune méthode ne
    /// le permet.
    pub fn approvals_answered(&self) -> usize {
        0
    }
}

// ---------- recette visuelle ----------

/// Heure simulée de la recette : vendredi 26 mars 2027, 12:00 à Paris, deux jours avant le passage
/// à l'heure d'été (dimanche 28 mars) pour montrer l'omission parmi les prochaines occurrences.
pub const DEMO_NOW_MS: i64 = 1_806_058_800_000;
const QUARTER_MS: i64 = 15 * 60_000;
/// Durée simulée d'une exécution : celle de 02:30 travaille encore à 03:00 (chevauchement).
const RUN_MS: i64 = 40 * 60_000;
/// La demande d'accord fictive de la première exécution.
pub const DEMO_APPROVAL: &str = "demande-accord-demo";
/// L'avance d'horloge la plus longue d'un seul geste.
const ADVANCE_MAX_MS: i64 = 8 * 86_400_000;

/// Le double piloté par la page : moteur, hôte simulé et horloge contrôlée, dans un dossier
/// temporaire créé pour lui seul. Les exécutions admises se terminent après 40 minutes simulées
/// (réussite, coût fictif ; échec pour `rapport-hebdo`) ; la première garde une demande d'accord
/// en attente.
pub struct DemoConsole {
    scheduler: super::Scheduler<DoubleHost, ManualClock>,
    clock: ManualClock,
    host: DoubleHost,
    running: Vec<(String, String, i64)>,
    runs: u64,
    awaiting: Option<String>,
    root: std::path::PathBuf,
}

impl DemoConsole {
    /// Le dossier temporaire de la recette.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn host(&self) -> &DoubleHost {
        &self.host
    }

    fn step(&mut self, until: i64, down: Option<(i64, i64)>, tick: &mut super::Tick) {
        let mut t = self.clock.now_ms();
        while t < until {
            t = (t + QUARTER_MS).min(until);
            self.clock.set(t);
            if down.is_some_and(|(from, to)| t >= from && t < to) {
                continue;
            }
            let next = self.scheduler.tick();
            tick.blocked = next.blocked;
            tick.skipped.extend(next.skipped);
            tick.refused.extend(next.refused);
            tick.uncertain.extend(next.uncertain);
            tick.paused.extend(next.paused);
            tick.errors.extend(next.errors);
            tick.duplicates += next.duplicates;
            for key in next.admitted {
                let rule = key.split_once('/').map(|(r, _)| r.to_owned()).unwrap_or_default();
                self.runs += 1;
                if self.runs == 1 {
                    // La première exécution demande un accord : il reste en attente, jamais rendu.
                    if let Err(e) = self.scheduler.observe(&rule, &key, vec![DEMO_APPROVAL.into()]) {
                        tick.errors.push(e);
                    }
                    self.awaiting = Some(key.clone());
                }
                self.running.push((rule, key.clone(), t + RUN_MS));
                tick.admitted.push(key);
            }
            let (done, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.running).into_iter().partition(|(_, _, end)| t >= *end);
            self.running = keep;
            for (rule, key, _) in done {
                let status = if rule == "rapport-hebdo" { super::RunStatus::Failed } else { super::RunStatus::Succeeded };
                let pending = if self.awaiting.as_deref() == Some(key.as_str()) { vec![DEMO_APPROVAL.into()] } else { Vec::new() };
                if let Err(e) = self.scheduler.finish(&rule, &key, status, Some(38_000), pending) {
                    tick.errors.push(e);
                }
            }
        }
    }
}

fn demo_spec(name: &str, times: &[&str], prompt: &str) -> super::Spec {
    super::Spec {
        name: name.into(),
        zone: "Europe/Paris".into(),
        calendar: super::Calendar { times: times.iter().map(|t| (*t).to_owned()).collect(), days: Vec::new() },
        destination: super::Destination {
            project: "/Users/demo/projets/atelier".into(),
            prompt: prompt.into(),
            engine: "claude".into(),
            model: None,
            mode: super::RunMode::Plan,
        },
        limits: super::Limits::default(),
    }
}

/// Crée le dossier temporaire exclusif et une semaine d'historique simulée : exécutions réussies,
/// accord en attente, arrêt de l'hôte, chevauchement, règle suspendue après trois échecs puis
/// modifiée, et planification de l'ancien écran reprise suspendue.
pub fn demo() -> Result<DemoConsole, String> {
    let root = std::env::temp_dir().join(format!(
        "inser-us40-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos())
    ));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let profile = root.join("profil-demo");
    let dir = root.join("profil-demo.service").join("schedules");
    let start = DEMO_NOW_MS - 8 * 86_400_000;
    let clock = ManualClock::at(start);
    let host = DoubleHost::persistent(&profile);
    let scheduler = super::Scheduler::open(&dir, &profile, host.clone(), clock.clone(), super::ServiceLimits::default())?;
    let mut console = DemoConsole { scheduler, clock, host, running: Vec::new(), runs: 0, awaiting: None, root };
    let s = &mut console.scheduler;
    s.create("verif-nocturne", demo_spec("Vérification nocturne", &["02:30", "03:00"], "Relance la suite de tests et résume les échecs."))?;
    s.activate("verif-nocturne", 1)?;
    s.create("rapport-hebdo", demo_spec("Rapport des dépendances", &["06:00"], "Liste les dépendances obsolètes."))?;
    s.activate("rapport-hebdo", 1)?;
    s.migrate("revue-ancienne", demo_spec("Revue nocturne (ancien écran)", &["02:30"], "Relis les commits d'hier."), "revue-nocturne")?;
    let mut tick = super::Tick::default();
    // Hôte arrêté deux jours au milieu de la semaine.
    let down = (start + 3 * 86_400_000, start + 5 * 86_400_000);
    console.step(DEMO_NOW_MS, Some(down), &mut tick);
    let s = &mut console.scheduler;
    s.edit("rapport-hebdo", 1, demo_spec("Rapport des dépendances", &["07:00"], "Liste les dépendances obsolètes et leurs notes de version."))?;
    if let Some(e) = tick.errors.first() {
        return Err(e.clone());
    }
    Ok(console)
}

impl super::Console for DemoConsole {
    fn snapshot(&self) -> super::Snapshot {
        self.scheduler.snapshot()
    }
    fn capability(&self) -> HostCapability {
        self.host.capability()
    }
    fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }
    fn limits(&self) -> super::ServiceLimits {
        self.scheduler.limits()
    }
    fn create(&mut self, id: &str, spec: super::Spec) -> Result<super::Rule, String> {
        self.scheduler.create(id, spec)
    }
    fn migrate(&mut self, id: &str, spec: super::Spec, legacy_id: &str) -> Result<super::Rule, String> {
        self.scheduler.migrate(id, spec, legacy_id)
    }
    fn edit(&mut self, id: &str, expected_revision: u32, spec: super::Spec) -> Result<super::Rule, String> {
        self.scheduler.edit(id, expected_revision, spec)
    }
    fn activate(&mut self, id: &str, seen_revision: u32) -> Result<super::Rule, String> {
        self.scheduler.activate(id, seen_revision)
    }
    fn pause(&mut self, id: &str) -> Result<super::Rule, String> {
        self.scheduler.pause(id)
    }
    fn archive(&mut self, id: &str) -> Result<super::Rule, String> {
        self.scheduler.archive(id)
    }
    fn tick(&mut self) -> super::Tick {
        self.scheduler.tick()
    }
    fn advance(&mut self, ms: i64) -> Option<super::Tick> {
        let mut tick = super::Tick::default();
        let until = self.clock.now_ms() + ms.clamp(0, ADVANCE_MAX_MS);
        self.step(until, None, &mut tick);
        Some(tick)
    }
}

impl Host for DoubleHost {
    fn capability(&self) -> HostCapability {
        self.capability.clone()
    }

    fn admit(&mut self, request: &AdmissionRequest) -> Result<String, AdmitError> {
        assert!(
            super::check(&self.capability, &self.capability.profile).is_none(),
            "double strict : admission demandée sans capacité ni garantie"
        );
        let mut state = self.state.borrow_mut();
        state.requests.push(request.clone());
        if let Some(receipt) = state.admitted.get(&request.key).cloned() {
            state.repeated += 1;
            return Ok(receipt);
        }
        state.next += 1;
        let receipt = format!("double-run-{}", state.next);
        match state.faults.pop_front() {
            Some(Fault::Refuse(reason)) => Err(AdmitError::Refused(reason)),
            Some(Fault::LoseReceipt) => {
                state.admitted.insert(request.key.clone(), receipt);
                Err(AdmitError::Uncertain("réponse perdue (double)".into()))
            }
            Some(Fault::Uncertain) => Err(AdmitError::Uncertain("délai dépassé (double)".into())),
            None => {
                state.admitted.insert(request.key.clone(), receipt.clone());
                Ok(receipt)
            }
        }
    }

    fn lookup(&mut self, key: &str, _: i64) -> Lookup {
        let state = self.state.borrow();
        if state.lookup_unknown {
            return Lookup::Unknown;
        }
        state.admitted.get(key).map_or(Lookup::Absent, |r| Lookup::Admitted(r.clone()))
    }
}
