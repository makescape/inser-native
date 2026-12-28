//! Le séparateur entre les messages repris d'une autre session et la suite, et la ligne qui nomme
//! une session ouverte depuis celle-ci. Le titre de l'autre session s'ouvre d'un clic, comme
//! « Open source conversation » dans T3 Code ; son identifiant ne se montre jamais.

use inser_agents::thread::lineage::{FORKED_FROM, FORKED_TO, Fork, KEPT_HEADING, kept_row};

use super::*;

/// Le message et ses gestes vus depuis la session qui les montre : les fichiers et les images d'un
/// message repris se lisent dans la session d'où il vient.
pub fn row_env(row: &DisplayRow, env: &RowEnv) -> RowEnv {
    let mut env = env.clone();
    if let Some(kept) = kept_row(row.id()) {
        env.task_id = SharedString::from(kept.source.to_string());
    }
    env
}

pub fn is_fork(row: &NoticeRow) -> bool {
    matches!(row.notice.as_str(), FORKED_FROM | FORKED_TO | KEPT_HEADING | "conversation.forked")
}

/// La phrase de la ligne, coupée autour du titre ; sans titre connu, elle tient dans `before`.
#[derive(Debug, PartialEq, Eq)]
pub struct ForkLine {
    pub before: String,
    pub title: Option<String>,
    pub after: String,
}

impl ForkLine {
    pub fn said(&self) -> String {
        format!("{}{}{}", self.before, self.title.as_deref().unwrap_or_default(), self.after)
    }
}

pub fn fork_line(kind: &str, fork: &Fork, title: Option<String>) -> ForkLine {
    let point = fork.point();
    let titled = title.is_some();
    let (before, after) = match (kind, titled) {
        (KEPT_HEADING, true) => (tr("Messages kept from “", "Messages gardés de « ").to_string(), tr("”", " »").to_string()),
        (KEPT_HEADING, false) => (tr("Messages kept from another session", "Messages gardés d’une autre session").into(), String::new()),
        (FORKED_FROM, true) => (tr("Continues “", "Suite de « ").into(), tr_format!("”, {point}", " », {point}")),
        (FORKED_FROM, false) => (tr_format!("Continues a deleted session, {point}", "Suite d’une session supprimée, {point}"), String::new()),
        (_, true) => (tr_format!("New session {point}: “", "Nouvelle session {point} : « "), tr("”", " »").into()),
        (_, false) => (tr_format!("New session {point}, deleted since", "Nouvelle session {point}, supprimée depuis"), String::new()),
    };
    ForkLine { before, title, after }
}

pub fn fork_divider(row: &NoticeRow, env: &RowEnv, cx: &mut App) -> Option<AnyElement> {
    if row.notice == "conversation.forked" {
        return Some(bash_divider(row, env, cx));
    }
    let fork = Fork::read(&row.notice, &row.text)?;
    let store = AgentsStore::global(cx);
    let line = fork_line(&row.notice, &fork, store.read(cx).title_known(&fork.other));
    let th = env.th;
    let said = if row.detail.is_empty() { line.said() } else { format!("{}. {}", line.said(), row.detail) };
    let rule = || div().h(px(1.0)).flex_1().min_w(px(16.0)).bg(alpha(th.border, 0.7));
    let (hover, fg) = (th.accent, th.foreground);
    let link = line.title.clone().map(|title| {
        let (from, target) = (env.task_id.to_string(), fork.other.clone());
        let name = tr_format!("Open “{title}”", "Ouvrir « {title} »");
        div()
            .id(ElementId::Name(format!("fork-open-{}", row.id).into()))
            .role(gpui_kit::Role::Button)
            .aria_label(SharedString::from(name.clone()))
            .min_w_0()
            .max_w(th.rem(18.0))
            .truncate()
            .px(px(4.0))
            .rounded(px(6.0))
            .text_color(fg)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .tooltip(move |w, cx| tooltip(name.clone(), w, cx))
            .child(title)
            .on_click(move |_, _, cx| AgentsStore::global(cx).update(cx, |s, cx| s.open_related_session(&from, &target, cx)))
            .test_support()
    });
    Some(
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(2.0))
            .py(px(8.0))
            .th_role(typography::CAPTION, &th)
            .text_color(th.muted_fg)
            .child(
                div().w_full().flex().min_w_0().items_center().gap(px(8.0)).child(rule()).child(
                    div()
                        .id(ElementId::Name(format!("notice-{}", row.id).into()))
                        .role(gpui_kit::Role::Group)
                        .aria_label(SharedString::from(said))
                        .flex()
                        .min_w_0()
                        .items_center()
                        .font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM))
                        .child(div().flex_none().child(line.before))
                        .children(link)
                        .child(div().flex_none().child(line.after))
                        .test_support(),
                ).child(rule()),
            )
            .when(!row.detail.is_empty(), |d| d.child(div().max_w(th.rem(34.0)).text_center().opacity(0.8).child(row.detail.clone())))
            .into_any_element(),
    )
}

