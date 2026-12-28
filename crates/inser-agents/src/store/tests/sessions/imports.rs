//! US34 (T173) : import d'historiques Codex et Claude choisis explicitement. Tous les fichiers sont
//! synthétiques, écrits dans des dossiers temporaires neufs ; aucun dossier personnel, aucune
//! configuration ni jeton n'est lu. Le profil cible est celui du store connecté au harness simulé.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::TestAppContext;
use inser_core::backend::imports::{HistoryProvider, HistoryReadError, HistoryRole, SkipReason};
use serde_json::json;

use super::{connected, mock, run};
use crate::compose::drafts::{Draft, DraftsStore, NEW_DRAFT};
use crate::harness::native_import::NativeImportRefusal;
use crate::persist::Storage;
use crate::persist::imports::*;
use crate::store::DraftSlot;
use crate::store::tests::common::*;

const CODEX_A: &str = "0198c0de-0000-7000-8000-00000000000a";
const CODEX_B: &str = "0198c0de-0000-7000-8000-00000000000b";
/// Le même identifiant chez Claude que la première conversation Codex : deux fils distincts.
const SHARED: &str = CODEX_A;

// --- Corpus synthétique -----------------------------------------------------------------------

fn line(v: serde_json::Value) -> String {
    format!("{v}\n")
}

/// Une session Codex (`session_meta`, `response_item`, `event_msg`) avec ses parasites : contexte
/// injecté, raisonnement, appel d'outil et sa sortie, doublons `event_msg`.
fn codex(id: &str, cwd: &str, turns: &[(&str, &str)]) -> String {
    let mut out = line(json!({"timestamp": "2026-12-01T10:00:00.000Z", "type": "session_meta",
        "payload": {"id": id, "timestamp": "2026-12-01T10:00:00.000Z", "cwd": cwd, "originator": "codex_cli_rs", "cli_version": "0.0.0-test"}}));
    out += &line(json!({"timestamp": "2026-12-01T10:00:01.000Z", "type": "response_item", "payload": {"type": "message", "role": "user",
        "content": [{"type": "input_text", "text": format!("<environment_context>\n  <cwd>{cwd}</cwd>\n</environment_context>")}]}}));
    out += &line(json!({"timestamp": "2026-12-01T10:00:01.000Z", "type": "turn_context", "payload": {"cwd": cwd, "model": "fictif"}}));
    for (i, (user, agent)) in turns.iter().enumerate() {
        let at = format!("2026-12-01T10:0{}:00.000Z", i + 1);
        out += &line(json!({"timestamp": at, "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": user}]}}));
        out += &line(json!({"timestamp": at, "type": "event_msg", "payload": {"type": "user_message", "message": user}}));
        out += &line(json!({"timestamp": at, "type": "response_item", "payload": {"type": "reasoning", "summary": [{"type": "summary_text", "text": "RAISONNEMENT-CACHE"}]}}));
        out += &line(json!({"timestamp": at, "type": "event_msg", "payload": {"type": "agent_reasoning", "text": "RAISONNEMENT-CACHE"}}));
        out += &line(json!({"timestamp": at, "type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"rm\",\"-rf\",\"OUTIL-INTERDIT\"]}", "call_id": "c1"}}));
        out += &line(json!({"timestamp": at, "type": "response_item", "payload": {"type": "function_call_output", "call_id": "c1", "output": "OUTIL-INTERDIT"}}));
        out += &line(json!({"timestamp": at, "type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": agent}]}}));
        out += &line(json!({"timestamp": at, "type": "event_msg", "payload": {"type": "agent_message", "message": agent}}));
        out += &line(json!({"timestamp": at, "type": "event_msg", "payload": {"type": "token_count", "info": null}}));
    }
    out
}

/// Une conversation Claude (lignes `user`/`assistant` d'un même `sessionId`) avec résumé,
/// raisonnement, outil, résultat d'outil, commande locale et sous-agent.
fn claude(session: &str, cwd: &str, turns: &[(&str, &str)]) -> String {
    let mut out = line(json!({"type": "summary", "summary": "Titre synthétique Claude", "leafUuid": "u-0"}));
    out += &line(json!({"type": "user", "sessionId": session, "cwd": cwd, "uuid": "u-cmd", "timestamp": "2026-12-02T09:00:00.000Z", "isMeta": true,
        "message": {"role": "user", "content": "Caveat: messages générés par une commande locale."}}));
    out += &line(json!({"type": "user", "sessionId": session, "cwd": cwd, "uuid": "u-cmd2", "timestamp": "2026-12-02T09:00:00.000Z",
        "message": {"role": "user", "content": "<command-name>/OUTIL-INTERDIT</command-name>"}}));
    for (i, (user, agent)) in turns.iter().enumerate() {
        let at = format!("2026-12-02T09:0{}:00.000Z", i + 1);
        out += &line(json!({"type": "user", "sessionId": session, "cwd": cwd, "uuid": format!("u-{i}"), "timestamp": at,
            "message": {"role": "user", "content": user}}));
        out += &line(json!({"type": "assistant", "sessionId": session, "cwd": cwd, "uuid": format!("a-{i}"), "timestamp": at,
            "message": {"role": "assistant", "content": [
                {"type": "thinking", "thinking": "RAISONNEMENT-CACHE", "signature": "x"},
                {"type": "text", "text": agent},
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "rm -rf OUTIL-INTERDIT"}}
            ]}}));
        out += &line(json!({"type": "user", "sessionId": session, "cwd": cwd, "uuid": format!("r-{i}"), "timestamp": at,
            "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "OUTIL-INTERDIT"}]}}));
        out += &line(json!({"type": "assistant", "sessionId": session, "cwd": cwd, "uuid": format!("s-{i}"), "timestamp": at, "isSidechain": true,
            "message": {"role": "assistant", "content": [{"type": "text", "text": "OUTIL-INTERDIT sous-agent"}]}}));
    }
    out += &line(json!({"type": "system", "subtype": "fictif", "content": "ignoré"}));
    out
}

/// Un dossier de sources synthétiques neuf.
struct Corpus {
    dir: tempfile::TempDir,
}

impl Corpus {
    fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap() }
    }

    fn file(&self, name: &str, content: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    /// Nom, taille, empreinte et date de modification de chaque entrée : les originaux.
    fn snapshot(&self) -> BTreeMap<String, (u64, String, std::time::SystemTime)> {
        snapshot(self.dir.path())
    }
}

