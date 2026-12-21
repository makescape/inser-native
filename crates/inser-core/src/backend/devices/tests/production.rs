//! US26 (T127, T129 partiel) : les adaptateurs de production, iOS et Android séparés, exercés
//! avec un exécuteur FACTICE. Aucun processus n'est lancé, aucun outil n'est cherché sur la
//! machine : les chemins sont fictifs, les sorties synthétiques.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use futures::future::BoxFuture;

use super::super::android::{self, AdbAdapter};
use super::super::ios::{self, SimctlAdapter};
use super::super::raster::{decode_bmp, decode_screencap};
use super::super::tools::{android_sdk_candidates, simctl_candidates, Limits, ToolFailure, ToolOutput, ToolRunner};
use super::*;
use crate::backend::window_capture::CaptureError;

type Reply = Result<ToolOutput, ToolFailure>;

/// Exécuteur factice : fichiers « présents » déclarés, réponses écrites d'avance, appels notés.
#[derive(Default)]
struct Fake {
    present: Vec<PathBuf>,
    replies: Mutex<VecDeque<(String, Reply)>>,
    calls: Mutex<Vec<String>>,
    /// Le délai reçu par chaque appel, dans l'ordre.
    timeouts: Mutex<Vec<(String, std::time::Duration)>>,
    spawned: Mutex<Vec<String>>,
    /// Les appels qui ont reçu le verrou de l'appareil comme entrée standard.
    holding: Mutex<Vec<String>>,
    /// Fichier à écrire quand un appel contient `screenshot` (simule simctl).
    shot: Mutex<Option<Vec<u8>>>,
}

fn ok(stdout: &str) -> Reply {
    Ok(ToolOutput { status: Some(0), stdout: stdout.as_bytes().to_vec(), stderr: String::new() })
}

fn ok_bytes(stdout: Vec<u8>) -> Reply {
    Ok(ToolOutput { status: Some(0), stdout, stderr: String::new() })
}

impl Fake {
    fn new(present: &[&str]) -> Arc<Self> {
        Arc::new(Self { present: present.iter().map(PathBuf::from).collect(), ..Self::default() })
    }

    /// La prochaine réponse à un appel dont la ligne contient `needle`.
    fn reply(&self, needle: &str, reply: Reply) {
        self.replies.lock().unwrap().push_back((needle.into(), reply));
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl ToolRunner for Fake {
    fn exists(&self, program: &Path) -> bool {
        self.present.iter().any(|p| p == program)
    }

    fn run(&self, program: &Path, args: &[String], limits: Limits) -> BoxFuture<'static, Result<ToolOutput, ToolFailure>> {
        let line = format!("{} {}", program.file_name().unwrap().to_string_lossy(), args.join(" "));
        self.calls.lock().unwrap().push(line.clone());
        self.timeouts.lock().unwrap().push((line.clone(), limits.timeout));
        if line.contains("screenshot") {
            if let Some(bytes) = self.shot.lock().unwrap().clone() {
                std::fs::write(args.last().unwrap(), bytes).unwrap();
            }
        }
        let mut replies = self.replies.lock().unwrap();
        let at = replies.iter().position(|(needle, _)| line.contains(needle.as_str()));
        let reply = at.and_then(|i| replies.remove(i)).map_or(Err(ToolFailure::Io(format!("inattendu : {line}"))), |(_, r)| r);
        Box::pin(std::future::ready(reply))
    }

    fn run_holding(&self, program: &Path, args: &[String], limits: Limits, _stdin: std::fs::File) -> BoxFuture<'static, Result<ToolOutput, ToolFailure>> {
        self.holding.lock().unwrap().push(args.join(" "));
        self.run(program, args, limits)
    }

    fn spawn_detached(&self, program: &Path, args: &[String]) -> Result<(), ToolFailure> {
        self.spawned.lock().unwrap().push(format!("{} {}", program.file_name().unwrap().to_string_lossy(), args.join(" ")));
        Ok(())
    }
}

const SIMCTL: &str = "/fictif/Xcode/usr/bin/simctl";

