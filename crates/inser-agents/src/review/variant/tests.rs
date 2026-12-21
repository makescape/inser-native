//! Variante de reprise (US06, T025 et T026) : frontière, écarts, vérification séparée du préfixe
//! et du contenu, reçus, effets externes, et rigueur du double (création unique, pannes).

use std::collections::BTreeSet;

use inser_core::i18n::{Language, with_language};
use serde_json::json;

use super::double::{Fault, US06_FILE, US06_UNTRACKED, VariantDouble, us06_current, us06_point};
use super::*;
use crate::harness::{Block, Entry, Executor, Role};

fn order() -> Vec<(i64, String)> {
    ["Tour un.", "Tour deux.", "Tour trois.", "Tour quatre."]
        .iter()
        .enumerate()
        .map(|(i, t)| (i as i64 + 1, t.to_string()))
        .collect()
}

fn all_untracked() -> BTreeSet<String> {
    [US06_UNTRACKED.to_string()].into()
}

const SOURCE: &str = "desk-1795940000000-aaaaaa";
const VARIANT: &str = "desk-1795940000001-vvvvvv";

// La frontière est juste avant le message ; le premier part de la base ; un message absent n'a pas
// de frontière.
#[test]
fn frontiere_avant_le_message_et_base_pour_le_premier() {
    let o = order();
    assert_eq!(Anchor::before(2, &o), Some(Anchor::Turn(1)));
    assert_eq!(Anchor::before(4, &o), Some(Anchor::Turn(3)));
    assert_eq!(Anchor::before(1, &o), Some(Anchor::Base));
    assert_eq!(Anchor::before(9, &o), None);
    assert_eq!(prefix_of(&o, Anchor::Turn(1)), o[..1]);
    assert!(prefix_of(&o, Anchor::Base).is_empty());
    assert_eq!(affected_of(&o, 2).iter().map(|(t, _)| *t).collect::<Vec<_>>(), [2, 3, 4]);
    assert_eq!(Anchor::Base.key(), 0);
}

// Deux états du même fichier et un non suivi : chaque choix donne son état et ses écarts.
#[test]
fn etats_attendus_et_ecarts_par_choix() {
    let current = us06_current(4);
    let point = us06_point(1);
    let keep = expected_tree(FilesChoice::Keep, &current, Some(&point), &all_untracked()).unwrap();
    assert_eq!(keep, current);
    assert_eq!(file_diffs(&current, &keep), [FileDiff { path: US06_UNTRACKED.into(), delta: Delta::UntrackedCopied }]);
    let tracked_only = expected_tree(FilesChoice::Keep, &current, None, &BTreeSet::new()).unwrap();
    assert!(!tracked_only.contains_key(US06_UNTRACKED));
    assert_eq!(file_diffs(&current, &tracked_only), [FileDiff { path: US06_UNTRACKED.into(), delta: Delta::UntrackedLeft }]);
    let from = expected_tree(FilesChoice::FromPoint, &current, Some(&point), &all_untracked()).unwrap();
    assert_eq!(from, point);
    let diffs = file_diffs(&current, &from);
    assert!(diffs.contains(&FileDiff { path: US06_FILE.into(), delta: Delta::Modified }));
    assert!(diffs.contains(&FileDiff { path: US06_UNTRACKED.into(), delta: Delta::UntrackedLeft }));
    // À la base, le fichier n'existe pas encore.
    let base = expected_tree(FilesChoice::FromPoint, &current, Some(&us06_point(0)), &BTreeSet::new()).unwrap();
    assert!(file_diffs(&current, &base).contains(&FileDiff { path: US06_FILE.into(), delta: Delta::Removed }));
    assert_eq!(file_diffs(&base, &current)[0].delta, Delta::Added);
    // Point absent : refus explicite.
    assert!(expected_tree(FilesChoice::FromPoint, &current, None, &BTreeSet::new()).unwrap_err().contains("point"));
}

