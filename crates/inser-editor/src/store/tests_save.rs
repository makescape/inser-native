//! Enregistrement sûr côté store : référence du disque, enregistrements en file, conflits
//! (y compris « Tout enregistrer ») et leur résolution. Logique pure, sans fenêtre ; les
//! écritures elles-mêmes sont testées dans inser-core (`backend::local::save`).

use inser_core::backend::{DiskState, DiskVersion, SaveBase};
use inser_ui::workspace::FileKey;

use super::tabs::{
    CompareBook, CompareOutcome, DiskCheck, DiskRead, DiskText, Pending, SaveBook, Snapshot, classify_check, compare_lease,
    compare_outcome, keep_mine, notice_kind, show_reconnection, upsert_notice,
};
use super::{DiskNotice, NoticeKind};
use crate::model::Eol;

fn snapshot(text: &str) -> Snapshot {
    Snapshot { text: text.into(), eol: Eol::Lf }
}

fn file(name: &str) -> FileKey {
    FileKey::local(format!("/w/{name}"))
}

fn v(text: &str) -> DiskVersion {
    DiskVersion::of(text.as_bytes())
}

fn notice(name: &str, disk: DiskState) -> DiskNotice {
    DiskNotice {
        file: file(name),
        name: name.into(),
        kind: notice_kind(&disk),
        disk,
        reconnected: None,
        save_failed: false,
        hidden: false,
    }
}

#[test]
fn unknown_reference_never_overwrites() {
    let book = SaveBook::default();
    // Sans version lue, un fichier présent est un conflit, jamais écrasé.
    assert_eq!(book.base(&file("a")), SaveBase::Missing);
    assert!(!book.base(&file("a")).accepts(&DiskState::Present(v("x"))));
}

#[test]
fn saves_of_a_file_are_queued_one_at_a_time() {
    let mut book = SaveBook::default();
    let a = file("a");
    let writing = book.begin(&a, snapshot("A")).unwrap();
    // Deux demandes pendant l'écriture : un seul enregistrement rejoué.
    assert!(book.begin(&a, snapshot("B")).is_none());
    let asked = Snapshot { text: "B2\n".into(), eol: Eol::Crlf };
    assert!(book.begin(&a, asked.clone()).is_none());
    // Un autre fichier n'attend pas.
    assert!(book.begin(&file("b"), snapshot("autre")).is_some());
    assert!(book.defer_check(&a));
    let pending = book.finish(&a, &writing).unwrap();
    assert_eq!(pending, Pending { again: Some(asked), recheck: true });
    assert_eq!(pending.again.unwrap().contents(), "B2\r\n");
    // Fini : rien en attente, la comparaison au disque n'est plus reportée.
    assert!(!book.defer_check(&a));
    assert_eq!(book.finish(&a, &writing), None);
    assert!(book.begin(&a, snapshot("C")).is_some());
}

#[test]
fn closing_and_reopening_the_same_path_isolates_in_flight_writes() {
    let mut book = SaveBook::default();
    let a = file("a");
    let old = book.begin(&a, snapshot("A")).unwrap();
    assert!(book.begin(&a, snapshot("B")).is_none());
    book.forget(&a);
    let now = book.begin(&a, snapshot("C")).unwrap();
    assert!(book.begin(&a, snapshot("D")).is_none());
    assert!(book.finish(&a, &old).is_none());
    assert_eq!(book.finish(&a, &now).unwrap().again, Some(snapshot("D")));
}

#[test]
fn resolving_a_conflict_discards_queued_versions_of_the_previous_document() {
    let mut book = SaveBook::default();
    let a = file("a");
    let old = book.begin(&a, snapshot("A")).unwrap();
    assert!(book.begin(&a, snapshot("B")).is_none());
    book.set_base(&a, SaveBase::Version(v("D")));
    assert_eq!(book.finish(&a, &old), Some(Pending::default()));
}

