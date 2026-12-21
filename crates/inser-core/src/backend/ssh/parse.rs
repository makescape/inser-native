//! Scripts lancés sur la machine distante et lecture de leur sortie.
//!
//! Rien n'est installé sur le serveur : la liste des fichiers et la recherche
//! passent par `rg` s'il est présent, sinon par `git ls-files` / `find` et
//! `grep`. Les résultats sont convertis dans les mêmes types que le backend
//! local (chemins relatifs en `/`, colonnes en UTF-16, extraits).

use std::collections::HashMap;

use data_encoding::BASE64;
use grep_matcher::Matcher;
use grep_regex::RegexMatcher;
use serde_json::Value;

use super::super::local::{line_match, trim_eol, MAX_RANGES_PER_LINE};
use super::super::{LineMatch, SearchQuery};

/// Code de sortie des scripts : le dossier n'existe pas.
pub(crate) const ROOT_MISSING_CODE: i32 = 3;

/// Liste des fichiers. `$1` : racine. Première ligne : l'outil utilisé
/// (`R` rg, `G` git, `F` find), puis les chemins séparés par NUL.
pub(crate) const LIST_SCRIPT: &str = r#"cd -- "$1" 2>/dev/null || exit 3
if command -v rg >/dev/null 2>&1; then
  printf 'R\n'; exec rg --files --no-require-git --no-messages --no-config --null . </dev/null
fi
if command -v git >/dev/null 2>&1 && git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  printf 'G\n'; exec git -c core.quotepath=off ls-files -z -co --exclude-standard
fi
printf 'F\n'; exec find . -name '.?*' -prune -o -type f -print0
"#;

/// Recherche. `$1` : racine, `$2` : motif, puis les options de rg. Première
/// ligne : `R` (sortie `rg --json`) ou `G` (sortie `grep -nH --null`).
/// Pour grep, les options sont recalculées ici à partir de `$3` (`i`, `w`, `F`/`E`).
pub(crate) const SEARCH_SCRIPT: &str = r#"cd -- "$1" 2>/dev/null || exit 3
pattern=$2; flags=$3
if command -v rg >/dev/null 2>&1; then
  printf 'R\n'
  set -- --json --no-require-git --no-messages --no-config --crlf --max-filesize 20M
  case $flags in *i*) set -- "$@" -i ;; *) set -- "$@" -s ;; esac
  case $flags in *w*) set -- "$@" -w ;; esac
  case $flags in *F*) set -- "$@" -F ;; esac
  exec rg "$@" -e "$pattern" -- . </dev/null
fi
printf 'G\n'
set -- -nIH --null
case $flags in *i*) set -- "$@" -i ;; esac
case $flags in *w*) set -- "$@" -w ;; esac
case $flags in *F*) set -- "$@" -F ;; *) set -- "$@" -E ;; esac
if command -v git >/dev/null 2>&1 && git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  git -c core.quotepath=off ls-files -z -co --exclude-standard
else
  find . -name '.?*' -prune -o -type f -size -20M -print0
fi | xargs -0 grep "$@" -e "$pattern" -- 2>/dev/null
exit 0
"#;

/// Relevé pour la surveillance. `$1` : racine, `$2` : `sum` (empreinte seule)
/// ou `list`. Avec GNU find : `type mtime taille chemin\0` ; sinon un premier
/// enregistrement `?` puis les chemins seuls.
pub(crate) const SNAPSHOT_SCRIPT: &str = r#"cd -- "$1" 2>/dev/null || exit 3
snap() {
  if find . -maxdepth 0 -printf '' >/dev/null 2>&1; then
    find . \( -type d \( -name node_modules -o -name target -o -name __pycache__ -o -name .venv -o -name .next -o -name .turbo -o -name .gradle \) \) -prune -printf 'd 0 0 %P\0' -o \( -path '*/.git/objects' -o -path '*/.git/logs' -o -path '*/.git/hooks' -o -path '*/.git/info' -o -path '*/.git/lfs' -o -path '*/.git/modules' -o -path '*/.git/worktrees' \) -prune -o -printf '%y %T@ %s %P\0'
  else
    printf '?\0'
    find . \( -type d \( -name node_modules -o -name target -o -name __pycache__ -o -name .venv -o -name .next -o -name .turbo -o -name .gradle \) \) -prune -print0 -o \( -path '*/.git/objects' -o -path '*/.git/logs' -o -path '*/.git/hooks' -o -path '*/.git/info' -o -path '*/.git/lfs' -o -path '*/.git/modules' -o -path '*/.git/worktrees' \) -prune -o -print0
  fi
}
if [ "$2" = sum ]; then snap | cksum; else snap; fi
"#;

