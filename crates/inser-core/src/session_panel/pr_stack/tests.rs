//! US18 · T087 · Projection, aperçus et opérations sur doubles stricts. Aucune commande réelle,
//! aucun réseau : le double en mémoire compte les effets, le double `gh` lit des réponses
//! synthétiques écrites dans un dossier temporaire neuf et refuse tout autre chemin.

use std::sync::Mutex;

use super::double::{Change, StackDouble};
use super::*;
use crate::backend::{ExecOutput, ExecRequest};
use crate::i18n::{Language, with_language};
use crate::session_panel::pr_ci::ForgeDouble;

const NOW: i64 = 1_000;
const ACCOUNT: &str = "synth-user";

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    futures::executor::block_on(f)
}

fn pr(n: u64) -> PrRef {
    PrRef::github("acme", "app", n).unwrap()
}

fn scope(n: u64) -> StackScope {
    StackScope::new(&pr(n), ACCOUNT, "profil-test").unwrap()
}

fn three() -> StackDouble {
    StackDouble::three("acme", "app", ACCOUNT, [1, 2, 3])
}

fn read(forge: &dyn StackForge, n: u64) -> StackReading {
    match block_on(forge.read(&scope(n), NOW)) {
        StackOutcome::Read(r) => r,
        other => panic!("lecture attendue : {other:?}"),
    }
}

#[derive(Default)]
struct Inputs {
    squashed: Vec<SquashReceipt>,
    baseline: Baseline,
    revalidated: Vec<Revalidation>,
}

impl Inputs {
    fn get(&self) -> StackInputs<'_> {
        StackInputs { squashed: &self.squashed, baseline: &self.baseline, revalidated: &self.revalidated }
    }
}

fn keys(layers: &[Layer]) -> Vec<u64> {
    layers.iter().map(|l| l.obs.pr.number).collect()
}

fn layer(p: &StackProjection, n: u64) -> &Layer {
    p.layer(&pr(n)).unwrap_or_else(|| panic!("couche #{n} absente"))
}

// ---------- AC-18.1 · chaîne et blocage propagé ----------

#[test]
fn us18_trois_couches_a_rouge_c_ouverte_aucune_couche_dependante_proposee() {
    let forge = three();
    let p = project(&read(&forge, 3), Inputs::default().get());
    assert_eq!(keys(&p.chain), vec![1, 2, 3], "la chaîne va de A à C");
    assert!(p.isolated.is_empty());
    assert_eq!(layer(&p, 1).link, Link::Trunk);
    assert_eq!(layer(&p, 2).link, Link::Parent { pr: pr(1), provenance: Provenance::Declared });
    assert!(layer(&p, 1).blocks.contains(&StackBlock::Failing));
    let failing = StackBlock::AncestorBlocked { ancestor: pr(1), cause: Box::new(StackBlock::Failing) };
    for n in [2, 3] {
        assert!(layer(&p, n).blocks.contains(&failing), "le blocage de A atteint #{n}");
        assert!(!layer(&p, n).mergeable);
        assert!(squash_gate(&p, &pr(n)).is_err(), "aucune fusion aval");
    }
    assert!(layer(&p, 3).blocks.contains(&StackBlock::ParentOpen { parent: pr(2) }));
    assert!(p.steps.iter().all(|s| !matches!(s, Step::Squash { .. })), "{:?}", p.steps);
    // A reste soumise à US17 (contrôles) : la pile ne la bloque pas structurellement.
    assert_eq!(squash_gate(&p, &pr(1)), Ok(()));
    assert_eq!(forge.effects().squashes + forge.effects().retargets, 0);
}

#[test]
fn us18_une_pr_seule_sur_la_branche_par_defaut_reste_fusionnable() {
    let forge = three();
    forge.with(|w| w.set_verdict(1, Verdict::Passing));
    let p = project(&read(&forge, 1), Inputs::default().get());
    assert_eq!(keys(&p.chain), vec![1, 2, 3], "A puis ses descendants uniques");
    assert!(layer(&p, 1).mergeable);
    assert_eq!(p.steps.first(), Some(&Step::Squash { pr: pr(1) }));
    assert_eq!(p.children, vec![pr(2)]);
    assert!(squash_gate(&p, &pr(2)).is_err());
}

// ---------- T086 · fork, boucle, base renommée, parent fusionné, ambiguïté ----------

#[test]
fn us18_un_fork_homonyme_n_est_jamais_un_parent() {
    let forge = three();
    forge.with(|w| {
        w.branch("mallory:stack/a", "main", &[&["evil.rs"]]);
        w.open_pr(9, "mallory:stack/a", "main", false);
    });
    let p = project(&read(&forge, 3), Inputs::default().get());
    assert_eq!(layer(&p, 2).link, Link::Parent { pr: pr(1), provenance: Provenance::Declared });
    assert!(p.layer(&pr(9)).is_none(), "le fork reste hors de la pile");
    // Sans la PR du dépôt, le fork homonyme ne devient pas parent pour autant.
    let mut reading = read(&forge, 3);
    reading.layers.retain(|l| l.pr.number != 1);
    let p = project(&reading, Inputs::default().get());
    assert_eq!(layer(&p, 2).link, Link::External { base_ref: "stack/a".into() });
}

