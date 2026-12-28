//! Le micro par CoreAudio : le système rend déjà du 16 kHz mono, sans rééchantillonnage ici.
use std::ffi::{CString, c_char, c_void};
use std::ptr::{null, null_mut};

use block2::RcBlock;
use inser_voice::protocol::{Access, Failure, Microphone};
use inser_voice::silence::RATE;
use objc2::runtime::{AnyClass, Bool};
use objc2::msg_send;
use objc2_foundation::NSString;

type Status = i32;
type Ref = *const c_void;

#[repr(C)]
struct Format { rate: f64, id: u32, flags: u32, packet_bytes: u32, packet_frames: u32, frame_bytes: u32, channels: u32, bits: u32, reserved: u32 }
#[repr(C)]
struct Buffer { capacity: u32, data: *mut c_void, bytes: u32, user: *mut c_void, packets_capacity: u32, packets: *mut c_void, packets_count: u32 }
#[repr(C)]
struct Address { selector: u32, scope: u32, element: u32 }
type OnSound = extern "C" fn(*mut c_void, *mut c_void, *mut Buffer, *const c_void, u32, *const c_void);

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewInput(format: *const Format, on_sound: OnSound, user: *mut c_void, run_loop: Ref, mode: Ref, flags: u32, queue: *mut *mut c_void) -> Status;
    fn AudioQueueAllocateBuffer(queue: *mut c_void, bytes: u32, buffer: *mut *mut Buffer) -> Status;
    fn AudioQueueEnqueueBuffer(queue: *mut c_void, buffer: *mut Buffer, count: u32, packets: *const c_void) -> Status;
    fn AudioQueueSetProperty(queue: *mut c_void, property: u32, data: *const c_void, bytes: u32) -> Status;
    fn AudioQueueStart(queue: *mut c_void, at: *const c_void) -> Status;
    fn AudioQueueStop(queue: *mut c_void, now: u8) -> Status;
    fn AudioQueueDispose(queue: *mut c_void, now: u8) -> Status;
}
#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectGetPropertyDataSize(object: u32, address: *const Address, q: u32, qd: *const c_void, bytes: *mut u32) -> Status;
    fn AudioObjectGetPropertyData(object: u32, address: *const Address, q: u32, qd: *const c_void, bytes: *mut u32, data: *mut c_void) -> Status;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
    fn CFStringGetCString(text: Ref, buffer: *mut c_char, bytes: isize, encoding: u32) -> u8;
    fn CFRelease(object: Ref);
}
#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

const UTF8: u32 = 0x0800_0100;
const SYSTEM: u32 = 1;
const fn code(c: &[u8; 4]) -> u32 { u32::from_be_bytes(*c) }
const GLOBAL: u32 = code(b"glob");
const INPUT: u32 = code(b"inpt");

fn capture_device() -> Option<&'static AnyClass> { AnyClass::get(c"AVCaptureDevice") }

/// Ce que macOS a déjà décidé pour ce programme. Ne demande rien.
pub fn access() -> Access {
    #[cfg(debug_assertions)]
    if recording().is_some() { return Access::Granted }
    let Some(class) = capture_device() else { return Access::Blocked };
    // SAFETY: méthode de classe d'AVFoundation ; « soun » est AVMediaTypeAudio.
    let status: isize = unsafe { msg_send![class, authorizationStatusForMediaType: &*NSString::from_str("soun")] };
    match status { 3 => Access::Granted, 0 => Access::Unknown, _ => Access::Blocked }
}

/// Affiche la demande de macOS. La réponse arrive sur un fil quelconque.
pub fn request(answer: impl Fn(bool) + Send + 'static) {
    let Some(class) = capture_device() else { return answer(false) };
    let done = RcBlock::new(move |granted: Bool| answer(granted.as_bool()));
    // SAFETY: le bloc est copié par AVFoundation, qui l'appelle une fois.
    unsafe { let _: () = msg_send![class, requestAccessForMediaType: &*NSString::from_str("soun"), completionHandler: &*done]; }
}

fn read<T: Copy>(object: u32, selector: u32, scope: u32, empty: T) -> Option<T> {
    let (address, mut bytes, mut value) = (Address { selector, scope, element: 0 }, size_of::<T>() as u32, empty);
    // SAFETY: `value` fait la taille annoncée.
    let status = unsafe { AudioObjectGetPropertyData(object, &address, 0, null(), &mut bytes, (&raw mut value).cast()) };
    (status == 0 && bytes as usize == size_of::<T>()).then_some(value)
}

fn read_text(object: u32, selector: u32) -> Option<String> {
    let text: Ref = read(object, selector, GLOBAL, null())?;
    if text.is_null() { return None }
    let mut buffer = [0u8; 512];
    // SAFETY: CoreAudio cède la chaîne ; elle est lue puis rendue.
    let ok = unsafe {
        let ok = CFStringGetCString(text, buffer.as_mut_ptr().cast(), buffer.len() as isize, UTF8);
        CFRelease(text);
        ok
    };
    let end = buffer.iter().position(|b| *b == 0)?;
    (ok != 0).then(|| String::from_utf8_lossy(&buffer[..end]).into_owned())
}

