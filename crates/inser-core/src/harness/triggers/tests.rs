//! Essais US41 côté service : doubles déterministes, dossier temporaire jetable, horloge contrôlée.
//! Aucune connexion, aucun webhook réel, aucune tâche réelle.
use super::adapters::{self, sign, verify_signature};
use super::double::{DEMO_NOW_MS, DoubleProvider, seed};
use super::*;
use crate::harness::schedule::double::{DoubleHost, Fault, ManualClock};
use crate::harness::schedule::{Host as _, UpstreamHost};
use crate::i18n::{Language, with_language};

type D = Dispatcher<DoubleProvider, DoubleHost, ManualClock>;

struct Bench {
    tmp: tempfile::TempDir,
    provider: DoubleProvider,
    host: DoubleHost,
    clock: ManualClock,
}

impl Bench {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("profil-fictif");
        Self { provider: DoubleProvider::default(), host: DoubleHost::persistent(&profile), clock: ManualClock::at(DEMO_NOW_MS), tmp }
    }
    fn profile(&self) -> std::path::PathBuf {
        self.tmp.path().join("profil-fictif")
    }
    fn dir(&self) -> std::path::PathBuf {
        self.tmp.path().join("profil-fictif.service").join("triggers")
    }
    /// Ouvre, ou rouvre après `drop(d)` : seule la copie du verrou qu'un `fork` concurrent garde
    /// jusqu'à son `exec` est attendue, bornée (voir `us41_redemarrage_attend_…`).
    fn open(&self) -> D {
        super::double::reopen(|| Dispatcher::open(&self.dir(), &self.profile(), self.provider.clone(), self.host.clone(), self.clock.clone())).unwrap()
    }
    fn seeded(&self) -> D {
        let mut d = self.open();
        seed(&mut d, &self.provider).unwrap();
        d
    }
}

fn sample(d: &D, s: Sample) -> RawDelivery {
    Console::sample(d, s, 0).unwrap()
}

fn serial(d: &D, s: Sample, n: u32) -> RawDelivery {
    Console::sample(d, s, n).unwrap()
}

fn rejected(d: &D) -> Vec<RejectReason> {
    d.snapshot().journal.iter().filter_map(|e| if let Event::Rejected { reason, .. } = e.event { Some(reason) } else { None }).collect()
}

fn journal_bytes(b: &Bench) -> String {
    std::fs::read_to_string(b.dir().join("journal.jsonl")).unwrap_or_default()
}

