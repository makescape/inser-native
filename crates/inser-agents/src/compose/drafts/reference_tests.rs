//! T040 et T041 (US08) : références consultables dans le brouillon. Fils homonymes de deux
//! projets, citation partielle, PR par URL puis enrichie après lecture autorisée, accord de
//! transfert, source archivée, privée ou disparue, PR dont la tête change, retrait, relance,
//! deux fenêtres, ancien client et refus d'écriture. Les sources sont lues par un simulateur
//! déterministe : aucune requête, aucun dépôt ni compte réel.

use std::cell::RefCell;
use std::collections::HashMap;

use super::*;
use crate::compose::excerpts::{Capture, DraftScope, ExcerptRefusal, Origin, Piece, Saved};
use crate::compose::references::{
    Access, MessageSnapshot, PullFacts, PullKey, PullSnapshot, Reference, ReferenceRefusal, SourceReader, SourceTarget,
    Staleness, parse_pull_url, pull_link, pull_reference, quote, source_target,
};
use crate::compose::storage::set_local_store;
use gpui_kit::TestAppContext;
use serde_json::json;

/// Simulateur déterministe des sources : chaque lecture est comptée par clé.
#[derive(Default)]
struct Sim {
    messages: HashMap<(String, i64), Access<MessageSnapshot>>,
    pulls: HashMap<PullKey, Access<PullSnapshot>>,
    reads: RefCell<Vec<String>>,
}

impl SourceReader for Sim {
    fn message(&self, task: &str, seq: i64) -> Access<MessageSnapshot> {
        self.reads.borrow_mut().push(format!("message:{task}:{seq}"));
        self.messages.get(&(task.to_string(), seq)).cloned().unwrap_or(Access::Missing)
    }

    fn pull(&self, key: &PullKey) -> Access<PullSnapshot> {
        self.reads.borrow_mut().push(format!("pull:{}", key.label()));
        self.pulls.get(key).cloned().unwrap_or(Access::Missing)
    }
}

impl Sim {
    fn reads(&self) -> Vec<String> {
        std::mem::take(&mut *self.reads.borrow_mut())
    }
}

const ALPHA: &str = "/p/alpha";
const BETA: &str = "/p/beta";
/// Le message Markdown cité : seuls trois mots partent.
const DECISION: &str = "## Décision\n\nOn **garde le cache** côté serveur. Le jeton `ghp_abcdefghijklmnopqrstuvwxyz0123456789` reste privé.";
const THREE_WORDS: &str = "garde le cache";

fn message(task: &str, project: &str, text: &str) -> MessageSnapshot {
    MessageSnapshot {
        task: task.into(),
        seq: 7,
        project: Some(project.into()),
        place: project.rsplit('/').next().unwrap().into(),
        origin: project.into(),
        title: "Migration".into(),
        author: "assistant".into(),
        text: text.into(),
        archived: false,
    }
}

fn pr_key() -> PullKey {
    parse_pull_url("https://github.com/acme/app/pull/12").unwrap()
}

fn pr(head: &str) -> PullSnapshot {
    PullSnapshot {
        key: pr_key(),
        project: Some(ALPHA.into()),
        facts: PullFacts { title: "Cache côté serveur".into(), state: "OPEN".into(), base: Some("main".into()), head: head.into() },
    }
}

fn three_words() -> std::ops::Range<usize> {
    let at = DECISION.find(THREE_WORDS).unwrap();
    at..at + THREE_WORDS.len()
}

/// Deux fils « Migration » dans deux projets ; la PR acme/app#12 du projet alpha.
fn sim() -> Sim {
    let mut s = Sim::default();
    s.messages.insert(("t-alpha".into(), 7), Access::Readable(message("t-alpha", ALPHA, "Autre décision du même titre.")));
    s.messages.insert(("t-beta".into(), 7), Access::Readable(message("t-beta", BETA, DECISION)));
    s.pulls.insert(pr_key(), Access::Readable(pr("aaaaaaa1")));
    s
}

fn setup(cx: &mut TestAppContext) -> (Entity<DraftsStore>, LocalStore) {
    let store = LocalStore::memory();
    let drafts = cx.update(|cx| {
        set_local_store(cx, store.clone());
        DraftsStore::global(cx)
    });
    drafts.update(cx, |d, _| d.save_delay = Duration::ZERO);
    (drafts, store)
}

