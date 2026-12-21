//! Chemins ⇄ URI `file://` pour les serveurs de langage.
//!
//! La forme se déduit du chemin lui-même : `C:\…` ou `\\serveur\partage\…`
//! (Windows local) ou `/…` (POSIX, local hors Windows ou distant). Même règle
//! que `src/lsp/uri.ts` côté frontend.

/// Octets laissés tels quels : non réservés (RFC 3986) et `/`.
fn keep(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte)
}

fn encode(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for &byte in path.as_bytes() {
        if keep(byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg_attr(not(test), allow(dead_code))]
fn decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = text.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn drive_letter(path: &str) -> Option<char> {
    let mut chars = path.chars();
    let letter = chars.next().filter(char::is_ascii_alphabetic)?;
    (chars.next() == Some(':') && matches!(chars.next(), None | Some('\\') | Some('/'))).then_some(letter)
}

pub fn path_to_uri(path: &str) -> String {
    if let Some(unc) = path.strip_prefix("\\\\") {
        // \\serveur\partage\dossier → file://serveur/partage/dossier
        let unc = unc.replace('\\', "/");
        let (host, rest) = unc.split_once('/').unwrap_or((&unc, ""));
        return format!("file://{}/{}", encode(host), encode(rest));
    }
    if let Some(letter) = drive_letter(path) {
        let rest = path[2..].replace('\\', "/");
        let rest = if rest.is_empty() { "/".to_string() } else { rest };
        return format!("file:///{}:{}", letter.to_ascii_uppercase(), encode(&rest));
    }
    format!("file://{}", encode(path))
}

/// Chemin d'une URI `file://` (`None` pour un autre schéma ou une URI invalide).
/// L'hôte n'en a pas besoin (le frontend décode les siennes) : gardé pour la
/// symétrie et les tests, qui fixent la règle commune.
#[cfg_attr(not(test), allow(dead_code))]
pub fn uri_to_path(uri: &str) -> Option<String> {
    let scheme_end = uri.find("://")?;
    if !uri[..scheme_end].eq_ignore_ascii_case("file") {
        return None;
    }
    let rest = &uri[scheme_end + 3..];
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let path = decode(path)?;
    if !authority.is_empty() && !authority.eq_ignore_ascii_case("localhost") {
        let host = decode(authority)?;
        return Some(format!("\\\\{host}{}", path.replace('/', "\\")));
    }
    // /c:/x ou /C:/x → C:\x
    if let Some(after) = path.strip_prefix('/') {
        if let Some(letter) = drive_letter(after) {
            let tail = after[2..].replace('/', "\\");
            let tail = if tail.is_empty() { "\\".to_string() } else { tail };
            return Some(format!("{}:{tail}", letter.to_ascii_uppercase()));
        }
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_drive_paths() {
        assert_eq!(path_to_uri(r"C:\Users\kev\src\main.rs"), "file:///C:/Users/kev/src/main.rs");
        assert_eq!(path_to_uri(r"c:\a b\é#1%.rs"), "file:///C:/a%20b/%C3%A9%231%25.rs");
        assert_eq!(path_to_uri(r"D:\"), "file:///D:/");
        assert_eq!(uri_to_path("file:///C:/Users/kev/src/main.rs").unwrap(), r"C:\Users\kev\src\main.rs");
        // Formes rendues par les serveurs : lettre minuscule, `:` encodé.
        assert_eq!(uri_to_path("file:///c%3A/a%20b/%C3%A9%231%25.rs").unwrap(), r"C:\a b\é#1%.rs");
        assert_eq!(uri_to_path("file:///d:/").unwrap(), r"D:\");
        assert_eq!(uri_to_path("FILE://localhost/C:/x").unwrap(), r"C:\x");
    }

    #[test]
    fn unc_paths() {
        assert_eq!(path_to_uri(r"\\srv\partage\mon dossier\a.ts"), "file://srv/partage/mon%20dossier/a.ts");
        assert_eq!(uri_to_path("file://srv/partage/mon%20dossier/a.ts").unwrap(), r"\\srv\partage\mon dossier\a.ts");
    }

    #[test]
    fn posix_paths() {
        assert_eq!(path_to_uri("/home/u/my app/ünï 😀.py"), "file:///home/u/my%20app/%C3%BCn%C3%AF%20%F0%9F%98%80.py");
        assert_eq!(uri_to_path("file:///home/u/my%20app/%C3%BCn%C3%AF%20%F0%9F%98%80.py").unwrap(), "/home/u/my app/ünï 😀.py");
        assert_eq!(path_to_uri("/"), "file:///");
        assert_eq!(uri_to_path("file:///").unwrap(), "/");
        // Chemin POSIX qui ressemble à un lecteur ? Non : `/c` sans `:`.
        assert_eq!(uri_to_path("file:///c/x").unwrap(), "/c/x");
        assert_eq!(uri_to_path("file:///tmp/a?query#frag").unwrap(), "/tmp/a");
    }

    #[test]
    fn round_trips_and_rejects() {
        for path in [
            r"C:\Program Files\x (86)\[a]{b}.ts",
            r"E:\données\naïve\日本.rs",
            "/srv/a+b/c,d;e=f@g$h&i'j.go",
            "/home/u/50%.txt",
            r"\\nas\share\x y",
        ] {
            assert_eq!(uri_to_path(&path_to_uri(path)).as_deref(), Some(path), "{path}");
        }
        assert_eq!(uri_to_path("untitled:Untitled-1"), None);
        assert_eq!(uri_to_path("https://example.com/a"), None);
        assert_eq!(uri_to_path("file:///bad%zz"), None);
        assert_eq!(uri_to_path("file:///bad%C3"), None);
    }
}
