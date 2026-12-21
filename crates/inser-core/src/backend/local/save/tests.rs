//! Tests de l'enregistrement local : pannes réelles sur des fichiers temporaires.

use super::*;
use std::sync::atomic::AtomicBool;

fn version(bytes: &[u8]) -> DiskVersion {
    DiskVersion::of(bytes)
}

fn base_of(path: &Path) -> SaveBase {
    SaveBase::Version(version(&fs::read(path).unwrap()))
}

fn present(bytes: &[u8]) -> DiskState {
    DiskState::Present(version(bytes))
}

/// Fichiers temporaires laissés dans `dir`.
fn leftovers(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".inser-"))
        .collect()
}

fn fail_at(step: Step) -> impl Fn(Step) -> io::Result<()> {
    move |s| if s == step { Err(io::Error::other("panne simulée")) } else { Ok(()) }
}

/// Pannes simulées à plusieurs étapes.
fn fail_all(steps: &'static [Step]) -> impl Fn(Step) -> io::Result<()> {
    move |s| if steps.contains(&s) { Err(io::Error::other("panne simulée")) } else { Ok(()) }
}

/// Exécute `action` une seule fois, à l'étape `step`.
fn once_at(step: Step, action: impl Fn() -> io::Result<()>) -> impl Fn(Step) -> io::Result<()> {
    let done = AtomicBool::new(false);
    move |s| {
        if s == step && !done.swap(true, Ordering::SeqCst) {
            action()?;
        }
        Ok(())
    }
}

#[test]
fn creation_respects_missing_base_and_never_clobbers() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("neuf.txt");
    let r = save(&file, b"bonjour", &SaveBase::Missing).unwrap();
    assert_eq!(r, SaveOutcome::Saved(version(b"bonjour")));
    assert_eq!(fs::read(&file).unwrap(), b"bonjour");
    // Le fichier existe désormais : une seconde « création » est un conflit.
    let r = save(&file, b"autre", &SaveBase::Missing).unwrap();
    assert_eq!(r, SaveOutcome::Conflict(present(b"bonjour")));
    assert_eq!(fs::read(&file).unwrap(), b"bonjour");
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn creation_racing_an_external_file_is_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    // Le fichier extérieur apparaît juste avant chacun des moyens exclusifs.
    let cases: [(Step, &'static [Step]); 4] = [
        (Step::Replace, &[]),
        (Step::NoReplace, &[]),
        (Step::Link, &[Step::NoReplace]),
        (Step::Exclusive, &[Step::NoReplace, Step::Link]),
    ];
    for (i, (step, unsupported)) in cases.into_iter().enumerate() {
        let file = dir.path().join(format!("course-{i}.txt"));
        let ext = file.clone();
        let fault = move |s: Step| {
            if unsupported.contains(&s) {
                return Err(io::Error::other("non pris en charge (simulé)"));
            }
            if s == step {
                fs::write(&ext, b"externe")?;
            }
            Ok(())
        };
        let r = save_with(&file, b"moi", &SaveBase::Missing, &fault).unwrap();
        assert_eq!(r, SaveOutcome::Conflict(present(b"externe")), "{step:?}");
        assert_eq!(fs::read(&file).unwrap(), b"externe", "{step:?}");
        assert!(leftovers(dir.path()).is_empty(), "{step:?}");
    }
}

#[test]
fn creation_without_rename_or_link_support_stays_exclusive() {
    let dir = tempfile::tempdir().unwrap();
    let unsupported = fail_all(&[Step::NoReplace, Step::Link]);
    let file = dir.path().join("neuf.txt");
    let r = save_with(&file, b"contenu neuf", &SaveBase::Missing, &unsupported).unwrap();
    assert_eq!(r, SaveOutcome::Saved(version(b"contenu neuf")));
    assert_eq!(fs::read(&file).unwrap(), b"contenu neuf");
    // Une seconde création ne remplace rien.
    let r = save_with(&file, b"autre", &SaveBase::Missing, &unsupported).unwrap();
    assert_eq!(r, SaveOutcome::Conflict(present(b"contenu neuf")));
    assert_eq!(fs::read(&file).unwrap(), b"contenu neuf");
    assert!(leftovers(dir.path()).is_empty());

    // Panne au milieu de l'écriture directe : le fichier à moitié écrit est retiré.
    let fresh = dir.path().join("interrompu.txt");
    let err =
        save_with(&fresh, b"jamais entier", &SaveBase::Missing, &fail_all(&[Step::NoReplace, Step::Link, Step::WriteInPlace]))
            .unwrap_err();
    assert!(err.to_string().contains("panne simulée"), "{err}");
    assert!(!fresh.exists());
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn replace_checks_the_version() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, b"v1").unwrap();
    let base = base_of(&file);
    fs::write(&file, b"externe").unwrap();
    let r = save(&file, b"moi", &base).unwrap();
    assert_eq!(r, SaveOutcome::Conflict(present(b"externe")));
    assert_eq!(fs::read(&file).unwrap(), b"externe");

    // Version à jour : écrit.
    let r = save(&file, b"moi", &base_of(&file)).unwrap();
    assert_eq!(r, SaveOutcome::Saved(version(b"moi")));
    assert_eq!(fs::read(&file).unwrap(), b"moi");
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn deleted_file_is_not_recreated_silently() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, b"v1").unwrap();
    let base = base_of(&file);
    fs::remove_file(&file).unwrap();
    let r = save(&file, b"moi", &base).unwrap();
    assert_eq!(r, SaveOutcome::Conflict(DiskState::Missing));
    assert!(!file.exists());
    // Résolution explicite : recréer.
    let r = save(&file, b"moi", &SaveBase::Missing).unwrap();
    assert_eq!(r, SaveOutcome::Saved(version(b"moi")));
    assert_eq!(fs::read(&file).unwrap(), b"moi");
}

#[test]
fn deletion_during_the_save_is_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, b"v1").unwrap();
    let ext = file.clone();
    let r = save_with(&file, b"moi", &base_of(&file), &once_at(Step::BeforeReplace, || fs::remove_file(&ext))).unwrap();
    assert_eq!(r, SaveOutcome::Conflict(DiskState::Missing));
    assert!(!file.exists());
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn external_write_during_the_save_is_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, b"v1").unwrap();
    let base = base_of(&file);
    let ext = file.clone();
    let fault = move |s: Step| {
        if s == Step::BeforeReplace {
            fs::write(&ext, b"pendant")?;
        }
        Ok(())
    };
    let r = save_with(&file, b"moi", &base, &fault).unwrap();
    assert_eq!(r, SaveOutcome::Conflict(present(b"pendant")));
    assert_eq!(fs::read(&file).unwrap(), b"pendant");
    assert!(leftovers(dir.path()).is_empty());
}

