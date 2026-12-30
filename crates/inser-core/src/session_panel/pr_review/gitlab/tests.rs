use std::sync::atomic::{AtomicU32, Ordering};

use async_trait::async_trait;

use super::*;
use crate::session_panel::forge::glab::GlabTools;

const HOST: &str = "gitlab.exemple.org";
const DIFF: &str = "@@ -1,3 +1,4 @@\n def mediane(xs):\n-    ys = xs\n+    ys = sorted(xs)\n+    n = len(ys)\n     return ys[len(ys) // 2]\n";

fn tools(host: &str) -> ForgeTools {
    ForgeTools { gh: "gh".into(), git: "git".into(), glab: GlabTools { program: "glab".into(), hosts: vec![host.into()], off: vec![] } }
}

fn head() -> String {
    "d".repeat(40)
}

fn scope(host: &str, head: &str) -> Scope {
    let key = DiscussionKey::new(PrRef::gitlab(host, "equipe/outils/app", 2).unwrap(), "relecteur", head).unwrap();
    Scope::new(&key, "main", "s", "p").unwrap()
}

fn note(id: &str, side: NoteSide, start: Option<u32>, line: u32, body: &str) -> PublicNote {
    PublicNote { id: id.into(), anchor: NoteAnchor { path: "src/mediane.py".into(), side, start_line: start, line }, body: body.into() }
}

fn review(scope: Scope, event: ReviewEvent, body: &str, notes: Vec<PublicNote>) -> Intent {
    Intent::new("i", PublicAction::Review(ReviewPreview { id: "p".into(), scope, event, body: body.into(), notes, created_at_ms: 1 }), 1)
}

fn current() -> Current {
    Current { session: "s".into(), profile: "p".into() }
}

async fn run(runner: &dyn ForgeRunner, tools: ForgeTools, intent: &mut Intent) {
    execute(&PublicForge::injected(runner, tools), intent, &current(), &HashSet::new(), 5, |_| {}).await.unwrap();
}

#[derive(Default)]
struct World {
    drafts: Vec<Value>,
    notes: Vec<Value>,
    approved: bool,
    next: u64,
    head: String,
    sent: Vec<String>,
}

/// Une petite instance. `cut` : après ce nombre d'écritures, plus rien ne répond, comme un Inser tué.
struct Double {
    world: Mutex<World>,
    cut: AtomicU32,
    resolved: Mutex<bool>,
}

impl Double {
    fn new() -> Self {
        // Un brouillon commencé sur le site, avant toute revue d'Inser.
        let web = json!({ "id": 900, "note": "Commencé sur le site", "position": null });
        Self { world: Mutex::new(World { drafts: vec![web], next: 10, head: head(), ..Default::default() }), cut: AtomicU32::new(u32::MAX), resolved: Mutex::new(false) }
    }
    fn bodies(&self) -> Vec<String> {
        self.world.lock().unwrap().notes.iter().map(|n| n["body"].as_str().unwrap().into()).collect()
    }
    fn drafts_left(&self) -> Vec<u64> {
        self.world.lock().unwrap().drafts.iter().map(|d| d["id"].as_u64().unwrap()).collect()
    }
}

