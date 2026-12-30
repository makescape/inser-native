//! Les épingles du Kernel livrées avec inser (DEV-INS-15) : une par cible couverte (Mac Apple
//! Silicon), la même pour Stable et Dernière, remplacée par une plus récente avec
//! une nouvelle version d'inser, jamais en arrière. Réseau, archives et programmes sont des
//! doubles : aucune archive publique n'est téléchargée ni lancée ici.
use super::testing::*;
use super::*;
use std::sync::Arc;

const FIRST: &str = "0.6.1+7ce6881";
const NEXT: &str = "0.6.2+bbbbbbb";
const PREVIOUS: &str = "0.6.8+9a6a084";
const RESET: &str = "0.0.1+1234567";
/// La première version commune à Inser et Orcharness.
const SHARED: &str = "0.1.5+abcdef0";

fn no_local() -> bool {
    std::env::var_os(PACKAGE_ENV).is_none()
}

/// Ce que le dossier des paquets garde de visible : les pointeurs et les dossiers posés.
fn snapshot(root: &Path) -> (Option<Vec<u8>>, Option<Vec<u8>>, Vec<String>) {
    let mut names: Vec<String> = fs::read_dir(root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name != super::super::LOG)
        .collect();
    names.sort();
    (fs::read(root.join(CURRENT)).ok(), fs::read(root.join(FALLBACK)).ok(), names)
}

/// Le Kernel `pin` installé dans un profil vierge, puis démarré (retenu comme repli).
fn started(root: &Path, source: &Source) -> Installed {
    let installed = ensure_with(root, Channel::Stable, source, &mut |_| true).unwrap();
    remember_fallback(root, &installed);
    installed
}

fn offline(root: &Path, source: &Source, channel: Channel) -> Result<Installed, String> {
    ensure_with(root, channel, source, &mut |_| panic!("réseau"))
}

#[test]
fn each_covered_target_has_one_official_pin_shared_by_both_channels() {
    let version = KERNEL_BUILD.split('+').next().unwrap();
    assert_eq!(KERNEL_RELEASE_URL, format!("https://github.com/makescape/orcharness/releases/tag/v{version}"));
    // Les trois archives proviennent du même tag signé. Une nouvelle épingle
    // exige un contrôle indépendant des métadonnées et du SHA256SUMS publié.
    assert_eq!(version, "0.1.5");
    assert_eq!(KERNEL_BUILD, "0.1.5+e750507");
    for (target, size, sha256, bash) in [
        ("aarch64-apple-darwin", 58_038_579, "169e78d51e18516e4bd4337c377e49e2427eb67b5c0f81940939309c20b2849f", true),
        ("x86_64-unknown-linux-gnu", 70_497_300, "0082378c8b415bee5f83b9943a68ad8f2176c50c6b2a461f3915d6da971fb9a0", true),
        ("x86_64-pc-windows-msvc", 68_098_521, "cb66654a7d87f03d3a6bcf6b3dccf6527e2d7de4f8cb0a22e3302c588e364d7c", false),
    ] {
        let (pin, needs_bash) = pinned_kernel_for(target).unwrap();
        assert_eq!(
            pin.url,
            format!("https://github.com/makescape/orcharness/releases/download/v{version}/orcharness-kernel-{target}.tar.gz")
        );
        assert!(pin.url.starts_with(KERNEL_RELEASES));
        assert_eq!((pin.version.as_str(), pin.build.as_str(), pin.target.as_str()), (version, KERNEL_BUILD, target));
        assert_eq!((pin.rpc_protocol, pin.size, pin.sha256.as_str(), needs_bash), (ORCHARNESS_RPC, size, sha256, bash));
        assert!(hex::<32>(&pin.sha256).is_some() && pin.size <= ARCHIVE_LIMIT);
        // Stable et Dernière proposent la même épingle, sans lire de catalogue, à un profil
        // vierge comme à un Kernel déjà installé.
        let fake = Arc::new(Fake::default());
        let source = pinned(&fake, &pin, needs_bash);
        let work = tempfile::tempdir().unwrap();
        for channel in [Channel::Stable, Channel::Latest] {
            for base in [Base::Fresh, Base::Kernel(Some(pin.build.clone())), Base::Kernel(None)] {
                assert_eq!(available(work.path(), channel, &source, &base).unwrap(), std::slice::from_ref(&pin), "{target} {channel:?} {base:?}");
            }
        }
        assert!(fake.asked().is_empty(), "{:?}", fake.asked());
    }
    // Une cible non couverte garde l'installation manuelle.
    for uncovered in ["x86_64-apple-darwin", "aarch64-unknown-linux-gnu", "aarch64-pc-windows-msvc", "x86_64-unknown-linux-musl"] {
        assert!(pinned_kernel_for(uncovered).is_none(), "{uncovered}");
    }
    // Cette machine reçoit l'épingle de sa propre cible.
    let default = Source::default();
    let own = pinned_kernel_for(TARGET);
    assert_eq!(default.kernel, own.as_ref().map(|(release, _)| release.clone()));
    assert_eq!(default.kernel_bash, own.is_some_and(|(_, bash)| bash));
}