fn snapshot(dir: &Path) -> BTreeMap<String, (u64, String, std::time::SystemTime)> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let meta = std::fs::symlink_metadata(entry.path()).unwrap();
        let digest = if meta.is_file() { crate::compose::queue::key_digest(&String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap())) } else { String::new() };
        out.insert(entry.file_name().to_string_lossy().to_string(), (meta.len(), digest, meta.modified().unwrap()));
    }
    out
}

fn source(provider: HistoryProvider, path: &Path) -> ImportSource {
    ImportSource { provider, path: path.to_path_buf(), account: Some("compte-fictif".into()), destination: None }
}

fn plan(profile: &str, sources: Vec<ImportSource>) -> ImportPlan {
    ImportPlan { profile: profile.into(), sources, ..Default::default() }
}

fn keep_going(_: usize) -> bool {
    true
}

fn outcomes(report: &ImportReport) -> Vec<String> {
    report.entries.iter().map(|e| e.outcome.code()).collect()
}

const PROFILE: &str = "kernel-fictif";

// --- Lecteurs ---------------------------------------------------------------------------------

/// Les deux formats se lisent séparément : messages visibles seulement, sans outil, raisonnement,
/// contexte injecté ni doublon, et chacun refuse le format de l'autre.
#[test]
fn import_history_lit_les_deux_formats_sans_outil_ni_raisonnement() {
    let c = Corpus::new();
    let cx = c.file("codex.jsonl", &codex(CODEX_A, "/fictif/app", &[("Corrige le filtre.", "Filtre corrigé."), ("Ajoute un test.", "Test ajouté.")]));
    let cl = c.file("claude.jsonl", &claude(SHARED, "/fictif/site", &[("Relis la page.", "Page relue.")]));
    let limits = Default::default();

    let codex = inser_core::backend::imports::read_history(HistoryProvider::Codex, &cx, &limits).unwrap();
    assert_eq!(codex.conversation_id, CODEX_A);
    assert_eq!(codex.cwd.as_deref(), Some("/fictif/app"));
    let texts: Vec<(HistoryRole, &str)> = codex.messages.iter().map(|m| (m.role, m.text.as_str())).collect();
    assert_eq!(texts, vec![
        (HistoryRole::User, "Corrige le filtre."),
        (HistoryRole::Assistant, "Filtre corrigé."),
        (HistoryRole::User, "Ajoute un test."),
        (HistoryRole::Assistant, "Test ajouté."),
    ]);
    assert!(codex.ignored.tools >= 4 && codex.ignored.reasoning >= 4 && codex.ignored.context >= 1, "{:?}", codex.ignored);
    assert_eq!(codex.title, "Corrige le filtre.");
    assert!(codex.skipped.is_empty());

    let claude = inser_core::backend::imports::read_history(HistoryProvider::Claude, &cl, &limits).unwrap();
    assert_eq!(claude.conversation_id, SHARED);
    assert_eq!(claude.title, "Titre synthétique Claude");
    let texts: Vec<&str> = claude.messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, vec!["Relis la page.", "Page relue."]);
    assert!(claude.ignored.tools >= 2 && claude.ignored.reasoning >= 1 && claude.ignored.context >= 2, "{:?}", claude.ignored);

    for read in [&codex, &claude] {
        for m in &read.messages {
            assert!(!m.text.contains("OUTIL-INTERDIT") && !m.text.contains("RAISONNEMENT-CACHE"), "{m:?}");
        }
    }
    assert_eq!(
        inser_core::backend::imports::read_history(HistoryProvider::Codex, &cl, &limits).unwrap_err(),
        HistoryReadError::WrongFormat(HistoryProvider::Codex)
    );
    assert_eq!(
        inser_core::backend::imports::read_history(HistoryProvider::Claude, &cx, &limits).unwrap_err(),
        HistoryReadError::WrongFormat(HistoryProvider::Claude)
    );
}

// --- AC-34.1 ----------------------------------------------------------------------------------

