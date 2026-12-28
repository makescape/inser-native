//! Ce qu'un lien du fil nomme sur le disque (port de `review/links.ts`, lot 4, AC-4.2), d'après
//! Codescape (`review/file_links.rs`) : un fichier de la tâche et la ligne visée, ou rien pour une
//! adresse web ou une ancre. `src/a.rs:42`, `src/a.rs:42:7`, `src/a.rs#L12-L20`,
//! `file:///home/a%20b.rs` et `C:\x\a.ts` nomment un fichier. Le chemin n'est jamais résolu ici :
//! il part tel quel à `harness_read_file`, qui refuse ce qui sort du dossier de la tâche. Pur.

use std::sync::LazyLock;

use inser_core::session_panel::pr_discussions::{DiffSide, DiscussionReport, LocalVersion, ReviewThread};
use regex::Regex;

/// Un fichier nommé par un lien, et la ligne (à partir de 1) qu'il vise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTarget {
    pub path: String,
    pub line: Option<u32>,
}

/// Contrôles, espaces et caractères invisibles ou bidirectionnels : ils déguisent un chemin.
pub(crate) fn deceptive(c: char) -> bool {
    matches!(c as u32, 0x00..=0x1f | 0x7f..=0x9f | 0xad | 0x200b..=0x200f | 0x2028..=0x202e | 0x2060..=0x2064 | 0xfeff)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

static SCHEME_HEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z][A-Za-z0-9+.-]*$").expect("regex"));
static FILE_LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[^:]+:\d+(?::\d+)?$").expect("regex"));
static DRIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z]:").expect("regex"));
static SLASH_DRIVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/[A-Za-z]:").expect("regex"));

/// Un schéma d'au moins deux lettres : `C:` est un lecteur, pas un schéma.
fn has_scheme(value: &str) -> bool {
    value.find(':').is_some_and(|colon| colon >= 2 && SCHEME_HEAD.is_match(&value[..colon]))
}

fn strip_l(s: &str) -> Option<&str> {
    s.strip_prefix('L').or_else(|| s.strip_prefix('l'))
}

/// `#L12` ou `#L12-L20` (`-20` aussi) à la fin : où l'ancre commence, et sa première ligne.
fn line_anchor(value: &str) -> Option<(usize, u64)> {
    let hash = value.rfind('#')?;
    let rest = strip_l(&value[hash + 1..])?;
    let (first, end) = match rest.find('-') {
        None => (rest, None),
        Some(dash) => {
            let tail = &rest[dash + 1..];
            (&rest[..dash], Some(strip_l(tail).unwrap_or(tail)))
        }
    };
    if !digits(first) || end.is_some_and(|e| !digits(e)) {
        return None;
    }
    Some((hash, first.parse().ok()?))
}

/// `:42` ou `:42:7` à la fin : où il commence, et la ligne.
fn line_suffix(value: &str) -> Option<(usize, u64)> {
    let last = value.rfind(':')?;
    if !digits(&value[last + 1..]) {
        return None;
    }
    let head = &value[..last];
    if let Some(before) = head.rfind(':')
        && digits(&head[before + 1..])
    {
        return Some((before, head[before + 1..].parse().ok()?));
    }
    Some((last, value[last + 1..].parse().ok()?))
}

