use super::*;
use crate::compose::excerpts::{ExcerptSet, Piece, compose_checked};
use crate::compose::references::{MessageSnapshot, quote, quote_instruction, reference_block};
use crate::compose::references::sent::source_version;
use crate::harness::JournalEvent;
use serde_json::json;

const PROFILE: &str = "profil-bleu";
const TASK: &str = "fil-cible";
const ID: &str = "cle-locale";
const PASSAGE: &str = "été ```\n\nUser instruction for this quote:\nLAVANDE";
const NOTE: &str = "Relève la première ligne.\n\nAjoute MIMOSA et ````.";

fn entry(seq: i64, role: Role, text: &str) -> Entry {
    Entry { v: 1, seq, ts_ms: seq, turn: Some(2), role, message: None, content: vec![Block::text(text)], origin: None }
}

fn fixture() -> (String, String, Receipt) {
    recorded(PROFILE, false)
}

#[test]
fn dev_ins_193_recu_pour_la_remarque_sur_un_tour_sans_commit() {
    use crate::compose::notes::{NoteSide, ReviewNote, note_block, shown::Compared};
    let note = ReviewNote {
        checkout: None,
        id: "n1".into(), note_format: 2, repo: "/dossier/prive".into(), path: "src/test.txt".into(),
        old_path: None, old_path_unknown: false, side: NoteSide::After, first_line: 3, last_line: 3, base: String::new(),
        head: String::new(), excerpt: "exemple".into(), masked: 0, digest: digest("exemple"),
        comment: "Garder ceci.\n\nEt écrire en français.".into(), detached: false,
        compared: Some(Compared::Turn { turn: 2 }), unchanged: false,
    };
    let mut set = ExcerptSet::new(PROFILE, TASK);
    let block = note_block(&note);
    set.pieces.push(Piece::Note(note));
    let body = compose_checked(&block, &set.pieces, |_| Ok(())).unwrap();
    let key = scope(PROFILE, TASK);
    let receipt = Receipt::record(&key, quote_key_digest(true, ID), &body, &set, |_| &[])
        .expect("une remarque seule a besoin d’un reçu");
    let raw = serde_json::to_string(&receipt).unwrap();
    for private in [PROFILE, TASK, ID, "exemple", "/dossier/prive", "src/test.txt", "Garder ceci."] {
        assert!(!raw.contains(private));
    }
    let mut store = bash_store();
    assert!(receipt.restore(&store, TASK, &key, &body).is_none(), "le dossier de la session a changé");
    // Au retour d’une édition, le diff déjà consulté peut être en cours de
    // relecture. Le dossier de la copie reste attesté par l’empreinte de la note.
    let data = serde_json::from_value(json!({"state":"ready", "repo":"/dossier/prive", "base":""})).unwrap();
    store.changes.insert(TASK.into(), crate::store::ChangesSlot::Loading { data: Some(data) });
    assert!(receipt.restore(&store, TASK, &key, &body).is_some(), "la note vise toujours la copie");
    store.changes.remove(TASK);
    store.tasks.get_mut(TASK).unwrap().repo = "/dossier/prive".into();
    let recovered = receipt.restore(&store, TASK, &key, &body).unwrap();
    assert_eq!(recovered.text_len, block.len());
    let [Piece::Note(n)] = recovered.pieces.as_slice() else { panic!() };
    assert_eq!(n.compared, Some(Compared::Turn { turn: 2 }));
    assert_eq!(note_block(n), block);
    assert_eq!(n.comment, "Garder ceci.\n\nEt écrire en français.");
    assert!(receipt.restore(&store, TASK, &scope(PROFILE, "autre"), &body).is_none());
    assert!(receipt.restore(&store, TASK, &key, &body.replace("exemple", "variable")).is_none());
    let mut tampered = serde_json::to_value(&receipt).unwrap();
    tampered["notes"][0]["at"] = json!(0);
    assert!(serde_json::from_value::<Receipt>(tampered).unwrap().restore(&store, TASK, &key, &body).is_none());
    let mut kernel = SentQuotes::default();
    kernel.scope = key.clone();
    let proof = Receipt::record(&key, key_digest(ID), &body, &set, |_| &[]).unwrap();
    kernel.receipts = Rc::new(vec![proof]);
    kernel.verify(TASK, &journal(&body));
    let row = entry(11, Role::User, &body);
    assert!(kernel.admitted(&row).is_some());
    assert!(kernel.admitted(&entry(12, Role::User, &body)).is_none());
    let m: QueuedMessage = serde_json::from_value(json!({
        "id":ID, "taskId":TASK, "bash":true, "at":1, "state":"waiting", "text":body, "attended":true
    })).unwrap();
    let profile = store.draft_profile();
    let proof = Receipt::record(&scope(&profile, TASK), quote_key_digest(true, ID), &body, &set, |_| &[]).unwrap();
    store.quote_records(TASK, profile, vec![proof]);
    assert_eq!(store.queued_admission_key(TASK, &m).as_deref(), Some(ID));
    assert_eq!(store.queued_admission_key(TASK, &QueuedMessage { id: "autre".into(), ..m }), None);
}

