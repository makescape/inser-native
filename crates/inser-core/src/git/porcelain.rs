//! Lecture de `git status --porcelain=v2 --branch -z`.
//!
//! Format : https://git-scm.com/docs/git-status#_porcelain_format_version_2
//! Avec `-z`, chaque enregistrement finit par NUL et les chemins ne sont ni
//! cités ni échappés ; un renommage porte son chemin d'origine dans le champ
//! NUL suivant.

use crate::tr_format;
use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchInfo {
    /// `None` : HEAD détachée.
    pub head: Option<String>,
    /// `None` : dépôt sans commit.
    pub oid: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EntryKind {
    /// Suivi, modifié dans l'index et/ou la copie de travail.
    Changed,
    Renamed,
    Copied,
    /// Conflit de fusion.
    Unmerged,
    Untracked,
    Ignored,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusEntry {
    pub kind: EntryKind,
    /// Relatif à la racine du dépôt, séparé par `/`. Un dossier ignoré finit par `/`.
    pub path: String,
    /// Chemin avant renommage ou copie.
    pub orig_path: Option<String>,
    /// État dans l'index (`X`) : `.` si inchangé, sinon M, A, D, R, C, T, U.
    pub index: char,
    /// État dans la copie de travail (`Y`), même alphabet.
    pub worktree: char,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Porcelain {
    pub branch: BranchInfo,
    pub entries: Vec<StatusEntry>,
}

#[derive(Debug, PartialEq)]
pub struct ParseError(pub String);

fn xy(field: &str) -> Result<(char, char), ParseError> {
    let mut chars = field.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some(x), Some(y), None) => Ok((x, y)),
        _ => Err(ParseError(tr_format!("Invalid XY field: {field:?}", "champ XY invalide : {field:?}"))),
    }
}

/// Coupe `record` en `n` champs séparés par une espace ; le dernier garde le
/// reste (un chemin peut contenir des espaces).
fn fields(record: &str, n: usize) -> Result<Vec<&str>, ParseError> {
    let parts: Vec<&str> = record.splitn(n, ' ').collect();
    if parts.len() == n {
        Ok(parts)
    } else {
        Err(ParseError(tr_format!("Truncated record: {record:?}", "enregistrement tronqué : {record:?}")))
    }
}

/// Modes et objet d'index d'une entrée suivie (`1`, `2`), lus avec elle mais gardés hors de
/// `StatusEntry` pour contrôler l'index avant une validation ou un abandon.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Modes {
    /// Champ `sub` commençant par `S` : sous-module.
    pub submodule: bool,
    /// `mI` : mode dans l'index (`120000` : lien symbolique, `160000` : sous-module).
    pub index_mode: String,
    /// `mW` : type dans la copie de travail, sans suivre les liens (`000000` : absent).
    pub worktree_mode: String,
    /// `hI` : objet de l'index.
    pub index_oid: String,
}

impl Modes {
    fn of(f: &[&str]) -> Self {
        Self {
            submodule: f[1].starts_with('S'),
            index_mode: f[3].to_string(),
            worktree_mode: f[4].to_string(),
            index_oid: f[6].to_string(),
        }
    }
}

pub fn parse(output: &[u8]) -> Result<Porcelain, ParseError> {
    parse_with_modes(output).map(|(parsed, _)| parsed)
}