fn restart(cx: &mut TestAppContext, drafts: &Entity<DraftsStore>) {
    drafts.update(cx, |d, cx| {
        d.reset(cx);
        d.load(cx);
    });
}

fn scope() -> DraftScope {
    DraftScope { profile: "kernel".into(), task: "a".into() }
}

fn snapshot(s: &Sim, task: &str) -> MessageSnapshot {
    match s.message(task, 7) {
        Access::Readable(m) => m,
        other => panic!("{other:?}"),
    }
}

fn pull_snapshot(s: &Sim) -> PullSnapshot {
    match s.pull(&pr_key()) {
        Access::Readable(p) => p,
        other => panic!("{other:?}"),
    }
}

fn references(drafts: &Entity<DraftsStore>, cx: &mut TestAppContext) -> Vec<Reference> {
    drafts.read_with(cx, |d, _| d.excerpt_set("a").map(|s| s.references().cloned().collect()).unwrap_or_default())
}

fn send(drafts: &Entity<DraftsStore>, cx: &mut TestAppContext, sim: &Sim, text: &str) -> Result<String, ExcerptRefusal> {
    drafts.update(cx, |d, cx| d.outgoing_checked("a", "kernel", text, Some(ALPHA), sim, cx))
}

// AC-08.1 : deux fils homonymes, trois mots du second, une PR par URL puis lue avec accord ;
// chaque pièce désigne sa source exacte ; seuls le passage et les informations approuvées partent.
#[gpui_kit::test]
fn homonymes_citation_partielle_et_pr_par_url(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let s = sim();
    let beta = snapshot(&s, "t-beta");
    assert_eq!(beta.title, snapshot(&s, "t-alpha").title, "titres identiques");
    let cited = quote(&beta, Some(three_words()), "kernel", Some(ALPHA), true).unwrap();
    assert_eq!(cited.text, THREE_WORDS);
    let link = pull_link(pr_key(), "kernel");
    let approved = pull_reference(&pull_snapshot(&s), "kernel", Some(ALPHA), false).unwrap();
    s.reads();
    let (q, l, p) = drafts.update(cx, |d, cx| {
        let q = d.add_reference(&scope(), 0, cited, Some(ALPHA), &s, cx).unwrap();
        let l = d.add_reference(&scope(), 1, link, Some(ALPHA), &s, cx).unwrap();
        let p = d.add_reference(&scope(), 2, approved, Some(ALPHA), &s, cx).unwrap();
        (q, l, p)
    });
    assert_eq!((&q.1, &l.1, &p.1), (&Saved::Kept, &Saved::Kept, &Saved::Kept));
    // Validé à l'ajout : le message cité et la PR lue, rien d'autre ; un lien seul ne lit rien.
    assert_eq!(s.reads(), ["message:t-beta:7", "pull:acme/app#12"]);
    let refs = references(&drafts, cx);
    assert_eq!(source_target(&refs[0]), SourceTarget::Thread { task: "t-beta".into(), seq: 7 }, "le second fil, pas son homonyme");
    assert_eq!(source_target(&refs[1]), SourceTarget::Url("https://github.com/acme/app/pull/12".into()));
    assert_eq!(source_target(&refs[2]), SourceTarget::Url("https://github.com/acme/app/pull/12".into()));
    let sent = send(&drafts, cx, &s, "Vois ces sources").unwrap();
    assert_eq!(
        sent,
        "Vois ces sources\n\n\
         Quote from thread \"Migration\" (beta), thread t-beta, message 7 by assistant:\n```\ngarde le cache\n```\n\n\
         Pull request link, not read by Inser: https://github.com/acme/app/pull/12\n\n\
         Pull request acme/app#12 (https://github.com/acme/app/pull/12), head aaaaaaa1:\n```\ntitle: Cache côté serveur\nstate: OPEN\nbase: main\n```"
    );
    for absent in ["Décision", "serveur. Le", "ghp_", "Autre décision"] {
        assert!(!sent.contains(absent), "{absent} ne doit pas partir");
    }
    // Revalidé à l'envoi : les deux mêmes lectures, aucune lecture étendue.
    assert_eq!(s.reads(), ["message:t-beta:7", "pull:acme/app#12"]);
    let raw = serde_json::to_string(&store.all(StoreName::Drafts).unwrap()).unwrap();
    assert!(!raw.contains("ghp_") && !raw.contains("Décision"), "seul le passage choisi est gardé");
}