/// Le fichier est renommé et un autre prend son nom pendant l'enregistrement : jamais
/// d'écriture dans le fichier parti ; le nouveau est comparé à la version attendue.
#[test]
fn external_rename_during_the_save_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    let gone = dir.path().join("parti.txt");
    for (newcomer, expected) in
        [(&b"remplacant"[..], SaveOutcome::Conflict(present(b"remplacant"))), (&b"v1"[..], SaveOutcome::Saved(version(b"moi")))]
    {
        fs::write(&file, b"v1").unwrap();
        let (from, to) = (file.clone(), gone.clone());
        let swap = once_at(Step::BeforeReplace, move || {
            fs::rename(&from, &to)?;
            fs::write(&from, newcomer)
        });
        let r = save_with(&file, b"moi", &base_of(&file), &swap).unwrap();
        assert_eq!(r, expected);
        assert_eq!(fs::read(&gone).unwrap(), b"v1");
        let now = fs::read(&file).unwrap();
        assert_eq!(now, if matches!(expected, SaveOutcome::Saved(_)) { &b"moi"[..] } else { newcomer });
        assert!(leftovers(dir.path()).is_empty());
    }
}

/// Une cible qui change à chaque tentative : erreur visible après quelques reprises, rien
/// d'écrit.
#[test]
fn endlessly_moving_target_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, b"v1").unwrap();
    let n = AtomicU64::new(0);
    let (path, d) = (file.clone(), dir.path().to_path_buf());
    let fault = move |s: Step| {
        if s == Step::BeforeReplace {
            let i = n.fetch_add(1, Ordering::SeqCst);
            fs::rename(&path, d.join(format!("parti-{i}.txt")))?;
            fs::write(&path, b"v1")?;
        }
        Ok(())
    };
    for base in [SaveBase::Any, base_of(&file)] {
        let err = save_with(&file, b"moi", &base, &fault).unwrap_err();
        assert!(err.to_string().contains("kept changing") || err.to_string().contains("n'a cessé"), "{err}");
        assert_eq!(fs::read(&file).unwrap(), b"v1");
    }
    assert!(leftovers(dir.path()).is_empty());
}

/// Droit de modification retiré pendant l'enregistrement (Unix et Windows) : le renommage
/// rendrait au fichier ses anciens droits ; la reprise le trouve en lecture seule et refuse,
/// version précédente intacte et lecture seule gardée.
#[test]
fn made_read_only_during_the_save_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    for base in [SaveBase::Any, base_of_v1()] {
        fs::write(&file, b"v1").unwrap();
        let original = fs::metadata(&file).unwrap().permissions();
        let path = file.clone();
        let lock = once_at(Step::BeforeReplace, move || {
            let mut perms = fs::metadata(&path)?.permissions();
            perms.set_readonly(true);
            fs::set_permissions(&path, perms)
        });
        let r = save_with(&file, b"moi", &base, &lock);
        let still_ro = fs::metadata(&file).unwrap().permissions().readonly();
        let writable = OpenOptions::new().write(true).open(&file).is_ok();
        fs::set_permissions(&file, original).unwrap();
        // Superutilisateur : la lecture seule ne s'applique pas.
        if writable {
            continue;
        }
        let err = r.unwrap_err();
        assert!(matches!(&err, BackendError::Io(e) if e.kind() == io::ErrorKind::PermissionDenied), "{err}");
        assert!(still_ro, "lecture seule gardée");
        assert_eq!(fs::read(&file).unwrap(), b"v1");
        assert!(leftovers(dir.path()).is_empty());
    }
}

fn base_of_v1() -> SaveBase {
    SaveBase::Version(version(b"v1"))
}

#[test]
fn failures_keep_the_previous_version() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    let old = vec![b'o'; 4096];
    let new = vec![b'n'; 8192];
    for step in [Step::WriteTemp, Step::SyncTemp, Step::BeforeReplace, Step::Replace] {
        fs::write(&file, &old).unwrap();
        for base in [SaveBase::Any, base_of(&file)] {
            let err = save_with(&file, &new, &base, &fail_at(step)).unwrap_err();
            assert!(err.to_string().contains("panne simulée"), "{step:?}: {err}");
            assert_eq!(fs::read(&file).unwrap(), old, "{step:?}");
            assert!(leftovers(dir.path()).is_empty(), "{step:?}");
        }
    }
    // Création interrompue : rien n'apparaît.
    let fresh = dir.path().join("neuf.txt");
    for step in [Step::WriteTemp, Step::BeforeReplace, Step::Replace, Step::Exclusive] {
        let fault = |s: Step| match s {
            Step::NoReplace | Step::Link => Err(io::Error::other("non pris en charge (simulé)")),
            _ => fail_at(step)(s),
        };
        assert!(save_with(&fresh, b"x", &SaveBase::Missing, &fault).is_err(), "{step:?}");
        assert!(!fresh.exists(), "{step:?}");
    }
    assert!(leftovers(dir.path()).is_empty());
}

/// Métadonnées non reprises : réécriture sur place plutôt qu'un remplacement qui les perdrait.
#[test]
fn metadata_failure_rewrites_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, b"ancien contenu").unwrap();
    let before = ident_at(&file).unwrap().unwrap().id;
    let r = save_with(&file, b"nouveau", &base_of(&file), &fail_at(Step::Metadata)).unwrap();
    assert_eq!(r, SaveOutcome::Saved(version(b"nouveau")));
    assert_eq!(fs::read(&file).unwrap(), b"nouveau");
    assert_eq!(ident_at(&file).unwrap().unwrap().id, before);
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn missing_folder_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("absent/a.txt");
    assert!(save(&file, b"x", &SaveBase::Any).is_err());
    assert!(save(&file, b"x", &SaveBase::Missing).is_err());
}

#[test]
fn folder_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    fs::create_dir(&sub).unwrap();
    assert!(save(&sub, b"x", &SaveBase::Any).is_err());
    assert!(sub.is_dir());
}

#[test]
fn large_files_hash_like_in_memory() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gros.bin");
    let bytes: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    fs::write(&file, &bytes).unwrap();
    assert_eq!(hash_file(&file).unwrap(), version(&bytes));
}