#[test]
fn an_uncovered_target_installs_nothing_and_says_so() {
    if !no_local() {
        return;
    }
    let fake = Arc::new(Fake::default());
    let source = source(&fake);
    for channel in [Channel::Stable, Channel::Latest] {
        let work = tempfile::tempdir().unwrap();
        // Aucun catalogue publié pour ce canal : rien à installer, la fenêtre propose l'archive.
        assert_eq!(ensure_with(work.path(), channel, &source, &mut |_| true).unwrap_err(), NO_RELEASE);
        assert_eq!(profile(work.path()), Profile::Fresh);
    }
    *fake.offline.lock().unwrap() = true;
    let work = tempfile::tempdir().unwrap();
    assert_eq!(ensure_with(work.path(), Channel::Stable, &source, &mut |_| true).unwrap_err(), NO_PACKAGE);
    let reason = available(work.path(), Channel::Stable, &source, &Base::Kernel(Some(PREVIOUS.into()))).unwrap_err();
    assert!(reason.contains(PREVIOUS) && reason.contains("no Kernel update"), "{reason}");
    let french = crate::i18n::with_language(crate::i18n::Language::French, || kernel_series_conflict(PREVIOUS, RESET).unwrap());
    assert!(french.contains(PREVIOUS) && french.contains(RESET) && french.contains("séries distinctes"), "{french}");
}

/// Première installation sous `updates: off` : rien n'est demandé au réseau, le refus dit quoi faire,
/// et un paquet déjà là démarre quand même.
#[test]
fn les_mises_a_jour_fermees_n_empechent_que_le_telechargement() {
    if !no_local() {
        return;
    }
    const FERME: &str = r#"{"schema": 1, "organization": "Exemple", "updates": "off"}"#;
    let fake = Arc::new(Fake::default());
    let pin = kernel_pin(&fake, FIRST, "kernel", None);
    let source = pinned(&fake, &pin, false);
    let work = tempfile::tempdir().unwrap();
    let refused = crate::policy::with_rules(FERME, || ensure_with(work.path(), Channel::Stable, &source, &mut |_| true)).unwrap_err();
    assert!(refused.starts_with("Exemple does not allow updates from Inser. Orcharness is not installed"), "{refused}");
    assert!(fake.asked().is_empty() && installed(work.path()).is_none());
    let there = started(work.path(), &source);
    let asked = fake.asked().len();
    let again = crate::policy::with_rules(FERME, || offline(work.path(), &source, Channel::Stable)).unwrap();
    assert_eq!((again.build, fake.asked().len()), (there.build, asked));
}

