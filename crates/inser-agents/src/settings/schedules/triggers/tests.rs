//! T209 et T211 · événements répétés, invalides, expirés, circulaires, révocation entre préparation
//! et admission ; aperçu des champs admis ; brouillon distinct d'un travail admis. Fournisseur,
//! hôte et horloge de test locaux, dossier temporaire jetable ; aucune connexion ni tâche réelle.
use super::*;
use inser_core::harness::schedule::{Admission, AdmissionRequest, AdmitError, Clock, Destination, Host, HostCapability, Lookup, RunMode};
use inser_core::harness::service::Mode;
use inser_core::harness::triggers::{self as core, Dispatcher, Provider, RawDelivery, TriggerLimits, TriggerSpec, adapters, samples};
use inser_core::i18n::{Language, with_language};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

/// Mercredi 16 décembre 2026, 10:00 à Paris.
const NOW: i64 = 1_797_411_600_000;

#[derive(Clone)]
struct TestClock(Rc<Cell<i64>>);

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.get()
    }
}

/// Fournisseur déterministe : un secret synthétique par source, garanties prouvées.
#[derive(Clone, Default)]
struct TestProvider(Rc<RefCell<BTreeMap<String, Vec<u8>>>>);

impl Provider for TestProvider {
    fn guarantees(&self, source: &Source) -> Guarantees {
        let known = self.0.borrow().contains_key(&source.id);
        let proof = if known { Proof::Proven } else { Proof::Unproven("aucun secret (essai)".into()) };
        Guarantees { identity: proof.clone(), delivery: proof }
    }
    fn verify(&self, source: &Source, message: &[u8], signature: &str) -> bool {
        self.0.borrow().get(&source.id).is_some_and(|k| adapters::verify_signature(k, message, signature))
    }
    fn synthetic(&self, source: &Source, sample: Sample, now_ms: i64, serial: u32) -> Option<RawDelivery> {
        let key = self.0.borrow().get(&source.id).cloned()?;
        Some(samples::build(sample, &source.installation, &key, now_ms, serial))
    }
}

/// Hôte strict : admet chaque clé une fois ; la première réponse peut se perdre sans admission.
#[derive(Clone)]
struct TestHost {
    profile: PathBuf,
    admitted: Rc<RefCell<Vec<String>>>,
    requests: Rc<Cell<usize>>,
    lose_next: Rc<Cell<bool>>,
}

impl Host for TestHost {
    fn capability(&self) -> HostCapability {
        HostCapability { profile: self.profile.clone(), mode: Mode::Persistent, generation: Some(1), writer: true, admission: Admission::Guaranteed }
    }
    fn admit(&mut self, request: &AdmissionRequest) -> Result<String, AdmitError> {
        self.requests.set(self.requests.get() + 1);
        assert!(!self.admitted.borrow().contains(&request.key), "seconde admission de {}", request.key);
        if self.lose_next.replace(false) {
            return Err(AdmitError::Uncertain("réponse perdue (essai)".into()));
        }
        self.admitted.borrow_mut().push(request.key.clone());
        Ok(format!("reçu-{}", self.admitted.borrow().len()))
    }
    fn lookup(&mut self, key: &str, _: i64) -> Lookup {
        if self.admitted.borrow().iter().any(|k| k == key) { Lookup::Admitted("reçu".into()) } else { Lookup::Absent }
    }
}

struct Bench {
    tmp: tempfile::TempDir,
    provider: TestProvider,
    host: TestHost,
    clock: TestClock,
}

type D = Dispatcher<TestProvider, TestHost, TestClock>;

