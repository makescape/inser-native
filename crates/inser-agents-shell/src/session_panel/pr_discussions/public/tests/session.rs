//! T081 · Session GPUI réelle : la surface « Préparer une revue » montée par
//! `SessionPanelView::render` (raccord du coordinateur), focus piégé, saisie au clavier,
//! Échap, aperçu puis confirmation séparés, un seul envoi malgré le double clic, profil retiré,
//! deux fenêtres sans champs partagés. Transport doublé en mémoire : aucun `gh`, aucun réseau,
//! aucun cœur.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use gpui_kit::component::input::TextareaState;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Focusable as _, Render, TestAppContext, VisualTestContext};
use inser_agents::review::pr_review::{JournalState, PortKind, PublicPort, PublicReviews, Run};
use inser_core::session_panel::pr_link::{ForgeState, LinkOrigin, LinkReport, Lookup, PrSnapshot};
use inser_core::session_panel::pr_review::journal::{Consent, Journal};
use inser_core::session_panel::pr_review::{Receipt, Refusal};

use super::*;

const PRIVATE: &str = "mon brouillon privé";
const PROFILE: &str = "kernel";

type Outcome = (Intent, Result<(), Refusal>);

#[derive(Default)]
struct MemoryPort {
    runs: RefCell<Vec<(Intent, Consent)>>,
    waiting: RefCell<VecDeque<(Intent, oneshot::Sender<Outcome>)>>,
}

impl MemoryPort {
    fn finish(&self, state: impl FnOnce(&Intent) -> IntentState) {
        let (mut intent, tx) = self.waiting.borrow_mut().pop_front().expect("un envoi en vol");
        intent.state = state(&intent);
        let _ = tx.send((intent, Ok(())));
    }
}

impl PublicPort for MemoryPort {
    fn kind(&self) -> PortKind {
        PortKind::Double
    }

    fn writes(&self) -> Result<(), String> {
        Ok(())
    }

    fn execute(&self, _: &App, run: Run) -> LocalBoxFuture<'static, Outcome> {
        self.runs.borrow_mut().push((run.intent.clone(), run.consent.clone()));
        let (tx, rx) = oneshot::channel();
        self.waiting.borrow_mut().push_back((run.intent.clone(), tx));
        let fallback = run.intent;
        Box::pin(async move { rx.await.unwrap_or((fallback, Err(Refusal::Busy))) })
    }

    fn recheck(&self, _: &App, _: Arc<Journal>, _: String, _: i64) -> LocalBoxFuture<'static, Result<Intent, Refusal>> {
        Box::pin(std::future::ready(Err(Refusal::ReadFailed("no answer".into()))))
    }
}

/// La fiche seule : son rendu monte la surface (raccord du coordinateur dans `session_panel.rs`),
/// une seule fois.
struct Host {
    panel: Entity<SessionPanelView>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.panel.clone())
    }
}

fn snapshot() -> PrSnapshot {
    PrSnapshot {
        pr: PrRef::github("acme", "app", 12).expect("PR"),
        title: "Remise".into(),
        url: "https://github.com/acme/app/pull/12".into(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref: "main".into(),
        base_sha: None,
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        head_ref: "inser/task-a".into(),
        head_sha: head(),
        observed_at_ms: 1_000,
        account: "synth-user".into(),
    }
}

/// Harness simulé connecté (profil fictif `kernel`), brouillon privé du fil, transport doublé.
fn install(cx: &mut TestAppContext, port: &Rc<MemoryPort>, root: &std::path::Path) {
    use inser_agents::compose::drafts::{Draft, DraftsStore};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::{HarnessLink, View};
    let mock = MockHarness::new(MockOptions::instant());
    let dyn_port: Rc<dyn PublicPort> = port.clone();
    let root = root.to_path_buf();
    cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock)));
        inser_agents_ui::init(cx);
        PublicReviews::install(cx, dyn_port, Some(root));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.connected = true;
            s.link = HarnessLink::Ready;
            s.view = View::Sessions;
            s.panes = vec!["tache".into()];
            s.tasks.insert(
                "tache".into(),
                serde_json::from_value(serde_json::json!({"taskId":"tache","repo":"C:/Projets/inser","engine":"codex","state":"idle"})).expect("tâche"),
            );
            s
        });
        AgentsStore::set_global(cx, store);
        DraftsStore::global(cx).update(cx, |d, _| {
            d.drafts.insert("tache".into(), Draft::text(PRIVATE));
        });
        SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("tache", true, cx));
    });
}

