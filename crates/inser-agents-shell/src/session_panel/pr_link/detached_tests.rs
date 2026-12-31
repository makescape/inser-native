//! US75 · La fiche rendue d'une session en tête détachée, en anglais et en français.
//!
//! Doubles : harness simulé (son journal sert un `task.created` tel que Kernel 0.6.1 l'écrit,
//! avec `branch` de premier niveau, que le double n'écrit pas lui-même), forge simulée qui
//! répond à `gh` et `git` et compte chaque appel. Aucun réseau, aucun programme réel.

use super::*;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext};
use inser_agents::compose::storage::{LocalStore, set_local_store};
use inser_agents::harness::mock::{MockHarness, MockOptions, Override};
use inser_agents::harness::{HarnessClient, set_harness_client};
use inser_agents::persist::{Storage, set_storage};
use inser_agents::store::{HarnessLink, View};
use inser_core::backend::{BackendError, ExecOutput, ExecRequest};
use inser_core::i18n::{Language, with_language};
use serde_json::{Value, json};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

const WT: &str = "/synth/orcharness/worktrees/desk-tache";
const X: &str = "suivi-worktree";

#[derive(Default)]
struct Bench {
    remotes: Vec<(&'static str, &'static str)>,
    prs: Vec<Value>,
    denied: bool,
    /// D02 : la liste des PR répond 404 (dépôt privé masqué par GitHub).
    missing: bool,
    /// D02 : le compte que rend `GET user` (`synth-user` par défaut).
    login: Option<&'static str>,
    gate: Option<futures::channel::oneshot::Receiver<()>>,
    /// La branche du dossier ; `None` : tête détachée.
    branch: Option<&'static str>,
    /// Le GitLab des remotes : ce qu'il répond au jeton.
    lab: Option<Lab>,
    calls: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Lab {
    /// Le projet répond, sans merge request pour la branche.
    Empty,
    /// Le jeton ne voit pas ce projet : 404.
    Hidden,
    /// Le jeton a été révoqué depuis la dernière lecture : 401.
    Revoked,
}

const LAB: &str = "gitlab.fiche.exemple.org";

fn glab(args: &[&str], lab: Option<Lab>) -> ExecOutput {
    let refused = |status: &str| ExecOutput { stdout: format!("HTTP/2.0 {status}\n\n{{\"message\":\"non\"}}").into_bytes(), stderr: vec![], code: Some(1), timed_out: false, cancelled: false };
    let found = |body: Value| out(format!("HTTP/2.0 200 OK\n\n{body}"), 0);
    match args {
        ["auth", "status", "--hostname", host] => out(format!("{host}\n  ✓ Logged in to {host} as dev.essai\n"), 0),
        ["config", "get", key, "--host", host] => out(match *key { "api_host" => host.to_string(), "api_protocol" => "https".into(), "skip_tls_verify" => "false".into(), _ => String::new() }, 0),
        [.., "user"] if lab == Some(Lab::Revoked) => refused("401 Unauthorized"),
        [.., "user"] => found(json!({"username": "dev.essai"})),
        _ if lab == Some(Lab::Hidden) => refused("404 Not Found"),
        _ => found(json!([])),
    }
}

#[derive(Clone, Default)]
struct Forge(Arc<Mutex<Bench>>);

impl Forge {
    fn gh(&self) -> Vec<String> {
        let calls = self.0.lock().unwrap().calls.clone();
        calls.into_iter().filter_map(|c| c.strip_prefix("gh ").map(str::to_string)).collect()
    }
    fn searches(&self) -> usize {
        self.gh().iter().filter(|e| e.contains("?head=")).count()
    }
}

fn out(stdout: String, code: i32) -> ExecOutput {
    let (stdout, stderr) = if code == 0 { (stdout.into_bytes(), vec![]) } else { (vec![], stdout.into_bytes()) };
    ExecOutput { stdout, stderr, code: Some(code), timed_out: false, cancelled: false }
}

impl ForgeRunner for Forge {
    fn exec<'a, 'b, 'c>(&'a self, request: &'b ExecRequest) -> Pin<Box<dyn Future<Output = Result<ExecOutput, BackendError>> + Send + 'c>>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        let args: Vec<String> = request.args.clone();
        // `glab` est désigné par son chemin.
        let program = if request.program.ends_with("glab") { "glab".to_string() } else { request.program.clone() };
        let bench = self.0.clone();
        Box::pin(async move {
            let (gate, answer) = {
                let mut b = bench.lock().unwrap();
                let shown = if program == "git" { args[2..].join(" ") } else { args.last().cloned().unwrap_or_default() };
                b.calls.push(format!("{program} {shown}"));
                let a: Vec<&str> = args.iter().map(String::as_str).collect();
                match (program.as_str(), a.as_slice()) {
                    // Une autre session lit son propre dossier : ce n'est pas un dépôt ici.
                    ("git", ["-C", folder, ..]) if *folder != WT => (None, out("fatal: not a git repository".into(), 128)),
                    ("git", ["-C", _, rest @ ..]) => {
                        let answer = match rest {
                            ["rev-parse", "--abbrev-ref", "HEAD"] => out(format!("{}\n", b.branch.unwrap_or("HEAD")), 0),
                            ["remote", "-v"] => out(b.remotes.iter().map(|(n, u)| format!("{n}\t{u} (fetch)\n")).collect(), 0),
                            _ => out("fatal: HEAD does not point to a branch".into(), 128),
                        };
                        (None, answer)
                    }
                    ("glab", args) => (None, glab(args, b.lab)),
                    ("gh", [.., "user"]) => (None, out(json!({"login": b.login.unwrap_or("synth-user")}).to_string(), 0)),
                    // D02 : une saisie `12` lit `repos/…/pulls/12`.
                    ("gh", [.., endpoint]) if !endpoint.contains('?') => {
                        let (path, number) = endpoint.rsplit_once("/pulls/").expect("une PR");
                        let base = path.trim_start_matches("repos/");
                        let found = b.prs.iter().find(|p| {
                            p["number"].as_u64() == number.parse::<u64>().ok()
                                && format!("{}/{}", p["base"]["repo"]["owner"]["login"].as_str().unwrap(), p["base"]["repo"]["name"].as_str().unwrap()) == base
                        });
                        (None, match found {
                            Some(p) => out(p.to_string(), 0),
                            None => out("gh: Not Found (HTTP 404)".into(), 1),
                        })
                    }
                    ("gh", [.., _]) if b.missing => (None, out("gh: Not Found (HTTP 404)".into(), 1)),
                    ("gh", [.., endpoint]) if b.denied => {
                        let _ = endpoint;
                        (None, out("gh: Resource not accessible by integration (HTTP 403)".into(), 1))
                    }
                    ("gh", [.., endpoint]) => {
                        let (path, query) = endpoint.split_once('?').expect("seules des recherches après le compte");
                        let base = path.trim_start_matches("repos/").trim_end_matches("/pulls").to_string();
                        let head = query.split('&').find_map(|kv| kv.strip_prefix("head=")).unwrap().replace("%3A", ":");
                        let (owner, reference) = head.split_once(':').unwrap();
                        let list: Vec<Value> = b
                            .prs
                            .iter()
                            .filter(|p| {
                                format!("{}/{}", p["base"]["repo"]["owner"]["login"].as_str().unwrap(), p["base"]["repo"]["name"].as_str().unwrap()) == base
                                    && p["head"]["repo"]["owner"]["login"] == owner
                                    && p["head"]["ref"] == reference
                            })
                            .cloned()
                            .collect();
                        (b.gate.take(), out(Value::Array(list).to_string(), 0))
                    }
                    _ => (None, out("inattendu".into(), 1)),
                }
            };
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            Ok(answer)
        })
    }
}

