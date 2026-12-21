//! T081 · Modèle de la revue publique : destination, trois verdicts, notes, aperçu, réponse,
//! résolution et réouverture séparées, états et motifs, en anglais puis en français. Logique pure,
//! sans forge ni rendu ; le rendu GPUI est éprouvé par le coordinateur.

use super::*;
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_discussions::{Anchor, DiffSide, Source};
use inser_core::session_panel::pr_link::PrRef;
use inser_core::session_panel::pr_review::{Receipt, Refusal};

fn head() -> String {
    format!("1212aaa{}", "2".repeat(33))
}

fn key() -> DiscussionKey {
    DiscussionKey::new(PrRef::github("acme", "app", 12).expect("PR"), "synth-user", &head()).expect("clé")
}

fn thread(n: u64, resolved: bool, outdated: bool) -> ReviewThread {
    let anchor = Anchor { start_line: None, line: Some(6), side: DiffSide::Right, commit: Some(head()) };
    ReviewThread {
        id: format!("PRRT_demo{n}"),
        comment_id: Some(700 + n),
        url: format!("https://github.com/acme/app/pull/12#discussion_r{}", 700 + n),
        author: Some("synth-reviewer".into()),
        path: "src/App.tsx".into(),
        path_changed: false,
        file_level: false,
        resolved,
        outdated,
        resolved_by: None,
        current: (!outdated).then(|| anchor.clone()),
        original: Some(anchor),
        excerpt: String::new(),
        body: "Synthetic review request".into(),
        comments: 1,
        last_at_ms: None,
        last_author: None,
        carried: false,
    }
}

fn report() -> DiscussionReport {
    let mut r = DiscussionReport::unread(key(), 1_000);
    r.threads = Source { items: vec![thread(1, false, false), thread(2, true, false), thread(3, false, true)], pages: 1, gap: None };
    r.merge = Ok(MergeState { mergeable: Mergeability::Unknown, detail: None, base_ref: "main".into(), head_sha: head() });
    r
}

fn scope() -> Scope {
    Scope::new(&key(), "main", "task-a", "profile-test").expect("portée")
}

fn lines(desk: &Desk, writes: Result<(), String>) -> Vec<PublicLine> {
    with_language(Language::English, || public_lines(&PublicView { desk, key: &key(), report: &report(), writes: &writes }))
}

fn anchor(line: u32) -> NoteAnchor {
    NoteAnchor { path: "src/App.tsx".into(), side: NoteSide::Right, start_line: None, line }
}

#[test]
fn la_destination_publique_et_la_separation_du_brouillon_prive_sont_visibles() {
    let out = lines(&Desk::default(), Ok(()));
    assert!(out.contains(&PublicLine::Destination("Public on GitHub as synth-user · acme/app#12 · revision 1212aaa · into main".into())));
    assert!(out.iter().any(|l| matches!(l, PublicLine::Notice { text, alarming: false } if text.contains("private chat draft stays out"))));
    let fr = with_language(Language::French, || destination_label(&key(), "main"));
    assert_eq!(fr, "Public sur GitHub en tant que synth-user · acme/app#12 · révision 1212aaa · vers main");
}

#[test]
fn trois_verdicts_distincts_et_l_apercu_exige_un_verdict() {
    let mut desk = Desk::default();
    let out = lines(&desk, Ok(()));
    let verdicts = out.iter().find_map(|l| match l { PublicLine::Verdicts(v) => Some(v.clone()), _ => None }).expect("verdicts");
    assert_eq!(verdicts.iter().map(|(_, l, s)| (*l, *s)).collect::<Vec<_>>(), [("Comment", false), ("Approve", false), ("Request changes", false)]);
    assert!(out.contains(&PublicLine::PreviewButton { enabled: false, reason: Some("Choose a verdict first".into()) }));
    desk.set_event(&scope().key(), Some(ReviewEvent::Approve));
    let out = lines(&desk, Ok(()));
    assert!(out.iter().any(|l| matches!(l, PublicLine::Verdicts(v) if v[1].2 && !v[0].2 && !v[2].2)));
    assert!(out.contains(&PublicLine::PreviewButton { enabled: true, reason: None }));
    let fr: Vec<&str> = with_language(Language::French, || ReviewEvent::ALL.iter().map(|e| event_label(*e)).collect());
    assert_eq!(fr, ["Commenter", "Approuver", "Demander des changements"]);
}

