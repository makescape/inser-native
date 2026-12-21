//! Lecture de `~/.ssh/config` : liste des hôtes et réglages d'un hôte.
//!
//! Sous-ensemble d'OpenSSH : `Host` (motifs `*`, `?`, négation `!`),
//! `HostName`, `User`, `Port`, `IdentityFile`, `IdentitiesOnly`, `Include`.
//! Comme OpenSSH, la première valeur trouvée l'emporte (sauf `IdentityFile`,
//! qui s'accumule). Les directives qui changeraient la façon de joindre l'hôte
//! sans être prises en charge (`ProxyJump`, `ProxyCommand`…) sont relevées :
//! la connexion est alors refusée plutôt que tentée en direct.

use crate::i18n::tr;
use crate::tr_format;
use std::path::{Path, PathBuf};

use serde::Serialize;

/// Directives qui changent le chemin réseau ou l'identité de l'hôte : les
/// ignorer ferait se connecter ailleurs que prévu.
const BLOCKING: &[&str] = &["proxyjump", "proxycommand", "hostkeyalias", "localcommand"];

/// Profondeur maximale d'`Include` (comme OpenSSH).
const MAX_INCLUDE_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq)]
struct Block {
    /// Motifs de la ligne `Host` ; `None` : lignes avant le premier `Host`
    /// (valables pour tous les hôtes), `Some(vec![])` : bloc `Match` ignoré.
    patterns: Option<Vec<String>>,
    is_match: bool,
    directives: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone, Default)]
pub struct SshConfig {
    blocks: Vec<Block>,
    /// Problèmes de lecture (Include introuvable…), pour information.
    pub warnings: Vec<String>,
}

/// Hôte affiché dans la liste : un alias explicite d'une ligne `Host`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostEntry {
    pub alias: String,
    pub host_name: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    /// Directives présentes mais non prises en charge en v1.
    pub unsupported: Vec<String>,
}

/// Réglages effectifs pour se connecter à un hôte.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    /// Nom tel que saisi ou choisi (alias de la config, ou nom d'hôte).
    pub alias: String,
    pub host_name: String,
    pub port: u16,
    pub user: String,
    /// Fichiers de clé déclarés (chemins développés), dans l'ordre.
    pub identity_files: Vec<PathBuf>,
    pub identities_only: bool,
    /// Directives bloquantes trouvées pour cet hôte (`ProxyJump`…).
    pub unsupported: Vec<String>,
}

/// Découpe une ligne en mots : `mot = valeur`, guillemets doubles, `#` en tête.
fn tokenize(line: &str) -> Vec<String> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Vec::new();
    }
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_word = false;
    let mut quoted = false;
    // Un seul `=` facultatif sépare le mot-clé de sa valeur.
    let mut seen_eq = false;
    for c in line.chars() {
        let eq_separator = c == '='
            && !seen_eq
            && (words.is_empty() || (words.len() == 1 && !in_word));
        match c {
            '"' => {
                quoted = !quoted;
                in_word = true;
            }
            c if !quoted && (c.is_whitespace() || eq_separator) => {
                if c == '=' {
                    seen_eq = true;
                }
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            c => {
                current.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(current);
    }
    words
}

/// Motif `*`/`?` d'OpenSSH, insensible à la casse.
pub(crate) fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Liste de motifs d'OpenSSH : au moins un motif positif correspond et aucun
/// motif négatif (`!motif`).
pub(crate) fn patterns_match(patterns: &[String], host: &str) -> bool {
    let mut matched = false;
    for pattern in patterns {
        if let Some(negated) = pattern.strip_prefix('!') {
            if wildcard_match(negated, host) {
                return false;
            }
        } else if wildcard_match(pattern, host) {
            matched = true;
        }
    }
    matched
}

fn is_wildcard(pattern: &str) -> bool {
    pattern.starts_with('!') || pattern.contains('*') || pattern.contains('?')
}

/// `~` et `%d` (dossier personnel), `%h`, `%r`, `%u`, `%%`.
fn expand(value: &str, home: &Path, host: &str, user: &str, local_user: &str) -> String {
    let home_text = home.to_string_lossy();
    let mut text = if value == "~" {
        home_text.to_string()
    } else if let Some(rest) = value.strip_prefix("~/") {
        format!("{home_text}/{rest}")
    } else {
        value.to_string()
    };
    if text.contains('%') {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('d') => out.push_str(&home_text),
                Some('h') => out.push_str(host),
                Some('r') => out.push_str(user),
                Some('u') => out.push_str(local_user),
                Some('%') => out.push('%'),
                Some(other) => {
                    out.push('%');
                    out.push(other);
                }
                None => out.push('%'),
            }
        }
        text = out;
    }
    text
}

fn local_user() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "user".into())
}

