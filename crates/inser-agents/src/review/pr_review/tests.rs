//! T079 · Brouillon public isolé, aperçu à usage unique, revalidation et rapprochement des reçus
//! sans écraser une édition parallèle. Logique pure : aucune forge, aucun réseau.

use super::*;
use crate::compose::drafts::Draft;
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_discussions::DiscussionKey;
use inser_core::session_panel::pr_link::PrRef;
use inser_core::session_panel::pr_review::{NoteSide, Receipt};

const PRIVATE: &str = "PRIVATE-AGENT-NOTE do not publish";

fn head() -> String {
    format!("1212aaa{}", "2".repeat(33))
}

fn scope() -> Scope {
    let pr = PrRef::github("acme", "app", 12).expect("PR");
    let key = DiscussionKey::new(pr, "synth-user", &head()).expect("clé");
    Scope::new(&key, "main", "task-a", "profile-test").expect("portée")
}

fn anchor(line: u32) -> NoteAnchor {
    NoteAnchor { path: "src/App.tsx".into(), side: NoteSide::Right, start_line: None, line }
}

/// Un brouillon avec deux notes destinées à GitHub, un corps et un verdict.
fn desk_with_two_notes() -> (Desk, String, String, String) {
    let mut desk = Desk::default();
    let key = scope().key();
    let n1 = desk.add_note(&key, anchor(2), "Rename this.");
    let n2 = desk.add_note(&key, anchor(7), "Add a test here.");
    desk.set_body(&key, "Please address both notes.");
    desk.set_event(&key, Some(ReviewEvent::RequestChanges));
    (desk, key, n1, n2)
}

fn receipt(notes: Vec<(String, u64)>) -> Receipt {
    Receipt { remote_id: "9001".into(), url: "https://github.com/acme/app/pull/12#pullrequestreview-9001".into(), notes, at_ms: 3 }
}

#[test]
fn ac_16_1_le_brouillon_prive_reste_hors_de_l_apercu_et_inchange() {
    let private = Draft::text(PRIVATE);
    let (mut desk, key, n1, n2) = desk_with_two_notes();
    let preview = desk.preview_review(&key, scope(), 1).expect("aperçu");
    assert_eq!(preview.scope.account, "synth-user");
    assert_eq!(preview.scope.head_sha, head());
    assert_eq!(preview.event, ReviewEvent::RequestChanges);
    assert_eq!(preview.notes.iter().map(|n| n.id.clone()).collect::<Vec<_>>(), vec![n1, n2]);
    let intent = desk.confirm(&preview.id, 2).expect("intention");
    let json = serde_json::to_string(&intent).expect("json");
    assert!(!json.contains(PRIVATE));
    assert_eq!(private, Draft::text(PRIVATE));
    // Les clés du brouillon public ne peuvent pas désigner un brouillon de fil.
    assert!(key.starts_with("github.com/"));
}

#[test]
fn seules_les_notes_cochees_entrent_dans_l_apercu() {
    let (mut desk, key, n1, n2) = desk_with_two_notes();
    let n3 = desk.add_note(&key, anchor(3), "Not now.");
    desk.select_note(&key, &n3, false);
    let preview = desk.preview_review(&key, scope(), 1).expect("aperçu");
    assert_eq!(preview.notes.iter().map(|n| n.id.clone()).collect::<Vec<_>>(), vec![n1, n2]);
}

#[test]
fn un_apercu_ne_sert_qu_une_fois_et_une_edition_le_perime() {
    let (mut desk, key, n1, _) = desk_with_two_notes();
    let preview = desk.preview_review(&key, scope(), 1).expect("aperçu");
    desk.confirm(&preview.id, 2).expect("intention");
    assert_eq!(desk.confirm(&preview.id, 3), Err(DeskRefusal::Used));

    let (mut desk, key, _, _) = desk_with_two_notes();
    let preview = desk.preview_review(&key, scope(), 1).expect("aperçu");
    desk.edit_note(&key, &n1, "Changed after the preview.");
    assert_eq!(desk.confirm(&preview.id, 2), Err(DeskRefusal::Stale));
    // Changer de verdict périme aussi l'aperçu : trois verdicts distincts, aucun réemploi.
    let preview = desk.preview_review(&key, scope(), 3).expect("aperçu");
    desk.set_event(&key, Some(ReviewEvent::Approve));
    assert_eq!(desk.confirm(&preview.id, 4), Err(DeskRefusal::Stale));
    let approve = desk.preview_review(&key, scope(), 5).expect("aperçu");
    assert_eq!(approve.event, ReviewEvent::Approve);
    assert_ne!(approve.id, preview.id);
}

