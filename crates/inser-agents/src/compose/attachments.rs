//! Pièces jointes du compositeur (port de `compose/attachments.ts`, AC-3.1) : les limites de
//! termorcharness (attachments.rs : 20 fichiers et 64 Mio décodés par message), vérifiées avant de
//! lire quoi que ce soit ; la lecture en URL data, ce que le harness reçoit ; et, dans le fil, la
//! liste de chemins que le harness ajoute au message (`into_prompt`) rendue en puces.
//!
//! Non repris : `draggingFiles` et `guardFileDrops` (garde du glisser-déposer de la webview) :
//! la vue GPUI gère elle-même le dépôt de fichiers.

use inser_core::i18n::tr;
use inser_core::tr_format;

use std::path::Path;

use super::drafts::DraftFile;

/// US24 : les pièces d'une preuve web (fiche, image finale, prise animée).
pub mod web_proof;

/// Limites d'un message : nombre de fichiers et octets décodés.
pub struct AttachmentLimits {
    pub files: usize,
    pub bytes: u64,
}

pub const ATTACHMENT_LIMITS: AttachmentLimits = AttachmentLimits { files: 20, bytes: 64 * 1024 * 1024 };

/// Une taille lisible : « 12 o », « 3,4 Kio », « 1,2 Mio ».
pub fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        return tr_format!("{bytes} B", "{bytes} o");
    }
    let (value, unit) =
        if bytes < 1024 * 1024 { (bytes as f64 / 1024.0, tr("KiB", "Kio")) } else { (bytes as f64 / (1024.0 * 1024.0), tr("MiB", "Mio")) };
    format!("{} {unit}", crate::zone::number(value, 0, 1))
}

/// Ce qui empêche de joindre `incoming` (tailles) à `attached` ; `None` : rien. Aucun fichier n'est lu.
pub fn limit_error(attached: &[u64], incoming: &[u64]) -> Option<String> {
    let count = attached.len() + incoming.len();
    if count > ATTACHMENT_LIMITS.files {
        return Some(tr_format!("Too many files. The limit is {} per message ({count} selected).", "Trop de fichiers : {} au plus par message ({count} avec ceux-ci).",
            ATTACHMENT_LIMITS.files
        ));
    }
    let total: u64 = attached.iter().chain(incoming).sum();
    if total > ATTACHMENT_LIMITS.bytes {
        return Some(tr_format!("Attachments exceed the {} limit per message ({} selected).", "Fichiers trop lourds : {} au plus par message ({} avec ceux-ci).",
            format_size(ATTACHMENT_LIMITS.bytes),
            format_size(total)
        ));
    }
    None
}

/// Un son qu'un modèle peut écouter tel quel, d'après son nom.
pub fn is_sound(name: &str) -> bool {
    let extension = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    extension.is_some_and(|e| ["wav", "mp3", "m4a", "ogg"].contains(&e.as_str()))
}

/// Le type MIME d'un nom de fichier, pour son URL data.
pub fn mime_of(name: &str) -> &'static str {
    let ext = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "md" | "log" => "text/plain",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "csv" => "text/csv",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// Encode en base64 standard (avec `=`).
pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Un fichier lu en URL data (ce que faisait `FileReader.readAsDataURL`).
pub fn draft_file(name: &str, bytes: &[u8]) -> DraftFile {
    let name = if name.is_empty() { tr("file", "fichier") } else { name };
    DraftFile {
        name: name.to_string(),
        size: bytes.len() as u64,
        content: format!("data:{};base64,{}", mime_of(name), base64(bytes)),
    }
}

/// Lit un fichier du disque en URL data ; l'erreur le nomme.
pub fn read_file(path: &Path) -> Result<DraftFile, String> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or(tr("file", "fichier"));
    std::fs::read(path).map(|bytes| draft_file(name, &bytes)).map_err(|e| tr_format!("Could not read {name} ({e})", "Lecture impossible : {name} ({e})"))
}

/// Lit `incoming` pour les joindre à `attached` : les limites d'abord (rien n'est lu au-delà),
/// puis chaque fichier ; un fichier illisible est nommé dans `errors`, les autres sont gardés.
/// `size_of` donne la taille d'un fichier sans le lire, `read` le lit.
pub fn read_files<F, T>(
    attached: &[DraftFile],
    incoming: &[F],
    size_of: impl Fn(&F) -> u64,
    read: impl Fn(&F) -> Result<T, String>,
) -> (Vec<T>, Vec<String>) {
    let sizes: Vec<u64> = attached.iter().map(|f| f.size).collect();
    let wanted: Vec<u64> = incoming.iter().map(&size_of).collect();
    if let Some(refused) = limit_error(&sizes, &wanted) {
        return (Vec::new(), vec![refused]);
    }
    let mut files = Vec::new();
    let mut errors = Vec::new();
    for f in incoming {
        match read(f) {
            Ok(file) => files.push(file),
            Err(e) => errors.push(e),
        }
    }
    (files, errors)
}

/// Un fichier listé par le harness dans un message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedFile {
    pub name: String,
    pub path: String,
}

