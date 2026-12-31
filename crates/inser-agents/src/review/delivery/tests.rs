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
        seen: Default::default(),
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

/// DEV-INS-96 : la PR d'un dossier supplémentaire survit à la fermeture d'Inser, part avec la
/// session, et ne se confond ni avec celle du projet ni avec celle d'un autre dossier.
#[gpui_kit::test]
fn dev_ins_96_la_pr_d_un_dossier_survit_a_une_relance(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (client, docs) = (Source::folder("desk-1-aaaaaa", "x-client"), Source::folder("desk-1-aaaaaa", "x-docs"));
    cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::dir(dir.path()));
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            let task = serde_json::json!({ "taskId": "desk-1-aaaaaa", "repo": "/w/api", "engine": "codex", "state": "idle" });
            s.tasks.insert("desk-1-aaaaaa".into(), serde_json::from_value(task).unwrap());
            s
        });
        AgentsStore::set_global(cx, store.clone());
        let mine = store.read(cx).draft_profile();
        let known = |cx: &mut App, source: &Source| {
            // Une fenêtre neuve : rien en mémoire.
            let fresh = Deliveries::default();
            (fresh.folder_pr(source, cx).map(|pr| pr.pr.number), fresh.folder_pr(source, cx).is_some())
        };
        assert_eq!(known(cx, &client), (None, false));
        let mut deliveries = Deliveries::default();
        assert!(deliveries.folder_pr(&client, cx).is_none(), "lue avant d'être écrite");
        deliveries.keep_folder_pr(&client, &mine, &pr("OPEN"), cx);
        deliveries.keep_folder_pr(&"desk-1-aaaaaa".into(), &mine, &pr("OPEN"), cx);
        assert_eq!(deliveries.folder_pr(&client, cx).unwrap().pr.number, 7);
        assert_eq!((known(cx, &client), known(cx, &docs), known(cx, &"desk-1-aaaaaa".into())), ((Some(7), true), (None, false), (None, false)));
        // Une adresse retouchée ne s'ouvre pas.
        let key = folder_prs_key(&store.read(cx).draft_profile(), "desk-1-aaaaaa");
        let text = storage(cx).get(&key).unwrap();
        storage(cx).set(&key, &text.replace("github.com/acme/app/pull/7", "exemple.invalid/7")).unwrap();
        assert_eq!(known(cx, &client), (None, false));
        // Un fichier illisible n'est pas remplacé.
        storage(cx).set(&key, "{").unwrap();
        Deliveries::default().keep_folder_pr(&client, &mine, &pr("OPEN"), cx);
        assert_eq!(storage(cx).get(&key).as_deref(), Some("{"));
        storage(cx).set(&key, &text).unwrap();
        store.read(cx).forget_pr_links("desk-1-aaaaaa", cx);
        assert_eq!((storage(cx).get(&key), known(cx, &client)), (None, (None, false)));
    });
}

/// DEV-INS-96 : GitHub répond après la suppression de la session, ou après un changement de profil. Rien ne
/// revient sur le disque, ni ailleurs que chez le profil de la demande.
#[gpui_kit::test]
fn dev_ins_96_une_reponse_tardive_ne_ressuscite_pas_une_session(cx: &mut gpui_kit::TestAppContext) {
    let client = Source::folder("desk-1-aaaaaa", "x-client");
    cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::memory());
        let task = serde_json::json!({ "taskId": "desk-1-aaaaaa", "repo": "/w/api", "engine": "codex", "state": "idle" });
        let store = cx.new(|_| AgentsStore::empty());
        AgentsStore::set_global(cx, store.clone());
        store.update(cx, |s, _| s.tasks.insert("desk-1-aaaaaa".into(), serde_json::from_value(task).unwrap()));
        let mine = store.read(cx).draft_profile();
        let stored = |profile: &str, cx: &App| storage(cx).get(&folder_prs_key(profile, "desk-1-aaaaaa"));
        let deliveries = Deliveries::global(cx);
        let keep = |profile: &str, cx: &mut App| deliveries.update(cx, |d, cx| d.keep_folder_pr(&client, profile, &pr("OPEN"), cx));
        keep("un-autre-profil", cx);
        assert_eq!((stored(&mine, cx), stored("un-autre-profil", cx)), (None, None));
        keep(&mine, cx);
        assert!(stored(&mine, cx).is_some() && deliveries.read(cx).folder_pr(&client, cx).is_some());
        // Supprimée : la fenêtre l'oublie aussi, sans attendre une relance.
        store.update(cx, |s, _| s.tasks.shift_remove("desk-1-aaaaaa"));
        store.read(cx).forget_pr_links("desk-1-aaaaaa", cx);
        assert!(deliveries.read(cx).folder_pr(&client, cx).is_none());
        keep(&mine, cx);
        assert_eq!(stored(&mine, cx), None);
    });
}