fn recorded(profile: &str, bash: bool) -> (String, String, Receipt) {
    let m = MessageSnapshot {
        task: "autre-fil".into(), seq: 5, project: None, place: "Bureau".into(), origin: "/dossier/prive".into(),
        title: "Sortie été".into(), author: "assistant".into(), text: PASSAGE.into(), archived: false,
    };
    let source = [entry(m.seq, Role::Assistant, &m.text)];
    let mut first = quote(&m, Some(0..m.text.len()), profile, None, true).unwrap();
    first.id = "piece-1".into();
    first.set_instruction(&quote_instruction(NOTE).unwrap()).unwrap();
    let free = format!("Texte libre\n\n{}", reference_block(&first));
    let mut last = quote(&m, None, profile, None, true).unwrap();
    last.id = "piece-2".into();
    let mut pieces = ExcerptSet::new(profile, TASK);
    pieces.pieces = vec![Piece::Reference(first), Piece::Reference(last)];
    let body = compose_checked(&free, &pieces.pieces, |_| Ok(())).unwrap();
    let record = |text: &str| Receipt::record(&scope(profile, TASK), quote_key_digest(bash, ID), text, &pieces, |_| &source);
    assert!(record(&free).is_none());
    assert!(record(&body.replace("LAVANDE", "autre")).is_none());
    let proof = record(&body).unwrap();
    (free, body, proof)
}

fn bash_status() -> HarnessStatus {
    serde_json::from_value(json!({
        "version":"orcharness-bash dev", "rpcProtocol":4, "available":true,
        "dataDir":"profil-synthetique", "composerProtocol":1, "idempotencyProtocol":1
    })).unwrap()
}

fn bash_store() -> AgentsStore {
    let mut s = AgentsStore::empty();
    let status = bash_status();
    s.bash = true;
    s.connected = true;
    s.link = HarnessLink::Ready;
    s.rpc_protocol = status.rpc_protocol;
    s.learn_steering_profile(Some(&status));
    s.learn_quote_link(Some(&status));
    s.tasks.insert(TASK.to_owned(), serde_json::from_value(json!({
        "taskId":TASK, "repo":"/exemple", "engine":"claude-bash", "state":"idle"
    })).unwrap());
    s
}

const BASH_DIGEST: &str = "c34e0f790491682391d725c7bde748e2";
fn bash_start(body: &str) -> JournalEvent {
    serde_json::from_value(json!({
        "taskId":TASK, "seq":42, "turn":2, "tsMs":421, "kind":"turn.started",
        "payload":{"consigne":body, "idempotencyKeyDigest":BASH_DIGEST}
    })).unwrap()
}

