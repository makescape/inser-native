//! Ce que dit et prépare une publication, sans git ni réseau. Le parcours réel (vrai `git`, dépôt
//! distant local, faux `gh`) est joué par la fenêtre « Publier », dans `inser-agents-shell`.

use inser_core::i18n::{Language, with_language};
use inser_core::session_panel::pr_link::PrRef;

use super::*;

const SHA: &str = "1212ccc0ffee1212ccc0ffee1212ccc0ffee1212";

fn outline() -> Outline {
    Outline {
        root: "/dev/app".into(),
        branch: Some("inser/essai".into()),
        head: SHA.into(),
        changes: Vec::new(),
        skipped: 0,
        remote: Some("origin".into()),
        default: Some("main".into()),
        published: true,
        commits: Vec::new(),
        ahead: 0,
    }
}

fn pr(state: &str) -> PrSnapshot {
    let pr = PrRef::github("acme", "app", 7).unwrap();
    PrSnapshot {
        url: pr.url(),
        pr,
        title: "Essai".into(),
        state: state.into(),
        is_draft: true,
        base_ref: "main".into(),
        base_sha: None,
        head_owner: Some("acme".into()),
        head_repo: Some("app".into()),
        head_ref: "inser/essai".into(),
        head_sha: SHA.into(),
        observed_at_ms: 1,
        account: "essai".into(),
    }
}

fn forge(pr: Option<PrSnapshot>) -> Forge {
    let repository = Repository {
        host: "github.com".into(),
        owner: "acme".into(),
        repo: "app".into(),
        default: "main".into(),
        visibility: "private".into(),
        account: "essai".into(),
    };
    Forge::Ready { repository, pr }
}

fn delivery(outline: Outline, forge: Option<Forge>) -> Delivery {
    let form = Form { branch: "inser/neuve".into(), title: "Répare la barre".into(), ..Default::default() };
    Delivery { outline: Some(outline), forge, form, ..Default::default() }
}

/// Le bouton dit exactement ce qui part, en anglais puis en français.
#[test]
fn le_bouton_dit_ce_qui_part() {
    let chosen = |mut d: Delivery| {
        d.chosen.insert("a.txt".into());
        d
    };
    let ahead = || Outline { ahead: 2, ..outline() };
    let local = || Outline { remote: None, published: false, ..outline() };
    let offline = || Some(Forge::Unavailable("gh absent".into()));
    let cases = [
        (chosen(delivery(outline(), Some(forge(None)))), "Commit, push and open the draft", "Committer, pousser et ouvrir le brouillon"),
        (chosen(delivery(outline(), Some(forge(Some(pr("OPEN")))))), "Commit and push", "Committer et pousser"),
        (chosen(delivery(outline(), offline())), "Commit and push", "Committer et pousser"),
        (chosen(delivery(local(), None)), "Commit", "Committer"),
        (delivery(ahead(), Some(forge(None))), "Push and open the draft", "Pousser et ouvrir le brouillon"),
        (delivery(ahead(), Some(forge(Some(pr("OPEN"))))), "Push", "Pousser"),
        (delivery(outline(), Some(forge(None))), "Push and open the draft", "Pousser et ouvrir le brouillon"),
    ];
    for (d, en, fr) in cases {
        let plan = d.plan().unwrap();
        assert_eq!(plan.label(), en);
        assert_eq!(with_language(Language::French, || plan.label()), fr);
        assert!(!plan.new_branch && plan.branch == "inser/essai");
    }
    // Prête plutôt qu'en brouillon : le bouton le dit aussi. Sans effet sur une PR déjà ouverte.
    let ready = |mut d: Delivery| {
        d.form.ready = true;
        d.plan().unwrap().label()
    };
    assert_eq!(ready(chosen(delivery(outline(), Some(forge(None))))), "Commit, push and open the PR");
    assert_eq!(ready(delivery(ahead(), Some(forge(None)))), "Push and open the PR");
    assert_eq!(ready(chosen(delivery(outline(), Some(forge(Some(pr("OPEN"))))))), "Commit and push");
    let d = delivery(outline(), Some(forge(Some(pr("OPEN")))));
    assert_eq!(d.plan(), Err("acme/app#7 is up to date.".into()));
}