#[test]
fn concurrent_saves_are_serialized() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, b"v0").unwrap();
    let base = base_of(&file);
    let saved = Arc::new(AtomicU64::new(0));
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let (file, saved) = (file.clone(), saved.clone());
            std::thread::spawn(move || {
                let text = format!("version {i} ").repeat(2000);
                match save(&file, text.as_bytes(), &base).unwrap() {
                    SaveOutcome::Saved(_) => {
                        saved.fetch_add(1, Ordering::SeqCst);
                    }
                    SaveOutcome::Conflict(DiskState::Present(_)) => {}
                    other => panic!("{other:?}"),
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    // Même version de départ : une seule écriture passe, les autres sont des conflits.
    assert_eq!(saved.load(Ordering::SeqCst), 1);
    let text = fs::read_to_string(&file).unwrap();
    assert!((0..8).any(|i| text == format!("version {i} ").repeat(2000)));

    // Sans contrôle : chaque écriture est entière, jamais mêlée.
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let file = file.clone();
            std::thread::spawn(move || {
                save(&file, format!("libre {i} ").repeat(3000).as_bytes(), &SaveBase::Any).unwrap();
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let text = fs::read_to_string(&file).unwrap();
    assert!((0..8).any(|i| text == format!("libre {i} ").repeat(3000)));
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn case_variants_share_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().to_path_buf();
    // Absent comme présent : même clé, quelle que soit la casse.
    let absent = lock_key(&real.join("Neuf.TXT"), &real).unwrap();
    assert_eq!(absent, lock_key(&real.join("neuf.txt"), &real).unwrap());
    fs::write(real.join("Neuf.TXT"), b"x").unwrap();
    assert_eq!(lock_key(&real.join("Neuf.TXT"), &real).unwrap(), absent);
}

/// Deux orthographes d'un même fichier (casse sur un volume insensible à la casse, forme
/// Unicode NFC/NFD sous APFS) : les enregistrements contrôlés sont sérialisés, une seule
/// écriture passe. Le premier s'arrête juste avant son renommage, après ses vérifications ;
/// sans verrou commun, le second passerait aussi et l'une des deux écritures serait perdue.
#[test]
fn name_aliases_are_serialized() {
    let dir = tempfile::tempdir().unwrap();
    let pairs = [("Casse.txt", "casse.txt"), ("e\u{301}t\u{e9}.txt", "\u{e9}te\u{301}.txt")];
    let mut tried = 0;
    for (first, second) in pairs {
        let (one, two) = (dir.path().join(first), dir.path().join(second));
        fs::write(&one, b"v0").unwrap();
        if !two.exists() {
            // Volume qui distingue ces noms : pas d'alias à sérialiser.
            fs::remove_file(&one).unwrap();
            continue;
        }
        tried += 1;
        let base = base_of(&one);
        let (tx, rx) = std::sync::mpsc::channel();
        let racer = std::thread::spawn(move || {
            let pause = once_at(Step::Replace, move || {
                tx.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(300));
                Ok(())
            });
            save_with(&one, b"premier", &base, &pause).unwrap()
        });
        rx.recv().unwrap();
        let r2 = save(&two, b"second", &base).unwrap();
        let r1 = racer.join().unwrap();
        assert_eq!(r1, SaveOutcome::Saved(version(b"premier")), "{first}");
        assert_eq!(r2, SaveOutcome::Conflict(present(b"premier")), "{second}");
        assert_eq!(fs::read(&two).unwrap(), b"premier");
        assert!(leftovers(dir.path()).is_empty());
        fs::remove_file(&two).unwrap();
    }
    eprintln!("alias de noms vérifiés sur ce volume : {tried}");
}

// Liens physiques : Unix et NTFS (même comportement attendu sous Windows).

/// Un lien physique créé pendant l'écriture du temporaire : le renommage l'aurait détaché
/// (ancien contenu sous l'autre nom). L'enregistrement reprend par la réécriture sur place.
#[test]
fn hardlink_created_during_the_save_shares_the_new_content() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("un.txt");
    let two = dir.path().join("deux.txt");
    for checked in [true, false] {
        let _ = fs::remove_file(&two);
        fs::write(&one, b"ancien").unwrap();
        let id = ident_at(&one).unwrap().unwrap().id;
        let base = if checked { base_of(&one) } else { SaveBase::Any };
        let (from, to) = (one.clone(), two.clone());
        let link = once_at(Step::BeforeReplace, move || fs::hard_link(&from, &to));
        let r = save_with(&one, b"nouveau", &base, &link).unwrap();
        assert_eq!(r, SaveOutcome::Saved(version(b"nouveau")), "{base:?}");
        assert_eq!(fs::read(&one).unwrap(), b"nouveau", "{base:?}");
        assert_eq!(fs::read(&two).unwrap(), b"nouveau", "{base:?}");
        assert_eq!(ident_at(&one).unwrap().unwrap().id, id, "{base:?}");
        assert!(leftovers(dir.path()).is_empty(), "{base:?}");
    }
}

#[test]
fn hardlinks_share_the_new_content() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("un.txt");
    let two = dir.path().join("deux.txt");
    fs::write(&one, b"commun").unwrap();
    fs::hard_link(&one, &two).unwrap();
    let id = ident_at(&one).unwrap().unwrap().id;
    let r = save(&two, b"nouveau contenu plus long", &base_of(&two)).unwrap();
    assert_eq!(r, SaveOutcome::Saved(version(b"nouveau contenu plus long")));
    assert_eq!(fs::read(&one).unwrap(), b"nouveau contenu plus long");
    assert_eq!(ident_at(&two).unwrap().unwrap().id, id);
    // Plus court : la fin est coupée.
    save(&one, b"court", &base_of(&one)).unwrap();
    assert_eq!(fs::read(&two).unwrap(), b"court");
    // Sans contrôle aussi.
    save(&one, b"libre", &SaveBase::Any).unwrap();
    assert_eq!(fs::read(&two).unwrap(), b"libre");
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn metadata_budget_is_checked_before_allocating_or_reading_the_value() {
    let result = sized(10, |ptr, n| {
        assert!(ptr.is_null());
        assert_eq!(n, 0);
        11
    });
    assert!(result.is_err());
    assert!(sized(0, |_, _| 0).unwrap().is_empty());
}

/// Lecteur sans fin qui compte les octets servis.
struct Endless {
    served: u64,
}

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        buf.fill(b'x');
        self.served += buf.len() as u64;
        Ok(buf.len())
    }
}

impl Seek for Endless {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Ok(0)
    }
}

#[test]
fn hashing_never_reads_past_the_limit() {
    // Fichier sans fin (métadonnées mensongères, journal qui grossit) : un octet de trop au plus.
    let mut endless = Endless { served: 0 };
    assert_eq!(hash_reader(&mut endless, 1000).unwrap(), None);
    assert!(endless.served <= 1001, "{} octets lus", endless.served);
    // Exactement à la limite : même empreinte qu'en mémoire.
    let bytes = vec![7u8; 1000];
    assert_eq!(hash_reader(&mut io::Cursor::new(&bytes), 1000).unwrap(), Some(version(&bytes)));
    assert_eq!(hash_reader(&mut io::Cursor::new(&bytes), 999).unwrap(), None);
}

