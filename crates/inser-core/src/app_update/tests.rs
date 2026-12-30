use super::*;
use crate::catalog::sha256_of_bytes;
use crate::catalog::testing::*;
use std::sync::Arc;

const RUNNING: &str = "0.2.0+aaaaaaa";

/// Une entrée du catalogue d'inser pour cette machine, son archive servie à son URL.
fn entry(build: &str, archive: &[u8], extra: serde_json::Value) -> (serde_json::Value, String) {
    let version = build.split('+').next().unwrap();
    let url = format!("{RELEASES}v{version}/inser-{TARGET}.tar.gz");
    let mut entry = serde_json::json!({
        "version": version, "build": build, "target": TARGET,
        "size": archive.len(), "sha256": sha256_of_bytes(archive), "url": url,
    });
    if let (Some(entry), Some(extra)) = (entry.as_object_mut(), extra.as_object()) {
        entry.extend(extra.clone());
    }
    (entry, url)
}

fn catalog_of(entries: Vec<serde_json::Value>) -> String {
    serde_json::json!({ "schema": 1, "product": "inser", "releases": entries }).to_string()
}

/// L'archive d'un bundle `inser.app` de `build`, comme la publication la fait.
fn bundle_archive(build: &str) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    let mut tar = tar::Builder::new(gz);
    let plist = format!("<plist><dict><key>CFBundleVersion</key><string>{build}</string></dict></plist>");
    let program = format!("#!/bin/sh\necho {build}\n");
    for (path, content, mode) in [
        ("inser.app/Contents/Info.plist", plist.as_bytes(), 0o644),
        ("inser.app/Contents/MacOS/inser", program.as_bytes(), 0o755),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(mode);
        header.set_cksum();
        tar.append_data(&mut header, path, content).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

/// Le canal `channel` de `fake` propose ces builds.
fn publish(fake: &Fake, channel: Channel, builds: &[&str]) {
    publish_at(fake, &catalog_url(channel), builds);
}

/// Le catalogue servi à `url` propose ces builds.
fn publish_at(fake: &Fake, url: &str, builds: &[&str]) {
    let entries = builds
        .iter()
        .map(|build| {
            let bytes = bundle_archive(build);
            let (entry, url) = entry(build, &bytes, serde_json::json!({ "notes": ["Une note", " "] }));
            fake.serve(&url, bytes);
            entry
        })
        .collect();
    fake.serve(url, signed(&catalog_of(entries)));
}

fn accept(_: &Path) -> Result<(), String> {
    Ok(())
}

fn refuse(_: &Path) -> Result<(), String> {
    Err("la signature du bundle ne se vérifie pas : invalid signature".into())
}

/// Un inser en bundle sur un faux réseau, et les états qu'il a montrés.
struct Bench {
    _work: tempfile::TempDir,
    dir: PathBuf,
    app: PathBuf,
    fake: Arc<Fake>,
    state: Arc<AppUpdateState>,
    seen: Arc<Mutex<Vec<AppUpdateStatus>>>,
}

fn bench_with(verify: Verify) -> Bench {
    let work = tempfile::tempdir().unwrap();
    let dir = work.path().join("app-update");
    let app = work.path().join("Applications/inser.app");
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    let fake = Arc::new(Fake::default());
    let install = Install { provenance: Provenance::Bundle, app: Some(app.clone()) };
    let state = Arc::new(AppUpdateState::with(Some(dir.clone()), install, RUNNING, source(&fake), verify));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    *lock(&state.watcher) = Some(Arc::new(move |s| lock(&sink).push(s)));
    Bench { _work: work, dir, app, fake, state, seen }
}

fn bench() -> Bench {
    bench_with(accept)
}

impl Bench {
    fn phases(&self) -> Vec<Phase> {
        lock(&self.seen).iter().map(|s| s.phase.clone()).collect()
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(&self.dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }
}

#[test]
fn the_build_is_the_release_one_or_a_development_build() {
    match option_env!("INSER_BUILD") {
        Some(build) => assert_eq!(BUILD, build),
        None => assert_eq!(BUILD, concat!(env!("CARGO_PKG_VERSION"), "+dev")),
    }
    assert!(numeric(BUILD.split('+').next().unwrap()).is_some());
}

#[test]
fn a_bundle_is_recognised_from_its_executable_and_anything_else_is_development() {
    for bundle in ["/Applications/Inser.app", "/Applications/inser.app"] {
        let exe = Path::new(bundle).join("Contents/MacOS/inser");
        let found = Install::of(Some(&exe), None, true);
        assert_eq!(found, Install { provenance: Provenance::Bundle, app: Some(PathBuf::from(bundle)) });
        assert_eq!(Install::of(Some(&exe), None, false).provenance, Provenance::Unsupported);
    }
    for dev in ["/Users/kevin/inser-native/target/debug/inser", "/Applications/inser.app/inser", "/x/Contents/MacOS/inser"] {
        assert_eq!(Install::of(Some(Path::new(dev)), None, true).provenance, Provenance::Development, "{dev}");
    }
    assert_eq!(Install::of(None, None, true).provenance, Provenance::Development);
    // `INSER_APP_BUNDLE` force le mode bundle ; ailleurs que sous macOS, rien ne se met à jour.
    let forced = Install::of(Some(Path::new("/target/debug/inser")), Some(Path::new("/tmp/essai.app")), true);
    assert_eq!(forced.app.as_deref(), Some(Path::new("/tmp/essai.app")));
}

#[test]
fn each_channel_reads_its_own_catalog() {
    assert_eq!(RELEASES, "https://inser-releases.pulseview.app/");
    assert_eq!(catalog_url(Channel::Stable), "https://inser-releases.pulseview.app/inser-catalog.json");
    assert_eq!(catalog_url(Channel::Latest), "https://inser-releases.pulseview.app/inser-catalog-latest.json");
}

#[test]
fn archive_address_must_match_version_and_target_exactly() {
    let (item, url) = entry("0.3.0+ccccccc", b"archive", serde_json::json!({}));
    for other in [
        url.replace("v0.3.0", "v0.2.0"),
        url.replace(TARGET, "other"),
        format!("{url}?query"),
        format!("{url}#suffix"),
        url.replace("/v", "/extra/v"),
        url.replace(RELEASES, "https://github.com/makescape/inser-native/releases/download/"),
    ] {
        let mut bad = item.clone();
        bad["url"] = other.clone().into();
        assert!(parse(&signed(&catalog_of(vec![bad])), &[test_key()]).is_err(), "{other}");
    }
}

#[test]
fn a_failed_r2_read_never_falls_back_to_github() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for code in ["000", "403", "429", "503"] {
        let b = bench();
        let url = catalog_url(Channel::Stable);
        b.fake.fail(&url, code);
        assert!(runtime.block_on(app_update_check(&b.state)).is_err());
        assert_eq!(b.fake.asked(), std::slice::from_ref(&url));
        assert_eq!(b.fake.timeouts(), [catalog::CATALOG_SECONDS]);
        let status = b.state.status();
        assert!(matches!(status.phase, Phase::Failed { .. }));
        assert_eq!((status.empty_channel, status.unconfirmed), (None, None));
        b.fake.heal(&url);
        publish(&b.fake, Channel::Stable, &[RUNNING]);
        assert_eq!(runtime.block_on(app_update_check(&b.state)), Ok(AppCheck::UpToDate));
    }
}

/// `updates: off` : le faux réseau, qui note chaque demande, n'en voit aucune ; une version préparée
/// avant la règle ne s'installe pas, et tout revient sans elle.
#[test]
fn aucune_requete_quand_les_mises_a_jour_sont_fermees() {
    const FERME: &str = r#"{"schema": 1, "organization": "Exemple", "updates": "off"}"#;
    let b = bench();
    publish(&b.fake, Channel::Stable, &["0.3.0+bbbbbbb"]);
    crate::policy::with_rules(FERME, || {
        assert_eq!(b.state.prepare(), Err("Exemple does not allow updates from Inser.".into()));
        b.state.prepare_in_background();
        assert!(b.state.source.get(&catalog_url(Channel::Stable), &b.dir, 1, 1, &mut |_| true).is_err());
    });
    assert!(b.fake.asked().is_empty(), "{:?}", b.fake.asked());
    assert_eq!(b.state.prepare(), Ok(Some("0.3.0+bbbbbbb".into())));
    let asked = b.fake.asked().len();
    crate::policy::with_rules(FERME, || assert!(b.state.apply(&[]).unwrap_err().contains("does not allow updates")));
    assert_eq!(b.fake.asked().len(), asked);
}

#[test]
fn older_update_status_remains_readable() {
    let b = bench();
    let round: AppUpdateStatus = serde_json::from_str(&serde_json::to_string(&b.state.status()).unwrap()).unwrap();
    assert_eq!(round, b.state.status());
    let old = r#"{"build":"0.1.0+aaaaaaa","provenance":"bundle","channel":"stable","phase":{"state":"idle"},"emptyChannel":null}"#;
    assert_eq!(serde_json::from_str::<AppUpdateStatus>(old).unwrap().unconfirmed, None);
    let shown = AppUpdateStatus { unconfirmed: Some(Unconfirmed { channel: Channel::Latest, reason: "x".into() }), ..AppUpdateStatus::default() };
    let json = serde_json::to_value(&shown).unwrap();
    assert_eq!(json["unconfirmed"], serde_json::json!({"channel": "latest", "reason": "x"}));
}

#[test]
fn a_catalog_is_signed_for_inser_and_sorted_newest_first() {
    let archive = b"archive";
    let (old, _) = entry("0.2.1+bbbbbbb", archive, serde_json::json!({}));
    let (new, _) = entry("0.2.10+ccccccc", archive, serde_json::json!({ "publishedAt": "2026-12-06T10:00:00Z" }));
    let (dev, _) = entry("0.3.0+ddddddd", archive, serde_json::json!({}));
    let dev = {
        let mut dev = dev;
        dev["build"] = "0.3.0+dev".into();
        dev
    };
    let (elsewhere, _) = entry("0.4.0+eeeeeee", archive, serde_json::json!({}));
    let elsewhere = {
        let mut e = elsewhere;
        e["url"] = "https://exemple.com/inser.tar.gz".into();
        e
    };
    let bytes = signed(&catalog_of(vec![old, new, dev, elsewhere]));
    let found = parse(&bytes, &[test_key()]).unwrap();
    // Ni une build qui n'est pas celle d'une release, ni une archive hors de l’adresse attendue.
    let builds: Vec<&str> = found.iter().map(|r| r.build.as_str()).collect();
    assert_eq!(builds, ["0.2.10+ccccccc", "0.2.1+bbbbbbb"]);
    assert_eq!(found[0].info().published_at.as_deref(), Some("2026-12-06T10:00:00Z"));
    // Signé par une autre clé : refusé (les clés compilées ne connaissent pas la clé de test).
    assert!(parse(&bytes, catalog::PUBLIC_KEYS).unwrap_err().contains("signature for the Inser catalog"));
    // Le catalogue du harness n'est pas celui d'inser.
    let harness = signed(&serde_json::json!({ "schema": 1, "product": "termorcharness", "releases": [] }).to_string());
    assert!(parse(&harness, &[test_key()]).unwrap_err().contains("Unsupported"));
}

#[test]
fn a_channel_without_a_catalog_is_empty_but_a_network_failure_fails() {
    let b = bench();
    // Stable n'est pas publié (404) : à jour, sans panne.
    assert_eq!(b.state.prepare(), Ok(None));
    assert_eq!(b.state.status().phase, Phase::Idle);
    *b.fake.offline.lock().unwrap() = true;
    let error = b.state.prepare().unwrap_err();
    assert!(error.contains("resolve host"), "{error}");
    assert!(matches!(b.state.status().phase, Phase::Failed { ref reason } if reason.contains("resolve host")));
    // Mal signé : refusé, jamais pris pour un canal vide.
    *b.fake.offline.lock().unwrap() = false;
    b.fake.serve(&catalog_url(Channel::Stable), b"{\"catalog\":\"{}\",\"signature\":\"00\"}".to_vec());
    assert!(b.state.prepare().unwrap_err().contains("signature"));
}

#[test]
fn a_channel_change_during_a_check_reads_the_new_catalog() {
    let b = bench();
    publish(&b.fake, Channel::Stable, &[RUNNING]);
    let state = Arc::downgrade(&b.state);
    *lock(&b.state.watcher) = Some(Arc::new(move |status| {
        if status.channel == Channel::Stable && status.phase == Phase::Checking {
            state.upgrade().unwrap().set_channel(Channel::Latest);
        }
    }));
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let result = runtime.block_on(app_update_check(&b.state));
    assert_eq!(result, Ok(AppCheck::EmptyChannel { channel: Channel::Latest }));
    let status = b.state.status();
    assert_eq!((status.channel, status.empty_channel, status.latest), (Channel::Latest, Some(Channel::Latest), None));
}

/// DEV-INS-3 : un catalogue absent (404) ou sans entrée pour cette machine est un canal vide,
/// jamais « à jour » ; une version déjà installée ou plus ancienne l'est.
#[test]
fn a_missing_catalog_or_one_without_this_target_is_an_empty_channel_not_up_to_date() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let b = bench();
    // 404 : le canal n'a rien publié.
    assert_eq!(b.state.prepare(), Ok(None));
    let status = b.state.status();
    assert_eq!((status.phase, status.empty_channel, status.latest), (Phase::Idle, Some(Channel::Stable), None));
    let manual = || serde_json::to_value(runtime.block_on(app_update_check(&b.state)).unwrap()).unwrap();
    let empty = serde_json::json!({"state":"emptyChannel","channel":"stable"});
    assert_eq!(manual(), empty);
    // Un catalogue valide, signé, sans entrée pour TARGET : le même statut.
    let (mut other, _) = entry("0.3.0+ccccccc", b"archive", serde_json::json!({}));
    other["target"] = if TARGET == "x86_64-pc-windows-msvc" { "aarch64-apple-darwin" } else { "x86_64-pc-windows-msvc" }.into();
    b.fake.serve(&catalog_url(Channel::Stable), signed(&catalog_of(vec![other])));
    assert_eq!(b.state.prepare(), Ok(None));
    assert_eq!(b.state.status().empty_channel, Some(Channel::Stable));
    assert_eq!(manual(), empty);
    b.fake.serve(&catalog_url(Channel::Stable), signed(&catalog_of(Vec::new())));
    assert_eq!(b.state.prepare(), Ok(None));
    assert_eq!(b.state.status().empty_channel, Some(Channel::Stable));
    // La version installée est la dernière du canal : à jour, plus un canal vide.
    publish(&b.fake, Channel::Stable, &[RUNNING]);
    assert_eq!(b.state.prepare(), Ok(None));
    let status = b.state.status();
    assert_eq!((status.phase, status.empty_channel, status.latest.as_deref()), (Phase::Idle, None, Some(RUNNING)));
    assert_eq!(manual(), serde_json::json!({"state":"upToDate"}));
    // Une plus ancienne seulement : à jour, en avance.
    publish(&b.fake, Channel::Stable, &["0.1.9+fffffff"]);
    assert_eq!(b.state.prepare(), Ok(None));
    let status = b.state.status();
    assert_eq!((status.empty_channel, status.ahead), (None, true));
    // Jamais de pastille : la phase reste Idle, sans version visée.
    assert!(lock(&b.seen).iter().all(|s| s.release.is_none() && matches!(s.phase, Phase::Idle | Phase::Checking)));
}

