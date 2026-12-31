//! US16 · Accord explicite après aperçu, journal par profil et reçu relu, sur la forge factice
//! ([`super::super::double`]) et des dossiers temporaires neufs. Aucune commande réelle : le
//! transport « production » est rejoué avec un lanceur injecté.

use std::collections::HashSet;

use super::*;
use crate::i18n::{Language, with_language};
use crate::session_panel::pr_discussions::DiscussionKey;
use crate::session_panel::pr_link::{ForgeTools, PrRef};
use crate::session_panel::pr_review::double::{Cut, FakeForge, World, recette_head};
use crate::session_panel::pr_review::{
    Current, Intent, IntentState, NoteAnchor, NoteSide, PublicAction, PublicForge, PublicNote, Refusal, ReviewEvent, ReviewPreview, Scope,
    execute,
};

/// Un texte du brouillon privé : il ne doit jamais partir vers la forge ni entrer au journal.
const PRIVATE: &str = "PRIVATE-AGENT-NOTE do not publish";
const PROFILE: &str = "profile-test";

fn tools() -> ForgeTools {
    ForgeTools { gh: "inser-test:gh-review".into(), git: "inser-test:git".into(), glab: Default::default() }
}

fn scope() -> Scope {
    let pr = PrRef::github("acme", "app", 12).expect("PR");
    let key = DiscussionKey::new(pr, "synth-user", &recette_head()).expect("clé");
    Scope::new(&key, "main", "task-a", PROFILE).expect("portée")
}

fn current() -> Current {
    Current { session: "task-a".into(), profile: PROFILE.into() }
}

fn note(id: &str, line: u32, body: &str) -> PublicNote {
    PublicNote {
        id: id.into(),
        anchor: NoteAnchor { path: "src/App.tsx".into(), side: NoteSide::Right, start_line: None, line },
        body: body.into(),
    }
}

fn two_notes() -> Vec<PublicNote> {
    vec![note("n1", 2, "Rename this."), note("n2", 7, "Add a test here.")]
}

fn preview(event: ReviewEvent, notes: Vec<PublicNote>) -> ReviewPreview {
    ReviewPreview {
        id: "preview-1".into(),
        scope: scope(),
        event,
        body: "Please address both notes.".into(),
        notes,
        created_at_ms: 900,
    }
}

fn review(id: &str, event: ReviewEvent, notes: Vec<PublicNote>) -> Intent {
    Intent::new(id, PublicAction::Review(preview(event, notes)), 1_000)
}

/// L'accord donné sur l'aperçu affiché, avec la limite affichée.
fn grant(intent: &Intent, at: i64) -> Consent {
    let preview_id = match &intent.action {
        PublicAction::Review(p) => p.id.clone(),
        _ => format!("preview-{}", intent.id),
    };
    Consent::grant(&preview_id, &intent.action, LIMITS_VERSION, at)
}

/// Le transport de production (mutations refusées sans accord), lanceur injecté.
fn prod(fake: &FakeForge) -> PublicForge<'_> {
    PublicForge::production_injected(fake, tools())
}

fn journal(dir: &tempfile::TempDir) -> Journal {
    Journal::open(dir.path(), PROFILE).expect("journal")
}

fn posts(fake: &FakeForge) -> Vec<serde_json::Value> {
    fake.world()
        .requests
        .iter()
        .filter(|r| r.contains("--method POST"))
        .map(|r| serde_json::from_str(r.split_once('\n').expect("corps").1).expect("JSON"))
        .collect()
}

fn mutations(fake: &FakeForge) -> usize {
    fake.world().mutations.len()
}

fn refused_with(intent: &Intent, pred: impl Fn(&Refusal) -> bool) -> bool {
    matches!(&intent.state, IntentState::Refused { refusals, .. } if refusals.iter().any(pred))
}

