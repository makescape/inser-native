//! US32 · T159 : favori, aperçu figé, reçus par essai et réconciliation. Données synthétiques.

use super::*;
use crate::harness::{Isolation, PermissionMode};
use crate::new_session::comparison::{
    Admission, ComparisonRequest, CopyProof, EngineFacts, Guarantee, RepoState, VariantChoice, prepare,
};

const REPO: &str = "/synth/us32/projet";
const REV: &str = "c0ffee1234567890";

fn group() -> ComparisonGroup {
    group_with(None)
}

/// `refused` : la variante dont le démarrage est refusé.
fn group_with(refused: Option<usize>) -> ComparisonGroup {
    let choice = |e: &str| VariantChoice { engine: e.into(), ..Default::default() };
    let req = ComparisonRequest {
        repo: Some(REPO.into()),
        consigne: "Corrige le filtre.".into(),
        pieces: vec![],
        variants: vec![choice("claude"), choice("codex"), choice("gemini")],
        mode: PermissionMode::Auto,
    };
    let facts = |c: &VariantChoice| EngineFacts { name: c.engine.clone(), usable: true, isolation: Some(Isolation::Kernel), accepts_pieces: true };
    let repo = Some(Ok(RepoState { revision: Some(REV.into()), branch: Some("main".into()), dirty: vec![] }));
    let prep = prepare(&req, facts, repo, &Guarantee::BeforeAdmission, "d32");
    let mut g = ComparisonGroup::new(&prep, &req, "kernel", 1).unwrap();
    for (n, id) in g.reserved().iter().enumerate() {
        g.claim(id, 1);
        g.accept_copy(id, CopyProof { root: format!("/synth/us32/copies/{n}"), head: REV.into(), verified_before_admission: true }, 1).unwrap();
        assert!(g.admitting(id, 1) && g.bind_task(id, &format!("desk-{n}"), 1));
        let outcome = if refused == Some(n) { Admission::Refused("quota".into()) } else { Admission::Started };
        g.settle(id, outcome, 2);
    }
    g
}

fn ids(g: &ComparisonGroup) -> Vec<String> {
    g.attempt_refs().into_iter().map(|r| r.attempt_id).collect()
}

fn target(dirty: &[&str]) -> TargetState {
    TargetState::new(REPO, Some(REV), dirty, Some(&format!("contenu:{}", dirty.join(","))))
}

fn preview(file: &ChoiceFile, id: &str) -> FrozenPreview {
    let f = file.favorite.clone().unwrap();
    FrozenPreview {
        preview_id: id.into(),
        selection: file.revision,
        attempt_id: f.attempt_id,
        task_id: f.task_id,
        variant: f.variant,
        label: f.label,
        copy_root: format!("/synth/us32/copies/{}", f.variant),
        base_revision: REV.into(),
        diff_version: "cp-b1".into(),
        files: vec!["src/filtre.rs".into()],
        files_cut: false,
        add: 3,
        del: 1,
        check_current: true,
        check_passed: Some(true),
        target: target(&[]),
        frozen_at_ms: 5,
    }
}

fn live(p: &FrozenPreview) -> Live {
    Live {
        trial: Ok(()),
        base_revision: Some(p.base_revision.clone()),
        diff_version: Some(p.diff_version.clone()),
        files: Some(p.files.clone()),
        target: Ok(p.target.clone()),
    }
}

fn receipt(apply_id: &str) -> ApplyReceipt {
    ApplyReceipt { apply_id: apply_id.into(), files: vec!["src/filtre.rs".into()], target_after: target(&["src/filtre.rs"]), at_ms: 9 }
}

