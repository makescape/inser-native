//! T062 · Forge GitHub simulée, en lecture seule et sans réseau : deux commits A et B, une
//! relance de contrôle, le quota de lecture, un journal absent et des réponses hors ordre.
//! Aucun programme réel n'est lancé : `FakeForge` répond à `gh api` depuis des données
//! synthétiques et garde chaque appel.

use super::*;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::i18n::{Language, with_language};

const NOW: i64 = 1_800_000_000_000;
const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1";
const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb2";
const M: &str = "ccccccccccccccccccccccccccccccccccccccc3";

#[derive(Clone, Copy, Debug)]
enum Limit {
    /// Quota principal : `X-RateLimit-Remaining: 0`, remise à zéro dans 600 s.
    Primary,
    /// Limite secondaire : `Retry-After: 120`.
    Secondary,
    /// Seule la sortie d'erreur parle du quota, sans en-tête.
    Stderr,
    /// T354 : le 403 de quota au format réel de `gh --include` (en-têtes relevés).
    Recorded,
}

#[derive(Default)]
struct World {
    account: String,
    switched: bool,
    retargeted: bool,
    closed: bool,
    last_credit: bool,
    /// Têtes successives : chaque lecture de la PR prend la suivante, la dernière reste.
    heads: Vec<&'static str>,
    pulls: usize,
    merge: Option<&'static str>,
    base_ref: String,
    runs: HashMap<&'static str, Vec<Value>>,
    statuses: HashMap<&'static str, Vec<Value>>,
    total_override: Option<u64>,
    /// Réponse de `branches/<base>` ; `None` : 404.
    branch: Option<Value>,
    /// Réponse de `rules/branches/<base>` ; `None` : 404.
    rules: Option<Value>,
    limit: Option<Limit>,
    /// T354 : rejouer les réponses relevées sur le dépôt d'essai (voir `recorded_answer`).
    recorded: bool,
    calls: Vec<Vec<String>>,
}

#[derive(Clone)]
struct FakeForge(Arc<Mutex<World>>);

fn reply(
    status: &str,
    headers: &[(&str, String)],
    body: &str,
    stderr: &str,
    code: i32,
) -> ExecOutput {
    let mut text =
        format!("HTTP/2.0 {status}\r\nContent-Type: application/json; charset=utf-8\r\n");
    for (k, v) in headers {
        text.push_str(&format!("{k}: {v}\r\n"));
    }
    text.push_str("\r\n");
    text.push_str(body);
    ExecOutput {
        stdout: text.into_bytes(),
        stderr: stderr.as_bytes().to_vec(),
        code: Some(code),
        timed_out: false,
        cancelled: false,
    }
}

fn ok(body: Value) -> ExecOutput {
    reply(
        "200 OK",
        &[
            ("X-Ratelimit-Remaining", "4999".into()),
            ("X-Ratelimit-Reset", (NOW / 1000 + 3600).to_string()),
        ],
        &body.to_string(),
        "",
        0,
    )
}

fn not_found() -> ExecOutput {
    reply(
        "404 Not Found",
        &[],
        r#"{"message":"Not Found"}"#,
        "gh: Not Found (HTTP 404)\n",
        1,
    )
}

fn page_of(endpoint: &str) -> usize {
    endpoint
        .split(['?', '&'])
        .find_map(|p| p.strip_prefix("page="))
        .and_then(|p| p.parse().ok())
        .unwrap_or(1)
}

impl World {
    fn answer(&mut self, endpoint: &str) -> ExecOutput {
        if let Some(limit) = self.limit {
            return match limit {
                Limit::Primary => reply(
                    "403 Forbidden",
                    &[
                        ("X-Ratelimit-Remaining", "0".into()),
                        ("X-Ratelimit-Reset", (NOW / 1000 + 600).to_string()),
                    ],
                    r#"{"message":"API rate limit exceeded for user ID 1."}"#,
                    "gh: API rate limit exceeded for user ID 1. (HTTP 403)\n",
                    1,
                ),
                Limit::Secondary => reply(
                    "403 Forbidden",
                    &[("Retry-After", "120".into())],
                    r#"{"message":"You have exceeded a secondary rate limit."}"#,
                    "gh: You have exceeded a secondary rate limit (HTTP 403)\n",
                    1,
                ),
                Limit::Recorded => real_reply(
                    "403 Forbidden",
                    "0",
                    "5000",
                    REAL_LIMITED,
                    "gh: API rate limit exceeded for user ID 1. If you reach out to GitHub Support for help, please include the request ID 0000:0000:000000:000000:00000000 and timestamp 2026-12-17 18:38:35 UTC. (HTTP 403)\n",
                    1,
                ),
                Limit::Stderr => ExecOutput {
                    stdout: vec![],
                    stderr: b"gh: API rate limit exceeded for user ID 1 token=ghp_secret\n"
                        .to_vec(),
                    code: Some(1),
                    timed_out: false,
                    cancelled: false,
                },
            };
        }
        if self.recorded {
            return recorded_answer(endpoint);
        }
        if endpoint == "user" {
            if self.last_credit {
                return reply(
                    "200 OK",
                    &[
                        ("X-RateLimit-Remaining", "0".into()),
                        ("X-RateLimit-Reset", (NOW / 1000 + 500).to_string()),
                    ],
                    r#"{"login":"synth-user"}"#,
                    "",
                    0,
                );
            }
            if self.switched && self.pulls >= 2 {
                return ok(json!({"login":"another-account"}));
            }
            return ok(json!({"login": self.account}));
        }
        if endpoint == "repos/acme/app/pulls/12" {
            let head = self.heads[self.pulls.min(self.heads.len() - 1)];
            self.pulls += 1;
            let repo = json!({"owner": {"login": "acme"}, "name": "app"});
            let state = if self.closed { "closed" } else { "open" };
            let base_ref = if self.retargeted && self.pulls > 1 {
                "other"
            } else {
                self.base_ref.as_str()
            };
            return ok(json!({
                "number": 12, "state": state, "merged_at": null,
                "html_url": "https://github.com/acme/app/pull/12",
                "merge_commit_sha": self.merge,
                "base": {"ref": base_ref, "sha": "b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0", "repo": repo},
                "head": {"ref": "inser/task-a", "sha": head, "repo": repo}
            }));
        }
        for sha in [A, B, M] {
            if endpoint.starts_with(&format!("repos/acme/app/commits/{sha}/check-runs?")) {
                assert!(
                    endpoint.contains("filter=all") && endpoint.contains("per_page=100"),
                    "{endpoint}"
                );
                let all = self.runs.get(sha).cloned().unwrap_or_default();
                let page = page_of(endpoint);
                let slice: Vec<Value> = all
                    .iter()
                    .skip((page - 1) * 100)
                    .take(100)
                    .cloned()
                    .collect();
                let total = self.total_override.unwrap_or(all.len() as u64);
                return ok(json!({"total_count": total, "check_runs": slice}));
            }
            if endpoint.starts_with(&format!("repos/acme/app/commits/{sha}/status?")) {
                let all = self.statuses.get(sha).cloned().unwrap_or_default();
                return ok(
                    json!({"sha": sha, "state": "pending", "total_count": all.len(), "statuses": all}),
                );
            }
        }
        let base = format!(
            "repos/acme/app/branches/{}",
            encode_ref(&self.base_ref).unwrap()
        );
        if endpoint == base {
            return self.branch.clone().map_or_else(not_found, ok);
        }
        let rules = format!(
            "repos/acme/app/rules/branches/{}?per_page=100",
            encode_ref(&self.base_ref).unwrap()
        );
        if endpoint == rules {
            return self.rules.clone().map_or_else(not_found, ok);
        }
        not_found()
    }
}

#[async_trait]
impl ForgeRunner for FakeForge {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let mut w = self.0.lock().unwrap();
        let args = request.args.clone();
        w.calls.push(args.clone());
        assert_eq!(request.program, "gh", "seul gh est appelé");
        assert_eq!(
            request.timeout,
            Some(super::DEADLINE),
            "chaque lecture est bornée"
        );
        let all: Vec<&str> = args.iter().map(String::as_str).collect();
        Ok(match all.as_slice() {
            [
                "api",
                "--method",
                "GET",
                "--hostname",
                "github.com",
                "--include",
                endpoint,
            ] => w.answer(endpoint),
            _ => not_found(),
        })
    }
}

