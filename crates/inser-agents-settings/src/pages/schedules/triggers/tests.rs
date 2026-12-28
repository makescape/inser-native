//! Panneau US41 rendu sur une console de test : répartiteur réel du service sur fournisseur et hôte
//! de test, dossier temporaire jetable, horloge fixe. Aucune connexion ni tâche réelle.
use super::*;
use inser_core::harness::schedule::{Admission, AdmissionRequest, AdmitError, Clock, Destination, Host, HostCapability, Lookup, RunMode};
use inser_core::harness::service::Mode;
use inser_core::harness::triggers::{
    Condition, Connector, Dispatcher, Guarantees, Proof, Provider, RawDelivery, Source, TriggerLimits, TriggerSpec, adapters, samples,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

/// Mercredi 16 décembre 2026, 10:00 à Paris.
const NOW: i64 = 1_797_411_600_000;

#[derive(Clone)]
struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> i64 {
        NOW
    }
}

#[derive(Clone, Default)]
struct TestProvider(Rc<RefCell<BTreeMap<String, Vec<u8>>>>);

impl Provider for TestProvider {
    fn guarantees(&self, source: &Source) -> Guarantees {
        let proof = if self.0.borrow().contains_key(&source.id) { Proof::Proven } else { Proof::Unproven("essai".into()) };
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

#[derive(Clone)]
struct TestHost(PathBuf, Rc<RefCell<Vec<String>>>);

impl Host for TestHost {
    fn capability(&self) -> HostCapability {
        HostCapability { profile: self.0.clone(), mode: Mode::Persistent, generation: Some(1), writer: true, admission: Admission::Guaranteed }
    }
    fn admit(&mut self, request: &AdmissionRequest) -> Result<String, AdmitError> {
        assert!(!self.1.borrow().contains(&request.key), "seconde admission");
        self.1.borrow_mut().push(request.key.clone());
        Ok("reçu".into())
    }
    fn lookup(&mut self, key: &str, _: i64) -> Lookup {
        if self.1.borrow().iter().any(|k| k == key) { Lookup::Admitted("reçu".into()) } else { Lookup::Absent }
    }
}

/// La fixture rendable : deux sources, deux règles, rien de reçu.
fn console(tmp: &std::path::Path, admitted: Rc<RefCell<Vec<String>>>) -> Box<dyn Console> {
    let profile = std::path::absolute(tmp.join("profil-fictif")).unwrap();
    let provider = TestProvider::default();
    let mut d = Dispatcher::open(&tmp.join("profil-fictif.service").join("triggers"), &profile, provider.clone(), TestHost(profile.clone(), admitted), FixedClock).unwrap();
    for (id, connector, installation) in [("github-acme", Connector::Github, "4242"), ("webhook-ci", Connector::Webhook, "ci-maison")] {
        d.link_source(id, connector, installation, id, Some("inser-bot")).unwrap();
        provider.0.borrow_mut().insert(id.into(), format!("secret-essai-{id}").into_bytes());
    }
    let destination = |prompt: &str| Destination { project: "/tmp/projet-fictif".into(), prompt: prompt.into(), engine: "claude".into(), model: None, mode: RunMode::Plan };
    let spec = |name: &str, source: &str, event: &str, filter: Vec<Condition>, fields: &[&str], prompt: &str| TriggerSpec {
        name: name.into(),
        source: source.into(),
        events: vec![event.into()],
        filter,
        fields: fields.iter().map(|f| (*f).to_string()).collect(),
        destination: destination(prompt),
        follow_ups: vec!["Relis le résultat.".into()],
        limits: TriggerLimits::default(),
    };
    let failure = Condition { field: "conclusion".into(), value: "failure".into() };
    d.create("ci-echecs", spec("Échecs de CI", "github-acme", "workflow_run.completed", vec![failure], &["repository", "workflow", "branch"], "Analyse {workflow}.")).unwrap();
    d.create("deploiements", spec("Déploiements", "webhook-ci", "deploy.failed", vec![], &["service", "version"], "Cherche pourquoi {service} a échoué.")).unwrap();
    Box::new(d)
}

/// Sans recette demandée : aucune console, refus explicite, aucune écriture.
#[gpui_kit::test]
fn us41_trigger_sans_recette_aucune_console(cx: &mut gpui_kit::TestAppContext) {
    crate::test_support::fresh(cx);
    let (panel, cx) = cx.add_window_view(|_, cx| TriggersPanel::new(cx));
    panel.update_in(cx, |p, _, cx| {
        assert!(p.console.is_none());
        p.simulate(cx);
        assert!(p.error.as_deref().is_some_and(|e| e.contains("No connector is linked")));
        p.deliver(cx);
        assert!(p.preview.is_none());
    });
    cx.run_until_parked();
}

/// Parcours rendu : simuler sans écrire, livrer trois fois (un brouillon, deux répétitions),
/// refus périmé, exécution autorisée après confirmation, révocation, coupure refusée hors double,
/// rendu FR et EN.
#[gpui_kit::test]
fn us41_trigger_parcours_rendu_simulation_historique(cx: &mut gpui_kit::TestAppContext) {
    crate::test_support::fresh(cx);
    let tmp = tempfile::tempdir().unwrap();
    let admitted = Rc::new(RefCell::new(Vec::new()));
    let fixture = console(tmp.path(), admitted.clone());
    let (panel, cx) = cx.add_window_view(move |_, _| TriggersPanel::with_console(fixture));
    panel.update_in(cx, |p, _, cx| {
        p.choose(Sample::GithubCiFailure, cx);
        p.simulate(cx);
        let preview = p.preview.as_ref().expect("aperçu");
        assert_eq!(examination_lines(&preview.exam)[0].2, "Would prepare a draft (no session).");
        assert!(p.console.as_ref().unwrap().snapshot().deliveries.is_empty(), "la simulation n'écrit rien");
        for _ in 0..3 {
            p.deliver(cx);
        }
        assert_eq!(p.message.as_deref(), Some("Recorded before acknowledgement: 0 new · 1 repeat(s) · 0 draft(s) · 0 run(s) admitted"));
        p.choose(Sample::WebhookStale, cx);
        p.deliver(cx);
        assert_eq!(p.message.as_deref(), Some("Rejected: too old or ahead of the clock."));
        p.choose(Sample::WebhookDeploy, cx);
        p.simulate(cx);
        p.confirming = Some(Pending::AllowRuns { id: "deploiements".into(), revision: 1 });
        cx.notify();
    });
    cx.run_until_parked();
    panel.update_in(cx, |p, _, cx| {
        p.confirm_pending(Pending::AllowRuns { id: "deploiements".into(), revision: 1 }, cx);
        assert_eq!(p.message.as_deref(), Some("deploiements: bounded runs allowed from now on."));
        p.deliver(cx);
        assert!(p.message.as_deref().is_some_and(|m| m.ends_with("1 run(s) admitted")), "{:?}", p.message);
        p.interrupt(cx);
        assert_eq!(p.error.as_deref(), Some("Only the test double can simulate a restart."));
        p.confirming = Some(Pending::Revoke { source: "webhook-ci".into() });
        cx.notify();
    });
    cx.run_until_parked();
    // Le vrai bouton doit être atteignable et actif, même pour une révocation.
    cx.update(|w, cx| {
        use gpui_kit::test::TestWindowExt as _;
        w.focus_next(cx);
        w.render_frame(cx);
        w.press("enter", cx);
    });
    cx.run_until_parked();
    panel.update_in(cx, |p, _, cx| {
        assert!(p.confirming.is_none());
        assert!(p.message.as_deref().is_some_and(|m| m.starts_with("webhook-ci revoked")), "{:?}", p.message);
        p.deliver(cx);
        assert_eq!(p.message.as_deref(), Some("Rejected: the source is revoked."));
        let snap = p.console.as_ref().unwrap().snapshot();
        let lines = history(&snap, HISTORY_LINES);
        let tags: Vec<&str> = lines.iter().map(|l| l.tag).collect();
        assert_eq!(tags, vec!["rejected", "run admitted", "rejected", "draft"], "{lines:?}");
        assert!(lines[3].text.contains("Repeated 2 times"));
        p.choose(Sample::GithubCiFailure, cx);
        p.simulate(cx);
        cx.notify();
    });
    assert_eq!(admitted.borrow().len(), 1, "une seule exécution admise");
    cx.run_until_parked();
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        panel.update(cx, |p, cx| {
            let preview = p.preview.as_ref().unwrap();
            assert_eq!(examination_lines(&preview.exam)[0].2, "Déjà reçu : une répétition, sans effet.");
            let snap = p.console.as_ref().unwrap().snapshot();
            assert_eq!(history(&snap, HISTORY_LINES)[0].text, "Refusé : la source est révoquée.");
            cx.notify();
        });
    });
    cx.run_until_parked();
    drop(tmp);
}

