//! D'où vient une session ouverte depuis un message d'une autre, et ce que son fil en montre.
//!
//! Le harness ne recopie pas les messages gardés : il écrit `task.forked_from` en tête du nouveau
//! fil, et `task.forked` dans l'ancien. Comme T3 Code, le fil montre d'abord les messages gardés,
//! lus dans la session d'origine, puis un séparateur, puis la suite.
//!
//! Une ligne reprise porte un identifiant qui nomme les deux sessions ([`kept_row`]) : les gestes
//! d'un message (annuler, revenir ici) ne la prennent jamais pour une ligne d'ici, et une citation
//! ou une image se lit là d'où elle vient.

use inser_core::i18n::tr;
use inser_core::tr_format;
use regex::Regex;
use std::sync::LazyLock;

use super::rows::{NoticeRow, Row, WorkItem, build_rows, mark_guides};
use crate::harness::{Block, Entry, Role};

pub const FORKED_FROM: &str = "task.forked_from";
pub const FORKED_TO: &str = "task.forked";
/// Le repère en tête des messages repris ; jamais un événement du harness.
pub const KEPT_HEADING: &str = "inser.kept_from";

static FORK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^forked (?:from|to) (\S+) at (.+?)(?:, before turn (\d+))?$").expect("motif"));

/// Ce que dit une notice de bifurcation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fork {
    /// L'autre session.
    pub other: String,
    /// Le dernier message gardé ; `Some(0)` : aucun ; `None` : un point sans message connu.
    pub after: Option<i64>,
    /// Le message choisi. Les numéros peuvent sauter : ce n'est pas toujours `after + 1`.
    pub chosen: Option<i64>,
}

impl Fork {
    pub fn read(kind: &str, text: &str) -> Option<Self> {
        if !matches!(kind, FORKED_FROM | FORKED_TO | KEPT_HEADING) {
            return None;
        }
        let m = FORK.captures(text.trim())?;
        let after = match &m[2] {
            "the start of the task" => Some(0),
            at => at.strip_prefix("turn ").and_then(|n| n.parse().ok()),
        };
        Some(Self { other: m[1].to_string(), after, chosen: m.get(3).and_then(|n| n.as_str().parse().ok()) })
    }

    /// Un seul repère : le message choisi. À défaut (un harness plus ancien, une session issue
    /// d'un point), le dernier gardé.
    pub fn point(&self) -> String {
        match (self.chosen, self.after) {
            (Some(n), _) => tr_format!("from message {n}", "depuis le message {n}"),
            (None, Some(0)) => tr("from the start", "depuis le début").into(),
            (None, Some(n)) => tr_format!("after message {n}", "après le message {n}"),
            (None, None) => tr("from a checkpoint", "depuis un point de reprise").into(),
        }
    }
}

/// Le libellé d'une notice de bifurcation quand le titre de l'autre session n'est pas connu.
/// Jamais son identifiant.
pub fn untitled(kind: &str, text: &str) -> String {
    let fork = Fork::read(kind, text);
    match (kind == FORKED_FROM, fork) {
        (true, Some(fork)) => tr_format!("Continues another session, {}", "Suite d’une autre session, {}", fork.point()),
        (true, None) => tr("Continues another session", "Suite d’une autre session").into(),
        (false, Some(fork)) => tr_format!("New session {}", "Nouvelle session {}", fork.point()),
        (false, None) => tr("New session", "Nouvelle session").into(),
    }
}

/// Où le fil dit d'où il vient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub fork: Fork,
    pub ts: i64,
}

/// L'origine de la session dont voici les entrées. Le harness la dit avant le premier message :
/// la suite n'est pas parcourue.
pub fn origin(entries: &[Entry]) -> Option<Origin> {
    entries.iter().take_while(|e| e.role != Role::User).find_map(|e| {
        e.content.iter().find_map(|b| match b {
            Block::Notice { kind, text } if kind == FORKED_FROM => Some(Origin { fork: Fork::read(kind, text)?, ts: e.ts_ms }),
            _ => None,
        })
    })
}

/// Les messages gardés d'une origine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// Lus. `missing` : la session d'origine en a annulé depuis.
    Read { missing: bool },
    /// Aucun à montrer : la suite part du début, ou d'un point sans message connu.
    None,
    Reading,
    /// La session d'origine a été supprimée.
    Gone,
    /// Sa lecture a échoué.
    Unread,
}

