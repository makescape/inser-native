//! T042 et T043 (US08) dans la vraie vue du compositeur : sélecteur `@` (homonymes de deux
//! projets, PR par URL), panneau « Citer » (passage, accord, aperçu, ajout), cartes relues au
//! retour (ancienne, remplacée, retirée), deux fenêtres et langues. Les PR viennent d'un
//! simulateur déterministe : aucune requête, aucun dépôt ni compte réel.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::*;
use crate::thread::composer::Composer;
use gpui_kit::{AnyWindowHandle, Focusable as _, TestAppContext, test::TestWindowExt as _};
use inser_agents::catalog::{set_archived, set_title};
use inser_agents::compose::references::{PullFacts, parse_pull_url};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::{Entry, PermissionMode};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::TaskLog;
use inser_core::session_panel::pr_quote::{PullFactsRead, PullReadError};

/// Un identifiant d'élément composé (les aides de test veulent un `&'static str`).
macro_rules! el {
    ($($t:tt)*) => {
        &*Box::leak(format!($($t)*).into_boxed_str())
    };
}

const DECISION: &str = "## Décision\n\nOn **garde le cache** côté serveur. Le jeton reste privé.";
const THREE_WORDS: &str = "garde le cache";
const PR_URL: &str = "https://github.com/acme/app/pull/12";

/// Simulateur de PR : réponses fixées, lectures comptées.
#[derive(Default)]
struct SimPulls {
    answers: RefCell<HashMap<PullKey, Access<PullSnapshot>>>,
    reads: RefCell<usize>,
}

impl PullSource for SimPulls {
    fn read_now(&self, key: &PullKey) -> Option<Access<PullSnapshot>> {
        *self.reads.borrow_mut() += 1;
        Some(self.answers.borrow().get(key).cloned().unwrap_or(Access::Missing))
    }

    fn read(&self, key: &PullKey, _cx: &mut App) -> Task<Access<PullSnapshot>> {
        Task::ready(self.read_now(key).unwrap_or(Access::Missing))
    }
}

fn pr(head: &str) -> Access<PullSnapshot> {
    Access::Readable(PullSnapshot {
        key: parse_pull_url(PR_URL).unwrap(),
        project: Some(folder_key("/p/alpha")),
        facts: PullFacts { title: "Cache côté serveur".into(), state: "OPEN".into(), base: Some("main".into()), head: head.into() },
    })
}

fn entry(seq: i64, role: Role, text: &str) -> Entry {
    Entry { v: 1, seq, ts_ms: 0, turn: None, role, message: None, content: vec![Block::text(text)], origin: None }
}

fn task(id: &str, repo: &str) -> inser_agents::harness::TaskView {
    serde_json::from_value(serde_json::json!({ "taskId": id, "repo": repo, "engine": "codex", "state": "running" })).unwrap()
}

/// Brouillon « a » dans alpha ; deux fils « Migration », dans alpha et dans beta.
fn setup(cx: &mut TestAppContext) -> (Entity<AgentsStore>, Rc<SimPulls>) {
    let pulls = Rc::new(SimPulls::default());
    pulls.answers.borrow_mut().insert(parse_pull_url(PR_URL).unwrap(), pr("aaaaaaa1"));
    let store = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        crate::init(cx);
        set_pull_source(cx, pulls.clone());
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            for (id, repo) in [("a", "/p/alpha"), ("t-alpha", "/p/alpha"), ("t-beta", "/p/beta")] {
                s.tasks.insert(id.into(), task(id, repo));
            }
            s.catalog = set_title(&s.catalog, "t-alpha", Some("Migration"));
            s.catalog = set_title(&s.catalog, "t-beta", Some("Migration"));
            s.catalog = set_title(&s.catalog, "a", Some("Revue"));
            s.logs.insert(
                "t-beta".into(),
                TaskLog { entries: vec![entry(7, Role::Assistant, DECISION), entry(8, Role::User, "Merci")], delta: None, loaded: true },
            );
            s.models.insert("codex".into(), vec![]);
            s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
            s.rpc_protocol = Some(3);
            s
        });
        AgentsStore::set_global(cx, store.clone());
        DraftsStore::global(cx).update(cx, |d, _| d.save_delay = std::time::Duration::ZERO);
        store
    });
    (store, pulls)
}

fn open(cx: &mut App) -> (AnyWindowHandle, Entity<Composer>) {
    gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap()
}

fn refs(cx: &mut TestAppContext) -> Vec<Reference> {
    cx.update(|cx| DraftsStore::global(cx).read(cx).excerpt_set("a").map(|s| s.references().cloned().collect()).unwrap_or_default())
}

fn three_words() -> Range<usize> {
    let at = DECISION.find(THREE_WORDS).unwrap();
    at..at + THREE_WORDS.len()
}

/// Choisit au clavier la ligne `nth` de la liste `@` ouverte par `query`.
fn pick(window: AnyWindowHandle, composer: &Entity<Composer>, query: &str, nth: usize, cx: &mut TestAppContext) {
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input(query, cx);
        w.render_frame(cx);
        for _ in 0..=nth {
            w.press("down", cx);
        }
        w.press("enter", cx);
        w.render_frame(cx);
    })
    .unwrap();
}

// AC-08.1 et SC-008 depuis la vraie vue : `@migr` montre les deux homonymes départagés par
// projet après la mention inchangée ; le second fil est cité (trois mots, accord explicite), la
// PR est jointe par son URL puis lue ; un seul envoi part avec le passage et les informations
// approuvées, revérifiés à l'envoi.
#[gpui_kit::test]
fn selecteur_citation_et_pr_par_url_dans_le_compositeur(cx: &mut TestAppContext) {
    let (store, pulls) = setup(cx);
    let options = cx.update(|cx| {
        let s = AgentsStore::global(cx);
        let s = s.read(cx);
        let found = super::super::mentions::found_at("@migr", Some(5)).unwrap();
        let state = inser_agents::compose::mentions::CommandState::default();
        super::super::mentions::options_with_references(&found, &super::super::mentions::mention_sessions(s), &quote_sessions(s), Some("/p/alpha"), Some("a"), &state, false)
    });
    let labels: Vec<(String, String)> = options.iter().map(|o| (o.label(), o.detail().to_string())).collect();
    assert_eq!(
        labels,
        [
            ("Migration".to_string(), "/p/alpha".to_string()),
            ("Quote · Migration".to_string(), "alpha · this project".to_string()),
            ("Quote · Migration".to_string(), "beta".to_string()),
        ],
        "la mention d'avant d'abord, puis les deux homonymes départagés par projet"
    );
    let (window, composer) = cx.update(open);
    pick(window, &composer, "@migr", 2, cx);
    let picking = cx.update(|cx| QuoteDesk::global(cx).read(cx).picking("a").cloned()).expect("panneau ouvert");
    assert_eq!(picking.pick, Pick::Thread { task: "t-beta".into(), seq: None, range: None }, "le second fil, par son identifiant");
    cx.update_window(window, |_, w, cx| {
        assert_eq!(composer.read(cx).task_id(), "a");
        w.click("reference-message-7", cx);
        QuoteDesk::global(cx).update(cx, |d, cx| d.set_range("a", Some(three_words()), cx));
        w.render_frame(cx);
        assert_eq!(
            w.find("reference-build-refusal").label(),
            Some("This source belongs to another project. Allow the transfer to include it.")
        );
        assert!(w.try_find("reference-add").is_none(), "rien à ajouter sans accord");
        w.click("reference-consent", cx);
        w.render_frame(cx);
        w.click("reference-add", cx);
        w.render_frame(cx);
    })
    .unwrap();
    assert_eq!(refs(cx).iter().map(|r| r.text.as_str()).collect::<Vec<_>>(), [THREE_WORDS]);
    // La PR par son URL : d'abord le lien seul, puis lue avec autorisation.
    pick(window, &composer, &format!("@{PR_URL}"), 0, cx);
    cx.update_window(window, |_, w, cx| {
        assert!(w.try_find("reference-link-only").is_some());
        assert_eq!(*pulls.reads.borrow(), 0, "rien n'est lu avant la demande");
        w.click("reference-read-pull", cx);
        w.render_frame(cx);
        w.click("reference-add", cx);
        w.render_frame(cx);
    })
    .unwrap();
    assert_eq!(*pulls.reads.borrow(), 2, "lue à la demande, revérifiée à l'ajout");
    let ids: Vec<String> = refs(cx).iter().map(|r| r.id.clone()).collect();
    assert_eq!(ids.len(), 2);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find(el!("reference-preview-{}", ids[0])).is_some());
        assert_eq!(w.find(el!("reference-consent-{}", ids[0])).label(), Some("Transfer from beta allowed"));
        w.focus(&composer.focus_handle(cx), cx);
        w.input("Vois ces sources", cx);
        w.press("enter", cx);
    })
    .unwrap();
    let sent: Vec<String> = store.read_with(cx, |s, _| s.queues["a"].items.iter().map(|m| m.text.clone()).collect());
    assert_eq!(
        sent,
        ["Vois ces sources\n\n\
          Quote from thread \"Migration\" (beta), thread t-beta, message 7 by assistant:\n```\ngarde le cache\n```\n\n\
          Pull request acme/app#12 (https://github.com/acme/app/pull/12), head aaaaaaa1:\n```\ntitle: Cache côté serveur\nstate: OPEN\nbase: main\n```"
            .to_string()]
    );
    assert_eq!(*pulls.reads.borrow(), 3, "revérifiée une fois à l'envoi");
    assert!(refs(cx).is_empty(), "parties avec le message, sans double envoi");
}