fn block_on<F: Future>(f: F) -> F::Output {
    futures::executor::block_on(f)
}

fn run(id: u64, name: &str, sha: &str, status: &str, conclusion: Option<&str>) -> Value {
    json!({
        "id": id, "name": name, "head_sha": sha, "status": status, "conclusion": conclusion,
        "html_url": format!("https://github.com/acme/app/runs/{id}"),
        "details_url": format!("https://ci.example.com/build/{id}"),
        "app": {"id": 15368, "slug": "github-actions"},
        "completed_at": "2026-12-15T10:00:00Z",
        "output": {
            "title": format!("{name}: 1 failure"),
            "summary": "assertion failed: left == right\n\u{202E}  at src/lib.rs:12\u{0007}",
            "text": "JOURNAL COMPLET À NE PAS LIRE"
        }
    })
}

fn status(id: u64, context: &str, state: &str, target_url: &str) -> Value {
    json!({
        "id": id, "context": context, "state": state, "description": format!("{context} {state}"),
        "target_url": target_url, "updated_at": "2026-12-15T10:00:00Z"
    })
}

/// La branche `main` protégée, avec `test` requis (GitHub Actions).
fn protected(required: &[&str]) -> Value {
    let checks: Vec<Value> = required
        .iter()
        .map(|c| json!({"context": c, "app_id": 15368}))
        .collect();
    json!({
        "name": "main", "protected": true,
        "protection": {"enabled": true, "required_status_checks": {
            "enforcement_level": "non_admins", "contexts": required, "checks": checks
        }}
    })
}

fn world() -> FakeForge {
    FakeForge(Arc::new(Mutex::new(World {
        account: "synth-user".into(),
        heads: vec![A],
        base_ref: "main".into(),
        branch: Some(protected(&["test"])),
        rules: Some(json!([])),
        ..World::default()
    })))
}

fn target(head: &str) -> CiTarget {
    CiTarget::new(
        &PrRef::github("acme", "app", 12).unwrap(),
        "synth-user",
        head,
    )
    .unwrap()
}

fn read_now(forge: &FakeForge, seq: u64, now: i64) -> CiReading {
    block_on(read(forge, &ForgeTools::default(), &target(A), seq, now))
}

fn observed(reading: &CiReading) -> &Observation {
    match &reading.outcome {
        CiOutcome::Observed(o) => o,
        other => panic!("lecture attendue, reçu {other:?}"),
    }
}

#[test]
fn la_cible_exige_une_forge_un_compte_et_une_revision_complete() {
    let pr = PrRef::github("acme", "app", 12).unwrap();
    assert!(CiTarget::new(&pr, "synth-user", A).is_ok());
    assert!(
        CiTarget::new(&pr, "synth-user", "aaaaaaa").is_err(),
        "SHA abrégé refusé"
    );
    assert!(CiTarget::new(&pr, "synth user", A).is_err());
    assert!(CiTarget::new(&pr, "", A).is_err());
    // US106 : un hôte mal écrit n'est d'aucune forge ; une instance non déclarée se refuse à la lecture.
    let mut other = pr.clone();
    other.host = "gitlab.com:8443".into();
    assert!(CiTarget::new(&other, "synth-user", A).is_err());
    // Le suivi est partagé par PR et compte, pas par révision.
    assert_eq!(target(A).key(), target(B).key());
    let other_account = CiTarget::new(&pr, "someone", A).unwrap();
    assert_ne!(target(A).key(), other_account.key());
    assert_eq!(
        target(A).checks_url(),
        "https://github.com/acme/app/pull/12/checks"
    );
}

#[test]
fn la_lecture_reste_un_get_github_avec_en_tetes() {
    let tools = ForgeTools::default();
    let get = |args: &[&str]| ExecRequest::new("gh", "/tmp").args(args.iter().copied());
    let allowed = [
        "api",
        "--method",
        "GET",
        "--hostname",
        "github.com",
        "--include",
        "repos/acme/app/commits/x/check-runs?page=1",
    ];
    assert!(read_only(&tools, &get(&allowed)).is_ok());
    for refused in [
        &[
            "api",
            "--method",
            "POST",
            "--hostname",
            "github.com",
            "--include",
            "repos/acme/app/pulls/12",
        ][..],
        &[
            "api",
            "--method",
            "GET",
            "--hostname",
            "evil.example",
            "--include",
            "repos/acme/app/pulls/12",
        ],
        &[
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "--paginate",
            "repos/acme/app/pulls/12",
        ],
        &[
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "--include",
            "-f",
        ],
        &[
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "--include",
            "graphql",
        ],
        &[
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "--include",
            "repos/a b",
        ],
        &[
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "--include",
            "repos/acme/app",
            "-f",
            "x=1",
        ],
    ] {
        assert!(read_only(&tools, &get(refused)).is_err(), "{refused:?}");
    }
    // Une référence de branche est encodée, jamais réinterprétée comme un chemin.
    assert_eq!(
        encode_ref("feat/été x").as_deref(),
        Some("feat/%C3%A9t%C3%A9%20x")
    );
    assert_eq!(encode_ref("a?b#c&d").as_deref(), Some("a%3Fb%23c%26d"));
    for bad in ["", "../main", "a/../b", "/main", "main/", "a\nb"] {
        assert_eq!(encode_ref(bad), None, "{bad:?}");
    }
}

/// AC-12.1 : un test requis échoue et un contrôle facultatif réussit sur A.
#[test]
fn ac_12_1_le_test_requis_en_echec_est_isole_avec_son_lien_et_une_seule_alerte() {
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        w.runs.insert(
            A,
            vec![
                run(10, "test", A, "completed", Some("failure")),
                run(11, "lint", A, "completed", Some("success")),
            ],
        );
    }
    let mut history = CiHistory::new(target(A));
    let reading = read_now(&forge, 1, NOW);
    let o = observed(&reading);
    assert_eq!(o.head, A);
    assert!(
        matches!(o.required, Required::Known(ref set) if set.len() == 1 && set[0].context == "test")
    );
    let alerts = history.apply(&reading);
    assert_eq!(alerts.len(), 1, "une alerte pour la transition en échec");
    assert_eq!(alerts[0].name, "test");
    assert_eq!(alerts[0].sha, A);
    let summary = history.summary();
    assert_eq!(summary.verdict, Verdict::Failing);
    assert!(!summary.merge_ready);
    assert_eq!(summary.blocking.len(), 1);
    let failed = &summary.blocking[0];
    assert_eq!(
        (failed.name.as_str(), failed.required, failed.tested),
        ("test", Some(true), Tested::Head)
    );
    assert_eq!(
        failed.url, "https://github.com/acme/app/runs/10",
        "lien du run sur github.com, pas du CI externe"
    );
    assert_eq!((failed.attempt, failed.attempts), (1, 1));
    assert_eq!(failed.sha, A);
    let excerpt = failed.excerpt.as_deref().unwrap();
    assert!(
        excerpt.starts_with("test: 1 failure\nassertion failed"),
        "{excerpt}"
    );
    assert!(
        !excerpt.contains('\u{202E}') && !excerpt.contains('\u{0007}'),
        "caractères de contrôle retirés"
    );
    assert!(
        !excerpt.contains("JOURNAL COMPLET"),
        "le journal complet n'est jamais lu"
    );
    let lint = summary.passed.iter().find(|c| c.name == "lint").unwrap();
    assert_eq!(lint.required, Some(false));
    assert_eq!(lint.excerpt, None, "aucun extrait pour un contrôle réussi");

    // Deux nouvelles livraisons du même événement : aucune autre alerte.
    for seq in [2, 3] {
        assert!(
            history
                .apply(&read_now(&forge, seq, NOW + seq as i64))
                .is_empty()
        );
    }
    assert_eq!(history.alerts.len(), 1);

    // Seules des lectures GET github.com sont parties.
    let w = forge.0.lock().unwrap();
    assert!(w.calls.iter().all(|c| c[..6]
        == [
            "api",
            "--method",
            "GET",
            "--hostname",
            "github.com",
            "--include"
        ]));
}

