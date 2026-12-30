//! US75 · Tête détachée : rien n'est suggéré ni cherché à l'ouverture ; sur demande, les PR de la
//! branche d'origine sont cherchées dans les dépôts des remotes et restent toutes à choisir.
//!
//! Forge simulée sans réseau ni programme réel. Elle répond au filtre `head=propriétaire:branche`
//! comme GitHub : dépôt de base, propriétaire source et branche, **jamais le dépôt source**, ce
//! qui laisse passer un fork homonyme d'un même propriétaire.

use super::*;

const WT: &str = "/synth/orcharness/worktrees/desk-1";
const X: &str = "suivi-worktree";

#[derive(Default)]
struct Bench {
    head: &'static str,
    remotes: Vec<(&'static str, &'static str)>,
    prs: Vec<Value>,
    /// Dépôts de base dont la recherche répond 403.
    denied: Vec<&'static str>,
    /// Dépôts de base dont la liste répond 404 (dépôt privé masqué, ou absent).
    missing: Vec<&'static str>,
    /// Dépôts de base dont la recherche n'aboutit pas (connexion impossible).
    flaky: Vec<&'static str>,
    /// Le compte que rend `GET user`.
    login: Option<&'static str>,
    account_denied: bool,
    down: bool,
    calls: Vec<Vec<String>>,
}

#[derive(Clone)]
struct Detached(Arc<Mutex<Bench>>);

impl Detached {
    fn new(prs: Vec<Value>) -> Self {
        Self(Arc::new(Mutex::new(Bench {
            head: "HEAD",
            remotes: vec![("origin", "https://github.com/acme/app.git")],
            prs,
            ..Bench::default()
        })))
    }
    fn with(self, f: impl FnOnce(&mut Bench)) -> Self {
        f(&mut self.0.lock().unwrap());
        self
    }
    fn calls(&self) -> Vec<Vec<String>> {
        self.0.lock().unwrap().calls.clone()
    }
    /// Les chemins `gh api` lus, dans l'ordre.
    fn gh(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|c| c[0] == "gh")
            .map(|c| c.last().cloned().unwrap_or_default())
            .collect()
    }
    fn searches(&self) -> usize {
        self.gh().iter().filter(|e| e.contains("?head=")).count()
    }
    fn assert_reads_only(&self) {
        let tools = ForgeTools::default();
        for call in self.calls() {
            let request = ExecRequest::new(&call[0], "/").args(call[1..].to_vec());
            assert_eq!(read_only(&tools, &request), Ok(()), "{call:?}");
        }
    }
}