/// Jamais de push sur la branche par défaut, ni sur la branche d'une PR terminée.
#[test]
fn une_nouvelle_branche_quand_il_le_faut() {
    let on = |branch: Option<&str>| Outline { branch: branch.map(Into::into), published: false, ahead: 1, ..outline() };
    for d in [
        delivery(on(Some("main")), Some(forge(None))),
        delivery(on(None), Some(forge(None))),
        delivery(on(Some("inser/essai")), Some(forge(Some(pr("MERGED"))))),
        // La copie locale ignore la branche par défaut : GitHub la donne.
        delivery(
            Outline { default: None, ..on(Some("develop")) },
            Some(Forge::Ready { repository: match forge(None) { Forge::Ready { repository, .. } => Repository { default: "develop".into(), ..repository }, _ => unreachable!() }, pr: None }),
        ),
    ] {
        let plan = d.plan().unwrap();
        assert!(plan.new_branch && plan.branch == "inser/neuve", "{plan:?}");
        assert!(matches!(plan.pull, Pull::Open(_)), "{plan:?}");
    }
    let mut d = delivery(on(Some("main")), Some(forge(None)));
    d.form.branch = " main ".into();
    assert!(d.plan().unwrap_err().starts_with("main is the default branch"));
    for wrong in ["", "a b", "-x", "a..b", "x.lock"] {
        d.form.branch = wrong.into();
        assert!(d.plan().unwrap_err().starts_with("Name the branch"), "{wrong:?}");
    }
    // Sans distant, le commit reste là où travaille la session.
    assert!(!delivery(Outline { remote: None, ..on(Some("main")) }, None).needs_branch());
}

#[test]
fn ce_qui_manque_se_dit_avant_le_clic() {
    let mut d = delivery(Outline { ahead: 1, ..outline() }, Some(forge(None)));
    d.form.title = "  ".into();
    assert_eq!(d.plan(), Err("Enter a title.".into()));
    d.form.title = "é".repeat(TITLE_MAX + 1);
    assert_eq!(d.plan(), Err("The title is over 256 characters.".into()));
    d.form.title = "ok".into();
    d.form.body = "x".repeat(BODY_MAX + 1);
    assert_eq!(d.plan(), Err("The description is over 4000 characters.".into()));
    d.form.body.clear();
    assert!(d.plan().is_ok());
    d.reading_forge = true;
    assert_eq!(d.plan(), Err("Reading GitHub…".into()));
    let clean = delivery(Outline { remote: None, ..outline() }, None);
    assert_eq!(clean.plan(), Err("Nothing to publish in this folder.".into()));
}

#[test]
fn la_branche_proposee_vient_du_titre() {
    assert_eq!(suggested_branch("Répare la barre latérale, puis les tests de la fiche"), "inser/repare-la-barre-laterale-puis-les");
    assert_eq!(suggested_branch(" ?? "), "inser/session");
}

#[test]
fn le_recu_nomme_le_commit_la_branche_et_la_pr() {
    let mut r = Receipt { branch: "inser/essai".into(), commit: SHA.into(), files: 1, remote: Some("origin".into()), pr: Some(pr("OPEN")), opened: true };
    assert_eq!(r.text(), "1212ccc pushed to origin/inser/essai · acme/app#7 opened as a draft");
    r.pr.as_mut().unwrap().is_draft = false;
    assert_eq!(r.text(), "1212ccc pushed to origin/inser/essai · acme/app#7 opened, ready for review");
    r.opened = false;
    assert_eq!(with_language(Language::French, || r.text()), "1212ccc poussé sur origin/inser/essai · acme/app#7 mise à jour");
    (r.pr, r.remote) = (None, None);
    assert_eq!(r.text(), "1212ccc committed on inser/essai");
}

/// Le titre proposé suit les lectures tant que l'utilisateur n'a rien écrit.
#[test]
fn le_titre_propose_laisse_la_place_au_texte_de_l_utilisateur() {
    let mut d = Delivery::default();
    d.suggest("Répare la barre");
    assert_eq!(d.form.title, "Répare la barre");
    // Une PR est déjà ouverte : son titre n'est pas celui du commit suivant.
    d.suggest("");
    assert_eq!(d.form.title, "");
    d.suggest("Fix unit");
    assert_eq!(d.form.title, "Fix unit");
    d.form.title = "Mon titre".into();
    d.suggest("");
    assert_eq!(d.form.title, "Mon titre");
}

#[test]
fn le_titre_d_une_correction_nomme_les_controles() {
    assert_eq!(fix_of(&[]), None);
    assert_eq!(fix_of(&["Unit tests"]).as_deref(), Some("Fix Unit tests"));
    assert_eq!(fix_of(&["Unit tests", "lint"]).as_deref(), Some("Fix Unit tests and lint"));
    let fr = with_language(Language::French, || fix_of(&["Unit tests", "lint", "e2e"]));
    assert_eq!(fr.as_deref(), Some("Corrige Unit tests et 2 autres contrôles"));
}