// Le texte que garde le harness pour un message avec fichiers (attachments.rs `into_prompt`).
const FILES_AFTER_TEXT: &str = "\n\nFiles attached by the user, in the task folder:\n";
const FILES_ONLY: &str = "Look at the files attached by the user, in the task folder:\n";
/// Le dossier que le harness leur donne, sous son nom actuel puis l'ancien (fils d'avant).
const FILES_DIRS: [&str; 2] = [".orcharness-attachments/", ".termorcharness-attachments/"];

/// Le message de l'utilisateur et les fichiers que le harness y a listés ; sans liste reconnue,
/// le texte entier. Seule la dernière liste compte (le texte peut en citer une).
pub fn split_attachments(prompt: &str) -> (String, Vec<ListedFile>) {
    let whole = || (prompt.to_string(), Vec::new());
    let (text, list) = match prompt.rfind(FILES_AFTER_TEXT) {
        Some(at) if at > 0 => (&prompt[..at], &prompt[at + FILES_AFTER_TEXT.len()..]),
        _ => match prompt.strip_prefix(FILES_ONLY) {
            Some(list) => ("", list),
            None => return whole(),
        },
    };
    let list = list.trim_end_matches(['\r', '\n']);
    let mut files = Vec::new();
    for line in list.split('\n') {
        let Some(path) = line.strip_prefix("- ") else { return whole() };
        if !FILES_DIRS.iter().any(|dir| path.starts_with(dir)) {
            return whole();
        }
        let name = path.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(path);
        files.push(ListedFile { name: name.to_string(), path: path.to_string() });
    }
    if files.is_empty() { whole() } else { (text.to_string(), files) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sized(size: u64) -> u64 {
        size
    }

    // « tailles lisibles »
    #[test]
    fn format_size_readable() {
        assert_eq!(draft_file("", b"x").name, "file");
        assert_eq!(draft_file("fichier", b"x").name, "fichier");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || {
            assert_eq!(draft_file("", b"x").name, "fichier");
            assert_eq!(draft_file("file", b"x").name, "file");
            assert_eq!(format_size(3482), "3,4 Kio");
        });
        assert_eq!(format_size(12), "12 B");
        assert_eq!(format_size(3482), "3.4 KiB");
        assert_eq!(format_size(2048), "2 KiB");
        assert_eq!(format_size(64 * 1024 * 1024), "64 MiB");
        assert_eq!(format_size(1_258_291), "1.2 MiB");
    }

    // « limites de termorcharness : 20 fichiers, 64 Mio, avant toute lecture »
    #[test]
    fn limits_checked_before_reading() {
        assert_eq!(limit_error(&[], &[sized(10)]), None);
        assert_eq!(
            limit_error(&[1u64; 19], &[1, 1]).as_deref(),
            Some("Too many files. The limit is 20 per message (21 selected).")
        );
        assert_eq!(
            limit_error(&[ATTACHMENT_LIMITS.bytes], &[1]).as_deref(),
            Some("Attachments exceed the 64 MiB limit per message (64 MiB selected).")
        );
        assert_eq!(
            limit_error(&[60 * 1024 * 1024], &[5 * 1024 * 1024]).as_deref(),
            Some("Attachments exceed the 64 MiB limit per message (65 MiB selected).")
        );
    }

    // « lecture : un fichier illisible nommé, les autres gardés ; au-delà des limites rien n'est lu »
    #[test]
    fn read_files_keeps_readable_ones() {
        let incoming = vec![("a.txt", 3u64), ("b.txt", 3u64)];
        let (files, errors) = read_files(&[], &incoming, |f| f.1, |f| {
            if f.0 == "b.txt" { Err("Lecture impossible : b.txt".into()) } else { Ok(draft_file(f.0, b"abc")) }
        });
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].content, "data:text/plain;base64,YWJj");
        assert_eq!(errors, vec!["Lecture impossible : b.txt".to_string()]);
        let read = std::cell::Cell::new(0);
        let (files, errors) = read_files(&[], &[("x", 65 * 1024 * 1024u64)], |f| f.1, |f| {
            read.set(read.get() + 1);
            Ok(draft_file(f.0, b""))
        });
        assert!(files.is_empty());
        assert_eq!(errors.len(), 1);
        assert_eq!(read.get(), 0);
    }

    // « la liste du harness rendue en puces »
    #[test]
    fn split_attachments_reads_harness_list() {
        let (text, files) = split_attachments(
            "Lis ceci\n\nFiles attached by the user, in the task folder:\n- .termorcharness-attachments/b/notes.txt\n- .termorcharness-attachments/b/a.png\n",
        );
        assert_eq!(text, "Lis ceci");
        assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["notes.txt", "a.png"]);
        let (text, files) = split_attachments("Look at the files attached by the user, in the task folder:\n- .termorcharness-attachments/b/a.png");
        assert_eq!(text, "");
        assert_eq!(files[0].path, ".termorcharness-attachments/b/a.png");
        // Une ligne qui n'est pas un fichier joint : le texte entier.
        let (text, files) = split_attachments("Lis\n\nFiles attached by the user, in the task folder:\n- .orcharness-attachments/b/a.png");
        assert_eq!((text.as_str(), files[0].name.as_str()), ("Lis", "a.png"));
        let raw = "x\n\nFiles attached by the user, in the task folder:\n- ailleurs/a.png";
        assert_eq!(split_attachments(raw), (raw.to_string(), vec![]));
        assert_eq!(split_attachments("simple"), ("simple".to_string(), vec![]));
    }

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}