impl Bench {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let profile = std::path::absolute(tmp.path().join("profil-fictif")).unwrap();
        let host = TestHost { profile, admitted: Rc::default(), requests: Rc::default(), lose_next: Rc::default() };
        Self { tmp, provider: TestProvider::default(), host, clock: TestClock(Rc::new(Cell::new(NOW))) }
    }
    fn open(&self) -> D {
        let dir = self.tmp.path().join("profil-fictif.service").join("triggers");
        Dispatcher::open(&dir, &self.host.profile, self.provider.clone(), self.host.clone(), self.clock.clone()).unwrap()
    }
    fn seeded(&self) -> D {
        let mut d = self.open();
        for (id, connector, installation) in [("github-acme", Connector::Github, "4242"), ("webhook-ci", Connector::Webhook, "ci-maison")] {
            d.link_source(id, connector, installation, id, Some("inser-bot")).unwrap();
            self.provider.0.borrow_mut().insert(id.into(), format!("secret-essai-{id}").into_bytes());
        }
        let destination = |prompt: &str| Destination { project: "/tmp/projet-fictif".into(), prompt: prompt.into(), engine: "claude".into(), model: None, mode: RunMode::Plan };
        d.create(
            "ci-echecs",
            TriggerSpec {
                name: "Échecs de CI".into(),
                source: "github-acme".into(),
                events: vec!["workflow_run.completed".into()],
                filter: vec![Condition { field: "conclusion".into(), value: "failure".into() }, Condition { field: "repository".into(), value: "acme/*".into() }],
                fields: vec!["repository".into(), "workflow".into(), "branch".into()],
                destination: destination("Analyse {workflow} sur {branch}."),
                follow_ups: vec![],
                limits: TriggerLimits::default(),
            },
        )
        .unwrap();
        d.create(
            "deploiements",
            TriggerSpec {
                name: "Déploiements".into(),
                source: "webhook-ci".into(),
                events: vec!["deploy.failed".into()],
                filter: vec![],
                fields: vec!["service".into(), "version".into()],
                destination: destination("Cherche pourquoi {service} {version} a échoué."),
                follow_ups: vec!["Propose un retour arrière.".into()],
                limits: TriggerLimits::default(),
            },
        )
        .unwrap();
        d
    }
}

fn sample(d: &D, s: Sample) -> RawDelivery {
    core::Console::sample(d, s, 0).unwrap()
}

fn texts(lines: &[HistoryLine]) -> String {
    lines.iter().map(|l| format!("{} | {} | {} | {}", l.when, l.title, l.tag, l.text)).collect::<Vec<_>>().join("\n")
}

/// T209 · trois répétitions, un invalide, un expiré, une boucle : un brouillon, trois refus motivés
/// sans contenu, aucune session ; historique FR et EN.
#[test]
fn us41_t209_repetes_invalides_expires_circulaires() {
    let b = Bench::new();
    let mut d = b.seeded();
    let failure = sample(&d, Sample::GithubCiFailure);
    for _ in 0..3 {
        d.receive(failure.clone()).unwrap();
    }
    for s in [Sample::WebhookMalformed, Sample::WebhookStale, Sample::WebhookLoop] {
        d.receive(sample(&d, s)).unwrap();
    }
    assert_eq!(b.host.requests.get(), 0, "aucune session en mode brouillon");
    let snap = d.snapshot();
    let lines = history(&snap, 20);
    assert_eq!(lines.len(), 4, "{}", texts(&lines));
    let draft = lines.iter().find(|l| l.key.is_some()).unwrap();
    assert_eq!(draft.tag, "draft");
    assert_eq!(draft.text, "Draft prepared · no session opened. Repeated 2 times, no effect.");
    assert_eq!(draft.title, "ci-echecs · workflow_run.completed · acme/api · CI #128");
    assert_eq!(draft.when, "Wed, Dec 16, 10:00");
    let rejected: Vec<&str> = lines.iter().filter(|l| l.key.is_none()).map(|l| l.text.as_str()).collect();
    assert_eq!(
        rejected,
        vec!["Rejected: produced by Inser's own chain (loop).", "Rejected: too old or ahead of the clock.", "Rejected: invalid content (schema)."]
    );
    let all = texts(&lines);
    for content in ["Corrige le calcul", "Relance demandée", "pipeline-fictif", "paiements", "secret"] {
        assert!(!all.contains(content), "contenu dans l'historique : {content}");
    }
    with_language(Language::French, || {
        let lines = history(&snap, 20);
        let draft = lines.iter().find(|l| l.key.is_some()).unwrap();
        assert_eq!((draft.tag, draft.text.as_str()), ("brouillon", "Brouillon préparé · aucune session ouverte. Répétée 2 fois, sans effet."));
        assert_eq!(draft.when, "mer. 16 déc., 10:00");
        assert!(lines.iter().any(|l| l.text == "Refusé : produit par la chaîne d'Inser elle-même (boucle)."));
        assert!(lines.iter().all(|l| l.key.is_some() || l.tag == "refusé"));
    });
}

