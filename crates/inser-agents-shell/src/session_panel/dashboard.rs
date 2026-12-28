//! Les éléments propres au tour actif proviennent du même instantané que le fil.

use gpui_kit::{ObjectFit, StyledImage as _, img};
use inser_agents::derive::{DisplayState, display_state};
use inser_agents::store::catalog_key;
use inser_agents::thread::nav::ThreadNav;
use inser_agents::thread::notices::engine_name;
use inser_agents::thread::rows::{Row, ToolItem, ToolStatus, WorkItem, fold_owners, format_duration, tool_status};
use inser_agents_ui::thread::Timeline;
use inser_agents_ui::thread::context_chip::ChipTone;
use inser_agents_ui::thread::images::{Shown, answer_images, reveal_label};
use inser_agents_ui::widgets::status::{status_color, status_icon, status_label};

use super::*;

mod library;

fn last_turn(rows: &[Row]) -> &[Row] {
    &rows[rows.iter().rposition(|r| matches!(r, Row::User(_))).unwrap_or(0)..]
}

fn result_row(rows: &[Row]) -> Option<&inser_agents::thread::rows::AssistantRow> {
    rows.iter().rev().find_map(|r| match r {
        Row::Assistant(a) if !a.progress => Some(a),
        _ => None,
    })
}

/// « Opus 5.6 » pour `claude-opus-5-6` : le moteur mesure un modèle par son identifiant complet,
/// absent du catalogue, qui connaît les alias (`opus`).
fn claude_model_name(id: &str) -> Option<String> {
    let mut parts = id.strip_prefix("claude-")?.split('-');
    let family = parts.next().filter(|f| !f.is_empty() && f.chars().all(|c| c.is_ascii_lowercase()))?;
    // Une date (`20251001`) n'est pas un numéro de version.
    let version: Vec<&str> = parts.take_while(|p| (1..=2).contains(&p.len()) && p.chars().all(|c| c.is_ascii_digit())).collect();
    (!version.is_empty()).then(|| format!("{}{} {}", family[..1].to_uppercase(), &family[1..], version.join(".")))
}

fn tool_label(tool: &ToolItem) -> &str {
    // Le code et les paramètres ne sont visibles qu’après avoir ouvert l’étape.
    tool.title.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| match tool.name.as_str() {
        "bash" => tr("Bash command", "Commande Bash"),
        "run_code" => tr("Code execution", "Exécution de code"),
        other => other,
    })
}

fn step_status(tool: &ToolItem, live: bool) -> (Lucide, &'static str) {
    if (!live && tool.result.is_none()) || tool.result.as_ref().is_some_and(|r| r.status == "no_result") {
        return (Lucide::CircleDashed, tr("No result", "Sans résultat"));
    }
    match tool_status(tool, live) {
        ToolStatus::Running => (Lucide::Clock, tr("Running", "En cours")),
        ToolStatus::Done => (Lucide::Check, tr("Done", "Terminé")),
        ToolStatus::Failed => (Lucide::CircleX, tr("Failed", "Échec")),
        ToolStatus::Declined => (Lucide::Ban, tr("Declined", "Refusé")),
        ToolStatus::Stopped => (Lucide::Square, tr("Stopped", "Arrêté")),
    }
}