/// Deux conversations Codex, une Claude (même identifiant qu'une Codex) et un worktree existant :
/// le projet déplacé est remappé, chaque fil garde sa source, son compte et son projet ; le
/// worktree adopté garde ses fichiers et reste hors du cycle de suppression.
#[test]
fn import_history_attribue_source_et_projet_deplace_et_adopte_le_worktree() {
    let c = Corpus::new();
    let a = c.file("a.jsonl", &codex(CODEX_A, "/fictif/ancien/app/sous", &[("Premier fil.", "Réponse A.")]));
    let b = c.file("b.jsonl", &codex(CODEX_B, "/fictif/garde", &[("Deuxième fil.", "Réponse B.")]));
    let d = c.file("c.jsonl", &claude(SHARED, "/fictif/ancien/app", &[("Fil Claude.", "Réponse C.")]));
    let worktree = tempfile::tempdir().unwrap();
    std::fs::write(worktree.path().join("travail.txt"), "en cours").unwrap();
    let wt_before = snapshot(worktree.path());
    let originals = c.snapshot();
    let moved = tempfile::tempdir().unwrap();
    let moved_path = moved.path().to_string_lossy().to_string();

    let mut p = plan(PROFILE, vec![source(HistoryProvider::Codex, &a), source(HistoryProvider::Codex, &b), source(HistoryProvider::Claude, &d)]);
    p.sources[2].account = Some("autre-compte".into());
    p.remaps = vec![ProjectRemap { from: "/fictif/ancien/app".into(), to: moved_path.clone() }];
    p.keep = vec!["/fictif/garde".into()];
    p.adopt = vec![worktree.path().to_path_buf()];
    let storage = Storage::dir(tempfile::tempdir().unwrap().keep());

    let preview = preview_import(&storage, &p);
    assert_eq!(preview.origins, vec!["/fictif/ancien/app".to_string(), "/fictif/ancien/app/sous".into(), "/fictif/garde".into()]);
    assert!(preview.entries.iter().all(|e| e.read.as_ref().is_ok_and(|t| t.state == KnownState::New && t.destination.is_some())));
    assert!(imported_threads(&storage, PROFILE).unwrap().is_empty(), "l'aperçu n'écrit rien");

    let report = run_import(&storage, &p, &mut keep_going);
    assert_eq!(outcomes(&report), vec!["imported", "imported", "imported"]);
    assert_eq!(report.adopted, vec![(worktree.path().to_path_buf(), AdoptOutcome::Adopted)]);

    let threads = imported_threads(&storage, PROFILE).unwrap();
    let mut seen: Vec<(HistoryProvider, &str, &str, Option<&str>)> =
        threads.iter().map(|t| (t.provider, t.conversation_id.as_str(), t.destination.as_str(), t.account.as_deref())).collect();
    seen.sort();
    let sub = format!("{moved_path}/sous");
    let mut wanted = vec![
        (HistoryProvider::Codex, CODEX_A, sub.as_str(), Some("compte-fictif")),
        (HistoryProvider::Codex, CODEX_B, "/fictif/garde", Some("compte-fictif")),
        (HistoryProvider::Claude, SHARED, moved_path.as_str(), Some("autre-compte")),
    ];
    wanted.sort();
    assert_eq!(seen, wanted);
    let claude_thread = load_thread(&storage, PROFILE, HistoryProvider::Claude, SHARED).unwrap();
    assert_eq!(claude_thread.origin.as_deref(), Some("/fictif/ancien/app"));
    assert_eq!(claude_thread.messages[0].text, "Fil Claude.");
    let codex_thread = load_thread(&storage, PROFILE, HistoryProvider::Codex, SHARED).unwrap();
    assert_eq!(codex_thread.messages[0].text, "Premier fil.");

    assert!(!may_dispose(&storage, PROFILE, worktree.path()), "le worktree adopté n'est pas jetable");
    assert!(may_dispose(&storage, PROFILE, Path::new("/fictif/worktree-inser")));
    assert_eq!(adopted_folders(&storage, PROFILE).unwrap().len(), 1);
    assert_eq!(snapshot(worktree.path()), wt_before, "le worktree adopté garde ses fichiers");
    assert_eq!(c.snapshot(), originals, "les originaux sont intacts");
    // Un second import n'adopte pas deux fois.
    let again = run_import(&storage, &p, &mut keep_going);
    assert_eq!(again.adopted, vec![(worktree.path().to_path_buf(), AdoptOutcome::AlreadyAdopted)]);
    assert_eq!(adopted_folders(&storage, PROFILE).unwrap().len(), 1);
}

/// Sans projet remappé, gardé ou choisi pour le fil, rien n'est écrit : la destination est explicite.
#[test]
fn import_history_exige_une_destination_explicite() {
    let c = Corpus::new();
    let a = c.file("a.jsonl", &codex(CODEX_A, "/fictif/app", &[("Bonjour.", "Salut.")]));
    let storage = Storage::memory();
    let p = plan(PROFILE, vec![source(HistoryProvider::Codex, &a)]);
    let preview = preview_import(&storage, &p);
    assert_eq!(preview.entries[0].read.as_ref().unwrap().destination, None);
    let report = run_import(&storage, &p, &mut keep_going);
    assert_eq!(outcomes(&report), vec!["needs-destination"]);
    assert!(storage.get(&index_key(PROFILE)).is_none());

    // Le fil seul peut recevoir son dossier.
    let mut p = p;
    p.sources[0].destination = Some("/fictif/choisi".into());
    assert_eq!(outcomes(&run_import(&storage, &p, &mut keep_going)), vec!["imported"]);
    assert_eq!(imported_threads(&storage, PROFILE).unwrap()[0].destination, "/fictif/choisi");
}

/// Un lien, un dossier, un fichier trop gros ou relatif sont refusés sans être suivis ni lus.
#[test]
fn import_history_refuse_lien_dossier_fichier_trop_gros_et_chemin_relatif() {
    let c = Corpus::new();
    let real = c.file("vrai.jsonl", &codex(CODEX_A, "/fictif/app", &[("Bonjour.", "Salut.")]));
    let limits = inser_core::backend::imports::HistoryLimits { max_file_bytes: 64, ..Default::default() };
    let read = |p: &Path, l: &inser_core::backend::imports::HistoryLimits| inser_core::backend::imports::read_history(HistoryProvider::Codex, p, l);
    assert!(matches!(read(&real, &limits), Err(HistoryReadError::TooLarge { .. })));
    assert_eq!(read(c.dir.path(), &Default::default()).unwrap_err(), HistoryReadError::NotAFile);
    assert_eq!(read(Path::new("relatif.jsonl"), &Default::default()).unwrap_err(), HistoryReadError::Relative);
    assert_eq!(read(&c.dir.path().join("absent.jsonl"), &Default::default()).unwrap_err(), HistoryReadError::Missing);
    #[cfg(unix)]
    {
        let link = c.dir.path().join("lien.jsonl");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert_eq!(read(&link, &Default::default()).unwrap_err(), HistoryReadError::Link);
    }
}

