//! Le partage d'un seul fil : contenu figé, hors du lien, échéance, révocation, altération.

use std::os::unix::fs::MetadataExt as _;
use std::sync::atomic::{AtomicI64, AtomicU8, Ordering};

use super::super::REDACTED;
use super::*;

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;

struct Bed {
    _base: tempfile::TempDir,
    dir: PathBuf,
    now: Arc<AtomicI64>,
    store: ThreadStore,
}

impl Bed {
    fn new() -> Self {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path().join("threads");
        let now = Arc::new(AtomicI64::new(NOW));
        let store = Self::reopen(&dir, &now);
        Self { _base: base, dir, now, store }
    }

    fn reopen(dir: &std::path::Path, now: &Arc<AtomicI64>) -> ThreadStore {
        let now = now.clone();
        ThreadStore::open(dir.to_owned(), Arc::new(move || now.load(Ordering::SeqCst))).unwrap()
    }

    fn share(&self, capture: &Capture, last_turn: u32) -> Created {
        self.store.create(&prepare(capture, last_turn, &[]).unwrap(), HOUR, random).unwrap()
    }
}

fn random(bytes: &mut [u8]) -> bool {
    static NEXT: AtomicU8 = AtomicU8::new(1);
    bytes.fill_with(|| NEXT.fetch_add(1, Ordering::SeqCst).wrapping_mul(37));
    true
}

fn capture(turns: u32) -> Capture {
    let messages = (1..=turns)
        .flat_map(|turn| {
            [
                Message { turn, author: Author::User, text: format!("question {turn}") },
                Message { turn, author: Author::Agent, text: format!("réponse {turn}") },
            ]
        })
        .collect();
    Capture { session: "desk-1".into(), title: "Fil témoin".into(), messages, ..Capture::default() }
}

fn texts(reply: Reply) -> Vec<String> {
    match reply {
        Reply::Page(p) => p.messages.into_iter().map(|m| m.text).collect(),
        Reply::Cover(_) => panic!("page attendue"),
    }
}

#[test]
fn the_link_opens_one_frozen_thread_and_nothing_else() {
    let bed = Bed::new();
    let c = bed.share(&capture(3), 2);
    let ask = |ask: Ask| bed.store.serve(&c.share, &c.token, &ask, "d-lecteur");
    let Reply::Cover(cover) = ask(Ask::Open).unwrap() else { panic!("en-tête attendu") };
    assert_eq!((cover.title.as_str(), cover.last_turn, cover.pages, cover.messages), ("Fil témoin", 2, 1, 4));
    assert_eq!(texts(ask(Ask::Page { index: 0 }).unwrap()), ["question 1", "réponse 1", "question 2", "réponse 2"]);
    assert_eq!(texts(ask(Ask::Turn { turn: 2 }).unwrap()).len(), 4);
    let outside = [
        Ask::Turn { turn: 3 },
        Ask::Page { index: 1 },
        Ask::Thread { id: "desk-1".into() },
        Ask::Thread { id: "desk-2".into() },
        Ask::Version { id: "v2".into() },
        Ask::Project,
        Ask::Tools,
        Ask::Live,
        Ask::Write,
    ];
    for hors in outside {
        assert_eq!(ask(hors.clone()), Err(Refusal::Outside), "{hors:?}");
    }
    // Ni l'identifiant de la session, ni le tour 3 ne sont dans une réponse.
    let all = serde_json::to_string(&(ask(Ask::Open).unwrap(), ask(Ask::Page { index: 0 }).unwrap())).unwrap();
    assert!(!all.contains("desk-1") && !all.contains("question 3"), "{all}");
}

#[test]
fn each_reader_counts_once_however_often_it_reads_or_checks() {
    let bed = Bed::new();
    let c = bed.share(&capture(1), 1);
    let opened = |store: &ThreadStore| store.list(None)[0].opened;
    assert_eq!(opened(&bed.store), 0);
    for _ in 0..4 {
        bed.store.serve(&c.share, &c.token, &Ask::Open, "d-un").unwrap();
        bed.store.serve(&c.share, &c.token, &Ask::Page { index: 0 }, "d-un").unwrap();
    }
    assert_eq!(opened(&bed.store), 1);
    bed.store.serve(&c.share, &c.token, &Ask::Open, "d-deux").unwrap();
    // Un secret faux n'est pas un lecteur.
    assert!(bed.store.serve(&c.share, "0", &Ask::Open, "d-trois").is_err());
    assert_eq!(opened(&bed.store), 2);
    // Une relance de l'hôte ne recompte pas un lecteur connu, et n'écrit pas sa clé.
    let again = Bed::reopen(&bed.dir, &bed.now);
    again.serve(&c.share, &c.token, &Ask::Open, "d-un").unwrap();
    assert_eq!(opened(&again), 2);
    assert!(!std::fs::read_to_string(bed.dir.join(format!("{}.json", c.share))).unwrap().contains("d-un"));
}