#[test]
fn us18_une_boucle_est_isolee_et_bloque_les_operations() {
    let forge = three();
    let mut reading = read(&forge, 3);
    // A cible la branche de C : A → C → B → A.
    for l in &mut reading.layers {
        if l.pr.number == 1 {
            l.base_ref = "stack/c".into();
        }
    }
    let p = project(&reading, Inputs::default().get());
    let cycle = Link::Cycle(vec![pr(1), pr(2), pr(3)]);
    assert_eq!(layer(&p, 3).link, cycle);
    assert_eq!(keys(&p.chain), vec![3]);
    assert_eq!(keys(&p.isolated), vec![1, 2]);
    assert!(p.isolated.iter().all(|l| l.blocks.first() == Some(&StackBlock::Uncertain)));
    assert_eq!(p.steps, vec![Step::FixLink { pr: pr(3) }]);
    for n in 1..=3 {
        assert!(squash_gate(&p, &pr(n)).unwrap_err().contains(&StackBlock::Uncertain));
    }
}

#[test]
fn us18_base_renommee_parente_deduite_sans_autorisation() {
    let forge = three();
    forge.with(|w| w.rename_branch("stack/a", "stack/a2", false));
    let p = project(&read(&forge, 3), Inputs::default().get());
    assert_eq!(layer(&p, 2).link, Link::Parent { pr: pr(1), provenance: Provenance::Deduced });
    assert_eq!(keys(&p.chain), vec![2, 3], "la chaîne s'arrête au lien déduit");
    assert_eq!(keys(&p.isolated), vec![1]);
    assert!(layer(&p, 2).blocks.contains(&StackBlock::Uncertain));
    assert_eq!(p.steps.first(), Some(&Step::FixLink { pr: pr(2) }));
    assert!(squash_gate(&p, &pr(2)).is_err());
    // La forge suit le renommage : la relation redevient déclarée, même parent.
    let forge = three();
    forge.with(|w| w.rename_branch("stack/a", "stack/a2", true));
    let p = project(&read(&forge, 3), Inputs::default().get());
    assert_eq!(layer(&p, 2).link, Link::Parent { pr: pr(1), provenance: Provenance::Declared });
}

#[test]
fn us18_deux_parents_possibles_sont_ambigus() {
    let forge = three();
    forge.with(|w| {
        w.branch("release", "main", &[]);
        w.open_pr(7, "stack/a", "release", false);
    });
    let p = project(&read(&forge, 3), Inputs::default().get());
    assert_eq!(layer(&p, 2).link, Link::Ambiguous(vec![pr(1), pr(7)]));
    assert_eq!(keys(&p.isolated), vec![1, 7]);
    assert!(squash_gate(&p, &pr(3)).is_err());
    assert!(matches!(
        block_on(prepare(&forge, &scope(3), &Step::Retarget { pr: pr(2), to_base_ref: "main".into() }, Inputs::default().get(), NOW)),
        Err(b) if b == vec![StackBlock::NotProposed]
    ));
}

#[test]
fn us18_parent_ferme_sans_fusion_bloque_la_descendance() {
    let forge = three();
    forge.with(|w| w.prs[0].state = LayerState::Closed);
    let p = project(&read(&forge, 3), Inputs::default().get());
    assert_eq!(keys(&p.chain), vec![1, 2, 3]);
    let closed = StackBlock::AncestorBlocked { ancestor: pr(1), cause: Box::new(StackBlock::Closed) };
    assert!(layer(&p, 2).blocks.contains(&closed));
    assert!(layer(&p, 3).blocks.contains(&closed));
}

#[test]
fn us18_relation_changee_pendant_l_absence_isolee_jusqu_a_correction() {
    let forge = three();
    let first = project(&read(&forge, 3), Inputs::default().get());
    let inputs = Inputs { baseline: first.baseline(), ..Default::default() };
    assert_eq!(inputs.baseline.get(&pr(2).key()), Some(&Some(pr(1))));
    // Sur GitHub, B est reciblée sur main sans fusion de A.
    forge.with(|w| w.faults.after_read = Some((w.effects.reads + 1, Change::Retarget { number: 2, base_ref: "main".into() })));
    let _ = read(&forge, 3);
    let p = project(&read(&forge, 3), inputs.get());
    assert_eq!(layer(&p, 2).link, Link::Changed { was: Some(pr(1)), now: None });
    assert!(p.isolated.iter().any(|l| l.obs.pr.number == 1));
    assert!(squash_gate(&p, &pr(2)).unwrap_err().contains(&StackBlock::Uncertain));
    assert_eq!(p.steps.first(), Some(&Step::FixLink { pr: pr(2) }));
}

// ---------- AC-18.2 · parent fusionné, nouvel aperçu, réécriture bloquante ----------