/// AC-12.2 : B remplace A pendant la lecture, puis les résultats verts de A arrivent en retard.
#[test]
fn ac_12_2_b_remplace_a_et_le_vert_tardif_de_a_reste_dans_son_historique() {
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        // La tête change entre la première et la seconde lecture de la PR.
        w.heads = vec![A, B];
        w.runs
            .insert(A, vec![run(10, "test", A, "completed", Some("success"))]);
    }
    let mut history = CiHistory::new(target(A));
    let first = read_now(&forge, 1, NOW);
    let o = observed(&first);
    assert_eq!(o.head, B, "la tête relue en fin de lecture fait foi");
    assert_eq!(o.revisions[0].sha, A);
    assert!(history.apply(&first).is_empty());
    let summary = history.summary();
    assert_eq!(summary.head.as_deref(), Some(B));
    assert!(
        matches!(summary.verdict, Verdict::Pending | Verdict::Unknown),
        "{:?}",
        summary.verdict
    );
    assert!(!summary.merge_ready, "la fusion reste bloquée");
    assert_eq!(summary.missing_required, vec!["test".to_string()]);
    let earlier: Vec<&RevisionRecord> = history.earlier().collect();
    assert_eq!(earlier.len(), 1);
    assert_eq!(earlier[0].sha, A);
    assert_eq!(earlier[0].checks[0].outcome, CheckOutcome::Passed);

    // Hors ordre : une lecture partie plus tôt (seq 0) rapporte encore A comme tête.
    let mut late = first.clone();
    late.seq = 0;
    if let CiOutcome::Observed(o) = &mut late.outcome {
        o.head = A.into();
    }
    history.apply(&late);
    assert_eq!(
        history.head.as_deref(),
        Some(B),
        "une réponse ancienne ne ramène pas A"
    );
    assert!(!history.summary().merge_ready);
}

/// Deux tentatives sur A : la seconde réussit, puis une troisième échoue de nouveau.
#[test]
fn les_tentatives_sont_distinguees_et_chaque_vrai_echec_compte_une_fois() {
    let forge = world();
    forge
        .0
        .lock()
        .unwrap()
        .runs
        .insert(A, vec![run(10, "test", A, "completed", Some("failure"))]);
    let mut history = CiHistory::new(target(A));
    assert_eq!(history.apply(&read_now(&forge, 1, NOW)).len(), 1);

    forge.0.lock().unwrap().runs.get_mut(A).unwrap().push(run(
        11,
        "test",
        A,
        "completed",
        Some("success"),
    ));
    assert!(history.apply(&read_now(&forge, 2, NOW + 1)).is_empty());
    let summary = history.summary();
    assert_eq!(summary.verdict, Verdict::Passing);
    assert!(summary.merge_ready);
    assert_eq!(
        (summary.passed[0].attempt, summary.passed[0].attempts),
        (2, 2)
    );
    let record = history.current().unwrap();
    assert_eq!(
        record.checks.iter().filter(|c| c.name == "test").count(),
        2,
        "l'essai 1 reste consultable"
    );

    forge
        .0
        .lock()
        .unwrap()
        .runs
        .get_mut(A)
        .unwrap()
        .push(run(12, "test", A, "in_progress", None));
    assert!(history.apply(&read_now(&forge, 3, NOW + 2)).is_empty());
    assert_eq!(
        history.summary().verdict,
        Verdict::Pending,
        "une relance invalide le vert précédent"
    );
    assert!(!history.summary().merge_ready);

    forge.0.lock().unwrap().runs.get_mut(A).unwrap()[2] =
        run(12, "test", A, "completed", Some("timed_out"));
    assert_eq!(
        history.apply(&read_now(&forge, 4, NOW + 3)).len(),
        1,
        "nouvel essai en échec : nouvelle alerte"
    );
    assert_eq!(history.alerts.len(), 2);
}

/// AC-12.3 : quota atteint, date et motif lisibles, attente de la forge respectée.
#[test]
fn ac_12_3_le_quota_donne_un_motif_une_date_et_une_attente_respectee() {
    let forge = world();
    forge
        .0
        .lock()
        .unwrap()
        .runs
        .insert(A, vec![run(10, "test", A, "completed", Some("success"))]);
    let mut history = CiHistory::new(target(A));
    history.apply(&read_now(&forge, 1, NOW));
    assert_eq!(history.summary().verdict, Verdict::Passing);

    forge.0.lock().unwrap().limit = Some(Limit::Primary);
    let limited = read_now(&forge, 2, NOW + 60_000);
    assert!(
        matches!(&limited.outcome, CiOutcome::Limited(reason) if reason == "GitHub read limit reached")
    );
    assert_eq!(limited.not_before_ms, Some((NOW / 1000 + 600) * 1000));
    history.apply(&limited);
    assert!(matches!(history.status, CiStatus::Limited(_)));
    assert_eq!(history.status_at_ms, Some(NOW + 60_000));
    assert_eq!(
        history.last_read_ms,
        Some(NOW),
        "la dernière lecture réussie garde sa date"
    );
    assert!(
        !history.summary().merge_ready,
        "une donnée non relue ne permet pas la fusion"
    );
    assert!(
        !history.can_read(NOW + 120_000),
        "pas de lecture avant la remise à zéro"
    );
    assert!(history.can_read((NOW / 1000 + 600) * 1000));
    assert!(history.next_delay_ms(NOW + 60_000).unwrap() >= 540_000);
    assert_eq!(
        history.current().unwrap().checks.len(),
        1,
        "les résultats lus restent, datés"
    );

    forge.0.lock().unwrap().limit = Some(Limit::Secondary);
    let secondary = read_now(&forge, 3, NOW);
    assert!(matches!(secondary.outcome, CiOutcome::Limited(_)));
    assert_eq!(secondary.not_before_ms, Some(NOW + 120_000));

    forge.0.lock().unwrap().limit = Some(Limit::Stderr);
    let bare = read_now(&forge, 4, NOW);
    assert!(
        matches!(&bare.outcome, CiOutcome::Limited(r) if !r.contains("ghp_")),
        "aucune sortie brute"
    );
    assert_eq!(bare.not_before_ms, Some(NOW + LIMIT_WAIT_MS as i64));
    // Une réponse plus ancienne que l'état connu ne le remplace pas.
    let mut old = bare.clone();
    old.seq = 1;
    old.outcome = CiOutcome::Unavailable("ancienne".into());
    history.apply(&old);
    assert!(matches!(history.status, CiStatus::Limited(_)));
}

/// AC-12.3 : un journal inaccessible ; un lien remplace l'extrait, jamais une URL externe.
#[test]
fn ac_12_3_sans_journal_un_lien_remplace_l_extrait() {
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        let mut bare = run(10, "test", A, "completed", Some("failure"));
        bare["output"] = json!({"title": null, "summary": null});
        bare["html_url"] = json!("https://evil.example/runs/10");
        w.runs.insert(A, vec![bare]);
        w.statuses.insert(
            A,
            vec![
                status(
                    20,
                    "ci/jenkins",
                    "failure",
                    "https://jenkins.example.com/job/1",
                ),
                status(
                    21,
                    "deploy",
                    "success",
                    "https://github.com/acme/app/deployments",
                ),
            ],
        );
        w.branch = Some(protected(&["test", "ci/jenkins"]));
    }
    let mut history = CiHistory::new(target(A));
    assert_eq!(history.apply(&read_now(&forge, 1, NOW)).len(), 2);
    let summary = history.summary();
    let test = summary.blocking.iter().find(|c| c.name == "test").unwrap();
    assert_eq!(test.excerpt, None);
    assert_eq!(
        test.url, "https://github.com/acme/app/pull/12/checks",
        "lien de remplacement sur la PR"
    );
    let jenkins = summary
        .blocking
        .iter()
        .find(|c| c.name == "ci/jenkins")
        .unwrap();
    assert_eq!(jenkins.source, CheckSource::Status);
    assert_eq!(
        jenkins.url, "https://github.com/acme/app/pull/12/checks",
        "aucune URL externe"
    );
    assert_eq!(jenkins.excerpt.as_deref(), Some("ci/jenkins failure"));
    let deploy = summary.passed.iter().find(|c| c.name == "deploy").unwrap();
    assert_eq!(deploy.url, "https://github.com/acme/app/deployments");
}