fn pr(number: u64, head: &str, title: &str, state: &str) -> Value {
    let (ho, hr) = head.split_once('/').unwrap();
    json!({
        "number": number, "title": title, "html_url": format!("https://github.com/acme/recette/pull/{number}"),
        "state": if state == "open" { "open" } else { "closed" }, "draft": false,
        "merged_at": if state == "merged" { json!("2026-12-01T10:00:00Z") } else { Value::Null },
        "base": {"ref": "main", "sha": "b0b0b0b", "repo": {"name": "recette", "owner": {"login": "acme"}}},
        "head": {"ref": X, "sha": format!("{number:0>7}"), "repo": {"name": hr, "owner": {"login": ho}}}
    })
}

/// `task.created` tel que Kernel 0.6.1 l'écrit pour un worktree (relevé fr2, chemins remplacés).
fn kernel_created(branch: Option<&str>) -> Value {
    let mut payload = json!({"repo": "/p/recette", "worktree": WT, "inPlace": false, "base": "d03e4de"});
    if let Some(b) = branch {
        payload["branch"] = json!(b);
    }
    payload
}

struct Fiche {
    window: AnyWindowHandle,
    view: Entity<SessionPanelView>,
    forge: Forge,
}

/// Ouvre la fiche de `tache` : son `task.created` vaut `created` ; `autre` est une seconde session.
fn open(cx: &mut TestAppContext, created: Value, prs: Vec<Value>) -> Fiche {
    open_on(cx, created, Bench { remotes: vec![("origin", "https://github.com/acme/recette.git")], prs, ..Default::default() })
}

fn open_on(cx: &mut TestAppContext, created: Value, bench: Bench) -> Fiche {
    // Sur GitLab, la fiche telle qu'elle s'ouvre : sans l'action facultative, qui montre toujours la section.
    let actions = bench.lab.is_none();
    let forge = Forge(Arc::new(Mutex::new(bench)));
    let mock = MockHarness::new(MockOptions::instant());
    let journal: Override = Arc::new(move |params: Value, m: &MockHarness| {
        if params["kind"] == "task.created" {
            let task = params["taskId"].as_str().unwrap_or_default().to_string();
            let payload = if task == "tache" { created.clone() } else { json!({"repo": "/p/autre", "inPlace": true}) };
            let event = json!({"taskId": task, "turn": null, "seq": 1, "tsMs": 1, "kind": "task.created", "payload": payload});
            return Box::pin(async move { Ok(json!([event])) });
        }
        m.real_call("harness_journal", params)
    });
    mock.set_override("harness_journal", Some(journal));
    let runner = forge.clone();
    let (window, view) = cx.update(|cx| {
        gpui_kit::init(cx);
        inser_ui::appearance::init(None, None, cx);
        set_storage(cx, Storage::memory());
        set_local_store(cx, LocalStore::memory());
        set_harness_client(cx, Some(HarnessClient::new(mock.clone())));
        cx.set_global(TestForge(Arc::new(runner)));
        inser_agents_ui::init(cx);
        let store = cx.new(|_| {
            let mut s = AgentsStore::empty();
            s.link = HarnessLink::Ready;
            s.view = View::Sessions;
            s.panes = vec!["tache".into()];
            for (id, repo) in [("tache", "/p/recette"), ("autre", "/p/autre")] {
                s.tasks.insert(id.into(), serde_json::from_value(json!({"taskId": id, "repo": repo, "engine": "codex", "state": "idle"})).unwrap());
            }
            s
        });
        AgentsStore::set_global(cx, store);
        // Une seconde ouverture dans le même contexte ne referme pas la fiche.
        // La recherche de PR est une action facultative de la fiche.
        if actions {
            show_section(Section::Actions, cx);
        }
        SessionPanel::global(cx).update(cx, |p, cx| {
            p.set_inline("tache", true, cx);
        });
        gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| SessionPanelView::new(w, cx))).unwrap()
    });
    let fiche = Fiche { window, view, forge };
    render(cx, &fiche);
    render(cx, &fiche);
    fiche
}