/// La politique des épingles sur deux versions d'inser, pour une paire Kernel et Bash (Mac) et
/// un Kernel seul (Windows), sur chaque canal : l'inser suivant prépare son épingle à côté du
/// Kernel qui tourne, et revenir à l'inser précédent ne rétrograde rien.
#[test]
fn the_next_pin_comes_with_the_next_inser_on_both_channels_and_never_goes_back() {
    if !no_local() {
        return;
    }
    for bash in [true, false] {
        for channel in [Channel::Stable, Channel::Latest] {
            let fake = Arc::new(Fake::default());
            let with_bash = bash.then_some("bash");
            let first = kernel_pin(&fake, FIRST, "kernel", with_bash);
            let v1 = pinned(&fake, &first, bash);
            let work = tempfile::tempdir().unwrap();
            let root = work.path();
            // Première installation : l'épingle d'inser 1, puis une relance hors ligne.
            let mut steps = Vec::new();
            let running = ensure_with(root, channel, &v1, &mut |step| {
                steps.push(step);
                true
            })
            .unwrap();
            assert_eq!(steps.first(), Some(&Step::Checking { kernel: true }));
            assert_eq!(steps.last(), Some(&Step::Verifying));
            remember_fallback(root, &running);
            assert_eq!((running.build.as_str(), running.source, running.bash.is_some()), (FIRST, PINNED, bash));
            assert_eq!(offline(root, &v1, channel).unwrap().manifest, running.manifest);
            // Inser 2 épingle 0.6.2 : le Kernel installé démarre encore hors ligne, sans attendre.
            let next = kernel_pin(&fake, NEXT, "kernel 0.6.2", with_bash);
            let v2 = pinned(&fake, &next, bash);
            assert_eq!(offline(root, &v2, channel).unwrap().build, FIRST);
            let base = catalog_base(root);
            assert_eq!(base, Base::Kernel(Some(FIRST.into())));
            assert_eq!(available(root, channel, &v2, &base).unwrap(), std::slice::from_ref(&next));
            // Changement d'épingle : posé à côté, pris au prochain démarrage, sans nouvelle lecture.
            let mut steps = Vec::new();
            let prepared = install(root, &next, &v2, &mut |step| {
                steps.push(step);
                true
            })
            .unwrap();
            assert!(!steps.iter().any(|s| matches!(s, Step::Checking { .. })), "{steps:?}");
            assert!(matches!(steps.first(), Some(Step::Downloading { received: 0, .. })) && steps.last() == Some(&Step::Verifying));
            assert_eq!((prepared.build.as_str(), prepared.bash.is_some()), (NEXT, bash));
            assert_eq!(pending_in_family(root, &running).as_deref(), Some(NEXT));
            // Le ménage garde le Kernel qui tourne et le repli.
            prune(root, Some(&running.dir));
            prune(root, None);
            assert!(running.dir.join("harness.json").is_file());
            // L'inser précédent, rouvert sur ce profil : ni rétrogradation, ni téléchargement au
            // démarrage ; une installation tardive de son épingle laisse la plus récente.
            assert_eq!(offline(root, &v1, channel).unwrap().build, NEXT);
            assert_eq!(install(root, &first, &v1, &mut |_| true).unwrap().build, NEXT);
            assert_eq!(current_name(root).as_deref(), Some("0.6.2_bbbbbbb"));
            // Jamais le catalogue historique.
            assert!(fake.asked().iter().all(|url| url.starts_with(KERNEL_RELEASES)), "{:?}", fake.asked());
        }
    }
}

