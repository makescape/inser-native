//! Trames du protocole LSP : en-têtes `Content-Length: N\r\n` (et
//! éventuellement `Content-Type`), ligne vide, puis N octets de JSON.

use crate::i18n::tr;
use crate::tr_format;

/// Corps refusé au-delà (un serveur fou ne doit pas épuiser la mémoire).
pub const MAX_BODY: usize = 64 * 1024 * 1024;
/// En-têtes refusés au-delà, faute de ligne vide.
const MAX_HEADER: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// En-têtes sans `Content-Length` valide.
    MissingLength,
    /// Ligne d'en-tête illisible.
    BadHeader(String),
    TooLarge(usize),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingLength => f.write_str(tr("Missing Content-Length header", "en-tête Content-Length absent")),
            Self::BadHeader(line) => write!(f, "{}", tr_format!("Invalid header: {line}", "en-tête illisible : {line}")),
            Self::TooLarge(n) => write!(f, "{}", tr_format!("Message too large ({n} bytes)", "message trop volumineux ({n} octets)")),
        }
    }
}

/// Recolle les trames d'un flux découpé arbitrairement.
#[derive(Debug, Default)]
pub struct Decoder {
    buf: Vec<u8>,
    /// Longueur du corps attendu, une fois ses en-têtes lus.
    body: Option<usize>,
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn parse_headers(block: &[u8]) -> Result<usize, FrameError> {
    let text = std::str::from_utf8(block).map_err(|_| FrameError::BadHeader(tr("Invalid UTF-8", "non UTF-8").into()))?;
    let mut length = None;
    for line in text.split("\r\n").filter(|l| !l.is_empty()) {
        let Some((name, value)) = line.split_once(':') else {
            return Err(FrameError::BadHeader(line.chars().take(80).collect()));
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            let n = value
                .trim()
                .parse::<usize>()
                .map_err(|_| FrameError::BadHeader(line.chars().take(80).collect()))?;
            length = Some(n);
        }
    }
    let length = length.ok_or(FrameError::MissingLength)?;
    if length > MAX_BODY {
        return Err(FrameError::TooLarge(length));
    }
    Ok(length)
}

impl Decoder {
    pub fn feed(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// Prochain corps complet ; `None` : il faut plus de données. Après une
    /// erreur, le bloc d'en-têtes fautif est jeté et la lecture reprend.
    pub fn next_frame(&mut self) -> Option<Result<Vec<u8>, FrameError>> {
        if self.body.is_none() {
            let Some(end) = find(&self.buf, b"\r\n\r\n") else {
                if self.buf.len() > MAX_HEADER {
                    self.buf.clear();
                    return Some(Err(FrameError::BadHeader(tr("Unterminated headers", "en-têtes sans fin").into())));
                }
                return None;
            };
            let parsed = parse_headers(&self.buf[..end]);
            self.buf.drain(..end + 4);
            match parsed {
                Ok(length) => self.body = Some(length),
                Err(e) => return Some(Err(e)),
            }
        }
        let length = self.body?;
        if self.buf.len() < length {
            return None;
        }
        self.body = None;
        let rest = self.buf.split_off(length);
        Some(Ok(std::mem::replace(&mut self.buf, rest)))
    }
}

/// Trame complète pour `body`.
pub fn encode(body: &[u8]) -> Vec<u8> {
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(decoder: &mut Decoder) -> Vec<Result<Vec<u8>, FrameError>> {
        std::iter::from_fn(|| decoder.next_frame()).collect()
    }

    #[test]
    fn split_and_merged_chunks() {
        let a = encode(br#"{"id":1}"#);
        let b = encode("{\"x\":\"é😀\"}".as_bytes());
        let mut stream = a.clone();
        stream.extend_from_slice(&b);

        // Octet par octet : chaque trame sort une fois complète.
        let mut decoder = Decoder::default();
        let mut got = Vec::new();
        for byte in &stream {
            decoder.feed(std::slice::from_ref(byte));
            got.extend(drain(&mut decoder));
        }
        assert_eq!(got, vec![Ok(br#"{"id":1}"#.to_vec()), Ok("{\"x\":\"é😀\"}".as_bytes().to_vec())]);

        // Tout d'un coup : deux trames.
        let mut decoder = Decoder::default();
        decoder.feed(&stream);
        assert_eq!(drain(&mut decoder).len(), 2);

        // Coupé au milieu des en-têtes puis du corps.
        let mut decoder = Decoder::default();
        decoder.feed(&stream[..7]);
        assert!(decoder.next_frame().is_none());
        decoder.feed(&stream[7..a.len() + 3]);
        assert_eq!(drain(&mut decoder).len(), 1);
        decoder.feed(&stream[a.len() + 3..]);
        assert_eq!(drain(&mut decoder).len(), 1);
    }

    #[test]
    fn content_type_and_case_insensitive_header() {
        let mut decoder = Decoder::default();
        decoder.feed(b"content-length: 2\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}");
        assert_eq!(decoder.next_frame(), Some(Ok(b"{}".to_vec())));
    }

    #[test]
    fn large_body() {
        let body = vec![b'a'; 5 * 1024 * 1024];
        let frame = encode(&body);
        let mut decoder = Decoder::default();
        for chunk in frame.chunks(64 * 1024) {
            decoder.feed(chunk);
        }
        assert_eq!(decoder.next_frame(), Some(Ok(body)));
        assert!(decoder.next_frame().is_none());
    }

    #[test]
    fn malformed_headers_are_skipped() {
        let mut decoder = Decoder::default();
        decoder.feed(b"Content-Type: x\r\n\r\n");
        decoder.feed(b"Content-Length: abc\r\n\r\n");
        decoder.feed(b"garbage\r\n\r\n");
        decoder.feed(&encode(b"{}"));
        let got = drain(&mut decoder);
        assert_eq!(got[0], Err(FrameError::MissingLength));
        assert!(matches!(got[1], Err(FrameError::BadHeader(_))));
        assert!(matches!(got[2], Err(FrameError::BadHeader(_))));
        assert_eq!(got[3], Ok(b"{}".to_vec()));
        assert_eq!(got.len(), 4);

        let mut decoder = Decoder::default();
        decoder.feed(format!("Content-Length: {}\r\n\r\n", MAX_BODY + 1).as_bytes());
        assert_eq!(decoder.next_frame(), Some(Err(FrameError::TooLarge(MAX_BODY + 1))));

        // En-têtes interminables : rejetés sans tout garder en mémoire.
        let mut decoder = Decoder::default();
        decoder.feed(&vec![b'x'; MAX_HEADER + 1]);
        assert!(matches!(decoder.next_frame(), Some(Err(FrameError::BadHeader(_)))));
        decoder.feed(&encode(b"[]"));
        assert_eq!(decoder.next_frame(), Some(Ok(b"[]".to_vec())));
    }
}
