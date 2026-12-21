//! Masquage prudent des secrets reconnaissables d'un texte importé : clés à préfixe connu, jetons
//! JWT, valeur après `Bearer`, valeur d'une affectation dont le nom évoque un secret, blocs de clé
//! privée. Le reste du texte (espaces compris) est gardé tel quel. Mieux vaut masquer trop que
//! montrer un secret.

/// Marqueur technique, identique dans les deux langues (c'est du contenu, pas un libellé).
pub const REDACTED: &str = "[REDACTED]";

const PREFIXES: [&str; 22] = [
    "sk-", "sk_live_", "sk_test_", "rk_live_", "pk_live_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "glpat-",
    "xoxb-", "xoxp-", "xoxa-", "xoxs-", "AKIA", "ASIA", "AIza", "ya29.", "hf_", "npm_",
];

const SENSITIVE: [&str; 10] =
    ["password", "passwd", "secret", "token", "api_key", "apikey", "api-key", "access_key", "private_key", "credential"];

/// Le texte masqué et le nombre de secrets masqués.
pub fn redact(text: &str) -> (String, usize) {
    let (text, mut count) = private_keys(text);
    let mut out = String::with_capacity(text.len());
    let mut mask_next = false;
    let mut rest = text.as_str();
    while let Some(c) = rest.chars().next() {
        if separator(c) {
            out.push(c);
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let end = rest.find(separator).unwrap_or(rest.len());
        let token = &rest[..end];
        rest = &rest[end..];
        if mask_next && token.len() >= 6 {
            out.push_str(REDACTED);
            count += 1;
            mask_next = false;
            continue;
        }
        mask_next = false;
        if known_secret(token) {
            out.push_str(REDACTED);
            count += 1;
        } else if let Some((key, value)) = assignment(token) {
            out.push_str(key);
            if value.len() >= 6 {
                out.push_str(REDACTED);
                count += 1;
            } else if value.is_empty() {
                // `token="…"` : la valeur suit le guillemet.
                mask_next = true;
            } else {
                out.push_str(value);
            }
        } else {
            out.push_str(token);
            mask_next = token.eq_ignore_ascii_case("bearer") || token.eq_ignore_ascii_case("basic");
        }
    }
    (out, count)
}

fn separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';')
}

fn known_secret(token: &str) -> bool {
    let body = token.trim_end_matches(['.', '!', '?']);
    let charset = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '=' | '+' | '/'));
    let prefixed = PREFIXES.iter().any(|p| body.starts_with(p)) && body.len() >= 20 && charset(body);
    let jwt = body.starts_with("eyJ") && body.len() >= 30 && body.matches('.').count() == 2 && charset(body);
    prefixed || jwt
}

/// `NOM=valeur` ou `nom: valeur` dont le nom évoque un secret : (`NOM=`, `valeur`).
fn assignment(token: &str) -> Option<(&str, &str)> {
    let at = token.find(['=', ':'])?;
    if at == 0 {
        return None;
    }
    let key = token[..at].trim_start_matches(['-', '$']).to_ascii_lowercase();
    SENSITIVE.iter().any(|s| key.contains(s)).then(|| token.split_at(at + 1))
}

/// Remplace chaque bloc `-----BEGIN … PRIVATE KEY----- … -----END … PRIVATE KEY-----`.
fn private_keys(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut count = 0;
    let mut rest = text;
    while let Some(start) = rest.find("-----BEGIN ") {
        let label = start + "-----BEGIN ".len();
        let label_end = rest[label..].find("-----").map(|i| label + i);
        let Some(label_end) = label_end.filter(|&e| rest[label..e].ends_with("PRIVATE KEY")) else {
            out.push_str(&rest[..label]);
            rest = &rest[label..];
            continue;
        };
        out.push_str(&rest[..start]);
        out.push_str(REDACTED);
        count += 1;
        let body = label_end + "-----".len();
        // Sans fin de bloc, tout le reste est masqué.
        rest = match rest[body..].find("-----END ") {
            Some(i) => {
                let end_label = body + i + "-----END ".len();
                rest[end_label..].find("-----").map_or("", |j| &rest[end_label + j + "-----".len()..])
            }
            None => "",
        };
    }
    out.push_str(rest);
    (out, count)
}