/// La PR liée lue maintenant, puis ses discussions (US13).
fn link(view: &mut SessionPanelView, cx: &mut Context<SessionPanelView>) {
    view.store.update(cx, |s, cx| s.choose_pr("tache", &snapshot(), LinkOrigin::Manual, cx)).expect("liaison");
    read_link(view, cx);
}

/// La liaison déjà choisie, lue par cette fiche, puis ses discussions.
fn read_link(view: &mut SessionPanelView, cx: &mut Context<SessionPanelView>) {
    view.read_links(cx);
    let s = snapshot();
    let card = view.card.as_mut().expect("fiche");
    card.link.report = Some(LinkReport { host: None, unread: None,
        read_at_ms: 1_000,
        forge: ForgeState::Ready("synth-user".into()),
        remotes: vec![],
        links: vec![(s.pr.clone(), Lookup::Found(s))],
        published: None,
        suggestion: None,
    });
    let serial = card.link.discussions.begin(&key(), None, 1_000).expect("lecture");
    assert!(view.apply_discussions(view.link_serial, serial, report(), cx));
}

fn frame(cx: &mut VisualTestContext) {
    cx.update(|w, cx| w.render_frame(cx));
    cx.run_until_parked();
    cx.update(|w, cx| w.render_frame(cx));
    cx.run_until_parked();
}

fn desk_of<T>(cx: &mut VisualTestContext, f: impl FnOnce(&Desk) -> T) -> T {
    cx.update(|_, cx| {
        let store = PublicReviews::global(cx);
        f(&store.read(cx).profile(PROFILE).expect("bureau du profil").desk)
    })
}

fn field(panel: &Entity<SessionPanelView>, name: &str, cx: &mut VisualTestContext) -> Option<Entity<TextareaState>> {
    cx.update(|_, cx| panel.read(cx).public_field(name))
}