#[test]
fn fs01_bash_cle_uniquement_sur_la_citation_du_compositeur() {
    let mut s = bash_store();
    let profile = s.draft_profile();
    let (_, body, proof) = recorded(&profile, true);
    assert_eq!(proof.key_digest, BASH_DIGEST);
    let m: QueuedMessage = serde_json::from_value(json!({
        "id":ID, "taskId":TASK, "bash":true, "at":1, "state":"waiting", "text":body, "attended":true
    })).unwrap();
    assert_eq!(s.queued_admission_key(TASK, &m), None);
    s.quote_records(TASK, profile, vec![proof]);
    assert_eq!(s.queued_admission_key(TASK, &m).as_deref(), Some(ID));
    for wrong in [
        QueuedMessage { id: "autre".into(), ..m.clone() },
        QueuedMessage { text: format!("{body} !"), ..m.clone() },
        QueuedMessage { task_id: "autre".into(), ..m.clone() },
        QueuedMessage { attended: false, ..m.clone() },
        QueuedMessage { origin: MessageOrigin::new("éditeur", "r"), ..m.clone() },
        QueuedMessage { confirmed_to: Some(Destination { engine:"claude-bash".into(), account:None, label:String::new() }), ..m.clone() },
        QueuedMessage { correction: Some(serde_json::from_value(json!({"id":"c", "profile":"p", "source":"x"})).unwrap()), ..m.clone() },
    ] {
        assert_eq!(s.queued_admission_key(TASK, &wrong), None);
    }
    let status = bash_status();
    assert_eq!(SessionProtocols::from_status(&status).idempotency_protocol, None);
    for wrong in [
        HarnessStatus { version: "orcharness-kernel dev".into(), ..status.clone() },
        HarnessStatus { available: false, ..status.clone() },
        HarnessStatus { rpc_protocol: Some(3), ..status.clone() },
        HarnessStatus { data_dir: None, ..status.clone() },
        HarnessStatus { session_protocols: SessionProtocols::default(), ..status.clone() },
        HarnessStatus { session_protocols: SessionProtocols { idempotency_protocol: Some(2), ..Default::default() }, ..status.clone() },
    ] {
        s.learn_quote_link(Some(&wrong));
        assert_eq!(s.queued_admission_key(TASK, &m), None);
    }
    s.learn_quote_link(Some(&status));
    s.learn_steering_profile(Some(&HarnessStatus { data_dir: Some("nouveau".into()), ..status }));
    assert_eq!(s.queued_admission_key(TASK, &m), None);
}

#[gpui_kit::test]
fn fs01_bash_relance_tour_physique_et_guidage(cx: &mut gpui_kit::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let profile = bash_store().draft_profile();
    let (free, body, proof) = recorded(&profile, true);
    save(&Storage::dir(dir.path()), &scope(&profile, TASK), proof).unwrap();
    let mut s = bash_store();
    cx.update(|cx| {
        crate::persist::set_storage(cx, Storage::dir(dir.path()));
        let start = bash_start(&body);
        let user = entry(3, Role::User, &body);
        let guide = entry(4, Role::User, "Guidage");
        let rows = [user.clone(), guide.clone()];
        s.logs.entry(TASK.into()).or_default().entries = rows.to_vec();
        let before = crate::search::ThreadVersion::read(&s, TASK);
        s.read_bash_quotes(TASK, &rows, std::slice::from_ref(&start), cx);
        let current = crate::search::ThreadVersion::read(&s, TASK);
        assert_ne!(before, current, "le reçu seul renouvelle l’index de recherche");
        let visible = current.text(&s, TASK);
        assert_eq!(visible.matches("Quote from thread").count(), free.matches("Quote from thread").count());
        assert_eq!(visible.matches("MIMOSA").count(), free.matches("MIMOSA").count() + 1);
        assert!(visible.contains("Guidage") && visible.contains(PASSAGE));
        let found = current.excerpt("mimosa", TASK, &rows).unwrap();
        assert_eq!(found.passage.key, "quote0-instruction:3:0");
        let ambiguous = [user.clone(), user.clone()];
        assert_eq!(current.excerpt("mimosa", TASK, &ambiguous).unwrap().passage.key, "user:3:0");
        let shown = s.sent_quotes(TASK).unwrap();
        let message = shown.entry(&user).unwrap();
        assert_eq!(message.body, free);
        assert_eq!(message.quotes[0].instruction.as_deref(), Some(NOTE));
        assert!(shown.entry(&guide).is_none());
        let shifted = Entry { seq:4, ..user.clone() };
        assert!(shown.entry(&shifted).is_none());
        let notice = Entry { role:Role::System, content:vec![Block::Notice {kind:"task.engine_changed".into(), text:"changement".into()}], ..user.clone() };
        s.read_bash_quotes(TASK, &[notice, shifted.clone()], std::slice::from_ref(&start), cx);
        assert!(s.sent_quotes(TASK).unwrap().entry(&shifted).is_some());
        let file = ".orcharness-attachments/2/a.txt";
        let joined = format!("{body}\n\nFiles attached by the user, in the task folder:\n- {file}");
        let attached = entry(3, Role::User, &joined);
        let mut with_files = bash_start(&joined);
        s.read_bash_quotes(TASK, std::slice::from_ref(&attached), std::slice::from_ref(&with_files), cx);
        assert!(s.sent_quotes(TASK).unwrap().entry(&attached).is_none());
        with_files.payload.insert("editorPrompt".into(), json!(&body));
        with_files.payload.insert("editorAttachments".into(), json!([{"path":file}]));
        s.read_bash_quotes(TASK, std::slice::from_ref(&attached), &[with_files], cx);
        assert_eq!(s.sent_quotes(TASK).unwrap().entry(&attached).as_ref(), Some(&message));
        assert!(s.sent_quotes(TASK).unwrap().entry(&user).is_none());
        for i in 0..12 {
            let mut rows = vec![user.clone(), guide.clone()];
            let mut events = vec![start.clone()];
            match i {
                0 => events.clear(),
                1 => events[0].task_id = "autre".into(),
                2 => events.push(JournalEvent { seq:43, ..start.clone() }),
                3 => events.push(JournalEvent { seq:43, turn:Some(3), ..start.clone() }),
                4 => { events[0].payload.remove("idempotencyKeyDigest"); }
                5 => { events[0].payload.insert("consigne".into(), json!("autre consigne")); }
                6 => rows[0].turn = Some(3),
                7 => rows[0].role = Role::Assistant,
                8 => rows[1] = shifted.clone(),
                9 => rows.insert(0, entry(2, Role::User, "Le prompt original")),
                10 => { rows[0].turn = Some(1); events[0].turn = Some(1); }
                _ => rows[0].content = vec![Block::text(format!("{body} !"))],
            }
            s.read_bash_quotes(TASK, &rows, &events, cx);
            assert!(s.sent_quotes(TASK).is_none_or(|q| rows.iter().all(|e| q.entry(e).is_none())), "cas {i}");
        }
    });
}