const DEVICES_JSON: &str = r#"{ "devices": {
  "com.apple.CoreSimulator.SimRuntime.iOS-17-5": [
    { "udid": "AAAA-1111", "name": "iPhone 15", "state": "Shutdown", "isAvailable": true },
    { "udid": "BBBB-2222", "name": "iPad Air", "state": "Booted", "isAvailable": true, "lastBootedAt": "2026-12-16T08:00:00Z" },
    { "udid": "CCCC-3333", "name": "Ancien", "state": "Shutdown", "isAvailable": false },
    { "udid": "--erase", "name": "Piège", "state": "Shutdown", "isAvailable": true }
  ],
  "com.apple.CoreSimulator.SimRuntime.watchOS-10-5": [
    { "udid": "DDDD-4444", "name": "Watch", "state": "Booted", "isAvailable": true }
  ]
} }"#;

const LISTAPPS: &str = r#"{
    "com.apple.Preferences" =     {
        ApplicationType = System;
        CFBundleIdentifier = "com.apple.Preferences";
        CFBundleName = Settings;
    };
    "com.example.shop" =     {
        ApplicationType = User;
        CFBundleDisplayName = "Shop {beta}";
        CFBundleIdentifier = "com.example.shop";
        CFBundleShortVersionString = "2.3";
        GroupContainers =         {
            "group.example" = "file:///fictif/";
        };
    };
}"#;

fn ios_adapter(fake: &Arc<Fake>, scratch: &Path) -> SimctlAdapter {
    SimctlAdapter::new(fake.clone(), vec![PathBuf::from("/fictif/absent/simctl"), PathBuf::from(SIMCTL)], scratch.to_path_buf()).supported(true)
}

/// BMP 32 bits de bas en haut : `rows[0]` est la ligne du haut.
fn bmp(width: u32, rows: &[[u8; 3]]) -> Vec<u8> {
    let height = rows.len() as u32 / width;
    let mut out = b"BM".to_vec();
    let size = 54 + rows.len() as u32 * 4;
    for v in [size, 0, 54, 40, width, height] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    for v in [0u32, rows.len() as u32 * 4, 2835, 2835, 0, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for y in (0..height as usize).rev() {
        for x in 0..width as usize {
            let [r, g, b] = rows[y * width as usize + x];
            out.extend_from_slice(&[b, g, r, 0]);
        }
    }
    out
}

#[test]
fn us26_ios_liste_seulement_les_simulateurs_ios_valides() {
    let devices = ios::parse_devices(DEVICES_JSON.as_bytes()).unwrap();
    assert_eq!(devices.iter().map(|d| (d.id.as_str(), d.os_version.as_str(), d.power)).collect::<Vec<_>>(), [("BBBB-2222", "17.5", Power::Running), ("AAAA-1111", "17.5", Power::Off)]);
    assert_eq!(devices[0].boot_marker.as_deref(), Some("2026-12-16T08:00:00Z"));
    assert!(devices.iter().all(|d| d.kind == DeviceKind::Simulator));
    assert_eq!(ios::parse_devices(b"{ pas du json").unwrap_err(), DeviceError::Uncertain);
    let apps = ios::parse_listapps(LISTAPPS);
    assert_eq!(apps, vec![AppInfo { id: AppId::new("com.example.shop"), name: "Shop {beta}".into(), version: Some("2.3".into()) }]);
}

/// Recette RC57G (défaut 5) : `simctl listapps` écrit les caractères non ASCII en échappements
/// de liste de propriétés texte (`\U00e9`, unités UTF-16, paires pour les émojis). Le nom se lit
/// tel que l'application l'affiche ; les autres échappements (`\"`, `\\`, `\n`, octal) aussi. Une
/// moitié de paire seule devient U+FFFD ; un échappement incomplet reste visible tel quel.
#[test]
fn rc57g_ios_nom_accentue_lu_depuis_listapps() {
    const ACCENTS: &str = r#"{
    "com.example.temoin" =     {
        ApplicationType = User;
        CFBundleDisplayName = "RC T\U00e9moin";
        CFBundleIdentifier = "com.example.temoin";
        CFBundleShortVersionString = "1.0";
    };
    "com.example.fusee" =     {
        ApplicationType = User;
        CFBundleDisplayName = "Fus\U00e9e \Ud83d\Ude80 \"bis\" \\ \101\nfin";
        CFBundleIdentifier = "com.example.fusee";
    };
    "com.example.seul" =     {
        ApplicationType = User;
        CFBundleName = "Demi \Ud83d seul \U12";
        CFBundleIdentifier = "com.example.seul";
    };
}"#;
    let names: Vec<String> = ios::parse_listapps(ACCENTS).into_iter().map(|a| a.name).collect();
    assert_eq!(names, ["Demi \u{fffd} seul \\U12", "Fusée 🚀 \"bis\" \\ A\nfin", "RC Témoin"]);
    // Revue RUIF-R04 : un identifiant échappé reste refusé, jamais réparé en un autre.
    for (key, id) in [("com.ex\\ample", "com.ex\\ample"), ("com.example", "com.ex\\U0061mple")] {
        let text = format!("{{\n    \"{key}\" =     {{\n        ApplicationType = User;\n        CFBundleDisplayName = Piège;\n        CFBundleIdentifier = \"{id}\";\n    }};\n}}");
        assert!(ios::parse_listapps(&text).is_empty(), "{key} / {id}");
    }
}

