//! T058 · Forge GitHub simulée, en lecture seule et sans réseau : un projet principal sur la PR 4,
//! sa copie qui a publié la 12, un fork qui propose aussi une 12 et un dépôt homonyme dont la
//! branche porte le même nom. Aucun programme réel n'est lancé : `FakeForge` répond à `gh` et
//! `git` depuis des données synthétiques et garde chaque appel.

use super::*;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;
/// Le dossier principal du projet, sur une autre branche que la session.
const MAIN: &str = "/synth/inser";
/// La copie de la session : elle a publié la 12 de acme/app.
const WT_A: &str = "/synth/worktrees/task-a";
/// Un dépôt homonyme (other-org/app) dont la branche s'appelle comme celle de WT_A.
const WT_B: &str = "/synth/worktrees/task-b";
/// Une copie qui pousse vers le fork kev/app.
const WT_C: &str = "/synth/worktrees/task-c";
/// Une branche poussée sans PR.
const WT_E: &str = "/synth/worktrees/task-e";

struct Folder {
    branch: &'static str,
    upstream: Option<&'static str>,
    remotes: Vec<(&'static str, &'static str)>,
}

#[derive(Default)]
struct World {
    prs: Vec<Value>,
    folders: HashMap<&'static str, Folder>,
    account: String,
    down: bool,
    denied: bool,
    calls: Vec<(String, String, Vec<String>)>,
}

#[derive(Clone)]
struct FakeForge(Arc<Mutex<World>>);