fn render(cx: &mut TestAppContext, f: &Fiche) {
    cx.update_window(f.window, |_, w, cx| w.render_frame(cx)).unwrap();
    cx.run_until_parked();
}

fn click(cx: &mut TestAppContext, f: &Fiche, id: &'static str) {
    render(cx, f);
    cx.update_window(f.window, |_, w, cx| {
        w.render_frame(cx);
        w.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
    render(cx, f);
}

/// Les textes lus de la section « Pull request » : notes d'origine et de détail.
fn notes(cx: &mut TestAppContext, f: &Fiche) -> Vec<String> {
    cx.update_window(f.window, |_, w, cx| {
        w.render_frame(cx);
        ["origin", "detail"]
            .iter()
            .flat_map(|g| (0..40).map(move |i| format!("agents-sp-pr-{g}-note-{i}")))
            .filter_map(|id| w.try_find(SharedString::from(id)).and_then(|n| n.label().map(str::to_string)))
            .collect()
    })
    .unwrap()
}

fn label(cx: &mut TestAppContext, f: &Fiche, id: &str) -> Option<String> {
    let id = SharedString::from(id.to_string());
    cx.update_window(f.window, |_, w, cx| {
        w.render_frame(cx);
        w.try_find(id).and_then(|n| n.label().map(str::to_string))
    })
    .unwrap()
}

fn linked(cx: &mut TestAppContext) -> Vec<(String, LinkOrigin)> {
    cx.update(|cx| AgentsStore::global(cx).read(cx).pr_links("tache", cx)).unwrap().links.iter().map(|l| (l.pr.label(), l.origin)).collect()
}

/// « Aucune pull request trouvée » dans l'une ou l'autre langue, quel que soit le complément.
fn says_none_found(notes: &[String]) -> bool {
    notes.iter().any(|n| n.starts_with("No pull request found") || n.starts_with("Aucune pull request trouvée"))
}

fn origin_link_label() -> &'static str {
    tr("Link this branch’s PR…", "Lier la PR de cette branche…")
}

/// Aucune lecture GitHub avant le clic (seul le compte, comme sur `main`) ; au clic, une seule
/// recherche ; une PR unique est proposée, pas liée ; le choix la lie à la main.
fn une_seule_pr(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        let f = open(cx, kernel_created(Some(X)), vec![pr(3, "acme/recette", "Corriger le suivi", "open"), pr(9, "acme/recette-fork", "Fork homonyme", "open")]);
        let shown = notes(cx, &f);
        assert!(shown.contains(&origin_line(X)), "{shown:?}");
        assert!(!says_none_found(&shown), "rien n'a été cherché : {shown:?}");
        assert_eq!(label(cx, &f, "agents-sp-pr-origin-link").as_deref(), Some(origin_link_label()));
        assert_eq!(label(cx, &f, "agents-sp-pr-link").as_deref(), Some(tr("Link a pull request…", "Lier une pull request…")), "le champ d'URL reste");
        assert_eq!(f.forge.gh(), ["user"], "aucune lecture GitHub de plus avant le clic");
        assert_eq!(f.forge.searches(), 0);

        click(cx, &f, "agents-sp-pr-origin-link");
        assert_eq!(f.forge.searches(), 1, "un dépôt, un propriétaire : une recherche");
        assert_eq!(f.forge.gh(), ["user", "user", "repos/acme/recette/pulls?head=acme%3Asuivi-worktree&state=all&per_page=20"]);
        assert!(linked(cx).is_empty(), "une seule PR n'est jamais liée d'office");
        let name = label(cx, &f, "agents-sp-pr-branch-candidate-0").expect("une candidate à choisir");
        let open = pr_state("OPEN", false);
        assert_eq!(name, format!("acme/recette#3 Corriger le suivi · {open} · source acme/recette"));
        assert_eq!(label(cx, &f, "agents-sp-pr-branch-candidate-1"), None, "le fork homonyme acme/recette-fork est écarté");
        let shown = notes(cx, &f);
        assert!(!says_none_found(&shown), "{shown:?}");
        assert!(shown.iter().any(|n| n == tr("Choose the pull request to link to this session:", "Choisis la pull request à lier à cette session :")));
        assert_eq!(label(cx, &f, "agents-sp-pr-origin-link").as_deref(), Some(origin_link_label()), "le bouton garde sa place et le focus");

        click(cx, &f, "agents-sp-pr-branch-candidate-0");
        assert_eq!(linked(cx), [("acme/recette#3".to_string(), LinkOrigin::Manual)]);
        assert_eq!(f.forge.searches(), 1, "le choix ne relit pas GitHub");
        assert_eq!(label(cx, &f, "agents-sp-pr-origin-link"), None, "une PR liée : plus d'offre");
    });
}

#[gpui_kit::test]
fn tete_detachee_une_seule_pr_choisie_en(cx: &mut TestAppContext) {
    une_seule_pr(cx, Language::English);
}

#[gpui_kit::test]
fn tete_detachee_une_seule_pr_choisie_fr(cx: &mut TestAppContext) {
    une_seule_pr(cx, Language::French);
}

