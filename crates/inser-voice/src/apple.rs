//! L'écoute d'Apple, écrite en Swift (`apple/AppleSpeech.swift`) : elle n'existe qu'à partir de
//! macOS 26. Rien ne sort du Mac.
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use inser_voice::protocol::Failure;

type Answer = extern "C" fn(*mut c_void, i32, *const c_char);

unsafe extern "C" {
    fn inser_apple_languages(context: *mut c_void, answer: Answer);
    fn inser_apple_transcribe(samples: *const f32, count: isize, language: *const c_char, context: *mut c_void, answer: Answer) -> *mut c_void;
    fn inser_apple_release(work: *mut c_void, stop: bool);
}

/// Le code Swift s'appuie sur des bibliothèques absentes des vieux macOS : ne rien appeler avant.
fn offered() -> bool {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    let Some(class) = AnyClass::get(c"NSProcessInfo") else { return false };
    #[repr(C)]
    struct Version { major: isize, minor: isize, patch: isize }
    // SAFETY: la même disposition que NSOperatingSystemVersion, trois NSInteger.
    unsafe impl objc2::Encode for Version {
        const ENCODING: objc2::Encoding = objc2::Encoding::Struct("?", &[isize::ENCODING, isize::ENCODING, isize::ENCODING]);
    }
    // SAFETY: `processInfo` et `operatingSystemVersion`, sans argument.
    unsafe {
        let info: *mut AnyObject = msg_send![class, processInfo];
        let version: Version = msg_send![info, operatingSystemVersion];
        version.major >= 26
    }
}

const RESULT: i32 = 0;
const FETCHING: i32 = 4;

/// Rend l'expéditeur après sa dernière réponse : 4 en annonce une autre.
extern "C" fn answered(context: *mut c_void, kind: i32, text: *const c_char) {
    // SAFETY: `context` vient de `Box::into_raw` ci-dessous ; Swift répond une fois, après
    // d'éventuelles annonces, avec un texte valable le temps de l'appel.
    unsafe {
        let text = CStr::from_ptr(text).to_string_lossy().into_owned();
        let sender = context.cast::<Sender<(i32, String)>>();
        let _ = (*sender).send((kind, text));
        if kind != FETCHING { drop(Box::from_raw(sender)) }
    }
}

/// « fr-FR », « en-GB »… Vide : ce Mac n'a pas l'écoute d'Apple.
pub fn languages() -> Vec<String> {
    if !offered() { return Vec::new() }
    let (tx, rx) = channel::<(i32, String)>();
    // SAFETY: l'expéditeur vit jusqu'à la réponse, unique.
    unsafe { inser_apple_languages(Box::into_raw(Box::new(tx)).cast(), answered) };
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok((RESULT, all)) => all.split(',').filter(|l| !l.is_empty()).map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// Bloquant. `fetching` : Apple télécharge d'abord la langue.
pub fn transcribe(pcm: &[f32], language: &str, cancel: &AtomicBool, fetching: impl Fn()) -> Result<String, (Failure, String)> {
    if !offered() { return Err((Failure::AppleUnavailable, String::new())) }
    let language = CString::new(language).map_err(|_| (Failure::LanguageUnsupported, String::new()))?;
    let (tx, rx) = channel::<(i32, String)>();
    // SAFETY: Swift copie le son et la langue avant de rendre la main ; l'expéditeur vit jusqu'à la réponse.
    let work = unsafe { inser_apple_transcribe(pcm.as_ptr(), pcm.len() as isize, language.as_ptr(), Box::into_raw(Box::new(tx)).cast(), answered) };
    let done = loop {
        if cancel.load(Ordering::Relaxed) { break Err((Failure::Cancelled, String::new())) }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((RESULT, text)) => break Ok(text),
            Ok((1, language)) => break Err((Failure::LanguageUnsupported, language)),
            Ok((2, _)) => break Err((Failure::AppleUnavailable, String::new())),
            Ok((FETCHING, _)) => fetching(),
            Ok((_, why)) => break Err((Failure::TranscriptionFailed, why)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break Err((Failure::TranscriptionFailed, String::new())),
        }
    };
    // SAFETY: libéré une fois ; un travail abandonné répond encore à son expéditeur, puis le rend.
    unsafe { inser_apple_release(work, matches!(done, Err((Failure::Cancelled, _)))) };
    done
}
