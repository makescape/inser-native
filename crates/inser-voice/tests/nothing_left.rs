//! DEV-INS-309, AC-102.9 : après dix dictées, ni son ni texte ne restent sur la machine. Le vrai programme,
//! un son enregistré à la place du micro, un service local à la place du vrai.
#![cfg(all(target_os = "macos", debug_assertions))]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command as Program, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;

use inser_voice::protocol::{Command, Ear, Event, Speech};
use inser_voice::secret::Secret;
use inser_voice::service::Service;

const TIMES: u64 = 10;
const SAID: &str = "phrase temoin";

/// Répond à chaque envoi par une phrase numérotée. Rend le nombre d'octets de son reçus.
fn service() -> (String, std::thread::JoinHandle<Vec<usize>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let served = std::thread::spawn(move || (1..=TIMES).map(|n| {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") { length = value.trim().parse().unwrap() }
            if line.trim().is_empty() { break }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        assert!(body.windows(4).any(|w| w == b"RIFF"), "le son est bien parti au service");
        let answer = format!("{{\"text\":\"{SAID} {n}\"}}");
        write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len()).unwrap();
        length
    }).collect());
    (address, served)
}

fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { files(&path, found) } else { found.push(path) }
    }
}

#[test]
fn dev_ins_309_dix_dictees_ne_laissent_ni_son_ni_texte() {
    let dir = tempfile::tempdir().unwrap();
    let place = |name: &str| {
        let path = dir.path().join("machine").join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    };
    let (home, tmp, work) = (place("home"), place("tmp"), place("travail"));
    let sound = dir.path().join("voix.f32");
    std::fs::write(&sound, (0..16_000).flat_map(|i| ((i as f32 * 0.1).sin() * 0.3).to_le_bytes()).collect::<Vec<u8>>()).unwrap();
    let (address, served) = service();
    let mut program = Program::new(env!("CARGO_BIN_EXE_inser-voice"))
        .env_clear().env("HOME", &home).env("TMPDIR", &tmp).env("INSER_VOICE_FILE", &sound).env("INSER_VOICE_SERVICES", address)
        .current_dir(&work).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut orders = program.stdin.take().unwrap();
    let (said, news) = channel();
    let heard = BufReader::new(program.stdout.take().unwrap());
    std::thread::spawn(move || for line in heard.lines() { if said.send(serde_json::from_str::<Event>(&line.unwrap()).unwrap()).is_err() { break } });
    // Un refus arrête l'essai tout de suite ; un programme muet aussi, après un délai.
    let next = || match news.recv_timeout(Duration::from_secs(20)).expect("le programme ne dit plus rien") {
        Event::Failed { why, detail, .. } => panic!("{why:?} {detail}"),
        event => event,
    };
    let mut send = |command: &Command| writeln!(orders, "{}", serde_json::to_string(command).unwrap()).unwrap();
    for id in 1..=TIMES {
        let speech = Speech { language: Some("fr".into()), vocabulary: vec![], translate: false, live: false, skip_silence: false };
        let with = Ear::Service { service: Service::Openai, model: None, key: Secret::parse("cle-essai").unwrap(), keep_hesitations: false };
        send(&Command::Start { id, microphones: vec![String::new()], speech, with });
        while next() != (Event::Listening { id }) {}
        std::thread::sleep(Duration::from_millis(150));
        send(&Command::Stop { id });
        let text = loop { if let Event::Text { text, .. } = next() { break text } };
        assert_eq!(text, format!("{SAID} {id}"));
    }
    // Avant puis après sa fin : rien d'écrit pendant, rien d'oublié ensuite.
    let left = || { let mut found = Vec::new(); files(&dir.path().join("machine"), &mut found); found };
    assert_eq!(left(), Vec::<PathBuf>::new());
    drop(orders);
    let out = program.wait_with_output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(left(), Vec::<PathBuf>::new());
    assert!(served.join().unwrap().iter().all(|sound| *sound > 4_000), "chaque dictée portait du son");
}