// FR-032 : la sélection est réversible, gardée en concurrence, et n'est pas une application.
#[test]
fn us32_selection_reversible_garde_en_concurrence_et_double_clic() {
    let g = group();
    let ids = ids(&g);
    let mut f = ChoiceFile::new(&g);
    assert_eq!(f.select(&g, &ids[0], 0, 1), Ok(true));
    assert_eq!(f.select(&g, &ids[0], 1, 1), Ok(false), "double clic : rien ne change");
    assert_eq!(f.revision, 1);
    // Une seconde fenêtre a vu l'état 1 et choisit B ; la première, restée sur l'état 0, est refusée.
    assert_eq!(f.select(&g, &ids[1], 1, 2), Ok(true));
    let late = f.select(&g, &ids[2], 1, 3);
    assert!(matches!(&late, Err(ChoiceRefusal::Concurrent { favorite: Some(l) }) if l == &g.variants[1].label), "{late:?}");
    assert_eq!(f.favorite.as_ref().unwrap().attempt_id, ids[1]);
    assert!(f.applications.is_empty(), "une sélection n'est pas une application");
    // Retrait réversible, puis refus des essais inconnus ou non démarrés.
    assert_eq!(f.clear(2), Ok(true));
    assert_eq!(f.clear(3), Ok(false));
    assert_eq!(f.select(&g, "cmp-d32-v9-a1", 3, 4), Err(ChoiceRefusal::UnknownAttempt));
    let mut h = group_with(Some(2));
    assert_eq!(f.select(&h, &ids[2], 3, 4), Err(ChoiceRefusal::NotChoosable), "démarrage refusé");
    let next = h.retry(2, 4).unwrap();
    assert_eq!(f.select(&h, &ids[2], 3, 4), Err(ChoiceRefusal::NotChoosable), "tentative précédente");
    assert_eq!(f.select(&h, &next, 3, 4), Err(ChoiceRefusal::NotChoosable), "pas encore démarrée");
    assert!(f.consistent(&g));
}

// AC-32.2 : une nouvelle sélection invalide l'aperçu ; une lecture tardive est écartée.
#[test]
fn us32_nouvelle_selection_invalide_l_apercu_et_ecarte_la_reponse_tardive() {
    let g = group();
    let ids = ids(&g);
    let mut f = ChoiceFile::new(&g);
    f.select(&g, &ids[0], 0, 1).unwrap();
    let pa = preview(&f, "pv-a");
    assert_eq!(f.freeze(pa.clone()), Ok(true));
    assert_eq!(f.freeze(FrozenPreview { preview_id: "pv-a2".into(), frozen_at_ms: 6, ..pa.clone() }), Ok(false), "même contenu");
    f.select(&g, &ids[1], 1, 2).unwrap();
    assert_eq!(f.preview, None, "la confirmation précédente est invalidée");
    // La lecture de A revient après le choix de B : jamais figée.
    assert_eq!(f.freeze(pa.clone()), Err(ChoiceRefusal::StalePreview));
    assert_eq!(f.begin("pv-a", 3), Err(ChoiceRefusal::NoPreview));
    let pb = preview(&f, "pv-b");
    f.freeze(pb.clone()).unwrap();
    assert_eq!(f.begin("pv-a", 3), Err(ChoiceRefusal::StalePreview));
    assert!(drifts(&pb, &f, &live(&pb)).is_empty());
    assert_eq!(drifts(&pa, &f, &live(&pa)), [Drift::FavoriteChanged { now: Some(g.variants[1].label.clone()) }]);
}

