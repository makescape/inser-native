//! T078 · Droits, auteur de la PR, version ancienne, publication partielle et perte de la réponse,
//! sur la forge factice ([`super::double`]). Aucune commande réelle.

use super::double::{Cut, FakeForge, World, recette_head};
use super::*;
use crate::i18n::{Language, with_language};
use crate::session_panel::pr_discussions::DiscussionKey;

/// Un texte du brouillon privé : il ne doit jamais partir vers la forge.
const PRIVATE: &str = "PRIVATE-AGENT-NOTE do not publish";

fn tools() -> ForgeTools {
    ForgeTools {
        gh: "inser-test:gh-review".into(),
        git: "inser-test:git".into(),
        glab: Default::default(),
    }
}

fn scope(head: &str) -> Scope {
    let pr = PrRef::github("acme", "app", 12).expect("PR");
    let key = DiscussionKey::new(pr, "synth-user", head).expect("clé");
    Scope::new(&key, "main", "task-a", "profile-test").expect("portée")
}

fn current() -> Current {
    Current {
        session: "task-a".into(),
        profile: "profile-test".into(),
    }
}

fn note(id: &str, line: u32, body: &str) -> PublicNote {
    PublicNote {
        id: id.into(),
        anchor: NoteAnchor {
            path: "src/App.tsx".into(),
            side: NoteSide::Right,
            start_line: None,
            line,
        },
        body: body.into(),
    }
}

fn preview(event: ReviewEvent, notes: Vec<PublicNote>) -> ReviewPreview {
    ReviewPreview {
        id: "preview-1".into(),
        scope: scope(&recette_head()),
        event,
        body: "Please address both notes.".into(),
        notes,
        created_at_ms: 1_000,
    }
}

fn two_notes() -> Vec<PublicNote> {
    vec![note("n1", 2, "Rename this."), note("n2", 7, "Add a test here.")]
}

async fn run(forge: &FakeForge, intent: &mut Intent) -> Result<(), Refusal> {
    let tools = tools();
    let public = PublicForge::injected(forge, tools);
    let mut saved = Vec::new();
    let before = forge.world().mutations.len();
    let out = execute(&public, intent, &current(), &HashSet::new(), 2_000, |i| {
        saved.push(i.state.clone())
    })
    .await;
    // Une intention envoyée est enregistrée « en cours » avant la commande.
    if forge.world().mutations.len() > before && out.is_ok() {
        assert!(matches!(saved.first(), Some(IntentState::Sending)), "{saved:?}");
    }
    out
}

fn mutations(forge: &FakeForge) -> usize {
    forge.world().mutations.len()
}

fn no_private_text(forge: &FakeForge) {
    assert!(
        forge.world().requests.iter().all(|r| !r.contains(PRIVATE)),
        "un texte privé est parti"
    );
}

#[tokio::test]
async fn ac_16_1_seules_les_deux_notes_de_l_apercu_sont_publiees_sous_le_compte_affiche() {
    let forge = FakeForge::new(World::recette(false));
    // Le brouillon privé coexiste : il n'entre dans aucune intention publique.
    let private_draft = PRIVATE.to_string();
    let mut intent = Intent::new(
        "intent-1",
        PublicAction::Review(preview(ReviewEvent::RequestChanges, two_notes())),
        1_500,
    );
    run(&forge, &mut intent).await.expect("exécutée");
    let IntentState::Confirmed { receipt } = &intent.state else {
        panic!("{:?}", intent.state)
    };
    assert_eq!(receipt.notes.len(), 2);
    let w = forge.world();
    assert_eq!(w.mutations.len(), 1);
    let review = w.reviews.last().expect("revue");
    assert_eq!(receipt.remote_id, review.id.to_string());
    assert_eq!(review.user, "synth-user");
    assert_eq!(review.state, "CHANGES_REQUESTED");
    assert_eq!(review.commit, recette_head());
    assert_eq!(review.body, "Please address both notes.");
    let bodies: Vec<&str> = review.comments.iter().map(|c| c.body.as_str()).collect();
    assert_eq!(bodies, ["Rename this.", "Add a test here."]);
    drop(w);
    no_private_text(&forge);
    assert_eq!(private_draft, PRIVATE);
}