/// Ni une panne réseau, ni une signature invalide, ni une entrée invalide pour cette machine ne
/// sont un canal vide, et un canal vide déjà lu ne survit pas à leur échec.
#[test]
fn a_failure_or_an_invalid_entry_is_never_an_empty_channel() {
    let b = bench();
    assert_eq!(b.state.prepare(), Ok(None));
    assert_eq!(b.state.status().empty_channel, Some(Channel::Stable));
    *b.fake.offline.lock().unwrap() = true;
    assert!(b.state.prepare().is_err());
    let status = b.state.status();
    assert!(matches!(status.phase, Phase::Failed { .. }) && status.empty_channel.is_none(), "{status:?}");
    *b.fake.offline.lock().unwrap() = false;
    b.fake.serve(&catalog_url(Channel::Stable), b"{\"catalog\":\"{}\",\"signature\":\"00\"}".to_vec());
    assert!(b.state.prepare().unwrap_err().contains("signature"));
    assert_eq!(b.state.status().empty_channel, None);
    // Une entrée pour TARGET dont un champ est invalide (adresse incorrecte, build de dev,
    // empreinte, taille) : une erreur du catalogue, pas un canal vide.
    for (field, value) in [
        ("url", serde_json::json!("https://github.com/makescape/inser-releases/releases/download/v0.3.0/inser-aarch64-apple-darwin.tar.gz")),
        ("url", serde_json::json!("https://exemple.com/inser.tar.gz")),
        ("build", serde_json::json!("0.3.0+dev")),
        ("sha256", serde_json::json!("zz")),
        ("size", serde_json::json!(0)),
    ] {
        let (mut bad, _) = entry("0.3.0+ccccccc", b"archive", serde_json::json!({}));
        bad[field] = value;
        b.fake.serve(&catalog_url(Channel::Stable), signed(&catalog_of(vec![bad])));
        let error = b.state.prepare().unwrap_err();
        assert!(error.contains("no valid entry"), "{field}: {error}");
        let status = b.state.status();
        assert!(matches!(status.phase, Phase::Failed { .. }) && status.empty_channel.is_none(), "{field}: {status:?}");
    }
}

/// Le canal vide est celui du catalogue lu : changer de canal ne le reporte pas sur l'autre.
#[test]
fn an_empty_channel_belongs_to_the_channel_that_was_read() {
    let b = bench();
    assert_eq!(b.state.prepare(), Ok(None));
    assert_eq!(b.state.status().empty_channel, Some(Channel::Stable));
    publish(&b.fake, Channel::Latest, &["0.2.1+bbbbbbb"]);
    b.state.set_channel(Channel::Latest);
    let status = b.state.status();
    assert_eq!(status.channel, Channel::Latest);
    assert_ne!(status.empty_channel, Some(status.channel));
    assert_eq!(b.state.prepare(), Ok(Some("0.2.1+bbbbbbb".into())));
    assert_eq!(b.state.status().empty_channel, None);
    // Un état d'un ancien inser, sans le champ, se relit.
    let old = r#"{"build":"0.1.0+aaaaaaa","provenance":"bundle","channel":"stable","phase":{"state":"idle"}}"#;
    let status: AppUpdateStatus = serde_json::from_str(old).unwrap();
    assert_eq!((status.phase, status.empty_channel), (Phase::Idle, None));
    let round: AppUpdateStatus = serde_json::from_str(&serde_json::to_string(&b.state.status()).unwrap()).unwrap();
    assert_eq!(round, b.state.status());
}

#[test]
fn a_newer_build_downloads_verifies_and_is_ready() {
    let b = bench();
    publish(&b.fake, Channel::Stable, &["0.2.1+bbbbbbb", "0.1.9+fffffff"]);
    assert_eq!(b.state.prepare(), Ok(Some("0.2.1+bbbbbbb".into())));
    let phases = b.phases();
    assert_eq!(phases.first(), Some(&Phase::Checking));
    let first = phases.iter().position(|p| matches!(p, Phase::Downloading { .. })).unwrap();
    assert!(phases[..first].iter().all(|p| *p == Phase::Checking), "{phases:?}");
    assert!(matches!(phases[first], Phase::Downloading { received: 0, .. }), "{phases:?}");
    // La progression avance réellement jusqu'au bout, sans reculer.
    let received: Vec<(u64, u64)> = phases
        .iter()
        .filter_map(|p| match p {
            Phase::Downloading { received, total } => Some((*received, *total)),
            _ => None,
        })
        .collect();
    assert!(received.len() > 2, "{received:?}");
    assert!(received.windows(2).all(|w| w[0].0 < w[1].0));
    assert_eq!(received.last().map(|(r, t)| r == t), Some(true));
    assert_eq!(&phases[phases.len() - 2..], [Phase::Verifying, Phase::Ready]);
    let status = b.state.status();
    let release = status.release.unwrap();
    assert_eq!((release.version.as_str(), release.notes.as_slice()), ("0.2.1", ["Une note".to_owned()].as_slice()));
    assert_eq!(status.latest.as_deref(), Some("0.2.1+bbbbbbb"));
    let app = b.dir.join("0.2.1_bbbbbbb/inser.app");
    assert!(bundle_shape(&app).is_ok());
    // Rien d'autre ne reste : ni archive, ni extraction, ni catalogue lu.
    assert_eq!(b.names(), ["0.2.1_bbbbbbb", LOG]);
    // Une seconde recherche reprend le bundle prêt sans le retélécharger.
    let asked = b.fake.asked().len();
    assert_eq!(b.state.prepare(), Ok(Some("0.2.1+bbbbbbb".into())));
    assert_eq!(b.fake.asked().len(), asked + 1, "le catalogue seulement");
}

#[test]
fn a_wrong_archive_or_a_refused_signature_fails_and_leaves_nothing() {
    let b = bench();
    publish(&b.fake, Channel::Stable, &["0.2.1+bbbbbbb"]);
    let url = format!("{RELEASES}v0.2.1/inser-{TARGET}.tar.gz");
    let mut bytes = b.fake.files.lock().unwrap()[&url].clone();
    bytes[20] ^= 0xff;
    b.fake.serve(&url, bytes);
    let error = b.state.prepare().unwrap_err();
    assert!(error.contains("does not match the signed catalog"), "{error}");
    assert_eq!(b.names(), [LOG]);
    // Coupé en route : rien ne reste non plus.
    publish(&b.fake, Channel::Stable, &["0.2.1+bbbbbbb"]);
    *b.fake.cut.lock().unwrap() = Some(url);
    assert!(b.state.prepare().unwrap_err().contains("interrompu"));
    assert_eq!(b.names(), [LOG]);
    // `codesign` refuse le bundle : rien n'est prêt.
    let refused = bench_with(refuse);
    publish(&refused.fake, Channel::Stable, &["0.2.1+bbbbbbb"]);
    assert!(refused.state.prepare().unwrap_err().contains("signature du bundle"));
    assert_eq!(refused.names(), [LOG]);
}

#[test]
fn an_archive_without_its_bundle_is_refused() {
    let b = bench();
    let gz = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    let mut tar = tar::Builder::new(gz);
    let mut header = tar::Header::new_gnu();
    header.set_size(1);
    header.set_mode(0o755);
    header.set_cksum();
    tar.append_data(&mut header, "autre.app/Contents/MacOS/inser", &b"x"[..]).unwrap();
    let bytes = tar.into_inner().unwrap().finish().unwrap();
    let (e, url) = entry("0.2.1+bbbbbbb", &bytes, serde_json::json!({}));
    b.fake.serve(&url, bytes);
    b.fake.serve(&catalog_url(Channel::Stable), signed(&catalog_of(vec![e])));
    assert!(b.state.prepare().unwrap_err().contains("inser.app at its root"));
}

#[test]
fn never_an_older_build_and_a_channel_change_reads_the_other_catalog() {
    let b = bench();
    publish(&b.fake, Channel::Stable, &["0.1.9+fffffff"]);
    publish(&b.fake, Channel::Latest, &["0.2.2+ccccccc"]);
    // Stable est plus ancien que la build qui tourne : rien, et la page le dit.
    assert_eq!(b.state.prepare(), Ok(None));
    let status = b.state.status();
    assert_eq!((status.phase, status.ahead, status.latest.as_deref()), (Phase::Idle, true, Some("0.1.9+fffffff")));
    // Même build que celle qui tourne : rien non plus.
    publish(&b.fake, Channel::Stable, &[RUNNING]);
    assert_eq!(b.state.prepare(), Ok(None));
    *lock(&b.state.channel) = Channel::Latest;
    assert_eq!(b.state.prepare(), Ok(Some("0.2.2+ccccccc".into())));
    assert!(b.fake.asked().contains(&catalog_url(Channel::Latest)));
}