/// Les secrets reconnaissables ne sont ni gardés ni montrés ; un compte qui en contient est écarté.
#[test]
fn import_history_masque_les_secrets() {
    let c = Corpus::new();
    let token = format!("sk-{}", "A1b2C3d4".repeat(5));
    let a = c.file("a.jsonl", &codex(CODEX_A, "/fictif/app", &[(&format!("Utilise {token} et Authorization: Bearer abcdefghijklmnop123."), "API_TOKEN=zyxwvut987 noté.")]));
    let storage = Storage::memory();
    let mut p = plan(PROFILE, vec![source(HistoryProvider::Codex, &a)]);
    p.keep = vec!["/fictif/app".into()];
    p.sources[0].account = Some(format!("perso {token}"));
    let report = run_import(&storage, &p, &mut keep_going);
    assert_eq!(outcomes(&report), vec!["imported"]);
    assert!(report.entries[0].redacted >= 3);
    let t = load_thread(&storage, PROFILE, HistoryProvider::Codex, CODEX_A).unwrap();
    let all: String = t.messages.iter().map(|m| m.text.clone()).collect();
    assert!(!all.contains(&token) && !all.contains("abcdefghijklmnop123") && !all.contains("zyxwvut987"), "{all}");
    assert!(all.contains("[REDACTED]"));
    assert_eq!(t.account, None, "un compte n'est référencé que sans secret");
    let raw = storage.get(&index_key(PROFILE)).unwrap();
    assert!(!raw.contains(&token) && !raw.contains("zyxwvut987"), "l'index ne garde aucun secret");
    let journal = serde_json::to_string(&import_journal(&storage, PROFILE).unwrap()).unwrap();
    assert!(!journal.contains("Utilise") && !journal.contains("perso"), "le journal ne garde ni contenu ni compte : {journal}");
}

// --- AC-34.2 ----------------------------------------------------------------------------------

/// Une ligne illisible est isolée (numéro et raison) sans perdre le reste du fil ; un fichier
/// illisible échoue seul, avec une erreur explicite ; la reprise native est refusée sans contrat
/// de l'hôte ; un extrait choisi part dans un nouveau brouillon libre, sans toucher aux autres.
#[gpui_kit::test]
async fn import_history_isole_le_defaut_et_propose_un_nouveau_brouillon(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let profile = read(&s, cx, |s| s.draft_profile());
    let c = Corpus::new();
    let mut damaged = codex(CODEX_A, "/fictif/app", &[("Avant la casse.", "Réponse avant.")]);
    damaged += "{ceci n'est pas du json\n";
    damaged += &line(json!({"timestamp": "2026-12-01T11:00:00.000Z", "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Après la casse."}]}}));
    damaged += "{\"type\":\"response_item\",\"payl";
    let a = c.file("abime.jsonl", &damaged);
    let broken = c.file("casse.jsonl", "\u{0}\u{1}pas une conversation\n{\"type\":\"inconnu\"}\n");
    let ok = c.file("claude.jsonl", &claude(SHARED, "/fictif/app", &[("Fil sain.", "Réponse saine.")]));
    let mut p = plan(&profile, vec![source(HistoryProvider::Codex, &a), source(HistoryProvider::Codex, &broken), source(HistoryProvider::Claude, &ok)]);
    p.keep = vec!["/fictif/app".into()];
    let storage = Storage::memory();

    let report = run_import(&storage, &p, &mut keep_going);
    assert_eq!(outcomes(&report), vec!["imported", "failed:no-conversation", "imported"]);
    let first = &report.entries[0];
    let skipped: Vec<(usize, SkipReason)> = first.skipped.iter().map(|k| (k.line, k.reason)).collect();
    let lines = damaged.lines().count();
    assert_eq!(skipped, vec![(lines - 2, SkipReason::InvalidJson), (lines, SkipReason::PartialLastLine)]);
    assert_eq!(first.source, "abime.jsonl");
    let failure = report.entries[1].outcome.label();
    assert!(failure.contains("No conversation"), "{failure}");
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        assert!(report.entries[1].outcome.label().contains("Aucune conversation"));
        assert!(report.summary().contains("2 fils importés"), "{}", report.summary());
    });
    assert!(report.summary().contains("2 threads imported"), "{}", report.summary());

    let thread = load_thread(&storage, &profile, HistoryProvider::Codex, CODEX_A).unwrap();
    let texts: Vec<&str> = thread.messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, vec!["Avant la casse.", "Réponse avant.", "Après la casse."]);
    assert_eq!(thread.skipped.len(), 2);
    assert!(load_thread(&storage, &profile, HistoryProvider::Claude, SHARED).is_ok());

    let entry = imported_threads(&storage, &profile).unwrap().into_iter().find(|t| t.provider == HistoryProvider::Codex).unwrap();
    assert_eq!(native_resume(&entry, None), NativeResume::Unavailable(NativeRefusal::NoHostContract));
    let unproven = HostResumeContract::ready(HistoryProvider::Codex, String::new());
    assert_eq!(native_resume(&entry, Some(&unproven)), NativeResume::Unavailable(NativeRefusal::Host(NativeImportRefusal::AccountUnverified)));
    let other = HostResumeContract::ready(HistoryProvider::Claude, "compte".into());
    assert_eq!(native_resume(&entry, Some(&other)), NativeResume::Unavailable(NativeRefusal::OtherProvider));
    assert!(NativeRefusal::NoHostContract.label().contains("read-only"));

    // Un extrait choisi devient un nouveau brouillon ; le brouillon en cours est préservé.
    let drafts = cx.update(DraftsStore::global);
    drafts.update(cx, |d, cx| {
        d.loaded = true;
        d.save_delay = std::time::Duration::ZERO;
        d.set_draft(NEW_DRAFT, Draft::text("Brouillon existant"), cx);
    });
    assert_eq!(excerpt_text(&thread, &[]), Err(ExcerptPickError::Empty));
    assert_eq!(excerpt_text(&thread, &[9]), Err(ExcerptPickError::OutOfRange(9)));
    let text = excerpt_text(&thread, &[2, 0]).unwrap();
    assert!(text.contains("> Avant la casse.") && text.contains("> Après la casse.") && !text.contains("Réponse avant."), "{text}");
    assert!(text.find("Avant la casse.").unwrap() < text.find("Après la casse.").unwrap(), "ordre du fil");
    let slot = cx.update(|cx| excerpt_to_new_draft(&drafts, &[], text.clone(), cx)).unwrap();
    assert_eq!(slot, DraftSlot::Second);
    cx.run_until_parked();
    cx.update(|cx| {
        let d = drafts.read(cx);
        assert_eq!(d.draft(NEW_DRAFT).text, "Brouillon existant");
        assert_eq!(d.draft(DraftSlot::Second.key()).text, text);
    });
    // Le volet en cours d'envoi est réservé ; sans place libre, un refus clair.
    let next = cx.update(|cx| excerpt_to_new_draft(&drafts, &[DraftSlot::Third], "x".into(), cx)).unwrap();
    assert_eq!(next, DraftSlot::Fourth);
    let full = cx.update(|cx| excerpt_to_new_draft(&drafts, &[DraftSlot::Third], "y".into(), cx));
    assert_eq!(full, Err(NewDraftRefusal::NoFreeDraft));
    assert!(mock(cx).calls_to("harness_start").is_empty(), "aucun envoi");
}