#[gpui_kit::test]
fn la_surface_centree_se_prepare_au_clavier_se_confirme_a_part_et_publie_une_fois(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = Rc::new(MemoryPort::default());
    install(cx, &port, dir.path());
    let (host, cx) = cx.add_window_view(|window, cx| Host { panel: cx.new(|cx| SessionPanelView::new(window, cx)) });
    let panel = host.read_with(cx, |h, _| h.panel.clone());
    frame(cx);
    panel.update(cx, link);
    frame(cx);
    // La fiche : l'entrée discrète, et le bureau du profil ouvert avec son journal.
    panel.update(cx, |view, cx| {
        let active = view.card.as_ref().expect("fiche").link.resolution().active[0].clone();
        assert!(!view.discussion_rows(0, &active, cx).is_empty());
    });
    frame(cx);
    assert!(cx.update(|_, cx| matches!(PublicReviews::global(cx).read(cx).profile(PROFILE).map(|p| &p.journal), Some(JournalState::Ready(_)))));
    assert!(!panel.read_with(cx, |v, _| v.public_review_open()));

    // Ouverture : la surface est montrée et tient le clavier.
    panel.update(cx, |view, cx| view.open_public_review(&key(), cx));
    frame(cx);
    assert!(panel.read_with(cx, |v, _| v.public_review_open()));
    assert!(cx.update(|w, cx| panel.read(cx).public_review_holds_focus(w, cx)));

    // Deux notes pour GitHub depuis le fil ouvert, un verdict, puis le message tapé au clavier.
    let dk = scope_key();
    cx.update(|_, cx| {
        PublicReviews::global(cx).update(cx, |s, cx| {
            s.update_desk(PROFILE, cx, |d| {
                d.add_note(&dk, anchor(2), "Rename this.");
                d.add_note(&dk, anchor(7), "Add a test here.");
                d.set_event(&dk, Some(ReviewEvent::RequestChanges));
            })
        });
    });
    frame(cx);
    let body = field(&panel, "body", cx).expect("champ du message");
    let notes = desk_of(cx, |d| d.draft(&dk).expect("brouillon").notes.iter().map(|n| n.id.clone()).collect::<Vec<_>>());
    for id in &notes {
        let note = field(&panel, &format!("note:{id}"), cx).expect("champ de note");
        assert!(!cx.update(|_, cx| note.read(cx).value().is_empty()), "le champ reprend le brouillon public");
    }
    cx.update(|w, cx| w.focus(&body.focus_handle(cx), cx));
    cx.simulate_input("Please address both notes.");
    frame(cx);
    assert_eq!(desk_of(cx, |d| d.draft(&dk).expect("brouillon").body.clone()), "Please address both notes.");
    assert!(panel.read_with(cx, |v, _| v.public_review_open()), "la saisie n'atteint pas la fiche");

    // Préparation puis confirmation, deux étapes distinctes.
    panel.update(cx, |view, cx| view.public_continue(cx));
    frame(cx);
    let shown = cx.update(|_, cx| panel.read(cx).public_shown(cx)).expect("aperçu affiché");
    let pending = desk_of(cx, |d| d.pending(&shown.preview_id).cloned()).expect("en attente");
    let PublicAction::Review(preview) = &pending else { panic!("revue attendue") };
    assert_eq!((preview.notes.len(), preview.event, preview.scope.account.as_str()), (2, ReviewEvent::RequestChanges, "synth-user"));
    assert!(cx.update(|w, cx| panel.read(cx).public_review_holds_focus(w, cx)));

    // Double clic : un seul envoi.
    panel.update(cx, |view, cx| view.publish_public(shown.clone(), cx));
    panel.update(cx, |view, cx| view.publish_public(shown.clone(), cx));
    frame(cx);
    assert_eq!(port.runs.borrow().len(), 1);
    let (intent, consent) = port.runs.borrow()[0].clone();
    assert_eq!(consent.digest, shown.digest);
    assert_eq!(intent.action, pending);
    assert!(!serde_json::to_string(&(intent, consent)).expect("json").contains(PRIVATE));
    port.finish(|i| {
        let PublicAction::Review(p) = &i.action else { unreachable!() };
        let notes = p.notes.iter().enumerate().map(|(n, x)| (x.id.clone(), 11 + n as u64)).collect();
        IntentState::Confirmed { receipt: Receipt { remote_id: "9001".into(), url: "https://github.com/acme/app/pull/12#pullrequestreview-9001".into(), notes, at_ms: 3 } }
    });
    frame(cx);
    let status = cx.update(|_, cx| {
        let store = PublicReviews::global(cx);
        let desk = &store.read(cx).profile(PROFILE).expect("bureau").desk;
        with_language(Language::English, || entry_lines(Some(desk), &key(), &report(), false))
    });
    assert!(matches!(&status[1], EntryLine::Status { text, alarming: false, .. } if text == "Published · Request changes · 2 notes"), "{status:?}");
    assert_eq!(port.runs.borrow().len(), 1, "jamais renvoyée");

    // Échap referme la surface sans rien perdre ; le clavier quitte la surface.
    cx.simulate_keystrokes("escape");
    frame(cx);
    assert!(!panel.read_with(cx, |v, _| v.public_review_open()));
    assert!(!cx.update(|w, cx| panel.read(cx).public_review_holds_focus(w, cx)));
    let private = cx.update(|_, cx| inser_agents::compose::drafts::DraftsStore::global(cx).read(cx).draft("tache"));
    assert_eq!(private.text, PRIVATE, "le brouillon privé du fil reste inchangé");

    // Profil retiré : la surface se ferme, ses champs sont oubliés, aucune écriture.
    panel.update(cx, |view, cx| view.open_public_review(&key(), cx));
    frame(cx);
    assert!(field(&panel, "body", cx).is_some());
    cx.update(|_, cx| AgentsStore::global(cx).update(cx, |s, cx| {
        s.connected = false;
        cx.notify();
    }));
    frame(cx);
    assert!(!panel.read_with(cx, |v, _| v.public_review_open()));
    assert!(field(&panel, "body", cx).is_none());
    panel.update(cx, |view, cx| view.open_public_review(&key(), cx));
    frame(cx);
    assert!(!panel.read_with(cx, |v, _| v.public_review_open()), "sans profil fiable, rien à préparer");
}

