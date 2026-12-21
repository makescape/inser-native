//! Adaptateur du simulateur iOS (US26), par `simctl` seulement, sur macOS.
//!
//! Lister (`list devices --json`), démarrer (`boot`), lister les applications de
//! l'utilisateur déjà présentes (`listapps`), ouvrir (`launch`), capturer
//! (`io … screenshot --type=bmp` dans un fichier temporaire aussitôt effacé) et arrêter
//! (`shutdown`, seulement pour « Éteindre » : délai borné par le temps restant de l'opération,
//! entrée standard = duplicata du verrou de l'appareil). Jamais `install`, `erase`, `uninstall`
//! ni `delete`. Les appareils physiques
//! n'apparaissent pas dans `simctl`. La marque de démarrage est `lastBootedAt`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::raster::decode_bmp;
use super::tools::{excerpt, first_present, Limits, ToolOutput, ToolRunner};
use super::{AppId, AppInfo, DeviceAdapter, DeviceError, DeviceFuture, DeviceId, DeviceKind, Operation, Platform, Power, StopLock, ToolState, ToolStatus, VirtualDevice};
use crate::backend::window_capture::CapturedFrame;
use crate::i18n::tr;

const TOOL: &str = "simctl";
const LIST: Limits = Limits::new(30, 4 * 1024 * 1024);
const SHORT: Limits = Limits::new(60, 64 * 1024);
const BOOT: Limits = Limits::new(120, 64 * 1024);
const APPS: Limits = Limits::new(30, 8 * 1024 * 1024);
/// Plus gros fichier de capture relu.
const MAX_SHOT: u64 = 80 * 1024 * 1024;

static SHOT: AtomicU64 = AtomicU64::new(0);

/// Un UDID de simulateur : hexadécimal et tirets, jamais une option.
pub fn valid_udid(id: &DeviceId) -> bool {
    let s = id.as_str();
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-') && !s.starts_with('-')
}

/// Les simulateurs iOS de `simctl list devices --json`.
pub fn parse_devices(json: &[u8]) -> Result<Vec<VirtualDevice>, DeviceError> {
    let root: Value = serde_json::from_slice(json).map_err(|_| DeviceError::Uncertain)?;
    let runtimes = root.get("devices").and_then(Value::as_object).ok_or(DeviceError::Uncertain)?;
    let mut out = Vec::new();
    for (runtime, devices) in runtimes {
        let Some(version) = runtime.rsplit_once(".iOS-").map(|(_, v)| v.replace('-', ".")) else { continue };
        for device in devices.as_array().into_iter().flatten() {
            let field = |k: &str| device.get(k).and_then(Value::as_str);
            let (Some(udid), Some(name)) = (field("udid"), field("name")) else { continue };
            if device.get("isAvailable").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            let id = DeviceId::new(udid);
            if !valid_udid(&id) {
                continue;
            }
            let power = match field("state") {
                Some("Shutdown") => Power::Off,
                Some("Booted") => Power::Running,
                Some("Booting") => Power::Booting,
                _ => Power::Unknown,
            };
            let boot_marker = field("lastBootedAt").filter(|_| matches!(power, Power::Running | Power::Booting)).map(str::to_owned);
            out.push(VirtualDevice { platform: Platform::Ios, id, name: name.into(), kind: DeviceKind::Simulator, os_version: version.clone(), power, boot_marker });
        }
    }
    out.sort_by(|a, b| (&a.name, &a.os_version, &a.id).cmp(&(&b.name, &b.os_version, &b.id)));
    Ok(out)
}

fn unquote(value: &str) -> String {
    let v = unquoted(value);
    if v.contains('\\') { unescape(v) } else { v.to_owned() }
}

/// Le texte entre guillemets, échappements gardés.
fn unquoted(value: &str) -> &str {
    let v = value.trim().trim_end_matches(';').trim();
    v.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(v)
}