/// T212 · les quatre adaptateurs sur événements synthétiques : signature, livraison, type, champs.
#[test]
fn us41_quatre_adaptateurs_synthetiques() {
    let secret = b"secret-synthetique";
    let now = DEMO_NOW_MS;
    let expected = [
        (Sample::GithubCiFailure, "workflow_run.completed", Some("gh-livraison-128"), "acme/api · CI #128", "conclusion", "failure"),
        (Sample::LinearBug, "Issue.create", Some("lin-livraison-42"), "ATL-42", "labels", "bug, export"),
        (Sample::SlackMention, "app_mention", Some("Ev0SLACK7"), "C0OPS", "channel", "C0OPS"),
        (Sample::WebhookDeploy, "deploy.failed", Some("deploiement-77"), "service-paiements", "environment", "production"),
        (Sample::WebhookNoId, "deploy.failed", None, "service-paiements", "service", "paiements"),
    ];
    for (s, kind, delivery, subject, field, value) in expected {
        let raw = samples::build(s, "inst-1", secret, now, 0);
        assert_eq!(raw.connector, s.connector());
        let signed = adapters::signed(&raw).unwrap();
        assert!(verify_signature(secret, &signed.message, &signed.signature), "{s:?} : signature");
        assert!(!verify_signature(b"autre", &signed.message, &signed.signature), "{s:?} : autre clé");
        let event = adapters::normalize(&raw).unwrap();
        assert_eq!((event.kind.as_str(), event.delivery.as_deref(), event.subject.as_str()), (kind, delivery, subject), "{s:?}");
        assert_eq!(event.fields.get(field).map(String::as_str), Some(value), "{s:?}");
        assert!(event.fields.len() <= EVENT_FIELDS_MAX && event.fields.values().all(|v| v.chars().count() <= VALUE_MAX));
        assert!((now - event.at_ms).abs() < STALE_AFTER_MS, "{s:?} : instant");
    }
    // Signature falsifiée ou absente.
    let forged = samples::build(Sample::WebhookForged, "inst-1", secret, now, 0);
    let signed = adapters::signed(&forged).unwrap();
    assert!(!verify_signature(secret, &signed.message, &signed.signature));
    let mut unsigned = samples::build(Sample::GithubCiFailure, "inst-1", secret, now, 0);
    unsigned.headers.retain(|(k, _)| k != "X-Hub-Signature-256");
    assert_eq!(adapters::signed(&unsigned), Err(RejectReason::Unverifiable));
    // Schéma, version et type.
    assert_eq!(adapters::normalize(&samples::build(Sample::WebhookMalformed, "i", secret, now, 0)), Err(RejectReason::Invalid));
    let webhook = |body: serde_json::Value| RawDelivery { connector: Connector::Webhook, installation: "i".into(), headers: vec![], body: body.to_string().into_bytes() };
    assert_eq!(adapters::normalize(&webhook(serde_json::json!({ "specversion": "2", "type": "x", "time_ms": 1, "data": {} }))), Err(RejectReason::UnsupportedVersion));
    assert_eq!(adapters::normalize(&webhook(serde_json::json!({ "type": "x", "time_ms": 1, "data": {} }))), Err(RejectReason::Invalid));
    let slack = RawDelivery { connector: Connector::Slack, installation: "i".into(), headers: vec![], body: br#"{"type":"url_verification","challenge":"c"}"#.to_vec() };
    assert_eq!(adapters::normalize(&slack), Err(RejectReason::UnexpectedType));
    let mut ping = samples::build(Sample::GithubCiFailure, "i", secret, now, 0);
    ping.headers[0].1 = "ping".into();
    assert_eq!(adapters::normalize(&ping), Err(RejectReason::UnexpectedType));
    assert_eq!(sign(b"k", b"m").len(), 64);
}

/// AC-41.1 · trois copies du même échec de CI : un seul brouillon qualifié, deux répétitions
/// identifiées, aucune session et aucun envoi vers la source.
#[test]
fn us41_ac1_trois_livraisons_un_seul_brouillon() {
    let b = Bench::new();
    let mut d = b.seeded();
    let raw = sample(&d, Sample::GithubCiFailure);
    let acks: Vec<Ack> = (0..3).map(|_| d.receive(raw.clone()).unwrap()).collect();
    assert_eq!(acks[0].drafted.len(), 1);
    assert!(acks[1].drafted.is_empty() && acks[1].duplicates.len() == 1 && acks[2].duplicates.len() == 1);
    let snap = d.snapshot();
    assert_eq!(snap.deliveries.len(), 1);
    let only = &snap.deliveries[0];
    assert_eq!(only.repeats, 2);
    assert!(only.stable);
    let Decision::Drafted { prompt, held } = &only.decision else { panic!("{:?}", only.decision) };
    assert_eq!(*held, None);
    assert!(prompt.starts_with("Analyse l'échec de CI sur main (0123456789ab)"), "{prompt}");
    assert!(prompt.contains(MARKER), "marque d'origine contre les boucles");
    let duplicates = snap.journal.iter().filter(|e| matches!(e.event, Event::Duplicate { .. })).count();
    assert_eq!(duplicates, 2);
    assert!(b.host.requests().is_empty(), "aucune session ouverte en mode brouillon");
    assert_eq!(b.host.approvals_answered(), 0);
}

/// AC-41.2 · hors périmètre, périmé, invalide, boucle, signature fausse, origine inconnue : motif
/// consigné sans contenu, aucune livraison enregistrée, aucune session.
#[test]
fn us41_ac2_refus_motive_sans_contenu_ni_session() {
    let b = Bench::new();
    let mut d = b.seeded();
    let cases = [
        (Sample::GithubCiSuccess, RejectReason::OutOfScope),
        (Sample::WebhookStale, RejectReason::Stale),
        (Sample::WebhookMalformed, RejectReason::Invalid),
        (Sample::WebhookLoop, RejectReason::Loop),
        (Sample::WebhookForged, RejectReason::Unverifiable),
        (Sample::UnknownOrigin, RejectReason::UnknownOrigin),
    ];
    for (s, reason) in cases {
        let raw = sample(&d, s);
        assert_eq!(d.examine(&raw).rejected, Some(reason), "{s:?} examiné");
        assert_eq!(d.receive(raw).unwrap().rejected, Some(reason), "{s:?} reçu");
    }
    // Un événement de la règle elle-même (identité de l'intégration) est aussi une boucle.
    let mut own = sample(&d, Sample::WebhookDeploy);
    let body = String::from_utf8(own.body.clone()).unwrap().replace("pipeline-fictif", "inser-bot");
    let ts = own.header("X-Inser-Timestamp").unwrap().to_string();
    own.body = body.into_bytes();
    let secret = b.provider.secret("webhook-ci").unwrap();
    own.headers[1].1 = format!("sha256={}", sign(&secret, &[ts.as_bytes(), b".", &own.body].concat()));
    assert_eq!(d.receive(own).unwrap().rejected, Some(RejectReason::Loop));
    assert_eq!(rejected(&d).len(), 7);
    assert!(d.snapshot().deliveries.is_empty());
    assert!(b.host.requests().is_empty());
    let journal = journal_bytes(&b);
    for secretish in ["Corrige le calcul", "Relance demandée", "pipeline-fictif", "paiements", "secret-synthetique", "acme/api"] {
        assert!(!journal.contains(secretish), "contenu sensible dans le journal : {secretish}");
    }
}

/// SC-041 · trois livraisons identiques et quatre non admissibles : une seule préparation. En mode
/// activé, chaque événement admis donne au plus une exécution et zéro boucle.
#[test]
fn us41_sc041_une_preparation_puis_une_execution_par_evenement() {
    let b = Bench::new();
    let mut d = b.seeded();
    let failure = sample(&d, Sample::GithubCiFailure);
    for _ in 0..3 {
        d.receive(failure.clone()).unwrap();
    }
    for s in [Sample::GithubCiSuccess, Sample::WebhookStale, Sample::WebhookMalformed, Sample::WebhookLoop] {
        assert!(d.receive(sample(&d, s)).unwrap().rejected.is_some(), "{s:?}");
    }
    let prepared = d.snapshot().deliveries.iter().filter(|x| matches!(x.decision, Decision::Drafted { .. })).count();
    assert_eq!(prepared, 1);
    // Mode activé (activation distincte), trois copies d'un déploiement échoué et une boucle.
    d.allow_runs("deploiements", 1).unwrap();
    let deploy = sample(&d, Sample::WebhookDeploy);
    for _ in 0..3 {
        d.receive(deploy.clone()).unwrap();
    }
    assert_eq!(d.receive(sample(&d, Sample::WebhookLoop)).unwrap().rejected, Some(RejectReason::Loop));
    assert_eq!(b.host.admitted().len(), 1, "une exécution pour un événement admis");
    assert_eq!(b.host.repeated(), 0);
    let run = d.snapshot().deliveries.into_iter().find(|x| x.rule == "deploiements").unwrap();
    assert_eq!(run.repeats, 2);
    let Decision::Run { steps } = &run.decision else { panic!("{:?}", run.decision) };
    assert!(matches!(steps[0], StepState::Admitted { .. }));
    assert_eq!(steps[1], StepState::Waiting, "l'étape dépendante attend le reçu et la réussite");
    let request = &b.host.requests()[0];
    assert!(request.destination.prompt.contains("paiements 2.4.1"));
    assert!(request.destination.prompt.contains(MARKER));
}

/// AC-41.3 · coupure après l'enregistrement et avant tout départ : reprise réconciliée au
/// redémarrage, une seule admission.
#[test]
fn us41_ac3_coupure_apres_enregistrement_reprise_une_fois() {
    let b = Bench::new();
    let mut d = b.seeded();
    d.allow_runs("deploiements", 1).unwrap();
    let deploy = sample(&d, Sample::WebhookDeploy);
    let mention = sample(&d, Sample::SlackMention);
    let keys = [d.record_only(deploy.clone()).unwrap(), d.record_only(mention).unwrap()].concat();
    assert_eq!(keys.len(), 2);
    assert!(b.host.requests().is_empty());
    drop(d);
    let mut d = b.open();
    let ack = d.receive(deploy).unwrap();
    let recovery = ack.recovery.expect("reprise avant la nouvelle décision");
    assert_eq!(recovery.resumed.len(), 2, "{recovery:?}");
    assert_eq!(ack.duplicates.len(), 1, "la livraison renvoyée est une répétition");
    assert_eq!(b.host.admitted().len(), 1);
    assert_eq!(b.host.repeated(), 0);
    let snap = d.snapshot();
    assert!(snap.deliveries.iter().any(|x| x.rule == "mentions-slack" && matches!(x.decision, Decision::Drafted { .. })));
    assert!(snap.journal.iter().filter(|e| e.event == Event::Resumed).count() == 2);
}

/// AC-41.3 et T209 · révocation entre la préparation et l'admission : priorité à la révocation,
/// aucun départ, même après redémarrage ; toute nouvelle livraison est refusée.
#[test]
fn us41_ac3_revocation_entre_preparation_et_admission() {
    let b = Bench::new();
    let mut d = b.seeded();
    d.allow_runs("deploiements", 1).unwrap();
    let deploy = sample(&d, Sample::WebhookDeploy);
    let keys = d.record_only(deploy.clone()).unwrap();
    let revocation = d.revoke_source("webhook-ci").unwrap();
    assert_eq!(revocation.cancelled, keys);
    drop(d);
    let mut d = b.open();
    let recovery = d.recover();
    assert!(recovery.resumed.is_empty() && recovery.errors.is_empty(), "{recovery:?}");
    assert_eq!(d.receive(deploy).unwrap().rejected, Some(RejectReason::Revoked));
    assert!(b.host.requests().is_empty(), "aucun départ après révocation");
    assert!(matches!(d.delivery(&keys[0]).unwrap().decision, Decision::Cancelled { why: Stop::Revoked }));
    assert!(d.allow_runs("deploiements", 1).is_err());
    // Révocation d'une source dont un enregistrement attend encore sa reprise (sans révoquer avant) :
    let b = Bench::new();
    let mut d = b.seeded();
    let keys = d.record_only(sample(&d, Sample::LinearBug)).unwrap();
    drop(d);
    let mut d = b.open();
    d.revoke_source("linear-atelier").unwrap();
    assert!(d.recover().resumed.is_empty());
    assert!(matches!(d.delivery(&keys[0]).unwrap().decision, Decision::Cancelled { why: Stop::Revoked }));
}

/// AC-41.3 · coupure au milieu d'une révocation (source enregistrée révoquée, événements en
/// attente pas encore annulés) : à la reprise, la révocation prime, rien ne part.
#[test]
fn us41_ac3_coupure_pendant_la_revocation_reprise_sans_depart() {
    let b = Bench::new();
    let mut d = b.seeded();
    d.allow_runs("deploiements", 1).unwrap();
    let keys = d.record_only(sample(&d, Sample::WebhookDeploy)).unwrap();
    let mut source = d.snapshot().sources.into_iter().find(|s| s.id == "webhook-ci").unwrap();
    source.state = SourceState::Revoked { at_ms: DEMO_NOW_MS };
    d.registry().save_source(&source).unwrap();
    drop(d);
    let mut d = b.open();
    let recovery = d.recover();
    assert_eq!(recovery.cancelled, keys, "{recovery:?}");
    assert!(recovery.resumed.is_empty());
    assert!(b.host.requests().is_empty(), "aucun départ après révocation");
    assert!(matches!(d.delivery(&keys[0]).unwrap().decision, Decision::Cancelled { why: Stop::Revoked }));
}

/// AC-41.3 · étape réservée sans reçu : relue auprès de l'hôte, jamais renvoyée ; les étapes
/// dépendantes restent bloquées.
#[test]
fn us41_ac3_etape_sans_recu_relue_jamais_renvoyee() {
    // Admise mais réponse perdue : la relecture rattache le reçu.
    let b = Bench::new();
    let mut d = b.seeded();
    d.allow_runs("deploiements", 1).unwrap();
    b.host.fault(Fault::LoseReceipt);
    let ack = d.receive(sample(&d, Sample::WebhookDeploy)).unwrap();
    assert_eq!(ack.uncertain.len(), 1);
    assert!(matches!(d.rule("deploiements").unwrap().state, TriggerState::Paused { reason: TriggerPause::Uncertain, .. }));
    drop(d);
    let mut d = b.open();
    let recovery = d.recover();
    assert_eq!(recovery.attached.len(), 1, "{recovery:?}");
    assert_eq!(b.host.requests().len(), 1, "jamais renvoyée");
    let x = d.snapshot().deliveries.remove(0);
    let Decision::Run { steps } = &x.decision else { panic!() };
    assert!(matches!(steps[0], StepState::Admitted { .. }));
    assert_eq!(steps[1], StepState::Blocked { why: Stop::PreviousFailed });

    // Coupure entre la réservation et l'appel, hôte muet : à vérifier, règle suspendue.
    let b = Bench::new();
    let mut d = b.seeded();
    d.allow_runs("deploiements", 1).unwrap();
    let key = d.record_only(sample(&d, Sample::WebhookDeploy)).unwrap().remove(0);
    let mut x = d.delivery(&key).unwrap();
    x.decision = Decision::Run { steps: vec![StepState::Reserved, StepState::Waiting] };
    d.registry().update(&x).unwrap();
    drop(d);
    b.host.set_lookup_unknown(true);
    let mut d = b.open();
    let recovery = d.recover();
    assert_eq!(recovery.uncertain.len(), 1);
    assert!(b.host.requests().is_empty());
    let Decision::Run { steps } = d.delivery(&key).unwrap().decision else { panic!() };
    assert!(matches!(steps[0], StepState::Uncertain { .. }));
    assert_eq!(steps[1], StepState::Blocked { why: Stop::PreviousFailed });
    assert!(matches!(d.rule("deploiements").unwrap().state, TriggerState::Paused { reason: TriggerPause::Uncertain, .. }));
    // Toujours muet au redémarrage suivant : rien ne change, rien ne part.
    drop(d);
    let mut d = b.open();
    assert!(d.recover().uncertain.is_empty());
    assert!(b.host.requests().is_empty());

    // Rien d'admis, réponse perdue, l'hôte prouve l'absence : close, jamais renvoyée.
    let b = Bench::new();
    let mut d = b.seeded();
    d.allow_runs("deploiements", 1).unwrap();
    b.host.fault(Fault::Uncertain);
    d.receive(sample(&d, Sample::WebhookDeploy)).unwrap();
    drop(d);
    let mut d = b.open();
    assert_eq!(d.recover().interrupted.len(), 1);
    assert_eq!(b.host.requests().len(), 1);
    assert!(b.host.admitted().is_empty());
}

/// Étapes bornées : la suivante part après la réussite avec reçu ; un échec ou une révocation la
/// bloque.
#[test]
fn us41_etapes_dependantes_bloquees_ou_enchainees() {
    let b = Bench::new();
    let mut d = b.seeded();
    d.allow_runs("deploiements", 1).unwrap();
    let ack = d.receive(sample(&d, Sample::WebhookDeploy)).unwrap();
    let key = ack.recorded[0].clone();
    assert!(d.finish(&key, 1, RunStatus::Succeeded).is_err(), "l'étape 2 ne travaille pas");
    d.finish(&key, 0, RunStatus::Succeeded).unwrap();
    assert_eq!(b.host.admitted().len(), 2);
    assert!(b.host.requests()[1].destination.prompt.starts_with("Propose un retour arrière de paiements"));
    // Échec : l'étape dépendante reste bloquée.
    let ack = d.receive(serial(&d, Sample::WebhookDeploy, 1)).unwrap();
    let key = ack.recorded[0].clone();
    d.finish(&key, 0, RunStatus::Failed).unwrap();
    let Decision::Run { steps } = d.delivery(&key).unwrap().decision else { panic!() };
    assert_eq!(steps[1], StepState::Blocked { why: Stop::PreviousFailed });
    // Révocation pendant la première étape : la suivante ne part pas.
    let ack = d.receive(serial(&d, Sample::WebhookDeploy, 2)).unwrap();
    let key = ack.recorded[0].clone();
    let revocation = d.revoke_source("webhook-ci").unwrap();
    assert_eq!(revocation.blocked, vec![key.clone()]);
    assert!(d.finish(&key, 0, RunStatus::Succeeded).is_ok());
    let Decision::Run { steps } = d.delivery(&key).unwrap().decision else { panic!() };
    assert_eq!(steps[1], StepState::Blocked { why: Stop::Revoked });
    assert_eq!(b.host.admitted().len(), 4, "deux premières étapes, une seconde, une première");
}

/// Sans garantie prouvée, refus explicite : fournisseur réel, hôte réel, livraison instable.
#[test]
fn us41_sans_garantie_refus_explicite() {
    // Fournisseur réel : aucune signature vérifiable, tout est refusé sans être lu.
    let b = Bench::new();
    let mut d = Dispatcher::open(&b.dir(), &b.profile(), UpstreamProvider, b.host.clone(), b.clock.clone()).unwrap();
    d.link_source("webhook-ci", Connector::Webhook, "ci-maison", "CI", None).unwrap();
    let raw = samples::build(Sample::WebhookDeploy, "ci-maison", b"x", DEMO_NOW_MS, 0);
    assert_eq!(d.receive(raw).unwrap().rejected, Some(RejectReason::Unverifiable));
    assert!(!UpstreamProvider.guarantees(&d.snapshot().sources[0]).identity.proven());
    drop(d);
    // Hôte réel (admission indisponible) : l'activation de l'exécution est refusée avec sa raison.
    let b = Bench::new();
    let view = crate::harness::service::ServiceView {
        incompatible: None,
        mode: Ok(crate::harness::service::Mode::Persistent),
        owner: crate::harness::service::Owner::Absent,
        interrupted: None,
        uncertain: Vec::new(),
        last_failure: None,
        stopped: false,
    };
    let upstream = UpstreamHost::from_service(&b.profile(), &view, None);
    let mut d = Dispatcher::open(&b.dir(), &b.profile(), b.provider.clone(), upstream, b.clock.clone()).unwrap();
    seed(&mut d, &b.provider).unwrap();
    let refusal = d.allow_runs("deploiements", 1).unwrap_err();
    assert!(refusal.contains("not running"), "{refusal}");
    drop(d);
    // Livraison sans identifiant stable : brouillon et revue manuelle, même en mode exécution.
    let b = Bench::new();
    let mut d = b.seeded();
    d.allow_runs("deploiements", 1).unwrap();
    let ack = d.receive(sample(&d, Sample::WebhookNoId)).unwrap();
    assert_eq!(ack.drafted.len(), 1);
    let x = d.snapshot().deliveries.remove(0);
    assert!(!x.stable && x.delivery.starts_with("content:"));
    assert!(matches!(x.decision, Decision::Drafted { held: Some(Held::NoStableId), .. }));
    // Répétée : même empreinte de contenu, répétition sans effet.
    assert_eq!(d.receive(sample(&d, Sample::WebhookNoId)).unwrap().duplicates.len(), 1);
    // Fournisseur qui ne prouve plus la livraison stable : activation refusée.
    b.provider.without_stable_delivery("github-acme");
    assert!(d.allow_runs("ci-echecs", 1).unwrap_err().contains("stable delivery"));
    b.provider.without_identity("linear-atelier");
    assert_eq!(d.receive(sample(&d, Sample::LinearBug)).unwrap().rejected, Some(RejectReason::Unverifiable));
    assert!(b.host.requests().is_empty());
}

/// Bornes : tailles, nombre d'en-têtes, champs admis seuls gardés, validation de la règle.
#[test]
fn us41_bornes_tailles_et_champs_admis() {
    let b = Bench::new();
    let mut d = b.seeded();
    let mut big = sample(&d, Sample::WebhookDeploy);
    big.body = vec![b' '; BODY_MAX + 1];
    assert_eq!(d.receive(big).unwrap().rejected, Some(RejectReason::TooLarge));
    let mut headers = sample(&d, Sample::WebhookDeploy);
    headers.headers.extend((0..HEADERS_MAX).map(|i| (format!("x-{i}"), "v".to_string())));
    assert_eq!(d.receive(headers).unwrap().rejected, Some(RejectReason::TooLarge));
    let mut long = sample(&d, Sample::WebhookDeploy);
    long.headers.push(("x-long".into(), "v".repeat(HEADER_MAX + 1)));
    assert_eq!(d.receive(long).unwrap().rejected, Some(RejectReason::TooLarge));
    d.receive(sample(&d, Sample::GithubCiFailure)).unwrap();
    let x = d.snapshot().deliveries.remove(0);
    let allowed = d.rule("ci-echecs").unwrap().latest().unwrap().spec.fields.clone();
    assert!(x.fields.keys().all(|k| allowed.contains(k)));
    assert!(!x.fields.contains_key("actor"), "un champ non admis n'est pas gardé");
    assert_eq!(adapters::bounded(&"é".repeat(VALUE_MAX + 50)).chars().count(), VALUE_MAX);
    assert_eq!(adapters::bounded("a\u{0}b\nc"), "a b c");
    // Validation d'une version.
    let source = d.snapshot().sources.into_iter().find(|s| s.id == "github-acme").unwrap();
    let base = d.rule("ci-echecs").unwrap().latest().unwrap().spec.clone();
    let bad = |f: &dyn Fn(&mut TriggerSpec)| {
        let mut s = base.clone();
        f(&mut s);
        validate(&s, &source)
    };
    assert!(bad(&|_| {}).is_ok());
    assert!(bad(&|s| s.events = vec!["push".into()]).is_err());
    assert!(bad(&|s| s.fields.push("secret".into())).is_err());
    assert!(bad(&|s| s.fields = (0..=FIELDS_MAX).map(|_| "url".into()).collect()).is_err());
    assert!(bad(&|s| s.destination.prompt = "Regarde {actor}".into()).unwrap_err().contains("{actor}"));
    assert!(bad(&|s| s.follow_ups = vec!["a".into(); FOLLOW_UPS_MAX + 1]).is_err());
    assert!(bad(&|s| s.filter.push(Condition { field: "inconnu".into(), value: "x".into() })).is_err());
    assert!(bad(&|s| s.destination.project = "relatif".into()).is_err());
    assert_eq!(placeholders("{a} {b} {a} {B} {"), vec!["a".to_string(), "b".to_string()]);
}

/// Plafond quotidien : au-delà, un brouillon retenu, jamais une exécution de plus.
#[test]
fn us41_plafond_quotidien_brouillon_retenu() {
    let b = Bench::new();
    let mut d = b.seeded();
    let mut spec = d.rule("deploiements").unwrap().latest().unwrap().spec.clone();
    spec.limits.max_runs_per_day = 1;
    d.allow_runs("deploiements", 1).unwrap();
    d.edit("deploiements", 1, spec).unwrap();
    assert_eq!(d.rule("deploiements").unwrap().state, TriggerState::Drafts, "une nouvelle version revient au brouillon");
    d.allow_runs("deploiements", 2).unwrap();
    d.receive(sample(&d, Sample::WebhookDeploy)).unwrap();
    let ack = d.receive(serial(&d, Sample::WebhookDeploy, 1)).unwrap();
    assert_eq!(ack.drafted.len(), 1);
    assert_eq!(b.host.admitted().len(), 1);
    let held = d.snapshot().deliveries.into_iter().filter_map(|x| if let Decision::Drafted { held, .. } = x.decision { held } else { None }).collect::<Vec<_>>();
    assert_eq!(held, vec![Held::DailyCap]);
    d.drafts_only("deploiements").unwrap();
    assert_eq!(d.examine(&serial(&d, Sample::WebhookDeploy, 2)).rules, vec![("deploiements".to_string(), RuleVerdict::Draft { held: None })]);
}

/// Registre privé, unique écrivain, profil propriétaire ; lecture sans verrou.
#[test]
fn us41_registre_prive_et_unique_ecrivain() {
    let b = Bench::new();
    let mut d = b.seeded();
    d.receive(sample(&d, Sample::GithubCiFailure)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&b.dir()), 0o700);
        assert_eq!(mode(&b.dir().join("journal.jsonl")), 0o600);
        assert_eq!(mode(&b.dir().join("sources").join("github-acme.json")), 0o600);
    }
    let sources = std::fs::read_to_string(b.dir().join("sources").join("webhook-ci.json")).unwrap();
    assert!(!sources.contains("secret"), "aucun secret dans le registre");
    let second = Dispatcher::open(&b.dir(), &b.profile(), b.provider.clone(), b.host.clone(), b.clock.clone());
    assert!(second.err().is_some_and(|e| e.contains("Another owner")));
    let read = read_snapshot(&b.dir(), &b.profile()).unwrap().unwrap();
    assert_eq!(read.deliveries.len(), 1);
    assert!(read_snapshot(&b.dir(), &b.tmp.path().join("autre-profil")).is_err());
    drop(d);
    let other = super::double::reopen(|| Dispatcher::open(&b.dir(), &b.tmp.path().join("autre-profil"), b.provider.clone(), b.host.clone(), b.clock.clone()));
    assert!(other.err().is_some_and(|e| e.contains("another profile")));
    with_language(Language::French, || {
        let e = super::double::reopen(|| Dispatcher::open(&b.dir(), &b.tmp.path().join("autre-profil"), b.provider.clone(), b.host.clone(), b.clock.clone())).err().unwrap();
        assert!(e.contains("appartiennent à un autre profil"), "{e}");
    });
}