#[gpui_kit::test]
fn deux_fenetres_ont_leurs_propres_champs_sur_le_meme_brouillon(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = Rc::new(MemoryPort::default());
    install(cx, &port, dir.path());
    let first = cx.add_window(|window, cx| Host { panel: cx.new(|cx| SessionPanelView::new(window, cx)) });
    let second = cx.add_window(|window, cx| Host { panel: cx.new(|cx| SessionPanelView::new(window, cx)) });
    let draw = |cx: &mut TestAppContext| {
        for w in [first, second] {
            cx.update_window(w.into(), |_, w, cx| w.render_frame(cx)).expect("fenêtre");
        }
        cx.run_until_parked();
    };
    draw(cx);
    let panels: Vec<Entity<SessionPanelView>> =
        [first, second].iter().map(|w| w.update(cx, |h, _, _| h.panel.clone()).expect("fenêtre")).collect();
    panels[0].update(cx, link);
    draw(cx);
    panels[1].update(cx, read_link);
    draw(cx);
    for p in &panels {
        p.update(cx, |view, cx| view.open_public_review(&key(), cx));
    }
    draw(cx);
    draw(cx);
    let bodies: Vec<Entity<TextareaState>> = panels
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let (field, token, card) = cx.update(|cx| {
                let v = p.read(cx);
                (v.public_field("body"), v.public_token().map(|t| t.2), v.card.is_some())
            });
            field.unwrap_or_else(|| panic!("champ de la fenêtre {i} : étape {token:?}, fiche {card}"))
        })
        .collect();
    assert_ne!(bodies[0].entity_id(), bodies[1].entity_id(), "aucun champ partagé entre fenêtres");
    // Saisie au clavier dans la première : le brouillon du profil change, la seconde le reprend.
    {
        let mut typing = VisualTestContext::from_window(first.into(), cx);
        typing.update(|w, cx| w.focus(&bodies[0].focus_handle(cx), cx));
        typing.simulate_input("Shared draft.");
    }
    draw(cx);
    draw(cx);
    let dk = scope_key();
    let kept = cx.update(|cx| PublicReviews::global(cx).read(cx).profile(PROFILE).and_then(|p| p.desk.draft(&dk).map(|d| d.body.clone())));
    assert_eq!(kept.as_deref(), Some("Shared draft."));
    assert_eq!(cx.update(|cx| bodies[1].read(cx).value().to_string()), "Shared draft.");
    assert!(port.runs.borrow().is_empty());
}

fn scope_key() -> String {
    inser_agents::review::pr_review::draft_key(&key().pr, &key().account)
}

// ---------- I40-A04 : le fil visé, relu au clic ----------

/// Une relecture des discussions par la fiche, avec le rapport donné (un autre lecteur a agi).
fn reread(view: &mut SessionPanelView, r: DiscussionReport, cx: &mut Context<SessionPanelView>) {
    let serial = view.card.as_mut().expect("fiche").link.discussions.begin(&key(), None, 2_000).expect("relecture");
    assert!(view.apply_discussions(view.link_serial, serial, r, cx));
}

/// Un vrai clic de souris au centre de l'élément rendu.
fn click_on(cx: &mut VisualTestContext, id: &str) {
    let at = cx.update(|w, _| w.find(gpui_kit::ElementId::Name(id.to_owned().into())).bounds().center());
    cx.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
    cx.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
    cx.run_until_parked();
}

/// Un double clic de souris au même point, sans attendre le rendu entre les deux.
fn double_click_on(cx: &mut VisualTestContext, id: &str) {
    let at = cx.update(|w, _| w.find(gpui_kit::ElementId::Name(id.to_owned().into())).bounds().center());
    for _ in 0..2 {
        cx.simulate_mouse_down(at, gpui_kit::MouseButton::Left, Default::default());
        cx.simulate_mouse_up(at, gpui_kit::MouseButton::Left, Default::default());
    }
    cx.run_until_parked();
}

fn label_of(cx: &mut VisualTestContext, id: impl Into<gpui_kit::ElementId>) -> String {
    let id = id.into();
    cx.update(|w, _| w.find(id).label().map(|l| l.to_string()).unwrap_or_default())
}

