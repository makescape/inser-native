
use crate::tr_format;

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_matcher::LineTerminator;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkMatch};
use ignore::{WalkBuilder, WalkState};
use tokio::fs;

use super::{
    local_exec, local_process, local_pty, local_watch, Backend, BackendError, CancelToken,
    DirEntry, ExecOutput, ExecRequest, FileList, FileMatches, LineMatch, Process, ProcessRequest,
    ProcessSink, Pty, PtyOptions, PtySink, Result, SaveBase, SaveOutcome, SearchQuery,
    SearchSink, SearchSummary, WatchHandle, WatchSink, DEFAULT_MAX_MATCHES,
};

pub(crate) mod save;

pub(crate) const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
/// Occurrences relevées au plus par ligne.
pub(crate) const MAX_RANGES_PER_LINE: usize = 100;
/// Longueur maximale d'un extrait, en unités UTF-16.
pub(crate) const PREVIEW_MAX: usize = 240;
/// Si la première occurrence est plus loin que ça, l'extrait commence juste avant elle.
const PREVIEW_LEAD: u32 = 60;
const PREVIEW_CONTEXT: u32 = 24;

pub struct LocalBackend;

/// Le fichier peut grandir après la lecture de sa taille. Lire au plus un octet de plus
/// pour distinguer la limite exacte d'un fichier incomplet, y compris pour la copie de secours.
fn read_limited(reader: impl io::Read, size: u64, limit: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let mb = 1024 * 1024;
    let too_large = |n: u64| BackendError::TooLarge(n.div_ceil(mb), limit / mb);
    if size > limit {
        return Err(too_large(size));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    reader.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(too_large(bytes.len() as u64));
    }
    Ok(bytes)
}

#[async_trait]
impl Backend for LocalBackend {
    async fn read_dir(&self, path: &Path) -> Result<Vec<DirEntry>> {
        let mut reader = fs::read_dir(path).await?;
        let mut entries = Vec::new();
        while let Some(entry) = reader.next_entry().await? {
            // metadata() suit les liens symboliques ; un lien cassé est listé comme fichier.
            let is_dir = fs::metadata(entry.path())
                .await
                .map(|m| m.is_dir())
                .unwrap_or(false);
            entries.push(DirEntry {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: entry.path().to_string_lossy().into_owned(),
                is_dir,
            });
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(entries)
    }

    async fn read_file(&self, path: &Path) -> Result<String> {
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let file = std::fs::File::open(path)?;
            let bytes = read_limited(&file, file.metadata()?.len(), MAX_FILE_BYTES)?;
            String::from_utf8(bytes).map_err(|_| BackendError::NotUtf8)
        })
        .await
        .map_err(|e| BackendError::Other(e.to_string()))?
    }

    async fn write_file(&self, path: &Path, contents: &str) -> Result<()> {
        // Même écriture sûre que `save_file`, sans contrôle de la version.
        self.save_file(path, contents, &SaveBase::Any).await.map(|_| ())
    }

    async fn save_file(&self, path: &Path, contents: &str, base: &SaveBase) -> Result<SaveOutcome> {
        let (path, contents, base) = (path.to_path_buf(), contents.to_owned(), *base);
        // Écritures et fsync bloquent : hors du runtime async.
        tokio::task::spawn_blocking(move || save::save(&path, contents.as_bytes(), &base))
            .await
            .map_err(|e| BackendError::Other(e.to_string()))?
    }

    async fn list_files(&self, root: &Path, limit: usize) -> Result<FileList> {
        let root = root.to_path_buf();
        // Le parcours est bloquant : hors du runtime async.
        tokio::task::spawn_blocking(move || list_files_sync(&root, limit))
            .await
            .map_err(|e| BackendError::Other(e.to_string()))?
    }

    async fn search(
        &self,
        root: &Path,
        query: &SearchQuery,
        sink: Arc<dyn SearchSink>,
        cancel: CancelToken,
    ) -> Result<SearchSummary> {
        let root = root.to_path_buf();
        let query = query.clone();
        tokio::task::spawn_blocking(move || search_sync(&root, &query, sink.as_ref(), &cancel))
            .await
            .map_err(|e| BackendError::Other(e.to_string()))?
    }

    async fn exec(&self, request: &ExecRequest, cancel: CancelToken) -> Result<ExecOutput> {
        local_exec::exec(request, cancel).await
    }

    async fn spawn_pty(&self, options: &PtyOptions, sink: Arc<dyn PtySink>) -> Result<Box<dyn Pty>> {
        let options = options.clone();
        // L'ouverture de ConPTY et le lancement du shell bloquent un peu.
        let pty = tokio::task::spawn_blocking(move || local_pty::spawn(&options, sink))
            .await
            .map_err(|e| BackendError::Other(e.to_string()))??;
        Ok(Box::new(pty))
    }

    async fn spawn_process(
        &self,
        request: &ProcessRequest,
        sink: Arc<dyn ProcessSink>,
    ) -> Result<Box<dyn Process>> {
        Ok(Box::new(local_process::spawn(request, sink)?))
    }

    async fn which(&self, program: &str) -> Result<Option<String>> {
        Ok(local_process::which(program).map(|p| p.to_string_lossy().into_owned()))
    }

    async fn watch(&self, root: &Path, sink: Arc<dyn WatchSink>) -> Result<Box<dyn WatchHandle>> {
        let root = root.to_path_buf();
        let watch = tokio::task::spawn_blocking(move || local_watch::watch(&root, sink))
            .await
            .map_err(|e| BackendError::Other(e.to_string()))??;
        Ok(Box::new(watch))
    }
}