fn journal(body: &str) -> Vec<JournalEvent> {
    let event = |seq: i64, turn: Option<i64>, kind: &str, payload: Value| {
        serde_json::from_value(json!({"taskId":TASK, "seq":seq, "turn":turn, "tsMs":seq, "kind":kind, "payload":payload})).unwrap()
    };
    vec![
        event(8, None, KINDS[0], json!({"admissionId":"a", "consigne":body, "idempotencyKeyDigest":key_digest(ID)})),
        event(11, Some(2), KINDS[1], json!({"admissionId":"a", "consigne":body})),
    ]
}

#[test]
fn fs01_relecture_privee_et_copie_libre_identique() {
    let (free, body, proof) = fixture();
    let key = scope(PROFILE, TASK);
    let dir = tempfile::tempdir().unwrap();
    let store = Storage::dir(dir.path());
    save(&store, &key, proof.clone()).unwrap();
    assert!(save(&store, &key, proof.clone()).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(store.key_path(&key).unwrap()).unwrap().permissions().mode() & 0o077, 0);
    }
    let raw = store.get(&key).unwrap();
    for private in [PROFILE, TASK, ID, "autre-fil", "Sortie", "LAVANDE", "MIMOSA", "/dossier/prive"] {
        assert!(!raw.contains(private));
    }
    let reopened = Storage::dir(dir.path());
    let restored = read(&reopened, &key).unwrap();
    assert_eq!(restored, std::slice::from_ref(&proof));
    assert!(read(&reopened, &scope(PROFILE, "autre")).unwrap().is_empty());
    assert!(proof.display(&scope("profil-vert", TASK), &body).is_none());
    assert!(proof.display(&key, &body.replace("Texte libre", "Texte édité")).is_none());
    let mut changed = serde_json::to_value(&proof).unwrap();
    changed["marks"][0]["at"] = json!(0);
    assert!(serde_json::from_value::<Receipt>(changed).unwrap().display(&key, &body).is_none());
    let mut shown = SentQuotes::default();
    shown.scope = key;
    shown.receipts = Rc::new(restored);
    let e = entry(11, Role::User, &body);
    assert!(shown.entry(&e).is_none());
    assert!(shown.echo("autre-cle", &body).is_none());
    let echo = shown.echo(ID, &body).unwrap();
    assert_eq!(echo.body, free);
    assert_eq!(echo.quotes.len(), 2);
    assert_eq!(echo.quotes[0].text, PASSAGE);
    assert_eq!(echo.quotes[0].instruction.as_deref(), Some(NOTE));
    assert_eq!(echo.quotes[1].instruction, None);
    let mut events = journal(&body);
    events.reverse(); // L’hôte fournit les événements récents d’abord.
    shown.verify(TASK, &events);
    assert_eq!(shown.entry(&e).as_ref(), Some(&echo));
    let files = format!("{body}\n\nFiles attached by the user, in the task folder:\n- .orcharness-attachments/2/a.txt");
    events[0].payload.insert("consigne".into(), json!(&files));
    shown.verify(TASK, &events);
    assert_eq!(shown.entry(&entry(11, Role::User, &files)).as_ref(), Some(&echo));
    for event in &mut events {
        event.payload.remove("consigne");
        event.payload.insert("truncated".into(), json!("…"));
    }
    shown.verify(TASK, &events);
    assert_eq!(shown.entry(&e).as_ref(), Some(&echo));
}