// --- AC-34.3 et SC-034 ------------------------------------------------------------------------

/// Trois conversations valides et une entrée corrompue : interrompu après le premier fil, puis
/// relancé deux fois (après « relance » de l'app : nouveau stockage sur le même dossier). Trois fils
/// uniques, une erreur traçable, zéro appel au harness, sources inchangées.
#[gpui_kit::test]
async fn import_history_reprend_apres_interruption_sans_doublon_ni_tour(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let profile = read(&s, cx, |s| s.draft_profile());
    let m = mock(cx);
    m.clear_calls();

    let c = Corpus::new();
    let a = c.file("1-codex.jsonl", &codex(CODEX_A, "/fictif/app", &[("Un.", "Réponse un.")]));
    let b = c.file("2-codex.jsonl", &codex(CODEX_B, "/fictif/app", &[("Deux.", "Réponse deux.")]));
    let d = c.file("3-claude.jsonl", &claude(SHARED, "/fictif/app", &[("Trois.", "Réponse trois.")]));
    let bad = c.file("4-corrompu.jsonl", "{\"type\":\"session_meta\",\"payload\":{\"id\":\"../../evasion\"}}\n");
    let originals = c.snapshot();
    let mut p = plan(&profile, vec![
        source(HistoryProvider::Codex, &a),
        source(HistoryProvider::Codex, &b),
        source(HistoryProvider::Claude, &d),
        source(HistoryProvider::Codex, &bad),
    ]);
    p.keep = vec!["/fictif/app".into()];
    let data = tempfile::tempdir().unwrap();

    // Interrompu après le premier fil.
    let first = run_import(&Storage::dir(data.path()), &p, &mut |done| done < 1);
    assert!(first.interrupted);
    assert_eq!(outcomes(&first), vec!["imported"]);

    // Première reprise, après relance.
    let second = run_import(&Storage::dir(data.path()), &p, &mut keep_going);
    assert!(!second.interrupted);
    assert_eq!(outcomes(&second), vec!["already-imported", "imported", "imported", "failed:invalid-id"]);
    // Deuxième reprise : tout est reconnu.
    let storage = Storage::dir(data.path());
    let third = run_import(&storage, &p, &mut keep_going);
    assert_eq!(outcomes(&third), vec!["already-imported", "already-imported", "already-imported", "failed:invalid-id"]);
    let preview = preview_import(&storage, &p);
    assert!(preview.entries[..3].iter().all(|e| e.read.as_ref().unwrap().state == KnownState::Imported));

    let threads = imported_threads(&storage, &profile).unwrap();
    assert_eq!(threads.len(), 3, "trois fils uniques");
    let mut keys: Vec<&str> = threads.iter().map(|t| t.key.as_str()).collect();
    keys.dedup();
    assert_eq!(keys.len(), 3);
    let journal = import_journal(&storage, &profile).unwrap();
    let errors: Vec<&JournalEntry> = journal.iter().filter(|j| j.outcome.starts_with("failed:")).collect();
    assert_eq!(errors.len(), 2, "une erreur par passage, traçable");
    assert!(errors.iter().all(|j| j.outcome == "failed:invalid-id" && j.source.len() == 16 && j.provider == HistoryProvider::Codex));
    let raw_journal = serde_json::to_string(&journal).unwrap();
    assert!(!raw_journal.contains("corrompu") && !raw_journal.contains(&c.dir.path().to_string_lossy().to_string()), "journal minimal et privé");

    assert_eq!(c.snapshot(), originals, "aucun original déplacé, modifié ou effacé");
    assert!(m.calls().is_empty(), "zéro tour démarré, aucun appel au harness : {:?}", m.calls());
    read(&s, cx, |s| assert!(s.tasks.is_empty()));
}

