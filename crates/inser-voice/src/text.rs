//! Du texte entendu au texte écrit : les hésitations, les variantes que tu as données, puis la
//! place dans le brouillon.
use std::ops::Range;

/// Un terme et ce que le modèle entend parfois à sa place.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Term {
    pub term: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heard: Vec<String>,
}

pub const MAX_TERMS: usize = 100;
pub const MAX_HEARD: usize = 8;
const MAX_CHARS: usize = 50;

fn tidy(word: &str) -> String { word.split_whitespace().collect::<Vec<_>>().join(" ") }

/// « API REST = appli rest, après-reste » ou un terme seul. `None` : rien à retenir.
pub fn parse_term(line: &str) -> Option<Term> {
    let (term, heard) = line.split_once('=').unwrap_or((line, ""));
    let term = tidy(term);
    let fits = |w: &String| !w.is_empty() && w.chars().count() <= MAX_CHARS;
    fits(&term).then(|| Term { heard: heard.split(',').map(tidy).filter(fits).take(MAX_HEARD).collect(), term })
}

/// Ce qu'on tape dans le champ d'ajout : un terme et ses variantes, ou plusieurs termes séparés
/// par des virgules. `None` si rien n'est à retenir, ou si un terme est trop long.
pub fn parse_terms(typed: &str) -> Option<Vec<Term>> {
    if typed.contains('=') { return parse_term(typed).map(|t| vec![t]) }
    let words: Vec<&str> = typed.split([',', '\n']).filter(|w| !w.trim().is_empty()).collect();
    (!words.is_empty()).then(|| words.into_iter().map(parse_term).collect())?
}

/// La même écriture, aux majuscules et aux espaces près.
pub fn same_spelling(a: &str, b: &str) -> bool { tidy(a).to_lowercase() == tidy(b).to_lowercase() }

/// Les mots donnés au modèle pour qu'il les attende.
pub fn vocabulary(terms: &[Term]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    terms.iter().map(|t| tidy(&t.term)).filter(|t| !t.is_empty() && seen.insert(t.to_lowercase())).take(MAX_TERMS).collect()
}

fn word_char(c: char) -> bool { c.is_alphanumeric() || c == '_' }

/// `spoken` à cette place, sans tenir compte des majuscules, des apostrophes ni du nombre
/// d'espaces. Rend la fin de ce qui correspond.
fn matches_at(text: &str, at: usize, spoken: &str) -> Option<usize> {
    let mut rest = text[at..].char_indices().peekable();
    let mut end = at;
    for want in spoken.chars() {
        let (i, got) = rest.next()?;
        let same = match want {
            ' ' => got.is_whitespace() && got != '\n',
            '\'' | '’' => matches!(got, '\'' | '’'),
            _ => got == want || got.to_lowercase().eq(want.to_lowercase()),
        };
        if !same { return None }
        end = at + i + got.len_utf8();
        if want == ' ' {
            while let Some((i, c)) = rest.next_if(|(_, c)| c.is_whitespace() && *c != '\n') { end = at + i + c.len_utf8(); }
        }
    }
    Some(end)
}

/// Remplace chaque variante, et l'écriture du terme lui-même, par le terme. Mots entiers
/// seulement, la plus longue d'abord. Aucune ressemblance approchée : elle changerait des mots
/// justes (« puis » en « push »).
pub fn spell(text: &str, terms: &[Term]) -> String {
    let mut spoken: Vec<(String, &str)> = terms.iter().take(MAX_TERMS)
        .flat_map(|t| std::iter::once(&t.term).chain(&t.heard).map(|w| (tidy(w), t.term.as_str())))
        .filter(|(w, _)| !w.is_empty())
        .collect();
    spoken.sort_by_key(|(w, _)| std::cmp::Reverse(w.chars().count()));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut before: Option<char> = None;
    while let Some(c) = text[at..].chars().next() {
        let found = if before.is_some_and(word_char) { None } else {
            spoken.iter().find_map(|(w, term)| {
                let end = matches_at(text, at, w)?;
                let closes = w.chars().last().is_some_and(word_char);
                let whole = !closes || !text[end..].chars().next().is_some_and(word_char);
                whole.then_some((end, *term))
            })
        };
        if let Some((end, term)) = found {
            out.push_str(term);
            before = text[at..end].chars().last();
            at = end;
        } else {
            out.push(c);
            before = Some(c);
            at += c.len_utf8();
        }
    }
    out
}

const HESITATIONS: [&str; 11] = ["euh", "euhh", "heu", "uh", "uhm", "umm", "uhh", "ehm", "hmm", "hm", "mmm"];

/// Retire « euh » et ses semblables, avec la virgule qui les suit. Le reste garde sa ponctuation.
pub fn without_hesitations(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut capital = false;
    for word in text.split_whitespace() {
        let bare = word.trim_matches(|c: char| !c.is_alphanumeric());
        if !HESITATIONS.contains(&bare.to_lowercase().as_str()) || word.starts_with(|c: char| !c.is_alphanumeric()) {
            let mut kept = word.to_owned();
            if std::mem::take(&mut capital) {
                let mut chars = kept.chars();
                if let Some(first) = chars.next() { kept = first.to_uppercase().chain(chars).collect(); }
            }
            out.push(kept);
            continue;
        }
        capital = bare.starts_with(char::is_uppercase) || capital;
        // « C'est prêt, euh. » : la fin de phrase revient au mot d'avant.
        let end = word.trim_start_matches(char::is_alphanumeric).trim_start_matches(',');
        if let Some(last) = out.last_mut().filter(|_| !end.is_empty()) {
            let kept = last.trim_end_matches(',').len();
            last.truncate(kept);
            if !last.ends_with(['.', '!', '?', '…']) { last.push_str(end); }
        }
    }
    out.join(" ")
}