/// Options de recherche passées au script (`$3`).
pub(crate) fn search_flags(query: &SearchQuery) -> String {
    let mut flags = String::new();
    if !query.case_sensitive {
        flags.push('i');
    }
    if query.whole_word {
        flags.push('w');
    }
    flags.push(if query.regex { 'E' } else { 'F' });
    flags
}

/// `./a/b` → `a/b`.
fn clean(path: &str) -> &str {
    let mut path = path;
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    path
}

/// Un composant commence par `.` : fichier caché, sauté comme en local.
fn is_hidden(rel: &str) -> bool {
    rel.split('/').any(|part| part.starts_with('.') && part != ".")
}

// --- Liste des fichiers ------------------------------------------------------

/// Lit la sortie de `LIST_SCRIPT` au fil de l'eau.
#[derive(Default)]
pub(crate) struct ListParser {
    header: Option<u8>,
    pending: Vec<u8>,
    pub files: Vec<String>,
}

impl ListParser {
    /// Ajoute des octets ; renvoie faux quand `limit` fichiers sont dépassés.
    pub fn feed(&mut self, data: &[u8], limit: usize) -> bool {
        self.pending.extend_from_slice(data);
        if self.header.is_none() {
            let Some(nl) = self.pending.iter().position(|b| *b == b'\n') else {
                return true;
            };
            self.header = self.pending.first().copied();
            self.pending.drain(..=nl);
        }
        while let Some(nul) = self.pending.iter().position(|b| *b == 0) {
            let entry: Vec<u8> = self.pending.drain(..=nul).collect();
            let text = String::from_utf8_lossy(&entry[..entry.len() - 1]).into_owned();
            let rel = clean(&text);
            if rel.is_empty() || is_hidden(rel) {
                continue;
            }
            self.files.push(rel.to_string());
            if self.files.len() > limit {
                return false;
            }
        }
        true
    }

    /// Outil utilisé côté serveur.
    #[cfg(test)]
    pub fn tool(&self) -> Option<char> {
        self.header.map(char::from)
    }
}

// --- Recherche ---------------------------------------------------------------

/// Une ligne trouvée, avec son nombre d'occurrences.
#[derive(Debug, Clone)]
pub(crate) struct Hit {
    pub path: String,
    pub line: LineMatch,
    pub count: usize,
}

fn decode_data(value: &Value) -> Option<Vec<u8>> {
    if let Some(text) = value.get("text").and_then(Value::as_str) {
        return Some(text.as_bytes().to_vec());
    }
    let bytes = value.get("bytes").and_then(Value::as_str)?;
    BASE64.decode(bytes.as_bytes()).ok()
}

/// Ligne et positions (octets) → occurrence, ou `None` si rien ne reste
/// une fois la fin de ligne retirée.
fn hit_from(path: &str, line_no: u64, line: &[u8], mut ranges: Vec<(usize, usize)>) -> Option<Hit> {
    let line = trim_eol(line);
    ranges.retain(|&(s, e)| s <= e && s <= line.len());
    for range in &mut ranges {
        range.1 = range.1.min(line.len());
    }
    ranges.truncate(MAX_RANGES_PER_LINE);
    if ranges.is_empty() {
        return None;
    }
    let count = ranges.len();
    Some(Hit {
        path: path.to_string(),
        line: line_match(line_no, line, &ranges),
        count,
    })
}