/// Une origine, de la plus proche à la plus lointaine : une session peut elle-même en continuer
/// une autre.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub origin: Origin,
    pub kept: Kept,
    /// Ce qui a changé dans le fil d'origine : sa dernière réécriture et sa longueur.
    pub version: (i64, usize),
}

/// Les entrées de la session d'origine que la nouvelle a gardées, telles qu'elles étaient alors.
pub fn kept_entries(entries: &[Entry], origin: &Origin) -> Vec<Entry> {
    let Some(after) = origin.fork.after else { return Vec::new() };
    let of_edit = |b: &Block| matches!(b, Block::Notice { kind, .. } if matches!(kind.as_str(), "turn.undone" | "turn.redone" | FORKED_TO));
    entries.iter().filter(|e| e.turn.is_some_and(|turn| (1..=after).contains(&turn)) && e.ts_ms <= origin.ts && !e.content.iter().any(of_edit)).cloned().collect()
}

/// Un message gardé manque-t-il ? Les tours s'annulent depuis le dernier : si l'un manque, le
/// dernier gardé manque aussi.
pub fn missing(entries: &[Entry], origin: &Origin) -> bool {
    origin.fork.after.is_some_and(|after| after > 0 && !entries.iter().any(|e| e.turn == Some(after) && e.role == Role::User))
}

/// Une ligne reprise d'une autre session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptRow<'a> {
    pub shown_in: &'a str,
    pub source: &'a str,
    /// Son identifiant dans la session d'origine.
    pub row: &'a str,
}

const MARK: &str = "kept:";

pub fn kept_row(id: &str) -> Option<KeptRow<'_>> {
    let (shown_in, rest) = id.strip_prefix(MARK)?.split_once('>')?;
    let (source, row) = rest.split_once('/')?;
    Some(KeptRow { shown_in, source, row })
}

/// L'identifiant d'une ligne dans la session d'où elle vient.
pub fn home_id(id: &str) -> &str {
    kept_row(id).map_or(id, |kept| kept.row)
}

fn mark(row: &mut Row, shown_in: &str, source: &str) {
    let named = |id: &mut String| *id = format!("{MARK}{shown_in}>{source}/{id}");
    match row {
        Row::User(r) | Row::Guide(r) => named(&mut r.id),
        Row::Assistant(r) => named(&mut r.id),
        Row::Work(r) => {
            named(&mut r.id);
            for item in &mut r.items {
                match item {
                    WorkItem::Reasoning { id, .. } => named(id),
                    WorkItem::Tool(tool) => named(&mut tool.id),
                }
            }
        }
        Row::Agents(r) => named(&mut r.id),
        Row::Mission(r) => named(&mut r.id),
        Row::Notice(r) => named(&mut r.id),
    }
}

/// Ce que le séparateur ajoute quand des messages gardés ne sont pas montrés.
fn unshown(kept: Kept) -> &'static str {
    match kept {
        Kept::Read { missing: false } | Kept::None => "",
        Kept::Read { missing: true } => tr(
            "Some of the messages it kept were undone in that session since, and are no longer shown here.",
            "Des messages qu’elle a gardés ont été annulés depuis dans cette session, et ne s’affichent plus ici.",
        ),
        Kept::Reading => tr("Reading the messages it kept…", "Lecture des messages qu’elle a gardés…"),
        Kept::Gone => tr(
            "That session was deleted: the messages it kept can’t be shown. The agent still has their summary.",
            "Cette session a été supprimée : les messages gardés ne peuvent plus s’afficher. L’agent en a encore le résumé.",
        ),
        Kept::Unread => tr("The messages it kept couldn’t be read. Open that session to read them.", "Les messages qu’elle a gardés n’ont pas pu être lus. Ouvre cette session pour les lire."),
    }
}