#[tokio::test]
async fn production_sans_accord_exact_reste_refusee_sans_aucune_commande() {
    // La machine réelle : mutations refusées, aucune commande lancée par ces deux appels.
    assert!(PublicForge::production().can_write().is_err());
    assert!(PublicForge::production().writes_with_consent());

    let fake = FakeForge::new(World::recette(false));
    let forge = prod(&fake);
    assert!(forge.can_write().is_err());
    // L'ancienne voie, sans accord ni journal : toujours refusée.
    let mut intent = review("i0", ReviewEvent::RequestChanges, two_notes());
    execute(&forge, &mut intent, &current(), &HashSet::new(), 2_000, |_| {}).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| matches!(r, Refusal::TransportRefused(_))), "{:?}", intent.state);

    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    // Accord donné sur un autre contenu (corps modifié après l'aperçu).
    let mut intent = review("i1", ReviewEvent::RequestChanges, two_notes());
    let mut shown = preview(ReviewEvent::RequestChanges, two_notes());
    shown.body = "Another body".into();
    let consent = Consent::grant("preview-1", &PublicAction::Review(shown), LIMITS_VERSION, 1_000);
    execute_consented(&forge, &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::ConsentMismatch), "{:?}", intent.state);
    // Une note de plus que l'aperçu.
    let mut intent = review("i2", ReviewEvent::Comment, two_notes());
    let shown = review("x", ReviewEvent::Comment, vec![note("n1", 2, "Rename this.")]);
    execute_consented(&forge, &j, &mut intent, &grant(&shown, 1_000), &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::ConsentMismatch), "{:?}", intent.state);
    // Un autre verdict que celui de l'aperçu.
    let mut intent = review("i3", ReviewEvent::Approve, vec![]);
    let shown = review("x", ReviewEvent::Comment, vec![]);
    execute_consented(&forge, &j, &mut intent, &grant(&shown, 1_000), &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::ConsentMismatch), "{:?}", intent.state);
    // Accord trop ancien ou daté du futur.
    let mut intent = review("i4", ReviewEvent::Comment, vec![]);
    let consent = grant(&intent, 1_000);
    execute_consented(&forge, &j, &mut intent, &consent, &current(), 1_000 + CONSENT_TTL_MS + 1).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::ConsentExpired), "{:?}", intent.state);
    let mut intent = review("i5", ReviewEvent::Comment, vec![]);
    let consent = grant(&intent, 5_000);
    execute_consented(&forge, &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::ConsentExpired), "{:?}", intent.state);
    // La limite de GitHub n'a pas été montrée avec cet aperçu.
    let mut intent = review("i6", ReviewEvent::Comment, vec![]);
    let consent = Consent::grant("preview-1", &intent.action, 0, 1_000);
    execute_consented(&forge, &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::LimitsNotShown), "{:?}", intent.state);
    // Un accord lié à un autre aperçu.
    let mut intent = review("i7", ReviewEvent::Comment, vec![]);
    let consent = Consent::grant("preview-other", &intent.action, LIMITS_VERSION, 1_000);
    execute_consented(&forge, &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::ConsentMismatch), "{:?}", intent.state);
    // Mutations coupées explicitement : l'accord ne les rouvre pas.
    let off = prod(&fake).without_writes("off for the test".into());
    assert!(!off.writes_with_consent());
    let mut intent = review("i8", ReviewEvent::Comment, vec![]);
    let consent = grant(&intent, 1_000);
    execute_consented(&off, &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| matches!(r, Refusal::TransportRefused(_))), "{:?}", intent.state);

    assert_eq!(fake.world().requests.len(), 0, "aucune commande, pas même une lecture");
    assert!(j.entries().expect("journal").is_empty(), "rien n'est journalisé sans accord valide");
}

#[tokio::test]
async fn ac_16_1_accord_exact_publie_seulement_les_deux_notes_et_garde_un_recu_relu() {
    let fake = FakeForge::new(World::recette(false));
    let forge = prod(&fake);
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    let private_draft = PRIVATE.to_string();
    let mut intent = review("intent-1", ReviewEvent::RequestChanges, two_notes());
    let consent = grant(&intent, 1_000);
    execute_consented(&forge, &j, &mut intent, &consent, &current(), 2_000).await.expect("exécutée");
    let IntentState::Confirmed { receipt } = &intent.state else { panic!("{:?}", intent.state) };
    assert_eq!(receipt.notes.len(), 2);
    {
        let w = fake.world();
        assert_eq!(w.mutations.len(), 1);
        let r = w.reviews.last().expect("revue");
        assert_eq!(receipt.remote_id, r.id.to_string());
        assert_eq!((r.user.as_str(), r.state.as_str(), r.commit.as_str()), ("synth-user", "CHANGES_REQUESTED", recette_head().as_str()));
        let bodies: Vec<&str> = r.comments.iter().map(|c| c.body.as_str()).collect();
        assert_eq!(bodies, ["Rename this.", "Add a test here."]);
    }
    // Exactement l'aperçu : SHA relu, verdict explicite, deux notes, rien d'autre.
    let sent = posts(&fake);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["commit_id"], recette_head());
    assert_eq!(sent[0]["event"], "REQUEST_CHANGES");
    assert_eq!(sent[0]["body"], "Please address both notes.");
    assert_eq!(sent[0]["comments"].as_array().map(Vec::len), Some(2));
    assert!(fake.world().requests.iter().all(|r| !r.contains(PRIVATE)));
    // Le reçu persiste, relu depuis le disque par une autre ouverture du journal.
    let back = Journal::open(dir.path(), PROFILE).expect("relu");
    let entries = back.entries().expect("entrées");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].intent, intent);
    assert_eq!(entries[0].consent, consent);
    assert_eq!(entries[0].digest, action_digest(&intent.action));
    assert!(std::fs::read_dir(dir.path().join(JOURNAL_DIR).join("entries"))
        .expect("entrées")
        .flatten()
        .all(|e| !std::fs::read_to_string(e.path()).unwrap_or_default().contains(PRIVATE)));
    assert_eq!(private_draft, PRIVATE);
}

#[tokio::test]
async fn sc_016_trois_verdicts_avec_accord_ne_publient_que_l_apercu_confirme() {
    for (event, api, state) in [
        (ReviewEvent::Comment, "COMMENT", "COMMENTED"),
        (ReviewEvent::Approve, "APPROVE", "APPROVED"),
        (ReviewEvent::RequestChanges, "REQUEST_CHANGES", "CHANGES_REQUESTED"),
    ] {
        let fake = FakeForge::new(World::recette(false));
        let forge = prod(&fake);
        let dir = tempfile::tempdir().expect("dossier");
        let j = journal(&dir);
        let before = fake.world().reviews.clone();
        let threads = fake.world().threads.clone();
        let mut intent = review("v", event, vec![note("n1", 3, "Only this note.")]);
        let consent = grant(&intent, 1_000);
        execute_consented(&forge, &j, &mut intent, &consent, &current(), 2_000).await.expect("exécutée");
        assert!(matches!(intent.state, IntentState::Confirmed { .. }), "{event:?} {:?}", intent.state);
        let sent = posts(&fake);
        assert_eq!(sent.len(), 1);
        let keys: Vec<&String> = sent[0].as_object().expect("objet").keys().collect();
        assert_eq!(keys.len(), 4, "{keys:?}");
        assert_eq!((sent[0]["event"].as_str(), sent[0]["commit_id"].as_str()), (Some(api), Some(recette_head().as_str())));
        let w = fake.world();
        assert_eq!(&w.reviews[..before.len()], &before[..]);
        let r = w.reviews.last().expect("revue");
        assert_eq!((r.state.as_str(), r.comments.len(), r.comments[0].body.as_str()), (state, 1, "Only this note."));
        assert_eq!(w.threads, threads, "aucun fil touché par une revue");
    }
}

