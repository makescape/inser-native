//! Quand chaque mot se dit. Un service le donne parfois ; sinon un modèle le retrouve dans le son,
//! ou l'on répartit les mots sur sa durée. Règles et découpes de T3 Code (MIT).
use std::ops::Range;

/// Un mot du texte, en octets, et la seconde où il commence.
#[derive(Debug, Clone, PartialEq)]
pub struct Timed { pub at: Range<usize>, pub from: f64 }

/// Les mots de `within`, séparés par des blancs.
pub fn words(text: &str, within: Range<usize>) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = None;
    for (i, c) in text[within.clone()].char_indices().map(|(i, c)| (i + within.start, c)).chain([(within.end, ' ')]) {
        match (c.is_whitespace(), start) {
            (false, None) => start = Some(i),
            (true, Some(from)) => { found.push(from..i); start = None }
            _ => {}
        }
    }
    found
}

/// Les phrases, et leur place : chacune se dit et se situe à part, donc la première s'entend vite.
pub fn sentences(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut push = |from: usize, to: usize| {
        let part = &text[from..to];
        let (start, end) = (from + part.len() - part.trim_start().len(), from + part.trim_end().len());
        if start < end { found.push(start..end) }
    };
    let mut from = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next = chars.peek().map(|n| n.1);
        let end = match c {
            '\n' | '。' | '！' | '？' => true,
            // « 3.5 » et « main.rs » ne finissent rien ; « p. ex. » non plus, suivi d'une minuscule.
            '.' | '!' | '?' | '…' => next.is_some_and(char::is_whitespace) && text[i + c.len_utf8()..].trim_start().chars().next().is_none_or(|n| !n.is_lowercase()),
            _ => false,
        };
        if end { push(from, i + c.len_utf8()); from = i + c.len_utf8() }
    }
    push(from, text.len());
    found
}

/// Des morceaux d'au plus `most` caractères, coupés entre deux phrases, sinon entre deux mots.
pub fn pieces(text: &str, most: usize) -> Vec<Range<usize>> {
    let size = |r: &Range<usize>| text[r.clone()].chars().count();
    let mut small = Vec::new();
    for sentence in sentences(text) {
        if size(&sentence) <= most { small.push(sentence); continue }
        let mut open: Option<Range<usize>> = None;
        for word in words(text, sentence) {
            // Un mot plus long que la limite se coupe entre deux lettres.
            let mut start = word.start;
            for (n, (i, _)) in text[word.clone()].char_indices().enumerate() {
                if n > 0 && n % most == 0 { small.extend(open.take()); small.push(start..word.start + i); start = word.start + i }
            }
            let word = start..word.end;
            match &mut open {
                Some(o) if size(&(o.start..word.end)) <= most => o.end = word.end,
                _ => small.extend(open.replace(word)),
            }
        }
        small.extend(open);
    }
    let mut packed: Vec<Range<usize>> = Vec::new();
    for part in small {
        match packed.last_mut() {
            Some(last) if size(&(last.start..part.end)) <= most => last.end = part.end,
            _ => packed.push(part),
        }
    }
    packed
}

/// Répartit des mots entre deux instants selon leur longueur, avec un répit après la ponctuation.
pub fn spread(text: &str, words: &[Range<usize>], from: f64, to: f64) -> Vec<Timed> {
    let weight = |w: &Range<usize>| {
        let word = &text[w.clone()];
        let rest = if word.ends_with(['.', '!', '?', '…', '。', '！', '？']) { 4 } else if word.ends_with([',', ';', ':', '，', '、', '；', '：']) { 2 } else { 0 };
        (word.chars().count() + 1 + rest) as f64
    };
    let total = words.iter().map(weight).sum::<f64>().max(1.);
    let mut passed = 0.;
    words.iter().map(|w| {
        let start = from + passed / total * (to - from).max(0.);
        passed += weight(w);
        Timed { at: w.clone(), from: start }
    }).collect()
}