impl SshConfig {
    /// Lit `path` (absent : configuration vide). `home` sert à `~` et aux
    /// `Include` relatifs (`~/.ssh`).
    pub fn load(path: &Path, home: &Path) -> Self {
        let mut config = SshConfig::default();
        match std::fs::read_to_string(path) {
            Ok(text) => config.parse_into(&text, home, 0),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => config
                .warnings
                .push(format!("{} : {e}", path.display())),
        }
        config
    }

    #[cfg(test)]
    pub fn parse(text: &str, home: &Path) -> Self {
        let mut config = SshConfig::default();
        config.parse_into(text, home, 0);
        config
    }

    fn parse_into(&mut self, text: &str, home: &Path, depth: usize) {
        // Le bloc courant : lignes avant le premier Host = bloc global.
        if self.blocks.is_empty() {
            self.blocks.push(Block {
                patterns: None,
                is_match: false,
                directives: Vec::new(),
            });
        }
        for line in text.lines() {
            let words = tokenize(line);
            let Some((keyword, args)) = words.split_first() else {
                continue;
            };
            let keyword = keyword.to_lowercase();
            match keyword.as_str() {
                "host" => self.blocks.push(Block {
                    patterns: Some(args.to_vec()),
                    is_match: false,
                    directives: Vec::new(),
                }),
                "match" => self.blocks.push(Block {
                    patterns: Some(Vec::new()),
                    is_match: true,
                    directives: Vec::new(),
                }),
                "include" => {
                    if depth >= MAX_INCLUDE_DEPTH {
                        self.warnings.push(tr("Include: maximum depth reached", "Include : profondeur maximale atteinte").into());
                        continue;
                    }
                    for arg in args {
                        for file in self.include_targets(arg, home) {
                            match std::fs::read_to_string(&file) {
                                Ok(text) => self.parse_into(&text, home, depth + 1),
                                Err(e) => self
                                    .warnings
                                    .push(tr_format!("Include {}: {e}", "Include {} : {e}", file.display())),
                            }
                        }
                    }
                }
                _ => {
                    if let Some(block) = self.blocks.last_mut() {
                        block.directives.push((keyword, args.to_vec()));
                    }
                }
            }
        }
    }

    /// Fichiers d'un `Include` : chemin relatif à `~/.ssh`, `*` accepté dans le
    /// dernier composant.
    fn include_targets(&self, arg: &str, home: &Path) -> Vec<PathBuf> {
        let expanded = expand(arg, home, "", "", &local_user());
        let path = PathBuf::from(&expanded);
        let path = if path.is_absolute() || expanded.starts_with('/') {
            path
        } else {
            home.join(".ssh").join(path)
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !name.contains('*') && !name.contains('?') {
            return vec![path];
        }
        let Some(dir) = path.parent() else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok())
                    .filter(|e| wildcard_match(&name, &e.file_name().to_string_lossy()))
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files
    }

    /// Alias explicites (sans joker), dans l'ordre du fichier, sans doublon.
    pub fn hosts(&self, home: &Path) -> Vec<HostEntry> {
        let mut seen = std::collections::HashSet::new();
        let mut hosts = Vec::new();
        for block in &self.blocks {
            if block.is_match {
                continue;
            }
            let Some(patterns) = &block.patterns else {
                continue;
            };
            for alias in patterns.iter().filter(|p| !is_wildcard(p)) {
                if !seen.insert(alias.to_lowercase()) {
                    continue;
                }
                let resolved = self.resolve(alias, None, None, home);
                let explicit_user = self.first(alias, "user").map(|_| resolved.user.clone());
                hosts.push(HostEntry {
                    alias: alias.clone(),
                    host_name: (resolved.host_name != *alias).then(|| resolved.host_name.clone()),
                    user: explicit_user,
                    port: (resolved.port != 22).then_some(resolved.port),
                    unsupported: resolved.unsupported,
                });
            }
        }
        hosts
    }

    /// `alias` est-il déclaré par un bloc `Host` autre que le fourre-tout `*`
    /// (nom explicite ou motif comme `prod-*`) ?
    pub fn declares(&self, alias: &str) -> bool {
        self.blocks.iter().any(|b| match &b.patterns {
            Some(patterns) if !b.is_match => {
                patterns.iter().any(|p| p != "*" && !p.starts_with('!')) && patterns_match(patterns, alias)
            }
            _ => false,
        })
    }