// AC-32.2 : projet ou essai modifiés depuis la revue, écarts montrés.
#[test]
fn us32_ecarts_projet_essai_et_cible_incompatible() {
    let g = group();
    let ids = ids(&g);
    let mut f = ChoiceFile::new(&g);
    f.select(&g, &ids[1], 0, 1).unwrap();
    let p = preview(&f, "pv-b");
    f.freeze(p.clone()).unwrap();
    let mut l = live(&p);
    l.diff_version = Some("cp-b2".into());
    l.target = Ok(TargetState::new(REPO, Some(REV), &["notes.txt"], Some("x")));
    l.trial = Err("a turn is running".into());
    let d = drifts(&p, &f, &l);
    assert_eq!(
        d,
        [
            Drift::TrialUnavailable("a turn is running".into()),
            Drift::DiffChanged { from: "cp-b1".into(), to: "cp-b2".into() },
            Drift::TargetFiles { added: vec!["notes.txt".into()], removed: vec![] },
        ]
    );
    // Contenu modifié sans nouveau nom de fichier, révision déplacée, lecture impossible.
    let mut l = live(&p);
    l.target = Ok(TargetState { digest: Some("autre".into()), ..p.target.clone() });
    assert_eq!(drifts(&p, &f, &l), [Drift::TargetContent]);
    l.target = Ok(TargetState::new(REPO, Some("beef002"), &[], None));
    assert_eq!(drifts(&p, &f, &l), [Drift::TargetRevision { from: Some(REV.into()), to: Some("beef002".into()) }]);
    l.target = Err("illisible".into());
    l.diff_version = None;
    l.base_revision = None;
    assert_eq!(drifts(&p, &f, &l), [Drift::BaseUnproven, Drift::DiffUnread, Drift::TargetUnreadable("illisible".into())]);
    // Cible incompatible : base déplacée et fichiers communs non commités.
    let moved = TargetState::new(REPO, Some("beef002"), &["src/filtre.rs", "notes.txt"], None);
    assert_eq!(
        incompatibilities(REV, &p.files, &moved),
        [Incompatibility::BaseMoved { base: REV.into(), now: Some("beef002".into()) }, Incompatibility::Overlap(vec!["src/filtre.rs".into()])]
    );
    assert!(incompatibilities(REV, &p.files, &target(&["notes.txt"])).is_empty());
}

// AC-32.1 et SC-032 : une seule application, une confirmation dupliquée ne réapplique rien.
#[test]
fn us32_application_unique_et_confirmation_dupliquee() {
    let g = group();
    let ids = ids(&g);
    let mut f = ChoiceFile::new(&g);
    f.select(&g, &ids[1], 0, 1).unwrap();
    f.freeze(preview(&f, "pv-b")).unwrap();
    let r = f.begin("pv-b", 2).unwrap();
    assert_eq!((r.apply_id.as_str(), r.state), ("pv-b-x1", ApplyState::Sending));
    assert_eq!(f.begin("pv-b", 2), Err(ChoiceRefusal::InFlight), "double confirmation pendant l'envoi");
    assert_eq!(f.select(&g, &ids[0], 1, 2), Err(ChoiceRefusal::InFlight));
    assert!(f.settle("pv-b-x1", Outcome::Applied(receipt("pv-b-x1")), 3));
    assert!(!f.settle("pv-b-x1", Outcome::Lost("tardive".into()), 4), "réponse tardive sans effet");
    assert_eq!(f.state_of(&ids[1]).unwrap().state, ApplyState::Applied);
    assert_eq!(f.preview, None, "l'aperçu est consommé");
    assert_eq!(f.begin("pv-b", 5), Err(ChoiceRefusal::AlreadyApplied));
    assert_eq!((f.state_of(&ids[0]), f.state_of(&ids[2])), (None, None), "A et C intacts");
    assert_eq!(f.favorite.as_ref().unwrap().attempt_id, ids[1], "le favori reste");
}

// Refus net : rien d'écrit, nouvel essai possible avec une nouvelle clé.
#[test]
fn us32_refus_puis_nouvel_essai_avec_une_autre_cle() {
    let g = group();
    let ids = ids(&g);
    let mut f = ChoiceFile::new(&g);
    f.select(&g, &ids[1], 0, 1).unwrap();
    f.freeze(preview(&f, "pv-b")).unwrap();
    f.begin("pv-b", 2).unwrap();
    f.settle("pv-b-x1", Outcome::Refused("project changed".into()), 3);
    assert_eq!(f.state_of(&ids[1]).unwrap().state, ApplyState::Refused);
    assert!(f.preview.is_some());
    assert_eq!(f.begin("pv-b", 4).unwrap().apply_id, "pv-b-x2");
}