impl SessionPanelView {
    pub(super) fn content(&mut self, id: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let thread = self.thread.as_ref().and_then(|(weak, _)| weak.upgrade()).filter(|t| t.read(cx).task_id().as_ref() == id);
        let timeline = thread.as_ref().map(|t| t.read(cx).timeline().clone());
        let rows = timeline.as_ref().map(|t| t.read(cx).shared_rows()).unwrap_or_default();
        let turn = last_turn(&rows);
        let mut content = vec![];
        let items = self.panel.read(cx).sections.read(cx).items().to_vec();
        for (item, visible) in items {
            if !visible {
                continue;
            }
            match item {
                Section::Results => {
                    if let Some(reply) = result_row(turn) {
                        let images = answer_images(id, reply, cx);
                        if !images.is_empty() {
                            let compact = images.len() > 1;
                            let pictures = images.into_iter().enumerate().map(|(i, image)| picture(i, image, compact, cx)).collect();
                            content.push(section(Section::Results.label(), pictures, cx));
                        }
                    }
                }
                Section::Library => {
                    // US46 : la bibliothèque d'un projet ; une session sans projet n'en a pas.
                    if let Some(project) = self.project(id, cx) {
                        let store = self.store.read(cx);
                        if store.connected {
                            let profile = store.draft_profile();
                            let epoch = store.epoch;
                            content.push(library::library_view(&profile, epoch, id, &project, result_row(turn), cx).into_any_element());
                        }
                    }
                }
                Section::Session => content.extend(self.session(id, turn, thread.as_ref(), cx)),
                Section::Changes => {
                    content.extend(self.changes(id, cx));
                    content.extend(self.delivery_rows(id, cx));
                }
                Section::Environment => {
                    let local = self.on_this_machine(cx);
                    let project = self.project(id, cx);
                    content.extend(self.environment(id, project.as_deref(), local, cx));
                }
                Section::Links => {
                    let local = self.on_this_machine(cx);
                    let project = self.project(id, cx);
                    if !self.store.read(cx).bash_paths_remote() {
                        content.extend(self.repository(id, project.as_deref(), local, cx));
                    }
                    if project.is_some() || self.folder(id, cx).is_some() {
                        content.extend(self.servers(local, cx));
                    }
                }
                Section::Actions => content.extend(self.offered_actions(id, cx)),
                Section::Activity => {
                    if let Some(timeline) = &timeline {
                        content.extend(self.activity(turn, timeline, cx));
                    }
                }
                Section::Usage => content.extend(self.usage(id, cx)),
                Section::Reply => content.push(self.recap(id, cx)),
            }
        }
        content
    }

