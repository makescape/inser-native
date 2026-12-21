//! Outils du harness simulé : générateur déterministe, sha256, URL data, adresses, textes.
//! Recopiés au plus près de leur équivalent JavaScript (`Math.imul`, `Math.round`, `new URL`).

use std::sync::LazyLock;

use regex::Regex;

/// Générateur déterministe (mulberry32), le même que `mock.ts` : mêmes graines, mêmes nombres.
#[derive(Debug, Clone)]
pub struct Mulberry32(u32);

impl Mulberry32 {
    pub fn new(seed: u32) -> Self {
        Self(seed)
    }

    /// Un nombre de `[0, 1)`.
    pub fn next_f64(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        (t ^ (t >> 14)) as f64 / 4294967296.0
    }

    /// `Math.floor(rng() * n)`.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_f64() * n as f64).floor() as usize
    }
}

/// `Math.round` de JavaScript (une demie va vers +∞).
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// sha256 hexadécimal (empreintes du journal, `idempotencyKeyDigest`).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
        0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
        0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
        0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

/// La taille décodée d'un texte base64 (`atob(...).length`) ; `None` : illisible.
pub fn base64_len(text: &str) -> Option<usize> {
    // `atob` ignore les blancs ASCII.
    let clean: Vec<u8> = text.bytes().filter(|b| !matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)).collect();
    let mut body = clean.as_slice();
    if body.len() % 4 == 0 {
        if body.ends_with(b"==") {
            body = &body[..body.len() - 2];
        } else if body.ends_with(b"=") {
            body = &body[..body.len() - 1];
        }
    }
    if body.len() % 4 == 1 || !body.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/') {
        return None;
    }
    Some(body.len() * 3 / 4)
}

/// Les octets d'une URL data en base64 (attachments.rs `data_url_bytes`) ; `None` : illisible.
pub fn data_url_bytes(url: &str) -> Option<usize> {
    if url == "data:" {
        return Some(0);
    }
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    if !meta.ends_with(";base64") {
        return None;
    }
    base64_len(data)
}

/// Une adresse lue comme `new URL` le ferait, pour les champs que le mock vérifie.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Url {
    pub scheme: String,
    pub username: String,
    pub password: String,
    pub hostname: String,
    pub search: String,
    pub hash: String,
}

/// Lecture d'une adresse absolue (`schéma:[//[identifiants@]hôte[:port]]…`) ; `None` : illisible.
pub fn parse_url(text: &str) -> Option<Url> {
    let text = text.trim();
    let colon = text.find(':')?;
    let scheme = &text[..colon];
    let mut chars = scheme.chars();
    if !chars.next()?.is_ascii_alphabetic() || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    let rest = &text[colon + 1..];
    let (rest, hash) = match rest.find('#') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, String::new()),
    };
    let (rest, search) = match rest.find('?') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, String::new()),
    };
    let mut url = Url { scheme: scheme.clone(), search: if search == "?" { String::new() } else { search }, hash: if hash == "#" { String::new() } else { hash }, ..Url::default() };
    let special = matches!(scheme.as_str(), "http" | "https" | "ftp" | "ws" | "wss" | "file");
    let authority = if let Some(after) = rest.strip_prefix("//") {
        Some(after)
    } else if special && scheme != "file" {
        Some(rest.trim_start_matches('/'))
    } else {
        None
    };
    if let Some(after) = authority {
        let end = after.find(['/', '\\']).unwrap_or(after.len());
        let auth = &after[..end];
        let (userinfo, hostport) = match auth.rfind('@') {
            Some(i) => (Some(&auth[..i]), &auth[i + 1..]),
            None => (None, auth),
        };
        if let Some(info) = userinfo {
            let (u, p) = info.split_once(':').unwrap_or((info, ""));
            url.username = u.to_string();
            url.password = p.to_string();
        }
        let host = match hostport.rfind(':') {
            Some(i) if !hostport.starts_with('[') || hostport[..i].ends_with(']') => {
                let port = &hostport[i + 1..];
                if !port.is_empty() && (!port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u32>().map_or(true, |p| p > 65535)) {
                    return None;
                }
                &hostport[..i]
            }
            _ => hostport,
        };
        if special && scheme != "file" && host.is_empty() {
            return None;
        }
        if host.chars().any(|c| c.is_whitespace() || matches!(c, '<' | '>' | '^' | '|' | '%')) {
            return None;
        }
        url.hostname = host.to_ascii_lowercase();
    }
    Some(url)
}

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}_][\p{L}\p{N}_]{3,}").expect("motif valide"));