/// Les échappements d'une chaîne de liste de propriétés texte : `\Uxxxx` (unité UTF-16, une
/// paire de substitution forme un seul caractère, une moitié seule devient U+FFFD), `\ddd`
/// (octal, jusqu'à trois chiffres), `\n`, `\t`, `\r`, et tout autre caractère échappé tel quel
/// (`\"`, `\\`). `simctl listapps` écrit ainsi les noms accentués : `RC T\U00e9moin`.
fn unescape(inner: &str) -> String {
    let mut out = String::with_capacity(inner.len());
    let mut units: Vec<u16> = Vec::new();
    let mut chars = inner.chars().peekable();
    let flush = |units: &mut Vec<u16>, out: &mut String| {
        out.extend(char::decode_utf16(units.drain(..)).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)));
    };
    while let Some(c) = chars.next() {
        if c != '\\' {
            flush(&mut units, &mut out);
            out.push(c);
            continue;
        }
        match chars.next() {
            Some(u @ ('U' | 'u')) => {
                let hex: String = std::iter::from_fn(|| chars.next_if(char::is_ascii_hexdigit)).take(4).collect();
                match u16::from_str_radix(&hex, 16) {
                    Ok(unit) if hex.len() == 4 => units.push(unit),
                    // Échappement incomplet : gardé tel quel, visible.
                    _ => {
                        flush(&mut units, &mut out);
                        out.push('\\');
                        out.push(u);
                        out.push_str(&hex);
                    }
                }
            }
            Some(d @ '0'..='7') => {
                flush(&mut units, &mut out);
                let mut code = d.to_digit(8).unwrap_or(0);
                for _ in 0..2 {
                    match chars.peek().and_then(|c| c.to_digit(8)) {
                        Some(n) => {
                            code = code * 8 + n;
                            chars.next();
                        }
                        None => break,
                    }
                }
                out.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
            }
            other => {
                flush(&mut units, &mut out);
                match other {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some(c) => out.push(c),
                    None => out.push('\\'),
                }
            }
        }
    }
    flush(&mut units, &mut out);
    out
}

/// Accolades ouvrantes moins fermantes hors des chaînes.
fn depth_change(line: &str) -> i32 {
    let (mut quoted, mut escaped, mut delta) = (false, false, 0);
    for c in line.chars() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '{' if !quoted => delta += 1,
            '}' if !quoted => delta -= 1,
            _ => {}
        }
    }
    delta
}

/// Les applications de l'utilisateur (`ApplicationType = User`) dans la sortie de
/// `simctl listapps` (liste de propriétés au format texte).
pub fn parse_listapps(text: &str) -> Vec<AppInfo> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut current: Option<(String, std::collections::HashMap<String, String>)> = None;
    for line in text.lines() {
        let before = depth;
        depth += depth_change(line);
        match (before, depth) {
            (1, 2) => {
                if let Some((key, _)) = line.split_once('=') {
                    // Un identifiant n'a pas d'échappement : gardé tel quel, il est refusé ensuite.
                    current = Some((unquoted(key).to_owned(), Default::default()));
                }
            }
            (2, 2) => {
                if let (Some((_, fields)), Some((k, v))) = (current.as_mut(), line.split_once('=')) {
                    let k = unquote(k);
                    let v = if k == "CFBundleIdentifier" { unquoted(v).to_owned() } else { unquote(v) };
                    fields.insert(k, v);
                }
            }
            (2, 1) => {
                if let Some((id, fields)) = current.take() {
                    let app = AppId::new(fields.get("CFBundleIdentifier").cloned().unwrap_or(id));
                    if fields.get("ApplicationType").map(String::as_str) == Some("User") && app.is_valid() {
                        let name = fields.get("CFBundleDisplayName").or_else(|| fields.get("CFBundleName")).cloned().unwrap_or_else(|| app.as_str().into());
                        out.push(AppInfo { id: app, name, version: fields.get("CFBundleShortVersionString").cloned() });
                    }
                }
            }
            _ => {}
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.as_str().cmp(b.id.as_str())));
    out
}

