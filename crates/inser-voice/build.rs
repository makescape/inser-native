//! L'identité du programme d'écoute, inscrite dans le binaire lui-même : macOS y lit à qui il
//! accorde le micro, et la phrase qu'il montre en le demandant. Puis l'écoute d'Apple, que seul
//! Swift sait appeler.
use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=Info.plist");
    println!("cargo:rerun-if-changed=apple/AppleSpeech.swift");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-check-cfg=cfg(apple_speech)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") { return }
    let here = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let plist = Path::new(&here).join("Info.plist");
    println!("cargo:rustc-link-arg-bin=inser-voice=-Wl,-sectcreate,__TEXT,__info_plist,{}", plist.display());
    if std::env::var_os("CARGO_FEATURE_ENGINE").is_some() { apple_speech(&here) }
}

/// Demande Xcode 26 ou plus récent. Sans lui, la dictée se compile quand même : l'écoute d'Apple
/// n'y est simplement pas proposée.
fn apple_speech(here: &str) {
    let out = std::env::var("OUT_DIR").unwrap();
    let arch = if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64") { "arm64" } else { "x86_64" };
    let sdk = Command::new("/usr/bin/xcrun").args(["--sdk", "macosx", "--show-sdk-path"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
    let built = sdk.as_ref().is_some_and(|sdk| Command::new("/usr/bin/xcrun")
        .args(["swiftc", "-O", "-swift-version", "5", "-parse-as-library", "-emit-library", "-static", "-module-name", "InserAppleSpeech", "-sdk", sdk, "-target"])
        .arg(format!("{arch}-apple-macos13.0"))
        .arg(Path::new(here).join("apple/AppleSpeech.swift")).arg("-o").arg(Path::new(&out).join("libinser_apple_speech.a"))
        .status().is_ok_and(|s| s.success()));
    let (true, Some(sdk)) = (built, sdk) else {
        println!("cargo:warning=écoute d'Apple absente de cette compilation : il faut Xcode 26 ou plus récent");
        return;
    };
    println!("cargo:rustc-cfg=apple_speech");
    for path in [out, format!("{sdk}/usr/lib/swift")] { println!("cargo:rustc-link-search=native={path}") }
    println!("cargo:rustc-link-lib=static=inser_apple_speech");
    // Facultatives : le programme démarre aussi sur un macOS qui ne les a pas.
    for arg in ["-Wl,-weak-lswift_Concurrency", "-Wl,-rpath,/usr/lib/swift"] { println!("cargo:rustc-link-arg-bin=inser-voice={arg}") }
}