#[test]
fn a_build_that_did_not_start_is_never_offered_again_only_a_newer_one() {
    let b = bench();
    fs::create_dir_all(&b.dir).unwrap();
    fs::write(
        b.dir.join(ROLLBACK),
        "failed=0.2.1+bbbbbbb\nrestored=0.2.0+aaaaaaa\nrejected=yes\nreason=inser 0.2.1+bbbbbbb s'est arrêté au démarrage\n\nligne 1\nligne 2\n",
    )
    .unwrap();
    b.state.startup();
    let rollback = b.state.status().rollback.unwrap();
    assert_eq!((rollback.failed.as_str(), rollback.restored.as_str()), ("0.2.1+bbbbbbb", "0.2.0+aaaaaaa"));
    assert_eq!(rollback.reason, "Inser 0.2.1+bbbbbbb exited during startup");
    assert_eq!(rollback.tail.as_deref(), Some("ligne 1\nligne 2"));
    let raw = read_rollback(&b.dir).unwrap();
    assert_eq!(raw.rollback.reason, "inser 0.2.1+bbbbbbb s'est arrêté au démarrage");
    crate::i18n::with_language(crate::i18n::Language::French, || {
        assert_eq!(raw.clone().for_display(), raw.rollback);
    });
    assert_eq!(rollback_sentence(&rollback), "Inser 0.2.1+bbbbbbb could not start. Reverted to 0.2.0+aaaaaaa.");
    publish(&b.fake, Channel::Stable, &["0.2.1+bbbbbbb"]);
    let error = b.state.prepare().unwrap_err();
    assert_eq!(error, "Inser 0.2.1+bbbbbbb could not start. Staying on 0.2.0+aaaaaaa.");
    // Le retour arrière reste dit (et la build écartée) au démarrage suivant.
    assert!(b.dir.join(ROLLBACK).is_file());
    // Une plus récente, si.
    publish(&b.fake, Channel::Stable, &["0.2.2+ccccccc", "0.2.1+bbbbbbb"]);
    assert_eq!(b.state.prepare(), Ok(Some("0.2.2+ccccccc".into())));
}

#[test]
fn rollback_reasons_only_translate_known_swap_messages() {
    let display = |reason: &str, rejected| {
        RollbackFile {
            rollback: Rollback {
                failed: "1.2.3+abcdef0".into(),
                restored: RUNNING.into(),
                reason: reason.into(),
                tail: None,
            },
            rejected,
        }.for_display().reason
    };
    assert_eq!(
        display("inser 1.2.3+abcdef0 n'a pas signalé son démarrage en 60 s", true),
        "Inser 1.2.3+abcdef0 did not confirm startup within 60 s",
    );
    for reason in [
        "inser 1.2.3+abcdef0 n'a pas signalé son démarrage en ? s",
        "inser 1.2.3+aaaaaaa s'est arrêté au démarrage",
        "inser 1.2.3+abcdef0 s'est arrêté au démarrage (signal 2)",
    ] {
        assert_eq!(display(reason, true), reason);
    }
    let path = "/Applications (essai)/Mise à jour.app";
    for (reason, expected) in [
        (format!("la nouvelle version est introuvable ({path})"), "New version not found at"),
        (format!("déplacement impossible vers {path}"), "Could not move the new version to"),
        (format!("copie impossible vers {path}"), "Could not copy the new version to"),
        (format!("l'ancienne version ne se déplace pas ({path})"), "Could not move the previous version from"),
        (format!("la nouvelle version ne se met pas en place ({path})"), "Could not install the new version at"),
        (format!("verrou impossible : {path}"), "Could not lock the update folder at"),
        (format!("dossier de remplacement impossible à côté de {path}"), "Could not create the replacement folder next to"),
        (format!("écriture impossible : {path}"), "Could not write the replacement record at"),
        (format!("transaction de remplacement illisible : {path}"), "Could not read the replacement record at"),
        (format!("transaction de remplacement incohérente : {path}"), "The replacement record does not match this update:"),
        (format!("ancienne version déjà présente dans {path}"), "A previous version is already waiting in"),
    ] {
        assert_eq!(display(&reason, false), format!("{expected} {path}"));
        assert_eq!(display(&reason, true), reason);
        crate::i18n::with_language(crate::i18n::Language::French, || assert_eq!(display(&reason, false), reason));
    }
}

#[test]
fn a_rollback_before_any_launch_is_said_once_and_an_old_one_is_forgotten() {
    let b = bench();
    fs::create_dir_all(&b.dir).unwrap();
    fs::write(b.dir.join(ROLLBACK), "failed=0.2.1+bbbbbbb\nrestored=0.2.0+aaaaaaa\nrejected=no\nreason=copie impossible\n").unwrap();
    b.state.startup();
    assert_eq!(b.state.status().rollback.map(|r| r.reason), Some("copie impossible".into()));
    assert!(!b.dir.join(ROLLBACK).exists());
    publish(&b.fake, Channel::Stable, &["0.2.1+bbbbbbb"]);
    assert_eq!(b.state.prepare(), Ok(Some("0.2.1+bbbbbbb".into())));
    // Une build ratée plus ancienne que celle qui tourne : le fichier est oublié.
    let c = bench();
    fs::create_dir_all(&c.dir).unwrap();
    fs::write(c.dir.join(ROLLBACK), "failed=0.1.5+bbbbbbb\nrestored=0.1.4+aaaaaaa\nrejected=yes\nreason=x\n").unwrap();
    c.state.startup();
    assert_eq!(c.state.status().rollback, None);
    assert!(!c.dir.join(ROLLBACK).exists());
}

#[test]
fn startup_cleans_only_its_own_cache_and_never_during_a_swap() {
    let b = bench();
    let parent = b.app.parent().unwrap().to_path_buf();
    let neighbors = ["inser.app.old-sauvegarde", "inser.app.old-0.1.9+fffffff", "inser.app.new-0.2.1+bbbbbbb",
        "inser.app.failed-0.2.1+bbbbbbb", "inser.app.swap.AbCd1234"];
    for name in neighbors {
        fs::create_dir_all(parent.join(name)).unwrap();
        fs::write(parent.join(name).join("fichier"), "à garder").unwrap();
    }
    fs::create_dir_all(parent.join("autre.app")).unwrap();
    for name in [".0.2.1_bbbbbbb.1-0.staging", "0.1.9_fffffff", "0.2.1_bbbbbbb"] {
        fs::create_dir_all(b.dir.join(name)).unwrap();
    }
    fs::write(b.dir.join(".0.2.1_bbbbbbb.1-0.tar.gz.part"), b"x").unwrap();
    // Un remplacement tient son verrou : rien n'est touché.
    fs::create_dir_all(b.dir.join(SWAP_LOCK)).unwrap();
    fs::write(b.dir.join(SWAP_LOCK).join("pid"), std::process::id().to_string()).unwrap();
    b.state.startup();
    assert!(b.dir.join(".0.2.1_bbbbbbb.1-0.staging").exists());
    // Verrou d'un script qui ne tourne plus : le ménage passe.
    let gone = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let pid = gone.id();
    let mut gone = gone;
    gone.wait().unwrap();
    fs::write(b.dir.join(SWAP_LOCK).join("pid"), pid.to_string()).unwrap();
    b.state.startup();
    for name in neighbors {
        assert_eq!(fs::read_to_string(parent.join(name).join("fichier")).unwrap(), "à garder", "{name}");
    }
    assert!(parent.join("autre.app").is_dir() && b.app.is_dir());
    // Le bundle prêt d'une build plus récente reste (repris sans téléchargement).
    let mut left = b.names();
    left.retain(|n| n != SWAP_LOCK);
    assert_eq!(left, ["0.2.1_bbbbbbb"]);
}

#[test]
fn local_bundles_never_fetch_replace_or_clean_up_a_public_installation() {
    let c = bench();
    fs::create_dir_all(&c.dir).unwrap();
    let marker = c.dir.join("0.1.4_abcdef0");
    fs::create_dir_all(&marker).unwrap();
    for build in ["0.0.1+dev", "0.0.999+1234567", "0.1.5+dev"] {
        let install = Install { provenance: Provenance::Bundle, app: Some(c.app.clone()) };
        let state = AppUpdateState::with(Some(c.dir.clone()), install, build, source(&c.fake), accept);
        assert_eq!(state.status().provenance, Provenance::LocalBundle);
        state.startup();
        assert_eq!(state.prepare(), Ok(None));
        assert!(c.fake.asked().is_empty());
        assert_eq!(state.apply(&[]).unwrap_err(), local_update_line());
        assert_eq!(state.pull().unwrap_err(), local_update_line());
        assert!(marker.is_dir());
    }
}

#[test]
fn a_development_build_reads_nothing_and_cannot_apply() {
    let work = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let dev = Install { provenance: Provenance::Development, app: None };
    let state = AppUpdateState::with(Some(work.path().join("u")), dev, RUNNING, source(&fake), accept);
    assert_eq!(state.prepare(), Ok(None));
    assert!(fake.asked().is_empty());
    assert_eq!(state.apply(&[]).unwrap_err(), "Development build. Inser updates via Git.");
    let other = Install { provenance: Provenance::Unsupported, app: None };
    let state = AppUpdateState::with(Some(work.path().join("u")), other, RUNNING, source(&fake), accept);
    assert!(state.apply(&[]).unwrap_err().contains("unavailable on this platform"));
}

#[test]
fn applying_needs_a_ready_build_and_a_writable_folder_and_happens_once() {
    let b = bench();
    assert_eq!(b.state.apply(&[]).unwrap_err(), "No Inser update is ready.");
    publish(&b.fake, Channel::Stable, &["0.2.1+bbbbbbb"]);
    b.state.prepare().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let parent = b.app.parent().unwrap();
        fs::set_permissions(parent, fs::Permissions::from_mode(0o555)).unwrap();
        let error = b.state.apply(&[]).unwrap_err();
        fs::set_permissions(parent, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(error.contains("Cannot write to the Inser folder"), "{error}");
        // Refusé : rien n'est lancé, un nouvel appui peut réessayer.
        assert!(!b.state.applying.load(Ordering::SeqCst));
        assert!(!b.dir.join(SCRIPT).exists());
    }
    // Un remplacement déjà lancé n'est pas relancé par un second appui.
    b.state.applying.store(true, Ordering::SeqCst);
    assert_eq!(b.state.apply(&[]).unwrap_err(), "Inser is already restarting.");
}

#[test]
fn dropping_a_prepared_restart_keeps_the_app_open_and_allows_another_attempt() {
    let b = bench();
    publish(&b.fake, Channel::Stable, &["0.2.1+bbbbbbb"]);
    b.state.prepare().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for _ in 0..2 {
        let restart = runtime.block_on(app_update_prepare_restart(&b.state)).unwrap();
        assert!(b.state.applying.load(Ordering::SeqCst));
        assert_eq!(b.state.status().phase, Phase::Ready);
        assert!(!b.dir.join(RECEIPT).exists() && !b.dir.join(SWAP_LOCK).exists());
        drop(restart);
        assert!(!b.state.applying.load(Ordering::SeqCst));
        assert!(b.app.exists() && b.dir.join(folder_of("0.2.1+bbbbbbb")).join(BUNDLE).exists());
    }
}

#[test]
fn the_started_marker_holds_the_running_build() {
    let b = bench();
    b.state.mark_started();
    assert_eq!(fs::read_to_string(b.dir.join(MARKER)).unwrap(), format!("{RUNNING}\n"));
}