/// Plusieurs PR (branche recréée : une fusionnée, une ouverte) et plus de trois dépôts : tout
/// reste à choisir, la borne est dite ; le choix de la fusionnée est permis.
fn plusieurs_pr(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        let f = open(cx, kernel_created(Some(X)), vec![pr(3, "acme/recette", "Première version", "merged"), pr(12, "acme/recette", "Seconde version", "open")]);
        f.forge.0.lock().unwrap().remotes.extend([
            ("alice", "https://github.com/alice/recette.git"),
            ("bob", "https://github.com/bob/recette.git"),
            ("carol", "https://github.com/carol/recette.git"),
        ]);
        click(cx, &f, "agents-sp-pr-origin-link");
        assert_eq!(f.forge.searches(), 9, "trois dépôts de base, trois propriétaires");
        let merged = pr_state("MERGED", false);
        let open = pr_state("OPEN", false);
        assert_eq!(label(cx, &f, "agents-sp-pr-branch-candidate-0"), Some(format!("acme/recette#3 Première version · {merged} · source acme/recette")));
        assert_eq!(label(cx, &f, "agents-sp-pr-branch-candidate-1"), Some(format!("acme/recette#12 Seconde version · {open} · source acme/recette")));
        let shown = notes(cx, &f);
        assert!(shown.contains(&branch_bounded_line()), "{shown:?}");
        assert!(!says_none_found(&shown), "{shown:?}");
        assert!(linked(cx).is_empty());
        click(cx, &f, "agents-sp-pr-branch-candidate-0");
        assert_eq!(linked(cx), [("acme/recette#3".to_string(), LinkOrigin::Manual)]);
    });
}

#[gpui_kit::test]
fn tete_detachee_choix_parmi_plusieurs_en(cx: &mut TestAppContext) {
    plusieurs_pr(cx, Language::English);
}

#[gpui_kit::test]
fn tete_detachee_choix_parmi_plusieurs_fr(cx: &mut TestAppContext) {
    plusieurs_pr(cx, Language::French);
}

/// X incertaine (absente, sur place) : rien de nouveau, la fiche de `main` (réponse vide et
/// champ d'URL), aucune recherche.
fn x_incertaine(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        for created in [kernel_created(None), json!({"repo": "/p/recette", "worktree": WT, "inPlace": true, "branch": X}), json!({"truncated": format!("{{\"worktree\":\"{WT}\",\"inPlace\":false,\"branch\":\"{X}\"")})] {
            let f = open(cx, created.clone(), vec![pr(3, "acme/recette", "Corriger", "open")]);
            let shown = notes(cx, &f);
            assert!(!shown.iter().any(|n| n.contains(X)), "{created} : {shown:?}");
            assert_eq!(label(cx, &f, "agents-sp-pr-origin-link"), None);
            assert!(shown.iter().any(|n| n == tr("No pull request found for this session", "Aucune pull request trouvée pour cette session")), "{shown:?}");
            assert_eq!(label(cx, &f, "agents-sp-pr-link").as_deref(), Some(tr("Link a pull request…", "Lier une pull request…")));
            assert_eq!(f.forge.searches(), 0);
        }
    });
}

#[gpui_kit::test]
fn branche_d_origine_incertaine_rien_de_nouveau_en(cx: &mut TestAppContext) {
    x_incertaine(cx, Language::English);
}

#[gpui_kit::test]
fn branche_d_origine_incertaine_rien_de_nouveau_fr(cx: &mut TestAppContext) {
    x_incertaine(cx, Language::French);
}

/// Aucune PR : le message nomme X et le champ d'URL s'ouvre. Accès refusé : dit comme tel,
/// jamais « Aucune pull request trouvée ».
fn zero_puis_refus(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        let f = open(cx, kernel_created(Some(X)), vec![]);
        click(cx, &f, "agents-sp-pr-origin-link");
        let shown = notes(cx, &f);
        assert!(shown.contains(&branch_empty_line(X)), "{shown:?}");
        assert!(!shown.iter().any(|n| n == tr("No pull request found for this session", "Aucune pull request trouvée pour cette session")));
        assert_eq!(label(cx, &f, "agents-sp-pr-link-submit").as_deref(), Some(tr("Link", "Lier")), "le champ d'URL est ouvert");
        assert!(linked(cx).is_empty());

        click(cx, &f, "agents-sp-pr-link-cancel");
        f.forge.0.lock().unwrap().denied = true;
        click(cx, &f, "agents-sp-pr-origin-link");
        let shown = notes(cx, &f);
        let denied = tr("GitHub access denied: ", "Accès à GitHub refusé : ");
        assert!(shown.iter().any(|n| n.starts_with(denied)), "{shown:?}");
        assert!(!says_none_found(&shown), "un refus n'est pas une absence : {shown:?}");
    });
}

#[gpui_kit::test]
fn aucune_pr_puis_acces_refuse_en(cx: &mut TestAppContext) {
    zero_puis_refus(cx, Language::English);
}

#[gpui_kit::test]
fn aucune_pr_puis_acces_refuse_fr(cx: &mut TestAppContext) {
    zero_puis_refus(cx, Language::French);
}

/// Une réponse arrivée après un changement de session, ou après une déliaison faite ailleurs,
/// est ignorée : aucune candidate, rien de lié.
fn reponse_perimee(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        for change in ["session", "deliaison"] {
            let f = open(cx, kernel_created(Some(X)), vec![pr(3, "acme/recette", "Corriger", "open")]);
            let (release, gate) = futures::channel::oneshot::channel();
            f.forge.0.lock().unwrap().gate = Some(gate);
            click(cx, &f, "agents-sp-pr-origin-link");
            let searching = tr_format!("Searching GitHub for pull requests from {X}…", "Recherche sur GitHub des pull requests de {X}…");
            assert!(notes(cx, &f).contains(&searching), "{change}");
            match change {
                "session" => cx.update(|cx| {
                    AgentsStore::global(cx).update(cx, |s, cx| {
                        s.panes = vec!["autre".into()];
                        cx.notify();
                    });
                    SessionPanel::global(cx).update(cx, |p, cx| p.set_inline("autre", true, cx));
                }),
                _ => cx.update(|cx| {
                    let store = AgentsStore::global(cx);
                    store.update(cx, |s, cx| s.unlink_pr("tache", &PrRef::github("acme", "recette", 99).unwrap(), cx)).unwrap();
                }),
            }
            render(cx, &f);
            let shown = if change == "session" { "autre" } else { "tache" };
            f.view.read_with(cx, |view, _| assert_eq!(view.card.as_ref().map(|c| c.task_id.as_str()), Some(shown), "{change}"));
            release.send(()).unwrap();
            cx.run_until_parked();
            render(cx, &f);
            assert_eq!(f.forge.searches(), 1, "{change}");
            assert_eq!(label(cx, &f, "agents-sp-pr-branch-candidate-0"), None, "{change} : réponse ignorée");
            f.view.read_with(cx, |view, _| {
                let link = &view.card.as_ref().unwrap().link;
                assert!(link.picked.is_none(), "{change}");
                assert!(!matches!(link.branch, Some(BranchState::Done(_))), "{change}");
            });
            assert!(linked(cx).is_empty(), "{change}");
        }
    });
}