#[tokio::test]
async fn sc_016_trois_verdicts_ne_publient_que_le_contenu_de_l_apercu() {
    for (event, state) in [
        (ReviewEvent::Comment, "COMMENTED"),
        (ReviewEvent::Approve, "APPROVED"),
        (ReviewEvent::RequestChanges, "CHANGES_REQUESTED"),
    ] {
        let forge = FakeForge::new(World::recette(false));
        let before = forge.world().reviews.clone();
        let threads = forge.world().threads.clone();
        let p = preview(event, vec![note("n1", 3, "Only this note.")]);
        let mut intent = Intent::new("i", PublicAction::Review(p.clone()), 1_500);
        run(&forge, &mut intent).await.expect("exécutée");
        assert!(matches!(intent.state, IntentState::Confirmed { .. }), "{event:?} {:?}", intent.state);
        let w = forge.world();
        assert_eq!(w.reviews.len(), before.len() + 1);
        assert_eq!(&w.reviews[..before.len()], &before[..]);
        let r = w.reviews.last().expect("revue");
        assert_eq!((r.state.as_str(), r.body.as_str()), (state, p.body.as_str()));
        assert_eq!(r.comments.len(), 1);
        assert_eq!((r.comments[0].path.as_str(), r.comments[0].line, r.comments[0].body.as_str()), ("src/App.tsx", 3, "Only this note."));
        assert_eq!(w.threads, threads, "aucun fil touché par une revue");
    }
}

#[tokio::test]
async fn ac_16_2_l_auteur_ne_peut_ni_approuver_ni_demander_des_changements() {
    for event in [ReviewEvent::Approve, ReviewEvent::RequestChanges] {
        let forge = FakeForge::new(World::recette(true));
        let mut intent = Intent::new("i", PublicAction::Review(preview(event, two_notes())), 1_500);
        run(&forge, &mut intent).await.expect("vérifiée");
        let IntentState::Refused { refusals, .. } = &intent.state else {
            panic!("{:?}", intent.state)
        };
        assert!(refusals.contains(&Refusal::OwnPullRequest), "{refusals:?}");
        assert_eq!(mutations(&forge), 0);
    }
    // Un simple commentaire reste possible pour l'auteur.
    let forge = FakeForge::new(World::recette(true));
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, two_notes())), 1_500);
    run(&forge, &mut intent).await.expect("exécutée");
    assert!(matches!(intent.state, IntentState::Confirmed { .. }), "{:?}", intent.state);
}

#[tokio::test]
async fn ac_16_2_sans_droit_d_ecriture_ou_droits_inconnus_le_verdict_est_bloque() {
    let mut world = World::recette(false);
    world.permissions = Some([false, false, false, false, true]);
    let forge = FakeForge::new(world);
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Approve, vec![])), 1_500);
    run(&forge, &mut intent).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.contains(&Refusal::NoPermission)), "{:?}", intent.state);

    let mut world = World::recette(false);
    world.permissions = None;
    let forge = FakeForge::new(world);
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::RequestChanges, vec![])), 1_500);
    run(&forge, &mut intent).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.contains(&Refusal::PermissionUnknown)), "{:?}", intent.state);
    assert_eq!(mutations(&forge), 0);
}

#[tokio::test]
async fn ac_16_2_une_ligne_obsolete_bloque_sa_note_et_le_motif_est_donne() {
    let forge = FakeForge::new(World::recette(false));
    let notes = vec![note("n1", 2, "Fine."), note("n2", 40, "Line gone.")];
    let p = preview(ReviewEvent::RequestChanges, notes.clone());
    let mut intent = Intent::new("i", PublicAction::Review(p), 1_500);
    run(&forge, &mut intent).await.expect("vérifiée");
    let IntentState::Refused { notes: per_note, .. } = &intent.state else {
        panic!("{:?}", intent.state)
    };
    assert_eq!(per_note, &vec![("n2".to_string(), Refusal::LineNotCommentable)]);
    assert_eq!(mutations(&forge), 0);
    // La note reste telle quelle dans l'intention refusée : rien n'est réécrit.
    let PublicAction::Review(kept) = &intent.action else { panic!() };
    assert_eq!(kept.notes, notes);
    // Un fichier sans diff lisible (binaire) n'est pas commentable non plus.
    let mut bin = note("n3", 1, "Binary.");
    bin.anchor.path = "assets/logo.png".into();
    let mut intent = Intent::new("j", PublicAction::Review(preview(ReviewEvent::Comment, vec![bin])), 1_500);
    run(&forge, &mut intent).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { notes, .. } if notes.len() == 1), "{:?}", intent.state);
}

#[tokio::test]
async fn ac_16_2_une_tete_qui_a_change_impose_de_relire_les_ancrages() {
    let forge = FakeForge::new(World::recette(false));
    forge.world().head = format!("3434bbb{}", "4".repeat(33));
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Approve, two_notes())), 1_500);
    run(&forge, &mut intent).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.iter().any(|r| matches!(r, Refusal::HeadMoved(_)))), "{:?}", intent.state);
    assert_eq!(mutations(&forge), 0);
}

#[tokio::test]
async fn un_autre_compte_ou_une_autre_session_bloque_avant_tout_effet() {
    let mut world = World::recette(false);
    world.viewer = "someone-else".into();
    let forge = FakeForge::new(world);
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, two_notes())), 1_500);
    run(&forge, &mut intent).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.contains(&Refusal::AccountChanged)), "{:?}", intent.state);

    let forge = FakeForge::new(World::recette(false));
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, two_notes())), 1_500);
    let public = PublicForge::injected(&forge, tools());
    let other = Current { session: "task-b".into(), profile: "profile-test".into() };
    execute(&public, &mut intent, &other, &HashSet::new(), 2_000, |_| {}).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.contains(&Refusal::ScopeMismatch)), "{:?}", intent.state);
    assert_eq!(forge.world().requests.len(), 0);
}