#[tokio::test]
async fn us26_ios_commandes_bornees_a_la_cible_sans_installation() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new(&[SIMCTL]);
    let adapter = ios_adapter(&fake, dir.path());
    assert_eq!(adapter.tools()[0].state, ToolState::Available);
    fake.reply("list devices --json", ok(DEVICES_JSON));
    fake.reply("boot AAAA-1111", ok(""));
    fake.reply("listapps AAAA-1111", ok(LISTAPPS));
    fake.reply("launch AAAA-1111 com.example.shop", ok("com.example.shop: 4242"));
    fake.reply("io AAAA-1111 screenshot --type=bmp", ok(""));
    fake.reply("shutdown AAAA-1111", ok(""));
    *fake.shot.lock().unwrap() = Some(bmp(2, &[[255, 0, 0], [255, 0, 0], [0, 0, 255], [0, 0, 255], [0, 0, 255], [0, 0, 255]]));
    let id = DeviceId::new("AAAA-1111");
    assert_eq!(adapter.list().await.unwrap().len(), 2);
    adapter.boot(&id).await.unwrap();
    assert_eq!(adapter.app_info(&id, &AppId::new("com.example.shop")).await.unwrap().unwrap().version.as_deref(), Some("2.3"));
    adapter.launch(&id, &AppId::new("com.example.shop")).await.unwrap();
    let frame = adapter.screenshot(&id).await.unwrap();
    assert_eq!((frame.width(), frame.height()), (2, 3));
    assert_eq!(&frame.rgba()[..4], &[255, 0, 0, 255], "ligne du haut d'abord");
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none(), "le fichier de capture est effacé");
    adapter.shutdown(&id).await.unwrap();
    let calls = fake.calls();
    assert_eq!(calls.len(), 6);
    assert!(calls.iter().all(|c| c.starts_with("simctl ")), "jamais xcrun : {calls:?}");
    for forbidden in ["install", "erase", "uninstall", "delete", "xcrun"] {
        assert!(calls.iter().all(|c| !c.split_whitespace().any(|w| w == forbidden)), "{forbidden} dans {calls:?}");
    }
    // Identifiants piégés : refusés avant tout appel.
    assert_eq!(adapter.boot(&DeviceId::new("--erase")).await.unwrap_err(), DeviceError::NotFound);
    assert_eq!(adapter.launch(&id, &AppId::new("a; rm -rf /")).await.unwrap_err(), DeviceError::InvalidApp);
    assert_eq!(fake.calls().len(), 6);
}

