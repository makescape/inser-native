//! Double déterministe du fournisseur de livraisons et console de recette visuelle US41
//! (`--features automation`, `INSER_HARNESS=mock`, `INSER_MOCK_SCHEDULE=us41`). Les secrets sont
//! synthétiques et restent en mémoire ; aucune connexion, aucun webhook réel, aucune publication.
//! L'hôte est le double strict US40 ([`DoubleHost`]) : il compte les admissions par clé et ne
//! lance aucun travail.
use super::adapters::verify_signature;
use super::{Connector, Guarantees, Proof, Provider, RawDelivery, Sample, Source, TriggerLimits, TriggerSpec};
use crate::harness::schedule::double::{DoubleHost, ManualClock};
use crate::harness::schedule::{Clock as _, Destination, RunMode, RunStatus};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Debug, Clone)]
struct Entry {
    secret: Vec<u8>,
    identity: bool,
    delivery: bool,
}

/// Le fournisseur simulé. Ses copies partagent les mêmes secrets (un redémarrage les garde).
#[derive(Debug, Clone, Default)]
pub struct DoubleProvider {
    sources: Rc<RefCell<BTreeMap<String, Entry>>>,
}

fn unproven(what: &str) -> Proof {
    Proof::Unproven(format!("{what} (double)"))
}

impl DoubleProvider {
    /// Garanties d'identité et de livraison prouvées pour `source`, avec ce secret synthétique.
    pub fn link(&self, source: &str, secret: &[u8]) {
        self.sources.borrow_mut().insert(source.into(), Entry { secret: secret.to_vec(), identity: true, delivery: true });
    }

    /// La source ne garantit plus d'identifiant de livraison stable.
    pub fn without_stable_delivery(&self, source: &str) {
        if let Some(e) = self.sources.borrow_mut().get_mut(source) {
            e.delivery = false;
        }
    }

    /// La signature de la source n'est plus vérifiable.
    pub fn without_identity(&self, source: &str) {
        if let Some(e) = self.sources.borrow_mut().get_mut(source) {
            e.identity = false;
        }
    }

    pub fn secret(&self, source: &str) -> Option<Vec<u8>> {
        self.sources.borrow().get(source).map(|e| e.secret.clone())
    }
}

impl Provider for DoubleProvider {
    fn guarantees(&self, source: &Source) -> Guarantees {
        match self.sources.borrow().get(&source.id) {
            None => Guarantees { identity: unproven("no secret for this source"), delivery: unproven("no connector") },
            Some(e) => Guarantees {
                identity: if e.identity { Proof::Proven } else { unproven("signature not checkable") },
                delivery: if e.delivery { Proof::Proven } else { unproven("no stable delivery ID") },
            },
        }
    }

    fn verify(&self, source: &Source, message: &[u8], signature: &str) -> bool {
        self.sources.borrow().get(&source.id).is_some_and(|e| e.identity && verify_signature(&e.secret, message, signature))
    }

    fn synthetic(&self, source: &Source, sample: Sample, now_ms: i64, serial: u32) -> Option<RawDelivery> {
        let secret = self.secret(&source.id)?;
        Some(super::samples::build(sample, &source.installation, &secret, now_ms, serial))
    }
}

// ---------- recette visuelle ----------

/// Heure simulée de la recette : mercredi 16 décembre 2026, 10:00 à Paris.
pub const DEMO_NOW_MS: i64 = 1_797_411_600_000;

type Demo = super::Dispatcher<DoubleProvider, DoubleHost, ManualClock>;

fn destination(prompt: &str) -> Destination {
    Destination { project: "/Users/demo/projets/atelier".into(), prompt: prompt.into(), engine: "claude".into(), model: None, mode: RunMode::Plan }
}

fn condition(field: &str, value: &str) -> super::Condition {
    super::Condition { field: field.into(), value: value.into() }
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_owned()).collect()
}