#[test]
fn l_apercu_montre_exactement_le_contenu_et_l_identite() {
    let mut desk = Desk::default();
    let dk = scope().key();
    desk.add_note(&dk, anchor(2), "Rename this.");
    let n2 = desk.add_note(&dk, anchor(7), "Add a test here.");
    let n3 = desk.add_note(&dk, anchor(3), "Left out.");
    desk.select_note(&dk, &n3, false);
    desk.set_body(&dk, "Please address both notes.");
    desk.set_event(&dk, Some(ReviewEvent::RequestChanges));
    desk.preview_review(&dk, scope(), 1).expect("aperçu");
    let out = lines(&desk, Ok(()));
    let (header, body) = out.iter().find_map(|l| match l { PublicLine::Preview { header, lines, publishable: true, .. } => Some((header.clone(), lines.clone())), _ => None }).expect("aperçu");
    assert_eq!(header, "Preview · Request changes · 2 notes · as synth-user on acme/app#12 at 1212aaa");
    assert_eq!(body, ["Verdict: Request changes", "Message: Please address both notes.", "src/App.tsx:2 · head · Rename this.", "src/App.tsx:7 · head · Add a test here."]);
    assert!(out.iter().any(|l| matches!(l, PublicLine::Note { id, selected: false, .. } if *id == n3)));
    assert!(out.iter().any(|l| matches!(l, PublicLine::Note { id, selected: true, .. } if *id == n2)));
}

#[test]
fn en_production_la_publication_est_refusee_et_expliquee() {
    let mut desk = Desk::default();
    let dk = scope().key();
    desk.set_event(&dk, Some(ReviewEvent::Approve));
    desk.preview_review(&dk, scope(), 1).expect("aperçu");
    let out = lines(&desk, Err("publishing to GitHub from Inser is disabled".into()));
    assert!(out.iter().any(|l| matches!(l, PublicLine::Notice { text, alarming: true } if text == "Publishing unavailable: publishing to GitHub from Inser is disabled")));
    assert!(out.iter().any(|l| matches!(l, PublicLine::Preview { publishable: false, .. })));
}

#[test]
fn repondre_resoudre_et_rouvrir_sont_separes_par_fil() {
    let out = lines(&Desk::default(), Ok(()));
    let threads: Vec<(String, bool, bool, Option<u64>)> = out
        .iter()
        .filter_map(|l| match l { PublicLine::Thread { id, resolved, anchor, comment_id, .. } => Some((id.clone(), *resolved, anchor.is_some(), *comment_id)), _ => None })
        .collect();
    // Ouvert : réponse et résolution, ancre pour une note ; résolu : réouverture ; ancien : pas d'ancre.
    assert_eq!(threads, [("PRRT_demo1".into(), false, true, Some(701)), ("PRRT_demo2".into(), true, true, Some(702)), ("PRRT_demo3".into(), false, false, Some(703))]);
    let text = |l: &PublicLine| match l { PublicLine::Preview { lines, .. } => lines.join("|"), _ => String::new() };
    assert_eq!(with_language(Language::English, || text(&preview_line("p", &PublicAction::Reopen { scope: scope(), thread_id: "PRRT_demo2".into() }, true))), "Reopens only this discussion");
    assert_eq!(with_language(Language::French, || text(&preview_line("q", &PublicAction::Resolve { scope: scope(), thread_id: "PRRT_demo1".into() }, true))), "Marque seulement cette discussion comme résolue");
    let reply = PublicAction::Reply { scope: scope(), thread_id: "PRRT_demo1".into(), comment_id: 701, body: "Done.".into() };
    assert_eq!(with_language(Language::French, || text(&preview_line("r", &reply, true))), "Réponse : Done.");
}