#[tokio::test]
async fn ac_16_2_avec_accord_l_auteur_et_les_droits_restent_verifies_avant_l_effet() {
    let fake = FakeForge::new(World::recette(true));
    let forge = prod(&fake);
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    let mut intent = review("a", ReviewEvent::Approve, two_notes());
    let consent = grant(&intent, 1_000);
    execute_consented(&forge, &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::OwnPullRequest), "{:?}", intent.state);
    // Le contenu reste tel quel et l'entrée refusée ne bloque rien.
    let PublicAction::Review(kept) = &intent.action else { panic!() };
    assert_eq!(kept.notes, two_notes());
    assert!(matches!(j.entries().expect("entrées")[0].intent.state, IntentState::Refused { .. }));

    let mut world = World::recette(false);
    world.permissions = None;
    let fake2 = FakeForge::new(world);
    let mut intent = review("b", ReviewEvent::RequestChanges, vec![]);
    let consent = grant(&intent, 1_000);
    execute_consented(&prod(&fake2), &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::PermissionUnknown), "{:?}", intent.state);

    let fake3 = FakeForge::new(World::recette(false));
    fake3.world().head = format!("3434bbb{}", "4".repeat(33));
    let mut intent = review("c", ReviewEvent::Comment, two_notes());
    let consent = grant(&intent, 1_000);
    execute_consented(&prod(&fake3), &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| matches!(r, Refusal::HeadMoved(_))), "{:?}", intent.state);
    assert_eq!(mutations(&fake) + mutations(&fake2) + mutations(&fake3), 0);
}

#[tokio::test]
async fn un_echec_de_sauvegarde_avant_l_effet_n_envoie_rien() {
    // Le journal disparaît : aucune lecture, aucun envoi.
    let fake = FakeForge::new(World::recette(false));
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    std::fs::remove_dir_all(dir.path().join(JOURNAL_DIR)).expect("supprimé");
    let mut intent = review("s1", ReviewEvent::Comment, two_notes());
    let consent = grant(&intent, 1_000);
    execute_consented(&prod(&fake), &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| matches!(r, Refusal::StorageUnavailable(_))), "{:?}", intent.state);
    assert_eq!(fake.world().requests.len(), 0);

    // L'écriture « en cours » échoue après la relecture : rien ne part, l'entrée reste non bloquante.
    let fake = FakeForge::new(World::recette(false));
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    j.fail_next(Stage::Sending);
    let mut intent = review("s2", ReviewEvent::Comment, two_notes());
    let consent = grant(&intent, 1_000);
    execute_consented(&prod(&fake), &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| matches!(r, Refusal::StorageUnavailable(_))), "{:?}", intent.state);
    assert_eq!(mutations(&fake), 0);
    assert!(fake.world().reads > 0, "la relecture a eu lieu");
    let entries = j.entries().expect("entrées");
    assert!(!entries[0].blocks(), "{:?}", entries[0].intent.state);
    // Un nouvel aperçu confirmé part ensuite normalement.
    let mut again = review("s3", ReviewEvent::Comment, two_notes());
    let consent = grant(&again, 2_500);
    execute_consented(&prod(&fake), &j, &mut again, &consent, &current(), 3_000).await.expect("exécutée");
    assert!(matches!(again.state, IntentState::Confirmed { .. }), "{:?}", again.state);
    assert_eq!(mutations(&fake), 1);

    // La création exclusive de l'entrée échoue : rien ne part.
    let fake = FakeForge::new(World::recette(false));
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    j.fail_next(Stage::Begin);
    let mut intent = review("s4", ReviewEvent::Comment, vec![]);
    let consent = grant(&intent, 1_000);
    execute_consented(&prod(&fake), &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| matches!(r, Refusal::StorageUnavailable(_))), "{:?}", intent.state);
    assert_eq!(fake.world().requests.len(), 0);
}

