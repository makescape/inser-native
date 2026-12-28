//! Revenir à un message (`store/history/rewind.rs`) sur le double qui annonce
//! `turnHistoryProtocol: 1` et `variantForkProtocol: 1` ([`NamedTurns`]).

use gpui_kit::{Entity, Task, TestAppContext};
use serde_json::{Value, json};
use std::sync::Arc;

use super::common::*;
use crate::compose::drafts::{Draft, DraftsStore};
use crate::harness::mock::MockHarness;
use crate::harness::mock::named::{NamedReply, NamedTurns};
use crate::harness::*;
use crate::persist::storage;
use crate::store::history::{RewindOutcome, RewindPhase, RewindRoute, RewindStop, UndoOffer};
use crate::store::*;
use crate::thread::rows::{AssistantRow, Row, build_rows};

const DRAFT: &str = "Suite déjà écrite.";

struct Bench {
    store: Entity<AgentsStore>,
    mock: MockHarness,
    named: NamedTurns,
    id: String,
}

fn mock(cx: &mut TestAppContext) -> MockHarness {
    cx.update(harness_client).mock().cloned().expect("mock")
}

async fn connect(store: &Entity<AgentsStore>, cx: &mut TestAppContext) {
    let task = act(store, cx, |s, cx| s.connect(cx));
    settle(store, cx);
    task.await;
    settle(store, cx);
}

/// Une session au repos, avec les messages `texts` et un brouillon commencé.
async fn session(store: &Entity<AgentsStore>, cx: &mut TestAppContext, texts: &[&str]) -> String {
    let started = act(store, cx, |s, cx| {
        s.start_task(NewTask {
            repo: Some("C:/Projets/inser".into()),
            engine: "claude".into(),
            placement: Some(Placement::Worktree),
            mode: Some(PermissionMode::Auto),
            consigne: texts[0].into(),
            ..Default::default()
        }, cx)
    });
    settle(store, cx);
    let id = started.await.expect("démarrée");
    settle(store, cx);
    for text in &texts[1..] {
        let sent = act(store, cx, |s, cx| s.send(&id, text.to_string(), None, None, cx));
        settle(store, cx);
        assert!(sent.await);
        settle(store, cx);
    }
    act(store, cx, |s, cx| s.load_transcript(&id, true, cx)).detach();
    settle(store, cx);
    assert_eq!(read(store, cx, |s| s.tasks[&id].state), TaskState::Idle);
    id
}

impl Bench {
    async fn new(cx: &mut TestAppContext) -> Self {
        let store = fresh(cx);
        let mock = mock(cx);
        let named = NamedTurns::install(&mock);
        connect(&store, cx).await;
        let id = session(&store, cx, &["Un.", "Deux.", "Trois.", "Quatre."]).await;
        cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(&id, Draft::text(DRAFT), cx)));
        mock.clear_calls();
        Self { store, mock, named, id }
    }

    async fn run(&self, cx: &mut TestAppContext, f: impl FnOnce(&mut AgentsStore, &str, &mut gpui_kit::Context<AgentsStore>) -> Task<()>) {
        let id = self.id.clone();
        let task = act(&self.store, cx, |s, cx| f(s, &id, cx));
        self.wait(cx);
        task.await;
        self.wait(cx);
    }

    /// Les relectures d'un effet en cours attendent plusieurs secondes.
    fn wait(&self, cx: &mut TestAppContext) {
        settle(&self.store, cx);
        for _ in 0..10 {
            cx.executor().advance_clock(std::time::Duration::from_secs(1));
            settle(&self.store, cx);
        }
    }

    async fn open(&self, cx: &mut TestAppContext, turn: i64) {
        self.run(cx, |s, id, cx| s.open_rewind(id, turn, cx)).await;
    }

    async fn confirm(&self, cx: &mut TestAppContext) {
        self.run(cx, |s, id, cx| s.confirm_rewind(id, cx)).await;
    }

    fn phase(&self, cx: &mut TestAppContext) -> Option<RewindPhase> {
        read(&self.store, cx, |s| s.rewind(&self.id).map(|state| state.phase.clone()))
    }

    fn outcome(&self, cx: &mut TestAppContext) -> Option<RewindOutcome> {
        read(&self.store, cx, |s| s.rewind(&self.id).and_then(|state| state.outcome.clone()))
    }

    fn undone(&self, cx: &mut TestAppContext) -> (Vec<i64>, Option<RewindStop>) {
        match self.outcome(cx) {
            Some(RewindOutcome::Undone { receipts, stop, .. }) => (receipts.iter().map(|r| r.turn).collect(), stop),
            other => panic!("{other:?}"),
        }
    }

    fn messages(&self, cx: &mut TestAppContext) -> Vec<String> {
        read(&self.store, cx, |s| crate::store::history::message_order(&s.logs[&self.id].entries).into_iter().map(|(_, text)| text).collect())
    }

    fn draft(&self, cx: &mut TestAppContext) -> String {
        cx.update(|cx| DraftsStore::global(cx).read(cx).draft(&self.id).text)
    }

    fn sent(&self, method: &str, field: &str) -> Vec<Value> {
        self.mock.calls_to(method).into_iter().map(|params| params[field].clone()).collect()
    }

    /// Les demandes notées dans le profil, en attente de confirmation.
    fn noted(&self, cx: &mut TestAppContext) -> Value {
        let key = read(&self.store, cx, |s| format!("inser.agents.rewind.{}", s.draft_profile()));
        cx.update(|cx| storage(cx).get_json(&key))
    }
}