// AC-08.2 : source d'un autre projet ou archivée, accord demandé ; source privée bloquée ; un
// retrait de droit entre l'ajout et l'envoi exclut la copie gardée ; un changement d'origine
// invalide l'accord.
#[gpui_kit::test]
fn interprojet_archivee_privee_et_droit_retire(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let mut s = sim();
    let beta = snapshot(&s, "t-beta");
    assert_eq!(
        quote(&beta, Some(three_words()), "kernel", Some(ALPHA), false),
        Err(ReferenceRefusal::NeedsConsent { from: Some(BETA.into()), to: Some(ALPHA.into()), archived: false })
    );
    let mut archived = snapshot(&s, "t-alpha");
    archived.archived = true;
    assert!(matches!(
        quote(&archived, None, "kernel", Some(ALPHA), false),
        Err(ReferenceRefusal::NeedsConsent { archived: true, .. })
    ));
    // Un accord donné hors du choix (référence forgée sans accord) est refusé à l'ajout.
    let mut forged = quote(&beta, Some(three_words()), "kernel", Some(ALPHA), true).unwrap();
    forged.consent = None;
    s.reads();
    drafts.update(cx, |d, cx| {
        assert!(matches!(
            d.add_reference(&scope(), 0, forged, Some(ALPHA), &s, cx),
            Err(ExcerptRefusal::Reference(ReferenceRefusal::NeedsConsent { .. }))
        ));
    });
    // PR devenue privée : bloquée, aucune autre lecture.
    s.pulls.insert(pr_key(), Access::Private);
    assert_eq!(s.pull(&pr_key()), Access::Private);
    let approved = pull_reference(&pr("aaaaaaa1"), "kernel", Some(ALPHA), false).unwrap();
    drafts.update(cx, |d, cx| {
        assert_eq!(
            d.add_reference(&scope(), 0, approved.clone(), Some(ALPHA), &s, cx),
            Err(ExcerptRefusal::Reference(ReferenceRefusal::Private))
        );
        assert_eq!(d.excerpts_version("a"), 0);
    });
    assert_eq!(s.reads(), ["message:t-beta:7", "pull:acme/app#12", "pull:acme/app#12"]);
    assert!(!store.has(StoreName::Drafts, "a#extraits"), "rien n'est gardé");
    // Accord donné, puis la PR devient privée entre l'ajout et l'envoi : la copie gardée ne part pas.
    s.pulls.insert(pr_key(), Access::Readable(pr("aaaaaaa1")));
    let cited = quote(&beta, Some(three_words()), "kernel", Some(ALPHA), true).unwrap();
    drafts.update(cx, |d, cx| {
        d.add_reference(&scope(), 0, cited, Some(ALPHA), &s, cx).unwrap();
        d.add_reference(&scope(), 1, approved, Some(ALPHA), &s, cx).unwrap();
    });
    s.pulls.insert(pr_key(), Access::Private);
    assert_eq!(send(&drafts, cx, &s, "x"), Err(ExcerptRefusal::Reference(ReferenceRefusal::Private)));
    s.pulls.insert(pr_key(), Access::Unavailable("hors ligne".into()));
    assert_eq!(send(&drafts, cx, &s, "x"), Err(ExcerptRefusal::Reference(ReferenceRefusal::Unavailable("hors ligne".into()))));
    s.pulls.insert(pr_key(), Access::Readable(pr("aaaaaaa1")));
    // Le fil cité change de dossier : l'accord ne vaut plus.
    let mut moved = message("t-beta", "/p/beta-2", DECISION);
    moved.place = "beta".into();
    s.messages.insert(("t-beta".into(), 7), Access::Readable(moved));
    assert!(matches!(send(&drafts, cx, &s, "x"), Err(ExcerptRefusal::Reference(ReferenceRefusal::NeedsConsent { .. }))));
    // Le brouillon cible change de projet : l'accord ne vaut plus non plus.
    s.messages.insert(("t-beta".into(), 7), Access::Readable(message("t-beta", BETA, DECISION)));
    assert!(send(&drafts, cx, &s, "x").is_ok());
    assert!(matches!(
        drafts.update(cx, |d, cx| d.outgoing_checked("a", "kernel", "x", Some("/p/gamma"), &s, cx)),
        Err(ExcerptRefusal::Reference(ReferenceRefusal::NeedsConsent { .. }))
    ));
}