#[async_trait]
impl ForgeRunner for Detached {
    async fn exec(&self, r: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let mut b = self.0.lock().unwrap();
        let mut call = vec![r.program.clone()];
        call.extend(r.args.iter().cloned());
        b.calls.push(call);
        let args: Vec<&str> = r.args.iter().map(String::as_str).collect();
        match (r.program.as_str(), args.as_slice()) {
            ("git", ["-C", folder, rest @ ..]) => {
                if *folder != WT {
                    return Ok(fail("fatal: not a git repository"));
                }
                Ok(match rest {
                    ["rev-parse", "--abbrev-ref", "HEAD"] => ok(&format!("{}\n", b.head)),
                    ["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"] => {
                        fail("fatal: HEAD does not point to a branch")
                    }
                    ["remote", "-v"] => ok(&b
                        .remotes
                        .iter()
                        .map(|(n, u)| format!("{n}\t{u} (fetch)\n{n}\t{u} (push)\n"))
                        .collect::<String>()),
                    _ => fail("fatal: unexpected"),
                })
            }
            ("gh", [.., endpoint]) => {
                if b.down {
                    return Ok(fail("error connecting to api.github.com"));
                }
                if *endpoint == "user" {
                    return Ok(if b.account_denied {
                        fail("HTTP 401: Bad credentials (https://api.github.com/user)\nTry authenticating with:  gh auth login")
                    } else {
                        ok(&json!({"login": b.login.unwrap_or("synth-user")}).to_string())
                    });
                }
                let (path, query) = endpoint.split_once('?').expect("seules des recherches");
                let base = path.strip_prefix("repos/").unwrap().strip_suffix("/pulls").unwrap();
                if b.denied.iter().any(|d| d.eq_ignore_ascii_case(base)) {
                    return Ok(fail("gh: Resource not accessible by integration (HTTP 403)"));
                }
                if b.missing.iter().any(|d| d.eq_ignore_ascii_case(base)) {
                    return Ok(fail("gh: Not Found (HTTP 404)"));
                }
                if b.flaky.iter().any(|d| d.eq_ignore_ascii_case(base)) {
                    return Ok(fail("error connecting to api.github.com"));
                }
                assert!(query.ends_with("&state=all&per_page=20"), "{query}");
                let head = decode(query.split('&').find_map(|kv| kv.strip_prefix("head=")).unwrap());
                let (owner, reference) = head.split_once(':').unwrap();
                let list: Vec<Value> = b
                    .prs
                    .iter()
                    .filter(|p| {
                        format!("{}/{}", p["base"]["repo"]["owner"]["login"].as_str().unwrap(), p["base"]["repo"]["name"].as_str().unwrap())
                            .eq_ignore_ascii_case(base)
                            && p["head"]["repo"]["owner"]["login"].as_str().is_some_and(|o| o.eq_ignore_ascii_case(owner))
                            && p["head"]["ref"] == reference
                    })
                    .take(20)
                    .cloned()
                    .collect();
                Ok(ok(&Value::Array(list).to_string()))
            }
            (other, _) => Err(BackendError::ProgramNotFound(other.into())),
        }
    }
}

fn merged(mut pr: Value) -> Value {
    pr["state"] = json!("closed");
    pr["merged_at"] = json!("2026-12-01T10:00:00Z");
    pr
}

fn search(forge: &Detached) -> BranchSearch {
    run(search_branch(forge, &ForgeTools::default(), Some(PathBuf::from(WT)), X, NOW)).expect("recherche possible")
}

/// `propriétaire/dépôt#n ÉTAT source`.
fn listed(found: &BranchSearch) -> Vec<String> {
    match &found.lookup {
        Lookup::Candidates(list) => list
            .iter()
            .map(|s| format!("{} {} {}/{}", s.pr.label(), s.state, s.head_owner.as_deref().unwrap_or("?"), s.head_repo.as_deref().unwrap_or("?")))
            .collect(),
        other => panic!("des candidates attendues : {other:?}"),
    }
}

/// AC-75.1 (tête détachée) : à l'ouverture, aucune PR n'est cherchée ni suggérée, et la fiche
/// apprend que la tête est détachée sans commande de plus ; une branche nommée, un retrait ou un
/// choix explicite ne la disent jamais détachée.
#[test]
fn tete_detachee_rien_n_est_cherche_avant_la_demande() {
    let forge = Detached::new(vec![pr_json("acme/app", 3, Some("acme/app"), X, "3333aaa", "open")]);
    let request = TaskPrLinks::default().request(Some(WT.into()), None);
    let (report, detached) = run(gather_head(&forge, &ForgeTools::default(), &request, NOW));
    assert!(detached);
    assert_eq!(report.suggestion, Some(Lookup::Empty));
    assert_eq!(forge.gh(), ["user"], "seul le compte est lu à l'ouverture");
    assert_eq!(
        forge.calls().iter().filter(|c| c[0] == "git").map(|c| c[3..].join(" ")).collect::<Vec<_>>(),
        ["remote -v", "rev-parse --abbrev-ref HEAD"],
        "aucune commande Git de plus que main"
    );
    assert_eq!(run(gather(&forge, &ForgeTools::default(), &request, NOW)), report, "gather rend le même rapport");

    let named = Detached::new(vec![pr_json("acme/app", 3, Some("acme/app"), X, "3333aaa", "open")]).with(|b| b.head = X);
    let (report, detached) = run(gather_head(&named, &ForgeTools::default(), &request, NOW));
    assert!(!detached);
    assert!(matches!(report.suggestion, Some(Lookup::Found(ref s)) if s.pr.number == 3));

    let mut unlinked = TaskPrLinks::default();
    unlinked.unlink(&PrRef::github("acme", "app", 3).unwrap(), NOW);
    let quiet = Detached::new(vec![]);
    let (_, detached) = run(gather_head(&quiet, &ForgeTools::default(), &unlinked.request(Some(WT.into()), None), NOW));
    assert!(!detached, "sans suggestion, rien n'est lu de la tête");
    assert!(quiet.calls().iter().all(|c| c.iter().all(|a| a != "HEAD")));
}

