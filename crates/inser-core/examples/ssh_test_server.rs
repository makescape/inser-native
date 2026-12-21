//! Serveur SSH local pour essayer le Remote SSH d'inser sans machine distante
//! ni serveur SSH installé. Rien n'est écrit hors des deux dossiers donnés.
//!
//! ```text
//! cargo run --example ssh_test_server --features test-server -- <dossier servi> <faux dossier personnel>
//! ```
//!
//! Puis lancer l'application avec `INSER_SSH_HOME=<faux dossier personnel>`.
//! Écrit dans `<faux dossier personnel>/.ssh` : `config` (hôtes `inser-test`
//! et `inser-jump` avec ProxyJump), `id_ed25519` chiffrée (phrase « inser »).
//! Mot de passe accepté : « inser ». Taper `couper` + Entrée (ou créer le
//! fichier `<faux dossier personnel>/couper`) coupe les connexions (perte
//! réseau simulée) ; `fin` arrête le serveur.

use std::io::BufRead;
use std::path::PathBuf;

use inser_core::test_server::{ed25519, posix, real_sh, Behavior, Log, TestServer};
use russh::keys::ssh_key::{Cipher, Kdf, LineEnding};

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(served), Some(home)) = (args.next(), args.next()) else {
        eprintln!("usage : ssh_test_server <dossier servi> <faux dossier personnel>");
        std::process::exit(2);
    };
    let served = PathBuf::from(served);
    let home = PathBuf::from(home);
    std::fs::create_dir_all(&served).unwrap();
    std::fs::create_dir_all(home.join(".ssh")).unwrap();

    let user_key = ed25519(77);
    let encrypted = user_key
        .encrypt_with(Cipher::Aes256Ctr, Kdf::Bcrypt { salt: vec![9; 16], rounds: 16 }, 7, "inser")
        .unwrap();
    std::fs::write(
        home.join(".ssh").join("id_ed25519"),
        encrypted.to_openssh(LineEnding::LF).unwrap().as_bytes(),
    )
    .unwrap();

    let behavior = Behavior {
        password: Some("inser".into()),
        user_key: Some(user_key.public_key().clone()),
        sh: real_sh(),
        home: posix(&served),
        log: Log::default(),
    };
    let server = TestServer::start(behavior, ed25519(78)).await;
    let port = server.addr.port();
    std::fs::write(
        home.join(".ssh").join("config"),
        format!(
            "Host inser-test\n  HostName 127.0.0.1\n  Port {port}\n  User tester\n  IdentityFile ~/.ssh/id_ed25519\n\nHost inser-jump\n  HostName 10.0.0.1\n  ProxyJump inser-test\n"
        ),
    )
    .unwrap();
    println!("port {port}");
    println!(
        "empreinte {}",
        server.host_key.fingerprint(russh::keys::ssh_key::HashAlg::Sha256)
    );
    println!("prêt");

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let trigger = home.join("couper");
    let file_tx = tx.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            if std::fs::remove_file(&trigger).is_ok() && file_tx.send("couper".to_string()).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if tx.send(line.trim().to_string()).is_err() {
                break;
            }
        }
    });
    while let Some(line) = rx.recv().await {
        match line.as_str() {
            "couper" => {
                server.kill_connections();
                println!("connexions coupées");
            }
            "fin" => break,
            _ => {}
        }
    }
}