#[test]
fn us18_parent_fusionne_la_mise_a_jour_reintroduit_des_commits_et_bloque_sans_push_force() {
    let forge = three();
    forge.with(|w| w.set_verdict(1, Verdict::Passing));
    let receipt = forge.with(|w| w.squash_merge(1, NOW)).unwrap();
    let inputs = Inputs { squashed: vec![receipt.clone()], ..Default::default() };
    let p = project(&read(&forge, 3), inputs.get());
    assert!(layer(&p, 2).blocks.contains(&StackBlock::ParentMerged { parent: pr(1) }));
    let step = Step::Retarget { pr: pr(2), to_base_ref: "main".into() };
    assert_eq!(p.steps.first(), Some(&step));
    assert!(squash_gate(&p, &pr(2)).is_err(), "B n'est pas fusionnable avant sa nouvelle base");

    let preview = block_on(prepare(&forge, &scope(3), &step, inputs.get(), NOW)).unwrap();
    assert_eq!(preview.reintroduced.len(), 2, "les deux commits de A reviennent");
    assert!(preview.blocks.contains(&StackBlock::RewriteRequired { reintroduced: 2 }));
    assert_eq!(preview.added_files, vec!["src/a.rs".to_string(), "tests/a.rs".to_string()]);
    assert_eq!(preview.after.behind_by, 1, "le commit de squash est sur main");
    assert!(!preview.confirmable());
    let result = block_on(execute(&forge, &scope(3), &preview, inputs.get(), NOW));
    assert!(matches!(result, OpResult::Refused(ref b) if b.contains(&StackBlock::RewriteRequired { reintroduced: 2 })));
    let effects = forge.effects();
    assert_eq!((effects.retargets, effects.force_pushes, effects.rewrites), (0, 0, 0));
}

// ---------- SC-018 ----------

#[test]
fn us18_sc018_zero_fusion_aval_puis_b_revalidee_et_c_independante() {
    let forge = three();
    let mut inputs = Inputs::default();
    // A rouge : aucune couche aval n'est fusionnable.
    let p = project(&read(&forge, 3), inputs.get());
    inputs.baseline = p.baseline();
    assert!(squash_gate(&p, &pr(2)).is_err() && squash_gate(&p, &pr(3)).is_err());
    // A est traitée puis fusionnée (US17 simulée).
    forge.with(|w| w.set_verdict(1, Verdict::Passing));
    let p = project(&read(&forge, 3), inputs.get());
    assert_eq!(p.steps.first(), Some(&Step::Squash { pr: pr(1) }));
    let receipt = forge.with(|w| w.squash_merge(1, NOW)).unwrap();
    let a_head = receipt.head_sha.clone();
    inputs.squashed.push(receipt);
    let c_before = forge.with(|w| w.pr(3).cloned()).unwrap();
    let c_head_before = forge.with(|w| w.tip("stack/c")).unwrap();
    // La personne réécrit B hors d'Inser, puis un nouvel aperçu est propre.
    forge.with(|w| w.rebase_outside("stack/b", &a_head, "main"));
    let step = Step::Retarget { pr: pr(2), to_base_ref: "main".into() };
    let preview = block_on(prepare(&forge, &scope(2), &step, inputs.get(), NOW)).unwrap();
    assert!(preview.confirmable(), "{:?}", preview.blocks);
    assert!(preview.reintroduced.is_empty());
    assert_eq!(preview.after.files, vec!["src/b.rs".to_string()]);
    let done = block_on(execute(&forge, &scope(2), &preview, inputs.get(), NOW + 1));
    let OpResult::Done(receipt) = done else { panic!("reçu attendu : {done:?}") };
    inputs.revalidated.push(receipt.revalidation().cloned().unwrap());
    if let ReceiptKind::Retargeted { from, to, .. } = &receipt.kind {
        assert_eq!((from.as_str(), to.as_str()), ("stack/a", "main"));
    }
    assert_eq!(forge.effects().retargets, 1);
    // Chaîne recalculée après le reçu : B revalidée sur main, C inchangée et toujours dépendante.
    // La ligne de base garde B → A : le changement est expliqué par la fusion de A.
    let p = project(&read(&forge, 3), inputs.get());
    assert_eq!(layer(&p, 2).link, Link::Trunk);
    assert!(layer(&p, 2).mergeable, "{:?}", layer(&p, 2).blocks);
    assert_eq!(squash_gate(&p, &pr(2)), Ok(()));
    assert!(layer(&p, 3).blocks.contains(&StackBlock::ParentOpen { parent: pr(2) }));
    assert!(squash_gate(&p, &pr(3)).is_err());
    assert_eq!(forge.with(|w| w.pr(3).cloned()).unwrap(), c_before, "C n'a pas bougé");
    assert_eq!(forge.with(|w| w.tip("stack/c")).unwrap(), c_head_before);
    let effects = forge.effects();
    assert_eq!((effects.squashes, effects.retargets, effects.children, effects.force_pushes), (1, 1, 0, 0));
}

// ---------- divergences pendant le clic ----------

fn merged_and_rebased() -> (StackDouble, Inputs, OpPreview) {
    let forge = three();
    let receipt = forge.with(|w| w.squash_merge(1, NOW)).unwrap();
    let a_head = receipt.head_sha.clone();
    let inputs = Inputs { squashed: vec![receipt], ..Default::default() };
    forge.with(|w| w.rebase_outside("stack/b", &a_head, "main"));
    let step = Step::Retarget { pr: pr(2), to_base_ref: "main".into() };
    let preview = block_on(prepare(&forge, &scope(2), &step, inputs.get(), NOW)).unwrap();
    assert!(preview.confirmable());
    (forge, inputs, preview)
}