/// Le fil de `id` : ce que chaque origine a gardé, son séparateur, puis `rows`. `entries` rend les
/// entrées d'une session d'origine.
pub fn with_origins<'a>(id: &str, mut rows: Vec<Row>, links: &[Link], entries: impl Fn(&str) -> &'a [Entry]) -> Vec<Row> {
    let Some(at) = rows.iter().position(|row| matches!(row, Row::Notice(n) if n.notice == FORKED_FROM)) else { return rows };
    let own = rows.remove(at);
    let mut out = Vec::new();
    for (level, link) in links.iter().enumerate().rev() {
        let source = link.origin.fork.other.as_str();
        let from = kept_entries(entries(source), &link.origin);
        let mut kept = build_rows(&from, false);
        mark_guides(&mut kept, &from);
        for row in &mut kept {
            mark(row, id, source);
        }
        let notice = |id: String, kind: &str| {
            let text = format!("forked from {source} at {}", link.origin.fork.after.map_or("checkpoint".to_string(), |n| if n == 0 { "the start of the task".into() } else { format!("turn {n}") }))
                + &link.origin.fork.chosen.map(|n| format!(", before turn {n}")).unwrap_or_default();
            NoticeRow { id, ts: link.origin.ts, notice: kind.into(), label: untitled(FORKED_FROM, &text), text, failed: false, detail: String::new(), goal_turn: None }
        };
        if !kept.is_empty() {
            out.push(Row::Notice(notice(format!("kept-from:{level}"), KEPT_HEADING)));
            out.append(&mut kept);
        }
        let mut divider = match (&own, level) {
            (Row::Notice(own), 0) => own.clone(),
            _ => notice(format!("forked-from:{level}"), FORKED_FROM),
        };
        divider.detail = unshown(link.kept).into();
        out.push(Row::Notice(divider));
    }
    if links.is_empty() {
        out.push(own);
    }
    out.append(&mut rows);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    fn entry(seq: i64, turn: Option<i64>, role: Role, block: Block) -> Entry {
        Entry { v: 1, seq, ts_ms: seq * 10, turn, role, message: None, content: vec![block], origin: None }
    }

    fn notice(seq: i64, kind: &str, text: &str) -> Entry {
        entry(seq, None, Role::System, Block::Notice { kind: kind.into(), text: text.into() })
    }

    fn exchange(first: i64, turn: i64, said: &str) -> [Entry; 2] {
        [entry(first, Some(turn), Role::User, Block::text(said)), entry(first + 1, Some(turn), Role::Assistant, Block::text(format!("Réponse à {said}")))]
    }

    fn texts(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|row| match row {
            Row::User(r) | Row::Guide(r) => r.text.clone(),
            Row::Assistant(r) => r.text.clone(),
            Row::Notice(r) => format!("[{}{}]", r.notice, if r.detail.is_empty() { "" } else { " !" }),
            _ => "?".into(),
        }).collect()
    }

    /// Les deux formes du harness, dans les deux langues ; jamais un identifiant ni « turn ».
    #[test]
    fn une_notice_de_bifurcation_nomme_le_message_choisi() {
        let fork = |text: &str| Fork::read(FORKED_FROM, text).unwrap();
        assert_eq!(fork("forked from desk-1 at turn 1, before turn 3"), Fork { other: "desk-1".into(), after: Some(1), chosen: Some(3) });
        assert_eq!(fork("forked from desk-1 at the start of the task, before turn 1").after, Some(0));
        assert_eq!(fork("forked from desk-1 at turn 4"), Fork { other: "desk-1".into(), after: Some(4), chosen: None });
        assert_eq!(fork("forked from desk-1 at checkpoint 4be2").after, None);
        assert_eq!(Fork::read("task.created", "forked from desk-1 at turn 4"), None);
        for (kind, text, en, fr) in [
            (FORKED_FROM, "forked from desk-1 at turn 1, before turn 3", "Continues another session, from message 3", "Suite d’une autre session, depuis le message 3"),
            (FORKED_TO, "forked to desk-2 at turn 1, before turn 3", "New session from message 3", "Nouvelle session depuis le message 3"),
            (FORKED_TO, "forked to desk-2 at turn 4", "New session after message 4", "Nouvelle session après le message 4"),
            (FORKED_TO, "forked to desk-2 at the start of the task", "New session from the start", "Nouvelle session depuis le début"),
            (FORKED_TO, "???", "New session", "Nouvelle session"),
        ] {
            assert_eq!(with_language(Language::English, || untitled(kind, text)), en);
            assert_eq!(with_language(Language::French, || untitled(kind, text)), fr);
        }
    }

    /// Le fil : les messages gardés tels qu'ils étaient, le séparateur, puis la suite.
    #[test]
    fn les_messages_gardes_precedent_la_suite() {
        let mut source: Vec<Entry> = exchange(1, 1, "Un.").into();
        source.push(entry(3, Some(1), Role::User, Block::text("Plus court.")));
        source.extend(exchange(4, 3, "Trois."));
        source.push(notice(6, FORKED_TO, "forked to b at turn 1, before turn 3"));
        // Après le départ de la nouvelle session : ni ce tour ni ce qu'il ajoute ne la concernent.
        source.push(entry(90, Some(1), Role::Assistant, Block::text("Plus tard.")));
        // Le même événement dit deux choses : une entrée, deux blocs.
        let mut created = notice(7, "task.created", "project rules: AGENTS.md");
        created.content.extend(notice(7, FORKED_FROM, "forked from a at turn 1, before turn 3").content);
        let mut own = vec![created];
        own.extend(exchange(8, 1, "Suite."));
        let origin = origin(&own).unwrap();
        assert!(!missing(&source, &origin));
        let link = Link { origin, kept: Kept::Read { missing: false }, version: (0, 0) };
        let rows = with_origins("b", build_rows(&own, false), std::slice::from_ref(&link), |_| &source);
        assert_eq!(texts(&rows), ["[inser.kept_from]", "Un.", "Réponse à Un.", "Plus court.", "[task.forked_from]", "[task.created !]", "Suite.", "Réponse à Suite."]);
        assert!(matches!(rows[3], Row::Guide(_)));
        assert_eq!(kept_row(rows[1].id()), Some(KeptRow { shown_in: "b", source: "a", row: "1:0" }));
        assert_eq!((home_id(rows[1].id()), home_id(rows[6].id())), ("1:0", "8:0"));
        let ids: std::collections::HashSet<&str> = rows.iter().map(Row::id).collect();
        assert_eq!(ids.len(), rows.len(), "aucun identifiant en double");

        // Le premier message de la nouvelle session a beau porter le même numéro, l'origine tient
        // dans les notices d'avant lui.
        assert_eq!(super::origin(&own[1..]), None);
    }

    /// Une session issue d'une session issue d'une autre montre toute la conversation.
    #[test]
    fn une_origine_en_chaine_se_montre_entiere() {
        let first: Vec<Entry> = exchange(1, 1, "Un.").into();
        let mut second = vec![notice(10, FORKED_FROM, "forked from a at turn 1, before turn 2")];
        second.extend(exchange(11, 1, "Deux."));
        let own = vec![notice(20, FORKED_FROM, "forked from b at turn 1")];
        let link = |entries: &[Entry]| Link { origin: origin(entries).unwrap(), kept: Kept::Read { missing: false }, version: (0, 0) };
        let links = [link(&own), link(&second)];
        let rows = with_origins("c", build_rows(&own, false), &links, |id| if id == "a" { &first } else { &second });
        assert_eq!(texts(&rows), ["[inser.kept_from]", "Un.", "Réponse à Un.", "[task.forked_from]", "[inser.kept_from]", "Deux.", "Réponse à Deux.", "[task.forked_from]"]);
        let ids: std::collections::HashSet<&str> = rows.iter().map(Row::id).collect();
        assert_eq!(ids.len(), rows.len());
    }

    /// Ce qui manque se dit : session supprimée, message annulé depuis, lecture en cours ou ratée.
    #[test]
    fn ce_qui_ne_peut_pas_se_montrer_se_dit() {
        let own = vec![notice(7, FORKED_FROM, "forked from a at turn 2, before turn 3")];
        let source: Vec<Entry> = exchange(1, 1, "Un.").into();
        assert!(missing(&source, &origin(&own).unwrap()), "le message 2 a été annulé depuis");
        for (kept, said) in [
            (Kept::Gone, "deleted"),
            (Kept::Unread, "couldn’t be read"),
            (Kept::Reading, "Reading"),
            (Kept::Read { missing: true }, "undone"),
        ] {
            let link = Link { origin: origin(&own).unwrap(), kept, version: (0, 0) };
            let rows = with_origins("b", build_rows(&own, false), &[link], |_| &[]);
            let [Row::Notice(row)] = &rows[..] else { panic!("{rows:?}") };
            assert!(row.detail.contains(said), "{}", row.detail);
            assert_ne!(with_language(Language::French, || unshown(kept)), unshown(kept));
        }
        assert_eq!(unshown(Kept::None), "");
    }
}
