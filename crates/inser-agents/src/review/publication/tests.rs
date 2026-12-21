//! T074, T075 · Reçus, admission des commandes et garde au clic, sur données synthétiques.

use super::*;
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_link::{PrRef, PublishedLink};
use serde_json::json;

const TASK: &str = "desk-1795940000000-pppppp";
const COMMIT: &str = "c0ffee1234567890c0ffee1234567890c0ffee12";

fn event(task: &str, kind: &str, payload: serde_json::Value) -> JournalEvent {
    JournalEvent { seq: 7, ts_ms: 1, task_id: task.into(), turn: None, kind: kind.into(), payload: payload.as_object().cloned().unwrap_or_default() }
}

fn published(extra: serde_json::Value) -> JournalEvent {
    let mut p = json!({"branch": "orcharness/remise", "commit": COMMIT, "base": "4f1c2a90d3e7", "checkpoint": "aaaaaaa1111",
        "remote": "https://github.com/acme/app.git", "files": ["a.rs", "b.rs"]});
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    event(TASK, "task.changes_published", p)
}

fn receipt(extra: serde_json::Value) -> PublishReceipt {
    receipt_of(&published(extra), TASK).expect("reçu")
}

fn snapshot(number: u64, draft: bool, state: &str, head: &str, account: &str) -> PrSnapshot {
    PrSnapshot {
        pr: PrRef::github("acme", "app", number).unwrap(),
        title: "Remise".into(),
        url: format!("https://github.com/acme/app/pull/{number}"),
        state: state.into(),
        is_draft: draft,
        base_ref: "main".into(),
        base_sha: None,
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        head_ref: "orcharness/remise".into(),
        head_sha: head.into(),
        observed_at_ms: 1,
        account: account.into(),
    }
}

fn verified(draft: bool) -> Reconciled {
    Reconciled::Verified { snapshot: snapshot(41, draft, "OPEN", COMMIT, "synth-user"), head: HeadState::AtReceipt }
}

fn absent() -> Reconciled {
    Reconciled::Absent { head_owner: "acme".into(), head_repo: "app".into(), account: "synth-user".into() }
}

fn facts<'a>(receipt: Option<&'a PublishReceipt>, reconciled: Option<&'a Reconciled>) -> PublicationFacts<'a> {
    PublicationFacts { flag: FlagState::On, diff_ready: true, receipt, reconciled, linked: false, writer: true }
}

#[test]
fn le_recu_appartient_a_sa_tache_et_distingue_brouillon_comparaison_et_echec() {
    let draft = receipt(json!({"pullRequest": {"kind": "draft", "url": "https://github.com/acme/app/pull/41"}}));
    assert_eq!(draft.link, PublishedLink::Pull(PrRef::github("acme", "app", 41).unwrap()));
    assert_eq!((draft.seq, draft.files, draft.task_id.as_str()), (7, 2, TASK));
    assert_eq!(receipt(json!({"pullRequest": {"kind": "compare", "url": "https://github.com/acme/app/compare/main...x"}})).link, PublishedLink::Compare);
    // Une adresse de comparaison annoncée comme brouillon n'est toujours pas une PR.
    assert_eq!(receipt(json!({"pullRequest": {"kind": "draft", "url": "https://github.com/acme/app/compare/x"}})).link, PublishedLink::Compare);
    assert_eq!(receipt(json!({"pullRequestError": "gh: HTTP 502"})).link, PublishedLink::Failed("gh: HTTP 502".into()));
    assert_eq!(receipt(json!({})).link, PublishedLink::Missing);
    // Une autre tâche, un autre événement : jamais repris.
    assert_eq!(receipt_of(&event("desk-autre", "task.changes_published", published(json!({})).payload.into()), TASK), None);
    assert_eq!(receipt_of(&event(TASK, "task.rebased", published(json!({})).payload.into()), TASK), None);
}

#[test]
fn publier_exige_la_capacite_et_aucun_recu() {
    let r = receipt(json!({"pullRequestError": "x"}));
    assert!(publish_blocked(FlagState::Off, None).unwrap().contains("changes.publish"));
    assert!(publish_blocked(FlagState::Pending, None).unwrap().contains("next harness start"));
    assert_eq!(publish_blocked(FlagState::Unknown, None), None);
    let again = publish_blocked(FlagState::On, Some(&r)).unwrap();
    assert!(again.contains("already published orcharness/remise (commit c0ffee1)") && again.contains("second commit and push"), "{again}");
    assert_eq!(admit(PublicationCommand::Publish, &facts(None, None)), Admission::Allowed);
    assert!(matches!(admit(PublicationCommand::Publish, &facts(Some(&r), None)), Admission::Refused(_)));
    assert!(matches!(admit(PublicationCommand::Publish, &PublicationFacts { flag: FlagState::Unknown, ..facts(None, None) }), Admission::Refused(_)));
    assert!(matches!(admit(PublicationCommand::Publish, &PublicationFacts { diff_ready: false, ..facts(None, None) }), Admission::Refused(_)));
}