#[test]
fn another_kernel_series_never_becomes_an_automatic_update() {
    if !no_local() { return; }
    for (known, candidate) in [(FIRST, RESET), (PREVIOUS, RESET), (PREVIOUS, SHARED), (RESET, FIRST), (RESET, PREVIOUS), (SHARED, PREVIOUS)] {
        let fake = Arc::new(Fake::default());
        let old = kernel_pin(&fake, known, "kernel", Some("bash"));
        let pin = kernel_pin(&fake, candidate, "other", Some("bash"));
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        let existing = started(root, &pinned(&fake, &old, true));
        let source = pinned(&fake, &pin, true);
        let before = snapshot(root);
        *fake.offline.lock().unwrap() = true;
        for channel in [Channel::Stable, Channel::Latest] {
            assert_eq!(offline(root, &source, channel).unwrap().manifest, existing.manifest);
            let reason = available_read(root, channel, &source, &catalog_base(root)).unwrap_err();
            assert!(reason.contains(known) && reason.contains(candidate) && reason.contains("different release series"), "{reason}");
        }
        assert_eq!(fake.asked(), [old.url]);
        assert_eq!(snapshot(root), before);
        let reason = install(root, &pin, &source, &mut |_| panic!("réseau")).unwrap_err();
        assert!(reason.contains(known) && reason.contains(candidate), "{reason}");
        assert_eq!(snapshot(root), before);
        let other = Installed { build: candidate.into(), ..existing.clone() };
        assert_eq!(pending_in_family(root, &other), None);
        assert_eq!(probe(root).unwrap().manifest, existing.manifest);
        // Un choix manuel reste prioritaire, même si le pointeur du catalogue existe encore.
        let manual = tempfile::tempdir().unwrap();
        orcharness_package(manual.path(), known, "manuel", None);
        let chosen = install_third_party(root, manual.path()).unwrap();
        *fake.offline.lock().unwrap() = true;
        assert_eq!(catalog_base(root), Base::OutOfCatalog);
        assert_eq!(offline(root, &source, Channel::Stable).unwrap().manifest, chosen.manifest);
        assert_eq!(offline(root, &source, Channel::Latest).unwrap().source, THIRD_PARTY);
        assert!(available(root, Channel::Stable, &source, &catalog_base(root)).unwrap().is_empty());
    }
}

#[test]
fn reset_pins_still_update_within_their_series() {
    if !no_local() { return; }
    // Le passage de 0.0.x au numéro commun (0.1.x) est une mise à jour ordinaire.
    for (known, candidate) in [(RESET, "0.0.2+abcdef0"), (RESET, SHARED), (SHARED, "0.1.6+abcdef0")] {
        let fake = Arc::new(Fake::default());
        let first = kernel_pin(&fake, known, "kernel", None);
        let next = kernel_pin(&fake, candidate, "new", None);
        let work = tempfile::tempdir().unwrap();
        let root = work.path();
        let running = started(root, &pinned(&fake, &first, false));
        let source = pinned(&fake, &next, false);
        assert_eq!(available(root, Channel::Latest, &source, &catalog_base(root)).unwrap(), std::slice::from_ref(&next));
        install(root, &next, &source, &mut |_| true).unwrap();
        assert_eq!(pending_in_family(root, &running).as_deref(), Some(next.build.as_str()));
        assert_eq!(offline(root, &pinned(&fake, &first, false), Channel::Stable).unwrap().build, next.build);
        assert_eq!(fall_back(root, &probe(root).unwrap()).unwrap().build, known);
    }
}

/// Le vrai chemin de lancement lit encore les sessions de son profil, via un daemon RPC de test.
#[cfg(unix)]
#[test]
fn an_old_kernel_reopens_its_existing_sessions_offline_after_the_reset() {
    use super::super::{HarnessState, BASH_DATA, KERNEL_DATA, KERNEL_PROFILE};
    if !no_local() || [KERNEL_DATA, BASH_DATA, "TERMORCHARNESS_DATA"].iter().any(|name| std::env::var_os(name).is_some()) {
        return;
    }
    let daemon = r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"harness_status"'*) result='{"rpcProtocol":4,"version":"orcharness-kernel 0.6.8","available":true}' ;;
    *'"harness_sessions"'*) result=$(cat "$ORCHARNESS_KERNEL_DATA/test-sessions.json") || exit 1 ;;
    *) exit 2 ;;
  esac
  printf '{"id":%s,"result":%s}\n' "$id" "$result"
done
"#;
    for manual in [false, true] {
        let fake = Arc::new(Fake::default());
        let work = tempfile::tempdir().unwrap();
        let root = work.path().join("packages");
        let profile = work.path().join(KERNEL_PROFILE);
        fs::create_dir(&profile).unwrap();
        let sessions = serde_json::json!([{"id":"known-session"}]);
        fs::write(profile.join("test-sessions.json"), sessions.to_string()).unwrap();
        if manual {
            let package = work.path().join("manual");
            orcharness_package(&package, PREVIOUS, daemon, None);
            install_third_party(&root, &package).unwrap();
        } else {
            let pin = kernel_pin(&fake, PREVIOUS, daemon, None);
            started(&root, &pinned(&fake, &pin, false));
        }
        let asked = fake.asked();
        let reset = kernel_pin(&fake, RESET, "new", None);
        *fake.offline.lock().unwrap() = true;
        let state = Arc::new(HarnessState::with_source(Some(root.clone()), pinned(&fake, &reset, false)));
        let running = state.daemon().unwrap();
        let read = running.call("harness_sessions", serde_json::Value::Null).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let checked = runtime.block_on(super::super::harness_package_update(&state));
        state.shutdown();
        assert_eq!(read, sessions);
        if manual {
            assert_eq!(checked.unwrap(), super::super::UpdateView::Local);
        } else {
            assert!(checked.unwrap_err().contains("different release series"));
        }
        assert_eq!(probe(&root).unwrap().build, PREVIOUS);
        assert_eq!(fake.asked(), asked);
    }
}