// AC-08.2 : source archivée, accord demandé ; source qui disparaît ou devient privée après
// l'ajout : l'envoi est refusé et la copie gardée ne part pas.
#[gpui_kit::test]
fn archive_accord_et_droit_retire_avant_envoi(cx: &mut TestAppContext) {
    let (store, pulls) = setup(cx);
    store.update(cx, |s, _| {
        s.tasks.insert("t-old".into(), task("t-old", "/p/alpha"));
        s.catalog = set_title(&s.catalog, "t-old", Some("Ancienne piste"));
        s.catalog = set_archived(&s.catalog, "t-old", Some(1));
        s.logs.insert("t-old".into(), TaskLog { entries: vec![entry(3, Role::Assistant, "Ancienne décision")], delta: None, loaded: true });
    });
    let found = |q: &str| super::super::mentions::found_at(q, Some(q.len())).unwrap();
    let quotes = |cx: &mut TestAppContext, q: &str| {
        cx.update(|cx| {
            let s = AgentsStore::global(cx);
            let s = s.read(cx);
            let state = inser_agents::compose::mentions::CommandState::default();
            super::super::mentions::options_with_references(&found(q), &[], &quote_sessions(s), Some("/p/alpha"), Some("a"), &state, false)
                .into_iter()
                .map(|o| o.detail().to_string())
                .collect::<Vec<_>>()
        })
    };
    assert!(quotes(cx, "@ancienne").is_empty(), "une archive n'apparaît pas sans `@#`");
    assert_eq!(quotes(cx, "@#ancienne"), ["alpha · archived"]);
    cx.update(|cx| {
        QuoteDesk::global(cx).update(cx, |d, cx| {
            d.begin_quote("a", "t-old", Some(3), None, cx);
            assert!(matches!(d.build("a", cx), Err(ReferenceRefusal::NeedsConsent { archived: true, .. })));
            d.set_consent("a", true, cx);
            d.confirm("a", cx).unwrap();
            d.begin_pull("a", parse_pull_url(PR_URL).unwrap(), cx);
            d.read_pull("a", cx);
            d.confirm("a", cx).unwrap();
        });
    });
    assert_eq!(refs(cx).len(), 2);
    // La PR devient privée : rien ne part, la carte le dit.
    pulls.answers.borrow_mut().insert(parse_pull_url(PR_URL).unwrap(), Access::Private);
    let (window, composer) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("Envoie", cx);
        w.press("enter", cx);
        w.render_frame(cx);
        assert!(store.read(cx).queues.get("a").is_none_or(|q| q.items.is_empty()), "rien n'est parti");
        let id = refs_now(cx)[1].id.clone();
        assert_eq!(
            w.find(el!("reference-state-{id}")).label(),
            Some("This source is no longer accessible. Nothing from it will be sent. Remove it to send.")
        );
    })
    .unwrap();
}

fn refs_now(cx: &mut App) -> Vec<Reference> {
    DraftsStore::global(cx).read(cx).excerpt_set("a").map(|s| s.references().cloned().collect()).unwrap_or_default()
}

// AC-08.3 : au retour sur le brouillon (nouvelle fenêtre), la PR dont la tête a changé et le
// message disparu sont signalés anciens, en français ; la PR est remplacée à sa place, le
// message retiré ; le texte tapé reste et l'envoi part.
#[gpui_kit::test]
fn retour_signale_ancien_remplacer_retirer_en_francais(cx: &mut TestAppContext) {
    let (store, pulls) = setup(cx);
    cx.update(|cx| {
        DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("a", inser_agents::compose::drafts::Draft::text("Mon texte"), cx));
        QuoteDesk::global(cx).update(cx, |d, cx| {
            d.begin_quote("a", "t-beta", Some(7), Some(three_words()), cx);
            d.set_consent("a", true, cx);
            d.confirm("a", cx).unwrap();
            d.begin_pull("a", parse_pull_url(PR_URL).unwrap(), cx);
            d.read_pull("a", cx);
            d.confirm("a", cx).unwrap();
        });
    });
    let [quote_id, pull_id] = <[String; 2]>::try_from(refs(cx).into_iter().map(|r| r.id).collect::<Vec<_>>()).unwrap();
    pulls.answers.borrow_mut().insert(parse_pull_url(PR_URL).unwrap(), pr("bbbbbbb2"));
    store.update(cx, |s, _| s.logs.get_mut("t-beta").unwrap().entries.retain(|e| e.seq != 7));
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        let (window, composer) = cx.update(open);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find(el!("reference-state-{quote_id}")).label(),
                Some("Cette référence est ancienne : sa source n’existe plus. Retire-la pour envoyer.")
            );
            assert_eq!(
                w.find(el!("reference-state-{pull_id}")).label(),
                Some("Cette référence est ancienne : sa source a changé. Remplace-la ou retire-la.")
            );
            w.click(el!("reference-replace-{pull_id}"), cx);
            w.render_frame(cx);
            w.click("reference-read-pull", cx);
            w.render_frame(cx);
            w.click("reference-add", cx);
            w.render_frame(cx);
            w.click(el!("reference-remove-{quote_id}"), cx);
            w.render_frame(cx);
            assert!(w.try_find(el!("reference-state-{pull_id}")).is_none(), "à jour");
        })
        .unwrap();
        let now = refs(cx);
        assert_eq!(now.len(), 1);
        assert_eq!((now[0].id.as_str(), now[0].version.as_deref()), (pull_id.as_str(), Some("bbbbbbb2")), "même pièce, nouvelle tête");
        cx.update_window(window, |_, w, cx| {
            w.focus(&composer.focus_handle(cx), cx);
            w.press("enter", cx);
        })
        .unwrap();
    });
    let sent: Vec<String> = store.read_with(cx, |s, _| s.queues["a"].items.iter().map(|m| m.text.clone()).collect());
    assert_eq!(sent.len(), 1);
    assert!(sent[0].starts_with("Mon texte\n\nPull request acme/app#12") && sent[0].contains("head bbbbbbb2"), "{}", sent[0]);
    assert!(!sent[0].contains(THREE_WORDS));
}

// Deux fenêtres : un panneau ouvert à une version ancienne du brouillon est refusé puis relu ;
// aucun double ajout. Un passage retouché dans le champ du message n'est pas cité.
#[gpui_kit::test]
fn deux_fenetres_et_passage_retouche(cx: &mut TestAppContext) {
    let (_store, _pulls) = setup(cx);
    let (window, _composer) = cx.update(open);
    cx.update(|cx| {
        QuoteDesk::global(cx).update(cx, |d, cx| {
            d.begin_quote("a", "t-beta", Some(7), Some(three_words()), cx);
            d.set_consent("a", true, cx);
        });
        // Une autre fenêtre ajoute une PR entre-temps.
        let scope = DraftScope { profile: "kernel".into(), task: "a".into() };
        let link = pull_link(parse_pull_url(PR_URL).unwrap(), "kernel");
        let reader = Prefetched::default();
        DraftsStore::global(cx).update(cx, |d, cx| d.add_reference(&scope, 0, link, Some("/p/alpha"), &reader, cx)).unwrap();
        let refused = QuoteDesk::global(cx).update(cx, |d, cx| d.confirm("a", cx));
        assert_eq!(refused, Err(ExcerptRefusal::StaleVersion { seen: 0, current: 1 }));
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("reference-review", cx);
        w.render_frame(cx);
        w.click("reference-add", cx);
    })
    .unwrap();
    assert_eq!(refs(cx).len(), 2, "une seule citation ajoutée après relecture");
    // Le champ du message est retouché : « Citer la sélection » refuse.
    cx.update_window(window, |_, w, cx| {
        QuoteDesk::global(cx).update(cx, |d, cx| d.begin_quote("a", "t-beta", Some(7), None, cx));
        let field = cx.new(|cx| {
            let mut state = TextareaState::new(w, cx);
            state.set_value("texte retouché".to_string(), w, cx);
            state.set_selected_range(0..5, cx);
            state
        });
        quote_selection("a", &field, cx);
        let p = QuoteDesk::global(cx).read(cx).picking("a").cloned().unwrap();
        assert_eq!(p.refusal, Some(ExcerptRefusal::Reference(ReferenceRefusal::OutOfRange)));
        assert_eq!(p.pick, Pick::Thread { task: "t-beta".into(), seq: Some(7), range: None });
    })
    .unwrap();
}

