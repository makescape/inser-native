//! T083 · Intention liée à la révision attendue, revalidation, sérialisation des envois,
//! conservation après échec et relance, rapprochement. Double scripté en mémoire : aucune
//! commande, aucun réseau, aucun compte.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc;

use inser_core::session_panel::pr_ci::squash::{
    Allowance, ChecksView, ForgeError, ForgeRefusal, Gate, MergeReply, MergeRequest, Permission, QueueEntry,
    QueueReply, QueueRequest, RemoteState, Requirement, RulesView, SquashPath,
};
use inser_core::session_panel::pr_discussions::Mergeability;
use inser_core::session_panel::pr_link::PrRef;

use super::*;

const NOW: i64 = 1_800_000_000_000;
const HEAD: &str = "cccccccccccccccccccccccccccccccccccccc03";
const HEAD2: &str = "cccccccccccccccccccccccccccccccccccccc04";
const BASE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa01";
const SQUASHED: &str = "dddddddddddddddddddddddddddddddddddddd01";

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    futures::executor::block_on(f)
}

fn scope() -> SquashScope {
    SquashScope::new(
        &PrRef::github("acme", "app", 12).unwrap(),
        "synth-user",
        "task-a",
        "profil-test",
    )
    .unwrap()
}

fn open_view() -> ForgeView {
    ForgeView {
        host: "github.com".into(),
        account: "synth-user".into(),
        pr: PrRef::github("acme", "app", 12).unwrap(),
        state: RemoteState::Open,
        draft: false,
        head_sha: HEAD.into(),
        head_ref: "inser/task-a".into(),
        source_exists: true,
        base_ref: "main".into(),
        base_sha: BASE.into(),
        commits: 3,
        mergeable: Mergeability::Mergeable,
        reviews: Gate::Satisfied,
        threads: Gate::Satisfied,
        checks: ChecksView {
            gate: Gate::Satisfied,
            tested_sha: Some(HEAD.into()),
        },
        rules: RulesView {
            revision: "rules-1".into(),
            squash: Allowance::Allowed,
            queue: Requirement::NotRequired,
            unknown: vec![],
        },
        permission: Permission::Allowed,
        lab: None,
        message: SquashMessage {
            title: "Session acme (#12)".into(),
            body: "* commit 1\n* commit 2\n* commit 3".into(),
            configurable: true,
        },
        queue: None,
    }
}

fn caps() -> Capabilities {
    Capabilities {
        conditional_head: true,
        atomic_base: true,
        queue_squash_head: true,
        configurable_message: true,
    }
}

/// Ce que fait le double à la mutation.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Behaviour {
    Merge,
    MergeLost,
    Refuse,
    Queue,
}

/// Signal d'entrée dans la mutation et permission de continuer.
type Pause = (Mutex<mpsc::Sender<()>>, Mutex<mpsc::Receiver<()>>);

struct Script {
    view: Mutex<ForgeView>,
    behaviour: Behaviour,
    mutations: Mutex<u32>,
    reads: Mutex<u32>,
    /// Ce que la lecture rend à la place de la vue.
    fails: Option<ForgeError>,
    /// Signale l'entrée dans la mutation puis attend la permission de continuer.
    gate: Option<Pause>,
}

impl Script {
    fn new(behaviour: Behaviour) -> Self {
        Self {
            view: Mutex::new(open_view()),
            behaviour,
            mutations: Mutex::new(0),
            reads: Mutex::new(0),
            fails: None,
            gate: None,
        }
    }

    fn merged(&self) {
        self.view.lock().state = RemoteState::Merged {
            commit: SQUASHED.into(),
            parents: vec![BASE.into()],
        };
    }
}

/// Forme désucrée de `#[async_trait]` (la crate n'en dépend pas).
type Reply<'a, T> = Pin<Box<dyn Future<Output = Result<T, ForgeError>> + Send + 'a>>;

impl SquashForge for Script {
    fn capabilities(&self) -> Capabilities {
        caps()
    }
    fn observe<'a, 'b, 'c>(&'a self, _: &'b SquashScope) -> Reply<'c, ForgeView>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        *self.reads.lock() += 1;
        let view = self.fails.clone().map_or_else(|| Ok(self.view.lock().clone()), Err);
        Box::pin(async move { view })
    }
    fn merge_squash<'a, 'b, 'c>(&'a self, request: &'b MergeRequest) -> Reply<'c, MergeReply>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        Box::pin(async move { self.merge(request) })
    }
    fn enqueue_squash<'a, 'b, 'c>(&'a self, request: &'b QueueRequest) -> Reply<'c, QueueReply>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        Box::pin(async move { self.enqueue(request) })
    }
}