#[tokio::test]
async fn ac_16_3_accuse_perdu_la_revue_relue_apparait_une_seule_fois() {
    let forge = FakeForge::new(World::recette(false));
    forge.world().cut_review.push_back(Cut::LoseAck);
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::RequestChanges, two_notes())), 1_500);
    run(&forge, &mut intent).await.expect("exécutée");
    assert!(matches!(&intent.state, IntentState::Confirmed { receipt } if receipt.notes.len() == 2), "{:?}", intent.state);
    // Aucun renvoi : une intention déjà envoyée ne repart pas.
    assert_eq!(run(&forge, &mut intent).await, Err(Refusal::AlreadySent));
    let public = PublicForge::injected(&forge, tools());
    recheck(&public, &mut intent, &HashSet::new(), 3_000).await;
    assert!(matches!(&intent.state, IntentState::Confirmed { .. }));
    let w = forge.world();
    assert_eq!(w.mutations.len(), 1);
    assert_eq!(w.reviews.iter().filter(|r| r.user == "synth-user").count(), 1);
}

#[tokio::test]
async fn ac_16_3_publication_partielle_rapprochee_sans_renvoi() {
    let forge = FakeForge::new(World::recette(false));
    forge.world().cut_review.push_back(Cut::Partial(1));
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, two_notes())), 1_500);
    run(&forge, &mut intent).await.expect("exécutée");
    let IntentState::Partial { receipt, missing } = &intent.state else {
        panic!("{:?}", intent.state)
    };
    assert_eq!(receipt.notes.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["n1"]);
    assert_eq!(missing, &vec!["n2".to_string()]);
    assert_eq!(run(&forge, &mut intent).await, Err(Refusal::AlreadySent));
    assert_eq!(mutations(&forge), 1);
}

/// DEV-INS-308 : une revue bien publiée restait « À vérifier », car la liste des commentaires d'une revue ne donne
/// pas leurs lignes. Lue sur la PR, au-delà de sa première page, elle se confirme, plage comprise.
#[tokio::test]
async fn dev_ins_308_une_revue_publiee_se_confirme_au_dela_de_la_premiere_page() {
    let mut world = World::recette(false);
    let mut old = world.threads[0].comments[0].clone();
    // D'autres disent la même chose, au même endroit : seule la revue les distingue.
    (old.line, old.body) = (7, "Add a test here.".into());
    world.threads[0].comments.extend((0..150).map(|n| super::double::FakeComment { id: 20_000 + n, ..old.clone() }));
    let forge = FakeForge::new(world);
    let mut notes = two_notes();
    (notes[0].anchor.start_line, notes[0].anchor.line) = (Some(2), 3);
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, notes)), 1_500);
    run(&forge, &mut intent).await.expect("exécutée");
    let IntentState::Confirmed { receipt } = &intent.state else { panic!("{:?}", intent.state) };
    let own: Vec<u64> = forge.world().reviews.last().expect("revue").comments.iter().map(|c| c.id).collect();
    assert_eq!(receipt.notes.iter().map(|(_, id)| *id).collect::<Vec<_>>(), own);
    assert_eq!(mutations(&forge), 1);
}

/// Une page manquante ne prouve rien, dans un sens ni dans l'autre ; revenue, la même fiche se débloque sans envoi,
/// même si un push a depuis déplacé ou changé les lignes.
#[tokio::test]
async fn dev_ins_308_une_fiche_bloquee_se_debloque_a_la_relecture_suivante() {
    for lost in ["/pulls/12/comments?sort=created&direction=desc&per_page=100&page=1", "/pulls/12/reviews?"] {
        let mut world = World::recette(false);
        world.lost_reads = Some("/pulls/12/comments?sort=created&direction=desc&per_page=100&page=1");
        let forge = FakeForge::new(world);
        let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, two_notes())), 1_500);
        run(&forge, &mut intent).await.expect("exécutée");
        let public = PublicForge::injected(&forge, tools());
        forge.world().lost_reads = Some(lost);
        recheck(&public, &mut intent, &HashSet::new(), 3_000).await;
        assert!(matches!(&intent.state, IntentState::Unknown { absent_reads: 0, .. }), "{lost} : {:?}", intent.state);
        assert_eq!(run(&forge, &mut intent).await, Err(Refusal::AlreadySent));
        {
            let mut w = forge.world();
            (w.lost_reads, w.head) = (None, format!("3434bbb{}", "4".repeat(33)));
        }
        recheck(&public, &mut intent, &HashSet::new(), 4_000).await;
        assert!(matches!(&intent.state, IntentState::Confirmed { receipt } if receipt.notes.len() == 2), "{:?}", intent.state);
        assert_eq!(mutations(&forge), 1);
    }
}

