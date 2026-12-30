//! T076 · Forge GitHub simulée en mémoire : aucune commande réelle, aucun réseau. Chaque appel
//! est gardé et doit passer la garde de lecture d'US11.

use super::*;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;

const NOW: i64 = 1_800_000_000_000;
const FOLDER: &str = "/synth/worktrees/task-p";
const COMMIT: &str = "c0ffee1234567890c0ffee1234567890c0ffee12";
const BRANCH: &str = "orcharness/remise";

#[derive(Default)]
struct World {
    prs: Vec<Value>,
    remotes: Vec<(&'static str, &'static str)>,
    account: String,
    down_search: bool,
    calls: Vec<(String, Vec<String>)>,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<World>>);

fn pr(base: &str, number: u64, head: &str, head_ref: &str, sha: &str, state: &str, draft: bool) -> Value {
    let (bo, br) = base.split_once('/').unwrap();
    let (ho, hr) = head.split_once('/').unwrap();
    json!({
        "number": number, "title": format!("PR {number}"),
        "html_url": format!("https://github.com/{base}/pull/{number}"),
        "state": state, "draft": draft, "merged_at": null,
        "base": {"ref": "main", "sha": "b0b0b0b", "repo": {"name": br, "owner": {"login": bo}}},
        "head": {"ref": head_ref, "sha": sha, "repo": {"name": hr, "owner": {"login": ho}}}
    })
}

fn out(code: i32, stdout: &str, stderr: &str) -> ExecOutput {
    ExecOutput { stdout: stdout.into(), stderr: stderr.into(), code: Some(code), timed_out: false, cancelled: false }
}

fn decode(text: &str) -> String {
    let mut bytes = Vec::new();
    let raw = text.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            bytes.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).unwrap()
}

fn world() -> Fake {
    Fake(Arc::new(Mutex::new(World {
        account: "synth-user".into(),
        remotes: vec![("origin", "https://github.com/acme/app.git")],
        ..World::default()
    })))
}

impl Fake {
    fn with(&self, f: impl FnOnce(&mut World)) -> &Self {
        f(&mut self.0.lock().unwrap());
        self
    }
    fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.0.lock().unwrap().calls.clone()
    }
    /// Toutes les commandes reçues sont des lectures admises : jamais d'écriture.
    fn assert_reads_only(&self) {
        let tools = ForgeTools::default();
        for (program, args) in self.calls() {
            let request = ExecRequest::new(program, "/").args(args.clone());
            assert_eq!(read_only(&tools, &request), Ok(()), "{args:?}");
            assert!(!args.iter().any(|a| ["POST", "PATCH", "PUT", "DELETE", "push", "commit"].contains(&a.as_str())));
        }
    }
    fn count(&self, needle: &str) -> usize {
        self.calls().iter().filter(|(_, args)| args.iter().any(|a| a.contains(needle))).count()
    }
}

#[async_trait]
impl ForgeRunner for Fake {
    async fn exec(&self, r: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let mut w = self.0.lock().unwrap();
        w.calls.push((r.program.clone(), r.args.clone()));
        let args: Vec<&str> = r.args.iter().map(String::as_str).collect();
        match (r.program.as_str(), args.as_slice()) {
            ("git", ["-C", folder, "remote", "-v"]) if *folder == FOLDER => Ok(out(
                0,
                &w.remotes.iter().map(|(n, u)| format!("{n}\t{u} (fetch)\n{n}\t{u} (push)\n")).collect::<String>(),
                "",
            )),
            ("git", _) => Ok(out(128, "", "fatal: not a git repository")),
            ("gh", ["api", "--method", "GET", "--hostname", "github.com", endpoint]) => {
                if *endpoint == "user" {
                    return Ok(out(0, &json!({"login": w.account}).to_string(), ""));
                }
                let base_of = |p: &Value| format!("{}/{}", p["base"]["repo"]["owner"]["login"].as_str().unwrap(), p["base"]["repo"]["name"].as_str().unwrap());
                if let Some((path, query)) = endpoint.split_once('?') {
                    if w.down_search {
                        return Ok(out(1, "", "error connecting to api.github.com"));
                    }
                    let base = path.strip_prefix("repos/").unwrap().strip_suffix("/pulls").unwrap();
                    let head = decode(query.split('&').find_map(|kv| kv.strip_prefix("head=")).unwrap());
                    let (owner, reference) = head.split_once(':').unwrap();
                    let list: Vec<Value> = w.prs.iter().filter(|p| {
                        base_of(p).eq_ignore_ascii_case(base)
                            && p["head"]["repo"]["owner"]["login"].as_str().is_some_and(|o| o.eq_ignore_ascii_case(owner))
                            && p["head"]["ref"] == reference
                    }).cloned().collect();
                    return Ok(out(0, &Value::Array(list).to_string(), ""));
                }
                let (base, number) = endpoint.strip_prefix("repos/").unwrap().split_once("/pulls/").unwrap();
                let number: u64 = number.parse().unwrap();
                Ok(match w.prs.iter().find(|p| base_of(p).eq_ignore_ascii_case(base) && p["number"] == number) {
                    Some(p) => out(0, &p.to_string(), ""),
                    None => out(1, "", "gh: Not Found (HTTP 404)"),
                })
            }
            (other, _) => Err(BackendError::ProgramNotFound(other.into())),
        }
    }
}

