//! Doublure d'adaptateur pour les tests et le mode `automation` avec harness simulé : des
//! appareils entièrement synthétiques, décrits par l'appelant. Elle n'exécute aucun outil,
//! ne détecte et ne commande aucun simulateur, émulateur ni appareil. Les compteurs
//! permettent de prouver l'absence de double effet.

use std::collections::HashMap;
use std::sync::{mpsc, Mutex};
use std::time::Duration;

use super::{
    AppId, AppInfo, DeviceAdapter, DeviceError, DeviceFuture, DeviceId, DeviceKind, Operation, Platform, Power, StopLock, ToolState, ToolStatus, VirtualDevice,
};
use crate::backend::window_capture::{CapturedFrame, WindowToken};
use crate::i18n::tr;

/// Ce que la doublure rapporte au premier plan quand aucune application n'y est.
pub const HOME_SCREEN: &str = "synthetic.home";

/// Un appareil témoin.
#[derive(Debug, Clone)]
pub struct SyntheticDevice {
    pub id: String,
    pub name: String,
    pub os_version: String,
    pub power: Power,
    pub physical: bool,
    pub apps: Vec<AppInfo>,
    /// Largeur, hauteur et couleur unie de l'écran capturé.
    pub screen: (u32, u32, [u8; 4]),
}

impl SyntheticDevice {
    pub fn new(id: &str, name: &str, os_version: &str, power: Power) -> Self {
        Self { id: id.into(), name: name.into(), os_version: os_version.into(), power, physical: false, apps: Vec::new(), screen: (4, 8, [128, 128, 128, 255]) }
    }

    pub fn app(mut self, id: &str, name: &str, version: &str) -> Self {
        self.apps.push(AppInfo { id: AppId::new(id), name: name.into(), version: Some(version.into()) });
        self
    }

    pub fn screen(mut self, width: u32, height: u32, color: [u8; 4]) -> Self {
        self.screen = (width, height, color);
        self
    }

    pub fn physical(mut self) -> Self {
        self.physical = true;
        self
    }
}

/// Ce que fait la prochaine commande d'arrêt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopEffect {
    /// L'appareil s'éteint aussitôt.
    Off,
    /// Code de fin nul, aucun effet (comme `adb emu kill` répondu sans extinction).
    Ignored,
    /// L'appareil passe dans cet état (`Unknown`, `Booting`…).
    Leaves(Power),
    /// L'appareil disparaît de la liste.
    Vanishes,
}

/// Une commande d'arrêt retenue : elle signale son début, puis attend [`open`](Self::open) (ou la
/// fin du garde) avant de produire son effet.
pub struct StopGate {
    started: mpsc::Receiver<()>,
    go: Option<mpsc::Sender<()>>,
}

impl StopGate {
    /// Attend le début de la commande, au plus `patience`.
    pub fn wait_started(&self, patience: Duration) -> bool {
        self.started.recv_timeout(patience).is_ok()
    }

    /// Laisse la commande se terminer.
    pub fn open(mut self) {
        if let Some(go) = self.go.take() {
            let _ = go.send(());
        }
    }
}

struct Slot {
    device: SyntheticDevice,
    boot_marker: Option<String>,
    /// L'application au premier plan ; `None` : écran d'accueil.
    front: Option<AppId>,
}

#[derive(Default)]
struct State {
    slots: Vec<Slot>,
    tool: Option<ToolState>,
    boot_tool: Option<ToolState>,
    boots: usize,
    shutdowns: usize,
    /// Tout appel qui, en production, exécuterait l'outil (relevé, démarrage, applications,
    /// ouverture, premier plan, capture, arrêt).
    calls: usize,
    /// Le prochain relevé échoue (outil en panne).
    fail_list: Option<DeviceError>,
    launches: HashMap<String, usize>,
    captures: HashMap<String, usize>,
    next_boot: u64,
    fail_boot: Option<DeviceError>,
    fail_shutdown: Option<DeviceError>,
    stop_effect: Option<StopEffect>,
    /// La prochaine commande d'arrêt signale son début puis attend.
    stop_gate: Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>,
    /// Les budgets reçus par `list_within` et `shutdown_within`, dans l'ordre.
    budgets: Vec<(Operation, Duration)>,
    /// Joué une fois au début du prochain arrêt, hors verrou : une autre instance agit pendant
    /// l'effet.
    before_shutdown: Option<Box<dyn FnOnce() + Send>>,
    /// Le premier plan est illisible, comme sous simctl.
    blind_foreground: bool,
}

