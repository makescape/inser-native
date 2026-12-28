//! Recherche dans le fil (port de `thread/find.ts`, AC-3.5), à la manière de Codescape
//! (`thread/search.rs`) : le message de l'utilisateur, les textes, les raisonnements, les en-têtes,
//! les entrées et les sorties d'outils, sans accents ni casse (`search::fold_chars`). Un bloc par
//! partie qui contient la recherche, avec son nombre d'occurrences et ce qu'il faut ouvrir pour le
//! montrer (repli du tour, groupe, étape). Pur.

use inser_core::i18n::tr;
use inser_core::tr_format;

use super::agents::{activity_line, agent_name};
use super::rows::{Row, WorkItem, fold_owners, item_label};
use crate::compose::attachments::split_attachments;
use crate::compose::notes::sent::split_notes;
use crate::search::fold_chars;

/// La clé du bloc d'une remarque de revue envoyée, la `i`-ième du message `row`.
pub fn note_key(i: usize, row: &str) -> String {
    format!("note{i}:{row}")
}

pub fn quote_key(i: usize, part: &str, row: &str) -> String {
    format!("quote{i}-{part}:{row}")
}

/// Même découpage pour « Rechercher dans le fil », la barre et la palette.
/// Chaque bloc possède sa propre destination, y compris les détails repliés.
pub(crate) fn user_blocks(
    id: &str,
    raw: &str,
    quoted: Option<&crate::compose::references::sent::QuotedMessage>,
    mut add: impl FnMut(String, &[Option<&str>]),
) {
    let (text, _) = split_attachments(raw);
    let (said, notes) = split_notes(quoted.map_or(text.as_str(), |q| &q.body));
    if notes.is_empty() && quoted.is_none() {
        add(format!("user:{id}"), &[Some(raw)]);
    } else {
        add(format!("user:{id}"), &[Some(&said), raw.strip_prefix(&text)]);
    }
    if let Some(message) = quoted {
        for (i, quote) in message.quotes.iter().enumerate() {
            add(quote_key(i, "title", id), &[Some(&quote.label())]);
            add(quote_key(i, "text", id), &[Some(&quote.text)]);
            add(quote_key(i, "instruction", id), &[quote.instruction.as_deref()]);
        }
    }
    for (i, note) in notes.iter().enumerate() {
        let texts = note.texts();
        add(note_key(i, id), &texts.each_ref().map(|t| Some(t.as_str())));
    }
}

/// Un bloc du fil qui contient la recherche. `key` désigne l'élément qui l'affiche : `user:`,
/// `note0:`… ([`note_key`]), `text:`, `agents:`, `mission:` (id de la ligne), `reasoning:`, `head:`, `input:`, `output:`
/// (id de l'étape). `open` : les replis, groupes et étapes à ouvrir pour le montrer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindBlock {
    pub key: String,
    pub turn: usize,
    pub count: usize,
    pub open: Vec<String>,
}

/// Une occurrence : son bloc et son rang dans le bloc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FindHit<'a> {
    pub block: &'a FindBlock,
    pub ordinal: usize,
}

/// La recherche repliée : la requête sans ses blancs aux bords.
pub fn needle_of(query: &str) -> String {
    fold_chars(query.trim())
}

/// Occurrences de `needle` dans `text`, sans accents ni casse, sans chevauchement.
pub fn count_matches(text: &str, needle: &str) -> usize {
    let folded = needle_of(needle);
    if folded.is_empty() {
        return 0;
    }
    fold_chars(text).matches(folded.as_str()).count()
}