/// AC-15.3 · Seule l'étape manquante : la PR existante est liée, jamais recréée ; créer seule
/// n'est admise que sur une absence prouvée ; avancer et passer en prêt restent repoussées.
#[test]
fn reprise_limitee_a_l_etape_manquante() {
    let r = receipt(json!({"pullRequestError": "gh: timeout"}));
    let (found, none, unknown) = (verified(true), absent(), Reconciled::Unknown("délai".into()));
    let several = Reconciled::Several(vec![snapshot(41, true, "OPEN", COMMIT, "u"), snapshot(42, true, "OPEN", COMMIT, "u")]);
    use PublicationCommand::*;
    assert_eq!(admit(LinkFound, &facts(Some(&r), Some(&found))), Admission::Allowed);
    assert!(matches!(admit(LinkFound, &PublicationFacts { linked: true, ..facts(Some(&r), Some(&found)) }), Admission::Refused(_)));
    for state in [None, Some(&unknown), Some(&several), Some(&none)] {
        assert!(matches!(admit(LinkFound, &facts(Some(&r), state)), Admission::Refused(_)), "{state:?}");
    }
    // Créer : jamais une seconde PR ; sans PR prouvée absente, rien.
    let Admission::Refused(e) = admit(CreatePullRequest, &facts(Some(&r), Some(&found))) else { panic!() };
    assert!(e.contains("acme/app#41 already exists"), "{e}");
    assert_eq!(admit(CreatePullRequest, &facts(Some(&r), Some(&none))), Admission::Allowed);
    assert!(matches!(admit(CreatePullRequest, &facts(Some(&r), Some(&unknown))), Admission::Refused(_)));
    assert!(matches!(admit(CreatePullRequest, &facts(Some(&r), Some(&several))), Admission::Refused(_)));
    assert!(matches!(admit(CreatePullRequest, &facts(Some(&r), None)), Admission::Refused(_)));
    // Avancer : jamais sur une branche bougée ; sinon repoussée, sans rebase automatique.
    let moved = Reconciled::Verified { snapshot: snapshot(41, true, "OPEN", "deadbeef", "u"), head: HeadState::Moved { remote: "deadbeef00".into() } };
    assert!(matches!(admit(UpdateBranch, &facts(Some(&r), Some(&moved))), Admission::Refused(e) if e.contains("moved on GitHub")));
    assert!(matches!(admit(UpdateBranch, &facts(Some(&r), Some(&found))), Admission::Deferred(e) if e.contains("without rewriting")));
    let closed = Reconciled::Verified { snapshot: snapshot(41, true, "CLOSED", COMMIT, "u"), head: HeadState::AtReceipt };
    assert!(matches!(admit(UpdateBranch, &facts(Some(&r), Some(&closed))), Admission::Refused(_)));
    // Prêt : repoussée, la PR reste en brouillon ; déjà prête : refusée.
    assert!(matches!(admit(MarkReady, &facts(Some(&r), Some(&found))), Admission::Deferred(e) if e.contains("stays a draft")));
    assert!(matches!(admit(MarkReady, &facts(Some(&r), Some(&verified(false)))), Admission::Refused(_)));
    assert!(matches!(admit(MarkReady, &facts(Some(&r), Some(&unknown))), Admission::Refused(_)));
}

