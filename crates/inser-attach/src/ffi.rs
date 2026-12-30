//! L'interface C. Sa description, avec ses règles, est `include/inser_attach.h`.
//!
//! - Seuls des entiers et des octets traversent : aucun pointeur vers un objet d'ici. Un identifiant
//!   inconnu ou fermé rend une erreur.
//! - Aucune panique ne traverse. Pendant une écriture, elle vaut « peut-être partie ».
//! - La graine et le code ne figurent dans aucune erreur, et rien n'est journalisé.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;
use zeroize::Zeroizing;

use crate::device::{self, prepare, read_code, view, Device, Outcome, Proof, ReadAsk, WriteAsk, MALFORMED};
use crate::harness::attachment::link::code::Endpoint;
use crate::harness::attachment::link::keys::SEED;
use crate::harness::attachment::link::line::{Cancel, Why};
use crate::harness::attachment::link::random;
use crate::harness::attachment::pairing::Gesture;
use crate::harness::attachment::Target;

/// À augmenter dès qu'une fonction, un champ ou un sens change.
const VERSION: u32 = 1;

/// Des octets rendus à l'appelant, à libérer par `inser_attach_free`. Vides : `data` est nul.
#[repr(C)]
pub struct InserBytes {
    data: *mut u8,
    len: usize,
}

#[repr(C)]
pub struct InserPrepared {
    proof: InserBytes,
    ask: InserBytes,
}

/// Reçoit un signe du suivi. Les octets ne valent que pendant l'appel.
pub type InserSignal = extern "C" fn(context: u64, json: *const u8, len: usize);

impl InserBytes {
    const NONE: Self = Self { data: std::ptr::null_mut(), len: 0 };

    fn of(bytes: Vec<u8>) -> Self {
        if bytes.is_empty() {
            return Self::NONE;
        }
        let bytes = bytes.into_boxed_slice();
        let len = bytes.len();
        Self { data: Box::into_raw(bytes).cast(), len }
    }

    fn json(value: &impl Serialize) -> Self {
        Self::of(serde_json::to_vec(value).unwrap_or_default())
    }
}

/// # Safety
/// `data` désigne `len` octets lisibles pendant l'appel, ou `len` vaut 0.
unsafe fn given<'a>(data: *const u8, len: usize) -> &'a [u8] {
    // Au-delà, `from_raw_parts` n'a pas de sens : traité comme vide, donc refusé.
    if data.is_null() || len > isize::MAX as usize {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(data, len) }
}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ce que l'application a ouvert ici, désigné par un entier jamais réutilisé.
struct Open<T>(LazyLock<Mutex<HashMap<u64, T>>>);

static NEXT: AtomicU64 = AtomicU64::new(1);

impl<T: Clone> Open<T> {
    const fn new() -> Self {
        Self(LazyLock::new(Mutex::default))
    }

    fn add(&self, value: T) -> u64 {
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        guard(&self.0).insert(id, value);
        id
    }

    fn get(&self, id: u64) -> Option<T> {
        guard(&self.0).get(&id).cloned()
    }

    fn take(&self, id: u64) -> Option<T> {
        guard(&self.0).remove(&id)
    }
}

/// Un appel à venir ou en cours. Il ne sert qu'une fois.
#[derive(Clone, Default)]
struct Call {
    cancel: Cancel,
    used: Arc<AtomicBool>,
}

struct Watching {
    cancel: Cancel,
    /// Tenu pendant chaque remise : `stop` l'attend, sauf depuis la remise elle-même.
    telling: Mutex<()>,
    thread: OnceLock<ThreadId>,
}

static DEVICES: Open<Arc<Device>> = Open::new();
static CALLS: Open<Call> = Open::new();
static WATCHES: Open<Arc<Watching>> = Open::new();

/// Exécute `work` sans laisser passer une panique, qui vaut alors `otherwise`.
fn safely<T>(otherwise: T, work: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or(otherwise)
}

/// Un échange : l'appareil, l'appel qui peut l'annuler, et son délai entier.
fn exchange(device: u64, call: u64, deadline_ms: u32, work: impl FnOnce(&Device, Instant, &Cancel) -> Outcome) -> InserBytes {
    let until = Instant::now() + Duration::from_millis(u64::from(deadline_ms));
    let fresh = CALLS.get(call).filter(|c| !c.used.swap(true, Ordering::SeqCst));
    let Some(open) = fresh else { return InserBytes::json(&Outcome::Invalid { what: "call" }) };
    let outcome = match DEVICES.get(device) {
        Some(device) => safely(Outcome::MaybeSent { why: Why::Unreadable }, || work(&device, until, &open.cancel)),
        None => Outcome::Invalid { what: "device" },
    };
    // Une panique a pu laisser la ligne ouverte : au retour, plus rien ne part.
    open.cancel.cancel();
    CALLS.take(call);
    InserBytes::json(&outcome)
}

