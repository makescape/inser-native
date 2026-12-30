//! Une construction publiée n'a aucun port : `Host::open_door` n'y existe même pas. À jouer sans les contrôles de développement :
//! `CARGO_PROFILE_DEV_DEBUG_ASSERTIONS=false cargo test -p inser-attach --test published`.
#![cfg(any(target_os = "macos", target_os = "linux", target_os = "ios"))]
#![cfg(not(debug_assertions))]

use inser_core::harness::attachment::link::host::{answering, Folder, Host, Invite, DOOR};
use inser_core::harness::attachment::link::system_clock;
use inser_core::harness::attachment::ClientKind;

#[path = "support/mod.rs"]
mod support;

#[test]
fn a_published_build_opens_no_door_even_when_a_profile_says_it_was_open() {
    assert!(!DOOR);
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("mac");
    std::fs::create_dir_all(&profile).unwrap();
    let harness = support::Harness::new();
    let open = || {
        let folder = Folder::open(&profile).unwrap();
        Host::open(&folder, "Mac", "inser", harness.clone(), system_clock(), Box::new(|| ())).unwrap()
    };
    let host = open();
    host.start().unwrap();
    assert!(host.is_listening() && host.door().is_none());
    drop(host);
    // Le même profil, laissé porte ouverte par une construction de développement.
    let kept = profile.join("nearby/host.json");
    let kept = if kept.exists() { kept } else { profile.join("host.json") };
    let mut saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&kept).unwrap()).unwrap();
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    saved["door"] = serde_json::json!({ "port": free, "open": true });
    std::fs::write(&kept, saved.to_string()).unwrap();
    let host = open();
    host.start().unwrap();
    assert!(host.is_listening() && host.door().is_none());
    assert!(std::net::TcpStream::connect(("127.0.0.1", free)).is_err());
    let invited = host.invite(Invite {
        client: ClientKind::Mobile,
        projects: [support::PROJECT.to_owned()].into(),
        operations: answering(),
        duration_ms: support::HOUR,
        ttl_ms: 60_000,
    });
    assert!(!invited.unwrap().code.starts_with("inser://pair/"));
}
