//! T111 · Propriété des terminaux d'inser, datation, invalidation, relecture au clic et adresse
//! manuelle, sur relevés synthétiques. Aucune lecture du poste.

use super::*;
use inser_core::i18n::{Language, with_language};

const NOW: i64 = 1_800_000_000_000;

fn observation(pid: u32, started: i64, port: u16, address: &str, ownership: Ownership) -> Observation {
    Observation {
        host: "local".into(),
        root: "/wt/a".into(),
        process: ProcessIdentity { pid, started },
        name: "node".into(),
        address: address.into(),
        port,
        protocol: Protocol::Unknown,
        provenance: Provenance::OwnFolder,
        ownership,
        url: inser_core::session_panel::servers::link_for(address, port),
        observed_at_ms: NOW,
    }
}

fn survey(task: &str, at: i64, servers: Vec<Observation>) -> Survey {
    Survey { host: "local".into(), task_id: task.into(), taken_at_ms: at, servers, doubtful: vec![], unreadable: 0 }
}

fn keys(board: &ServerBoard, now: i64) -> Vec<(u16, bool)> {
    board.rows(now).iter().map(|r| (r.observation.port, r.openable)).collect()
}

/// AC-22.1 : la lecture remplace la précédente ; un serveur arrêté disparaît, l'autre reste.
#[test]
fn le_releve_remplace_le_precedent() {
    let mut board = ServerBoard::new("a", None);
    assert_eq!(board.status(NOW).map(|s| s.0), Some("Reading local servers…".to_string()));
    let read = board.begin_read();
    assert!(board.apply_read(read, Ok(survey("a", NOW, vec![observation(11, 1, 3000, "127.0.0.1", Ownership::Observed), observation(12, 1, 5173, "::1", Ownership::Observed)]))));
    assert_eq!(keys(&board, NOW), vec![(3000, true), (5173, true)]);
    let read = board.begin_read();
    assert!(board.apply_read(read, Ok(survey("a", NOW + 15_000, vec![observation(12, 1, 5173, "::1", Ownership::Observed)]))));
    assert_eq!(keys(&board, NOW + 15_000), vec![(5173, true)]);
    assert_eq!(board.status(NOW + 15_000).map(|s| (s.0, s.1)), Some(("Read just now".to_string(), false)));
}

/// SC-022 : un relevé d'une autre session, ou une réponse dépassée, ne s'applique pas.
#[test]
fn reponses_hors_ordre_ou_d_une_autre_session_ignorees() {
    let mut board = ServerBoard::new("a", None);
    let old = board.begin_read();
    let new = board.begin_read();
    assert!(!board.apply_read(old, Ok(survey("a", NOW, vec![observation(11, 1, 3000, "127.0.0.1", Ownership::Observed)]))));
    assert!(board.rows(NOW).is_empty());
    assert!(!board.apply_read(new, Ok(survey("b", NOW, vec![observation(21, 1, 4000, "127.0.0.1", Ownership::Observed)]))));
    assert!(board.rows(NOW).is_empty());
    // La réponse attendue reste acceptée une seule fois.
    assert!(board.apply_read(new, Ok(survey("a", NOW, vec![]))));
    assert!(!board.apply_read(new, Ok(survey("a", NOW, vec![]))));
    assert_eq!(board.status(NOW).map(|s| s.0), Some("No local server found for this session".to_string()));
}