#[test]
fn reference_changes_bump_the_mark() {
    let mut book = SaveBook::default();
    let a = file("a");
    let m0 = book.mark(&a);
    book.set_base(&a, SaveBase::Version(v("1")));
    let m1 = book.mark(&a);
    assert_ne!(m0, m1);
    // Un résultat obtenu sur `m1` est périmé si la référence change entre-temps.
    book.set_base(&file("b"), SaveBase::Missing);
    assert_eq!(book.mark(&a), m1);
    book.set_base(&a, SaveBase::Version(v("2")));
    assert_ne!(book.mark(&a), m1);
    book.forget(&a);
    assert_eq!(book.base(&a), SaveBase::Missing);
    assert_ne!(book.mark(&a), m1);
}

#[test]
fn disk_check_outcomes() {
    let base = SaveBase::Version(v("a\nb\n"));
    let same = DiskRead::Text(DiskText::new("a\nb\n".into()));
    let other = DiskRead::Text(DiskText::new("autre\n".into()));
    // Disque inchangé : rien, quel que soit l'onglet.
    assert_eq!(classify_check(&same, &base, || panic!("unchanged file"), true), DiskCheck::Unchanged);
    // Changé, onglet propre : rechargé ; modifié : conflit, jamais écrasé.
    assert_eq!(classify_check(&other, &base, || Some("a\nb\n".into()), false), DiskCheck::Reload);
    assert_eq!(classify_check(&other, &base, || Some("mien".into()), true), DiskCheck::Notice(NoticeKind::Changed));
    // Le disque a déjà le texte de l'onglet (fins de ligne comprises) : il devient la référence.
    assert_eq!(
        classify_check(&DiskRead::Text(DiskText::new("autre\r\n".into())), &base, || Some("autre\n".into()), true),
        DiskCheck::Adopt
    );
    // Supprimé : avis si l'onglet a des modifications, sinon l'onglet garde son contenu.
    assert_eq!(classify_check(&DiskRead::Missing, &base, || Some("mien".into()), true), DiskCheck::Notice(NoticeKind::Deleted));
    assert_eq!(classify_check(&DiskRead::Missing, &base, || Some("a\nb\n".into()), false), DiskCheck::Keep);
    // Illisible : rien de tranché.
    assert_eq!(classify_check(&DiskRead::Failed("e".into()), &base, || Some("mien".into()), true), DiskCheck::Keep);
    // Recréation choisie (référence « absent ») : toujours absent, rien à dire.
    assert_eq!(classify_check(&DiskRead::Missing, &SaveBase::Missing, || Some("mien".into()), true), DiskCheck::Unchanged);
}

#[test]
fn line_ending_only_change_is_not_silently_ignored() {
    // Le fichier passe en CRLF sur le disque : ce n'est plus la référence.
    let base = SaveBase::Version(v("x\ny\n"));
    let crlf = DiskRead::Text(DiskText::new("x\r\ny\r\n".into()));
    assert_eq!(classify_check(&crlf, &base, || Some("x\ny\n".into()), false), DiskCheck::Adopt);
    assert!(!base.accepts(&crlf.state().unwrap()));
}

#[test]
fn saving_after_dismissing_a_reconnection_restores_the_decision() {
    use inser_core::{backend::local::LocalBackend, commands::AppState};
    use std::sync::Arc;

    let state = AppState::new(Arc::new(LocalBackend));
    let machine = "ssh:test";
    assert!(state.attach_machine(machine, Arc::new(LocalBackend)).is_none());
    let mut remote = notice("a", DiskState::Present(v("distant")));
    remote.file.machine = machine.into();
    remote.reconnected = Some(state.machine_lease(machine).unwrap());
    remote.hidden = true;
    let mut notices = vec![notice("a", DiskState::Missing), remote.clone()];
    assert!(!show_reconnection(&mut notices, &file("a")));
    assert!(show_reconnection(&mut notices, &remote.file));
    assert!(!notices[0].hidden);
    assert!(notices[0].save_failed);
    assert_eq!(notices[0].reconnected, remote.reconnected);
    assert_eq!(notices[0].disk, remote.disk);
    assert_eq!(notices[1].file, file("a"));
    // Un contrôle automatique du même disque ne masque pas la décision.
    upsert_notice(&mut notices, DiskNotice { hidden: false, ..remote }, false);
    assert_eq!(notices.len(), 2);
    assert!(!notices[0].hidden);
    assert!(notices[0].save_failed);
}