fn sparse(path: &Path, len: u64) {
    File::create(path).unwrap().set_len(len).unwrap();
}

#[test]
fn oversized_target_is_refused_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("gros.log");
    let limit = crate::backend::local::MAX_FILE_BYTES;
    sparse(&file, limit + 1);
    let err = save(&file, b"moi", &SaveBase::Version(version(b"petit"))).unwrap_err();
    assert!(matches!(err, BackendError::Other(_)), "{err}");
    assert_eq!(fs::metadata(&file).unwrap().len(), limit + 1);
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn legitimate_version_beyond_the_open_limit_is_still_saved() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("long.bin");
    let len = crate::backend::local::MAX_FILE_BYTES + 1;
    sparse(&file, len);
    let base = SaveBase::Version(version(&vec![0u8; len as usize]));
    assert_eq!(save(&file, b"court", &base).unwrap(), SaveOutcome::Saved(version(b"court")));
    assert_eq!(fs::read(&file).unwrap(), b"court");
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn target_growing_during_the_save_is_refused_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("journal.log");
    let limit = crate::backend::local::MAX_FILE_BYTES;
    fs::write(&file, b"v1").unwrap();
    let ext = file.clone();
    // Même fichier (même inode) qui grossit entre la première et la dernière lecture.
    let grow = once_at(Step::BeforeReplace, || OpenOptions::new().write(true).open(&ext)?.set_len(limit + 1));
    let err = save_with(&file, b"moi", &base_of(&file), &grow).unwrap_err();
    assert!(matches!(err, BackendError::Other(_)), "{err}");
    assert_eq!(fs::metadata(&file).unwrap().len(), limit + 1);
    let mut head = [0u8; 2];
    File::open(&file).unwrap().read_exact(&mut head).unwrap();
    assert_eq!(&head, b"v1");
    assert!(leftovers(dir.path()).is_empty());

    // Création : un très gros fichier apparu entre-temps n'est ni lu en entier ni remplacé.
    let fresh = dir.path().join("apparu.log");
    let ext = fresh.clone();
    let appear = once_at(Step::Replace, || File::create(&ext)?.set_len(limit + 1));
    let err = save_with(&fresh, b"moi", &SaveBase::Missing, &appear).unwrap_err();
    assert!(matches!(err, BackendError::Other(_)), "{err}");
    assert_eq!(fs::metadata(&fresh).unwrap().len(), limit + 1);
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn growth_beyond_an_odd_limit_names_the_exact_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("borne.bin");
    // Version attendue de 20 Mio + 1 : la borne n'est pas un nombre entier de Mo.
    let odd = crate::backend::local::MAX_FILE_BYTES + 1;
    sparse(&file, odd);
    let base = SaveBase::Version(version(&vec![0u8; odd as usize]));
    let ext = file.clone();
    let grow = once_at(Step::BeforeReplace, || OpenOptions::new().write(true).open(&ext)?.set_len(odd + 1));
    let err = save_with(&file, b"moi", &base, &grow).unwrap_err().to_string();
    assert!(err.contains("larger than 20971521 bytes:") && err.contains("neither compared nor replaced"), "{err}");
    assert_eq!(fs::metadata(&file).unwrap().len(), odd + 1);
    assert!(leftovers(dir.path()).is_empty());
    crate::i18n::with_language(crate::i18n::Language::French, || {
        let fr = too_large(&file, odd).to_string();
        assert!(fr.contains("dépasse 20971521 octets :"), "{fr}");
        // Borne entière : toujours en Mo.
        let fr = too_large(&file, odd - 1).to_string();
        assert!(fr.contains("dépasse 20 Mo :"), "{fr}");
    });
    assert!(too_large(&file, odd - 1).to_string().contains("larger than 20 MB:"));

    // Même limite lorsque les liens physiques imposent une sauvegarde sur place.
    let alias = dir.path().join("autre.bin");
    fs::hard_link(&file, &alias).unwrap();
    OpenOptions::new().write(true).open(&alias).unwrap().set_len(odd).unwrap();
    let grow = once_at(Step::BeforeReplace, || OpenOptions::new().write(true).open(&alias)?.set_len(odd + 1));
    let err = save_with(&file, b"moi", &base, &grow).unwrap_err().to_string();
    assert!(err.contains("larger than 20971521 bytes"), "{err}");
    for path in [&file, &alias] {
        assert_eq!(fs::metadata(path).unwrap().len(), odd + 1);
    }
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn huge_unchecked_hardlink_is_not_truncated_for_an_unbounded_backup() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("un.txt");
    let two = dir.path().join("deux.txt");
    let limit = crate::backend::local::MAX_FILE_BYTES;
    let file = File::create(&one).unwrap();
    file.set_len(limit + 1).unwrap();
    drop(file);
    fs::hard_link(&one, &two).unwrap();
    assert!(matches!(save(&one, b"court", &SaveBase::Any), Err(BackendError::TooLarge(_, _))));
    for path in [&one, &two] {
        assert_eq!(fs::metadata(path).unwrap().len(), limit + 1);
    }
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn hardlink_external_write_during_the_save_is_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("un.txt");
    let two = dir.path().join("deux.txt");
    fs::write(&one, b"ancien").unwrap();
    fs::hard_link(&one, &two).unwrap();
    let ext = two.clone();
    // Écriture extérieure sur place (même inode) à la dernière étape.
    let r = save_with(&one, b"moi", &base_of(&one), &once_at(Step::BeforeReplace, || fs::write(&ext, b"pendant"))).unwrap();
    assert_eq!(r, SaveOutcome::Conflict(present(b"pendant")));
    assert_eq!(fs::read(&one).unwrap(), b"pendant");
    assert_eq!(fs::read(&two).unwrap(), b"pendant");
    assert!(leftovers(dir.path()).is_empty());
}