/// L'adaptateur du simulateur iOS.
pub struct SimctlAdapter {
    runner: Arc<dyn ToolRunner>,
    candidates: Vec<PathBuf>,
    scratch: PathBuf,
    supported: bool,
}

impl SimctlAdapter {
    /// `candidates` : chemins possibles de `simctl` ([`super::tools::simctl_candidates`]) ;
    /// `scratch` : dossier privé des captures temporaires.
    pub fn new(runner: Arc<dyn ToolRunner>, candidates: Vec<PathBuf>, scratch: PathBuf) -> Self {
        Self { runner, candidates, scratch, supported: cfg!(target_os = "macos") }
    }

    /// Force la prise en charge (tests sur doublure seulement).
    pub fn supported(mut self, supported: bool) -> Self {
        self.supported = supported;
        self
    }

    fn simctl(&self) -> Result<PathBuf, DeviceError> {
        if !self.supported {
            return Err(DeviceError::Unsupported(Platform::Ios));
        }
        first_present(self.runner.as_ref(), &self.candidates).ok_or(DeviceError::ToolMissing { platform: Platform::Ios, tool: TOOL.into() })
    }

    fn call(&self, args: Vec<String>, limits: Limits) -> DeviceFuture<ToolOutput> {
        self.call_with(args, limits, None)
    }

    /// [`call`](Self::call), entrée standard `stdin` si elle est donnée.
    fn call_with(&self, args: Vec<String>, limits: Limits, stdin: Option<std::fs::File>) -> DeviceFuture<ToolOutput> {
        let program = match self.simctl() {
            Ok(p) => p,
            Err(e) => return Box::pin(std::future::ready(Err(e))),
        };
        let run = match stdin {
            Some(stdin) => self.runner.run_holding(&program, &args, limits, stdin),
            None => self.runner.run(&program, &args, limits),
        };
        Box::pin(async move {
            let output = run.await.map_err(|f| f.into_error(Platform::Ios, TOOL))?;
            if output.success() { Ok(output) } else { Err(DeviceError::Failed(excerpt(&output.stderr))) }
        })
    }

    fn checked(id: &DeviceId) -> Result<String, DeviceError> {
        if valid_udid(id) { Ok(id.as_str().to_owned()) } else { Err(DeviceError::NotFound) }
    }
}

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn fail<T: Send + 'static>(error: DeviceError) -> DeviceFuture<T> {
    Box::pin(std::future::ready(Err(error)))
}

fn read_shot(path: &Path) -> Result<Vec<u8>, DeviceError> {
    let meta = std::fs::metadata(path).map_err(|_| DeviceError::Capture(crate::backend::window_capture::CaptureError::TargetGone))?;
    if meta.len() > MAX_SHOT {
        return Err(DeviceError::Capture(crate::backend::window_capture::CaptureError::InvalidFrame));
    }
    std::fs::read(path).map_err(|e| DeviceError::Failed(excerpt(&e.to_string())))
}

impl DeviceAdapter for SimctlAdapter {
    fn platform(&self) -> Platform {
        Platform::Ios
    }

    fn tools(&self) -> Vec<ToolStatus> {
        let state = match self.simctl() {
            Ok(_) => ToolState::Available,
            Err(DeviceError::Unsupported(_)) => ToolState::Unsupported,
            Err(_) => ToolState::Missing,
        };
        vec![ToolStatus { platform: Platform::Ios, tool: TOOL.into(), state, purpose: tr("list, start, open and capture", "lister, démarrer, ouvrir et capturer") }]
    }

    fn missing_for(&self, _operation: Operation) -> Option<DeviceError> {
        self.simctl().err()
    }

    fn list(&self) -> DeviceFuture<Vec<VirtualDevice>> {
        let call = self.call(args(&["list", "devices", "--json"]), LIST);
        Box::pin(async move { parse_devices(&call.await?.stdout) })
    }

