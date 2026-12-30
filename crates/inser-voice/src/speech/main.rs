//! Le programme de lecture : il fait dire un texte par un modèle de ce Mac ou par un service, le
//! joue, et dit à quel mot il en est. Séparé d'Inser, car une bibliothèque téléchargée peut
//! tomber ; et du programme d'écoute, qui seul a le micro. Il s'arrête avec Inser.
#[cfg(target_os = "macos")]
mod audiocpp;
#[cfg(target_os = "macos")]
mod player;
#[cfg(target_os = "macos")]
mod voice;
#[cfg(target_os = "macos")]
mod worker;

#[cfg(target_os = "macos")]
fn main() {
    worker::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("inser-speech : les voix ne sont disponibles que sur macOS pour l'instant");
    std::process::exit(2);
}