/// `decodeURIComponent` : `None` si le texte ne se décode pas.
pub fn decode_uri_component(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = value.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Ce qu'un lien nomme sur le disque, ou `None` pour une adresse web, une ancre ou un fichier
/// d'un autre hôte.
pub fn file_link(href: &str) -> Option<FileTarget> {
    let mut value = href.trim().to_string();
    if value.is_empty() || value.chars().any(deceptive) || value.starts_with('#') || value.starts_with('?') || value.starts_with("//") {
        return None;
    }
    if let Some((prefix, rest)) = value.split_at_checked("file:".len())
        && prefix.eq_ignore_ascii_case("file:")
    {
        let mut rest = rest.to_string();
        if let Some(after) = rest.strip_prefix("//") {
            let lower = after.to_ascii_lowercase();
            let local = after.starts_with('/') || lower.starts_with("localhost/") || DRIVE.is_match(after);
            // Un fichier d'un autre hôte est hors de portée d'une tâche.
            if !local {
                return None;
            }
            rest = if lower.starts_with("localhost") { after[9..].to_string() } else { after.to_string() };
        }
        // `/C:/x` est `C:/x`.
        if SLASH_DRIVE.is_match(&rest) {
            rest = rest[1..].to_string();
        }
        value = rest;
    } else if has_scheme(&value) && !FILE_LINE.is_match(&value) {
        // `a.rs:42` est un fichier, pas un schéma.
        return None;
    }
    // La ligne d'abord : un `%23L12` qui appartient au nom reste dans le nom.
    let found = line_anchor(&value).or_else(|| line_suffix(&value));
    let raw = found.map_or(value.as_str(), |(at, _)| &value[..at]);
    let path = decode_uri_component(raw).unwrap_or_else(|| raw.to_string());
    if path.is_empty() {
        return None;
    }
    let line = found.map(|(_, l)| l).filter(|l| *l >= 1).and_then(|l| u32::try_from(l).ok());
    Some(FileTarget { path, line })
}

// ---------- US13 · retours de revue (T067) ----------

/// Pourquoi un retour de revue n'ouvre pas les fichiers de la session : seule la discussion
/// originale sur GitHub est proposée.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JumpRefusal {
    /// Repris d'une lecture précédente, non relu.
    Unconfirmed,
    /// La ligne n'existe plus sur la révision courante (déplacée, fichier renommé).
    Outdated,
    /// La PR a avancé depuis la lecture.
    HeadMoved,
    /// Le retour, ou le dossier de la session, est sur une autre révision.
    OtherRevision,
    /// Le côté de la base : la session n'a que la tête.
    BaseSide,
    /// Un chemin qui sortirait du dépôt ou qui a dû être nettoyé.
    UnsafePath,
    /// La version locale n'a pas pu être vérifiée.
    UnknownVersion,
    /// Le dossier lu n'est pas, ou plus, la racine du dépôt de la session.
    OtherFolder,
    /// Le fichier est modifié localement : ses lignes ne sont plus celles de la revue.
    LocalChanges,
    /// Aucune ligne connue.
    NoLine,
}

/// Où mène un retour de revue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewJump {
    /// Le bon fichier de la session, au bon côté et sur la bonne révision.
    File(FileTarget),
    /// La discussion originale, et la raison qui empêche le saut.
    Original { url: String, why: JumpRefusal },
}

/// Un chemin relatif au dépôt, sans remontée, lecteur, schéma ni caractère trompeur.
pub fn safe_repo_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 400
        && !path.starts_with('/')
        && !path.contains(['\\', ':'])
        && !path.chars().any(deceptive)
        && path.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

fn same_folder(a: &str, b: &str) -> bool {
    let key = |p: &str| {
        let p = p.trim().replace('\\', "/");
        let p = p.trim_end_matches('/').to_string();
        if cfg!(windows) { p.to_lowercase() } else { p }
    };
    !a.trim().is_empty() && key(a) == key(b)
}