/// `parse`, avec les modes de chaque entrée, dans le même ordre (`None` hors `1` et `2`).
pub fn parse_with_modes(output: &[u8]) -> Result<(Porcelain, Vec<Option<Modes>>), ParseError> {
    // Chemins non UTF-8 (rares) : remplacés plutôt que de tout refuser.
    let text = String::from_utf8_lossy(output);
    let mut records = text.split('\0').filter(|r| !r.is_empty());
    let mut result = Porcelain::default();
    let mut modes = Vec::new();

    while let Some(record) = records.next() {
        let (tag, rest) = record.split_at(record.find(' ').unwrap_or(record.len()));
        let rest = rest.strip_prefix(' ').unwrap_or(rest);
        match tag {
            "#" => parse_header(rest, &mut result.branch),
            // 1 XY sub mH mI mW hH hI path
            "1" => {
                let f = fields(rest, 8)?;
                let (index, worktree) = xy(f[0])?;
                result.entries.push(StatusEntry {
                    kind: EntryKind::Changed,
                    path: f[7].to_string(),
                    orig_path: None,
                    index,
                    worktree,
                });
                modes.push(Some(Modes::of(&f)));
            }
            // 2 XY sub mH mI mW hH hI Xscore path NUL origPath
            "2" => {
                let f = fields(rest, 9)?;
                let (index, worktree) = xy(f[0])?;
                let orig = records
                    .next()
                    .ok_or_else(|| ParseError(tr_format!("Missing original path: {record:?}", "chemin d'origine absent : {record:?}")))?;
                let kind = if f[7].starts_with('C') {
                    EntryKind::Copied
                } else {
                    EntryKind::Renamed
                };
                result.entries.push(StatusEntry {
                    kind,
                    path: f[8].to_string(),
                    orig_path: Some(orig.to_string()),
                    index,
                    worktree,
                });
                modes.push(Some(Modes::of(&f)));
            }
            // u XY sub m1 m2 m3 mW h1 h2 h3 path
            "u" => {
                let f = fields(rest, 10)?;
                let (index, worktree) = xy(f[0])?;
                result.entries.push(StatusEntry {
                    kind: EntryKind::Unmerged,
                    path: f[9].to_string(),
                    orig_path: None,
                    index,
                    worktree,
                });
                modes.push(None);
            }
            "?" | "!" => {
                result.entries.push(StatusEntry {
                    kind: if tag == "?" {
                        EntryKind::Untracked
                    } else {
                        EntryKind::Ignored
                    },
                    path: rest.to_string(),
                    orig_path: None,
                    index: tag.chars().next().unwrap_or('?'),
                    worktree: tag.chars().next().unwrap_or('?'),
                });
                modes.push(None);
            }
            _ => return Err(ParseError(tr_format!("Unknown record: {record:?}", "enregistrement inconnu : {record:?}"))),
        }
    }
    Ok((result, modes))
}