/// Recette visuelle : la console du double se construit dans un dossier temporaire neuf, avec les
/// états attendus, sans aucune exécution réelle.
#[test]
fn us41_console_de_recette_du_double() {
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let mut console = super::double::demo().unwrap();
    let _cleanup = Cleanup(console.root().to_path_buf());
    let snap = Console::snapshot(&console);
    assert_eq!(Console::now_ms(&console), DEMO_NOW_MS);
    assert_eq!(snap.sources.len(), 4);
    let ci: Vec<_> = snap.deliveries.iter().filter(|x| x.rule == "ci-echecs").collect();
    assert_eq!(ci.len(), 1);
    assert_eq!(ci[0].repeats, 2);
    let no_id = snap.deliveries.iter().find(|x| x.rule == "deploiements" && !x.stable).unwrap();
    assert!(matches!(no_id.decision, Decision::Drafted { held: None, .. }));
    let run = snap.deliveries.iter().find(|x| x.rule == "deploiements" && x.stable).unwrap();
    let Decision::Run { steps } = &run.decision else { panic!("{:?}", run.decision) };
    assert!(matches!(steps[0], StepState::Finished { status: RunStatus::Failed, .. }));
    assert_eq!(steps[1], StepState::Blocked { why: Stop::PreviousFailed });
    assert_eq!(snap.deliveries.iter().filter(|x| x.rule == "mentions-slack").count(), 2, "dont la reprise après coupure");
    assert!(snap.journal.iter().any(|e| e.event == Event::Resumed));
    assert_eq!(rejected_of(&snap).len(), 4);
    assert_eq!(console.host().admitted().len(), 1);
    // La page : rejouer l'échec GitHub donne une répétition, la coupure une reprise.
    let raw = Console::sample(&console, Sample::GithubCiFailure, 0).unwrap();
    assert!(matches!(Console::examine(&console, &raw).rules[0].1, RuleVerdict::Duplicate { .. }));
    assert_eq!(Console::receive(&mut console, raw).unwrap().duplicates.len(), 1);
    let cut = Console::sample(&console, Sample::LinearBug, 7).unwrap();
    let recovery = Console::interrupt_and_restart(&mut console, cut).unwrap().unwrap();
    assert_eq!(recovery.resumed.len(), 1);
    assert_eq!(Console::revoke(&mut console, "slack-equipe").unwrap().cancelled.len(), 0);
    // L'éditeur de la page : créer puis modifier sur le double, refus sur la source révoquée.
    let mut spec = snap.rules.iter().find(|r| r.id == "bugs-linear").unwrap().latest().unwrap().spec.clone();
    spec.name = "Tickets urgents".into();
    assert_eq!(Console::create(&mut console, "urgents", spec.clone()).unwrap().state, TriggerState::Drafts);
    spec.limits.max_runs_per_day = 2;
    assert_eq!(Console::edit(&mut console, "urgents", 1, spec).unwrap().versions.len(), 2);
    let mut slack = snap.rules.iter().find(|r| r.id == "mentions-slack").unwrap().latest().unwrap().spec.clone();
    slack.name = "Mentions modifiées".into();
    assert!(Console::edit(&mut console, "mentions-slack", 1, slack).unwrap_err().contains("revoked"));
    assert_eq!(console.host().admitted().len(), 1, "l'édition ne lance rien");
}