/// Critère 1 : lire d'abord, choisir, puis annuler en disant toujours ce que deviennent les
/// fichiers. Le texte revient en tête du champ, sans effacer le brouillon.
#[gpui_kit::test]
async fn le_dernier_message_s_annule_apres_un_choix_sur_les_fichiers(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.set_files(4, &["src/a.rs", "b.txt"]);
    b.open(cx, 4).await;
    assert_eq!(b.phase(cx), Some(RewindPhase::Choosing));
    assert_eq!(b.sent(HISTORY_METHOD, "preview"), [json!(true)]);
    read(&b.store, cx, |s| {
        let state = s.rewind(&b.id).unwrap();
        assert_eq!((state.files, state.route), (TurnFiles::Keep, RewindRoute::Here), "rien n'est réécrit sans choix");
        let files: Vec<_> = state.undo_preview().unwrap().files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(files, ["src/a.rs", "b.txt"]);
        assert!(!s.turn_edit_busy(&b.id), "un panneau ouvert ne retient pas la file");
    });
    assert!(b.named.effects().is_empty() && b.mock.calls_to(UNDO_METHOD).is_empty());

    act(&b.store, cx, |s, cx| s.choose_rewind_files(&b.id, TurnFiles::Restore, cx));
    b.confirm(cx).await;
    assert_eq!(b.named.effects(), ["undo 4"]);
    let [call] = &b.mock.calls_to(UNDO_METHOD)[..] else { panic!() };
    assert_eq!((&call["expectedTurn"], &call["files"]), (&json!(4), &json!("restore")));
    assert!(call["idempotencyKey"].as_str().is_some_and(|key| key.len() > 20));
    let Some(RewindOutcome::Undone { receipts, stop: None, .. }) = b.outcome(cx) else { panic!() };
    assert_eq!((receipts[0].files, receipts[0].changed_files.len()), (TurnFilesEffect::Restored, 2));
    assert_eq!(b.messages(cx), ["Un.", "Deux.", "Trois."]);
    assert_eq!(b.draft(cx), format!("Quatre.\n\n{DRAFT}"));
    assert_eq!(b.noted(cx), json!([]), "réglée, la demande n'est plus notée");
}

/// Critère 1, l'autre choix : garder part aussi explicitement.
#[gpui_kit::test]
async fn garder_les_fichiers_se_dit_aussi(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.open(cx, 4).await;
    b.confirm(cx).await;
    assert_eq!(b.sent(UNDO_METHOD, "files"), [json!("keep")]);
    // Fermer le panneau sans choisir ne demande rien.
    b.open(cx, 3).await;
    assert!(act(&b.store, cx, |s, cx| s.close_rewind(&b.id, cx)));
    assert_eq!(b.named.effects(), ["undo 4"]);
    assert_eq!(b.messages(cx).len(), 3);
}

/// Critère 2 : remettre le message tant que l'hôte le garde, y compris après un redémarrage
/// d'Inser ; un nouveau message l'écarte.
#[gpui_kit::test]
async fn un_message_annule_se_remet_tant_que_rien_ne_suit(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.open(cx, 4).await;
    b.confirm(cx).await;
    let redo = |s: &AgentsStore| s.rewind(&b.id).and_then(|state| state.redo().map(|redo| redo.turn));
    assert_eq!(read(&b.store, cx, redo), Some(4));
    b.run(cx, |s, id, cx| s.redo_rewind(id, TurnFiles::Keep, cx)).await;
    assert_eq!(b.sent(REDO_METHOD, "files"), [json!("keep")]);
    assert_eq!(b.messages(cx), ["Un.", "Deux.", "Trois.", "Quatre."]);
    assert_eq!(b.draft(cx), DRAFT, "le texte remis dans le fil quitte le champ");
    assert_eq!(read(&b.store, cx, redo), None);

    // Annulé, puis Inser oublie tout : le fil relu dit qu'un message peut encore revenir.
    b.open(cx, 4).await;
    b.confirm(cx).await;
    act(&b.store, cx, |s, cx| s.close_rewind(&b.id, cx));
    b.run(cx, |s, id, cx| s.load_transcript(id, true, cx)).await;
    assert_eq!(read(&b.store, cx, redo), Some(4));

    let sent = act(&b.store, cx, |s, cx| s.send(&b.id, "Autre suite.".into(), None, None, cx));
    b.wait(cx);
    assert!(sent.await);
    b.wait(cx);
    assert_eq!(read(&b.store, cx, redo), None);
    assert_eq!(b.phase(cx), None);
}

#[gpui_kit::test]
async fn retablir_ne_retire_pas_un_texte_deja_present_dans_le_brouillon(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    let original = format!("Quatre.\n\n{DRAFT}");
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(&b.id, Draft::text(&original), cx)));
    b.open(cx, 4).await;
    b.confirm(cx).await;
    assert_eq!(b.draft(cx), original);
    b.run(cx, |s, id, cx| s.redo_rewind(id, TurnFiles::Keep, cx)).await;
    assert_eq!(b.draft(cx), original);
}

#[gpui_kit::test]
async fn une_seconde_annulation_garde_le_texte_retape_apres_effacement(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.open(cx, 4).await;
    b.confirm(cx).await;
    cx.update(|cx| DraftsStore::global(cx).update(cx, |drafts, cx| {
        drafts.set_draft(&b.id, Draft::text(""), cx);
        drafts.set_draft(&b.id, Draft::text("Quatre.\n\nMon nouveau brouillon."), cx);
    }));
    b.open(cx, 3).await;
    b.confirm(cx).await;
    assert_eq!(b.draft(cx), "Trois.\n\nQuatre.\n\nMon nouveau brouillon.");
    b.run(cx, |s, id, cx| s.redo_rewind(id, TurnFiles::Keep, cx)).await;
    assert_eq!(b.draft(cx), "Quatre.\n\nMon nouveau brouillon.");
}