#[test]
fn les_etats_et_motifs_sont_expliques_avec_le_lien_de_la_forge() {
    let mut desk = Desk::default();
    let dk = scope().key();
    desk.set_event(&dk, Some(ReviewEvent::Approve));
    let p = desk.preview_review(&dk, scope(), 1).expect("aperçu");
    let mut intent = desk.confirm(&p.id, 2).expect("intention");
    intent.state = IntentState::Unknown { reason: "GitHub did not answer".into(), absent_reads: 0 };
    desk.record(&intent);
    let out = lines(&desk, Ok(()));
    assert!(out.iter().any(|l| matches!(l, PublicLine::Outcome { text, recheck: true, dismiss: false, url, .. } if text == "To check · Approve · 0 notes · GitHub did not answer" && url == "https://github.com/acme/app/pull/12")));
    assert!(out.iter().any(|l| matches!(l, PublicLine::PreviewButton { enabled: false, reason: Some(_) })), "aucun nouvel envoi tant que c'est à vérifier");
    // La libération suit le journal du profil : deux relectures sans trace, pas une.
    intent.state = IntentState::Unknown { reason: "x".into(), absent_reads: 1 };
    desk.record(&intent);
    assert!(lines(&desk, Ok(())).iter().any(|l| matches!(l, PublicLine::Outcome { dismiss: false, recheck: true, .. })));
    intent.state = IntentState::Unknown { reason: "x".into(), absent_reads: 2 };
    desk.record(&intent);
    assert!(lines(&desk, Ok(())).iter().any(|l| matches!(l, PublicLine::Outcome { dismiss: true, .. })));
    intent.state = IntentState::Confirmed { receipt: Receipt { remote_id: "9001".into(), url: "https://github.com/acme/app/pull/12#pullrequestreview-9001".into(), notes: vec![], at_ms: 3 } };
    desk.record(&intent);
    assert!(lines(&desk, Ok(())).iter().any(|l| matches!(l, PublicLine::Outcome { text, recheck: false, url, .. } if text == "Published · Approve · 0 notes" && url.ends_with("#pullrequestreview-9001"))));
    let refused = Intent { state: IntentState::Refused { refusals: vec![Refusal::OwnPullRequest], notes: vec![] }, ..intent.clone() };
    let (fr, alarming) = with_language(Language::French, || outcome_label(&refused, None));
    assert!(alarming);
    assert!(fr.starts_with("Bloqué · Approuver · 0 notes · Tu es l’auteur"), "{fr}");
}

#[test]
fn une_tete_qui_a_bouge_masque_les_actions_publiques() {
    let mut r = report();
    r.head_moved = Some(format!("3434bbb{}", "4".repeat(33)));
    let out = with_language(Language::English, || public_lines(&PublicView { desk: &Desk::default(), key: &key(), report: &r, writes: &Ok(()) }));
    assert_eq!(out.len(), 2);
    assert!(matches!(&out[1], PublicLine::Notice { alarming: true, .. }));
    // Dans la fiche : rien à préparer sur une révision qui n'est plus la tête.
    assert!(entry_lines(Some(&Desk::default()), &key(), &r, false).is_empty());
}

// ---------- fiche étroite : une entrée et le dernier état ----------

#[test]
fn la_fiche_n_a_qu_une_entree_discrete_et_le_dernier_etat() {
    let en = |desk: Option<&Desk>, open: bool| with_language(Language::English, || entry_lines(desk, &key(), &report(), open));
    assert_eq!(en(None, false), [EntryLine::Entry { enabled: true, detail: None }]);
    let mut desk = Desk::default();
    let dk = scope().key();
    desk.add_note(&dk, anchor(2), "Rename this.");
    desk.add_note(&dk, anchor(7), "Add a test here.");
    assert_eq!(en(Some(&desk), false), [EntryLine::Entry { enabled: true, detail: Some("2 notes".into()) }]);
    // Surface ouverte : l'entrée reste à sa place, inerte.
    assert_eq!(en(Some(&desk), true), [EntryLine::Entry { enabled: false, detail: Some("2 notes".into()) }]);
    desk.set_body(&dk, "Please address both notes.");
    desk.set_event(&dk, Some(ReviewEvent::RequestChanges));
    let p = desk.preview_review(&dk, scope(), 1).expect("aperçu");
    let mut intent = desk.confirm(&p.id, 2).expect("intention");
    intent.state = IntentState::Unknown { reason: "GitHub did not answer".into(), absent_reads: 0 };
    desk.record(&intent);
    let out = en(Some(&desk), false);
    assert_eq!(out.len(), 2, "une entrée et un seul état, pas de formulaire");
    assert!(matches!(&out[1], EntryLine::Status { text, alarming: true, .. } if text == "To check · Request changes · 2 notes · GitHub did not answer"));
    let fr = with_language(Language::French, || entry_lines(None, &key(), &report(), false));
    assert_eq!(with_language(Language::French, entry_label), "Préparer une revue…");
    assert_eq!(with_language(Language::English, entry_label), "Prepare a review…");
    assert_eq!(fr.len(), 1);
}

