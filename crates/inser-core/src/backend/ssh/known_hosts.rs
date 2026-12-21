//! Vérification des clés d'hôte contre `~/.ssh/known_hosts`.
//!
//! Formats pris en charge : noms en clair (`host`, `[host]:port`, listes
//! séparées par des virgules, jokers, négation) et noms hachés
//! (`|1|sel|hmac`, HMAC-SHA1 comme OpenSSH). Les lignes `@revoked` refusent la
//! clé ; les lignes `@cert-authority` sont ignorées (pas de certificats d'hôte
//! en v1).

use std::io::Write;
use std::path::Path;

use data_encoding::BASE64;
use hmac::{Hmac, KeyInit, Mac};
use russh::keys::ssh_key::{HashAlg, PublicKey};
use sha1::Sha1;

use super::config::patterns_match;

/// Résultat de la vérification.
#[derive(Debug, Clone, PartialEq)]
pub enum HostKeyStatus {
    /// La clé figure dans le fichier pour cet hôte.
    Known,
    /// Aucune clé de ce type n'est connue pour cet hôte.
    /// `other_types` : l'hôte est connu avec d'autres types de clé.
    Unknown { other_types: bool },
    /// Une autre clé du même type est enregistrée : possible attaque.
    Mismatch { line: usize },
    /// La clé est marquée `@revoked`.
    Revoked { line: usize },
}

/// Nom recherché dans le fichier : `host`, ou `[host]:port` hors port 22.
pub fn host_label(host: &str, port: u16) -> String {
    if port == 22 {
        host.to_string()
    } else {
        format!("[{host}]:{port}")
    }
}

/// Empreinte affichée : `SHA256:…`, comme OpenSSH.
pub fn fingerprint(key: &PublicKey) -> String {
    key.fingerprint(HashAlg::Sha256).to_string()
}

fn hashed_match(entry: &str, name: &str) -> bool {
    let Some(rest) = entry.strip_prefix("|1|") else {
        return false;
    };
    let Some((salt, hash)) = rest.split_once('|') else {
        return false;
    };
    let (Ok(salt), Ok(hash)) = (BASE64.decode(salt.as_bytes()), BASE64.decode(hash.as_bytes())) else {
        return false;
    };
    let Ok(mut mac) = <Hmac<Sha1> as KeyInit>::new_from_slice(&salt) else {
        return false;
    };
    mac.update(name.as_bytes());
    mac.verify_slice(&hash).is_ok()
}

fn hosts_match(field: &str, name: &str) -> bool {
    if field.starts_with("|1|") {
        return hashed_match(field, name);
    }
    let patterns: Vec<String> = field.split(',').map(str::to_string).collect();
    patterns_match(&patterns, name)
}

/// Vérifie `key` pour `host:port` d'après le contenu d'un fichier known_hosts.
pub fn check_text(text: &str, host: &str, port: u16, key: &PublicKey) -> HostKeyStatus {
    let name = host_label(host, port);
    let mut known = false;
    let mut mismatch = None;
    let mut other_types = false;
    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let mut first = fields.next().unwrap_or_default();
        let marker = if first.starts_with('@') {
            let marker = first;
            first = fields.next().unwrap_or_default();
            Some(marker)
        } else {
            None
        };
        let (Some(key_type), Some(blob)) = (fields.next(), fields.next()) else {
            continue;
        };
        if !hosts_match(first, &name) {
            continue;
        }
        let Ok(entry) = PublicKey::from_openssh(&format!("{key_type} {blob}")) else {
            continue;
        };
        let same_key = entry.key_data() == key.key_data();
        match marker {
            Some("@revoked") => {
                if same_key {
                    return HostKeyStatus::Revoked { line: line_no };
                }
            }
            Some(_) => {}
            None => {
                if same_key {
                    known = true;
                } else if entry.algorithm() == key.algorithm() {
                    mismatch.get_or_insert(line_no);
                } else {
                    other_types = true;
                }
            }
        }
    }
    // Une ligne qui correspond suffit (plusieurs clés valides possibles,
    // comme OpenSSH) ; sinon une clé différente du même type est une alerte.
    if known {
        HostKeyStatus::Known
    } else if let Some(line) = mismatch {
        HostKeyStatus::Mismatch { line }
    } else {
        HostKeyStatus::Unknown { other_types }
    }
}

/// Vérifie d'après le fichier `path` (absent : rien n'est connu).
pub fn check(path: &Path, host: &str, port: u16, key: &PublicKey) -> std::io::Result<HostKeyStatus> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(check_text(&text, host, port, key)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(HostKeyStatus::Unknown { other_types: false })
        }
        Err(e) => Err(e),
    }
}