pub struct SyntheticAdapter {
    platform: Platform,
    state: Mutex<State>,
}

impl SyntheticAdapter {
    pub fn new(platform: Platform) -> Self {
        Self { platform, state: Mutex::new(State::default()) }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn add(&self, device: SyntheticDevice) {
        let mut s = self.state();
        s.next_boot += 1;
        let marker = matches!(device.power, Power::Running | Power::Booting).then(|| format!("boot-{}", s.next_boot));
        s.slots.push(Slot { device, boot_marker: marker, front: None });
    }

    /// L'outil principal (simctl ou adb).
    pub fn set_tool(&self, state: ToolState) {
        self.state().tool = Some(state);
    }

    /// L'outil de démarrage (Android : `emulator`).
    pub fn set_boot_tool(&self, state: ToolState) {
        self.state().boot_tool = Some(state);
    }

    pub fn set_power(&self, id: &DeviceId, power: Power) {
        let mut s = self.state();
        if let Some(slot) = s.slots.iter_mut().find(|x| x.device.id == id.as_str()) {
            slot.device.power = power;
        }
    }

    /// L'utilisateur renomme l'appareil (Xcode, `simctl rename`).
    pub fn rename(&self, id: &DeviceId, name: &str) {
        let mut s = self.state();
        if let Some(slot) = s.slots.iter_mut().find(|x| x.device.id == id.as_str()) {
            slot.device.name = name.into();
        }
    }

    /// Un tiers redémarre l'appareil : nouvelle marque de démarrage.
    pub fn restart(&self, id: &DeviceId) {
        let mut s = self.state();
        s.next_boot += 1;
        let marker = format!("boot-{}", s.next_boot);
        if let Some(slot) = s.slots.iter_mut().find(|x| x.device.id == id.as_str()) {
            slot.device.power = Power::Running;
            slot.boot_marker = Some(marker);
        }
    }

    pub fn fail_next_boot(&self, error: DeviceError) {
        self.state().fail_boot = Some(error);
    }

    /// Le prochain relevé de la liste échoue : l'outil est en panne.
    pub fn fail_next_list(&self, error: DeviceError) {
        self.state().fail_list = Some(error);
    }

    pub fn fail_next_shutdown(&self, error: DeviceError) {
        self.state().fail_shutdown = Some(error);
    }

    /// L'effet de la prochaine commande d'arrêt (par défaut : `Off`).
    pub fn next_stop_effect(&self, effect: StopEffect) {
        self.state().stop_effect = Some(effect);
    }

    /// La prochaine commande d'arrêt sera lente : elle attend l'ouverture du garde rendu.
    pub fn hold_next_shutdown(&self) -> StopGate {
        let (started_tx, started) = mpsc::channel();
        let (go, go_rx) = mpsc::channel();
        self.state().stop_gate = Some((started_tx, go_rx));
        StopGate { started, go: Some(go) }
    }

    /// Les budgets transmis par le service (`List` : relevé borné, `Stop` : commande d'arrêt).
    pub fn budgets(&self) -> Vec<(Operation, Duration)> {
        self.state().budgets.clone()
    }

    /// `hook` est joué au début du prochain arrêt, avant son effet.
    pub fn before_next_shutdown(&self, hook: impl FnOnce() + Send + 'static) {
        self.state().before_shutdown = Some(Box::new(hook));
    }

    /// Le premier plan devient illisible.
    pub fn hide_foreground(&self) {
        self.state().blind_foreground = true;
    }

    /// L'application passe au premier plan (`None` : retour à l'écran d'accueil, plantage).
    pub fn set_foreground(&self, id: &DeviceId, app: Option<&str>) {
        let mut s = self.state();
        if let Some(slot) = s.slots.iter_mut().find(|x| x.device.id == id.as_str()) {
            slot.front = app.map(AppId::new);
        }
    }

    pub fn power(&self, id: &DeviceId) -> Power {
        self.state().slots.iter().find(|x| x.device.id == id.as_str()).map_or(Power::Unknown, |x| x.device.power)
    }

    pub fn boots(&self) -> usize {
        self.state().boots
    }

    /// Les commandes d'arrêt reçues, réussies ou non.
    pub fn shutdowns(&self) -> usize {
        self.state().shutdowns
    }

    /// Le nombre d'appels qui, en production, exécuteraient l'outil (`simctl`, `adb`).
    pub fn calls(&self) -> usize {
        self.state().calls
    }

    /// Toujours zéro : la doublure n'a pas d'installation, comme l'adaptateur réel.
    pub fn installs(&self) -> usize {
        0
    }

    pub fn launches_of(&self, id: &DeviceId) -> usize {
        self.state().launches.get(id.as_str()).copied().unwrap_or(0)
    }

    pub fn captures_of(&self, id: &DeviceId) -> usize {
        self.state().captures.get(id.as_str()).copied().unwrap_or(0)
    }

    fn tool_names(&self) -> (&'static str, Option<&'static str>) {
        match self.platform {
            Platform::Ios => ("simctl", None),
            Platform::Android => ("adb", Some("emulator")),
        }
    }

    fn slot<T>(&self, id: &DeviceId, f: impl FnOnce(&mut State, usize) -> Result<T, DeviceError>) -> Result<T, DeviceError> {
        let mut s = self.state();
        s.calls += 1;
        let index = s.slots.iter().position(|x| x.device.id == id.as_str()).ok_or(DeviceError::NotFound)?;
        f(&mut s, index)
    }
}

/// Le jeu de la recette visuelle (mode `automation` avec harness simulé) : un iPhone éteint,
/// un iPad déjà lancé « par l'utilisateur » (jamais arrêté), un Pixel éteint, chacun avec
/// l'application « Shop » déjà présente. Écran iOS en portrait (bleu), Android en paysage
/// (vert) : les deux preuves restent distinguables à l'œil et par leur provenance.
pub fn recipe() -> (std::sync::Arc<SyntheticAdapter>, std::sync::Arc<SyntheticAdapter>) {
    let ios = std::sync::Arc::new(SyntheticAdapter::new(Platform::Ios));
    ios.add(SyntheticDevice::new("0F1E2D3C-0000-4000-8000-000000000001", "iPhone 15", "17.5", Power::Off).app("com.example.shop", "Shop", "2.3").screen(195, 422, [36, 99, 235, 255]));
    ios.add(SyntheticDevice::new("0F1E2D3C-0000-4000-8000-000000000002", "iPad Air", "18.1", Power::Running).app("com.example.shop", "Shop", "2.3").screen(410, 295, [124, 58, 237, 255]));
    let android = std::sync::Arc::new(SyntheticAdapter::new(Platform::Android));
    android.add(SyntheticDevice::new("Pixel_8_API_34", "Pixel 8", "14", Power::Off).app("com.example.shop", "Shop", "2.4.0").screen(422, 195, [22, 163, 74, 255]));
    (ios, android)
}

fn ready<T: Send + 'static>(value: Result<T, DeviceError>) -> DeviceFuture<T> {
    Box::pin(std::future::ready(value))
}