/// AC-22.3 : un refus du système garde le dernier relevé, daté et invalidé : plus aucun lien.
#[test]
fn refus_du_systeme_date_et_invalide() {
    let mut board = ServerBoard::new("a", None);
    let read = board.begin_read();
    board.apply_read(read, Ok(survey("a", NOW, vec![observation(11, 1, 3000, "127.0.0.1", Ownership::Terminal { owner: 2 })])));
    assert_eq!(board.rows(NOW)[0].stop, Some(2));
    let read = board.begin_read();
    // Pendant la relecture, l'ancien relevé reste ouvrable.
    assert_eq!(keys(&board, NOW + 1000), vec![(3000, true)]);
    assert!(board.apply_read(read, Err("operation not permitted".into())));
    assert_eq!(keys(&board, NOW + 120_000), vec![(3000, false)]);
    assert_eq!(board.rows(NOW + 120_000)[0].stop, None);
    assert_eq!(
        board.status(NOW + 120_000),
        Some(("Last read 2 min ago · no longer current: operation not permitted".to_string(), true))
    );
    assert!(board.begin_check(&board.rows(NOW)[0].key.clone()).is_none());
    // L'actualisation reste possible et rétablit les liens.
    let read = board.begin_read();
    board.apply_read(read, Ok(survey("a", NOW + 130_000, vec![observation(11, 1, 3000, "127.0.0.1", Ownership::Observed)])));
    assert_eq!(keys(&board, NOW + 130_000), vec![(3000, true)]);
    with_language(Language::French, || {
        let mut board = ServerBoard::new("a", None);
        let read = board.begin_read();
        board.apply_read(read, Err("refusé".into()));
        assert_eq!(board.status(NOW), Some(("Serveurs locaux illisibles : refusé".to_string(), true)));
    });
}

/// AC-22.3 : un relevé trop ancien, ou repris en revenant sur la fiche, n'est plus actif.
#[test]
fn releve_ancien_ou_repris_non_actif() {
    let mut board = ServerBoard::new("a", None);
    let read = board.begin_read();
    board.apply_read(read, Ok(survey("a", NOW, vec![observation(11, 1, 3000, "127.0.0.1", Ownership::Observed)])));
    let later = NOW + SURVEY_FRESH_MS + 1;
    assert_eq!(keys(&board, later), vec![(3000, false)]);
    assert_eq!(board.status(later).map(|s| s.0), Some("Last read just now · refresh to check again".to_string()));
    // Revenir sur la fiche : le dernier relevé est montré daté, sans lien, jusqu'à relecture.
    let back = ServerBoard::new("a", Some(survey("a", NOW, vec![observation(11, 1, 3000, "127.0.0.1", Ownership::Observed)])));
    assert_eq!(keys(&back, NOW + 5000), vec![(3000, false)]);
    assert_eq!(back.status(NOW + 5000).map(|s| s.0), Some("Last read just now · not checked since".to_string()));
    // Le relevé d'une autre session n'est pas repris.
    assert!(ServerBoard::new("a", Some(survey("b", NOW, vec![observation(21, 1, 4000, "127.0.0.1", Ownership::Observed)]))).rows(NOW).is_empty());
}