/// T209 · révocation entre la préparation et l'admission : la réservation sans reçu est relue au
/// redémarrage (absence prouvée : close), rien n'est renvoyé, plus rien ne part de la source.
#[test]
fn us41_t209_revocation_entre_preparation_et_admission() {
    let b = Bench::new();
    let mut d = b.seeded();
    d.allow_runs("deploiements", 1).unwrap();
    b.host.lose_next.set(true);
    let deploy = sample(&d, Sample::WebhookDeploy);
    let ack = d.receive(deploy.clone()).unwrap();
    assert_eq!(ack.uncertain.len(), 1);
    let revocation = d.revoke_source("webhook-ci").unwrap();
    assert!(revocation.cancelled.is_empty(), "la réservation se réconcilie, elle ne s'annule pas à l'aveugle");
    assert!(revocation.blocked.is_empty(), "l'étape 2 est déjà bloquée par l'effet inconnu de l'étape 1");
    drop(d);
    let mut d = b.open();
    let ack = d.receive(deploy).unwrap();
    assert_eq!(ack.rejected, Some(RejectReason::Revoked));
    let recovery = ack.recovery.clone().unwrap();
    assert_eq!(recovery.interrupted.len(), 1, "{recovery:?}");
    assert_eq!(b.host.requests.get(), 1, "jamais renvoyée");
    assert!(b.host.admitted.borrow().is_empty());
    let x = d.snapshot().deliveries.remove(0);
    assert_eq!(kind_of(&x), Kind::NotAdmitted);
    let (tone, text) = decision_line(&x);
    assert_eq!(tone, Tone::Muted);
    assert_eq!(
        text,
        "Step 1: interrupted before admission; the host confirmed nothing started. Step 2: blocked, the previous step has no successful receipt."
    );
    assert!(recovery_text(&recovery).starts_with("Restart reconciled before any start: 0 resumed · 0 receipt(s) attached · 1 interrupted"));
    assert_eq!(ack_text(&ack), format!("{} · Rejected: the source is revoked.", recovery_text(&recovery)));
    assert_eq!(
        revocation_text("webhook-ci", &revocation),
        "webhook-ci revoked: 0 pending event(s) cancelled, 0 dependent step(s) blocked. Nothing new starts from it."
    );
    let lines = history(&d.snapshot(), 10);
    assert_eq!(lines[0].text, "Rejected: the source is revoked.");
}