    /// Blocs qui s'appliquent à `host`, dans l'ordre.
    fn matching<'a>(&'a self, host: &'a str) -> impl Iterator<Item = &'a Block> + 'a {
        self.blocks.iter().filter(move |b| match &b.patterns {
            None => true,
            Some(_) if b.is_match => false,
            Some(patterns) => patterns_match(patterns, host),
        })
    }

    fn first<'a>(&'a self, host: &'a str, keyword: &str) -> Option<&'a Vec<String>> {
        self.matching(host)
            .flat_map(|b| b.directives.iter())
            .find(|(k, _)| k == keyword)
            .map(|(_, args)| args)
    }

    /// Réglages pour `alias` ; `user` et `port` saisis l'emportent sur la config.
    pub fn resolve(&self, alias: &str, user: Option<&str>, port: Option<u16>, home: &Path) -> Resolved {
        let local = local_user();
        let first_arg = |key: &str| {
            self.first(alias, key)
                .and_then(|args| args.first())
                .cloned()
        };
        let host_name = first_arg("hostname")
            .map(|h| expand(&h, home, alias, "", &local))
            .unwrap_or_else(|| alias.to_string());
        let user = user
            .map(str::to_string)
            .or_else(|| first_arg("user"))
            .unwrap_or_else(|| local.clone());
        let port = port
            .or_else(|| first_arg("port").and_then(|p| p.parse().ok()))
            .unwrap_or(22);
        let identity_files = self
            .matching(alias)
            .flat_map(|b| b.directives.iter())
            .filter(|(k, _)| k == "identityfile")
            .filter_map(|(_, args)| args.first())
            .filter(|v| !v.eq_ignore_ascii_case("none"))
            .map(|v| PathBuf::from(expand(v, home, &host_name, &user, &local)))
            .collect();
        let identities_only = first_arg("identitiesonly").is_some_and(|v| v.eq_ignore_ascii_case("yes"));
        let mut unsupported = Vec::new();
        for block in self.matching(alias) {
            for (keyword, args) in &block.directives {
                // `ProxyJump none` / `ProxyCommand none` neutralisent la directive.
                let disabled = args.first().is_some_and(|a| a.eq_ignore_ascii_case("none"));
                if BLOCKING.contains(&keyword.as_str()) && !disabled {
                    let name = match keyword.as_str() {
                        "proxyjump" => "ProxyJump",
                        "proxycommand" => "ProxyCommand",
                        "hostkeyalias" => "HostKeyAlias",
                        _ => "LocalCommand",
                    };
                    if !unsupported.iter().any(|u| u == name) {
                        unsupported.push(name.to_string());
                    }
                }
            }
        }
        Resolved {
            alias: alias.to_string(),
            host_name,
            port,
            user,
            identity_files,
            identities_only,
            unsupported,
        }
    }
}

/// `user@host:port`, `user@host`, `host:port`, `[::1]:2222` → (utilisateur, hôte, port).
pub fn parse_manual(input: &str) -> Option<(Option<String>, String, Option<u16>)> {
    let input = input.trim();
    let input = input.strip_prefix("ssh://").unwrap_or(input);
    if input.is_empty() || input.contains(char::is_whitespace) {
        return None;
    }
    let (user, rest) = match input.rsplit_once('@') {
        Some((u, r)) if !u.is_empty() => (Some(u.to_string()), r),
        Some(_) => return None,
        None => (None, input),
    };
    let (host, port) = if let Some(inner) = rest.strip_prefix('[') {
        let (host, after) = inner.split_once(']')?;
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p.parse().ok()?),
            None if after.is_empty() => None,
            None => return None,
        };
        (host.to_string(), port)
    } else if rest.matches(':').count() == 1 {
        let (host, port) = rest.split_once(':')?;
        (host.to_string(), Some(port.parse().ok()?))
    } else {
        (rest.to_string(), None)
    };
    if host.is_empty() || port == Some(0) {
        return None;
    }
    Some((user, host, port))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = r#"
# Réglages globaux
ServerAliveInterval 30

Host dev devbox
    HostName dev.example.com
    User alice
    Port 2222
    IdentityFile ~/.ssh/id_dev
    IdentityFile "~/.ssh/key with space"

Host prod-*
    User deploy
    IdentityFile %d/.ssh/id_prod_%h

Host prod-web
    HostName 10.0.0.5

Host jump-target
    ProxyJump bastion
    HostName 10.1.1.1

Host direct
    ProxyJump none

Host=eq
    hostname=eq.example.com
    PORT = 2200

Host * !nowild
    User fallback
    IdentitiesOnly yes

Match host foo
    User shouldnotapply