#[test]
fn notices_are_replaced_and_hidden_ones_reappear_on_new_changes() {
    let mut notices = Vec::new();
    upsert_notice(&mut notices, notice("a", DiskState::Present(v("1"))), false);
    upsert_notice(&mut notices, notice("a", DiskState::Present(v("1"))), false);
    assert_eq!(notices.len(), 1);

    // Fermé : la même version ne le remontre pas, une nouvelle si.
    notices[0].hidden = true;
    upsert_notice(&mut notices, notice("a", DiskState::Present(v("1"))), false);
    assert!(notices[0].hidden);
    upsert_notice(&mut notices, notice("a", DiskState::Missing), false);
    assert!(!notices[0].hidden);
    assert_eq!(notices[0].kind, NoticeKind::Deleted);

    // Un enregistrement refusé le remontre toujours.
    notices[0].hidden = true;
    upsert_notice(&mut notices, notice("a", DiskState::Missing), true);
    assert!(!notices[0].hidden);
    assert!(notices[0].save_failed);
    upsert_notice(&mut notices, notice("a", DiskState::Missing), false);
    assert!(notices[0].save_failed);
    upsert_notice(&mut notices, notice("a", DiskState::Present(v("2"))), false);
    assert!(!notices[0].save_failed);
    assert_eq!(notices.len(), 1);
}

#[test]
fn keep_my_version_targets_the_state_that_was_seen() {
    // Modifié : écraser cette version-là seulement.
    let n = notice("a", DiskState::Present(v("externe")));
    let base = keep_mine(&n);
    assert!(base.accepts(&DiskState::Present(v("externe"))));
    assert!(!base.accepts(&DiskState::Present(v("encore autre chose"))));
    assert!(!base.accepts(&DiskState::Missing));
    // Supprimé : recréer, mais pas par-dessus un fichier réapparu.
    let n = notice("a", DiskState::Missing);
    assert_eq!(n.kind, NoticeKind::Deleted);
    let base = keep_mine(&n);
    assert!(base.accepts(&DiskState::Missing));
    assert!(!base.accepts(&DiskState::Present(v("réapparu"))));
}

/// « Tout enregistrer » après une modification extérieure d'un des fichiers : le fichier
/// changé est refusé (avis), les autres passent. Simulation du disque et du store.
#[test]
fn save_all_does_not_overwrite_an_external_change() {
    use std::collections::HashMap;

    let mut disk: HashMap<FileKey, String> = HashMap::new();
    let mut book = SaveBook::default();
    let mut notices = Vec::new();
    for name in ["a", "b", "c"] {
        disk.insert(file(name), format!("{name} v1"));
        book.set_base(&file(name), SaveBase::Version(v(&format!("{name} v1"))));
    }
    // b modifié ailleurs, c supprimé ailleurs.
    disk.insert(file("b"), "b externe".into());
    disk.remove(&file("c"));

    let save =
        |book: &mut SaveBook, disk: &mut HashMap<FileKey, String>, notices: &mut Vec<DiskNotice>, f: &FileKey, text: &str| {
            let writing = book.begin(f, snapshot(text)).unwrap();
            let current = match disk.get(f) {
                Some(t) => DiskState::Present(v(t)),
                None => DiskState::Missing,
            };
            let base = book.base(f);
            book.finish(f, &writing).unwrap();
            if base.accepts(&current) {
                disk.insert(f.clone(), text.to_string());
                book.set_base(f, SaveBase::Version(v(text)));
                notices.retain(|n: &DiskNotice| &n.file != f);
                true
            } else {
                upsert_notice(
                    notices,
                    DiskNotice {
                        file: f.clone(),
                        name: f.path.clone(),
                        kind: notice_kind(&current),
                        disk: current,
                        reconnected: None,
                        save_failed: false,
                        hidden: false,
                    },
                    true,
                );
                false
            }
        };

    let results: Vec<bool> =
        ["a", "b", "c"].iter().map(|n| save(&mut book, &mut disk, &mut notices, &file(n), &format!("{n} mien"))).collect();
    assert_eq!(results, [true, false, false]);
    assert_eq!(disk[&file("a")], "a mien");
    assert_eq!(disk[&file("b")], "b externe");
    assert!(!disk.contains_key(&file("c")), "un fichier supprimé n'est pas recréé en silence");
    assert_eq!(notices.iter().map(|n| n.kind).collect::<Vec<_>>(), [NoticeKind::Deleted, NoticeKind::Changed]);

    // Un second « Tout enregistrer » sans résolution ne change rien.
    assert!(!save(&mut book, &mut disk, &mut notices, &file("b"), "b mien"));
    assert_eq!(notices[0].file, file("b"), "l'échec demandé reste visible");
    assert_eq!(disk[&file("b")], "b externe");

    // Résolution explicite : « Garder ma version » puis enregistrer.
    for name in ["b", "c"] {
        let n = notices.iter().find(|n| n.file == file(name)).unwrap().clone();
        book.set_base(&file(name), keep_mine(&n));
        notices.retain(|x| x.file != file(name));
        assert!(save(&mut book, &mut disk, &mut notices, &file(name), &format!("{name} mien")));
    }
    assert_eq!(disk[&file("b")], "b mien");
    assert_eq!(disk[&file("c")], "c mien");
    assert!(notices.is_empty());
}

