//! Le masquage des secrets reconnaissables, commun à tout ce qui sort d'un fil ou d'un fichier :
//! extraits joints à un message, fil partagé, version partagée, fil lu sur un appareil associé.
//!
//! Il reconnaît des formats : clés privées, jetons à préfixe connu, en-têtes d'autorisation, adresses
//! avec identifiants, webhooks, et valeurs données à un nom de secret, en anglais et en français. Dans
//! une phrase (« le mot de passe de la base est … »), la valeur doit mêler lettres et chiffres, sur
//! huit caractères au moins ([`singular`]). Il **ne reconnaît pas** un mot de passe fait de simples
//! mots, un secret que rien ne nomme, un nom de client ou du code privé : ce qui part se relit
//! toujours. Dans le doute, une valeur est masquée.

use std::borrow::Cow;
use std::sync::LazyLock;

use regex::{Captures, Regex};

/// Ce qui remplace une valeur sensible.
pub const MASK: &str = "***";

/// Espaces d'une ligne, insécables compris : le français en met un avant « : ».
const S: &str = r"[ \t\x{a0}\x{202f}]";

/// Ce qui nomme un secret.
const NAMES: &str = concat!(
    r"token|secret|passwd|password|passphrase|pwd|api[_\-]?key|authorization|credentials?|private[_\-]?key",
    r"|access[_\-]?key|session[_\-]?key|[_\-]pass\b|mdp\b|jeton\b",
    r"|mot[ \x{a0}_\-]de[ \x{a0}_\-]passe|cl[ée][ \x{a0}_\-](?:d['’])?api"
);

fn pattern(text: &str) -> Regex {
    Regex::new(&text.replace("{S}", S).replace("{NAMES}", NAMES)).unwrap()
}

static PEM: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?s)(-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----)(.*?)",
        r"(-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)"
    ))
});
static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_\-]{20,}",
        r"|xox[abeprs]-[A-Za-z0-9\-]{10,}|xapp-[A-Za-z0-9\-]{10,}|sk-[A-Za-z0-9_\-]{16,}",
        r"|[rs]k_(?:live|test)_[A-Za-z0-9]{10,}|whsec_[A-Za-z0-9+/=]{16,}|(?:AKIA|ASIA)[A-Z0-9]{16}",
        r"|AIza[A-Za-z0-9_\-]{30,}|ya29\.[A-Za-z0-9_\-]{20,}|npm_[A-Za-z0-9]{30,}|hf_[A-Za-z0-9]{30,}",
        r"|pypi-[A-Za-z0-9_\-]{30,}|dop_v1_[a-f0-9]{32,}|AGE-SECRET-KEY-1[A-Z0-9]{30,}",
        r"|SG\.[A-Za-z0-9_\-]{16,}\.[A-Za-z0-9_\-]{16,}",
        r"|eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,})"
    ))
});
/// Le chemin de ces adresses est le secret.
static WEBHOOK: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?i)(https://hooks\.slack\.com/(?:services|workflows|triggers)/",
        r#"|https://(?:[a-z]+\.)?discord(?:app)?\.com/api/(?:v\d+/)?webhooks/)([^\s"'<>()\[\]`*]+)"#
    ))
});
/// `schéma://nom:motdepasse@hôte`.
static URL_PASSWORD: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"(?i)\b([a-z][a-z0-9+.\-]*://[^\s/:@"'<>`]*:)([^\s/@"'<>`]+)@"#));
/// Paramètres signés ou secrets d'une adresse, dont le nom seul ne dit rien hors d'elle.
static URL_QUERY: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?i)([?&](?:key|sig|signature|x-amz-signature|x-amz-security-token|x-goog-signature)=)",
        r#"([^&\s"'<>#`)\]]+)"#
    ))
});
static SCHEME: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r#"(?i)(authorization\\?["'`*]{0,3}{S}*[:=]{S}*\\?["'`]?(?:basic|token|api-?key|digest){S}+)"#,
        r#"([^\s"',;`\\]{6,})"#
    ))
});
static BEARER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\b(bearer|basic)({S}+)([A-Za-z0-9._~+/\-]{8,}=*)"));
static CURL_USER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#"(\bcurl\b[^\r\n]*?\s(?:-u|--user)[ =]?["']?[^\s:"'`]+:)([^\s"'`]+)"#));
/// `--password valeur` : l'option et sa valeur séparées par un espace.
static FLAG: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?i)(--?[a-z0-9\-]*(?:token|secret|passwd|password|passphrase|api-?key|access-?key){S}+)",
        r#"("[^"\r\n]+"|'[^'\r\n]+'|[^\s"'`\-][^\s"'`]{5,})"#
    ))
});
/// `NOM=valeur`, `nom: valeur`, `"nom": "valeur"`, `**Nom** : valeur`, « le nom est : valeur ». La mise en forme passée après
/// le séparateur s'arrête avant [`MASK`] : masquer deux fois ne prend jamais le mot suivant.
static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r#"(?i)([A-Za-z0-9_.\-]*(?:{NAMES})[A-Za-z0-9_.\-]*\\?["'`*]{0,3}(?:{S}+(?:est|is))?{S}*(?::=|=>|={1,3}|:)(?:\*\*{S}*`{0,3}|{S}*(?:\*\*|\*|`{1,3})?))"#,
        r#"("(?:\\.|[^"\r\n\\])*(?:"|$)|'(?:\\.|[^'\r\n\\])*(?:'|$)|\\["'][^"'\r\n]*|[^\s"',;`*:=][^\s"',;`]*)"#
    ))
});