fn receipt(link: PublishedLink) -> PublishReceipt {
    PublishReceipt {
        seq: 7,
        ts_ms: NOW - 60_000,
        task_id: "desk-p".into(),
        branch: BRANCH.into(),
        commit: COMMIT.into(),
        base: "4f1c2a90d3e7".into(),
        checkpoint: "aaaaaaa1111".into(),
        remote: "origin".into(),
        files: 2,
        link,
    }
}

fn request(link: PublishedLink, account: Option<&str>) -> ReconcileRequest {
    ReconcileRequest { folder: Some(FOLDER.into()), receipt: receipt(link), account: account.map(str::to_string) }
}

fn run(forge: &Fake, request: &ReconcileRequest) -> Reconciled {
    futures::executor::block_on(reconcile(forge, &ForgeTools::default(), request, NOW))
}

#[test]
fn le_recu_distingue_commit_push_et_pr() {
    let failed = receipt(PublishedLink::Failed("gh: HTTP 422".into())).steps();
    assert_eq!(failed.commit, Step::Done(COMMIT.into()));
    assert_eq!(failed.push, Step::Done(format!("origin → {BRANCH}")));
    assert_eq!(failed.pull_request, PullStep::Failed("gh: HTTP 422".into()));
    assert_eq!(receipt(PublishedLink::Compare).steps().pull_request, PullStep::Compare);
    assert_eq!(receipt(PublishedLink::Missing).steps().pull_request, PullStep::Missing);
    let pr = PrRef::github("acme", "app", 41).unwrap();
    assert_eq!(receipt(PublishedLink::Pull(pr.clone())).steps().pull_request, PullStep::Claimed(pr));
    // Un commit illisible : ni commit ni push ne sont affirmés.
    let odd = PublishReceipt { commit: "pas-un-sha".into(), ..receipt(PublishedLink::Missing) }.steps();
    assert_eq!((odd.commit, odd.push), (Step::Unknown, Step::Unknown));
    // L'adresse du remote n'est jamais recopiée telle quelle.
    assert_eq!(remote_label("https://jeton@github.com/acme/app.git"), "acme/app");
    assert_eq!(remote_label("https://jeton@forge.example/x.git"), "remote");
}

/// AC-15.3 · Push réussi, création échouée : la PR née malgré l'erreur est retrouvée par la
/// recherche du couple de branches, relue, et reste en brouillon. Aucune écriture.
#[test]
fn apres_un_echec_de_creation_la_pr_du_couple_de_branches_est_retrouvee() {
    let forge = world();
    forge.with(|w| w.prs.push(pr("acme/app", 41, "acme/app", BRANCH, COMMIT, "open", true)));
    let found = run(&forge, &request(PublishedLink::Failed("gh: timeout".into()), None));
    let Reconciled::Verified { snapshot, head } = &found else { panic!("{found:?}") };
    assert_eq!((snapshot.pr.label(), snapshot.is_draft, head), ("acme/app#41".to_string(), true, &HeadState::AtReceipt));
    assert_eq!((snapshot.url.as_str(), snapshot.account.as_str()), ("https://github.com/acme/app/pull/41", "synth-user"));
    assert_eq!(forge.count("head="), 1);
    forge.assert_reads_only();
}

#[test]
fn sans_pr_la_forge_qui_repond_en_entier_prouve_l_absence() {
    let forge = world();
    // Une PR homonyme d'un autre propriétaire ne compte pas.
    forge.with(|w| w.prs.push(pr("acme/app", 9, "other/app", BRANCH, COMMIT, "open", true)));
    let absent = run(&forge, &request(PublishedLink::Compare, None));
    assert_eq!(absent, Reconciled::Absent { host: "github.com".into(), head_owner: "acme".into(), head_repo: "app".into(), account: "synth-user".into() });
    assert_eq!(
        creation_link("github.com", "acme", "app", BRANCH).as_deref(),
        Some("https://github.com/acme/app/compare/orcharness/remise?expand=1")
    );
    assert_eq!(creation_link("github.com", "acme", "app", "--force"), None);
    forge.assert_reads_only();
}