#[gpui_kit::test]
async fn le_brouillon_retrouve_les_consignes_une_seule_fois_apres_relance(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.guide(&b.mock, &b.id, 4, "Plus court.");
    b.named.guide(&b.mock, &b.id, 4, "Et en français.");
    b.run(cx, |s, id, cx| s.load_transcript(id, true, cx)).await;
    b.open(cx, 4).await;
    b.confirm(cx).await;
    for _ in 0..2 {
        act(&b.store, cx, |s, cx| s.close_rewind(&b.id, cx));
        cx.update(|cx| DraftsStore::global(cx).update(cx, |drafts, cx| {
            drafts.reset(cx);
            drafts.load(cx);
        }));
        b.run(cx, |s, id, cx| s.load_transcript(id, true, cx)).await;
        act(&b.store, cx, |s, cx| s.add_rewind_guides(&b.id, cx));
        assert_eq!(b.draft(cx), format!("Quatre.\n\nPlus court.\n\nEt en français.\n\n{DRAFT}"));
    }
    b.run(cx, |s, id, cx| s.redo_rewind(id, TurnFiles::Keep, cx)).await;
    assert_eq!(b.draft(cx), DRAFT);
}

/// Critère 3, première voie : un par un depuis le dernier, jusqu'au message choisi.
#[gpui_kit::test]
async fn revenir_plus_loin_annule_un_par_un(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.open(cx, 2).await;
    assert_eq!(read(&b.store, cx, |s| s.rewind(&b.id).unwrap().turns_to_undo()), [4, 3, 2]);
    b.confirm(cx).await;
    assert_eq!(b.named.effects(), ["undo 4", "undo 3", "undo 2"]);
    assert_eq!(b.undone(cx), (vec![4, 3, 2], None));
    assert_eq!(b.messages(cx), ["Un."]);
    assert_eq!(b.draft(cx), format!("Deux.\n\n{DRAFT}"), "le message choisi, pas ceux d'après");
    let keys: std::collections::HashSet<String> = b.sent(UNDO_METHOD, "idempotencyKey").iter().map(Value::to_string).collect();
    assert_eq!(keys.len(), 3, "une clé par tour");
}

/// Un tour guidé deux fois reste un seul tour : il part entier, sous une seule demande. Son texte
/// revient, les consignes se lisent encore, et s'ajoutent sur demande.
#[gpui_kit::test]
async fn les_consignes_d_un_tour_partent_avec_lui_sans_se_perdre(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.guide(&b.mock, &b.id, 4, "Plus court.");
    b.named.guide(&b.mock, &b.id, 4, "Et en français.");
    b.run(cx, |s, id, cx| s.load_transcript(id, true, cx)).await;
    assert_eq!(b.messages(cx).len(), 6);
    b.open(cx, 3).await;
    read(&b.store, cx, |s| {
        let state = s.rewind(&b.id).unwrap();
        assert_eq!(state.turns_to_undo(), [4, 3], "deux tours, pas quatre");
        let target = state.target.as_ref().unwrap();
        assert_eq!((target.guides.len(), target.later_guides), (0, 2));
    });

    b.open(cx, 4).await;
    let target = read(&b.store, cx, |s| s.rewind(&b.id).unwrap().target.clone().unwrap());
    assert_eq!((target.text.as_str(), target.guides.as_slice()), ("Quatre.", &["Plus court.".to_string(), "Et en français.".to_string()][..]));
    b.confirm(cx).await;
    assert_eq!(b.named.effects(), ["undo 4"]);
    assert_eq!(b.messages(cx), ["Un.", "Deux.", "Trois."]);
    assert_eq!(b.draft(cx), format!("Quatre.\n\n{DRAFT}"), "le texte du message de départ");
    let guides = |cx: &mut TestAppContext| match b.outcome(cx) {
        Some(RewindOutcome::Undone { guides, .. }) => guides,
        other => panic!("{other:?}"),
    };
    assert_eq!(guides(cx), ["Plus court.", "Et en français."]);
    act(&b.store, cx, |s, cx| s.add_rewind_guides(&b.id, cx));
    assert_eq!(b.draft(cx), format!("Quatre.\n\nPlus court.\n\nEt en français.\n\n{DRAFT}"));
    assert!(guides(cx).is_empty());

    // Remis, le tour revient avec ses consignes ; le champ les rend.
    b.run(cx, |s, id, cx| s.redo_rewind(id, TurnFiles::Keep, cx)).await;
    assert_eq!(b.messages(cx).len(), 6);
    assert_eq!(b.draft(cx), DRAFT);

    // Depuis une nouvelle session : ses consignes restent dans la première, et se rendent aussi.
    b.open(cx, 4).await;
    act(&b.store, cx, |s, cx| s.choose_rewind_route(&b.id, RewindRoute::Apart, cx));
    b.confirm(cx).await;
    assert_eq!(b.sent(FORK_METHOD, "anchorTurn"), [json!(3)]);
    let fork = b.sent(FORK_METHOD, "forkId")[0].as_str().unwrap().to_string();
    act(&b.store, cx, |s, cx| s.add_rewind_guides(&fork, cx));
    assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(&fork).text), "Quatre.\n\nPlus court.\n\nEt en français.");
    assert_eq!(b.messages(cx).len(), 6);
}

/// Critère 3 : le premier refus arrête la suite ; ce qui est annulé le reste, et se dit.
#[gpui_kit::test]
async fn le_retour_s_arrete_au_premier_refus(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.set_files(4, &["d.txt"]);
    b.named.set_unrestorable(3, json!({"code": "files_changed", "reason": "host", "top": 3, "paths": ["c.txt"]}));
    b.open(cx, 1).await;
    act(&b.store, cx, |s, cx| s.choose_rewind_files(&b.id, TurnFiles::Restore, cx));
    b.confirm(cx).await;
    assert_eq!(b.named.effects(), ["undo 4"]);
    assert_eq!(b.mock.calls_to(UNDO_METHOD).len(), 2, "rien après le refus");
    let (undone, stop) = b.undone(cx);
    assert_eq!(undone, [4]);
    let Some(RewindStop::Refused(refused)) = stop else { panic!("{stop:?}") };
    assert_eq!((refused.code, refused.paths), (TurnHistoryRefusal::FilesChanged, Some(vec!["c.txt".into()])));
    assert_eq!(b.draft(cx), format!("Quatre.\n\n{DRAFT}"));
    // La suite reprend du message suivant, sur un nouveau choix.
    b.open(cx, 3).await;
    assert!(!read(&b.store, cx, |s| s.rewind(&b.id).unwrap().can_restore()));
    act(&b.store, cx, |s, cx| s.choose_rewind_files(&b.id, TurnFiles::Restore, cx));
    assert_eq!(read(&b.store, cx, |s| s.rewind(&b.id).unwrap().files), TurnFiles::Keep, "un choix fermé ne se prend pas");
}

