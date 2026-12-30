//! Le haut-parleur, par CoreAudio : le son y entre au fil de l'eau, et sa vitesse change en route
//! sans changer la voix.
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

type Status = i32;

#[repr(C)]
struct Format { rate: f64, id: u32, flags: u32, packet_bytes: u32, packet_frames: u32, frame_bytes: u32, channels: u32, bits: u32, reserved: u32 }
#[repr(C)]
struct Buffer { capacity: u32, data: *mut c_void, bytes: u32, user: *mut c_void, packets_capacity: u32, packets: *mut c_void, packets_count: u32 }
type OnPlayed = extern "C" fn(*mut c_void, *mut c_void, *mut Buffer);

#[link(name = "AudioToolbox", kind = "framework")]
unsafe extern "C" {
    fn AudioQueueNewOutput(format: *const Format, on_played: OnPlayed, user: *mut c_void, run_loop: *const c_void, mode: *const c_void, flags: u32, queue: *mut *mut c_void) -> Status;
    fn AudioQueueAllocateBuffer(queue: *mut c_void, bytes: u32, buffer: *mut *mut Buffer) -> Status;
    fn AudioQueueFreeBuffer(queue: *mut c_void, buffer: *mut Buffer) -> Status;
    fn AudioQueueEnqueueBuffer(queue: *mut c_void, buffer: *mut Buffer, count: u32, packets: *const c_void) -> Status;
    fn AudioQueueSetProperty(queue: *mut c_void, property: u32, data: *const c_void, bytes: u32) -> Status;
    fn AudioQueueSetParameter(queue: *mut c_void, parameter: u32, value: f32) -> Status;
    fn AudioQueueStart(queue: *mut c_void, at: *const c_void) -> Status;
    fn AudioQueuePause(queue: *mut c_void) -> Status;
    fn AudioQueueStop(queue: *mut c_void, now: u8) -> Status;
    fn AudioQueueDispose(queue: *mut c_void, now: u8) -> Status;
}

const fn code(c: &[u8; 4]) -> u32 { u32::from_be_bytes(*c) }
const VOLUME: u32 = 1;
const PLAY_RATE: u32 = 2;
/// Un tampon : assez court pour savoir où l'on en est.
const STEP: f64 = 0.04;
/// Ce que CoreAudio tient d'avance quand il rend un tampon, mesuré sur son horloge à trois vitesses.
fn held(speed: f64) -> f64 { 0.043 + 0.06 * speed }

struct Played { frames: AtomicU64, last: Mutex<Instant> }

extern "C" fn on_played(user: *mut c_void, queue: *mut c_void, buffer: *mut Buffer) {
    // SAFETY: `user` vit plus longtemps que la file, détruite avant lui ; ce tampon a été joué.
    unsafe {
        let played = &*user.cast::<Played>();
        *played.last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        played.frames.fetch_add(u64::from((*buffer).bytes / 2), Ordering::Relaxed);
        AudioQueueFreeBuffer(queue, buffer);
    }
}

pub struct Player {
    queue: *mut c_void,
    played: Box<Played>,
    rate: u32,
    speed: f32,
    given: u64,
    running: bool,
    /// La fin du son est connue : rien d'autre ne viendra.
    pub complete: bool,
    /// Le dernier tampon est rendu ; il s'entend encore un instant.
    ended: Option<Instant>,
}

impl Player {
    pub fn open(rate: u32, speed: f32, mute: bool) -> Result<Self, String> {
        let format = Format { rate: f64::from(rate), id: code(b"lpcm"), flags: 4 | 8, packet_bytes: 2, packet_frames: 1, frame_bytes: 2, channels: 1, bits: 16, reserved: 0 };
        let mut player = Self {
            queue: null_mut(), played: Box::new(Played { frames: AtomicU64::new(0), last: Mutex::new(Instant::now()) }),
            rate, speed, given: 0, running: false, complete: false, ended: None,
        };
        // SAFETY: la file appelle `on_played` sur son fil, avec `played`, que `player` garde.
        unsafe {
            let user = (&raw const *player.played).cast_mut().cast();
            let status = AudioQueueNewOutput(&format, on_played, user, null(), null(), 0, &mut player.queue);
            if status != 0 { return Err(format!("AudioQueueNewOutput {status}")) }
            // Avant le départ seulement. Sans lui, la vitesse changerait la hauteur de la voix.
            let on = 1u32;
            AudioQueueSetProperty(player.queue, code(b"q_tp"), (&raw const on).cast(), 4);
            if mute { AudioQueueSetParameter(player.queue, VOLUME, 0.); }
        }
        player.set_speed(speed);
        Ok(player)
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed;
        // SAFETY: la file est à nous.
        unsafe { AudioQueueSetParameter(self.queue, PLAY_RATE, speed); }
    }

    pub fn push(&mut self, pcm: &[i16]) -> Result<(), String> {
        for part in pcm.chunks((f64::from(self.rate) * STEP) as usize) {
            let bytes = size_of_val(part) as u32;
            // SAFETY: le tampon fait `bytes` octets et appartient à la file.
            unsafe {
                let mut buffer = null_mut();
                let status = AudioQueueAllocateBuffer(self.queue, bytes, &mut buffer);
                if status != 0 { return Err(format!("AudioQueueAllocateBuffer {status}")) }
                std::ptr::copy_nonoverlapping(part.as_ptr(), (*buffer).data.cast::<i16>(), part.len());
                (*buffer).bytes = bytes;
                let status = AudioQueueEnqueueBuffer(self.queue, buffer, 0, null());
                if status != 0 { return Err(format!("AudioQueueEnqueueBuffer {status}")) }
            }
            self.given += part.len() as u64;
        }
        Ok(())
    }

    pub fn play(&mut self) -> Result<(), String> {
        if self.running { return Ok(()) }
        *self.played.last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        // SAFETY: la file est à nous.
        let status = unsafe { AudioQueueStart(self.queue, null()) };
        if status != 0 { return Err(format!("AudioQueueStart {status}")) }
        self.running = true;
        Ok(())
    }

    pub fn pause(&mut self) {
        // SAFETY: la file est à nous.
        if std::mem::take(&mut self.running) { unsafe { AudioQueuePause(self.queue); } }
    }

    fn seconds(&self, frames: u64) -> f64 { frames as f64 / f64::from(self.rate) }

    /// Le son reçu et pas encore joué, en secondes.
    pub fn ahead(&self) -> f64 { self.seconds(self.given - self.played.frames.load(Ordering::Relaxed).min(self.given)) }

    /// Où l'on en est du son, en secondes, quelle que soit la vitesse.
    pub fn at(&self) -> f64 {
        let frames = self.played.frames.load(Ordering::Relaxed);
        let since = if self.running { self.played.last.lock().unwrap_or_else(|e| e.into_inner()).elapsed().as_secs_f64() } else { 0. };
        let speed = f64::from(self.speed);
        (self.seconds(frames) + (since * speed).min(STEP) - held(speed)).clamp(0., self.seconds(self.given))
    }

    /// Tout est joué, dernier mot compris.
    pub fn over(&mut self) -> bool {
        if !self.complete || self.played.frames.load(Ordering::Relaxed) < self.given { return false }
        self.ended.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(350)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        if self.queue.is_null() { return }
        // SAFETY: l'arrêt synchrone rend la main une fois le dernier appel de `on_played` terminé.
        unsafe {
            AudioQueueStop(self.queue, 1);
            AudioQueueDispose(self.queue, 1);
        }
    }
}
