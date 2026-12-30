//! La bibliothèque audio.cpp, ouverte à l'exécution : elle n'est pas livrée avec Inser, elle
//! arrive avec la première voix. Mêmes fonctions que T3 Code (`packages/audio-cpp`, MIT).
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr::{null, null_mut};

type Handle = *mut c_void;

#[repr(C)]
struct Backend { name: *const c_char, device: c_int, threads: c_int }

macro_rules! library {
    ($($field:ident: $symbol:literal fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        pub struct Library { registry: Handle, $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?),* }
        impl Library {
            /// `path` : un fichier dont l'empreinte a été vérifiée.
            pub fn open(path: &Path) -> Result<Self, String> {
                use std::os::unix::ffi::OsStrExt;
                let file = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
                // SAFETY: chaque symbole a la signature que T3 Code emploie pour la même version ;
                // son numéro est vérifié avant tout autre appel.
                unsafe {
                    let library = libc::dlopen(file.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                    if library.is_null() { return Err(text(libc::dlerror())) }
                    let mut open = Self { registry: null_mut(), $($field: {
                        let found = libc::dlsym(library, concat!($symbol, "\0").as_ptr().cast());
                        if found.is_null() { return Err(concat!($symbol, " absent").into()) }
                        std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(found)
                    }),* };
                    if (open.abi)() >> 16 != 0 { return Err("audio.cpp ABI".into()) }
                    let mut registry = null_mut();
                    open.check((open.registry_create)(null(), &mut registry), "registry")?;
                    open.registry = registry;
                    Ok(open)
                }
            }
        }
    };
}

library! {
    abi: "audiocpp_abi_version" fn() -> u32;
    last_error: "audiocpp_last_error" fn() -> *const c_char;
    status_string: "audiocpp_status_string" fn(c_int) -> *const c_char;
    registry_create: "audiocpp_registry_create" fn(*const c_char, *mut Handle) -> c_int;
    model_load: "audiocpp_model_load" fn(Handle, *const c_char, *const c_void, *const c_void, *mut Handle) -> c_int;
    model_free: "audiocpp_model_free" fn(Handle);
    model_supports: "audiocpp_model_supports" fn(Handle, *const c_char, *const c_char) -> c_int;
    language_count: "audiocpp_model_language_count" fn(Handle) -> usize;
    language: "audiocpp_model_language" fn(Handle, usize, *mut *const c_char) -> c_int;
    session_create: "audiocpp_session_create" fn(Handle, *const c_char, *const c_char, *const Backend, *const c_void, *mut Handle) -> c_int;
    session_free: "audiocpp_session_free" fn(Handle);
    session_run: "audiocpp_session_run" fn(Handle, Handle, *mut Handle) -> c_int;
    result_free: "audiocpp_result_free" fn(Handle);
    stream_start: "audiocpp_stream_start" fn(Handle, Handle) -> c_int;
    stream_next: "audiocpp_stream_next_event" fn(Handle, *mut Handle) -> c_int;
    stream_reset: "audiocpp_stream_reset" fn(Handle) -> c_int;
    event_free: "audiocpp_event_free" fn(Handle);
    event_result: "audiocpp_event_as_result" fn(Handle) -> Handle;
    named_audio_count: "audiocpp_result_named_audio_count" fn(Handle) -> usize;
    named_audio: "audiocpp_result_named_audio" fn(Handle, usize, *mut *const c_char, *mut *const f32, *mut usize, *mut c_int, *mut c_int) -> c_int;
    result_audio: "audiocpp_result_audio" fn(Handle, *mut *const f32, *mut usize, *mut c_int, *mut c_int) -> c_int;
    word_count: "audiocpp_result_word_count" fn(Handle) -> usize;
    word: "audiocpp_result_word" fn(Handle, usize, *mut *const c_char, *mut i64, *mut i64, *mut f32) -> c_int;
    request_create: "audiocpp_request_create" fn() -> Handle;
    request_free: "audiocpp_request_free" fn(Handle);
    request_text: "audiocpp_request_set_text" fn(Handle, *const c_char, *const c_char) -> c_int;
    request_option: "audiocpp_request_set_option" fn(Handle, *const c_char, *const c_char) -> c_int;
    request_audio: "audiocpp_request_set_audio" fn(Handle, *const f32, usize, c_int, c_int) -> c_int;
    request_voice: "audiocpp_request_set_voice_audio" fn(Handle, *const f32, usize, c_int, c_int) -> c_int;
}

/// Une chaîne de la bibliothèque, copiée.
fn text(raw: *const c_char) -> String {
    // SAFETY: nulle, ou terminée et valable jusqu'au prochain appel.
    if raw.is_null() { String::new() } else { unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned() }
}

fn c(s: &str) -> CString { CString::new(s.replace('\0', "")).unwrap_or_default() }

/// Un son sur une voie, entre -1 et 1.
pub struct Sound { pub pcm: Vec<f32>, pub rate: u32 }

/// Ce qu'un modèle doit dire, ou retrouver.
#[derive(Default)]
pub struct Ask<'a> {
    pub text: &'a str,
    pub language: Option<&'a str>,
    pub options: &'a [(String, String)],
    /// Celui que le modèle imite.
    pub voice: Option<&'a Sound>,
}