/// Les blocs qui contiennent `query`, dans l'ordre du fil. `turn` : le rang du tour (un message
/// de l'utilisateur ouvre le suivant ; ce qui précède le premier forme le tour 0).
pub fn find_blocks(rows: &[Row], query: &str, turning: bool) -> Vec<FindBlock> {
    let needle = needle_of(query);
    if needle.is_empty() {
        return vec![];
    }
    let owners = fold_owners(rows, turning);
    let mut blocks = vec![];
    let mut turn: Option<usize> = None;
    for row in rows {
        if matches!(row, Row::User(_) | Row::Guide(_)) || turn.is_none() {
            turn = Some(turn.map_or(0, |t| t + 1));
        }
        let turn = turn.unwrap_or(0);
        let mut add = |key: String, texts: &[Option<&str>], open: Vec<String>| {
            let count = texts.iter().flatten().map(|t| count_matches(t, &needle)).sum();
            if count > 0 {
                blocks.push(FindBlock { key, turn, count, open });
            }
        };
        let folded: Vec<String> = owners.get(row.id()).cloned().into_iter().collect();
        match row {
            Row::User(u) | Row::Guide(u) => {
                user_blocks(&u.id, &u.text, u.quoted.as_deref(), |key, texts| add(key, texts, vec![]));
            }
            Row::Assistant(a) => add(format!("text:{}", a.id), &[Some(&a.text)], folded),
            Row::Work(w) => {
                let mut group = folded;
                group.push(w.id.clone());
                for item in &w.items {
                    let with_item = |id: &str| {
                        let mut g = group.clone();
                        g.push(id.to_string());
                        g
                    };
                    match item {
                        WorkItem::Reasoning { id, text, .. } => add(format!("reasoning:{id}"), &[Some(text)], with_item(id)),
                        WorkItem::Tool(t) => {
                            add(format!("head:{}", t.id), &[Some(&item_label(item, false))], group.clone());
                            add(format!("input:{}", t.id), &[Some(&t.code)], with_item(&t.id));
                            let (output, error) = t.result.as_ref().map_or((None, None), |r| (r.output.as_deref(), r.error.as_deref()));
                            add(format!("output:{}", t.id), &[output, error], with_item(&t.id));
                        }
                    }
                }
            }
            Row::Agents(a) => {
                // Les noms et dernières activités ; un lot de plusieurs s'ouvre pour les montrer.
                let texts: Vec<String> = a.agents.iter().flat_map(|x| [agent_name(x), activity_line(x)]).collect();
                let refs: Vec<Option<&str>> = texts.iter().map(|t| Some(t.as_str())).collect();
                let mut open = folded;
                if a.agents.len() > 1 {
                    open.push(a.id.clone());
                }
                add(format!("agents:{}", a.id), &refs, open);
            }
            Row::Mission(m) => add(format!("mission:{}", m.id), &[Some(&m.title)], folded),
            Row::Notice(_) => {}
        }
    }
    blocks
}

/// Le nombre total d'occurrences.
pub fn total(blocks: &[FindBlock]) -> usize {
    blocks.iter().map(|b| b.count).sum()
}

/// L'occurrence de rang `index` sur tout le fil ; `None` au-delà.
pub fn hit_at(blocks: &[FindBlock], index: usize) -> Option<FindHit<'_>> {
    let mut first = 0;
    for block in blocks {
        if index < first + block.count {
            return Some(FindHit { block, ordinal: index - first });
        }
        first += block.count;
    }
    None
}

/// Le rang de l'occurrence `ordinal` du bloc `key`, s'il la contient encore.
pub fn locate(blocks: &[FindBlock], key: &str, ordinal: usize) -> Option<usize> {
    let mut first = 0;
    for block in blocks {
        if block.key == key {
            return (ordinal < block.count).then_some(first + ordinal);
        }
        first += block.count;
    }
    None
}

/// Précédent (-1) ou suivant (1), en boucle.
pub fn step(index: usize, count: usize, direction: i8) -> usize {
    if count == 0 {
        return 0;
    }
    if direction < 0 { (index + count - 1) % count } else { (index + 1) % count }
}

/// « 2 sur 3 », ou « Aucun résultat ».
pub fn counter(index: usize, count: usize) -> String {
    if count == 0 { tr("No results", "Aucun résultat").into() } else { tr_format!("{} of {count}", "{} sur {count}", index + 1) }
}

