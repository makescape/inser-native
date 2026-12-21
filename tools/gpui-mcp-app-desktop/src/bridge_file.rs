//! The meeting file of an app its developer runs: `{"endpoint": "127.0.0.1:PORT", "token": "…"}`,
//! which the `attach` tool reads. The app keeps the port and token it finds there, so a dev loop
//! that restarts it leaves an attached session valid.

use std::fs;
use std::io::{self, Write as _};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::{server, Job, NAME};

/// How long a restart waits for the previous instance to leave the port.
const PORT_WAIT: Duration = Duration::from_secs(1);
/// A bridge file is two short strings.
const MAX_BYTES: u64 = 4096;

/// Opens the bridge and writes `path`; false when it cannot (the app then runs without a bridge).
pub fn start(path: &Path, jobs: async_channel::Sender<Job>) -> bool {
    match open(path) {
        Ok((listener, token)) => server::serve(listener, Some(token), jobs),
        Err(e) => {
            log::error!("[{NAME}] bridge disabled: {}: {e}", path.display());
            false
        }
    }
}

fn open(path: &Path) -> io::Result<(TcpListener, String)> {
    if let Some((port, token)) = read(path) {
        if let Some(listener) = bind(port) {
            return Ok((listener, token));
        }
        // Another instance still runs on it: this one takes the file over, with its own port.
    }
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))?;
    let token = new_token()?;
    write(path, listener.local_addr()?, &token)?;
    Ok((listener, token))
}

fn bind(port: u16) -> Option<TcpListener> {
    let until = Instant::now() + PORT_WAIT;
    loop {
        match TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port)) {
            Ok(listener) => return Some(listener),
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => return None,
        }
    }
}

/// The port and token an earlier run left; none when the file is not one only this user reads.
fn read(path: &Path) -> Option<(u16, String)> {
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > MAX_BYTES {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if info.permissions().mode() & 0o077 != 0 {
            return None;
        }
    }
    let file: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let endpoint: SocketAddr = file["endpoint"].as_str()?.parse().ok()?;
    let token = file["token"].as_str().filter(|t| t.len() >= 32)?;
    (endpoint.ip() == Ipv4Addr::LOCALHOST && endpoint.port() != 0).then(|| (endpoint.port(), token.to_owned()))
}

/// Replaces `path` in one step: a reader never sees half of it, nor a wider mode.
fn write(path: &Path, endpoint: SocketAddr, token: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let partial = path.with_extension(format!("{}.partial", std::process::id()));
    let _ = fs::remove_file(&partial);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&partial)?;
    let written = file
        .write_all(json!({ "endpoint": endpoint.to_string(), "token": token }).to_string().as_bytes())
        .and_then(|()| fs::rename(&partial, path));
    if written.is_err() {
        let _ = fs::remove_file(&partial);
    }
    written
}

fn new_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gpui-bridge-file-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_restart_keeps_the_port_and_the_token() {
        let path = dir("restart").join("target/bridge.json");
        let (first, token) = open(&path).unwrap();
        let port = first.local_addr().unwrap().port();
        assert_eq!(read(&path), Some((port, token.clone())));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // The previous instance leaves the port a little after the new one starts.
        let leaving = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(first);
        });
        let (second, again) = open(&path).unwrap();
        leaving.join().unwrap();
        assert_eq!((second.local_addr().unwrap().port(), again), (port, token.clone()));
        // A second instance beside it: its own port, and the file is its own.
        let (third, other) = open(&path).unwrap();
        assert_ne!(third.local_addr().unwrap().port(), port);
        assert_ne!(other, token);
        assert_eq!(read(&path), Some((third.local_addr().unwrap().port(), other)));
    }

    #[test]
    fn a_file_that_is_not_ours_is_replaced() {
        let path = dir("foreign").join("bridge.json");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let long = "a".repeat(64);
        for content in [
            "not json".to_owned(),
            json!({ "endpoint": "127.0.0.1:9", "token": "short" }).to_string(),
            json!({ "endpoint": "10.0.0.1:9000", "token": long }).to_string(),
        ] {
            fs::write(&path, content).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            }
            assert_eq!(read(&path), None);
            let (listener, token) = open(&path).unwrap();
            assert_eq!(read(&path), Some((listener.local_addr().unwrap().port(), token)));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(read(&path), None, "a token other users could read is not kept");
        }
    }
}
