//! Les services en ligne de T3 Code : les mêmes adresses, les mêmes modèles et les mêmes options.
//! Ce module dit quoi leur envoyer ; [`crate::http`] l'envoie. Inser ne s'y nomme pas.
use std::sync::atomic::AtomicBool;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::http::{self, Broken, Request};
use crate::protocol::Failure;
use crate::secret::Secret;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Service { Openai, Xai, Openrouter, Elevenlabs }

impl Service {
    pub const ALL: [Self; 4] = [Self::Openai, Self::Xai, Self::Openrouter, Self::Elevenlabs];
    /// OpenAI n'y est pas : ses voix s'arrêtent le 6 janvier 2027, T3 Code ne les propose plus.
    pub const SPEAKS: [Self; 3] = [Self::Xai, Self::Openrouter, Self::Elevenlabs];

    /// L'entreprise à qui part la voix ou le texte.
    pub fn company(self) -> &'static str {
        match self { Self::Openai => "OpenAI", Self::Xai => "xAI", Self::Openrouter => "OpenRouter", Self::Elevenlabs => "ElevenLabs" }
    }
    /// Le nom du produit qui écoute.
    pub fn listens(self) -> &'static str { if self == Self::Xai { "Grok Voice Transcribe" } else { self.company() } }
    /// Le nom du produit qui parle.
    pub fn speaks(self) -> &'static str { if self == Self::Xai { "Grok TTS" } else { self.company() } }
    /// Où ranger sa clé.
    pub fn id(self) -> &'static str {
        match self { Self::Openai => "openai", Self::Xai => "xai", Self::Openrouter => "openrouter", Self::Elevenlabs => "elevenlabs" }
    }
    /// Où l'on crée sa clé.
    pub fn keys_page(self) -> &'static str {
        match self {
            Self::Openai => "https://platform.openai.com/api-keys", Self::Xai => "https://console.x.ai",
            Self::Openrouter => "https://openrouter.ai/settings/keys", Self::Elevenlabs => "https://elevenlabs.io/app/settings/api-keys",
        }
    }
    fn host(self) -> &'static str {
        match self { Self::Openai => "https://api.openai.com", Self::Xai => "https://api.x.ai", Self::Openrouter => "https://openrouter.ai", Self::Elevenlabs => "https://api.elevenlabs.io" }
    }
    fn authorize(self, key: &Secret) -> (&'static str, String) {
        if self == Self::Elevenlabs { ("xi-api-key", key.expose().to_owned()) } else { ("Authorization", format!("Bearer {}", key.expose())) }
    }
}

/// Le modèle d'écoute d'OpenRouter, tant qu'on n'en choisit pas un autre. Les trois autres
/// services n'en ont qu'un, comme chez T3 Code.
pub const LISTENS_BY_DEFAULT: &str = "openai/whisper-large-v3-turbo";
const SPEAKS_BY_DEFAULT: &str = "qwen/qwen-audio-3.0-tts-flash";
const ELEVENLABS_MODEL: &str = "eleven_multilingual_v2";
/// George, une voix que chaque compte possède.
const ELEVENLABS_VOICE: &str = "JBFqnCBsd6RMkjVDRZzb";
const GROK_VOICE: &str = "eve";

/// Les langues que les quatre services acceptent de se voir imposer ; les autres se reconnaissent.
pub const LANGUAGES: [&str; 34] = [
    "ar", "bg", "ca", "cs", "da", "de", "el", "en", "es", "fa", "fi", "fr", "hi", "hr", "hu", "id", "it", "ja", "ko", "mk", "ms", "nl", "pl", "pt",
    "ro", "ru", "sk", "sv", "th", "tr", "uk", "ur", "vi", "zh",
];

/// Une langue à imposer : `fr-FR` vaut `fr`. Rien : au service de la reconnaître.
pub fn language(wanted: Option<&str>) -> Option<&str> {
    let code = wanted?.split(['-', '_']).next()?;
    LANGUAGES.contains(&code).then_some(code)
}

/// `auteur/modèle`, et rien d'autre : ni raccourci de routage, ni adresse.
pub fn model_id(id: &str) -> bool {
    let good = |part: &str, more: &[char]| part.starts_with(|c: char| c.is_ascii_alphanumeric()) && part.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(&c));
    (3..=160).contains(&id.len()) && id.split_once('/').is_some_and(|(author, model)| author != "openrouter" && good(author, &['.', '-']) && good(model, &['.', '_', '-']))
}

