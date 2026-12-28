//! Présentation en lecture seule du plan dans la réponse de Codex sous Bash.

use super::{AgentsStore, App, AssistantRow, FindMark, Range, TaskState, match_ranges};
use inser_agents::harness::{Block, Isolation, PermissionMode, Role};

/// Bash ne conserve le mode et le moteur qu'à l'échelle de la session. Ils ne
/// prouvent donc rien pour les anciens tours, ni les réponses d'un autre fil.
fn last_reply(s: &AgentsStore, id: &str, row: &AssistantRow) -> bool {
    if !s.is_bash() || row.progress || !row.shown.is_empty()
        || s.meta.get(id).and_then(|m| m.mode) != Some(PermissionMode::Plan)
    {
        return false;
    }
    let Some(task) = s.tasks.get(id) else { return false };
    if task.task_id != id || task.engine != "codex" || task.error.is_some()
        || !matches!(task.state, TaskState::Idle | TaskState::Closed)
        || !matches!(task.isolation, None | Some(Isolation::Bash))
    {
        return false;
    }
    let Some(log) = s.logs.get(id).filter(|log| log.loaded && log.delta.is_none()) else { return false };
    let Some((entry, before)) = log.entries.split_last() else { return false };
    let Some(turn) = entry.turn.filter(|n| *n > 0) else { return false };
    entry.role == Role::Assistant && entry.ts_ms == row.ts && row.id == format!("{}:0", entry.seq)
        && matches!(&entry.content[..], [Block::Text { text }] if *text == row.text)
        && before.iter().rev().take_while(|e| e.turn == Some(turn)).any(|e| {
            e.role == Role::User && e.content.iter().any(|b| matches!(b, Block::Text { .. }))
        })
}

/// Reconnaître uniquement l'enveloppe complète, sans réécrire le Markdown ou
/// ses sauts de ligne. Une clôture dans un exemple de code ne termine pas le plan.
fn enclosed(text: &str) -> Option<Range<usize>> {
    let newline = if text.starts_with("<proposed_plan>\r\n") { "\r\n" } else { "\n" };
    let inner = text.strip_prefix("<proposed_plan>")?.strip_prefix(newline)?;
    let body = inner.strip_suffix("</proposed_plan>")?.strip_suffix(newline)?;
    let mut lines = body.lines();
    if body.contains("<proposed_plan") || body.contains("</proposed_plan")
        || lines.next()?.strip_prefix("# ")?.trim().is_empty()
        || lines.find(|line| !line.trim().is_empty())?.strip_prefix("1. ")?.trim().is_empty()
    {
        return None;
    }
    let mut fence = None;
    for raw in body.lines() {
        let line = raw.trim();
        let Some(ch @ ('`' | '~')) = line.chars().next() else {
            // Une barrière après une puce ou une citation est ambiguë ici.
            if fence.is_none() && (line.contains("```") || line.contains("~~~")) {
                return None;
            }
            continue;
        };
        let width = line.chars().take_while(|c| *c == ch).count();
        if width >= 3 && raw.len() - raw.trim_start().len() > 3 {
            return None;
        }
        match fence {
            None if width >= 3 => fence = Some((ch, width)),
            Some((start, len)) if start == ch && width >= len && width == line.len() => fence = None,
            _ => {}
        }
    }
    let start = text.len() - inner.len();
    fence.is_none().then_some(start..start + body.len())
}