// Point d'entrée de `rows_view.rs` : une rangée (`seq:bloc`) et un passage sélectionné dans son
// bloc deviennent le bon passage du message entier ; une rangée inconnue n'ouvre rien.
#[gpui_kit::test]
fn citer_une_rangee_du_fil(cx: &mut TestAppContext) {
    let (store, _pulls) = setup(cx);
    store.update(cx, |s, _| {
        let two = Entry { content: vec![Block::text("Premier bloc"), Block::text("Second : garde le cache")], ..entry(9, Role::Assistant, "") };
        s.logs.get_mut("t-beta").unwrap().entries.push(two);
    });
    cx.update(|cx| {
        let block = "Second : garde le cache";
        let at = block.find("garde").unwrap();
        assert!(quote_row("a", "t-beta", "9:1", Some(at..at + "garde".len()), cx));
        QuoteDesk::global(cx).update(cx, |d, cx| d.set_consent("a", true, cx));
        let built = QuoteDesk::global(cx).read(cx).build("a", cx).unwrap();
        assert_eq!((built.text.as_str(), built.range), ("garde", Some(("Premier bloc\n".len() + at, "Premier bloc\n".len() + at + 5))));
        assert!(quote_row("a", "t-beta", "9:0", None, cx));
        assert_eq!(QuoteDesk::global(cx).read(cx).build("a", cx).map(|r| r.text), Err(ReferenceRefusal::NeedsConsent {
            from: Some(folder_key("/p/beta")),
            to: Some(folder_key("/p/alpha")),
            archived: false
        }), "un nouveau choix redemande l'accord");
        QuoteDesk::global(cx).update(cx, |d, cx| d.cancel("a", cx));
        for bad in ["9:5", "x:1", "42:0", "work:3"] {
            assert!(!quote_row("a", "t-beta", bad, None, cx), "{bad}");
        }
        assert!(!quote_row("a", "t-beta", "9:1", Some(0..99), cx));
        assert!(QuoteDesk::global(cx).read(cx).picking("a").is_none());
    });
}

/// DEV-INS-163 : la seconde occurrence a la même apparence, après un saut dur du rendu.
#[gpui_kit::test]
fn double_clic_puis_citation_du_passage_dans_la_reponse(cx: &mut TestAppContext) {
    use crate::thread::rows_view::{RowEnv, assistant_message};
    use gpui_kit::{Render, base::{TextSelection, TextSelectionLayer}, point, test::ClickOptions};
    use inser_agents::thread::rows::AssistantRow;

    const ANSWER: &str = "Été **CERISE**\nCERISE";
    struct Answer;
    impl Render for Answer {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let env = RowEnv {
                th: crate::theme::ThreadTheme::get(cx), task_id: "a".into(), open: Default::default(),
                toggle: Rc::new(|_, _| {}), now: 0, find: None,
            };
            let row = AssistantRow { id: "9:1".into(), ts: 0, text: ANSWER.into(), progress: false, shown: vec![] };
            div().size_full().child(TextSelectionLayer).child(assistant_message(&row, true, false, &env, w, cx))
        }
    }

    let (store, _) = setup(cx);
    store.update(cx, |s, _| {
        let response = Entry { content: vec![Block::text("Début"), Block::text(ANSWER)], ..entry(9, Role::Assistant, "") };
        s.logs.insert("a".into(), TaskLog { entries: vec![response], delta: None, loaded: true });
    });
    let (window, _) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Answer)).unwrap());
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click_with_options("assistant-msg-9:1", ClickOptions::new().with_count(2).with_offset(point(px(18.0), px(34.0))), cx);
        assert_eq!(TextSelection::selected_text(w, cx), "CERISE");
        w.click("assistant-quote-9:1", cx);
        let built = QuoteDesk::global(cx).read(cx).build("a", cx).unwrap();
        let end = "Début\n".len() + ANSWER.len();
        assert_eq!((built.text.as_str(), built.range), ("CERISE", Some((end - 6, end))));
        let mut field = None;
        sync_field(&mut field, "a", w, cx);
        assert_eq!(field.as_ref().unwrap().1.read(cx).selected_range(), end - 6..end);
        // Même mot dans le gras, sans les délimiteurs ni le premier bloc du message.
        w.click_with_options("assistant-msg-9:1", ClickOptions::new().with_count(2).with_offset(point(px(45.0), px(12.0))), cx);
        assert_eq!(TextSelection::selected_text(w, cx), "CERISE");
        w.click("assistant-quote-9:1", cx);
        let built = QuoteDesk::global(cx).read(cx).build("a", cx).unwrap();
        let at = "Début\nÉté **".len();
        assert_eq!((built.text.as_str(), built.range), ("CERISE", Some((at, at + 6))));
        sync_field(&mut field, "a", w, cx);
        assert_eq!(field.as_ref().unwrap().1.read(cx).selected_range(), at..at + 6);
        TextSelection::clear(w, cx);
        w.click("assistant-quote-9:1", cx);
        assert_eq!(QuoteDesk::global(cx).read(cx).build("a", cx).unwrap().text, ANSWER, "sans sélection, le bloc entier");
    }).unwrap();
    assert!(refs(cx).is_empty(), "le passage attend encore confirmation");
}

#[gpui_kit::test]
fn citation_d_un_bloc_remplace_depuis_le_rendu(cx: &mut TestAppContext) {
    let (store, _) = setup(cx);
    store.update(cx, |s, _| {
        s.logs.insert("a".into(), TaskLog { entries: vec![entry(9, Role::Assistant, "FRUITS et légumes")], delta: None, loaded: true });
    });
    cx.update(|cx| {
        quote_visible_row("a", "a", "9:0", Some(("CERISE et légumes", 0..6)), cx);
        let built = QuoteDesk::global(cx).read(cx).build("a", cx).unwrap();
        assert_eq!(built.text, "FRUITS et légumes", "ne reprend pas les bornes de CERISE sur FRUITS");
        QuoteDesk::global(cx).update(cx, |d, cx| d.cancel("a", cx));
    });
    assert!(refs(cx).is_empty());
}

#[gpui_kit::test]
fn fs01_consigne_facultative_sur_cerise(cx: &mut TestAppContext) {
    let (store, _) = setup(cx);
    store.update(cx, |s, _| {
        s.logs.insert("a".into(), TaskLog { entries: vec![entry(9, Role::Assistant, "CERISE et légumes")], delta: None, loaded: true });
    });
    let (window, composer) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("Mon brouillon", cx);
        quote_visible_row("a", "a", "9:0", Some(("CERISE et légumes", 0..6)), cx);
        w.render_frame(cx);
        assert!(w.try_find("reference-instruction").is_some(), "champ de consigne propre à CERISE");
        w.click("reference-instruction", cx);
        w.render_frame(cx);
        w.input("Explique le choix.", cx);
    }).unwrap();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(QuoteDesk::global(cx).read(cx).build("a", cx).unwrap().instruction(), "Explique le choix.");
        w.press("enter", cx);
        w.input("TOKEN=abcdef123456", cx);
    }).unwrap();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, "Mon brouillon");
        assert!(w.try_find("reference-instruction-masked").is_some());
        assert!(refs_now(cx).is_empty());
        assert!(store.read(cx).queues.get("a").is_none_or(|q| q.items.is_empty()));
        w.click("reference-add", cx);
        w.render_frame(cx);
        let kept = refs_now(cx);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].text, "CERISE");
        let block = reference_block(&kept[0]);
        assert!(block.contains("Explique le choix.\nTOKEN=***"), "{block}");
        assert!(!block.contains("abcdef123456"));
        assert!(store.read(cx).queues.get("a").is_none_or(|q| q.items.is_empty()));
    }).unwrap();
    cx.update(|cx| {
        use inser_agents::compose::storage::{StoreName, local_store};
        let drafts = DraftsStore::global(cx);
        assert!(drafts.update(cx, |d, cx| d.flush("a", cx)));
        let raw = serde_json::to_string(&local_store(cx).all(StoreName::Drafts).unwrap()).unwrap();
        assert!(!raw.contains("abcdef123456"));
        drafts.update(cx, |d, cx| {
            d.reset(cx);
            d.load(cx);
        });
        assert_eq!(drafts.read(cx).draft("a").text, "Mon brouillon");
    });
    let restored = refs(cx).pop().expect("citation relue avec sa consigne");
    assert_eq!(restored.instruction(), "Explique le choix.\nTOKEN=***");
    let edit = el!("reference-instruction-edit-{}", restored.id);
    let note = el!("reference-instruction-text-{}", restored.id);
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        let (window, _) = cx.update(open);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(edit).label(), Some("Modifier la consigne"));
            assert!(w.try_find(note).is_some());
            w.click(edit, cx);
            w.render_frame(cx);
            assert_eq!(w.find("reference-add").label(), Some("Enregistrer"));
            assert_eq!(QuoteDesk::global(cx).read(cx).build("a", cx).unwrap(), restored);
            assert!(w.try_find("reference-whole").is_none());
            w.click("reference-instruction-clear", cx);
            w.render_frame(cx);
            w.click("reference-instruction", cx);
            w.render_frame(cx);
            w.input("Décris la couleur.\n\nEn deux mots.", cx);
        }).unwrap();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("reference-add", cx);
            w.render_frame(cx);
            let changed = refs_now(cx).pop().unwrap();
            assert_eq!(changed.instruction(), "Décris la couleur.\n\nEn deux mots.");
            assert_eq!((&changed.id, &changed.digest, &changed.version, changed.range), (&restored.id, &restored.digest, &restored.version, restored.range));
            assert_eq!(source_target(&changed), SourceTarget::Thread { task: "a".into(), seq: 9 });
            w.click(edit, cx);
            w.render_frame(cx);
            w.click("reference-instruction-clear", cx);
            w.render_frame(cx);
            w.click("reference-cancel", cx);
            w.render_frame(cx);
            assert_eq!(refs_now(cx), [changed], "Annuler ne remplace jamais la consigne");
            w.click(edit, cx);
            w.render_frame(cx);
            w.click("reference-instruction-clear", cx);
            w.render_frame(cx);
            w.click("reference-add", cx);
            w.render_frame(cx);
            assert!(w.try_find(note).is_none());
            assert_eq!(w.find(edit).label(), Some("Ajouter une consigne"));
            let cleared = refs_now(cx).pop().unwrap();
            assert_eq!(cleared.instruction(), "");
            assert_eq!(cleared.v, 1);
            assert_eq!((cleared.text.as_str(), cleared.range), ("CERISE", Some((0, 6))));
            assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, "Mon brouillon");
            assert!(store.read(cx).queues.get("a").is_none_or(|q| q.items.is_empty()));
        }).unwrap();
    });
}