fn pr_json(
    base: &str,
    number: u64,
    head: Option<&str>,
    head_ref: &str,
    sha: &str,
    state: &str,
) -> Value {
    let (bo, br) = base.split_once('/').unwrap();
    let head_repo = head.map(|h| {
        let (ho, hr) = h.split_once('/').unwrap();
        json!({"name": hr, "owner": {"login": ho}})
    });
    json!({
        "number": number,
        "title": format!("PR {number} de {base}"),
        "html_url": format!("https://github.com/{base}/pull/{number}"),
        "state": state,
        "draft": false,
        "merged_at": null,
        "base": {"ref": "main", "sha": "b0b0b0b", "repo": {"name": br, "owner": {"login": bo}}},
        "head": {"ref": head_ref, "sha": sha, "repo": head_repo}
    })
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn ok(stdout: &str) -> ExecOutput {
    ExecOutput {
        stdout: stdout.as_bytes().to_vec(),
        stderr: vec![],
        code: Some(0),
        timed_out: false,
        cancelled: false,
    }
}

fn fail(stderr: &str) -> ExecOutput {
    ExecOutput {
        stdout: vec![],
        stderr: stderr.as_bytes().to_vec(),
        code: Some(1),
        timed_out: false,
        cancelled: false,
    }
}

fn world() -> FakeForge {
    let mut w = World {
        account: "synth-user".into(),
        ..World::default()
    };
    w.prs = vec![
        pr_json(
            "acme/app",
            4,
            Some("acme/app"),
            "feat/main-work",
            "4444aaa",
            "open",
        ),
        pr_json(
            "acme/app",
            12,
            Some("acme/app"),
            "inser/task-a",
            "1212aaa",
            "open",
        ),
        pr_json(
            "kev/app",
            12,
            Some("kev/app"),
            "inser/task-c",
            "1212ccc",
            "open",
        ),
        pr_json(
            "other-org/app",
            7,
            Some("other-org/app"),
            "inser/task-a",
            "7777bbb",
            "open",
        ),
    ];
    w.folders.insert(
        MAIN,
        Folder {
            branch: "feat/main-work",
            upstream: Some("origin/feat/main-work"),
            remotes: vec![("origin", "https://github.com/acme/app.git")],
        },
    );
    w.folders.insert(
        WT_A,
        Folder {
            branch: "inser/task-a",
            upstream: Some("origin/inser/task-a"),
            remotes: vec![
                ("origin", "git@github.com:acme/app.git"),
                ("fork", "https://github.com/kev/app"),
            ],
        },
    );
    w.folders.insert(
        WT_B,
        Folder {
            branch: "inser/task-a",
            upstream: Some("origin/inser/task-a"),
            remotes: vec![("origin", "https://github.com/other-org/app.git")],
        },
    );
    w.folders.insert(
        WT_C,
        Folder {
            branch: "inser/task-c",
            upstream: Some("fork/inser/task-c"),
            remotes: vec![
                ("origin", "https://github.com/acme/app.git"),
                ("fork", "ssh://git@github.com/kev/app.git"),
            ],
        },
    );
    w.folders.insert(
        WT_E,
        Folder {
            branch: "inser/task-e",
            upstream: Some("origin/inser/task-e"),
            remotes: vec![("origin", "https://github.com/acme/app.git")],
        },
    );
    FakeForge(Arc::new(Mutex::new(w)))
}

impl FakeForge {
    fn calls(&self) -> Vec<(String, String, Vec<String>)> {
        self.0.lock().unwrap().calls.clone()
    }
    fn clear_calls(&self) {
        self.0.lock().unwrap().calls.clear();
    }
    fn set_down(&self, down: bool) {
        self.0.lock().unwrap().down = down;
    }
    fn set_denied(&self, denied: bool) {
        self.0.lock().unwrap().denied = denied;
    }
    fn set_account(&self, account: &str) {
        self.0.lock().unwrap().account = account.into();
    }
    fn add(&self, pr: Value) {
        self.0.lock().unwrap().prs.push(pr);
    }
    /// Chaque appel reçu est une lecture autorisée : aucune écriture distante ni Git.
    fn assert_reads_only(&self) {
        let tools = ForgeTools::default();
        for (program, cwd, args) in self.calls() {
            let request = ExecRequest::new(program, cwd).args(args.clone());
            assert_eq!(read_only(&tools, &request), Ok(()), "{args:?}");
        }
    }
}

#[async_trait]
impl ForgeRunner for FakeForge {
    async fn exec(&self, r: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let mut w = self.0.lock().unwrap();
        let cwd = r.cwd.to_string_lossy().into_owned();
        w.calls
            .push((r.program.clone(), cwd.clone(), r.args.clone()));
        let all: Vec<&str> = r.args.iter().map(String::as_str).collect();
        // `git -C <dossier> …` : le dossier lu est celui de l'argument, jamais le dossier courant.
        let (folder, args) = match all.as_slice() {
            ["-C", folder, rest @ ..] if r.program == "git" => (*folder, rest.to_vec()),
            _ => (cwd.as_str(), all.clone()),
        };
        match r.program.as_str() {
            "git" => {
                let Some(f) = w.folders.get(folder) else {
                    return Ok(fail("fatal: not a git repository"));
                };
                Ok(match args.as_slice() {
                    ["rev-parse", "--abbrev-ref", "HEAD"] => ok(&format!("{}\n", f.branch)),
                    [
                        "rev-parse",
                        "--abbrev-ref",
                        "--symbolic-full-name",
                        "@{upstream}",
                    ] => f.upstream.map_or_else(
                        || fail("fatal: no upstream configured for branch"),
                        |u| ok(&format!("{u}\n")),
                    ),
                    ["remote", "-v"] => ok(&f
                        .remotes
                        .iter()
                        .map(|(n, u)| format!("{n}\t{u} (fetch)\n{n}\t{u} (push)\n"))
                        .collect::<String>()),
                    _ => fail("fatal: unexpected"),
                })
            }
            "gh" => {
                if w.down {
                    return Ok(fail(
                        "error connecting to api.github.com\ncheck your internet connection or https://githubstatus.com",
                    ));
                }
                if w.denied {
                    return Ok(fail(
                        "HTTP 401: Bad credentials (https://api.github.com/user)\nTry authenticating with:  gh auth login",
                    ));
                }
                let endpoint = *args.last().unwrap();
                if endpoint == "user" {
                    return Ok(ok(&json!({"login": w.account}).to_string()));
                }
                let base_of = |p: &Value| {
                    format!(
                        "{}/{}",
                        p["base"]["repo"]["owner"]["login"].as_str().unwrap(),
                        p["base"]["repo"]["name"].as_str().unwrap()
                    )
                };
                if let Some((path, query)) = endpoint.split_once('?') {
                    let base = path
                        .strip_prefix("repos/")
                        .unwrap()
                        .strip_suffix("/pulls")
                        .unwrap();
                    let head = decode(
                        query
                            .split('&')
                            .find_map(|kv| kv.strip_prefix("head="))
                            .unwrap(),
                    );
                    let (owner, reference) = head.split_once(':').unwrap();
                    let list: Vec<Value> = w
                        .prs
                        .iter()
                        .filter(|p| {
                            base_of(p).eq_ignore_ascii_case(base)
                                && p["head"]["repo"]["owner"]["login"]
                                    .as_str()
                                    .is_some_and(|o| o.eq_ignore_ascii_case(owner))
                                && p["head"]["ref"] == reference
                        })
                        .cloned()
                        .collect();
                    return Ok(ok(&Value::Array(list).to_string()));
                }
                let path = endpoint.strip_prefix("repos/").unwrap();
                let (base, number) = path.split_once("/pulls/").unwrap();
                let number: u64 = number.parse().unwrap();
                Ok(
                    match w
                        .prs
                        .iter()
                        .find(|p| base_of(p).eq_ignore_ascii_case(base) && p["number"] == number)
                    {
                        Some(p) => ok(&p.to_string()),
                        None => fail("gh: Not Found (HTTP 404)"),
                    },
                )
            }
            other => Err(BackendError::ProgramNotFound(other.into())),
        }
    }
}

fn run<T>(f: impl Future<Output = T>) -> T {
    futures::executor::block_on(f)
}

fn qualified(owner: &str, repo: &str, number: u64) -> PrRef {
    PrRef::github(owner, repo, number).unwrap()
}

fn published_12() -> PublishedPr {
    PublishedPr {
        seq: 9,
        ts_ms: NOW - 60_000,
        branch: "inser/task-a".into(),
        commit: "1212aaa".into(),
        remote: "origin".into(),
        link: PublishedLink::Pull(qualified("acme", "app", 12)),
    }
}

fn open_at(
    forge: &FakeForge,
    saved: &TaskPrLinks,
    folder: &str,
    published: Option<PublishedPr>,
    now: i64,
) -> (LinkReport, Resolution) {
    let request = saved.request(Some(folder.into()), published);
    let report = run(gather(forge, &ForgeTools::default(), &request, now));
    let resolution = resolve(saved, request.published.as_ref(), Some(&report));
    (report, resolution)
}

fn open(
    forge: &FakeForge,
    saved: &TaskPrLinks,
    folder: &str,
    published: Option<PublishedPr>,
) -> (LinkReport, Resolution) {
    open_at(forge, saved, folder, published, NOW)
}

fn labels(links: &[ActiveLink]) -> Vec<String> {
    links.iter().map(|a| a.pr.label()).collect()
}

fn snapshot_labels(list: &[PrSnapshot]) -> Vec<String> {
    list.iter().map(|s| s.pr.label()).collect()
}

fn lookup(forge: &FakeForge, folder: &str, text: &str) -> Lookup {
    let input = parse_pr_input(text).unwrap();
    run(lookup_input(
        forge,
        &ForgeTools::default(),
        Some(folder.into()),
        &input,
        NOW,
    ))
    .unwrap()
}

#[test]
fn ac_11_1_le_worktree_garde_sa_pr_12_meme_si_le_dossier_principal_suit_la_4() {
    let forge = world();
    let (_, main) = open(&forge, &TaskPrLinks::default(), MAIN, None);
    assert_eq!(labels(&main.active), ["acme/app#4"]);
    assert_eq!(main.active[0].origin, LinkOrigin::Suggested);

    forge.clear_calls();
    let (_, copy) = open(&forge, &TaskPrLinks::default(), WT_A, Some(published_12()));
    assert_eq!(labels(&copy.active), ["acme/app#12"]);
    let active = &copy.active[0];
    assert_eq!(
        (active.origin, active.saved, active.fresh),
        (LinkOrigin::Published, false, true)
    );
    assert_eq!(copy.status, ForgeStatus::Fresh);
    let snap = active.snapshot.as_ref().unwrap();
    assert_eq!(
        (
            snap.head_owner.as_deref(),
            snap.head_ref.as_str(),
            snap.head_sha.as_str(),
            snap.base_ref.as_str()
        ),
        (Some("acme"), "inser/task-a", "1212aaa", "main")
    );
    assert_eq!(
        (snap.account.as_str(), snap.observed_at_ms),
        ("synth-user", NOW)
    );
    // La fiche du worktree ne lit jamais le dossier principal ; Git lit le worktree exact.
    let calls = forge.calls();
    assert!(
        calls
            .iter()
            .all(|(_, cwd, args)| cwd != MAIN && !args.iter().any(|a| a == MAIN)),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .filter(|(p, _, _)| p == "git")
            .all(|(_, _, args)| args[..2] == ["-C", WT_A]),
        "{calls:?}"
    );
    forge.assert_reads_only();
}

#[test]
fn ac_11_2_un_numero_seul_fait_choisir_le_depot_et_la_source() {
    let forge = world();
    assert_eq!(parse_pr_input("12"), Ok(PrInput::Number(12)));
    let Lookup::Candidates(list) = lookup(&forge, WT_A, "12") else {
        panic!("deux dépôts possèdent une 12")
    };
    let sources: Vec<(String, String)> = list
        .iter()
        .map(|s| {
            (
                s.pr.label(),
                format!("{}:{}", s.head_owner.as_deref().unwrap(), s.head_ref),
            )
        })
        .collect();
    assert_eq!(
        sources,
        [
            ("acme/app#12".to_string(), "acme:inser/task-a".to_string()),
            ("kev/app#12".to_string(), "kev:inser/task-c".to_string())
        ]
    );
    // Un numéro seul ne retient rien, même avec une seule candidate.
    let Lookup::Candidates(single) = lookup(&forge, WT_B, "#7") else {
        panic!("une candidate reste à confirmer")
    };
    assert_eq!(snapshot_labels(&single), ["other-org/app#7"]);
    // Un numéro qualifié ou une URL désigne une seule PR.
    assert!(
        matches!(lookup(&forge, WT_A, "kev/app#12"), Lookup::Found(s) if s.pr.label() == "kev/app#12")
    );
    assert!(
        matches!(lookup(&forge, WT_A, "https://github.com/acme/app/pull/12/files"), Lookup::Found(s) if s.head_sha == "1212aaa")
    );
    // Sans dépôt GitHub connu, le numéro seul est refusé avec sa raison.
    let input = parse_pr_input("12").unwrap();
    assert_eq!(
        run(lookup_input(
            &forge,
            &ForgeTools::default(),
            None,
            &input,
            NOW
        )),
        Err(InputRefusal::NoRepository)
    );

    // Une branche avec plusieurs candidates : la suggestion devient un choix.
    forge.add(pr_json(
        "acme/app",
        15,
        Some("kev/app"),
        "inser/task-c",
        "1515ccc",
        "open",
    ));
    let (_, many) = open(&forge, &TaskPrLinks::default(), WT_C, None);
    assert!(many.active.is_empty());
    assert_eq!(
        snapshot_labels(&many.candidates),
        ["acme/app#15", "kev/app#12"]
    );
    forge.assert_reads_only();
}

#[test]
fn sc_011_quatre_ouvertures_sur_depots_homonymes_un_fork_et_deux_branches() {
    let forge = world();
    let (_, main) = open(&forge, &TaskPrLinks::default(), MAIN, None);
    let (_, copy) = open(&forge, &TaskPrLinks::default(), WT_A, Some(published_12()));
    // Même nom de dépôt, même nom de branche : seul le dépôt exact de la copie compte.
    let (_, twin) = open(&forge, &TaskPrLinks::default(), WT_B, None);
    let (_, fork) = open(&forge, &TaskPrLinks::default(), WT_C, None);
    assert_eq!(labels(&main.active), ["acme/app#4"]);
    assert_eq!(labels(&copy.active), ["acme/app#12"]);
    assert_eq!(labels(&twin.active), ["other-org/app#7"]);
    assert_eq!(labels(&fork.active), ["kev/app#12"]);
    assert_eq!(
        fork.active[0]
            .snapshot
            .as_ref()
            .unwrap()
            .head_owner
            .as_deref(),
        Some("kev")
    );
    forge.assert_reads_only();
}

#[test]
fn reponse_vide_forge_indisponible_droits_manquants_et_candidates_restent_distincts() {
    let forge = world();
    let (_, empty) = open(&forge, &TaskPrLinks::default(), WT_E, None);
    assert_eq!(
        (
            empty.status.clone(),
            empty.active.len(),
            empty.candidates.len()
        ),
        (ForgeStatus::Empty, 0, 0)
    );

    forge.set_down(true);
    let (report, down) = open(&forge, &TaskPrLinks::default(), WT_A, None);
    assert!(
        matches!(&report.forge, ForgeState::Unavailable(e) if e.contains("api.github.com")),
        "{:?}",
        report.forge
    );
    assert!(matches!(&down.status, ForgeStatus::Unavailable(_)));
    assert!(down.active.is_empty());
    forge.set_down(false);

    forge.set_denied(true);
    let (_, denied) = open(&forge, &TaskPrLinks::default(), WT_A, None);
    assert!(
        matches!(&denied.status, ForgeStatus::Forbidden(e) if e.contains("gh auth login")),
        "{:?}",
        denied.status
    );
    forge.set_denied(false);

    forge.add(pr_json(
        "acme/app",
        15,
        Some("kev/app"),
        "inser/task-c",
        "1515ccc",
        "open",
    ));
    let (_, many) = open(&forge, &TaskPrLinks::default(), WT_C, None);
    assert_eq!(many.status, ForgeStatus::Fresh);
    assert_eq!(many.candidates.len(), 2);

    let states = [&empty.status, &down.status, &denied.status];
    assert!(
        states
            .iter()
            .all(|s| **s != ForgeStatus::Fresh && **s != ForgeStatus::Pending)
    );
    assert!(states[0] != states[1] && states[1] != states[2] && states[0] != states[2]);
    // gh absent : la forge est indisponible, avec la raison.
    let absent = ForgeTools {
        gh: "gh-absent".into(),
        git: "git".into(),
        glab: Default::default(),
    };
    let request = TaskPrLinks::default().request(Some(WT_A.into()), None);
    let report = run(gather(&forge, &absent, &request, NOW));
    assert!(
        matches!(&report.forge, ForgeState::Unavailable(e) if e.contains("gh not found")),
        "{:?}",
        report.forge
    );
}

#[test]
fn saisies_url_numero_qualifie_et_comparaison() {
    let a12 = Ok(PrInput::Qualified(qualified("acme", "app", 12)));
    assert_eq!(parse_pr_input("https://github.com/acme/app/pull/12"), a12);
    assert_eq!(
        parse_pr_input("https://GitHub.com/acme/app/pull/12/files?diff=split#r1"),
        a12
    );
    assert_eq!(parse_pr_input("github.com/acme/app/pull/12"), a12);
    assert_eq!(parse_pr_input(" acme/app#12 "), a12);
    assert_eq!(parse_pr_input("#12"), Ok(PrInput::Number(12)));
    assert_eq!(
        parse_pr_input("https://github.com/acme/app/compare/main...inser/task-a"),
        Err(InputRefusal::Compare)
    );
    assert_eq!(
        parse_pr_input("https://evil.example/acme/app/pull/12"),
        Err(InputRefusal::ForeignHost("evil.example".into()))
    );
    assert_eq!(
        parse_pr_input("https://github.com.evil.example/acme/app/pull/12"),
        Err(InputRefusal::ForeignHost("github.com.evil.example".into()))
    );
    assert_eq!(parse_pr_input("  "), Err(InputRefusal::Empty));
    for refused in [
        "acme/app",
        "0",
        "https://github.com/acme/app/issues/12",
        "acme/../app#1",
        "a b/c#1",
        "https://github.com/acme/app/pull/x",
    ] {
        assert_eq!(
            parse_pr_input(refused),
            Err(InputRefusal::Unreadable),
            "{refused}"
        );
    }
    assert_eq!(
        github_repo_of_remote("git@github.com:acme/app.git"),
        Some(("acme".into(), "app".into()))
    );
    assert_eq!(
        github_repo_of_remote("https://x-access-token:secret@github.com/acme/app.git"),
        Some(("acme".into(), "app".into()))
    );
    assert_eq!(
        github_repo_of_remote("ssh://git@github.com/kev/app"),
        Some(("kev".into(), "app".into()))
    );
    assert_eq!(
        github_repo_of_remote("https://gitlab.com/acme/app.git"),
        None
    );
    assert_eq!(
        pr_from_url("https://github.com/acme/app/compare/main...x"),
        None
    );
    assert_eq!(
        published_link(
            true,
            Some("https://github.com/acme/app/compare/main...x"),
            None
        ),
        PublishedLink::Compare
    );
    assert_eq!(
        published_link(false, Some("https://github.com/acme/app/pull/12"), None),
        PublishedLink::Pull(qualified("acme", "app", 12))
    );
    assert_eq!(
        published_link(
            false,
            Some("https://github.com/acme/app/compare/main...x"),
            None
        ),
        PublishedLink::Compare
    );
    assert_eq!(
        published_link(false, None, Some("gh failed")),
        PublishedLink::Failed("gh failed".into())
    );
    assert_eq!(
        published_link(false, Some("https://evil.example/a/b/pull/1"), None),
        PublishedLink::Missing
    );
    assert_eq!(published_link(false, None, None), PublishedLink::Missing);
}

#[test]
fn le_recu_de_publication_ne_vaut_pr_que_verifie() {
    let forge = world();
    // Une URL de comparaison n'est jamais une PR : la suggestion du worktree reprend.
    let compare = PublishedPr {
        link: PublishedLink::Compare,
        ..published_12()
    };
    let (_, res) = open(&forge, &TaskPrLinks::default(), WT_A, Some(compare));
    assert_eq!(labels(&res.active), ["acme/app#12"]);
    assert_eq!(res.active[0].origin, LinkOrigin::Suggested);
    assert_eq!(res.notes.len(), 1, "{:?}", res.notes);
    // Une PR publiée dont la source ne correspond pas à la branche publiée est écartée.
    let wrong = PublishedPr {
        link: PublishedLink::Pull(qualified("kev", "app", 12)),
        ..published_12()
    };
    let (_, res) = open(&forge, &TaskPrLinks::default(), WT_A, Some(wrong));
    assert_eq!(labels(&res.active), ["acme/app#12"]);
    assert_eq!(res.active[0].origin, LinkOrigin::Suggested);
    assert_eq!(res.notes.len(), 1, "{:?}", res.notes);
    // Le reçu vérifié prime sur la suggestion : la suggestion n'est même pas lue.
    forge.clear_calls();
    let (report, res) = open(&forge, &TaskPrLinks::default(), WT_A, Some(published_12()));
    assert_eq!(res.active[0].origin, LinkOrigin::Published);
    assert!(report.suggestion.is_none());
    assert!(
        forge
            .calls()
            .iter()
            .all(|(_, _, args)| !args.iter().any(|a| a.contains("?head=")))
    );
}

#[test]
fn ac_11_3_dernier_etat_date_hors_ligne_reprise_changement_de_compte_et_retrait_local() {
    let forge = world();
    let kev12 = qualified("kev", "app", 12);
    let Lookup::Found(snap) = lookup(&forge, WT_A, "https://github.com/kev/app/pull/12") else {
        panic!()
    };
    let mut saved = TaskPrLinks::default();
    saved.choose(&snap, LinkOrigin::Manual, NOW);
    assert_eq!(saved.version, 1, "un lien GitHub reste lisible et modifiable par un Inser plus ancien");
    assert_eq!(saved.links.len(), 1);
    // Le choix explicite prime sur le reçu de publication de la tâche.
    let (report, res) = open(&forge, &saved, WT_A, Some(published_12()));
    assert_eq!(labels(&res.active), ["kev/app#12"]);
    assert!(res.active[0].saved && res.active[0].fresh);
    assert!(report.published.is_none() && report.suggestion.is_none());

    // Relance hors ligne : le dernier état reste, daté, sans être remplacé par du vide.
    let restored: TaskPrLinks =
        serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
    assert_eq!(restored, saved);
    forge.set_down(true);
    let (report, res) = open_at(&forge, &restored, WT_A, Some(published_12()), NOW + HOUR);
    let active = &res.active[0];
    assert!(!active.fresh);
    assert_eq!(
        active.snapshot.as_ref().map(|s| s.observed_at_ms),
        Some(NOW)
    );
    assert!(matches!(res.status, ForgeStatus::Unavailable(_)));
    let mut kept = restored.clone();
    assert!(!kept.observe(&report));
    assert_eq!(kept, restored);

    // Connexion rétablie : la lecture reprend.
    forge.set_down(false);
    let (report, res) = open_at(&forge, &restored, WT_A, None, NOW + 2 * HOUR);
    assert!(res.active[0].fresh);
    let mut renewed = restored.clone();
    assert!(renewed.observe(&report));
    assert_eq!(
        renewed.cached(&kev12).map(|s| s.observed_at_ms),
        Some(NOW + 2 * HOUR)
    );

    // Changement de compte : la projection en cache n'est plus montrée ni gardée.
    forge.set_account("other-user");
    let other = LinkReport { host: None, unread: None,
        read_at_ms: NOW + 3 * HOUR,
        forge: ForgeState::Ready("other-user".into()),
        remotes: vec![],
        links: vec![(kev12.clone(), Lookup::Unavailable("timeout".into()))],
        published: None,
        suggestion: None,
    };
    let res = resolve(&renewed, None, Some(&other));
    assert_eq!(res.active[0].snapshot, None);
    let mut switched = renewed.clone();
    assert!(switched.observe(&other));
    assert!(switched.last.is_empty());
    let (_, res) = open_at(&forge, &switched, WT_A, None, NOW + 3 * HOUR);
    assert_eq!(
        res.active[0].snapshot.as_ref().map(|s| s.account.as_str()),
        Some("other-user")
    );

    // Délier : local, sans appel, et masque reçu antérieur et suggestion jusqu'au prochain choix.
    forge.clear_calls();
    switched.unlink(&kev12, NOW + 4 * HOUR);
    assert!(forge.calls().is_empty());
    assert!(switched.links.is_empty() && switched.cached(&kev12).is_none());
    assert_eq!(switched.unlinked_at_ms, Some(NOW + 4 * HOUR));
    let (report, res) = open_at(
        &forge,
        &switched,
        WT_A,
        Some(published_12()),
        NOW + 5 * HOUR,
    );
    assert!(res.active.is_empty() && res.candidates.is_empty());
    assert!(report.suggestion.is_none() && report.published.is_none());
    // Une publication postérieure au retrait est de nouveau proposée.
    let later = PublishedPr {
        ts_ms: NOW + 4 * HOUR + 1,
        seq: 10,
        ..published_12()
    };
    let (_, res) = open_at(&forge, &switched, WT_A, Some(later), NOW + 5 * HOUR);
    assert_eq!(labels(&res.active), ["acme/app#12"]);
    // Un nouveau choix lève le masque.
    let Lookup::Found(snap) = lookup(&forge, WT_A, "acme/app#12") else {
        panic!()
    };
    switched.choose(&snap, LinkOrigin::Suggested, NOW + 6 * HOUR);
    assert_eq!(switched.unlinked_at_ms, None);
    forge.assert_reads_only();
}

#[test]
fn un_seul_lien_actif_par_depot_de_base() {
    let forge = world();
    let Lookup::Found(a12) = lookup(&forge, WT_A, "acme/app#12") else {
        panic!()
    };
    let Lookup::Found(a4) = lookup(&forge, WT_A, "acme/app#4") else {
        panic!()
    };
    let Lookup::Found(k12) = lookup(&forge, WT_A, "kev/app#12") else {
        panic!()
    };
    let mut saved = TaskPrLinks::default();
    saved.choose(&a12, LinkOrigin::Manual, NOW);
    saved.choose(&k12, LinkOrigin::Manual, NOW + 1);
    saved.choose(&a4, LinkOrigin::Manual, NOW + 2);
    let mut kept: Vec<String> = saved.links.iter().map(|l| l.pr.label()).collect();
    kept.sort();
    assert_eq!(kept, ["acme/app#4", "kev/app#12"]);
    // Un ancien fichier, ou un champ inconnu, se relit.
    let old: TaskPrLinks = serde_json::from_value(json!({"links": [], "later": true})).unwrap();
    assert_eq!(old, TaskPrLinks::default());
}

#[test]
fn etat_fusionne_et_fork_supprime_restent_lisibles() {
    let forge = world();
    let mut merged = pr_json("acme/app", 20, None, "inser/gone", "2020aaa", "closed");
    merged["merged_at"] = json!("2026-12-01T10:00:00Z");
    forge.add(merged);
    let Lookup::Found(snap) = lookup(&forge, WT_A, "acme/app#20") else {
        panic!()
    };
    assert_eq!(
        (snap.state.as_str(), snap.head_owner.as_deref()),
        ("MERGED", None)
    );
}

#[test]
fn seules_les_lectures_partent() {
    let tools = ForgeTools::default();
    let request = |program: &str, args: &[&str]| {
        ExecRequest::new(program, "/synth").args(args.iter().copied())
    };
    for allowed in [
        request(
            "gh",
            &["api", "--method", "GET", "--hostname", "github.com", "user"],
        ),
        request(
            "gh",
            &[
                "api",
                "--method",
                "GET",
                "--hostname",
                "github.com",
                "repos/acme/app/pulls/12",
            ],
        ),
        request(
            "git",
            &[
                "-C",
                "/synth/worktrees/task-a",
                "rev-parse",
                "--abbrev-ref",
                "HEAD",
            ],
        ),
        request(
            "git",
            &[
                "-C",
                "/synth/worktrees/task-a",
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        ),
        request("git", &["-C", "/synth/worktrees/task-a", "remote", "-v"]),
    ] {
        assert_eq!(read_only(&tools, &allowed), Ok(()), "{:?}", allowed.args);
    }
    for refused in [
        request("gh", &["pr", "close", "12"]),
        request("gh", &["pr", "merge", "12", "--squash"]),
        request(
            "gh",
            &[
                "api",
                "--method",
                "POST",
                "--hostname",
                "github.com",
                "repos/acme/app/pulls",
            ],
        ),
        request(
            "gh",
            &[
                "api",
                "--method",
                "GET",
                "--hostname",
                "github.com",
                "-f",
                "x=y",
                "user",
            ],
        ),
        request(
            "gh",
            &[
                "api",
                "--method",
                "GET",
                "--hostname",
                "evil.example",
                "user",
            ],
        ),
        request(
            "gh",
            &[
                "api",
                "--method",
                "GET",
                "--hostname",
                "github.com",
                "--input",
            ],
        ),
        request("git", &["-C", "/synth", "push", "origin", "HEAD"]),
        request(
            "git",
            &[
                "-C",
                "/synth",
                "remote",
                "add",
                "x",
                "https://github.com/x/y",
            ],
        ),
        request("git", &["-C", "--exec-path=/x", "remote", "-v"]),
        // Sans dossier explicite, Git lirait le dossier courant : refusé.
        request("git", &["rev-parse", "--abbrev-ref", "HEAD"]),
        request("sh", &["-c", "gh api user"]),
    ] {
        assert!(read_only(&tools, &refused).is_err(), "{:?}", refused.args);
    }
}

#[test]
fn le_recu_exige_un_depot_source_identifiable() {
    let forge = world();
    let wrong = PublishedPr {
        remote: "ancien-nom".into(),
        ..published_12()
    };
    let (_, resolution) = open(&forge, &TaskPrLinks::default(), WT_A, Some(wrong));
    assert!(
        resolution
            .active
            .iter()
            .all(|l| l.origin != LinkOrigin::Published)
    );
}

#[test]
fn refuse_une_identite_de_pr_incoherente_et_une_saisie_avec_identifiants() {
    let mut res = pr_json(
        "acme/app",
        12,
        Some("acme/app"),
        "inser/task-a",
        "1212aaa",
        "open",
    );
    let opaque = "https://exemple:exemple@github.com/acme/app/pull/12";
    assert!(matches!(
        parse_pr_input(opaque),
        Err(InputRefusal::Unreadable)
    ));
    res["html_url"] = json!("https://github.com/acme/app/pull/13");
    assert!(PrSnapshot::from_rest(&res, "reader", NOW).is_none());
    res["html_url"] = json!("https://github.com/acme/app/pull/12");
    res["head"]["sha"] = json!("");
    assert!(PrSnapshot::from_rest(&res, "reader", NOW).is_none());
}

#[test]
fn refus_explicite_de_la_forge_masque_le_dernier_titre_et_invalide_le_cache() {
    let forge = world();
    let Lookup::Found(snap) = lookup(&forge, WT_A, "acme/app#12") else {
        panic!()
    };
    let mut saved = TaskPrLinks::default();
    saved.choose(&snap, LinkOrigin::Manual, NOW);
    let mut denied = open(&forge, &saved, WT_A, None).0;
    denied.links = vec![(snap.pr.clone(), Lookup::Forbidden("refus".into()))];
    assert!(
        resolve(&saved, None, Some(&denied)).active[0]
            .snapshot
            .is_none()
    );
    assert!(saved.observe(&denied));
    assert!(saved.cached(&snap.pr).is_none());
    assert_eq!(saved.links.len(), 1);
}

#[test]
fn pas_de_sortie_privee_dans_les_messages_de_forge() {
    for s in [
        "Forbidden (HTTP 403) opaque",
        "Unable to connect opaque",
        "rate limit opaque",
    ] {
        assert!(!said(&fail(s)).contains("opaque"));
    }
}

#[test]
fn gh_non_connecte_message_type_vers_gh_auth_login() {
    // GH2 : un `gh` sans jeton répond 401 à `GET user` ; le message disait « gh : code 1 ».
    let signed_out = [
        "gh: HTTP 401",
        "HTTP 401: Requires authentication (https://api.github.com/user)",
        "HTTP 401: Bad credentials (https://api.github.com/user)\nTry authenticating with:  gh auth login",
        "To get started with GitHub CLI, please run:  gh auth login\nAlternatively, populate the GH_TOKEN environment variable with a GitHub API authentication token.",
    ];
    for stderr in signed_out {
        let reason = crate::i18n::with_language(crate::i18n::Language::French, || match classify(&fail(stderr)) {
            Failure::Forbidden(e) => e,
            other => panic!("{stderr} : refus attendu, obtenu {other:?}"),
        });
        assert_eq!(reason, "gh n’est pas connecté à GitHub (lance `gh auth login`, puis relis)", "{stderr}");
        assert!(!reason.contains("code"), "{reason}");
        let en = crate::i18n::with_language(crate::i18n::Language::English, || said(&fail(stderr)));
        assert_eq!(en, "gh is not signed in to GitHub (run `gh auth login`, then read again)", "{stderr}");
    }
    // `gh` déconnecté sort avec le code 4, même sans message reconnu.
    let mut four = fail("");
    four.code = Some(4);
    assert!(matches!(classify(&four), Failure::Forbidden(e) if e.contains("gh auth login")));
    // Un refus de droits authentifié n'est pas « non connecté ».
    let denied = crate::i18n::with_language(crate::i18n::Language::French, || said(&fail("HTTP 403: Resource not accessible by integration")));
    assert!(!denied.contains("pas connecté"), "{denied}");
    // Le compte non connecté arrête la lecture avant toute autre requête.
    let forge = world();
    forge.set_denied(true);
    let (_, denied) = open(&forge, &TaskPrLinks::default(), WT_A, None);
    assert!(matches!(&denied.status, ForgeStatus::Forbidden(e) if e.contains("pas connecté") || e.contains("not signed in")), "{:?}", denied.status);
}

/// US75 : les valeurs passées à `gh api` restent littérales, sur un vrai dépôt Git local.
mod worktree_git;

/// US75 : en tête détachée, la recherche des PR de la branche d'origine, sur demande.
mod detached;

/// La forge de démo (`inser-test:gh`) suggère toujours `acme/app#12` : la recherche lui arrive
/// avec `head=acme%3Ainser%2Ftask-a`.
#[cfg(feature = "automation")]
#[test]
fn la_forge_de_demo_suggere_toujours_sa_pr() {
    let tools = ForgeTools {
        gh: "inser-test:gh".into(),
        git: "inser-test:git".into(),
        glab: Default::default(),
    };
    let request = TaskPrLinks::default().request(Some("/demo/worktrees/task-a".into()), None);
    let report = run(gather(&LocalForge, &tools, &request, NOW));
    assert!(
        matches!(&report.suggestion, Some(Lookup::Found(s)) if s.pr.label() == "acme/app#12"),
        "{:?}",
        report.suggestion
    );
}