// AC-32.3 : résultat incertain, réconcilié par le reçu ou les fichiers, jamais renvoyé.
#[test]
fn us32_incertain_bloque_puis_reconciliation() {
    let g = group();
    let ids = ids(&g);
    let mut base = ChoiceFile::new(&g);
    base.select(&g, &ids[1], 0, 1).unwrap();
    base.freeze(preview(&base, "pv-b")).unwrap();
    base.begin("pv-b", 2).unwrap();
    base.settle("pv-b-x1", Outcome::Lost("harness did not respond to apply".into()), 3);
    assert_eq!(base.open_record().unwrap().state, ApplyState::Uncertain);
    let blocked = base.begin("pv-b", 4);
    assert!(matches!(blocked, Err(ChoiceRefusal::Unresolved { .. })), "{blocked:?}");
    // Un autre favori peut être retenu : une sélection n'applique rien, l'incertain reste.
    let mut other = base.clone();
    other.select(&g, &ids[0], 1, 4).unwrap();
    other.freeze(preview(&other, "pv-a")).unwrap();
    assert!(matches!(other.begin("pv-a", 5), Err(ChoiceRefusal::Unresolved { .. })));

    let mut found = base.clone();
    assert_eq!(found.reconcile("pv-b-x1", Seen::Receipt(receipt("pv-b-x1")), 5), Some(ApplyState::Applied));
    assert_eq!(found.reconcile("pv-b-x1", Seen::Receipt(receipt("pv-b-x1")), 6), None, "déjà réglée");
    assert_eq!(found.preview, None);
    let mut untouched = base.clone();
    assert_eq!(untouched.reconcile("pv-b-x1", Seen::NoReceipt(target(&[])), 5), Some(ApplyState::NotApplied));
    assert_eq!(untouched.preview, None, "une nouvelle revue est exigée");
    let mut moved = base.clone();
    assert_eq!(moved.reconcile("pv-b-x1", Seen::NoReceipt(target(&["src/filtre.rs"])), 5), Some(ApplyState::Uncertain));
    let mut unknown = base.clone();
    assert_eq!(unknown.reconcile("pv-b-x1", Seen::Unknown("hors ligne".into()), 5), Some(ApplyState::Uncertain));
    assert_eq!(unknown.open_record().unwrap().reason.as_deref(), Some("hors ligne"));
    // Un `sending` laissé par un arrêt est réconcilié de la même façon.
    let mut crashed = ChoiceFile::new(&g);
    crashed.select(&g, &ids[1], 0, 1).unwrap();
    crashed.freeze(preview(&crashed, "pv-b")).unwrap();
    crashed.begin("pv-b", 2).unwrap();
    assert_eq!(crashed.reconcile("pv-b-x1", Seen::Receipt(receipt("pv-b-x1")), 3), Some(ApplyState::Applied));
}

#[test]
fn us32_fichier_garde_les_champs_inconnus_et_refuse_l_incoherent() {
    let g = group();
    let ids = ids(&g);
    let mut f = ChoiceFile::new(&g);
    f.select(&g, &ids[1], 0, 1).unwrap();
    let mut value = serde_json::to_value(&f).unwrap();
    value["future"] = serde_json::json!({"x": 1});
    let read: ChoiceFile = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), value);
    let mut wrong = read.clone();
    wrong.favorite.as_mut().unwrap().task_id = "desk-autre".into();
    assert!(read.consistent(&g) && !wrong.consistent(&g));
}

#[test]
fn us32_textes_en_anglais_puis_francais() {
    use inser_core::i18n::{Language, with_language};
    let drift = Drift::DiffChanged { from: "cp-b1".into(), to: "cp-b2".into() };
    with_language(Language::English, || {
        assert_eq!(drift.text(), "The trial moved from checkpoint cp-b1 to cp-b2.");
        assert_eq!(ChoiceRefusal::AlreadyApplied.text(), "This review was already applied. Nothing was applied again.");
    });
    with_language(Language::French, || {
        assert_eq!(drift.text(), "L’essai est passé du checkpoint cp-b1 à cp-b2.");
        assert_eq!(ApplyState::Uncertain.label(), "Sans réponse, à vérifier avant toute autre action");
    });
}