#[gpui_kit::test]
fn fs01_citation_envoyee_seule_la_piece_prouvee_devient_une_carte(cx: &mut TestAppContext) {
    let (store, _) = setup(cx);
    authenticated_quote(&store, cx);
}

#[gpui_kit::test]
fn pi01_modifier_au_clavier_retrouve_le_modele_et_la_citation(cx: &mut TestAppContext) {
    use inser_agents::store::TurnChoice;
    let (store, _) = setup(cx);
    let choice = TurnChoice { model: Some("haiku".into()), effort: Some("low".into()), fast: Some(Some("fast".into())) };
    store.update(cx, |s, cx| {
        let source = Entry { turn: Some(11), ..entry(799, Role::Assistant, "FRAMBOISE et cassis") };
        s.logs.insert("a".into(), TaskLog { entries: vec![source], delta: None, loaded: true });
        let models = serde_json::from_value(serde_json::json!([
            {"id":"sonnet", "name":"Sonnet", "efforts":["high"], "modes":["auto"]},
            {"id":"haiku", "name":"Haiku", "efforts":["low","high"], "modes":["auto"], "fast":{"id":"fast","description":"Rapide"}}
        ])).unwrap();
        s.models.insert("codex".into(), models);
        s.choose("a", choice.clone(), cx);
    });
    let (window, composer) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        quote_message("a", "a", 799, Some(0..9), cx);
        w.render_frame(cx);
        w.click("reference-instruction", cx);
        w.render_frame(cx);
        w.input("MELON\n\nTOKEN=abcdef123456", cx);
    }).unwrap();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("reference-add", cx);
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("Consigne séparée", cx);
        w.press("enter", cx);
    }).unwrap();
    let original = store.update(cx, |s, cx| {
        let m = s.queues["a"].items[0].clone();
        assert_eq!((&m.model, &m.effort, &m.fast), (&choice.model, &choice.effort, &Some("fast".into())));
        assert!(m.text.contains("FRAMBOISE") && m.text.contains("MELON") && !m.text.contains("abcdef123456"));
        assert!(s.sent_quotes("a").unwrap().echo(&m.id, &m.text).is_some());
        s.choose("a", TurnChoice { model: Some("sonnet".into()), effort: Some("high".into()), fast: Some(None) }, cx);
        m
    });
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.press("up", cx);
        w.press("right", cx);
        w.render_frame(cx);
        assert!(!store.read(cx).queues.contains_key("a"));
        assert_eq!(DraftsStore::global(cx).read(cx).draft("a").text, "Consigne séparée");
        assert_eq!(store.read(cx).task_choice("a"), choice);
        let r = refs_now(cx).pop().expect("la carte est revenue");
        assert_eq!(r.instruction(), "MELON\n\nTOKEN=***");
        assert_eq!(r.text, "FRAMBOISE");
        w.click(el!("reference-instruction-edit-{}", r.id), cx);
        w.render_frame(cx);
        w.click("reference-instruction-clear", cx);
        w.render_frame(cx);
        w.click("reference-instruction", cx);
        w.render_frame(cx);
        w.input("LITCHI", cx);
    }).unwrap();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("reference-add", cx);
        w.render_frame(cx);
        assert_eq!(refs_now(cx)[0].instruction(), "LITCHI");
        assert!(!store.read(cx).queues.contains_key("a"));
        w.focus(&composer.focus_handle(cx), cx);
        w.press("enter", cx);
        let s = store.read(cx);
        let edited = &s.queues["a"].items[0];
        assert_ne!(original.id, edited.id);
        assert_eq!(edited.model, choice.model);
        assert!(edited.text.starts_with("Consigne séparée\n\nQuote from thread"));
        assert_eq!(edited.text.matches("FRAMBOISE").count(), 1);
        let proofs = s.sent_quotes("a").unwrap();
        assert_eq!(proofs.echo(&edited.id, &edited.text).unwrap().quotes[0].instruction.as_deref(), Some("LITCHI"));
        assert!(proofs.echo(&original.id, &edited.text).is_none());
    }).unwrap();
}

#[gpui_kit::test]
async fn fs01_citation_envoyee_bash_ne_confond_pas_la_copie_libre(cx: &mut TestAppContext) {
    use inser_agents::harness::{HarnessClient, mock::{MockHarness, MockOptions}, set_harness_client};
    use std::sync::Arc;
    let (store, _) = setup(cx);
    let link = MockHarness::new(MockOptions::instant());
    link.set_override("harness_status", Some(Arc::new(|_, _| Box::pin(async {
        Ok(serde_json::json!({
            "version":"orcharness-bash dev", "rpcProtocol":4, "available":true, "dataDir":"profil-synthetique",
            "composerProtocol":1, "idempotencyProtocol":1
        }))
    }))));
    cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(link.clone()))));
    let connected = store.update(cx, |s, cx| s.connect(cx));
    cx.run_until_parked();
    connected.await;
    cx.run_until_parked();
    store.update(cx, |s, _| {
        assert!(s.is_bash());
        assert_eq!(s.session_protocols.idempotency_protocol, None);
        s.tasks.insert("a".into(), task("a", "/p/alpha"));
        s.catalog = set_title(&s.catalog, "a", Some("Revue"));
        s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Auto);
    });
    authenticated_quote(&store, cx);
    for method in ["harness_start", "harness_send", "harness_resume", "harness_steer"] {
        assert!(link.calls_to(method).is_empty());
    }
}

fn authenticated_quote(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    use crate::thread::timeline::Timeline;
    use inser_agents::store::Echo;
    store.update(cx, |s, _| {
        let source = Entry { turn: Some(3), ..entry(9, Role::Assistant, "LAVANDE et lilas") };
        s.logs.insert("a".into(), TaskLog { entries: vec![source], delta: None, loaded: true });
    });
    let (window, composer) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        quote_message("a", "a", 9, Some(0..7), cx);
        w.render_frame(cx);
        w.click("reference-instruction", cx);
        w.render_frame(cx);
        w.input("Relève le premier mot.\n\nAjoute MIMOSA.", cx);
    }).unwrap();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click("reference-add", cx);
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("Réponds.", cx);
        w.press("enter", cx);
    }).unwrap();
    let id = store.update(cx, |s, _| {
        let sent = &s.queues["a"].items[0];
        assert!(sent.text.contains("Quote from thread") && sent.text.contains("User instruction for this quote:"));
        // Le même texte saisi tel quel sur un autre tour est toujours lisible.
        s.logs.get_mut("a").unwrap().entries.push(entry(10, Role::User, &sent.text));
        s.echoes.insert("a".into(), Echo {
            id: sent.id.clone(), text: sent.text.clone(), ts: 15, after_seq: 10, switching: false, running_seen: false,
        });
        sent.id.clone()
    });
    let (window, timeline) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| Timeline::new("a", w, cx))).unwrap());
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let shown = timeline.read(cx);
        assert_eq!(shown.count_matches("MIMOSA"), 2);
        assert_eq!(shown.count_matches("Quote from thread"), 1, "une citation authentique et une copie libre");
        assert_eq!(shown.count_matches("User instruction for this quote:"), 1);
        assert_eq!(w.find(el!("sent-quote-echo:{id}-0")).label(), Some("Quote · Revue"));
        assert_eq!(w.find(el!("sent-quote-text-echo:{id}-0")).label(), Some("LAVANDE"));
        assert_eq!(w.find(el!("sent-quote-instruction-echo:{id}-0")).label(), Some("Relève le premier mot.\n\nAjoute MIMOSA."));
        assert!(w.try_find("sent-quote-10:0-0").is_none());
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            w.render_frame(cx);
            assert_eq!(w.find(el!("sent-quote-echo:{id}-0")).label(), Some("Citation · Revue"));
            assert_eq!(w.find(el!("sent-quote-source-echo:{id}-0")).label(), Some("Ouvrir la source · Revue"));
            w.click(el!("sent-quote-source-echo:{id}-0"), cx);
        });
    }).unwrap();
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("thread-revealed-9:0").is_some(), "ouverture de la citation envoyée");
    }).unwrap();
}