pub(super) fn body(row: &AssistantRow, text: &str, id: &str, mark: &mut Option<FindMark>, cx: &App) -> Option<Range<usize>> {
    if !text.starts_with("<proposed_plan>") || text != row.text || !last_reply(AgentsStore::try_global(cx)?.read(cx), id, row) {
        return None;
    }
    let span = enclosed(text)?;
    if let Some(mark) = mark {
        // La recherche porte sur la source. Pour un résultat dans une balise,
        // la montrer. Sinon, corriger le rang des occurrences dans le corps.
        let hits = match_ranges(text, &mark.query);
        let &(from, to) = hits.get(mark.ordinal)?;
        if from < span.start || to > span.end {
            return None;
        }
        mark.ordinal -= hits.iter().take_while(|(at, _)| *at < span.start).count();
    }
    Some(span)
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::{body, enclosed, last_reply};
    use crate::thread::references::QuoteDesk;
    use gpui_kit::{AppContext as _, Context, Render, TestAppContext, base::{TextSelection, TextSelectionLayer}, point, test::{ClickOptions, TestWindowExt as _}};
    use inser_agents::compose::storage::{LocalStore, set_local_store};
    use inser_agents::harness::{Block, Entry, PermissionMode, Role, TaskView};
    use inser_agents::persist::{Storage, set_storage};
    use inser_agents::store::TaskLog;
    use inser_agents::thread::rows::{Row, build_rows};

    const BODY: &str = "# Myrtille B1\n\n1. Vérifier le formulaire de recette et prévoir ses contrôles.\n2. Écrire un premier test.";

    fn transcript() -> AgentsStore {
        let mut s = AgentsStore::empty();
        s.bash = true;
        s.tasks.insert("a".into(), TaskView {
            task_id: "a".into(), repo: "/projet".into(), engine: "codex".into(), instance: "codex".into(),
            account: None, state: TaskState::Closed, error: None, isolation: None,
        });
        s.meta.entry("a".into()).or_default().mode = Some(PermissionMode::Plan);
        let entry = |seq, role, text: &str| Entry {
            v: 1, seq, ts_ms: seq * 1000, turn: Some(1), role, message: None, content: vec![Block::text(text)], origin: None,
        };
        s.logs.insert("a".into(), TaskLog {
            entries: vec![
                entry(1, Role::User, "Propose deux étapes."),
                entry(2, Role::Assistant, &format!("<proposed_plan>\n{BODY}\n</proposed_plan>")),
            ],
            loaded: true, delta: None,
        });
        s
    }

    fn answer(s: &AgentsStore) -> AssistantRow {
        let Some(Row::Assistant(row)) = build_rows(&s.logs["a"].entries, false).pop() else { panic!("réponse absente") };
        row
    }

    #[test]
    fn seul_le_bloc_entier_est_projete_sans_alterer_le_code() {
        let wrap = |body: &str| format!("<proposed_plan>\n{body}\n</proposed_plan>");
        let code = format!("{BODY}\n\n```rust\nlet a = 1;\n```\n\n~~~\nÉté\n~~~");
        for content in [code.clone(), code.replace('\n', "\r\n")] {
            let newline = if content.contains('\r') { "\r\n" } else { "\n" };
            let raw = format!("<proposed_plan>{newline}{content}{newline}</proposed_plan>");
            assert_eq!(raw.get(enclosed(&raw).unwrap()), Some(content.as_str()));
        }
        let raw = wrap(BODY);
        for text in [
            format!("<proposed_plan>\n{BODY}"), format!("{BODY}\n</proposed_plan>"),
            format!("Avant\n{raw}"), format!("{raw}\nAprès"), format!("{raw}\n{raw}"),
            format!("> {raw}"), format!("    {raw}"), format!("```\n{raw}\n```"),
            format!(" `{raw}`"), wrap(""), wrap("Réponse ordinaire"), wrap("# Titre"),
            wrap(&raw), wrap(&format!("{BODY}\n\n```md\nExemple")),
            wrap("# Titre\n1. ```md\nExemple"), wrap(&format!("{BODY}\n\n```md\n    ```")),
            wrap(&format!("{BODY}\n\n~~~~\n~~~")), wrap(&format!("{BODY}\n> </proposed_plan>")),
            format!("<proposed_plan>\n{BODY}\n    </proposed_plan>"),
        ] {
            assert!(enclosed(&text).is_none(), "{text}");
        }
    }

    #[test]
    fn dernier_tour_identifie_au_repos_ou_en_veille_sans_confondre_les_choix_en_attente() {
        let mut s = transcript();
        let row = answer(&s);
        assert!(last_reply(&s, "a", &row));
        s.tasks["a"].state = TaskState::Idle;
        s.mode_choice.insert("a".into(), PermissionMode::Auto);
        assert!(last_reply(&s, "a", &row));
        let reject = |change: fn(&mut AgentsStore)| {
            let mut s = transcript();
            change(&mut s);
            assert!(!last_reply(&s, "a", &row));
        };
        reject(|s| s.bash = false);
        reject(|s| s.tasks["a"].engine = "claude".into());
        reject(|s| s.tasks["a"].state = TaskState::Running);
        reject(|s| s.tasks["a"].state = TaskState::Failed);
        reject(|s| s.meta.get_mut("a").unwrap().mode = None);
        reject(|s| {
            s.meta.get_mut("a").unwrap().mode = Some(PermissionMode::Auto);
            s.mode_choice.insert("a".into(), PermissionMode::Plan);
        });
        reject(|s| s.logs.get_mut("a").unwrap().loaded = false);
        reject(|s| s.logs.get_mut("a").unwrap().entries[0].turn = Some(2));
        reject(|s| s.logs.get_mut("a").unwrap().entries[1].role = Role::User);
        reject(|s| s.logs.get_mut("a").unwrap().entries[1].ts_ms += 1);
        reject(|s| s.logs.get_mut("a").unwrap().entries[1].content = vec![Block::text("autre")]);
        reject(|s| {
            let entries = &mut s.logs.get_mut("a").unwrap().entries;
            entries.push(Entry { seq: 3, role: Role::System, content: vec![Block::Notice {
                kind: "turn.interrupted".into(), text: "Arrêt".into(),
            }], ..entries[1].clone() });
        });
        reject(|s| {
            let entries = &mut s.logs.get_mut("a").unwrap().entries;
            entries.push(Entry { seq: 3, turn: Some(2), ..entries[0].clone() });
        });
        assert!(!last_reply(&s, "a", &AssistantRow { progress: true, ..row.clone() }));
        assert!(!last_reply(&s, "a", &AssistantRow { id: "ancien:2:0".into(), ..row }));
    }

    #[gpui_kit::test]
    fn retrouver_un_mot_dans_le_plan_et_dans_ses_balises(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut s = transcript();
            let raw = format!("<proposed_plan>\n{BODY} Le plan.\n</proposed_plan>");
            s.logs.get_mut("a").unwrap().entries[1].content = vec![Block::text(&raw)];
            let row = answer(&s);
            let store = cx.new(|_| s);
            AgentsStore::set_global(cx, store);
            for ordinal in 0..3 {
                let mut mark = Some(FindMark { query: "plan".into(), ordinal, serial: 1 });
                let span = body(&row, &raw, "a", &mut mark, cx);
                assert_eq!(span.is_some(), ordinal == 1);
                assert_eq!(mark.unwrap().ordinal, if ordinal == 1 { 0 } else { ordinal });
            }
        });
    }

    struct Answer(AssistantRow);

    impl Render for Answer {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let env = RowEnv {
                th: ThreadTheme::get(cx), task_id: "a".into(), open: Default::default(),
                toggle: Rc::new(|_, _| {}), now: 0, find: None,
            };
            div().size_full().child(TextSelectionLayer).child(assistant_message(&self.0, true, false, &env, w, cx))
        }
    }

    #[gpui_kit::test]
    fn dev_ins_295_plan_bash_relu_copie_et_citation_du_titre(cx: &mut TestAppContext) {
        let s = transcript();
        let row = answer(&s);
        let raw = row.text.clone();
        assert_eq!((raw.lines().count(), raw.chars().count()), (6, 137));
        let (window, _) = cx.update(|cx| {
            gpui_kit::init(cx);
            inser_ui::appearance::init(None, None, cx);
            set_storage(cx, Storage::memory());
            set_local_store(cx, LocalStore::memory());
            crate::init(cx);
            let store = cx.new(|_| s);
            AgentsStore::set_global(cx, store);
            gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Answer(row))).unwrap()
        });
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert_eq!(w.find("assistant-msg-2:0").label(), Some(message_label(tr("Agent message", "Message de l'agent"), BODY, &[]).as_str()));
            assert!(w.try_find("plan-approve").is_none());
            w.hover("assistant-msg-2:0", cx);
            w.click("assistant-copy-2:0", cx);
            assert_eq!(cx.read_from_clipboard().and_then(|item| item.text()), Some(raw.clone()));
            w.click_with_options("assistant-msg-2:0", ClickOptions::new().with_count(2).with_offset(point(px(30.), px(36.))), cx);
            assert_eq!(TextSelection::selected_text(w, cx), "Myrtille");
            w.click("assistant-quote-2:0", cx);
            let built = QuoteDesk::global(cx).read(cx).build("a", cx).unwrap();
            let at = raw.find("Myrtille").unwrap();
            assert_eq!((built.text.as_str(), built.range), ("Myrtille", Some((at, at + "Myrtille".len()))));
            TextSelection::clear(w, cx);
            w.click("assistant-quote-2:0", cx);
            assert_eq!(QuoteDesk::global(cx).read(cx).build("a", cx).unwrap().text, raw);
        }).unwrap();
    }
}