#[gpui_kit::test]
fn reponse_apres_changement_de_session_ou_deliaison_ignoree_en(cx: &mut TestAppContext) {
    reponse_perimee(cx, Language::English);
}

#[gpui_kit::test]
fn reponse_apres_changement_de_session_ou_deliaison_ignoree_fr(cx: &mut TestAppContext) {
    reponse_perimee(cx, Language::French);
}

// ---------- D02 : corrections de la revue RU75D-R01 ----------

/// Une PR d'une autre branche que X.
fn pr_of(number: u64, branch: &str, title: &str) -> Value {
    let mut p = pr(number, "acme/recette", title, "open");
    p["head"]["ref"] = json!(branch);
    p
}

/// Tape dans le champ de liaison, qui a le focus à son ouverture (`set_value` n'émet pas
/// `Change` : ce ne serait pas une saisie).
fn type_link(cx: &mut TestAppContext, f: &Fiche, text: &'static str) {
    render(cx, f);
    let input = f.view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.editor.as_ref().map(|(i, _)| i.clone()).expect("champ ouvert"));
    cx.update_window(f.window, |_, w, cx| w.input(text, cx)).unwrap();
    cx.run_until_parked();
    render(cx, f);
    assert_eq!(cx.update(|cx| input.read(cx).value().to_string()), text);
    cx.run_until_parked();
    render(cx, f);
}

fn choose_line() -> &'static str {
    tr("Choose the pull request to link to this session:", "Choisis la pull request à lier à cette session :")
}

/// Point 1 · Une saisie modifiée ou validée efface la recherche par branche ; une nouvelle
/// recherche par branche remplace les candidates de la saisie. Jamais les PR d'un numéro sous la
/// branche X, jamais « Aucune pull request trouvée pour X » à côté de candidates.
fn recherches_non_melangees(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        // a) Recherche vide pour X, puis saisie modifiée et validée.
        let f = open(cx, kernel_created(Some(X)), vec![pr_of(12, "autre-branche", "Autre travail")]);
        click(cx, &f, "agents-sp-pr-origin-link");
        assert!(notes(cx, &f).contains(&branch_empty_line(X)));
        type_link(cx, &f, "12");
        let shown = notes(cx, &f);
        assert!(!shown.contains(&branch_empty_line(X)), "saisie modifiée : {shown:?}");
        click(cx, &f, "agents-sp-pr-link-submit");
        let shown = notes(cx, &f);
        assert!(!says_none_found(&shown), "{shown:?}");
        assert!(!shown.iter().any(|n| n == choose_line()), "jamais sous la branche X : {shown:?}");
        assert_eq!(label(cx, &f, "agents-sp-pr-branch-candidate-0"), None);
        assert!(label(cx, &f, "agents-sp-pr-candidate-0").is_some_and(|l| l.contains("acme/recette#12")), "la candidate de la saisie, à sa place");

        // b) Saisie prête, puis recherche vide pour X, puis validation sans modification.
        let f = open(cx, kernel_created(Some(X)), vec![pr_of(12, "autre-branche", "Autre travail")]);
        click(cx, &f, "agents-sp-pr-link");
        type_link(cx, &f, "12");
        click(cx, &f, "agents-sp-pr-origin-link");
        assert!(notes(cx, &f).contains(&branch_empty_line(X)));
        click(cx, &f, "agents-sp-pr-link-submit");
        let shown = notes(cx, &f);
        assert!(!says_none_found(&shown), "saisie validée : {shown:?}");
        assert!(!shown.iter().any(|n| n == choose_line()), "{shown:?}");
        assert!(label(cx, &f, "agents-sp-pr-candidate-0").is_some_and(|l| l.contains("acme/recette#12")));

        // c) Candidates de la saisie, puis recherche par branche : elles sont remplacées.
        f.forge.0.lock().unwrap().prs.push(pr(3, "acme/recette", "Corriger le suivi", "open"));
        click(cx, &f, "agents-sp-pr-origin-link");
        assert_eq!(label(cx, &f, "agents-sp-pr-candidate-0"), None, "plus de candidate de la saisie");
        assert!(label(cx, &f, "agents-sp-pr-branch-candidate-0").is_some_and(|l| l.starts_with("acme/recette#3 ")));
        assert_eq!(label(cx, &f, "agents-sp-pr-branch-candidate-1"), None, "jamais #12 sous X");
        assert!(linked(cx).is_empty());

        // d) Champ ouvert et vide, candidates de X, puis validation du champ vide (revue
        // RU75D-R02) : elles partent avec leur titre, sans devenir celles de la saisie.
        let f = open(cx, kernel_created(Some(X)), vec![pr(3, "acme/recette", "Corriger le suivi", "open")]);
        click(cx, &f, "agents-sp-pr-link");
        click(cx, &f, "agents-sp-pr-origin-link");
        assert!(label(cx, &f, "agents-sp-pr-branch-candidate-0").is_some());
        click(cx, &f, "agents-sp-pr-link-submit");
        assert_eq!(label(cx, &f, "agents-sp-pr-branch-candidate-0"), None);
        assert_eq!(label(cx, &f, "agents-sp-pr-candidate-0"), None, "jamais la PR de X comme candidate de la saisie");
        assert!(linked(cx).is_empty());
    });
}

#[gpui_kit::test]
fn saisie_et_recherche_par_branche_jamais_melangees_en(cx: &mut TestAppContext) {
    recherches_non_melangees(cx, Language::English);
}