/// T211 · aperçu des champs admis (les autres masqués) et brouillon distinct d'un travail admis.
#[test]
fn us41_t211_apercu_champs_admis_brouillon_distinct_de_l_admis() {
    let b = Bench::new();
    let mut d = b.seeded();
    let failure = sample(&d, Sample::GithubCiFailure);
    let exam = d.examine(&failure);
    let event = exam.event.clone().unwrap();
    let allowed = d.rule("ci-echecs").unwrap().latest().unwrap().spec.fields.clone();
    let preview = field_preview(&event, &allowed);
    let shown: Vec<(&str, &str)> = preview.iter().filter(|f| f.allowed).map(|f| (f.name.as_str(), f.value.as_str())).collect();
    assert_eq!(shown, vec![("branch", "main"), ("repository", "acme/api"), ("workflow", "CI")]);
    assert!(preview.iter().filter(|f| !f.allowed).all(|f| f.value == MASK), "{preview:?}");
    assert!(preview.iter().any(|f| f.name == "actor" && !f.allowed));
    assert_eq!(examination_lines(&exam), vec![(Some("ci-echecs".to_string()), Tone::Ok, "Would prepare a draft (no session).".to_string())]);
    assert!(b.host.requests.get() == 0 && d.snapshot().deliveries.is_empty(), "la simulation n'écrit rien");
    d.receive(failure.clone()).unwrap();
    assert_eq!(examination_lines(&d.examine(&failure))[0].2, "Already received: a repeat, no effect.");
    // Exécution autorisée : le travail admis se distingue du brouillon.
    d.allow_runs("deploiements", 1).unwrap();
    let deploy = sample(&d, Sample::WebhookDeploy);
    assert_eq!(examination_lines(&d.examine(&deploy))[0].2, "Would start one bounded run, step 1 only.");
    let ack = d.receive(deploy).unwrap();
    assert_eq!(ack_text(&ack), "Recorded before acknowledgement: 1 new · 0 repeat(s) · 0 draft(s) · 1 run(s) admitted");
    let snap = d.snapshot();
    let kinds: Vec<(String, Kind)> = snap.deliveries.iter().map(|x| (x.rule.clone(), kind_of(x))).collect();
    assert_eq!(kinds, vec![("ci-echecs".into(), Kind::Draft), ("deploiements".into(), Kind::Admitted)]);
    let run = snap.deliveries.iter().find(|x| x.rule == "deploiements").unwrap();
    assert_eq!(decision_line(run).1, "Step 1: admitted by the host, running. Step 2: waits for the previous receipt.");
    let Decision::Drafted { prompt, .. } = &snap.deliveries[0].decision else { panic!() };
    assert!(prompt.starts_with("Analyse CI sur main."));
    // Hors périmètre et sans identifiant stable.
    assert_eq!(examination_lines(&d.examine(&sample(&d, Sample::GithubCiSuccess)))[0].2, "Ignored: outside every rule's event and filter.");
    let held = d.examine(&sample(&d, Sample::WebhookNoId));
    assert_eq!(examination_lines(&held)[0].2, "Would prepare a draft (no session). No stable delivery ID: kept as a draft for manual review.");
    with_language(Language::French, || {
        assert_eq!(decision_line(run).1, "Étape 1 : admise par l'hôte, en cours. Étape 2 : attend le reçu précédent.");
        assert_eq!(kind_tag(Kind::Admitted), "exécution admise");
        assert_eq!(kind_tag(Kind::Draft), "brouillon");
    });
}