fn reply(s: &AgentsStore, id: &str, turn: i64) -> AssistantRow {
    let rows = build_rows(s.entries_of(id), false);
    rows.into_iter().rev().find_map(|row| match row {
        Row::Assistant(row) if s.response_turn(id, &row) == Some(turn) => Some(row),
        _ => None,
    }).unwrap_or_else(|| panic!("aucune réponse finale du tour {turn}"))
}

#[gpui_kit::test]
async fn dev_ins_189_ancre_inclusive_sans_recopier_de_message_meme_si_le_recu_est_perdu(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.set_untracked(&["notes.txt"], &[]);
    let answer = read(&b.store, cx, |s| reply(s, &b.id, 2));
    b.run(cx, |s, id, cx| s.open_response_fork(id, &answer, cx)).await;
    act(&b.store, cx, |s, cx| {
        s.choose_rewind_route(&b.id, RewindRoute::Here, cx);
        s.toggle_rewind_untracked(&b.id, "notes.txt", cx);
        let state = s.rewind(&b.id).unwrap();
        assert_eq!((state.route, state.anchor()), (RewindRoute::Apart, Some(2)));
        assert!(state.turns_to_undo().is_empty());
        assert_eq!(state.target.as_ref().unwrap().text, answer.text);
    });
    b.named.next([NamedReply::LostAfter]);
    b.named.set_unreadable(true);
    b.confirm(cx).await;
    assert!(matches!(b.phase(cx), Some(RewindPhase::Unconfirmed { .. })));
    assert_eq!(b.noted(cx)[0]["call"]["text"], "");
    let calls = b.mock.calls_to(FORK_METHOD);
    let [call] = &calls[..] else { panic!("{calls:?}") };
    assert_eq!(call["anchorTurn"], 2);
    assert_eq!(call["untracked"], json!(["notes.txt"]));
    assert!(call.get("text").is_none());
    let fork = call["forkId"].as_str().unwrap();
    cx.update(|cx| DraftsStore::global(cx).update(cx, |d, cx| d.set_draft(fork, Draft::text("Mon nouveau texte."), cx)));
    b.named.set_unreadable(false);
    b.run(cx, |s, id, cx| s.check_rewind(id, cx)).await;
    assert_eq!(b.named.effects(), ["fork 2"]);
    assert_eq!(b.noted(cx), json!([]));
    assert!(matches!(b.outcome(cx), Some(RewindOutcome::Branched { after_response: true, target: 2, .. })));
    assert_eq!(b.draft(cx), DRAFT);
    assert_eq!(b.messages(cx), ["Un.", "Deux.", "Trois.", "Quatre."]);
    assert!(b.mock.calls_to("harness_send").is_empty() && b.mock.calls_to("harness_resume").is_empty());
    assert!(b.mock.calls_to(TURN_ATTACHMENTS_METHOD).is_empty());
    cx.update(|cx| {
        let drafts = DraftsStore::global(cx);
        assert_eq!(drafts.read(cx).draft(fork).text, "Mon nouveau texte.");
        assert!(drafts.read(cx).returned_message(fork).is_none());
    });
}

#[gpui_kit::test]
async fn dev_ins_189_ignorer_les_reponses_perimees_et_les_tours_annules(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    let answer = read(&b.store, cx, |s| reply(s, &b.id, 4));
    for changed in [
        AssistantRow { id: format!("kept:origine:{}", answer.id), ..answer.clone() },
        AssistantRow { id: format!("{}:partial", answer.id), ..answer.clone() },
        AssistantRow { ts: answer.ts + 1, ..answer.clone() },
        AssistantRow { progress: true, ..answer.clone() },
        AssistantRow { text: "Réponse modifiée".into(), ..answer.clone() },
    ] {
        b.run(cx, |s, id, cx| s.open_response_fork(id, &changed, cx)).await;
    }
    assert!(b.mock.calls_to(HISTORY_METHOD).is_empty());
    b.run(cx, |s, id, cx| s.open_response_fork(id, &answer, cx)).await;
    let revision = read(&b.store, cx, |s| s.transcript_revision(&b.id));
    act(&b.store, cx, |s, _| s.rt.transcript_revisions.insert(b.id.clone(), revision + 1));
    b.confirm(cx).await;
    assert!(matches!(b.outcome(cx), Some(RewindOutcome::Nothing(_))));
    act(&b.store, cx, |s, _| s.rt.transcript_revisions.insert(b.id.clone(), revision));
    b.open(cx, 4).await;
    b.confirm(cx).await;
    assert_eq!(b.messages(cx), ["Un.", "Deux.", "Trois."]);
    assert_eq!(read(&b.store, cx, |s| s.response_turn(&b.id, &answer)), None);
    b.run(cx, |s, id, cx| s.open_response_fork(id, &answer, cx)).await;
    assert!(b.mock.calls_to(FORK_METHOD).is_empty());
    assert_eq!(b.named.effects(), ["undo 4"]);
}

