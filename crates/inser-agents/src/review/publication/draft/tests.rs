//! AC-15.3 · L'aperçu, les garanties et l'issue de la seule création du brouillon, en anglais puis
//! en français, sur données synthétiques. Aucune commande, aucun réseau.

use super::*;
use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_link::{ForgeTools, PrRef, PublishedLink};

const COMMIT: &str = "c0ffee1234567890c0ffee1234567890c0ffee12";

fn receipt() -> PublishReceipt {
    PublishReceipt {
        seq: 7,
        ts_ms: 1,
        task_id: "desk-p".into(),
        branch: "orcharness/remise".into(),
        commit: COMMIT.into(),
        base: "4f1c2a90d3e7".into(),
        checkpoint: "aaaaaaa1111".into(),
        remote: "origin".into(),
        files: 2,
        link: PublishedLink::Failed("gh: HTTP 502".into()),
    }
}

fn plan() -> DraftPlan {
    DraftPlan {
            host: "github.com".into(),
        task_id: "desk-p".into(),
        receipt_seq: 7,
        owner: "acme".into(),
        repo: "app".into(),
        head: "orcharness/remise".into(),
        base: "main".into(),
        commit: COMMIT.into(),
        merge_base: "4f1c2a90d3e70000000000000000000000000000".into(),
        ahead_by: 1,
        files: 2,
        title: "Remise des exports".into(),
        body: "Corps".into(),
        ready: false,
        account: "synth-user".into(),
        visibility: "private".into(),
        tools: ForgeTools::default(),
    }
}

fn snapshot(draft: bool, head: &str) -> PrSnapshot {
    PrSnapshot {
        pr: PrRef::github("acme", "app", 41).unwrap(),
        title: "Remise".into(),
        url: "https://github.com/acme/app/pull/41".into(),
        state: "OPEN".into(),
        is_draft: draft,
        base_ref: "main".into(),
        base_sha: None,
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        head_ref: "orcharness/remise".into(),
        head_sha: head.into(),
        observed_at_ms: 1,
        account: "synth-user".into(),
    }
}

#[test]
fn la_demande_ne_part_que_d_une_absence_prouvee() {
    let absent = Reconciled::Absent { host: "github.com".into(), head_owner: "acme".into(), head_repo: "app".into(), account: "synth-user".into() };
    let r = with_language(Language::English, || draft_request(Some("/synth/w".into()), &receipt(), &absent, "  Remise des exports \n"));
    let r = r.expect("demande");
    assert_eq!((r.account.as_str(), r.title.as_str()), ("synth-user", "Remise des exports"));
    assert_eq!(r.body, "Draft opened from Inser for a branch already pushed (commit c0ffee1, 2 files).");
    assert_eq!(r.folder.as_deref(), Some(std::path::Path::new("/synth/w")));
    // Sans titre de session : la branche.
    let r = draft_request(Some("/synth/w".into()), &receipt(), &absent, "").unwrap();
    assert_eq!(r.title, "orcharness/remise");
    let fr = with_language(Language::French, || draft_request(Some("/w".into()), &receipt(), &absent, "x").unwrap().body);
    assert_eq!(fr, "Brouillon ouvert depuis Inser pour une branche déjà poussée (commit c0ffee1, 2 fichiers).");
    // Sans preuve d'absence, ou sans dossier : aucune demande.
    for other in [Reconciled::Unknown("x".into()), Reconciled::NotGitHub, Reconciled::Several(vec![])] {
        assert_eq!(draft_request(Some("/w".into()), &receipt(), &other, "x"), None);
    }
    assert_eq!(draft_request(None, &receipt(), &absent, "x"), None);
    // Un titre trop long est borné.
    let long = draft_request(Some("/w".into()), &receipt(), &absent, &"é".repeat(400)).unwrap();
    assert_eq!(long.title.chars().count(), inser_core::session_panel::publication::draft::TITLE_MAX);
}

/// FR-015 · L'aperçu détaille dépôt, destination, source, commit, fichiers, visibilité, compte,
/// texte envoyé, puis les effets, garanties et limites, avant tout accord.
#[test]
fn l_apercu_dit_destination_effets_garanties_et_limites_en_deux_langues() {
    let p = plan();
    let en = with_language(Language::English, || draft_preview(&p));
    let text = |lines: &[PreviewLine]| lines.iter().map(|l| format!("{}: {}", l.label, l.text)).collect::<Vec<_>>();
    assert_eq!(text(&en), vec![
        "Repository: acme/app on github.com",
        "Destination: main ← orcharness/remise",
        "Commit: c0ffee1 · already pushed · 1 commit ahead",
        "Files: 2 files",
        "Visibility: private",
        "Account: synth-user",
        "Title: Remise des exports",
        "Description: Corps",
    ]);
    let fr = with_language(Language::French, || draft_preview(&p));
    assert_eq!(fr[1].text, "main ← orcharness/remise");
    assert_eq!(fr[2].text, "c0ffee1 · déjà poussé · 1 commit d’avance");
    assert_eq!(fr[4].label, "Visibilité");
    let effects = with_language(Language::English, || draft_effects(&p)).join("\n");
    for needle in ["one request to GitHub", "draft", "No commit, no push", "local files or branches", "closed ones included", "nothing is sent again", "stays unavailable"] {
        assert!(effects.contains(needle), "{needle}: {effects}");
    }
    let effets = with_language(Language::French, || draft_effects(&p)).join("\n");
    for needle in ["une seule requête", "brouillon", "Aucun commit, aucun push", "fermées comprises", "rien n’est renvoyé"] {
        assert!(effets.contains(needle), "{needle}: {effets}");
    }
}

/// AC-15.2 · Aucune PR inexistante n'est annoncée ; seule une PR relue alimente la fiche.
#[test]
fn l_issue_n_annonce_que_la_pr_relue() {
    let r = receipt();
    let created = DraftOutcome::Created(snapshot(true, COMMIT));
    let (text, error) = with_language(Language::English, || draft_outcome(&created));
    assert_eq!((text.as_str(), error), ("acme/app#41 created as a draft and read back on GitHub · latest remote commit c0ffee1.", false));
    let (text, _) = with_language(Language::French, || draft_outcome(&created));
    assert_eq!(text, "acme/app#41 créée en brouillon et relue sur GitHub · dernier commit distant c0ffee1.");
    assert!(matches!(draft_reconciled(&created, &r), Some(Reconciled::Verified { head: HeadState::AtReceipt, .. })));
    let found = DraftOutcome::Found(snapshot(false, "deadbeef00"));
    let (text, error) = with_language(Language::English, || draft_outcome(&found));
    assert!(text.contains("already exists") && text.contains("Nothing was sent again") && !error, "{text}");
    assert!(matches!(draft_reconciled(&found, &r), Some(Reconciled::Verified { head: HeadState::Moved { .. }, .. })));
    for outcome in [
        DraftOutcome::Uncertain("u".into()),
        DraftOutcome::NotCreated("n".into()),
        DraftOutcome::Changed("c".into()),
        DraftOutcome::Refused("r".into()),
        DraftOutcome::Busy,
    ] {
        let (text, error) = with_language(Language::English, || draft_outcome(&outcome));
        assert!(error && !text.contains("created as a draft"), "{outcome:?}");
        assert_eq!(draft_reconciled(&outcome, &r), None, "{outcome:?}");
    }
    let several = DraftOutcome::Several(vec![snapshot(true, COMMIT), snapshot(true, COMMIT)]);
    assert!(matches!(draft_reconciled(&several, &r), Some(Reconciled::Several(list)) if list.len() == 2));
    assert!(draft_outcome(&several).1);
}
