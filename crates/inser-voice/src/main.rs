//! Le programme d'écoute : il reçoit ses ordres sur son entrée, écoute, transcrit, répond sur sa
//! sortie. Il s'arrête avec Inser, et ce qu'il a entendu avec lui : il n'écrit un fichier que si
//! le son lui-même est à joindre au message, et n'appelle un service que si l'ordre en nomme un.
#[cfg(all(target_os = "macos", apple_speech))]
mod apple;
/// Compilé sans Xcode 26.
#[cfg(all(target_os = "macos", not(apple_speech)))]
mod apple {
    use inser_voice::protocol::Failure;
    pub fn languages() -> Vec<String> { Vec::new() }
    pub fn transcribe(_: &[f32], _: &str, _: &std::sync::atomic::AtomicBool, _: impl Fn()) -> Result<String, (Failure, String)> { Err((Failure::AppleUnavailable, String::new())) }
}
#[cfg(target_os = "macos")]
mod caller;
#[cfg(target_os = "macos")]
mod engine;
#[cfg(target_os = "macos")]
mod microphone;
#[cfg(target_os = "macos")]
mod worker;

#[cfg(target_os = "macos")]
fn main() {
    worker::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("inser-voice : la dictée n'est disponible que sur macOS pour l'instant");
    std::process::exit(2);
}