impl Script {
    fn merge(&self, request: &MergeRequest) -> Result<MergeReply, ForgeError> {
        assert_eq!(
            (
                request.merge_method,
                request.expected_head_sha.as_str(),
                request.expected_base_sha.as_str()
            ),
            ("squash", HEAD, BASE)
        );
        let sent = {
            let mut mutations = self.mutations.lock();
            *mutations += 1;
            *mutations
        };
        if let Some((entered, release)) = &self.gate {
            // Un second envoi échoue aussitôt au lieu de bloquer le test, sans délai à deviner :
            // une machine chargée peut mettre plus de cinq secondes à libérer le premier.
            assert_eq!(sent, 1, "un second envoi est entré dans la forge");
            entered.lock().send(()).unwrap();
            // Le test libère l'envoi, ou s'arrête et ferme le canal : rien ne reste bloqué.
            release
                .lock()
                .recv()
                .expect("le test s'est arrêté avant de libérer l'envoi");
        }
        match self.behaviour {
            Behaviour::Merge => {
                self.merged();
                Ok(MergeReply::Merged {
                    commit: SQUASHED.into(),
                })
            }
            Behaviour::MergeLost => {
                self.merged();
                Err(ForgeError::Lost("connection reset".into()))
            }
            Behaviour::Refuse => Ok(MergeReply::Refused(ForgeRefusal::SquashNotAllowed)),
            Behaviour::Queue => unreachable!("voie directe interdite en file obligatoire"),
        }
    }
    fn enqueue(&self, request: &QueueRequest) -> Result<QueueReply, ForgeError> {
        assert_eq!(self.behaviour, Behaviour::Queue);
        assert_eq!(request.merge_method, "squash");
        *self.mutations.lock() += 1;
        self.view.lock().queue = Some(QueueEntry {
            head_sha: HEAD.into(),
            position: Some(2),
        });
        Ok(QueueReply::Queued { position: Some(2) })
    }
}

/// Attend que l'envoi de `task` entre dans la forge, sans échéance : l'attente finit à l'entrée,
/// ou échoue dès que l'envoi s'est terminé sans y entrer (refus, panique).
fn entered_or_finished<T>(entered: &mpsc::Receiver<()>, task: &std::thread::JoinHandle<T>) {
    loop {
        match entered.recv_timeout(std::time::Duration::from_millis(20)) {
            Ok(()) => return,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                assert!(!task.is_finished(), "l'envoi s'est terminé sans entrer dans la forge")
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => panic!("la forge a fermé son canal"),
        }
    }
}

fn previewed(desk: &Mutex<SquashDesk>, forge: &Script) -> SquashConsent {
    let view = forge.view.lock().clone();
    desk.lock()
        .preview(&scope(), &view, &caps(), None, NOW)
        .expect("admissible")
}

#[test]
fn squash_actions_appliquer_au_projet_et_fusionner_sur_github_sont_distinctes() {
    assert!(!MergeAction::ApplyToProject.remote());
    assert!(MergeAction::MergeOnGitHub.remote());
    assert_ne!(MergeAction::ApplyToProject, MergeAction::MergeOnGitHub);
}

#[test]
fn squash_intention_confirmee_fusionne_une_fois_et_garde_le_recu() {
    let desk = Mutex::new(SquashDesk::default());
    let forge = Script::new(Behaviour::Merge);
    let consent = previewed(&desk, &forge);
    let result = block_on(confirm(&desk, &forge, &scope(), &consent.fingerprint, NOW + 1));
    assert!(result.merged(), "{result:?}");
    assert_eq!(*forge.mutations.lock(), 1);
    assert_eq!(*forge.reads.lock(), 2, "relue avant et après la mutation");
    assert_eq!(desk.lock().receipts().len(), 1);
    assert_eq!(desk.lock().receipts()[0].merged_commit, SQUASHED);
    // La même empreinte ne repart pas.
    let again = block_on(confirm(&desk, &forge, &scope(), &consent.fingerprint, NOW + 2));
    assert_eq!(again, SquashResult::Refused(vec![Block::FingerprintMismatch]));
    assert_eq!(*forge.mutations.lock(), 1);
}

