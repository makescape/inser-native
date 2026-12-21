//! Ressources Windows et sélecteur de fenêtre du bureau macOS.

fn main() {
    println!("cargo:rustc-check-cfg=cfg(inser_mac_picker)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        mac_picker();
    }
    println!("cargo:rerun-if-changed=../../assets/icons/icon.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/icons/icon.ico")
            .set("ProductName", "Inser")
            .set("FileDescription", "Inser")
            .set("CompanyName", "Inser");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icône de l'exécutable non intégrée : {e}");
        }
    }
}

fn mac_picker() {
    use std::{env, path::PathBuf, process::Command};

    const SOURCE: &str = "../inser-core/src/backend/window_capture/ScreenCaptureKitPicker.swift";
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    println!("cargo:rerun-if-env-changed=SDKROOT");

    // Conserver l'ajout manuel sur les postes qui n'ont pas le SDK du sélecteur.
    let xcrun = |arg: &str| {
        let out = Command::new("xcrun")
            .args(["--sdk", "macosx", arg])
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let major = xcrun("--show-sdk-version").and_then(|v| v.split('.').next()?.parse::<u32>().ok());
    if !matches!(major, Some(n) if n >= 14) {
        println!("cargo:warning=capture de fenêtre indisponible sans le SDK macOS 14 ou supérieur");
        return;
    }
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => return,
    };
    let dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let swift = Command::new("xcrun")
        .args(["--sdk", "macosx", "--find", "swiftc"])
        .output()
        .expect("swiftc");
    assert!(swift.status.success(), "swiftc introuvable");
    let swift = PathBuf::from(
        String::from_utf8(swift.stdout)
            .expect("chemin de swiftc")
            .trim(),
    );
    let runtime = swift
        .parent()
        .and_then(|bin| bin.parent())
        .expect("répertoire Swift")
        .join("lib/swift/macosx");
    let status = Command::new(&swift)
        .args([
            "-parse-as-library",
            "-emit-library",
            "-static",
            "-O",
            "-module-name",
            "InserWindowPicker",
        ])
        .arg("-sdk")
        .arg(xcrun("--show-sdk-path").expect("SDK macOS"))
        .arg("-target")
        .arg(format!("{arch}-apple-macos11.0"))
        .arg(SOURCE)
        .arg("-o")
        .arg(dir.join("libInserWindowPicker.a"))
        .status()
        .expect("compilation du sélecteur Swift");
    assert!(
        status.success(),
        "échec de compilation du sélecteur de fenêtre"
    );
    println!("cargo:rustc-cfg=inser_mac_picker");
    println!("cargo:rustc-link-search=native={}", dir.display());
    println!("cargo:rustc-link-search=native={}", runtime.display());
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-lib=static=InserWindowPicker");
    println!("cargo:rustc-link-lib=framework=CoreGraphics");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-arg=-Wl,-weak_framework,ScreenCaptureKit");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
}