#[test]
fn une_absence_de_resultat_n_est_jamais_une_reussite() {
    // Aucun contrôle, aucune règle : inconnu.
    let forge = world();
    forge.0.lock().unwrap().branch = Some(json!({"name": "main", "protected": false}));
    let mut history = CiHistory::new(target(A));
    history.apply(&read_now(&forge, 1, NOW));
    assert_eq!(history.summary().verdict, Verdict::Unknown);
    assert!(!history.summary().merge_ready);

    // Tout est vert mais les règles sont illisibles : inconnu, jamais vert.
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        w.branch = None;
        w.runs
            .insert(A, vec![run(10, "test", A, "completed", Some("success"))]);
    }
    let mut history = CiHistory::new(target(A));
    history.apply(&read_now(&forge, 1, NOW));
    let summary = history.summary();
    assert!(!summary.required_known);
    assert_eq!(summary.verdict, Verdict::Unknown);
    assert_eq!(summary.passed[0].required, None, "caractère requis inconnu");
    assert!(!summary.merge_ready);

    // Un contrôle requis absent reste attendu.
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        w.branch = Some(protected(&["test"]));
        w.rules = Some(
            json!([{"type": "required_status_checks", "parameters": {"required_status_checks": [{"context": "e2e"}]}}]),
        );
        w.runs
            .insert(A, vec![run(10, "test", A, "completed", Some("success"))]);
    }
    let mut history = CiHistory::new(target(A));
    history.apply(&read_now(&forge, 1, NOW));
    let summary = history.summary();
    assert_eq!(summary.verdict, Verdict::Pending);
    assert_eq!(summary.missing_required, vec!["e2e".to_string()]);
    assert!(!summary.merge_ready);

    // Un échec facultatif ne s'affiche jamais en vert.
    let forge = world();
    forge.0.lock().unwrap().runs.insert(
        A,
        vec![
            run(10, "test", A, "completed", Some("success")),
            run(11, "lint", A, "completed", Some("failure")),
        ],
    );
    let mut history = CiHistory::new(target(A));
    assert!(
        history.apply(&read_now(&forge, 1, NOW)).is_empty(),
        "pas d'alerte pour un contrôle facultatif"
    );
    let summary = history.summary();
    assert_eq!(summary.verdict, Verdict::Failing);
    assert!(summary.blocking.is_empty());
    assert_eq!(summary.failing_optional.len(), 1);
}

#[test]
fn les_pages_sont_bornees_et_une_liste_tronquee_n_est_pas_verte() {
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        let runs: Vec<Value> = (0..250)
            .map(|i| {
                run(
                    100 + i,
                    &format!("job-{i}"),
                    A,
                    "completed",
                    Some("success"),
                )
            })
            .collect();
        w.runs.insert(A, runs);
        w.branch = Some(json!({"name": "main", "protected": false}));
    }
    let mut history = CiHistory::new(target(A));
    history.apply(&read_now(&forge, 1, NOW));
    assert!(history.current().unwrap().complete);
    assert_eq!(history.current().unwrap().checks.len(), 250);
    assert_eq!(history.summary().verdict, Verdict::Passing);

    forge
        .0
        .lock()
        .unwrap()
        .runs
        .get_mut(A)
        .unwrap()
        .extend((250..600).map(|i| {
            run(
                100 + i,
                &format!("job-{i}"),
                A,
                "completed",
                Some("success"),
            )
        }));
    let before = forge.0.lock().unwrap().calls.len();
    history.apply(&read_now(&forge, 2, NOW + 1));
    let pages = forge.0.lock().unwrap().calls[before..]
        .iter()
        .filter(|c| c.last().unwrap().contains("check-runs"))
        .count();
    assert_eq!(pages, MAX_RUN_PAGES as usize);
    assert!(!history.current().unwrap().complete);
    assert_eq!(history.summary().verdict, Verdict::Unknown);
    assert!(!history.summary().merge_ready);

    // Un total annoncé plus grand que les pages servies : liste incomplète, jamais verte.
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        w.runs
            .insert(A, vec![run(10, "test", A, "completed", Some("success"))]);
        w.total_override = Some(900);
    }
    let mut history = CiHistory::new(target(A));
    history.apply(&read_now(&forge, 1, NOW));
    assert!(!history.current().unwrap().complete);
    assert_ne!(history.summary().verdict, Verdict::Passing);
}

#[test]
fn la_revision_evaluee_est_prouvee_et_le_test_de_fusion_reste_separe() {
    let forge = world();
    {
        let mut w = forge.0.lock().unwrap();
        w.merge = Some(M);
        w.runs.insert(
            A,
            vec![
                run(10, "test", A, "completed", Some("success")),
                // Un résultat qui ne porte pas sur A n'est pas agrégé.
                run(11, "intrus", B, "completed", Some("success")),
            ],
        );
        w.statuses.insert(
            M,
            vec![status(
                30,
                "merge-ci",
                "failure",
                "https://github.com/acme/app/actions",
            )],
        );
    }
    let mut history = CiHistory::new(target(A));
    assert!(
        history.apply(&read_now(&forge, 1, NOW)).is_empty(),
        "le test de fusion provisoire n'alerte pas"
    );
    let record = history.current().unwrap();
    assert!(
        record
            .checks
            .iter()
            .all(|c| c.sha == A && c.name != "intrus")
    );
    assert!(
        !record.complete,
        "un résultat étranger rend la lecture incomplète"
    );
    let summary = history.summary();
    assert_eq!(summary.merge.len(), 1);
    assert_eq!(
        (summary.merge[0].tested, summary.merge[0].sha.as_str()),
        (Tested::Merge, M)
    );
    assert!(summary.blocking.is_empty());
    assert_ne!(summary.verdict, Verdict::Passing);
}

#[test]
fn un_autre_compte_arrete_la_lecture_sans_lire_les_controles() {
    let forge = world();
    forge.0.lock().unwrap().account = "someone-else".into();
    let reading = read_now(&forge, 1, NOW);
    assert_eq!(
        reading.outcome,
        CiOutcome::AccountChanged("someone-else".into())
    );
    assert_eq!(
        forge.0.lock().unwrap().calls.len(),
        1,
        "seul le compte est lu"
    );
    let mut history = CiHistory::new(target(A));
    history.apply(&reading);
    assert_eq!(
        history.next_delay_ms(NOW),
        None,
        "plus aucune lecture périodique"
    );
    // Une lecture d'une autre cible n'est jamais appliquée.
    let mut foreign = CiHistory::new(
        CiTarget::new(&PrRef::github("acme", "app", 13).unwrap(), "synth-user", A).unwrap(),
    );
    let forge = world();
    foreign.apply(&read_now(&forge, 1, NOW));
    assert_eq!(foreign.head, None);
}

#[test]
fn les_delais_suivent_l_etat_et_la_forge() {
    let forge = world();
    forge
        .0
        .lock()
        .unwrap()
        .runs
        .insert(A, vec![run(10, "test", A, "in_progress", None)]);
    let mut history = CiHistory::new(target(A));
    assert_eq!(
        history.next_delay_ms(NOW),
        Some(0),
        "première lecture immédiate"
    );
    history.apply(&read_now(&forge, 1, NOW));
    assert_eq!(history.next_delay_ms(NOW), Some(POLL_MS));
    forge
        .0
        .lock()
        .unwrap()
        .runs
        .insert(A, vec![run(10, "test", A, "completed", Some("success"))]);
    history.apply(&read_now(&forge, 2, NOW));
    assert_eq!(history.next_delay_ms(NOW), Some(SETTLED_MS));
    let mut delays = Vec::new();
    for seq in 3..9 {
        history.apply(&CiReading {
            target: target(A),
            seq,
            read_at_ms: NOW,
            outcome: CiOutcome::Unavailable("hors ligne".into()),
            not_before_ms: None,
        });
        delays.push(history.next_delay_ms(NOW).unwrap());
    }
    assert!(delays.windows(2).all(|w| w[0] <= w[1]));
    assert_eq!(*delays.last().unwrap(), BACKOFF_MAX_MS);
}