#[test]
fn us18_tete_base_compte_ou_profil_deplaces_pendant_le_clic_refusent_sans_effet() {
    for (change, expected) in [
        (Change::PushCommit { branch: "stack/b".into(), file: "late.rs".into() }, StackBlock::HeadChanged),
        (Change::PushCommit { branch: "main".into(), file: "other.rs".into() }, StackBlock::BaseChanged),
    ] {
        let (forge, inputs, preview) = merged_and_rebased();
        forge.with(|w| w.apply(change.clone()));
        let result = block_on(execute(&forge, &scope(2), &preview, inputs.get(), NOW));
        assert!(matches!(&result, OpResult::Refused(b) if b.contains(&expected)), "{change:?} → {result:?}");
        assert_eq!(forge.effects().retargets, 0);
    }
    let (forge, inputs, preview) = merged_and_rebased();
    forge.with(|w| w.account = "other-user".into());
    let result = block_on(execute(&forge, &scope(2), &preview, inputs.get(), NOW));
    assert!(matches!(&result, OpResult::Refused(b) if matches!(b[0], StackBlock::AccountChanged { .. })));
    let other_profile = StackScope::new(&pr(2), ACCOUNT, "autre-profil").unwrap();
    let result = block_on(execute(&forge, &other_profile, &preview, inputs.get(), NOW));
    assert!(matches!(&result, OpResult::Refused(b) if matches!(b[0], StackBlock::Scope(_))));
    let mut tampered = preview.clone();
    tampered.kind = OpKind::Retarget { to_base_ref: "release".into() };
    let result = block_on(execute(&forge, &scope(2), &tampered, inputs.get(), NOW));
    assert_eq!(result, OpResult::Refused(vec![StackBlock::FingerprintMismatch]));
    assert_eq!(forge.effects().retargets, 0);
}

#[test]
fn us18_reponse_perdue_a_verifier_puis_relecture_sans_second_effet() {
    let (forge, inputs, preview) = merged_and_rebased();
    forge.with(|w| w.faults.lose_reply = true);
    let result = block_on(execute(&forge, &scope(2), &preview, inputs.get(), NOW));
    assert!(result.unsettled(), "{result:?}");
    assert_eq!(forge.effects().retargets, 1);
    forge.with(|w| w.faults.lose_reply = false);
    let settled = block_on(reconcile(&forge, &scope(2), &preview, NOW + 1));
    assert!(matches!(settled, OpResult::Done(_)), "{settled:?}");
    assert_eq!(forge.effects().retargets, 1, "la relecture n'envoie rien");
    // Un second envoi du même aperçu est refusé : la pile a changé.
    let again = block_on(execute(&forge, &scope(2), &preview, inputs.get(), NOW + 2));
    assert!(matches!(again, OpResult::Refused(_)));
    assert_eq!(forge.effects().retargets, 1);
}

#[test]
fn us18_relecture_sans_effet_donne_non_applique() {
    let (forge, _inputs, preview) = merged_and_rebased();
    assert_eq!(block_on(reconcile(&forge, &scope(2), &preview, NOW)), OpResult::NotApplied);
}

// ---------- création enfant ----------

#[test]
fn us18_creation_enfant_apercu_unique_et_doublon_anticipe() {
    let forge = three();
    let p = project(&read(&forge, 3), Inputs::default().get());
    let step = Step::CreateChild { base: pr(3), head_ref: "stack/d".into() };
    assert!(p.steps.contains(&step));
    let preview = block_on(prepare(&forge, &scope(3), &step, Inputs::default().get(), NOW)).unwrap();
    assert!(preview.confirmable(), "{:?}", preview.blocks);
    assert_eq!(preview.base_ref_after, "stack/c");
    assert_eq!(preview.after.files, vec!["src/d.rs".to_string()]);
    let done = block_on(execute(&forge, &scope(3), &preview, Inputs::default().get(), NOW));
    let OpResult::Done(receipt) = done else { panic!("{done:?}") };
    assert!(matches!(receipt.kind, ReceiptKind::ChildCreated { ref child, .. } if child.number == 4));
    assert!(forge.with(|w| w.pr(4).unwrap().draft), "toujours en brouillon");
    let again = block_on(execute(&forge, &scope(3), &preview, Inputs::default().get(), NOW + 1));
    assert!(matches!(again, OpResult::Refused(_)), "{again:?}");
    assert_eq!(forge.effects().children, 1);
    // La forge refuse elle aussi un doublon.
    let request = ChildRequest {
        parent: pr(3),
        account: ACCOUNT.into(),
        base_ref: "stack/c".into(),
        expected_base_sha: forge.with(|w| w.tip("stack/c")).unwrap(),
        head_ref: "stack/d".into(),
        expected_head_sha: forge.with(|w| w.tip("stack/d")).unwrap(),
        title: "x".into(),
        draft: true,
        fingerprint: "f".into(),
    };
    assert!(matches!(block_on(forge.create_child(&request)), Ok(ChildReply::Refused(_))));
    assert_eq!(forge.effects().children, 1);
}

#[test]
fn us18_une_branche_qui_ne_part_pas_de_la_couche_est_refusee() {
    let forge = three();
    forge.with(|w| {
        w.candidates = vec!["side".into()];
        w.branch("side", "stack/b", &[&["side.rs"]]);
    });
    let step = Step::CreateChild { base: pr(3), head_ref: "side".into() };
    let preview = block_on(prepare(&forge, &scope(3), &step, Inputs::default().get(), NOW)).unwrap();
    assert!(preview.blocks.contains(&StackBlock::NotOnParent));
    assert!(matches!(block_on(execute(&forge, &scope(3), &preview, Inputs::default().get(), NOW)), OpResult::Refused(_)));
    assert_eq!(forge.effects().children, 0);
}