// Le préfixe et le contenu se vérifient séparément ; chaque écart est nommé.
#[test]
fn verification_separee_du_prefixe_et_du_contenu() {
    let o = order();
    let expected = us06_current(4);
    assert!(verify(&o[..1], &expected, &o[..1], &expected).is_empty());
    let m = verify(&o[..1], &expected, &o[..2], &expected);
    assert_eq!(m, [Mismatch::PrefixLength { expected: 1, found: 2 }]);
    let other = vec![(1, "Autre.".to_string())];
    assert_eq!(verify(&o[..1], &expected, &other, &expected), [Mismatch::PrefixText(1)]);
    let mut partial = expected.clone();
    partial.remove(US06_UNTRACKED);
    partial.insert("en-trop.txt".into(), FileItem::tracked("x"));
    partial.get_mut(US06_FILE).unwrap().content.push('!');
    let m = verify(&o[..1], &expected, &o[..1], &partial);
    assert!(m.contains(&Mismatch::Missing(US06_UNTRACKED.into())));
    assert!(m.contains(&Mismatch::Extra("en-trop.txt".into())));
    assert!(m.contains(&Mismatch::Content(US06_FILE.into())));
    // Le suivi compte : un suivi devenu non suivi n'est pas conforme.
    let mut flipped = expected.clone();
    flipped.get_mut(US06_FILE).unwrap().tracked = false;
    assert_eq!(verify(&[], &expected, &[], &flipped), [Mismatch::Content(US06_FILE.into())]);
    let reason = mismatch_reason(&[Mismatch::Missing(US06_UNTRACKED.into())]);
    assert!(reason.contains("notes-locales.txt is missing") && reason.contains("source is unchanged"));
    with_language(Language::French, || {
        let reason = mismatch_reason(&[Mismatch::Missing(US06_UNTRACKED.into())]);
        assert!(reason.contains("notes-locales.txt manque") && reason.contains("source est inchangée"), "{reason}");
    });
    assert_ne!(tree_digest(&expected), tree_digest(&partial));
    assert_ne!(prefix_digest(&o[..1]), prefix_digest(&o[..2]));
}

fn tool(turn: i64, name: &str, input: serde_json::Value) -> Entry {
    Entry {
        v: 1,
        seq: turn * 10,
        ts_ms: 0,
        turn: Some(turn),
        role: Role::Assistant,
        message: None,
        content: vec![Block::ToolUse { id: format!("t{turn}"), name: name.into(), input, executor: Executor::Engine }],
        origin: None,
    }
}

// Les effets externes des tours affectés sont listés ; ceux d'avant la frontière non.
#[test]
fn effets_externes_des_tours_affectes() {
    let entries = vec![
        tool(1, "bash", json!({"command": "git push origin main"})),
        tool(3, "bash", json!({"command": "gh pr create --fill\nautre ligne"})),
        tool(3, "mcp__slack__post", json!({})),
        tool(4, "bash", json!({"command": "cargo test"})),
    ];
    let effects = external_effects(&entries, &[2, 3, 4]);
    assert_eq!(effects, ["Turn 3: gh pr create --fill", "Turn 3: external tool mcp__slack__post"]);
    with_language(Language::French, || {
        assert_eq!(external_effects(&entries, &[1]), ["Tour 1 : git push origin main"]);
        assert!(external_notice().contains("jamais annulés"));
    });
}

fn record(id: &str, phase: Phase) -> VariantRecord {
    VariantRecord {
        v: 1,
        variant_id: id.into(),
        source: SOURCE.into(),
        turn: 2,
        anchor: Anchor::Turn(1),
        choice: FilesChoice::Keep,
        untracked: vec![],
        text: "Tour deux.".into(),
        prefix_digest: "p".into(),
        prefix_len: 1,
        tree_digest: "t".into(),
        phase,
        reason: None,
    }
}

// Les reçus se relisent, les interrompus deviennent à reprendre, les non réglés ne sont jamais
// évincés ; un reçu illisible ou d'une autre version est ignoré.
#[test]
fn recus_relus_interrompus_a_reprendre() {
    let rec = record(VARIANT, Phase::Copied);
    let value = serde_json::to_value(vec![rec.clone()]).unwrap();
    assert_eq!(value[0]["anchor"], json!({"kind": "turn", "turn": 1}));
    assert_eq!(parse_records(&value), std::slice::from_ref(&rec));
    assert!(parse_records(&json!([{"v": 2}, "x", {"variantId": "../x"}])).is_empty());
    assert!(parse_records(&json!(null)).is_empty());
    let back = restored(rec.clone());
    assert_eq!(back.phase, Phase::Incomplete);
    assert!(back.reason.unwrap().contains("interrupted"));
    assert_eq!(restored(record(VARIANT, Phase::Ready)).phase, Phase::Ready);
    let mut list = vec![record(VARIANT, Phase::Incomplete)];
    for i in 0..MAX_RECORDS + 4 {
        upsert_record(&mut list, record(&format!("desk-1795940000002-r{i:05}"), Phase::Ready));
    }
    assert_eq!(list.len(), MAX_RECORDS);
    assert!(list.iter().any(|r| r.variant_id == VARIANT));
    upsert_record(&mut list, record(VARIANT, Phase::Ready));
    assert_eq!(list.iter().filter(|r| r.variant_id == VARIANT).count(), 1);
    assert!(records_key("kernel-abc").starts_with("inser.agents.variants."));
}