#[test]
fn squash_nouvelle_tete_invalide_le_consentement() {
    let desk = Mutex::new(SquashDesk::default());
    let forge = Script::new(Behaviour::Merge);
    let consent = previewed(&desk, &forge);
    let mut newer = open_view();
    newer.head_sha = HEAD2.into();
    newer.checks.tested_sha = Some(HEAD2.into());
    let drift = desk.lock().observe(&scope(), &newer, &caps());
    assert!(
        drift.contains(&Block::HeadChanged {
            consented: HEAD.into(),
            current: HEAD2.into()
        }),
        "{drift:?}"
    );
    assert!(desk.lock().intent(&scope()).is_none(), "l'aperçu est retiré");
    let result = block_on(confirm(&desk, &forge, &scope(), &consent.fingerprint, NOW));
    assert_eq!(result, SquashResult::Refused(vec![Block::FingerprintMismatch]));
    assert_eq!(*forge.mutations.lock(), 0);
}

#[test]
fn squash_empreinte_ou_portee_differente_refusee() {
    let desk = Mutex::new(SquashDesk::default());
    let forge = Script::new(Behaviour::Merge);
    previewed(&desk, &forge);
    assert_eq!(
        block_on(confirm(&desk, &forge, &scope(), "autre", NOW)),
        SquashResult::Refused(vec![Block::FingerprintMismatch])
    );
    let consent = desk.lock().intent(&scope()).unwrap().consent.clone();
    let other = SquashScope {
        session: "task-b".into(),
        ..scope()
    };
    assert_eq!(
        block_on(confirm(&desk, &forge, &other, &consent.fingerprint, NOW)),
        SquashResult::Refused(vec![Block::ScopeChanged])
    );
    assert_eq!(*forge.mutations.lock(), 0);
}

#[test]
fn squash_un_seul_envoi_a_la_fois_par_pr_et_compte() {
    let desk = Arc::new(Mutex::new(SquashDesk::default()));
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let mut script = Script::new(Behaviour::Merge);
    script.gate = Some((Mutex::new(entered_tx), Mutex::new(release_rx)));
    let forge = Arc::new(script);
    let consent = previewed(&desk, &forge);
    let first = {
        let (desk, forge, fingerprint) = (desk.clone(), forge.clone(), consent.fingerprint.clone());
        std::thread::spawn(move || block_on(confirm(&desk, forge.as_ref(), &scope(), &fingerprint, NOW)))
    };
    entered_or_finished(&entered_rx, &first);
    // Pendant l'envoi : ni second envoi, ni nouvel aperçu.
    let second = block_on(confirm(&desk, forge.as_ref(), &scope(), &consent.fingerprint, NOW));
    assert_eq!(second, SquashResult::Refused(vec![Block::Busy]));
    let view = forge.view.lock().clone();
    assert_eq!(
        desk.lock().preview(&scope(), &view, &caps(), None, NOW),
        Err(vec![Block::Busy])
    );
    release_tx.send(()).unwrap();
    assert!(first.join().unwrap().merged());
    assert_eq!(*forge.mutations.lock(), 1);
}

#[test]
fn squash_reponse_perdue_verrouille_jusqu_a_la_relecture() {
    let desk = Mutex::new(SquashDesk::default());
    let forge = Script::new(Behaviour::MergeLost);
    let consent = previewed(&desk, &forge);
    let result = block_on(confirm(&desk, &forge, &scope(), &consent.fingerprint, NOW));
    assert!(matches!(result, SquashResult::ToVerify { .. }), "{result:?}");
    // Aucune autre action avant la relecture.
    let view = forge.view.lock().clone();
    assert_eq!(
        desk.lock().preview(&scope(), &view, &caps(), None, NOW),
        Err(vec![Block::MustReconcile])
    );
    assert_eq!(
        block_on(confirm(&desk, &forge, &scope(), &consent.fingerprint, NOW)),
        SquashResult::Refused(vec![Block::MustReconcile])
    );
    assert!(!desk.lock().dismiss(&scope()), "une issue à relire ne s'efface pas");
    // L'intention survit à une relance (sérialisée puis relue).
    let saved = serde_json::to_string(&*desk.lock()).unwrap();
    let desk = Mutex::new(serde_json::from_str::<SquashDesk>(&saved).unwrap());
    let reread = block_on(reconcile(&desk, &forge, &scope(), NOW + 1)).expect("issue à relire");
    let SquashResult::Merged(receipt) = reread else {
        panic!("{reread:?}")
    };
    assert!(receipt.source_kept);
    assert_eq!((*forge.mutations.lock(), desk.lock().receipts().len()), (1, 1));
    assert!(
        block_on(reconcile(&desk, &forge, &scope(), NOW + 2)).is_none(),
        "plus rien à relire"
    );
}