// AC-08.3 : la PR change de tête, le message disparaît ; au retour, les deux références sont
// signalées anciennes, l'une est remplacée à sa place, l'autre retirée, le texte reste.
#[gpui_kit::test]
fn tete_changee_message_disparu_remplacer_ou_retirer(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let mut s = sim();
    let cited = quote(&snapshot(&s, "t-beta"), Some(three_words()), "kernel", Some(ALPHA), true).unwrap();
    let approved = pull_reference(&pull_snapshot(&s), "kernel", Some(ALPHA), false).unwrap();
    let (q, p) = drafts.update(cx, |d, cx| {
        d.set_draft("a", Draft::text("Mon texte à garder"), cx);
        assert!(d.flush("a", cx));
        let q = d.add_reference(&scope(), 0, cited, Some(ALPHA), &s, cx).unwrap().0;
        let p = d.add_reference(&scope(), 1, approved, Some(ALPHA), &s, cx).unwrap().0;
        (q, p)
    });
    s.pulls.insert(pr_key(), Access::Readable(pr("bbbbbbb2")));
    s.messages.remove(&("t-beta".to_string(), 7));
    restart(cx, &drafts);
    let checks = drafts.read_with(cx, |d, _| d.reference_checks("a", "kernel", Some(ALPHA), &s));
    assert_eq!(
        checks,
        vec![(q.clone(), Err(ReferenceRefusal::Stale(Staleness::Gone))), (p.clone(), Err(ReferenceRefusal::Stale(Staleness::Changed)))]
    );
    assert_eq!(send(&drafts, cx, &s, "Mon texte à garder"), Err(ExcerptRefusal::Reference(ReferenceRefusal::Stale(Staleness::Gone))));
    // Remplacer la PR par sa nouvelle tête : même pièce, même place ; un aperçu ancien est refusé.
    let fresh = pull_reference(&pull_snapshot(&s), "kernel", Some(ALPHA), false).unwrap();
    drafts.update(cx, |d, cx| {
        assert_eq!(
            d.replace_reference(&scope(), 1, &p, fresh.clone(), Some(ALPHA), &s, cx),
            Err(ExcerptRefusal::StaleVersion { seen: 1, current: 2 })
        );
        assert_eq!(d.replace_reference(&scope(), 2, &p, fresh, Some(ALPHA), &s, cx), Ok(Saved::Kept));
        assert_eq!(d.remove_excerpt(&scope(), 3, &q, cx), Ok(Saved::Kept));
    });
    let refs = references(&drafts, cx);
    assert_eq!(refs.len(), 1);
    assert_eq!((refs[0].id.as_str(), refs[0].version.as_deref()), (p.as_str(), Some("bbbbbbb2")));
    assert_eq!(drafts.read_with(cx, |d, _| d.draft("a").text), "Mon texte à garder", "le reste du texte est conservé");
    let sent = send(&drafts, cx, &s, "Mon texte à garder").unwrap();
    assert!(sent.starts_with("Mon texte à garder\n\nPull request acme/app#12") && sent.contains("head bbbbbbb2"), "{sent}");
    assert!(!sent.contains(THREE_WORDS) && !sent.contains("aaaaaaa1"));
    restart(cx, &drafts);
    assert_eq!(references(&drafts, cx).len(), 1, "le retrait survit à la relance");
    assert!(!serde_json::to_string(&store.all(StoreName::Drafts).unwrap()).unwrap().contains(THREE_WORDS));
}