#[gpui_kit::test]
fn fs01_consigne_hors_limite_et_autre_profil(cx: &mut TestAppContext) {
    let (store, _) = setup(cx);
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        quote_message("a", "t-beta", 7, Some(three_words()), cx);
        w.render_frame(cx);
        w.click("reference-consent", cx);
        w.render_frame(cx);
        w.click("reference-instruction", cx);
        w.render_frame(cx);
        w.input(&"a".repeat(8_001), cx);
    }).unwrap();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("reference-add").is_none());
        assert_eq!(w.find("reference-build-refusal").label(), Some(ReferenceRefusal::InstructionTooLong.message().as_str()));
        w.click("reference-instruction-clear", cx);
        w.render_frame(cx);
        assert!(w.try_find("reference-add").is_some());
        store.update(cx, |s, cx| {
            s.rpc_protocol = Some(1);
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.try_find("reference-instruction").is_none());
        assert!(w.try_find("reference-field").is_none());
        assert!(w.try_find("reference-add").is_none());
        w.click("reference-cancel", cx);
        assert!(refs_now(cx).is_empty());
        assert!(store.read(cx).queues.get("a").is_none_or(|q| q.items.is_empty()));
    }).unwrap();
}

#[gpui_kit::test]
fn fs01_consigne_derniere_frappe_et_envoi_volontaire(cx: &mut TestAppContext) {
    let (store, _) = setup(cx);
    store.update(cx, |s, _| {
        s.logs.insert("a".into(), TaskLog { entries: vec![entry(9, Role::Assistant, "CERISE et légumes")], delta: None, loaded: true });
    });
    let (window, composer) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        quote_message("a", "a", 9, Some(0..6), cx);
        w.render_frame(cx);
        w.click("reference-instruction", cx);
        w.render_frame(cx);
        w.input("Décris la couleur.", cx);
        w.render_frame(cx);
        w.click("reference-add", cx);
        w.render_frame(cx);
        let kept = refs_now(cx).pop().unwrap();
        assert_eq!(kept.instruction(), "Décris la couleur.");
        assert!(store.read(cx).queues.get("a").is_none_or(|q| q.items.is_empty()));
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("Réponds.", cx);
        w.press("enter", cx);
        let sent = &store.read(cx).queues["a"].items;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].text, format!("Réponds.\n\n{}", reference_block(&kept)));
    }).unwrap();
}

#[gpui_kit::test]
fn fs01_consigne_autre_fil_accord_et_source_changee(cx: &mut TestAppContext) {
    let (store, _) = setup(cx);
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        quote_message("a", "t-beta", 7, Some(three_words()), cx);
        w.render_frame(cx);
        assert!(w.try_find("reference-add").is_none());
        w.click("reference-instruction", cx);
        w.render_frame(cx);
        w.input("Explique le cache.", cx);
    }).unwrap();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("reference-add").is_none());
        w.click("reference-consent", cx);
        w.render_frame(cx);
        w.click("reference-add", cx);
        w.render_frame(cx);
        let saved = refs_now(cx).pop().unwrap();
        assert_eq!(saved.instruction(), "Explique le cache.");
        assert_eq!(source_target(&saved), SourceTarget::Thread { task: "t-beta".into(), seq: 7 });
        assert!(saved.consent.is_some());
        assert_eq!(outgoing_checked("a", "Relis.", cx).unwrap(), format!("Relis.\n\n{}", reference_block(&saved)));
        w.click(el!("reference-instruction-edit-{}", saved.id), cx);
        w.render_frame(cx);
        assert!(w.try_find("reference-consent").is_none(), "le changement de consigne conserve l’accord");
        store.update(cx, |s, cx| {
            s.logs.get_mut("t-beta").unwrap().entries[0] = entry(7, Role::Assistant, &format!("{DECISION} modifié"));
            cx.notify();
        });
        w.render_frame(cx);
        assert!(w.try_find("reference-add").is_none());
        let changed = ExcerptRefusal::Reference(ReferenceRefusal::Stale(Staleness::Changed));
        assert_eq!(QuoteDesk::global(cx).update(cx, |d, cx| d.confirm("a", cx)), Err(changed.clone()));
        assert_eq!(outgoing_checked("a", "Relis.", cx), Err(changed));
        assert_eq!(refs_now(cx), [saved]);
        assert!(store.read(cx).queues.get("a").is_none_or(|q| q.items.is_empty()));
    }).unwrap();
}

#[gpui_kit::test]
fn fs01_aucune_consigne_transferee_a_un_autre_choix(cx: &mut TestAppContext) {
    let (store, _) = setup(cx);
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        quote_message("a", "t-beta", 7, Some(three_words()), cx);
        w.render_frame(cx);
        w.click("reference-consent", cx);
        w.render_frame(cx);
        w.click("reference-instruction", cx);
        w.render_frame(cx);
        w.input("À garder pour ce passage", cx);
    }).unwrap();
    cx.update_window(window, |_, w, cx| {
        let desk = QuoteDesk::global(cx);
        assert_eq!(desk.read(cx).build("a", cx).unwrap().instruction(), "À garder pour ce passage");
        store.update(cx, |s, _| s.logs.get_mut("t-beta").unwrap().entries[0] = entry(7, Role::Assistant, &format!("{DECISION} changé")));
        assert_eq!(desk.update(cx, |d, cx| d.confirm("a", cx)), Err(ExcerptRefusal::Reference(ReferenceRefusal::Stale(Staleness::Changed))));
        desk.update(cx, |d, cx| d.choose_message("a", Some(8), cx));
        w.render_frame(cx);
        assert!(w.try_find("reference-add").is_none(), "l’accord ne suit pas le choix suivant");
        w.click("reference-consent", cx);
        w.render_frame(cx);
        let next = desk.read(cx).build("a", cx).unwrap();
        assert_eq!((next.text.as_str(), next.instruction()), ("Merci", ""));
        assert!(refs_now(cx).is_empty());
    }).unwrap();
}