/// Textes des règles, sources et filtres ; chaque motif a un texte distinct, FR et EN.
#[test]
fn us41_textes_regles_sources_motifs_fr_en() {
    let b = Bench::new();
    let d = b.seeded();
    let snap = d.snapshot();
    let rule = snap.rules.iter().find(|r| r.id == "ci-echecs").unwrap();
    assert_eq!(state_tag(rule), (Tone::Muted, "drafts only"));
    assert_eq!(filter_text(&rule.latest().unwrap().spec.filter), "conclusion = failure · repository starts with acme/");
    let source = &snap.sources[0];
    let (tone, line) = source_line(source, &b.provider.guarantees(source));
    assert_eq!((tone, line.as_str()), (Tone::Ok, "GitHub · github-acme · signature checked · stable delivery ID"));
    let unproven = Guarantees { identity: Proof::Proven, delivery: Proof::Unproven("x".into()) };
    assert!(source_line(source, &unproven).1.ends_with("no stable delivery ID (x): drafts only"));
    use RejectReason::*;
    let all = [TooLarge, UnknownOrigin, Revoked, Unverifiable, Invalid, UnsupportedVersion, UnexpectedType, Stale, Loop, OutOfScope];
    for lang in [Language::English, Language::French] {
        with_language(lang, || {
            let mut seen: Vec<&str> = all.iter().map(|r| reject_text(*r)).collect();
            seen.sort();
            seen.dedup();
            assert_eq!(seen.len(), all.len());
            assert_eq!(Sample::ALL.iter().map(|s| sample_label(*s)).collect::<std::collections::HashSet<_>>().len(), Sample::ALL.len());
        });
    }
    let held = || held_text(Held::Host { block: core::HostHold::NoGuarantee });
    assert_eq!(
        held(),
        "Not started: The service has no idempotent admission with a verifiable first turn and targeted stop. You can draft and simulate rules. Nothing will start.",
    );
    with_language(Language::French, || {
        assert_eq!(state_tag(rule).1, "brouillons seulement");
        assert_eq!(reject_text(Stale), "Refusé : trop ancien ou en avance sur l'horloge.");
        assert_eq!(held_text(Held::DailyCap), "Plafond quotidien atteint : gardé en brouillon.");
        assert_eq!(
            held(),
            "Non lancé : Le service ne garantit pas à la fois un départ unique et l’arrêt du seul tour programmé. Tu peux rédiger et simuler des règles. Rien ne part.",
        );
    });
    assert_eq!(repeats_text(0), None);
    assert_eq!(repeats_text(1).as_deref(), Some("Repeated once, no effect."));
    assert_eq!(pause_text(TriggerPause::Failures { count: 3 }), "Paused after 3 consecutive failures.");
}