/// Un mot tel que le modèle de repérage l'écrit : des lettres latines nues. `None` : une autre
/// écriture ; vide : un nombre ou un signe, qui se dit sans s'épeler.
pub fn spelling(word: &str) -> Option<String> {
    let mut spelled = String::new();
    for c in word.chars().flat_map(char::to_lowercase) {
        match c {
            'a'..='z' | '\'' => spelled.push(c),
            'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' | 'ā' | 'ă' | 'ą' => spelled.push('a'),
            'ç' | 'ć' | 'č' => spelled.push('c'),
            'é' | 'è' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => spelled.push('e'),
            'î' | 'ï' | 'í' | 'ì' | 'ī' | 'į' | 'ı' => spelled.push('i'),
            'ñ' | 'ń' | 'ň' => spelled.push('n'),
            'ô' | 'ö' | 'ó' | 'ò' | 'õ' | 'ő' | 'ø' | 'ō' => spelled.push('o'),
            'ù' | 'û' | 'ü' | 'ú' | 'ű' | 'ū' | 'ů' | 'ų' => spelled.push('u'),
            'ý' | 'ÿ' => spelled.push('y'),
            'š' | 'ś' | 'ş' | 'ș' => spelled.push('s'),
            'ž' | 'ź' | 'ż' => spelled.push('z'),
            'ť' | 'ț' | 'ţ' => spelled.push('t'),
            'ř' => spelled.push('r'),
            'ď' | 'đ' | 'ð' => spelled.push('d'),
            'ğ' | 'ģ' => spelled.push('g'),
            'ł' | 'ľ' | 'ļ' => spelled.push('l'),
            'ħ' => spelled.push('h'),
            'ß' => spelled.push_str("ss"),
            'æ' => spelled.push_str("ae"),
            'œ' => spelled.push_str("oe"),
            'þ' => spelled.push_str("th"),
            '’' => spelled.push('\''),
            // Un accent décomposé.
            '\u{300}'..='\u{36f}' => {}
            c if c.is_alphabetic() => return None,
            _ => {}
        }
    }
    Some(spelled)
}

/// Situe les mots d'un son d'après ceux que le modèle a retrouvés, dans l'ordre ; les autres se
/// répartissent entre leurs voisins. S'il en manque, tout se répartit.
pub fn place(text: &str, words: &[Range<usize>], found: &[(f64, f64)], from: f64, to: f64) -> Vec<Timed> {
    let spelled: Vec<bool> = words.iter().map(|w| spelling(&text[w.clone()]).is_some_and(|s| !s.is_empty())).collect();
    if found.len() != spelled.iter().filter(|s| **s).count() { return spread(text, words, from, to) }
    let (mut placed, mut waiting, mut found, mut last): (Vec<Timed>, Vec<Range<usize>>, _, _) = (Vec::new(), Vec::new(), found.iter(), from);
    for (word, spelled) in words.iter().zip(spelled) {
        match found.as_slice().first().filter(|_| spelled) {
            None => waiting.push(word.clone()),
            Some((start, end)) => {
                found.next();
                placed.extend(spread(text, &waiting, last, from + start));
                waiting.clear();
                placed.push(Timed { at: word.clone(), from: from + start });
                last = from + end;
            }
        }
    }
    placed.extend(spread(text, &waiting, last, to));
    placed
}

/// Suit les caractères qu'un service situe un à un, dans l'ordre du texte.
#[derive(Debug, Default)]
pub struct Letters { at: usize, inside: bool }

impl Letters {
    /// Les mots qui commencent dans ce lot. `from` : la seconde où commence le morceau.
    pub fn push(&mut self, piece: &str, letters: &[(String, f64)], from: f64) -> Vec<Timed> {
        let mut found = Vec::new();
        for (letter, at) in letters {
            // Le service peut sauter un signe ; il n'en invente pas.
            let Some(skip) = piece.get(self.at..).and_then(|rest| rest.find(letter.as_str())).filter(|skip| *skip < 16) else { continue };
            self.at += skip;
            let blank = letter.chars().all(char::is_whitespace);
            if !blank && !self.inside {
                let end = piece[self.at..].find(char::is_whitespace).map_or(piece.len(), |n| self.at + n);
                found.push(Timed { at: self.at..end, from: from + at });
            }
            self.inside = !blank;
            self.at += letter.len();
        }
        found
    }
}