/// Le banc commun des verrous : un enfant arrêté entre `fork` et `exec` ([`crate::file_lock`]).
#[cfg(target_os = "macos")]
use crate::file_lock::testing::ForkedChild;

/// I83, US50 · course observée sous charge (`Another owner…` au redémarrage du double) : un enfant
/// lancé par `fork` dans un autre fil garde une copie du verrou jusqu'à son `exec`. Le registre rend
/// son verrou explicitement à sa fermeture ([`crate::file_lock`]) : la réouverture passe aussitôt,
/// copie encore ouverte, et une vraie seconde ouverture reste refusée.
#[cfg(target_os = "macos")]
#[test]
fn us41_redemarrage_libre_meme_si_un_fork_garde_une_copie_du_verrou() {
    let b = Bench::new();
    let d = b.open();
    // L'ordre fautif, déterministe : la copie héritée est encore ouverte après la fermeture.
    let holder = ForkedChild::hold();
    let open = || Dispatcher::open(&b.dir(), &b.profile(), b.provider.clone(), b.host.clone(), b.clock.clone());
    let busy = open().err();
    drop(d);
    let reopened = open();
    let second = open().err();
    holder.release();
    assert!(busy.is_some_and(|e| e.contains("Another owner")), "verrou tenu : la seconde ouverture est refusée");
    assert!(reopened.is_ok(), "verrou rendu, copie héritée encore ouverte : {:?}", reopened.err());
    assert!(second.is_some_and(|e| e.contains("Another owner")), "rouvert : de nouveau exclusif");
    drop(reopened);
    // Le chemin de l'échec observé : coupure puis redémarrage de la console du double, pendant
    // qu'un enfant garde une copie du verrou.
    let mut console = super::double::demo().unwrap();
    let root = console.root().to_path_buf();
    let cut = Console::sample(&console, Sample::LinearBug, 7).unwrap();
    let releaser = ForkedChild::hold().release_soon();
    let recovery = Console::interrupt_and_restart(&mut console, cut).unwrap();
    releaser.join().unwrap();
    drop(console);
    let _ = std::fs::remove_dir_all(root);
    assert_eq!(recovery.unwrap().resumed.len(), 1, "une seule reprise après le redémarrage");
}