#[test]
fn squash_envoi_interrompu_par_une_fermeture_devient_a_verifier() {
    let mut desk = SquashDesk::default();
    let view = open_view();
    let consent = desk.preview(&scope(), &view, &caps(), None, NOW).unwrap();
    desk.begin(&scope(), &consent.fingerprint, NOW).unwrap();
    let mut desk: SquashDesk = serde_json::from_str(&serde_json::to_string(&desk).unwrap()).unwrap();
    desk.reopen(NOW + 1);
    let intent = desk.intent(&scope()).unwrap();
    assert!(matches!(intent.result(), Some(SquashResult::ToVerify { .. })));
    assert!(intent.locked() && intent.sent == 1);
    // La relecture montre la PR ouverte sur la même tête : rien n'a été appliqué.
    let desk = Mutex::new(desk);
    let forge = Script::new(Behaviour::Merge);
    assert_eq!(
        block_on(reconcile(&desk, &forge, &scope(), NOW + 2)),
        Some(SquashResult::NotApplied)
    );
    assert_eq!(*forge.mutations.lock(), 0);
    // Un nouvel aperçu est alors possible, jamais un renvoi automatique.
    assert!(
        desk.lock()
            .preview(&scope(), &open_view(), &caps(), None, NOW + 3)
            .is_ok()
    );
}

#[test]
fn squash_refus_de_la_forge_garde_le_motif_et_permet_un_nouvel_apercu() {
    let desk = Mutex::new(SquashDesk::default());
    let forge = Script::new(Behaviour::Refuse);
    let consent = previewed(&desk, &forge);
    let result = block_on(confirm(&desk, &forge, &scope(), &consent.fingerprint, NOW));
    assert_eq!(
        result,
        SquashResult::Refused(vec![Block::Forge(ForgeRefusal::SquashNotAllowed)])
    );
    let intent = desk.lock().intent(&scope()).cloned().unwrap();
    assert_eq!(intent.result(), Some(&result));
    assert!(!intent.locked());
    assert!(desk.lock().receipts().is_empty());
    assert!(
        desk.lock()
            .preview(&scope(), &open_view(), &caps(), None, NOW + 1)
            .is_ok()
    );
}

#[test]
fn squash_file_obligatoire_differee_puis_fusionnee_a_la_relecture() {
    let desk = Mutex::new(SquashDesk::default());
    let forge = Script::new(Behaviour::Queue);
    forge.view.lock().rules.queue = Requirement::Required;
    let consent = previewed(&desk, &forge);
    assert_eq!(consent.path, SquashPath::Queue);
    let result = block_on(confirm(&desk, &forge, &scope(), &consent.fingerprint, NOW));
    assert!(
        matches!(result, SquashResult::Queued { position: Some(2), .. }),
        "{result:?}"
    );
    assert!(desk.lock().intent(&scope()).unwrap().locked());
    assert!(desk.lock().receipts().is_empty(), "en file n'est pas fusionnée");
    assert!(matches!(
        block_on(reconcile(&desk, &forge, &scope(), NOW + 1)),
        Some(SquashResult::Queued { .. })
    ));
    {
        let mut view = forge.view.lock();
        view.queue = None;
        view.state = RemoteState::Merged {
            commit: SQUASHED.into(),
            parents: vec!["ffffffffffffffffffffffffffffffffffffff09".into()],
        };
    }
    let SquashResult::Merged(receipt) = block_on(reconcile(&desk, &forge, &scope(), NOW + 2)).unwrap() else {
        panic!()
    };
    assert_eq!(receipt.path, SquashPath::Queue);
    assert_eq!((*forge.mutations.lock(), desk.lock().receipts().len()), (1, 1));
}

#[test]
fn squash_la_branche_source_et_le_nombre_de_commits_font_partie_de_la_confirmation() {
    for branch in [true, false] {
        let forge = Script::new(Behaviour::Merge);
        let desk = Mutex::new(SquashDesk::default());
        let shown = previewed(&desk, &forge);
        if branch {
            forge.view.lock().head_ref = "autre".into();
        } else {
            forge.view.lock().commits += 1;
        }
        let result = block_on(confirm(&desk, &forge, &scope(), &shown.fingerprint, NOW));
        assert!(matches!(result, SquashResult::Refused(_)), "{result:?}");
        assert_eq!(*forge.mutations.lock(), 0);
    }
}