// ---------- coupure, lecture incomplète, contrats ----------

#[test]
fn us18_coupure_et_lecture_incomplete_bloquent_sans_effet() {
    let (forge, inputs, preview) = merged_and_rebased();
    forge.with(|w| w.faults.unavailable = true);
    let result = block_on(execute(&forge, &scope(2), &preview, inputs.get(), NOW));
    assert!(matches!(&result, OpResult::Refused(b) if matches!(b[0], StackBlock::Unavailable(_))));
    forge.with(|w| {
        w.faults.unavailable = false;
        w.faults.incomplete = true;
    });
    let p = project(&read(&forge, 2), inputs.get());
    assert!(!p.complete);
    assert!(squash_gate(&p, &pr(2)).unwrap_err().contains(&StackBlock::Incomplete));
    let result = block_on(execute(&forge, &scope(2), &preview, inputs.get(), NOW));
    assert!(matches!(result, OpResult::Refused(_)));
    assert_eq!(forge.effects().retargets, 0);
}

#[test]
fn us18_contrat_de_publication_impose_l_apercu_enfant() {
    let forge = three();
    let p = project(&read(&forge, 3), Inputs::default().get());
    assert_eq!(publication_gate(&p, "stack/c"), Err(vec![StackBlock::ChildPreviewRequired]));
    assert_eq!(publication_gate(&p, "main"), Ok(()));
    let receipt = forge.with(|w| w.squash_merge(1, NOW)).unwrap();
    let inputs = Inputs { squashed: vec![receipt], ..Default::default() };
    let p = project(&read(&forge, 3), inputs.get());
    assert_eq!(publication_gate(&p, "stack/a"), Err(vec![StackBlock::ParentMerged { parent: pr(1) }]));
}

#[test]
fn us18_double_borne_a_automation_et_harness_simule() {
    assert!(mock_requested_with(true, Some("mock"), Some("stack"), None));
    assert!(mock_requested_with(true, Some("mock"), None, Some("trois")));
    assert!(!mock_requested_with(false, Some("mock"), Some("stack"), Some("trois")));
    assert!(!mock_requested_with(true, None, Some("stack"), Some("trois")));
    assert!(!mock_requested_with(true, Some("kernel"), Some("stack"), None));
    assert!(!mock_requested_with(true, Some("mock"), Some("review"), Some("deux")));
}

#[test]
fn us18_portee_et_libelles_en_anglais_puis_francais() {
    assert_eq!(StackScope::new(&pr(3), "", "p"), Err(StackBlock::Scope("The GitHub account is unknown".into())));
    let mut other = pr(3);
    other.host = "example.com".into();
    assert_eq!(StackScope::new(&other, ACCOUNT, "p"), Err(StackBlock::Host));
    let blocks = [
        StackBlock::Failing,
        StackBlock::ParentOpen { parent: pr(1) },
        StackBlock::AncestorBlocked { ancestor: pr(1), cause: Box::new(StackBlock::Failing) },
        StackBlock::Uncertain,
        StackBlock::RewriteRequired { reintroduced: 2 },
        StackBlock::NeedsRevalidation { parent: pr(1) },
        StackBlock::Duplicate { pr: Some(pr(4)) },
    ];
    for block in blocks {
        let en = with_language(Language::English, || block.text());
        let fr = with_language(Language::French, || block.text());
        assert!(!en.is_empty() && !fr.is_empty() && en != fr, "{block:?}");
    }
    assert!(with_language(Language::French, production_refusal).contains("GitHub"));
}

// ---------- production : lectures seulement, double `gh` strict sur disque ----------

/// Un `gh` simulé : chaque chemin lu correspond à un fichier `HTTP/…` d'un dossier temporaire
/// neuf ; un autre chemin ou un autre programme est consigné et reçoit 404.
struct DiskGh {
    dir: tempfile::TempDir,
    unexpected: Arc<Mutex<Vec<String>>>,
    seen: Arc<Mutex<Vec<String>>>,
}

/// Le fichier d'un chemin tel que GitHub le lit (`%XX` décodé) : `head=acme:stack/a` et
/// `head=acme%3Astack%2Fa` (US75) sont la même requête.
fn file_of(endpoint: &str) -> String {
    decode(endpoint).chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect::<String>() + ".http"
}

impl DiskGh {
    fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap(), unexpected: Arc::default(), seen: Arc::default() }
    }

    fn put(&self, endpoint: &str, link_next: bool, body: serde_json::Value) {
        let link = if link_next { "link: <https://api.github.com/x?page=2>; rel=\"next\"\r\n" } else { "" };
        let text = format!("HTTP/2.0 200 OK\r\ncontent-type: application/json\r\n{link}\r\n{body}");
        std::fs::write(self.dir.path().join(file_of(endpoint)), text).unwrap();
    }

    fn forge(&self) -> GhStackForge {
        let dir = self.dir.path().to_path_buf();
        let unexpected = self.unexpected.clone();
        let seen = self.seen.clone();
        let runner = ForgeDouble(Arc::new(move |request: &ExecRequest| {
            let args: Vec<&str> = request.args.iter().map(String::as_str).collect();
            let ok_shape = request.program == "gh-double"
                && matches!(args.as_slice(), ["api", "--method", "GET", "--hostname", "github.com", "--include", _]);
            let endpoint = args.last().copied().unwrap_or_default().to_string();
            seen.lock().unwrap().push(endpoint.clone());
            let path = dir.join(file_of(&endpoint));
            match (ok_shape, std::fs::read(&path)) {
                (true, Ok(stdout)) => ExecOutput { stdout, stderr: Vec::new(), code: Some(0), timed_out: false, cancelled: false },
                _ => {
                    unexpected.lock().unwrap().push(format!("{} {}", request.program, args.join(" ")));
                    ExecOutput {
                        stdout: b"HTTP/2.0 404 Not Found\r\n\r\n{}".to_vec(),
                        stderr: Vec::new(),
                        code: Some(1),
                        timed_out: false,
                        cancelled: false,
                    }
                }
            }
        }));
        GhStackForge::with_runner(Arc::new(runner), ForgeTools { gh: "gh-double".into(), git: "git-double".into(), glab: Default::default() })
    }
}