#[gpui_kit::test]
async fn dev_ins_189_seul_le_dernier_texte_du_tour_parmi_les_outils_peut_servir_de_point(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    let id = &b.id;
    let selected = act(&b.store, cx, |s, _| {
        let log = s.logs.get_mut(id).unwrap();
        let mut tail = log.entries.last().unwrap().clone();
        tail.seq += 1;
        tail.role = Role::Assistant;
        tail.message = None;
        tail.turn = Some(4);
        tail.content = vec![
            Block::ToolUse { id: "outil".into(), name: "outil".into(), input: Value::Null, executor: Executor::Engine },
            Block::text("Suivi."), Block::text("Dernière réponse."),
        ];
        let mut row = AssistantRow {
            id: format!("{}:1", tail.seq), ts: tail.ts_ms, text: "Suivi.".into(), progress: false, shown: vec![],
        };
        log.entries.push(tail.clone());
        tail.seq += 1;
        tail.role = Role::Tool;
        tail.content = vec![Block::ToolResult {
            tool_use_id: "outil".into(), status: "ok".into(), output: Some("Dernière réponse.".into()), error: None, images: None,
        }];
        log.entries.push(tail.clone());
        assert_eq!(s.response_turn(id, &row), None);
        row.id = format!("{}:2", tail.seq - 1);
        row.text = "Dernière réponse.".into();
        assert_eq!(s.response_turn(id, &row), Some(4));
        row
    });
    b.run(cx, |s, id, cx| s.open_response_fork(id, &selected, cx)).await;
    act(&b.store, cx, |s, _| {
        let entries = &mut s.logs.get_mut(id).unwrap().entries;
        let tail = entries.last_mut().unwrap();
        tail.role = Role::Assistant;
        tail.content = vec![Block::text("Dernière réponse.")];
        assert_eq!(s.response_turn(id, &selected), None, "même texte, entrée différente");
    });
    b.confirm(cx).await;
    assert!(matches!(b.outcome(cx), Some(RewindOutcome::Nothing(_))));
    assert!(b.mock.calls_to(FORK_METHOD).is_empty());
}

#[gpui_kit::test]
async fn dev_ins_189_respecter_le_refus_du_dossier_et_la_disparition_de_la_copie(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    let answer = read(&b.store, cx, |s| reply(s, &b.id, 4));
    b.named.set_no_variant(Some(json!({"code": "no_commit", "reason": "host"})));
    b.run(cx, |s, id, cx| s.open_response_fork(id, &answer, cx)).await;
    assert!(matches!(b.outcome(cx), Some(RewindOutcome::Nothing(RewindStop::NoVariant(_)))));
    b.confirm(cx).await;
    assert!(b.mock.calls_to(FORK_METHOD).is_empty());
    b.named.set_no_variant(Some(json!({"code": "source_missing", "reason": "host"})));
    b.run(cx, |s, id, cx| s.open_response_fork(id, &answer, cx)).await;
    act(&b.store, cx, |s, cx| s.choose_rewind_files(&b.id, TurnFiles::Keep, cx));
    assert_eq!(read(&b.store, cx, |s| s.rewind(&b.id).unwrap().files), TurnFiles::Restore);
    b.confirm(cx).await;
    assert_eq!(b.sent(FORK_METHOD, "files"), [json!("fromPoint")]);
    assert_eq!(b.named.effects(), ["fork 4"]);
}

/// Critère 3, seconde voie : une nouvelle session s'ouvre, celle-ci ne change pas.
#[gpui_kit::test]
async fn repartir_d_un_message_ouvre_une_nouvelle_session(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.set_untracked(&["notes.txt", "brouillon.md"], &["brouillon.md"]);
    b.open(cx, 3).await;
    act(&b.store, cx, |s, cx| {
        s.choose_rewind_route(&b.id, RewindRoute::Apart, cx);
        s.toggle_rewind_untracked(&b.id, "notes.txt", cx);
        s.toggle_rewind_untracked(&b.id, "inconnu.txt", cx);
    });
    let before = b.messages(cx);
    b.confirm(cx).await;
    let [call] = &b.mock.calls_to(FORK_METHOD)[..] else { panic!() };
    assert_eq!((&call["anchorTurn"], &call["files"], &call["untracked"]), (&json!(2), &json!("keep"), &json!(["notes.txt"])));
    assert!(b.mock.calls_to(UNDO_METHOD).is_empty());
    let fork = call["forkId"].as_str().unwrap().to_string();

    assert_eq!((b.messages(cx), b.draft(cx)), (before, DRAFT.to_string()), "la source est intacte");
    assert_eq!(b.phase(cx), None);
    read(&b.store, cx, |s| {
        assert_eq!(s.shown_panes(), std::slice::from_ref(&fork), "elle s'ouvre");
        assert_eq!(s.tasks[&fork].repo, format!("/projet.worktrees/kernel-{fork}"));
        assert_eq!(s.tasks[&fork].state, TaskState::Closed);
        assert!(s.title_of(&fork).contains("from message 3"), "{}", s.title_of(&fork));
        let Some(RewindOutcome::Branched { source, target, left_out, .. }) = s.rewind(&fork).and_then(|state| state.outcome.clone()) else { panic!() };
        assert_eq!((source, target, left_out), (b.id.clone(), 3, vec!["brouillon.md".to_string()]));
    });
    assert_eq!(cx.update(|cx| DraftsStore::global(cx).read(cx).draft(&fork).text), "Trois.");
}