    fn list_within(&self, budget: Duration) -> DeviceFuture<Vec<VirtualDevice>> {
        let limits = match LIST.until(Some(Instant::now() + budget)) {
            Ok(limits) => limits,
            Err(e) => return fail(e),
        };
        let call = self.call(args(&["list", "devices", "--json"]), limits);
        Box::pin(async move { parse_devices(&call.await?.stdout) })
    }

    fn boot(&self, device: &DeviceId) -> DeviceFuture<()> {
        match Self::checked(device) {
            Ok(udid) => {
                let call = self.call(vec!["boot".into(), udid], BOOT);
                Box::pin(async move { call.await.map(drop) })
            }
            Err(e) => fail(e),
        }
    }

    fn apps(&self, device: &DeviceId) -> DeviceFuture<Vec<AppInfo>> {
        match Self::checked(device) {
            Ok(udid) => {
                let call = self.call(vec!["listapps".into(), udid], APPS);
                Box::pin(async move { Ok(parse_listapps(&String::from_utf8_lossy(&call.await?.stdout))) })
            }
            Err(e) => fail(e),
        }
    }

    fn app_info(&self, device: &DeviceId, app: &AppId) -> DeviceFuture<Option<AppInfo>> {
        if !app.is_valid() {
            return fail(DeviceError::InvalidApp);
        }
        let (apps, app) = (self.apps(device), app.clone());
        Box::pin(async move { Ok(apps.await?.into_iter().find(|a| a.id == app)) })
    }

    fn launch(&self, device: &DeviceId, app: &AppId) -> DeviceFuture<()> {
        if !app.is_valid() {
            return fail(DeviceError::InvalidApp);
        }
        match Self::checked(device) {
            Ok(udid) => {
                let call = self.call(vec!["launch".into(), udid, app.as_str().into()], SHORT);
                Box::pin(async move { call.await.map(drop) })
            }
            Err(e) => fail(e),
        }
    }

    fn screenshot(&self, device: &DeviceId) -> DeviceFuture<CapturedFrame> {
        let udid = match Self::checked(device) {
            Ok(u) => u,
            Err(e) => return fail(e),
        };
        if let Err(e) = std::fs::create_dir_all(&self.scratch) {
            return fail(DeviceError::Failed(excerpt(&e.to_string())));
        }
        let path = self.scratch.join(format!("inser-device-{}-{}.bmp", std::process::id(), SHOT.fetch_add(1, Ordering::Relaxed)));
        let call = self.call(vec!["io".into(), udid, "screenshot".into(), "--type=bmp".into(), path.to_string_lossy().into_owned()], SHORT);
        Box::pin(async move {
            let result = call.await;
            // L'original est effacé dans tous les cas, même après un échec.
            let bytes = result.and_then(|_| read_shot(&path));
            let _ = std::fs::remove_file(&path);
            decode_bmp(&bytes?).map_err(DeviceError::Capture)
        })
    }

    fn shutdown(&self, device: &DeviceId) -> DeviceFuture<()> {
        match Self::checked(device) {
            Ok(udid) => {
                let call = self.call(vec!["shutdown".into(), udid], SHORT);
                Box::pin(async move { call.await.map(drop) })
            }
            Err(e) => fail(e),
        }
    }

    fn shutdown_within(&self, device: &DeviceId, budget: Duration, lock: StopLock) -> DeviceFuture<()> {
        let limits = match SHORT.until(Some(Instant::now() + budget)) {
            Ok(limits) => limits,
            Err(e) => return fail(e),
        };
        match Self::checked(device) {
            Ok(udid) => {
                // L'outil tient le verrou de l'appareil par son entrée standard tant qu'il vit.
                let call = self.call_with(vec!["shutdown".into(), udid], limits, Some(lock.into_file()));
                Box::pin(async move { call.await.map(drop) })
            }
            Err(e) => fail(e),
        }
    }
}
