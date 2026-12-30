//! Branche la dictée (DEV-INS-309) sur son programme d'écoute, rangé à côté d'Inser. Il n'est
//! lancé qu'au premier usage.
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::App;
use inser_agents_ui::thread::dictation::{self, Listener, Passing, Vault};
use inser_voice::client::Client;
use inser_voice::protocol::Command;
use inser_voice::store::Store;

struct Program(Client);

impl Listener for Program {
    fn send(&self, command: &Command) -> Result<(), String> { self.0.send(command) }
    fn stop(&self) { self.0.stop() }
}

pub fn init(cx: &mut App) {
    let paths = inser_ui::core::paths();
    let Some(home) = paths.local_data_dir.map(|d| d.join("voice")) else { return };
    let Some(program) = std::env::current_exe().ok().and_then(|exe| Some(exe.canonicalize().unwrap_or(exe).parent()?.join("inser-voice"))) else { return };
    let (tx, news) = futures::channel::mpsc::unbounded();
    let client = Client::new(program, home.clone(), move |n| { let _ = tx.unbounded_send(n); });
    dictation::init(Rc::new(Program(client)), news, Store::new(home.join("models")), paths.data_dir.map(|d| d.join("voice.json")), cx);
    // Un essai qui remplace les services par un serveur de ce Mac n'a pas affaire au trousseau.
    let trial = cfg!(debug_assertions) && std::env::var_os("INSER_VOICE_SERVICES").is_some();
    let vault: Arc<dyn Vault> = if trial { Arc::new(Passing::default()) } else { Arc::new(crate::voice_keys::Keychain::new(std::env::var_os("INSER_DATA_DIR").map(Into::into))) };
    dictation::set_vault(vault, cx);
}