#[no_mangle]
pub extern "C" fn inser_attach_version() -> u32 {
    VERSION
}

/// # Safety
/// `bytes` vient de cette bibliothèque et n'a pas déjà été libéré.
#[no_mangle]
pub unsafe extern "C" fn inser_attach_free(bytes: InserBytes) {
    if !bytes.data.is_null() {
        let whole = std::ptr::slice_from_raw_parts_mut(bytes.data, bytes.len);
        // Le contenu peut être une graine ou un code : effacé avant d'être rendu au système.
        drop(Zeroizing::new(unsafe { Box::from_raw(whole) }.into_vec()));
    }
}

#[no_mangle]
pub extern "C" fn inser_attach_new_identity() -> InserBytes {
    safely(InserBytes::NONE, || {
        let mut seed = Zeroizing::new([0u8; SEED]);
        if random(&mut seed[..]) { InserBytes::of(seed.to_vec()) } else { InserBytes::NONE }
    })
}

/// # Safety
/// Voir [`given`].
#[no_mangle]
pub unsafe extern "C" fn inser_attach_open(seed: *const u8, len: usize) -> u64 {
    let seed = unsafe { given(seed, len) };
    safely(0, || {
        let Ok(seed) = <[u8; SEED]>::try_from(seed).map(Zeroizing::new) else { return 0 };
        Device::open(&seed).map_or(0, |d| DEVICES.add(Arc::new(d)))
    })
}

#[no_mangle]
pub extern "C" fn inser_attach_close(device: u64) -> bool {
    DEVICES.take(device).is_some()
}

#[no_mangle]
pub extern "C" fn inser_attach_device_id(device: u64) -> InserBytes {
    DEVICES.get(device).map_or(InserBytes::NONE, |d| InserBytes::of(d.id().as_bytes().to_vec()))
}

/// # Safety
/// Voir [`given`].
#[no_mangle]
pub unsafe extern "C" fn inser_attach_read_code(code: *const u8, len: usize) -> InserBytes {
    let code = unsafe { given(code, len) };
    safely(InserBytes::NONE, || match read_code(std::str::from_utf8(code).unwrap_or_default()) {
        Ok(read) => InserBytes::json(&json!({ "code": view(&read) })),
        Err(bad) => InserBytes::json(&json!({ "error": bad })),
    })
}

/// # Safety
/// Voir [`given`].
#[no_mangle]
pub unsafe extern "C" fn inser_attach_seal_code(code: *const u8, len: usize) -> InserBytes {
    let code = unsafe { given(code, len) };
    safely(InserBytes::NONE, || {
        let text = std::str::from_utf8(code).unwrap_or_default();
        if read_code(text).is_err() {
            return InserBytes::NONE;
        }
        InserBytes::of(text.chars().filter(|c| !c.is_whitespace()).collect::<String>().into_bytes())
    })
}

#[no_mangle]
pub extern "C" fn inser_attach_call_new() -> u64 {
    CALLS.add(Call::default())
}

#[no_mangle]
pub extern "C" fn inser_attach_call_cancel(call: u64) -> bool {
    CALLS.get(call).is_some_and(|c| {
        c.cancel.cancel();
        true
    })
}

#[no_mangle]
pub extern "C" fn inser_attach_call_drop(call: u64) -> bool {
    // Un appel en cours se termine et se retire lui-même.
    CALLS.get(call).is_some_and(|c| !c.used.load(Ordering::SeqCst)) && CALLS.take(call).is_some()
}

/// # Safety
/// Voir [`given`].
#[no_mangle]
pub unsafe extern "C" fn inser_attach_pair(device: u64, call: u64, code: *const u8, len: usize, receipt: bool, deadline_ms: u32) -> InserBytes {
    let code = unsafe { given(code, len) };
    exchange(device, call, deadline_ms, |device, until, cancel| {
        let Ok(code) = read_code(std::str::from_utf8(code).unwrap_or_default()) else { return Outcome::Invalid { what: "code" } };
        device.pair(&code, if receipt { Gesture::Receipt } else { Gesture::Claim }, until, cancel)
    })
}