#[test]
fn an_unknown_link_and_a_wrong_secret_look_the_same() {
    let bed = Bed::new();
    let c = bed.share(&capture(1), 1);
    let other = bed.share(&capture(1), 1);
    assert_eq!(bed.store.serve("s0", &c.token, &Ask::Open, "d-lecteur"), Err(Refusal::NotFound));
    // Le secret d'un partage n'en ouvre pas un autre.
    assert_eq!(bed.store.serve(&c.share, &other.token, &Ask::Open, "d-lecteur"), Err(Refusal::NotFound));
    let kept = std::fs::read_to_string(bed.dir.join(format!("{}.json", c.share))).unwrap();
    assert!(!kept.contains(&c.token), "le secret n'est jamais écrit");
    assert!(!format!("{c:?}").contains(&c.token));
}

#[test]
fn a_link_ends_at_its_deadline_or_at_its_revocation_and_its_copy_is_erased() {
    let bed = Bed::new();
    let (a, b) = (bed.share(&capture(1), 1), bed.share(&capture(1), 1));
    let page = |c: &Created| bed.store.serve(&c.share, &c.token, &Ask::Page { index: 0 }, "d-lecteur");
    assert!(page(&a).is_ok() && page(&b).is_ok());
    assert_eq!(bed.store.revoke(&a.share), Ok(true));
    assert_eq!(bed.store.revoke(&a.share), Ok(false));
    assert_eq!((page(&a), bed.store.still(&a.share)), (Err(Refusal::Revoked), Err(Refusal::Revoked)));
    assert!(!bed.dir.join(format!("{}.0", a.share)).exists());
    // L'autre lien n'est pas touché, jusqu'à son échéance exacte.
    bed.now.store(NOW + HOUR - 1, Ordering::SeqCst);
    assert!(page(&b).is_ok());
    bed.now.store(NOW + HOUR, Ordering::SeqCst);
    assert_eq!((page(&b), bed.store.still(&b.share)), (Err(Refusal::Expired), Err(Refusal::Expired)));
    // La relance garde les deux refus et retire la copie échue.
    let again = Bed::reopen(&bed.dir, &bed.now);
    assert_eq!(again.serve(&a.share, &a.token, &Ask::Open, "d-lecteur"), Err(Refusal::Revoked));
    assert_eq!(again.serve(&b.share, &b.token, &Ask::Open, "d-lecteur"), Err(Refusal::Expired));
    assert!(!bed.dir.join(format!("{}.0", b.share)).exists());
}

#[test]
fn one_page_that_cannot_be_erased_never_spares_the_others() {
    let bed = Bed::new();
    // Assez de messages pour trois pages.
    let c = bed.share(&capture(50), 50);
    let page = |i: usize| bed.dir.join(format!("{}.{i}", c.share));
    assert!((0..3).all(|i| page(i).is_file()) && !page(3).exists());
    // Un dossier à la place de la première page : `remove_file` échoue.
    std::fs::remove_file(page(0)).unwrap();
    std::fs::create_dir(page(0)).unwrap();
    assert_eq!(bed.store.revoke(&c.share), Err(Refusal::Unavailable), "l'échec est dit");
    assert!(!page(1).exists() && !page(2).exists(), "les pages suivantes sont effacées");
    assert_eq!(bed.store.serve(&c.share, &c.token, &Ask::Page { index: 1 }, "d-lecteur"), Err(Refusal::Revoked));
    // Le retrait est écrit, et l'ouverture suivante finit le ménage.
    std::fs::remove_dir(page(0)).unwrap();
    std::fs::write(page(0), "reste").unwrap();
    let again = Bed::reopen(&bed.dir, &bed.now);
    assert!(!page(0).exists());
    assert_eq!(again.serve(&c.share, &c.token, &Ask::Open, "d-lecteur"), Err(Refusal::Revoked));
}