/// Un nom de secret dans une phrase, où des mots le séparent de sa valeur.
static NAMED: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)({NAMES}|(?:mots|phrase){S}de{S}passe)[A-Za-z0-9_.\-]*"));

/// Après un nom de secret, on cherche sa valeur sur autant de mots au plus.
const REACH: usize = 10;

/// Des mots qui suivent un nom de secret sans en être un : état, type, schéma d'autorisation, et le
/// premier mot d'une phrase (« **Secrets** : le masquage… »).
const PLAIN: &[&str] = &[
    "true", "false", "null", "none", "undefined", "required", "optional", "bearer", "basic", "token", "apikey",
    "api-key", "digest", "string", "str", "&str", "boolean", "bool", "a", "an", "the", "it", "its", "each", "every",
    "no", "not", "any", "le", "la", "les", "un", "une", "des", "il", "elle", "on", "ce", "en", "pas", "aucun", "aucune",
];

fn plain(name: &str, value: &str) -> bool {
    let word = value.trim_end_matches(|c: char| !c.is_ascii_alphanumeric()).to_ascii_lowercase();
    // `max_tokens=4096`, « tokens : 15 530 » : une mesure.
    let measure = || name.to_ascii_lowercase().contains("tokens") && value.chars().all(|c| c.is_ascii_digit() || ".,_".contains(c));
    // `-v "$PWD":/src` : le dossier courant du shell.
    let folder = || name.starts_with("PWD") && value.starts_with(['/', '$', '.', '~']);
    PLAIN.contains(&word.as_str()) || measure() || folder()
}

/// Une valeur déjà masquée, ici, par le moteur (`[secret expurgé]`) ou à l'import (`[REDACTED]`).
fn hidden(value: &str, with: &str) -> bool {
    let marked = |mark: &str| value.get(..mark.len()).is_some_and(|start| start.eq_ignore_ascii_case(mark));
    value.starts_with(with) || [MASK, "[secret", "[redacted"].into_iter().any(marked)
}

/// « a basic implementation » : un mot, pas des identifiants en base64.
fn wordlike(value: &str) -> bool {
    value.chars().skip(1).all(|c| c.is_ascii_lowercase() || matches!(c, '-' | '.'))
}