/// Pourquoi un service n'a pas répondu ce qu'on attend. Son message n'est pas repris : il peut
/// citer la clé.
fn refusal(service: Service, status: u16) -> (Failure, String) {
    let why = match status {
        401..=403 => Failure::KeyRefused,
        404 if service == Service::Openrouter => Failure::ModelUnavailable,
        408 | 504 => Failure::Network,
        413 => Failure::TooLong,
        429 => Failure::Quota,
        _ => Failure::ServiceFailed,
    };
    (why, format!("HTTP {status}"))
}

fn broken(why: Broken) -> (Failure, String) {
    match why { Broken::Cancelled => (Failure::Cancelled, String::new()), Broken::Network(said) => (Failure::Network, said) }
}

pub type Refused = (Failure, String);

/// Un son à 16 kHz en WAV de 16 bits, le format du fichier joint et des services.
pub fn wav(pcm: &[f32]) -> Vec<u8> {
    let bytes = (pcm.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    // PCM sur une voie.
    for short in [1u16, 1] { out.extend(short.to_le_bytes()) }
    // Échantillons, puis octets, par seconde.
    for long in [16_000u32, 32_000] { out.extend(long.to_le_bytes()) }
    // Octets, puis bits, par échantillon.
    for short in [2u16, 16] { out.extend(short.to_le_bytes()) }
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    for sample in pcm {
        let s = if sample.is_finite() { sample.clamp(-1., 1.) } else { 0. };
        out.extend(((s * if s < 0. { 32_768. } else { 32_767. }).round() as i16).to_le_bytes());
    }
    out
}

/// Ce qu'un service doit savoir d'une dictée.
#[derive(Debug, Clone, Default)]
pub struct Listen<'a> {
    pub language: Option<&'a str>,
    pub vocabulary: &'a [String],
    pub skip_silence: bool,
    /// Garder les hésitations : la correction en a besoin, ou l'on ne veut pas les retirer.
    pub keep_hesitations: bool,
    pub model: Option<&'a str>,
}

/// Un formulaire à envoyer, son fichier en dernier : xAI ignore ce qui le suit.
struct Form { boundary: String, body: Vec<u8> }

impl Form {
    fn new() -> Self {
        let mut seed = [0; 16];
        let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut seed);
        Self { boundary: seed.iter().map(|b| format!("{b:02x}")).collect(), body: Vec::new() }
    }
    fn set(&mut self, name: &str, value: &str) {
        self.body.extend(format!("--{}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n", self.boundary).bytes());
    }
    fn close(mut self, sound: &[u8]) -> (&'static str, String, Vec<u8>) {
        self.body.extend(format!("--{}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"dictation.wav\"\r\nContent-Type: audio/wav\r\n\r\n", self.boundary).bytes());
        self.body.extend(sound);
        self.body.extend(format!("\r\n--{}--\r\n", self.boundary).bytes());
        ("Content-Type", format!("multipart/form-data; boundary={}", self.boundary), self.body)
    }
}

/// Un modèle ou une voix à choisir dans les réglages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice { pub id: String, pub name: String }

/// Un modèle qui parle, avec ses voix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speaks { pub id: String, pub name: String, pub voices: Vec<Choice> }

/// Une connexion à OpenRouter en cours : il crée la clé lui-même, sans qu'on la copie.
#[derive(Debug, Clone)]
pub struct SignIn { verifier: Secret, pub url: String }

/// Où sont les services. En développement, un essai les remplace par un serveur de ce Mac.
#[derive(Debug, Clone, Default)]
pub struct Cloud { pub instead: Option<String> }

impl Cloud {
    /// Les vrais, ou ceux que `INSER_VOICE_SERVICES` nomme dans une version de développement.
    pub fn here() -> Self { Self { instead: std::env::var("INSER_VOICE_SERVICES").ok().filter(|_| cfg!(debug_assertions)) } }

    fn url(&self, service: Service, path: &str) -> String {
        match &self.instead { Some(base) => format!("{base}/{}{path}", service.id()), None => format!("{}{path}", service.host()) }
    }

