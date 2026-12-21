//! Essai de la reprise sans toucher aux vraies données : lit (sur une copie) la webview
//! donnée et écrit dans un dossier de données de test.
//! `cargo run -p inser-migrate --example tauri_import -- <EBWebView\Default> <dossier cible>`
fn main() {
    let mut args = std::env::args_os().skip(1);
    let (Some(webview), Some(data)) = (args.next(), args.next()) else {
        eprintln!("usage : tauri_import <EBWebView/Default> <dossier de données de test>");
        std::process::exit(2);
    };
    let report = inser_migrate::import_from(webview.as_ref(), data.as_ref(), &std::env::temp_dir());
    println!("{report}");
}