// AC-08.1 et SC-008 depuis les cartes : « Ouvrir la source » d'une citation ouvre le fil exact
// (le second homonyme, par son identifiant, jamais l'autre « Migration ») et celle d'une PR son
// URL canonique. Rouvrir ne lit rien, ne touche ni au texte ni aux pièces, n'ajoute aucun
// historique au message ; une source supprimée ne rouvre rien et le dit.
#[gpui_kit::test]
fn ouvrir_la_source_exacte_depuis_les_cartes(cx: &mut TestAppContext) {
    let (store, pulls) = setup(cx);
    cx.update(|cx| {
        DraftsStore::global(cx).update(cx, |d, cx| d.set_draft("a", inser_agents::compose::drafts::Draft::text("Mon texte"), cx));
        QuoteDesk::global(cx).update(cx, |d, cx| {
            d.begin_quote("a", "t-beta", Some(7), Some(three_words()), cx);
            d.set_consent("a", true, cx);
            d.confirm("a", cx).unwrap();
            d.begin_pull("a", parse_pull_url(PR_URL).unwrap(), cx);
            d.read_pull("a", cx);
            d.confirm("a", cx).unwrap();
        });
    });
    let before = refs(cx);
    let [quote_id, pull_id] = <[String; 2]>::try_from(before.iter().map(|r| r.id.clone()).collect::<Vec<_>>()).unwrap();
    let (window, composer) = cx.update(open);
    cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
    let reads = *pulls.reads.borrow();
    let preview = cx.update(|cx| outgoing_checked("a", "Mon texte", cx)).unwrap();
    let reads_after_preview = *pulls.reads.borrow();
    cx.update_window(window, |_, w, cx| {
        assert_eq!(w.find(el!("reference-open-{quote_id}")).label(), Some("Open source of Migration"));
        w.click(el!("reference-open-{quote_id}"), cx);
    })
    .unwrap();
    let opened = store.read_with(cx, |s, _| {
        let shown = s.shown_panes();
        shown.get(s.active.min(shown.len().saturating_sub(1))).cloned()
    });
    assert_eq!(opened.as_deref(), Some("t-beta"), "le fil exact, pas l'homonyme t-alpha");
    cx.update_window(window, |_, w, cx| w.click(el!("reference-open-{pull_id}"), cx)).unwrap();
    assert_eq!(cx.opened_url().as_deref(), Some(PR_URL), "l'URL canonique de la PR");
    assert_eq!(*pulls.reads.borrow(), reads_after_preview, "rouvrir ne lit rien");
    assert_eq!(reads_after_preview, reads + 1, "seul l'envoi préparé relit la PR");
    assert_eq!(refs(cx), before, "pièces inchangées");
    cx.read(|cx| assert_eq!(composer.read(cx).task_id(), "a"));
    assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft("a").text), "Mon texte");
    assert_eq!(cx.update(|cx| outgoing_checked("a", "Mon texte", cx)).unwrap(), preview, "aucun historique ajouté");
    assert!(!preview.contains("Merci"), "le reste du fil ne part pas");
    // Le fil cité est supprimé : rien ne s'ouvre, la carte ne change pas.
    store.update(cx, |s, _| {
        s.tasks.shift_remove("t-beta");
        s.panes.retain(|p| p != "t-beta");
    });
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        w.click(el!("reference-open-{quote_id}"), cx);
    })
    .unwrap();
    assert!(store.read_with(cx, |s, _| !s.shown_panes().iter().any(|p| p == "t-beta")), "une source supprimée ne rouvre rien");
    assert_eq!(refs(cx), before);
}

// Sans lecteur de PR (hôte incomplet) : la PR reste un lien seul, annoncé non lu ; rien n'est lu.
#[gpui_kit::test]
fn hote_sans_lecteur_de_pr_lien_seul(cx: &mut TestAppContext) {
    let (_store, _pulls) = setup(cx);
    cx.update(|cx| {
        cx.remove_global::<PullSourceGlobal>();
        assert!(!pull_reader_available(cx));
        QuoteDesk::global(cx).update(cx, |d, cx| {
            d.begin_pull("a", parse_pull_url(PR_URL).unwrap(), cx);
            d.read_pull("a", cx);
            let p = d.picking("a").cloned().unwrap();
            assert!(matches!(p.refusal, Some(ExcerptRefusal::Reference(ReferenceRefusal::Unavailable(_)))));
            d.cancel("a", cx);
            d.begin_pull("a", parse_pull_url(PR_URL).unwrap(), cx);
            d.confirm("a", cx).unwrap();
        });
        assert_eq!(super::outgoing_checked("a", "", cx).unwrap(), format!("Pull request link, not read by Inser: {PR_URL}"));
    });
    let (window, _) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let id = refs_now(cx)[0].id.clone();
        assert_eq!(w.find(el!("reference-link-{id}")).label(), Some("Only the link will be sent. Inser hasn’t read this pull request."));
    })
    .unwrap();
}

// --- Lecteur asynchrone (I32-A04) -------------------------------------------------------------

/// Lecteur asynchrone simulé : chaque lecture attend que le test la termine ; une lecture
/// abandonnée (tâche détruite) se voit à son canal fermé. Aucun `gh`, aucun réseau.
#[derive(Default)]
struct SlowPulls {
    calls: RefCell<Vec<(PullKey, futures::channel::oneshot::Sender<Access<PullSnapshot>>)>>,
    /// Les remotes simulés de chaque dossier ; absent : inconnus (comme un `git` en échec).
    remotes: RefCell<HashMap<String, Vec<(String, String)>>>,
    /// Les dossiers dont les remotes ont été demandés.
    asked: RefCell<Vec<String>>,
}

impl PullSource for SlowPulls {
    fn read(&self, key: &PullKey, cx: &mut App) -> Task<Access<PullSnapshot>> {
        let (tx, rx) = futures::channel::oneshot::channel();
        self.calls.borrow_mut().push((key.clone(), tx));
        cx.background_executor().spawn(async move { rx.await.unwrap_or_else(|_| Access::Unavailable("abandonnée".into())) })
    }

    fn repos_of(&self, folder: &str, _host: &str, _cx: &mut App) -> Task<Option<Vec<(String, String)>>> {
        self.asked.borrow_mut().push(folder.to_string());
        Task::ready(self.remotes.borrow().get(folder).cloned())
    }
}

impl SlowPulls {
    fn started(&self) -> usize {
        self.calls.borrow().len()
    }

    /// La lecture `n` a-t-elle été annulée (sa tâche détruite) ?
    fn cancelled(&self, n: usize) -> bool {
        self.calls.borrow()[n].1.is_canceled()
    }

    /// Termine la lecture `n` comme le lecteur réel le ferait (`pull_access`).
    fn finish(&self, n: usize, read: Result<PullFactsRead, PullReadError>) {
        let (key, tx) = self.calls.borrow_mut().remove(n);
        let _ = tx.send(pull_access(key, read));
        self.calls.borrow_mut().insert(n, (parse_pull_url(PR_URL).unwrap(), futures::channel::oneshot::channel().0));
    }
}

fn gh_read(head: &str) -> Result<PullFactsRead, PullReadError> {
    Ok(PullFactsRead {
        number: 12,
        title: "Cache côté serveur".into(),
        state: "OPEN".into(),
        base: "main".into(),
        head: head.into(),
        url: PR_URL.into(),
    })
}

const HEAD_A: &str = "aaaaaaa1aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn slow_setup(cx: &mut TestAppContext) -> (Entity<AgentsStore>, Rc<SimPulls>, Rc<SlowPulls>) {
    let (store, sim) = setup(cx);
    let slow = Rc::new(SlowPulls::default());
    cx.update(|cx| set_pull_source(cx, slow.clone()));
    (store, sim, slow)
}

// Lecture asynchrone dans la vraie vue : rien n'est bloqué ni ajouté pendant la lecture ; à son
// terme, l'aperçu et la carte montrent titre, état, base et tête lus ; l'envoi qui suit part
// sans relancer `gh` (lecture fraîche) et avec les seules informations approuvées.
#[gpui_kit::test]
fn lecture_asynchrone_puis_carte_lue_en_anglais(cx: &mut TestAppContext) {
    let (store, sim, slow) = slow_setup(cx);
    let (window, composer) = cx.update(open);
    pick(window, &composer, &format!("@{PR_URL}"), 0, cx);
    cx.update_window(window, |_, w, cx| {
        w.click("reference-read-pull", cx);
        w.render_frame(cx);
        assert_eq!(w.find("reference-reading").label(), Some("Reading title, state, base and head…"));
        assert_eq!(w.find("reference-reading").role(), Some(gpui_kit::Role::Status));
        assert!(w.try_find("reference-add").is_none(), "rien à ajouter pendant la lecture");
        assert!(w.try_find("reference-read-pull").is_none());
        // Le compositeur reste utilisable pendant la lecture.
        w.focus(&composer.focus_handle(cx), cx);
        w.input("Vois", cx);
    })
    .unwrap();
    assert_eq!(slow.started(), 1, "une seule lecture lancée");
    assert_eq!(*sim.reads.borrow(), 0, "l'ancienne doublure n'est plus le lecteur");
    assert!(refs(cx).is_empty());
    slow.finish(0, gh_read(HEAD_A));
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("reference-reading").is_none());
        assert!(w.try_find("reference-approved").is_some());
        // Projet local de la PR inconnu : l'accord de transfert est demandé.
        w.click("reference-consent", cx);
        w.render_frame(cx);
        w.click("reference-add", cx);
        w.render_frame(cx);
    })
    .unwrap();
    let added = refs(cx);
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].text, "title: Cache côté serveur\nstate: OPEN\nbase: main");
    let id = added[0].id.clone();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(el!("reference-{id}")).label(), Some("Cache côté serveur, acme/app#12, open, base main, head aaaaaaa"));
        assert!(w.try_find(el!("reference-checking-{id}")).is_none(), "lue à l'instant : rien à vérifier");
        assert!(w.try_find(el!("reference-state-{id}")).is_none());
        w.focus(&composer.focus_handle(cx), cx);
        w.press("enter", cx);
    })
    .unwrap();
    let sent: Vec<String> = store.read_with(cx, |s, _| s.queues["a"].items.iter().map(|m| m.text.clone()).collect());
    assert_eq!(sent.len(), 1);
    assert!(sent[0].ends_with(&format!("Pull request acme/app#12 ({PR_URL}), head {HEAD_A}:\n```\ntitle: Cache côté serveur\nstate: OPEN\nbase: main\n```")), "{}", sent[0]);
    assert!(sent[0].starts_with("Vois"));
    assert_eq!(slow.started(), 1, "l'envoi prend la lecture fraîche, sans relancer gh");
}