fn surface_message(panel: &Entity<SessionPanelView>, cx: &mut VisualTestContext) -> Option<String> {
    panel.read_with(cx, |v, _| v.public_state().and_then(|s| s.message.clone()).map(|(m, _)| m))
}

fn step(panel: &Entity<SessionPanelView>, cx: &mut VisualTestContext) -> Option<Step> {
    panel.read_with(cx, |v, _| v.public_token().map(|t| t.2))
}

/// La fiche réelle, liée, ses discussions lues, la surface ouverte à la préparation.
fn opened<'a>(cx: &'a mut TestAppContext, port: &Rc<MemoryPort>, root: &std::path::Path) -> (Entity<SessionPanelView>, &'a mut VisualTestContext) {
    install(cx, port, root);
    let (host, cx) = cx.add_window_view(|window, cx| Host { panel: cx.new(|cx| SessionPanelView::new(window, cx)) });
    let panel = host.read_with(cx, |h, _| h.panel.clone());
    frame(cx);
    panel.update(cx, link);
    frame(cx);
    panel.update(cx, |view, cx| view.open_public_review(&key(), cx));
    frame(cx);
    assert!(panel.read_with(cx, |v, _| v.public_review_open()));
    (panel, cx)
}

#[gpui_kit::test]
fn la_confirmation_nomme_le_fil_et_le_double_clic_ne_resout_qu_une_fois(cx: &mut TestAppContext) {
    with_language(Language::English, || resolve_once(cx));
}

fn resolve_once(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = Rc::new(MemoryPort::default());
    let (panel, cx) = opened(cx, &port, dir.path());

    // « Résoudre… » au clic de souris : sa propre confirmation, qui nomme le fil visé.
    click_on(cx, "agents-sp-pub-resolve-PRRT_demo1");
    frame(cx);
    assert!(matches!(step(&panel, cx), Some(Step::Confirm(_))), "confirmation séparée");
    assert_eq!(label_of(cx, ("agents-sp-pub-line", 0usize)), "Discussion · src/App.tsx:6 · synth-reviewer · “Synthetic review request”");
    assert_eq!(label_of(cx, ("agents-sp-pub-line", 1usize)), "Marks only this discussion as resolved");
    assert_eq!(label_of(cx, "agents-sp-pub-title"), "Confirm the resolution");

    // Double clic de souris sur « Résoudre sur GitHub » : un seul envoi, sur ce seul fil.
    double_click_on(cx, "agents-sp-pub-publish");
    frame(cx);
    assert_eq!(port.runs.borrow().len(), 1, "un seul envoi malgré le double clic");
    let (intent, _) = port.runs.borrow()[0].clone();
    assert!(matches!(&intent.action, PublicAction::Resolve { thread_id, .. } if thread_id == "PRRT_demo1"), "{:?}", intent.action);
    port.finish(|_| IntentState::Confirmed { receipt: Receipt { remote_id: "PRRT_demo1".into(), url: "https://github.com/acme/app/pull/12#discussion_r701".into(), notes: vec![], at_ms: 3 } });
    frame(cx);
    assert_eq!(port.runs.borrow().len(), 1, "jamais renvoyée");
}

#[gpui_kit::test]
fn un_fil_rouvert_ou_disparu_entre_l_affichage_et_le_clic_est_refuse_sans_rien_envoyer(cx: &mut TestAppContext) {
    with_language(Language::French, || refuse_changed_thread(cx));
}