/// Où se trouvent les occurrences de `query` dans `text` tel qu'il s'affiche : débuts et fins en
/// **octets** de `text` (plages de surbrillance GPUI), le repliement fait caractère par caractère.
pub fn match_ranges(text: &str, query: &str) -> Vec<(usize, usize)> {
    let needle = needle_of(query);
    if needle.is_empty() {
        return vec![];
    }
    let mut folded = String::new();
    // Pour chaque octet replié : début et fin du caractère d'origine.
    let mut origin: Vec<(usize, usize)> = vec![];
    for (at, c) in text.char_indices() {
        let f = fold_chars(c.encode_utf8(&mut [0; 4]));
        folded.push_str(&f);
        origin.extend(std::iter::repeat_n((at, at + c.len_utf8()), f.len()));
    }
    folded.match_indices(needle.as_str()).map(|(i, _)| (origin[i].0, origin[i + needle.len() - 1].1)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::{Block, Entry, Executor, Role};
    use crate::thread::rows::build_rows;
    use serde_json::json;
    use std::cell::Cell;

    thread_local! { static SEQ: Cell<i64> = const { Cell::new(0) }; }

    fn entry(role: Role, content: Vec<Block>) -> Entry {
        let seq = SEQ.with(|s| {
            s.set(s.get() + 1);
            s.get()
        });
        Entry { v: 1, seq, ts_ms: seq * 1000, turn: None, role, message: None, content, origin: None }
    }
    fn user(t: &str) -> Entry {
        entry(Role::User, vec![Block::text(t)])
    }
    fn say(t: &str) -> Entry {
        entry(Role::Assistant, vec![Block::text(t)])
    }
    fn think(t: &str) -> Entry {
        entry(Role::Assistant, vec![Block::Reasoning { text: t.into() }])
    }
    fn cell(id: &str, code: &str) -> Entry {
        entry(Role::Assistant, vec![Block::ToolUse { id: id.into(), name: "run_code".into(), input: json!({"code": code}), executor: Executor::Harness }])
    }
    fn result(id: &str, output: &str, error: Option<&str>) -> Entry {
        entry(
            Role::Tool,
            vec![Block::ToolResult {
                tool_use_id: id.into(),
                status: if error.is_some() { "error" } else { "ok" }.into(),
                output: Some(output.into()),
                error: error.map(Into::into),
                images: None,
            }],
        )
    }

    /// « countMatches : sans accents ni casse, sans chevauchement »
    #[test]
    fn count_matches_sans_accents() {
        assert_eq!(count_matches("Élève ELEVE élevé", "eleve"), 3);
        assert_eq!(count_matches("aaaa", "aa"), 2);
        assert_eq!(count_matches("nothing", ""), 0);
        assert_eq!(count_matches("Œuvre", "oeuvre"), 1);
    }

    /// « findBlocks : message, texte, raisonnement, en-tête, entrée et sortie d'outil, avec ce qu'il faut ouvrir »
    #[test]
    fn find_blocks_du_fil() {
        let rows = build_rows(
            &[
                user("cherche le Filtre"),
                think("le filtre est cassé"),
                cell("a", "print('filtre')"),
                result("a", "filtre filtre", Some("filtre refusé")),
                say("Le filtre est réparé."),
                user("merci"),
            ],
            true,
        );
        let blocks = find_blocks(&rows, "  FILTRE ", false);
        let Row::Work(work) = &rows[1] else { panic!() };
        let fold = format!("fold:{}", work.id);
        let (r, t) = (work.items[0].id().to_string(), work.items[1].id().to_string());
        let b = |key: String, count, open: Vec<&String>| FindBlock { key, turn: 0, count, open: open.into_iter().cloned().collect() };
        assert_eq!(
            blocks,
            [
                b(format!("user:{}", rows[0].id()), 1, vec![]),
                b(format!("reasoning:{r}"), 1, vec![&fold, &work.id, &r]),
                b(format!("head:{t}"), 1, vec![&fold, &work.id]),
                b(format!("input:{t}"), 1, vec![&fold, &work.id, &t]),
                b(format!("output:{t}"), 3, vec![&fold, &work.id, &t]),
                b(format!("text:{}", rows[2].id()), 1, vec![]),
            ]
        );
        assert_eq!(total(&blocks), 8);
        let live = find_blocks(&rows[..2], "filtre", true);
        assert_eq!(live[1].open, [work.id.clone(), r]);
        assert!(find_blocks(&rows, "   ", false).is_empty());
    }

    /// Une remarque de revue se cherche dans sa fiche, pas dans l'en-tête brut que le fil ne montre plus ;
    /// le message, sa pièce jointe comprise, garde ses propres occurrences.
    #[test]
    fn find_blocks_d_une_remarque_envoyee() {
        let note = "Review note on src/filtre.py, line 8 (after side of the session diff 0000000aaa..1111111bbb):\n```\nfiltre = filtrer(x)\n```\nPourquoi ce filtre ?";
        let sent = format!("Le filtre.\n\n{note}\n\nFiles attached by the user, in the task folder:\n- .orcharness-attachments/b/filtre.txt");
        let rows = build_rows(&[user(&sent), say("ok")], true);
        let id = rows[0].id();
        let counts = |query: &str| find_blocks(&rows, query, false).into_iter().map(|b| (b.key, b.count)).collect::<Vec<_>>();
        assert_eq!(counts("filtre"), [(format!("user:{id}"), 2), (note_key(0, id), 4)], "son chemin, son commentaire et deux fois son extrait");
        assert_eq!(counts("filtrer"), [(note_key(0, id), 1)]);
        assert!(counts("side of the").is_empty());
        // Un bloc qui n'est pas une remarque se cherche dans le message.
        let rows = build_rows(&[user(&format!("{note}\n\nSuite."))], true);
        assert_eq!(find_blocks(&rows, "side of the", false)[0].key, format!("user:{}", rows[0].id()));
    }

    /// « un tour sans message en tête compte comme le tour 0 »
    #[test]
    fn tour_sans_message_en_tete() {
        let rows = build_rows(&[say("reprise du filtre"), user("filtre ?"), say("oui")], true);
        assert_eq!(find_blocks(&rows, "filtre", false).iter().map(|b| b.turn).collect::<Vec<_>>(), [0, 1]);
    }

    /// « hitAt, step, locate et compteur »
    #[test]
    fn hit_at_step_locate_compteur() {
        let blocks = vec![
            FindBlock { key: "a".into(), turn: 0, count: 2, open: vec![] },
            FindBlock { key: "b".into(), turn: 1, count: 1, open: vec![] },
        ];
        assert_eq!(hit_at(&blocks, 0), Some(FindHit { block: &blocks[0], ordinal: 0 }));
        assert_eq!(hit_at(&blocks, 1), Some(FindHit { block: &blocks[0], ordinal: 1 }));
        assert_eq!(hit_at(&blocks, 2), Some(FindHit { block: &blocks[1], ordinal: 0 }));
        assert_eq!(hit_at(&blocks, 3), None);
        assert_eq!(step(0, 3, -1), 2);
        assert_eq!(step(2, 3, 1), 0);
        assert_eq!(step(0, 0, 1), 0);
        assert_eq!(locate(&blocks, "b", 0), Some(2));
        assert_eq!(locate(&blocks, "a", 5), None);
        assert_eq!(counter(1, 3), "2 of 3");
        assert_eq!(counter(0, 0), "No results");
    }

    /// « matchRanges : place des occurrences dans le texte d'origine, accents et ligatures compris »
    /// (plages en octets UTF-8 ici, en unités UTF-16 dans l'original).
    #[test]
    fn match_ranges_dans_le_texte() {
        assert_eq!(match_ranges("Un Élève, un élève", "eleve"), [(3, 10), (15, 22)]);
        assert_eq!(match_ranges("cœur", "oe"), [(1, 3)]);
        assert!(match_ranges("abc", "").is_empty());
    }
}