// SC-008 : trois pièces de types différents (extrait, citation, PR) se rouvrent après relance
// sur leurs sources exactes ; un retrait avant envoi exclut intégralement le contenu concerné.
#[gpui_kit::test]
fn trois_types_rouverts_et_retrait_exclut_tout(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let s = sim();
    let capture = Capture {
        origin: Origin::File { machine: "local".into(), root: Some(ALPHA.into()), path: "src/cache.rs".into(), unsaved: false },
        first_line: 3,
        last_line: 4,
        columns: None,
        text: "let ttl = 30;\nlet cap = 64;".into(),
    };
    let cited = quote(&snapshot(&s, "t-beta"), Some(three_words()), "kernel", Some(ALPHA), true).unwrap();
    let approved = pull_reference(&pull_snapshot(&s), "kernel", Some(ALPHA), false).unwrap();
    let ids = drafts.update(cx, |d, cx| {
        let e = d.add_excerpt(&scope(), 0, capture, None, cx).unwrap().0;
        let q = d.add_reference(&scope(), 1, cited, Some(ALPHA), &s, cx).unwrap().0;
        let p = d.add_reference(&scope(), 2, approved, Some(ALPHA), &s, cx).unwrap().0;
        [e, q, p]
    });
    let before = send(&drafts, cx, &s, "").unwrap();
    restart(cx, &drafts);
    let pieces = drafts.read_with(cx, |d, _| d.excerpt_set("a").unwrap().pieces.clone());
    assert_eq!(pieces.iter().map(|p| p.id().unwrap().to_string()).collect::<Vec<_>>(), ids, "ordre durable");
    assert!(matches!(&pieces[0], Piece::Excerpt(e) if matches!(&e.origin, Origin::File { path, .. } if path == "src/cache.rs") && e.first_line == 3));
    let refs = references(&drafts, cx);
    assert_eq!(source_target(&refs[0]), SourceTarget::Thread { task: "t-beta".into(), seq: 7 });
    assert_eq!(source_target(&refs[1]), SourceTarget::Url("https://github.com/acme/app/pull/12".into()));
    assert_eq!(send(&drafts, cx, &s, "").unwrap(), before, "rouvertes à l'identique");
    // Retrait de la citation avant envoi : ni son texte ni sa provenance ne partent ni ne restent.
    drafts.update(cx, |d, cx| d.remove_excerpt(&scope(), 3, &ids[1], cx)).unwrap();
    let sent = send(&drafts, cx, &s, "").unwrap();
    for gone in [THREE_WORDS, "t-beta", "Quote from thread"] {
        assert!(!sent.contains(gone), "{gone}");
    }
    assert!(sent.contains("let ttl = 30;") && sent.contains("head aaaaaaa1"));
    let raw = serde_json::to_string(&store.all(StoreName::Drafts).unwrap()).unwrap();
    assert!(!raw.contains(THREE_WORDS) && !raw.contains("t-beta"));
}

// Deux fenêtres : un aperçu vu à une version ancienne ne peut ni ajouter ni remplacer ; aucun
// double effet. Le profil de la référence doit être celui du brouillon et de l'envoi.
#[gpui_kit::test]
fn deux_fenetres_profil_et_tache(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let s = sim();
    let cited = quote(&snapshot(&s, "t-beta"), Some(three_words()), "kernel", Some(ALPHA), true).unwrap();
    drafts.update(cx, |d, cx| {
        d.add_reference(&scope(), 0, cited.clone(), Some(ALPHA), &s, cx).unwrap();
        // La seconde fenêtre avait vu la version 0.
        assert_eq!(
            d.add_reference(&scope(), 0, cited.clone(), Some(ALPHA), &s, cx),
            Err(ExcerptRefusal::StaleVersion { seen: 0, current: 1 })
        );
        let bash = DraftScope { profile: "bash".into(), task: "a".into() };
        assert!(matches!(
            d.add_reference(&bash, 1, cited.clone(), Some(ALPHA), &s, cx),
            Err(ExcerptRefusal::OtherProfile { .. })
        ));
        let other = quote(&snapshot(&s, "t-beta"), Some(three_words()), "bash", Some(ALPHA), true).unwrap();
        assert_eq!(
            d.add_reference(&scope(), 1, other, Some(ALPHA), &s, cx),
            Err(ExcerptRefusal::Reference(ReferenceRefusal::OtherProfile { expected: "kernel".into(), found: "bash".into() }))
        );
        assert!(matches!(d.outgoing_checked("a", "bash", "x", Some(ALPHA), &s, cx), Err(ExcerptRefusal::OtherProfile { .. })));
    });
    assert_eq!(references(&drafts, cx).len(), 1);
    assert_eq!(store.puts().iter().filter(|(_, k)| k == "a#extraits").count(), 1, "une seule écriture");
}