#[test]
fn a_restart_keeps_the_link_and_a_damaged_copy_is_never_served() {
    let bed = Bed::new();
    let c = bed.share(&capture(1), 1);
    let path = bed.dir.join(format!("{}.0", c.share));
    assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(&bed.dir).unwrap().mode() & 0o777, 0o700);
    let again = Bed::reopen(&bed.dir, &bed.now);
    assert!(again.serve(&c.share, &c.token, &Ask::Page { index: 0 }, "d-lecteur").is_ok());
    let text = std::fs::read_to_string(&path).unwrap().replace("réponse", "retouche");
    std::fs::write(&path, text).unwrap();
    assert_eq!(again.serve(&c.share, &c.token, &Ask::Page { index: 0 }, "d-lecteur"), Err(Refusal::Unavailable));
    std::fs::write(bed.dir.join(format!("{}.json", c.share)), "{").unwrap();
    let now = bed.now.clone();
    assert!(ThreadStore::open(bed.dir.clone(), Arc::new(move || now.load(Ordering::SeqCst))).is_err());
    assert!(bed.dir.join(format!("{}.json", c.share)).exists());
}

#[test]
fn the_preview_is_what_is_shared_redacted_and_bounded() {
    let mut capture = capture(1);
    capture.title = "Revue de /Users/moi/secret".into();
    capture.messages.push(Message { turn: 1, author: Author::Agent, text: "voir projet-prive et ~/x".into() });
    capture.messages.push(Message { turn: 1, author: Author::Agent, text: "é".repeat(MAX_MESSAGE_BYTES) });
    let preview = prepare(&capture, 1, &["projet-prive"]).unwrap();
    assert_eq!((preview.redacted, preview.clipped), (3, 1));
    assert_eq!(preview.title, format!("Revue de {REDACTED}"));
    assert_eq!(preview.messages[2].text, format!("voir {REDACTED} et {REDACTED}"));
    let bed = Bed::new();
    let c = bed.store.create(&preview, HOUR, random).unwrap();
    let mut read = Vec::new();
    let Reply::Cover(cover) = bed.store.serve(&c.share, &c.token, &Ask::Open, "d-lecteur").unwrap() else { panic!() };
    for index in 0..cover.pages {
        read.extend(texts(bed.store.serve(&c.share, &c.token, &Ask::Page { index }, "d-lecteur").unwrap()));
    }
    assert_eq!(read, preview.messages.iter().map(|m| m.text.clone()).collect::<Vec<_>>());
    assert_eq!(prepare(&capture, 0, &[]), Err(Refusal::Invalid));
    assert_eq!(bed.store.create(&preview, 0, random).unwrap_err(), Refusal::Invalid);
    assert_eq!(bed.store.create(&preview, super::super::SHARE_MAX_MS + 1, random).unwrap_err(), Refusal::Invalid);
}

// US99 · T428 : aucun secret reconnaissable ne reste dans ce qui est partagé, ni dans l'aperçu ni
// dans les fichiers de la copie. Toutes les valeurs sont fausses.
#[test]
fn a_shared_thread_keeps_no_recognizable_secret() {
    let github = format!("ghp_{}", "Ab1".repeat(12));
    let aws = format!("AKIA{}", "Z7".repeat(8));
    let mut capture = capture(1);
    capture.title = format!("Utilise {github} pour publier");
    capture.messages = vec![
        Message { turn: 1, author: Author::User, text: format!("Jeton {github}, clé {aws}\nDB_PASSWORD=\"faux-Secret-42\"") },
        Message { turn: 1, author: Author::Agent, text: "J'ai mis faux-Secret-42 dans le fichier.".into() },
    ];
    let preview = prepare(&capture, 1, &[]).unwrap();
    let shown = format!("{} {:?}", preview.title, preview.messages);
    let bed = Bed::new();
    let c = bed.store.create(&preview, HOUR, random).unwrap();
    let mut kept = String::new();
    for file in walk(&bed.dir) {
        kept.push_str(&String::from_utf8_lossy(&std::fs::read(file).unwrap()));
    }
    assert!(kept.contains("pour publier"), "la copie de {} est lue", c.share);
    for secret in [github.as_str(), aws.as_str(), "faux-Secret-42"] {
        assert!(!shown.contains(secret), "aperçu : {shown}");
        assert!(!kept.contains(secret), "copie sur le disque : {kept}");
    }
}

fn walk(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut files = vec![];
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() { files.extend(walk(&path)) } else { files.push(path) }
    }
    files
}