#[test]
fn a_pin_prepared_before_another_series_took_over_cannot_publish_or_roll_back() {
    if !no_local() { return; }
    let fake = Arc::new(Fake::default());
    let reset = kernel_pin(&fake, RESET, "new", None);
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    let (source, previous) = kernel_fixture(&fake);
    let mut running = None;
    let late = install(root, &previous, &source, &mut |step| {
        if running.is_none() && step == Step::Verifying {
            running = Some(started(root, &pinned(&fake, &reset, false)));
        }
        true
    });
    assert!(late.unwrap_err().contains("different release series"));
    let active = running.unwrap();
    assert_eq!(probe(root).unwrap().manifest, active.manifest);
    assert!(!root.join(folder_of(FIRST)).exists());
    // Un ancien repli laissé sur disque ne doit pas annuler le changement de série non plus.
    let name = folder_of(FIRST);
    let digest = orcharness_package(&root.join(&name), FIRST, "old", None);
    fs::write(root.join(FALLBACK), format!("catalogue\n{name}\n{digest}\n")).unwrap();
    let before = snapshot(root);
    assert_eq!(recovery(root, &active), Recovery::Invalid);
    assert!(fall_back(root, &active).unwrap_err().contains("different release series"));
    fs::write(&active.program, "altéré").unwrap();
    assert!(restore_fallback(root, Family::Kernel).is_none());
    assert_eq!(snapshot(root), before);
}

#[test]
fn a_damaged_kernel_cannot_be_repaired_from_another_series() {
    if !no_local() { return; }
    let fake = Arc::new(Fake::default());
    let first = kernel_pin(&fake, RESET, "kernel", None);
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    let current = started(root, &pinned(&fake, &first, false));
    let (source, _) = kernel_fixture(&fake);
    fs::write(&current.program, "altéré").unwrap();
    for remove in [None, Some(CURRENT), Some(FALLBACK)] {
        if let Some(name) = remove {
            fs::remove_file(root.join(name)).unwrap();
        }
        let before = snapshot(root);
        let reason = ensure_with(root, Channel::Stable, &source, &mut |_| true).unwrap_err();
        assert!(reason.contains(RESET) && reason.contains(FIRST), "{reason}");
        assert!(!reason.contains(KERNEL_RELEASE_URL), "{reason}");
        assert_eq!(available(root, Channel::Latest, &source, &catalog_base(root)).unwrap_err(), reason);
        assert_eq!(install(root, source.kernel.as_ref().unwrap(), &source, &mut |_| panic!("réseau")).unwrap_err(), reason);
        assert_eq!(snapshot(root), before);
    }
    assert_eq!(fake.asked(), [first.url]);
}

