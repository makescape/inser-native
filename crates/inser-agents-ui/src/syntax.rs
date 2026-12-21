//! Coloration syntaxique des blocs de code du fil et des lignes de revue : tree-sitter de
//! gpui-kit, couleurs du thème courant (`highlight_theme`, tiré des tokens `syn-*` d'inser).
//! Les résultats sont gardés (par langage et texte) : rendre une image ne recolore rien.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::LazyLock;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::highlighter::SyntaxHighlighter;
use gpui_kit::component::input::Rope;
use gpui_kit::{App, HighlightStyle};
use regex::Regex;

/// Styles d'un texte : plages en octets.
pub type Highlights = Rc<Vec<(Range<usize>, HighlightStyle)>>;

/// Le nom de langage de tree-sitter pour une étiquette de bloc de code (` ```ts `).
pub fn language_of(tag: &str) -> Option<&'static str> {
    let tag = tag.trim().to_ascii_lowercase();
    let name = match tag.as_str() {
        "rust" | "rs" => "rust",
        "ts" | "typescript" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "javascript" | "mjs" | "cjs" | "jsx" => "javascript",
        "py" | "python" => "python",
        "html" | "htm" | "xml" | "svg" => "html",
        "css" | "scss" => "css",
        "md" | "markdown" => "markdown",
        "make" | "makefile" | "mk" => "make",
        "json" | "jsonc" | "json5" => "json",
        "bash" | "sh" | "shell" | "zsh" => SHELL,
        _ => return None,
    };
    Some(name)
}

const CACHE_MAX: usize = 512;
const SHELL: &str = "bash";
/// Clé de cache d'une commande dont les morceaux sont colorés dans leur langage.
const SHELL_AND_PARTS: &str = "bash+";

/// Le programme qui lit un script sur son entrée ou en argument.
fn interpreter(name: &str) -> Option<&'static str> {
    match name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.') {
        "python" | "pypy" => Some("python"),
        "node" | "bun" | "deno" => Some("javascript"),
        "bash" | "sh" | "zsh" => Some(SHELL),
        _ => None,
    }
}

/// Les morceaux d'une commande écrits dans un autre langage, dans l'ordre : le corps d'un
/// « heredoc » (`cat > a.py <<'E'`, `python3 - <<E`) et un script en argument (`python3 -c '…'`).
fn embedded(code: &str) -> Vec<(Range<usize>, &'static str)> {
    static OPENS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:^|[^<])<<(-?)\s*["'\\]?([A-Za-z_][\w.-]*)"#).expect("motif"));
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\w./-]+").expect("motif"));
    static FILE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:>>?|\btee(?:\s+-a)?)\s*["']?([^\s"'<>|&;]+)"#).expect("motif"));
    static INLINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"([\w.]+)\s+(?:-\w+\s+)*-(?:c|e|lc)\s+(["'])"#).expect("motif"));
    let base = |path: &str| path.rsplit('/').next().unwrap_or(path).to_string();
    // Seule compte la commande qui ouvre le heredoc, pas celles qui la précèdent sur la ligne.
    let program = |line: &str| WORD.find_iter(line.rsplit(['&', '|', ';', '(']).next().unwrap_or(line)).filter_map(|w| interpreter(&base(w.as_str()))).last();
    let file = |line: &str| {
        let name = base(FILE.captures_iter(line).last()?.get(1)?.as_str());
        language_of(name.rsplit('.').next().unwrap_or(&name))
    };
    let mut out = vec![];
    let mut at = 0;
    while at < code.len() {
        let end = code[at..].find('\n').map_or(code.len(), |i| at + i + 1);
        let line = &code[at..end];
        if let Some(open) = OPENS.captures(line) {
            let (tabs, mark) = (!open[1].is_empty(), &open[2]);
            let closes = |l: &str| (if tabs { l.trim_start_matches('\t') } else { l }).trim_end_matches(['\n', '\r']) == mark;
            let mut stop = end;
            while stop < code.len() {
                let next = code[stop..].find('\n').map_or(code.len(), |i| stop + i + 1);
                if closes(&code[stop..next]) {
                    break;
                }
                stop = next;
            }
            let start = open.get(0).map_or(0, |m| m.start());
            if let Some(lang) = program(&line[..start]).or_else(|| file(line)).filter(|_| end < stop) {
                out.push((end..stop, lang));
            }
            at = stop.max(end);
            continue;
        }
        if let Some(call) = INLINE.captures(line)
            && let Some(lang) = interpreter(&base(&call[1]))
            && let Some(quote) = call.get(2)
        {
            let body = at + quote.end();
            let mut escaped = false;
            let close = code[body..].char_indices().find(|&(_, c)| {
                let found = !escaped && quote.as_str().starts_with(c);
                escaped = c == '\\' && !escaped && quote.as_str() == "\"";
                found
            });
            if let Some((len, _)) = close.filter(|(len, _)| *len > 0) {
                out.push((body..body + len, lang));
                at = code[body + len..].find('\n').map_or(code.len(), |i| body + len + i + 1);
                continue;
            }
        }
        at = end;
    }
    out
}

/// Remplace les styles de `base` sur `part` par `inner` (plages relatives à `part`).
fn splice(base: &mut Vec<(Range<usize>, HighlightStyle)>, part: Range<usize>, inner: &[(Range<usize>, HighlightStyle)]) {
    let mut out = Vec::with_capacity(base.len() + inner.len());
    for (r, s) in base.iter().filter(|(r, _)| r.start < part.start) {
        out.push((r.start..r.end.min(part.start), *s));
    }
    out.extend(inner.iter().map(|(r, s)| (r.start + part.start..r.end + part.start, *s)));
    for (r, s) in base.iter().filter(|(r, _)| r.end > part.end) {
        out.push((r.start.max(part.end)..r.end, *s));
    }
    *base = out;
}