#[test]
fn squash_journal_redemarrage_entre_envoi_et_accuse_et_relecture_sur_une_autre_session() {
    use crate::persist::Storage;
    let dir = tempfile::tempdir().unwrap();
    let forge = Script::new(Behaviour::MergeLost);
    let first = journal::Journal::new(Storage::dir(dir.path()), scope());
    let shown = block_on(first.review(&forge, NOW)).unwrap();
    assert!(first.reopen(NOW).unwrap().is_none());
    let outcome = block_on(first.send(&forge, &shown, NOW + 1)).unwrap();
    assert!(outcome.locked());
    drop(first);
    let mut other = scope();
    other.session = "task-b".into();
    let second = journal::Journal::new(Storage::dir(dir.path()), other.clone());
    assert!(second.reopen(NOW + 2).unwrap().unwrap().locked());
    assert!(block_on(second.send(&forge, &shown, NOW + 2)).is_err());
    assert_eq!(
        block_on(second.review(&forge, NOW + 2)),
        Err(vec![Block::MustReconcile])
    );
    other.account = "autre".into();
    assert!(
        journal::Journal::new(Storage::dir(dir.path()), other)
            .reopen(NOW + 2)
            .is_err()
    );
    let receipt = block_on(second.reread(&forge, NOW + 3)).unwrap();
    assert!(receipt.result().unwrap().merged());
    assert_eq!(second.reopen(NOW + 4).unwrap(), Some(receipt));
    assert_eq!(*forge.mutations.lock(), 1);
}

#[test]
fn squash_journal_expiration_stockage_refuse_et_accord_ancien_ne_provoquent_aucun_renvoi() {
    use crate::persist::Storage;
    let dir = tempfile::tempdir().unwrap();
    let store = Storage::dir(dir.path());
    let forge = Script::new(Behaviour::Refuse);
    let journal = journal::Journal::new(store.clone(), scope());
    assert!(block_on(journal::Journal::new(Storage::memory(), scope()).review(&forge, NOW)).is_err());
    let shown = block_on(journal.review(&forge, NOW)).unwrap();
    assert!(block_on(journal.send(&forge, &shown, NOW + 900_000)).is_err());
    assert!(block_on(journal.send(&forge, &shown, NOW - 1)).is_err());
    store.set_failing(Some("disque plein"));
    assert!(block_on(journal.send(&forge, &shown, NOW + 1)).is_err());
    assert_eq!(*forge.mutations.lock(), 0);
    store.set_failing(None);
    let outcome = block_on(journal.send(&forge, &shown, NOW + 2)).unwrap();
    assert!(!outcome.locked());
    assert!(block_on(journal.send(&forge, &shown, NOW + 3)).is_err());
    assert_eq!(*forge.mutations.lock(), 1);
    let file = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|f| f.extension().is_some_and(|e| e == "json"))
        .unwrap();
    std::fs::write(file, "{").unwrap();
    assert!(journal.reopen(NOW + 4).is_err());
    assert!(block_on(journal.review(&forge, NOW + 4)).is_err());
    assert_eq!(*forge.mutations.lock(), 1);
}

#[test]
fn squash_journal_deux_fenetres_et_panne_apres_la_mutation() {
    use crate::persist::Storage;
    let dir = tempfile::tempdir().unwrap();
    let store = Storage::dir(dir.path());
    let (enter, entered) = mpsc::channel();
    let (release, proceed) = mpsc::channel();
    let mut forge = Script::new(Behaviour::Merge);
    forge.gate = Some((Mutex::new(enter), Mutex::new(proceed)));
    let forge = Arc::new(forge);
    let first = journal::Journal::new(store.clone(), scope());
    let second = journal::Journal::new(Storage::dir(dir.path()), scope());
    let shown = block_on(first.review(&*forge, NOW)).unwrap();
    let local = forge.clone();
    let preview = shown.clone();
    let task = std::thread::spawn(move || block_on(first.send(&*local, &preview, NOW + 1)));
    entered_or_finished(&entered, &task);
    assert!(second.reopen(NOW + 1).is_err());
    assert!(block_on(second.send(&*forge, &shown, NOW + 1)).is_err());
    store.set_failing(Some("interruption"));
    release.send(()).unwrap();
    assert!(task.join().unwrap().is_err());
    assert!(matches!(
        second.reopen(NOW + 2).unwrap().unwrap().stage,
        Stage::Settled(SquashResult::ToVerify { .. })
    ));
    assert!(
        block_on(second.reread(&*forge, NOW + 3))
            .unwrap()
            .result()
            .unwrap()
            .merged()
    );
    assert_eq!(*forge.mutations.lock(), 1);
}