#[tokio::test]
async fn us26_ios_outil_absent_delai_et_hors_macos() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new(&[]);
    let adapter = ios_adapter(&fake, dir.path());
    assert_eq!(adapter.tools()[0].state, ToolState::Missing);
    assert_eq!(adapter.missing_for(Operation::List), Some(DeviceError::ToolMissing { platform: Platform::Ios, tool: "simctl".into() }));
    assert_eq!(adapter.list().await.unwrap_err(), DeviceError::ToolMissing { platform: Platform::Ios, tool: "simctl".into() });
    let elsewhere = SimctlAdapter::new(Fake::new(&[SIMCTL]), vec![PathBuf::from(SIMCTL)], dir.path().into()).supported(false);
    assert_eq!(elsewhere.tools()[0].state, ToolState::Unsupported);
    // Délai dépassé au démarrage : effet inconnu, remonté tel quel.
    let fake = Fake::new(&[SIMCTL]);
    fake.reply("boot", Err(ToolFailure::Timeout));
    assert_eq!(ios_adapter(&fake, dir.path()).boot(&DeviceId::new("AAAA-1111")).await.unwrap_err(), DeviceError::Timeout);
    // Échec de l'outil : extrait d'une ligne, sans le dossier personnel.
    let fake = Fake::new(&[SIMCTL]);
    let home = dirs::home_dir().map(|h| h.to_string_lossy().into_owned()).unwrap_or_else(|| "/maison".into());
    fake.reply("shutdown", Ok(ToolOutput { status: Some(149), stdout: vec![], stderr: format!("\nUnable to shutdown {home}/x\nsecond") }));
    let DeviceError::Failed(detail) = ios_adapter(&fake, dir.path()).shutdown(&DeviceId::new("AAAA-1111")).await.unwrap_err() else { panic!() };
    assert!(detail.starts_with("Unable to shutdown") && !detail.contains("second"), "{detail}");
}

const SDK: &str = "/fictif/sdk";

fn adb_path() -> String {
    format!("{SDK}/platform-tools/adb{}", if cfg!(windows) { ".exe" } else { "" })
}

fn emulator_path() -> String {
    format!("{SDK}/emulator/emulator{}", if cfg!(windows) { ".exe" } else { "" })
}

fn screencap(width: u32, height: u32, rgba: [u8; 4], header16: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [width, height, 1] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if header16 {
        out.extend_from_slice(&1u32.to_le_bytes());
    }
    out.extend(rgba.repeat((width * height) as usize));
    out
}

const PROPS: &str = "[ro.build.version.release]: [14]\n[ro.runtime.firstboot]: [1765872000123]\n[sys.boot_completed]: [1]\n";

/// Un émulateur en marche (Pixel_8_API_34 sur emulator-5554) et un appareil branché.
fn running(fake: &Fake) {
    fake.reply("adb devices", ok("List of devices attached\nemulator-5554\tdevice\nR58M12345\tdevice\n\n"));
    fake.reply("-s emulator-5554 emu avd name", ok("Pixel_8_API_34\r\nOK\r\n"));
    fake.reply("-s emulator-5554 shell getprop", ok(PROPS));
}