/// Le paquet épinglé passe, avant de remplacer quoi que ce soit, le contrôle d'un paquet choisi
/// à la main : complet pour sa cible, protocole répondu égal à celui annoncé, archive entière.
#[cfg(unix)]
#[test]
fn an_incomplete_or_contradicting_next_pin_never_evicts_the_healthy_pair() {
    if !no_local() {
        return;
    }
    let fake = Arc::new(Fake::default());
    let first = kernel_pin(&fake, FIRST, "kernel", Some("bash"));
    let v1 = pinned(&fake, &first, true);
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    let running = started(root, &v1);
    assert!(running.bash.is_some());
    let before = snapshot(root);
    let traces = tempfile::tempdir().unwrap();
    let marker = traces.path().join("lancé");
    let exits = format!("#!/bin/sh\n: > '{}'\n[ \"$1\" = \"--rpc-protocol\" ] && exit 7\nexit 9\n", marker.display());
    let cases = [
        ("sans Bash", "kernel".to_owned(), None, "does not include Bash (bin/orcharness-bash)"),
        ("répond 2", protocol_answer("2"), Some("bash"), "answers RPC protocol 2, but its harness.json announces 4"),
        ("répond 5", protocol_answer("5"), Some("bash"), "Update Inser to use it"),
        ("refuse", exits, Some("bash"), "ended with exit code 7"),
    ];
    for (case, kernel, bash, expected) in cases {
        // Chaque candidat est servi à l'URL de la release 0.6.2, à son tour.
        let pin = kernel_pin(&fake, NEXT, &kernel, bash);
        let error = install(root, &pin, &pinned(&fake, &pin, true), &mut |_| true).unwrap_err();
        assert!(error.contains(expected), "{case} : {error}");
        assert!(error.contains("Nothing was installed: the current harness package stays in place"), "{case} : {error}");
        assert_eq!(snapshot(root), before, "{case}");
    }
    assert!(marker.exists(), "le programme refusant a bien été interrogé");
    // Une archive tronquée, altérée ou hors du dépôt officiel : refusée avant tout lancement.
    let good = kernel_pin(&fake, NEXT, "kernel 0.6.2", Some("bash"));
    let bytes = fake.files.lock().unwrap()[&good.url].clone();
    let _ = fs::remove_file(&marker);
    for (case, served) in [("tronquée", bytes[..bytes.len() / 2].to_vec()), ("altérée", {
        let mut b = bytes.clone();
        b[bytes.len() / 2] ^= 1;
        b
    })] {
        fake.serve(&good.url, served);
        assert!(install(root, &good, &pinned(&fake, &good, true), &mut |_| true).is_err(), "{case}");
        assert_eq!(snapshot(root), before, "{case}");
    }
    let mut elsewhere = good.clone();
    elsewhere.url = "https://github.com/autre/orcharness/releases/download/v0.6.2/orcharness-kernel.tar.gz".into();
    let asked = fake.asked().len();
    assert!(install(root, &elsewhere, &pinned(&fake, &elsewhere, true), &mut |_| true).unwrap_err().contains("Unrecognized Kernel release"));
    assert_eq!(fake.asked().len(), asked, "rien demandé hors du dépôt officiel");
    // La paire saine démarre toujours hors ligne.
    let still = offline(root, &pinned(&fake, &good, true), Channel::Latest).unwrap();
    assert_eq!((still.manifest.as_str(), still.bash.is_some()), (running.manifest.as_str(), true));
    // En français, la même raison.
    let incomplete = kernel_pin(&fake, NEXT, "kernel", None);
    crate::i18n::with_language(crate::i18n::Language::French, || {
        let error = install(root, &incomplete, &pinned(&fake, &incomplete, true), &mut |_| true).unwrap_err();
        assert!(error.contains("ne contient pas Bash") && error.contains("rien n'a été installé"), "{error}");
    });
    // Puis le candidat complet passe.
    let good = kernel_pin(&fake, NEXT, "kernel 0.6.2", Some("bash"));
    let installed = install(root, &good, &pinned(&fake, &good, true), &mut |_| true).unwrap();
    assert_eq!((installed.build.as_str(), installed.bash.is_some()), (NEXT, true));
    // Un Kernel sans Bash reste permis là où la cible n'en demande pas (Windows), et choisi à la main.
    let work = tempfile::tempdir().unwrap();
    let alone = kernel_pin(&fake, NEXT, "kernel seul", None);
    assert!(install(work.path(), &alone, &pinned(&fake, &alone, false), &mut |_| true).unwrap().bash.is_none());
}