/// AC-15.3 · Créer seulement la PR : statut, profil et preuve connus, sinon rien. Jamais de
/// republication, jamais sur une PR existante, une absence non prouvée ou un reçu incomplet.
#[test]
fn creer_seule_n_est_admise_que_dans_le_cas_sur() {
    use PublicationCommand::CreatePullRequest;
    let r = receipt(json!({"pullRequestError": "gh: timeout"}));
    let none = absent();
    let ok = facts(Some(&r), Some(&none));
    assert_eq!(admit(CreatePullRequest, &ok), Admission::Allowed);
    // Statut inconnu ou coupé.
    for flag in [FlagState::Unknown, FlagState::Off, FlagState::Pending] {
        assert!(matches!(admit(CreatePullRequest, &PublicationFacts { flag, ..ok }), Admission::Refused(_)), "{flag:?}");
    }
    // Profil ou outils GitHub non prouvés : repoussée, avec la raison.
    let Admission::Deferred(e) = admit(CreatePullRequest, &PublicationFacts { writer: false, ..ok }) else { panic!() };
    assert!(e.contains("profile"), "{e}");
    // Reçu sans commit complet, ou sans reçu : rien.
    let short = PublishReceipt { commit: "c0ffee1".into(), ..r.clone() };
    assert!(matches!(admit(CreatePullRequest, &facts(Some(&short), Some(&none))), Admission::Refused(_)));
    assert!(matches!(admit(CreatePullRequest, &facts(None, Some(&none))), Admission::Refused(_)));
    // L'accord ouvert vaut pour cet état : un autre profil ou une relecture différente l'annule.
    let pending = ask(CreatePullRequest, &ok).unwrap();
    assert_eq!(confirm(&pending, &ok), Ok(CreatePullRequest));
    assert!(confirm(&pending, &PublicationFacts { writer: false, ..ok }).is_err());
    let other = Reconciled::Absent { head_owner: "acme".into(), head_repo: "app".into(), account: "other-user".into() };
    assert!(confirm(&pending, &facts(Some(&r), Some(&other))).is_err());
    // Avancer la branche et passer en prêt restent indisponibles, même avec un écrivain.
    let found = verified(true);
    assert!(matches!(admit(PublicationCommand::UpdateBranch, &facts(Some(&r), Some(&found))), Admission::Deferred(_)));
    assert!(matches!(admit(PublicationCommand::MarkReady, &facts(Some(&r), Some(&found))), Admission::Deferred(_)));
    // Republier reste refusé.
    assert!(matches!(admit(PublicationCommand::Publish, &ok), Admission::Refused(_)));
}

/// La garde au clic : un accord vaut pour l'état vu à son ouverture.
#[test]
fn la_garde_au_clic_relit_l_etat() {
    let r = receipt(json!({"pullRequestError": "x"}));
    let found = verified(true);
    let pending = ask(PublicationCommand::LinkFound, &facts(Some(&r), Some(&found))).unwrap();
    assert_eq!(confirm(&pending, &facts(Some(&r), Some(&found))), Ok(PublicationCommand::LinkFound));
    // Nouvelle tête lue, autre compte, autre reçu, liaison faite ailleurs : à redonner.
    let pushed = Reconciled::Verified { snapshot: snapshot(41, true, "OPEN", "deadbeef", "synth-user"), head: HeadState::Moved { remote: "deadbeef".into() } };
    let other = Reconciled::Verified { snapshot: snapshot(41, true, "OPEN", COMMIT, "other-user"), head: HeadState::AtReceipt };
    let newer = PublishReceipt { seq: 8, ..r.clone() };
    for changed in [facts(Some(&r), Some(&pushed)), facts(Some(&r), Some(&other)), facts(Some(&newer), Some(&found)), PublicationFacts { linked: true, ..facts(Some(&r), Some(&found)) }] {
        assert!(confirm(&pending, &changed).unwrap_err().contains("changed since you opened"));
    }
    // Une commande non admise ne s'ouvre pas.
    assert!(matches!(ask(PublicationCommand::MarkReady, &facts(Some(&r), Some(&found))), Err(Admission::Deferred(_))));
}

/// AC-15.1, AC-15.2 · Le reçu distingue commit, push et PR, en anglais puis en français ; une PR
/// n'est annoncée qu'une fois relue.
#[test]
fn le_recu_en_anglais_et_en_francais() {
    let r = receipt(json!({"pullRequest": {"kind": "draft", "url": "https://github.com/acme/app/pull/41"}}));
    let en = with_language(Language::English, || receipt_lines(&r, None));
    assert_eq!(en[0], ReceiptLine { step: "Commit", text: "c0ffee1 · 2 files".into(), done: Some(true) });
    assert_eq!(en[1], ReceiptLine { step: "Push", text: "acme/app → orcharness/remise".into(), done: Some(true) });
    assert_eq!(en[2].text, "acme/app#41 announced by the harness · not verified yet");
    assert_eq!(en[2].done, None);
    let found = verified(true);
    let en = with_language(Language::English, || receipt_lines(&r, Some(&found)));
    assert_eq!(en[2].text, "acme/app#41 · draft · latest remote commit c0ffee1");
    assert_eq!(en[2].done, Some(true));
    let fr = with_language(Language::French, || receipt_lines(&r, Some(&found)));
    assert_eq!(fr[0].text, "c0ffee1 · 2 fichiers");
    assert_eq!(fr[2].text, "acme/app#41 · brouillon · dernier commit distant c0ffee1");
    // Comparaison, échec, absence prouvée : aucune PR annoncée.
    let compare = receipt(json!({"pullRequest": {"kind": "compare", "url": "https://github.com/acme/app/compare/x"}}));
    let lines = with_language(Language::English, || receipt_lines(&compare, None));
    assert_eq!(lines[2].text, "No pull request: only a comparison link was returned");
    let failed = receipt(json!({"pullRequestError": "gh: HTTP 502"}));
    let fr = with_language(Language::French, || receipt_lines(&failed, None));
    assert_eq!(fr[2].text, "Création échouée (gh: HTTP 502) · elle peut exister malgré tout");
    let none = absent();
    let lines = with_language(Language::English, || receipt_lines(&failed, Some(&none)));
    assert_eq!((lines[2].done, lines[2].text.as_str()), (Some(false), "Not created: GitHub has no pull request for this branch"));
    // Le lien de création vient des identités lues, seulement quand l'absence est prouvée.
    assert_eq!(create_link(&compare, Some(&none)).as_deref(), Some("https://github.com/acme/app/compare/orcharness/remise?expand=1"));
    assert_eq!(create_link(&compare, None), None);
    assert_eq!(create_link(&compare, Some(&Reconciled::Unknown("x".into()))), None);
    let unknown = with_language(Language::French, || receipt_lines(&failed, Some(&Reconciled::Unknown("délai".into()))));
    assert_eq!(unknown[2].text, "Non vérifiée (délai) · rien ne sera créé tant que GitHub n’a pas répondu");
    assert_eq!(with_language(Language::English, || destination_line(&r)), "orcharness/remise on acme/app · base 4f1c2a9");
}