/// FR-041 · formulaire d'une règle définie par l'utilisateur : événement, filtre, destination,
/// champs admis et bornes ; aller-retour d'une version ; refus lisibles, FR et EN, sans écriture.
#[test]
fn us41_trigger_formulaire_regle_utilisateur() {
    let b = Bench::new();
    let mut d = b.seeded();
    let snap = d.snapshot();
    let webhook = snap.sources.iter().find(|s| s.id == "webhook-ci").unwrap().clone();
    let github = snap.sources.iter().find(|s| s.id == "github-acme").unwrap().clone();
    // Nouvelle règle : bornes par défaut, Plan, aucun champ admis d'office.
    let fresh = new_trigger_draft(&github, "/tmp/projet-fictif", "claude");
    assert_eq!((fresh.source.as_str(), fresh.events.as_str(), fresh.fields.as_str()), ("github-acme", "workflow_run.completed", ""));
    assert_eq!((fresh.max_runs_per_day.as_str(), fresh.max_minutes.as_str(), fresh.failure_threshold.as_str()), ("4", "30", "3"));
    assert_eq!((fresh.mode, fresh.revision), (RunMode::Plan, None));
    assert!(trigger_spec_of(&fresh, &github).unwrap_err().contains("rule ID"));
    let named = TriggerDraft { id: "ci".into(), ..fresh.clone() };
    assert!(trigger_spec_of(&named, &github).unwrap_err().contains("name"));
    // Saisie complète d'un webhook : listes, filtre `champ=valeur ; préfixe*`, étapes dépendantes.
    let mut draft = new_trigger_draft(&webhook, "/tmp/projet-fictif", "claude");
    draft.id = "paiements".into();
    draft.name = "  Paiements en échec ".into();
    draft.events = "deploy.failed, deploy.failed deploy.rollback".into();
    draft.filter = "environment = production ; service=pay*".into();
    draft.fields = "service, version subject".into();
    draft.prompt = "Cherche la cause pour {service} {version}.".into();
    draft.follow_ups = ["Relis {subject}.".into(), String::new()];
    let spec = trigger_spec_of(&draft, &webhook).unwrap();
    assert_eq!(spec.name, "Paiements en échec");
    assert_eq!(spec.events, vec!["deploy.failed".to_string(), "deploy.rollback".to_string()]);
    assert_eq!(
        spec.filter,
        vec![Condition { field: "environment".into(), value: "production".into() }, Condition { field: "service".into(), value: "pay*".into() }]
    );
    assert_eq!(spec.fields, vec!["service".to_string(), "version".to_string(), "subject".to_string()]);
    assert_eq!((spec.follow_ups.len(), spec.limits), (1, TriggerLimits::default()));
    // Refus lisibles, chacun avant toute écriture.
    let refused = |f: &dyn Fn(&mut TriggerDraft)| {
        let mut x = draft.clone();
        f(&mut x);
        trigger_spec_of(&x, &webhook).unwrap_err()
    };
    assert!(refused(&|x| x.id = "Paiements!".into()).contains("rule ID"));
    assert_eq!(refused(&|x| x.filter = "environment".into()), "environment is not a condition field=value.");
    assert!(refused(&|x| x.max_runs_per_day = "25".into()).contains("between 1 and 24"));
    assert_eq!(refused(&|x| x.max_minutes = "trente".into()), "Minutes per run: enter a whole number.");
    assert!(refused(&|x| x.failure_threshold = "0".into()).contains("between 1 and 10"));
    assert!(refused(&|x| x.fields = "service, Secret".into()).contains("Secret is not a field"));
    assert!(refused(&|x| x.prompt = "Regarde {actor}.".into()).contains("{actor}"));
    assert!(refused(&|x| x.project = "relatif".into()).contains("absolute"));
    let mut gh = new_trigger_draft(&github, "/tmp/projet-fictif", "claude");
    gh.name = "CI".into();
    gh.id = "ci".into();
    gh.fields = "repository, secret".into();
    gh.prompt = "Analyse.".into();
    assert!(trigger_spec_of(&gh, &github).unwrap_err().contains("secret is not a field"));
    // Aller-retour de la dernière version, version revue conservée.
    let rule = d.rule("ci-echecs").unwrap();
    let again = draft_of_trigger(&rule);
    assert_eq!((again.id.as_str(), again.revision), ("ci-echecs", Some(1)));
    assert_eq!(again.filter, "conclusion=failure; repository=acme/*");
    assert_eq!(trigger_spec_of(&again, &github).unwrap(), rule.latest().unwrap().spec);
    // Champs autorisés de chaque source ; notes d'enregistrement par état.
    assert_eq!(allowed_events_text(Connector::Github), "Expected events: workflow_run.completed, pull_request.opened, pull_request.closed, issues.opened");
    assert!(allowed_fields_text(Connector::Github).starts_with("Fields that can be allowed: repository, workflow"));
    assert!(allowed_fields_text(Connector::Webhook).contains("subject"));
    assert!(save_note(None).contains("drafts only"));
    d.allow_runs("ci-echecs", 1).unwrap();
    let running = d.rule("ci-echecs").unwrap();
    assert_eq!(save_note(Some(&running)), "Saving creates version 2 and sets the rule back to drafts only. Allow bounded runs again after review.");
    // Source révoquée : le formulaire refuse aussi, rien n'est envoyé.
    d.revoke_source("github-acme").unwrap();
    let revoked = d.snapshot().sources.into_iter().find(|s| s.id == "github-acme").unwrap();
    assert!(trigger_spec_of(&again, &revoked).unwrap_err().contains("revoked"));
    assert_eq!(b.host.requests.get(), 0);
    with_language(Language::French, || {
        let mut x = draft.clone();
        x.filter = "environment".into();
        assert_eq!(trigger_spec_of(&x, &webhook).unwrap_err(), "environment n'est pas une condition champ=valeur.");
        assert_eq!(save_note(Some(&running)), "Enregistrer crée la version 2 et remet la règle en brouillons seulement. Réautorise l'exécution après relecture.");
        assert!(allowed_events_text(Connector::Webhook).starts_with("Types libres"));
        assert_eq!(trigger_spec_of(&again, &revoked).unwrap_err(), "Cette source est révoquée : plus rien n'en part.");
    });
}