fn parse_header(rest: &str, branch: &mut BranchInfo) {
    let (key, value) = rest.split_once(' ').unwrap_or((rest, ""));
    match key {
        "branch.oid" => branch.oid = (value != "(initial)").then(|| value.to_string()),
        "branch.head" => branch.head = (value != "(detached)").then(|| value.to_string()),
        "branch.upstream" => branch.upstream = Some(value.to_string()),
        "branch.ab" => {
            for part in value.split(' ') {
                if let Some(n) = part.strip_prefix('+') {
                    branch.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    branch.behind = n.parse().unwrap_or(0);
                }
            }
        }
        // En-têtes futurs (stash…) : ignorés.
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn z(lines: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for line in lines {
            out.extend_from_slice(line.as_bytes());
            out.push(0);
        }
        out
    }

    const OID: &str = "0123456789abcdef0123456789abcdef01234567";
    const H: &str = "100644 100644 100644 0123456789abcdef0123456789abcdef01234567 0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn branch_with_upstream() {
        let p = parse(&z(&[
            "# branch.oid 1111111111111111111111111111111111111111",
            "# branch.head main",
            "# branch.upstream origin/main",
            "# branch.ab +2 -5",
        ]))
        .unwrap();
        assert_eq!(
            p.branch,
            BranchInfo {
                head: Some("main".into()),
                oid: Some("1111111111111111111111111111111111111111".into()),
                upstream: Some("origin/main".into()),
                ahead: 2,
                behind: 5,
            }
        );
        assert!(p.entries.is_empty());
    }

    #[test]
    fn detached_head_and_initial() {
        let p = parse(&z(&["# branch.oid abcdef", "# branch.head (detached)"])).unwrap();
        assert_eq!(p.branch.head, None);
        assert_eq!(p.branch.oid.as_deref(), Some("abcdef"));

        let p = parse(&z(&["# branch.oid (initial)", "# branch.head master"])).unwrap();
        assert_eq!(p.branch.oid, None);
        assert_eq!(p.branch.head.as_deref(), Some("master"));
        assert_eq!(p.branch.upstream, None);
    }

    #[test]
    fn ordinary_entries_with_spaces_and_unicode() {
        let p = parse(&z(&[
            &format!("1 .M N... {H} src/main.rs"),
            &format!("1 A. N... {H} dossier avec espaces/été 😀.txt"),
            &format!("1 MD N... {H} a b"),
        ]))
        .unwrap();
        assert_eq!(p.entries.len(), 3);
        assert_eq!(p.entries[0].path, "src/main.rs");
        assert_eq!((p.entries[0].index, p.entries[0].worktree), ('.', 'M'));
        assert_eq!(p.entries[1].path, "dossier avec espaces/été 😀.txt");
        assert_eq!(p.entries[1].index, 'A');
        assert_eq!(p.entries[2].path, "a b");
        assert_eq!((p.entries[2].index, p.entries[2].worktree), ('M', 'D'));
        assert!(p.entries.iter().all(|e| e.kind == EntryKind::Changed));
    }

    #[test]
    fn rename_and_copy_take_the_next_field() {
        let p = parse(&z(&[
            &format!("2 R. N... {H} R100 new name.rs"),
            "old name.rs",
            &format!("2 C. N... {H} C75 copy.rs"),
            "orig.rs",
            "? after.txt",
        ]))
        .unwrap();
        assert_eq!(p.entries.len(), 3);
        assert_eq!(p.entries[0].kind, EntryKind::Renamed);
        assert_eq!(p.entries[0].path, "new name.rs");
        assert_eq!(p.entries[0].orig_path.as_deref(), Some("old name.rs"));
        assert_eq!(p.entries[1].kind, EntryKind::Copied);
        assert_eq!(p.entries[1].orig_path.as_deref(), Some("orig.rs"));
        assert_eq!(p.entries[2].kind, EntryKind::Untracked);
    }

    #[test]
    fn conflicts_untracked_ignored() {
        let p = parse(&z(&[
            &format!("u UU N... 100644 100644 100644 100644 {OID} {OID} {OID} conflit.txt"),
            "? nouveau fichier.txt",
            "! node_modules/",
            "! debug.log",
        ]))
        .unwrap();
        assert_eq!(p.entries[0].kind, EntryKind::Unmerged);
        assert_eq!(p.entries[0].path, "conflit.txt");
        assert_eq!((p.entries[0].index, p.entries[0].worktree), ('U', 'U'));
        assert_eq!(p.entries[1].kind, EntryKind::Untracked);
        assert_eq!(p.entries[1].path, "nouveau fichier.txt");
        assert_eq!(p.entries[2].kind, EntryKind::Ignored);
        assert_eq!(p.entries[2].path, "node_modules/");
        assert_eq!(p.entries[3].path, "debug.log");
    }

    #[test]
    fn modes_follow_each_entry() {
        let (p, modes) = parse_with_modes(&z(&[
            "# branch.oid (initial)",
            "1 MM N... 100644 100644 120000 aaaa bbbb lien",
            "2 R. S.M. 100644 160000 160000 aaaa cccc R100 sub",
            "old",
            "? n.txt",
            &format!("u UU N... 100644 100644 100644 100644 {OID} {OID} {OID} c.txt"),
        ]))
        .unwrap();
        assert_eq!(p.entries.len(), modes.len());
        assert_eq!(
            modes[0],
            Some(Modes { submodule: false, index_mode: "100644".into(), worktree_mode: "120000".into(), index_oid: "bbbb".into() })
        );
        let sub = modes[1].clone().unwrap();
        assert!(sub.submodule && sub.index_mode == "160000" && sub.index_oid == "cccc");
        assert_eq!((modes[2].clone(), modes[3].clone()), (None, None));
    }

    #[test]
    fn malformed_records_are_errors() {
        assert!(parse(&z(&["1 .M N..."])).is_err());
        assert!(parse(&z(&[&format!("2 R. N... {H} R100 only-new")])).is_err());
        assert!(parse(&z(&["x what"])).is_err());
        assert_eq!(parse(b"").unwrap(), Porcelain::default());
    }
}