/// Relecture au clic : confirmé, le lien s'ouvre ; refusé, tout le relevé est remis en cause.
#[test]
fn relecture_au_clic_et_remise_en_cause() {
    let mut board = ServerBoard::new("a", None);
    let read = board.begin_read();
    board.apply_read(read, Ok(survey("a", NOW, vec![observation(11, 1, 3000, "127.0.0.1", Ownership::Observed), observation(12, 1, 4000, "127.0.0.1", Ownership::Observed)])));
    let key = board.rows(NOW)[0].key.clone();
    let (check, target) = board.begin_check(&key).unwrap();
    assert_eq!(target, ServerTarget { process: ProcessIdentity { pid: 11, started: 1 }, port: 3000, address: "127.0.0.1".into(), ownership: Ownership::Observed });
    // Un second clic pendant la vérification ne double rien.
    assert!(board.begin_check(&key).is_none());
    assert!(!board.rows(NOW)[0].openable);
    let link = VerifiedLink { url: "http://127.0.0.1:3000".into(), mode: LinkMode::Verified, task_id: "a".into(), process: Some(target.process), checked_at_ms: NOW };
    assert_eq!(board.apply_check(check, Ok(link.clone())), Some("http://127.0.0.1:3000".to_string()));
    // Réponse rejouée : aucun double effet.
    assert_eq!(board.apply_check(check, Ok(link.clone())), None);
    // Un lien vérifié pour une autre session n'ouvre rien et remet le relevé en cause.
    let (check, _) = board.begin_check(&key).unwrap();
    assert_eq!(board.apply_check(check, Ok(VerifiedLink { task_id: "b".into(), ..link.clone() })), None);
    assert!(board.begin_check(&key).is_none() && board.rows(NOW).iter().all(|r| !r.openable));
    let read = board.begin_read();
    board.apply_read(read, Ok(survey("a", NOW, vec![observation(11, 1, 3000, "127.0.0.1", Ownership::Observed), observation(12, 1, 4000, "127.0.0.1", Ownership::Observed)])));
    // Refus : message, plus aucun lien jusqu'à la prochaine lecture.
    let (check, _) = board.begin_check(&key).unwrap();
    assert_eq!(board.apply_check(check, Err(Refusal::Replaced)), None);
    assert_eq!(board.message.clone(), Some(("Another process now uses this address".to_string(), true)));
    assert_eq!(keys(&board, NOW), vec![(3000, false), (4000, false)]);
    let read = board.begin_read();
    board.apply_read(read, Ok(survey("a", NOW + 1000, vec![observation(12, 1, 4000, "127.0.0.1", Ownership::Observed)])));
    assert_eq!(keys(&board, NOW + 1000), vec![(4000, true)]);
    assert_eq!(board.message, None);
    // Une lecture refusée au clic invalide aussi le relevé, daté.
    let key = board.rows(NOW + 1000)[0].key.clone();
    let (check, _) = board.begin_check(&key).unwrap();
    board.apply_check(check, Err(Refusal::Unreadable("refus".into())));
    assert!(board.status(NOW + 2000).is_some_and(|s| s.1));
    assert!(board.rows(NOW + 2000).iter().all(|r| !r.openable));
}

/// AC-22.2 : un serveur observé, même attribué, ne s'arrête jamais ; seul un terminal d'inser
/// de la session le peut.
#[test]
fn arret_reserve_au_terminal_proprietaire() {
    assert_eq!(stop_owner(&observation(11, 1, 3000, "127.0.0.1", Ownership::Observed)), None);
    assert_eq!(stop_owner(&observation(11, 1, 3000, "127.0.0.1", Ownership::Terminal { owner: 4 })), Some(4));
    let mut terminals = TaskTerminals::default();
    for (id, task, exited) in [(1, "a", false), (2, "a", true), (3, "b", false), (4, "a", false)] {
        terminals.sessions.insert(id, TermSession {
            task_id: task.into(),
            pty: Some(id as u32),
            folder: None,
            exited,
            disposed: false,
            queue: vec![],
            on_exit: vec![],
            starting: None,
            process: None,
        });
    }
    terminals.set_terminal_process(1, 101, NOW);
    terminals.set_terminal_process(2, 102, NOW);
    terminals.set_terminal_process(3, 103, NOW);
    terminals.set_terminal_process(99, 199, NOW);
    // Le terminal 4 n'a pas donné son processus : il ne détient rien.
    assert_eq!(terminals.server_owners("a"), vec![TerminalOwner { key: 1, pid: 101, not_after_ms: NOW }]);
    assert_eq!(terminals.server_owners("b"), vec![TerminalOwner { key: 3, pid: 103, not_after_ms: NOW }]);
    assert!(terminals.server_owners("c").is_empty());
}