/// Fichier à liens physiques renommé pendant la réécriture sur place : le fichier parti
/// n'est jamais touché, le chemin demandé est le seul écrit.
#[test]
fn hardlink_external_rename_during_the_save_is_detected() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("un.txt");
    let two = dir.path().join("deux.txt");
    let gone = dir.path().join("parti.txt");
    for (newcomer, saved) in [(&b"remplacant"[..], false), (&b"ancien"[..], true)] {
        let _ = fs::remove_file(&two);
        let _ = fs::remove_file(&gone);
        fs::write(&one, b"ancien").unwrap();
        fs::hard_link(&one, &two).unwrap();
        let (from, to) = (one.clone(), gone.clone());
        let swap = once_at(Step::BeforeReplace, move || {
            fs::rename(&from, &to)?;
            fs::write(&from, newcomer)
        });
        let r = save_with(&one, b"moi", &base_of(&one), &swap).unwrap();
        if saved {
            assert_eq!(r, SaveOutcome::Saved(version(b"moi")));
            assert_eq!(fs::read(&one).unwrap(), b"moi");
        } else {
            assert_eq!(r, SaveOutcome::Conflict(present(newcomer)));
            assert_eq!(fs::read(&one).unwrap(), newcomer);
        }
        // L'ancien fichier (deux noms) garde son contenu.
        assert_eq!(fs::read(&two).unwrap(), b"ancien");
        assert_eq!(fs::read(&gone).unwrap(), b"ancien");
        assert!(leftovers(dir.path()).is_empty());
    }
}

#[test]
fn hardlink_trial_failure_leaves_the_file_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("un.txt");
    fs::write(&one, b"ancien").unwrap();
    fs::hard_link(&one, dir.path().join("deux.txt")).unwrap();
    assert!(save_with(&one, b"nouveau", &base_of(&one), &fail_at(Step::WriteTemp)).is_err());
    assert_eq!(fs::read(&one).unwrap(), b"ancien");
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn in_place_failure_restores_the_old_content() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("un.txt");
    fs::write(&one, b"ancien contenu").unwrap();
    fs::hard_link(&one, dir.path().join("deux.txt")).unwrap();
    let err = save_with(&one, b"nouveau contenu bien plus long", &base_of(&one), &fail_at(Step::WriteInPlace)).unwrap_err();
    assert!(err.to_string().contains("panne simulée"));
    assert_eq!(fs::read(&one).unwrap(), b"ancien contenu");
    assert!(leftovers(dir.path()).is_empty());
}

