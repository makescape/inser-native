//! Recherche sur le relevé déjà disponible pour le dossier de cet onglet.
//! La saisie exacte reste indépendante des suggestions. Une flèche est un
//! choix explicite, un survol ou l'arrivée d'un relevé ne le sont pas.

use super::*;
use inser_agents::review::files::compare::is_commit_id;
use inser_agents::search::fold;
use inser_agents::zone::{LocalZone, Zone, to_local};
use inser_core::git::compare::{CommitRef, MAX_COMMITS, MAX_REFS, Refs};

const ROW: f32 = 28.0;

/// L'intitulé reste court. Seul le rendu a besoin du sujet intégral et du jour local.
struct RefLine<'a> {
    label: String,
    commit: Option<&'a CommitRef>,
}

fn commit_date(time: Option<i64>, zone: &dyn Zone) -> Option<String> {
    let ms = time.filter(|ms| (0..=253_402_300_799_999).contains(ms))?;
    Some(to_local(zone, ms).format(tr("%b %-d, %Y", "%d/%m/%Y")).to_string())
}

#[test]
fn dev_ins_254_le_jour_local_depend_du_fuseau_et_la_date_de_la_langue() {
    use inser_agents::zone::FixedZone;
    use inser_core::i18n::{Language, with_language};

    let midnight = Some(1_704_067_200_000);
    with_language(Language::French, || {
        assert_eq!(commit_date(midnight, &FixedZone(-60)).as_deref(), Some("31/12/2023"));
    });
    with_language(Language::English, || {
        assert_eq!(commit_date(midnight, &FixedZone(60)).as_deref(), Some("Jan 1, 2024"));
    });
    for time in [None, Some(i64::MAX), Some(i64::MIN)] {
        assert!(commit_date(time, &LocalZone).is_none());
    }
}

impl RefLine<'_> {
    fn details(&self) -> Option<(String, String)> {
        let c = self.commit?;
        let date = commit_date(c.committed_at_ms, &LocalZone).unwrap_or_default();
        let prefix = if date.is_empty() { String::new() } else { format!("{date} · ") };
        Some((date, format!("{prefix}{}\n{}", c.oid, c.subject)))
    }
}

/// Comme `inser_core::git::compare::checked`. Git résout ensuite la révision.
fn valid(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.starts_with('-') && !value.chars().any(char::is_control)
}

impl RefKind {
    fn scope(self, value: String) -> DiffScope {
        match self {
            Self::BranchFolder => DiffScope::BranchFolder(value),
            Self::Branch => DiffScope::Branch(value),
            Self::SingleCommit => DiffScope::SingleCommit(value),
            Self::Commit => DiffScope::Commit(value),
        }
    }

    fn accepts(self, text: &str) -> bool {
        match self {
            Self::SingleCommit => is_commit_id(text),
            Self::BranchFolder => valid(text) && !text.contains(' '),
            _ => valid(text),
        }
    }