/// DEV-INS-102 · L'échéance que la vue montre est celle que le journal contrôle à l'envoi : un
/// récapitulatif encore valide passe, le même à l'échéance est refusé sans aucune mutation.
#[test]
fn squash_echeance_de_l_apercu_celle_que_le_journal_controle() {
    use crate::persist::Storage;
    let forge = Script::new(Behaviour::Refuse);
    let dir = tempfile::tempdir().unwrap();
    let journal = journal::Journal::new(Storage::dir(dir.path()), scope());
    let shown = block_on(journal.review(&forge, NOW)).unwrap();
    let at = shown.expires_at_ms().expect("un aperçu a une échéance");
    assert!(at > NOW);
    assert!(!shown.expired(NOW) && !shown.expired(at - 1));
    assert!(shown.expired(at) && shown.expired(at + 1));
    inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
        assert_eq!(block_on(journal.send(&forge, &shown, at)).unwrap_err(), "Relis un récapitulatif à jour avant de confirmer.");
    });
    assert_eq!(*forge.mutations.lock(), 0, "l'échéance atteinte, rien n'est envoyé");
    let outcome = block_on(journal.send(&forge, &shown, at - 1)).unwrap();
    assert_eq!(*forge.mutations.lock(), 1, "juste avant l'échéance, le journal accepte");
    // Une issue réglée n'a plus d'échéance : seul un aperçu en porte une.
    assert_eq!(outcome.expires_at_ms(), None);
    assert!(!outcome.expired(at + 1));
}

// ---------- US66 · la tête relue pendant que le récapitulatif est ouvert ----------

mod us66_tete {
    use std::time::{Duration, Instant};

    use inser_core::session_panel::pr_ci::squash::{ForgeError, HeadRead, HeadReadError};

    use super::super::{Divergence, HEAD_CHECK_GAP, HEAD_HOLD_MAX, HeadCheck, HeadShown, HeadState, HeadWait};
    use super::*;

    fn summary() -> SquashConsent {
        let mut desk = SquashDesk::default();
        desk.preview(&scope(), &open_view(), &caps(), None, NOW).expect("aperçu")
    }

    fn read(head: &str) -> Result<HeadRead, HeadReadError> {
        Ok(HeadRead { head_sha: head.into(), head_ref: "inser/task-a".into(), base_ref: "main".into(), open: true, draft: false, wait_ms: None })
    }

    fn down(wait_ms: Option<u64>) -> Result<HeadRead, HeadReadError> {
        Err(HeadReadError { error: ForgeError::Unavailable("GitHub read limit reached".into()), wait_ms })
    }

    fn after(t0: Instant, s: u64) -> Instant {
        t0 + Duration::from_secs(s)
    }

    /// Rien ne part sans événement : une relecture neuve n'a rien lu et n'attend rien.
    #[test]
    fn us66_rien_n_est_lu_sans_evenement() {
        let check = HeadCheck::new(&summary());
        assert_eq!(check.reads(), 0);
        assert_eq!(check.state(), &HeadState::AsSummarized);
        assert!(check.allows_confirm());
        assert_eq!(check.wait(Instant::now()), None);
    }

    /// Une seule relecture en vol ; 30 s entre deux départs, quel que soit le geste.
    #[test]
    fn us66_une_relecture_en_vol_et_30_s_entre_deux() {
        let t0 = Instant::now();
        let mut check = HeadCheck::new(&summary());
        let ticket = check.begin(t0).expect("premier événement");
        assert_eq!(check.begin(after(t0, 1)), Err(HeadWait::InFlight));
        assert!(check.finish(ticket, read(HEAD), after(t0, 2), NOW));
        assert_eq!(check.state(), &HeadState::Verified { at_ms: NOW });
        assert_eq!(check.begin(after(t0, 10)), Err(HeadWait::Pace(t0 + HEAD_CHECK_GAP)));
        assert_eq!(check.begin(t0 + HEAD_CHECK_GAP - Duration::from_millis(1)), Err(HeadWait::Pace(t0 + HEAD_CHECK_GAP)));
        assert!(check.begin(t0 + HEAD_CHECK_GAP).is_ok());
        assert_eq!(check.reads(), 2);
        assert_eq!(HEAD_CHECK_GAP, Duration::from_secs(30));
    }

    /// Une réponse qui n'est pas celle de la relecture en vol est ignorée.
    #[test]
    fn us66_reponse_d_un_autre_ticket_ignoree() {
        let t0 = Instant::now();
        let mut check = HeadCheck::new(&summary());
        let ticket = check.begin(t0).unwrap();
        assert!(!check.finish(ticket + 1, read(HEAD2), t0, NOW));
        assert!(check.in_flight());
        assert!(check.finish(ticket, read(HEAD), t0, NOW));
        assert!(!check.finish(ticket, read(HEAD2), t0, NOW), "déjà rendue");
        assert!(check.allows_confirm());
    }