/// Un remplacement interrompu à côté de `app` : son reçu des deux côtés, et dans son dossier
/// privé les bundles factices `inside` (`old`, `new`, `new.part`…). Rend le dossier privé.
#[cfg(unix)]
fn leftover(dir: &Path, app: &Path, token: &str, old: &str, new: &str, inside: &[&str]) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let receipt = format!("{token}\n{old}\n{new}\n{}\n", app.display());
    let work = app.with_file_name(format!("inser.app.swap.{token}"));
    fs::create_dir_all(&work).unwrap();
    fs::write(work.join("receipt"), &receipt).unwrap();
    fs::write(dir.join(RECEIPT), receipt).unwrap();
    for name in inside {
        fs::create_dir_all(work.join(name).join("Contents")).unwrap();
        fs::write(work.join(name).join("Contents/Info.plist"), name).unwrap();
    }
    work
}

/// Des dossiers à côté du bundle qui ne sont pas à inser (même nom de forme, lien compris).
#[cfg(unix)]
fn foreign_siblings(app: &Path) -> Vec<PathBuf> {
    let parent = app.parent().unwrap();
    let elsewhere = parent.with_file_name("ailleurs");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("note"), "à garder").unwrap();
    let mut found = Vec::new();
    for name in ["inser.app.swap.Zz999999", "inser.app.old-sauvegarde"] {
        let path = parent.join(name);
        fs::create_dir_all(path.join("old")).unwrap();
        fs::write(path.join("note"), "à garder").unwrap();
        found.push(path);
    }
    let link = parent.join("inser.app.swap.Lien1234");
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
    found.push(link);
    found
}

#[cfg(unix)]
fn foreign_intact(found: &[PathBuf]) {
    for path in found {
        assert_eq!(fs::read_to_string(path.join("note")).unwrap(), "à garder", "{}", path.display());
    }
    assert!(fs::symlink_metadata(&found[2]).unwrap().file_type().is_symlink());
}

#[test]
#[cfg(unix)]
fn a_swap_that_ended_with_a_healthy_start_is_closed_before_the_next_update() {
    let b = bench();
    let foreign = foreign_siblings(&b.app);
    // Interrompu après le démarrage sain de la build qui tourne, avant la fin du script.
    let work = leftover(&b.dir, &b.app, "AbCd1234", "0.1.9+fffffff", RUNNING, &["old"]);
    assert_eq!(b.state.settle_swap(&b.dir, &b.app, "0.2.1+bbbbbbb"), Ok(()));
    assert!(!work.exists() && !b.dir.join(RECEIPT).exists());
    foreign_intact(&foreign);
    assert!(b.app.is_dir());
    let log = fs::read_to_string(b.dir.join(LOG)).unwrap();
    assert!(log.contains("previous Inser replacement closed (0.1.9+fffffff → 0.2.0+aaaaaaa)"), "{log}");
    // Relancé : rien d'autre à faire.
    assert_eq!(b.state.settle_swap(&b.dir, &b.app, "0.2.1+bbbbbbb"), Ok(()));
    // Une clôture interrompue (le dossier ne garde que son reçu, ou plus rien) se refait.
    let work = leftover(&b.dir, &b.app, "EfGh5678", "0.1.9+fffffff", RUNNING, &[]);
    assert_eq!(b.state.settle_swap(&b.dir, &b.app, "0.2.1+bbbbbbb"), Ok(()));
    assert!(!work.exists() && !b.dir.join(RECEIPT).exists());
    let work = leftover(&b.dir, &b.app, "IjKl9012", "0.1.9+fffffff", RUNNING, &[]);
    fs::remove_dir_all(&work).unwrap();
    assert_eq!(b.state.settle_swap(&b.dir, &b.app, "0.2.1+bbbbbbb"), Ok(()));
    assert!(!b.dir.join(RECEIPT).exists());
    foreign_intact(&foreign);
}

#[test]
#[cfg(unix)]
fn an_interrupted_final_directory_removal_does_not_block_the_next_update() {
    let b = bench();
    let target = "0.2.1+bbbbbbb";
    for (token, old, new) in [("AaBb1234", RUNNING, target), ("CcDd5678", "0.1.9+fffffff", RUNNING)] {
        let work = leftover(&b.dir, &b.app, token, old, new, &[]);
        fs::remove_file(work.join("receipt")).unwrap();
        // Sans son reçu, même un dossier vide n'est plus à nous.
        fs::write(work.join("personnel"), "intact").unwrap();
        assert!(b.state.settle_swap(&b.dir, &b.app, target).is_err());
        assert_eq!(fs::read_to_string(work.join("personnel")).unwrap(), "intact");
        fs::remove_file(work.join("personnel")).unwrap();
        assert_eq!(b.state.settle_swap(&b.dir, &b.app, target), Ok(()));
        assert!(work.is_dir() && !b.dir.join(RECEIPT).exists());
        assert_eq!(b.state.settle_swap(&b.dir, &b.app, target), Ok(()));
    }
}

#[test]
#[cfg(unix)]
fn the_same_unfinished_swap_is_left_to_the_script_and_a_superseded_one_is_closed() {
    let b = bench();
    let foreign = foreign_siblings(&b.app);
    // La copie vers un autre volume a été coupée ; l'ancienne version n'a pas bougé.
    let work = leftover(&b.dir, &b.app, "AbCd1234", RUNNING, "0.2.1+bbbbbbb", &["new.part"]);
    assert_eq!(b.state.settle_swap(&b.dir, &b.app, "0.2.1+bbbbbbb"), Ok(()));
    assert!(work.join("new.part").is_dir() && b.dir.join(RECEIPT).is_file(), "le script reprend");
    // Une version plus récente est prête : la copie de l'ancienne cible n'est plus utile.
    assert_eq!(b.state.settle_swap(&b.dir, &b.app, "0.2.2+ccccccc"), Ok(()));
    assert!(!work.exists() && !b.dir.join(RECEIPT).exists());
    // L'ancienne tourne de nouveau après un retour arrière. Une version écartée dont
    // le nettoyage a été interrompu ne doit pas consommer la tentative suivante.
    let work = leftover(&b.dir, &b.app, "EfGh5678", RUNNING, "0.2.1+bbbbbbb", &["failed"]);
    assert_eq!(b.state.settle_swap(&b.dir, &b.app, "0.2.1+bbbbbbb"), Ok(()));
    assert!(!work.exists() && !b.dir.join(RECEIPT).exists());
    foreign_intact(&foreign);
}

#[test]
#[cfg(unix)]
fn an_unrecognised_swap_is_refused_before_closing_and_nothing_is_touched() {
    let b = bench();
    let foreign = foreign_siblings(&b.app);
    let target = "0.2.1+bbbbbbb";
    let check = |b: &Bench, what: &str, work: &Path| {
        let receipt = fs::read(b.dir.join(RECEIPT)).ok();
        let error = b.state.settle_swap(&b.dir, &b.app, target).unwrap_err();
        assert!(error.starts_with("A previous Inser update did not finish ("), "{what} : {error}");
        assert!(error.contains(&b.dir.join(RECEIPT).display().to_string()), "{what} : {error}");
        assert!(error.contains(&work.display().to_string()), "{what} : {error}");
        assert_eq!(fs::read(b.dir.join(RECEIPT)).ok(), receipt, "{what}");
        foreign_intact(&foreign);
    };
    // L'ancienne version de cette transaction attend encore dans son dossier.
    let work = leftover(&b.dir, &b.app, "AbCd1234", RUNNING, target, &["old"]);
    check(&b, "ancienne version gardée", &work);
    assert!(work.join("old").is_dir());
    fs::remove_dir_all(&work).unwrap();
    // Ni l'une ni l'autre des builds du reçu ne tourne.
    let work = leftover(&b.dir, &b.app, "AbCd1234", "0.1.0+0000000", "0.1.1+1111111", &["old"]);
    check(&b, "autres builds", &work);
    assert!(work.join("old").is_dir());
    fs::remove_dir_all(&work).unwrap();
    // Le reçu d'un autre bundle.
    let other = b.app.with_file_name("autre.app");
    let work = leftover(&b.dir, &other, "AbCd1234", "0.1.9+fffffff", RUNNING, &["old"]);
    check(&b, "autre bundle", &b.app.with_file_name("inser.app.swap.AbCd1234"));
    assert!(work.join("old").is_dir());
    fs::remove_dir_all(&work).unwrap();
    // Un dossier du même nom dont le reçu diffère : il n'est pas à cette transaction.
    let work = leftover(&b.dir, &b.app, "AbCd1234", "0.1.9+fffffff", RUNNING, &["old"]);
    fs::write(work.join("receipt"), "AbCd1234\nautre\n").unwrap();
    check(&b, "reçu différent", &work);
    assert!(work.join("old").is_dir());
    fs::remove_dir_all(&work).unwrap();
    // Le dossier privé est un lien, même vers un dossier au bon reçu.
    let real = leftover(&b.dir, &b.app, "AbCd1234", "0.1.9+fffffff", RUNNING, &["old"]);
    let moved = b.app.with_file_name("vrai-dossier");
    fs::rename(&real, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &real).unwrap();
    check(&b, "lien", &real);
    assert!(fs::symlink_metadata(&real).unwrap().file_type().is_symlink() && moved.join("old").is_dir());
    fs::remove_file(&real).unwrap();
    // Un reçu illisible, ou qui n'est pas un fichier.
    let pattern = b.app.with_file_name("inser.app.swap.*");
    fs::write(b.dir.join(RECEIPT), "../../x\n").unwrap();
    check(&b, "illisible", &pattern);
    fs::write(b.dir.join(RECEIPT), "AbCd1234\n").unwrap();
    check(&b, "partiel", &pattern);
    fs::remove_file(b.dir.join(RECEIPT)).unwrap();
    fs::create_dir(b.dir.join(RECEIPT)).unwrap();
    check(&b, "dossier", &pattern);
    fs::remove_dir(b.dir.join(RECEIPT)).unwrap();
    // Le refus vient avant la fermeture : « Redémarrer » ne lance rien et peut être réessayé.
    publish(&b.fake, Channel::Stable, &[target]);
    b.state.prepare().unwrap();
    let work = leftover(&b.dir, &b.app, "AbCd1234", RUNNING, target, &["old"]);
    let error = b.state.apply(&[]).unwrap_err();
    assert!(error.contains("Inser stays open and nothing was moved"), "{error}");
    assert!(!b.state.applying.load(Ordering::SeqCst) && !b.dir.join(SCRIPT).exists());
    assert!(work.join("old").is_dir());
    crate::i18n::with_language(crate::i18n::Language::French, || {
        let error = b.state.settle_swap(&b.dir, &b.app, target).unwrap_err();
        assert!(error.starts_with("Une mise à jour précédente d'Inser ne s'est pas terminée ("), "{error}");
    });
}

/// Le script de remplacement, lancé pour de vrai sur des bundles factices.
#[cfg(target_os = "macos")]
mod swap {
    use super::*;
    use std::process::Command;

    const OLD: &str = "0.2.0+aaaaaaa";
    const NEW: &str = "0.2.1+bbbbbbb";

    struct Swap {
        _work: tempfile::TempDir,
        dir: PathBuf,
        app: PathBuf,
        staged: PathBuf,
    }