/// Un modèle chargé et sa session. Sur le fil qui l'a ouvert seulement.
pub struct Model { model: Handle, session: Handle, streams: bool, pub languages: Vec<String> }

impl Library {
    fn check(&self, status: c_int, step: &str) -> Result<(), String> {
        if status == 0 { return Ok(()) }
        // SAFETY: lectures sans effet.
        let (detail, name) = unsafe { (text((self.last_error)()), text((self.status_string)(status))) };
        Err(format!("{step} : {}", if detail.is_empty() { name } else { detail }))
    }

    /// `task` : « tts » ou « align ». La carte graphique d'abord, puis le processeur.
    pub fn load(&self, path: &Path, task: &str, metal: bool) -> Result<Model, String> {
        let (file, task) = (c(&path.to_string_lossy()), c(task));
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).saturating_sub(1).clamp(1, 8) as c_int;
        // SAFETY: les poignées viennent de la bibliothèque et ne servent que tant que `Model` vit ;
        // les chaînes vivent jusqu'au retour.
        unsafe {
            let mut model = null_mut();
            self.check((self.model_load)(self.registry, file.as_ptr(), null(), null(), &mut model), "model")?;
            let mut made = Model { model, session: null_mut(), streams: false, languages: Vec::new() };
            made.streams = (self.model_supports)(model, task.as_ptr(), c"streaming".as_ptr()) == 1;
            let mode = if made.streams { c"streaming" } else { c"offline" };
            let mut last = String::new();
            for backend in [c"metal", c"cpu"].into_iter().skip(usize::from(!metal)) {
                let wanted = Backend { name: backend.as_ptr(), device: 0, threads };
                match self.check((self.session_create)(model, task.as_ptr(), mode.as_ptr(), &wanted, null(), &mut made.session), "session") {
                    Ok(()) => { last.clear(); break }
                    Err(why) => last = why,
                }
            }
            if !last.is_empty() {
                self.free(made);
                return Err(last);
            }
            for i in 0..(self.language_count)(model) {
                let mut name = null();
                if (self.language)(model, i, &mut name) == 0 { made.languages.push(text(name)) }
            }
            Ok(made)
        }
    }

    pub fn free(&self, model: Model) {
        // SAFETY: rendues une seule fois, la session d'abord.
        unsafe {
            if !model.session.is_null() { (self.session_free)(model.session) }
            (self.model_free)(model.model);
        }
    }

    unsafe fn sound(&self, result: Handle) -> Result<Sound, String> {
        let (mut samples, mut frames, mut rate, mut channels, mut name) = (null(), 0usize, 0, 0, null());
        // SAFETY: `result` est vivant ; les échantillons sont copiés avant qu'il ne soit rendu.
        unsafe {
            let status = if (self.named_audio_count)(result) > 0 { (self.named_audio)(result, 0, &mut name, &mut samples, &mut frames, &mut rate, &mut channels) }
                else { (self.result_audio)(result, &mut samples, &mut frames, &mut rate, &mut channels) };
            self.check(status, "audio")?;
            if rate <= 0 || channels <= 0 || (samples.is_null() && frames > 0) { return Err("audio : format".into()) }
            let all = if frames == 0 { &[][..] } else { std::slice::from_raw_parts(samples, frames * channels as usize) };
            let pcm = all.chunks_exact(channels as usize).map(|f| f.iter().sum::<f32>() / channels as f32).collect();
            Ok(Sound { pcm, rate: rate as u32 })
        }
    }

    unsafe fn request(&self, ask: &Ask) -> Result<Handle, String> {
        // SAFETY: chaque appel copie ce qu'il reçoit.
        unsafe {
            let request = (self.request_create)();
            if request.is_null() { return Err("request".into()) }
            let language = ask.language.map(c);
            let mut done = self.check((self.request_text)(request, c(ask.text).as_ptr(), language.as_ref().map_or(null(), |l| l.as_ptr())), "text");
            for (name, value) in ask.options {
                if done.is_ok() { done = self.check((self.request_option)(request, c(name).as_ptr(), c(value).as_ptr()), name) }
            }
            if let (Ok(()), Some(voice)) = (&done, ask.voice) { done = self.check((self.request_voice)(request, voice.pcm.as_ptr(), voice.pcm.len(), voice.rate as c_int, 1), "voice") }
            done.map(|()| request).inspect_err(|_| (self.request_free)(request))
        }
    }

    /// Fait dire un texte. `heard` reçoit le son au fil de l'eau et rend faux pour s'arrêter.
    pub fn say(&self, model: &Model, ask: &Ask, mut heard: impl FnMut(Sound) -> bool) -> Result<(), String> {
        // SAFETY: une demande à la fois sur cette session ; chaque résultat est rendu après lecture.
        unsafe {
            let request = self.request(ask)?;
            if !model.streams {
                let mut result = null_mut();
                let done = self.check((self.session_run)(model.session, request, &mut result), "synthesis").and_then(|()| self.sound(result));
                if !result.is_null() { (self.result_free)(result) }
                (self.request_free)(request);
                heard(done?);
                return Ok(());
            }
            let started = self.check((self.stream_start)(model.session, request), "stream");
            (self.request_free)(request);
            started?;
            loop {
                let mut event = null_mut();
                let step = self.check((self.stream_next)(model.session, &mut event), "synthesis");
                if step.is_err() || event.is_null() {
                    (self.stream_reset)(model.session);
                    return step;
                }
                let sound = self.sound((self.event_result)(event));
                (self.event_free)(event);
                if !sound.is_ok_and(&mut heard) {
                    (self.stream_reset)(model.session);
                    return Ok(());
                }
            }
        }
    }

    /// Le début et la fin de chaque mot de `text`, en secondes, retrouvés dans `sound`.
    pub fn align(&self, model: &Model, sound: &Sound, text: &str) -> Result<Vec<(f64, f64)>, String> {
        // Une étoile avant chaque mot laisse passer ce qui se dit sans s'épeler, comme « 25 ».
        let options = [("text_normalization".to_owned(), "pre_romanized".to_owned()), ("star_frequency".into(), "segment".into())];
        // SAFETY: comme ci-dessus.
        unsafe {
            let request = self.request(&Ask { text, language: Some("und"), options: &options, voice: None })?;
            let mut result = null_mut();
            let done = self.check((self.request_audio)(request, sound.pcm.as_ptr(), sound.pcm.len(), sound.rate as c_int, 1), "audio")
                .and_then(|()| self.check((self.session_run)(model.session, request, &mut result), "alignment"))
                .and_then(|()| (0..(self.word_count)(result)).map(|i| {
                    let (mut word, mut from, mut to, mut sure) = (null(), 0, 0, 0f32);
                    self.check((self.word)(result, i, &mut word, &mut from, &mut to, &mut sure), "word").map(|()| (from as f64 / f64::from(sound.rate), to as f64 / f64::from(sound.rate)))
                }).collect());
            if !result.is_null() { (self.result_free)(result) }
            (self.request_free)(request);
            done
        }
    }
}
