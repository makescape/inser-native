//! Adaptateur de l'émulateur Android (US26), par `adb` et `emulator` du SDK.
//!
//! L'identifiant stable est le nom de l'AVD ; le numéro de série (`emulator-5554`) est relu à
//! chaque action. Seuls les numéros `emulator-*` sont retenus : un appareil branché n'est
//! jamais listé ni commandé. Démarrer lance `emulator -avd <nom>` sans option d'effacement ;
//! ouvrir passe par le lanceur de l'application déjà présente ; capturer lit le tampon brut de
//! `screencap`. Inser n'arrête jamais un émulateur : `adb` le désigne par un port réattribuable et
//! le code de fin de `emu kill` ne prouve pas l'extinction ; aucun `emu kill` ne part d'Inser,
//! l'utilisateur l'éteint depuis sa propre fenêtre. Jamais `install`, `uninstall`, `-wipe-data`
//! ni `pm clear`. La marque de démarrage est `ro.runtime.firstboot`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::raster::decode_screencap;
use super::tools::{excerpt, Limits, ToolOutput, ToolRunner};
use super::{AppId, AppInfo, DeviceAdapter, DeviceError, DeviceFuture, DeviceId, DeviceKind, Operation, Platform, Power, ToolState, ToolStatus, VirtualDevice};
use crate::backend::window_capture::CapturedFrame;
use crate::i18n::tr;

const ADB: &str = "adb";
const EMULATOR: &str = "emulator";
const SHORT: Limits = Limits::new(30, 1024 * 1024);
const PACKAGES: Limits = Limits::new(30, 8 * 1024 * 1024);
const SHOT: Limits = Limits::new(60, 80 * 1024 * 1024);

/// Un nom d'AVD : lettres, chiffres, `.`, `_`, `-`, jamais une option.
pub fn valid_avd(id: &DeviceId) -> bool {
    let s = id.as_str();
    !s.is_empty() && s.len() <= 128 && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Les AVD de `emulator -list-avds`.
pub fn parse_avds(text: &str) -> Vec<DeviceId> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(DeviceId::new).filter(valid_avd).collect()
}

/// Les émulateurs de `adb devices` : numéro de série et état (`device`, `offline`…).
pub fn parse_adb_devices(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let (serial, state) = (parts.next()?, parts.next()?);
            let port = serial.strip_prefix("emulator-")?;
            (!port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())).then(|| (serial.to_owned(), state.to_owned()))
        })
        .collect()
}

/// Les propriétés `[clé]: [valeur]` de `getprop`.
pub fn parse_props(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.trim().split_once("]: [")?;
            Some((k.strip_prefix('[')?.to_owned(), v.strip_suffix(']')?.to_owned()))
        })
        .collect()
}

/// Les paquets de `pm list packages -3`.
pub fn parse_packages(text: &str) -> Vec<AppInfo> {
    let mut out: Vec<AppInfo> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("package:"))
        .map(|p| AppId::new(p.trim()))
        .filter(AppId::is_valid)
        .map(|id| AppInfo { name: id.as_str().into(), id, version: None })
        .collect();
    out.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    out
}

/// La version de `app` dans `dumpsys package <app>`, si le paquet est présent.
pub fn parse_dumpsys(text: &str, app: &AppId) -> Option<AppInfo> {
    let marker = format!("Package [{}]", app.as_str());
    let at = text.find(&marker)?;
    let version = text[at..].lines().find_map(|l| l.trim().strip_prefix("versionName=")).map(|v| v.trim().to_owned());
    Some(AppInfo { id: app.clone(), name: app.as_str().into(), version })
}

/// L'application au premier plan d'après `dumpsys activity activities` (activité reprise) ;
/// `None` si la sortie ne la donne pas lisiblement.
pub fn parse_foreground(text: &str) -> Option<AppId> {
    let line = text.lines().map(str::trim_start).find(|l| ["mResumedActivity", "topResumedActivity", "ResumedActivity"].iter().any(|k| l.starts_with(k)))?;
    let component = line.split_whitespace().find(|w| w.contains('/'))?;
    let app = AppId::new(component.split('/').next()?);
    app.is_valid().then_some(app)
}

/// Un émulateur en marche, relu.
#[derive(Debug, Clone)]
struct Running {
    serial: String,
    avd: DeviceId,
    device: VirtualDevice,
}

/// L'adaptateur de l'émulateur Android.
pub struct AdbAdapter {
    runner: Arc<dyn ToolRunner>,
    sdk_roots: Vec<PathBuf>,
}

impl AdbAdapter {
    /// `sdk_roots` : racines possibles du SDK ([`super::tools::android_sdk_candidates`]).
    pub fn new(runner: Arc<dyn ToolRunner>, sdk_roots: Vec<PathBuf>) -> Self {
        Self { runner, sdk_roots }
    }

    fn tool(&self, relative: &str) -> Option<PathBuf> {
        let name = if cfg!(windows) { format!("{relative}.exe") } else { relative.to_owned() };
        self.sdk_roots.iter().map(|root| root.join(&name)).find(|p| self.runner.exists(p))
    }