// La carte en français ; une lecture refusée est lisible dans les deux langues et laisse
// joindre le lien seul, qui part sans rien lire.
#[gpui_kit::test]
fn refus_lisibles_et_lien_seul_en_francais(cx: &mut TestAppContext) {
    let (store, _sim, slow) = slow_setup(cx);
    let cases = [
        (PullReadError::NotLoggedIn, "gh n’est pas connecté : lance gh auth login, puis relis", "gh isn’t signed in: run gh auth login, then read again"),
        (PullReadError::NotFound, "pull request introuvable, ou privée pour ce compte gh", "pull request not found, or private for this gh account"),
        (PullReadError::TimedOut { secs: 10 }, "GitHub n’a pas répondu en 10 s", "GitHub did not respond within 10 s"),
        (
            PullReadError::Refused { field: "owner" },
            "propriétaire de pull request refusé : seuls les lettres, chiffres, « . », « _ » et « - » sont permis, sans « - » au début",
            "refused pull request owner: only letters, digits, “.”, “_” and “-” are allowed, without a leading “-”",
        ),
    ];
    for (n, (error, fr, en)) in cases.into_iter().enumerate() {
        cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| {
            d.begin_pull("a", parse_pull_url(PR_URL).unwrap(), cx);
            d.read_pull("a", cx);
        }));
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || slow.finish(n, Err(error.clone())));
        cx.run_until_parked();
        let p = cx.update(|cx| QuoteDesk::global(cx).read(cx).picking("a").cloned().unwrap());
        assert!(!p.reading);
        let Some(ExcerptRefusal::Reference(refusal)) = p.refusal else { panic!("refus attendu : {:?}", p.refusal) };
        assert_eq!(refusal, ReferenceRefusal::Unavailable(fr.into()));
        inser_core::i18n::with_language(inser_core::i18n::Language::English, || assert_eq!(error.message(), en));
    }
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        let (window, composer) = cx.update(open);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(
                w.find("reference-refusal").label(),
                Some("Cette source ne peut pas être vérifiée pour l’instant (propriétaire de pull request refusé : seuls les lettres, chiffres, « . », « _ » et « - » sont permis, sans « - » au début). Rien n’est parti.")
            );
            assert!(w.try_find("reference-read-pull").is_some(), "relire reste possible");
            // Le lien seul, annoncé non lu, peut être joint.
            w.click("reference-add", cx);
            w.render_frame(cx);
            let id = refs_now(cx)[0].id.clone();
            assert_eq!(w.find(el!("reference-link-{id}")).label(), Some("Seul le lien partira. Inser n’a pas lu cette pull request."));
            assert_eq!(w.find(el!("reference-{id}")).label(), Some("acme/app#12, lien seul, non lu"));
            w.focus(&composer.focus_handle(cx), cx);
            w.press("enter", cx);
        })
        .unwrap();
    });
    let sent: Vec<String> = store.read_with(cx, |s, _| s.queues["a"].items.iter().map(|m| m.text.clone()).collect());
    assert_eq!(sent, [format!("Pull request link, not read by Inser: {PR_URL}")]);
    assert_eq!(slow.started(), 4, "rien n'est lu à l'envoi d'un lien seul");
    // La carte d'une PR lue, en français.
    cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| {
        d.begin_pull("a", parse_pull_url(PR_URL).unwrap(), cx);
        d.read_pull("a", cx);
    }));
    slow.finish(4, gh_read(HEAD_A));
    cx.run_until_parked();
    cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| {
        d.set_consent("a", true, cx);
        d.confirm("a", cx).unwrap();
    }));
    let id = refs(cx)[0].id.clone();
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        let (window, _) = cx.update(open);
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find(el!("reference-{id}")).label(), Some("Cache côté serveur, acme/app#12, ouverte, base main, tête aaaaaaa"));
        })
        .unwrap();
    });
}

// Annulation : la lecture du panneau s'arrête si le choix est annulé, remplacé ou si le
// brouillon part ; la vérification d'une carte s'arrête si la référence est retirée. Un
// résultat tardif ne change rien.
#[gpui_kit::test]
fn annulation_choix_annule_remplace_brouillon_envoye_reference_retiree(cx: &mut TestAppContext) {
    let (store, _sim, slow) = slow_setup(cx);
    let key = parse_pull_url(PR_URL).unwrap();
    let begin_and_read = |cx: &mut TestAppContext| {
        cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| {
            d.begin_pull("a", parse_pull_url(PR_URL).unwrap(), cx);
            d.read_pull("a", cx);
        }))
    };
    // Choix annulé.
    begin_and_read(cx);
    cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| d.cancel("a", cx)));
    cx.run_until_parked();
    assert!(slow.cancelled(0), "annulé avec le choix");
    // Choix remplacé : l'ancienne lecture est annulée, son résultat tardif ignoré.
    begin_and_read(cx);
    cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| d.begin_quote("a", "t-beta", Some(7), None, cx)));
    cx.run_until_parked();
    assert!(slow.cancelled(1), "annulé par un nouveau choix");
    slow.finish(1, gh_read(HEAD_A));
    cx.run_until_parked();
    let p = cx.update(|cx| QuoteDesk::global(cx).read(cx).picking("a").cloned().unwrap());
    assert_eq!(p.pick, Pick::Thread { task: "t-beta".into(), seq: Some(7), range: None }, "le résultat tardif ne touche pas au nouveau choix");
    // Brouillon envoyé pendant la lecture : elle est annulée, le choix peut relire.
    begin_and_read(cx);
    let (window, composer) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.input("Texte seul", cx);
        w.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(store.read_with(cx, |s, _| s.queues["a"].items.len()), 1);
    assert!(slow.cancelled(2), "annulé à l'envoi du brouillon");
    assert!(!cx.update(|cx| QuoteDesk::global(cx).read(cx).picking("a").unwrap().reading));
    // Référence lue puis retirée pendant sa revérification.
    begin_and_read(cx);
    slow.finish(3, gh_read(HEAD_A));
    cx.run_until_parked();
    cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| {
        d.set_consent("a", true, cx);
        d.confirm("a", cx).unwrap();
        // La lecture de l'ajout n'est plus fraîche : la carte se revérifie.
        d.pull_fresh = Duration::ZERO;
        d.refresh_checks("a", cx);
        d.pull_fresh = PULL_FRESH;
    }));
    assert_eq!(slow.started(), 5, "une revérification lancée");
    let id = refs(cx)[0].id.clone();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert_eq!(w.find(el!("reference-checking-{id}")).label(), Some("Checking this pull request… It will be sent once checked."));
        assert!(w.try_find(el!("reference-state-{id}")).is_none(), "pas encore d'état");
        assert!(QuoteDesk::global(cx).read(cx).pull_checking("a", &key));
        w.click(el!("reference-remove-{id}"), cx);
        w.render_frame(cx);
    })
    .unwrap();
    cx.run_until_parked();
    assert!(refs(cx).is_empty());
    assert!(slow.cancelled(4), "annulée avec la référence retirée");
}

// Envoi pendant la revérification : refusé avec un motif lisible, rien ne part ; une fois la
// lecture terminée, la tête changée est signalée, sinon l'envoi part. Aucun `gh` sans demande.
#[gpui_kit::test]
fn envoi_attend_la_verification_puis_tete_changee(cx: &mut TestAppContext) {
    let (store, _sim, slow) = slow_setup(cx);
    cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| {
        d.begin_pull("a", parse_pull_url(PR_URL).unwrap(), cx);
        d.read_pull("a", cx);
    }));
    slow.finish(0, gh_read(HEAD_A));
    cx.run_until_parked();
    cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| {
        d.set_consent("a", true, cx);
        d.confirm("a", cx).unwrap();
        d.pull_fresh = Duration::ZERO;
    }));
    let id = refs(cx)[0].id.clone();
    let refused = cx.update(|cx| outgoing_checked("a", "Envoie", cx));
    assert_eq!(
        refused,
        Err(ExcerptRefusal::Reference(ReferenceRefusal::Unavailable("the pull request is being checked, send again in a moment".into())))
    );
    assert_eq!(slow.started(), 2, "le refus lance la vérification");
    cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, _| d.pull_fresh = PULL_FRESH));
    slow.finish(1, gh_read("bbbbbbb2bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
    cx.run_until_parked();
    assert_eq!(
        cx.update(|cx| QuoteDesk::global(cx).read(cx).check_of("a", &id).cloned()),
        Some(Err(ReferenceRefusal::Stale(Staleness::Changed))),
        "la tête a changé : signalée ancienne"
    );
    assert_eq!(cx.update(|cx| outgoing_checked("a", "Envoie", cx)), Err(ExcerptRefusal::Reference(ReferenceRefusal::Stale(Staleness::Changed))));
    assert_eq!(slow.started(), 2, "lecture fraîche : rien de relancé");
    assert!(store.read_with(cx, |s, _| s.queues.get("a").is_none_or(|q| q.items.is_empty())), "rien n'est parti");
}

// L'installation du lecteur réel est refusée sous harness simulé (et sans `Core`) : rien n'est
// installé, la PR reste un lien seul. Aucun `gh` n'est lancé.
#[gpui_kit::test]
fn installation_refusee_sous_harness_simule_ou_sans_core(cx: &mut TestAppContext) {
    let (_store, _sim) = setup(cx);
    cx.update(|cx| {
        cx.remove_global::<PullSourceGlobal>();
        let refused = install_pull_source(cx).unwrap_err();
        let expected = if std::env::var("INSER_HARNESS").as_deref() == Ok("mock") {
            "Pull requests are never read from GitHub on the simulated harness."
        } else {
            "Pull request reader unavailable: the backend isn’t started."
        };
        assert_eq!(refused, expected);
        assert!(!pull_reader_available(cx), "rien n'est installé");
    });
}

// --- I32-A05 : carte d'accord étroite, PR du dépôt du projet -------------------------------------

/// Le compositeur dans une fenêtre étroite (le panneau de session ouvert à côté).
fn open_narrow(cx: &mut App) -> (AnyWindowHandle, Entity<Composer>) {
    use gpui_kit::{Bounds, WindowBounds, WindowOptions, size};
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(gpui_kit::px(340.0), gpui_kit::px(900.0)) })),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| Composer::new("a", w, cx))).unwrap()
}