/// Les messages gardés se lisent dans la session d'origine, d'elle-même et après un redémarrage.
/// Un message qu'elle annule ensuite, ou sa suppression, se dit.
#[gpui_kit::test]
async fn les_messages_gardes_viennent_de_la_session_d_origine(cx: &mut TestAppContext) {
    use crate::thread::lineage::{Kept, kept_entries};
    let b = Bench::new(cx).await;
    b.open(cx, 3).await;
    act(&b.store, cx, |s, cx| s.choose_rewind_route(&b.id, RewindRoute::Apart, cx));
    b.confirm(cx).await;
    let fork = b.sent(FORK_METHOD, "forkId")[0].as_str().unwrap().to_string();
    // Un lancement neuf : seul le fil de la nouvelle session est demandé.
    act(&b.store, cx, |s, _| s.logs.clear());
    assert!(read(&b.store, cx, |s| s.origins(&fork).is_empty()));
    b.run(cx, |s, _, cx| s.load_transcript(&fork, false, cx)).await;
    let kept = |cx: &mut TestAppContext| read(&b.store, cx, |s| {
        let links = s.origins(&fork);
        let [link] = &links[..] else { panic!("{links:?}") };
        let texts: Vec<String> = crate::store::history::message_order(&kept_entries(s.entries_of(&b.id), &link.origin)).into_iter().map(|(_, text)| text).collect();
        (link.kept, link.origin.fork.chosen, texts)
    });
    assert_eq!(kept(cx), (Kept::Read { missing: false }, Some(3), vec!["Un.".into(), "Deux.".into()]));

    // La session d'origine continue de vivre : ce qui y change ensuite ne s'ajoute pas ici.
    for turn in [4, 3] {
        b.open(cx, turn).await;
        b.confirm(cx).await;
    }
    assert_eq!(kept(cx).0, Kept::Read { missing: false });
    b.open(cx, 2).await;
    b.confirm(cx).await;
    assert_eq!(kept(cx), (Kept::Read { missing: true }, Some(3), vec!["Un.".into()]));

    act(&b.store, cx, |s, _| {
        s.tasks.shift_remove(&b.id);
        s.logs.remove(&b.id);
    });
    assert_eq!(kept(cx), (Kept::Gone, Some(3), vec![]));
    assert_eq!(read(&b.store, cx, |s| s.title_known(&b.id)), None, "jamais son identifiant");
}

/// Après « annuler 4 puis 3 », le 3 revient, puis le 4 : le panneau peut l'annoncer.
#[gpui_kit::test]
async fn deux_messages_annules_reviennent_l_un_apres_l_autre(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    for turn in [4, 3] {
        b.open(cx, turn).await;
        b.confirm(cx).await;
    }
    let next = |s: &AgentsStore| (s.rewind(&b.id).and_then(|state| state.redo().map(|redo| redo.turn)), s.redo_queue(&b.id));
    assert_eq!(read(&b.store, cx, next), (Some(3), vec![4]));
    b.run(cx, |s, id, cx| s.redo_rewind(id, TurnFiles::Keep, cx)).await;
    assert_eq!(read(&b.store, cx, next), (Some(4), vec![]));
    // Après une relance entre les deux rétablissements, la dernière notice dit « 3 rétabli ».
    // Le 4 reste à proposer, sans rejouer le 3.
    act(&b.store, cx, |s, cx| s.close_rewind(&b.id, cx));
    b.run(cx, |s, id, cx| s.load_transcript(id, true, cx)).await;
    assert_eq!(read(&b.store, cx, next), (Some(4), vec![]));
    b.run(cx, |s, id, cx| s.redo_rewind(id, TurnFiles::Keep, cx)).await;
    assert_eq!(read(&b.store, cx, next), (None, vec![]));
    assert_eq!(b.messages(cx), ["Un.", "Deux.", "Trois.", "Quatre."]);
}

/// Critère 3 : sans dépôt utilisable, la seconde voie reste fermée ; depuis le premier message,
/// rien n'est gardé ; les fichiers d'avant viennent du point.
#[gpui_kit::test]
async fn la_nouvelle_session_suit_ce_que_l_hote_permet(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.named.set_no_variant(Some(json!({"code": "no_repository", "reason": "host"})));
    b.open(cx, 1).await;
    act(&b.store, cx, |s, cx| s.choose_rewind_route(&b.id, RewindRoute::Apart, cx));
    assert_eq!(read(&b.store, cx, |s| s.rewind(&b.id).unwrap().route), RewindRoute::Here);

    // Le dossier de la session a disparu : seuls les fichiers du point restent.
    b.named.set_no_variant(Some(json!({"code": "source_missing", "reason": "host"})));
    b.open(cx, 1).await;
    act(&b.store, cx, |s, cx| s.choose_rewind_route(&b.id, RewindRoute::Apart, cx));
    assert_eq!(read(&b.store, cx, |s| s.rewind(&b.id).unwrap().files), TurnFiles::Restore);
    b.confirm(cx).await;
    let [call] = &b.mock.calls_to(FORK_METHOD)[..] else { panic!() };
    assert_eq!((&call["anchorTurn"], &call["files"], call.get("untracked")), (&json!(0), &json!("fromPoint"), None));

    // Refusée par l'hôte : rien n'est créé, et le motif reste lisible dans la source.
    b.named.set_no_variant(None);
    b.named.next([NamedReply::Refused(json!({"code": "no_commit", "reason": "host"}))]);
    b.open(cx, 2).await;
    act(&b.store, cx, |s, cx| s.choose_rewind_route(&b.id, RewindRoute::Apart, cx));
    let known = read(&b.store, cx, |s| s.tasks.len());
    b.confirm(cx).await;
    assert!(matches!(b.outcome(cx), Some(RewindOutcome::Nothing(RewindStop::NoVariant(r))) if r.code == VariantRefusal::NoCommit));
    assert_eq!(read(&b.store, cx, |s| s.tasks.len()), known);
}

/// Critère 4 : un refus ne change rien, et garde son motif et ses chemins.
#[gpui_kit::test]
async fn un_refus_ne_change_rien(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    for code in ["turn_running", "top_changed", "files_protected", "checkpoint_missing", "engine_not_stopped", "busy", "later"] {
        b.named.next([NamedReply::Refused(json!({"code": code, "reason": "host", "paths": ["x"]}))]);
        b.open(cx, 4).await;
        b.confirm(cx).await;
        let Some(RewindOutcome::Nothing(RewindStop::Refused(refused))) = b.outcome(cx) else { panic!("{code}") };
        assert_eq!(refused.reason, "host");
        assert_eq!(refused.code == TurnHistoryRefusal::Other, code == "later");
    }
    assert!(b.named.effects().is_empty());
    assert_eq!((b.messages(cx).len(), b.draft(cx)), (4, DRAFT.to_string()));
    assert!(!read(&b.store, cx, |s| s.turn_edit_busy(&b.id)));
}