    fn state_line(&self, id: &str, turn: &[Row], cx: &App) -> AnyElement {
        let store = self.store.read(cx);
        let Some(task) = store.tasks.get(id) else { return gpui_kit::Empty.into_any_element() };
        let mut state = display_state(task.state, store.waiting(id));
        if store.echoes.contains_key(id) && state != DisplayState::Needs {
            state = DisplayState::Working;
        }
        let terminal = turn.iter().rev().find(|r| {
            matches!(r, Row::Assistant(a) if !a.progress)
                || matches!(r, Row::Notice(n) if matches!(n.notice.as_str(), "turn.interrupted" | "turn.failed"))
        });
        let mut label = status_label(state).to_owned();
        if matches!(state, DisplayState::Idle | DisplayState::Failed)
            && let Some(Row::Notice(n)) = terminal
        {
            state = if n.failed { DisplayState::Failed } else { DisplayState::Closed };
            label = n.label.clone();
        }
        let duration = match (turn.first(), terminal) {
            (Some(Row::User(u)), Some(end)) if !matches!(state, DisplayState::Working | DisplayState::Needs) && end.ts() > u.ts => {
                Some(format_duration(end.ts().saturating_sub(u.ts) as f64))
            }
            _ => None,
        };
        let t = *cx.tokens();
        let ask = (state == DisplayState::Needs).then(|| {
            let id = id.to_owned();
            self.leave(move |_, cx| ThreadNav::global(cx).update(cx, |nav, cx| nav.request_decision(&id, cx)))
        });
        div()
            .id("agents-sp-state")
            .role(if ask.is_some() { gpui_kit::Role::Button } else { gpui_kit::Role::Label })
            .aria_label(SharedString::from(label.clone()))
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.))
            .px(px(6.))
            .py(px(5.))
            .rounded(px(6.))
            .text_role(typography::BUTTON_SM, cx)
            .text_color(status_color(state, &t))
            .child(status_icon(state, cx))
            .child(div().min_w_0().flex_1().truncate().child(label))
            .when_some(duration, |d, text| d.child(muted(text, cx)))
            .when_some(ask, |d, f| {
                d.cursor_pointer().hover(move |d| d.bg(t.chrome_hover)).on_click(move |_, w, cx| f(w, cx)).child(icon(Lucide::ChevronRight, cx))
            })
            .into_any_element()
    }

    fn session(&mut self, id: &str, turn: &[Row], thread: Option<&Entity<ThreadView>>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.state_line(id, turn, cx);
        let store = self.store.read(cx);
        let task = store.tasks.get(id)?;
        let mut rows = vec![state];
        let gauge = thread.map(|t| t.read(cx).composer().read(cx).context_gauge().read(cx));
        let engine = engine_name(&task.engine);
        // Le choix en attente du prochain message n’a pas servi à la dernière requête.
        let model = gauge
            .and_then(|g| g.session_model(store, cx))
            .or_else(|| store.meta.get(id).and_then(|m| m.choice_for(&task.engine).model))
            .filter(|m| !m.trim().is_empty());
        if let Some(model) = model {
            let api = store.engines.iter().any(|e| e.id == task.engine && e.is_api());
            let target = (api && task.instance != task.engine).then_some(task.instance.as_str());
            let name = store
                .models
                .get(&catalog_key(&task.engine, target))
                .and_then(|items| items.iter().find(|m| m.id == model && !m.name.is_empty()))
                .map(|m| m.name.clone())
                .or_else(|| claude_model_name(&model))
                .unwrap_or_else(|| model.clone());
            rows.push(row("agents-sp-model", Lucide::Brain, name, Some(muted(engine, cx)), Some(model.into()), None, cx));
        } else if !engine.is_empty() {
            rows.push(row("agents-sp-engine", Lucide::Brain, engine, None, None, None, cx));
        }
        if let Some(context) = gauge.and_then(|g| g.view()) {
            let color = match context.tone {
                ChipTone::Normal => cx.tokens().fg_soft,
                ChipTone::Warning => cx.tokens().diag_warning,
                ChipTone::Danger => cx.tokens().diag_error,
            };
            let value = div().text_role(typography::CAPTION.tabular(), cx).text_color(color).child(context.text).into_any_element();
            rows.push(row(
                "agents-sp-context",
                Lucide::Gauge,
                tr("Context used", "Contexte utilisé"),
                Some(value),
                Some(context.title.into()),
                None,
                cx,
            ));
        }
        if store.is_bash() {
            rows.push(row("agents-sp-bash", Lucide::SquareTerminal, "Orcharness Bash", Some(muted(tr("Read-only diff", "Diff en lecture seule"), cx)), None, None, cx));
        }
        if let Some(path) = self.folder(id, cx) {
            let line = row("agents-sp-folder", Lucide::Folder, path, None, None, None, cx);
            rows.push(self.with_copy(clipboard::Kind::Path, line, cx));
        }
        Some(section(Section::Session.label(), rows, cx))
    }

    fn activity(&self, turn: &[Row], timeline: &Entity<Timeline>, cx: &App) -> Option<AnyElement> {
        let mut steps = vec![];
        'work: for r in turn.iter().rev() {
            let Row::Work(work) = r else { continue };
            for item in work.items.iter().rev() {
                let WorkItem::Tool(tool) = item else { continue };
                let (icon, status) = step_status(tool, timeline.read(cx).turning());
                let (group, step) = (work.id.clone(), tool.id.clone());
                let thread = timeline.downgrade();
                let open = self.leave(move |_, cx| {
                    let _ = thread.update(cx, |t, cx| {
                        let mut open: Vec<_> = fold_owners(t.rows(), t.turning()).remove(&group).into_iter().collect();
                        open.extend([group.clone(), step.clone()]);
                        t.reveal_block(&format!("head:{step}"), &open, cx);
                    });
                });
                let name = tool_label(tool);
                steps.push(row(
                    format!("agents-sp-step-{}", steps.len()),
                    icon,
                    name.to_owned(),
                    Some(muted(status, cx)),
                    Some(tr_format!("Show in thread · {name}", "Voir dans le fil · {name}").into()),
                    Some(open),
                    cx,
                ));
                if steps.len() == 3 {
                    break 'work;
                }
            }
        }
        steps.reverse();
        (!steps.is_empty()).then(|| section(Section::Activity.label(), steps, cx))
    }
}