#[test]
fn failed_restore_keeps_a_recovery_copy() {
    let dir = tempfile::tempdir().unwrap();
    let one = dir.path().join("un.txt");
    fs::write(&one, b"ancien contenu").unwrap();
    fs::hard_link(&one, dir.path().join("deux.txt")).unwrap();
    let failed = AtomicBool::new(false);
    let fault = |s: Step| {
        if matches!(s, Step::WriteInPlace | Step::Restore) {
            failed.store(true, Ordering::SeqCst);
            return Err(io::Error::other("panne simulée"));
        }
        Ok(())
    };
    let err = save_with(&one, b"nouveau contenu", &base_of(&one), &fault).unwrap_err();
    assert!(failed.load(Ordering::SeqCst));
    let copies: Vec<String> = leftovers(dir.path()).into_iter().filter(|n| n.contains("recovered")).collect();
    assert_eq!(copies.len(), 1, "{err}");
    assert!(err.to_string().contains(&copies[0]), "{err}");
    assert_eq!(fs::read(dir.path().join(&copies[0])).unwrap(), b"ancien contenu");
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    #[test]
    fn permissions_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("script.sh");
        fs::write(&file, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o751)).unwrap();
        save(&file, b"#!/bin/sh\necho ok\n", &base_of(&file)).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o7777, 0o751);
        assert_eq!(fs::read(&file).unwrap(), b"#!/bin/sh\necho ok\n");
    }

    /// `chmod` pendant l'enregistrement : le contenu est enregistré et le nouveau mode gardé
    /// (le fichier temporaire portait l'ancien).
    #[test]
    fn mode_change_during_the_save_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("script.sh");
        for base in [SaveBase::Any, base_of_bytes(b"v1")] {
            fs::write(&file, b"v1").unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            let path = file.clone();
            let chmod = once_at(Step::BeforeReplace, move || fs::set_permissions(&path, fs::Permissions::from_mode(0o755)));
            let r = save_with(&file, b"moi", &base, &chmod).unwrap();
            assert_eq!(r, SaveOutcome::Saved(version(b"moi")));
            assert_eq!(fs::read(&file).unwrap(), b"moi");
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o7777, 0o755);
            assert!(leftovers(dir.path()).is_empty());
        }
    }

    /// Groupe changé pendant l'enregistrement (vers un autre groupe de l'utilisateur, sans
    /// privilège) : gardé. Sans second groupe disponible, rien à vérifier.
    #[test]
    fn group_change_during_the_save_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"v1").unwrap();
        let gid = fs::metadata(&file).unwrap().gid();
        // Groupes de l'utilisateur par `id -G` (`libc` n'est une dépendance que sous macOS).
        let groups = std::process::Command::new("id")
            .arg("-G")
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default();
        let other = groups
            .split_whitespace()
            .filter_map(|g| g.parse::<u32>().ok())
            .find(|g| *g != gid && std::os::unix::fs::chown(&file, None, Some(*g)).is_ok());
        let Some(other) = other else { return };
        std::os::unix::fs::chown(&file, None, Some(gid)).unwrap();
        let path = file.clone();
        let chgrp = once_at(Step::BeforeReplace, move || std::os::unix::fs::chown(&path, None, Some(other)));
        let r = save_with(&file, b"moi", &base_of(&file), &chgrp).unwrap();
        assert_eq!(r, SaveOutcome::Saved(version(b"moi")));
        assert_eq!(fs::read(&file).unwrap(), b"moi");
        assert_eq!(fs::metadata(&file).unwrap().gid(), other);
        assert!(leftovers(dir.path()).is_empty());
    }

    #[test]
    fn read_only_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ro.txt");
        fs::write(&file, b"garde").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        // Superutilisateur : la lecture seule ne s'applique pas.
        if OpenOptions::new().write(true).open(&file).is_ok() {
            return;
        }
        for base in [base_of(&file), SaveBase::Any] {
            let err = save(&file, b"perdu", &base).unwrap_err();
            assert!(matches!(&err, BackendError::Io(e) if e.kind() == io::ErrorKind::PermissionDenied), "{err}");
            assert_eq!(fs::read(&file).unwrap(), b"garde");
        }
        assert!(leftovers(dir.path()).is_empty());
    }

    /// Fichier en écriture seule : l'écriture sans contrôle le remplace comme avant ; un
    /// contrôle de version, qui doit le lire, échoue visiblement sans rien toucher.
    #[test]
    fn write_only_file_accepts_unconditional_saves() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("wo.txt");
        fs::write(&file, b"ancien").unwrap();
        let base = base_of(&file);
        fs::set_permissions(&file, fs::Permissions::from_mode(0o200)).unwrap();
        // Superutilisateur : le droit de lecture ne s'applique pas.
        if File::open(&file).is_ok() {
            return;
        }
        assert!(save(&file, b"refus", &base).is_err());
        let r = save(&file, b"nouveau", &SaveBase::Any).unwrap();
        assert_eq!(r, SaveOutcome::Saved(version(b"nouveau")));
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o200);

        // À plusieurs liens : la réécriture sur place devrait relire l'ancien contenu pour
        // pouvoir le remettre ; refus visible, rien d'écrit.
        let two = dir.path().join("wo-lien.txt");
        fs::hard_link(&file, &two).unwrap();
        assert!(save(&file, b"sans filet", &SaveBase::Any).is_err());

        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"nouveau");
        assert_eq!(fs::read(&two).unwrap(), b"nouveau");
        assert!(leftovers(dir.path()).is_empty());
    }

    #[test]
    fn symlink_target_is_replaced_and_link_kept() {
        let dir = tempfile::tempdir().unwrap();
        let real_dir = dir.path().join("vrai");
        fs::create_dir(&real_dir).unwrap();
        let real = real_dir.join("cible.txt");
        fs::write(&real, b"v1").unwrap();
        let link = dir.path().join("lien.txt");
        symlink("vrai/cible.txt", &link).unwrap();
        let r = save(&link, b"v2", &base_of(&link)).unwrap();
        assert_eq!(r, SaveOutcome::Saved(version(b"v2")));
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&real).unwrap(), b"v2");
        assert!(leftovers(dir.path()).is_empty() && leftovers(&real_dir).is_empty());

        // Lien cassé : la création passe par le lien, qui reste un lien.
        let dangling = dir.path().join("cassé.txt");
        symlink("vrai/nouveau.txt", &dangling).unwrap();
        save(&dangling, b"neuf", &SaveBase::Missing).unwrap();
        assert!(fs::symlink_metadata(&dangling).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(real_dir.join("nouveau.txt")).unwrap(), b"neuf");

        // Boucle de liens : erreur, rien d'écrit.
        let a = dir.path().join("a");
        let b = dir.path().join("b");
        symlink(&b, &a).unwrap();
        symlink(&a, &b).unwrap();
        assert!(save(&a, b"x", &SaveBase::Any).is_err());
    }

    /// Lien redirigé pendant l'enregistrement : l'ancienne destination n'est jamais
    /// modifiée ; la nouvelle est comparée à la version attendue (ou écrite sans contrôle).
    #[test]
    fn symlink_retargeted_during_the_save_follows_the_new_destination() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.txt"), dir.path().join("b.txt"));
        let link = dir.path().join("lien.txt");
        let retarget = |link: PathBuf| {
            once_at(Step::BeforeReplace, move || {
                fs::remove_file(&link)?;
                symlink("b.txt", &link)
            })
        };
        let cases = [
            (base_of_bytes(b"v1"), b"autre".as_slice(), SaveOutcome::Conflict(present(b"autre"))),
            (SaveBase::Any, b"autre".as_slice(), SaveOutcome::Saved(version(b"moi"))),
        ];
        for (base, other, expected) in cases {
            fs::write(&a, b"v1").unwrap();
            fs::write(&b, other).unwrap();
            let _ = fs::remove_file(&link);
            symlink("a.txt", &link).unwrap();
            let r = save_with(&link, b"moi", &base, &retarget(link.clone())).unwrap();
            assert_eq!(r, expected);
            assert_eq!(fs::read(&a).unwrap(), b"v1", "ancienne destination intacte");
            // Ce que l'on lit par le lien est ce qui a été rapporté.
            let through = fs::read(&link).unwrap();
            match r {
                SaveOutcome::Saved(_) => assert_eq!(through, b"moi"),
                _ => assert_eq!(through, other),
            }
            assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        }

        // Création à travers un lien cassé redirigé vers un fichier existant : conflit.
        fs::write(&b, b"autre").unwrap();
        let _ = fs::remove_file(&link);
        symlink("absent.txt", &link).unwrap();
        let r = save_with(&link, b"moi", &SaveBase::Missing, &retarget(link.clone())).unwrap();
        assert_eq!(r, SaveOutcome::Conflict(present(b"autre")));
        assert_eq!(fs::read(&b).unwrap(), b"autre");
        assert!(!dir.path().join("absent.txt").exists());
        assert!(leftovers(dir.path()).is_empty());
    }

    fn base_of_bytes(bytes: &[u8]) -> SaveBase {
        SaveBase::Version(version(bytes))
    }

    #[test]
    fn atomic_replacement_changes_the_inode_but_keeps_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"v1").unwrap();
        let before = fs::metadata(&file).unwrap();
        save(&file, b"v2", &base_of(&file)).unwrap();
        let after = fs::metadata(&file).unwrap();
        assert_ne!(before.ino(), after.ino());
        assert_eq!((before.uid(), before.gid()), (after.uid(), after.gid()));
    }

    /// Partie enfant de `file_size_limit_keeps_the_previous_version`, lancée sous
    /// `ulimit -f` ; sans la variable, ne fait rien.
    #[test]
    #[ignore]
    fn file_size_limit_child() {
        let Some(file) = std::env::var_os("INSER_SAVE_FSIZE_FILE") else { return };
        let file = PathBuf::from(file);
        let base = base_of(&file);
        let r = save(&file, &vec![b'n'; 8192], &base);
        assert!(r.is_err(), "{r:?}");
        let r = save(&file, &vec![b'n'; 8192], &SaveBase::Any);
        assert!(r.is_err(), "{r:?}");
    }

    /// Limite de taille de fichier de 4096 octets (`ulimit -f 4`, 2048 si le shell compte en blocs
    /// de 512) : enregistrer 8192
    /// octets échoue sans toucher à la version précédente.
    #[test]
    fn file_size_limit_keeps_the_previous_version() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("limite.txt");
        let old = vec![b'o'; 4096];
        fs::write(&file, &old).unwrap();
        let exe = std::env::current_exe().unwrap();
        let out = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("trap '' XFSZ; ulimit -f 4 && exec \"$0\" --exact backend::local::save::tests::unix::file_size_limit_child --ignored --test-threads=1")
            .arg(&exe)
            .env("INSER_SAVE_FSIZE_FILE", &file)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{:?}\n{}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(fs::read(&file).unwrap(), old);
        assert!(leftovers(dir.path()).is_empty());
    }

    #[test]
    fn read_only_folder_rewrites_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("ro");
        fs::create_dir(&sub).unwrap();
        let file = sub.join("a.txt");
        fs::write(&file, b"v1").unwrap();
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o555)).unwrap();
        let r = save(&file, b"v2", &base_of(&file));
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(r.unwrap(), SaveOutcome::Saved(version(b"v2")));
        assert_eq!(fs::read(&file).unwrap(), b"v2");
        assert!(leftovers(&sub).is_empty());
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::ffi::CString;
    use std::os::macos::fs::MetadataExt as _;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";

    fn c(path: &Path) -> CString {
        CString::new(path.as_os_str().as_bytes()).unwrap()
    }

    fn set_xattr(path: &Path, name: &str, value: &[u8]) {
        let name = CString::new(name).unwrap();
        // SAFETY : chaînes terminées par un zéro, tampon de la taille annoncée.
        let r = unsafe { libc::setxattr(c(path).as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0, 0) };
        assert_eq!(r, 0, "{}", io::Error::last_os_error());
    }

    fn get_xattr(path: &Path, name: &str) -> Option<Vec<u8>> {
        let name = CString::new(name).unwrap();
        let mut buf = vec![0u8; 4096];
        // SAFETY : idem.
        let n = unsafe { libc::getxattr(c(path).as_ptr(), name.as_ptr(), buf.as_mut_ptr().cast(), buf.len(), 0, 0) };
        (n >= 0).then(|| {
            buf.truncate(n as usize);
            buf
        })
    }

    /// ACL lisibles de la fixture, par `ls -le` (lecture seule).
    fn acl_listing(path: &Path) -> String {
        let out = std::process::Command::new("/bin/ls").arg("-le").arg(path).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    #[test]
    fn finder_tags_acl_and_hidden_flag_survive_atomic_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("étiqueté.txt");
        fs::write(&file, b"v1").unwrap();
        let tags = b"bplist00\xa1\x01UVert\n2\x08\x0a\x00\x00\x00\x00\x00\x00\x01\x01\x00\x00\x00\x00\x00\x00\x00\x03\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x10";
        set_xattr(&file, TAGS, tags);
        set_xattr(&file, "fr.inser.test", b"valeur");
        // ACL posée sur la fixture jetable uniquement.
        let st = std::process::Command::new("/bin/chmod").arg("+a").arg("everyone allow readattr").arg(&file).status().unwrap();
        assert!(st.success());
        assert!(acl_listing(&file).contains("everyone allow readattr"));
        // SAFETY : chaîne terminée par un zéro.
        assert_eq!(unsafe { libc::chflags(c(&file).as_ptr(), libc::UF_HIDDEN) }, 0);
        let ino = fs::metadata(&file).unwrap().ino();

        let r = save(&file, b"v2", &base_of(&file)).unwrap();
        assert_eq!(r, SaveOutcome::Saved(version(b"v2")));
        assert_eq!(fs::read(&file).unwrap(), b"v2");
        // Remplacement atomique (nouvel inode), métadonnées reprises.
        let meta = fs::metadata(&file).unwrap();
        assert_ne!(meta.ino(), ino);
        assert_eq!(get_xattr(&file, TAGS).as_deref(), Some(&tags[..]));
        assert_eq!(get_xattr(&file, "fr.inser.test").as_deref(), Some(&b"valeur"[..]));
        assert!(acl_listing(&file).contains("everyone allow readattr"), "{}", acl_listing(&file));
        assert_ne!(meta.st_flags() & libc::UF_HIDDEN, 0);
        assert!(leftovers(dir.path()).is_empty());
    }

    /// Indicateur « masqué » posé pendant l'enregistrement : gardé après le remplacement.
    #[test]
    fn hidden_flag_set_during_the_save_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"v1").unwrap();
        let path = file.clone();
        let hide = once_at(Step::BeforeReplace, move || {
            // SAFETY : chaîne terminée par un zéro.
            if unsafe { libc::chflags(c(&path).as_ptr(), libc::UF_HIDDEN) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
        let r = save_with(&file, b"moi", &base_of(&file), &hide).unwrap();
        assert_eq!(r, SaveOutcome::Saved(version(b"moi")));
        assert_eq!(fs::read(&file).unwrap(), b"moi");
        assert_ne!(fs::metadata(&file).unwrap().st_flags() & libc::UF_HIDDEN, 0);
        assert!(leftovers(dir.path()).is_empty());
    }

    fn remove_xattr(path: &Path, name: &str) -> io::Result<()> {
        let name = CString::new(name).unwrap();
        // SAFETY : chaînes terminées par un zéro.
        if unsafe { libc::removexattr(c(path).as_ptr(), name.as_ptr(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Étiquette Finder changée, attribut ajouté et attribut retiré pendant l'écriture du
    /// fichier temporaire : le contenu est enregistré et ces changements sont gardés (le
    /// fichier temporaire portait les anciens).
    #[test]
    fn xattrs_changed_during_the_save_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("étiqueté.txt");
        let red = b"bplist00\xa1\x01VRouge\n6";
        for base in [SaveBase::Any, SaveBase::Version(version(b"v1"))] {
            fs::write(&file, b"v1").unwrap();
            set_xattr(&file, TAGS, b"bplist00\xa1\x01UVert\n2");
            set_xattr(&file, "fr.inser.retire", b"ancien");
            let ino = fs::metadata(&file).unwrap().ino();
            let path = file.clone();
            let change = once_at(Step::BeforeReplace, move || {
                set_xattr(&path, TAGS, red);
                set_xattr(&path, "fr.inser.ajout", b"neuf");
                remove_xattr(&path, "fr.inser.retire")
            });
            let r = save_with(&file, b"moi", &base, &change).unwrap();
            assert_eq!(r, SaveOutcome::Saved(version(b"moi")));
            assert_eq!(fs::read(&file).unwrap(), b"moi");
            assert_ne!(fs::metadata(&file).unwrap().ino(), ino, "remplacement atomique");
            assert_eq!(get_xattr(&file, TAGS).as_deref(), Some(&red[..]));
            assert_eq!(get_xattr(&file, "fr.inser.ajout").as_deref(), Some(&b"neuf"[..]));
            assert_eq!(get_xattr(&file, "fr.inser.retire"), None);
            assert!(leftovers(dir.path()).is_empty());
            let _ = remove_xattr(&file, "fr.inser.ajout");
        }
    }

    /// ACL posée pendant l'écriture (pas un attribut étendu listé) : vue par la date de
    /// changement d'état, gardée.
    #[test]
    fn acl_set_during_the_save_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"v1").unwrap();
        let path = file.clone();
        let acl = once_at(Step::BeforeReplace, move || {
            // ACL posée sur la fixture jetable uniquement.
            let st = std::process::Command::new("/bin/chmod").arg("+a").arg("everyone allow readattr").arg(&path).status()?;
            if st.success() { Ok(()) } else { Err(io::Error::other("chmod +a")) }
        });
        let r = save_with(&file, b"moi", &base_of(&file), &acl).unwrap();
        assert_eq!(r, SaveOutcome::Saved(version(b"moi")));
        assert_eq!(fs::read(&file).unwrap(), b"moi");
        assert!(acl_listing(&file).contains("everyone allow readattr"), "{}", acl_listing(&file));
        assert!(leftovers(dir.path()).is_empty());
    }

    /// Attribut changé à chaque tentative : erreur visible après les reprises, contenu
    /// précédent et dernier attribut intacts, aucun fichier temporaire laissé.
    #[test]
    fn endlessly_changing_xattrs_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"v1").unwrap();
        set_xattr(&file, "fr.inser.test", b"0");
        let path = file.clone();
        let n = AtomicU64::new(0);
        let churn = move |s: Step| {
            if s == Step::BeforeReplace {
                let i = n.fetch_add(1, Ordering::SeqCst) + 1;
                set_xattr(&path, "fr.inser.test", i.to_string().as_bytes());
            }
            Ok(())
        };
        assert!(save_with(&file, b"moi", &base_of(&file), &churn).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"v1");
        assert_eq!(get_xattr(&file, "fr.inser.test").as_deref(), Some(ATTEMPTS.to_string().as_bytes()));
        assert!(leftovers(dir.path()).is_empty());
    }

    /// Attributs étendus présents mais inchangés : une seule tentative (nos propres lectures
    /// ne font pas avancer la date de changement d'état).
    #[test]
    fn unchanged_xattrs_do_not_retry() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"v1").unwrap();
        set_xattr(&file, TAGS, b"bplist00\xa1\x01UVert\n2");
        set_xattr(&file, "fr.inser.test", b"valeur");
        let tries = AtomicU64::new(0);
        let count = |s: Step| {
            if s == Step::BeforeReplace {
                tries.fetch_add(1, Ordering::SeqCst);
            }
            Ok(())
        };
        for base in [base_of(&file), SaveBase::Any] {
            tries.store(0, Ordering::SeqCst);
            assert!(matches!(save_with(&file, b"moi", &base, &count).unwrap(), SaveOutcome::Saved(_)));
            assert_eq!(tries.load(Ordering::SeqCst), 1);
        }
        assert_eq!(get_xattr(&file, "fr.inser.test").as_deref(), Some(&b"valeur"[..]));
    }

    #[test]
    fn metadata_failure_keeps_xattrs_by_rewriting_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"v1").unwrap();
        set_xattr(&file, "fr.inser.test", b"valeur");
        let ino = fs::metadata(&file).unwrap().ino();
        save_with(&file, b"v2", &base_of(&file), &fail_at(Step::Metadata)).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"v2");
        assert_eq!(fs::metadata(&file).unwrap().ino(), ino);
        assert_eq!(get_xattr(&file, "fr.inser.test").as_deref(), Some(&b"valeur"[..]));
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    extern "C" {
        fn setxattr(path: *const c_char, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
        fn getxattr(path: *const c_char, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    }

    #[test]
    fn user_xattrs_survive_atomic_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"v1").unwrap();
        let path = CString::new(file.as_os_str().as_bytes()).unwrap();
        let name = CString::new("user.inser.test").unwrap();
        // SAFETY : chaînes terminées par un zéro, tampons de la taille annoncée.
        if unsafe { setxattr(path.as_ptr(), name.as_ptr(), b"valeur".as_ptr().cast(), 6, 0) } != 0 {
            // Système de fichiers temporaire sans attributs utilisateur : rien à vérifier.
            return;
        }
        let ino = fs::metadata(&file).unwrap().ino();
        save(&file, b"v2", &base_of(&file)).unwrap();
        assert_ne!(fs::metadata(&file).unwrap().ino(), ino);
        let mut buf = [0u8; 16];
        let n = unsafe { getxattr(path.as_ptr(), name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        assert_eq!(n, 6);
        assert_eq!(&buf[..6], b"valeur");
    }

    fn set(path: &Path, name: &str, value: &[u8]) -> io::Result<()> {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        let name = CString::new(name).unwrap();
        // SAFETY : chaînes terminées par un zéro, tampon de la taille annoncée.
        if unsafe { setxattr(path.as_ptr(), name.as_ptr(), value.as_ptr().cast(), value.len(), 0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn get(path: &Path, name: &str) -> Option<Vec<u8>> {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        let name = CString::new(name).unwrap();
        let mut buf = vec![0u8; 256];
        // SAFETY : idem.
        let n = unsafe { getxattr(path.as_ptr(), name.as_ptr(), buf.as_mut_ptr().cast(), buf.len()) };
        (n >= 0).then(|| {
            buf.truncate(n as usize);
            buf
        })
    }

    /// Attribut `user.*` changé pendant l'écriture : gardé (la date de changement d'état peut
    /// être trop grossière, les attributs eux-mêmes sont relus).
    #[test]
    fn user_xattr_changed_during_the_save_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        for base in [SaveBase::Any, SaveBase::Version(version(b"v1"))] {
            fs::write(&file, b"v1").unwrap();
            if set(&file, "user.inser.test", b"ancien").is_err() {
                // Système de fichiers temporaire sans attributs utilisateur : rien à vérifier.
                return;
            }
            let path = file.clone();
            let change = once_at(Step::BeforeReplace, move || set(&path, "user.inser.test", b"neuf"));
            let r = save_with(&file, b"moi", &base, &change).unwrap();
            assert_eq!(r, SaveOutcome::Saved(version(b"moi")));
            assert_eq!(fs::read(&file).unwrap(), b"moi");
            assert_eq!(get(&file, "user.inser.test").as_deref(), Some(&b"neuf"[..]));
            assert!(leftovers(dir.path()).is_empty());
        }
    }

    /// Attribut changé à chaque tentative : erreur visible, rien de perdu.
    #[test]
    fn endlessly_changing_user_xattr_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"v1").unwrap();
        if set(&file, "user.inser.test", b"0").is_err() {
            return;
        }
        let path = file.clone();
        let n = AtomicU64::new(0);
        let churn = move |s: Step| {
            if s == Step::BeforeReplace {
                let i = n.fetch_add(1, Ordering::SeqCst) + 1;
                set(&path, "user.inser.test", i.to_string().as_bytes())?;
            }
            Ok(())
        };
        assert!(save_with(&file, b"moi", &base_of(&file), &churn).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"v1");
        assert_eq!(get(&file, "user.inser.test").as_deref(), Some(ATTEMPTS.to_string().as_bytes()));
        assert!(leftovers(dir.path()).is_empty());
    }
}