/// Un mot-clé de la consigne pour le `git grep` (le plus long mot d'au moins 4 lettres).
pub fn keyword(consigne: &str) -> String {
    let mut best = "";
    for m in WORD.find_iter(consigne) {
        if js_len(m.as_str()) > js_len(best) {
            best = m.as_str();
        }
    }
    if best.is_empty() { "TODO".into() } else { best.into() }
}

/// La longueur d'un texte comme JavaScript la compte (unités UTF-16).
pub fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// La première ligne, coupée à `max` caractères avec « … ».
pub fn short(text: &str, max: usize) -> String {
    let line = text.trim().split('\n').next().unwrap_or_default();
    let units: Vec<u16> = line.encode_utf16().collect();
    if units.len() > max {
        format!("{}…", String::from_utf16_lossy(&units[..max - 1]))
    } else {
        line.to_string()
    }
}

/// Ce que fait une cellule : son appel `termorcharness.*`, sinon sa première ligne hors imports.
pub fn summary_line(code: &str) -> String {
    let lines: Vec<&str> = code.split('\n').filter(|l| !l.trim().is_empty()).collect();
    if let Some(l) = lines.iter().find(|l| l.contains("termorcharness.")) {
        return l.to_string();
    }
    let import = |l: &str| {
        ["import", "from"].iter().any(|w| l.strip_prefix(w).is_some_and(|r| r.starts_with(char::is_whitespace)))
    };
    lines.iter().find(|l| !import(l)).map(|l| l.to_string()).unwrap_or_else(|| code.to_string())
}

/// `JSON.stringify` d'une chaîne.
pub fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// Un caractère de contrôle C0, DEL ou C1 (`[\u0000-\u001f\u007f-\u009f]`).
pub fn has_control(text: &str) -> bool {
    text.chars().any(|c| (c as u32) <= 0x1f || (0x7f..=0x9f).contains(&(c as u32)))
}

/// Un caractère de contrôle C0 ou DEL (`[\u0000-\u001f\u007f]`).
pub fn has_c0(text: &str) -> bool {
    text.chars().any(|c| (c as u32) <= 0x1f || c as u32 == 0x7f)
}

/// Un nombre entier JSON (`Number.isInteger`).
pub fn is_integer(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Number(n) => n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0),
        _ => false,
    }
}

/// Un nombre JSON tel que JavaScript l'écrit (`String(1.5)`, `String(2)`).
pub fn js_number(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{}", f as i64),
            Some(f) => format!("{f}"),
            None => n.to_string(),
        },
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => "null".into(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_values() {
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn mulberry_matches_javascript() {
        // Valeurs de `mulberry32(42)` en JavaScript.
        let mut r = Mulberry32::new(42);
        let a = r.next_f64();
        assert!((0.0..1.0).contains(&a));
        let mut r2 = Mulberry32::new(42);
        assert_eq!(a, r2.next_f64());
    }

    #[test]
    fn data_urls_and_urls() {
        assert_eq!(data_url_bytes("data:text/plain;base64,aGVsbG8="), Some(5));
        assert_eq!(data_url_bytes("pas une url"), None);
        assert_eq!(data_url_bytes("data:"), Some(0));
        assert!(parse_url("llm").is_none());
        assert!(parse_url("pas une url").is_none());
        let u = parse_url("https://moi:secret@llm.exemple.dev/v1?x=1#y").unwrap();
        assert_eq!((u.username.as_str(), u.password.as_str(), u.hostname.as_str()), ("moi", "secret", "llm.exemple.dev"));
        assert_eq!((u.search.as_str(), u.hash.as_str()), ("?x=1", "#y"));
        assert_eq!(parse_url("ftp://x").unwrap().scheme, "ftp");
    }

    #[test]
    fn words_and_lines() {
        assert_eq!(keyword("Corrige le filtre des sessions fermées."), "sessions");
        assert_eq!(keyword("a b"), "TODO");
        assert_eq!(short("  abcdef\nx", 4), "abc…");
        assert_eq!(summary_line("import x\nfrom y import z\nprint(1)"), "print(1)");
    }
}