/// Où écrire `spoken` dans `draft`, à la place de `selection` : le texte à insérer, avec les
/// espaces qu'il faut autour.
pub fn spaced(draft: &str, selection: Range<usize>, spoken: &str) -> String {
    let spoken = spoken.trim();
    if spoken.is_empty() || !selection.is_empty() { return spoken.to_owned() }
    let left = draft[..selection.start].chars().next_back();
    let right = draft[selection.end..].chars().next();
    let glued = |c: char| c.is_alphanumeric() || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '…' | ')' | ']' | '}' | '»' | '"');
    let before = left.is_some_and(glued) && !spoken.starts_with([',', '.', ';', ':', '!', '?', ')']);
    let after = right.is_some_and(|c| c.is_alphanumeric() || matches!(c, '(' | '[' | '{' | '«' | '"'));
    // Un texte à plusieurs lignes, une liste surtout, ne finit pas la ligne d'avant.
    let before = match before { true if spoken.contains('\n') => "\n", true => " ", false => "" };
    format!("{before}{spoken}{}", if after { " " } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terms() -> Vec<Term> {
        ["API REST = appli rest, après-reste", "worktree=work tree , work three", "Hono", "C++"].iter().filter_map(|l| parse_term(l)).collect()
    }

    #[test]
    fn several_terms_can_be_typed_at_once() {
        let names = |typed: &str| parse_terms(typed).map(|t| t.into_iter().map(|t| t.term).collect::<Vec<_>>());
        assert_eq!(names("Codex,  Claude Code ,\nAPI REST,"), Some(vec!["Codex".into(), "Claude Code".into(), "API REST".into()]));
        assert_eq!(parse_terms("API REST = appli rest, après-reste").unwrap()[0].heard, ["appli rest", "après-reste"]);
        assert_eq!((names(" , "), names(""), names(&format!("court, {}", "x".repeat(51)))), (None, None, None));
        assert!(same_spelling(" api  rest", "API REST") && !same_spelling("API", "API REST"));
    }

    #[test]
    fn a_term_is_written_with_what_is_heard_instead() {
        assert_eq!(terms()[0], Term { term: "API REST".into(), heard: vec!["appli rest".into(), "après-reste".into()] });
        assert_eq!(parse_term("  Bun  "), Some(Term { term: "Bun".into(), heard: vec![] }));
        assert_eq!(parse_term(" = rien"), None);
        assert_eq!(parse_term(&"a".repeat(51)), None);
        assert_eq!(vocabulary(&terms()), ["API REST", "worktree", "Hono", "C++"]);
    }

    #[test]
    fn known_variants_become_the_term_and_nothing_else_moves() {
        let t = terms();
        assert_eq!(spell("Est-ce que tu peux me rédiger une appli Rest ?", &t), "Est-ce que tu peux me rédiger une API REST ?");
        assert_eq!(spell("Rédige une après-reste.", &t), "Rédige une API REST.");
        assert_eq!(spell("Dans le Work  Tree, avec hono", &t), "Dans le worktree, avec Hono");
        assert_eq!(spell("Dans le work\u{a0}\u{a0}tree", &t), "Dans le worktree");
        assert_eq!(spell("du c++ et du C++17", &t), "du C++ et du C++17");
        // Ni un morceau de mot, ni une ressemblance.
        assert_eq!(spell("l'appli restaure puis honore", &t), "l'appli restaure puis honore");
        assert_eq!(spell("Lance cargo clippy puis fais un commit.", &t), "Lance cargo clippy puis fais un commit.");
        assert_eq!(spell("", &t), "");
        assert_eq!(spell("é", &[]), "é");
    }

    #[test]
    fn hesitations_leave_without_their_comma() {
        assert_eq!(without_hesitations("Euh, corrige le bug."), "Corrige le bug.");
        assert_eq!(without_hesitations("Corrige, euh, le bug hmm du menu"), "Corrige, le bug du menu");
        assert_eq!(without_hesitations("C'est prêt, euh."), "C'est prêt.");
        assert_eq!(without_hesitations("Appelle hmm.ai et heure"), "Appelle hmm.ai et heure");
        assert_eq!(without_hesitations("euh"), "");
    }

    #[test]
    fn spoken_words_never_stick_to_the_draft() {
        assert_eq!(spaced("", 0..0, " Bonjour. "), "Bonjour.");
        assert_eq!(spaced("Corrige", 7..7, "le bug"), " le bug");
        assert_eq!(spaced("Corrige ", 8..8, "le bug"), "le bug");
        assert_eq!(spaced("Corrige le", 7..8, "x"), "x");
        assert_eq!(spaced("ab", 1..1, "x"), " x ");
        assert_eq!(spaced("été", 5..5, "chaud"), " chaud");
        assert_eq!(spaced("Fini", 4..4, "."), ".");
        assert_eq!(spaced("Fini.", 5..5, "1. a\n2. b"), "\n1. a\n2. b");
        assert_eq!(spaced("Fini.\n", 6..6, "1. a\n2. b"), "1. a\n2. b");
    }
}