    fn json(&self, service: Service, path: &str, key: Option<&Secret>, body: Option<&Value>, seconds: u32, cancel: &AtomicBool) -> Result<Value, Refused> {
        let mut headers: Vec<_> = key.map(|k| service.authorize(k)).into_iter().collect();
        if body.is_some() { headers.push(("Content-Type", "application/json".into())) }
        let request = Request { url: self.url(service, path), headers, body: body.map(|b| b.to_string().into_bytes()), seconds, ..Default::default() };
        let (head, body) = http::send(&request, cancel).map_err(broken)?;
        if !(200..300).contains(&head.status) { return Err(refusal(service, head.status)) }
        serde_json::from_slice(&body).map_err(|_| (Failure::ServiceFailed, "JSON".into()))
    }

    /// Transcrit un enregistrement entier. Le service le reçoit une fois l'écoute finie.
    pub fn transcribe(&self, service: Service, key: &Secret, pcm: &[f32], ask: &Listen, cancel: &AtomicBool) -> Result<String, Refused> {
        let language = language(ask.language);
        let sound = wav(pcm);
        let mut headers = vec![service.authorize(key)];
        let (path, body) = if service == Service::Openrouter {
            let model = ask.model.filter(|m| model_id(m)).ok_or((Failure::ModelUnavailable, String::new()))?;
            let mut asked = json!({ "model": model, "input_audio": { "data": STANDARD.encode(&sound), "format": "wav" }, "provider": { "zdr": true } });
            if let Some(language) = language { asked["language"] = language.into() }
            headers.push(("Content-Type", "application/json".into()));
            ("/api/v1/audio/transcriptions", asked.to_string().into_bytes())
        } else {
            let mut form = Form::new();
            let words = |fits: fn(&str) -> bool| ask.vocabulary.iter().filter(move |w| !w.contains(['\r', '\n']) && fits(w)).take(100);
            let path = match service {
                Service::Elevenlabs => {
                    form.set("model_id", "scribe_v3");
                    if let Some(language) = language { form.set("language_code", language) }
                    for word in words(|w| w.chars().count() <= 50 && w.split_whitespace().count() <= 5) { form.set("keyterms", word) }
                    form.set("tag_audio_events", "false");
                    "/v1/speech-to-text"
                }
                Service::Xai => {
                    form.set("model", "grok-voice-transcribe-2.0");
                    if let Some(language) = language { form.set("language", language) }
                    for word in words(|_| true) { form.set("keyterm", word) }
                    if language.is_some() { form.set("format", "true") }
                    form.set("filler_words", if ask.keep_hesitations { "true" } else { "false" });
                    if !ask.skip_silence { form.set("vad_threshold", "0") }
                    "/v1/stt"
                }
                _ => {
                    form.set("model", "gpt-transcribe");
                    if let Some(language) = language { form.set("languages[]", language) }
                    for word in words(|w| !w.contains(['<', '>'])) { form.set("keywords[]", word) }
                    "/v1/audio/transcriptions"
                }
            };
            let (name, kind, body) = form.close(&sound);
            headers.push((name, kind));
            (path, body)
        };
        let request = Request { url: self.url(service, path), headers, body: Some(body), seconds: 300, ..Default::default() };
        let (head, body) = http::send(&request, cancel).map_err(broken)?;
        if !(200..300).contains(&head.status) { return Err(refusal(service, head.status)) }
        let heard: Value = serde_json::from_slice(&body).map_err(|_| (Failure::ServiceFailed, "JSON".into()))?;
        heard["text"].as_str().map(|t| t.trim().to_owned()).ok_or((Failure::ServiceFailed, "JSON".into()))
    }

    /// Les modèles d'écoute d'OpenRouter qui ne gardent rien. Public : aucune clé n'est envoyée.
    pub fn listening_models(&self, cancel: &AtomicBool) -> Result<Vec<Choice>, Refused> {
        let found = self.json(Service::Openrouter, "/api/v1/models?output_modalities=transcription&zdr=true", None, None, 20, cancel)?;
        Ok(choices(&found["data"], "id").into_iter().filter(|m| model_id(&m.id)).collect())
    }

