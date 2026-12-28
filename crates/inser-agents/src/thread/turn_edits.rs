//! Les lignes « message annulé » et « message rétabli » du fil, réduites à ce qui reste vrai.

use inser_core::i18n::tr;
use inser_core::tr_format;

use super::rows::Row;
use crate::harness::{Block, Entry, Role};

pub(super) struct Edit {
    pub(super) undone: bool,
    pub(super) turn: i64,
    /// Aucun nombre si les fichiers ont été gardés tels quels.
    pub(super) files: Option<usize>,
}

/// Une seule lecture pour le libellé, le regroupement des lignes et la reprise après relance.
pub(super) fn read(kind: &str, text: &str) -> Option<Edit> {
    let undone = match kind {
        "turn.undone" => true,
        "turn.redone" => false,
        _ => return None,
    };
    let (label, detail) = text.trim().split_once(" · ")?;
    let (turn, files) = if let Some(label) = label.strip_prefix("Message ") {
        let turn = label.strip_suffix(if undone { " undone" } else { " restored" })?;
        let files = match detail {
            "files kept as they were" => None,
            "no file had to change" => Some(0),
            _ => {
                let count = detail.strip_suffix(if undone { " reverted" } else { " restored" })?;
                Some(count.strip_suffix(" file").or_else(|| count.strip_suffix(" files"))?.parse().ok()?)
            }
        };
        (turn, files)
    } else {
        // Formulation des anciens hôtes.
        let turn = label.strip_prefix("turn ")?.strip_suffix(if undone { " taken back" } else { " put back" })?;
        let files = match detail {
            "files kept" => None,
            _ => Some(detail.split_once(" file(s) as ")?.0.parse().ok()?),
        };
        (turn, files)
    };
    Some(Edit { undone, turn: turn.parse().ok()?, files })
}

/// « 3 », « 3 and 4 », « 2, 3 and 4 ».
pub fn numbers(turns: &[i64]) -> String {
    match turns {
        [] => String::new(),
        [one] => one.to_string(),
        [before @ .., last] => {
            let before = before.iter().map(i64::to_string).collect::<Vec<_>>().join(", ");
            tr_format!("{before} and {last}", "{before} et {last}")
        }
    }
}

/// Entre deux messages : une annulation suivie de son rétablissement, fichiers compris, ne laisse
/// rien ; plusieurs annulations de suite font une seule ligne. Un rétablissement qui n'a pas rendu
/// les fichiers dans l'état d'avant reste écrit : quelque chose a changé.
pub fn merge_turn_edits(rows: Vec<Row>) -> Vec<Row> {
    if !rows.iter().any(|row| matches!(row, Row::Notice(n) if read(&n.notice, &n.text).is_some())) {
        return rows;
    }
    let mut out: Vec<Option<Row>> = Vec::with_capacity(rows.len());
    // Les annulations qui tiennent encore : leur rang dans `out`, leur tour, leurs fichiers.
    let mut standing: Vec<(usize, i64, bool)> = Vec::new();
    for row in rows {
        let edit = match &row {
            Row::Notice(n) => read(&n.notice, &n.text),
            _ => {
                merge(&mut out, &mut standing);
                None
            }
        };
        match edit {
            Some(edit) if edit.undone => standing.push((out.len(), edit.turn, edit.files.is_some())),
            Some(edit) => {
                if let Some(&(at, turn, restored)) = standing.last()
                    && turn == edit.turn
                {
                    standing.pop();
                    if restored == edit.files.is_some() {
                        out[at] = None;
                        continue;
                    }
                }
            }
            None => {}
        }
        out.push(Some(row));
    }
    merge(&mut out, &mut standing);
    out.into_iter().flatten().collect()
}

/// Une ligne par suite d'annulations au même sort des fichiers, à la place de la dernière.
fn merge(out: &mut [Option<Row>], standing: &mut Vec<(usize, i64, bool)>) {
    for group in std::mem::take(standing).chunk_by(|a, b| a.2 == b.2) {
        let [before @ .., last] = group else { continue };
        if before.is_empty() {
            continue;
        }
        for (at, ..) in before {
            out[*at] = None;
        }
        let mut turns: Vec<i64> = group.iter().map(|(_, turn, _)| *turn).collect();
        turns.sort_unstable();
        if let Some(Row::Notice(row)) = &mut out[last.0] {
            row.label = tr_format!("Messages {} undone", "Messages {} annulés", numbers(&turns));
            row.detail = if last.2 {
                tr("files reverted", "fichiers ramenés à l’état d’avant").into()
            } else {
                tr("files kept as they were", "fichiers gardés tels quels").into()
            };
            // Le texte brut ne parle que d'un message.
            row.text = String::new();
        }
    }
}