#[test]
fn sans_verdict_ou_avec_un_texte_invalide_pas_d_apercu() {
    let mut desk = Desk::default();
    let key = scope().key();
    desk.add_note(&key, anchor(2), "Note.");
    assert_eq!(desk.preview_review(&key, scope(), 1), Err(DeskRefusal::NoVerdict));
    desk.set_event(&key, Some(ReviewEvent::Comment));
    assert!(matches!(desk.preview_review(&key, scope(), 1), Err(DeskRefusal::Content(_))), "le corps est exigé");
    desk.set_body(&key, "ok\u{202e}");
    assert!(matches!(desk.preview_review(&key, scope(), 1), Err(DeskRefusal::Content(_))));
}

#[test]
fn ac_16_1_un_recu_retire_les_notes_publiees_mais_garde_une_edition_parallele() {
    let (mut desk, key, n1, n2) = desk_with_two_notes();
    let preview = desk.preview_review(&key, scope(), 1).expect("aperçu");
    let mut intent = desk.confirm(&preview.id, 2).expect("intention");
    // Pendant l'envoi, n2 est modifiée et une nouvelle note est ajoutée.
    desk.edit_note(&key, &n2, "Edited while sending.");
    let n3 = desk.add_note(&key, anchor(4), "Later.");
    intent.state = IntentState::Confirmed { receipt: receipt(vec![(n1.clone(), 11), (n2.clone(), 12)]) };
    desk.record(&intent);
    let draft = desk.draft(&key).expect("brouillon");
    let ids: Vec<&str> = draft.notes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, [n2.as_str(), n3.as_str()]);
    let kept = &draft.notes[0];
    assert_eq!(kept.body, "Edited while sending.");
    assert_eq!(kept.published_as, Some(12));
    assert!(!kept.selected, "une version publiée existe : rien n'est recoché d'office");
    assert!(draft.body.is_empty() && draft.event.is_none());
    // Enregistrer deux fois le même reçu ne retire rien de plus.
    desk.record(&intent);
    assert_eq!(desk.draft(&key).expect("brouillon").notes.len(), 2);
}

#[test]
fn ac_16_3_publication_partielle_les_notes_manquantes_restent_locales() {
    let (mut desk, key, n1, n2) = desk_with_two_notes();
    let preview = desk.preview_review(&key, scope(), 1).expect("aperçu");
    let mut intent = desk.confirm(&preview.id, 2).expect("intention");
    intent.state = IntentState::Partial { receipt: receipt(vec![(n1, 11)]), missing: vec![n2.clone()] };
    desk.record(&intent);
    let draft = desk.draft(&key).expect("brouillon");
    assert_eq!(draft.notes.len(), 1);
    assert_eq!(draft.notes[0].id, n2);
    assert!(draft.notes[0].selected);
    // Aucun renvoi automatique : il faut un nouvel aperçu, qui ne reprend que la note manquante.
    desk.set_event(&key, Some(ReviewEvent::Comment));
    desk.set_body(&key, "Missing note.");
    let again = desk.preview_review(&key, scope(), 3).expect("aperçu");
    assert_eq!(again.notes.len(), 1);
}

#[test]
fn ac_16_2_un_refus_laisse_les_notes_editables_avec_leur_motif() {
    let (mut desk, key, n1, n2) = desk_with_two_notes();
    let preview = desk.preview_review(&key, scope(), 1).expect("aperçu");
    let mut intent = desk.confirm(&preview.id, 2).expect("intention");
    intent.state = IntentState::Refused { refusals: vec![Refusal::OwnPullRequest], notes: vec![(n2.clone(), Refusal::LineNotCommentable)] };
    desk.record(&intent);
    let draft = desk.draft(&key).expect("brouillon");
    assert_eq!(draft.notes.len(), 2);
    assert_eq!(draft.refusals, vec![Refusal::OwnPullRequest]);
    assert_eq!(draft.note_refusals.get(&n2), Some(&Refusal::LineNotCommentable));
    desk.edit_note(&key, &n2, "Moved to a valid line.");
    desk.move_note(&key, &n2, anchor(8));
    let draft = desk.draft(&key).expect("brouillon");
    assert!(!draft.note_refusals.contains_key(&n2), "le motif disparaît avec la correction");
    assert_eq!(draft.notes.iter().find(|n| n.id == n1).map(|n| n.body.as_str()), Some("Rename this."));
}