/// Un fork homonyme d'un même propriétaire (`acme/app-fork`, branche X) passe le filtre
/// `head=acme:X` de GitHub : il est écarté tant que ce dépôt n'est pas un remote du worktree.
#[test]
fn fork_homonyme_de_meme_proprietaire_et_d_un_autre_depot_ecarte() {
    let prs = vec![
        pr_json("acme/app", 3, Some("acme/app"), X, "3333aaa", "open"),
        pr_json("acme/app", 9, Some("acme/app-fork"), X, "9999aaa", "open"),
        pr_json("acme/app", 10, Some("acme/app"), "autre", "1010aaa", "open"),
    ];
    let forge = Detached::new(prs.clone());
    let found = search(&forge);
    assert_eq!(listed(&found), ["acme/app#3 OPEN acme/app"]);
    assert_eq!((found.refused, found.bounded), (None, false));
    forge.assert_reads_only();
    assert_eq!(forge.gh(), ["user", "repos/acme/app/pulls?head=acme%3Asuivi-worktree&state=all&per_page=20"], "aucune lecture par candidate");

    let with_fork = Detached::new(prs).with(|b| b.remotes.push(("fork", "git@github.com:acme/app-fork.git")));
    assert_eq!(listed(&search(&with_fork)), ["acme/app#3 OPEN acme/app", "acme/app#9 OPEN acme/app-fork"]);
}

/// Une seule PR, même fusionnée, reste à choisir : jamais retenue d'office.
#[test]
fn une_seule_pr_fusionnee_reste_a_choisir() {
    let forge = Detached::new(vec![merged(pr_json("acme/app", 3, Some("acme/app"), X, "3333aaa", "open"))]);
    let found = search(&forge);
    assert_eq!(listed(&found), ["acme/app#3 MERGED acme/app"]);
}

/// Branche recréée après fusion : l'ancienne PR fusionnée et la nouvelle ouverte sont toutes deux
/// proposées, sans présélection ni élimination.
#[test]
fn branche_recreee_les_deux_pr_sont_proposees() {
    let forge = Detached::new(vec![
        merged(pr_json("acme/app", 3, Some("acme/app"), X, "3333aaa", "open")),
        pr_json("acme/app", 12, Some("acme/app"), X, "1212bbb", "open"),
    ]);
    assert_eq!(listed(&search(&forge)), ["acme/app#3 MERGED acme/app", "acme/app#12 OPEN acme/app"]);
}