#[test]
fn import_history_repare_la_lecture_au_reimport_explicite_a_octets_constants() {
    let c = Corpus::new();
    let storage = Storage::memory();
    let path = c.file("long.jsonl", &codex(CODEX_A, "/fictif/app", &[("Question.", "Réponse.")]));
    let originals = c.snapshot();
    let mut p = plan(PROFILE, vec![source(HistoryProvider::Codex, &path)]);
    p.sources[0].destination = Some("/fictif/deplace".into());
    assert_eq!(outcomes(&run_import(&storage, &p, &mut keep_going)), ["imported"]);
    let key = imported_threads(&storage, PROFILE).unwrap()[0].key.clone();
    let read = || load_thread(&storage, PROFILE, HistoryProvider::Codex, CODEX_A).unwrap();
    let initial = read();
    let mut previous = initial.clone();
    previous.messages.remove(0);
    previous.title = "Réponse.".into();
    storage.set_json(&key, &previous).unwrap();
    assert_eq!(preview_import(&storage, &p).entries[0].read.as_ref().unwrap().state, KnownState::NewRevision);
    assert_eq!(read(), previous, "la consultation ne réécrit pas le fil");
    assert_eq!(outcomes(&run_import(&storage, &p, &mut keep_going)), ["updated"]);
    let fixed = read();
    assert_eq!(fixed.messages, initial.messages);
    assert_eq!(fixed.title, initial.title);
    assert_eq!(fixed.destination, initial.destination);
    assert_eq!(fixed.account, initial.account);
    assert_eq!((fixed.revisions, fixed.imported_at), (initial.revisions, initial.imported_at));
    assert_eq!(outcomes(&run_import(&storage, &p, &mut keep_going)), ["already-imported"]);
    assert_eq!(read(), fixed);
    assert_eq!(imported_threads(&storage, PROFILE).unwrap().len(), 1);
    assert_eq!(c.snapshot(), originals);
}

/// Une nouvelle version d'une conversation met à jour son fil ; une version plus ancienne ne
/// l'écrase pas ; ni l'une ni l'autre ne devient un doublon.
#[test]
fn import_history_reconnait_les_versions_sans_doublon() {
    let c = Corpus::new();
    let storage = Storage::memory();
    let short = c.file("court.jsonl", &codex(CODEX_A, "/fictif/app", &[("Un.", "Réponse un.")]));
    let long = c.file("long.jsonl", &codex(CODEX_A, "/fictif/app", &[("Un.", "Réponse un."), ("Deux.", "Réponse deux.")]));
    let mut p = plan(PROFILE, vec![source(HistoryProvider::Codex, &short)]);
    p.keep = vec!["/fictif/app".into()];
    assert_eq!(outcomes(&run_import(&storage, &p, &mut keep_going)), vec!["imported"]);
    p.sources[0].path = long.clone();
    assert_eq!(preview_import(&storage, &p).entries[0].read.as_ref().unwrap().state, KnownState::NewRevision);
    assert_eq!(outcomes(&run_import(&storage, &p, &mut keep_going)), vec!["updated"]);
    p.sources[0].path = short;
    assert_eq!(preview_import(&storage, &p).entries[0].read.as_ref().unwrap().state, KnownState::OlderRevision);
    assert_eq!(outcomes(&run_import(&storage, &p, &mut keep_going)), vec!["kept-newer"]);
    let threads = imported_threads(&storage, PROFILE).unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].messages, 4);
    assert_eq!(threads[0].revisions, 2);
}

/// Archive écrite puis arrêt avant l'index : la relance reconnaît le fil et répare l'index. Un
/// stockage qui refuse l'écriture n'enregistre rien de partiel ; un index d'une version future
/// n'est pas écrasé ; un autre profil ne voit rien.
#[test]
fn import_history_repare_l_index_et_preserve_les_autres_donnees() {
    let c = Corpus::new();
    let a = c.file("a.jsonl", &codex(CODEX_A, "/fictif/app", &[("Un.", "Réponse un.")]));
    let storage = Storage::memory();
    storage.set_json("inser.agents.screen", &json!({"view": "board"})).unwrap();
    let mut p = plan(PROFILE, vec![source(HistoryProvider::Codex, &a)]);
    p.keep = vec!["/fictif/app".into()];

    storage.set_failing(Some("disque plein"));
    let refused = run_import(&storage, &p, &mut keep_going);
    assert_eq!(outcomes(&refused), vec!["failed:storage"]);
    storage.set_failing(None);
    assert!(storage.get(&index_key(PROFILE)).is_none());

    assert_eq!(outcomes(&run_import(&storage, &p, &mut keep_going)), vec!["imported"]);
    storage.remove(&index_key(PROFILE)).unwrap();
    assert!(imported_threads(&storage, PROFILE).unwrap().is_empty());
    assert_eq!(outcomes(&run_import(&storage, &p, &mut keep_going)), vec!["already-imported"]);
    assert_eq!(imported_threads(&storage, PROFILE).unwrap().len(), 1, "index réparé");

    assert!(imported_threads(&storage, "kernel-autre").unwrap().is_empty(), "par profil");
    assert_eq!(storage.get_json("inser.agents.screen")["view"], "board", "autres données intactes");

    storage.set_json(&index_key("kernel-futur"), &json!({"format": 99, "threads": []})).unwrap();
    p.profile = "kernel-futur".into();
    let future = run_import(&storage, &p, &mut keep_going);
    assert_eq!(outcomes(&future), vec!["failed:index"]);
    assert_eq!(storage.get_json(&index_key("kernel-futur"))["format"], 99);
    assert!(matches!(imported_threads(&storage, "kernel-futur"), Err(ImportStoreError::NewerFormat(99))));
}