    /// Ce qui parle chez un service, et le modèle pris au départ.
    pub fn speaking_models(&self, service: Service, key: Option<&Secret>, cancel: &AtomicBool) -> Result<(Vec<Speaks>, String), Refused> {
        let missing = || (Failure::KeyMissing, String::new());
        Ok(match service {
            Service::Openrouter => {
                let found = self.json(service, "/api/v1/models?output_modalities=speech", None, None, 20, cancel)?;
                let models: Vec<Speaks> = found["data"].as_array().into_iter().flatten().filter_map(|m| Some(Speaks {
                    id: m["id"].as_str()?.to_owned(), name: m["name"].as_str().unwrap_or(m["id"].as_str()?).to_owned(),
                    voices: m["supported_voices"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).map(|v| Choice { id: v.into(), name: v.into() }).collect(),
                })).collect();
                let first = models.iter().find(|m| m.id == SPEAKS_BY_DEFAULT).or(models.first()).map(|m| m.id.clone()).unwrap_or_default();
                (models, first)
            }
            Service::Elevenlabs => {
                let key = key.ok_or_else(missing)?;
                let voices = choices(&self.json(service, "/v2/voices?page_size=100", Some(key), None, 20, cancel)?["voices"], "voice_id");
                let found = self.json(service, "/v1/models", Some(key), None, 20, cancel)?;
                let speak = Value::Array(found.as_array().into_iter().flatten().filter(|m| m["can_do_text_to_speech"] != false).cloned().collect());
                (choices(&speak, "model_id").into_iter().map(|m| Speaks { id: m.id, name: m.name, voices: voices.clone() }).collect(), ELEVENLABS_MODEL.into())
            }
            _ => {
                let voices = choices(&self.json(service, "/v1/tts/voices", Some(key.ok_or_else(missing)?), None, 20, cancel)?["voices"], "voice_id");
                (vec![Speaks { id: "grok-tts".into(), name: "Grok TTS".into(), voices }], "grok-tts".into())
            }
        })
    }

    /// Fait dire `text` à un service. `on_sound` reçoit des échantillons de 16 bits et leur
    /// fréquence ; `on_words`, quand il les connaît, chaque caractère et son départ en secondes.
    #[allow(clippy::too_many_arguments)]
    pub fn speak(
        &self, service: Service, key: &Secret, model: Option<&str>, voice: Option<&str>, text: &str, cancel: &AtomicBool,
        mut on_sound: impl FnMut(&[i16], u32) -> bool, mut on_words: impl FnMut(&[(String, f64)]),
    ) -> Result<(), Refused> {
        let (path, body) = match service {
            Service::Openrouter => {
                let model = model.filter(|m| model_id(m)).ok_or((Failure::ModelUnavailable, String::new()))?;
                let mut asked = json!({ "input": text, "model": model, "response_format": "pcm" });
                if let Some(voice) = voice { asked["voice"] = voice.into() }
                ("/api/v1/audio/speech".to_owned(), asked)
            }
            Service::Elevenlabs => {
                let voice = voice.unwrap_or(ELEVENLABS_VOICE);
                if !voice.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') { return Err((Failure::ModelUnavailable, String::new())) }
                (format!("/v1/text-to-speech/{voice}/stream/with-timestamps?output_format=pcm_24000"), json!({ "text": text, "model_id": model.unwrap_or(ELEVENLABS_MODEL) }))
            }
            _ => ("/v1/tts".to_owned(), json!({ "text": text, "voice_id": voice.unwrap_or(GROK_VOICE), "language": "auto", "speed": 1, "output_format": { "codec": "pcm", "sample_rate": 24_000 } })),
        };
        let request = Request {
            url: self.url(service, &path), headers: vec![service.authorize(key), ("Content-Type", "application/json".into())],
            body: Some(body.to_string().into_bytes()), seconds: 600, flows: true,
        };
        let (mut wrong, mut left): (Option<Refused>, Vec<u8>) = (None, Vec::new());
        let head = http::stream(&request, cancel, |head, bytes| {
            if !(200..300).contains(&head.status) { return false }
            left.extend_from_slice(bytes);
            if service == Service::Elevenlabs {
                // Une ligne de JSON par morceau : son caractère par caractère, puis son.
                while let Some(end) = left.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = left.drain(..=end).collect();
                    if line.trim_ascii().is_empty() { continue }
                    let Ok(piece) = serde_json::from_slice::<Value>(&line) else { wrong = Some((Failure::ServiceFailed, "JSON".into())); return false };
                    let (letters, starts) = (&piece["alignment"]["characters"], &piece["alignment"]["character_start_times_seconds"]);
                    let timed: Vec<(String, f64)> = letters.as_array().into_iter().flatten().zip(starts.as_array().into_iter().flatten())
                        .filter_map(|(c, at)| Some((c.as_str()?.to_owned(), at.as_f64()?))).collect();
                    if !timed.is_empty() { on_words(&timed) }
                    let sound = piece["audio_base64"].as_str().and_then(|s| STANDARD.decode(s).ok()).unwrap_or_default();
                    if !sound.is_empty() && !on_sound(&samples(&sound, 1), 24_000) { return false }
                }
                return true;
            }
            let Some((rate, voices)) = raw_format(service, &head.kind) else { wrong = Some((Failure::ModelUnavailable, head.kind.clone())); return false };
            let whole = left.len() - left.len() % (2 * voices);
            let sound: Vec<u8> = left.drain(..whole).collect();
            sound.is_empty() || on_sound(&samples(&sound, voices), rate)
        }).map_err(broken)?;
        if !(200..300).contains(&head.status) { return Err(refusal(service, head.status)) }
        wrong.map_or(Ok(()), Err)
    }

    /// Prépare une connexion à OpenRouter : une page à ouvrir, qui montre un code à recopier.
    pub fn sign_in(&self) -> Option<SignIn> {
        let mut seed = [0; 48];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut seed).ok()?;
        let verifier = URL_SAFE_NO_PAD.encode(seed);
        let challenge = URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, verifier.as_bytes()));
        let url = format!("{}?code_challenge={challenge}&code_challenge_method=S256&key_label=Voice%20dictation", self.url(Service::Openrouter, "/auth"));
        Some(SignIn { verifier: Secret::parse(&verifier)?, url })
    }

    /// Échange le code contre une clé. Le code ne sert qu'une fois.
    pub fn finish_sign_in(&self, started: &SignIn, code: &str, cancel: &AtomicBool) -> Result<Secret, Refused> {
        let asked = json!({ "code": code.trim(), "code_verifier": started.verifier.expose(), "code_challenge_method": "S256" });
        let made = self.json(Service::Openrouter, "/api/v1/auth/keys", None, Some(&asked), 30, cancel).map_err(|(why, detail)| {
            (if detail == "HTTP 400" { Failure::KeyRefused } else { why }, detail)
        })?;
        made["key"].as_str().and_then(Secret::parse).ok_or((Failure::ServiceFailed, "JSON".into()))
    }
}