// ---------- confirmation : destination, contenu exact, limites ----------

#[test]
fn la_confirmation_fige_la_destination_le_contenu_et_les_limites() {
    let review = PublicAction::Review(inser_core::session_panel::pr_review::ReviewPreview {
        id: "p1".into(),
        scope: scope(),
        event: ReviewEvent::RequestChanges,
        body: "Please address both notes.".into(),
        notes: vec![
            inser_core::session_panel::pr_review::PublicNote { id: "n1".into(), anchor: anchor(2), body: "Rename this.".into() },
            inser_core::session_panel::pr_review::PublicNote { id: "n2".into(), anchor: anchor(7), body: "Add a test here.".into() },
        ],
        created_at_ms: 1,
    });
    let m = with_language(Language::English, || confirm_model("p1", &review, &report(), &Ok(()), false));
    assert_eq!(m.title, "Confirm the public review");
    assert_eq!(m.rows, ["Verdict: Request changes", "Message: Please address both notes.", "src/App.tsx:2 · head · Rename this.", "src/App.tsx:7 · head · Add a test here."]);
    assert_eq!(m.limits, with_language(Language::English, || inser_core::session_panel::pr_review::journal::publish_limits(&scope())));
    assert!(m.destination.contains("synth-user") && m.destination.contains("acme/app#12") && m.destination.contains("1212aaa") && m.destination.contains("main"), "{}", m.destination);
    assert!(m.foot.contains("synth-user") && m.foot.contains("agent"), "{}", m.foot);
    assert_eq!((m.primary.as_str(), m.publishable, m.reason.clone()), ("Publish on GitHub", true, None));
    let fr = with_language(Language::French, || confirm_model("p1", &review, &report(), &Ok(()), false));
    assert_eq!(fr.title, "Confirmer la revue publique");
    assert_eq!(fr.primary, "Publier sur GitHub");
    assert!(fr.limits.contains("1212aaa") && fr.limits.contains("sans renvoyer"));
    assert!(m.limits.contains("without sending again"));
    assert!(!m.foot.contains("Sent once") && !fr.foot.contains("Envoyé une fois"));
    assert!(fr.foot.contains("synth-user"));
    // En vol : l'action ne répond plus ; sans écriture possible : le motif, rien ne part.
    let flying = with_language(Language::English, || confirm_model("p1", &review, &report(), &Ok(()), true));
    assert_eq!((flying.primary.as_str(), flying.publishable), ("Publishing…", false));
    let off = with_language(Language::English, || confirm_model("p1", &review, &report(), &Err("simulated harness: publishing to GitHub is off".into()), false));
    assert!(!off.publishable);
    assert_eq!(off.reason.as_deref(), Some("Publishing unavailable: simulated harness: publishing to GitHub is off"));
    // Réponse, résolution, réouverture : chacune son titre et son action.
    let reply = PublicAction::Reply { scope: scope(), thread_id: "PRRT_demo1".into(), comment_id: 701, body: "Done.".into() };
    let resolve = PublicAction::Resolve { scope: scope(), thread_id: "PRRT_demo1".into() };
    let reopen = PublicAction::Reopen { scope: scope(), thread_id: "PRRT_demo2".into() };
    let titles: Vec<(String, String)> = with_language(Language::English, || {
        [&reply, &resolve, &reopen].iter().map(|a| { let m = confirm_model("x", a, &report(), &Ok(()), false); (m.title, m.primary) }).collect()
    });
    assert_eq!(titles, [
        ("Confirm the public reply".into(), "Publish the reply".into()),
        ("Confirm the resolution".into(), "Resolve on GitHub".into()),
        ("Confirm the reopening".into(), "Reopen on GitHub".into()),
    ]);
}

mod session;