/// Parcours commun à la liste et à la recherche : `.gitignore` (même hors
/// dépôt git), `.ignore`, exclusions globales de git, fichiers cachés sautés.
fn walker(root: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(true)
        .ignore(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(false)
        .parents(true)
        .follow_links(false);
    builder
}

fn ensure_dir(root: &Path) -> Result<()> {
    if root.is_dir() {
        Ok(())
    } else {
        Err(BackendError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            tr_format!("Folder not found: {}", "dossier introuvable : {}", root.display()),
        )))
    }
}

fn is_file(entry: &ignore::DirEntry) -> bool {
    match entry.file_type() {
        Some(t) if t.is_file() => true,
        // Lien symbolique vers un fichier : listé, sans suivre les dossiers.
        Some(t) if t.is_symlink() => entry.path().is_file(),
        _ => false,
    }
}

/// Chemin relatif à `root`, séparé par `/` quel que soit le système.
fn relative(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Vec<_> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub(crate) fn list_files_sync(root: &Path, limit: usize) -> Result<FileList> {
    ensure_dir(root)?;
    let files = Mutex::new(Vec::new());
    let truncated = AtomicBool::new(false);

    walker(root).build_parallel().run(|| {
        Box::new(|entry| {
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !is_file(&entry) {
                return WalkState::Continue;
            }
            let Some(rel) = relative(root, entry.path()) else {
                return WalkState::Continue;
            };
            let mut files = files.lock().unwrap();
            if files.len() >= limit {
                truncated.store(true, Ordering::Relaxed);
                return WalkState::Quit;
            }
            files.push(rel);
            WalkState::Continue
        })
    });

    let mut files = files.into_inner().unwrap();
    files.sort_unstable();
    Ok(FileList {
        files,
        truncated: truncated.into_inner(),
    })
}

pub(crate) fn build_matcher(query: &SearchQuery) -> Result<RegexMatcher> {
    RegexMatcherBuilder::new()
        .case_insensitive(!query.case_sensitive)
        .word(query.whole_word)
        .fixed_strings(!query.regex)
        .crlf(true)
        .ban_byte(Some(0))
        .build(&query.pattern)
        .map_err(|e| BackendError::InvalidPattern(e.to_string()))
}

pub(crate) fn search_sync(
    root: &Path,
    query: &SearchQuery,
    sink: &dyn SearchSink,
    cancel: &CancelToken,
) -> Result<SearchSummary> {
    let matcher = build_matcher(query)?;
    ensure_dir(root)?;
    if query.pattern.is_empty() {
        return Ok(SearchSummary::default());
    }
    let max = query.max_matches.unwrap_or(DEFAULT_MAX_MATCHES).max(1);
    let found = AtomicUsize::new(0);
    let files = AtomicUsize::new(0);
    let capped = AtomicBool::new(false);

    walker(root).build_parallel().run(|| {
        let matcher = matcher.clone();
        let mut searcher = SearcherBuilder::new()
            .line_terminator(LineTerminator::crlf())
            .binary_detection(BinaryDetection::quit(0))
            .line_number(true)
            .build();
        let (found, files, capped) = (&found, &files, &capped);
        Box::new(move |entry| {
            if cancel.is_cancelled() || capped.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }
            let Ok(entry) = entry else {
                return WalkState::Continue;
            };
            if !is_file(&entry) {
                return WalkState::Continue;
            }
            if entry.metadata().map(|m| m.len() > MAX_FILE_BYTES).unwrap_or(true) {
                return WalkState::Continue;
            }
            let mut collector = Collector {
                matcher: &matcher,
                cancel,
                found,
                max,
                lines: Vec::new(),
                count: 0,
                binary: false,
                capped: false,
            };
            if searcher
                .search_path(&matcher, entry.path(), &mut collector)
                .is_err()
            {
                return WalkState::Continue;
            }
            // Un fichier binaire est écarté, même si des lignes avaient déjà correspondu.
            if collector.binary || collector.lines.is_empty() || cancel.is_cancelled() {
                return WalkState::Continue;
            }
            let Some(path) = relative(root, entry.path()) else {
                return WalkState::Continue;
            };
            let total = found.fetch_add(collector.count, Ordering::Relaxed) + collector.count;
            files.fetch_add(1, Ordering::Relaxed);
            sink.file(FileMatches {
                path,
                matches: collector.lines,
            });
            if collector.capped || total >= max {
                capped.store(true, Ordering::Relaxed);
                return WalkState::Quit;
            }
            WalkState::Continue
        })
    });

    Ok(SearchSummary {
        files: files.into_inner(),
        matches: found.into_inner(),
        truncated: capped.into_inner(),
        cancelled: cancel.is_cancelled(),
    })
}