/// La langue d'un texte, si ses petits mots la trahissent nettement. Un modèle qui en parle
/// plusieurs la demande, et une réponse peut ne pas être dans celle d'Inser.
pub fn language(text: &str) -> Option<&'static str> {
    const SMALL: [(&str, &[&str]); 6] = [
        ("en", &["the", "and", "is", "of", "to", "you", "that", "this", "with", "for", "it", "are", "was", "your"]),
        ("fr", &["le", "les", "des", "est", "et", "une", "un", "du", "pour", "dans", "que", "qui", "pas", "sur", "ce", "avec", "tu", "vous"]),
        ("es", &["el", "los", "las", "es", "y", "una", "para", "que", "por", "con", "del", "se", "está"]),
        ("de", &["der", "die", "das", "und", "ist", "nicht", "ein", "eine", "mit", "für", "auf", "den", "zu"]),
        ("it", &["il", "gli", "che", "è", "e", "una", "per", "non", "con", "della", "sono", "di"]),
        ("pt", &["o", "os", "as", "é", "e", "uma", "para", "não", "com", "que", "do", "da", "em"]),
    ];
    let mut counts = [0usize; 6];
    for word in text.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).take(2_000) {
        let word = word.to_lowercase();
        for (count, (_, small)) in counts.iter_mut().zip(SMALL) { if small.contains(&word.as_str()) { *count += 1 } }
    }
    let best = (0..6).max_by_key(|i| counts[*i])?;
    let second = (0..6).filter(|i| *i != best).map(|i| counts[i]).max().unwrap_or(0);
    (counts[best] >= 2 && counts[best] > second).then_some(SMALL[best].0)
}

/// La langue du modèle qui correspond : `fr` pour `fr-FR`, et l'inverse.
pub fn native_language<'a>(wanted: &str, known: &'a [String]) -> Option<&'a str> {
    let base = |l: &str| l.split(['-', '_']).next().unwrap_or_default().to_lowercase();
    known.iter().find(|k| k.eq_ignore_ascii_case(wanted)).or_else(|| known.iter().find(|k| base(k) == base(wanted))).map(String::as_str)
}

/// Ce que Supertonic sait dire : ni émoji, ni les signes que son vocabulaire refuse.
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.replace("e.g.,", "for example,").replace("i.e.,", "that is,").chars() {
        match c {
            '–' | '‑' | '—' => out.push('-'),
            '“' | '”' | '«' | '»' => out.push('"'),
            '‘' | '’' | '´' | '`' => out.push('\''),
            '_' | '[' | ']' | '|' | '/' | '#' | '→' | '←' | '\u{a0}' | '\u{202f}' => out.push(' '),
            '@' => out.push_str(" at "),
            '♥' | '☆' | '♡' | '©' | '\\' | '\u{fe0f}' | '\u{200d}' => {}
            c if matches!(c as u32, 0x1f000..=0x1faff | 0x2600..=0x27bf) => {}
            c => out.push(c),
        }
    }
    let mut out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    for mark in [",", ".", "!", "?", ";", ":"] { out = out.replace(&format!(" {mark}"), mark) }
    out
}