#[gpui_kit::test]
fn saisie_et_recherche_par_branche_jamais_melangees_fr(cx: &mut TestAppContext) {
    recherches_non_melangees(cx, Language::French);
}

/// Point 2 · Une 404 sur la liste des PR se dit « dépôt introuvable ou inaccessible avec ce
/// compte », jamais « Aucune pull request trouvée pour X ».
fn depot_inaccessible(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        let f = open(cx, kernel_created(Some(X)), vec![]);
        f.forge.0.lock().unwrap().missing = true;
        click(cx, &f, "agents-sp-pr-origin-link");
        let shown = notes(cx, &f);
        let said = tr_format!(
            "GitHub access denied: Repository not found or not accessible with this account: acme/recette",
            "Accès à GitHub refusé : Dépôt introuvable ou inaccessible avec ce compte : acme/recette"
        );
        assert!(shown.contains(&said), "{shown:?}");
        assert!(!says_none_found(&shown), "une 404 n'est pas une absence : {shown:?}");
        assert!(linked(cx).is_empty());
    });
}

#[gpui_kit::test]
fn une_404_dit_depot_inaccessible_en(cx: &mut TestAppContext) {
    depot_inaccessible(cx, Language::English);
}

#[gpui_kit::test]
fn une_404_dit_depot_inaccessible_fr(cx: &mut TestAppContext) {
    depot_inaccessible(cx, Language::French);
}

/// Point 3 · Fiche lue sous `synth-user`, recherche sous un autre compte : aucune candidate,
/// le rapport est invalidé, la fiche demande une actualisation ; après relecture, la recherche
/// sous le compte courant fait choisir.
fn compte_change(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        let f = open(cx, kernel_created(Some(X)), vec![pr(3, "acme/recette", "Corriger le suivi", "open")]);
        f.forge.0.lock().unwrap().login = Some("autre-compte");
        click(cx, &f, "agents-sp-pr-origin-link");
        assert_eq!(f.forge.searches(), 1);
        assert_eq!(label(cx, &f, "agents-sp-pr-branch-candidate-0"), None, "aucune candidate d'un autre compte");
        let said = tr_format!(
            "The GitHub account changed since this panel was read (now autre-compte). Nothing was linked: refresh the panel.",
            "Le compte GitHub a changé depuis la lecture de la fiche (maintenant autre-compte). Rien n’a été lié : actualise le panneau."
        );
        let shown = notes(cx, &f);
        assert!(shown.contains(&said), "{shown:?}");
        assert!(!says_none_found(&shown), "{shown:?}");
        f.view.read_with(cx, |v, _| {
            let link = &v.card.as_ref().unwrap().link;
            assert!(link.report.is_none(), "le rapport lu sous synth-user est invalidé");
            assert!(link.picked.is_none() && link.branch.is_none());
        });
        assert!(linked(cx).is_empty());

        // Sans relecture, une nouvelle recherche ne fusionne toujours rien.
        click(cx, &f, "agents-sp-pr-origin-link");
        assert_eq!(label(cx, &f, "agents-sp-pr-branch-candidate-0"), None);
        assert!(notes(cx, &f).contains(&said));

        // Une erreur de saisie venue entre-temps n'est pas effacée par l'actualisation.
        click(cx, &f, "agents-sp-pr-link");
        click(cx, &f, "agents-sp-pr-link-submit");
        let refused = inser_core::session_panel::pr_link::parse_pr_input("").unwrap_err().text();
        assert!(notes(cx, &f).contains(&refused));
        f.view.update(cx, |v, cx| v.read_links(cx));
        cx.run_until_parked();
        render(cx, &f);
        assert!(notes(cx, &f).contains(&refused), "l'erreur de saisie reste");

        // Nouveau changement de compte, message affiché : l'actualisation le retire, et la
        // recherche sous le compte courant fait choisir.
        f.forge.0.lock().unwrap().login = Some("synth-user");
        click(cx, &f, "agents-sp-pr-origin-link");
        let asks = |notes: &[String]| notes.iter().any(|n| n.contains(tr("refresh the panel", "actualise le panneau")));
        assert!(asks(&notes(cx, &f)), "compte changé de nouveau");
        f.forge.0.lock().unwrap().login = Some("autre-compte");
        f.view.update(cx, |v, cx| v.read_links(cx));
        cx.run_until_parked();
        render(cx, &f);
        f.view.read_with(cx, |v, _| {
            let report = v.card.as_ref().unwrap().link.report.as_ref().expect("rapport relu");
            assert_eq!(report.forge.account(), Some("autre-compte"));
        });
        assert!(!asks(&notes(cx, &f)), "actualisée : plus rien à demander");
        click(cx, &f, "agents-sp-pr-origin-link");
        assert!(label(cx, &f, "agents-sp-pr-branch-candidate-0").is_some_and(|l| l.starts_with("acme/recette#3 ")));
        click(cx, &f, "agents-sp-pr-branch-candidate-0");
        assert_eq!(linked(cx), [("acme/recette#3".to_string(), LinkOrigin::Manual)]);
    });
}

#[gpui_kit::test]
fn compte_change_rien_n_est_fusionne_en(cx: &mut TestAppContext) {
    compte_change(cx, Language::English);
}

#[gpui_kit::test]
fn compte_change_rien_n_est_fusionne_fr(cx: &mut TestAppContext) {
    compte_change(cx, Language::French);
}

/// Avance le focus comme Tab jusqu'à `id` ; vrai s'il y arrive.
fn reach(cx: &mut TestAppContext, f: &Fiche, id: &'static str) -> bool {
    cx.update_window(f.window, |_, w, cx| {
        let target = gpui_kit::ElementId::Name(id.into());
        for _ in 0..60 {
            w.render_frame(cx);
            if w.find(target.clone()).focused() == Some(true) {
                return true;
            }
            w.focus_next(cx);
        }
        false
    })
    .unwrap()
}