// Lecture compatible : l'envoi non vérifié (ancien chemin) refuse une référence ; une
// référence d'un format plus récent reste une pièce inconnue, gardée et jamais envoyée ; une
// référence altérée rend le jeu illisible ; un ancien brouillon et un envoi ordinaire ne lisent rien.
#[gpui_kit::test]
fn ancien_client_format_et_envoi_ordinaire(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let s = sim();
    store.put(StoreName::Drafts, "old", &json!({"text": "ancien @Migration", "files": []})).unwrap();
    drafts.update(cx, |d, cx| d.load(cx));
    s.reads();
    assert_eq!(drafts.update(cx, |d, cx| d.outgoing_checked("old", "kernel", "ancien @Migration", None, &s, cx)).unwrap(), "ancien @Migration");
    assert!(s.reads().is_empty(), "un envoi ordinaire ne lit aucune source");
    let cited = quote(&snapshot(&s, "t-beta"), Some(three_words()), "kernel", Some(ALPHA), true).unwrap();
    drafts.update(cx, |d, cx| d.add_reference(&scope(), 0, cited, Some(ALPHA), &s, cx)).unwrap();
    assert_eq!(
        drafts.update(cx, |d, cx| d.outgoing("a", "kernel", "x", cx)),
        Err(ExcerptRefusal::Reference(ReferenceRefusal::Unchecked)),
        "sans lecteur, aucune référence ne part"
    );
    let kept = store.all(StoreName::Drafts).unwrap().into_iter().find(|(k, _)| k == "a#extraits").unwrap().1;
    assert_eq!(kept["pieces"][0]["type"], json!("reference"));
    assert_eq!(kept["pieces"][0]["v"], json!(1));
    assert!(kept["pieces"][0]["preview"].as_str().unwrap().contains(THREE_WORDS), "aperçu exportable");
    // Format de référence plus récent : pièce inconnue, conservée, envoi refusé.
    let mut newer = kept.clone();
    newer["pieces"][0]["v"] = json!(2);
    store.put(StoreName::Drafts, "n#extraits", &json!({"format": 1, "version": 1, "profile": "kernel", "task": "n", "pieces": newer["pieces"]})).unwrap();
    let mut altered = kept.clone();
    altered["pieces"][0]["text"] = json!("autre passage");
    altered["task"] = json!("z");
    store.put(StoreName::Drafts, "z#extraits", &altered).unwrap();
    restart(cx, &drafts);
    drafts.update(cx, |d, cx| {
        assert!(matches!(&d.excerpt_set("n").unwrap().pieces[0], Piece::Other { kind, .. } if kind == "reference"));
        assert_eq!(d.outgoing_checked("n", "kernel", "", None, &s, cx), Err(ExcerptRefusal::UnknownPiece));
        assert!(matches!(d.outgoing_checked("z", "kernel", "", None, &s, cx), Err(ExcerptRefusal::Unreadable { .. })));
    });
}

// Coupure : un stockage qui refuse garde la référence en mémoire sans promettre la reprise ;
// la fermeture la retente.
#[gpui_kit::test]
fn coupure_d_ecriture_garde_la_reference_en_memoire(cx: &mut TestAppContext) {
    let (drafts, store) = setup(cx);
    let s = sim();
    store.set_failing(Some("disque plein"));
    let cited = quote(&snapshot(&s, "t-beta"), Some(three_words()), "kernel", Some(ALPHA), true).unwrap();
    let (_, saved) = drafts.update(cx, |d, cx| d.add_reference(&scope(), 0, cited, Some(ALPHA), &s, cx)).unwrap();
    assert_eq!(saved, Saved::MemoryOnly("disque plein".into()));
    assert!(drafts.read_with(cx, |d, _| !d.excerpts_saved("a")));
    assert_eq!(references(&drafts, cx)[0].text, THREE_WORDS);
    store.set_failing(None);
    cx.quit();
    assert!(store.has(StoreName::Drafts, "a#extraits"));
}