#[tokio::test]
async fn us26_android_emulateurs_seulement_et_commandes_bornees() {
    let fake = Fake::new(&[&adb_path(), &emulator_path()]);
    let adapter = AdbAdapter::new(fake.clone(), vec![PathBuf::from("/fictif/absent"), PathBuf::from(SDK)]);
    assert!(adapter.tools().iter().all(|t| t.state == ToolState::Available));
    running(&fake);
    fake.reply("emulator -list-avds", ok("Pixel_8_API_34\nTablet_API_35\n-wipe-data\n"));
    let devices = adapter.list().await.unwrap();
    assert_eq!(
        devices.iter().map(|d| (d.id.as_str(), d.power, d.os_version.as_str(), d.boot_marker.as_deref())).collect::<Vec<_>>(),
        [("Pixel_8_API_34", Power::Running, "14", Some("1765872000123")), ("Tablet_API_35", Power::Off, "", None)]
    );
    assert!(!fake.calls().iter().any(|c| c.contains("R58M12345")), "l'appareil branché n'est jamais interrogé");
    // Démarrer : un processus détaché, sans effacement.
    adapter.boot(&DeviceId::new("Tablet_API_35")).await.unwrap();
    assert_eq!(*fake.spawned.lock().unwrap(), ["emulator -avd Tablet_API_35"]);
    let pixel = DeviceId::new("Pixel_8_API_34");
    running(&fake);
    fake.reply("shell dumpsys package com.example.shop", ok("Packages:\n  Package [com.example.shop] (1a2b):\n    versionCode=40 minSdk=26\n    versionName=2.4.0\n"));
    assert_eq!(adapter.app_info(&pixel, &AppId::new("com.example.shop")).await.unwrap().unwrap().version.as_deref(), Some("2.4.0"));
    running(&fake);
    fake.reply("shell dumpsys package com.example.absent", ok("Unable to find package: com.example.absent\n"));
    assert_eq!(adapter.app_info(&pixel, &AppId::new("com.example.absent")).await.unwrap(), None);
    running(&fake);
    fake.reply("shell monkey -p com.example.shop", ok("Events injected: 1\n"));
    adapter.launch(&pixel, &AppId::new("com.example.shop")).await.unwrap();
    running(&fake);
    fake.reply("exec-out screencap", ok_bytes(screencap(4, 2, [1, 2, 3, 0], true)));
    let frame = adapter.screenshot(&pixel).await.unwrap();
    assert_eq!((frame.width(), frame.height(), &frame.rgba()[..4]), (4, 2, &[1u8, 2, 3, 255][..]));
    // U57-G02 : aucun arrêt ne part d'Inser, ni relevé ni `emu kill`.
    let before = fake.calls().len();
    assert_eq!(adapter.shutdown(&pixel).await.unwrap_err(), DeviceError::ShutdownNotOffered(Platform::Android));
    assert_eq!(fake.calls().len(), before);
    let calls = fake.calls();
    for forbidden in ["install", "uninstall", "-wipe-data", "clear", "reboot"] {
        assert!(calls.iter().all(|c| !c.split_whitespace().any(|w| w == forbidden)), "{forbidden} dans {calls:?}");
    }
    assert!(calls.iter().filter(|c| c.contains("-s ")).all(|c| c.contains("-s emulator-5554")));
}

#[tokio::test]
async fn us26_android_outils_absents_ou_double_instance() {
    let fake = Fake::new(&[&adb_path()]);
    let adapter = AdbAdapter::new(fake.clone(), vec![PathBuf::from(SDK)]);
    assert_eq!(adapter.missing_for(Operation::List), None);
    assert_eq!(adapter.missing_for(Operation::Boot), Some(DeviceError::ToolMissing { platform: Platform::Android, tool: "emulator".into() }));
    assert_eq!(adapter.boot(&DeviceId::new("Pixel_8_API_34")).await.unwrap_err(), DeviceError::ToolMissing { platform: Platform::Android, tool: "emulator".into() });
    assert!(fake.spawned.lock().unwrap().is_empty());
    // Deux instances du même AVD : état inconnu, aucune commande ciblée.
    fake.reply("adb devices", ok("emulator-5554\tdevice\nemulator-5556\tdevice\n"));
    fake.reply("-s emulator-5554 emu avd name", ok("Pixel_8_API_34\nOK\n"));
    fake.reply("-s emulator-5554 shell getprop", ok(PROPS));
    fake.reply("-s emulator-5556 emu avd name", ok("Pixel_8_API_34\nOK\n"));
    fake.reply("-s emulator-5556 shell getprop", ok(PROPS));
    let devices = adapter.list().await.unwrap();
    assert_eq!(devices.iter().map(|d| d.power).collect::<Vec<_>>(), [Power::Unknown]);
    let none = AdbAdapter::new(Fake::new(&[]), vec![PathBuf::from(SDK)]);
    assert!(none.tools().iter().all(|t| t.state == ToolState::Missing));
    assert_eq!(none.list().await.unwrap_err(), DeviceError::ToolMissing { platform: Platform::Android, tool: "adb".into() });
}