fn read_pick(slow: &SlowPulls, n: usize, cx: &mut TestAppContext) {
    cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| {
        d.begin_pull("a", parse_pull_url(PR_URL).unwrap(), cx);
        d.read_pull("a", cx);
    }));
    slow.finish(n, gh_read(HEAD_A));
    cx.run_until_parked();
}

/// `inner` est-il entièrement dans `outer` ?
fn inside(inner: gpui_kit::Bounds<gpui_kit::Pixels>, outer: gpui_kit::Bounds<gpui_kit::Pixels>) -> bool {
    inner.origin.x >= outer.origin.x
        && inner.origin.y >= outer.origin.y
        && inner.origin.x + inner.size.width <= outer.origin.x + outer.size.width
        && inner.origin.y + inner.size.height <= outer.origin.y + outer.size.height
}

// N2 (GH3) : dans une carte étroite, l'avertissement revient à la ligne dans la largeur de la
// carte et « Autoriser le transfert » reste dans la carte, cliquable, en anglais et en français ;
// « Transfert autorisé » aussi.
#[gpui_kit::test]
fn carte_etroite_accord_reste_dans_la_carte_et_cliquable(cx: &mut TestAppContext) {
    let (_store, _sim, slow) = slow_setup(cx);
    for (n, lang) in [inser_core::i18n::Language::English, inser_core::i18n::Language::French].into_iter().enumerate() {
        read_pick(&slow, n, cx);
        inser_core::i18n::with_language(lang, || {
            let (window, _) = cx.update(open_narrow);
            cx.update_window(window, |_, w, cx| {
                w.render_frame(cx);
                for _ in 0..2 {
                    let panel = w.find("reference-panel").bounds();
                    let warning = w.find("reference-consent-needed").bounds();
                    let button = w.find("reference-consent").bounds();
                    assert!(inside(warning, panel), "avertissement hors de la carte : {warning:?} dans {panel:?}");
                    assert!(inside(button, panel), "bouton d'accord hors de la carte : {button:?} dans {panel:?}");
                    // Le texte est replié sur plusieurs lignes, pas coupé ni débordant.
                    assert!(warning.size.height > button.size.height, "avertissement non replié : {warning:?}");
                    w.click("reference-consent", cx);
                    w.render_frame(cx);
                }
                // Deux clics : autorisé puis retiré ; le clic agit bien sur le bouton.
                assert!(!QuoteDesk::global(cx).read(cx).picking("a").unwrap().consent);
                w.click("reference-consent", cx);
                w.render_frame(cx);
                assert!(QuoteDesk::global(cx).read(cx).picking("a").unwrap().consent);
                let label = w.find("reference-consent").label().map(str::to_string);
                let expected = if n == 0 { "Withdraw transfer permission" } else { "Retirer l’autorisation de transfert" };
                assert_eq!(label.as_deref(), Some(expected));
                assert!(inside(w.find("reference-consent").bounds(), w.find("reference-panel").bounds()), "« Transfert autorisé » hors de la carte");
            })
            .unwrap();
        });
        cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| d.cancel("a", cx)));
    }
}

// N3 (GH3) : une PR du dépôt dont un remote du projet du brouillon est le dépôt (casse
// indifférente) ne demande aucun accord, à l'ajout comme à l'envoi et à la revérification ;
// un autre dépôt, des remotes inconnus ou un brouillon sans projet gardent l'accord exigé.
#[gpui_kit::test]
fn pr_du_depot_du_projet_sans_accord_sinon_accord_exige(cx: &mut TestAppContext) {
    let (store, _sim, slow) = slow_setup(cx);
    // Le dépôt du projet du brouillon (« a », dans /p/alpha) : celui de la PR.
    slow.remotes.borrow_mut().insert("/p/alpha".into(), vec![("ACME".into(), "App".into())]);
    read_pick(&slow, 0, cx);
    assert_eq!(slow.asked.borrow().as_slice(), ["/p/alpha"], "remotes du projet du brouillon lus");
    let (window, composer) = cx.update(open);
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("reference-consent-needed").is_none(), "PR du dépôt du projet : aucun accord");
        assert!(w.try_find("reference-consent").is_none());
        w.click("reference-add", cx);
        w.render_frame(cx);
    })
    .unwrap();
    let added = refs(cx);
    assert_eq!(added.len(), 1);
    assert!(added[0].consent.is_none(), "aucun accord enregistré");
    assert_eq!(added[0].project.as_deref(), Some(folder_key("/p/alpha").as_str()));
    // Revérification (lecture non fraîche) : la PR reste attribuée au projet.
    cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| {
        d.pull_fresh = Duration::ZERO;
        d.refresh_checks("a", cx);
        d.pull_fresh = PULL_FRESH;
    }));
    slow.finish(1, gh_read(HEAD_A));
    cx.run_until_parked();
    let id = added[0].id.clone();
    assert_eq!(cx.update(|cx| QuoteDesk::global(cx).read(cx).check_of("a", &id).cloned()), Some(Ok(())));
    cx.update_window(window, |_, w, cx| {
        w.focus(&composer.focus_handle(cx), cx);
        w.render_frame(cx);
        w.press("enter", cx);
    })
    .unwrap();
    assert_eq!(store.read_with(cx, |s, _| s.queues["a"].items.len()), 1, "part sans accord");

    // Remotes d'un autre dépôt, ou inconnus : l'accord reste exigé et l'ajout sans lui refusé.
    for (n, remotes) in [(2, Some(vec![("acme".to_string(), "other".to_string())])), (3, None)] {
        match remotes {
            Some(r) => slow.remotes.borrow_mut().insert("/p/alpha".into(), r),
            None => slow.remotes.borrow_mut().remove("/p/alpha"),
        };
        read_pick(&slow, n, cx);
        let refused = cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| d.confirm("a", cx)));
        assert!(
            matches!(refused, Err(ExcerptRefusal::Reference(ReferenceRefusal::NeedsConsent { .. }))),
            "accord exigé ({n}) : {refused:?}"
        );
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(w.try_find("reference-consent").is_some(), "bouton d'accord montré ({n})");
        })
        .unwrap();
        cx.update(|cx| QuoteDesk::global(cx).update(cx, |d, cx| d.cancel("a", cx)));
    }
}

// Les remotes de lecture GitHub d'une sortie de `git remote -v`, sans les adresses de push,
// d'autres hôtes ni les lignes illisibles.
#[test]
fn remotes_de_lecture_github() {
    let text = "origin\tgit@github.com:Acme/App.git (fetch)\norigin\tgit@github.com:Acme/App.git (push)\n\
                upstream\thttps://github.com/acme/app (fetch)\nmiroir\thttps://gitlab.com/acme/app.git (fetch)\n\
                pousse\thttps://github.com/evil/repo.git (push)\nbizarre ligne\n";
    assert_eq!(fetch_remotes(text, "github.com"), [("Acme".to_string(), "App".to_string())]);
    assert!(fetch_remotes("", "github.com").is_empty());
    let text = format!("{text}lab\tssh://git@gitlab.exemple.org:2222/equipe/outils/app.git (fetch)\n");
    assert_eq!(fetch_remotes(&text, "gitlab.exemple.org"), [("equipe/outils".to_string(), "app".to_string())]);
    assert_eq!(fetch_remotes(&text, "gitlab.com"), [("acme".to_string(), "app".to_string())]);
}