fn sha_of(n: u8) -> String {
    format!("{:040x}", 0xabc0_0000_u64 + n as u64)
}

// Fabrique de test qui pose un à un les champs d'une PR GitHub : ses appels se lisent en table, une structure les alourdirait.
#[allow(clippy::too_many_arguments)]
fn pull(n: u64, head: &str, head_sha: &str, base: &str, base_sha: &str, state: &str, merged: bool, head_owner: Option<&str>) -> serde_json::Value {
    let head_repo = match head_owner {
        Some(owner) => serde_json::json!({ "name": "app", "owner": { "login": owner } }),
        None => serde_json::Value::Null,
    };
    serde_json::json!({
        "number": n, "title": format!("Couche {n}\u{202E}"), "state": state, "draft": false,
        "merged_at": if merged { serde_json::json!("2026-12-01T00:00:00Z") } else { serde_json::Value::Null },
        "merge_commit_sha": null,
        "html_url": "https://evil.example/pull",
        "base": { "ref": base, "sha": base_sha, "repo": { "name": "app", "owner": { "login": "acme" } } },
        "head": { "ref": head, "sha": head_sha, "repo": head_repo },
    })
}

fn checks(gh: &DiskGh, head: &str, base: &str, conclusion: &str) {
    gh.put(
        &format!("repos/acme/app/commits/{head}/check-runs?filter=all&per_page=100&page=1"),
        false,
        serde_json::json!({ "total_count": 1, "check_runs": [
            { "id": 11, "name": "test", "head_sha": head, "status": "completed", "conclusion": conclusion }
        ]}),
    );
    gh.put(
        &format!("repos/acme/app/commits/{head}/status?per_page=100&page=1"),
        false,
        serde_json::json!({ "sha": head, "state": "success", "total_count": 0, "statuses": [] }),
    );
    gh.put(&format!("repos/acme/app/branches/{base}"), false, serde_json::json!({ "name": base, "protected": false }));
    gh.put(&format!("repos/acme/app/rules/branches/{base}?per_page=100"), false, serde_json::json!([]));
}

fn stack_fixture(gh: &DiskGh) {
    let (a, b, c) = (sha_of(1), sha_of(2), sha_of(3));
    let main = sha_of(9);
    gh.put("user", false, serde_json::json!({ "login": ACCOUNT }));
    gh.put("repos/acme/app", false, serde_json::json!({ "default_branch": "main" }));
    let pa = pull(1, "stack/a", &a, "main", &main, "open", false, Some("acme"));
    let pb = pull(2, "stack/b", &b, "stack/a", &a, "open", false, Some("acme"));
    let pc = pull(3, "stack/c", &c, "stack/b", &b, "open", false, Some("acme"));
    // Un fork supprimé (dépôt source nul) et une entrée sans révision de base.
    let gone = pull(8, "stack/a", &sha_of(8), "main", &main, "open", false, None);
    let mut broken = pull(6, "x", &sha_of(6), "main", &main, "open", false, Some("acme"));
    broken["base"]["sha"] = serde_json::Value::Null;
    gh.put("repos/acme/app/pulls/3", false, pc.clone());
    gh.put("repos/acme/app/pulls/2", false, pb.clone());
    gh.put("repos/acme/app/pulls/1", false, pa.clone());
    // Une première page pleine (100 PR), dont 98 sans rapport, puis la dernière.
    let mut first: Vec<serde_json::Value> = (100u64..198)
        .map(|n| pull(n, &format!("other-{n}"), &format!("{:040x}", 0xdef0_0000_u64 + n), "main", &main, "open", false, Some("acme")))
        .collect();
    first.push(pc);
    first.push(gone);
    gh.put("repos/acme/app/pulls?state=open&per_page=100&page=1", true, serde_json::Value::Array(first));
    gh.put("repos/acme/app/pulls?state=open&per_page=100&page=2", false, serde_json::json!([pb, pa, broken]));
    checks(gh, &a, "main", "failure");
    checks(gh, &b, "stack/a", "success");
    checks(gh, &c, "stack/b", "success");
}

