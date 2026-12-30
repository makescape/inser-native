use super::*;
use crate::session_panel::pr_link::{LinkOrigin, PrSnapshot, TaskPrLinks};

fn snapshot(pr: PrRef) -> PrSnapshot {
    PrSnapshot {
        url: pr.url(), pr, title: "T".into(), state: "OPEN".into(), is_draft: false, base_ref: "main".into(), base_sha: None, head_owner: None,
        head_repo: None, head_ref: "sujet".into(), head_sha: "a".repeat(40), observed_at_ms: 1, account: "dev.essai".into(),
    }
}

#[test]
fn chaque_forge_a_ses_mots_dans_les_deux_langues() {
    let lab = ForgeKind::GitLab;
    assert_eq!(lab.words("GitHub receives nothing until you publish the pull requests."), "GitLab receives nothing until you publish the merge requests.");
    assert_eq!(lab.words("La PR a changé. Lance `gh auth login`, puis relis GitHub."), "La MR a changé. Lance `glab auth login`, puis relis GitLab.");
    assert_eq!(lab.words("gh : code 1"), "glab : code 1");
    // Un mot qui en contient un autre reste entier.
    assert_eq!(lab.words("PRÉPARER, through, GitHubber, l’APR"), "PRÉPARER, through, GitHubber, l’APR");
    assert_eq!((lab.mark(), lab.name(), ForgeKind::GitHub.mark()), ('!', "GitLab", '#'));
}

#[test]
fn les_textes_github_sont_inchanges() {
    for text in ["GitHub : la pull request #12 et `gh auth login`", "PR, PRs, Pull Request, gh", ""] {
        assert_eq!(ForgeKind::GitHub.words(text), text);
    }
}

#[test]
fn un_sous_groupe_garde_son_chemin() {
    let mr = PrRef::gitlab("gitlab.exemple.org", "Equipe/outils.web/app_1", 7).unwrap();
    assert_eq!((mr.owner.as_str(), mr.repo.as_str(), mr.kind()), ("Equipe/outils.web", "app_1", ForgeKind::GitLab));
    assert_eq!(mr.label(), "Equipe/outils.web/app_1!7");
    assert_eq!(mr.url(), "https://gitlab.exemple.org/Equipe/outils.web/app_1/-/merge_requests/7");
    assert_eq!(mr.key(), "gitlab.exemple.org/equipe/outils.web/app_1#7");
    assert!(mr.is_valid());
    for path in ["app", "/app", "a//app", "a/../app", "a/.", "a/app.git", "a/app.", "-a/app", "a/b%2Fc", "a/é", "a/b c", "a/b?c"] {
        assert_eq!(PrRef::gitlab("gitlab.exemple.org", path, 7), None, "{path}");
    }
    assert_eq!(PrRef::gitlab("gitlab.exemple.org", "a/app", 0), None);
}

#[test]
fn github_refuse_toujours_un_sous_groupe() {
    assert_eq!(PrRef::github("a/b", "app", 1), None);
    let mut pr = PrRef::github("a", "app", 1).unwrap();
    assert!(pr.is_valid());
    assert_eq!((pr.label(), pr.url()), ("a/app#1".into(), "https://github.com/a/app/pull/1".into()));
    pr.owner = "a/b".into();
    assert!(!pr.is_valid());
}

#[test]
fn un_hote_d_instance_s_ecrit_d_une_seule_facon() {
    assert!(["gitlab.com", "gitlab.exemple.org", "xn--gitlb-3ve.com", "git-1.a.b"].iter().all(|h| valid_instance(h)));
    for host in [
        "", "gitlab", "GitLab.com", "gitlab.com.", ".gitlab.com", "gitlab..com", "gitlab.com:8443", "u@gitlab.com", "gitlab.com/x", "127.0.0.1", "[::1]",
        "gіtlab.com", "github.com", "www.github.com", "api.github.com", "-a.com", "a-.com", "gitlab.com\u{0}", "gitlab com",
    ] {
        assert!(!valid_instance(host), "{host}");
    }
}

#[test]
fn un_compte_gitlab_peut_contenir_un_point() {
    assert!(ForgeKind::GitLab.valid_login("dev.essai") && ForgeKind::GitLab.valid_login("project_1_bot_ab"));
    assert!(!ForgeKind::GitHub.valid_login("dev.essai"));
    for login in ["", "-a", "a.", "a b", "a/b", "é"] {
        assert!(!ForgeKind::GitLab.valid_login(login), "{login}");
    }
}