#[async_trait]
impl ForgeRunner for Double {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        let ok = |stdout: String| Ok(ExecOutput { stdout: stdout.into(), code: Some(0), ..Default::default() });
        if args[0] == "config" {
            return ok(match args[2] { "api_host" => HOST, "api_protocol" => "https", "skip_tls_verify" => "false", _ => "" }.into());
        }
        let found = |body: Value| ok(format!("HTTP/2.0 200 OK\n\n{body}"));
        let fail = |status: &str| Ok(ExecOutput { stdout: format!("HTTP/2.0 {status}\n\n{{\"message\":\"non\"}}").into(), code: Some(1), ..Default::default() });
        let (method, path) = (args[2], *args.last().unwrap());
        let path = path.split('?').next().unwrap();
        let rest = path.strip_prefix("projects/equipe%2Foutils%2Fapp/merge_requests/2").unwrap_or(path);
        let mut w = self.world.lock().unwrap();
        if self.cut.load(Ordering::SeqCst) == 0 {
            return Ok(ExecOutput { timed_out: true, ..Default::default() });
        }
        if method != "GET" {
            self.cut.fetch_sub(1, Ordering::SeqCst);
        }
        let body: Value = request.stdin.as_deref().and_then(|b| serde_json::from_slice(b).ok()).unwrap_or_default();
        if method != "GET" {
            w.sent.push(format!("{method} {rest}"));
        }
        match (method, rest) {
            ("GET", "user") => found(json!({ "username": "relecteur" })),
            ("GET", "projects/equipe%2Foutils%2Fapp") => found(json!({ "permissions": { "project_access": { "access_level": 30 }, "group_access": null } })),
            ("GET", "") => found(json!({
                "state": "opened", "sha": w.head, "target_branch": "main", "author": { "username": "dev.essai" }, "web_url": format!("https://{HOST}/equipe/outils/app/-/merge_requests/2"),
                "diff_refs": { "base_sha": "a".repeat(40), "start_sha": "b".repeat(40), "head_sha": w.head },
            })),
            ("GET", "/diffs") => found(json!([{ "old_path": "src/mediane.py", "new_path": "src/mediane.py", "diff": DIFF }])),
            ("GET", "/approvals") => found(json!({ "user_can_approve": !w.approved, "user_has_approved": w.approved })),
            ("GET", "/draft_notes") => found(Value::Array(w.drafts.clone())),
            ("GET", "/discussions") => found(json!([{ "id": "1".repeat(40), "notes": w.notes }])),
            ("GET", rest) if rest.starts_with("/discussions/") => {
                let resolved = *self.resolved.lock().unwrap();
                let mut notes = vec![json!({ "id": 3, "system": false, "body": "Et si vide ?", "author": { "username": "dev.essai" }, "resolvable": true, "resolved": resolved, "position": { "head_sha": w.head } })];
                notes.extend(w.notes.iter().cloned().map(|mut n| {
                    n["resolved"] = json!(resolved);
                    n
                }));
                found(json!({ "id": rest.rsplit('/').next().unwrap(), "notes": notes }))
            }
            ("POST", "/approve") if body["sha"] != w.head => fail("409 Conflict"),
            // Relevé sur GitLab 19.7.0 : une seconde approbation rend 401.
            ("POST", "/approve") if w.approved => fail("401 Unauthorized"),
            ("POST", "/approve") => {
                w.approved = true;
                found(json!({}))
            }
            ("POST", "/draft_notes") => {
                w.next += 1;
                let draft = json!({ "id": w.next, "note": body["note"], "position": body["position"], "line_code": body["position"]["new_line"].as_u64().or(body["position"]["old_line"].as_u64()) });
                w.drafts.push(draft.clone());
                found(draft)
            }
            ("PUT", rest) if rest.ends_with("/publish") => {
                let id: u64 = rest.split('/').nth(2).unwrap().parse().unwrap();
                let at = w.drafts.iter().position(|d| d["id"] == id).unwrap();
                let draft = w.drafts.remove(at);
                w.next += 1;
                let id = w.next;
                w.notes.push(json!({ "id": id, "system": false, "body": draft["note"], "position": draft["position"], "author": { "username": "relecteur" }, "resolvable": false }));
                ok("HTTP/2.0 204 No Content\n\n".into())
            }
            ("DELETE", rest) => {
                let id: u64 = rest.rsplit('/').next().unwrap().parse().unwrap();
                w.drafts.retain(|d| d["id"] != id);
                ok("HTTP/2.0 204 No Content\n\n".into())
            }
            ("POST", rest) if rest.ends_with("/notes") => {
                w.next += 1;
                let id = w.next;
                w.notes.push(json!({ "id": id, "system": false, "body": body["body"], "author": { "username": "relecteur" }, "position": null, "resolvable": true, "resolved": false }));
                found(json!({ "id": id }))
            }
            ("PUT", _) => {
                *self.resolved.lock().unwrap() = body["resolved"] == true;
                found(json!({}))
            }
            other => panic!("{other:?}"),
        }
    }
}

fn two() -> Vec<PublicNote> {
    vec![note("a", NoteSide::Right, Some(2), 3, "Sur deux lignes."), note("b", NoteSide::Left, None, 2, "Avant, c’était trié ?")]
}