#[test]
fn confirmation_indique_la_discussion_et_refuse_un_fil_disparu() {
    let a = PublicAction::Resolve { scope: scope(), thread_id: "PRRT_demo1".into() };
    let mut r = report();
    let show = |report: &DiscussionReport| with_language(Language::French, || confirm_model("x", &a, report, &Ok(()), false));
    let view = show(&r);
    assert!(view.publishable);
    assert_eq!(view.reason, None);
    // La discussion visée d'abord : fichier et ligne, auteur, extrait du commentaire d'origine.
    let first = &view.rows[0];
    assert_eq!(first, "Discussion · src/App.tsx:6 · synth-reviewer · « Synthetic review request »");
    assert_eq!(view.rows[1], "Marque seulement cette discussion comme résolue");
    // Sans extrait : l'identifiant du commentaire d'origine, en secours.
    let mut bare = report();
    bare.threads.items[0].body.clear();
    let fallback = show(&bare).rows[0].clone();
    assert!(fallback.contains("src/App.tsx:6") && fallback.contains("synth-reviewer") && fallback.contains("commentaire 701"), "{fallback}");
    r.threads.items[0].resolved = true;
    let resolved = show(&r);
    assert!(!resolved.publishable, "un autre lecteur a déjà résolu ce fil");
    assert_eq!(resolved.reason.as_deref(), Some("Cette discussion est déjà résolue"));
    r.threads.items.remove(0);
    let gone = show(&r);
    assert!(!gone.publishable && gone.reason.is_some());
    assert_eq!(gone.reason.as_deref(), Some("Cette discussion n’existe plus"));
    assert!(gone.rows[0].contains("PRRT_demo1"), "le fil disparu reste nommé : {}", gone.rows[0]);
}

#[test]
fn confirmation_de_reponse_et_de_reouverture_nomme_le_fil_en_anglais_et_refuse_un_etat_incompatible() {
    let reply = PublicAction::Reply { scope: scope(), thread_id: "PRRT_demo1".into(), comment_id: 701, body: "Done.".into() };
    let reopen = PublicAction::Reopen { scope: scope(), thread_id: "PRRT_demo2".into() };
    let en = |a: &PublicAction, r: &DiscussionReport| with_language(Language::English, || confirm_model("x", a, r, &Ok(()), false));
    let r = report();
    let m = en(&reply, &r);
    assert!(m.publishable);
    assert_eq!(m.rows, ["Discussion · src/App.tsx:6 · synth-reviewer · “Synthetic review request”", "Reply: Done."]);
    let m = en(&reopen, &r);
    assert!(m.publishable);
    assert_eq!(m.rows[0], "Discussion · src/App.tsx:6 · synth-reviewer · “Synthetic review request”");
    // Réouverture d'un fil déjà rouvert par quelqu'un d'autre.
    let mut reopened = report();
    reopened.threads.items[1].resolved = false;
    let m = en(&reopen, &reopened);
    assert_eq!((m.publishable, m.reason.as_deref()), (false, Some("This discussion is already open")));
    // Réponse : le commentaire d'origine n'est plus celui de l'aperçu, ou n'existe plus.
    let mut moved = report();
    moved.threads.items[0].comment_id = Some(999);
    let m = en(&reply, &moved);
    assert_eq!((m.publishable, m.reason.as_deref()), (false, Some("The original comment of this discussion is no longer available")));
    moved.threads.items[0].comment_id = None;
    assert!(!en(&reply, &moved).publishable);
    // Un fil repris d'une lecture incomplète n'est pas confirmé : rien ne part.
    let mut carried = report();
    carried.threads.items[0].carried = true;
    let m = en(&reply, &carried);
    assert!(!m.publishable && m.reason.as_deref().is_some_and(|r| r.contains("not confirmed")), "{:?}", m.reason);
    // Des discussions lues sur une autre révision : relire d'abord.
    let mut moved_head = report();
    moved_head.head_moved = Some(format!("3434bbb{}", "4".repeat(33)));
    assert!(!en(&reply, &moved_head).publishable);
    // En vol : pas de refus affiché sur l'effet attendu de sa propre action.
    let mut done = report();
    done.threads.items[0].resolved = true;
    let resolve = PublicAction::Resolve { scope: scope(), thread_id: "PRRT_demo1".into() };
    let flying = en(&resolve, &done);
    assert!(!flying.publishable);
    let flying = with_language(Language::English, || confirm_model("x", &resolve, &done, &Ok(()), true));
    assert_eq!((flying.reason, flying.primary.as_str()), (None, "Publishing…"));
}