#[tokio::test]
async fn ac_16_3_accuse_perdu_puis_relance_une_seule_revue_et_aucun_renvoi() {
    let fake = FakeForge::new(World::recette(false));
    {
        let mut w = fake.world();
        w.cut_review.push_back(Cut::LoseAck);
        w.fail_reads_after_mutation = 1_000;
    }
    let forge = prod(&fake);
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    let prepared = review("intent-1", ReviewEvent::RequestChanges, two_notes());
    let consent = grant(&prepared, 1_000);
    let mut intent = prepared.clone();
    execute_consented(&forge, &j, &mut intent, &consent, &current(), 2_000).await.expect("exécutée");
    assert!(matches!(intent.state, IntentState::Unknown { .. }), "{:?}", intent.state);
    assert_eq!(intent.forge_url(), "https://github.com/acme/app/pull/12");
    drop(j);

    // Relance : le journal relu montre « À vérifier ».
    let j = journal(&dir);
    let ledger = j.ledger().expect("journal");
    assert_eq!(ledger.intents.len(), 1);
    assert!(ledger.intents[0].blocks_resend());
    // La même intention, reprise d'une copie « préparée » : jamais renvoyée.
    let mut again = prepared.clone();
    assert_eq!(execute_consented(&forge, &j, &mut again, &consent, &current(), 3_000).await, Err(Refusal::AlreadySent));
    assert_eq!(again.state, IntentState::Prepared);
    // Un nouvel aperçu identique : bloqué tant que le premier n'est pas vérifié.
    let mut other = review("intent-2", ReviewEvent::RequestChanges, two_notes());
    let consent2 = grant(&other, 3_000);
    assert!(matches!(execute_consented(&forge, &j, &mut other, &consent2, &current(), 3_100).await, Err(Refusal::Unresolved(_))));
    // L'ancienne relecture sans journal ne revient pas en arrière.
    assert_eq!(mutations(&fake), 1);

    // La forge répond de nouveau : la relecture confirme une seule revue, et la persiste.
    fake.world().fail_reads_after_mutation = 0;
    let checked = recheck_consented(&forge, &j, "intent-1", 4_000).await.expect("relue");
    let IntentState::Confirmed { receipt } = &checked.state else { panic!("{:?}", checked.state) };
    assert_eq!(receipt.notes.len(), 2);
    let w = fake.world();
    assert_eq!(w.mutations.len(), 1);
    assert_eq!(w.reviews.iter().filter(|r| r.user == "synth-user").count(), 1);
    drop(w);
    let j2 = journal(&dir);
    let entries = j2.entries().expect("entrées");
    let first = entries.iter().find(|e| e.intent.id == "intent-1").expect("entrée");
    assert_eq!(first.intent, checked);
    assert!(entries.iter().all(|e| e.intent.id != "intent-2"), "le deuxième aperçu n'a rien journalisé");
}

#[tokio::test]
async fn une_interruption_apres_l_effet_laisse_a_verifier_puis_se_rapproche() {
    // Le reçu ne peut pas être écrit après l'effet : l'entrée reste « en cours », jamais renvoyée.
    let fake = FakeForge::new(World::recette(false));
    let forge = prod(&fake);
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    j.fail_next(Stage::Settle);
    let mut intent = Intent::new(
        "reply-1",
        PublicAction::Reply { scope: scope(), thread_id: "PRRT_demo1".into(), comment_id: 701, body: "Done in the next commit.".into() },
        1_000,
    );
    let consent = grant(&intent, 1_000);
    execute_consented(&forge, &j, &mut intent, &consent, &current(), 2_000).await.expect("exécutée");
    assert!(matches!(intent.state, IntentState::Unknown { .. }), "{:?}", intent.state);
    assert_eq!(mutations(&fake), 1);
    let on_disk = j.entries().expect("entrées");
    assert_eq!(on_disk[0].intent.state, IntentState::Sending);
    drop(j);
    // Redémarrage : « À vérifier », aucun renvoi, puis rapprochement de la réponse publiée.
    let j = journal(&dir);
    assert!(matches!(j.ledger().expect("journal").intents[0].state, IntentState::Unknown { .. }));
    let mut again = Intent::new("reply-1", intent.action.clone(), 1_000);
    assert_eq!(execute_consented(&forge, &j, &mut again, &consent, &current(), 3_000).await, Err(Refusal::AlreadySent));
    let checked = recheck_consented(&forge, &j, "reply-1", 4_000).await.expect("relue");
    let IntentState::Confirmed { receipt } = &checked.state else { panic!("{:?}", checked.state) };
    let w = fake.world();
    let added = w.threads[0].comments.last().expect("réponse");
    assert_eq!(receipt.remote_id, added.id.to_string());
    assert_eq!(w.threads[0].comments.len(), 2, "une seule réponse");
    assert!(!w.threads[0].resolved, "répondre ne résout pas");
    assert_eq!(w.mutations.len(), 1);
}

#[tokio::test]
async fn deux_fenetres_ou_deux_processus_n_envoient_jamais_deux_fois() {
    let fake = FakeForge::new(World::recette(false));
    let forge = prod(&fake);
    let dir = tempfile::tempdir().expect("dossier");
    let a = journal(&dir);
    let b = journal(&dir);
    // Un autre processus tient la PR : refus immédiat, aucune commande.
    let held = b.lock_scope(&scope()).expect("verrou");
    let mut win_a = review("win-a", ReviewEvent::Comment, two_notes());
    let consent_a = grant(&win_a, 1_000);
    assert_eq!(execute_consented(&forge, &a, &mut win_a, &consent_a, &current(), 2_000).await, Err(Refusal::Busy));
    assert_eq!(win_a.state, IntentState::Prepared);
    assert_eq!(fake.world().requests.len(), 0);
    drop(held);

    // Deux fenêtres confirment le même aperçu au même moment.
    let mut win_b = review("win-b", ReviewEvent::Comment, two_notes());
    let consent_b = grant(&win_b, 1_000);
    execute_consented(&forge, &a, &mut win_a, &consent_a, &current(), 2_000).await.expect("exécutée");
    assert!(matches!(win_a.state, IntentState::Confirmed { .. }), "{:?}", win_a.state);
    execute_consented(&forge, &b, &mut win_b, &consent_b, &current(), 2_100).await.expect("vérifiée");
    assert!(refused_with(&win_b, |r| *r == Refusal::StaleConsent), "{:?}", win_b.state);
    // Le second processus reprend la même intention : déjà envoyée.
    let mut same = review("win-a", ReviewEvent::Comment, two_notes());
    assert_eq!(execute_consented(&forge, &b, &mut same, &consent_a, &current(), 2_200).await, Err(Refusal::AlreadySent));
    assert_eq!(mutations(&fake), 1);
    assert_eq!(fake.world().reviews.iter().filter(|r| r.user == "synth-user").count(), 1);
}