// Le double est strict : une seule création par identifiant, réparation de la variante seule,
// point absent refusé, la source jamais écrite.
#[test]
fn double_strict_creation_unique_et_source_intacte() {
    let d = VariantDouble::new();
    d.seed_us06(SOURCE, &order());
    let before = d.source(SOURCE).unwrap();
    assert!(d.create("desk-inconnue", VARIANT, Anchor::Turn(1), FilesChoice::Keep, &all_untracked()).is_err());
    assert!(d.repair(SOURCE, VARIANT, Anchor::Turn(1), FilesChoice::Keep, &all_untracked()).is_err());
    d.create(SOURCE, VARIANT, Anchor::Turn(1), FilesChoice::Keep, &all_untracked()).unwrap();
    assert!(d.create(SOURCE, VARIANT, Anchor::Turn(1), FilesChoice::Keep, &all_untracked()).unwrap_err().contains("already exists"));
    assert!(d.create(SOURCE, SOURCE, Anchor::Turn(1), FilesChoice::Keep, &all_untracked()).is_err());
    let copy = d.read(VARIANT).unwrap();
    assert_eq!(copy.prefix, order()[..1]);
    assert_eq!(copy.tree, us06_current(4));
    d.remove_point(SOURCE, 1);
    let other = "desk-1795940000003-wwwwww";
    assert!(d.create(SOURCE, other, Anchor::Turn(1), FilesChoice::FromPoint, &BTreeSet::new()).unwrap_err().contains("point"));
    assert!(d.copy_of(other).is_none());
    let mut expected = before.clone();
    expected.points.remove(&1);
    assert_eq!(d.source(SOURCE).unwrap(), expected);
    assert_eq!(d.source(SOURCE).unwrap().current, before.current);
}

// Chaque panne se voit à la relecture : rien de faux ne passe pour une copie conforme.
#[test]
fn pannes_du_double_visibles_a_la_relecture() {
    let o = order();
    let cases = [
        (Fault::Partial, true, false),
        (Fault::NoSpace, true, true),
        (Fault::WrongPrefix, true, false),
        (Fault::AlterContent, true, false),
        (Fault::LoseAnswer, true, true),
        (Fault::Refuse("refusé".into()), false, true),
    ];
    for (i, (fault, written, errs)) in cases.into_iter().enumerate() {
        let d = VariantDouble::new();
        d.seed_us06(SOURCE, &o);
        d.push_fault(fault.clone());
        let id = format!("desk-1795940000004-f{i:05}");
        let answer = d.create(SOURCE, &id, Anchor::Turn(1), FilesChoice::Keep, &all_untracked());
        assert_eq!(answer.is_err(), errs, "{fault:?}");
        assert_eq!(d.copy_of(&id).is_some(), written, "{fault:?}");
        if let Some(copy) = d.copy_of(&id) {
            let ok = verify(&o[..1], &us06_current(4), &copy.prefix, &copy.tree).is_empty();
            assert_eq!(ok, fault == Fault::LoseAnswer, "{fault:?}");
        }
        assert_eq!(d.source(SOURCE).unwrap().current, us06_current(4));
    }
    let d = VariantDouble::new();
    d.push_fault(Fault::Delay(5));
    assert_eq!(d.take_delay(), Some(5));
    assert_eq!(d.take_delay(), None);
}

// Libellés en anglais puis en français.
#[test]
fn libelles_en_anglais_et_en_francais() {
    assert_eq!(FilesChoice::Keep.label(), "Keep my files");
    assert_eq!(FilesChoice::FromPoint.label(), "Start from this point’s files");
    assert_eq!(Anchor::Turn(1).label(), "the end of turn 1");
    assert!(host_refusal().contains("doesn’t guarantee"));
    with_language(Language::French, || {
        assert_eq!(FilesChoice::Keep.label(), "Conserver mes fichiers");
        assert_eq!(FilesChoice::FromPoint.label(), "Repartir des fichiers de ce point");
        assert_eq!(Anchor::Base.label(), "le départ de la session");
        assert!(host_refusal().contains("ne garantit ni"));
        assert_eq!(FileDiff { path: "a".into(), delta: Delta::UntrackedLeft }.describe(), "a : non suivi, reste dans la source seulement");
    });
}

// Le double n'est jamais servi sans harness simulé ni installation explicite.
#[gpui_kit::test]
fn double_jamais_servi_hors_harness_simule(cx: &mut gpui_kit::TestAppContext) {
    use crate::harness::mock::{MockHarness, MockOptions};
    use crate::harness::{HarnessClient, set_harness_client};
    use super::double::{install_for_tests, qualified_double};
    cx.update(|cx| {
        set_harness_client(cx, None);
        assert!(!install_for_tests(cx, VariantDouble::new()));
        assert!(qualified_double(cx).is_none());
        set_harness_client(cx, Some(HarnessClient::new(MockHarness::new(MockOptions::instant()))));
        assert!(qualified_double(cx).is_none());
        assert!(install_for_tests(cx, VariantDouble::new()));
        assert!(qualified_double(cx).is_some());
        set_harness_client(cx, None);
        assert!(qualified_double(cx).is_none());
    });
}