#[test]
fn le_controle_du_fil_est_le_meme_pour_l_affichage_et_le_clic() {
    let r = report();
    let resolve = PublicAction::Resolve { scope: scope(), thread_id: "PRRT_demo1".into() };
    assert!(with_language(Language::English, || thread_check(&resolve, &r)).is_some_and(|c| c.is_ok()));
    let review = PublicAction::Review(inser_core::session_panel::pr_review::ReviewPreview {
        id: "p1".into(),
        scope: scope(),
        event: ReviewEvent::Comment,
        body: "x".into(),
        notes: vec![],
        created_at_ms: 1,
    });
    assert!(thread_check(&review, &r).is_none(), "une revue ne vise aucun fil");
    let other = PublicAction::Resolve { scope: scope(), thread_id: "PRRT_demo2".into() };
    let why = with_language(Language::French, || thread_check(&other, &r)).expect("fil").expect_err("déjà résolu");
    assert_eq!(why, "Cette discussion est déjà résolue");
}

#[test]
fn l_etat_d_une_action_sur_un_fil_nomme_le_fichier_et_la_ligne_jamais_l_identifiant_graphql() {
    // GH2 : « Publié · Résoudre PRRT_kwDO… » dans la fiche et la surface.
    let mut desk = Desk::default();
    let dk = scope().key();
    let id = desk.preview_resolve(&dk, scope(), "PRRT_demo1", 1).expect("aperçu");
    let mut intent = desk.confirm(&id, 2).expect("intention");
    intent.state = IntentState::Confirmed { receipt: Receipt { remote_id: "PRRT_demo1".into(), url: "https://github.com/acme/app/pull/12#discussion_r701".into(), notes: vec![], at_ms: 3 } };
    desk.record(&intent);
    let entry = with_language(Language::French, || entry_lines(Some(&desk), &key(), &report(), false));
    assert!(matches!(&entry[1], EntryLine::Status { text, .. } if text == "Publié · Résoudre la discussion src/App.tsx:6"), "{entry:?}");
    let out = lines(&desk, Ok(()));
    let outcome = out.iter().find_map(|l| match l { PublicLine::Outcome { text, url, .. } => Some((text.clone(), url.clone())), _ => None }).expect("état");
    assert_eq!(outcome.0, "Published · Resolve the discussion on src/App.tsx:6");
    // L'identifiant reste dans le lien de la forge et le journal, pas dans le texte.
    assert!(outcome.1.contains("discussion_r701"));
    // Un fil absent de la lecture courante n'est pas nommé par son identifiant non plus.
    let mut r = report();
    r.threads.items.remove(0);
    let gone = with_language(Language::French, || entry_lines(Some(&desk), &key(), &r, false));
    assert!(matches!(&gone[1], EntryLine::Status { text, .. } if text == "Publié · Résoudre une discussion"), "{gone:?}");
    for action in [
        PublicAction::Reply { scope: scope(), thread_id: "PRRT_demo1".into(), comment_id: 701, body: "Done.".into() },
        PublicAction::Resolve { scope: scope(), thread_id: "PRRT_demo1".into() },
        PublicAction::Reopen { scope: scope(), thread_id: "PRRT_demo2".into() },
    ] {
        for language in [Language::English, Language::French] {
            let label = with_language(language, || action_label(&action));
            assert!(!label.contains("PRRT_"), "{label}");
        }
    }
    assert_eq!(
        with_language(Language::English, || action_label_in(&PublicAction::Reopen { scope: scope(), thread_id: "PRRT_demo2".into() }, Some(&report()))),
        "Reopen the discussion on src/App.tsx:6"
    );
    assert_eq!(
        with_language(Language::French, || action_label_in(&PublicAction::Reply { scope: scope(), thread_id: "PRRT_demo1".into(), comment_id: 701, body: "x".into() }, Some(&report()))),
        "Réponse sur la discussion src/App.tsx:6"
    );
}