/// DEV-INS-96 : la branche A a sa PR, puis B part sans que GitHub réponde. Le reçu de B ne porte pas le
/// bouton de A.
#[gpui_kit::test]
fn dev_ins_96_un_recu_ne_montre_que_la_pr_de_sa_branche(cx: &mut gpui_kit::TestAppContext) {
    let client = Source::folder("desk-1-aaaaaa", "x-client");
    cx.update(|cx| {
        let mut deliveries = Deliveries::default();
        let shown = |d: &Deliveries, cx: &App| d.shown_pr(&client, cx).map(|pr| pr.pr.number);
        let receipt = |branch: &str| Receipt { branch: branch.into(), commit: SHA.into(), files: 1, remote: Some("origin".into()), pr: None, opened: false };
        // La forge lue avant la publication : la PR de `inser/essai`.
        deliveries.slots.insert(client.clone(), Delivery { forge: Some(forge(Some(pr("OPEN")))), ..Default::default() });
        assert_eq!(shown(&deliveries, cx), Some(7), "sans reçu, la PR connue du dossier");
        deliveries.slots.get_mut(&client).unwrap().receipt = Some(receipt("inser/suite"));
        assert_eq!(shown(&deliveries, cx), None);
        deliveries.slots.get_mut(&client).unwrap().receipt = Some(receipt("inser/essai"));
        assert_eq!(shown(&deliveries, cx), Some(7));
        // La fenêtre rouverte puis fermée : le reçu d'avant garde la même règle.
        deliveries.slots.get_mut(&client).unwrap().receipt = Some(receipt("inser/suite"));
        deliveries.slots.get_mut(&client).unwrap().start_over();
        assert_eq!(shown(&deliveries, cx), None);
    });
}

/// DEV-INS-96 : une lecture refusée dit son motif, pas « Lecture du dossier… ».
#[test]
fn dev_ins_96_une_lecture_refusee_ne_lit_plus() {
    let mut d = Delivery { reading: true, ..Default::default() };
    assert_eq!(d.plan(), Err("Reading the folder…".into()));
    d.reading = false;
    d.fail("Another folder is at this path.");
    assert_eq!(d.plan(), Err("Another folder is at this path.".into()));
    d.start_over();
    d.reading = true;
    assert_eq!(d.plan(), Err("Reading the folder…".into()));
}

/// DEV-INS-96 : ouvrir la fenêtre, ou échouer ensuite, ne fait pas oublier ce qui est parti.
#[test]
fn dev_ins_96_le_dernier_recu_reste_su() {
    let receipt = |commit: &str| Receipt { branch: "inser/essai".into(), commit: commit.into(), files: 1, remote: Some("origin".into()), pr: None, opened: false };
    let mut d = Delivery { receipt: Some(receipt(SHA)), ..Default::default() };
    d.start_over();
    d.start_over();
    assert_eq!((d.receipt.as_ref(), d.last_receipt().map(|r| r.commit.as_str())), (None, Some(SHA)));
    d.receipt = Some(receipt("2222"));
    assert_eq!(d.last_receipt().map(|r| r.commit.as_str()), Some("2222"));
}