fn rejected_of(snap: &Snapshot) -> Vec<RejectReason> {
    snap.journal.iter().filter_map(|e| if let Event::Rejected { reason, .. } = e.event { Some(reason) } else { None }).collect()
}

/// L'hôte réel tel que vu sans service : la capacité reste celle de US40, rien n'est garanti.
#[test]
fn us41_capacite_hote_contrat_us40() {
    let b = Bench::new();
    let d = b.seeded();
    assert!(crate::harness::schedule::check(&d.host().capability(), &b.profile()).is_none());
    assert_eq!(HostHold::of(&crate::harness::schedule::Block::NoGuarantee("x".into())), HostHold::NoGuarantee);
    assert!(HostHold::NoGuarantee.message().contains("idempotent"));
}

/// FR-041 · création et modification versionnée par le port typé : brouillon par défaut et après
/// modification, version revue, source révoquée ou changée, bornes et champs autorisés, activation
/// distincte ; aucun refus n'écrit quoi que ce soit.
#[test]
fn us41_trigger_creation_modification_versionnee_par_la_console() {
    let b = Bench::new();
    let mut d = b.seeded();
    let base = d.rule("ci-echecs").unwrap().latest().unwrap().spec.clone();
    let files = |b: &Bench| (journal_bytes(b), std::fs::read_dir(b.dir().join("rules")).unwrap().count());
    // Création par la console : brouillon, version 1, aucune session.
    let mut spec = base.clone();
    spec.name = "Échecs sur release".into();
    spec.filter = vec![Condition { field: "branch".into(), value: "release/*".into() }];
    let created = Console::create(&mut d, "ci-release", spec.clone()).unwrap();
    assert_eq!((created.state, created.versions.len()), (TriggerState::Drafts, 1));
    assert!(b.host.requests().is_empty());
    // Refus sans écriture : identifiant pris, bornes, champ ou événement inconnu.
    let before = files(&b);
    assert!(Console::create(&mut d, "ci-release", spec.clone()).unwrap_err().contains("already used"));
    let mut over = spec.clone();
    over.limits.max_runs_per_day = 25;
    assert!(Console::create(&mut d, "ci-trop", over).unwrap_err().contains("between 1 and 24"));
    let mut field = spec.clone();
    field.fields.push("secret".into());
    assert!(Console::create(&mut d, "ci-champ", field).unwrap_err().contains("secret is not a field"));
    let mut event = spec.clone();
    event.events = vec!["push".into()];
    assert!(Console::create(&mut d, "ci-push", event).is_err());
    assert_eq!(files(&b), before, "un refus n'écrit rien");
    // Modification : version revue obligatoire, source fixe, nouvelle version en brouillon.
    let mut v2 = spec.clone();
    v2.limits.max_minutes = 10;
    assert!(Console::edit(&mut d, "ci-release", 2, v2.clone()).unwrap_err().contains("Review it first"));
    let mut moved = v2.clone();
    moved.source = "linear-atelier".into();
    assert!(Console::edit(&mut d, "ci-release", 1, moved).unwrap_err().contains("source"));
    assert!(Console::edit(&mut d, "ci-release", 1, spec.clone()).unwrap_err().contains("Nothing changed"));
    assert_eq!(files(&b), before, "un refus de modification n'écrit rien");
    Console::allow_runs(&mut d, "ci-release", 1).unwrap();
    let edited = Console::edit(&mut d, "ci-release", 1, v2.clone()).unwrap();
    assert_eq!((edited.state, edited.versions.len()), (TriggerState::Drafts, 2), "modifier remet en brouillon");
    assert_eq!(edited.versions[0].spec, spec, "la version précédente reste lisible");
    assert!(Console::allow_runs(&mut d, "ci-release", 1).unwrap_err().contains("Review version 2"), "activation de la version revue seulement");
    // Source révoquée : ni création ni modification, l'activation reste refusée.
    Console::revoke(&mut d, "github-acme").unwrap();
    let before = files(&b);
    let mut v3 = v2.clone();
    v3.limits.max_minutes = 12;
    assert!(Console::edit(&mut d, "ci-release", 2, v3).unwrap_err().contains("revoked"));
    assert!(Console::create(&mut d, "ci-apres", spec.clone()).unwrap_err().contains("revoked"));
    assert!(Console::allow_runs(&mut d, "ci-release", 2).unwrap_err().contains("revoked"));
    assert_eq!(files(&b), before);
    assert!(b.host.requests().is_empty(), "aucune session pendant toute l'édition");
    with_language(Language::French, || {
        let mut v4 = v2.clone();
        v4.limits.max_minutes = 14;
        assert_eq!(Console::edit(&mut d, "ci-release", 2, v4).unwrap_err(), "Cette source est révoquée.");
    });
}
