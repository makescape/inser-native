//! Sonde Remote SSH de bout en bout, sans interface : le même chemin que l'éditeur
//! (russh, pur Rust). Connexion, attache de la machine, SFTP (dossier, fichier),
//! exécution d'un shell distant dans un PTY.
//!
//! `cargo run -p inser-core --example ssh_probe -- <alias|user@hôte[:port]>`
//! Les secrets éventuels ne sont pas demandés : la sonde s'arrête et l'indique.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use inser_core::commands::{self, TerminalEvent};
use inser_core::remote::{self, ConnectStep, ConnectTarget};
use inser_core::{Core, Paths};

fn target(arg: &str) -> ConnectTarget {
    let (user, rest) = match arg.split_once('@') {
        Some((u, r)) => (Some(u.to_string()), r),
        None => (None, arg),
    };
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), p.parse().ok()),
        _ => (rest.to_string(), None),
    };
    ConnectTarget { host, user, port, hostname: None }
}

fn main() {
    let arg = std::env::args().nth(1).expect("usage : ssh_probe <alias|user@hôte[:port]>");
    // Données jetables : la base réelle n'est pas touchée.
    let tmp = std::env::temp_dir().join("inser-ssh-probe");
    let core = Arc::new(Core::new(Paths { data_dir: Some(tmp.join("roaming")), local_data_dir: Some(tmp.join("local")) }).expect("core"));
    let c = core.clone();
    let ok = core.runtime().block_on(async move { probe(&c, &arg).await });
    core.shutdown();
    std::process::exit(if ok { 0 } else { 1 });
}

async fn probe(core: &Core, arg: &str) -> bool {
    let app = &core.app;
    match remote::ssh_hosts(app) {
        Ok(list) => println!("[hôtes] {} entrée(s) dans {:?}", list.hosts.len(), list.config_path),
        Err(e) => println!("[hôtes] erreur : {e}"),
    }

    let t0 = std::time::Instant::now();
    let on_lost: inser_core::Sink<_> = Arc::new(|ev| println!("[session] {ev:?}"));
    let step = match remote::ssh_connect(app, target(arg), on_lost.clone()).await {
        Ok(s) => s,
        Err(e) => {
            println!("[connexion] ÉCHEC : {e}");
            return false;
        }
    };
    if let ConnectStep::UnknownHost { token, host, fingerprint, algorithm, .. } = &step {
        println!("[connexion] hôte inconnu {host} ({algorithm} {fingerprint}) : non approuvé automatiquement");
        remote::ssh_cancel(app, *token);
        return false;
    }
    if let ConnectStep::NeedSecret { token, prompt } = &step {
        println!("[connexion] secret demandé ({prompt:?}) : la sonde n'en fournit pas");
        remote::ssh_cancel(app, *token);
        return false;
    }
    let ConnectStep::Connected { session, info, machine } = step else {
        println!("[connexion] ÉCHEC : {step:?}");
        return false;
    };
    println!("[connexion] OK en {:?} : {}@{}:{} (alias {}), home {}", t0.elapsed(), info.user, info.host, info.port, info.alias, info.home);

    match remote::ssh_read_dir(app, session, PathBuf::from(&info.home)).await {
        Ok(entries) => println!("[sftp] {} : {} entrée(s)", info.home, entries.len()),
        Err(e) => {
            println!("[sftp] ÉCHEC : {e}");
            return false;
        }
    }

    let key = match remote::machine_attach(app, session) {
        Ok(k) => k,
        Err(e) => {
            println!("[machine] ÉCHEC : {e}");
            return false;
        }
    };
    println!("[machine] attachée : {key} (attendu {machine})");

    match commands::fs_read_file(app, key.clone(), PathBuf::from("/etc/os-release")).await {
        Ok(text) => println!("[fichier] /etc/os-release : {}", text.lines().find(|l| l.starts_with("PRETTY_NAME")).unwrap_or("?")),
        Err(e) => println!("[fichier] ÉCHEC : {e}"),
    }

    match commands::fs_list_files(app, key.clone(), PathBuf::from(&info.home)).await {
        Ok(list) => println!("[liste] {} fichier(s) sous {} (tronqué : {})", list.files.len(), info.home, list.truncated),
        Err(e) => println!("[liste] ÉCHEC : {e}"),
    }

    let out = Arc::new(Mutex::new(String::new()));
    let exited = Arc::new(Mutex::new(None::<Option<i32>>));
    let (o, x) = (out.clone(), exited.clone());
    let sink: inser_core::Sink<TerminalEvent> = Arc::new(move |ev| match ev {
        TerminalEvent::Output { data } => o.lock().unwrap().push_str(&data),
        TerminalEvent::Exit { code } => *x.lock().unwrap() = Some(code),
    });
    match commands::terminal_spawn(app, key.clone(), None, 100, 30, sink).await {
        Ok(term) => {
            println!("[pty] terminal {:?} ouvert", term.id);
            tokio::time::sleep(Duration::from_millis(800)).await;
            let _ = commands::terminal_write(app, term.id, "echo INSER_PTY_$((20+22)); exit\r".into()).await;
            for _ in 0..50 {
                if exited.lock().unwrap().is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let text = out.lock().unwrap().clone();
            println!("[pty] sortie contient INSER_PTY_42 : {} ; fin : {:?}", text.contains("INSER_PTY_42"), exited.lock().unwrap());
        }
        Err(e) => println!("[pty] ÉCHEC : {e}"),
    }

    remote::machine_release(app, key);
    println!("[fin] machine libérée");
    true
}