/// Dite absente, une note se réécrirait en double : tant que GitHub ne s'accorde pas avec lui-même, rien n'est conclu.
#[tokio::test]
async fn dev_ins_308_une_note_en_retard_n_est_pas_dite_absente() {
    let forge = FakeForge::new(World::recette(false));
    forge.world().cut_review.push_back(Cut::LoseAck);
    let late = forge.world().next_id + 3;
    forge.world().late_comments = vec![late];
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, two_notes())), 1_500);
    run(&forge, &mut intent).await.expect("exécutée");
    assert!(matches!(&intent.state, IntentState::Unknown { .. }), "{:?}", intent.state);
    let public = PublicForge::injected(&forge, tools());
    forge.world().late_comments.clear();
    recheck(&public, &mut intent, &HashSet::new(), 3_000).await;
    assert!(matches!(&intent.state, IntentState::Confirmed { receipt } if receipt.notes.len() == 2), "{:?}", intent.state);
    assert_eq!(mutations(&forge), 1);
}

/// Un commentaire de trop dans la revue, que la liste de la PR ne montre pas encore : les deux notes attendues y sont,
/// la revue n'est pas celle de l'aperçu pour autant. L'inverse non plus : la revue tarde à le dire.
#[tokio::test]
async fn dev_ins_308_un_commentaire_de_trop_en_retard_ne_se_confirme_pas() {
    for late_in_review in [false, true] {
        let mut world = World::recette(false);
        world.lost_reads = Some("/pulls/12/comments");
        let forge = FakeForge::new(world);
        let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, two_notes())), 1_500);
        run(&forge, &mut intent).await.expect("exécutée");
        {
            let mut w = forge.world();
            w.lost_reads = None;
            let review = w.reviews.last_mut().expect("revue");
            let more = super::double::FakeComment { id: 30_000, ..review.comments[0].clone() };
            review.comments.push(more);
            if late_in_review { w.late_in_review = vec![30_000] } else { w.late_comments = vec![30_000] }
        }
        let public = PublicForge::injected(&forge, tools());
        recheck(&public, &mut intent, &HashSet::new(), 3_000).await;
        assert!(matches!(&intent.state, IntentState::Unknown { .. }), "{late_in_review} : {:?}", intent.state);
    }
}

/// Une PR de 3 000 commentaires ou plus remplit les 30 pages : la revue se confirme quand même, avec ou sans note.
#[tokio::test]
async fn dev_ins_308_une_pr_tres_commentee_ne_laisse_pas_la_revue_a_verifier() {
    for notes in [vec![], two_notes()] {
        let mut world = World::recette(false);
        let old = world.threads[0].comments[0].clone();
        world.threads[0].comments.extend((0..3_100).map(|n| super::double::FakeComment { id: 1_000 + n, ..old.clone() }));
        let forge = FakeForge::new(world);
        let expected = notes.len();
        let event = if notes.is_empty() { ReviewEvent::Approve } else { ReviewEvent::Comment };
        let mut intent = Intent::new("i", PublicAction::Review(preview(event, notes)), 1_500);
        run(&forge, &mut intent).await.expect("exécutée");
        assert!(matches!(&intent.state, IntentState::Confirmed { receipt } if receipt.notes.len() == expected), "{expected} : {:?}", intent.state);
        let pages = forge.world().requests.iter().filter(|r| r.contains("/pulls/12/comments?")).count();
        assert_eq!(pages, expected.min(1), "les plus récents d'abord");
    }
}

/// Une revue encore en attente sur GitHub, ou qui contient un commentaire de plus, n'est jamais dite publiée.
#[tokio::test]
async fn dev_ins_308_ni_en_attente_ni_modifiee_la_revue_n_est_dite_publiee() {
    let changes: [fn(&mut super::double::FakeReview); 3] = [
        |r| r.state = "PENDING".into(),
        |r| { let more = super::double::FakeComment { id: 30_000, ..r.comments[0].clone() }; r.comments.push(more) },
        |r| r.comments[1].line = 3,
    ];
    for (n, change) in changes.into_iter().enumerate() {
        let mut world = World::recette(false);
        world.lost_reads = Some("/pulls/12/comments");
        let forge = FakeForge::new(world);
        let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, two_notes())), 1_500);
        run(&forge, &mut intent).await.expect("exécutée");
        {
            let mut w = forge.world();
            w.lost_reads = None;
            change(w.reviews.last_mut().expect("revue"));
        }
        let public = PublicForge::injected(&forge, tools());
        recheck(&public, &mut intent, &HashSet::new(), 3_000).await;
        assert!(matches!(&intent.state, IntentState::Unknown { .. }), "cas {n} : {:?}", intent.state);
        assert_eq!(run(&forge, &mut intent).await, Err(Refusal::AlreadySent));
        assert_eq!(mutations(&forge), 1);
    }
}