/// SC-012 : deux commits, deux tentatives, trois livraisons du même événement, quota.
#[test]
fn sc_012_zero_faux_vert_une_alerte_par_echec_reel() {
    let forge = world();
    let mut history = CiHistory::new(target(A));
    let mut seq = 0;
    let mut next = |forge: &FakeForge| {
        seq += 1;
        read_now(forge, seq, NOW + seq as i64)
    };
    let mut verdicts = Vec::new();
    let mut check = |history: &CiHistory| {
        let s = history.summary();
        // Jamais vert si la tête courante n'a pas tous ses contrôles requis réussis.
        let head_green = history.current().is_some_and(|r| {
            r.checks.iter().any(|c| {
                c.name == "test" && c.outcome == CheckOutcome::Passed && c.attempt == c.attempts
            })
        });
        assert!(!s.merge_ready || head_green, "faux vert : {s:?}");
        verdicts.push(s.verdict);
    };

    // A rouge.
    forge
        .0
        .lock()
        .unwrap()
        .runs
        .insert(A, vec![run(10, "test", A, "completed", Some("failure"))]);
    let red = next(&forge);
    assert_eq!(history.apply(&red).len(), 1);
    check(&history);
    // B poussé sans résultat, puis la tentative 2 de A passe au vert, tardivement.
    {
        let mut w = forge.0.lock().unwrap();
        w.heads = vec![B];
        w.pulls = 0;
    }
    let b_empty = next(&forge);
    {
        let mut w = forge.0.lock().unwrap();
        w.runs
            .get_mut(A)
            .unwrap()
            .push(run(11, "test", A, "completed", Some("success")));
        w.heads = vec![A, B];
        w.pulls = 0;
    }
    let late_a = next(&forge);
    assert!(history.apply(&b_empty).is_empty());
    check(&history);
    assert!(
        history.apply(&late_a).is_empty(),
        "le vert tardif de A n'alerte pas"
    );
    check(&history);
    assert_eq!(history.head.as_deref(), Some(B));
    let a = history.earlier().find(|r| r.sha == A).unwrap();
    assert!(
        a.checks
            .iter()
            .any(|c| c.id == 11 && c.outcome == CheckOutcome::Passed),
        "vert de A gardé dans son historique"
    );
    assert!(!history.summary().merge_ready);
    // B en échec, livré trois fois.
    {
        let mut w = forge.0.lock().unwrap();
        w.heads = vec![B];
        w.pulls = 0;
        w.runs
            .insert(B, vec![run(20, "test", B, "completed", Some("failure"))]);
    }
    let mut alerts = 0;
    for _ in 0..3 {
        alerts += history.apply(&next(&forge)).len();
        check(&history);
    }
    assert_eq!(alerts, 1);
    assert_eq!(
        history.alerts.len(),
        2,
        "une alerte par véritable échec (A puis B)"
    );
    // Limitation de lecture : l'état reste daté, rien n'est vert.
    forge.0.lock().unwrap().limit = Some(Limit::Primary);
    history.apply(&next(&forge));
    check(&history);
    assert!(matches!(history.status, CiStatus::Limited(_)));
    assert!(!verdicts.contains(&Verdict::Passing), "{verdicts:?}");
}

fn green() -> FakeForge {
    let forge = world();
    forge
        .0
        .lock()
        .unwrap()
        .runs
        .insert(A, vec![run(10, "test", A, "completed", Some("success"))]);
    forge
}

#[test]
fn retour_de_b_sur_a_exige_une_nouvelle_lecture_de_a() {
    let forge = green();
    forge.0.lock().unwrap().heads = vec![A, A, B, A];
    let mut h = CiHistory::new(target(A));
    h.apply(&read_now(&forge, 1, NOW));
    assert!(h.summary().merge_ready);
    h.apply(&read_now(&forge, 2, NOW + 1));
    assert!(!h.summary().merge_ready);
    assert!(h.current().is_none());
    assert!(h.revisions.iter().any(|r| r.sha == A));
    h.apply(&read_now(&forge, 3, NOW + 2));
    assert!(h.summary().merge_ready);
}

#[test]
fn un_statut_homonyme_ne_prouve_pas_la_reussite_de_l_application_requise() {
    let forge = world();
    forge
        .0
        .lock()
        .unwrap()
        .statuses
        .insert(A, vec![status(10, "test", "success", "")]);
    let mut h = CiHistory::new(target(A));
    h.apply(&read_now(&forge, 1, NOW));
    assert!(!h.summary().merge_ready);
    assert_eq!(h.summary().missing_required, ["test"]);
}