/// Relève les lignes correspondantes d'un fichier.
struct Collector<'a> {
    matcher: &'a RegexMatcher,
    cancel: &'a CancelToken,
    /// Occurrences déjà publiées par les autres fichiers.
    found: &'a AtomicUsize,
    max: usize,
    lines: Vec<LineMatch>,
    count: usize,
    binary: bool,
    capped: bool,
}

impl Sink for Collector<'_> {
    type Error = io::Error;

    fn matched(&mut self, _searcher: &Searcher, mat: &SinkMatch<'_>) -> io::Result<bool> {
        if self.cancel.is_cancelled() {
            return Ok(false);
        }
        let line = trim_eol(mat.bytes());
        let mut ranges = Vec::new();
        self.matcher
            .find_iter(line, |m| {
                ranges.push((m.start(), m.end()));
                ranges.len() < MAX_RANGES_PER_LINE
            })
            .map_err(|e| io::Error::other(e.to_string()))?;
        if ranges.is_empty() {
            return Ok(true);
        }
        self.count += ranges.len();
        self.lines
            .push(line_match(mat.line_number().unwrap_or(0), line, &ranges));
        if self.found.load(Ordering::Relaxed) + self.count >= self.max {
            self.capped = true;
            return Ok(false);
        }
        Ok(true)
    }

    fn binary_data(&mut self, _searcher: &Searcher, _offset: u64) -> io::Result<bool> {
        self.binary = true;
        Ok(false)
    }
}

pub(crate) fn trim_eol(mut line: &[u8]) -> &[u8] {
    while let [rest @ .., b'\n' | b'\r'] = line {
        line = rest;
    }
    line
}