/// Les quatre sources et règles de la recette (et des essais).
pub fn seed<H: crate::harness::schedule::Host>(d: &mut super::Dispatcher<DoubleProvider, H, ManualClock>, provider: &DoubleProvider) -> Result<(), String> {
    for (id, connector, installation, label, me) in [
        ("github-acme", Connector::Github, "4242", "acme (GitHub App)", "inser-bot[bot]"),
        ("linear-atelier", Connector::Linear, "atelier", "Atelier (Linear)", "Inser"),
        ("slack-equipe", Connector::Slack, "T0EQUIPE", "Équipe (Slack)", "B0INSER"),
        ("webhook-ci", Connector::Webhook, "ci-maison", "CI maison (webhook)", "inser-bot"),
    ] {
        d.link_source(id, connector, installation, label, Some(me))?;
        provider.link(id, format!("secret-synthetique-{id}").as_bytes());
    }
    let spec = |name: &str, source: &str, events: &[&str], filter: Vec<super::Condition>, fields: &[&str], prompt: &str, follow: &[&str]| TriggerSpec {
        name: name.into(),
        source: source.into(),
        events: strings(events),
        filter,
        fields: strings(fields),
        destination: destination(prompt),
        follow_ups: strings(follow),
        limits: TriggerLimits::default(),
    };
    d.create(
        "ci-echecs",
        spec(
            "Échecs de CI d'acme/api",
            "github-acme",
            &["workflow_run.completed"],
            vec![condition("repository", "acme/api"), condition("conclusion", "failure")],
            &["repository", "workflow", "branch", "conclusion", "commit", "url"],
            "Analyse l'échec de {workflow} sur {branch} ({commit}) et propose un correctif.",
            &["Relis le correctif proposé et liste les risques."],
        ),
    )?;
    d.create(
        "bugs-linear",
        spec("Tickets bug de l'atelier", "linear-atelier", &["Issue.create"], vec![condition("labels", "bug*")], &["identifier", "title", "team", "labels"], "Reproduis {identifier} « {title} » et propose une piste.", &[]),
    )?;
    d.create(
        "mentions-slack",
        spec("Mentions dans #ops", "slack-equipe", &["app_mention"], vec![condition("channel", "C0OPS")], &["channel", "thread"], "Une mention attend dans {channel} (fil {thread}) : prépare un résumé.", &[]),
    )?;
    d.create(
        "deploiements",
        spec(
            "Déploiements échoués en production",
            "webhook-ci",
            &["deploy.failed"],
            vec![condition("environment", "production")],
            &["service", "version", "environment", "subject"],
            "Le déploiement de {service} {version} a échoué : cherche la cause.",
            &["Propose un retour arrière de {service} si la cause n'est pas corrigeable."],
        ),
    )?;
    Ok(())
}

/// Attente bornée de la libération du verrou après une fermeture dans ce même processus.
const RELEASE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Rouvre juste après avoir fermé : un enfant lancé au même moment par `fork` dans un autre fil
/// (aperçu, terminal) garde une copie du verrou jusqu'à son `exec`. Seul ce refus est attendu,
/// borné ; tout autre refus revient aussitôt, et rien n'est écrit tant que le verrou manque.
pub(crate) fn reopen<T>(mut open: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let deadline = std::time::Instant::now() + RELEASE_WAIT;
    loop {
        match open() {
            Err(e) if e == super::store::owner_busy() && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            other => return other,
        }
    }
}

/// Le double piloté par la page : répartiteur, fournisseur et hôte simulés, horloge contrôlée,
/// dans un dossier temporaire créé pour lui seul.
pub struct DemoConsole {
    dispatcher: Option<Demo>,
    provider: DoubleProvider,
    host: DoubleHost,
    clock: ManualClock,
    dir: PathBuf,
    profile: PathBuf,
    root: PathBuf,
}

impl DemoConsole {
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn host(&self) -> &DoubleHost {
        &self.host
    }
    fn d(&self) -> &Demo {
        self.dispatcher.as_ref().expect("répartiteur ouvert")
    }
    fn d_mut(&mut self) -> &mut Demo {
        self.dispatcher.as_mut().expect("répartiteur ouvert")
    }

    /// Ferme le répartiteur (verrou rendu) puis le rouvre et réconcilie, comme un redémarrage.
    fn restart(&mut self) -> Result<super::Recovery, String> {
        self.dispatcher = None;
        let mut d = reopen(|| super::Dispatcher::open(&self.dir, &self.profile, self.provider.clone(), self.host.clone(), self.clock.clone()))?;
        let recovery = d.recover();
        self.dispatcher = Some(d);
        Ok(recovery)
    }
}