#[test]
fn un_lien_github_s_ecrit_encore_en_version_1() {
    let mut links = TaskPrLinks::default();
    links.choose(&snapshot(PrRef::github("a", "app", 1).unwrap()), LinkOrigin::Manual, 5);
    assert_eq!(links.version, 1);
}

#[test]
fn un_lien_gitlab_passe_en_version_2_et_revient_a_1() {
    let mut links = TaskPrLinks::default();
    let mr = PrRef::gitlab("gitlab.com", "a/b/app", 7).unwrap();
    links.choose(&snapshot(PrRef::github("a", "app", 1).unwrap()), LinkOrigin::Manual, 5);
    links.choose(&snapshot(mr.clone()), LinkOrigin::Manual, 6);
    assert_eq!(links.version, 2, "un Inser plus ancien la garde en lecture seule");
    let read: TaskPrLinks = serde_json::from_str(&serde_json::to_string(&links).unwrap()).unwrap();
    assert_eq!(read, links);
    links.unlink(&mr, 7);
    assert_eq!(links.version, 1);
}

#[test]
fn chaque_statut_de_fusion_a_son_motif() {
    use MergeReadiness::*;
    let known = [
        "unchecked", "checking", "mergeable", "commits_status", "ci_must_pass", "ci_still_running", "discussions_not_resolved", "draft_status", "not_open", "not_approved",
        "merge_request_blocked", "status_checks_must_pass", "preparing", "jira_association_missing", "conflict", "need_rebase", "approvals_syncing", "locked_paths",
        "locked_lfs_files", "merge_time", "security_policy_violations", "title_regex", "requested_changes",
    ];
    let unknown = merge_status("un_statut_futur");
    assert_eq!(unknown.0, Blocked, "un statut inconnu bloque");
    for status in known {
        assert_ne!(merge_status(status).1, unknown.1, "{status}");
    }
    let of = |wanted| known.into_iter().filter(|s| merge_status(s).0 == wanted).collect::<Vec<_>>();
    assert_eq!(of(Ready), ["mergeable"]);
    assert_eq!(of(Waiting), ["unchecked", "checking", "preparing", "approvals_syncing"], "des attentes, pas des refus");
}

#[test]
fn un_ecran_parle_la_langue_de_sa_forge() {
    let branch = "gh-pages et GitHub";
    let said = || (tr("Read the pull request on GitHub", "Lis la pull request sur GitHub"), crate::forge_format!("{branch}: {} GitHub pull requests of {branch}", "{branch} : {} pull requests GitHub de {branch}", 3));
    assert_eq!(said(), ("Read the pull request on GitHub", "gh-pages et GitHub: 3 GitHub pull requests of gh-pages et GitHub".into()));
    speak(ForgeKind::GitLab);
    assert_eq!(said(), ("Read the merge request on GitLab", "gh-pages et GitHub: 3 GitLab merge requests of gh-pages et GitHub".into()));
    assert!(std::ptr::eq(said().0, said().0), "une phrase n'est traduite qu'une fois");
    crate::i18n::with_language(crate::i18n::Language::French, || assert_eq!(said().0, "Lis la merge request sur GitLab"));
    assert_eq!(crate::forge_format!("{{GitHub}} {}", "{{GitHub}} {}", "GitHub"), "{GitLab} GitHub");
    assert_eq!(crate::forge_format!("no value on GitHub", "sans valeur sur GitHub"), "no value on GitLab");
    speak(ForgeKind::GitHub);
}

/// Une phrase écrite par un travail de fond parle de la forge de l'écran, même reprise sur un autre fil.
#[test]
fn un_travail_de_fond_garde_la_forge_de_l_ecran() {
    speak(ForgeKind::GitLab);
    let work = keep(async {
        tokio::task::yield_now().await;
        tr("Read the pull request on GitHub", "Lis la pull request sur GitHub")
    });
    speak(ForgeKind::GitHub);
    let said = std::thread::spawn(|| tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(work)).join().unwrap();
    assert_eq!(said, "Read the merge request on GitLab");
    assert_eq!(spoken(), ForgeKind::GitHub, "rien ne déborde sur l'écran suivant");
}