/// Coupe en deux ce qu'un modèle juge trop long : à une phrase, une virgule, un blanc, avant le milieu.
pub fn halves(text: &str) -> Option<(&str, &str)> {
    let middle = text.len() / 2;
    let marks: [&[char]; 4] = [&['.', '!', '?', '…', '。', '！', '？'], &[':', ';', '：', '；'], &[',', '，', '、', '—'], &[]];
    for marks in marks {
        let cuts: Vec<usize> = text.char_indices().filter(|(i, c)| if marks.is_empty() { c.is_whitespace() } else {
            marks.contains(c) && (*c as u32 > 0x3000 || text[i + c.len_utf8()..].starts_with(char::is_whitespace))
        }).map(|(i, c)| i + c.len_utf8()).filter(|i| *i > 0 && *i < text.len()).collect();
        if let Some(cut) = cuts.iter().rev().find(|c| **c <= middle).or(cuts.first()) { return Some(text.split_at(*cut)) }
    }
    let cut = text.char_indices().map(|(i, _)| i).rfind(|i| *i > 0 && *i <= middle.max(1)).or_else(|| text.char_indices().nth(1).map(|c| c.0))?;
    Some(text.split_at(cut))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown<'a>(text: &'a str, parts: &[Range<usize>]) -> Vec<&'a str> { parts.iter().map(|p| &text[p.clone()]).collect() }

    #[test]
    fn sentences_end_where_one_breathes() {
        let text = "Ouvre main.rs, version 3.5. C'est prêt !\nDeuxième ligne\n\n Voir p. ex. la suite… Oui 是的。好";
        assert_eq!(shown(text, &sentences(text)), ["Ouvre main.rs, version 3.5.", "C'est prêt !", "Deuxième ligne", "Voir p. ex. la suite…", "Oui 是的。", "好"]);
        assert!(sentences(" \n ").is_empty());
    }

    #[test]
    fn pieces_stay_under_the_limit_and_lose_nothing() {
        let text = "Un deux. Trois quatre. Cinqsixsepthuitneuf dix onze douze.";
        for most in [5, 9, 12, 20, 200] {
            let parts = pieces(text, most);
            assert!(parts.iter().all(|p| text[p.clone()].chars().count() <= most), "{most} {:?}", shown(text, &parts));
            let kept: String = parts.iter().map(|p| &text[p.clone()]).collect::<String>().split_whitespace().collect();
            assert_eq!(kept, text.split_whitespace().collect::<String>(), "{most}");
        }
        assert_eq!(shown(text, &pieces(text, 200)), [text]);
        assert_eq!(shown(text, &pieces(text, 22)), ["Un deux. Trois quatre.", "Cinqsixsepthuitneuf", "dix onze douze."]);
    }

    #[test]
    fn words_are_spread_or_placed() {
        let text = "Il y a 25 œufs, là.";
        let all = words(text, 0..text.len());
        assert_eq!(shown(text, &all), ["Il", "y", "a", "25", "œufs,", "là."]);
        let even = spread(text, &all, 10., 20.);
        assert!(even[0].from == 10. && even.windows(2).all(|w| w[0].from < w[1].from) && even[5].from < 20.);
        assert_eq!((spelling("L’Œuf,").as_deref(), spelling("25").as_deref(), spelling("Straße"), spelling("да")), (Some("l'oeuf"), Some(""), Some("strasse".into()), None));
        // « 25 » n'est pas épelé : il prend la place entre ses voisins.
        let found = [(0., 0.2), (0.2, 0.3), (0.3, 0.4), (1.4, 1.8), (1.9, 2.)];
        let placed = place(text, &all, &found, 10., 12.);
        assert_eq!(placed.iter().map(|t| (t.from * 10.).round() as i64).collect::<Vec<_>>(), [100, 102, 103, 104, 114, 119]);
        assert_eq!(place(text, &all, &found[..4], 10., 12.), spread(text, &all, 10., 12.), "un mot manque : tout se répartit");
    }

    #[test]
    fn letters_become_words() {
        let piece = "Été là-bas.\nOui";
        let mut follow = Letters::default();
        let letter = |c: &str, at: f64| (c.to_owned(), at);
        let first = follow.push(piece, &[letter("É", 0.), letter("t", 0.1), letter("é", 0.2), letter(" ", 0.3), letter("l", 0.4)], 5.);
        assert_eq!(first, [Timed { at: 0..5, from: 5. }, Timed { at: 6..14, from: 5.4 }]);
        // Le tiret et le point n'arrivent jamais ; la suite se retrouve quand même.
        let next = follow.push(piece, &[letter("à", 0.5), letter("b", 0.6), letter("a", 0.7), letter("s", 0.8), letter("\n", 0.9), letter("O", 1.)], 5.);
        assert_eq!(next, [Timed { at: 15..18, from: 6. }]);
    }

    #[test]
    fn a_text_gives_its_language_away() {
        assert_eq!(language("Le correctif est prêt, et les tests passent dans la branche."), Some("fr"));
        assert_eq!(language("The fix is ready and the tests pass."), Some("en"));
        assert_eq!(language("Die Tests sind grün, und das ist nicht alles."), Some("de"));
        assert_eq!((language("OK"), language("")), (None, None));
        let known = ["en-US".to_owned(), "fr".into()];
        assert_eq!((native_language("fr-FR", &known), native_language("en", &known), native_language("de", &known)), (Some("fr"), Some("en-US"), None));
    }

    #[test]
    fn a_model_gets_what_it_can_say() {
        assert_eq!(plain("Prêt 🎉 : « oui » — voir a_b\u{fe0f}, moi@ici"), "Prêt: \" oui \" - voir a b, moi at ici");
        assert_eq!(halves("Un, deux. Trois quatre cinq six"), Some(("Un, deux.", " Trois quatre cinq six")));
        assert_eq!(halves("un deux trois"), Some(("un ", "deux trois")));
        assert_eq!((halves("是的好"), halves("a"), halves("")), (Some(("是", "的好")), None, None));
    }
}
