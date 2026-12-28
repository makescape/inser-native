//! Le programme d'écoute : il reçoit ses ordres sur son entrée, écoute, transcrit, répond sur sa
//! sortie. Il ne garde rien et n'écrit aucun fichier. Il s'arrête avec Inser.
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