/// US50 · cause de `relue: Busy` sous charge (`ac_16_3_…`) : la publication rend le verrou de la PR
/// puis la relecture le reprend, pendant qu'un enfant lancé par un autre fil (git, terminal) garde
/// encore une copie du descripteur. Le verrou rendu est libre aussitôt ; tant qu'il est tenu,
/// l'autre fenêtre reste refusée sans aucune commande.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn verrou_de_la_pr_rendu_est_libre_meme_si_un_enfant_garde_une_copie_du_descripteur() {
    use crate::file_lock::testing::ForkedChild;
    let fake = FakeForge::new(World::recette(false));
    let forge = prod(&fake);
    let dir = tempfile::tempdir().expect("dossier");
    let a = journal(&dir);
    let b = journal(&dir);
    let held = a.lock_scope(&scope()).expect("verrou");
    let child = ForkedChild::hold();
    assert_eq!(b.lock_scope(&scope()).err(), Some(Refusal::Busy), "verrou tenu : l'autre fenêtre est refusée");
    drop(held);
    // Sans déverrouillage explicite, la copie héritée refuse ici (`Busy`) : l'enfant la garde.
    let retaken = b.lock_scope(&scope()).expect("verrou rendu, copie héritée encore ouverte");
    assert_eq!(a.lock_scope(&scope()).err(), Some(Refusal::Busy), "repris : de nouveau exclusif");
    drop(retaken);
    // Le chemin de l'échec observé : une publication juste après le rendu, copie encore ouverte.
    let mut intent = review("apres-rendu", ReviewEvent::Comment, two_notes());
    let consent = grant(&intent, 1_000);
    execute_consented(&forge, &b, &mut intent, &consent, &current(), 2_000).await.expect("publication menée, copie héritée encore ouverte");
    child.release();
    assert!(matches!(intent.state, IntentState::Confirmed { .. }), "{:?}", intent.state);
    assert_eq!(mutations(&fake), 1);
}

#[tokio::test]
async fn un_2xx_sans_effet_ou_un_contenu_altere_n_est_jamais_confirme() {
    for cut in [Cut::AckWithoutEffect, Cut::Tamper] {
        let fake = FakeForge::new(World::recette(false));
        fake.world().cut_review.push_back(cut);
        let dir = tempfile::tempdir().expect("dossier");
        let j = journal(&dir);
        let mut intent = review("t", ReviewEvent::Approve, vec![]);
        let consent = grant(&intent, 1_000);
        execute_consented(&prod(&fake), &j, &mut intent, &consent, &current(), 2_000).await.expect("exécutée");
        assert!(matches!(intent.state, IntentState::Unknown { .. }), "{cut:?} {:?}", intent.state);
        assert!(j.entries().expect("entrées")[0].blocks());
        assert_eq!(mutations(&fake), 1);
    }
}

#[tokio::test]
async fn liberer_un_envoi_incertain_exige_deux_relectures_sans_trace() {
    let fake = FakeForge::new(World::recette(false));
    fake.world().cut_review.push_back(Cut::LostBeforeEffect);
    let forge = prod(&fake);
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    let mut intent = review("l", ReviewEvent::Approve, vec![]);
    let consent = grant(&intent, 1_000);
    execute_consented(&forge, &j, &mut intent, &consent, &current(), 2_000).await.expect("exécutée");
    assert!(matches!(intent.state, IntentState::Unknown { absent_reads: 1, .. }), "{:?}", intent.state);
    assert_eq!(j.release_unverified("l", 2_500).map(|_| ()), Err(Refusal::StillUnverified));
    let checked = recheck_consented(&forge, &j, "l", 3_000).await.expect("relue");
    assert!(matches!(checked.state, IntentState::Unknown { absent_reads: 2, .. }), "{:?}", checked.state);
    let released = j.release_unverified("l", 3_500).expect("libérée");
    assert!(matches!(released.state, IntentState::Failed { .. }));
    assert!(!j.entries().expect("entrées")[0].blocks());
    // Un nouvel aperçu confirmé peut alors partir, une fois.
    let mut next = review("l2", ReviewEvent::Approve, vec![]);
    let consent = grant(&next, 4_000);
    execute_consented(&forge, &j, &mut next, &consent, &current(), 4_100).await.expect("exécutée");
    assert!(matches!(next.state, IntentState::Confirmed { .. }), "{:?}", next.state);
    assert_eq!(mutations(&fake), 2);
    assert_eq!(fake.world().reviews.iter().filter(|r| r.user == "synth-user").count(), 1);
}