/// I50-A03 · Codex P1 : un émulateur en marche dont le nom d'AVD est illisible n'autorise pas à
/// classer « éteint » un AVD installé (un démarrage pourrait viser un émulateur déjà lancé) :
/// l'état est inconnu et aucune commande n'est ciblée.
#[tokio::test]
async fn us26_android_emulateur_non_identifie_rend_l_inventaire_incertain() {
    let fake = Fake::new(&[&adb_path(), &emulator_path()]);
    let adapter = AdbAdapter::new(fake.clone(), vec![PathBuf::from(SDK)]);
    for name in [Err(ToolFailure::Io("console injoignable".into())), ok("KO: unknown command\n")] {
        fake.reply("adb devices", ok("List of devices attached\nemulator-5554\tdevice\n"));
        fake.reply("-s emulator-5554 emu avd name", name);
        fake.reply("emulator -list-avds", ok("Pixel_8_API_34\n"));
        let devices = adapter.list().await.unwrap();
        assert_eq!(
            devices.iter().map(|d| (d.id.as_str(), d.power)).collect::<Vec<_>>(),
            [("Pixel_8_API_34", Power::Unknown)],
            "jamais « éteint » à côté d'un émulateur non identifié"
        );
    }
    // U57-G02 : l'arrêt n'est jamais tenté, identifié ou non ; aucun appel.
    let before = fake.calls().len();
    assert_eq!(adapter.shutdown(&DeviceId::new("Pixel_8_API_34")).await.unwrap_err(), DeviceError::ShutdownNotOffered(Platform::Android));
    assert_eq!(fake.calls().len(), before);
    assert!(!fake.calls().iter().any(|c| c.contains("emu kill")), "aucune commande ciblée");
}

/// I50-A03 · Codex P2 : le premier plan Android est lu dans l'activité reprise ; une sortie
/// sans activité lisible ne nomme aucune application. Sous iOS, simctl ne le donne pas.
#[tokio::test]
async fn us26_premier_plan_lu_sur_android_seulement() {
    assert_eq!(android::parse_foreground("  mResumedActivity: ActivityRecord{a1b2 u0 com.example.shop/.MainActivity t12}\n"), Some(AppId::new("com.example.shop")));
    assert_eq!(android::parse_foreground("    topResumedActivity=ActivityRecord{a1b2 u0 com.google.android.apps.nexuslauncher/.NexusLauncherActivity t1}\n"), Some(AppId::new("com.google.android.apps.nexuslauncher")));
    assert_eq!(android::parse_foreground("  mResumedActivity: null\n"), None);
    assert_eq!(android::parse_foreground("  mResumedActivity: ActivityRecord{a1b2 u0 $(reboot)/.X t1}\n"), None);
    assert_eq!(android::parse_foreground(""), None);
    let fake = Fake::new(&[&adb_path()]);
    let adapter = AdbAdapter::new(fake.clone(), vec![PathBuf::from(SDK)]);
    running(&fake);
    fake.reply("-s emulator-5554 shell dumpsys activity activities", ok("ACTIVITY MANAGER ACTIVITIES\n  mResumedActivity: ActivityRecord{a1b2 u0 com.example.shop/.Main t3}\n"));
    assert_eq!(adapter.foreground(&DeviceId::new("Pixel_8_API_34")).await.unwrap(), Some(AppId::new("com.example.shop")));
    let dir = tempfile::tempdir().unwrap();
    let ios = ios_adapter(&Fake::new(&[SIMCTL]), dir.path());
    assert_eq!(ios.foreground(&DeviceId::new("AAAA-1111")).await.unwrap(), None);
}

#[test]
fn us26_decodeurs_bornes_et_stricts() {
    assert_eq!(decode_bmp(b"PNG").unwrap_err(), CaptureError::InvalidFrame);
    let mut tronque = bmp(2, &[[1, 1, 1]; 4]);
    tronque.truncate(60);
    assert_eq!(decode_bmp(&tronque).unwrap_err(), CaptureError::InvalidFrame);
    assert_eq!(decode_screencap(&screencap(3, 3, [9, 9, 9, 9], false)).unwrap().rgba().len(), 36);
    let mut mauvais = screencap(3, 3, [9, 9, 9, 9], false);
    mauvais[8] = 4; // RGB_565 : refusé, jamais deviné.
    assert_eq!(decode_screencap(&mauvais).unwrap_err(), CaptureError::InvalidFrame);
    let mut enorme = screencap(1, 1, [0; 4], false);
    enorme[0..4].copy_from_slice(&100_000u32.to_le_bytes());
    assert_eq!(decode_screencap(&enorme).unwrap_err(), CaptureError::InvalidFrame);
    assert_eq!(android::parse_props("[a]: [1]\nbruit\n").get("a").map(String::as_str), Some("1"));
}