#[tokio::test]
async fn ac_16_3_effet_indetermine_a_verifier_et_aucun_renvoi_aveugle() {
    let forge = FakeForge::new(World::recette(false));
    forge.world().cut_review.push_back(Cut::LostBeforeEffect);
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Approve, vec![])), 1_500);
    run(&forge, &mut intent).await.expect("exécutée");
    assert!(matches!(&intent.state, IntentState::Unknown { .. }), "{:?}", intent.state);
    assert!(intent.blocks_resend());
    assert_eq!(intent.forge_url(), "https://github.com/acme/app/pull/12");
    assert_eq!(run(&forge, &mut intent).await, Err(Refusal::AlreadySent));
    let public = PublicForge::injected(&forge, tools());
    recheck(&public, &mut intent, &HashSet::new(), 3_000).await;
    // Deux lectures de contrôle sans trace : toujours « À vérifier », jamais renvoyée.
    assert!(matches!(&intent.state, IntentState::Unknown { absent_reads: 2, .. }), "{:?}", intent.state);
    assert_eq!(mutations(&forge), 1);
}

#[tokio::test]
async fn une_revue_identique_deja_presente_n_est_pas_prise_pour_la_notre() {
    let forge = FakeForge::new(World::recette(false));
    // Une revue identique, plus ancienne, du même compte.
    {
        let mut w = forge.world();
        let head = w.head.clone();
        w.reviews.push(super::double::FakeReview {
            id: 50,
            user: "synth-user".into(),
            state: "APPROVED".into(),
            body: "Please address both notes.".into(),
            commit: head,
            comments: vec![],
        });
        w.cut_review.push_back(Cut::LostBeforeEffect);
    }
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Approve, vec![])), 1_500);
    run(&forge, &mut intent).await.expect("exécutée");
    assert!(matches!(&intent.state, IntentState::Unknown { .. }), "{:?}", intent.state);
    assert!(intent.baseline.iter().any(|i| i == "50"));
}

#[tokio::test]
async fn un_refus_de_la_forge_est_verifie_puis_laisse_le_brouillon_editable() {
    let forge = FakeForge::new(World::recette(false));
    forge.world().cut_review.push_back(Cut::Reject(422));
    let before = forge.world().reviews.len();
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, two_notes())), 1_500);
    run(&forge, &mut intent).await.expect("exécutée");
    assert!(matches!(&intent.state, IntentState::Failed { .. }), "{:?}", intent.state);
    assert!(!intent.blocks_resend());
    assert_eq!(forge.world().reviews.len(), before);
}

fn thread_scope() -> Scope {
    scope(&recette_head())
}

#[tokio::test]
async fn sc_016_une_resolution_avec_accuse_perdu_n_altere_aucun_autre_fil() {
    let forge = FakeForge::new(World::recette(false));
    forge.world().cut_resolve.push_back(Cut::LoseAck);
    let others: Vec<_> = forge.world().threads[1..].to_vec();
    let reviews = forge.world().reviews.clone();
    let mut intent = Intent::new(
        "r",
        PublicAction::Resolve { scope: thread_scope(), thread_id: "PRRT_demo1".into() },
        1_500,
    );
    run(&forge, &mut intent).await.expect("exécutée");
    assert!(matches!(&intent.state, IntentState::Confirmed { receipt } if receipt.remote_id == "PRRT_demo1"), "{:?}", intent.state);
    let w = forge.world();
    assert!(w.threads[0].resolved);
    assert_eq!(&w.threads[1..], &others[..]);
    assert_eq!(w.reviews, reviews);
    assert_eq!(w.mutations, vec!["resolve PRRT_demo1".to_string()]);
}

#[tokio::test]
async fn ac_16_2_resolution_ou_reouverture_interdite_bloquee_avec_motif() {
    let mut world = World::recette(false);
    world.threads[0].can_resolve = false;
    let forge = FakeForge::new(world);
    let mut intent = Intent::new("r", PublicAction::Resolve { scope: thread_scope(), thread_id: "PRRT_demo1".into() }, 1_500);
    run(&forge, &mut intent).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.contains(&Refusal::CannotResolve)), "{:?}", intent.state);
    // Rouvrir un fil ouvert, résoudre un fil résolu : refusés, séparément.
    let mut intent = Intent::new("o", PublicAction::Reopen { scope: thread_scope(), thread_id: "PRRT_demo1".into() }, 1_500);
    run(&forge, &mut intent).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.contains(&Refusal::AlreadyOpen)), "{:?}", intent.state);
    let mut intent = Intent::new("s", PublicAction::Resolve { scope: thread_scope(), thread_id: "PRRT_demo2".into() }, 1_500);
    run(&forge, &mut intent).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.contains(&Refusal::AlreadyResolved)), "{:?}", intent.state);
    // Un fil inconnu.
    let mut intent = Intent::new("u", PublicAction::Resolve { scope: thread_scope(), thread_id: "PRRT_nope".into() }, 1_500);
    run(&forge, &mut intent).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.contains(&Refusal::ThreadNotFound)), "{:?}", intent.state);
    assert_eq!(mutations(&forge), 0);
}