#[test]
fn us18_lecture_github_paginee_stricte_et_en_lecture_seule() {
    let gh = DiskGh::new();
    stack_fixture(&gh);
    let forge = gh.forge();
    assert_eq!(forge.capabilities(), StackCapabilities { conditional_retarget: false, create_child: false });
    let reading = read(&forge, 3);
    assert!(gh.unexpected.lock().unwrap().is_empty(), "{:?}", gh.unexpected.lock().unwrap());
    assert!(!reading.complete, "l'entrée illisible rend la liste incomplète");
    assert_eq!(reading.default_branch, "main");
    let a = reading.layer(&pr(1)).unwrap();
    assert_eq!(a.verdict, Verdict::Failing);
    assert_eq!(a.url, "https://github.com/acme/app/pull/1", "l'adresse vient de la référence, jamais de la réponse");
    assert!(!a.title.contains('\u{202E}'));
    assert!(reading.layer(&pr(8)).is_some_and(|l| l.head_owner.is_none() && !l.same_repo_head()));
    assert!(reading.layer(&pr(6)).is_none());
    let p = project(&reading, Inputs::default().get());
    assert_eq!(keys(&p.chain), vec![1, 2, 3]);
    assert!(squash_gate(&p, &pr(3)).is_err());
    // Le fork supprimé homonyme ne crée aucune ambiguïté.
    assert_eq!(layer(&p, 2).link, Link::Parent { pr: pr(1), provenance: Provenance::Declared });
    let seen = gh.seen.lock().unwrap().clone();
    assert!(seen.iter().filter(|e| *e == "user").count() >= 2, "le compte est relu en fin de lecture");
    assert!(seen.len() as u32 <= github::MAX_CALLS);
}

#[test]
fn us18_lecture_github_compte_change_et_ecritures_refusees() {
    let gh = DiskGh::new();
    stack_fixture(&gh);
    gh.put("user", false, serde_json::json!({ "login": "other-user" }));
    let forge = gh.forge();
    assert_eq!(block_on(forge.read(&scope(3), NOW)), StackOutcome::AccountChanged("other-user".into()));
    let request = RetargetRequest {
        pr: pr(2),
        account: ACCOUNT.into(),
        expected_head_sha: sha_of(2),
        expected_base_ref: "stack/a".into(),
        to_base_ref: "main".into(),
        fingerprint: "f".into(),
    };
    assert_eq!(block_on(forge.retarget(&request)), Err(StackForgeError::Unsupported(production_refusal())));
    let seen_before = gh.seen.lock().unwrap().len();
    let _ = block_on(forge.retarget(&request));
    assert_eq!(gh.seen.lock().unwrap().len(), seen_before, "aucune commande pour une écriture");
}

#[test]
fn us18_production_apercu_exact_mais_confirmation_refusee() {
    let gh = DiskGh::new();
    stack_fixture(&gh);
    let (a, b) = (sha_of(1), sha_of(2));
    // A fusionnée : liste ouverte sans A, A relue fermée et fusionnée par sa branche qualifiée.
    gh.put("repos/acme/app/pulls?state=open&per_page=100&page=1", false, serde_json::json!([
        pull(3, "stack/c", &sha_of(3), "stack/b", &b, "open", false, Some("acme")),
        pull(2, "stack/b", &b, "stack/a", &a, "open", false, Some("acme")),
    ]));
    gh.put("repos/acme/app/pulls?state=closed&head=acme:stack/a&per_page=10", false, serde_json::json!([
        pull(1, "stack/a", &a, "main", &sha_of(9), "closed", true, Some("acme")),
    ]));
    gh.put(&format!("repos/acme/app/compare/stack/a...{b}?per_page=100&page=1"), false, serde_json::json!({
        "ahead_by": 1, "behind_by": 0, "total_commits": 1,
        "commits": [{ "sha": b }], "files": [{ "filename": "src/b.rs" }],
    }));
    gh.put(&format!("repos/acme/app/compare/main...{b}?per_page=100&page=1"), false, serde_json::json!({
        "ahead_by": 3, "behind_by": 1, "total_commits": 3,
        "commits": [{ "sha": sha_of(21) }, { "sha": a }, { "sha": b }],
        "files": [{ "filename": "src/a.rs" }, { "filename": "src/b.rs" }],
    }));
    let forge = gh.forge();
    let receipt = SquashReceipt {
        pr: pr(1),
        account: ACCOUNT.into(),
        base_ref: "main".into(),
        base_sha_before: sha_of(9),
        head_sha: a.clone(),
        merged_commit: sha_of(30),
            merge_commit: None,
        path: crate::session_panel::pr_ci::squash::SquashPath::Direct,
        source_ref: "stack/a".into(),
        source_kept: true,
        at_ms: NOW,
    };
    let inputs = Inputs { squashed: vec![receipt], ..Default::default() };
    let step = Step::Retarget { pr: pr(2), to_base_ref: "main".into() };
    let preview = block_on(prepare(&forge, &scope(2), &step, inputs.get(), NOW)).unwrap();
    assert!(gh.unexpected.lock().unwrap().is_empty(), "{:?}", gh.unexpected.lock().unwrap());
    assert_eq!(preview.added_files, vec!["src/a.rs".to_string()]);
    assert_eq!(preview.reintroduced.len(), 2);
    assert!(preview.blocks.contains(&StackBlock::RewriteRequired { reintroduced: 2 }));
    assert!(preview.blocks.contains(&StackBlock::Unsupported(production_refusal())));
    assert!(matches!(block_on(execute(&forge, &scope(2), &preview, inputs.get(), NOW)), OpResult::Refused(_)));
}