    /// Une tête différente : périmé, confirmation refusée, plus rien à relire.
    #[test]
    fn us66_tete_changee_perime() {
        let t0 = Instant::now();
        let mut check = HeadCheck::new(&summary());
        let ticket = check.begin(t0).unwrap();
        check.finish(ticket, read(HEAD2), t0, NOW);
        assert_eq!(check.state(), &HeadState::Stale(Divergence::Head { summarized: HEAD.into(), current: HEAD2.into() }));
        assert!(!check.allows_confirm());
        assert_eq!(check.begin(after(t0, 600)), Err(HeadWait::Stale));
        assert_eq!(check.reads(), 1);
    }

    /// Fermée, fusionnée, brouillon, cible ou source changées : la PR n'est plus celle du
    /// récapitulatif.
    #[test]
    fn us66_pr_changee_perime() {
        let changes: [fn(&mut HeadRead); 5] = [
            |r| r.open = false,
            |r| r.draft = true,
            |r| r.base_ref = "release".into(),
            |r| r.head_ref = "autre".into(),
            |r| r.head_sha = r.head_sha.to_ascii_uppercase(),
        ];
        for (n, change) in changes.into_iter().enumerate() {
            let t0 = Instant::now();
            let mut check = HeadCheck::new(&summary());
            let ticket = check.begin(t0).unwrap();
            let mut r = read(HEAD).unwrap();
            change(&mut r);
            check.finish(ticket, Ok(r), t0, NOW);
            if n == 4 {
                assert!(check.allows_confirm(), "même tête, casse différente : vérifiée");
            } else {
                assert_eq!(check.state(), &HeadState::Stale(Divergence::Pull), "cas {n}");
            }
        }
    }

    /// Une panne après une divergence ne l'efface pas ; une tête revenue non plus.
    #[test]
    fn us66_panne_apres_divergence_reste_perime() {
        let t0 = Instant::now();
        let mut check = HeadCheck::new(&summary());
        let ticket = check.begin(t0).unwrap();
        check.finish(ticket, read(HEAD2), t0, NOW);
        let stale = check.state().clone();
        // Aucun nouveau départ possible ; même une réponse tardive d'un ticket valide ne l'efface pas.
        let mut forced = check.clone();
        forced.flight_for_test(7);
        assert!(forced.finish(7, down(None), t0, NOW));
        assert_eq!(forced.state(), &stale);
        forced.flight_for_test(8);
        assert!(forced.finish(8, read(HEAD), t0, NOW));
        assert_eq!(forced.state(), &stale, "une tête revenue n'efface pas la divergence");
        assert!(!forced.allows_confirm());
    }

    /// Panne : non vérifié, confirmation permise ; le retour du réseau rétablit la vérification.
    #[test]
    fn us66_panne_non_verifie_puis_retour_du_reseau() {
        let t0 = Instant::now();
        let mut check = HeadCheck::new(&summary());
        let ticket = check.begin(t0).unwrap();
        check.finish(ticket, Err(ForgeError::Unavailable("gh: exit code 1".into()).into()), t0, NOW);
        assert_eq!(check.state(), &HeadState::Unverified { reason: "gh: exit code 1".into() });
        assert!(check.allows_confirm());
        let ticket = check.begin(after(t0, 30)).expect("pas d'attente imposée sans quota");
        check.finish(ticket, read(HEAD), after(t0, 31), NOW + 31_000);
        assert_eq!(check.state(), &HeadState::Verified { at_ms: NOW + 31_000 });
    }