// --- Raccords du panneau (I58-A02) ------------------------------------------------------------

/// Deux imports du même profil ne se chevauchent pas : le second est refusé sans rien écrire,
/// un autre profil reste libre, et le verrou se relâche à la fin (même après un arrêt).
#[test]
fn import_history_refuse_un_second_import_simultane_du_meme_profil() {
    let c = Corpus::new();
    let a = c.file("a.jsonl", &codex(CODEX_A, "/fictif/app", &[("Un.", "Réponse un.")]));
    let b = c.file("b.jsonl", &codex(CODEX_B, "/fictif/app", &[("Deux.", "Réponse deux.")]));
    let storage = Storage::memory();
    // Un profil propre à ce test : les tests tournent en parallèle et le verrou est global.
    let profile = "kernel-verrou";
    let mut first = plan(profile, vec![source(HistoryProvider::Codex, &a)]);
    first.keep = vec!["/fictif/app".into()];
    let mut second = plan(profile, vec![source(HistoryProvider::Codex, &b)]);
    second.keep = vec!["/fictif/app".into()];
    let mut other = second.clone();
    other.profile = "kernel-verrou-autre".into();

    let mut inner: Vec<ImportReport> = vec![];
    let report = run_import(&storage, &first, &mut |done| {
        if done == 0 {
            assert!(import_running(&storage, profile));
            assert!(!import_running(&Storage::memory(), profile), "un autre stockage est indépendant");
            inner.push(run_import(&storage, &second, &mut keep_going));
            inner.push(run_import(&storage, &other, &mut keep_going));
        }
        true
    });
    assert_eq!(outcomes(&report), vec!["imported"]);
    let (busy, free) = (&inner[0], &inner[1]);
    assert_eq!(busy.refused, Some(BatchRefusal::Busy));
    assert!(busy.entries.is_empty() && busy.adopted.is_empty());
    assert!(busy.summary().contains("Another import of this profile is running"), "{}", busy.summary());
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        assert!(busy.summary().contains("Un autre import de ce profil est en cours"), "{}", busy.summary());
    });
    assert_eq!(outcomes(free), vec!["imported"], "un autre profil n'est pas bloqué");
    assert_eq!(imported_threads(&storage, profile).unwrap().len(), 1, "le second import n'a rien écrit");
    assert!(!import_running(&storage, profile));

    // Arrêté avant le premier fichier : le verrou est relâché, la relance passe.
    let stopped = run_import(&storage, &second, &mut |_| false);
    assert!(stopped.interrupted && stopped.refused.is_none());
    assert!(!import_running(&storage, profile));
    assert_eq!(outcomes(&run_import(&storage, &second, &mut keep_going)), vec!["imported"]);
}

/// Limites raisonnables : un lot trop grand est refusé en entier sans lecture ni écriture, un fil
/// trop long garde ses premiers messages et compte le reste, un extrait trop long est refusé.
#[test]
fn import_history_borne_le_lot_le_fil_et_l_extrait() {
    let c = Corpus::new();
    let a = c.file("a.jsonl", &codex(CODEX_A, "/fictif/app", &[("Un.", "Réponse un.")]));
    let storage = Storage::memory();
    let mut big = plan(PROFILE, vec![source(HistoryProvider::Codex, &a); MAX_SOURCES + 1]);
    big.keep = vec!["/fictif/app".into()];
    let preview = preview_import(&storage, &big);
    assert_eq!(preview.refused, Some(BatchRefusal::TooManySources { max: MAX_SOURCES }));
    assert!(preview.entries.is_empty() && !preview.ready(), "rien n'est lu");
    let report = run_import(&storage, &big, &mut keep_going);
    assert_eq!(report.refused, Some(BatchRefusal::TooManySources { max: MAX_SOURCES }));
    assert!(report.entries.is_empty());
    assert!(storage.get(&index_key(PROFILE)).is_none(), "rien n'est écrit");
    assert!(report.summary().contains(&format!("at most {MAX_SOURCES} files")), "{}", report.summary());

    // Un fil plus long que la limite : les premiers messages, le reste compté et explicite.
    let limits = import_limits();
    let turns: Vec<(String, String)> = (0..limits.max_messages / 2 + 3).map(|i| (format!("Question {i}."), format!("Réponse {i}."))).collect();
    let refs: Vec<(&str, &str)> = turns.iter().map(|(u, a)| (u.as_str(), a.as_str())).collect();
    let long = c.file("long.jsonl", &codex(CODEX_B, "/fictif/app", &refs));
    let mut p = plan(PROFILE, vec![source(HistoryProvider::Codex, &long)]);
    p.keep = vec!["/fictif/app".into()];
    let report = run_import(&storage, &p, &mut keep_going);
    assert_eq!(outcomes(&report), vec!["imported"]);
    let thread = load_thread(&storage, PROFILE, HistoryProvider::Codex, CODEX_B).unwrap();
    assert_eq!(thread.messages.len(), limits.max_messages);
    assert_eq!(thread.messages[0].text, "Question 0.");
    assert!(thread.skipped_total >= 6 && thread.skipped.iter().all(|s| s.reason == SkipReason::TooManyMessages), "reste compté");

    // Un extrait plus long que la limite est refusé ; rien n'est tronqué en silence.
    let all: Vec<usize> = (0..thread.messages.len()).collect();
    assert_eq!(excerpt_text(&thread, &all), Err(ExcerptPickError::TooLong { max: EXCERPT_MAX_CHARS }));
    assert!(excerpt_text(&thread, &[0, 1]).is_ok());
}