#[tokio::test]
async fn la_reouverture_est_une_action_distincte_qui_vise_le_fil_exact() {
    let forge = FakeForge::new(World::recette(false));
    let mut intent = Intent::new("o", PublicAction::Reopen { scope: thread_scope(), thread_id: "PRRT_demo2".into() }, 1_500);
    run(&forge, &mut intent).await.expect("exécutée");
    assert!(matches!(&intent.state, IntentState::Confirmed { .. }), "{:?}", intent.state);
    let w = forge.world();
    assert!(!w.threads[1].resolved);
    assert!(!w.threads[0].resolved && w.threads[2].outdated && !w.threads[2].resolved);
    assert_eq!(w.mutations, vec!["reopen PRRT_demo2".to_string()]);
}

#[tokio::test]
async fn une_reponse_a_son_propre_recu_et_ne_resout_pas_le_fil() {
    let forge = FakeForge::new(World::recette(false));
    forge.world().cut_reply.push_back(Cut::LoseAck);
    let mut intent = Intent::new(
        "p",
        PublicAction::Reply { scope: thread_scope(), thread_id: "PRRT_demo1".into(), comment_id: 701, body: "Done in the next commit.".into() },
        1_500,
    );
    run(&forge, &mut intent).await.expect("exécutée");
    let IntentState::Confirmed { receipt } = &intent.state else { panic!("{:?}", intent.state) };
    let w = forge.world();
    let added = w.threads[0].comments.last().expect("réponse");
    assert_eq!(receipt.remote_id, added.id.to_string());
    assert_eq!(added.body, "Done in the next commit.");
    assert_eq!(w.threads[0].comments.len(), 2);
    assert!(!w.threads[0].resolved);
    assert_eq!(w.mutations.len(), 1);
}

#[tokio::test]
async fn une_reponse_identique_plus_ancienne_ne_confirme_pas_un_envoi_perdu() {
    let mut world = World::recette(false);
    world.threads[0].comments.push(super::double::FakeComment {
        id: 800,
        user: "synth-user".into(),
        path: "src/App.tsx".into(),
        line: 6,
        side: "RIGHT".into(),
        start_line: None,
        body: "Done.".into(),
    });
    world.cut_reply.push_back(Cut::LostBeforeEffect);
    let forge = FakeForge::new(world);
    let mut intent = Intent::new(
        "p",
        PublicAction::Reply { scope: thread_scope(), thread_id: "PRRT_demo1".into(), comment_id: 701, body: "Done.".into() },
        1_500,
    );
    run(&forge, &mut intent).await.expect("exécutée");
    assert!(matches!(&intent.state, IntentState::Unknown { .. }), "{:?}", intent.state);
    // Une réponse visant un autre premier commentaire est refusée : ce n'est pas ce fil.
    let mut intent = Intent::new(
        "q",
        PublicAction::Reply { scope: thread_scope(), thread_id: "PRRT_demo1".into(), comment_id: 702, body: "x".into() },
        1_500,
    );
    run(&forge, &mut intent).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.contains(&Refusal::ThreadMismatch)), "{:?}", intent.state);
}

#[tokio::test]
async fn le_transport_de_production_refuse_toute_mutation_sans_rien_lancer() {
    assert!(PublicForge::production().can_write().is_err());
    let forge = FakeForge::new(World::recette(false));
    let public = PublicForge::injected(&forge, tools()).without_writes("refused for the test".into());
    let mut intent = Intent::new("i", PublicAction::Review(preview(ReviewEvent::Comment, two_notes())), 1_500);
    execute(&public, &mut intent, &current(), &HashSet::new(), 2_000, |_| {}).await.expect("vérifiée");
    assert!(matches!(&intent.state, IntentState::Refused { refusals, .. } if matches!(refusals.as_slice(), [Refusal::TransportRefused(_)])), "{:?}", intent.state);
    assert_eq!(forge.world().requests.len(), 0);
}

#[test]
fn les_doubles_de_recette_exigent_automation_harness_simule_et_variable_dediee() {
    use RecetteVariant::*;
    assert_eq!(recette_allowed(true, Some("mock"), Some("recette")), Some(OtherAccount));
    assert_eq!(recette_allowed(true, Some("mock"), Some("recette-auteur")), Some(Author));
    assert_eq!(recette_allowed(false, Some("mock"), Some("recette")), None);
    assert_eq!(recette_allowed(true, None, Some("recette")), None);
    assert_eq!(recette_allowed(true, Some("kernel"), Some("recette")), None);
    assert_eq!(recette_allowed(true, Some("mock"), None), None);
    assert_eq!(recette_allowed(true, Some("mock"), Some("review")), None);
    #[cfg(not(feature = "automation"))]
    assert!(PublicForge::recette().is_none());
}