impl DeviceAdapter for SyntheticAdapter {
    fn platform(&self) -> Platform {
        self.platform
    }

    fn tools(&self) -> Vec<ToolStatus> {
        let s = self.state();
        let (main, boot) = self.tool_names();
        let mut out = vec![ToolStatus { platform: self.platform, tool: main.into(), state: s.tool.unwrap_or(ToolState::Available), purpose: tr("list, open and capture", "lister, ouvrir et capturer") }];
        if let Some(boot) = boot {
            out.push(ToolStatus { platform: self.platform, tool: boot.into(), state: s.boot_tool.unwrap_or(ToolState::Available), purpose: tr("start", "démarrer") });
        }
        out
    }

    fn missing_for(&self, operation: Operation) -> Option<DeviceError> {
        let s = self.state();
        let (main, boot) = self.tool_names();
        if s.tool.unwrap_or(ToolState::Available) != ToolState::Available {
            return Some(DeviceError::ToolMissing { platform: self.platform, tool: main.into() });
        }
        match (operation, boot) {
            (Operation::Boot, Some(boot)) if s.boot_tool.unwrap_or(ToolState::Available) != ToolState::Available => Some(DeviceError::ToolMissing { platform: self.platform, tool: boot.into() }),
            _ => None,
        }
    }

    fn list(&self) -> DeviceFuture<Vec<VirtualDevice>> {
        let mut s = self.state();
        s.calls += 1;
        if let Some(error) = s.fail_list.take() {
            return ready(Err(error));
        }
        let kind = if self.platform == Platform::Ios { DeviceKind::Simulator } else { DeviceKind::Emulator };
        let devices = s
            .slots
            .iter()
            .map(|x| VirtualDevice {
                platform: self.platform,
                id: DeviceId::new(&x.device.id),
                name: x.device.name.clone(),
                kind: if x.device.physical { DeviceKind::Physical } else { kind },
                os_version: x.device.os_version.clone(),
                power: x.device.power,
                boot_marker: x.boot_marker.clone().filter(|_| matches!(x.device.power, Power::Running | Power::Booting)),
            })
            .collect();
        ready(Ok(devices))
    }

