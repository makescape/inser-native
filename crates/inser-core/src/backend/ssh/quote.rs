//! Construction des commandes envoyées au shell distant.
//!
//! Le trait `Backend` promet qu'aucun argument n'est interprété par un shell.
//! Or une requête « exec » SSH est une chaîne passée au shell de connexion de
//! l'utilisateur : chaque mot est donc mis entre apostrophes POSIX, ce qui
//! neutralise tout (`$`, `` ` ``, `\`, `*`, `;`, retours à la ligne…). Seule
//! l'apostrophe elle-même doit sortir des apostrophes : `'` devient `'\''`.
//!
//! Le shell de connexion doit être compatible POSIX (sh, bash, zsh, dash, ksh).

use crate::i18n::tr;
use crate::tr_format;
use super::super::{BackendError, ExecRequest, Result};

/// Code de sortie réservé : le dossier de travail n'existe pas.
pub(crate) const CWD_MISSING_CODE: i32 = 125;
/// Marqueur écrit sur stderr avec `CWD_MISSING_CODE`, pour ne pas confondre
/// avec un programme qui sortirait lui-même avec ce code.
pub(crate) const CWD_MISSING_MARK: &str = "inser: dossier de travail introuvable";

/// Met `word` entre apostrophes pour un shell POSIX. Les mots sans caractère
/// spécial restent tels quels (commandes plus lisibles dans les journaux du serveur).
pub(crate) fn quote(word: &str) -> String {
    // Pas de `=` parmi les caractères sûrs : en tête de commande, `A=1` serait
    // une affectation et non un programme.
    let plain = !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./:,+@%".contains(&b));
    if plain {
        return word.to_string();
    }
    let mut out = String::with_capacity(word.len() + 2);
    out.push('\'');
    for c in word.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

/// Nom de variable d'environnement acceptable par un shell POSIX.
pub(crate) fn is_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    matches!(bytes.next(), Some(b) if b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn reject_nul(text: &str) -> Result<()> {
    if text.contains('\0') {
        return Err(BackendError::Other(
            tr("Invalid argument: null character", "argument invalide : caractère nul").into(),
        ));
    }
    Ok(())
}

/// Commande shell équivalente à `request` : aller dans `cwd`, ajouter les
/// variables, puis remplacer le shell par le programme (`exec`), pour que le
/// code de sortie et les signaux soient les siens.
pub(crate) fn exec_command(request: &ExecRequest) -> Result<String> {
    let cwd = request.cwd.to_string_lossy();
    reject_nul(&cwd)?;
    reject_nul(&request.program)?;
    // Le shell distant charge ses propres variables : ne pas prétendre les avoir vidées.
    if request.clear_env {
        return Err(BackendError::Other(tr("An empty environment is not available over SSH", "Environnement vide indisponible par SSH").into()));
    }
    if request.program.is_empty() {
        return Err(BackendError::Other(tr("Empty program name", "programme vide").into()));
    }
    let mut out = format!(
        "cd -- {} 2>/dev/null || {{ printf '%s\\n' {} >&2; exit {}; }}; ",
        quote(&cwd),
        quote(CWD_MISSING_MARK),
        CWD_MISSING_CODE
    );
    for (name, value) in &request.env {
        if !is_env_name(name) {
            return Err(BackendError::Other(tr_format!("Invalid variable name: {name}", "nom de variable invalide : {name}"
            )));
        }
        reject_nul(value)?;
        out.push_str(name);
        out.push('=');
        out.push_str(&quote(value));
        out.push(' ');
    }
    out.push_str("exec ");
    out.push_str(&quote(&request.program));
    for arg in &request.args {
        reject_nul(arg)?;
        out.push(' ');
        out.push_str(&quote(arg));
    }
    Ok(out)
}

/// `sh -c 'script' sh arg…` : le script tourne dans un vrai `sh`, quel que
/// soit le shell de connexion, et reçoit ses paramètres en `$1`, `$2`…
pub(crate) fn sh_script(script: &str, args: &[&str]) -> Result<String> {
    reject_nul(script)?;
    let mut out = format!("exec sh -c {} sh", quote(script));
    for arg in args {
        reject_nul(arg)?;
        out.push(' ');
        out.push_str(&quote(arg));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Découpe une commande comme le ferait un shell POSIX pour les seules
    /// formes produites ici (apostrophes, `\'` hors apostrophes, espaces).
    fn split_words(command: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut current = String::new();
        let mut in_word = false;
        let mut chars = command.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\'' => {
                    in_word = true;
                    for q in chars.by_ref() {
                        if q == '\'' {
                            break;
                        }
                        current.push(q);
                    }
                }
                '\\' => {
                    in_word = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                ' ' => {
                    if in_word {
                        words.push(std::mem::take(&mut current));
                        in_word = false;
                    }
                }
                other => {
                    in_word = true;
                    current.push(other);
                }
            }
        }
        if in_word {
            words.push(current);
        }
        words
    }

    const ADVERSARIAL: &[&str] = &[
        "",
        " ",
        "simple",
        "a b",
        "it's",
        "''",
        "'; rm -rf / #",
        "$(touch /tmp/pwned)",
        "`id`",
        "$HOME",
        "${IFS}",
        "a\\b",
        "\\'",
        "*",
        "?",
        "[a-z]",
        "~",
        "~root",
        "-n",
        "--",
        "=x",
        "a=b",
        "x\ny",
        "tab\there",
        "é😀 ünïcode",
        "!history",
        "a&&b||c;d|e>f<g",
        "\"double\"",
        "%PATH%",
        "#comment",
    ];

    #[test]
    fn ssh_refuse_un_environnement_vide() {
        let mut request = ExecRequest::new("glab", "/tmp");
        assert!(exec_command(&request).is_ok());
        request.clear_env = true;
        assert!(exec_command(&request).is_err());
    }

    #[test]
    fn quoting_round_trips_through_a_word_splitter() {
        for word in ADVERSARIAL {
            let quoted = quote(word);
            assert_eq!(split_words(&quoted), vec![word.to_string()], "{word:?} → {quoted}");
        }
        assert_eq!(quote("plain/path-1.2_x"), "plain/path-1.2_x");
        assert_eq!(quote("-n"), "-n");
        assert_eq!(quote("a=b"), "'a=b'");
        assert_eq!(quote("=x"), "'=x'");
        assert_eq!(quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn exec_command_shape_and_validation() {
        let mut request = ExecRequest::new("git", PathBuf::from("/home/u/my repo")).args([
            "-c",
            "core.quotepath=false",
            "commit",
            "-m",
            "it's $HOME",
        ]);
        request.env = vec![("GIT_EDITOR".into(), ":".into())];
        let command = exec_command(&request).unwrap();
        assert!(command.starts_with("cd -- '/home/u/my repo' 2>/dev/null || {"));
        assert!(command.ends_with(
            "GIT_EDITOR=: exec git -c 'core.quotepath=false' commit -m 'it'\\''s $HOME'"
        ));

        let mut bad = ExecRequest::new("git", "/x");
        bad.env = vec![("A B".into(), "1".into())];
        assert!(exec_command(&bad).is_err());
        assert!(exec_command(&ExecRequest::new("", "/x")).is_err());
        assert!(exec_command(&ExecRequest::new("git", "/x").args(["a\0b"])).is_err());
        assert!(is_env_name("_A1"));
        assert!(!is_env_name("1A"));
        assert!(!is_env_name(""));
    }

    /// `sh` de Git pour Windows, ou celui du système ailleurs.
    pub(crate) fn real_sh() -> Option<PathBuf> {
        if cfg!(windows) {
            [
                r"C:\Program Files\Git\usr\bin\sh.exe",
                r"C:\Program Files\Git\bin\sh.exe",
            ]
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
        } else {
            Some(PathBuf::from("/bin/sh")).filter(|p| p.is_file())
        }
    }

    /// Vérification avec un vrai shell : chaque argument arrive intact.
    #[test]
    fn quoting_survives_a_real_posix_shell() {
        let Some(sh) = real_sh() else {
            eprintln!("pas de sh : test du vrai shell sauté");
            return;
        };
        let words: Vec<String> = ADVERSARIAL.iter().map(|w| quote(w)).collect();
        // printf répète son format pour chaque argument : un argument par ligne NUL.
        let script = format!("printf '%s\\0' {}", words.join(" "));
        let output = std::process::Command::new(sh)
            .args(["-c", &script])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let got: Vec<String> = output
            .stdout
            .split(|b| *b == 0)
            .map(|w| String::from_utf8_lossy(w).into_owned())
            .collect();
        let mut expected: Vec<String> = ADVERSARIAL.iter().map(|w| w.to_string()).collect();
        expected.push(String::new());
        assert_eq!(got, expected);

        // La commande complète d'exec : dossier avec espace, variable, programme.
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().join("dossier 'x'");
        std::fs::create_dir_all(&cwd).unwrap();
        let cwd_posix = cwd.to_string_lossy().replace('\\', "/");
        let mut request = ExecRequest::new("printf", cwd_posix.as_str())
            .args(["%s|%s\\n", "$VALUE", "it's"]);
        request.env = vec![("VALUE".into(), "a b".into())];
        let command = exec_command(&request).unwrap();
        let output = std::process::Command::new(real_sh().unwrap())
            .args(["-c", &command])
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "$VALUE|it's\n");

        // Dossier absent : code réservé et marqueur.
        let missing = ExecRequest::new("true", "/inser/nope/nope");
        let output = std::process::Command::new(real_sh().unwrap())
            .args(["-c", &exec_command(&missing).unwrap()])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(CWD_MISSING_CODE));
        assert!(String::from_utf8_lossy(&output.stderr).contains(CWD_MISSING_MARK));

        // Programme absent : 127.
        let absent = ExecRequest::new("inser-no-such-program-42", cwd_posix.as_str());
        let output = std::process::Command::new(real_sh().unwrap())
            .args(["-c", &exec_command(&absent).unwrap()])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(127));
    }
}