#[tokio::test]
async fn sc_016_resolution_avec_accord_et_accuse_perdu_n_altere_aucun_autre_fil() {
    let fake = FakeForge::new(World::recette(false));
    fake.world().cut_resolve.push_back(Cut::LoseAck);
    let others = fake.world().threads[1..].to_vec();
    let reviews = fake.world().reviews.clone();
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    let mut intent = Intent::new("r", PublicAction::Resolve { scope: scope(), thread_id: "PRRT_demo1".into() }, 1_000);
    let consent = grant(&intent, 1_000);
    execute_consented(&prod(&fake), &j, &mut intent, &consent, &current(), 2_000).await.expect("exécutée");
    assert!(matches!(&intent.state, IntentState::Confirmed { receipt } if receipt.remote_id == "PRRT_demo1"), "{:?}", intent.state);
    {
        let w = fake.world();
        assert!(w.threads[0].resolved);
        assert_eq!(&w.threads[1..], &others[..]);
        assert_eq!(w.reviews, reviews);
        assert_eq!(w.mutations, vec!["resolve PRRT_demo1".to_string()]);
    }
    assert_eq!(j.entries().expect("entrées")[0].intent, intent);
    // Une réouverture interdite reste bloquée avec son motif, même avec un accord.
    let mut world = World::recette(false);
    world.threads[1].can_unresolve = false;
    let fake = FakeForge::new(world);
    // Un accord donné avant la résolution publiée sur la même PR est périmé.
    let mut stale = Intent::new("o0", PublicAction::Reopen { scope: scope(), thread_id: "PRRT_demo2".into() }, 1_000);
    let consent = grant(&stale, 1_000);
    execute_consented(&prod(&fake), &j, &mut stale, &consent, &current(), 2_500).await.expect("vérifiée");
    assert!(refused_with(&stale, |r| *r == Refusal::StaleConsent), "{:?}", stale.state);
    let mut intent = Intent::new("o", PublicAction::Reopen { scope: scope(), thread_id: "PRRT_demo2".into() }, 3_000);
    let consent = grant(&intent, 3_000);
    execute_consented(&prod(&fake), &j, &mut intent, &consent, &current(), 3_100).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::CannotReopen), "{:?}", intent.state);
    assert_eq!(mutations(&fake), 0);
}

#[tokio::test]
async fn un_journal_altere_plus_recent_ou_d_un_autre_profil_bloque_tout() {
    let fake = FakeForge::new(World::recette(false));
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    let entries = dir.path().join(JOURNAL_DIR).join("entries");
    // Entrée illisible.
    std::fs::write(entries.join("bad.json"), b"{oops").expect("écrit");
    let mut intent = review("j1", ReviewEvent::Comment, vec![]);
    let consent = grant(&intent, 1_000);
    execute_consented(&prod(&fake), &j, &mut intent, &consent, &current(), 2_000).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| matches!(r, Refusal::StorageUnavailable(_))), "{:?}", intent.state);
    assert_eq!(std::fs::read(entries.join("bad.json")).expect("lu"), b"{oops", "jamais écrasée");
    std::fs::remove_file(entries.join("bad.json")).expect("retirée");

    // Entrée modifiée hors d'Inser : l'empreinte ne correspond plus.
    let mut ok = review("j2", ReviewEvent::Comment, vec![]);
    let consent = grant(&ok, 1_000);
    execute_consented(&prod(&fake), &j, &mut ok, &consent, &current(), 2_000).await.expect("exécutée");
    let path = entries.join("j2.json");
    let text = std::fs::read_to_string(&path).expect("lu");
    std::fs::write(&path, text.replace("Please address both notes.", "Tampered")).expect("écrit");
    assert!(matches!(j.entries(), Err(Refusal::StorageUnavailable(_))));
    std::fs::write(&path, text.replace("\"version\": 1", "\"version\": 99")).expect("écrit");
    assert!(matches!(j.entries(), Err(Refusal::StorageUnavailable(_))));
    std::fs::write(&path, &text).expect("rétabli");
    assert!(j.entries().is_ok());

    // Un journal d'un autre profil.
    let other = Journal::open(dir.path(), "other-profile").expect("journal");
    let mut intent = review("j3", ReviewEvent::Comment, vec![]);
    let consent = grant(&intent, 3_000);
    let before = fake.world().requests.len();
    execute_consented(&prod(&fake), &other, &mut intent, &consent, &current(), 3_100).await.expect("vérifiée");
    assert!(refused_with(&intent, |r| *r == Refusal::ScopeMismatch), "{:?}", intent.state);
    assert_eq!(fake.world().requests.len(), before);
}

#[tokio::test]
async fn une_tete_qui_bouge_juste_apres_l_effet_est_signalee_dans_le_recu() {
    let fake = FakeForge::new(World::recette(false));
    let moved = format!("5656ccc{}", "6".repeat(33));
    fake.world().head_after_mutation = Some(moved.clone());
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    let mut intent = review("h", ReviewEvent::Approve, vec![]);
    let consent = grant(&intent, 1_000);
    execute_consented(&prod(&fake), &j, &mut intent, &consent, &current(), 2_000).await.expect("exécutée");
    assert!(matches!(intent.state, IntentState::Confirmed { .. }), "{:?}", intent.state);
    let entry = &j.entries().expect("entrées")[0];
    assert_eq!(entry.head_after.as_deref(), Some(moved.as_str()));
    assert_eq!(fake.world().reviews.last().expect("revue").commit, recette_head(), "la revue vise le SHA consenti");
}