#[test]
fn a_disk_result_cannot_overtake_a_newer_observation_or_a_save_failure() {
    let mut book = SaveBook::default();
    let a = file("a");
    let first = book.observe(&a);
    let latest = book.observe(&a);
    assert!(!book.latest(&a, first) && book.latest(&a, latest));
    let writing = book.begin(&a, snapshot("current")).unwrap();
    book.finish(&a, &writing).unwrap();
    assert!(!book.latest(&a, latest), "une ancienne lecture ne doit pas effacer l'avis de conflit");
    let previous = book.observe(&a);
    book.forget(&a);
    let reopened = book.observe(&a);
    assert!(!book.latest(&a, previous) && book.latest(&a, reopened));
}

/// Deux connexions successives à la même machine SSH (bail initial, puis reconnexion).
fn two_leases() -> (inser_core::commands::MachineLease, inser_core::commands::MachineLease) {
    use inser_core::{backend::local::LocalBackend, commands::AppState};
    use std::sync::Arc;

    let state = AppState::new(Arc::new(LocalBackend));
    let machine = "ssh:test";
    assert!(state.attach_machine(machine, Arc::new(LocalBackend)).is_none());
    let first = state.machine_lease(machine).unwrap();
    state.replace_machine(machine, Arc::new(LocalBackend));
    let second = state.machine_lease(machine).unwrap();
    assert_ne!(first, second, "une reconnexion donne un autre bail");
    (first, second)
}

#[test]
fn compare_shows_only_the_reported_disk_version() {
    let (lease, _) = two_leases();
    let asked = notice("a", DiskState::Present(v("externe\r\n")));
    let read = |t: &str| DiskRead::Text(DiskText::new(t.into()));
    // La version signalée (fins de ligne du disque comprises) : montrée.
    assert_eq!(
        compare_outcome(&asked, Some(&asked), &lease, Some(&lease), read("externe\r\n")),
        CompareOutcome::Show(DiskText::new("externe\r\n".into()))
    );
    // Le disque a encore changé (même les fins de ligne) : jamais montré comme la version signalée.
    assert_eq!(compare_outcome(&asked, Some(&asked), &lease, Some(&lease), read("externe\n")), CompareOutcome::ChangedAgain);
    // Un fichier vide signalé reste comparable ; une suppression ou une erreur ne sont pas « vide ».
    let empty = notice("a", DiskState::Present(v("")));
    assert_eq!(
        compare_outcome(&empty, Some(&empty), &lease, Some(&lease), read("")),
        CompareOutcome::Show(DiskText::new(String::new()))
    );
    assert_eq!(compare_outcome(&empty, Some(&empty), &lease, Some(&lease), DiskRead::Missing), CompareOutcome::Deleted);
    assert_eq!(
        compare_outcome(&empty, Some(&empty), &lease, Some(&lease), DiskRead::Failed("permission denied".into())),
        CompareOutcome::Failed("permission denied".into())
    );
}