/// SC-015 · Publication interrompue entre push et création : au terme de la reprise, une branche,
/// un commit initial et une seule PR vérifiée, toujours en brouillon faute d'accord admis.
#[test]
fn sc015_une_branche_un_commit_une_seule_pr_en_brouillon() {
    #[derive(Default, Debug, PartialEq)]
    struct Effects {
        commits: u32,
        pushes: u32,
        created: u32,
        ready: u32,
    }
    let mut effects = Effects::default();
    // Premier essai : commit et push faits, création perdue (la PR est née malgré l'erreur).
    effects.commits += 1;
    effects.pushes += 1;
    effects.created += 1;
    let r = receipt(json!({"pullRequestError": "gh: timeout"}));
    // Rechargement : republier est refusé avant tout appel.
    assert!(publish_blocked(FlagState::On, Some(&r)).is_some());
    // La forge relue retrouve la PR du couple de branches (lecture inser-core).
    let found = verified(true);
    let mut run = |command, facts: &PublicationFacts| match ask(command, facts).and_then(|p| confirm(&p, facts).map_err(Admission::Refused)) {
        Ok(PublicationCommand::Publish) => {
            effects.commits += 1;
            effects.pushes += 1;
        }
        Ok(PublicationCommand::CreatePullRequest) => effects.created += 1,
        Ok(PublicationCommand::MarkReady) => effects.ready += 1,
        Ok(PublicationCommand::UpdateBranch) => effects.pushes += 1,
        Ok(PublicationCommand::LinkFound) | Err(_) => {}
    };
    use PublicationCommand::*;
    for command in [Publish, CreatePullRequest, LinkFound, UpdateBranch, MarkReady] {
        run(command, &facts(Some(&r), Some(&found)));
    }
    assert_eq!(effects, Effects { commits: 1, pushes: 1, created: 1, ready: 0 });
    assert!(found.verified().is_some_and(|s| s.is_draft));
}

/// SC-015 · Création réellement perdue : l'absence prouvée admet la seule création, une fois ;
/// la PR relue ensuite ferme toute autre création, et rien ne la passe en prête.
#[test]
fn sc015_absence_prouvee_une_seule_creation_puis_plus_rien() {
    #[derive(Default, Debug, PartialEq)]
    struct Effects {
        commits: u32,
        pushes: u32,
        created: u32,
        ready: u32,
    }
    let mut effects = Effects { commits: 1, pushes: 1, ..Effects::default() };
    let r = receipt(json!({"pullRequestError": "gh: HTTP 502"}));
    let mut run = |command, facts: &PublicationFacts| match ask(command, facts).and_then(|p| confirm(&p, facts).map_err(Admission::Refused)) {
        Ok(PublicationCommand::Publish) => {
            effects.commits += 1;
            effects.pushes += 1;
        }
        Ok(PublicationCommand::CreatePullRequest) => effects.created += 1,
        Ok(PublicationCommand::MarkReady) => effects.ready += 1,
        Ok(PublicationCommand::UpdateBranch) => effects.pushes += 1,
        Ok(PublicationCommand::LinkFound) | Err(_) => {}
    };
    use PublicationCommand::*;
    let none = absent();
    for command in [Publish, UpdateBranch, MarkReady, CreatePullRequest] {
        run(command, &facts(Some(&r), Some(&none)));
    }
    // Relue après la création : plus aucune création, aucune avance, aucun passage en prête.
    let found = verified(true);
    for command in [Publish, CreatePullRequest, UpdateBranch, MarkReady] {
        run(command, &facts(Some(&r), Some(&found)));
    }
    assert_eq!(effects, Effects { commits: 1, pushes: 1, created: 1, ready: 0 });
}