/// Un accès refusé n'est jamais une absence : tout refusé, `Forbidden` ; un dépôt refusé et un
/// autre sans PR, `Empty` avec le refus à côté ; compte refusé, `Forbidden`.
#[test]
fn acces_refuse_jamais_confondu_avec_une_absence() {
    let all = Detached::new(vec![]).with(|b| b.denied = vec!["acme/app"]);
    let found = search(&all);
    assert!(matches!(found.lookup, Lookup::Forbidden(_)), "{found:?}");
    assert_eq!(found.refused, None);

    let partial = Detached::new(vec![pr_json("kev/app", 4, Some("kev/app"), X, "4444aaa", "open")])
        .with(|b| {
            b.remotes.push(("fork", "https://github.com/kev/app.git"));
            b.denied = vec!["acme/app"];
        });
    let found = search(&partial);
    assert_eq!(listed(&found), ["kev/app#4 OPEN kev/app"]);
    assert!(found.refused.as_deref().is_some_and(|e| e.contains("gh")), "{found:?}");

    let empty = Detached::new(vec![]).with(|b| {
        b.remotes.push(("fork", "https://github.com/kev/app.git"));
        b.denied = vec!["acme/app"];
    });
    let found = search(&empty);
    assert_eq!(found.lookup, Lookup::Empty);
    assert!(found.refused.is_some(), "le refus reste dit à côté de l'absence");

    let account = Detached::new(vec![]).with(|b| b.account_denied = true);
    assert!(matches!(search(&account).lookup, Lookup::Forbidden(_)));
    assert_eq!(account.searches(), 0);

    let down = Detached::new(vec![]).with(|b| b.down = true);
    assert!(matches!(search(&down).lookup, Lookup::Unavailable(_)));
}

/// Zéro PR : `Empty`, sans borne ni refus. Sans dépôt GitHub ou sans dossier : refus explicite.
#[test]
fn zero_pr_et_aucun_depot() {
    let forge = Detached::new(vec![pr_json("acme/app", 3, Some("acme/app"), "autre", "3333aaa", "open")]);
    // D02 : `account` est un champ ajouté (le compte relu) ; les trois autres valeurs sont celles de D01.
    assert_eq!(search(&forge), BranchSearch { lookup: Lookup::Empty, refused: None, bounded: false, account: Some("synth-user".into()) });

    let gitlab = Detached::new(vec![]).with(|b| b.remotes = vec![("origin", "https://gitlab.example.invalid/acme/app.git")]);
    assert_eq!(
        run(search_branch(&gitlab, &ForgeTools::default(), Some(PathBuf::from(WT)), X, NOW)),
        Err(InputRefusal::Unread("`glab` not found. Install GitLab CLI, then run `glab auth login`.".into())),
        "US106 : l'hôte est nommé, jamais joint"
    );
    assert!(gitlab.gh().is_empty(), "GitHub n'est pas lu sans dépôt GitHub");
    assert_eq!(run(search_branch(&gitlab, &ForgeTools::default(), None, X, NOW)), Err(InputRefusal::NoRepository));
    assert_eq!(run(search_branch(&gitlab, &ForgeTools::default(), Some(PathBuf::from(WT)), " ", NOW)), Err(InputRefusal::Unreadable));
}

/// Borne atteinte : plus de trois dépôts distincts (seuls les trois premiers sont lus), ou une
/// page de vingt résultats. Neuf recherches au plus, jamais de lecture par candidate.
#[test]
fn la_borne_atteinte_est_dite() {
    let four = Detached::new(vec![pr_json("acme/app", 3, Some("acme/app"), X, "3333aaa", "open")]).with(|b| {
        b.remotes.extend([
            ("alice", "https://github.com/alice/app.git"),
            ("bob", "https://github.com/bob/app.git"),
            ("carol", "https://github.com/carol/app.git"),
        ]);
    });
    let found = search(&four);
    assert!(found.bounded);
    assert_eq!(listed(&found), ["acme/app#3 OPEN acme/app"]);
    assert_eq!(four.searches(), 9, "trois dépôts de base, trois propriétaires");
    assert!(four.gh().iter().all(|e| !e.contains("carol")), "le quatrième dépôt n'est pas lu");
    four.assert_reads_only();

    let three = Detached::new(vec![]).with(|b| {
        b.remotes.extend([("alice", "https://github.com/alice/app.git"), ("bob", "https://github.com/bob/app.git")]);
    });
    assert!(!search(&three).bounded, "trois dépôts : sous la borne");

    let full = Detached::new((1..=25).map(|n| pr_json("acme/app", n, Some("acme/app"), X, "abcdef0", "open")).collect());
    let found = search(&full);
    assert!(found.bounded, "page pleine");
    assert_eq!(listed(&found).len(), 20);
}