fn rules_of(p: &TriggersPanel) -> Vec<core::TriggerRule> {
    p.console.as_ref().unwrap().snapshot().rules
}

fn fill(p: &TriggersPanel, window: &mut gpui_kit::Window, cx: &mut gpui_kit::Context<TriggersPanel>, values: &[(&str, &str)]) {
    let f = p.form.as_ref().expect("éditeur ouvert");
    for (name, value) in values {
        let input = match *name {
            "name" => &f.name,
            "id" => &f.id,
            "events" => &f.events,
            "filter" => &f.filter,
            "fields" => &f.fields,
            "prompt" => &f.prompt,
            "per_day" => &f.per_day,
            "minutes" => &f.minutes,
            other => panic!("champ inconnu {other}"),
        };
        input.update(cx, |s, cx| s.set_value((*value).to_string(), window, cx));
    }
}

/// Sans console : l'éditeur ne s'ouvre pas et rien n'est écrit.
#[gpui_kit::test]
fn us41_trigger_editeur_sans_console_refuse(cx: &mut gpui_kit::TestAppContext) {
    crate::test_support::fresh(cx);
    let (panel, cx) = cx.add_window_view(|_, cx| TriggersPanel::new(cx));
    panel.update_in(cx, |p, window, cx| {
        p.open_form(None, window, cx);
        assert!(p.form.is_none());
        assert!(p.error.as_deref().is_some_and(|e| e.contains("No connector is linked")));
        p.submit(cx);
        assert!(p.message.is_none());
    });
}