#[test]
fn us26_candidats_d_outils_sans_execution() {
    let env = |k: &str| match k {
        "DEVELOPER_DIR" => Some("/fictif/Xcode-beta.app/Contents/Developer".to_owned()),
        "ANDROID_HOME" => Some("/fictif/sdk".to_owned()),
        _ => None,
    };
    let simctl = simctl_candidates(&env);
    assert_eq!(simctl[0], PathBuf::from("/fictif/Xcode-beta.app/Contents/Developer/usr/bin/simctl"));
    assert!(simctl.iter().all(|p| p.ends_with("usr/bin/simctl")), "jamais xcrun");
    let sdk = android_sdk_candidates(&env, Some(PathBuf::from("/fictif/home")));
    assert_eq!(sdk[0], PathBuf::from("/fictif/sdk"));
}

/// U57-F01 : avec les adaptateurs de production (exécuteur factice), libérer n'exécute ni
/// `simctl` ni `adb` : aucun appel, aucun processus détaché. Une seconde instance sur une
/// machine où les outils ont disparu libère aussi, sans rien chercher à exécuter.
#[tokio::test]
async fn u57f01_liberer_sans_simctl_ni_adb() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new(&[SIMCTL, &adb_path(), &emulator_path()]);
    let journal = dir.path().join("journal");
    let adapters: Vec<Arc<dyn DeviceAdapter>> = vec![Arc::new(ios_adapter(&fake, dir.path())), Arc::new(AdbAdapter::new(fake.clone(), vec![PathBuf::from(SDK)]))];
    let bench = DeviceBench::new("mac-a", adapters, Ledger::open(&journal), system_clock());
    fake.reply("list devices --json", ok(DEVICES_JSON));
    let ipad = bench.reserve(&alice(), Platform::Ios, &id("BBBB-2222")).await.unwrap().lease();
    running(&fake);
    fake.reply("emulator -list-avds", ok("Pixel_8_API_34\n"));
    let pixel = bench.reserve(&alice(), Platform::Android, &id("Pixel_8_API_34")).await.unwrap().lease();
    let calls = fake.calls();
    assert!(calls.iter().any(|c| c.starts_with("simctl")) && calls.iter().any(|c| c.starts_with("adb")), "la réservation a bien relevé les deux outils : {calls:?}");
    assert_eq!(bench.release(&ipad), Ok(Released));
    assert_eq!((fake.calls(), fake.spawned.lock().unwrap().len()), (calls.clone(), 0), "libérer l'iPad : aucun appel");
    let bare = Fake::new(&[]);
    let gone: Vec<Arc<dyn DeviceAdapter>> = vec![Arc::new(ios_adapter(&bare, dir.path())), Arc::new(AdbAdapter::new(bare.clone(), vec![PathBuf::from(SDK)]))];
    let other = DeviceBench::new("mac-a", gone, Ledger::open(&journal), system_clock());
    assert!(other.tools().iter().all(|t| t.state == ToolState::Missing));
    assert_eq!(other.release(&pixel), Ok(Released), "adb et emulator absents");
    assert!(bare.calls().is_empty() && bare.spawned.lock().unwrap().is_empty());
    assert_eq!(fake.calls(), calls);
    assert!(!calls.iter().any(|c| c.contains("shutdown") || c.contains("emu kill")));
}

/// Un duplicata d'un fichier verrouillé, comme celui que le service transmet à l'outil d'arrêt.
fn stop_lock(dir: &Path) -> StopLock {
    let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("appareil.lock")).unwrap();
    StopLock(file)
}