fn choices(list: &Value, id: &str) -> Vec<Choice> {
    list.as_array().into_iter().flatten().filter_map(|entry| {
        let id = entry[id].as_str()?;
        Some(Choice { id: id.to_owned(), name: entry["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).unwrap_or(id).to_owned() })
    }).collect()
}


/// La fréquence et les voies d'un son brut. `None` : le service a répondu dans un format compressé.
fn raw_format(service: Service, kind: &str) -> Option<(u32, usize)> {
    if service != Service::Openrouter { return Some((24_000, 1)) }
    let mut parts = kind.split(';').map(str::trim);
    if !matches!(parts.next()?, "audio/pcm" | "audio/l16") { return None }
    let asked = |name: &str| kind.split(';').filter_map(|p| p.split_once('=')).find(|(n, _)| n.trim() == name).and_then(|(_, v)| v.trim().parse::<u32>().ok());
    let (rate, voices) = (asked("rate").unwrap_or(24_000), asked("channels").unwrap_or(1));
    ((8_000..=48_000).contains(&rate) && (1..=2).contains(&voices)).then_some((rate, voices as usize))
}

/// Des octets aux échantillons, ramenés à une voie.
fn samples(bytes: &[u8], voices: usize) -> Vec<i16> {
    let all: Vec<i16> = bytes.as_chunks().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
    if voices == 1 { return all }
    all.chunks_exact(voices).map(|frame| (frame.iter().map(|s| i32::from(*s)).sum::<i32>() / voices as i32) as i16).collect()
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::*;

    /// Un serveur de ce Mac qui note ce qu'il reçoit et répond toujours pareil, après `wait`.
    fn server(answer: Vec<u8>, wait: Duration) -> (Cloud, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let cloud = Cloud { instead: Some(format!("http://{}", listener.local_addr().unwrap())) };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let notes = seen.clone();
        std::thread::spawn(move || for stream in listener.incoming() {
            let (mut stream, mut got, mut buffer) = (stream.unwrap(), Vec::new(), [0; 1 << 16]);
            loop {
                let text = String::from_utf8_lossy(&got).into_owned();
                if let Some((head, _)) = text.split_once("\r\n\r\n") {
                    let length = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").and_then(|n| n.parse::<usize>().ok())).unwrap_or(0);
                    if got.len() >= head.len() + 4 + length { break }
                }
                match stream.read(&mut buffer) { Ok(n @ 1..) => got.extend(&buffer[..n]), _ => break }
            }
            notes.lock().unwrap().push(String::from_utf8_lossy(&got).into_owned());
            std::thread::sleep(wait);
            let _ = stream.write_all(&answer);
        });
        (cloud, seen)
    }

    fn reply(status: &str, kind: &str, body: &[u8]) -> Vec<u8> {
        let mut all = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).into_bytes();
        all.extend(body);
        all
    }

    fn key() -> Secret { Secret::parse("cle-\"essai\\").unwrap() }
    fn off() -> AtomicBool { AtomicBool::new(false) }

    #[test]
    fn each_service_gets_what_it_expects() {
        let words = ["API REST".to_owned(), "a<b".into(), "un deux trois quatre cinq six".into()];
        let ask = |language| Listen { language, vocabulary: &words, skip_silence: false, keep_hesitations: false, model: Some("openai/whisper-large-v3-turbo") };
        for (service, path, has, lacks) in [
            (Service::Openai, "POST /openai/v1/audio/transcriptions", vec!["Authorization: Bearer cle-\"essai\\", "name=\"model\"\r\n\r\ngpt-transcribe", "name=\"languages[]\"\r\n\r\nfr", "name=\"keywords[]\"\r\n\r\nAPI REST", "filename=\"dictation.wav\""], vec!["a<b"]),
            (Service::Xai, "POST /xai/v1/stt", vec!["name=\"model\"\r\n\r\ngrok-voice-transcribe-2.0", "name=\"language\"\r\n\r\nfr", "name=\"format\"\r\n\r\ntrue", "name=\"filler_words\"\r\n\r\nfalse", "name=\"vad_threshold\"\r\n\r\n0", "a<b"], vec![]),
            (Service::Elevenlabs, "POST /elevenlabs/v1/speech-to-text", vec!["xi-api-key: cle-\"essai\\", "name=\"model_id\"\r\n\r\nscribe_v3", "name=\"language_code\"\r\n\r\nfr", "name=\"keyterms\"\r\n\r\nAPI REST"], vec!["six", "Bearer"]),
            (Service::Openrouter, "POST /openrouter/api/v1/audio/transcriptions", vec!["\"zdr\":true", "\"language\":\"fr\"", "\"model\":\"openai/whisper-large-v3-turbo\"", "\"format\":\"wav\"", "\"data\":\"UklGR"], vec!["API REST"]),
        ] {
            let (cloud, seen) = server(reply("200 OK", "application/json", br#"{"text":" Bonjour. "}"#), Duration::ZERO);
            assert_eq!(cloud.transcribe(service, &key(), &[0.5; 800], &ask(Some("fr-FR")), &off()), Ok("Bonjour.".into()), "{service:?}");
            let got = seen.lock().unwrap()[0].clone();
            assert!(got.starts_with(path), "{got}");
            for h in has { assert!(got.contains(h), "{service:?} : {h}\n{got}") }
            for l in lacks { assert!(!got.contains(l), "{service:?} : {l}") }
            // Rien ne dit d'où vient la requête.
            assert!(!got.to_lowercase().contains("inser") && !got.contains(std::env!("CARGO_MANIFEST_DIR")), "{got}");
        }
    }

    #[test]
    fn a_sound_is_a_real_wav() {
        let made = wav(&[0., 1., -1., f32::NAN]);
        assert_eq!(made.len(), 44 + 8);
        assert_eq!(&made[..4], b"RIFF");
        let long = |at: usize| u32::from_le_bytes(made[at..at + 4].try_into().unwrap());
        let short = |at: usize| u16::from_le_bytes(made[at..at + 2].try_into().unwrap());
        assert_eq!((long(4), long(16), short(20), short(22), long(24), long(28), short(32), short(34), long(40)), (44, 16, 1, 1, 16_000, 32_000, 2, 16, 8));
        assert_eq!(samples(&made[44..], 1), [0, 32_767, -32_768, 0]);
    }

    #[test]
    fn every_refusal_has_its_reason_and_never_the_key() {
        for (status, service, why) in [
            ("401 Unauthorized", Service::Openai, Failure::KeyRefused), ("402 Payment Required", Service::Xai, Failure::KeyRefused),
            ("429 Too Many Requests", Service::Openai, Failure::Quota), ("413 Payload Too Large", Service::Openai, Failure::TooLong),
            ("404 Not Found", Service::Openrouter, Failure::ModelUnavailable), ("404 Not Found", Service::Openai, Failure::ServiceFailed),
            ("500 Internal Server Error", Service::Elevenlabs, Failure::ServiceFailed), ("302 Found", Service::Openai, Failure::ServiceFailed),
        ] {
            let (cloud, _) = server(reply(status, "text/plain", b"bad key cle-\"essai\\"), Duration::ZERO);
            let ask = Listen { model: Some("openai/whisper-large-v3-turbo"), ..Default::default() };
            let (got, detail) = cloud.transcribe(service, &key(), &[0.; 800], &ask, &off()).unwrap_err();
            assert_eq!(got, why, "{status}");
            assert!(!detail.contains("essai"), "{detail}");
        }
        let (cloud, _) = server(reply("200 OK", "text/html", b"<html>"), Duration::ZERO);
        assert_eq!(cloud.transcribe(Service::Openai, &key(), &[0.; 800], &Listen::default(), &off()).unwrap_err().0, Failure::ServiceFailed);
        // Pas de modèle, ou un raccourci : rien ne part.
        let (cloud, seen) = server(Vec::new(), Duration::ZERO);
        for model in [None, Some("openrouter/auto"), Some("a/b:nitro")] {
            assert_eq!(cloud.transcribe(Service::Openrouter, &key(), &[0.; 800], &Listen { model, ..Default::default() }, &off()).unwrap_err().0, Failure::ModelUnavailable);
        }
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn a_cut_network_and_a_cancel_are_told_apart() {
        // Personne n'écoute sur ce port, une fois l'écouteur lâché.
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let nobody = Cloud { instead: Some(format!("http://127.0.0.1:{port}")) };
        assert_eq!(nobody.transcribe(Service::Openai, &key(), &[0.; 800], &Listen::default(), &off()).unwrap_err().0, Failure::Network);
        // Coupé au milieu de la réponse.
        let (cut, _) = server(b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n{\"text\":".to_vec(), Duration::ZERO);
        assert_eq!(cut.transcribe(Service::Openai, &key(), &[0.; 800], &Listen::default(), &off()).unwrap_err().0, Failure::Network);

        let (slow, seen) = server(reply("200 OK", "application/json", br#"{"text":"trop tard"}"#), Duration::from_secs(20));
        let cancel = Arc::new(off());
        let (stop, notes, mine) = (cancel.clone(), seen.clone(), slow.instead.clone().unwrap());
        let watch = std::thread::spawn(move || {
            while notes.lock().unwrap().is_empty() { std::thread::sleep(Duration::from_millis(10)) }
            // Pendant l'envoi, la clé ne se lit pas dans la liste des programmes.
            let list = std::process::Command::new("/bin/ps").args(["-axww", "-o", "command"]).output().unwrap().stdout;
            stop.store(true, Ordering::Relaxed);
            // Le nôtre seulement : les autres essais lancent aussi des curl.
            String::from_utf8_lossy(&list).lines().filter(|l| l.contains("curl") && l.contains(&mine)).collect::<Vec<_>>().join("\n")
        });
        let began = Instant::now();
        assert_eq!(slow.transcribe(Service::Openai, &key(), &[0.; 800], &Listen::default(), &cancel).unwrap_err().0, Failure::Cancelled);
        assert!(began.elapsed() < Duration::from_secs(5));
        let list = watch.join().unwrap();
        assert!(list.contains("/openai/v1/audio") && !list.contains("essai"), "{list}");
    }

    #[test]
    fn a_text_is_spoken_in_plain_samples() {
        let heard = |cloud: &Cloud, service, model| {
            let (mut sound, mut words) = (Vec::new(), Vec::new());
            let done = cloud.speak(service, &key(), model, None, "Oui.", &off(), |s, rate| { sound.push((s.to_vec(), rate)); true }, |w| words.extend(w.to_vec()));
            (done, sound.into_iter().flat_map(|(s, rate)| s.into_iter().map(move |s| (s, rate))).collect::<Vec<_>>(), words)
        };
        let (grok, seen) = server(reply("200 OK", "audio/pcm", &[1, 0, 2, 0, 3]), Duration::ZERO);
        assert_eq!(heard(&grok, Service::Xai, None), (Ok(()), vec![(1, 24_000), (2, 24_000)], vec![]));
        assert!(seen.lock().unwrap()[0].contains("\"voice_id\":\"eve\""));
        let (router, _) = server(reply("200 OK", "audio/pcm; rate=16000; channels=2", &[1, 0, 3, 0]), Duration::ZERO);
        assert_eq!(heard(&router, Service::Openrouter, Some("a/b")), (Ok(()), vec![(2, 16_000)], vec![]));
        // Un modèle qui répond en MP3 malgré la demande.
        let (mp3, _) = server(reply("200 OK", "audio/mpeg", &[1, 2]), Duration::ZERO);
        assert_eq!(heard(&mp3, Service::Openrouter, Some("a/b")).0.unwrap_err().0, Failure::ModelUnavailable);
        let lines = "{\"audio_base64\":\"AQA=\",\"alignment\":{\"characters\":[\"O\",\"u\"],\"character_start_times_seconds\":[0,0.1]}}\n\n{\"audio_base64\":\"AgA=\",\"alignment\":null}\n";
        let (eleven, seen) = server(reply("200 OK", "application/json", lines.as_bytes()), Duration::ZERO);
        assert_eq!(heard(&eleven, Service::Elevenlabs, None), (Ok(()), vec![(1, 24_000), (2, 24_000)], vec![("O".into(), 0.), ("u".into(), 0.1)]));
        assert!(seen.lock().unwrap()[0].starts_with("POST /elevenlabs/v1/text-to-speech/JBFqnCBsd6RMkjVDRZzb/stream/with-timestamps?output_format=pcm_24000"));
        let (broke, _) = server(reply("429 Too Many Requests", "text/plain", b""), Duration::ZERO);
        assert_eq!(heard(&broke, Service::Xai, None).0.unwrap_err().0, Failure::Quota);
    }

    #[test]
    fn the_catalogs_keep_only_what_can_be_asked() {
        let (cloud, seen) = server(reply("200 OK", "application/json", br#"{"data":[{"id":"openai/whisper-1","name":" Whisper "},{"id":"openrouter/auto"},{"id":"x/y"}]}"#), Duration::ZERO);
        let choice = |id: &str, name: &str| Choice { id: id.into(), name: name.into() };
        assert_eq!(cloud.listening_models(&off()), Ok(vec![choice("openai/whisper-1", "Whisper"), choice("x/y", "x/y")]));
        assert!(!seen.lock().unwrap()[0].contains("Authorization"), "le catalogue est public");
        assert_eq!(cloud.speaking_models(Service::Xai, None, &off()).unwrap_err().0, Failure::KeyMissing);
        let (cloud, _) = server(reply("200 OK", "application/json", br#"{"data":[{"id":"a/b","supported_voices":["zoe"]},{"id":"c/d","supported_voices":null}]}"#), Duration::ZERO);
        let (models, first) = cloud.speaking_models(Service::Openrouter, None, &off()).unwrap();
        assert_eq!((models.len(), models[0].voices.as_slice(), first.as_str()), (2, &[choice("zoe", "zoe")][..], "a/b"));
    }

    #[test]
    fn openrouter_makes_the_key_itself() {
        let (cloud, seen) = server(reply("200 OK", "application/json", br#"{"key":"sk-or-neuve"}"#), Duration::ZERO);
        let started = cloud.sign_in().unwrap();
        assert!(started.url.contains("/auth?code_challenge=") && started.url.contains("code_challenge_method=S256") && !started.url.contains(started.verifier.expose()));
        assert_eq!(cloud.finish_sign_in(&started, " abc ", &off()).unwrap().expose(), "sk-or-neuve");
        assert!(seen.lock().unwrap()[0].contains("\"code\":\"abc\""));
        let (cloud, _) = server(reply("400 Bad Request", "text/plain", b""), Duration::ZERO);
        assert_eq!(cloud.finish_sign_in(&started, "faux", &off()).unwrap_err().0, Failure::KeyRefused);
    }
}