    fn adb(&self) -> Option<PathBuf> {
        self.tool("platform-tools/adb")
    }

    fn emulator(&self) -> Option<PathBuf> {
        self.tool("emulator/emulator")
    }

    fn missing(tool: &str) -> DeviceError {
        DeviceError::ToolMissing { platform: Platform::Android, tool: tool.into() }
    }

    fn call(runner: &Arc<dyn ToolRunner>, program: &Path, args: Vec<String>, limits: Limits, tool: &'static str) -> DeviceFuture<ToolOutput> {
        let run = runner.run(program, &args, limits);
        Box::pin(async move {
            let output = run.await.map_err(|f| f.into_error(Platform::Android, tool))?;
            if output.success() { Ok(output) } else { Err(DeviceError::Failed(excerpt(&output.stderr))) }
        })
    }

    /// Les émulateurs en marche, chacun relu (nom d'AVD, version, marque de démarrage), et le
    /// nombre d'émulateurs en marche dont l'AVD n'a pu être identifié.
    fn running(&self) -> DeviceFuture<(Vec<Running>, usize)> {
        let Some(adb) = self.adb() else { return Box::pin(std::future::ready(Err(Self::missing(ADB)))) };
        let runner = self.runner.clone();
        Box::pin(async move {
            let listed = Self::call(&runner, &adb, vec!["devices".into()], SHORT, ADB).await?;
            let mut out = Vec::new();
            let mut unidentified = 0;
            for (serial, state) in parse_adb_devices(&String::from_utf8_lossy(&listed.stdout)) {
                let s = |rest: &[&str]| {
                    let mut a = vec!["-s".to_owned(), serial.clone()];
                    a.extend(rest.iter().map(|x| (*x).to_owned()));
                    a
                };
                let Ok(name) = Self::call(&runner, &adb, s(&["emu", "avd", "name"]), SHORT, ADB).await else {
                    unidentified += 1;
                    continue;
                };
                let avd = DeviceId::new(String::from_utf8_lossy(&name.stdout).lines().next().unwrap_or("").trim());
                if !valid_avd(&avd) {
                    unidentified += 1;
                    continue;
                }
                let (power, version, marker) = if state == "device" {
                    match Self::call(&runner, &adb, s(&["shell", "getprop"]), SHORT, ADB).await {
                        Ok(props) => {
                            let props = parse_props(&String::from_utf8_lossy(&props.stdout));
                            let power = if props.get("sys.boot_completed").map(String::as_str) == Some("1") { Power::Running } else { Power::Booting };
                            (power, props.get("ro.build.version.release").cloned().unwrap_or_default(), props.get("ro.runtime.firstboot").filter(|v| !v.is_empty()).cloned())
                        }
                        Err(_) => (Power::Unknown, String::new(), None),
                    }
                } else {
                    (if state == "offline" { Power::Booting } else { Power::Unknown }, String::new(), None)
                };
                let device = VirtualDevice { platform: Platform::Android, id: avd.clone(), name: avd.as_str().replace('_', " "), kind: DeviceKind::Emulator, os_version: version, power, boot_marker: marker };
                out.push(Running { serial, avd, device });
            }
            Ok((out, unidentified))
        })
    }

    /// Le numéro de série actuel de l'AVD `id`, ou `NotRunning`.
    fn serial_of(&self, id: &DeviceId) -> DeviceFuture<(PathBuf, String)> {
        let Some(adb) = self.adb() else { return Box::pin(std::future::ready(Err(Self::missing(ADB)))) };
        let (running, id) = (self.running(), id.clone());
        Box::pin(async move {
            let (running, unidentified) = running.await?;
            let found: Vec<Running> = running.into_iter().filter(|r| r.avd == id).collect();
            match found.as_slice() {
                [one] => Ok((adb, one.serial.clone())),
                // Un émulateur non identifié peut être celui-ci : ni « éteint » ni commandé.
                [] if unidentified > 0 => Err(DeviceError::Uncertain),
                [] => Err(DeviceError::NotRunning),
                // Deux instances du même AVD : attribution ambiguë.
                _ => Err(DeviceError::Uncertain),
            }
        })
    }

    fn on_serial<T: Send + 'static>(&self, id: &DeviceId, rest: Vec<String>, limits: Limits, then: impl FnOnce(ToolOutput) -> Result<T, DeviceError> + Send + 'static) -> DeviceFuture<T> {
        let (serial, runner) = (self.serial_of(id), self.runner.clone());
        Box::pin(async move {
            let (adb, serial) = serial.await?;
            let mut args = vec!["-s".to_owned(), serial];
            args.extend(rest);
            then(Self::call(&runner, &adb, args, limits, ADB).await?)
        })
    }
}

fn fail<T: Send + 'static>(error: DeviceError) -> DeviceFuture<T> {
    Box::pin(std::future::ready(Err(error)))
}

impl DeviceAdapter for AdbAdapter {
    fn platform(&self) -> Platform {
        Platform::Android
    }