#[test]
fn ac_16_3_un_etat_indetermine_interdit_un_nouvel_envoi_de_la_meme_pr() {
    let (mut desk, key, n1, n2) = desk_with_two_notes();
    let preview = desk.preview_review(&key, scope(), 1).expect("aperçu");
    let mut intent = desk.confirm(&preview.id, 2).expect("intention");
    intent.state = IntentState::Unknown { reason: "lost".into(), absent_reads: 0 };
    desk.record(&intent);
    assert!(desk.blocking(&key).is_some());
    assert!(matches!(desk.preview_review(&key, scope(), 3), Err(DeskRefusal::Unverified(_))));
    assert!(matches!(desk.preview_resolve(&key, scope(), "PRRT_demo1", 3), Err(DeskRefusal::Unverified(_))));
    // Sans lecture de contrôle infructueuse, pas d'abandon possible.
    assert_eq!(desk.dismiss_unknown(&intent.id), Err(DeskRefusal::NotChecked));
    // La relecture retrouve la revue : elle n'apparaît qu'une fois et les notes sont retirées.
    intent.state = IntentState::Confirmed { receipt: receipt(vec![(n1, 11), (n2, 12)]) };
    desk.record(&intent);
    assert!(desk.blocking(&key).is_none());
    assert_eq!(desk.ledger.intents.iter().filter(|i| i.id == intent.id).count(), 1);
    assert!(desk.draft(&key).expect("brouillon").notes.is_empty());
    assert_eq!(desk.claimed("other"), ["9001".to_string(), "11".into(), "12".into()].into_iter().collect());
}

#[test]
fn un_abandon_explicite_apres_verification_garde_le_brouillon() {
    let (mut desk, key, _, _) = desk_with_two_notes();
    let preview = desk.preview_review(&key, scope(), 1).expect("aperçu");
    let mut intent = desk.confirm(&preview.id, 2).expect("intention");
    intent.state = IntentState::Unknown { reason: "lost".into(), absent_reads: 1 };
    desk.record(&intent);
    desk.dismiss_unknown(&intent.id).expect("abandon");
    assert!(desk.blocking(&key).is_none());
    assert_eq!(desk.draft(&key).expect("brouillon").notes.len(), 2);
    assert!(matches!(desk.ledger.intents[0].state, IntentState::Failed { .. }));
}

#[test]
fn reponse_resolution_et_reouverture_sont_des_apercus_separes() {
    let (mut desk, key, _, _) = desk_with_two_notes();
    desk.set_reply(&key, "PRRT_demo1", "Done in the next commit.");
    let reply = desk.preview_reply(&key, scope(), "PRRT_demo1", 701, 1).expect("aperçu");
    let resolve = desk.preview_resolve(&key, scope(), "PRRT_demo1", 1).expect("aperçu");
    let reopen = desk.preview_reopen(&key, scope(), "PRRT_demo2", 1).expect("aperçu");
    assert!(reply != resolve && resolve != reopen);
    let intent = desk.confirm(&reply, 2).expect("intention");
    assert!(matches!(&intent.action, PublicAction::Reply { body, comment_id: 701, .. } if body == "Done in the next commit."));
    // Une action à la fois par PR : la résolution attend la fin de la réponse.
    assert_eq!(desk.confirm(&resolve, 2), Err(DeskRefusal::Busy));
    let mut done = intent.clone();
    done.state = IntentState::Confirmed { receipt: Receipt { remote_id: "9100".into(), url: String::new(), notes: vec![], at_ms: 3 } };
    desk.record(&done);
    let resolved = desk.confirm(&resolve, 4).expect("intention");
    assert!(matches!(resolved.action, PublicAction::Resolve { .. }));
    // La réponse publiée est retirée du brouillon ; le corps et les notes de revue restent.
    let draft = desk.draft(&key).expect("brouillon");
    assert!(!draft.replies.contains_key("PRRT_demo1"));
    assert_eq!(draft.notes.len(), 2);
    assert_eq!(draft.body, "Please address both notes.");
    // Une réponse vide n'a pas d'aperçu.
    assert!(matches!(desk.preview_reply(&key, scope(), "PRRT_demo3", 703, 5), Err(DeskRefusal::Content(_))));
}

#[test]
fn la_relance_rend_un_envoi_en_cours_bloquant() {
    let (mut desk, key, _, _) = desk_with_two_notes();
    let preview = desk.preview_review(&key, scope(), 1).expect("aperçu");
    let mut intent = desk.confirm(&preview.id, 2).expect("intention");
    intent.state = IntentState::Sending;
    desk.record(&intent);
    let ledger = desk.ledger.clone();
    let reopened = Desk::from_ledger(ledger);
    assert!(matches!(reopened.ledger.intents[0].state, IntentState::Unknown { .. }));
    assert!(reopened.blocking(&key).is_some());
}

#[test]
fn les_motifs_du_brouillon_sont_traduits() {
    for r in [DeskRefusal::NoVerdict, DeskRefusal::Stale, DeskRefusal::Used, DeskRefusal::Busy, DeskRefusal::NotChecked] {
        let en = with_language(Language::English, || r.text());
        let fr = with_language(Language::French, || r.text());
        assert!(!en.is_empty() && en != fr, "{r:?}");
    }
}