/// U57-G01 : sous un budget, chaque appel de l'adaptateur iOS de production reçoit au plus le
/// temps qui reste ; plus rien ne reste : l'appel n'est pas lancé (`Timeout`). U57-G02 : la
/// commande d'arrêt, et elle seule, reçoit le verrou de l'appareil comme entrée standard.
#[tokio::test]
async fn u57g01_adaptateurs_bornent_chaque_appel_au_temps_restant() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new(&[SIMCTL]);
    let ios = ios_adapter(&fake, dir.path());
    fake.reply("list devices --json", ok(DEVICES_JSON));
    fake.reply("shutdown AAAA-1111", ok(""));
    ios.list_within(Duration::from_secs(5)).await.unwrap();
    ios.shutdown_within(&DeviceId::new("AAAA-1111"), Duration::from_secs(7), stop_lock(dir.path())).await.unwrap();
    let timeouts = fake.timeouts.lock().unwrap().clone();
    assert_eq!(timeouts.len(), 2);
    assert!(timeouts[0].1 <= Duration::from_secs(5) && timeouts[0].1 > Duration::from_secs(4), "{timeouts:?}");
    assert!(timeouts[1].1 <= Duration::from_secs(7) && timeouts[1].1 > Duration::from_secs(6), "{timeouts:?}");
    assert_eq!(fake.holding.lock().unwrap().clone(), ["shutdown AAAA-1111"], "seule la commande d'arrêt tient le verrou");
    assert_eq!(ios.shutdown_within(&DeviceId::new("AAAA-1111"), Duration::ZERO, stop_lock(dir.path())).await.unwrap_err(), DeviceError::Timeout);
    assert_eq!(fake.calls().len(), 2, "rien ne reste : aucun appel");
    // Sans budget, les bornes propres de l'adaptateur sont inchangées.
    assert_eq!(Limits::new(30, 1).until(None).unwrap().timeout, Duration::from_secs(30));
}

/// U57-G02 · décision 1 : avec l'adaptateur Android de production (exécuteur factice), aucun
/// `emu kill` ne peut partir d'Inser. Le service refuse « Éteindre » avant tout appel ; appelé
/// directement, l'adaptateur refuse aussi sans rien exécuter. Réserver relève toujours `adb`.
#[tokio::test]
async fn u57g02_android_aucun_emu_kill() {
    use std::time::Duration;
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake::new(&[&adb_path(), &emulator_path()]);
    let adb = Arc::new(AdbAdapter::new(fake.clone(), vec![PathBuf::from(SDK)]));
    let bench = DeviceBench::new("mac-a", vec![adb.clone() as Arc<dyn DeviceAdapter>], Ledger::open(dir.path().join("journal")), system_clock());
    running(&fake);
    fake.reply("emulator -list-avds", ok("Pixel_8_API_34\n"));
    let pixel = id("Pixel_8_API_34");
    let r = bench.reserve(&alice(), Platform::Android, &pixel).await.unwrap();
    assert_eq!(r.power, Power::Running);
    let calls = fake.calls();
    assert!(calls.iter().any(|c| c.starts_with("adb")), "la réservation a relevé adb : {calls:?}");
    let refused = DeviceError::ShutdownNotOffered(Platform::Android);
    assert_eq!(bench.shutdown(&r.lease(), StopConsent::confirmed(&r), &UserGesture::explicit()).await, Err(refused.clone()));
    assert_eq!(adb.shutdown(&pixel).await, Err(refused.clone()));
    assert_eq!(adb.shutdown_within(&pixel, Duration::from_secs(5), stop_lock(dir.path())).await, Err(refused));
    assert_eq!((fake.calls(), fake.spawned.lock().unwrap().len(), fake.holding.lock().unwrap().len()), (calls, 0, 0), "aucun appel");
    assert!(!fake.calls().iter().any(|c| c.contains("emu kill")));
    assert!(matches!(bench.ledger.read(Platform::Android, &pixel), Top::Held { hold, .. } if hold.holder == alice()));
    assert_eq!(adb.tools()[0].purpose, "list, open and capture", "adb n'annonce plus d'arrêt");
}