/// Un manifeste qui annonce un protocole plus récent qu'inser est refusé avec la raison :
/// mettre inser à jour, sans rien lancer.
#[test]
fn a_newer_protocol_in_the_manifest_asks_to_update_inser() {
    let work = tempfile::tempdir().unwrap();
    let dir = work.path().join("paquet");
    orcharness_package(&dir, NEXT, "kernel", None);
    let manifest = fs::read_to_string(dir.join("harness.json")).unwrap().replace(r#""rpcProtocol":4"#, r#""rpcProtocol":5"#);
    fs::write(dir.join("harness.json"), manifest).unwrap();
    for source in [PINNED, THIRD_PARTY, "installé"] {
        let error = verified(&dir, source, None).unwrap_err();
        assert!(error.contains("RPC protocol 5, newer than this version of Inser supports (4)"), "{source} : {error}");
    }
    crate::i18n::with_language(crate::i18n::Language::French, || {
        let error = install_third_party(&work.path().join("racine"), &dir).unwrap_err();
        assert!(error.contains("mets Inser à jour"), "{error}");
    });
}

/// Annulation, tentatives concurrentes, inser plus ancien et choix manuel pendant le
/// téléchargement : une seule préparation active une version, jamais en arrière.
#[test]
fn cancelled_concurrent_or_late_installs_never_replace_a_newer_choice() {
    if !no_local() {
        return;
    }
    let fake = Arc::new(Fake::default());
    let first = kernel_pin(&fake, FIRST, "kernel", None);
    let v1 = pinned(&fake, &first, false);
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    started(root, &v1);
    let before = snapshot(root);
    let next = kernel_pin(&fake, NEXT, "kernel 0.6.2", None);
    let v2 = pinned(&fake, &next, false);
    // Annulée en plein téléchargement (inser se ferme) : rien n'a changé, rien ne traîne.
    let cancelled = install(root, &next, &v2, &mut |step| !matches!(step, Step::Downloading { received, .. } if received > 0));
    assert!(cancelled.is_err());
    assert_eq!(snapshot(root), before);
    // Deux préparations simultanées : une seule publie, les deux rendent la même.
    let results: Vec<_> = std::thread::scope(|scope| {
        let attempts: Vec<_> = (0..3).map(|_| scope.spawn(|| install(root, &next, &v2, &mut |_| true))).collect();
        attempts.into_iter().map(|a| a.join().unwrap().unwrap()).collect()
    });
    assert!(results.iter().all(|p| p.build == NEXT && p.manifest == results[0].manifest));
    assert_eq!(current_name(root).as_deref(), Some("0.6.2_bbbbbbb"));
    let (_, _, names) = snapshot(root);
    assert!(names.iter().all(|n| !n.contains(".staging") && !n.contains(".part")), "{names:?}");
    // Un inser plus ancien qui finit après coup ne reprend pas la main.
    assert_eq!(install(root, &first, &v1, &mut |_| true).unwrap().build, NEXT);
    assert_eq!(current_name(root).as_deref(), Some("0.6.2_bbbbbbb"));
    // Un paquet choisi à la main pendant le téléchargement d'une épingle passe avant elle, et
    // reste prioritaire sur les deux canaux, même plus récent que l'épingle et sans Bash.
    let third = kernel_pin(&fake, "0.6.3+ccccccc", "kernel 0.6.3", None);
    let v3 = pinned(&fake, &third, false);
    let manual = tempfile::tempdir().unwrap();
    orcharness_package(manual.path(), "0.6.8+9a6a084", "manuel", None);
    let mut chosen = false;
    let got = install(root, &third, &v3, &mut |step| {
        if matches!(step, Step::Downloading { received, .. } if received > 0) && !chosen {
            chosen = true;
            install_third_party(root, manual.path()).unwrap();
        }
        true
    })
    .unwrap();
    assert_eq!((got.source, got.build.as_str()), (THIRD_PARTY, "0.6.8+9a6a084"));
    for channel in [Channel::Stable, Channel::Latest] {
        assert_eq!(offline(root, &v3, channel).unwrap().build, "0.6.8+9a6a084");
        assert!(available(root, channel, &v3, &catalog_base(root)).unwrap().is_empty());
    }
}

/// Le profil reste sur le dernier Kernel sain hors ligne quand l'épingle installée est abîmée,
/// puis l'épingle se réinstalle en ligne : réparation, pas première installation.
#[test]
fn an_offline_repair_restores_the_last_healthy_pin_then_the_next_pin_installs_again() {
    if !no_local() {
        return;
    }
    let fake = Arc::new(Fake::default());
    let first = kernel_pin(&fake, FIRST, "kernel", Some("bash"));
    let work = tempfile::tempdir().unwrap();
    let root = work.path();
    started(root, &pinned(&fake, &first, true));
    let next = kernel_pin(&fake, NEXT, "kernel 0.6.2", Some("bash"));
    let v2 = pinned(&fake, &next, true);
    let prepared = install(root, &next, &v2, &mut |_| true).unwrap();
    // 0.6.2 abîmé avant d'avoir démarré : le repli 0.6.1, hors ligne, le dit.
    fs::write(prepared.dir.join("bin/orcharness-kerneld"), "altéré").unwrap();
    *fake.offline.lock().unwrap() = true;
    let restored = offline(root, &v2, Channel::Stable).unwrap();
    assert_eq!((restored.build.as_str(), restored.bash.is_some()), (FIRST, true));
    assert!(restored.warning.as_deref().is_some_and(|w| w.contains("the last one that started")), "{:?}", restored.warning);
    // En ligne, l'épingle d'inser 2 se repose par-dessus le dossier abîmé.
    *fake.offline.lock().unwrap() = false;
    let again = install(root, &next, &v2, &mut |_| true).unwrap();
    assert_eq!(again.build, NEXT);
    assert_eq!(offline(root, &v2, Channel::Latest).unwrap().manifest, again.manifest);
}

/// Un fetch qui répond toujours `code`, comme curl, et compte les demandes.
struct Refusing(&'static str, Arc<std::sync::atomic::AtomicUsize>);

impl crate::catalog::Fetch for Refusing {
    fn fetch(&self, url: &str, _: &Path, _: u64, _: u32, _: &mut dyn FnMut(u64) -> bool) -> Result<(), FetchError> {
        self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(refusal(url, self.0, &format!("curl: (22) The requested URL returned error: {}", self.0)))
    }
}

#[test]
fn download_limits_are_told_apart_and_leave_the_profile_as_it_was() {
    if !no_local() {
        return;
    }
    let (pin, bash) = pinned_kernel_for("aarch64-apple-darwin").unwrap();
    let pin = Release { target: TARGET.into(), ..pin };
    for (code, limited) in [("403", false), ("429", true), ("404", false), ("500", false)] {
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let source = Source {
            catalog: crate::catalog::Source { fetch: Box::new(Refusing(code, Arc::clone(&asked))), keys: Vec::new() },
            kernel: Some(pin.clone()),
            kernel_bash: bash,
        };
        let work = tempfile::tempdir().unwrap();
        let error = ensure_with(work.path(), Channel::Stable, &source, &mut |_| true).unwrap_err();
        assert_eq!(error.contains(&format!("limiting requests (HTTP {code})")), limited, "{code} : {error}");
        assert!(error.contains(&pin.url), "{error}");
        if code == "403" {
            assert!(error.contains("denied (HTTP 403)"), "{error}");
        }
        assert_eq!(profile(work.path()), Profile::Fresh, "{code}");
        let asked = asked.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(asked, 1, "une seule demande : aucun nouvel essai à l'aveugle");
        if code == "429" {
            crate::i18n::with_language(crate::i18n::Language::French, || {
                let error = install(work.path(), &pin, &source, &mut |_| true).unwrap_err();
                assert!(error.contains("limite les requêtes (HTTP 429)"), "{error}");
            });
        }
    }
    // Réseau coupé : une panne, pas une limite ; le profil reste vierge.
    let fake = Arc::new(Fake::default());
    *fake.offline.lock().unwrap() = true;
    let source = pinned(&fake, &pin, bash);
    let work = tempfile::tempdir().unwrap();
    let error = ensure_with(work.path(), Channel::Latest, &source, &mut |_| true).unwrap_err();
    assert!(error.contains("Could not resolve host") && !error.contains("limiting"), "{error}");
    assert_eq!(profile(work.path()), Profile::Fresh);
}