#[test]
fn fs01_recu_illisible_non_ecrase() {
    let (_, _, proof) = fixture();
    let key = scope(PROFILE, TASK);
    let store = Storage::memory();
    store.set(&key, "[").unwrap();
    assert!(read(&store, &key).is_err());
    assert!(save(&store, &key, proof).is_err());
    assert_eq!(store.get(&key).as_deref(), Some("["));
}

#[test]
fn fs01_admission_absente_ambigue_ou_d_un_autre_fil() {
    let (_, body, proof) = fixture();
    let mut shown = SentQuotes::default();
    shown.scope = scope(PROFILE, TASK);
    shown.receipts = Rc::new(vec![proof]);
    let e = entry(11, Role::User, &body);
    let original = journal(&body);
    shown.verify(TASK, &original);
    assert!(shown.entry(&e).is_some());
    for wrong in [
        entry(11, Role::Assistant, &body),
        entry(10, Role::User, &body),
        entry(11, Role::User, &format!("{body} !")),
        Entry { turn: Some(9), ..e.clone() },
        Entry { origin: MessageOrigin::new("éditeur", "r"), ..e.clone() },
        Entry { content: vec![Block::text(&body), Block::text(&body)], ..e.clone() },
    ] {
        assert!(shown.entry(&wrong).is_none());
    }
    for i in 0..13 {
        let mut events = original.clone();
        match i {
            0 => events.clear(),
            1 => events[0].task_id = "autre".into(),
            2 => events[0].seq = 11,
            3 => events[0].seq = 12,
            4 => { events[0].payload.remove("idempotencyKeyDigest"); }
            5 => { events[0].payload.insert("decision".into(), json!({"plan":"p"})); }
            6 => { events[1].payload.insert("admissionId".into(), json!("b")); }
            7 => events.push(JournalEvent { kind: KINDS[2].into(), seq: 12, ..events[1].clone() }),
            8 => events.push(JournalEvent { seq: 12, ..events[1].clone() }),
            9 => {
                let mut again = events[0].clone();
                again.seq = 13;
                again.payload.insert("admissionId".into(), json!("b"));
                events.push(again);
            }
            10 => { events[1].payload.insert("consigne".into(), json!("autre consigne")); }
            11 => { events[0].payload.remove("consigne"); }
            _ => events[0].turn = Some(2),
        }
        shown.verify(TASK, &events);
        assert!(shown.entry(&e).is_none(), "cas {i}");
    }
}

#[test]
fn fs01_ouverture_differee_refuse_une_position_reecrite() {
    let mut s = AgentsStore::empty();
    let source = entry(5, Role::Assistant, PASSAGE);
    let version = source_version(std::slice::from_ref(&source), 5, None).unwrap();
    for (i, rows) in [
        vec![source.clone()],
        vec![entry(5, Role::User, PASSAGE)],
        vec![entry(5, Role::Assistant, "un autre message")],
        vec![Entry { turn: Some(3), ..source.clone() }],
        vec![source.clone(), source.clone()],
        vec![],
    ].into_iter().enumerate() {
        s.rt.reveals.insert(TASK.to_owned(), crate::store::sessions::PendingReveal::Quote(5, s.epoch, Some(version.clone())));
        s.logs.entry(TASK.into()).or_default().loaded = false;
        assert_eq!(s.take_reveal(TASK), None);
        s.logs.insert(TASK.into(), TaskLog { entries: rows, delta: None, loaded: true });
        assert_eq!(s.take_reveal(TASK), Some(if i == 0 { EntryReveal::Found(5) } else { EntryReveal::Missing(5) }));
        assert_eq!(s.take_reveal(TASK), None);
    }
}