"#;

    fn home() -> PathBuf {
        PathBuf::from("/home/me")
    }

    #[test]
    fn lists_explicit_aliases_only() {
        let config = SshConfig::parse(FIXTURE, &home());
        let hosts = config.hosts(&home());
        let aliases: Vec<_> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(aliases, vec!["dev", "devbox", "prod-web", "jump-target", "direct", "eq"]);
        let dev = &hosts[0];
        assert_eq!(dev.host_name.as_deref(), Some("dev.example.com"));
        assert_eq!(dev.user.as_deref(), Some("alice"));
        assert_eq!(dev.port, Some(2222));
        assert!(dev.unsupported.is_empty());
        let jump = hosts.iter().find(|h| h.alias == "jump-target").unwrap();
        assert_eq!(jump.unsupported, vec!["ProxyJump"]);
        let direct = hosts.iter().find(|h| h.alias == "direct").unwrap();
        assert!(direct.unsupported.is_empty());
    }

    #[test]
    fn first_value_wins_and_identity_files_accumulate() {
        let config = SshConfig::parse(FIXTURE, &home());
        let r = config.resolve("dev", None, None, &home());
        assert_eq!(r.host_name, "dev.example.com");
        assert_eq!(r.user, "alice");
        assert_eq!(r.port, 2222);
        assert_eq!(
            r.identity_files,
            vec![
                PathBuf::from("/home/me/.ssh/id_dev"),
                PathBuf::from("/home/me/.ssh/key with space")
            ]
        );
        // `Host *` s'applique aussi, après : IdentitiesOnly hérité.
        assert!(r.identities_only);

        let web = config.resolve("prod-web", None, None, &home());
        assert_eq!(web.user, "deploy");
        assert_eq!(web.host_name, "10.0.0.5");
        assert_eq!(
            web.identity_files,
            vec![PathBuf::from("/home/me/.ssh/id_prod_10.0.0.5")]
        );

        // Saisie explicite > config.
        let forced = config.resolve("dev", Some("root"), Some(22), &home());
        assert_eq!((forced.user.as_str(), forced.port), ("root", 22));

        // Hôte inconnu : `Host *` seulement ; négation respectée.
        let other = config.resolve("random.host", None, None, &home());
        assert_eq!(other.user, "fallback");
        assert_eq!(other.host_name, "random.host");
        let neg = config.resolve("nowild", None, None, &home());
        assert_ne!(neg.user, "fallback");

        // `=` et casse des mots-clés.
        let eq = config.resolve("eq", None, None, &home());
        assert_eq!((eq.host_name.as_str(), eq.port), ("eq.example.com", 2200));

        // Le bloc Match n'est jamais appliqué.
        assert_ne!(config.resolve("foo", None, None, &home()).user, "shouldnotapply");

        let jump = config.resolve("jump-target", None, None, &home());
        assert_eq!(jump.unsupported, vec!["ProxyJump"]);
    }

    #[test]
    fn declared_hosts_exclude_the_catch_all() {
        let config = SshConfig::parse(FIXTURE, &home());
        assert!(config.declares("dev"));
        assert!(config.declares("devbox"));
        assert!(config.declares("prod-api"), "motif explicite");
        assert!(!config.declares("vps"), "seul `Host *` s'applique");
        assert!(!config.declares("foo"), "un bloc Match ne déclare rien");
        assert!(!SshConfig::parse("", &home()).declares("dev"));
    }

    #[test]
    fn include_and_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join(".ssh/conf.d")).unwrap();
        std::fs::write(home.join(".ssh/conf.d/a.conf"), "Host included\n  HostName inc.example.com\n").unwrap();
        std::fs::write(home.join(".ssh/config"), "Include conf.d/*.conf\nHost main\n  User x\n").unwrap();
        let config = SshConfig::load(&home.join(".ssh/config"), home);
        let aliases: Vec<_> = config.hosts(home).into_iter().map(|h| h.alias).collect();
        assert_eq!(aliases, vec!["included", "main"]);
        assert_eq!(config.resolve("included", None, None, home).host_name, "inc.example.com");

        let empty = SshConfig::load(&home.join("nope"), home);
        assert!(empty.hosts(home).is_empty());
        assert!(empty.warnings.is_empty());
    }

    #[test]
    fn wildcards() {
        assert!(wildcard_match("*.example.com", "a.EXAMPLE.com"));
        assert!(wildcard_match("h?st", "host"));
        assert!(!wildcard_match("h?st", "hoost"));
        assert!(wildcard_match("*", ""));
        assert!(patterns_match(&["*".into(), "!bad".into()], "good"));
        assert!(!patterns_match(&["*".into(), "!bad".into()], "bad"));
        assert!(!patterns_match(&["!bad".into()], "good"));
    }

    #[test]
    fn manual_entries() {
        assert_eq!(
            parse_manual("alice@example.com:2222"),
            Some((Some("alice".into()), "example.com".into(), Some(2222)))
        );
        assert_eq!(parse_manual("example.com"), Some((None, "example.com".into(), None)));
        assert_eq!(parse_manual("[::1]:22"), Some((None, "::1".into(), Some(22))));
        assert_eq!(parse_manual("ssh://bob@h"), Some((Some("bob".into()), "h".into(), None)));
        assert_eq!(parse_manual("a b"), None);
        assert_eq!(parse_manual("@host"), None);
        assert_eq!(parse_manual("host:notaport"), None);
        assert_eq!(parse_manual("host:0"), None);
    }
}