    /// L'attente de GitHub est comptée à la réception, pas au départ ; elle prime sur les 30 s
    /// quand elle est plus longue ; plafonnée à une heure.
    #[test]
    fn us66_quota_compte_a_reception_et_plafonne() {
        let t0 = Instant::now();
        let mut check = HeadCheck::new(&summary());
        let ticket = check.begin(t0).unwrap();
        // Réponse reçue 6 s après le départ, Retry-After: 120.
        let received = after(t0, 6);
        check.finish(ticket, down(Some(120_000)), received, NOW);
        assert_eq!(check.wait(after(t0, 30)), Some(HeadWait::Quota(after(t0, 126))));
        assert_eq!(check.begin(after(t0, 125)), Err(HeadWait::Quota(after(t0, 126))));
        assert!(check.begin(after(t0, 126)).is_ok(), "pas avant 126 s, pas après");
        // Une attente plus courte que l'écart : l'écart de 30 s reste.
        let mut check = HeadCheck::new(&summary());
        let ticket = check.begin(t0).unwrap();
        check.finish(ticket, down(Some(5_000)), t0, NOW);
        assert_eq!(check.wait(after(t0, 10)), Some(HeadWait::Pace(after(t0, 30))));
        // Le dernier crédit d'une réponse réussie compte aussi.
        let mut check = HeadCheck::new(&summary());
        let ticket = check.begin(t0).unwrap();
        let mut ok = read(HEAD).unwrap();
        ok.wait_ms = Some(500_000);
        check.finish(ticket, Ok(ok), t0, NOW);
        assert!(check.allows_confirm());
        assert_eq!(check.wait(after(t0, 400)), Some(HeadWait::Quota(after(t0, 500))));
        // Échéance aberrante : une heure au plus.
        let mut check = HeadCheck::new(&summary());
        let ticket = check.begin(t0).unwrap();
        check.finish(ticket, down(Some(10 * 86_400_000)), t0, NOW);
        assert_eq!(check.wait(after(t0, 60)), Some(HeadWait::Quota(t0 + HEAD_HOLD_MAX)));
        assert!(check.begin(t0 + HEAD_HOLD_MAX).is_ok());
    }

    /// Chaque paire d'états : expiré > périmé > non vérifié > vérifié.
    #[test]
    fn us66_priorite_de_chaque_paire() {
        let t0 = Instant::now();
        let fresh = HeadCheck::new(&summary());
        let mut unverified = HeadCheck::new(&summary());
        let t = unverified.begin(t0).unwrap();
        unverified.finish(t, down(None), t0, NOW);
        let mut stale = HeadCheck::new(&summary());
        let t = stale.begin(t0).unwrap();
        stale.finish(t, read(HEAD2), t0, NOW);
        let mut verified = HeadCheck::new(&summary());
        let t = verified.begin(t0).unwrap();
        verified.finish(t, read(HEAD), t0, NOW);
        // Expiré l'emporte sur tout.
        for check in [&fresh, &verified, &unverified, &stale] {
            assert_eq!(check.shown(true), HeadShown::Expired);
        }
        assert_eq!(stale.shown(false), HeadShown::Stale);
        assert_eq!(unverified.shown(false), HeadShown::Unverified);
        assert_eq!((verified.shown(false), fresh.shown(false)), (HeadShown::Verified, HeadShown::Verified));
        // Périmé puis panne : périmé. Panne puis périmé : périmé.
        let mut both = unverified.clone();
        both.flight_for_test(9);
        both.finish(9, read(HEAD2), t0, NOW);
        assert_eq!(both.shown(false), HeadShown::Stale);
        let mut both = stale.clone();
        both.flight_for_test(9);
        both.finish(9, down(None), t0, NOW);
        assert_eq!(both.shown(false), HeadShown::Stale);
        // Vérifié puis panne : non vérifié ; non vérifié puis vérifié : vérifié.
        let mut v = verified.clone();
        v.flight_for_test(9);
        v.finish(9, down(None), t0, NOW);
        assert_eq!(v.shown(false), HeadShown::Unverified);
        let mut u = unverified.clone();
        u.flight_for_test(9);
        u.finish(9, read(HEAD), t0, NOW);
        assert_eq!(u.shown(false), HeadShown::Verified);
        assert!(HeadShown::Expired < HeadShown::Stale && HeadShown::Stale < HeadShown::Unverified && HeadShown::Unverified < HeadShown::Verified);
    }
}

/// La forge a répondu : une demande qui a bougé, ou trop longue, n'est pas une forge illisible.
#[test]
fn un_refus_de_lecture_garde_ses_mots() {
    use crate::persist::Storage;
    let moved = "The merge request changed during the check. Read it again.";
    let journal = journal::Journal::new(Storage::memory(), scope());
    let dir = tempfile::tempdir().unwrap();
    let durable = journal::Journal::new(Storage::dir(dir.path()), scope());
    assert!(block_on(journal.review(&Script::new(Behaviour::Merge), NOW)).is_err(), "sans stockage durable, aucun aperçu");
    for (error, wanted) in [
        (ForgeError::Unsupported(moved.into()), moved.to_string()),
        (ForgeError::Unavailable("timeout".into()), "GitHub could not be read: timeout".into()),
        (ForgeError::Forbidden("HTTP 403".into()), "GitHub could not be read: HTTP 403".into()),
    ] {
        let forge = Script { fails: Some(error), ..Script::new(Behaviour::Merge) };
        let blocks = block_on(durable.review(&forge, NOW)).unwrap_err();
        assert_eq!(blocks.iter().map(Block::text).collect::<Vec<_>>(), [wanted]);
    }
}