/// D02 · Une 404 sur la liste des PR d'un dépôt (GitHub masque ainsi un dépôt privé) se dit
/// « dépôt introuvable ou inaccessible avec ce compte », jamais comme une absence de PR : tout en
/// 404, refus ; un dépôt en 404 et un autre qui répond, refus partiel à côté de la réponse.
#[test]
fn une_404_de_liste_est_un_depot_inaccessible_jamais_une_absence() {
    use crate::i18n::{Language, with_language};
    for (lang, said) in [
        (Language::English, "Repository not found or not accessible with this account: acme/app"),
        (Language::French, "Dépôt introuvable ou inaccessible avec ce compte : acme/app"),
    ] {
        with_language(lang, || {
            let all = Detached::new(vec![]).with(|b| b.missing = vec!["acme/app"]);
            let found = search(&all);
            assert_eq!(found.lookup, Lookup::Forbidden(said.into()), "{lang:?}");
            assert_eq!(found.refused, None, "le refus est la réponse");
            all.assert_reads_only();

            let partial = Detached::new(vec![pr_json("kev/app", 4, Some("kev/app"), X, "4444aaa", "open")]).with(|b| {
                b.remotes.push(("fork", "https://github.com/kev/app.git"));
                b.missing = vec!["acme/app"];
            });
            let found = search(&partial);
            assert_eq!(listed(&found), ["kev/app#4 OPEN kev/app"]);
            assert_eq!(found.refused.as_deref(), Some(said));

            let empty = Detached::new(vec![]).with(|b| {
                b.remotes.push(("fork", "https://github.com/kev/app.git"));
                b.missing = vec!["acme/app"];
            });
            let found = search(&empty);
            assert_eq!(found.lookup, Lookup::Empty, "kev/app a répondu sans PR");
            assert_eq!(found.refused.as_deref(), Some(said), "la 404 reste dite à côté de l'absence");
        });
    }
}

/// D02 · Un refus 403 accompagné d'une indisponibilité reste visible : la recherche est
/// incomplète (`Unavailable`) et le refus partiel est gardé.
#[test]
fn un_refus_reste_dit_a_cote_d_une_indisponibilite() {
    let forge = Detached::new(vec![]).with(|b| {
        b.remotes.push(("fork", "https://github.com/kev/app.git"));
        b.denied = vec!["acme/app"];
        b.flaky = vec!["kev/app"];
    });
    let found = search(&forge);
    assert!(matches!(found.lookup, Lookup::Unavailable(_)), "{found:?}");
    assert!(found.refused.as_deref().is_some_and(|e| e.contains("gh")), "{found:?}");

    let missing = Detached::new(vec![]).with(|b| {
        b.remotes.push(("fork", "https://github.com/kev/app.git"));
        b.missing = vec!["acme/app"];
        b.flaky = vec!["kev/app"];
    });
    let found = search(&missing);
    assert!(matches!(found.lookup, Lookup::Unavailable(_)), "{found:?}");
    assert!(found.refused.as_deref().is_some_and(|e| e.ends_with("acme/app")), "{found:?}");
}

/// D02 · La recherche rend le compte qu'elle a relu (la fiche le compare à celui de son
/// rapport) ; sans compte lisible, aucun.
#[test]
fn la_recherche_rend_le_compte_relu() {
    let forge = Detached::new(vec![pr_json("acme/app", 3, Some("acme/app"), X, "3333aaa", "open")]).with(|b| b.login = Some("autre-compte"));
    let found = search(&forge);
    assert_eq!(found.account.as_deref(), Some("autre-compte"));
    match &found.lookup {
        Lookup::Candidates(list) => assert!(list.iter().all(|s| s.account == "autre-compte")),
        other => panic!("{other:?}"),
    }
    let denied = Detached::new(vec![]).with(|b| b.account_denied = true);
    assert_eq!(search(&denied).account, None);
}