/// Critère 6 : réponse perdue après l'effet, avant l'effet, ou pendant. Le reçu se relit avec la
/// même clé ; il n'y a jamais deux effets.
#[gpui_kit::test]
async fn une_reponse_perdue_se_relit_sous_la_meme_cle(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    // L'effet a eu lieu : un seul appel, un reçu relu.
    b.named.next([NamedReply::LostAfter]);
    b.open(cx, 4).await;
    b.mock.clear_calls();
    b.confirm(cx).await;
    assert_eq!(b.named.effects(), ["undo 4"]);
    let keys = b.sent(UNDO_METHOD, "idempotencyKey");
    assert_eq!(keys.len(), 1);
    assert!(b.sent(HISTORY_METHOD, "idempotencyKey").contains(&keys[0]));
    assert_eq!(b.undone(cx), (vec![4], None));

    // Rien n'a eu lieu : dit, sans nouvel essai.
    b.named.next([NamedReply::LostBefore]);
    b.open(cx, 3).await;
    b.mock.clear_calls();
    b.confirm(cx).await;
    assert_eq!(b.mock.calls_to(UNDO_METHOD).len(), 1);
    assert!(matches!(b.outcome(cx), Some(RewindOutcome::Nothing(RewindStop::Failed(_)))));
    assert_eq!(b.named.effects(), ["undo 4"]);

    // Coupé dans l'hôte : le même appel, sous la même clé, le termine.
    b.named.next([NamedReply::Cut]);
    b.open(cx, 3).await;
    b.mock.clear_calls();
    b.confirm(cx).await;
    let keys = b.sent(UNDO_METHOD, "idempotencyKey");
    assert_eq!((keys.len(), &keys[0]), (2, &keys[1]));
    assert_eq!(b.named.effects(), ["undo 4", "undo 3"]);
    assert_eq!(b.undone(cx), (vec![3], None));
}

/// Critère 6 : tant que le reçu est illisible, la session attend, un second geste est refusé, et
/// « Vérifier » relit sans rien redemander. Un message mis en file part ensuite.
#[gpui_kit::test]
async fn sans_recu_lisible_la_session_attend(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.open(cx, 4).await;
    b.named.next([NamedReply::LostAfter]);
    b.named.set_unreadable(true);
    b.confirm(cx).await;
    assert!(matches!(b.phase(cx), Some(RewindPhase::Unconfirmed { .. })));
    assert!(read(&b.store, cx, |s| s.turn_edit_busy(&b.id)));
    assert_eq!(b.noted(cx).as_array().map(Vec::len), Some(1));
    assert!(!act(&b.store, cx, |s, cx| s.close_rewind(&b.id, cx)));
    b.open(cx, 3).await;
    let message = ComposedMessage { text: "Ensuite.".into(), files: vec![], mode: None, choice: TurnChoice::default() };
    assert!(act(&b.store, cx, |s, cx| s.queue_message(&b.id, message, cx)));
    b.wait(cx);
    assert!(b.mock.calls_to("harness_send").is_empty(), "rien ne part vers une conversation inconnue");

    b.named.set_unreadable(false);
    b.run(cx, |s, id, cx| s.check_rewind(id, cx)).await;
    assert_eq!(b.named.effects(), ["undo 4"]);
    assert_eq!(b.mock.calls_to(UNDO_METHOD).len(), 1);
    assert_eq!(b.noted(cx), json!([]));
    assert_eq!(b.mock.calls_to("harness_send").len(), 1);
    assert_eq!(b.messages(cx), ["Un.", "Deux.", "Trois.", "Ensuite."]);
}

/// Critère 6 : Inser fermé pendant l'effet. Au lancement suivant, la clé notée rend le reçu ; la
/// suite du retour n'est pas reprise seule.
#[gpui_kit::test]
async fn un_redemarrage_relit_la_demande_notee(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.open(cx, 2).await;
    b.named.next([NamedReply::LostAfter]);
    b.named.set_unreadable(true);
    b.confirm(cx).await;
    let kept = cx.update(|cx| storage(cx));

    // Un store neuf sur le même profil et le même harness.
    let store = cx.update(|cx| {
        let store = gpui_kit::AppContext::new(cx, |_| {
            let mut s = AgentsStore::empty();
            s.link_retry_ms = 0;
            s.liveness_ms = None;
            s
        });
        AgentsStore::set_global(cx, store.clone());
        crate::persist::set_storage(cx, kept);
        store
    });
    b.named.set_unreadable(false);
    connect(&store, cx).await;
    let b = Bench { store, ..b };
    b.wait(cx);
    assert_eq!(b.named.effects(), ["undo 4"], "les messages 3 et 2 attendent un nouveau choix");
    assert_eq!(b.undone(cx), (vec![4], Some(RewindStop::Interrupted)));
    assert_eq!(b.noted(cx), json!([]));
    assert!(b.draft(cx).starts_with("Quatre."));
}

/// Critère 6 : une nouvelle session dont la réponse se perd n'est créée qu'une fois.
#[gpui_kit::test]
async fn une_nouvelle_session_perdue_est_retrouvee(cx: &mut TestAppContext) {
    for reply in [NamedReply::LostAfter, NamedReply::Cut] {
        let b = Bench::new(cx).await;
        b.named.next([reply.clone()]);
        b.open(cx, 3).await;
        act(&b.store, cx, |s, cx| s.choose_rewind_route(&b.id, RewindRoute::Apart, cx));
        b.confirm(cx).await;
        assert_eq!(b.named.effects(), ["fork 2"], "{reply:?}");
        let ids: std::collections::HashSet<String> = b.sent(FORK_METHOD, "variantId").iter().chain(&b.sent(FORK_METHOD, "forkId")).map(Value::to_string).collect();
        assert_eq!(ids.len(), 2, "toujours la même demande");
    }
}