fn refuse_changed_thread(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = Rc::new(MemoryPort::default());
    let (panel, cx) = opened(cx, &port, dir.path());

    // Confirmation de la réouverture du fil résolu, affichée et publiable.
    click_on(cx, "agents-sp-pub-reopen-PRRT_demo2");
    frame(cx);
    let shown = cx.update(|_, cx| panel.read(cx).public_shown(cx)).expect("confirmation affichée");
    assert_eq!(label_of(cx, ("agents-sp-pub-line", 0usize)), "Discussion · src/App.tsx:6 · synth-reviewer · « Synthetic review request »");
    // Le gestionnaire que porte le bouton « Rouvrir sur GitHub » tel qu'il est rendu maintenant.
    let button = panel.update(cx, |v, cx| v.pub_click(Some(PubAction::Publish(shown.clone())), cx));

    // Un autre lecteur rouvre le fil ; la fiche relit avant le clic, sans nouveau rendu.
    let mut reopened = report();
    reopened.threads.items[1].resolved = false;
    panel.update(cx, |v, cx| reread(v, reopened, cx));
    cx.update(|_, cx| button(cx));
    cx.update(|_, cx| button(cx));
    cx.run_until_parked();
    assert!(port.runs.borrow().is_empty(), "rien ne part : l'état du fil a changé");
    assert!(desk_of(cx, |d| d.intents_for(&scope_key()).is_empty()), "aucune intention créée");
    let why = surface_message(&panel, cx).expect("motif");
    assert!(why.contains("déjà ouverte") && why.contains("Rien n’est parti"), "{why}");
    assert_eq!(step(&panel, cx), Some(Step::Confirm(shown.preview_id.clone())), "la confirmation reste sous les yeux");

    // Au rendu suivant : le motif est affiché, l'action ne répond plus, même au vrai clic.
    frame(cx);
    assert_eq!(label_of(cx, "agents-sp-pub-unavailable"), "Cette discussion est déjà ouverte");
    double_click_on(cx, "agents-sp-pub-publish");
    frame(cx);
    assert!(port.runs.borrow().is_empty());

    // Le fil disparaît tout à fait : toujours nommé, refusé à l'affichage et au clic.
    let mut gone = report();
    gone.threads.items.remove(1);
    panel.update(cx, |v, cx| reread(v, gone, cx));
    cx.update(|_, cx| button(cx));
    frame(cx);
    assert!(port.runs.borrow().is_empty());
    assert!(label_of(cx, ("agents-sp-pub-line", 0usize)).contains("PRRT_demo2"));
    assert_eq!(label_of(cx, "agents-sp-pub-unavailable"), "Cette discussion n’existe plus");

    // Un clic dans la surface n'y change rien et ne ferme pas la fiche ; le clavier y reste.
    click_on(cx, "agents-sp-pub-content");
    frame(cx);
    assert_eq!(step(&panel, cx), Some(Step::Confirm(shown.preview_id.clone())));
    assert!(panel.read_with(cx, |v, _| v.card.is_some()), "la fiche reste ouverte sous la surface");
    assert!(cx.update(|w, cx| panel.read(cx).public_review_holds_focus(w, cx)));

    // Échap revient à la préparation, puis la referme ; la fiche reste ; rien n'est parti.
    cx.simulate_keystrokes("escape");
    frame(cx);
    assert_eq!(step(&panel, cx), Some(Step::Prepare));
    cx.simulate_keystrokes("escape");
    frame(cx);
    assert!(!panel.read_with(cx, |v, _| v.public_review_open()));
    assert!(panel.read_with(cx, |v, _| v.card.is_some()), "Échap ferme d'abord la surface, pas la fiche");
    assert!(port.runs.borrow().is_empty());
}

#[gpui_kit::test]
fn a_la_preparation_un_fil_resolu_entre_l_affichage_et_le_clic_ne_donne_aucun_apercu(cx: &mut TestAppContext) {
    with_language(Language::English, || refuse_stale_thread_button(cx));
}

fn refuse_stale_thread_button(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("dossier");
    let port = Rc::new(MemoryPort::default());
    let (panel, cx) = opened(cx, &port, dir.path());
    // Le gestionnaire de « Résoudre… » rendu pour le fil ouvert.
    let resolve = panel.update(cx, |v, cx| v.pub_click(Some(PubAction::Thread("PRRT_demo1".into(), ThreadOp::Resolve)), cx));
    let mut resolved = report();
    resolved.threads.items[0].resolved = true;
    panel.update(cx, |v, cx| reread(v, resolved, cx));
    cx.update(|_, cx| resolve(cx));
    cx.update(|_, cx| resolve(cx));
    frame(cx);
    assert_eq!(step(&panel, cx), Some(Step::Prepare), "aucune confirmation sur un fil déjà résolu");
    assert!(desk_of(cx, |d| d.pending_for(&scope_key()).is_empty()), "aucun aperçu créé");
    let why = surface_message(&panel, cx).expect("motif");
    assert!(why.contains("already resolved") && why.contains("src/App.tsx:6"), "{why}");
    assert!(port.runs.borrow().is_empty());
}