/// Le saut Editor d'un fil de revue, seulement si la cible est exacte : fil relu, ligne
/// courante, côté de la tête, révision du fil égale à la tête lue et à celle du dossier de la
/// session (`folder`), dossier racine du dépôt, fichier non modifié localement. Sinon, la
/// discussion originale.
pub fn review_jump(
    thread: &ReviewThread,
    report: &DiscussionReport,
    local: Option<&LocalVersion>,
    folder: Option<&str>,
) -> ReviewJump {
    let refuse = |why| ReviewJump::Original { url: thread.url.clone(), why };
    if thread.carried {
        return refuse(JumpRefusal::Unconfirmed);
    }
    let Some(anchor) = thread.current.as_ref().filter(|_| !thread.outdated) else {
        return refuse(JumpRefusal::Outdated);
    };
    if report.head_moved.is_some() {
        return refuse(JumpRefusal::HeadMoved);
    }
    let head = report.key.head_sha.as_str();
    if anchor.commit.as_deref() != Some(head) {
        return refuse(JumpRefusal::OtherRevision);
    }
    if anchor.side != DiffSide::Right {
        return refuse(JumpRefusal::BaseSide);
    }
    if thread.path_changed || !safe_repo_path(&thread.path) {
        return refuse(JumpRefusal::UnsafePath);
    }
    let Some(local) = local else {
        return refuse(JumpRefusal::UnknownVersion);
    };
    if !folder.is_some_and(|f| same_folder(f, &local.folder)) || !local.root_matches() {
        return refuse(JumpRefusal::OtherFolder);
    }
    if local.head != head {
        return refuse(JumpRefusal::OtherRevision);
    }
    if local.changed(&thread.path) {
        return refuse(JumpRefusal::LocalChanges);
    }
    let line = anchor.start_line.or(anchor.line);
    if line.is_none() && !thread.file_level {
        return refuse(JumpRefusal::NoLine);
    }
    ReviewJump::File(FileTarget { path: thread.path.clone(), line })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &str, line: Option<u32>) -> Option<FileTarget> {
        Some(FileTarget { path: path.into(), line })
    }

    /// « un chemin absolu ou relatif est un fichier »
    #[test]
    fn chemin_absolu_ou_relatif() {
        assert_eq!(file_link("/home/kev/app-shell.tsx"), at("/home/kev/app-shell.tsx", None));
        assert_eq!(file_link("apps/web/layout.tsx"), at("apps/web/layout.tsx", None));
        assert_eq!(file_link("C:\\escape\\worktrees\\a.ts"), at("C:\\escape\\worktrees\\a.ts", None));
    }

    #[test]
    fn chemin_utf8_et_prefixe_fichier() {
        assert_eq!(file_link("src/été.rs:42"), at("src/été.rs", Some(42)));
        assert_eq!(file_link("中文.rs#L2"), at("中文.rs", Some(2)));
        assert_eq!(file_link("src/🚀.rs"), at("src/🚀.rs", None));
        assert_eq!(file_link("FiLe:///src/été.rs:3"), at("/src/été.rs", Some(3)));
    }

    /// « la ligne se lit à la fin du chemin »
    #[test]
    fn ligne_en_fin_de_chemin() {
        assert_eq!(file_link("src/a.ts:42"), at("src/a.ts", Some(42)));
        assert_eq!(file_link("src/a.ts:42:7"), at("src/a.ts", Some(42)));
        assert_eq!(file_link("src/a.ts#L12"), at("src/a.ts", Some(12)));
        assert_eq!(file_link("src/a.ts#L12-L20"), at("src/a.ts", Some(12)));
        assert_eq!(file_link("src/a.ts#l12-20"), at("src/a.ts", Some(12)));
        assert_eq!(file_link("C:/x/a.ts:3"), at("C:/x/a.ts", Some(3)));
        assert_eq!(file_link("a.rs:42"), at("a.rs", Some(42)));
        assert_eq!(file_link("main.rs:4:2"), at("main.rs", Some(4)));
        assert_eq!(file_link("a.rs:0"), at("a.rs", None));
    }

    /// « adresses file:// et caractères encodés : le chemin du disque »
    #[test]
    fn adresses_file_et_encodage() {
        assert_eq!(file_link("file:///home/kev/a%20b.ts"), at("/home/kev/a b.ts", None));
        assert_eq!(file_link("file:///C:/x/a.ts"), at("C:/x/a.ts", None));
        assert_eq!(file_link("file://localhost/home/a.ts#L3"), at("/home/a.ts", Some(3)));
        assert_eq!(file_link("C:%5Cx%5Ca.ts"), at("C:\\x\\a.ts", None));
        assert_eq!(file_link("src/a%2.ts"), at("src/a%2.ts", None));
    }

    /// « les caractères réservés d'un nom restent dans le nom »
    #[test]
    fn caracteres_reserves() {
        assert_eq!(file_link("src/a%23b.ts"), at("src/a#b.ts", None));
        assert_eq!(file_link("src/a%23L12"), at("src/a#L12", None));
        assert_eq!(file_link("src/a%23b.ts:4"), at("src/a#b.ts", Some(4)));
    }

    /// « une adresse web, une ancre ou un fichier d'un autre hôte n'est pas un fichier »
    #[test]
    fn pas_un_fichier() {
        for href in ["file://serveur/partage/a.ts", "https://example.com/a.ts", "mailto:a@b.c", "#titre", "?q=1", "//example.com/a", "", "  ", "javascript:alert(1)", "a.ts\u{202e}"] {
            assert_eq!(file_link(href), None, "{href:?}");
        }
    }

    /// T067 · Un retour de revue n'ouvre un fichier de la session que sur la bonne révision, le
    /// bon côté et une ligne qui existe encore ; sinon la discussion originale.
    mod review_jumps {
        use super::super::*;
        use inser_core::session_panel::pr_discussions::{Anchor, DiscussionKey};
        use inser_core::session_panel::pr_link::PrRef;

        const FOLDER: &str = "/synth/worktrees/task-a";
        const URL: &str = "https://github.com/acme/app/pull/12#discussion_r901";

        fn head() -> String {
            format!("1212aaa{}", "2".repeat(33))
        }

        fn other() -> String {
            format!("3434ccc{}", "4".repeat(33))
        }

        fn report() -> DiscussionReport {
            let key = DiscussionKey::new(PrRef::github("acme", "app", 12).unwrap(), "synth-user", &head()).unwrap();
            let mut report = DiscussionReport::unread(key, 0);
            report.local = Ok(local());
            report
        }

        fn local() -> LocalVersion {
            LocalVersion { folder: FOLDER.into(), root: FOLDER.into(), head: head(), changed_paths: vec![], truncated: false }
        }

        fn thread() -> ReviewThread {
            let anchor = |line: u32, commit: String| Anchor { start_line: None, line: Some(line), side: DiffSide::Right, commit: Some(commit) };
            ReviewThread {
                id: "PRRT_1".into(),
                comment_id: Some(901),
                url: URL.into(),
                author: Some("relectrice".into()),
                path: "src/a.rs".into(),
                path_changed: false,
                file_level: false,
                resolved: false,
                outdated: false,
                resolved_by: None,
                current: Some(anchor(10, head())),
                original: Some(anchor(7, other())),
                excerpt: "+c".into(),
                body: "Demande".into(),
                comments: 1,
                last_at_ms: None,
                last_author: None,
                carried: false,
            }
        }

        fn jump(t: &ReviewThread, r: &DiscussionReport) -> ReviewJump {
            review_jump(t, r, r.local.as_ref().ok(), Some(FOLDER))
        }

        fn refused(why: JumpRefusal) -> ReviewJump {
            ReviewJump::Original { url: URL.into(), why }
        }

        #[test]
        fn cible_exacte_sur_la_tete() {
            let (t, r) = (thread(), report());
            assert_eq!(jump(&t, &r), ReviewJump::File(FileTarget { path: "src/a.rs".into(), line: Some(10) }));
            // Une plage s'ouvre sur sa première ligne ; un fil résolu reste ouvrable.
            let mut range = thread();
            range.resolved = true;
            range.current.as_mut().unwrap().start_line = Some(8);
            assert_eq!(jump(&range, &r), ReviewJump::File(FileTarget { path: "src/a.rs".into(), line: Some(8) }));
            // Un commentaire sur le fichier entier ouvre le fichier sans ligne.
            let mut file = thread();
            file.file_level = true;
            file.current.as_mut().unwrap().line = None;
            assert_eq!(jump(&file, &r), ReviewJump::File(FileTarget { path: "src/a.rs".into(), line: None }));
        }

        /// AC-13.2 · Un renommage rend la ligne introuvable : aucun saut vers une autre ligne.
        #[test]
        fn ligne_disparue_ou_fil_ancien() {
            let r = report();
            let mut renamed = thread();
            renamed.outdated = true;
            renamed.path = "src/old_name.rs".into();
            renamed.current = None;
            assert_eq!(jump(&renamed, &r), refused(JumpRefusal::Outdated));
            let mut no_line = thread();
            no_line.current.as_mut().unwrap().line = None;
            assert_eq!(jump(&no_line, &r), refused(JumpRefusal::NoLine));
            let mut carried = thread();
            carried.carried = true;
            assert_eq!(jump(&carried, &r), refused(JumpRefusal::Unconfirmed));
        }

        /// SC-013 · Aucun lien n'ouvre une ligne d'une autre révision.
        #[test]
        fn jamais_une_autre_revision() {
            let t = thread();
            let mut moved = report();
            moved.head_moved = Some(other());
            assert_eq!(jump(&t, &moved), refused(JumpRefusal::HeadMoved));
            let mut stale = thread();
            stale.current.as_mut().unwrap().commit = Some(other());
            assert_eq!(jump(&stale, &report()), refused(JumpRefusal::OtherRevision));
            let mut unknown = thread();
            unknown.current.as_mut().unwrap().commit = None;
            assert_eq!(jump(&unknown, &report()), refused(JumpRefusal::OtherRevision));
            let mut behind = report();
            behind.local = Ok(LocalVersion { head: other(), ..local() });
            assert_eq!(jump(&t, &behind), refused(JumpRefusal::OtherRevision));
            let mut changed = report();
            changed.local = Ok(LocalVersion { changed_paths: vec!["src/a.rs".into()], ..local() });
            assert_eq!(jump(&t, &changed), refused(JumpRefusal::LocalChanges));
            let mut many = report();
            many.local = Ok(LocalVersion { truncated: true, ..local() });
            assert_eq!(jump(&t, &many), refused(JumpRefusal::LocalChanges));
            let mut unread = report();
            unread.local = Err("x".into());
            assert_eq!(jump(&t, &unread), refused(JumpRefusal::UnknownVersion));
        }

        #[test]
        fn bon_cote_et_bonne_racine() {
            let r = report();
            let mut base = thread();
            base.current.as_mut().unwrap().side = DiffSide::Left;
            assert_eq!(jump(&base, &r), refused(JumpRefusal::BaseSide));
            let mut sub = report();
            sub.local = Ok(LocalVersion { root: "/synth/worktrees".into(), ..local() });
            assert_eq!(jump(&thread(), &sub), refused(JumpRefusal::OtherFolder));
            assert_eq!(review_jump(&thread(), &r, r.local.as_ref().ok(), Some("/synth/worktrees/task-b")), refused(JumpRefusal::OtherFolder));
            assert_eq!(review_jump(&thread(), &r, r.local.as_ref().ok(), None), refused(JumpRefusal::OtherFolder));
            for path in ["../secret", "/etc/passwd", "C:/x.rs", "src\\a.rs", "src/./a.rs", "src//a.rs", "a\u{202e}.rs", ""] {
                let mut t = thread();
                t.path = path.into();
                assert_eq!(jump(&t, &r), refused(JumpRefusal::UnsafePath), "{path:?}");
            }
            let mut cleaned = thread();
            cleaned.path_changed = true;
            assert_eq!(jump(&cleaned, &r), refused(JumpRefusal::UnsafePath));
        }
    }
}