/// Les messages annulés qui peuvent encore revenir, dans l'ordre où ils reviendraient. Un nouveau
/// message les écarte tous, même annulé ensuite : son numéro dépasse alors les leurs.
pub fn redoable(entries: &[Entry]) -> Vec<i64> {
    let last_message = entries.iter().filter(|e| e.role == Role::User).map(|e| e.seq).max().unwrap_or(i64::MIN);
    let mut standing: Vec<i64> = Vec::new();
    for block in entries.iter().filter(|e| e.seq > last_message).flat_map(|e| &e.content) {
        let Block::Notice { kind, text } = block else { continue };
        let Some(edit) = read(kind, text) else { continue };
        if edit.undone {
            if standing.last().is_some_and(|turn| *turn < edit.turn) {
                standing.clear();
            }
            standing.push(edit.turn);
        } else if standing.last() == Some(&edit.turn) {
            standing.pop();
        }
    }
    standing.reverse();
    standing
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::rows::build_rows;
    use inser_core::i18n::{Language, with_language};

    fn notice(seq: i64, kind: &str, text: &str) -> Entry {
        Entry { v: 1, seq, ts_ms: seq, turn: None, role: Role::System, message: None, content: vec![Block::Notice { kind: kind.into(), text: text.into() }], origin: None }
    }

    fn message(seq: i64, turn: i64) -> Entry {
        Entry { v: 1, seq, ts_ms: seq, turn: Some(turn), role: Role::User, message: None, content: vec![Block::text(format!("Message {turn}"))], origin: None }
    }

    fn undone(seq: i64, turn: i64, files: &str) -> Entry {
        notice(seq, "turn.undone", &format!("turn {turn} taken back · {files}"))
    }

    fn redone(seq: i64, turn: i64, files: &str) -> Entry {
        notice(seq, "turn.redone", &format!("turn {turn} put back · {files}"))
    }

    const KEPT: &str = "files kept";
    const BEFORE: &str = "2 file(s) as before it";
    const LEFT: &str = "2 file(s) as it left them";

    fn said(entries: &[Entry]) -> Vec<String> {
        merge_turn_edits(build_rows(entries, false)).iter().map(|row| match row {
            Row::Notice(n) if n.detail.is_empty() => n.label.clone(),
            Row::Notice(n) => format!("{} · {}", n.label, n.detail),
            Row::User(r) => r.text.clone(),
            other => panic!("{other:?}"),
        }).collect()
    }

    /// Le fil encombré de la recette : sept lignes, dont il ne reste que ce qui tient encore.
    #[test]
    fn les_essais_ne_laissent_que_ce_qui_reste_vrai() {
        let log = [
            message(1, 2),
            undone(2, 4, KEPT), redone(3, 4, KEPT),
            undone(4, 4, BEFORE), redone(5, 4, LEFT),
            undone(6, 4, KEPT), undone(7, 3, KEPT),
        ];
        assert_eq!(said(&log), ["Message 2", "Messages 3 and 4 undone · files kept as they were"]);
        assert_eq!(with_language(Language::French, || said(&log)), ["Message 2", "Messages 3 et 4 annulés · fichiers gardés tels quels"]);
        // Remis un par un : plus rien.
        let mut back = log.to_vec();
        back.extend([redone(8, 3, KEPT)]);
        assert_eq!(said(&back), ["Message 2", "Message 4 undone · files kept as they were"]);
        back.extend([redone(9, 4, KEPT)]);
        assert_eq!(said(&back), ["Message 2"]);
    }

    /// Les fichiers comptent : un sort différent ne se fond ni ne s'efface.
    #[test]
    fn un_sort_different_des_fichiers_reste_ecrit() {
        assert_eq!(said(&[message(1, 2), undone(2, 4, BEFORE), redone(3, 4, KEPT)]).len(), 3, "les fichiers sont restés comme avant le message");
        assert_eq!(said(&[message(1, 1), undone(2, 5, BEFORE), undone(3, 4, BEFORE), undone(4, 3, KEPT)]), [
            "Message 1", "Messages 4 and 5 undone · files reverted", "Message 3 undone · files kept as they were",
        ]);
        // Un message sépare deux suites ; une autre notice reste à sa place sans les couper.
        let log = [undone(1, 4, KEPT), message(2, 5), undone(3, 7, KEPT), notice(4, "task.forked", "forked to b at turn 5"), undone(5, 6, KEPT)];
        assert_eq!(said(&log), ["Message 4 undone · files kept as they were", "Message 5", "New session after message 5", "Messages 6 and 7 undone · files kept as they were"]);
        assert_eq!(said(&[notice(1, "turn.undone", "???")]), ["Message undone · ???"], "une forme inconnue ne se fond pas");
    }

    #[test]
    fn les_deux_formulations_du_kernel_se_lisent_ensemble() {
        let mut log = vec![undone(1, 4, BEFORE), notice(2, "turn.undone", "Message 3 undone · 1 file reverted")];
        assert_eq!(redoable(&log), [3, 4]);
        assert_eq!(said(&log), ["Messages 3 and 4 undone · files reverted"]);
        log.push(notice(3, "turn.redone", "Message 3 restored · 1 file restored"));
        assert_eq!(redoable(&log), [4]);
        log.push(notice(4, "turn.redone", "Message 4 restored · 2 files restored"));
        assert!(said(&log).is_empty());
        let kept = notice(5, "turn.undone", "Message 5 undone · files kept as they were");
        assert_eq!(with_language(Language::French, || said(&[kept])), ["Message 5 annulé · fichiers gardés tels quels"]);
        let same = notice(6, "turn.redone", "Message 5 restored · no file had to change");
        assert_eq!(with_language(Language::French, || said(&[same])), ["Message 5 rétabli · aucun fichier à changer"]);
        assert!(read("turn.undone", "Message 3 restored · 1 file restored").is_none());
        assert!(read("turn.redone", "Message 3 restored · 1 file reverted").is_none());
    }

    #[test]
    fn les_messages_reviennent_dans_l_ordre_inverse() {
        let mut log = vec![message(1, 1), message(2, 2), undone(5, 4, KEPT), undone(6, 3, BEFORE)];
        assert_eq!(redoable(&log), [3, 4]);
        log.push(redone(7, 3, LEFT));
        assert_eq!(redoable(&log), [4]);
        log.push(message(8, 5));
        assert_eq!(redoable(&log), Vec::<i64>::new());
        // Le message 5 annulé à son tour : lui seul peut revenir.
        log.pop();
        log.push(undone(9, 5, KEPT));
        assert_eq!(redoable(&log), [5]);
    }
}