fn press(cx: &mut TestAppContext, f: &Fiche, key: &str) {
    cx.update_window(f.window, |_, w, cx| w.press(key, cx)).unwrap();
    cx.run_until_parked();
    render(cx, f);
}

/// Point 4 · « Lier la PR de cette branche… » est un bouton : rôle, arrêt de Tab, Entrée et
/// Espace le déclenchent, comme les candidates.
fn bouton_au_clavier(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        for key in ["enter", "space"] {
            let f = open(cx, kernel_created(Some(X)), vec![pr(3, "acme/recette", "Corriger le suivi", "open")]);
            let role = cx.update_window(f.window, |_, w, cx| {
                w.render_frame(cx);
                w.find(SharedString::from("agents-sp-pr-origin-link")).role()
            });
            assert_eq!(role.unwrap(), Some(gpui_kit::Role::Button));
            assert!(reach(cx, &f, "agents-sp-pr-origin-link"), "{key} : la commande est un arrêt de Tab");
            assert_eq!(f.forge.searches(), 0, "le focus seul ne cherche rien");
            press(cx, &f, key);
            assert_eq!(f.forge.searches(), 1, "{key} déclenche la recherche");
            assert!(label(cx, &f, "agents-sp-pr-branch-candidate-0").is_some(), "{key}");
            // Le focus n'a pas bougé (recette RC75D-A01) : un seul Tab mène à la première PR.
            let focused = |cx: &mut TestAppContext, id: &'static str| {
                cx.update_window(f.window, |_, w, cx| {
                    w.render_frame(cx);
                    w.find(SharedString::from(id)).focused()
                })
                .unwrap()
            };
            assert_eq!(focused(cx, "agents-sp-pr-origin-link"), Some(true), "{key}");
            cx.update_window(f.window, |_, w, cx| w.focus_next(cx)).unwrap();
            assert_eq!(focused(cx, "agents-sp-pr-branch-candidate-0"), Some(true), "{key}");
            press(cx, &f, key);
            assert_eq!(linked(cx), [("acme/recette#3".to_string(), LinkOrigin::Manual)], "{key}");
        }
    });
}

/// Recettes RC75D-A01 et A02 : la fiche est étroite. La ligne montre le titre d'abord, entier et
/// aligné à gauche, puis « #numéro · état · dépôt source ». Après une déliaison, fiche rouverte, rien n'a
/// été cherché : aucune absence n'est annoncée.
fn titre_et_deliaison(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        let long = "Corriger le suivi des contrôles quand la tête change pendant la lecture ".repeat(3);
        let f = open(cx, kernel_created(Some(X)), vec![pr(3, "acme/recette", &long, "open"), pr(4, "acme/recette", "Court", "open")]);
        click(cx, &f, "agents-sp-pr-origin-link");
        let snapshot = f.view.read_with(cx, |v, _| v.card.as_ref().unwrap().link.picked.clone().unwrap()[0].clone());
        let (name, head, detail) = branch_candidate_texts(&snapshot, false);
        // Même numéro dans deux dépôts de base : le dépôt se lit à l'œil (revue RU75D-R05).
        let mut other = snapshot.clone();
        other.pr = PrRef::github("amont", "recette", 3).unwrap();
        assert!(several_bases(&[snapshot.clone(), other]) && !several_bases(&[snapshot.clone(), snapshot.clone()]));
        assert_eq!(branch_candidate_texts(&snapshot, true).2, format!("acme/recette#3 · {} · acme/recette", pr_state("OPEN", false)));
        assert_eq!(head, long.trim(), "le titre seul sur sa ligne");
        assert_eq!(detail, format!("#3 · {} · acme/recette", pr_state("OPEN", false)));
        assert_eq!(label(cx, &f, "agents-sp-pr-branch-candidate-0").as_deref(), Some(name.as_str()));
        cx.update_window(f.window, |_, w, cx| {
            w.render_frame(cx);
            let title = w.find(SharedString::from("agents-sp-pr-branch-title-0")).bounds();
            let row = w.find(SharedString::from("agents-sp-pr-branch-candidate-0")).bounds();
            assert!(title.size.width > row.size.width * 0.8, "le titre a la largeur de la ligne : {title:?} {row:?}");
            assert!(title.right() <= row.right() + px(0.5) && title.bottom() <= row.bottom() + px(0.5));
            // Titre court : même bord gauche, et le long titre occupe plus de deux lignes.
            let short = w.find(SharedString::from("agents-sp-pr-branch-title-1")).bounds();
            assert_eq!(short.left(), title.left());
            assert_eq!(short.size.width, title.size.width);
            assert!(title.size.height > short.size.height * 2.5, "titre entier : {title:?} {short:?}");
        })
        .unwrap();
        click(cx, &f, "agents-sp-pr-branch-candidate-0");
        cx.update(|cx| {
            let store = AgentsStore::global(cx);
            store.update(cx, |s, cx| s.unlink_pr("tache", &PrRef::github("acme", "recette", 3).unwrap(), cx)).unwrap();
        });
        // La fiche se ferme sur une autre session, puis se rouvre sur celle-ci.
        for task in ["autre", "tache"] {
            cx.update(|cx| {
                AgentsStore::global(cx).update(cx, |s, cx| {
                    s.panes = vec![task.into()];
                    cx.notify();
                });
                SessionPanel::global(cx).update(cx, |p, cx| {
                    p.set_inline(task, true, cx);
                });
            });
            render(cx, &f);
            render(cx, &f);
        }
        f.view.read_with(cx, |v, _| {
            let link = &v.card.as_ref().unwrap().link;
            assert!(!link.detached, "fiche neuve : la tête n'a pas été relue");
            assert!(link.report.is_some(), "lecture faite");
        });
        let shown = notes(cx, &f);
        assert!(!says_none_found(&shown), "rien n'a été cherché : {shown:?}");
    });
}