/// Sans écriture possible, rien ne part : une réponse perdue serait sans reçu.
#[gpui_kit::test]
async fn sans_note_durable_rien_ne_part(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    b.open(cx, 4).await;
    cx.update(|cx| storage(cx).set_failing(Some("disque plein")));
    b.confirm(cx).await;
    cx.update(|cx| storage(cx).set_failing(None));
    assert!(b.mock.calls_to(UNDO_METHOD).is_empty());
    assert!(matches!(b.outcome(cx), Some(RewindOutcome::Nothing(RewindStop::Failed(reason))) if reason.contains("disque plein")));

    // Le disque se remplit en cours de route : ce qui est annulé se dit, avec son texte.
    b.open(cx, 2).await;
    let disk = cx.update(|cx| storage(cx));
    b.named.after_effect({
        let disk = disk.clone();
        move || disk.set_failing(Some("disque plein"))
    });
    b.confirm(cx).await;
    disk.set_failing(None);
    assert_eq!(b.named.effects(), ["undo 4"]);
    let (undone, stop) = b.undone(cx);
    assert_eq!(undone, [4]);
    assert!(matches!(stop, Some(RewindStop::Failed(reason)) if reason.contains("disque plein")));
    assert_eq!((b.phase(cx), b.draft(cx)), (Some(RewindPhase::Settled), format!("Quatre.\n\n{DRAFT}")));
    assert!(!read(&b.store, cx, |s| s.turn_edit_busy(&b.id)));
}

/// Critère 7 : sans l'annonce, l'interface précédente reste telle quelle, sous le Kernel épinglé
/// comme sous Bash, même si l'un d'eux se mettait à la déclarer à tort.
#[gpui_kit::test]
async fn sans_l_annonce_rien_ne_change(cx: &mut TestAppContext) {
    let store = fresh(cx);
    let mock = mock(cx);
    mock.set_turn_edit(Some(crate::harness::mock::MockTurnEdit { exclusive: false, ..Default::default() }));
    connect(&store, cx).await;
    let id = session(&store, cx, &["Un.", "Deux."]).await;
    act(&store, cx, |s, cx| s.open_rewind(&id, 2, cx)).detach();
    settle(&store, cx);
    assert!(read(&store, cx, |s| !s.rewind_offered() && !s.branch_offered() && s.rewind(&id).is_none()));
    assert!(mock.calls_to(HISTORY_METHOD).is_empty());
    let offer = store.read_with(cx, |s, cx| s.undo_offer(&id, cx));
    assert!(matches!(offer, UndoOffer::Blocked { recover: true, .. }), "{offer:?}");

    // Une annonce qui n'est pas l'entier 1, ou sans ses méthodes, n'en est pas une.
    for value in [json!(true), json!("1"), json!(2), Value::Null] {
        let status: HarnessStatus = serde_json::from_value(json!({"available": true, "rpcProtocol": 4, "turnHistoryProtocol": value})).unwrap();
        assert_ne!(SessionProtocols::from_status(&status).turn_history_protocol, Some(1), "{value}");
    }
    let bash: HarnessStatus = serde_json::from_value(json!({
        "available": true, "version": "orcharness-bash 0.1.6", "rpcProtocol": 4, "turnHistoryProtocol": 1, "variantForkProtocol": 1, "keptCopiesProtocol": 1,
    })).unwrap();
    let bash = SessionProtocols::from_status(&bash);
    assert_eq!((bash.turn_history_protocol, bash.variant_fork_protocol, bash.kept_copies_protocol), (None, None, Some(1)));

    let named = NamedTurns::install(&mock);
    mock.set_override("harness_methods", Some(Arc::new(|_, _| Box::pin(async { Ok(json!(["harness_status", "harness_undo_turn", "harness_fork_task"])) }))));
    connect(&store, cx).await;
    assert!(read(&store, cx, |s| !s.rewind_offered()));
    assert!(named.effects().is_empty());
}

/// Une session qui travaille, ou dont le message n'est plus là, n'ouvre pas de choix trompeur.
#[gpui_kit::test]
async fn le_choix_suit_l_etat_reel_du_fil(cx: &mut TestAppContext) {
    let b = Bench::new(cx).await;
    act(&b.store, cx, |s, _| s.tasks[&b.id].state = TaskState::Running);
    assert!(read(&b.store, cx, |s| s.rewind_blocker(&b.id).is_some()));
    b.open(cx, 4).await;
    assert_eq!(b.phase(cx), None);
    act(&b.store, cx, |s, _| s.tasks[&b.id].state = TaskState::Idle);

    b.named.set_busy(true);
    b.open(cx, 4).await;
    assert!(matches!(b.outcome(cx), Some(RewindOutcome::Nothing(RewindStop::Failed(_)))));
    b.named.set_busy(false);

    // Le fil change après la lecture : l'hôte refuse, rien d'autre n'est annulé.
    b.open(cx, 4).await;
    let sent = act(&b.store, cx, |s, cx| s.send(&b.id, "Cinq.".into(), None, None, cx));
    b.wait(cx);
    assert!(sent.await);
    b.wait(cx);
    assert_eq!(b.phase(cx), None, "le choix ne vaut plus");
    b.confirm(cx).await;
    assert!(b.named.effects().is_empty());

    // Le lien se coupe panneau ouvert : le choix disparaît, rien n'est demandé.
    b.open(cx, 5).await;
    act(&b.store, cx, |s, _| s.turn_edits_lost());
    assert_eq!(b.phase(cx), None);
}