/// Ajoute la clé pour `host:port` à la fin du fichier (créé au besoin, ainsi
/// que son dossier). Le nom est écrit en clair, comme `ssh` sans `HashKnownHosts`.
pub fn append(path: &Path, host: &str, port: u16, key: &PublicKey) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut openssh = key
        .to_openssh()
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    // Sans le commentaire éventuel de la clé.
    if let Some((kind, rest)) = openssh.split_once(' ') {
        let blob = rest.split(' ').next().unwrap_or(rest);
        openssh = format!("{kind} {blob}");
    }
    let needs_newline = std::fs::read(path)
        .map(|bytes| !bytes.is_empty() && !bytes.ends_with(b"\n"))
        .unwrap_or(false);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    if needs_newline {
        file.write_all(b"\n")?;
    }
    writeln!(file, "{} {openssh}", host_label(host, port))?;
    file.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::ssh_key::private::{Ed25519Keypair, KeypairData};
    use russh::keys::ssh_key::PrivateKey;

    pub(crate) fn ed25519(seed: u8) -> PublicKey {
        let pair = Ed25519Keypair::from_seed(&[seed; 32]);
        PrivateKey::new(KeypairData::Ed25519(pair), "")
            .unwrap()
            .public_key()
            .clone()
    }

    fn line(host: &str, key: &PublicKey) -> String {
        let text = key.to_openssh().unwrap();
        let mut parts = text.split(' ');
        format!("{host} {} {}", parts.next().unwrap(), parts.next().unwrap())
    }

    fn hashed(name: &str, salt: &[u8]) -> String {
        let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(salt).unwrap();
        mac.update(name.as_bytes());
        format!(
            "|1|{}|{}",
            BASE64.encode(salt),
            BASE64.encode(&mac.finalize().into_bytes())
        )
    }

    #[test]
    fn known_unknown_and_mismatch() {
        let good = ed25519(1);
        let other = ed25519(2);
        let text = format!(
            "# commentaire\n{}\n{}\n",
            line("example.com,alias", &good),
            line("[example.com]:2222", &other),
        );
        assert_eq!(check_text(&text, "example.com", 22, &good), HostKeyStatus::Known);
        assert_eq!(check_text(&text, "alias", 22, &good), HostKeyStatus::Known);
        // Même hôte, autre port : autre entrée.
        assert_eq!(check_text(&text, "example.com", 2222, &other), HostKeyStatus::Known);
        assert_eq!(
            check_text(&text, "example.com", 2222, &good),
            HostKeyStatus::Mismatch { line: 3 }
        );
        assert_eq!(
            check_text(&text, "example.com", 22, &other),
            HostKeyStatus::Mismatch { line: 2 }
        );
        assert_eq!(
            check_text(&text, "unknown.org", 22, &good),
            HostKeyStatus::Unknown { other_types: false }
        );
        // Une deuxième clé valide pour le même hôte n'est pas un conflit.
        let both = format!("{}\n{}\n", line("multi", &other), line("multi", &good));
        assert_eq!(check_text(&both, "multi", 22, &good), HostKeyStatus::Known);
    }

    #[test]
    fn hashed_wildcard_and_markers() {
        let key = ed25519(3);
        let wrong = ed25519(4);
        let text = format!(
            "{}\n{}\n@cert-authority *.corp {}\n",
            line(&hashed("hashed.example", b"0123456789abcdef0123"), &key),
            line(&hashed("[hashed.example]:2200", b"another-salt-value!!"), &key),
            line("x", &wrong).split_once(' ').unwrap().1,
        );
        assert_eq!(check_text(&text, "hashed.example", 22, &key), HostKeyStatus::Known);
        assert_eq!(check_text(&text, "hashed.example", 2200, &key), HostKeyStatus::Known);
        assert_eq!(
            check_text(&text, "hashed.example", 22, &wrong),
            HostKeyStatus::Mismatch { line: 1 }
        );
        assert_eq!(
            check_text(&text, "other.example", 22, &key),
            HostKeyStatus::Unknown { other_types: false }
        );
        // @cert-authority ne vaut pas clé connue.
        assert_eq!(
            check_text(&text, "a.corp", 22, &wrong),
            HostKeyStatus::Unknown { other_types: false }
        );

        let wild = format!("{}\n", line("*.example.org,!evil.example.org", &key));
        assert_eq!(check_text(&wild, "a.example.org", 22, &key), HostKeyStatus::Known);
        assert_eq!(
            check_text(&wild, "evil.example.org", 22, &key),
            HostKeyStatus::Unknown { other_types: false }
        );

        let revoked = format!("@revoked {}\n{}\n", line("*", &key), line("h", &key));
        assert_eq!(check_text(&revoked, "h", 22, &key), HostKeyStatus::Revoked { line: 1 });
    }

    #[test]
    fn append_then_known() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("known_hosts");
        let key = ed25519(5);
        assert_eq!(
            check(&path, "h", 2222, &key).unwrap(),
            HostKeyStatus::Unknown { other_types: false }
        );
        // Fichier existant sans fin de ligne : la nouvelle entrée va sur sa ligne.
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, line("before", &ed25519(6))).unwrap();
        append(&path, "h", 2222, &key).unwrap();
        assert_eq!(check(&path, "h", 2222, &key).unwrap(), HostKeyStatus::Known);
        assert_eq!(check(&path, "before", 22, &ed25519(6)).unwrap(), HostKeyStatus::Known);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.lines().nth(1).unwrap().starts_with("[h]:2222 ssh-ed25519 "));
        assert!(fingerprint(&key).starts_with("SHA256:"));
    }
}