#[tokio::test]
async fn une_seule_action_publique_a_la_fois_par_pr() {
    let forge = FakeForge::new(World::recette(false));
    let s = thread_scope();
    let public = PublicForge::injected(&forge, tools());
    let flight = public.take_flight(&s.key()).expect("libre");
    let mut intent = Intent::new("i", PublicAction::Resolve { scope: s.clone(), thread_id: "PRRT_demo1".into() }, 1_500);
    let (now, none) = (current(), HashSet::new());
    let busy = execute(&public, &mut intent, &now, &none, 2_000, |_| {}).await;
    assert_eq!(busy, Err(Refusal::Busy));
    assert!(matches!(intent.state, IntentState::Prepared));
    assert_eq!(forge.world().requests.len(), 0);
    drop(flight);
    execute(&public, &mut intent, &now, &none, 2_000, |_| {}).await.expect("exécutée");
    assert!(matches!(intent.state, IntentState::Confirmed { .. }));
}

#[test]
fn seules_les_commandes_prevues_passent() {
    let t = tools();
    let req = |args: &[&str], stdin: Option<&str>| {
        let mut r = ExecRequest::new("inser-test:gh-review", std::env::temp_dir())
            .args(args.iter().map(|a| a.to_string()));
        r.stdin = stdin.map(|s| s.as_bytes().to_vec());
        r
    };
    let get = |e: &str| req(&["api", "--method", "GET", "--hostname", "github.com", "--include", e], None);
    let post = |e: &str, s: &str| req(&["api", "--method", "POST", "--hostname", "github.com", "--include", e, "--input", "-"], Some(s));
    let head = recette_head();
    for ok in [
        get("user"),
        get("repos/acme/app"),
        get("repos/acme/app/pulls/12"),
        get("repos/acme/app/pulls/12/files?per_page=100&page=3"),
        get("repos/acme/app/pulls/12/reviews?per_page=100&page=1"),
        get("repos/acme/app/pulls/12/comments?sort=created&direction=desc&per_page=100&page=30"),
        get("repos/acme/app/pulls/12/reviews/9001/comments?per_page=100&page=1"),
        post("repos/acme/app/pulls/12/reviews", &format!(r#"{{"commit_id":"{head}","event":"APPROVE","body":"","comments":[]}}"#)),
        post("repos/acme/app/pulls/12/comments/701/replies", r#"{"body":"ok"}"#),
        req(&["api", "graphql", "--hostname", "github.com", "--include", "-f", &format!("query={THREAD_QUERY}"), "-f", "id=PRRT_demo1"], None),
        req(&["api", "graphql", "--hostname", "github.com", "--include", "-f", &format!("query={RESOLVE_MUTATION}"), "-f", "id=PRRT_demo1"], None),
        req(&["api", "graphql", "--hostname", "github.com", "--include", "-f", &format!("query={REOPEN_MUTATION}"), "-f", "id=PRRT_demo1"], None),
    ] {
        assert_eq!(allowed(&t, &ok), Ok(()), "{:?}", ok.args);
    }
    for refused in [
        req(&["api", "--method", "DELETE", "--hostname", "github.com", "--include", "repos/acme/app/pulls/12/reviews/1"], None),
        req(&["api", "--method", "PUT", "--hostname", "github.com", "--include", "repos/acme/app/pulls/12/merge", "--input", "-"], Some("{}")),
        get("repos/acme/app/pulls/12/merge"),
        get("repos/acme/app/pulls/12/files?per_page=100&page=99"),
        get("repos/acme/app/pulls/12/comments?sort=created&direction=desc&per_page=100&page=31"),
        get("repos/acme/app/pulls/12/comments?per_page=100&page=1"),
        get("repos/acme/app/pulls/12/comments"),
        get("https://evil.example/user"),
        req(&["api", "--method", "GET", "--hostname", "ghe.example", "--include", "user"], None),
        post("repos/acme/app/pulls/12/reviews", r#"{"event":"APPROVE","commit_id":"abc"}"#),
        post("repos/acme/app/pulls/12/reviews", &format!(r#"{{"commit_id":"{head}","event":"DISMISS"}}"#)),
        post("repos/acme/app/pulls/12/reviews", &format!(r#"{{"commit_id":"{head}","event":"APPROVE","extra":1}}"#)),
        post("repos/acme/app/pulls/12/comments/701/replies", r#"{"body":"ok","in_reply_to":3}"#),
        post("repos/acme/app/issues/12/comments", r#"{"body":"ok"}"#),
        req(&["api", "--method", "POST", "--hostname", "github.com", "--include", "repos/acme/app/pulls/12/reviews", "-f", "event=APPROVE"], None),
        req(&["api", "graphql", "--hostname", "github.com", "--include", "-f", "query=mutation{mergePullRequest(input:{}){clientMutationId}}", "-f", "id=PRRT_demo1"], None),
        req(&["api", "graphql", "--hostname", "github.com", "--include", "-f", &format!("query={RESOLVE_MUTATION}"), "-f", "id=bad id"], None),
    ] {
        assert!(allowed(&t, &refused).is_err(), "{:?}", refused.args);
    }
    let mut other = get("user");
    other.program = "gh".into();
    assert!(allowed(&t, &other).is_err());
}

#[test]
fn le_diff_donne_les_lignes_commentables_par_cote_et_plage() {
    let map = DiffMap::from_files([("src/App.tsx".to_string(), Some(super::double::APP_PATCH.to_string())), ("bin".to_string(), None)]);
    let a = |side, start, line| NoteAnchor { path: "src/App.tsx".into(), side, start_line: start, line };
    assert!(map.allows(&a(NoteSide::Right, None, 8)));
    assert!(map.allows(&a(NoteSide::Right, Some(2), 7)));
    assert!(map.allows(&a(NoteSide::Left, None, 2)));
    assert!(!map.allows(&a(NoteSide::Left, None, 7)));
    assert!(!map.allows(&a(NoteSide::Right, None, 9)));
    assert!(!map.allows(&a(NoteSide::Right, Some(7), 2)));
    assert!(!map.allows(&NoteAnchor { path: "bin".into(), side: NoteSide::Right, start_line: None, line: 1 }));
    assert!(parse_patch("pas un diff").is_none());
}

#[test]
fn la_relance_garde_les_intentions_et_rend_l_envoi_en_cours_a_verifier() {
    let dir = tempfile::tempdir().expect("dossier");
    let path = dir.path().join("public-reviews.json");
    assert_eq!(load_ledger(&path).expect("absent"), Ledger::default());
    let mut sending = Intent::new("i", PublicAction::Resolve { scope: thread_scope(), thread_id: "PRRT_demo1".into() }, 1);
    sending.state = IntentState::Sending;
    let ledger = Ledger { version: LEDGER_VERSION, intents: vec![sending], ..Ledger::default() };
    save_ledger(&path, &ledger).expect("écrit");
    let mut back = load_ledger(&path).expect("relu");
    back.after_restart();
    assert!(matches!(back.intents[0].state, IntentState::Unknown { .. }));
    assert!(back.intents[0].blocks_resend());
    // Un fichier illisible n'est jamais écrasé.
    std::fs::write(&path, b"{oops").expect("écrit");
    assert!(load_ledger(&path).is_err());
    assert_eq!(std::fs::read(&path).expect("lu"), b"{oops");
}

/// « En cours » est écrit avant toute commande : une intention restée « préparée » n'est pas partie. Si elle porte
/// pourtant la trace d'un envoi, rien ne se devine.
#[test]
fn la_relance_ne_rend_modifiable_que_ce_qui_n_est_pas_parti() {
    let prepared = Intent::new("i", PublicAction::Resolve { scope: thread_scope(), thread_id: "PRRT_demo1".into() }, 1);
    let after = |mut intent: Intent| {
        intent.after_restart();
        intent
    };
    let free = after(prepared.clone());
    assert!(matches!(free.state, IntentState::Failed { .. }) && !free.blocks_resend(), "{:?}", free.state);
    for traced in [Intent { drafts: vec![11], ..prepared.clone() }, Intent { baseline: vec!["9".into()], ..prepared }] {
        let kept = after(traced);
        assert!(matches!(kept.state, IntentState::Unknown { .. }), "{:?}", kept.state);
    }
}

#[test]
fn les_motifs_sont_en_anglais_puis_en_francais() {
    for r in [Refusal::OwnPullRequest, Refusal::NoPermission, Refusal::LineNotCommentable, Refusal::CannotResolve, Refusal::AlreadySent, Refusal::HeadMoved("3434bbb".into())] {
        let en = with_language(Language::English, || r.text());
        let fr = with_language(Language::French, || r.text());
        assert!(!en.is_empty() && !fr.is_empty() && en != fr, "{r:?}");
    }
    assert_eq!(with_language(Language::English, || Refusal::OwnPullRequest.text()), "You authored this pull request: GitHub does not let you approve it or request changes");
    assert_eq!(with_language(Language::French, || Refusal::OwnPullRequest.text()), "Tu es l’auteur de cette pull request : GitHub ne te laisse ni l’approuver ni y demander des changements");
}

#[test]
fn un_texte_trompeur_ou_vide_est_refuse_avant_l_apercu() {
    assert_eq!(body_refusal("", true), Some(Refusal::EmptyBody));
    assert_eq!(body_refusal("", false), None);
    assert_eq!(body_refusal("ok\u{202e}evil", false), Some(Refusal::UnsafeText));
    assert_eq!(body_refusal(&"x".repeat(MAX_BODY + 1), false), Some(Refusal::BodyTooLong));
    assert_eq!(body_refusal("multi\nline\tok", true), None);
}