/// Les micros branchés, celui du système marqué. N'en ouvre aucun.
pub fn list() -> Vec<Microphone> {
    let all = Address { selector: code(b"dev#"), scope: GLOBAL, element: 0 };
    let mut bytes = 0;
    // SAFETY: lecture d'une taille puis d'un tableau de cette taille.
    if unsafe { AudioObjectGetPropertyDataSize(SYSTEM, &all, 0, null(), &mut bytes) } != 0 { return Vec::new() }
    let mut ids = vec![0u32; bytes as usize / 4];
    if unsafe { AudioObjectGetPropertyData(SYSTEM, &all, 0, null(), &mut bytes, ids.as_mut_ptr().cast()) } != 0 { return Vec::new() }
    ids.truncate(bytes as usize / 4);
    let default: Option<u32> = read(SYSTEM, code(b"dIn "), GLOBAL, 0);
    ids.into_iter().filter_map(|device| {
        let streams = Address { selector: code(b"stm#"), scope: INPUT, element: 0 };
        let mut bytes = 0;
        let input = unsafe { AudioObjectGetPropertyDataSize(device, &streams, 0, null(), &mut bytes) } == 0 && bytes > 0;
        if !input || read(device, code(b"hidn"), GLOBAL, 0u32) == Some(1) { return None }
        Some(Microphone { id: read_text(device, code(b"uid "))?, name: read_text(device, code(b"lnam"))?, default: default == Some(device) })
    }).collect()
}

type Listener = Box<dyn Fn(Vec<f32>) + Send>;

/// En développement seulement : un fichier (f32, 16 kHz, mono) à la place du micro, pour essayer
/// toute la dictée sans en ouvrir un.
#[cfg(debug_assertions)]
fn recording() -> Option<std::path::PathBuf> { std::env::var_os("INSER_VOICE_FILE").map(Into::into) }

#[cfg(debug_assertions)]
fn play(file: &std::path::Path, listener: Listener) -> Result<Capture, (Failure, String)> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let bytes = std::fs::read(file).map_err(|e| (Failure::MicrophoneFailed, e.to_string()))?;
    let pcm: Vec<f32> = bytes.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    let open = std::sync::Arc::new(AtomicBool::new(true));
    let playing = open.clone();
    std::thread::spawn(move || {
        let silence = vec![0.; RATE / 20];
        let mut pieces = pcm.chunks(RATE / 20);
        while playing.load(Ordering::Relaxed) {
            listener(pieces.next().unwrap_or(&silence).to_vec());
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });
    Ok(Capture { queue: null_mut(), listener: null_mut(), playing: Some(open) })
}

/// Un micro ouvert. Le lâcher le ferme.
pub struct Capture {
    queue: *mut c_void,
    listener: *mut Listener,
    #[cfg(debug_assertions)]
    playing: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

extern "C" fn on_sound(user: *mut c_void, queue: *mut c_void, buffer: *mut Buffer, _: *const c_void, _: u32, _: *const c_void) {
    // SAFETY: `user` est l'écouteur, libéré après la fermeture synchrone de la file ; le tampon
    // est à nous jusqu'à ce qu'on le remette dans la file.
    unsafe {
        let (data, count) = ((*buffer).data.cast::<f32>(), (*buffer).bytes as usize / 4);
        if count > 0 { (*user.cast::<Listener>())(std::slice::from_raw_parts(data, count).to_vec()) }
        AudioQueueEnqueueBuffer(queue, buffer, 0, null());
    }
}

impl Capture {
    /// `device` absent ou débranché : le micro du système.
    pub fn open(device: Option<&str>, listener: impl Fn(Vec<f32>) + Send + 'static) -> Result<Self, (Failure, String)> {
        #[cfg(debug_assertions)]
        if let Some(file) = recording() { return play(&file, Box::new(listener)) }
        let microphones = list();
        if microphones.is_empty() { return Err((Failure::MicrophoneMissing, String::new())) }
        let format = Format { rate: RATE as f64, id: code(b"lpcm"), flags: 1 | 8, packet_bytes: 4, packet_frames: 1, frame_bytes: 4, channels: 1, bits: 32, reserved: 0 };
        let failed = |step: &str, status: Status| (Failure::MicrophoneFailed, format!("{step} {status}"));
        let mut capture = Capture {
            queue: null_mut(),
            listener: Box::into_raw(Box::new(Box::new(listener) as Listener)),
            #[cfg(debug_assertions)]
            playing: None,
        };
        // SAFETY: la file appelle `on_sound` sur son propre fil, avec l'écouteur que `capture` garde.
        unsafe {
            let status = AudioQueueNewInput(&format, on_sound, capture.listener.cast(), null(), null(), 0, &mut capture.queue);
            if status != 0 { return Err(failed("AudioQueueNewInput", status)) }
            if let Some(chosen) = device.filter(|d| microphones.iter().any(|m| m.id == *d)).and_then(|d| CString::new(d).ok()) {
                let id = CFStringCreateWithCString(null(), chosen.as_ptr(), UTF8);
                if !id.is_null() {
                    let status = AudioQueueSetProperty(capture.queue, code(b"aqcd"), (&raw const id).cast(), size_of::<Ref>() as u32);
                    CFRelease(id);
                    if status != 0 { return Err(failed("AudioQueueSetProperty", status)) }
                }
            }
            for _ in 0..4 {
                let mut buffer = null_mut();
                let status = AudioQueueAllocateBuffer(capture.queue, (RATE / 20 * 4) as u32, &mut buffer);
                if status != 0 { return Err(failed("AudioQueueAllocateBuffer", status)) }
                AudioQueueEnqueueBuffer(capture.queue, buffer, 0, null());
            }
            let status = AudioQueueStart(capture.queue, null());
            if status != 0 { return Err(failed("AudioQueueStart", status)) }
        }
        Ok(capture)
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        if let Some(playing) = &self.playing { return playing.store(false, std::sync::atomic::Ordering::Relaxed) }
        // SAFETY: l'arrêt synchrone rend la main une fois le dernier appel de `on_sound` terminé.
        unsafe {
            if !self.queue.is_null() {
                AudioQueueStop(self.queue, 1);
                AudioQueueDispose(self.queue, 1);
            }
            drop(Box::from_raw(self.listener));
        }
    }
}