#[test]
fn regles_ambiguës_ou_d_une_autre_branche_ne_permettent_aucun_vert() {
    for (branch, rules) in [
        (
            protected(&["test"]),
            json!([{"type":"required_status_checks"}]),
        ),
        (
            protected(&["test"]),
            json!([{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":""}]}}]),
        ),
        (json!({"name":"other","protected":false}), json!([])),
        (
            json!({"name":"main","protected":true,"protection":{"required_status_checks":{"contexts":["test","audit"],"checks":[{"context":"test"}]}}}),
            json!([]),
        ),
        (
            json!({"name":"main","protected":true,"protection":{"required_status_checks":{"checks":[{"context":"test","app_id":"inconnu"}]}}}),
            json!([]),
        ),
    ] {
        let forge = green();
        {
            let mut w = forge.0.lock().unwrap();
            w.branch = Some(branch);
            w.rules = Some(rules);
        }
        let mut h = CiHistory::new(target(A));
        h.apply(&read_now(&forge, 1, NOW));
        assert!(!h.summary().merge_ready);
        assert!(!h.summary().required_known);
    }
}

#[test]
fn total_incoherent_ou_identifiants_dupliques_rendent_la_lecture_incomplete() {
    for duplicate in [false, true] {
        let forge = green();
        {
            let mut w = forge.0.lock().unwrap();
            if duplicate {
                w.runs
                    .get_mut(A)
                    .unwrap()
                    .push(run(10, "test", A, "completed", Some("success")));
            } else {
                w.total_override = Some(0);
            }
        }
        let mut h = CiHistory::new(target(A));
        h.apply(&read_now(&forge, 1, NOW));
        assert!(!h.summary().complete);
        assert!(!h.summary().merge_ready);
    }
}

#[test]
fn changement_de_compte_en_lecture_invalide_les_extraits_et_les_retours_tardifs() {
    let forge = green();
    let mut h = CiHistory::new(target(A));
    let before = read_now(&forge, 1, NOW);
    h.apply(&before);
    {
        let mut w = forge.0.lock().unwrap();
        w.pulls = 0;
        w.switched = true;
    }
    h.apply(&read_now(&forge, 2, NOW + 1));
    assert!(matches!(h.status, CiStatus::AccountChanged(_)));
    h.apply(&before);
    assert!(h.revisions.is_empty());
    assert!(!h.summary().merge_ready);
}

#[test]
fn changement_de_base_ou_fermeture_pendant_la_lecture_suspend_le_verdict() {
    for closed in [false, true] {
        let forge = green();
        {
            let mut w = forge.0.lock().unwrap();
            w.closed = closed;
            w.retargeted = !closed;
        }
        let mut h = CiHistory::new(target(A));
        h.apply(&read_now(&forge, 1, NOW));
        assert!(!h.summary().merge_ready);
    }
}

#[test]
fn le_dernier_credit_arrete_la_serie_des_la_premiere_reponse() {
    let forge = green();
    forge.0.lock().unwrap().last_credit = true;
    let r = read_now(&forge, 1, NOW);
    assert_eq!(forge.0.lock().unwrap().calls.len(), 1);
    assert_eq!(r.not_before_ms, Some(NOW + 500_000));
    assert!(matches!(r.outcome, CiOutcome::Limited(_)));
}

#[test]
fn un_lien_de_run_ne_peut_pas_sortir_du_depot() {
    for path in ["../other", "%2E%2e/b", "runs/../..", "runs/ab\\c"] {
        assert!(
            github_link(
                &json!(format!("https://github.com/acme/app/{path}")),
                &target(A)
            )
            .is_none()
        );
    }
}

// ---------- T354 · réponses GitHub réelles enregistrées ----------
//
// Relevé le 17/12/2026 par `gh api --method GET --hostname github.com --include` sur le dépôt
// d'essai public de la recette US75 (PR 1, tête e5e1530, `requis` en échec et exigé par la
// protection de `main`, `facultatif` réussi). Gardés tels quels : la forme des octets (ligne de
// statut terminée par `\n`, en-têtes par `\r\n`), le nom, l'ordre et la valeur des en-têtes, les
// champs des réponses. Retirés : en-têtes liés au compte ou à la requête (`X-Oauth-*`,
// `X-Accepted-Oauth-Scopes`, `X-Github-Request-Id`, `Etag`), logins, identifiants de nœud, nom du
// dépôt (devenu acme/app#12). Décalé : `X-Ratelimit-Reset`, rapporté à l'horloge du test.
// Le 403 de quota n'a pas été provoqué (il faudrait épuiser le quota) : il reprend ces en-têtes
// réels avec `Remaining: 0` et le corps que GitHub documente pour ce refus.

const REAL_HEAD: &str = "e5e1530909c8da59139b82639e2fbf66697248aa";
const REAL_RESET: i64 = NOW / 1000 + 600;
/// Les en-têtes relevés avant ceux du quota, dans l'ordre de `gh`.
const REAL_HEADERS: &[(&str, &str)] = &[
    ("Access-Control-Allow-Origin", "*"),
    ("Access-Control-Expose-Headers", "ETag, Link, Location, Retry-After, X-GitHub-OTP, X-RateLimit-Limit, X-RateLimit-Remaining, X-RateLimit-Used, X-RateLimit-Resource, X-RateLimit-Reset, X-OAuth-Scopes, X-Accepted-OAuth-Scopes, X-Poll-Interval, X-GitHub-Media-Type, X-GitHub-SSO, X-GitHub-Request-Id, Deprecation, Sunset, Warning"),
    ("Cache-Control", "private, max-age=60, s-maxage=60"),
    ("Content-Security-Policy", "default-src 'none'"),
    ("Content-Type", "application/json; charset=utf-8"),
    ("Date", "Thu, 17 Dec 2026 18:38:35 GMT"),
    ("Referrer-Policy", "origin-when-cross-origin, strict-origin-when-cross-origin"),
    ("Server", "github.com"),
    ("Strict-Transport-Security", "max-age=31536000; includeSubdomains; preload"),
    ("Vary", "Accept, Authorization, Cookie, X-GitHub-OTP,Accept-Encoding, Accept, X-Requested-With"),
    ("X-Content-Type-Options", "nosniff"),
    ("X-Frame-Options", "deny"),
    ("X-Github-Api-Version-Selected", "2022-11-28"),
    ("X-Github-Edge-Region", "fra"),
    ("X-Github-Media-Type", "github.v3; format=json"),
];
/// Corps documenté par GitHub pour un quota principal épuisé.
const REAL_LIMITED: &str = r#"{"message":"API rate limit exceeded for user ID 1. If you reach out to GitHub Support for help, please include the request ID 0000:0000:000000:000000:00000000 and timestamp 2026-12-17 18:38:35 UTC.","documentation_url":"https://docs.github.com/rest/overview/rate-limits-for-the-rest-api","status":"403"}"#;

/// Une réponse au format exact de `gh api --include`.
fn real_reply(status: &str, remaining: &str, used: &str, body: &str, stderr: &str, code: i32) -> ExecOutput {
    let mut text = format!("HTTP/2.0 {status}\n");
    for (k, v) in REAL_HEADERS {
        text.push_str(&format!("{k}: {v}\r\n"));
    }
    for (k, v) in [
        ("X-Ratelimit-Limit", "5000".to_string()),
        ("X-Ratelimit-Remaining", remaining.to_string()),
        ("X-Ratelimit-Reset", REAL_RESET.to_string()),
        ("X-Ratelimit-Resource", "core".to_string()),
        ("X-Ratelimit-Used", used.to_string()),
        ("X-Xss-Protection", "0".to_string()),
    ] {
        text.push_str(&format!("{k}: {v}\r\n"));
    }
    text.push_str("\r\n");
    text.push_str(body);
    ExecOutput {
        stdout: text.into_bytes(),
        stderr: stderr.as_bytes().to_vec(),
        code: Some(code),
        timed_out: false,
        cancelled: false,
    }
}

/// Un check-run relevé, champs gardés, dépôt et identifiants de nœud remplacés.
fn real_run(id: u64, name: &str, run: u64, conclusion: &str, started: &str, completed: &str, annotations: u32) -> Value {
    let pr_repo = json!({"id": 1, "url": "https://api.github.com/repos/acme/app", "name": "app"});
    json!({
        "id": id, "name": name, "node_id": format!("CR_essai_{name}"), "head_sha": REAL_HEAD,
        "url": format!("https://api.github.com/repos/acme/app/check-runs/{id}"),
        "html_url": format!("https://github.com/acme/app/actions/runs/{run}/job/{id}"),
        "details_url": format!("https://github.com/acme/app/actions/runs/{run}/job/{id}"),
        "status": "completed", "conclusion": conclusion,
        "started_at": started, "completed_at": completed,
        "output": {"title": null, "summary": null, "text": null, "annotations_count": annotations,
            "annotations_url": format!("https://api.github.com/repos/acme/app/check-runs/{id}/annotations")},
        "check_suite": {"id": id - 19_070_000_000},
        "app": {"id": 15368, "client_id": "Iv1.05c79e9ad1f6bdfa", "slug": "github-actions",
            "node_id": "MDM6QXBwMTUzNjg=", "owner": {"login": "github", "type": "Organization"},
            "name": "GitHub Actions"},
        "pull_requests": [{"url": "https://api.github.com/repos/acme/app/pulls/12", "id": 1, "number": 12,
            "head": {"ref": "discussions", "sha": REAL_HEAD, "repo": pr_repo},
            "base": {"ref": "main", "sha": "e7ae74130e85b32d462a8fac8a90787025f26714", "repo": pr_repo}}]
    })
}

/// Les lectures du suivi de CI rejouées depuis le relevé.
fn recorded_answer(endpoint: &str) -> ExecOutput {
    let ok = |body: Value| real_reply("200 OK", "4999", "1", &body.to_string(), "", 0);
    let repo = json!({"owner": {"login": "acme"}, "name": "app"});
    match endpoint {
        "user" => ok(json!({"login": "synth-user"})),
        "repos/acme/app/pulls/12" => ok(json!({
            "number": 12, "state": "open", "merged_at": null, "draft": false,
            "html_url": "https://github.com/acme/app/pull/12", "merge_commit_sha": null,
            "base": {"ref": "main", "sha": "e7ae74130e85b32d462a8fac8a90787025f26714", "repo": repo},
            "head": {"ref": "discussions", "sha": REAL_HEAD, "repo": repo}
        })),
        e if e == format!("repos/acme/app/commits/{REAL_HEAD}/check-runs?filter=all&per_page=100&page=1") => ok(json!({
            "total_count": 2,
            "check_runs": [
                real_run(154_514_493_703, "requis", 50_112_951_413, "failure", "2026-12-17T17:23:13Z", "2026-12-17T17:23:18Z", 1),
                real_run(154_514_493_132, "facultatif", 50_112_951_252, "success", "2026-12-17T17:22:53Z", "2026-12-17T17:22:55Z", 0),
            ]
        })),
        e if e == format!("repos/acme/app/commits/{REAL_HEAD}/status?per_page=100&page=1") => ok(json!({
            "state": "pending", "statuses": [], "sha": REAL_HEAD, "total_count": 0,
            "repository": {"name": "app", "full_name": "acme/app", "private": false}
        })),
        "repos/acme/app/branches/main" => ok(json!({
            "name": "main", "protected": true,
            "protection": {"enabled": true, "required_status_checks": {"enforcement_level": "non_admins",
                "contexts": ["requis"], "checks": [{"context": "requis", "app_id": 15368}]}}
        })),
        "repos/acme/app/rules/branches/main?per_page=100" => ok(json!([])),
        _ => real_reply(
            "404 Not Found", "4998", "2",
            r#"{"message":"Not Found","documentation_url":"https://docs.github.com/rest","status":"404"}"#,
            "gh: Not Found (HTTP 404)\n", 1,
        ),
    }
}

/// T354 · AC-75.2 et AC-12.3 sur réponses réelles : `requis` exigé en échec est isolé avec son
/// lien et une seule alerte, `facultatif` réussi ne bloque rien ; puis le 403 de quota avec ses
/// en-têtes `X-Ratelimit-*` : motif lisible, attente jusqu'à la remise à zéro, résultats gardés.
#[test]
fn t354_reponses_reelles_puis_quota_403_avec_en_tetes_x_ratelimit() {
    let forge = FakeForge(Arc::new(Mutex::new(World { recorded: true, ..World::default() })));
    let target = target(REAL_HEAD);
    let first = block_on(read(&forge, &ForgeTools::default(), &target, 1, NOW));
    let o = observed(&first);
    assert_eq!(o.head, REAL_HEAD);
    assert!(matches!(o.required, Required::Known(ref set) if set.len() == 1 && set[0].context == "requis"));
    let mut history = CiHistory::new(target.clone());
    let alerts = history.apply(&first);
    assert_eq!(alerts.len(), 1);
    assert_eq!((alerts[0].name.as_str(), alerts[0].sha.as_str()), ("requis", REAL_HEAD));
    let summary = history.summary();
    assert_eq!(summary.verdict, Verdict::Failing);
    assert!(!summary.merge_ready);
    assert_eq!(summary.blocking.len(), 1);
    let failed = &summary.blocking[0];
    assert_eq!((failed.name.as_str(), failed.required, failed.tested), ("requis", Some(true), Tested::Head));
    assert_eq!(failed.url, "https://github.com/acme/app/actions/runs/50112951413/job/154514493703");
    // Le journal réel n'a ni titre ni résumé : aucun extrait inventé.
    assert_eq!(failed.excerpt, None);
    // Relire la même réponse n'ajoute aucune alerte.
    assert!(history.apply(&block_on(read(&forge, &ForgeTools::default(), &target, 2, NOW + 1))).is_empty());

    forge.0.lock().unwrap().limit = Some(Limit::Recorded);
    let limited = block_on(read(&forge, &ForgeTools::default(), &target, 3, NOW + 60_000));
    assert!(
        matches!(&limited.outcome, CiOutcome::Limited(reason) if reason == "GitHub read limit reached"),
        "{:?}",
        limited.outcome
    );
    assert_eq!(limited.not_before_ms, Some(REAL_RESET * 1000));
    history.apply(&limited);
    assert!(matches!(history.status, CiStatus::Limited(_)));
    assert_eq!(history.last_read_ms, Some(NOW + 1), "la dernière lecture réussie garde sa date");
    assert!(!history.can_read(REAL_RESET * 1000 - 1), "aucune lecture avant la remise à zéro");
    assert!(history.can_read(REAL_RESET * 1000));
    assert_eq!(history.current().unwrap().checks.len(), 2, "les résultats lus restent, datés");
    assert!(!history.summary().merge_ready);
    // Le 403 de quota n'est jamais pris pour un refus de droits.
    assert!(!matches!(limited.outcome, CiOutcome::Forbidden(_)));
}

/// Les réponses relevées, plus les journaux d'un job.
struct WithLogs {
    inner: FakeForge,
    log: Option<String>,
    annotations: Option<Value>,
}

#[async_trait]
impl ForgeRunner for WithLogs {
    async fn exec(&self, request: &ExecRequest) -> Result<ExecOutput, BackendError> {
        let endpoint = request.args.last().unwrap();
        assert_eq!(read_only(&ForgeTools::default(), request), Ok(()));
        if endpoint.ends_with("/actions/jobs/154514493703/logs") {
            self.inner.0.lock().unwrap().calls.push(request.args.clone());
            // Ce que répond gh 2.106 dès que le journal contient une couleur.
            if self.log.as_deref().is_some_and(|l| l.contains('\u{1b}')) && !request.args.iter().any(|a| a == ESCAPES) {
                let refusal = "the response contains terminal escape sequences; pass --allow-escape-sequences to output it anyway\n";
                return Ok(ExecOutput { code: Some(1), stderr: refusal.into(), ..Default::default() });
            }
            return Ok(self.log.as_deref().map_or_else(not_found, |log| reply("200 OK", &[], log, "", 0)));
        }
        if endpoint.contains("/check-runs/154514493703/annotations") {
            return Ok(self.annotations.clone().map_or_else(not_found, ok));
        }
        self.inner.exec(request).await
    }
}

fn failing_excerpt(log: Option<String>, annotations: Option<Value>, account: &str) -> (Option<String>, usize) {
    let forge = WithLogs {
        inner: FakeForge(Arc::new(Mutex::new(World { recorded: true, ..World::default() }))),
        log,
        annotations,
    };
    // Le compte distingue les essais : un journal lu reste en mémoire pour son compte.
    let target = CiTarget { account: account.into(), ..target(REAL_HEAD) };
    let check = CiCheck {
        source: CheckSource::Run,
        name: "requis".into(),
        app: Some("github-actions".into()),
        app_id: Some(15368),
        id: 154_514_493_703,
        attempt: 1,
        attempts: 1,
        status: "completed".into(),
        conclusion: Some("failure".into()),
        outcome: CheckOutcome::Failed,
        required: Some(true),
        sha: REAL_HEAD.into(),
        tested: Tested::Head,
        url: "https://github.com/acme/app/actions/runs/50112951413/job/154514493703".into(),
        excerpt: None,
        completed_at: None,
    };
    let read = || block_on(read_log(&forge, &ForgeTools::default(), &target, &check, NOW));
    let first = read();
    assert_eq!(read(), first);
    let calls = forge.inner.0.lock().unwrap().calls.iter().filter(|c| c.last().unwrap().ends_with("/logs")).count();
    (first, calls)
}

/// DEV-INS-144 : un contrôle de GitHub Actions n'a ni titre ni résumé. La fin de son journal
/// accompagne l'échec, sans date, couleur, préparation de la machine ni ménage de fin de job.
#[test]
fn la_fin_du_journal_accompagne_un_echec_de_github_actions() {
    let mut log = String::from("\u{FEFF}2026-12-17T17:23:13.0000000Z Current runner version: '2.331.0'\n");
    log.push_str("2026-12-17T17:23:13.0000000Z ##[group]Run actions/checkout@v5\n2026-12-17T17:23:13.0000000Z ##[endgroup]\n");
    log.push_str("2026-12-17T17:23:13.0000000Z Syncing repository: acme/app\n");
    log.push_str("2026-12-17T17:23:13.0000000Z ##[group]Run cargo test\n2026-12-17T17:23:13.0000000Z \u{1b}[36;1mcargo test\u{1b}[0m\n");
    log.push_str("2026-12-17T17:23:13.0000000Z shell: /usr/bin/bash -e {0}\n2026-12-17T17:23:13.0000000Z ##[endgroup]\n");
    for n in 0..200 {
        log.push_str(&format!("2026-12-17T17:23:14.0000000Z ligne {n}\n"));
    }
    log.push_str("2026-12-17T17:23:15.0000000Z \u{1b}[31;1mtest somme ... FAILED\u{1b}[0m\n");
    log.push_str("2026-12-17T17:23:15.0000000Z ##[error]Process completed with exit code 101.\n");
    log.push_str("2026-12-17T17:23:16.0000000Z Post job cleanup.\n2026-12-17T17:23:16.0000000Z git version 2.54.0\n");
    let (excerpt, calls) = failing_excerpt(Some(log.clone()), None, "journal");
    let excerpt = excerpt.unwrap();
    assert!(excerpt.ends_with("ligne 199\ntest somme ... FAILED\nError: Process completed with exit code 101."), "{excerpt}");
    assert!(excerpt.starts_with("Run cargo test\n[174 earlier lines of this step not shown]\nligne 174\n"), "{excerpt}");
    assert_eq!(excerpt.lines().count(), LOG_LINES);
    assert_eq!(calls, 1, "relu en mémoire");
    // Dans une lecture entière, seul l'échec de la tête en reçoit un.
    let forge = WithLogs {
        inner: FakeForge(Arc::new(Mutex::new(World { recorded: true, ..World::default() }))),
        log: Some(log),
        annotations: None,
    };
    let reading = block_on(read_with_logs(&forge, &ForgeTools::default(), &target(REAL_HEAD), 1, NOW, &|_| {}));
    let checks = &observed(&reading).revisions[0].checks;
    assert!(checks.iter().find(|c| c.name == "requis").unwrap().excerpt.as_deref().unwrap().contains("FAILED"));
    assert_eq!(checks.iter().find(|c| c.name == "facultatif").unwrap().excerpt, None);
}

#[test]
fn sans_journal_les_annotations_puis_rien() {
    let notes = json!([
        {"path": "src/lib.rs", "start_line": 12, "annotation_level": "failure", "message": "assertion failed"},
        {"path": ".github", "start_line": 1, "annotation_level": "failure", "message": "Process completed with exit code 1."},
        {"path": "x", "start_line": 1, "annotation_level": "warning", "message": "obsolète"}
    ]);
    let (excerpt, _) = failing_excerpt(None, Some(notes), "annotations");
    assert_eq!(excerpt.as_deref(), Some("src/lib.rs:12: assertion failed\nProcess completed with exit code 1."));
    assert_eq!(failing_excerpt(None, None, "rien").0, None);
}

/// Le vrai programme lancé, avec les erreurs relevées sur gh 2.106 : sans l'option le journal est
/// refusé, un `gh` plus ancien ne la connaît pas. Les deux donnent le même texte, sans séquence.
#[cfg(unix)]
#[test]
fn le_journal_se_lit_avec_un_gh_recent_ou_ancien() {
    use std::os::unix::fs::PermissionsExt as _;
    use super::super::pr_link::LocalForge;
    let dir = tempfile::tempdir().unwrap();
    let gh = dir.path().join("gh");
    std::fs::write(&gh, include_str!("../publication/app/gh-double.sh")).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        dir.path().join("journal"),
        "2026-12-25T17:23:15.0000000Z \u{1b}]8;;https://exemple.invalid\u{7}\u{1b}[31;1m1 test failed\u{1b}[0m\u{1b}]8;;\u{7}\n\
         2026-12-25T17:23:15.0000000Z \u{1b}[31m##[error]Process completed with exit code 1.\u{1b}[0m\n",
    )
    .unwrap();
    let tools = ForgeTools { gh: gh.display().to_string(), git: "git".into(), glab: Default::default() };
    let calls = || std::fs::read_to_string(dir.path().join("gh.log")).unwrap().lines().count();
    for (account, ancien, expected) in [("recent", false, 1), ("ancien", true, 3)] {
        if ancien {
            std::fs::write(dir.path().join("ancien"), "").unwrap();
        }
        let target = CiTarget::new(&PrRef::github("acme", "app", 7).unwrap(), account, A).unwrap();
        let check = CiCheck {
            source: CheckSource::Run,
            name: "Unit tests".into(),
            app: Some("github-actions".into()),
            app_id: Some(15368),
            id: 5,
            attempt: 1,
            attempts: 1,
            status: "completed".into(),
            conclusion: Some("failure".into()),
            outcome: CheckOutcome::Failed,
            required: Some(true),
            sha: A.into(),
            tested: Tested::Head,
            url: "https://github.com/acme/app/actions/runs/1/job/2".into(),
            excerpt: None,
            completed_at: None,
        };
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let text = runtime.block_on(read_log(&LocalForge, &tools, &target, &check, NOW));
        assert_eq!(text.as_deref(), Some("1 test failed\nError: Process completed with exit code 1."), "{account}");
        assert_eq!(calls(), expected, "{account}");
    }
}

#[test]
fn une_ligne_perd_ses_sequences_et_garde_son_texte() {
    for (raw, shown) in [
        ("\u{1b}[1;31merreur\u{1b}[0m", "erreur"),
        ("\u{1b}]0;titre\u{7}suite", "suite"),
        ("\u{1b}]8;;https://x.invalid\u{1b}\\lien\u{1b}]8;;\u{1b}\\", "lien"),
        ("\u{1b}(Btexte\u{1b}=\u{9b}2K fin", "texte fin"),
        // Une chaîne jamais fermée ne cache pas la fin de la ligne.
        ("avant \u{1b}]0;erreur utile", "avant 0;erreur utile"),
        ("a\tb\u{202e}c\r", "a    bc"),
    ] {
        assert_eq!(plain(raw), shown, "{raw:?}");
    }
}

/// Un job court : la commande et son erreur, sans les lignes de préparation de la machine.
#[test]
fn un_extrait_court_ne_montre_que_l_etape_en_echec() {
    let at = "2026-12-25T18:00:00.0000000Z ";
    let build = |lines: &[&str]| lines.iter().map(|l| format!("{at}{l}\n")).collect::<String>().into_bytes();
    let setup = ["Current runner version: '2.331.0'", "##[group]Operating System", "Ubuntu", "##[endgroup]", "Prepare all required actions"];
    let step = ["##[group]Run ./verifie.sh", "./verifie.sh", "shell: /usr/bin/bash -e {0}", "##[endgroup]"];
    let end = ["attendu 3, obtenu 2", "##[error]Process completed with exit code 1.", "Post job cleanup."];
    let log = build(&[&setup[..], &step, &end].concat());
    assert_eq!(log_tail(&log).as_deref(), Some("Run ./verifie.sh\nattendu 3, obtenu 2\nError: Process completed with exit code 1."));
    // Aucune étape : la préparation elle-même a échoué, ses lignes restent.
    let log = build(&["Current runner version: '2.331.0'", "##[error]Unable to resolve action"]);
    assert_eq!(log_tail(&log).as_deref(), Some("Current runner version: '2.331.0'\nError: Unable to resolve action"));
    // Des lignes très longues : la place en caractères borne aussi, et ce qui manque est dit.
    let long = "x".repeat(LOG_LINE_CHARS);
    let command = format!("##[group]Run {long}");
    let mut lines = vec![command.as_str(), "##[endgroup]"];
    lines.extend([long.as_str(); 20]);
    lines.push("##[error]fini");
    let text = with_language(Language::French, || log_tail(&build(&lines))).unwrap();
    assert!(text.lines().nth(1).unwrap().ends_with("lignes précédentes de cette étape non montrées]"), "{text}");
    assert!(text.ends_with("Error: fini") && text.chars().count() < LOG_CHARS + 200, "{}", text.chars().count());
}

/// Une requête, et rien d'autre : la tête et l'état de la PR.
#[test]
fn la_tete_seule_se_lit_en_une_requete() {
    let world = Arc::new(Mutex::new(World { recorded: true, ..World::default() }));
    let forge = FakeForge(world.clone());
    let probe = block_on(read_head(&forge, &ForgeTools::default(), &target(REAL_HEAD), NOW));
    assert_eq!((probe.head.as_deref(), probe.open), (Some(REAL_HEAD), true));
    let calls = world.lock().unwrap().calls.clone();
    assert_eq!(calls.len(), 1);
    assert!(calls[0].last().unwrap().contains("/pulls/"), "{calls:?}");
}