/// Le volet du brouillon d'extrait s'ouvre sans rien envoyer : un volet en cours de démarrage
/// est refusé, le premier volet passe par la nouvelle session avec son projet, un autre volet
/// s'affiche seul avec son projet. Aucune session, aucun appel de démarrage ni d'envoi.
#[gpui_kit::test]
async fn import_history_ouvre_le_brouillon_d_extrait_sans_envoi(cx: &mut TestAppContext) {
    let s = fresh(cx);
    connected(&s, cx).await;
    let m = mock(cx);
    m.clear_calls();
    act(&s, cx, |s, _| {
        s.rt.starting_drafts.insert("tache-en-demarrage".into(), DraftSlot::Third);
        s.rt.starting_drafts.insert("autre-en-demarrage".into(), DraftSlot::Third);
    });
    assert_eq!(read(&s, cx, |s| s.starting_draft_slots()), vec![DraftSlot::Third]);

    assert!(!act(&s, cx, |s, cx| s.open_draft(DraftSlot::Third, Some("/fictif/app".into()), cx)), "volet en démarrage refusé");
    assert!(act(&s, cx, |s, cx| s.open_draft(DraftSlot::Second, Some("/fictif/app".into()), cx)));
    read(&s, cx, |s| {
        assert_eq!(s.view, crate::store::View::Sessions);
        assert_eq!(s.draft_slot(s.active_pane()), Some(DraftSlot::Second));
        assert_eq!(s.draft_project(DraftSlot::Second).map(String::as_str), Some("/fictif/app"));
    });
    assert!(act(&s, cx, |s, cx| s.open_draft(DraftSlot::Primary, Some("/fictif/nouveau".into()), cx)));
    read(&s, cx, |s| {
        assert_eq!(s.draft_slot(s.active_pane()), Some(DraftSlot::Primary));
        assert_eq!(s.draft_project(DraftSlot::Primary).map(String::as_str), Some("/fictif/nouveau"));
    });
    settle(&s, cx);
    // Zéro tour démarré : aucun appel au harness, quel qu'il soit.
    assert!(m.calls().is_empty(), "aucun appel au harness : {:?}", m.calls());
    read(&s, cx, |s| assert!(s.tasks.is_empty(), "aucune session"));
    act(&s, cx, |s, _| s.rt.starting_drafts.clear());
    assert!(read(&s, cx, |s| s.starting_draft_slots()).is_empty());
}

// Point 4 du relais I58-A01 (coordinateur) : un dossier adopté par l'import d'historique reste
// hors du cycle de suppression. Une session qui y travaille directement (placement dossier) ne
// peut pas être supprimée ; une session dans son propre worktree reste supprimable.
#[gpui_kit::test]
async fn import_history_suppression_refusee_dans_un_dossier_adopte(cx: &mut TestAppContext) {
    use crate::harness::Placement;
    let s = fresh(cx);
    connected(&s, cx).await;
    let m = mock(cx);
    let adopted = tempfile::tempdir().unwrap();
    let folder = adopted.path().to_string_lossy().to_string();
    let profile = read(&s, cx, |s| s.draft_profile());
    let storage = cx.update(|cx| crate::persist::storage(cx));
    let c = Corpus::new();
    let a = c.file("a.jsonl", &codex(CODEX_A, "/fictif/app", &[("Fil.", "Réponse.")]));
    let mut p = plan(&profile, vec![source(HistoryProvider::Codex, &a)]);
    p.keep = vec!["/fictif/app".into()];
    p.adopt = vec![adopted.path().to_path_buf()];
    let report = run_import(&storage, &p, &mut keep_going);
    assert_eq!(report.adopted, vec![(adopted.path().to_path_buf(), AdoptOutcome::Adopted)]);

    let direct = {
        let t = act(&s, cx, |s, cx| s.start_task(crate::store::NewTask { repo: Some(folder.clone()), engine: "codex".into(), placement: Some(Placement::Folder), consigne: "Fil direct.".into(), ..Default::default() }, cx));
        run(&s, cx, t).await.expect("démarrée")
    };
    act(&s, cx, |s, _| s.meta.entry(direct.clone()).or_default().placement = Some(Placement::Folder));
    m.clear_calls();
    let refused = act(&s, cx, |s, cx| s.delete_session(&direct, cx));
    let refused = run(&s, cx, refused).await.expect("refusée");
    assert!(refused.contains("adopted") || refused.contains("adopté"), "{refused}");
    assert!(m.calls_to("harness_delete").is_empty(), "rien n'est demandé au harness");
    assert!(read(&s, cx, |s| s.tasks.contains_key(&direct) && !s.deleting.contains(&direct)));
    assert!(adopted.path().exists());

    // Dans son propre worktree géré : la suppression suit son cours.
    let managed = {
        let t = act(&s, cx, |s, cx| s.start_task(crate::store::NewTask { repo: Some(folder.clone()), engine: "codex".into(), placement: Some(Placement::Worktree), consigne: "Fil isolé.".into(), ..Default::default() }, cx));
        run(&s, cx, t).await.expect("démarrée")
    };
    act(&s, cx, |s, _| s.meta.entry(managed.clone()).or_default().placement = Some(Placement::Worktree));
    let done = act(&s, cx, |s, cx| s.delete_session(&managed, cx));
    assert_eq!(run(&s, cx, done).await, None);
    assert_eq!(m.calls_to("harness_delete").len(), 1);
}
