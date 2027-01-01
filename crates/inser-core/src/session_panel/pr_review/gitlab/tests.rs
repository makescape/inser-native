use std::sync::atomic::{AtomicU32, Ordering};

use async_trait::async_trait;

use super::*;
use super::super::journal::{Consent, JOURNAL_DIR, Journal, LIMITS_VERSION, Stage, execute_consented, recheck_consented};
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
    scope_of(host, 2, head)
}

fn scope_of(host: &str, number: u64, head: &str) -> Scope {
    let key = DiscussionKey::new(PrRef::gitlab(host, "equipe/outils/app", number).unwrap(), "relecteur", head).unwrap();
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

fn journal(dir: &tempfile::TempDir) -> Journal {
    Journal::open(dir.path(), "p").unwrap()
}

/// La voie de l'application : accord donné à `at`, puis journal du profil.
async fn publish(double: &Double, journal: &Journal, id: &str, action: Intent, at: i64) -> IntentState {
    let mut intent = Intent { id: id.into(), ..action };
    let consent = Consent::grant("p", &intent.action, LIMITS_VERSION, at);
    let forge = PublicForge::production_injected(double, tools(&intent.action.scope().pr.host));
    execute_consented(&forge, journal, &mut intent, &consent, &current(), at).await.unwrap();
    intent.state
}

/// La relecture d'un envoi incertain, telle que l'application la fait seule au retour sur la MR.
async fn again(double: &Double, journal: &Journal, host: &str, id: &str) -> IntentState {
    recheck_consented(&PublicForge::production_injected(double, tools(host)), journal, id, 900).await.unwrap().state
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

/// La position d'un brouillon sans ligne, telle que GitLab 19.7.0 la rend : un objet aux champs vides, pas `null`.
fn nowhere() -> Value {
    json!({
        "base_sha": null, "start_sha": null, "head_sha": null, "old_path": null, "new_path": null, "position_type": "text", "old_line": null, "new_line": null, "line_range": null,
    })
}

/// Une petite instance, à l'hôte et au numéro de MR demandés. `cut` : après ce nombre d'écritures, plus rien ne répond,
/// comme un Inser tué. `lost` : l'écriture de ce rang est faite, sa réponse se perd. `retouch` : à la première publication,
/// quelqu'un modifie ce brouillon sur le site.
struct Double {
    world: Mutex<World>,
    cut: AtomicU32,
    lost: AtomicU32,
    retouch: Mutex<Option<(u64, fn(&mut Value))>>,
    resolved: Mutex<bool>,
}

impl Double {
    fn new() -> Self {
        // Un brouillon commencé sur le site, avant toute revue d'Inser.
        let web = json!({ "id": 900, "note": "Commencé sur le site", "position": nowhere(), "line_code": null });
        Self { world: Mutex::new(World { drafts: vec![web], next: 10, head: head(), ..Default::default() }), cut: AtomicU32::new(u32::MAX), lost: AtomicU32::new(0), retouch: Mutex::default(), resolved: Mutex::new(false) }
    }
    /// Quelqu'un reprend sur le site le brouillon `id`, sous un autre numéro.
    fn copy(&self, id: u64, copy: u64) {
        let mut w = self.world.lock().unwrap();
        let mut draft = w.drafts.iter().find(|d| d["id"] == id).unwrap().clone();
        draft["id"] = json!(copy);
        w.drafts.push(draft);
    }
    fn published(&self) -> usize {
        self.world.lock().unwrap().sent.iter().filter(|s| s.ends_with("/publish")).count()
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
        let out = self.answer(request)?;
        let written = request.stdin.is_some() && self.lost.load(Ordering::SeqCst) > 0;
        Ok(if written && self.lost.fetch_sub(1, Ordering::SeqCst) == 1 { ExecOutput { timed_out: true, ..Default::default() } } else { out })
    }
}

impl Double {
    fn answer(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
        let host = args[4];
        let ok = |stdout: String| Ok(ExecOutput { stdout: stdout.into(), code: Some(0), ..Default::default() });
        if args[0] == "config" {
            return ok(match args[2] { "api_host" => host, "api_protocol" => "https", "skip_tls_verify" => "false", _ => "" }.into());
        }
        let found = |body: Value| ok(format!("HTTP/2.0 200 OK\n\n{body}"));
        let fail = |status: &str| Ok(ExecOutput { stdout: format!("HTTP/2.0 {status}\n\n{{\"message\":\"non\"}}").into(), code: Some(1), ..Default::default() });
        let (method, path) = (args[2], *args.last().unwrap());
        let path = path.split('?').next().unwrap();
        let (number, rest) = path.strip_prefix("projects/equipe%2Foutils%2Fapp/merge_requests/").map_or(("", path), |mr| mr.split_at(mr.find('/').unwrap_or(mr.len())));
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
                "state": "opened", "sha": w.head, "target_branch": "main", "author": { "username": "dev.essai" }, "web_url": format!("https://{host}/equipe/outils/app/-/merge_requests/{number}"),
                "diff_refs": { "base_sha": "a".repeat(40), "start_sha": "b".repeat(40), "head_sha": w.head },
            })),
            ("GET", "/diffs") => found(json!([{ "old_path": "src/mediane.py", "new_path": "src/mediane.py", "diff": DIFF }])),
            ("GET", "/approvals") => found(json!({ "user_can_approve": !w.approved, "user_has_approved": w.approved })),
            ("GET", "/draft_notes") => found(Value::Array(w.drafts.clone())),
            ("GET", rest) if rest.starts_with("/draft_notes/") => match w.drafts.iter().find(|d| d["id"].to_string() == rest["/draft_notes/".len()..]) {
                Some(draft) => found(draft.clone()),
                None => fail("404 Not Found"),
            },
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
                let position = body.get("position").cloned().unwrap_or_else(nowhere);
                let draft = json!({ "id": w.next, "note": body["note"], "position": position, "line_code": body["position"]["new_line"].as_u64().or(body["position"]["old_line"].as_u64()) });
                w.drafts.push(draft.clone());
                found(draft)
            }
            ("PUT", rest) if rest.ends_with("/publish") => {
                let id: u64 = rest.split('/').nth(2).unwrap().parse().unwrap();
                let at = w.drafts.iter().position(|d| d["id"] == id).unwrap();
                let draft = w.drafts.remove(at);
                w.next += 1;
                let id = w.next;
                let mut note = json!({ "id": id, "system": false, "body": draft["note"], "author": { "username": "relecteur" }, "resolvable": false });
                // Publiée, une note sans ligne n'a plus de position du tout.
                if !draft["position"]["new_path"].is_null() {
                    note["position"] = draft["position"].clone();
                }
                w.notes.push(note);
                if let Some((id, edit)) = self.retouch.lock().unwrap().take() {
                    edit(w.drafts.iter_mut().find(|d| d["id"] == id).unwrap());
                }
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
                w.notes.push(json!({ "id": id, "system": false, "body": body["body"], "author": { "username": "relecteur" }, "resolvable": true, "resolved": false }));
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

/// Un brouillon égal au nôtre, commencé sur le site après la coupure, n'a jamais été confirmé dans Inser.
#[tokio::test]
async fn une_reprise_ne_publie_que_ses_propres_brouillons() {
    let (double, dir) = (Double::new(), tempfile::tempdir().unwrap());
    let journal = journal(&dir);
    double.cut.store(3, Ordering::SeqCst);
    let state = publish(&double, &journal, "i", review(scope(HOST, &head()), ReviewEvent::Comment, "Résumé.", two()), 5).await;
    assert!(matches!(state, IntentState::Unknown { .. }), "{state:?}");
    assert_eq!(journal.entries().unwrap()[0].intent.drafts, [11, 12, 13], "gardés avant toute publication");
    double.cut.store(u32::MAX, Ordering::SeqCst);
    double.copy(11, 950);
    double.copy(13, 951);
    let state = again(&double, &journal, HOST, "i").await;
    assert!(matches!(state, IntentState::Confirmed { .. }), "{state:?}");
    assert_eq!(double.bodies(), ["Sur deux lignes.", "Avant, c’était trié ?", "Résumé."]);
    assert_eq!(double.drafts_left(), [900, 950, 951], "ce qui vient du site y reste");
    // Conclue, elle ne repart plus.
    let sent = double.world.lock().unwrap().sent.len();
    again(&double, &journal, HOST, "i").await;
    assert_eq!((double.published(), double.world.lock().unwrap().sent.len()), (3, sent));
}

/// Le même texte que notre résumé, commencé sur le site avant la revue : il n'est ni publié ni pris pour le nôtre, que
/// le nôtre ait été créé avant la coupure ou non.
#[tokio::test]
async fn un_resume_deja_commence_sur_le_site_y_reste() {
    let notes = ["Sur deux lignes.", "Avant, c’était trié ?"];
    for (writes, bodies) in [(4, vec![notes[0], notes[1], "Résumé."]), (2, notes.to_vec())] {
        let (double, dir) = (Double::new(), tempfile::tempdir().unwrap());
        let journal = journal(&dir);
        double.world.lock().unwrap().drafts[0]["note"] = json!("Résumé.");
        double.cut.store(writes, Ordering::SeqCst);
        publish(&double, &journal, "i", review(scope(HOST, &head()), ReviewEvent::Comment, "Résumé.", two()), 5).await;
        double.cut.store(u32::MAX, Ordering::SeqCst);
        if writes == 2 {
            // Le résumé attend encore son identifiant : seule la liste des brouillons déjà là écarte celui du site.
            let intent = journal.entries().unwrap()[0].intent.clone();
            let PublicAction::Review(preview) = &intent.action else { panic!() };
            assert!(doubtful(&drafted(&double.world.lock().unwrap().drafts[0]).unwrap(), &intent, preview));
            assert_eq!((intent.drafts, intent.baseline), (vec![11, 12], vec![draft_id(900)]));
        }
        let state = again(&double, &journal, HOST, "i").await;
        assert_eq!((double.bodies(), double.drafts_left()), (bodies.iter().map(|b| b.to_string()).collect(), vec![900]), "{writes}");
        match state {
            IntentState::Confirmed { .. } => assert_eq!(writes, 4),
            // Jamais créé : le résumé qui manque se dit, sans prendre celui du site.
            state => assert_eq!((writes, state), (2, IntentState::Unknown { reason: "Your notes are published, not your summary: add it on GitLab".into(), absent_reads: 0 })),
        }
    }
}

/// Un brouillon change sur le site pendant que les autres partent : son nouveau texte n'a jamais été confirmé. Au
/// premier envoi comme à la reprise.
#[tokio::test]
async fn un_brouillon_retouche_pendant_la_publication_ne_part_pas() {
    for writes in [u32::MAX, 3] {
        let (double, dir) = (Double::new(), tempfile::tempdir().unwrap());
        let journal = journal(&dir);
        double.cut.store(writes, Ordering::SeqCst);
        *double.retouch.lock().unwrap() = Some((13, |d| d["note"] = json!("Jamais confirmé dans Inser.")));
        let mut state = publish(&double, &journal, "i", review(scope(HOST, &head()), ReviewEvent::Comment, "Résumé.", two()), 5).await;
        if writes == 3 {
            assert_eq!(double.published(), 0);
            double.cut.store(u32::MAX, Ordering::SeqCst);
            state = again(&double, &journal, HOST, "i").await;
        }
        assert_eq!(state, IntentState::Unknown { reason: STILL_DRAFTS.into(), absent_reads: 0 }, "{writes}");
        assert_eq!((double.bodies(), double.drafts_left()), (vec!["Sur deux lignes.".to_string(), "Avant, c’était trié ?".into()], vec![900, 13]), "{writes}");
    }
}

#[tokio::test]
async fn une_plage_ou_une_revision_retouchee_ne_part_pas() {
    let changes: [fn(&mut Value); 4] = [
        |d| d["position"]["line_range"]["start"]["line_code"] = json!("b967251c229529db2470bd720edf902fa09af268_1_1"),
        |d| d["position"]["line_range"]["start"]["new_line"] = json!(1),
        |d| d["position"]["line_range"]["end"]["new_line"] = json!(4),
        |d| d["position"]["head_sha"] = json!("f".repeat(40)),
    ];
    for edit in changes {
        for writes in [u32::MAX, 2] {
            let (double, dir) = (Double::new(), tempfile::tempdir().unwrap());
            let journal = journal(&dir);
            double.cut.store(writes, Ordering::SeqCst);
            *double.retouch.lock().unwrap() = Some((12, edit));
            let mut notes = two();
            notes.reverse();
            let mut state = publish(&double, &journal, "i", review(scope(HOST, &head()), ReviewEvent::Comment, "", notes), 5).await;
            if writes == 2 {
                double.cut.store(u32::MAX, Ordering::SeqCst);
                state = again(&double, &journal, HOST, "i").await;
            }
            assert_eq!(state, IntentState::Unknown { reason: STILL_DRAFTS.into(), absent_reads: 0 });
            assert_eq!((double.published(), double.drafts_left()), (1, vec![900, 12]));
        }
    }
}

/// Une position qui désigne quelque chose, même mal, n'est pas celle d'un résumé.
#[test]
fn seule_une_position_vide_est_celle_d_un_resume() {
    let summary = |position: Value| is_summary(&Note { id: 1, body: "Résumé.".into(), position, url: String::new() }, "Résumé.");
    assert!(summary(nowhere()) && summary(Value::Null) && summary(json!({})));
    for (key, value) in [("new_line", json!(42)), ("old_line", json!(42)), ("line_range", json!({ "start": {} })), ("new_path", json!("a.py")), ("old_path", json!("a.py"))] {
        let mut position = nowhere();
        position[key] = value;
        assert!(!summary(position), "{key}");
    }
    assert!(!summary(json!("a.py:42")) && !summary(json!([42])), "une forme inconnue");
}

/// Le résumé est créé, sa réponse se perd : il attend en brouillon. Rien ne part, et l'app ne dit pas de l'ajouter.
#[tokio::test]
async fn un_resume_d_origine_inconnue_arrete_la_reprise() {
    let (double, dir) = (Double::new(), tempfile::tempdir().unwrap());
    let journal = journal(&dir);
    double.lost.store(3, Ordering::SeqCst);
    let state = publish(&double, &journal, "i", review(scope(HOST, &head()), ReviewEvent::Comment, "Résumé.", two()), 5).await;
    assert_eq!(state, IntentState::Unknown { reason: STILL_DRAFTS.into(), absent_reads: 0 });
    assert_eq!((double.published(), double.drafts_left()), (0, vec![900, 11, 12, 13]));
    // Publié sur le site : nos deux notes partent, et rien n'est écrit deux fois.
    {
        let mut w = double.world.lock().unwrap();
        let summary = w.drafts.pop().unwrap();
        w.notes.push(json!({ "id": 113, "system": false, "body": summary["note"], "author": { "username": "relecteur" }, "resolvable": false }));
    }
    let state = again(&double, &journal, HOST, "i").await;
    assert!(matches!(state, IntentState::Confirmed { .. }), "{state:?}");
    assert_eq!((double.bodies(), double.drafts_left()), (vec!["Résumé.".to_string(), "Sur deux lignes.".into(), "Avant, c’était trié ?".into()], vec![900]));
}

const STILL_DRAFTS: &str = "Some notes are still drafts on GitLab: publish or delete them there";

/// La création a eu lieu, son identifiant s'est perdu : rien ne distingue ce brouillon de celui d'une autre fenêtre.
#[tokio::test]
async fn un_brouillon_d_origine_inconnue_arrete_la_reprise() {
    let (double, dir) = (Double::new(), tempfile::tempdir().unwrap());
    let journal = journal(&dir);
    double.lost.store(2, Ordering::SeqCst);
    let mut notes = two();
    notes.reverse();
    let state = publish(&double, &journal, "i", review(scope(HOST, &head()), ReviewEvent::Comment, "", notes), 5).await;
    assert_eq!(state, IntentState::Unknown { reason: STILL_DRAFTS.into(), absent_reads: 0 });
    // Changer le début de la plage sur le site ne lève pas le doute sur son origine.
    double.world.lock().unwrap().drafts[2]["position"]["line_range"]["start"]["line_code"] = json!("b967251c229529db2470bd720edf902fa09af268_1_1");
    assert_eq!(again(&double, &journal, HOST, "i").await, IntentState::Unknown { reason: STILL_DRAFTS.into(), absent_reads: 0 });
    assert_eq!((double.published(), double.drafts_left()), (0, vec![900, 11, 12]));
    // Supprimé sur le site : le nôtre part, et la note qui manque se dit.
    double.world.lock().unwrap().drafts.retain(|d| d["id"] != 12);
    let state = again(&double, &journal, HOST, "i").await;
    assert!(matches!(&state, IntentState::Partial { missing, .. } if missing == &["a"]), "{state:?}");
    assert_eq!(double.bodies(), ["Avant, c’était trié ?"]);
}

#[tokio::test]
async fn un_brouillon_retouche_sur_le_site_n_est_plus_celui_de_l_accord() {
    let (double, dir) = (Double::new(), tempfile::tempdir().unwrap());
    let journal = journal(&dir);
    double.cut.store(2, Ordering::SeqCst);
    publish(&double, &journal, "i", review(scope(HOST, &head()), ReviewEvent::Comment, "", two()), 5).await;
    double.cut.store(u32::MAX, Ordering::SeqCst);
    double.world.lock().unwrap().drafts[1]["note"] = json!("Tout autre chose.");
    let state = again(&double, &journal, HOST, "i").await;
    assert!(matches!(&state, IntentState::Unknown { reason, .. } if reason == STILL_DRAFTS), "{state:?}");
    assert_eq!(double.published(), 0);
}

/// Un journal d'avant `drafts` se lit encore, mais ne dit pas quels brouillons sont les siens.
#[tokio::test]
async fn un_journal_plus_ancien_se_lit_et_demande() {
    let (double, dir) = (Double::new(), tempfile::tempdir().unwrap());
    let journal = journal(&dir);
    double.cut.store(2, Ordering::SeqCst);
    publish(&double, &journal, "i", review(scope(HOST, &head()), ReviewEvent::Comment, "", two()), 5).await;
    double.cut.store(u32::MAX, Ordering::SeqCst);
    let path = dir.path().join(JOURNAL_DIR).join("entries/i.json");
    let mut old: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(old["intent"].as_object_mut().unwrap().remove("drafts"), Some(json!([11, 12])));
    std::fs::write(&path, old.to_string()).unwrap();
    let state = again(&double, &journal, HOST, "i").await;
    assert!(matches!(&state, IntentState::Unknown { reason, .. } if reason == STILL_DRAFTS), "{state:?}");
    assert_eq!((double.published(), double.drafts_left()), (0, vec![900, 11, 12]));
    // Publiés sur le site : la même entrée se conclut.
    {
        let mut w = double.world.lock().unwrap();
        for draft in w.drafts.split_off(1) {
            let id = draft["id"].as_u64().unwrap() + 100;
            w.notes.push(json!({ "id": id, "system": false, "body": draft["note"], "position": draft["position"], "author": { "username": "relecteur" }, "resolvable": false }));
        }
    }
    let state = again(&double, &journal, HOST, "i").await;
    assert!(matches!(state, IntentState::Confirmed { .. }), "{state:?}");
}

/// Un identifiant qui n'est pas sur le disque serait perdu à la prochaine coupure : tout est retiré avant de publier.
#[tokio::test]
async fn un_brouillon_non_journalise_n_est_pas_publie() {
    let (double, dir) = (Double::new(), tempfile::tempdir().unwrap());
    let journal = journal(&dir);
    journal.fail_next(Stage::Draft);
    let state = publish(&double, &journal, "i", review(scope(HOST, &head()), ReviewEvent::Comment, "Résumé.", two()), 5).await;
    assert!(matches!(&state, IntentState::Failed { reason } if reason.contains("simulated write failure")), "{state:?}");
    assert_eq!((double.published(), double.bodies().len(), double.drafts_left()), (0, 0, vec![900]));
}

/// GitLab ne donne pas d'identifiant à une approbation : celle d'une MR ne dit rien d'une autre, ni du commit suivant.
#[tokio::test]
async fn chaque_approbation_sans_commentaire_se_confirme() {
    let dir = tempfile::tempdir().unwrap();
    let journal = journal(&dir);
    let approve = |number, head: &str| review(scope_of(HOST, number, head), ReviewEvent::Approve, "", vec![]);
    let (first, second) = (Double::new(), Double::new());
    let state = publish(&first, &journal, "i1", approve(2, &head()), 5).await;
    assert!(matches!(state, IntentState::Confirmed { .. }), "{state:?}");
    let state = publish(&second, &journal, "i2", approve(3, &head()), 6).await;
    assert!(matches!(state, IntentState::Confirmed { .. }), "une autre MR : {state:?}");
    // Un commit arrive, et le projet retire les approbations.
    let next = "e".repeat(40);
    {
        let mut w = first.world.lock().unwrap();
        (w.head, w.approved) = (next.clone(), false);
    }
    let state = publish(&first, &journal, "i3", approve(2, &next), 7).await;
    assert!(matches!(state, IntentState::Confirmed { .. }), "le commit suivant : {state:?}");
}

#[tokio::test]
async fn deux_instances_donnent_les_memes_numeros_sans_se_confondre() {
    let dir = tempfile::tempdir().unwrap();
    let journal = journal(&dir);
    let noted = |state: &IntentState| match state {
        IntentState::Confirmed { receipt } => receipt.notes.clone(),
        other => panic!("{other:?}"),
    };
    let wanted = vec![("a".to_string(), 12)];
    for (id, host, at) in [("i1", HOST, 5), ("i2", "gitlab.deux.org", 6)] {
        let state = publish(&Double::new(), &journal, id, review(scope(host, &head()), ReviewEvent::Comment, "", vec![two().remove(0)]), at).await;
        assert_eq!(noted(&state), wanted, "{host}");
    }
    let (double, host) = (Double::new(), "gitlab.trois.org");
    double.cut.store(1, Ordering::SeqCst);
    publish(&double, &journal, "i3", review(scope(host, &head()), ReviewEvent::Comment, "", vec![two().remove(0)]), 7).await;
    double.cut.store(u32::MAX, Ordering::SeqCst);
    assert_eq!(noted(&again(&double, &journal, host, "i3").await), wanted, "à la relecture aussi");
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
    let direct = send(&PublicForge::injected(&double, tools(HOST)), &again.action, &mut |_| Ok(())).await;
    assert!(matches!(direct, Sent::Rejected(why) if why.contains("password")));

    // Un commit arrive entre la relecture et l'envoi : GitLab refuse, aucune note ne part.
    let double = Double::new();
    let forge = PublicForge::injected(&double, tools(HOST));
    let intent = review(scope(HOST, &"e".repeat(40)), ReviewEvent::Approve, "", vec![]);
    assert!(matches!(send(&forge, &intent.action, &mut |_| Ok(())).await, Sent::Rejected(_)));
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
    assert!(!edge_matches(&range["start"], NoteSide::Left, 3));
    let old = at(NoteSide::Left, Some(2), 3).unwrap();
    assert!(edge_matches(&old["line_range"]["start"], NoteSide::Left, 2));
    assert!(edge_matches(&json!({"old_line": 3, "new_line": 4}), NoteSide::Left, 3));
    assert!(!edge_matches(&json!({"new_line": 4}), NoteSide::Left, 4));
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
    println!("approbation d'un commit périmé : {:?}", send(&forge, &review(scope(&host, &"0".repeat(40)), ReviewEvent::Approve, "", vec![]).action, &mut |_| Ok(())).await);
}