#[test]
fn us18_raccord_branche_par_defaut_engagee_dans_une_pr() {
    let mut reading = read(&three(), 2);
    reading.default_branch = "stack/a".into();
    let projection = project(&reading, Inputs::default().get());
    assert_eq!(layer(&projection, 2).link.parent(), Some(&pr(1)));
    assert!(squash_gate(&projection, &pr(2)).is_err());
}

#[test]
fn us18_raccord_changement_entre_detail_et_liste() {
    let gh = DiskGh::new();
    stack_fixture(&gh);
    let list = "repos/acme/app/pulls?state=open&per_page=100&page=1";
    let p = pull(1, "stack/a", &sha_of(1), "main", &sha_of(9), "open", false, Some("acme"));
    gh.put(list, false, serde_json::json!([p]));
    let forge = gh.forge();
    assert!(read(&forge, 1).complete);
    let moved = pull(1, "stack/a", &sha_of(2), "main", &sha_of(9), "open", false, Some("acme"));
    for body in [serde_json::json!([moved]), serde_json::json!([])] {
        gh.put(list, false, body);
        let reading = read(&forge, 1);
        assert!(!reading.complete);
        assert!(squash_gate(&project(&reading, Inputs::default().get()), &pr(1)).is_err());
    }
}

// ---------- US75 : valeurs littérales pour `gh api` ----------

/// Ce que `gh api` réécrirait dans un chemin (constaté sur gh 2.106.1).
fn rewritten_by_gh(endpoint: &str) -> bool {
    [":owner", ":repo", ":branch", "{owner}", "{repo}", "{branch}"].iter().any(|p| endpoint.contains(p))
}

/// Ce que GitHub lit d'une requête : `%XX` décodé.
fn decode(text: &str) -> String {
    let (raw, mut bytes, mut i) = (text.as_bytes(), Vec::new(), 0);
    while i < raw.len() {
        if raw[i] == b'%' {
            bytes.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(bytes).unwrap()
}

/// La recherche de l'ancêtre fermé de la PR 2, dont la base est `base`.
fn ancestor_search_of(base: &str) -> Vec<String> {
    let gh = DiskGh::new();
    gh.put("user", false, serde_json::json!({ "login": ACCOUNT }));
    gh.put("repos/acme/app", false, serde_json::json!({ "default_branch": "main" }));
    let pb = pull(2, "stack/b", &sha_of(2), base, &sha_of(1), "open", false, Some("acme"));
    gh.put("repos/acme/app/pulls/2", false, pb.clone());
    gh.put("repos/acme/app/pulls?state=open&per_page=100&page=1", false, serde_json::json!([pb]));
    let _ = block_on(gh.forge().read(&scope(2), NOW));
    let seen = gh.seen.lock().unwrap().clone();
    seen.into_iter().filter(|e| e.contains("state=closed")).collect()
}

/// US75 · Pour une base ordinaire, GitHub reçoit la même requête qu'avant (`%3A` et `%2F`
/// décodés), et le double reconnaît encore la forme d'avant.
#[test]
fn us75_la_recherche_d_ancetre_d_une_base_ordinaire_est_inchangee() {
    for (base, before) in [
        ("stack/a", "repos/acme/app/pulls?state=closed&head=acme:stack/a&per_page=10"),
        ("feat/été", "repos/acme/app/pulls?state=closed&head=acme:feat/%C3%A9t%C3%A9&per_page=10"),
        ("a?b#c&d", "repos/acme/app/pulls?state=closed&head=acme:a%3Fb%23c%26d&per_page=10"),
    ] {
        let sent = ancestor_search_of(base);
        assert_eq!(sent.len(), 1, "{base}: {sent:?}");
        assert_eq!(decode(&sent[0]), decode(before), "{base}");
        assert_eq!(file_of(&sent[0]), file_of(before), "le double lit le même fichier pour les deux formes");
    }
}

/// US75 · Une base nommée `branch`, `owner`, `repo` ou `x{repo}` part littérale.
#[test]
fn us75_la_recherche_d_ancetre_d_une_base_au_nom_piege_reste_litterale() {
    for base in ["branch", "owner", "repo", "x{repo}"] {
        let sent = ancestor_search_of(base);
        assert_eq!(sent.len(), 1, "{base}: {sent:?}");
        assert!(!rewritten_by_gh(&sent[0]), "{base}: {}", sent[0]);
        assert!(!sent[0].contains([':', '{', '}']), "{base}: {}", sent[0]);
        assert_eq!(decode(&sent[0]), format!("repos/acme/app/pulls?state=closed&head=acme:{base}&per_page=10"));
    }
}

#[test]
fn crs_a05_tete_qualifiee_avant_le_rejet_de_la_couche() {
    let gh = DiskGh::new();
    stack_fixture(&gh);
    let heads = Arc::new(Mutex::new(Vec::new()));
    let log = heads.clone();
    let forge = ObservedStack {
        inner: Arc::new(gh.forge()),
        observations: Arc::new(move |signal| {
            if let ForgeObservation::Head(pr, account, sha) = signal {
                assert_eq!(account, ACCOUNT);
                log.lock().unwrap().push((pr.number, sha));
            }
        }),
    };
    let reading = read(&forge, 3);
    assert!(!reading.complete && reading.layer(&pr(6)).is_none());
    // L'absence de SHA de base empêche le calcul de la pile, pas le constat de tête.
    assert!(heads.lock().unwrap().contains(&(6, sha_of(6))));
    assert!(gh.unexpected.lock().unwrap().is_empty());
}