    fn tools(&self) -> Vec<ToolStatus> {
        let state = |p: Option<PathBuf>| if p.is_some() { ToolState::Available } else { ToolState::Missing };
        vec![
            ToolStatus { platform: Platform::Android, tool: ADB.into(), state: state(self.adb()), purpose: tr("list, open and capture", "lister, ouvrir et capturer") },
            ToolStatus { platform: Platform::Android, tool: EMULATOR.into(), state: state(self.emulator()), purpose: tr("list stopped devices and start", "lister les appareils éteints et démarrer") },
        ]
    }

    fn missing_for(&self, operation: Operation) -> Option<DeviceError> {
        if self.adb().is_none() {
            return Some(Self::missing(ADB));
        }
        (operation == Operation::Boot && self.emulator().is_none()).then(|| Self::missing(EMULATOR))
    }

    fn list(&self) -> DeviceFuture<Vec<VirtualDevice>> {
        let running = self.running();
        let avds = self.emulator().map(|emulator| Self::call(&self.runner, &emulator, vec!["-list-avds".into()], SHORT, EMULATOR));
        Box::pin(async move {
            let (running, unidentified) = running.await?;
            let mut out: Vec<VirtualDevice> = Vec::new();
            if let Some(avds) = avds {
                // Un émulateur en marche non identifié peut être n'importe quel AVD installé non
                // apparié : aucun n'est dit éteint, ce qui empêcherait un démarrage contre lui.
                let idle = if unidentified > 0 { Power::Unknown } else { Power::Off };
                for avd in parse_avds(&String::from_utf8_lossy(&avds.await?.stdout)) {
                    if !running.iter().any(|r| r.avd == avd) {
                        out.push(VirtualDevice { platform: Platform::Android, name: avd.as_str().replace('_', " "), id: avd, kind: DeviceKind::Emulator, os_version: String::new(), power: idle, boot_marker: None });
                    }
                }
            }
            for r in &running {
                // Deux instances d'un même AVD : aucune n'est attribuable.
                let twins = running.iter().filter(|o| o.avd == r.avd).count();
                let mut device = r.device.clone();
                if twins > 1 {
                    device.power = Power::Unknown;
                }
                if !out.iter().any(|d| d.id == device.id) {
                    out.push(device);
                }
            }
            out.sort_by(|a, b| a.id.cmp(&b.id));
            Ok(out)
        })
    }

    fn boot(&self, device: &DeviceId) -> DeviceFuture<()> {
        if !valid_avd(device) {
            return fail(DeviceError::NotFound);
        }
        let Some(emulator) = self.emulator() else { return fail(Self::missing(EMULATOR)) };
        let result = self.runner.spawn_detached(&emulator, &["-avd".to_owned(), device.as_str().to_owned()]).map_err(|f| f.into_error(Platform::Android, EMULATOR));
        Box::pin(std::future::ready(result))
    }

    fn apps(&self, device: &DeviceId) -> DeviceFuture<Vec<AppInfo>> {
        let rest = ["shell", "pm", "list", "packages", "-3"].map(str::to_owned).to_vec();
        self.on_serial(device, rest, PACKAGES, |out| Ok(parse_packages(&String::from_utf8_lossy(&out.stdout))))
    }

    fn app_info(&self, device: &DeviceId, app: &AppId) -> DeviceFuture<Option<AppInfo>> {
        if !app.is_valid() {
            return fail(DeviceError::InvalidApp);
        }
        let app = app.clone();
        let rest = vec!["shell".into(), "dumpsys".into(), "package".into(), app.as_str().into()];
        self.on_serial(device, rest, PACKAGES, move |out| Ok(parse_dumpsys(&String::from_utf8_lossy(&out.stdout), &app)))
    }

    fn launch(&self, device: &DeviceId, app: &AppId) -> DeviceFuture<()> {
        if !app.is_valid() {
            return fail(DeviceError::InvalidApp);
        }
        let rest = vec!["shell".into(), "monkey".into(), "-p".into(), app.as_str().into(), "-c".into(), "android.intent.category.LAUNCHER".into(), "1".into()];
        self.on_serial(device, rest, SHORT, |out| {
            let text = String::from_utf8_lossy(&out.stdout);
            if text.contains("No activities found") || text.contains("aborted") { Err(DeviceError::AppMissing) } else { Ok(()) }
        })
    }

    fn foreground(&self, device: &DeviceId) -> DeviceFuture<Option<AppId>> {
        let rest = ["shell", "dumpsys", "activity", "activities"].map(str::to_owned).to_vec();
        self.on_serial(device, rest, PACKAGES, |out| Ok(parse_foreground(&String::from_utf8_lossy(&out.stdout))))
    }

    fn screenshot(&self, device: &DeviceId) -> DeviceFuture<CapturedFrame> {
        self.on_serial(device, vec!["exec-out".into(), "screencap".into()], SHOT, |out| decode_screencap(&out.stdout).map_err(DeviceError::Capture))
    }

    /// Jamais d'arrêt : refusé sans appeler aucun outil (« Éteindre » n'est pas proposé).
    fn shutdown(&self, _device: &DeviceId) -> DeviceFuture<()> {
        fail(DeviceError::ShutdownNotOffered(Platform::Android))
    }
}