#[tokio::test]
async fn une_revue_part_note_par_note_et_laisse_les_brouillons_du_site() {
    let double = Double::new();
    let mut intent = review(scope(HOST, &head()), ReviewEvent::Comment, "Résumé.", two());
    run(&double, tools(HOST), &mut intent).await;
    let IntentState::Confirmed { receipt } = &intent.state else { panic!("{:?}", intent.state) };
    assert_eq!(receipt.notes.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert!(receipt.url.starts_with("https://gitlab.exemple.org/equipe/outils/app/-/merge_requests/2#note_"));
    assert_eq!(double.bodies(), ["Sur deux lignes.", "Avant, c’était trié ?", "Résumé."]);
    assert_eq!(double.drafts_left(), [900], "le brouillon commencé sur le site reste");
    assert!(double.world.lock().unwrap().sent.iter().all(|s| !s.contains("bulk")));
}

/// AC-106.5 : la coupure tombe entre la création et l'envoi.
#[tokio::test]
async fn une_revue_coupee_se_termine_sans_doublon() {
    // Deux brouillons et un résumé créés, rien de publié ; puis une seule note publiée.
    for (writes, summary) in [(3, "Résumé."), (4, "Résumé."), (2, "")] {
        let double = Double::new();
        double.cut.store(writes, Ordering::SeqCst);
        let mut intent = review(scope(HOST, &head()), ReviewEvent::Comment, summary, two());
        run(&double, tools(HOST), &mut intent).await;
        assert!(matches!(intent.state, IntentState::Unknown { .. }), "{:?}", intent.state);
        double.cut.store(u32::MAX, Ordering::SeqCst);
        let forge = PublicForge::injected(&double, tools(HOST));
        recheck(&forge, &mut intent, &HashSet::new(), 6).await;
        assert!(matches!(intent.state, IntentState::Confirmed { .. }), "{writes} : {:?}", intent.state);
        let mut bodies = double.bodies();
        bodies.sort();
        let wanted: Vec<&str> = ["Avant, c’était trié ?", summary, "Sur deux lignes."].into_iter().filter(|b| !b.is_empty()).collect();
        assert_eq!(bodies, wanted, "chaque note une seule fois");
        assert_eq!(double.drafts_left(), [900]);
    }
}

#[tokio::test]
async fn une_approbation_vise_le_commit_relu() {
    let double = Double::new();
    let mut intent = review(scope(HOST, &head()), ReviewEvent::Approve, "", vec![note("a", NoteSide::Right, None, 3, "Bien.")]);
    run(&double, tools(HOST), &mut intent).await;
    assert!(matches!(intent.state, IntentState::Confirmed { .. }), "{:?}", intent.state);
    assert_eq!(double.world.lock().unwrap().sent[0], "POST /approve", "d'abord ce que la forge vérifie");

    // Déjà donnée : le dire, sans prétendre que le compte est déconnecté.
    let mut again = review(scope(HOST, &head()), ReviewEvent::Approve, "", vec![]);
    run(&double, tools(HOST), &mut again).await;
    assert!(matches!(&again.state, IntentState::Refused { refusals, .. } if refusals[0].text().contains("already approved")), "{:?}", again.state);
    let direct = send(&PublicForge::injected(&double, tools(HOST)), &again.action).await;
    assert!(matches!(direct, Sent::Rejected(why) if why.contains("password")));

    // Un commit arrive entre la relecture et l'envoi : GitLab refuse, aucune note ne part.
    let double = Double::new();
    let forge = PublicForge::injected(&double, tools(HOST));
    let intent = review(scope(HOST, &"e".repeat(40)), ReviewEvent::Approve, "", vec![]);
    assert!(matches!(send(&forge, &intent.action).await, Sent::Rejected(_)));
    assert!(double.bodies().is_empty());
}

#[tokio::test]
async fn une_ligne_absente_du_diff_ne_part_pas() {
    let double = Double::new();
    let mut intent = review(scope(HOST, &head()), ReviewEvent::Comment, "R", vec![note("a", NoteSide::Right, None, 999, "x")]);
    run(&double, tools(HOST), &mut intent).await;
    assert!(matches!(&intent.state, IntentState::Refused { notes, .. } if notes[0].1 == Refusal::LineNotCommentable), "{:?}", intent.state);
    let mut asked = review(scope(HOST, &head()), ReviewEvent::RequestChanges, "R", vec![]);
    run(&double, tools(HOST), &mut asked).await;
    assert!(matches!(asked.state, IntentState::Refused { .. }));
    assert!(double.world.lock().unwrap().sent.is_empty());
}

#[test]
fn chaque_ligne_a_la_position_que_gitlab_attend() {
    let files = [FileDiff { old_path: "avant.py".into(), new_path: "src/mediane.py".into(), diff: DIFF.into() }];
    let refs = json!({ "base_sha": "a", "start_sha": "b", "head_sha": "c" });
    let at = |side, start, line| position(&note("n", side, start, line, "x").anchor, &files, &refs);
    let lines = |v: Option<Value>| v.map(|v| (v["old_line"].as_u64(), v["new_line"].as_u64()));
    assert_eq!(lines(at(NoteSide::Right, None, 1)), Some((Some(1), Some(1))), "inchangée : ses deux numéros");
    assert_eq!(lines(at(NoteSide::Right, None, 2)), Some((None, Some(2))));
    assert_eq!(lines(at(NoteSide::Left, None, 2)), Some((Some(2), None)));
    assert_eq!(lines(at(NoteSide::Right, None, 4)), Some((Some(3), Some(4))));
    assert_eq!(at(NoteSide::Right, None, 5), None);
    let range = at(NoteSide::Right, Some(2), 3).unwrap()["line_range"].clone();
    // Relevé sur GitLab 19.7.0 : empreinte du chemin, puis les deux numéros courants.
    assert_eq!(range["start"], json!({ "line_code": "b967251c229529db2470bd720edf902fa09af268_3_2", "type": "new" }));
    assert_eq!(range["end"]["line_code"], "b967251c229529db2470bd720edf902fa09af268_3_3");
}

#[tokio::test]
async fn repondre_resoudre_rouvrir() {
    let double = Double::new();
    let (scope, thread_id) = (scope(HOST, &head()), "2".repeat(40));
    let actions = [
        PublicAction::Reply { scope: scope.clone(), thread_id: thread_id.clone(), comment_id: 3, body: "Corrigé.".into() },
        PublicAction::Resolve { scope: scope.clone(), thread_id: thread_id.clone() },
        PublicAction::Reopen { scope: scope.clone(), thread_id: thread_id.clone() },
    ];
    for action in actions {
        let mut intent = Intent::new("i", action, 1);
        run(&double, tools(HOST), &mut intent).await;
        assert!(matches!(intent.state, IntentState::Confirmed { .. }), "{:?}", intent.state);
    }
    assert_eq!(double.bodies(), ["Corrigé."]);
    let mut wrong = Intent::new("i", PublicAction::Resolve { scope, thread_id: "../x".into() }, 1);
    run(&double, tools(HOST), &mut wrong).await;
    assert!(matches!(wrong.state, IntentState::Refused { .. }));
}

/// Le vrai `glab`, jusqu'à la coupure : après `left` écritures, plus rien ne répond.
struct Cut(AtomicU32);

#[async_trait]
impl ForgeRunner for Cut {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        if self.0.load(Ordering::SeqCst) == 0 {
            return Ok(ExecOutput { timed_out: true, ..Default::default() });
        }
        if request.stdin.is_some() {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
        LocalForge.exec(request).await
    }
}

/// Contre une vraie instance, connectée avec le compte `relecteur` : la MR 2, et un brouillon laissé sur le site.
#[tokio::test]
#[ignore = "vraie instance GitLab"]
async fn une_vraie_revue_coupee_se_termine() {
    let host = std::env::var("INSER_GITLAB_HOST").expect("INSER_GITLAB_HOST");
    let tools = ForgeTools { glab: GlabTools { hosts: vec![host.clone()], ..GlabTools::local() }, ..tools(&host) };
    let pr = PrRef::gitlab(&host, "equipe/outils/app", 2).unwrap();
    let forge = PublicForge::injected(&LocalForge, tools.clone());
    let mut lab = Lab::open(&forge, &pr).await.unwrap();
    let path = lab.mr("");
    let head = lab.get(&path).await.unwrap()["sha"].as_str().unwrap().to_string();
    let web: Vec<u64> = lab.drafts().await.unwrap().iter().map(|d| d.id).collect();
    println!("brouillons du site avant : {web:?}");
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let (first, second) = (format!("Première {stamp}"), format!("Seconde {stamp}"));
    let mut intent = review(scope(&host, &head), ReviewEvent::Comment, "", vec![note("a", NoteSide::Right, Some(2), 3, &first), note("b", NoteSide::Right, None, 1, &second)]);
    run(&Cut(AtomicU32::new(2)), tools.clone(), &mut intent).await;
    println!("après la coupure : {:?}\nbrouillons : {}", intent.state, lab.drafts().await.unwrap().len());
    recheck(&forge, &mut intent, &HashSet::new(), 6).await;
    println!("après reprise : {:?}", intent.state);
    let notes = lab.published("relecteur").await.unwrap();
    println!("première publiée {} fois, seconde {} fois", notes.iter().filter(|n| n.body == first).count(), notes.iter().filter(|n| n.body == second).count());
    println!("brouillons du site après : {:?}", lab.drafts().await.unwrap().iter().map(|d| d.id).collect::<Vec<_>>());
    let thread = lab.pages("/discussions").await.unwrap().into_iter().find(|d| d["notes"][0]["body"] == first).unwrap();
    let (thread_id, comment_id) = (thread["id"].as_str().unwrap().to_string(), thread["notes"][0]["id"].as_u64().unwrap());
    for action in [PublicAction::Reply { scope: scope(&host, &head), thread_id: thread_id.clone(), comment_id, body: format!("Réponse {stamp}") }, PublicAction::Resolve { scope: scope(&host, &head), thread_id }] {
        let mut intent = Intent::new("i", action, 1);
        run(&LocalForge, tools.clone(), &mut intent).await;
        println!("{:?}", intent.state);
    }
    let mut approve = review(scope(&host, &head), ReviewEvent::Approve, "", vec![]);
    run(&LocalForge, tools.clone(), &mut approve).await;
    println!("approbation : {:?}", approve.state);
    println!("approbation d'un commit périmé : {:?}", send(&forge, &review(scope(&host, &"0".repeat(40)), ReviewEvent::Approve, "", vec![]).action).await);
}