/// Une adresse donnée par le texte du reçu n'est pas crue : la PR relue vient d'une autre source.
#[test]
fn une_adresse_du_recu_vers_une_autre_source_n_est_pas_retenue() {
    let forge = world();
    forge.with(|w| {
        w.prs.push(pr("acme/app", 4, "acme/app", "feat/autre", "4444aaa", "open", false));
        w.prs.push(pr("acme/app", 41, "acme/app", BRANCH, COMMIT, "open", true));
    });
    let claimed = PublishedLink::Pull(PrRef::github("acme", "app", 4).unwrap());
    let r = run(&forge, &request(claimed, None));
    assert_eq!(r.verified().map(|s| s.pr.number), Some(41));
    // Une adresse vers une PR inexistante : rien n'est annoncé.
    let ghost = PublishedLink::Pull(PrRef::github("acme", "app", 99).unwrap());
    let forge = world();
    assert!(matches!(run(&forge, &request(ghost, None)), Reconciled::Absent { .. }));
    forge.assert_reads_only();
}

#[test]
fn un_autre_compte_ne_reutilise_rien() {
    let forge = world();
    forge.with(|w| {
        w.account = "other-user".into();
        w.prs.push(pr("acme/app", 41, "acme/app", BRANCH, COMMIT, "open", true));
    });
    let r = run(&forge, &request(PublishedLink::Failed("x".into()), Some("synth-user")));
    assert_eq!(r, Reconciled::AccountChanged { expected: "synth-user".into(), actual: "other-user".into() });
    assert_eq!(forge.count("pulls"), 0);
}

#[test]
fn une_liste_incomplete_garde_l_incertitude() {
    let forge = world();
    forge.with(|w| w.down_search = true);
    assert!(matches!(run(&forge, &request(PublishedLink::Failed("x".into()), None)), Reconciled::Unknown(_)));
}

#[test]
fn plusieurs_pr_ouvertes_ne_sont_jamais_departagees() {
    let forge = world();
    forge.with(|w| {
        w.remotes.push(("upstream", "git@github.com:mother/app.git"));
        w.prs.push(pr("acme/app", 41, "acme/app", BRANCH, COMMIT, "open", true));
        w.prs.push(pr("mother/app", 5, "acme/app", BRANCH, COMMIT, "open", true));
    });
    assert!(matches!(run(&forge, &request(PublishedLink::Missing, None)), Reconciled::Several(list) if list.len() == 2));
    // Une seule ouverte et une fermée : l'ouverte.
    forge.with(|w| w.prs[1]["state"] = json!("closed"));
    assert_eq!(run(&forge, &request(PublishedLink::Missing, None)).verified().map(|s| s.pr.label()), Some("acme/app#41".into()));
    forge.assert_reads_only();
}

/// Concurrence : un autre push a avancé la branche après le reçu.
#[test]
fn une_branche_avancee_ailleurs_est_signalee() {
    let forge = world();
    forge.with(|w| w.prs.push(pr("acme/app", 41, "acme/app", BRANCH, "deadbeef00000000000000000000000000000000", "open", true)));
    let r = run(&forge, &request(PublishedLink::Pull(PrRef::github("acme", "app", 41).unwrap()), None));
    assert!(matches!(r, Reconciled::Verified { head: HeadState::Moved { .. }, .. }), "{r:?}");
}

#[test]
fn hors_de_github_rien_n_est_lu() {
    let forge = world();
    forge.with(|w| w.remotes = vec![("origin", "https://gitlab.example/acme/app.git")]);
    // US106 : un hôte où `glab` n'est pas connecté est nommé, et rien ne lui est demandé.
    assert_eq!(run(&forge, &request(PublishedLink::Missing, None)), Reconciled::Unknown("`glab` not found. Install GitLab CLI, then run `glab auth login`.".into()));
    assert_eq!(forge.count("api"), 0);
    forge.with(|w| w.remotes = vec![("origin", "/srv/depot.git")]);
    assert_eq!(run(&forge, &request(PublishedLink::Missing, None)), Reconciled::NotGitHub);
    assert_eq!(forge.count("api"), 0);
    let mut bad = request(PublishedLink::Missing, None);
    bad.receipt.branch = "--upload-pack=x".into();
    let forge = world();
    assert_eq!(run(&forge, &bad), Reconciled::NotGitHub);
    assert!(forge.calls().is_empty());
}

// ---------- US75 : valeurs littérales pour `gh api` ----------