fn picture(i: usize, image: Shown, compact: bool, cx: &App) -> AnyElement {
    let (width, height) = image.dimensions();
    let name = image.name().clone();
    let (save, show) = (image.clone(), image.clone());
    let save_label = tr_format!("Save {name} as…", "Enregistrer {name} sous…");
    let show_label = format!("{} · {name}", reveal_label());
    let tip: SharedString = tr_format!("Open {name}", "Ouvrir {name}").into();
    let t = *cx.tokens();
    let dimensions = SharedString::from(format!("{width} × {height}"));
    let preview = div()
        .id(SharedString::from(format!("agents-sp-image-{i}")))
        .role(gpui_kit::Role::Button)
        .aria_label(tip.clone())
        .test_support()
        .flex_none()
        .when(compact, |d| d.w(px(66.)).h(px(46.)))
        .when(!compact, |d| {
            d.w_full().map(|mut d| {
                d.style().aspect_ratio = Some(width as f32 / height as f32);
                d.min_h(px(48.)).max_h(px(170.))
            })
        })
        .rounded(px(8.))
        .border_1()
        .border_color(t.hairline)
        .bg(t.thread)
        .overflow_hidden()
        .cursor_pointer()
        .hover(move |s| s.border_color(t.accent_line))
        .tooltip(move |w, cx| inser_ui::primitives::tooltip(tip.clone(), w, cx))
        .child(img(image.source()).size_full().object_fit(ObjectFit::Contain).rounded(px(7.)))
        .on_click(move |_, _, cx| image.open(cx));
    // Un parent distinct par fichier donne aussi un identifiant unique à chaque légende interactive.
    div()
        .id(("agents-sp-result", i))
        .flex()
        .flex_none()
        .mx(px(6.))
        .my(px(3.))
        .when(compact, |d| d.items_center().gap(px(8.)))
        .when(!compact, |d| d.flex_col().gap(px(4.)))
        .child(preview)
        .child(
            div()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(3.))
                .when(compact, |d| d.flex_1())
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .child(div().truncate().text_color(t.fg_soft).child(inser_agents_ui::widgets::overflow_text("image-name", name)))
                        .child(
                            div()
                                .id("dimensions")
                                .role(gpui_kit::Role::Label)
                                .aria_label(dimensions.clone())
                                .truncate()
                                .text_role(typography::CAPTION.tabular(), cx)
                                .text_color(t.fg_muted)
                                .child(dimensions),
                        ),
                )
                .child(small(format!("agents-sp-save-{i}").into(), Lucide::Download, 14., save_label.into(), move |_, cx| save.save(cx), cx))
                .child(small(
                    format!("agents-sp-reveal-{i}").into(),
                    Lucide::FolderOpen,
                    14.,
                    show_label.into(),
                    move |_, cx| show.reveal(cx),
                    cx,
                )),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::thread::rows::{AssistantRow, ToolResult, UserRow};

    #[test]
    fn un_nouveau_tour_ne_reprend_pas_les_images_du_precedent() {
        let user = |id: &str| Row::User(UserRow { id: id.into(), ts: 1, text: "go".into(), quoted: None, origin: None });
        let answer = |file: &str, progress| Row::Assistant(AssistantRow { id: file.into(), ts: 2, text: file.into(), progress, shown: vec![] });
        let mut rows = vec![user("a"), answer("horizon.png", false)];
        assert_eq!(result_row(last_turn(&rows)).unwrap().id, "horizon.png");
        rows.push(user("b"));
        rows.push(answer("brouillon.png", true));
        assert!(result_row(last_turn(&rows)).is_none());
        rows.push(answer("image.png", false));
        assert_eq!(result_row(last_turn(&rows)).unwrap().id, "image.png");
        assert!(result_row(last_turn(&[])).is_none());
    }

    #[test]
    fn une_commande_sans_sortie_n_est_pas_presentee_comme_reussie() {
        let mut tool =
            ToolItem { id: "a".into(), ts: 0, name: "bash".into(), title: None, engine: false, code: "private input".into(), result: None };
        assert_eq!(tool_label(&tool), "Bash command");
        assert_eq!(step_status(&tool, true).1, "Running");
        assert_eq!(step_status(&tool, false).1, "No result");
        for (status, shown) in
            [("no_result", "No result"), ("ok", "Done"), ("error", "Failed"), ("interrupted", "Stopped"), ("denied", "Declined")]
        {
            tool.result = Some(ToolResult { status: status.into(), output: None, error: None, images: 0 });
            assert_eq!(step_status(&tool, false).1, shown);
        }
    }

    #[test]
    fn nom_d_un_modele_mesure_par_son_identifiant() {
        assert_eq!(claude_model_name("claude-opus-5-6").as_deref(), Some("Opus 5.6"));
        assert_eq!(claude_model_name("claude-haiku-4-5-20251001").as_deref(), Some("Haiku 4.5"));
        assert_eq!(claude_model_name("claude-opus-5").as_deref(), Some("Opus 5"));
        for other in ["gpt-6.2-sol", "claude-3-5-sonnet", "opus", "claude-"] {
            assert_eq!(claude_model_name(other), None, "{other}");
        }
    }
}