/// Crée le dossier temporaire exclusif et un historique de recette : trois copies d'un échec
/// GitHub, Linear et Slack, un webhook sans identifiant, quatre refus (hors filtre, périmé, boucle,
/// signature fausse), une exécution bornée dont la première étape échoue (la suivante reste
/// bloquée) et une coupure après enregistrement reprise au redémarrage.
pub fn demo() -> Result<DemoConsole, String> {
    let root = std::env::temp_dir().join(format!(
        "inser-us41-{}-{}",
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
    let dir = root.join("profil-demo.service").join("triggers");
    let clock = ManualClock::at(DEMO_NOW_MS - 3_600_000);
    let provider = DoubleProvider::default();
    let host = DoubleHost::persistent(&profile);
    let mut d = super::Dispatcher::open(&dir, &profile, provider.clone(), host.clone(), clock.clone())?;
    seed(&mut d, &provider)?;
    let sample = |d: &Demo, s: Sample, serial: u32| super::Console::sample(d, s, serial).ok_or_else(|| format!("{s:?}"));
    let failure = sample(&d, Sample::GithubCiFailure, 0)?;
    for _ in 0..3 {
        d.receive(failure.clone())?;
    }
    for s in [Sample::LinearBug, Sample::SlackMention, Sample::WebhookNoId, Sample::GithubCiSuccess, Sample::WebhookStale, Sample::WebhookLoop, Sample::WebhookForged] {
        d.receive(sample(&d, s, 0)?)?;
    }
    clock.advance(20 * 60_000);
    d.allow_runs("deploiements", 1)?;
    let ack = d.receive(sample(&d, Sample::WebhookDeploy, 0)?)?;
    if let Some(key) = ack.admitted.first().and_then(|k| k.rsplit_once('/')).map(|(k, _)| k.to_string()) {
        d.finish(&key, 0, RunStatus::Failed)?;
    }
    clock.advance(20 * 60_000);
    let cut = sample(&d, Sample::SlackMention, 1)?;
    let mut console = DemoConsole { dispatcher: Some(d), provider, host, clock: clock.clone(), dir, profile, root };
    console.d_mut().record_only(cut)?;
    console.restart()?;
    clock.set(DEMO_NOW_MS);
    Ok(console)
}

impl super::Console for DemoConsole {
    fn snapshot(&self) -> super::Snapshot {
        self.d().snapshot()
    }
    fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }
    fn capability(&self) -> crate::harness::schedule::HostCapability {
        crate::harness::schedule::Host::capability(&self.host)
    }
    fn guarantees(&self, source: &Source) -> Guarantees {
        self.provider.guarantees(source)
    }
    fn sample(&self, sample: Sample, serial: u32) -> Option<RawDelivery> {
        super::Console::sample(self.d(), sample, serial)
    }
    fn examine(&self, raw: &RawDelivery) -> super::Examination {
        self.d().examine(raw)
    }
    fn receive(&mut self, raw: RawDelivery) -> Result<super::Ack, String> {
        self.d_mut().receive(raw)
    }
    fn create(&mut self, id: &str, spec: TriggerSpec) -> Result<super::TriggerRule, String> {
        self.d_mut().create(id, spec)
    }
    fn edit(&mut self, id: &str, expected_revision: u32, spec: TriggerSpec) -> Result<super::TriggerRule, String> {
        self.d_mut().edit(id, expected_revision, spec)
    }
    fn allow_runs(&mut self, id: &str, seen_revision: u32) -> Result<super::TriggerRule, String> {
        self.d_mut().allow_runs(id, seen_revision)
    }
    fn drafts_only(&mut self, id: &str) -> Result<super::TriggerRule, String> {
        self.d_mut().drafts_only(id)
    }
    fn revoke(&mut self, source: &str) -> Result<super::Revocation, String> {
        self.d_mut().revoke_source(source)
    }
    fn interrupt_and_restart(&mut self, raw: RawDelivery) -> Option<Result<super::Recovery, String>> {
        Some(self.d_mut().record_only(raw).and_then(|_| self.restart()))
    }
}