    fn boot(&self, id: &DeviceId) -> DeviceFuture<()> {
        ready(self.slot(id, |s, i| {
            s.boots += 1;
            if let Some(error) = s.fail_boot.take() {
                return Err(error);
            }
            s.next_boot += 1;
            let marker = format!("boot-{}", s.next_boot);
            let slot = &mut s.slots[i];
            slot.device.power = Power::Running;
            slot.boot_marker = Some(marker);
            slot.front = None;
            Ok(())
        }))
    }

    fn apps(&self, id: &DeviceId) -> DeviceFuture<Vec<AppInfo>> {
        ready(self.slot(id, |s, i| Ok(s.slots[i].device.apps.clone())))
    }

    fn app_info(&self, id: &DeviceId, app: &AppId) -> DeviceFuture<Option<AppInfo>> {
        let app = app.clone();
        ready(self.slot(id, move |s, i| Ok(s.slots[i].device.apps.iter().find(|a| a.id == app).cloned())))
    }

    fn launch(&self, id: &DeviceId, app: &AppId) -> DeviceFuture<()> {
        let app = app.clone();
        ready(self.slot(id, move |s, i| {
            if s.slots[i].device.power != Power::Running || !s.slots[i].device.apps.iter().any(|a| a.id == app) {
                return Err(DeviceError::Failed("launch refused".into()));
            }
            *s.launches.entry(s.slots[i].device.id.clone()).or_default() += 1;
            s.slots[i].front = Some(app);
            Ok(())
        }))
    }

    fn foreground(&self, id: &DeviceId) -> DeviceFuture<Option<AppId>> {
        ready(self.slot(id, |s, i| Ok((!s.blind_foreground).then(|| s.slots[i].front.clone().unwrap_or_else(|| AppId::new(HOME_SCREEN))))))
    }

    fn screenshot(&self, id: &DeviceId) -> DeviceFuture<CapturedFrame> {
        ready(self.slot(id, |s, i| {
            let (w, h, color) = s.slots[i].device.screen;
            if s.slots[i].device.power != Power::Running {
                return Err(DeviceError::NotRunning);
            }
            let frame = CapturedFrame::new(WindowToken::from_raw(i as u64 + 1), w, h, 1.0, color.repeat((w * h) as usize)).map_err(DeviceError::Capture)?;
            *s.captures.entry(s.slots[i].device.id.clone()).or_default() += 1;
            Ok(frame)
        }))
    }

    fn shutdown(&self, id: &DeviceId) -> DeviceFuture<()> {
        let hook = self.state().before_shutdown.take();
        if let Some(hook) = hook {
            hook();
        }
        // Retenue : attend ici, sur la tâche de l'appelant (celle du service pendant un arrêt),
        // verrou de la doublure rendu.
        let gate = self.state().stop_gate.take();
        if let Some((started, go)) = gate {
            let _ = started.send(());
            let _ = go.recv();
        }
        ready(self.slot(id, |s, i| {
            s.shutdowns += 1;
            if let Some(error) = s.fail_shutdown.take() {
                return Err(error);
            }
            match s.stop_effect.take().unwrap_or(StopEffect::Off) {
                StopEffect::Off => {
                    s.slots[i].device.power = Power::Off;
                    s.slots[i].boot_marker = None;
                    s.slots[i].front = None;
                }
                StopEffect::Ignored => {}
                StopEffect::Leaves(power) => s.slots[i].device.power = power,
                StopEffect::Vanishes => {
                    s.slots.remove(i);
                }
            }
            Ok(())
        }))
    }

    fn list_within(&self, budget: Duration) -> DeviceFuture<Vec<VirtualDevice>> {
        self.state().budgets.push((Operation::List, budget));
        self.list()
    }

    fn shutdown_within(&self, id: &DeviceId, budget: Duration, lock: StopLock) -> DeviceFuture<()> {
        self.state().budgets.push((Operation::Stop, budget));
        // Gardé jusqu'à la fin de la commande, comme l'entrée standard d'un outil réel.
        let result = self.shutdown(id);
        drop(lock);
        result
    }
}