#[gpui_kit::test]
fn titre_lisible_et_aucune_fausse_absence_en(cx: &mut TestAppContext) {
    titre_et_deliaison(cx, Language::English);
}

#[gpui_kit::test]
fn titre_lisible_et_aucune_fausse_absence_fr(cx: &mut TestAppContext) {
    titre_et_deliaison(cx, Language::French);
}

#[gpui_kit::test]
fn lier_la_pr_de_la_branche_au_clavier_en(cx: &mut TestAppContext) {
    bouton_au_clavier(cx, Language::English);
}

#[gpui_kit::test]
fn lier_la_pr_de_la_branche_au_clavier_fr(cx: &mut TestAppContext) {
    bouton_au_clavier(cx, Language::French);
}

/// GitLab refuse et rien n'est lié : la fiche le dit, sans se relire seule. Une branche sans merge request ne dit rien,
/// comme avant.
fn gitlab_refuse(cx: &mut TestAppContext, lang: Language) {
    with_language(lang, || {
        let login = format!("glab auth login --hostname {LAB}");
        let hidden = tr("Repository not found or not accessible with this account: equipe/outils/app", "Dépôt introuvable ou inaccessible avec ce compte : equipe/outils/app").to_string();
        let revoked = tr_format!("`glab` is not signed in to {LAB}.", "`glab` n’est pas connecté à {LAB}.");
        for (lab, said, command) in [(Lab::Empty, vec![], None), (Lab::Hidden, vec![hidden], None), (Lab::Revoked, vec![revoked], Some(login))] {
            let bench = Bench { remotes: vec![("origin", "https://gitlab.fiche.exemple.org/equipe/outils/app.git")], branch: Some(X), lab: Some(lab), ..Default::default() };
            let f = open_on(cx, kernel_created(Some(X)), bench);
            assert_eq!(notes(cx, &f), said);
            assert_eq!(label(cx, &f, "agents-sp-pr-login"), command);
            let calls = |f: &Fiche| f.forge.0.lock().unwrap().calls.iter().filter(|c| c.starts_with("glab ")).count();
            let before = calls(&f);
            assert!(before > 0, "GitLab a été lu");
            for _ in 0..3 {
                cx.executor().advance_clock(std::time::Duration::from_secs(120));
                cx.run_until_parked();
                render(cx, &f);
            }
            assert_eq!(calls(&f), before, "aucune relecture sans geste");
        }
    });
}

/// Déliée puis relue, la fiche d'un dépôt GitLab parle toujours de GitLab, sans rien demander à GitHub.
#[gpui_kit::test]
fn delier_une_mr_garde_la_fiche_sur_gitlab(cx: &mut TestAppContext) {
    let bench = Bench { remotes: vec![("origin", "https://gitlab.fiche.exemple.org/equipe/outils/app.git")], branch: Some(X), lab: Some(Lab::Empty), ..Default::default() };
    let f = open_on(cx, kernel_created(Some(X)), bench);
    let mr = PrRef::gitlab(LAB, "equipe/outils/app", 2).unwrap();
    let before = f.forge.gh();
    f.view.update(cx, |v, cx| {
        v.unlink(mr, cx);
        v.read_links(cx);
    });
    cx.run_until_parked();
    render(cx, &f);
    f.view.read_with(cx, |v, _| {
        let link = &v.card.as_ref().unwrap().link;
        assert_eq!((link.forge_kind(), link.report.as_ref().and_then(|r| r.host.as_deref())), (ForgeKind::GitLab, Some(LAB)));
    });
    let shown = notes(cx, &f);
    assert!(shown.iter().all(|n| !n.contains("GitHub")), "{shown:?}");
    assert_eq!(f.forge.gh(), before, "aucun appel de plus à GitHub");
}

/// Le jeton est révoqué avec une merge request liée : elle reste montrée, avec le motif et la commande de connexion.
#[gpui_kit::test]
fn un_jeton_revoque_garde_la_mr_liee_et_dit_comment_se_reconnecter(cx: &mut TestAppContext) {
    let bench = Bench { remotes: vec![("origin", "https://gitlab.fiche.exemple.org/equipe/outils/app.git")], branch: Some(X), lab: Some(Lab::Revoked), ..Default::default() };
    let f = open_on(cx, kernel_created(Some(X)), bench);
    let pr = PrRef::gitlab(LAB, "equipe/outils/app", 2).unwrap();
    let seen = PrSnapshot {
        url: pr.url(), pr, title: "Ajoute la médiane".into(), state: "OPEN".into(), is_draft: false, base_ref: "main".into(), base_sha: None, head_owner: Some("equipe/outils".into()), head_repo: Some("app".into()),
        head_ref: X.into(), head_sha: "d".repeat(40), observed_at_ms: 1_000, account: "dev.essai".into(),
    };
    cx.update(|cx| AgentsStore::global(cx).update(cx, |s, cx| s.choose_pr("tache", &seen, LinkOrigin::Manual, cx))).unwrap();
    f.view.update(cx, |v, cx| v.read_links(cx));
    cx.run_until_parked();
    render(cx, &f);
    assert_eq!(linked(cx), [("equipe/outils/app!2".to_string(), LinkOrigin::Manual)]);
    let shown = notes(cx, &f);
    assert!(shown.iter().any(|n| n.ends_with(&format!("`glab` is not signed in to {LAB}."))), "{shown:?}");
    assert_eq!(label(cx, &f, "agents-sp-pr-login"), Some(format!("glab auth login --hostname {LAB}")));
}

#[gpui_kit::test]
fn gitlab_refuse_et_la_fiche_le_dit_en(cx: &mut TestAppContext) {
    gitlab_refuse(cx, Language::English);
}

#[gpui_kit::test]
fn gitlab_refuse_et_la_fiche_le_dit_fr(cx: &mut TestAppContext) {
    gitlab_refuse(cx, Language::French);
}