/// Bash garde un résumé indépendant de la source. Même si la source a été
/// supprimée, le point de départ et le partage des fichiers restent visibles.
fn bash_divider(row: &NoticeRow, env: &RowEnv, cx: &mut App) -> AnyElement {
    let th = env.th;
    let store = AgentsStore::global(cx);
    let source = store.read(cx).bash_source_link(&env.task_id, row, cx);
    let shared = tr("Shared folder · File changes are visible in both conversations.",
                    "Dossier partagé · Les modifications de fichiers sont visibles dans les deux conversations.");
    let heading = match &source {
        Some((title, _)) => tr_format!("Continues “{title}”", "Suite de « {title} »"),
        None => String::new(),
    };
    let said = [heading.as_str(), &row.label, shared].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(". ");
    let button = source.map(|(title, link)| {
        let name = tr_format!("Open “{title}”", "Ouvrir « {title} »");
        Button::new(ElementId::Name(format!("fork-open-{}", row.id).into()))
            .accessibility_label(name.clone())
            .focus_visible(move |s| s.bg(th.accent).shadow(vec![focus_ring(th.ring)]))
            .max_w_full().min_w_0().px(px(4.0)).rounded(px(6.0))
            .text_color(th.foreground).cursor_pointer().hover(move |s| s.bg(th.accent))
            .tooltip(move |w, cx| tooltip(name.clone(), w, cx))
            .child(div().min_w_0().truncate().child(heading))
            .on_click(move |_, _, cx| {
                if AgentsStore::try_global(cx).as_ref() == Some(&store) {
                    store.update(cx, |s, cx| s.open_bash_source(link.clone(), cx));
                }
            })
    });
    div()
        .id(ElementId::Name(format!("notice-{}", row.id).into()))
        .role(gpui_kit::Role::Group).aria_label(SharedString::from(said))
        .w_full().min_w_0().flex().flex_col().items_center().text_center()
        .gap(px(2.0)).py(px(8.0)).th_role(typography::CAPTION, &th).text_color(th.muted_fg)
        .children(button)
        .child(div().font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM)).child(row.label.clone()))
        .child(div().id(ElementId::Name(format!("fork-shared-folder-{}", row.id).into()))
            .max_w_full().min_w_0().child(shared).test_support())
        .test_support().into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};

    #[test]
    fn la_ligne_nomme_l_autre_session_et_un_seul_message() {
        let fork = Fork { other: "desk-42".into(), after: Some(1), chosen: Some(3) };
        let said = |language, kind, title: Option<&str>| with_language(language, || fork_line(kind, &fork, title.map(str::to_owned)).said());
        use Language::{English, French};
        for (kind, title, en, fr) in [
            (FORKED_FROM, Some("Lot"), "Continues “Lot”, from message 3", "Suite de « Lot », depuis le message 3"),
            (FORKED_FROM, None, "Continues a deleted session, from message 3", "Suite d’une session supprimée, depuis le message 3"),
            (FORKED_TO, Some("Lot"), "New session from message 3: “Lot”", "Nouvelle session depuis le message 3 : « Lot »"),
            (FORKED_TO, None, "New session from message 3, deleted since", "Nouvelle session depuis le message 3, supprimée depuis"),
            (KEPT_HEADING, Some("Lot"), "Messages kept from “Lot”", "Messages gardés de « Lot »"),
        ] {
            assert_eq!(said(English, kind, title), en);
            assert_eq!(said(French, kind, title), fr);
        }
    }
}