/// FR-041 sur la vue : ouvrir l'éditeur, fermer sans effet, refus sans écriture, création en
/// brouillon, modification versionnée (retour au brouillon, version revue exigée), refus quand la
/// source est révoquée pendant l'édition ; les actions de I65-C01 restent en place. FR et EN.
#[gpui_kit::test]
fn us41_trigger_editeur_creation_modification_rendu(cx: &mut gpui_kit::TestAppContext) {
    crate::test_support::fresh(cx);
    let tmp = tempfile::tempdir().unwrap();
    let admitted = Rc::new(RefCell::new(Vec::new()));
    let fixture = console(tmp.path(), admitted.clone());
    let (panel, cx) = cx.add_window_view(move |_, _| TriggersPanel::with_console(fixture));
    cx.run_until_parked();
    // Au repos : aucun éditeur, règles lisibles.
    panel.update_in(cx, |p, window, cx| {
        assert!(p.form.is_none());
        p.open_form(None, window, cx);
        let f = p.form.as_ref().unwrap();
        assert_eq!((f.editing.clone(), f.draft.source.as_str()), (None, "github-acme"));
        fill(p, window, cx, &[("name", "Échecs sur main"), ("id", "ci-main"), ("fields", "repository, workflow"), ("prompt", "Analyse {workflow}.")]);
        cx.notify();
    });
    cx.run_until_parked();
    // Fermer : aucun effet.
    panel.update_in(cx, |p, window, cx| {
        p.close_form(cx);
        assert!(p.form.is_none());
        assert_eq!(rules_of(p).len(), 2, "fermer n'écrit rien");
        // Refus de la vue et du service : l'éditeur reste ouvert, rien n'est écrit.
        p.open_form(None, window, cx);
        fill(p, window, cx, &[("name", "Échecs sur main"), ("id", "ci-main"), ("fields", "repository, secret"), ("prompt", "Analyse {workflow}.")]);
        p.submit(cx);
        assert!(p.error.as_deref().is_some_and(|e| e.contains("secret is not a field")), "{:?}", p.error);
        assert!(p.form.is_some());
        fill(p, window, cx, &[("fields", "repository, workflow"), ("per_day", "30")]);
        p.submit(cx);
        assert!(p.error.as_deref().is_some_and(|e| e.contains("between 1 and 24")), "{:?}", p.error);
        fill(p, window, cx, &[("per_day", "2"), ("id", "ci-echecs")]);
        p.submit(cx);
        assert!(p.error.as_deref().is_some_and(|e| e.contains("already used")), "{:?}", p.error);
        assert_eq!(rules_of(p).len(), 2, "aucun refus n'écrit");
        // Création : brouillon, version 1, aucune session.
        fill(p, window, cx, &[("id", "ci-main"), ("filter", "branch=main; conclusion=failure")]);
        p.submit(cx);
        assert!(p.error.is_none(), "{:?}", p.error);
        assert!(p.form.is_none());
        assert_eq!(p.message.as_deref(), Some("ci-main: rule created in drafts only. Nothing starts until you allow bounded runs."));
        let created = rules_of(p).into_iter().find(|r| r.id == "ci-main").unwrap();
        assert_eq!((created.state, created.versions.len()), (TriggerState::Drafts, 1));
        assert_eq!(created.latest().unwrap().spec.limits.max_runs_per_day, 2);
        // Exécution autorisée sur deploiements, puis modification : retour au brouillon.
        p.confirming = Some(Pending::AllowRuns { id: "deploiements".into(), revision: 1 });
        p.confirm_pending(Pending::AllowRuns { id: "deploiements".into(), revision: 1 }, cx);
        let running = rules_of(p).into_iter().find(|r| r.id == "deploiements").unwrap();
        p.open_form(Some(&running), window, cx);
        assert_eq!(p.form.as_ref().unwrap().editing, Some(("deploiements".to_string(), 1)));
        p.submit(cx);
        assert!(p.error.as_deref().is_some_and(|e| e.contains("Nothing changed")), "{:?}", p.error);
        fill(p, window, cx, &[("minutes", "10")]);
        p.submit(cx);
        assert_eq!(p.message.as_deref(), Some("deploiements: version 2 saved · drafts only."));
        let edited = rules_of(p).into_iter().find(|r| r.id == "deploiements").unwrap();
        assert_eq!((edited.state, edited.versions.len()), (TriggerState::Drafts, 2));
        // Une confirmation sur la version précédente est refusée : la version revue compte.
        p.confirming = Some(Pending::AllowRuns { id: "deploiements".into(), revision: 1 });
        p.confirm_pending(Pending::AllowRuns { id: "deploiements".into(), revision: 1 }, cx);
        assert!(p.error.as_deref().is_some_and(|e| e.contains("Review version 2")), "{:?}", p.error);
        // Source révoquée pendant l'édition : refus, version inchangée.
        let ci = rules_of(p).into_iter().find(|r| r.id == "ci-echecs").unwrap();
        p.open_form(Some(&ci), window, cx);
        fill(p, window, cx, &[("minutes", "12")]);
        p.confirming = Some(Pending::Revoke { source: "github-acme".into() });
        p.confirm_pending(Pending::Revoke { source: "github-acme".into() }, cx);
        assert!(p.form.is_some(), "la révocation ne ferme pas l'éditeur");
        p.submit(cx);
        assert!(p.error.as_deref().is_some_and(|e| e.contains("revoked")), "{:?}", p.error);
        assert_eq!(rules_of(p).into_iter().find(|r| r.id == "ci-echecs").unwrap().versions.len(), 1);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(admitted.borrow().is_empty(), "l'édition ne lance aucune exécution");
    // Rendu de l'éditeur ouvert en français, refus affiché.
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        panel.update_in(cx, |p, window, cx| {
            p.submit(cx);
            assert_eq!(p.error.as_deref(), Some("Cette source est révoquée : plus rien n'en part."));
            p.close_form(cx);
            let ci = rules_of(p).into_iter().find(|r| r.id == "ci-main").unwrap();
            p.open_form(Some(&ci), window, cx);
            cx.notify();
        });
    });
    cx.run_until_parked();
    // Échap ferme l'éditeur depuis un champ, sans écrire.
    panel.update_in(cx, |p, window, cx| {
        use gpui_kit::Focusable as _;
        let f = p.form.as_ref().unwrap();
        assert!(f.name.focus_handle(cx).is_focused(window), "l’ouverture place le focus sur le nom");
    });
    cx.run_until_parked();
    cx.update(|w, cx| {
        use gpui_kit::test::TestWindowExt as _;
        w.press("escape", cx);
    });
    cx.run_until_parked();
    panel.update_in(cx, |p, _, _| {
        assert!(p.form.is_none(), "Échap ferme l'éditeur");
        assert_eq!(rules_of(p).len(), 3);
    });
    drop(tmp);
}