/// Convertit des positions en octets (croissantes) en positions UTF-16.
fn utf16_offsets(line: &[u8], offsets: &[usize]) -> Vec<u32> {
    match std::str::from_utf8(line) {
        Ok(text) => {
            let mut out = Vec::with_capacity(offsets.len());
            let mut chars = text.char_indices().peekable();
            let mut units = 0u32;
            for &offset in offsets {
                while let Some(&(at, c)) = chars.peek() {
                    if at >= offset {
                        break;
                    }
                    units += c.len_utf16() as u32;
                    chars.next();
                }
                out.push(units);
            }
            out
        }
        // Rare (fichier non UTF-8) : l'éditeur ne l'ouvrira pas, on reste approximatif.
        Err(_) => offsets
            .iter()
            .map(|&o| String::from_utf8_lossy(&line[..o]).encode_utf16().count() as u32)
            .collect(),
    }
}

pub(crate) fn line_match(line_no: u64, line: &[u8], ranges: &[(usize, usize)]) -> LineMatch {
    let bytes: Vec<usize> = ranges.iter().flat_map(|&(s, e)| [s, e]).collect();
    let units16 = utf16_offsets(line, &bytes);
    let ranges16: Vec<(u32, u32)> = units16.chunks(2).map(|p| (p[0], p[1])).collect();
    let units: Vec<u16> = String::from_utf8_lossy(line).encode_utf16().collect();

    let indent = units
        .iter()
        .take_while(|&&u| u == b' ' as u16 || u == b'\t' as u16)
        .count() as u32;
    let first = ranges16[0].0;
    let (start, ellipsis) = if first > indent + PREVIEW_LEAD {
        (first - PREVIEW_CONTEXT, true)
    } else {
        (indent.min(first), false)
    };
    let end = (start as usize + PREVIEW_MAX).min(units.len()) as u32;

    let mut preview = String::new();
    if ellipsis {
        preview.push('…');
    }
    preview.push_str(&String::from_utf16_lossy(&units[start as usize..end as usize]));
    let shift = u32::from(ellipsis);
    let preview_ranges = ranges16
        .iter()
        .filter(|&&(s, e)| e >= start && s <= end)
        .map(|&(s, e)| [s.max(start) - start + shift, e.min(end) - start + shift])
        .collect();

    LineMatch {
        line: line_no,
        col: first + 1,
        end_col: ranges16[0].1 + 1,
        preview,
        ranges: preview_ranges,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn une_lecture_bornee_refuse_un_fichier_qui_grandit() {
        let mut reader = io::Cursor::new(b"123456789");
        assert!(matches!(read_limited(&mut reader, 3, 6), Err(BackendError::TooLarge(_, _))));
        assert_eq!(reader.position(), 7);
        assert_eq!(read_limited(&b"123456"[..], 3, 6).unwrap(), b"123456");
        assert_eq!(read_limited(&b"abc"[..], 6, 6).unwrap(), b"abc");
    }

    struct Collect(Mutex<Vec<FileMatches>>);

    impl SearchSink for Collect {
        fn file(&self, matches: FileMatches) {
            self.0.lock().unwrap().push(matches);
        }
    }

    impl Collect {
        fn new() -> Self {
            Collect(Mutex::new(Vec::new()))
        }
        fn paths(&self) -> Vec<String> {
            let mut paths: Vec<_> = self.0.lock().unwrap().iter().map(|f| f.path.clone()).collect();
            paths.sort();
            paths
        }
    }

    fn write(root: &Path, rel: &str, contents: &[u8]) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn query(pattern: &str) -> SearchQuery {
        SearchQuery {
            pattern: pattern.into(),
            case_sensitive: false,
            whole_word: false,
            regex: false,
            max_matches: None,
        }
    }

    fn run(root: &Path, q: &SearchQuery) -> (SearchSummary, Collect) {
        let sink = Collect::new();
        let summary = search_sync(root, q, &sink, &CancelToken::default()).unwrap();
        (summary, sink)
    }

    #[test]
    fn list_respects_gitignore_and_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, ".gitignore", b"target/\n*.log\n");
        write(root, "src/main.rs", b"fn main() {}");
        write(root, "src/deep/mod.rs", b"");
        write(root, "README.md", b"");
        write(root, "debug.log", b"");
        write(root, "target/out.bin", b"");
        write(root, ".hidden/secret.txt", b"");
        write(root, ".env", b"");

        let list = list_files_sync(root, 1000).unwrap();
        assert_eq!(list.files, vec!["README.md", "src/deep/mod.rs", "src/main.rs"]);
        assert!(!list.truncated);
    }

    #[test]
    fn list_nested_gitignore_and_cap() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "a/.gitignore", b"gen.ts\n");
        write(root, "a/gen.ts", b"");
        write(root, "a/keep.ts", b"");
        for i in 0..10 {
            write(root, &format!("many/{i}.txt"), b"");
        }
        let all = list_files_sync(root, 1000).unwrap();
        assert!(all.files.iter().any(|i| i == "a/keep.ts"));
        assert!(!all.files.iter().any(|i| i == "a/gen.ts"));
        assert_eq!(all.files.len(), 11);

        let capped = list_files_sync(root, 4).unwrap();
        assert_eq!(capped.files.len(), 4);
        assert!(capped.truncated);
    }

    #[test]
    fn list_missing_root_is_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(list_files_sync(&dir.path().join("nope"), 10).is_err());
    }

    #[test]
    fn search_case_sensitivity() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "a.txt", b"Hello world\nhello again\nHELLO\n");

        let (summary, sink) = run(root, &query("hello"));
        assert_eq!(summary.matches, 3);
        assert_eq!(summary.files, 1);

        let mut q = query("hello");
        q.case_sensitive = true;
        let (summary, sink2) = run(root, &q);
        assert_eq!(summary.matches, 1);
        let files = sink2.0.lock().unwrap();
        assert_eq!(files[0].matches[0].line, 2);
        drop(sink);
    }

    #[test]
    fn search_whole_word() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "a.rs", b"let foo = 1;\nlet foobar = foo_bar;\nfoo\n");

        let (summary, _) = run(root, &query("foo"));
        assert_eq!(summary.matches, 4);

        let mut q = query("foo");
        q.whole_word = true;
        let (summary, sink) = run(root, &q);
        assert_eq!(summary.matches, 2);
        let files = sink.0.lock().unwrap();
        let lines: Vec<u64> = files[0].matches.iter().map(|m| m.line).collect();
        assert_eq!(lines, vec![1, 3]);
    }

    #[test]
    fn search_regex_and_literal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "a.txt", b"value: 42\nvalue: x\nprice (a+b)\n");

        let mut q = query(r"value: \d+");
        q.regex = true;
        let (summary, sink) = run(root, &q);
        assert_eq!(summary.matches, 1);
        assert_eq!(sink.0.lock().unwrap()[0].matches[0].line, 1);

        // Sans regex, les métacaractères sont littéraux.
        let (summary, _) = run(root, &query("(a+b)"));
        assert_eq!(summary.matches, 1);

        let mut bad = query("(unclosed");
        bad.regex = true;
        let err = search_sync(root, &bad, &Collect::new(), &CancelToken::default()).unwrap_err();
        assert!(matches!(err, BackendError::InvalidPattern(_)));
    }

    #[test]
    fn search_columns_are_utf16_and_crlf_safe() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "a.txt", "première ligne\r\n    café 😀 café\r\n".as_bytes());

        let (summary, sink) = run(root, &query("café"));
        assert_eq!(summary.matches, 2);
        let files = sink.0.lock().unwrap();
        let m = &files[0].matches[0];
        assert_eq!(m.line, 2);
        assert_eq!((m.col, m.end_col), (5, 9));
        // Indentation retirée de l'extrait, emoji = 2 unités UTF-16.
        assert_eq!(m.preview, "café 😀 café");
        assert_eq!(m.ranges, vec![[0, 4], [8, 12]]);

        // `$` correspond avant \r\n.
        let mut q = query(r"café$");
        q.regex = true;
        let (summary, _) = run(root, &q);
        assert_eq!(summary.matches, 1);
    }

    #[test]
    fn search_long_line_preview_is_windowed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let line = format!("{}needle{}", "x".repeat(500), "y".repeat(500));
        write(root, "min.js", line.as_bytes());

        let (_, sink) = run(root, &query("needle"));
        let files = sink.0.lock().unwrap();
        let m = &files[0].matches[0];
        assert_eq!(m.col, 501);
        assert!(m.preview.starts_with('…'));
        assert!(m.preview.encode_utf16().count() <= PREVIEW_MAX + 1);
        let [s, e] = m.ranges[0];
        let units: Vec<u16> = m.preview.encode_utf16().collect();
        assert_eq!(String::from_utf16_lossy(&units[s as usize..e as usize]), "needle");
    }

    #[test]
    fn search_skips_binary_and_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, ".gitignore", b"ignored/\n");
        write(root, "text.txt", b"needle\n");
        write(root, "blob.bin", b"needle\n\0\x01\x02needle\n");
        write(root, "ignored/x.txt", b"needle\n");
        write(root, ".hidden.txt", b"needle\n");

        let (summary, sink) = run(root, &query("needle"));
        assert_eq!(sink.paths(), vec!["text.txt"]);
        assert_eq!(summary.matches, 1);
    }

    #[test]
    fn search_cap_truncates() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for i in 0..20 {
            write(root, &format!("f{i}.txt"), b"hit\nhit\nhit\n");
        }
        let mut q = query("hit");
        q.max_matches = Some(10);
        let (summary, _) = run(root, &q);
        assert!(summary.truncated);
        assert!(summary.matches >= 10 && summary.matches < 60);
        assert!(!summary.cancelled);

        let (summary, _) = run(root, &query("hit"));
        assert!(!summary.truncated);
        assert_eq!(summary.matches, 60);
    }

    #[test]
    fn search_cancelled_before_start() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, "a.txt", b"hit\n");
        let cancel = CancelToken::default();
        cancel.cancel();
        let sink = Collect::new();
        let summary = search_sync(root, &query("hit"), &sink, &cancel).unwrap();
        assert!(summary.cancelled);
        assert_eq!(summary.files, 0);
        assert!(sink.paths().is_empty());
    }

    #[test]
    fn search_cancelled_midway() {
        struct CancelAfterFirst {
            cancel: CancelToken,
            seen: AtomicUsize,
        }
        impl SearchSink for CancelAfterFirst {
            fn file(&self, _: FileMatches) {
                self.seen.fetch_add(1, Ordering::Relaxed);
                self.cancel.cancel();
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for i in 0..500 {
            write(root, &format!("d{}/f{i}.txt", i % 10), b"hit\n");
        }
        let cancel = CancelToken::default();
        let sink = CancelAfterFirst {
            cancel: cancel.clone(),
            seen: AtomicUsize::new(0),
        };
        let summary = search_sync(root, &query("hit"), &sink, &cancel).unwrap();
        assert!(summary.cancelled);
        let seen = sink.seen.load(Ordering::Relaxed);
        assert!((1..500).contains(&seen), "seen = {seen}");
    }

    #[tokio::test]
    async fn backend_trait_runs_off_the_runtime() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "a/b.txt", b"needle\n");
        let backend = LocalBackend;
        let list = backend.list_files(dir.path(), 10).await.unwrap();
        assert_eq!(list.files, vec!["a/b.txt"]);
        let sink = Arc::new(Collect::new());
        let summary = backend
            .search(dir.path(), &query("NEEDLE"), sink.clone(), CancelToken::default())
            .await
            .unwrap();
        assert_eq!(summary.matches, 1);
        assert_eq!(sink.paths(), vec!["a/b.txt"]);
    }
}