/// Où est la valeur dans la suite d'un nom de secret : « de la base est : X », « for the demo is X », ou
/// « X » aussitôt après un mot de passe (`direct`). Seul le mot qui suit « est » ou « : » compte, et
/// la phrase s'arrête à sa ponctuation.
fn spoken(rest: &str, mut ready: bool) -> Option<std::ops::Range<usize>> {
    // `secret/essai.json`, `token()`, `Token<T>` : un chemin ou du code.
    if rest.starts_with(['/', '(', '<', '[', '{', '?']) {
        return None;
    }
    let code = |word: &str| word.contains("://") || word.contains(['(', ')', '<', '{', '[', '"', '\\']);
    let quotes = |c: char| matches!(c, '"' | '\'' | '`' | '*' | '«' | '»' | '“' | '”');
    let around = |c: char| quotes(c) || matches!(c, '(' | ')' | '[' | ']' | ',' | ';' | '.' | '!' | '?' | ':' | '=');
    let mut from = 0;
    for _ in 0..REACH {
        let start = from + rest[from..].find(|c: char| !c.is_whitespace() || c == '\n')?;
        let end = rest[start..].find(char::is_whitespace).map_or(rest.len(), |n| start + n);
        let word = &rest[start..end];
        let core = word.trim_matches(around);
        if ready && singular(core) && !code(core) && !ticket(core) {
            let at = start + word.find(core)?;
            return Some(at..at + core.len());
        }
        let bare = word.trim_end_matches(quotes);
        if bare.ends_with(['.', '!', '?', ',', ';']) || word.is_empty() {
            return None;
        }
        let verb = ["est", "is", "vaut", "sera", "sont", "are", "c'est", "c’est"].contains(&core.to_lowercase().as_str());
        // De la mise en forme seule (« ** », « « ») ne sépare rien.
        let compared = ["==", "!=", "<=", ">=", "::"].iter().any(|sign| bare.ends_with(sign));
        ready = verb || (bare.ends_with([':', '=']) && !compared) || (ready && core.is_empty());
        from = end;
    }
    None
}

/// Un numéro de ticket (`DEV-INS-12`) a l'air d'un secret, sans en être un.
pub fn ticket(word: &str) -> bool {
    word.rsplit_once('-').is_some_and(|(name, number)| {
        number.bytes().all(|b| b.is_ascii_digit()) && name.bytes().all(|b| b.is_ascii_uppercase() || b == b'-')
    })
}

/// Masque `text` et ajoute à `found` chaque valeur retirée, sans ses guillemets.
fn mask_into(text: &str, with: &str, found: &mut Vec<String>) -> String {
    let text = PEM.replace_all(text, |c: &Captures| {
        found.push(String::new());
        format!("{}\n{with}\n{}", &c[1], &c[3])
    });
    let text = TOKEN.replace_all(&text, |c: &Captures| {
        found.push(c[0].to_owned());
        with.to_owned()
    });
    let mut text = text.into_owned();
    // Un repère, la valeur, puis la suite telle quelle.
    for (pattern, after) in [(&*WEBHOOK, ""), (&*URL_PASSWORD, "@"), (&*URL_QUERY, ""), (&*SCHEME, ""), (&*CURL_USER, "")] {
        text = pattern
            .replace_all(&text, |c: &Captures| {
                // Déjà masquée, marque entamée comprise : l'adresse s'arrête avant « ] ».
                if hidden(&c[2], with) || with.starts_with(&c[2]) {
                    return c[0].to_owned();
                }
                found.push(c[2].to_owned());
                format!("{}{with}{after}", &c[1])
            })
            .into_owned();
    }
    let text = BEARER.replace_all(&text, |c: &Captures| {
        if c[1].eq_ignore_ascii_case("basic") && wordlike(&c[3]) {
            return c[0].to_owned();
        }
        found.push(c[3].to_owned());
        format!("{}{}{with}", &c[1], &c[2])
    });
    let mut value_of = |c: &Captures| {
        let raw = &c[2];
        let quote = raw.chars().next().filter(|ch| matches!(ch, '\'' | '"'));
        let value = raw.trim_matches(|ch| matches!(ch, '\'' | '"' | '\\'));
        if hidden(value, with) || (quote.is_some() && value.is_empty()) || plain(&c[1], value) {
            return c[0].to_owned();
        }
        found.push(value.to_owned());
        if raw.starts_with('\\') {
            // Guillemets échappés d'un JSON écrit dans une chaîne : `\"valeur\`.
            let end = if raw.ends_with('\\') { "\\" } else { "" };
            return format!("{}{}{with}{end}", &c[1], &raw[..raw.len().min(2)]);
        }
        match quote {
            Some(q) => format!("{}{q}{with}{q}", &c[1]),
            None => format!("{}{with}", &c[1]),
        }
    };
    let text = FLAG.replace_all(&text, &mut value_of);
    let text = ASSIGN.replace_all(&text, &mut value_of);
    // Le reste se lit comme une phrase.
    let (mut out, mut done) = (String::with_capacity(text.len()), 0);
    for name in NAMED.captures_iter(&text) {
        let (whole, end) = (&name[0], name.get(0).map_or(0, |m| m.end()));
        if end <= done || whole.ends_with('.') {
            continue;
        }
        let said = name[1].to_lowercase();
        let direct = whole.len() == name[1].len() && ["pass", "pwd", "mdp"].iter().any(|n| said.contains(n));
        if let Some(value) = spoken(&text[end..], direct) {
            let value = end + value.start..end + value.end;
            out.push_str(&text[done..value.start]);
            out.push_str(with);
            found.push(text[value.clone()].to_owned());
            done = value.end;
        }
    }
    out.push_str(&text[done..]);
    out
}