/// Ce que `gh api` réécrirait dans un chemin (constaté sur gh 2.106.1) : `:owner`, `:repo`,
/// `:branch` et leurs formes entre accolades.
fn rewritten_by_gh(endpoint: &str) -> bool {
    [":owner", ":repo", ":branch", "{owner}", "{repo}", "{branch}"].iter().any(|p| endpoint.contains(p))
}

/// Le chemin de recherche émis pour une branche du reçu.
fn search_of(branch: &str) -> Vec<String> {
    let forge = world();
    let mut r = request(PublishedLink::Missing, None);
    r.receipt.branch = branch.into();
    run(&forge, &r);
    forge.calls().into_iter().filter_map(|(_, args)| args.last().filter(|a| a.contains("?head=")).cloned()).collect()
}

/// US75 · Pour une branche ordinaire, GitHub reçoit la même requête qu'avant (`%3A` y est
/// décodé en `:`), donc le résultat ne change pas.
#[test]
fn us75_la_recherche_d_une_branche_ordinaire_est_inchangee() {
    for (branch, before) in [
        (BRANCH, "repos/acme/app/pulls?head=acme:orcharness%2Fremise&state=all&per_page=20"),
        ("fix-1.2_x", "repos/acme/app/pulls?head=acme:fix-1.2_x&state=all&per_page=20"),
        ("a/b/c", "repos/acme/app/pulls?head=acme:a%2Fb%2Fc&state=all&per_page=20"),
    ] {
        let sent = search_of(branch);
        assert_eq!(sent.len(), 1, "{branch}: {sent:?}");
        assert_eq!(decode(&sent[0]), decode(before), "{branch}");
    }
    // UTF-8 et accolades ne passent pas la validation du reçu : aucune lecture, comme avant.
    for branch in ["feat/été", "x{repo}"] {
        let forge = world();
        let mut r = request(PublishedLink::Missing, None);
        r.receipt.branch = branch.into();
        assert_eq!(run(&forge, &r), Reconciled::NotGitHub);
        assert!(forge.calls().is_empty(), "{branch}");
    }
}

/// US75 · Une branche nommée `branch`, `owner` ou `repo` part littérale : `gh` ne la remplace
/// pas par une valeur du dépôt courant, et la PR de cette branche est retrouvée.
#[test]
fn us75_la_recherche_d_une_branche_au_nom_piege_reste_litterale() {
    for branch in ["branch", "owner", "repo"] {
        let sent = search_of(branch);
        assert_eq!(sent.len(), 1, "{branch}: {sent:?}");
        assert!(!rewritten_by_gh(&sent[0]), "{branch}: {}", sent[0]);
        assert!(!sent[0].contains([':', '{', '}']), "{branch}: {}", sent[0]);
        assert_eq!(sent[0], format!("repos/acme/app/pulls?head=acme%3A{branch}&state=all&per_page=20"));
        let forge = world();
        forge.with(|w| w.prs.push(pr("acme/app", 41, "acme/app", branch, COMMIT, "open", true)));
        let mut r = request(PublishedLink::Missing, None);
        r.receipt.branch = branch.into();
        assert_eq!(run(&forge, &r).verified().map(|s| s.pr.label()), Some("acme/app#41".into()), "{branch}");
        forge.assert_reads_only();
    }
}

/// US75 · La forge de démo (`inser-test:gh`) retrouve toujours la PR de la publication : la
/// recherche lui arrive maintenant avec `head=acme%3Ainser%2Ftask-a`.
#[cfg(feature = "automation")]
#[test]
fn us75_la_forge_de_demo_retrouve_toujours_la_pr_publiee() {
    let tools = ForgeTools { gh: "inser-test:gh".into(), git: "inser-test:git".into(), glab: Default::default() };
    let mut r = request(PublishedLink::Missing, None);
    r.receipt.branch = "inser/task-a".into();
    let found = futures::executor::block_on(reconcile(&super::super::pr_link::LocalForge, &tools, &r, NOW));
    assert_eq!(found.verified().map(|s| s.pr.label()), Some("acme/app#12".into()), "{found:?}");
}

/// Même texte que les autres lecteurs de GitHub pour une coupure réseau (recette RC57F-A01, E2).
#[test]
fn coupure_reseau_nommee() {
    let cut = out(1, "", "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com");
    for (lang, expected) in [
        (crate::i18n::Language::English, "connection to api.github.com failed"),
        (crate::i18n::Language::French, "connexion à api.github.com impossible"),
    ] {
        crate::i18n::with_language(lang, || match classify(&cut) {
            Failure::Unavailable(reason) => assert_eq!(reason, expected),
            other => panic!("{other:?}"),
        });
    }
}