/// Les styles d'une commande : Bash, et chaque script qu'elle contient dans son langage.
pub fn highlight_shell(code: &str, cx: &App) -> Highlights {
    let key = cache_key(code, SHELL_AND_PARTS, cx);
    if let Some(hit) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return hit;
    }
    let mut styles = highlight(SHELL, code, cx).to_vec();
    for (part, lang) in embedded(code) {
        let inner = highlight(lang, &code[part.clone()], cx);
        splice(&mut styles, part, &inner);
    }
    keep(key, Rc::new(styles))
}

thread_local! {
    static HIGHLIGHTERS: RefCell<HashMap<&'static str, SyntaxHighlighter>> = RefCell::new(HashMap::new());
    static CACHE: RefCell<HashMap<(u64, &'static str), Highlights>> = RefCell::new(HashMap::new());
}

fn hash_of(text: &str, theme_dark: bool) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    theme_dark.hash(&mut h);
    h.finish()
}

fn cache_key(code: &str, lang: &'static str, cx: &App) -> (u64, &'static str) {
    let theme = &cx.theme().highlight_theme;
    (hash_of(code, cx.theme().is_dark()) ^ hash_of(&theme.name, false), lang)
}

fn keep(key: (u64, &'static str), styles: Highlights) -> Highlights {
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= CACHE_MAX {
            c.clear();
        }
        c.insert(key, styles.clone());
    });
    styles
}

/// Les styles de `code` dans le langage `lang` (nom tree-sitter, cf. [`language_of`]).
pub fn highlight(lang: &'static str, code: &str, cx: &App) -> Highlights {
    let theme = cx.theme().highlight_theme.clone();
    let key = cache_key(code, lang, cx);
    if let Some(hit) = CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return hit;
    }
    let styles = HIGHLIGHTERS.with(|h| {
        let mut h = h.borrow_mut();
        let highlighter = h.entry(lang).or_insert_with(|| SyntaxHighlighter::new(lang));
        let rope = Rope::from_str(code);
        highlighter.update(None, &rope, None);
        highlighter.styles(&(0..code.len()), theme.as_ref())
    });
    keep(key, Rc::new(styles))
}

/// Les styles d'un bloc étiqueté `tag` (rien pour un langage inconnu).
pub fn highlight_tag(tag: &str, code: &str, cx: &App) -> Highlights {
    match language_of(tag) {
        Some(SHELL) => highlight_shell(code, cx),
        Some(lang) => highlight(lang, code, cx),
        None => Rc::new(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etiquettes() {
        assert_eq!(language_of("rs"), Some("rust"));
        assert_eq!(language_of(" TS "), Some("typescript"));
        assert_eq!(language_of("jsx"), Some("javascript"));
        assert_eq!(language_of("text"), None);
        assert_eq!(language_of(""), None);
        assert_eq!(language_of("sh"), Some("bash"));
    }

    #[test]
    fn les_scripts_d_une_commande() {
        let parts = |code: &str| embedded(code).into_iter().map(|(r, lang)| (code[r].to_string(), lang)).collect::<Vec<_>>();
        let own = |list: &[(&str, &'static str)]| list.iter().map(|(t, l)| (t.to_string(), *l)).collect::<Vec<_>>();
        let code = "cat > a/make.py <<'E'\nprint(1)\n  E\nE\npython3 a/make.py && cat <<EOF > out.json\n{}\nEOF\nls";
        assert_eq!(parts(code), own(&[("print(1)\n  E\n", "python"), ("{}\n", "json")]));
        // L'interpréteur l'emporte sur le fichier où va sa sortie ; `<<-` accepte des tabulations.
        assert_eq!(parts("/usr/bin/python3.12 - <<-X > o.json\n\tx = 1\n\tX\n"), own(&[("\tx = 1\n", "python")]));
        assert_eq!(parts("cat <<E | tee -a run.sh\nls\nE"), own(&[("ls\n", "bash")]));
        assert_eq!(parts("node -e \"a(\\\"b\\\")\nc()\" | cat"), own(&[("a(\\\"b\\\")\nc()", "javascript")]));
        assert_eq!(parts("python3 -c 'import é'; ls"), own(&[("import é", "python")]));
        // Texte libre, `<<<`, script coupé avant sa fin, guillemet jamais refermé.
        assert_eq!(parts("cat > note.txt <<E\nsalut\nE\ngrep a <<< texte\necho -e 'x'"), []);
        assert_eq!(parts("python3 <<E\nx = 1"), own(&[("x = 1", "python")]));
        assert_eq!(parts("python3 -c 'x"), []);
    }

    #[test]
    fn un_morceau_remplace_les_styles_de_la_commande() {
        let style = |weight: f32| HighlightStyle { font_weight: Some(gpui_kit::FontWeight(weight)), ..Default::default() };
        let (a, b) = (style(400.), style(700.));
        let mut styles = vec![(0..4, a), (6..30, a), (32..34, a)];
        splice(&mut styles, 10..20, &[(0..3, b), (8..10, b)]);
        assert_eq!(styles, [(0..4, a), (6..10, a), (10..13, b), (18..20, b), (20..30, a), (32..34, a)]);
    }
}