#[test]
fn le_journal_exige_un_dossier_de_profil_reel() {
    assert!(matches!(Journal::open(Path::new("relative/profile"), PROFILE), Err(Refusal::StorageUnavailable(_))));
    let dir = tempfile::tempdir().expect("dossier");
    assert!(matches!(Journal::open(&dir.path().join("missing"), PROFILE), Err(Refusal::StorageUnavailable(_))));
    assert!(matches!(Journal::open(dir.path(), " "), Err(Refusal::StorageUnavailable(_))));
    #[cfg(unix)]
    {
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(dir.path(), &link).expect("lien");
        assert!(matches!(Journal::open(&link, PROFILE), Err(Refusal::StorageUnavailable(_))));
    }
    assert!(Journal::open(dir.path(), PROFILE).is_ok());
}

#[test]
fn la_limite_et_les_motifs_sont_en_anglais_puis_en_francais() {
    let s = scope();
    let en = with_language(Language::English, || publish_limits(&s));
    let fr = with_language(Language::French, || publish_limits(&s));
    assert!(en.contains("1212aaa") && fr.contains("1212aaa"));
    assert!(en.contains("does not guarantee") && fr.contains("ne garantit"), "{en} / {fr}");
    for r in [
        Refusal::ConsentMismatch,
        Refusal::ConsentExpired,
        Refusal::LimitsNotShown,
        Refusal::StaleConsent,
        Refusal::StillUnverified,
        Refusal::Unresolved("https://github.com/acme/app/pull/12".into()),
        Refusal::StorageUnavailable("x".into()),
    ] {
        let en = with_language(Language::English, || r.text());
        let fr = with_language(Language::French, || r.text());
        assert!(!en.is_empty() && !fr.is_empty() && en != fr, "{r:?}");
    }
    let refused = with_language(Language::English, || PublicForge::production().can_write().unwrap_err());
    assert!(refused.contains("agreement"), "{refused}");
}

#[test]
fn l_empreinte_couvre_chaque_element_de_l_apercu() {
    let base = PublicAction::Review(preview(ReviewEvent::Comment, two_notes()));
    let d = action_digest(&base);
    assert_eq!(d.len(), 64);
    assert_eq!(d, action_digest(&base.clone()));
    let variants = [
        PublicAction::Review(ReviewPreview { event: ReviewEvent::Approve, ..preview(ReviewEvent::Comment, two_notes()) }),
        PublicAction::Review(ReviewPreview { body: "x".into(), ..preview(ReviewEvent::Comment, two_notes()) }),
        PublicAction::Review(preview(ReviewEvent::Comment, vec![note("n1", 2, "Rename this.")])),
        PublicAction::Review(preview(ReviewEvent::Comment, vec![note("n1", 2, "Rename this."), note("n2", 8, "Add a test here.")])),
        PublicAction::Review(ReviewPreview { scope: Scope { account: "other".into(), ..scope() }, ..preview(ReviewEvent::Comment, two_notes()) }),
        PublicAction::Review(ReviewPreview { scope: Scope { head_sha: "f".repeat(40), ..scope() }, ..preview(ReviewEvent::Comment, two_notes()) }),
    ];
    for v in variants {
        assert_ne!(action_digest(&v), d, "{v:?}");
    }
}

/// Une forge qui répond jusqu'à `at`, puis plus jamais. L'action reste suspendue là ; l'abandonner rend le verrou, comme
/// la fermeture d'Inser.
struct Halted<'a> {
    forge: &'a FakeForge,
    at: fn(&crate::backend::ExecRequest) -> bool,
}

#[async_trait::async_trait]
impl crate::session_panel::pr_link::ForgeRunner for Halted<'_> {
    async fn exec(&self, request: &crate::backend::ExecRequest) -> Result<crate::backend::ExecOutput, crate::backend::BackendError> {
        if (self.at)(request) {
            std::future::pending::<()>().await;
        }
        self.forge.exec(request).await
    }
}

const LAB: &str = "gitlab.exemple.org";

fn lab_tools() -> ForgeTools {
    ForgeTools { glab: crate::session_panel::forge::glab::GlabTools { program: "glab".into(), hosts: vec![LAB.into()], off: vec![] }, ..tools() }
}

fn lab_scope() -> Scope {
    let key = DiscussionKey::new(PrRef::gitlab(LAB, "equipe/outils/app", 12).expect("MR"), "synth-user", &recette_head()).expect("clé");
    Scope::new(&key, "main", "task-a", PROFILE).expect("portée")
}

fn shown(j: &Journal) -> (Vec<IntentState>, Vec<String>) {
    let ledger = j.ledger().expect("journal");
    (ledger.intents.into_iter().map(|i| i.state).collect(), ledger.unsent)
}

/// Inser fermé pendant la vérification : rien n'est parti, la revue redevient modifiable. Tant que l'autre Inser
/// vérifie, sa revue reste la sienne. GitHub et GitLab.
#[tokio::test]
async fn une_fermeture_avant_l_envoi_libere_la_revue_mais_pas_celle_d_un_autre_inser() {
    for scope in [scope(), lab_scope()] {
        let fake = FakeForge::new(World::recette(false));
        let halted = Halted { forge: &fake, at: |_| true };
        let forge = PublicForge::production_injected(&halted, lab_tools());
        let dir = tempfile::tempdir().expect("dossier");
        let (a, b) = (journal(&dir), journal(&dir));
        let mut intent = Intent::new("intent-1", PublicAction::Review(ReviewPreview { scope, ..preview(ReviewEvent::Comment, two_notes()) }), 1_000);
        let (consent, current) = (grant(&intent, 1_000), current());
        {
            let mut run = Box::pin(execute_consented(&forge, &a, &mut intent, &consent, &current, 2_000));
            assert!(futures::poll!(&mut run).is_pending());
            assert_eq!(shown(&b), (vec![IntentState::Prepared], vec![]), "l'autre Inser vérifie encore");
            assert_eq!(recheck_consented(&prod(&fake), &b, "intent-1", 2_100).await, Err(Refusal::Busy));
        }
        let (states, unsent) = shown(&b);
        assert!(matches!(states[0], IntentState::Failed { .. }), "{states:?}");
        assert_eq!(unsent, ["intent-1"]);
        let checked = recheck_consented(&prod(&fake), &b, "intent-1", 3_000).await.expect("relue");
        assert_eq!(checked.state, states[0]);
        assert_eq!(fake.world().requests.len(), 0, "aucune commande, même de lecture");
    }
}