    /// La saisie sans flèche reste exacte. Un raccourci commun à une locale et
    /// une distante ne désigne aucune des deux sans choix explicite.
    fn typed(self, text: &str, rows: &[(String, RefLine<'_>)]) -> Option<String> {
        let text = text.trim();
        if !self.accepts(text) {
            return None;
        }
        if !matches!(self, Self::BranchFolder | Self::Branch) || text.starts_with("refs/") {
            return Some(text.to_owned());
        }
        let mut exact = rows.iter().filter(|(key, _)| {
            key.strip_prefix("refs/heads/").or_else(|| key.strip_prefix("refs/remotes/")) == Some(text)
        });
        let value = exact.next().map_or(text, |(key, _)| key.as_str());
        exact.next().is_none().then(|| value.to_owned())
    }

    /// Valeur exacte (OID entier pour un commit) et libellé de la ligne.
    fn rows<'a>(self, refs: &'a Refs, text: &str) -> Vec<(String, RefLine<'a>)> {
        if text.trim().len() > 256 {
            return Vec::new();
        }
        let query = fold(text);
        let matches = |s: &str| query.is_empty() || fold(s).contains(&query);
        match self {
            Self::Branch | Self::BranchFolder => {
                let local = refs.branches.iter().take(MAX_REFS).map(|name| format!("refs/heads/{name}"));
                let remote = refs.remotes.iter().take(MAX_REFS).map(|name| format!("refs/remotes/{name}"));
                let others = local.chain(remote).filter(|name| refs.default.as_ref() != Some(name));
                refs.default.iter().cloned().chain(others).filter_map(|key| {
                    let local = key.strip_prefix("refs/heads/");
                    let name = local.or_else(|| key.strip_prefix("refs/remotes/"))?;
                    if !valid(&key) || !(matches(name) || (text.starts_with("refs/") && matches(&key))) {
                        return None;
                    }
                    let label = if local.is_some() && refs.remotes.iter().take(MAX_REFS).any(|r| r == name) {
                        tr_format!("{} · Local", "{} · Locale", name)
                    } else {
                        branch_label(&key)
                    };
                    Some((key, RefLine { label, commit: None }))
                }).collect()
            }
            Self::Commit | Self::SingleCommit => refs.commits.iter().take(MAX_COMMITS)
                .filter(|c| is_commit_id(&c.oid) && (matches(&c.oid) || matches(&c.subject)))
                .map(|c| {
                    let short = &c.oid[..7];
                    let ambiguous = refs.commits.iter().take(MAX_COMMITS).any(|other| other.oid != c.oid && other.oid.starts_with(short));
                    let shown = if ambiguous { &c.oid } else { short };
                    let subject: String = c.subject.chars().take(256).collect();
                    (c.oid.clone(), RefLine { label: format!("{shown} {subject}"), commit: Some(c) })
                })
                .collect(),
        }
    }
}

impl ChangesTab {
    pub(super) fn ref_repo<'a>(&self, store: &'a AgentsStore) -> Option<&'a str> {
        if !store.session_connected(&self.task_id) || store.bash_paths_remote() || store.released_copy(&self.task_id).is_some() {
            return None;
        }
        let data = store.changes.get(&self.task_id)?.data()?;
        (data.state == ChangesState::Ready && !data.repo.is_empty()).then_some(&data.repo)
    }

    fn ref_list<'a>(&'a self, cx: &'a App) -> Option<&'a Result<Refs, String>> {
        let store = self.store.read(cx);
        if self.ref_epoch != store.epoch || self.ref_folder.is_none() || self.ref_folder.as_deref() != self.ref_repo(store) {
            return None;
        }
        self.compare.read(cx).current_refs(&self.task_id, cx)
    }

    fn ref_rows<'a>(&'a self, kind: RefKind, query: &str, cx: &'a App) -> Vec<(String, RefLine<'a>)> {
        self.ref_list(cx).and_then(|r| r.as_ref().ok())
            .map(|refs| kind.rows(refs, query)).unwrap_or_default()
    }

    pub(super) fn commit_limit(&self, kind: RefKind, cx: &App) -> Option<String> {
        (matches!(kind, RefKind::Commit | RefKind::SingleCommit) && self.ref_list(cx)?.as_ref().ok()?.commits_truncated)
            .then(|| tr_format!("Latest {MAX_COMMITS} commits", "{MAX_COMMITS} derniers commits"))
    }

    pub(super) fn cached_items(&self, kind: RefKind, cx: &Context<Self>) -> Vec<MenuItem> {
        self.ref_rows(kind, "", cx).into_iter().take(LISTED).map(|(value, line)| {
            let details = line.details();
            let item = self.entry(line.label, move |this, _, cx| {
                if this.ref_rows(kind, "", cx).iter().any(|(key, _)| key == &value) {
                    this.choose(kind.scope(value.clone()), cx);
                }
            }, cx);
            match details {
                Some((date, title)) => item.hint(date).title(title),
                None => item,
            }
        }).collect()
    }

    pub(super) fn ask_ref(&mut self, kind: RefKind, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match kind {
            RefKind::Branch | RefKind::BranchFolder => tr("Search branches…", "Rechercher une branche…"),
            RefKind::Commit | RefKind::SingleCommit => tr("Commit ID or subject…", "Identifiant ou sujet…"),
        };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
            let Some(prompt) = this.prompt.as_mut().filter(|p| p.input == input) else { return };
            match event {
                InputEvent::Change => {
                    prompt.selected = None;
                    prompt.scroll.scroll_to_item(0);
                    cx.notify();
                }
                InputEvent::PressEnter { .. } if !input.read(cx).is_composing() => {
                    let choice = prompt.selected.clone();
                    this.confirm_ref(input.entity_id(), choice, cx);
                }
                _ => {}
            }
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        self.prompt = Some(Prompt { kind, input, selected: None, scroll: ScrollHandle::new(), _sub: sub });
        cx.notify();
    }

    fn confirm_ref(&mut self, field: gpui_kit::EntityId, choice: Option<String>, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.as_ref().filter(|p| p.input.entity_id() == field) else { return };
        let store = self.store.read(cx);
        if self.ref_epoch != store.epoch || self.ref_folder.as_deref() != self.ref_repo(store) {
            return;
        }
        let text = prompt.input.read(cx).value();
        let rows = self.ref_rows(prompt.kind, &text, cx);
        let value = match choice {
            // Le relevé peut avoir changé depuis le dessin ou la dernière flèche.
            Some(key) if rows.iter().any(|(value, _)| *value == key) => key,
            Some(_) => return,
            None => match prompt.kind.typed(&text, &rows) {
                Some(key) => key,
                None => return,
            },
        };
        self.choose(prompt.kind.scope(value), cx);
    }

    fn ref_key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.prompt else { return };
        if p.input.read(cx).is_composing() || e.keystroke.modifiers.modified() {
            return;
        }
        match e.keystroke.key.as_str() {
            "escape" => self.prompt = None,
            key @ ("up" | "down") => {
                let rows = self.ref_rows(p.kind, &p.input.read(cx).value(), cx);
                if rows.is_empty() {
                    return;
                }
                let at = rows.iter().position(|(id, _)| Some(id) == p.selected.as_ref());
                let n = rows.len();
                let next = if key == "down" { at.map_or(0, |i| (i + 1) % n) } else { (at.unwrap_or(0) + n - 1) % n };
                let selected = rows[next].0.clone();
                if let Some(prompt) = &mut self.prompt {
                    prompt.scroll.scroll_to_item(next);
                    prompt.selected = Some(selected);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn ref_popup(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.prompt.as_ref()?;
        let t = *cx.tokens();
        let label = match p.kind {
            RefKind::BranchFolder => tr("Branch to compare with the working tree", "Branche à comparer au dossier actuel"),
            RefKind::Branch => tr("Reference branch for history", "Branche de référence de l’historique"),
            RefKind::SingleCommit => tr("Single commit to inspect", "Commit à examiner seul"),
            RefKind::Commit => tr("Commit to compare from", "Commit de départ"),
        };
        let field = p.input.entity_id();
        let text = p.input.read(cx).value();
        let rows = self.ref_rows(p.kind, &text, cx);
        let stale = p.selected.as_ref().is_some_and(|id| !rows.iter().any(|(value, _)| value == id));
        let invalid = p.selected.is_none() && p.kind.typed(&text, &rows).is_none();
        let hint = if stale {
            tr("The result changed. Select again.", "Le résultat a changé. Sélectionne à nouveau.")
        } else if invalid && p.kind.accepts(text.trim()) {
            tr("Choose the local or remote branch.", "Choisis la branche locale ou distante.")
        } else if p.kind == RefKind::SingleCommit && p.selected.is_none() && !p.kind.accepts(text.trim()) {
            tr("Select a commit or enter its ID (7–64 hex digits).", "Choisis un commit ou saisis son identifiant (7 à 64 chiffres hexadécimaux).")
        } else if rows.is_empty() && !text.trim().is_empty() && !p.kind.accepts(text.trim()) {
            tr("Invalid reference (256 bytes max).", "Référence invalide (256 octets max.).")
        } else if rows.is_empty() {
            tr("No suggestion. Enter an exact reference.", "Aucune suggestion. Saisis la référence exacte.")
        } else {
            tr("↑ ↓ then Enter, or type an exact reference.", "↑ ↓ puis Entrée, ou saisis la référence exacte.")
        };
        let failure = self.ref_list(cx).and_then(|r| r.as_ref().err());
        let hint = if let Some(reason) = failure {
            // Une identité manquante peut interdire la comparaison elle-même.
            // Ne pas promettre qu'une référence saisie à la main rétablira l'accès.
            if stale || (invalid && !text.trim().is_empty()) { format!("{reason}\n{hint}") } else { reason.clone() }
        } else if let Some(limit) = self.commit_limit(p.kind, cx) {
            format!("{limit} · {hint}")
        } else {
            hint.to_owned()
        };
        let size = window.viewport_size();
        let width = (f32::from(size.width) - 16.).clamp(0., 380.);
        let height = (f32::from(size.height) - 16.).max(0.);
        let input = div()
            .control(Control::LG, (28.0, 6.0), cx)
            .flex().flex_1().min_w_0().items_center()
            .border_1().border_color(t.hairline).bg(t.fills().field).px(px(8.0))
            .child(inser_ui::field::bare_input(&p.input, typography::INPUT.mono(), cx).aria_label(label));
        let choice = p.selected.clone();
        let go = Button::new("diff-ref-go")
            .accessibility_label(tr("Compare", "Comparer"))
            .disabled(stale || invalid)
            .flex_none().flex().items_center()
            .control(Control::LG, (28.0, 6.0), cx)
            .px(px(10.0))
            .text_role(typography::BUTTON_SM, cx)
            .text_color(t.fg).bg(t.fills().button).cursor_pointer()
            .hover(move |s| s.bg(t.fills().button_hover))
            .focus_visible(move |s| s.shadow(vec![focus_ring(t.accent)]))
            .on_click(cx.listener(move |this, _, _, cx| this.confirm_ref(field, choice.clone(), cx)))
            .child(tr("Compare", "Comparer"));
        let list = div()
            .id("diff-ref-results")
            .role(Role::ListBox).aria_label(label)
            .flex().flex_col().min_h_0().max_h(px(7. * ROW))
            .overflow_y_scroll().track_scroll(&p.scroll)
            .children(rows.into_iter().enumerate().map(|(i, (value, line))| {
                let picked = p.selected.as_ref() == Some(&value);
                let (date, title) = line.details().unwrap_or_else(|| (String::new(), value.clone()));
                let tip = SharedString::from(title);
                let label = line.label;
                let spoken = if date.is_empty() { label.clone() } else { format!("{label} · {date}") };
                div()
                    .id(SharedString::from(format!("diff-ref-match-{i}")))
                    .role(Role::ListBoxOption).aria_label(spoken).aria_description(tip.clone()).aria_selected(picked)
                    .h(px(ROW)).flex_none().flex().items_center().px(px(8.0)).rounded(px(4.0)).cursor_pointer()
                    .text_role(MENU_TEXT, cx).text_color(t.fg)
                    .when(picked, |d| d.bg(t.panel_active))
                    .when(!picked, |d| d.hover(move |s| s.bg(t.panel_hover)))
                    .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.confirm_ref(field, Some(value.clone()), cx)))
                    .child(div().min_w_0().flex_1().truncate().child(label))
                    .when(!date.is_empty(), |d| d.child(div().flex_none().ml(px(8.0)).tabular_nums()
                        .text_role(typography::CAPTION, cx).text_color(t.fg_muted).child(date)))
                    .test_support()
            }));
        Some(floating(cx)
            .id("diff-ref")
            .role(Role::Group).aria_label(label)
            .key_context("AgentsOverlay").occlude()
            .w(px(width)).max_h(px(height)).p(px(8.0)).flex().flex_col().gap(px(6.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.prompt = None;
                cx.notify();
            }))
            .capture_key_down(cx.listener(Self::ref_key))
            .child(div().flex().flex_none().gap(px(6.0)).child(input).child(go))
            .child(list)
            .child(div().id("diff-ref-hint").role(Role::Status).aria_label(hint.clone()).test_support()
                .text_role(typography::CAPTION, cx).text_color(if stale || failure.is_some() { t.diag_warning } else { t.fg_muted })
                .w_full().flex_none().max_h(px((height - 92.).max(0.))).overflow_y_scroll()
                .whitespace_normal().child(hint))
            .test_support()
            .into_any_element())
    }
}