/// Une ligne de `rg --json` → occurrence (messages `match` seulement).
pub(crate) fn parse_rg_line(line: &[u8]) -> Option<Hit> {
    let value: Value = serde_json::from_slice(line).ok()?;
    if value.get("type")?.as_str()? != "match" {
        return None;
    }
    let data = value.get("data")?;
    let path_bytes = decode_data(data.get("path")?)?;
    let path = String::from_utf8_lossy(&path_bytes).into_owned();
    let path = clean(&path);
    let text = decode_data(data.get("lines")?)?;
    let line_no = data.get("line_number")?.as_u64()?;
    let ranges = data
        .get("submatches")?
        .as_array()?
        .iter()
        .filter_map(|m| Some((m.get("start")?.as_u64()? as usize, m.get("end")?.as_u64()? as usize)))
        .collect();
    hit_from(path, line_no, &text, ranges)
}

/// Une ligne de `grep -nH --null` : `chemin\0numéro:texte`. Les positions
/// sont recalculées avec le moteur local : les dialectes de regex diffèrent,
/// une ligne que le moteur local ne retrouve pas est écartée.
pub(crate) fn parse_grep_line(line: &[u8], matcher: &RegexMatcher) -> Option<Hit> {
    let nul = line.iter().position(|b| *b == 0)?;
    let path = String::from_utf8_lossy(&line[..nul]).into_owned();
    let rest = &line[nul + 1..];
    let colon = rest.iter().position(|b| *b == b':')?;
    let line_no: u64 = std::str::from_utf8(&rest[..colon]).ok()?.parse().ok()?;
    let text = trim_eol(&rest[colon + 1..]);
    let path = clean(&path);
    if path.is_empty() || path == "(standard input)" || is_hidden(path) {
        return None;
    }
    let mut ranges = Vec::new();
    matcher
        .find_iter(text, |m| {
            ranges.push((m.start(), m.end()));
            ranges.len() < MAX_RANGES_PER_LINE
        })
        .ok()?;
    hit_from(path, line_no, text, ranges)
}

/// Découpe un flux en lignes terminées par `\n`.
#[derive(Default)]
pub(crate) struct Lines(Vec<u8>);

impl Lines {
    pub fn feed(&mut self, data: &[u8], mut each: impl FnMut(&[u8]) -> bool) -> bool {
        self.0.extend_from_slice(data);
        let mut start = 0;
        let mut keep_going = true;
        while let Some(offset) = self.0[start..].iter().position(|b| *b == b'\n') {
            let end = start + offset;
            if !each(&self.0[start..end]) {
                keep_going = false;
                start = end + 1;
                break;
            }
            start = end + 1;
        }
        self.0.drain(..start);
        keep_going
    }

    /// Dernière ligne sans `\n` final.
    pub fn finish(&mut self, each: impl FnOnce(&[u8])) {
        if !self.0.is_empty() {
            each(&std::mem::take(&mut self.0));
        }
    }
}

// --- Surveillance ------------------------------------------------------------

/// Ce qu'on retient d'une entrée : type, et pour un fichier date et taille.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stamp {
    kind: char,
    /// Vide pour un dossier, un lien, ou sans GNU find.
    meta: String,
}

/// Relevé d'un arbre, chemins relatifs.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct Snapshot(pub HashMap<String, Stamp>);