/// Masque les valeurs qui se lisent comme des secrets. Rend le texte et le nombre de valeurs masquées.
pub fn mask(text: &str) -> (String, usize) {
    let mut found = Vec::new();
    let text = mask_into(text, MASK, &mut found);
    (text, found.len())
}

/// Assez singulière pour être cherchée ailleurs : une valeur courte ou un simple mot y ferait des
/// trous dans des phrases ordinaires.
pub fn singular(value: &str) -> bool {
    value.len() >= 8
        && !value.contains(char::is_whitespace)
        && value.bytes().any(|b| b.is_ascii_digit())
        && value.bytes().any(|b| b.is_ascii_alphabetic())
}

/// Masque des textes qui partent ensemble, chaque valeur remplacée par `with`. Une valeur reconnue
/// dans l'un est aussi retirée des autres, où rien ne la signalerait : l'agent qui répète un mot de
/// passe donné plus haut, le titre qui reprend la première consigne.
pub fn mask_together(texts: &[&str], with: &str) -> Vec<(String, usize)> {
    together(texts, with, &mut Vec::new())
}

/// Retire aussi les valeurs de `known`, et y ajoute celles reconnues ici.
fn together(texts: &[&str], with: &str, known: &mut Vec<String>) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    let mut masked: Vec<(String, usize)> = texts
        .iter()
        .map(|text| {
            let before = found.len();
            let text = mask_into(text, with, &mut found);
            (text, found.len() - before)
        })
        .collect();
    // La ponctuation d'une phrase ne fait pas partie de la valeur.
    let ends = |c: char| matches!(c, '.' | '!' | '?' | ':' | ')' | ']' | '}' | '*');
    known.extend(found.iter().map(|v| v.trim_end_matches(ends)).filter(|v| singular(v)).map(str::to_owned));
    known.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    known.dedup();
    for (text, count) in &mut masked {
        for value in known.iter() {
            let times = text.matches(value.as_str()).count();
            if times > 0 {
                *count += times;
                *text = text.replace(value.as_str(), with);
            }
        }
    }
    masked
}

/// [`mask_together`], les séquences de contrôle retirées d'abord : un code de couleur au milieu d'un
/// jeton le cacherait au masqueur. Un texte qui n'en a pas garde tout, fins de ligne comprises.
pub fn mask_clean(texts: &[&str], with: &str) -> Vec<(String, usize)> {
    mask_known(texts, with, &mut Vec::new())
}

/// [`mask_clean`] pour des textes d'un même ensemble qui ne partent pas en même temps : `known` porte
/// de l'un à l'autre les valeurs reconnues, retirées partout.
pub fn mask_known(texts: &[&str], with: &str, known: &mut Vec<String>) -> Vec<(String, usize)> {
    let hidden = |c: char| c.is_control() && !matches!(c, '\n' | '\r' | '\t');
    let clean: Vec<Cow<'_, str>> =
        texts.iter().map(|t| if t.contains(hidden) { strip_controls(t).into() } else { Cow::Borrowed(*t) }).collect();
    let clean: Vec<&str> = clean.iter().map(AsRef::as_ref).collect();
    together(&clean, with, known)
}

/// Retire les séquences de contrôle (ANSI, OSC) et les caractères de commande, sauf tabulation et
/// fin de ligne ; `\r\n` devient `\n`.
pub fn strip_controls(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                // CSI : paramètres puis un octet final dans @..~.
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC, DCS, APC, PM, SOS : jusqu'à BEL ou ST (ESC \).
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests;