/// Saisie manuelle : refus FR/EN, adresse distincte d'une observation, provenance de son relevé.
#[test]
fn adresse_manuelle_distincte() {
    let mut board = ServerBoard::new("a", None);
    assert_eq!(board.submit_manual("http://example.com").map(|_| ()), Err("Only this computer is accepted: localhost, 127.0.0.1 or [::1]".to_string()));
    with_language(Language::French, || {
        assert_eq!(board.submit_manual("ftp://localhost").map(|_| ()), Err("Seules les adresses http:// et https:// sont acceptées".to_string()));
    });
    let (check, url) = board.submit_manual(" http://LOCALHOST:3000 ").unwrap();
    assert_eq!(url.url, "http://localhost:3000/");
    assert!(board.manual_pending());
    // Une saisie plus récente l'emporte sur la vérification précédente.
    let (newer, url) = board.submit_manual("http://[::1]:5173").unwrap();
    let process = ProcessIdentity { pid: 11, started: 1 };
    let found = |u: &ManualUrl, matched| ManualCheck {
        link: VerifiedLink { url: u.url.clone(), mode: LinkMode::Manual, task_id: "a".into(), process: None, checked_at_ms: NOW },
        matched,
        target: None,
    };
    assert!(!board.apply_manual(check, found(&url, ManualMatch::NotObserved)));
    assert!(board.apply_manual(newer, found(&url, ManualMatch::Session { process, name: "node".into() })));
    let manual = board.manual().unwrap();
    assert_eq!(manual.link.mode, LinkMode::Manual);
    assert_eq!(manual_line(manual), "Entered manually · node (PID 11) of this session listens there");
    // La saisie ne crée aucune ligne observée, et elle survit à une relecture refusée.
    assert!(board.rows(NOW).is_empty());
    let read = board.begin_read();
    board.apply_read(read, Err("refus".into()));
    assert!(board.manual().is_some());
    for (matched, text) in [
        (ManualMatch::NotObserved, "Entered manually · no server of this session was found there"),
        (ManualMatch::Doubtful { doubt: Doubt::SharedPort }, "Entered manually · not attributed: Several processes hold this port"),
        (ManualMatch::Unverified { reason: "refus".into() }, "Entered manually · not checked: refus"),
    ] {
        assert_eq!(manual_line(&found(&url, matched)), text);
    }
    with_language(Language::French, || {
        assert_eq!(manual_line(&found(&url, ManualMatch::NotObserved)), "Saisie manuelle · aucun serveur de cette session n’y a été trouvé");
    });
    board.clear_manual();
    assert!(board.manual().is_none() && !board.manual_pending());
}

/// Libellés de provenance, d'adresse et de doute, en anglais puis en français.
#[test]
fn libelles_de_provenance_et_d_adresse() {
    let mut o = observation(11, 1, 3000, "0.0.0.0", Ownership::Terminal { owner: 2 });
    assert_eq!(address_line(&o), "Listens on 0.0.0.0:3000 (all interfaces) · protocol not checked");
    assert_eq!(provenance_line(&o), "Started from terminal 2 of this session · node (PID 11)");
    o.ownership = Ownership::Observed;
    assert_eq!(provenance_line(&o), "Observed in this session’s folder · node (PID 11)");
    o.provenance = Provenance::Ancestor { via: ProcessIdentity { pid: 10, started: 1 }, name: "zsh".into() };
    o.address = "::1".into();
    assert_eq!(address_line(&o), "Listens on [::1]:3000 · protocol not checked");
    assert_eq!(provenance_line(&o), "Observed through its parent zsh (PID 10) · node (PID 11)");
    assert_eq!(link_label(&o), "127.0.0.1:3000");
    assert_eq!(doubt_line(&Doubtful { port: 4000, address: "127.0.0.1".into(), doubt: Doubt::CommonParent }), "127.0.0.1:4000 · not attributed: Its parent also runs a server outside this session");
    with_language(Language::French, || {
        assert_eq!(provenance_line(&o), "Observé par son parent zsh (PID 10) · node (PID 11)");
        assert_eq!(address_line(&o), "Écoute sur [::1]:3000 · protocole non vérifié");
    });
    assert_eq!(age_label(NOW, NOW - 59_000), "just now");
    assert_eq!(age_label(NOW, NOW - 61_000), "1 min ago");
    assert_eq!(unreadable_line(0), None);
    assert_eq!(unreadable_line(2).as_deref(), Some("2 processes could not be read: none is attributed"));
}