/// Lit la sortie complète de `SNAPSHOT_SCRIPT list`.
pub(crate) fn parse_snapshot(data: &[u8]) -> Snapshot {
    let mut map = HashMap::new();
    let mut records = data.split(|b| *b == 0).peekable();
    let plain = records.peek().is_some_and(|r| *r == b"?");
    if plain {
        records.next();
    }
    for record in records {
        if record.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(record);
        if plain {
            let rel = clean(&text);
            if !rel.is_empty() && rel != "." {
                map.insert(rel.to_string(), Stamp { kind: '?', meta: String::new() });
            }
            continue;
        }
        // `type mtime taille chemin` : le chemin peut contenir des espaces.
        let mut parts = text.splitn(4, ' ');
        let (Some(kind), Some(mtime), Some(size), Some(rel)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if rel.is_empty() {
            continue;
        }
        let kind = kind.chars().next().unwrap_or('?');
        let meta = if kind == 'f' {
            format!("{mtime} {size}")
        } else {
            String::new()
        };
        map.insert(rel.to_string(), Stamp { kind, meta });
    }
    Snapshot(map)
}

/// Chemins relatifs créés, supprimés ou modifiés entre deux relevés, triés.
pub(crate) fn diff(before: &Snapshot, after: &Snapshot) -> Vec<String> {
    let mut changed: Vec<String> = after
        .0
        .iter()
        .filter(|(path, stamp)| before.0.get(*path) != Some(stamp))
        .map(|(path, _)| path.clone())
        .chain(before.0.keys().filter(|p| !after.0.contains_key(*p)).cloned())
        .collect();
    changed.sort();
    changed.dedup();
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::local::build_matcher;

    fn query(pattern: &str) -> SearchQuery {
        SearchQuery {
            pattern: pattern.into(),
            case_sensitive: false,
            whole_word: false,
            regex: false,
            max_matches: None,
        }
    }

    #[test]
    fn list_parser_handles_headers_hidden_and_cap() {
        let mut parser = ListParser::default();
        // Données coupées au milieu de l'en-tête et d'un chemin.
        assert!(parser.feed(b"G", 10));
        assert!(parser.feed(b"\nsrc/a.rs\0.gitignore\0dir/.hidden/x\0./b", 10));
        assert!(parser.feed(b".txt\0", 10));
        assert_eq!(parser.tool(), Some('G'));
        assert_eq!(parser.files, vec!["src/a.rs", "b.txt"]);

        let mut capped = ListParser::default();
        assert!(!capped.feed(b"F\n./1\0./2\0./3\0", 2));
        assert_eq!(capped.files.len(), 3);
    }

    #[test]
    fn rg_json_match_to_utf16_columns() {
        // Ligne CRLF, emoji (2 unités UTF-16), indentation retirée de l'extrait.
        let line = r#"{"type":"match","data":{"path":{"text":"./src/café.txt"},"lines":{"text":"    café 😀 café\r\n"},"line_number":2,"absolute_offset":17,"submatches":[{"match":{"text":"café"},"start":4,"end":9},{"match":{"text":"café"},"start":15,"end":20}]}}"#;
        let hit = parse_rg_line(line.as_bytes()).unwrap();
        assert_eq!(hit.path, "src/café.txt");
        assert_eq!(hit.count, 2);
        assert_eq!(hit.line.line, 2);
        assert_eq!((hit.line.col, hit.line.end_col), (5, 9));
        assert_eq!(hit.line.preview, "café 😀 café");
        assert_eq!(hit.line.ranges, vec![[0, 4], [8, 12]]);

        // Les autres messages sont ignorés.
        assert!(parse_rg_line(br#"{"type":"begin","data":{"path":{"text":"a"}}}"#).is_none());
        assert!(parse_rg_line(br#"{"type":"summary","data":{}}"#).is_none());
        assert!(parse_rg_line(b"not json").is_none());

        // Contenu non UTF-8 transmis en base64.
        let bytes = BASE64.encode(b"x\xffneedle\n");
        let raw = format!(
            r#"{{"type":"match","data":{{"path":{{"text":"bin.dat"}},"lines":{{"bytes":"{bytes}"}},"line_number":1,"submatches":[{{"match":{{"text":"needle"}},"start":2,"end":8}}]}}}}"#
        );
        let hit = parse_rg_line(raw.as_bytes()).unwrap();
        assert_eq!(hit.line.col, 3);
    }

    #[test]
    fn rg_long_line_preview_window() {
        let text = format!("{}needle{}", "x".repeat(500), "y".repeat(500));
        let raw = serde_json::json!({
            "type": "match",
            "data": {
                "path": {"text": "min.js"},
                "lines": {"text": format!("{text}\n")},
                "line_number": 1,
                "submatches": [{"match": {"text": "needle"}, "start": 500, "end": 506}]
            }
        })
        .to_string();
        let hit = parse_rg_line(raw.as_bytes()).unwrap();
        assert_eq!(hit.line.col, 501);
        assert!(hit.line.preview.starts_with('…'));
        let [s, e] = hit.line.ranges[0];
        let units: Vec<u16> = hit.line.preview.encode_utf16().collect();
        assert_eq!(String::from_utf16_lossy(&units[s as usize..e as usize]), "needle");
    }

    #[test]
    fn grep_lines_are_rematched_locally() {
        let matcher = build_matcher(&query("café")).unwrap();
        let hit = parse_grep_line("./a/b.txt\x002:    Café 😀 café\r".as_bytes(), &matcher).unwrap();
        assert_eq!(hit.path, "a/b.txt");
        assert_eq!(hit.line.line, 2);
        assert_eq!((hit.line.col, hit.line.end_col), (5, 9));
        assert_eq!(hit.line.preview, "Café 😀 café");
        assert_eq!(hit.line.ranges, vec![[0, 4], [8, 12]]);
        assert_eq!(hit.count, 2);

        // Le texte peut contenir des « : » ; seul le premier sépare le numéro.
        let hit = parse_grep_line(b"x.rs\x0010:a: cafe: caf\xc3\xa9", &matcher).unwrap();
        assert_eq!(hit.line.line, 10);
        assert_eq!(hit.count, 1);

        // Ligne retenue par grep mais pas par le moteur local : écartée.
        assert!(parse_grep_line(b"x.rs\x001:nothing here", &matcher).is_none());
        // Fichiers cachés et entrée standard écartés, lignes mal formées aussi.
        assert!(parse_grep_line("dir/.env\x001:café".as_bytes(), &matcher).is_none());
        assert!(parse_grep_line("(standard input)\x001:café".as_bytes(), &matcher).is_none());
        assert!(parse_grep_line(b"no-nul:1:cafe", &matcher).is_none());
    }

    #[test]
    fn lines_splitter_keeps_partial_lines() {
        let mut lines = Lines::default();
        let mut seen = Vec::new();
        lines.feed(b"one\ntw", |l| {
            seen.push(l.to_vec());
            true
        });
        lines.feed(b"o\nthree", |l| {
            seen.push(l.to_vec());
            true
        });
        lines.finish(|l| seen.push(l.to_vec()));
        assert_eq!(seen, vec![b"one".to_vec(), b"two".to_vec(), b"three".to_vec()]);
    }

    #[test]
    fn snapshots_and_diff() {
        let before = parse_snapshot(
            b"d 0 0 src\0f 1700000000.1 10 src/a.rs\0f 1700000000.1 5 my file.txt\0d 0 0 node_modules\0",
        );
        assert_eq!(before.0.len(), 4);
        let after = parse_snapshot(
            b"d 0 0 src\0f 1700000009.5 12 src/a.rs\0d 0 0 node_modules\0f 1.0 1 new.txt\0",
        );
        assert_eq!(diff(&before, &after), vec!["my file.txt", "new.txt", "src/a.rs"]);
        assert!(diff(&after, &after).is_empty());

        // Sans GNU find : présence seulement.
        let plain = parse_snapshot(b"?\0./a\0./b/c\0");
        assert!(plain.0.contains_key("b/c"));
        let plain2 = parse_snapshot(b"?\0./a\0");
        assert_eq!(diff(&plain, &plain2), vec!["b/c"]);
    }

    #[test]
    fn flags() {
        let mut q = query("x");
        assert_eq!(search_flags(&q), "iF");
        q.case_sensitive = true;
        q.whole_word = true;
        q.regex = true;
        assert_eq!(search_flags(&q), "wE");
    }
}