/// Le même arrêt, une fois « en cours » écrit : rien ne prouve que rien n'est parti.
#[tokio::test]
async fn un_autre_inser_qui_envoie_n_est_pas_un_arret_et_un_arret_pendant_l_envoi_reste_a_verifier() {
    let fake = FakeForge::new(World::recette(false));
    let halted = Halted { forge: &fake, at: |r| r.args.iter().any(|a| a == "POST") };
    let forge = PublicForge::production_injected(&halted, tools());
    let dir = tempfile::tempdir().expect("dossier");
    let (a, b) = (journal(&dir), journal(&dir));
    let mut intent = review("intent-1", ReviewEvent::Comment, two_notes());
    let (consent, current) = (grant(&intent, 1_000), current());
    {
        let mut run = Box::pin(execute_consented(&forge, &a, &mut intent, &consent, &current, 2_000));
        assert!(futures::poll!(&mut run).is_pending());
        assert_eq!(shown(&b), (vec![IntentState::Sending], vec![]), "il envoie encore");
    }
    let (states, unsent) = shown(&b);
    assert!(matches!(states[0], IntentState::Unknown { .. }) && unsent.is_empty(), "{states:?}");
}

/// Une revue abandonnée, puis une autre en cours sur la même PR : seule la dernière tient le verrou.
#[tokio::test]
async fn une_revue_abandonnee_ne_passe_pas_pour_celle_qui_part() {
    let fake = FakeForge::new(World::recette(false));
    let halted = Halted { forge: &fake, at: |_| true };
    let forge = PublicForge::production_injected(&halted, tools());
    let dir = tempfile::tempdir().expect("dossier");
    let (a, b) = (journal(&dir), journal(&dir));
    let current = current();
    let (mut first, mut second) = (review("intent-1", ReviewEvent::Comment, two_notes()), review("intent-2", ReviewEvent::Comment, two_notes()));
    let (one, two) = (grant(&first, 1_000), grant(&second, 2_500));
    assert!(futures::poll!(Box::pin(execute_consented(&forge, &a, &mut first, &one, &current, 2_000))).is_pending());
    {
        let mut run = Box::pin(execute_consented(&forge, &a, &mut second, &two, &current, 3_000));
        assert!(futures::poll!(&mut run).is_pending());
        let (states, unsent) = shown(&b);
        assert!(matches!(states.as_slice(), [IntentState::Failed { .. }, IntentState::Prepared]), "{states:?}");
        assert_eq!(unsent, ["intent-1"]);
    }
    // Repartie de zéro, elle ne part qu'une fois.
    let mut third = review("intent-3", ReviewEvent::Comment, two_notes());
    let consent = grant(&third, 4_000);
    execute_consented(&prod(&fake), &b, &mut third, &consent, &current, 4_000).await.expect("exécutée");
    assert!(matches!(third.state, IntentState::Confirmed { .. }), "{:?}", third.state);
    assert_eq!(mutations(&fake), 1);
}

/// Sans verrou lisible, rien ne dit si un autre Inser envoie : « À vérifier ». Le verrou revenu, la revue se libère.
#[tokio::test]
async fn sans_verrou_lisible_une_revue_preparee_reste_a_verifier() {
    let fake = FakeForge::new(World::recette(false));
    let halted = Halted { forge: &fake, at: |_| true };
    let forge = PublicForge::production_injected(&halted, tools());
    let dir = tempfile::tempdir().expect("dossier");
    let j = journal(&dir);
    let mut intent = review("intent-1", ReviewEvent::Comment, two_notes());
    let (consent, current) = (grant(&intent, 1_000), current());
    assert!(futures::poll!(Box::pin(execute_consented(&forge, &j, &mut intent, &consent, &current, 2_000))).is_pending());
    let lock = fs::read_dir(dir.path().join(JOURNAL_DIR).join("locks")).expect("verrous").next().expect("un verrou").expect("lu").path();
    fs::remove_file(&lock).expect("retiré");
    fs::create_dir(&lock).expect("illisible");
    let (states, unsent) = shown(&j);
    assert!(matches!(states[0], IntentState::Unknown { .. }) && unsent.is_empty(), "{states:?}");
    assert!(matches!(recheck_consented(&prod(&fake), &j, "intent-1", 3_000).await, Err(Refusal::StorageUnavailable(_))));
    fs::remove_dir(&lock).expect("retiré");
    let checked = recheck_consented(&prod(&fake), &j, "intent-1", 4_000).await.expect("relue");
    assert!(matches!(checked.state, IntentState::Failed { .. }), "{:?}", checked.state);
    assert_eq!(shown(&j).1, ["intent-1"]);
    assert_eq!(fake.world().requests.len(), 0);
}