#[test]
fn compare_discards_stale_or_foreign_reads() {
    let (old, new) = two_leases();
    let asked = notice("a", DiskState::Present(v("externe")));
    let read = || DiskRead::Text(DiskText::new("externe".into()));
    // Résolu pendant la lecture (Recharger, Garder) : rien, ni onglet ni erreur.
    assert_eq!(compare_outcome(&asked, None, &old, Some(&old), read()), CompareOutcome::Drop);
    // Reconnexion pendant la lecture : jamais attribué à l'autre connexion.
    assert_eq!(compare_outcome(&asked, Some(&asked), &old, Some(&new), read()), CompareOutcome::Reconnected);
    assert_eq!(compare_outcome(&asked, Some(&asked), &old, None, read()), CompareOutcome::Reconnected);
    // L'avis a changé entre-temps (autre version, ou devenu une reconnexion).
    let changed = notice("a", DiskState::Present(v("autre")));
    assert_eq!(compare_outcome(&asked, Some(&changed), &old, Some(&old), read()), CompareOutcome::ChangedAgain);
    let moved = DiskNotice { reconnected: Some(new.clone()), ..asked.clone() };
    assert_eq!(compare_outcome(&asked, Some(&moved), &old, Some(&old), read()), CompareOutcome::ChangedAgain);
}

#[test]
fn compare_reads_through_the_expected_lease() {
    let (bound, reconnected) = two_leases();
    let plain = notice("a", DiskState::Present(v("x")));
    assert_eq!(compare_lease(&plain, Some(&bound)), Some(bound.clone()));
    assert_eq!(compare_lease(&plain, None), None);
    // Avis de reconnexion : la version signalée est celle du nouvel hôte.
    let after = DiskNotice { reconnected: Some(reconnected.clone()), ..plain };
    assert_eq!(compare_lease(&after, Some(&bound)), Some(reconnected));
}

#[test]
fn compare_requests_are_renewable_and_older_reads_are_dropped() {
    let mut book = CompareBook::default();
    let a = file("a");
    let first = book.ask(&a);
    let second = book.ask(&a);
    // Une seconde demande (bouton relancé, « Capturer à nouveau ») rend la première périmée.
    assert!(!book.answer(&a, first));
    assert!(book.answer(&a, second));
    assert!(!book.answer(&a, second), "une réponse n'est consommée qu'une fois");
    let id = book.show(&a, second, DiskText::new("disque".into()), "mien".into());
    assert_eq!(book.capture(&a, id).map(|c| (&*c.disk, &*c.mine)), Some(("disque", "mien")));
    // Nouvelle capture : l'ancien numéro ne désigne plus rien.
    let third = book.ask(&a);
    assert!(book.answer(&a, third));
    book.show(&a, third, DiskText::new("disque 2".into()), "mien 2".into());
    assert!(book.capture(&a, id).is_none());
    assert_eq!(book.capture(&a, third).map(|c| &*c.disk), Some("disque 2"));
    // Fermer l'onglet annule sa lecture, sans invalider la demande d'un autre fichier.
    let obsolete = book.ask(&a);
    let pending = book.ask(&file("b"));
    book.forget(&a);
    let reopened = book.ask(&a);
    assert!(book.capture(&a, third).is_none());
    assert!(!book.answer(&a, obsolete));
    assert!(book.answer(&a, reopened));
    assert!(book.answer(&file("b"), pending));
}

#[test]
fn a_new_disk_change_makes_the_displayed_comparison_stale() {
    let mut book = CompareBook::default();
    let n = notice("a", DiskState::Present(v("ligne\r\n")));
    assert!(!book.stale(&n));
    let ticket = book.ask(&n.file);
    assert!(book.answer(&n.file, ticket));
    book.show(&n.file, ticket, DiskText::new("ligne\r\n".into()), "édition".into());
    assert!(!book.stale(&n));
    assert!(book.stale(&notice("a", DiskState::Present(v("ligne\n")))));
    assert!(book.stale(&notice("a", DiskState::Missing)));
    assert!(!book.stale(&notice("autre", DiskState::Missing)));
}