    /// Un bundle factice dont l'exécutable est `program` (un script).
    fn fake_app(app: &Path, program: &str) {
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::write(app.join("Contents/Info.plist"), "plist").unwrap();
        let exe = app.join(EXECUTABLE);
        fs::write(&exe, program).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// La relance se fait en arrière-plan. Le lecteur ne doit jamais pouvoir
    /// ouvrir le témoin entre sa création et l'écriture des arguments.
    fn recording_program(mark: &Path, build: &str) -> String {
        let path = mark.to_string_lossy().replace('\'', "'\\''");
        format!("#!/bin/sh\n# {build}\nmark='{path}'\nprintf '%s\\n' \"$@\" > \"$mark.$$\" && mv \"$mark.$$\" \"$mark\"\n")
    }

    /// L'ancien bundle (il note sa relance) et le nouveau, préparé avec `new_program`.
    fn setup(new_program: &str) -> Swap {
        let work = tempfile::tempdir().unwrap();
        let dir = work.path().join("app-update");
        let app = work.path().join("Applications/inser.app");
        let staged = dir.join(folder_of(NEW)).join(BUNDLE);
        fake_app(&app, &recording_program(&dir.join("relance-ancienne"), OLD));
        fake_app(&staged, new_program);
        Swap { _work: work, dir, app, staged }
    }

    /// Le script, comme `apply` le lance, sur un inser déjà fermé (`pid` : un processus fini) ou
    /// `pid` donné ; rend son code de sortie.
    fn run(s: &Swap, pid: Option<u32>, healthy: u32) -> i32 {
        catalog::write_pointer(&s.dir, SCRIPT, SWAP_SCRIPT).unwrap();
        launch(s, pid, 2, healthy, OLD, NEW)
    }

    /// Le script déjà écrit, de `old` vers `new`, avec ses attentes.
    fn launch(s: &Swap, pid: Option<u32>, exit_wait: u32, healthy: u32, old: &str, new: &str) -> i32 {
        let pid = pid.unwrap_or_else(|| {
            let mut gone = Command::new("/usr/bin/true").spawn().unwrap();
            gone.wait().unwrap();
            gone.id()
        });
        let log = fs::OpenOptions::new().create(true).append(true).open(s.dir.join(LOG)).unwrap();
        Command::new("/bin/sh")
            .arg(s.dir.join(SCRIPT))
            .args([pid.to_string()])
            .arg(&s.app)
            .arg(&s.staged)
            .args([old, new])
            .arg(&s.dir)
            .args([&exit_wait.to_string(), &healthy.to_string(), "--agents"])
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .status()
            .unwrap()
            .code()
            .unwrap_or(-1)
    }

    fn content(app: &Path) -> String {
        fs::read_to_string(app.join(EXECUTABLE)).unwrap()
    }

    /// Un « inser qui se ferme » : il tourne encore au lancement du script, puis s'arrête.
    fn closing() -> std::process::Child {
        Command::new("/bin/sleep").arg("2").spawn().unwrap()
    }

    /// Ce que l'inser relancé a reçu en arguments. `swap.sh` le relance en arrière-plan
    /// (`"$app/$exe" "$@" &`) juste avant de sortir : son témoin arrive après le code de sortie du
    /// script, plusieurs secondes plus tard sous compilation parallèle (US50, passe 09 d'int05 :
    /// « relancé (pid …) » au journal, témoin absent au bout de 5 s). L'échéance ne sépare que
    /// « lent » de « jamais relancé ».
    fn relaunched(path: &Path) -> Option<String> {
        relaunched_within(path, Duration::from_secs(60))
    }

    /// Le témoin de la relance, s'il paraît dans `window`.
    fn relaunched_within(path: &Path, window: Duration) -> Option<String> {
        let deadline = std::time::Instant::now() + window;
        loop {
            if let Ok(args) = fs::read_to_string(path) {
                return Some(args.trim().to_owned());
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn log_of(s: &Swap) -> String {
        fs::read_to_string(s.dir.join(LOG)).unwrap_or_default()
    }

    fn siblings(s: &Swap) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(s.app.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn healthy_program(dir: &Path) -> String {
        format!("#!/bin/sh\nprintf '{NEW}\\n' > \"{}/{MARKER}\"\nsleep 1\n", dir.display())
    }

    #[test]
    fn a_healthy_new_version_takes_the_place_and_the_old_one_goes() {
        let s = setup("");
        fake_app(&s.staged, &healthy_program(&s.dir));
        // Le marqueur de l'ancienne version ne compte pas.
        fs::write(s.dir.join(MARKER), format!("{OLD}\n")).unwrap();
        assert_eq!(run(&s, None, 10), 0, "{}", fs::read_to_string(s.dir.join(LOG)).unwrap());
        assert!(content(&s.app).contains(NEW));
        assert_eq!(siblings(&s), ["inser.app"]);
        assert!(!s.staged.exists());
        assert!(!s.dir.join(ROLLBACK).exists() && !s.dir.join(SWAP_LOCK).exists());
        let log = fs::read_to_string(s.dir.join(LOG)).unwrap();
        assert!(log.contains("a démarré : l'ancienne version est retirée"), "{log}");
        // Relancé avec les mêmes arguments : rien à faire, rien de cassé, personne de relancé.
        assert_eq!(run(&s, None, 10), 0);
        assert!(content(&s.app).contains(NEW));
        assert!(!s.dir.join("relance-ancienne").exists());
    }

    #[test]
    fn an_unavailable_ps_does_not_imply_that_inser_has_stopped() {
        let s = setup("");
        let delayed = healthy_program(&s.dir).replacen("#!/bin/sh\n", "#!/bin/sh\nsleep 1\n", 1);
        fake_app(&s.staged, &delayed);
        let script = format!("ps() {{ return 126; }}\n{SWAP_SCRIPT}");
        catalog::write_pointer(&s.dir, SCRIPT, &script).unwrap();
        assert_eq!(launch(&s, Some(std::process::id()), 0, 10, OLD, NEW), 1, "{}", log_of(&s));
        assert!(s.staged.exists() && content(&s.app).contains(OLD));
        assert!(log_of(&s).contains("ne s'est pas fermé"));
        assert_eq!(launch(&s, None, 2, 10, OLD, NEW), 0, "{}", log_of(&s));
        assert!(content(&s.app).contains(NEW));
        assert_eq!(siblings(&s), ["inser.app"]);
        assert!(!s.dir.join(ROLLBACK).exists());
    }

    #[test]
    fn a_new_version_that_dies_gives_way_to_the_old_one() {
        let s = setup("#!/bin/sh\necho 'panique : base verrouillée' >&2\nexit 3\n");
        let old = content(&s.app);
        assert_eq!(run(&s, None, 10), 1);
        assert_eq!(content(&s.app), old);
        assert_eq!(siblings(&s), ["inser.app"]);
        let file = read_rollback(&s.dir).unwrap();
        assert!(file.rejected);
        assert_eq!((file.rollback.failed.as_str(), file.rollback.restored.as_str()), (NEW, OLD));
        assert!(file.rollback.reason.contains("s'est arrêté au démarrage"), "{:?}", file.rollback);
        assert!(file.rollback.tail.as_deref().is_some_and(|t| t.contains("panique : base verrouillée")), "{:?}", file.rollback.tail);
        // L'ancienne est relancée avec les arguments d'inser.
        assert_eq!(relaunched(&s.dir.join("relance-ancienne")).as_deref(), Some("--agents"), "{}", log_of(&s));
    }

    #[test]
    fn a_new_version_without_its_marker_is_stopped_and_the_old_one_restored() {
        let s = setup("");
        fake_app(&s.staged, &format!("#!/bin/sh\necho $$ > \"{}/nouvelle\"\nexec sleep 30\n", s.dir.display()));
        let old = content(&s.app);
        // Le premier lancement d'un exécutable tout neuf peut tarder (examen du système) : 4 s.
        assert_eq!(run(&s, None, 4), 1);
        assert_eq!(content(&s.app), old);
        assert_eq!(siblings(&s), ["inser.app"]);
        assert!(read_rollback(&s.dir).unwrap().rollback.reason.contains("n'a pas signalé son démarrage en 4 s"));
        // La nouvelle, si elle a eu le temps de démarrer, a été arrêtée.
        if let Ok(pid) = fs::read_to_string(s.dir.join("nouvelle")) {
            assert!(!alive(pid.trim().parse().unwrap()));
        }
    }

    /// Le vrai script, avec `kill` remplacé par un compteur : chaque signal demandé (hors `-0`, qui
    /// n'envoie rien) est noté dans `kills.log`, et transmis seulement si `forward`.
    fn counting_kills(s: &Swap, forward: bool, extra: &str) -> PathBuf {
        let kills = s.dir.join("kills.log");
        let send = if forward { "command kill \"$@\"" } else { ":" };
        let shim = r#"set -u
kill() {
    if [ "${1-}" = -0 ]; then command kill "$@"; return; fi
    printf '%s\n' "$*" >>'@KILLS@'
    @SEND@
}
@EXTRA@"#
            .replace("@KILLS@", &kills.to_string_lossy())
            .replace("@SEND@", send)
            .replace("@EXTRA@", extra);
        catalog::write_pointer(&s.dir, SCRIPT, &SWAP_SCRIPT.replacen("set -u", &shim, 1)).unwrap();
        kills
    }

    /// I83-A03 · la nouvelle version meurt au démarrage. Une fois récoltée, son PID peut nommer un
    /// autre processus : le double de `ps` le simule (un processus vivant, enfant de launchd, sous ce
    /// PID). Le script ne doit jamais le signaler ; le retour arrière suit, motif « arrêtée au
    /// démarrage ». Le compteur ne transmet rien : le rouge n'envoie lui-même aucun signal périmé.
    #[test]
    fn a_new_version_whose_pid_was_reused_is_never_signalled() {
        let s = setup("#!/bin/sh\nexit 3\n");
        let old = content(&s.app);
        let reused = r#"ps() {
    eval "last=\${$#}"
    if [ -n "${child:-}" ] && [ "$last" = "$child" ]; then
        echo "1 S"
        return 0
    fi
    command ps "$@"
}"#;
        let kills = counting_kills(&s, false, reused);
        let asked = std::time::Instant::now();
        assert_eq!(launch(&s, None, 2, 10, OLD, NEW), 1, "{}", log_of(&s));
        assert_eq!(fs::read_to_string(&kills).unwrap_or_default(), "", "signal vers un PID repris : {}", log_of(&s));
        let file = read_rollback(&s.dir).unwrap();
        assert!(file.rollback.reason.contains("s'est arrêté au démarrage"), "{:?}", file.rollback);
        assert!(asked.elapsed() < Duration::from_secs(8), "aucune attente d'arrêt : {:?}", asked.elapsed());
        assert_eq!(content(&s.app), old);
        assert_eq!(siblings(&s), ["inser.app"]);
        assert_eq!(relaunched(&s.dir.join("relance-ancienne")).as_deref(), Some("--agents"), "{}", log_of(&s));
    }

    /// I83-A03 · une nouvelle version vivante, encore tenue par son gardien, reçoit l'arrêt poli :
    /// une seule fois, à son propre PID, et elle s'arrête.
    #[test]
    fn a_live_new_version_is_signalled_once_at_its_own_pid() {
        let s = setup("");
        fake_app(&s.staged, &format!("#!/bin/sh\necho $$ > \"{}/nouvelle\"\nexec sleep 30\n", s.dir.display()));
        let kills = counting_kills(&s, true, "");
        // Le premier lancement d'un exécutable tout neuf peut tarder (examen du système) : 4 s.
        assert_eq!(launch(&s, None, 2, 4, OLD, NEW), 1, "{}", log_of(&s));
        assert!(read_rollback(&s.dir).unwrap().rollback.reason.contains("n'a pas signalé son démarrage en 4 s"));
        let pid = fs::read_to_string(s.dir.join("nouvelle")).expect("la nouvelle version a démarré");
        assert_eq!(fs::read_to_string(&kills).unwrap_or_default(), format!("{}\n", pid.trim()), "{}", log_of(&s));
        let pid: u32 = pid.trim().parse().unwrap();
        // Rendue à launchd par la fermeture du gardien, elle est récoltée aussitôt.
        for _ in 0..50 {
            if !alive(pid) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!alive(pid));
    }

    /// Une nouvelle version saine qui note dans `fuite` les descripteurs du gardien (8 : lecture du
    /// tube, 9 : son écriture) qu'elle aurait hérités, après `before` (lignes de sh).
    fn probing_program(dir: &Path, before: &str) -> String {
        let dir = dir.display();
        format!(
            "#!/bin/sh\n{{ true >&9; }} 2>/dev/null && echo 9 >> \"{dir}/fuite\"\n{{ true <&8; }} 2>/dev/null && echo 8 >> \"{dir}/fuite\"\n{before}printf '{NEW}\\n' > \"{dir}/{MARKER}\"\nsleep 1\n"
        )
    }

    /// Les fichiers de travail du gardien restés dans le dossier de la mise à jour.
    fn keeper_leftovers(s: &Swap) -> Vec<String> {
        fs::read_dir(&s.dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".keeper") || name.starts_with(".child"))
            .collect()
    }

    /// I83-A04 · Le gardien ne peut être créé (`mkfifo` refusé, ou tube impossible à ouvrir) : ce
    /// n'est pas la faute de la nouvelle version. Elle est lancée directement, comme avant le
    /// gardien, démarre, et rien n'est rejeté. La dégradation est journalisée, aucun signal n'est
    /// envoyé, aucun fichier de travail ne reste et l'application n'hérite d'aucun descripteur.
    #[test]
    fn a_keeper_that_cannot_be_created_falls_back_to_a_direct_launch() {
        for (case, shim) in [
            ("mkfifo refusé", "mkfifo() { return 1; }"),
            ("tube impossible à ouvrir", "mkfifo() { command mkfifo \"$@\" && chmod 000 \"$1\"; }"),
        ] {
            let s = setup("");
            fake_app(&s.staged, &probing_program(&s.dir, ""));
            let kills = counting_kills(&s, false, shim);
            assert_eq!(launch(&s, None, 2, 10, OLD, NEW), 0, "{case} : {}", log_of(&s));
            assert!(content(&s.app).contains(NEW), "{case}");
            assert_eq!(siblings(&s), ["inser.app"], "{case}");
            assert!(!s.dir.join(ROLLBACK).exists(), "{case} : rien n'est rejeté : {}", log_of(&s));
            assert!(log_of(&s).contains("gardien indisponible"), "{case} : {}", log_of(&s));
            assert!(log_of(&s).contains("a démarré : l'ancienne version est retirée"), "{case} : {}", log_of(&s));
            assert_eq!(fs::read_to_string(&kills).unwrap_or_default(), "", "{case} : {}", log_of(&s));
            assert_eq!(keeper_leftovers(&s), Vec::<String>::new(), "{case}");
            assert!(!s.dir.join("fuite").exists(), "{case} : descripteurs hérités");
            assert!(!s.dir.join("relance-ancienne").exists(), "{case}");
        }
    }

    /// I83-A04 · Le lanceur, sous le gardien, tarde à transmettre le pid (son `ln` attend 4 s ;
    /// l'attente du script est accélérée par le double de `sleep`). Le script prend le témoin et
    /// lance directement : la nouvelle version démarre une seule fois, rien n'est rejeté. Le lanceur
    /// en retard trouve le témoin pris et ne lance rien ; le témoin reste pour cela en place.
    #[test]
    fn a_late_launcher_never_starts_a_second_new_version() {
        let s = setup("");
        let bin = s.dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let late = s.dir.join("ln-retard");
        let ln = format!(
            "#!/bin/sh\ncase \"$1\" in -s) exec /bin/ln \"$@\" ;; esac\n/bin/sleep 4\n/bin/ln \"$@\"\nr=$?\necho $r > \"{}\"\nexit $r\n",
            late.display()
        );
        fs::write(bin.join("ln"), ln).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(bin.join("ln"), fs::Permissions::from_mode(0o755)).unwrap();
        let launches = s.dir.join("lancements");
        fake_app(&s.staged, &probing_program(&s.dir, &format!("echo $$ >> \"{}\"\n", launches.display())));
        let shim = format!(
            "PATH='{}':\"$PATH\"\nexport PATH\nsleep() {{ if [ \"$1\" = 0.1 ]; then command sleep 0.01; else command sleep \"$@\"; fi; }}",
            bin.display()
        );
        let kills = counting_kills(&s, false, &shim);
        assert_eq!(launch(&s, None, 2, 10, OLD, NEW), 0, "{}", log_of(&s));
        assert!(!s.dir.join(ROLLBACK).exists(), "rien n'est rejeté : {}", log_of(&s));
        assert!(log_of(&s).contains("n'a pas transmis le pid"), "{}", log_of(&s));
        crate::test_wait::until(Duration::from_millis(100), || late.exists());
        let status = fs::read_to_string(&late).expect("le lanceur en retard a fini");
        assert_ne!(status.trim(), "0", "le lanceur en retard a pris le témoin");
        std::thread::sleep(Duration::from_millis(500));
        let started = fs::read_to_string(&launches).unwrap_or_default();
        assert_eq!(started.lines().count(), 1, "lancements : {started:?} ; {}", log_of(&s));
        assert_eq!(fs::read_to_string(&kills).unwrap_or_default(), "", "{}", log_of(&s));
        let left = keeper_leftovers(&s);
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(left[0].starts_with(".child.") && fs::symlink_metadata(s.dir.join(&left[0])).unwrap().file_type().is_symlink(), "{left:?}");
        assert!(!s.dir.join("fuite").exists(), "descripteurs hérités");
    }

    /// I83-A04 · Le gardien disparaît pendant l'attente (ici tué par la nouvelle version elle-même,
    /// une fois lancée sous lui) : rendue à launchd, elle n'est pas prise pour finie. Le suivi
    /// revient au contrôle direct d'avant le gardien (journalisé), elle démarre, rien n'est rejeté,
    /// aucun signal. Lancée sous le gardien, elle n'a hérité ni du fd 8 ni du fd 9.
    #[test]
    fn a_keeper_lost_during_the_wait_degrades_to_direct_monitoring() {
        let s = setup("");
        fake_app(&s.staged, &probing_program(&s.dir, "sleep 1\nkill \"$PPID\"\nsleep 2\n"));
        let kills = counting_kills(&s, false, "");
        assert_eq!(launch(&s, None, 2, 10, OLD, NEW), 0, "{}", log_of(&s));
        assert!(content(&s.app).contains(NEW));
        assert_eq!(siblings(&s), ["inser.app"]);
        assert!(!s.dir.join(ROLLBACK).exists(), "rien n'est rejeté : {}", log_of(&s));
        let log = log_of(&s);
        assert!(log.contains("lancé sous son gardien"), "{log}");
        assert!(log.contains("gardien perdu"), "{log}");
        assert_eq!(fs::read_to_string(&kills).unwrap_or_default(), "", "{log}");
        assert_eq!(keeper_leftovers(&s), Vec::<String>::new());
        assert!(!s.dir.join("fuite").exists(), "descripteurs hérités");
        assert!(!s.dir.join("relance-ancienne").exists());
    }

    #[test]
    fn nothing_moves_while_inser_has_not_quit() {
        let s = setup("");
        let old = content(&s.app);
        // L'inser « qui se ferme » est ce test, qui tourne : le script abandonne sans rien toucher.
        assert_eq!(run(&s, Some(std::process::id()), 10), 1);
        assert_eq!(content(&s.app), old);
        assert!(s.staged.is_dir());
        assert_eq!(siblings(&s), ["inser.app"]);
        assert!(!s.dir.join("relance-ancienne").exists() && !s.dir.join(ROLLBACK).exists());
    }

    #[test]
    fn a_retried_update_uses_the_freshly_verified_bundle_even_for_the_same_build() {
        let s = setup("");
        let install = Install { provenance: Provenance::Bundle, app: Some(s.app.clone()) };
        let state = AppUpdateState::with(Some(s.dir.clone()), install, OLD, source(&Arc::new(Fake::default())), accept);
        let work = super::leftover(&s.dir, &s.app, "AbCd1234", OLD, NEW, &["new"]);
        fake_app(&work.join("new"), "#!/bin/sh\nexit 3\n");
        fake_app(&s.staged, &healthy_program(&s.dir));
        assert_eq!(state.settle_swap(&s.dir, &s.app, NEW), Ok(()));
        assert!(!work.exists() && !s.dir.join(RECEIPT).exists());
        assert!(s.staged.is_dir() && s.app.is_dir());
        assert_eq!(run(&s, None, 10), 0, "{}", log_of(&s));
        assert!(content(&s.app).contains(NEW));
        assert_eq!(siblings(&s), ["inser.app"]);
    }

    #[test]
    fn an_interrupted_swap_resumes_where_it_stopped() {
        let s = setup("");
        fake_app(&s.staged, &healthy_program(&s.dir));
        // Arrêté après avoir mis l'ancienne de côté et la nouvelle à côté.
        let work = s.app.with_file_name("inser.app.swap.AbCd1234");
        fs::create_dir(&work).unwrap();
        let receipt = format!("AbCd1234\n{OLD}\n{NEW}\n{}\n", s.app.display());
        fs::write(s.dir.join("swap.transaction"), &receipt).unwrap();
        fs::write(work.join("receipt"), receipt).unwrap();
        let old = work.join("old");
        let cand = work.join("new");
        fs::rename(&s.staged, &cand).unwrap();
        fs::rename(&s.app, &old).unwrap();
        assert_eq!(run(&s, None, 10), 0, "{}", fs::read_to_string(s.dir.join(LOG)).unwrap());
        assert!(content(&s.app).contains(NEW));
        assert_eq!(siblings(&s), ["inser.app"]);
        assert!(!s.dir.join("swap.transaction").exists());
    }

    #[test]
    fn rollback_interrupted_between_the_two_moves_restores_the_original_bundle() {
        let s = setup("#!/bin/sh\nexit 3\n");
        let original = content(&s.app);
        // Interrompre le vrai script juste après la mise à l'écart de la version qui a planté.
        let script = SWAP_SCRIPT.replacen("set -u", r#"set -u
mv() {
    command mv "$@" || return 1
    case "${2-}" in
        *.app.swap.????????/failed) exit 73 ;;
    esac
}"#, 1);
        catalog::write_pointer(&s.dir, SCRIPT, &script).unwrap();
        assert_eq!(launch(&s, None, 2, 5, OLD, NEW), 73, "{}", log_of(&s));
        let receipt = fs::read_to_string(s.dir.join(RECEIPT)).unwrap();
        let work = s.app.with_file_name(format!("inser.app.swap.{}", receipt.lines().next().unwrap()));
        assert_eq!(content(&work.join("old")), original);
        assert!(work.join("failed").is_dir() && !s.app.exists() && !s.staged.exists());

        assert_eq!(run(&s, None, 5), 1, "{}", log_of(&s));
        assert_eq!(content(&s.app), original);
        assert_eq!(relaunched(&s.dir.join("relance-ancienne")).as_deref(), Some("--agents"));
        let file = read_rollback(&s.dir).unwrap();
        assert!(file.rejected && file.rollback.failed == NEW && file.rollback.restored == OLD);
        assert!(file.english_reason().is_some_and(|m| m.contains("interrupted rollback")));
        assert!(!work.exists() && !s.dir.join(RECEIPT).exists());
        assert_eq!(run(&s, None, 5), 0);
        assert_eq!(log_of(&s).matches(&format!("inser {OLD} relancé")).count(), 1);
    }

    #[test]
    fn interrupted_rollback_never_replaces_a_bundle_that_appeared_in_the_meantime() {
        let s = setup("#!/bin/sh\nexit 3\n");
        let work = leftover(&s.dir, &s.app, "AbCd1234", OLD, NEW, &[]);
        let original = content(&s.app);
        fs::rename(&s.app, work.join("old")).unwrap();
        fs::rename(&s.staged, work.join("failed")).unwrap();
        let other = "#!/bin/sh\n# autre installation\nexit 0\n";
        fake_app(&s.app, other);
        assert_eq!(run(&s, None, 2), 1);
        assert_eq!(content(&s.app), other);
        assert_eq!(content(&work.join("old")), original);
        assert!(work.join("failed").is_dir() && s.dir.join(RECEIPT).is_file());
        assert!(log_of(&s).contains("restauration impossible"));
        assert!(!s.dir.join("relance-ancienne").exists());
    }

    #[test]
    fn a_swap_never_takes_over_an_unrelated_folder_even_with_matching_builds() {
        let s = setup("#!/bin/sh\nexit 3\n");
        let original = content(&s.app);
        let other = [format!("old-{OLD}"), format!("new-{NEW}"), format!("failed-{NEW}"), "swap.AbCd1234".into()];
        for suffix in &other {
            let path = s.app.with_file_name(format!("inser.app.{suffix}"));
            fs::create_dir(&path).unwrap();
            fs::write(path.join("note"), "à garder").unwrap();
        }
        assert_eq!(run(&s, None, 10), 1);
        assert_eq!(content(&s.app), original);
        for suffix in &other {
            let path = s.app.with_file_name(format!("inser.app.{suffix}"));
            assert_eq!(fs::read_to_string(path.join("note")).unwrap(), "à garder");
        }
    }

    #[test]
    fn a_partial_receipt_leaves_the_original_and_staged_apps_alone() {
        let s = setup("#!/bin/sh\nexit 3\n");
        let original = content(&s.app);
        fs::write(s.dir.join("swap.transaction"), "AbCd1234\n").unwrap();
        assert_eq!(run(&s, None, 10), 1);
        assert_eq!(content(&s.app), original);
        assert!(s.staged.is_dir());
        assert_eq!(siblings(&s), ["inser.app"]);
        // Relancé après coup (inser déjà fermé par ailleurs) : la raison est dite, personne n'est relancé.
        let file = read_rollback(&s.dir).unwrap();
        assert!(!file.rejected && file.rollback.reason.contains("transaction de remplacement incohérente"), "{:?}", file.rollback);
        // Personne n'est relancé : aucun témoin dans la fenêtre d'avant, 5 s.
        assert!(relaunched_within(&s.dir.join("relance-ancienne"), Duration::from_secs(5)).is_none());
        // Juste après la fermeture d'inser : l'original, intact, se relance avec ses arguments.
        let mut inser = closing();
        assert_eq!(run(&s, Some(inser.id()), 10), 1);
        inser.wait().unwrap();
        assert_eq!(relaunched(&s.dir.join("relance-ancienne")).as_deref(), Some("--agents"), "{}", log_of(&s));
        assert_eq!(content(&s.app), original);
        assert!(s.staged.is_dir());
    }

    #[test]
    fn a_fresh_handoff_relaunches_even_if_the_parent_exited_before_the_first_check() {
        let s = setup("#!/bin/sh\nexit 3\n");
        let mark = s.dir.join("relance-ancienne");
        let record = recording_program(&mark, OLD).replace("#!/bin/sh\n", "#!/bin/sh\n[ -z \"$INSER_SWAP_PARENT\" ] || exit 2\n");
        fake_app(&s.app, &record);
        catalog::write_pointer(&s.dir, SCRIPT, SWAP_SCRIPT).unwrap();
        fs::write(s.dir.join("swap.transaction"), "incomplet\n").unwrap();
        let mut gone = Command::new("/usr/bin/true").spawn().unwrap();
        gone.wait().unwrap();
        let result = fresh_swap(&s.dir, gone.id())
            .arg(&s.app).arg(&s.staged).args([OLD, NEW]).arg(&s.dir)
            .args(["2", "10", "--agents"]).output().unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert_eq!(content(&s.app), record);
        assert!(s.staged.is_dir());
        assert_eq!(relaunched(&mark).as_deref(), Some("--agents"));
        assert!(!read_rollback(&s.dir).unwrap().rejected);
    }

    #[test]
    fn a_replacement_folder_that_cannot_be_created_relaunches_the_untouched_app() {
        use std::os::unix::fs::PermissionsExt;
        let s = setup("#!/bin/sh\nexit 3\n");
        let original = content(&s.app);
        let parent = s.app.parent().unwrap().to_path_buf();
        catalog::write_pointer(&s.dir, SCRIPT, SWAP_SCRIPT).unwrap();
        // Le dossier du bundle refuse l'écriture une fois inser fermé (volume plein, droits).
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).unwrap();
        let mut inser = closing();
        let code = launch(&s, Some(inser.id()), 5, 10, OLD, NEW);
        inser.wait().unwrap();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(code, 1, "{}", log_of(&s));
        assert_eq!(relaunched(&s.dir.join("relance-ancienne")).as_deref(), Some("--agents"), "{}", log_of(&s));
        assert_eq!(content(&s.app), original);
        assert!(s.staged.is_dir());
        assert_eq!(siblings(&s), ["inser.app"]);
        assert!(!s.dir.join("swap.transaction").exists());
        let file = read_rollback(&s.dir).unwrap();
        assert!(!file.rejected, "rien n'a été lancé : la build reste proposée");
        assert_eq!(file.rollback.reason, format!("dossier de remplacement impossible à côté de {}", s.app.display()));
        assert_eq!(file.clone().for_display().reason, format!("Could not create the replacement folder next to {}", s.app.display()));
        // Le dossier redevient inscriptible : le même remplacement passe.
        fake_app(&s.staged, &healthy_program(&s.dir));
        assert_eq!(run(&s, None, 10), 0, "{}", log_of(&s));
        assert!(content(&s.app).contains(NEW));
        assert_eq!(siblings(&s), ["inser.app"]);
    }

    #[test]
    fn a_lock_that_cannot_be_taken_still_relaunches_the_closed_app() {
        use std::os::unix::fs::PermissionsExt;
        let s = setup("");
        let mark = s._work.path().join("relance-ancienne");
        fake_app(&s.app, &recording_program(&mark, OLD));
        let original = content(&s.app);
        catalog::write_pointer(&s.dir, SCRIPT, SWAP_SCRIPT).unwrap();
        fs::write(s.dir.join(LOG), "").unwrap();
        // Le dossier de la mise à jour n'accepte plus rien : ni verrou, ni reçu, ni retour arrière.
        fs::set_permissions(&s.dir, fs::Permissions::from_mode(0o555)).unwrap();
        // Délai de l'interface : fermeture avant la seconde tentative de verrouillage.
        let mut inser = Command::new("/bin/sleep").arg("0.7").spawn().unwrap();
        let code = launch(&s, Some(inser.id()), 5, 10, OLD, NEW);
        inser.wait().unwrap();
        fs::set_permissions(&s.dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(code, 1, "{}", log_of(&s));
        assert!(log_of(&s).contains("verrou impossible"), "{}", log_of(&s));
        assert_eq!(relaunched(&mark).as_deref(), Some("--agents"), "{}", log_of(&s));
        assert_eq!(content(&s.app), original);
        assert!(s.staged.is_dir());
        assert_eq!(siblings(&s), ["inser.app"]);
    }

    #[test]
    fn interrupted_bundle_cleanup_keeps_both_receipts_for_the_next_apply() {
        let s = setup("");
        fake_app(&s.staged, &healthy_program(&s.dir));
        // Simuler le refus du système de fichiers jusqu'au prochain apply,
        // sans dépendre des permissions de l'utilisateur qui lance les tests.
        let script = SWAP_SCRIPT.replacen("set -u", r#"set -u
rm() {
    for path in "$@"; do
        case "$path" in
            *.app.swap.????????|*.app.swap.????????/old) return 1 ;;
        esac
    done
    command rm "$@"
}"#, 1);
        catalog::write_pointer(&s.dir, SCRIPT, &script).unwrap();
        assert_eq!(launch(&s, None, 2, 10, OLD, NEW), 0, "{}", log_of(&s));
        assert!(log_of(&s).contains("nettoyage à reprendre"));
        let central = s.dir.join(RECEIPT);
        let receipt = fs::read_to_string(&central).unwrap();
        let work = s.app.with_file_name(format!("inser.app.swap.{}", receipt.lines().next().unwrap()));
        assert_eq!(fs::read_to_string(work.join("receipt")).unwrap(), receipt);
        assert!(work.join("old").is_dir());
        let install = Install { provenance: Provenance::Bundle, app: Some(s.app.clone()) };
        let state = AppUpdateState::with(Some(s.dir.clone()), install, NEW, source(&Arc::new(Fake::default())), accept);
        state.settle_swap(&s.dir, &s.app, "0.2.2+ccccccc").unwrap();
        assert!(!work.exists() && !central.exists());
        assert!(content(&s.app).contains(NEW));
    }

    #[test]
    fn a_swap_interrupted_after_a_healthy_start_does_not_block_the_next_update() {
        const NEWER: &str = "0.2.2+ccccccc";
        let s = setup("");
        let s = Swap { staged: s.dir.join(folder_of(NEWER)).join(BUNDLE), ..s };
        // NEW tourne, démarrée saine ; le script a été coupé avant de retirer OLD et son reçu.
        fake_app(&s.app, &recording_program(&s.dir.join("relance-ancienne"), NEW));
        let work = super::leftover(&s.dir, &s.app, "AbCd1234", OLD, NEW, &["old"]);
        fake_app(&s.staged, &format!("#!/bin/sh\nprintf '{NEWER}\\n' > \"{}/{MARKER}\"\nsleep 1\n", s.dir.display()));
        let foreign = s.app.with_file_name("inser.app.swap.Zz999999");
        fs::create_dir(&foreign).unwrap();
        fs::write(foreign.join("note"), "à garder").unwrap();
        // Sans clôture, le script refuse après la fermeture, mais relance NEW intacte.
        catalog::write_pointer(&s.dir, SCRIPT, SWAP_SCRIPT).unwrap();
        let mut inser = closing();
        assert_eq!(launch(&s, Some(inser.id()), 5, 10, NEW, NEWER), 1);
        inser.wait().unwrap();
        assert_eq!(relaunched(&s.dir.join("relance-ancienne")).as_deref(), Some("--agents"), "{}", log_of(&s));
        assert!(content(&s.app).contains(NEW) && work.join("old").is_dir() && s.staged.is_dir());
        // `apply` de NEW clôt d'abord le reçu reconnu : le remplacement suivant passe.
        let install = Install { provenance: Provenance::Bundle, app: Some(s.app.clone()) };
        let state = AppUpdateState::with(Some(s.dir.clone()), install, NEW, source(&Arc::new(Fake::default())), accept);
        assert_eq!(state.settle_swap(&s.dir, &s.app, NEWER), Ok(()));
        assert!(!work.exists());
        assert_eq!(launch(&s, None, 2, 10, NEW, NEWER), 0, "{}", log_of(&s));
        assert!(content(&s.app).contains(NEWER));
        assert_eq!(siblings(&s), ["inser.app", "inser.app.swap.Zz999999"]);
        assert_eq!(fs::read_to_string(foreign.join("note")).unwrap(), "à garder");
        assert!(!s.dir.join("swap.transaction").exists());
    }

    #[test]
    fn a_second_swap_while_one_runs_does_nothing() {
        let s = setup("");
        fs::create_dir_all(s.dir.join(SWAP_LOCK)).unwrap();
        fs::write(s.dir.join(SWAP_LOCK).join("pid"), std::process::id().to_string()).unwrap();
        let old = content(&s.app);
        assert_eq!(run(&s, None, 10), 0);
        assert_eq!(content(&s.app), old);
        assert!(s.staged.is_dir());
        assert!(fs::read_to_string(s.dir.join(LOG)).unwrap().contains("un autre remplacement tourne"));
    }
}

/// Un démarrage d'inser sur le même dossier que `b` (la même build qui tourne).
fn restarted(b: &Bench, build: &str) -> Arc<AppUpdateState> {
    let install = Install { provenance: Provenance::Bundle, app: Some(b.app.clone()) };
    Arc::new(AppUpdateState::with(Some(b.dir.clone()), install, build, source(&b.fake), accept))
}

#[test]
fn a_dismissed_rollback_stays_quiet_but_the_build_stays_rejected() {
    let b = bench();
    fs::create_dir_all(&b.dir).unwrap();
    fs::write(b.dir.join(ROLLBACK), "failed=0.2.1+bbbbbbb\nrestored=0.2.0+aaaaaaa\nrejected=yes\nreason=x\n").unwrap();
    b.state.startup();
    assert!(b.state.status().rollback.is_some());
    // Sans « Masquer », il reste dit à chaque démarrage.
    let again = restarted(&b, RUNNING);
    again.startup();
    assert!(again.status().rollback.is_some());
    // « Masquer » : plus dit, maintenant ni aux démarrages suivants…
    again.dismiss_rollback().unwrap();
    assert_eq!(again.status().rollback, None);
    let later = restarted(&b, RUNNING);
    later.startup();
    assert_eq!(later.status().rollback, None);
    // … mais la build ratée n'est toujours pas reproposée.
    publish(&b.fake, Channel::Stable, &["0.2.1+bbbbbbb"]);
    assert!(later.prepare().is_err());
    assert!(b.dir.join(ROLLBACK).is_file());
    // Une version plus récente installée efface le retour arrière et sa fermeture.
    let newer = restarted(&b, "0.2.2+ccccccc");
    newer.startup();
    assert!(!b.dir.join(ROLLBACK).exists() && !b.dir.join(ROLLBACK_SEEN).exists());
}

#[test]
fn a_dismissal_of_another_build_does_not_hide_a_new_rollback() {
    let b = bench();
    fs::create_dir_all(&b.dir).unwrap();
    fs::write(b.dir.join(ROLLBACK_SEEN), "0.2.1+bbbbbbb\n").unwrap();
    fs::write(b.dir.join(ROLLBACK), "failed=0.2.3+ddddddd\nrestored=0.2.0+aaaaaaa\nrejected=yes\nreason=x\n").unwrap();
    b.state.startup();
    assert_eq!(b.state.status().rollback.map(|r| r.failed), Some("0.2.3+ddddddd".into()));
}

// ---------- build de développement : la mise à jour par git, sur de vrais dépôts ----------

/// `git` dans `dir`, sans la configuration de l'utilisateur pour l'identité et la signature.
fn sh(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=inser", "-c", "user.email=inser@example.invalid", "-c", "commit.gpgsign=false"])
        .args(["-c", "init.defaultBranch=main", "-c", "advice.detachedHead=false"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?} : {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Un « origin » nu, un clone qui y pousse (`pusher`), et les sources d'inser (un autre clone).
struct Repos {
    work: tempfile::TempDir,
    pusher: PathBuf,
    sources: PathBuf,
}

impl Repos {
    /// `None` sans git sur la machine.
    fn new() -> Option<Self> {
        std::process::Command::new("git").arg("--version").output().ok()?;
        let work = tempfile::tempdir().unwrap();
        let (origin, pusher, sources) = (work.path().join("origin.git"), work.path().join("pusher"), work.path().join("inser"));
        sh(work.path(), &["init", "--quiet", "--bare", "-b", "main", origin.to_str().unwrap()]);
        sh(work.path(), &["clone", "--quiet", origin.to_str().unwrap(), pusher.to_str().unwrap()]);
        sh(&pusher, &["checkout", "--quiet", "-B", "main"]);
        let repos = Self { work, pusher, sources };
        repos.commit(&repos.pusher, "README", "Premier commit");
        sh(&repos.pusher, &["push", "--quiet", "-u", "origin", "main"]);
        sh(repos.work.path(), &["clone", "--quiet", origin.to_str().unwrap(), repos.sources.to_str().unwrap()]);
        Some(repos)
    }

    fn commit(&self, dir: &Path, file: &str, subject: &str) {
        let path = dir.join(file);
        let before = fs::read_to_string(&path).unwrap_or_default();
        fs::write(&path, format!("{before}{subject}\n")).unwrap();
        sh(dir, &["add", file]);
        sh(dir, &["commit", "--quiet", "-m", subject]);
    }

    /// Des commits publiés sur `origin` par quelqu'un d'autre.
    fn publish(&self, subjects: &[&str]) {
        for subject in subjects {
            self.commit(&self.pusher, "README", subject);
        }
        sh(&self.pusher, &["push", "--quiet"]);
    }

    /// Un inser de développement compilé depuis ces sources.
    fn inser(&self) -> Arc<AppUpdateState> {
        let fake = Arc::new(Fake::default());
        let dev = Install { provenance: Provenance::Development, app: None };
        let state = AppUpdateState::with(Some(self.work.path().join("u")), dev, RUNNING, source(&fake), accept);
        Arc::new(state.with_sources(Some(self.sources.clone())))
    }

    fn head(&self) -> String {
        sh(&self.sources, &["rev-parse", "--short", "HEAD"])
    }
}

fn sources_of(state: &AppUpdateState) -> SourceUpdate {
    state.status().sources.expect("les sources d'une build de développement")
}

fn failed_reason(state: &AppUpdateState) -> String {
    match state.status().phase {
        Phase::Failed { reason } => reason,
        other => panic!("attendu un échec, vu {other:?}"),
    }
}

#[test]
fn a_development_build_finds_the_commits_of_its_upstream_and_pulls_them() {
    let Some(repos) = Repos::new() else { return };
    let inser = repos.inser();
    assert_eq!(inser.prepare(), Ok(None));
    assert_eq!(inser.status().phase, Phase::Idle);
    assert_eq!(sources_of(&inser).upstream.as_deref(), Some("origin/main"));
    assert_eq!(inser.pull().unwrap_err(), "No commits to pull. Check for updates again.");

    repos.publish(&["Deuxième", "Troisième"]);
    let target = sh(&repos.pusher, &["rev-parse", "--short", "HEAD"]);
    assert_eq!(inser.prepare(), Ok(Some(target.clone())));
    let found = sources_of(&inser);
    assert_eq!(inser.status().phase, Phase::Ready);
    assert_eq!((found.behind, found.ahead, found.dirty), (2, 0, false));
    assert_eq!(found.notes, ["Troisième", "Deuxième"]);
    assert_eq!(found.branch.as_deref(), Some("main"));

    let said = inser.pull().unwrap();
    assert_eq!(said, pulled_sentence(&target));
    assert_eq!(repos.head(), target);
    let after = sources_of(&inser);
    assert_eq!((inser.status().phase, after.behind, after.pulled.as_deref()), (Phase::Idle, 0, Some(target.as_str())));
    // La recherche suivante garde le `git pull` réussi jusqu'à la relance d'inser.
    assert_eq!(inser.prepare(), Ok(None));
    assert_eq!(sources_of(&inser).pulled, Some(target));
}

#[test]
fn a_modified_tree_is_announced_but_never_pulled() {
    let Some(repos) = Repos::new() else { return };
    let inser = repos.inser();
    repos.publish(&["Distant"]);
    // Un fichier non suivi ne gêne pas ; un fichier suivi modifié, si.
    fs::write(repos.sources.join("brouillon.txt"), "x").unwrap();
    inser.prepare().unwrap();
    assert!(!sources_of(&inser).dirty);
    fs::write(repos.sources.join("README"), "modifié à la main\n").unwrap();
    inser.prepare().unwrap();
    assert_eq!(inser.status().phase, Phase::Ready);
    assert!(sources_of(&inser).dirty);
    let before = repos.head();
    let error = inser.pull().unwrap_err();
    assert!(error.starts_with("Tracked files changed in "), "{error}");
    assert_eq!(repos.head(), before);
    assert_eq!(fs::read_to_string(repos.sources.join("README")).unwrap(), "modifié à la main\n");
    assert_eq!(inser.status().phase, Phase::Ready);
}

#[test]
fn a_diverged_branch_is_refused_and_local_commits_alone_are_up_to_date() {
    let Some(repos) = Repos::new() else { return };
    let inser = repos.inser();
    repos.commit(&repos.sources, "LOCAL", "Commit local");
    assert_eq!(inser.prepare(), Ok(None));
    assert_eq!((inser.status().phase, sources_of(&inser).ahead), (Phase::Idle, 1));
    repos.publish(&["Distant 1", "Distant 2"]);
    let error = inser.prepare().unwrap_err();
    assert!(error.contains("has diverged from origin/main (1 commit ahead, 2 commits behind)"), "{error}");
    assert_eq!(failed_reason(&inser), error);
    assert_eq!(inser.pull().unwrap_err(), "No commits to pull. Check for updates again.");
}

#[test]
fn a_branch_without_upstream_a_detached_head_or_an_unreachable_remote_say_what_to_do() {
    let Some(repos) = Repos::new() else { return };
    let inser = repos.inser();
    sh(&repos.sources, &["checkout", "--quiet", "-b", "essai"]);
    assert!(inser.prepare().unwrap_err().contains("Branch essai has no upstream"));
    sh(&repos.sources, &["checkout", "--quiet", "--detach", "main"]);
    assert!(inser.prepare().unwrap_err().contains("detached HEAD"));
    sh(&repos.sources, &["checkout", "--quiet", "main"]);
    let absent = repos.work.path().join("absent.git");
    sh(&repos.sources, &["remote", "set-url", "origin", absent.to_str().unwrap()]);
    let error = inser.prepare().unwrap_err();
    assert!(error.starts_with("git fetch from origin/main failed ("), "{error}");
    assert!(error.contains("wait an hour"), "{error}");
    // Le dépôt revient : la recherche suivante repart.
    sh(&repos.sources, &["remote", "set-url", "origin", repos.work.path().join("origin.git").to_str().unwrap()]);
    assert_eq!(inser.prepare(), Ok(None));
}

#[test]
fn another_branch_follows_its_own_upstream_not_main() {
    let Some(repos) = Repos::new() else { return };
    sh(&repos.pusher, &["checkout", "--quiet", "-b", "feature"]);
    repos.commit(&repos.pusher, "README", "Sur feature");
    sh(&repos.pusher, &["push", "--quiet", "-u", "origin", "feature"]);
    sh(&repos.sources, &["fetch", "--quiet"]);
    sh(&repos.sources, &["checkout", "--quiet", "-b", "feature", "--track", "origin/feature"]);
    repos.commit(&repos.pusher, "README", "Encore feature");
    sh(&repos.pusher, &["push", "--quiet"]);
    sh(&repos.pusher, &["checkout", "--quiet", "main"]);
    repos.publish(&["Sur main seulement"]);
    let inser = repos.inser();
    inser.prepare().unwrap();
    let found = sources_of(&inser);
    assert_eq!(found.upstream.as_deref(), Some("origin/feature"));
    assert_eq!((found.behind, found.notes.clone()), (1, vec!["Encore feature".to_owned()]));
    inser.pull().unwrap();
    assert_eq!(sh(&repos.sources, &["log", "-1", "--format=%s"]), "Encore feature");
}

#[test]
fn one_git_operation_at_a_time() {
    let Some(repos) = Repos::new() else { return };
    let inser = repos.inser();
    repos.publish(&["Distant"]);
    // Deux recherches en même temps (le démarrage et un clic) : une seule tourne, l'autre
    // reprend son résultat.
    let both: Vec<_> = (0..2)
        .map(|_| {
            let inser = Arc::clone(&inser);
            std::thread::spawn(move || inser.prepare())
        })
        .collect();
    let results: Vec<_> = both.into_iter().map(|t| t.join().unwrap()).collect();
    assert!(results[0].as_ref().is_ok_and(Option::is_some), "{results:?}");
    assert_eq!(results[0], results[1]);
    // Un `git pull` déjà lancé n'est pas relancé par un second appui.
    inser.applying.store(true, Ordering::SeqCst);
    assert_eq!(inser.pull().unwrap_err(), "git pull is already running.");
    inser.applying.store(false, Ordering::SeqCst);
    inser.pull().unwrap();
}

#[test]
fn without_its_sources_a_development_build_keeps_its_single_line() {
    let work = tempfile::tempdir().unwrap();
    let fake = Arc::new(Fake::default());
    let dev = Install { provenance: Provenance::Development, app: None };
    let state = AppUpdateState::with(Some(work.path().join("u")), dev, RUNNING, source(&fake), accept).with_sources(None);
    assert_eq!(state.status().sources, None);
    assert_eq!(state.prepare(), Ok(None));
    assert!(fake.asked().is_empty());
    assert!(state.pull().unwrap_err().contains("Could not locate"));
    // Un bundle ne passe jamais par git.
    let b = bench();
    assert!(b.state.pull().unwrap_err().contains("signed catalog"));
    assert_eq!(b.state.status().sources, None);
}