/// # Safety
/// Voir [`given`].
#[no_mangle]
pub unsafe extern "C" fn inser_attach_read(device: u64, call: u64, ask: *const u8, len: usize, deadline_ms: u32) -> InserBytes {
    let ask = unsafe { given(ask, len) };
    exchange(device, call, deadline_ms, |device, until, cancel| match serde_json::from_slice::<ReadAsk>(ask) {
        Ok(ask) => device.read(ask, until, cancel),
        Err(_) => MALFORMED,
    })
}

/// # Safety
/// Voir [`given`].
#[no_mangle]
pub unsafe extern "C" fn inser_attach_prepare(ask: *const u8, len: usize) -> InserPrepared {
    let ask = unsafe { given(ask, len) };
    safely(InserPrepared { proof: InserBytes::NONE, ask: InserBytes::NONE }, || {
        match serde_json::from_slice::<WriteAsk>(ask).ok().and_then(prepare) {
            Some(device::Prepared { proof, ask }) => InserPrepared { proof: InserBytes::json(&proof), ask: InserBytes::of(ask) },
            None => InserPrepared { proof: InserBytes::NONE, ask: InserBytes::NONE },
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct To {
    endpoint: Endpoint,
}

/// # Safety
/// Voir [`given`], pour chaque texte.
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn inser_attach_write(
    device: u64,
    call: u64,
    to: *const u8,
    to_len: usize,
    proof: *const u8,
    proof_len: usize,
    ask: *const u8,
    ask_len: usize,
    deadline_ms: u32,
) -> InserBytes {
    let (to, proof, ask) = unsafe { (given(to, to_len), given(proof, proof_len), given(ask, ask_len)) };
    exchange(device, call, deadline_ms, |device, until, cancel| {
        match (serde_json::from_slice::<To>(to), serde_json::from_slice::<Proof>(proof)) {
            (Ok(To { endpoint }), Ok(proof)) => device.write(&endpoint, &proof, ask, until, cancel),
            _ => MALFORMED,
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Aim {
    endpoint: Endpoint,
    target: Target,
}

/// # Safety
/// Voir [`given`], pour chaque texte.
#[no_mangle]
pub unsafe extern "C" fn inser_attach_receipt(
    device: u64,
    call: u64,
    to: *const u8,
    to_len: usize,
    proof: *const u8,
    proof_len: usize,
    deadline_ms: u32,
) -> InserBytes {
    let (to, proof) = unsafe { (given(to, to_len), given(proof, proof_len)) };
    exchange(device, call, deadline_ms, |device, until, cancel| {
        match (serde_json::from_slice::<Aim>(to), serde_json::from_slice::<Proof>(proof)) {
            (Ok(Aim { endpoint, target }), Ok(proof)) => device.receipt(&endpoint, target, &proof, until, cancel),
            _ => MALFORMED,
        }
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Follow {
    endpoint: Endpoint,
    host_id: String,
    #[serde(default)]
    name: Option<String>,
}

/// # Safety
/// Voir [`given`]. `signal` reste appelable jusqu'au retour de `inser_attach_watch_stop`.
#[no_mangle]
pub unsafe extern "C" fn inser_attach_watch(device: u64, to: *const u8, len: usize, signal: InserSignal, context: u64) -> u64 {
    let to = unsafe { given(to, len) };
    safely(0, || {
        let (Some(device), Ok(Follow { endpoint, host_id, name })) = (DEVICES.get(device), serde_json::from_slice(to)) else { return 0 };
        let watching = Arc::new(Watching { cancel: Cancel::default(), telling: Mutex::new(()), thread: OnceLock::new() });
        let id = WATCHES.add(watching.clone());
        let started = std::thread::Builder::new().name("inser-attach-watch".into()).spawn(move || {
            let _ = watching.thread.set(std::thread::current().id());
            safely((), || {
                device.watch(&endpoint, &host_id, name.as_deref(), &watching.cancel, |sign| {
                    let _one = guard(&watching.telling);
                    if watching.cancel.cancelled() {
                        return;
                    }
                    if let Ok(json) = serde_json::to_vec(sign) {
                        signal(context, json.as_ptr(), json.len());
                    }
                });
            });
            WATCHES.take(id);
        });
        if started.is_err() {
            WATCHES.take(id);
            return 0;
        }
        id
    })
}

#[no_mangle]
pub extern "C" fn inser_attach_watch_stop(watch: u64) -> bool {
    let Some(watching) = WATCHES.get(watch) else { return false };
    watching.cancel.cancel();
    // Depuis la remise elle-même, attendre serait s'attendre soi-même.
    if watching.thread.get() != Some(&std::thread::current().id()) {
        drop(guard(&watching.telling));
    }
    true
}
