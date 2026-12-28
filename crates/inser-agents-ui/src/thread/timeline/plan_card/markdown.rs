//! Le rendu peut être replié. La copie et l'enregistrement portent toujours sur le Markdown
//! complet de la version affichée au clic, sans note de révision ni décision.
use inser_agents::harness::{Block, MessageKind, Role as Author};
use inser_agents::toasts::{ToastOptions, Tone, toast};
use inser_core::store::document_export::{ExportError, save_new};
use inser_ui::primitives::tooltip;

use super::*;
use crate::widgets::chat_markdown::ChatMarkdown;

/// Même seuil que T3 (longueur de chaîne JavaScript). Les paragraphes vides ne comptent pas
/// dans les dix lignes de l'aperçu. La hauteur est aussi bornée pour un paragraphe très long.
pub(super) fn preview(text: &str) -> Option<String> {
    let source = text.replace("\r\n", "\n").replace('\r', "\n");
    if text.encode_utf16().take(901).count() <= 900 && source.split('\n').take(21).count() <= 20 {
        return None;
    }
    let mut count = 0;
    let end = source.split_inclusive('\n').take_while(|line| {
        if !line.trim().is_empty() {
            count += 1;
        }
        count <= 10
    }).map(str::len).sum::<usize>();
    Some(source[..end].trim_end().to_owned())
}

/// Le fil replie ce qui précède la dernière réponse du tour. Ne pas confondre une réponse
/// « Plan soumis. » avec le plan qui peut la précéder dans le transcript.
pub(super) fn shown_as_answer(store: &AgentsStore, plan: &ProposedPlan) -> bool {
    let task = &plan.task_id;
    let Some(log) = store.logs.get(task).filter(|log| log.loaded && log.delta.is_none()) else { return false };
    if !store.tasks.get(task).is_some_and(|task| task.state == TaskState::Idle)
        || store.cut.contains_key(task) || store.echoes.contains_key(task)
    {
        return false;
    }
    log.entries.iter().rev().find_map(|entry| {
        entry.content.iter().rev().find_map(|block| match block {
            Block::Text { text } | Block::Plan { text } if !text.trim().is_empty() => Some(
                entry.role == Author::Assistant && entry.turn == Some(plan.turn)
                    && entry.message != Some(MessageKind::Progress) && text == &plan.text,
            ),
            _ => None,
        })
    }).unwrap_or(false)
}

fn icon(id: &'static str, name: &'static str, glyph: Lucide, th: ThreadTheme) -> Button {
    Button::new(id)
        .accessibility_label(name)
        .flex_none()
        .size(th.rem(1.625))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .text_color(th.muted_fg)
        .cursor_pointer()
        .focus_visible(move |s| s.bg(th.accent).shadow(vec![focus_ring(th.ring)]))
        .hover(move |s| s.bg(th.accent).text_color(th.foreground))
        .tooltip(move |window, cx| tooltip(name, window, cx))
        .child(Icon::new(glyph).with_size(th.rem(0.875)))
}

impl PlanCard {
    pub(super) fn markdown(&mut self, plan: &ProposedPlan, th: ThreadTheme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let version = plan.plan_id.clone();
        let duplicate = shown_as_answer(self.store.read(cx), plan);
        let short = preview(&plan.text);
        let foldable = duplicate || short.is_some();
        let expanded = self.expanded.as_ref() == Some(&version);
        if !expanded {
            self.expanded = None;
        }
        let folded = foldable && !expanded;
        let shown = if folded { short } else { Some(plan.text.clone()) };
        let task = self.task_id.clone();
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .w_full()
            .gap(px(6.0))
            .when_some(shown.filter(|_| !(duplicate && folded)), |d, text| {
                d.child(
                    div()
                        .id("plan-text")
                        .role(Role::Group)
                        .aria_label(text.clone())
                        .relative()
                        .min_w_0()
                        .w_full()
                        .when(folded, |d| d.max_h(th.rem(26.0)).overflow_hidden())
                        .child(ChatMarkdown::new("plan-markdown", text).task(Some(task)))
                        .when(folded, |d| {
                            d.child(div().absolute().bottom_0().left_0().right_0().h(th.rem(1.5)).bg(gpui_kit::linear_gradient(
                                180.0, gpui_kit::linear_color_stop(alpha(th.card, 0.0), 0.0), gpui_kit::linear_color_stop(th.card, 1.0),
                            )))
                        })
                        .test_support(),
                )
            })
            .when(foldable, |d| {
                let name = match (requires_plan_block(&plan.engine), expanded) {
                    (true, true) => tr("Collapse plan", "Replier le plan"),
                    (true, false) => tr("Expand plan", "Déplier le plan"),
                    (false, true) => tr("Collapse reply", "Replier la réponse"),
                    (false, false) => tr("Expand reply", "Déplier la réponse"),
                };
                d.child(div().flex().justify_center().child(
                    action("plan-toggle", name, false, false, th)
                        .aria_expanded(expanded)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.expanded = (!expanded).then(|| version.clone());
                            cx.notify();
                        })),
                ))
            })
    }

    pub(super) fn plan_actions(&self, plan: &ProposedPlan, th: ThreadTheme, cx: &mut Context<Self>) -> [Button; 2] {
        let source: SharedString = format!("{}\n", plan.text.trim_end()).into();
        let copy_text = source.clone();
        let (copy_id, save_id) = (plan.plan_id.clone(), plan.plan_id.clone());
        let copied = self.copied.as_ref() == Some(&copy_id) && self.copy.read(cx).copied();
        let copy = if copied {
            tr("Copied!", "Copié !")
        } else if requires_plan_block(&plan.engine) {
            tr("Copy plan", "Copier le plan")
        } else {
            tr("Copy reply", "Copier la réponse")
        };
        let saving = self.saving.is_some();
        let save = if saving { tr("Saving…", "Enregistrement…") } else { tr("Save as…", "Enregistrer sous…") };
        [
            icon("plan-copy", copy, if copied { Lucide::Check } else { Lucide::Copy }, th)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.copied = Some(copy_id.clone());
                    this.copy.update(cx, |state, cx| state.copy(&copy_text, cx));
                })),
            icon("plan-save", save, Lucide::Download, th)
                .disabled(saving)
                .when(saving, |b| b.opacity(0.5))
                .on_click(cx.listener(move |this, _, _, cx| this.save_markdown(save_id.clone(), source.clone(), cx))),
        ]
    }

    pub(super) fn save_notice(&self, plan: &ProposedPlan, th: ThreadTheme) -> Option<AnyElement> {
        let (_, result) = self.saved.as_ref().filter(|(id, _)| id == &plan.plan_id)?;
        let (message, color) = match result {
            Ok(()) if requires_plan_block(&plan.engine) => (tr("Plan saved.", "Plan enregistré.").to_owned(), th.muted_fg),
            Ok(()) => (tr("Reply saved.", "Réponse enregistrée.").to_owned(), th.muted_fg),
            Err(error) => (error.clone(), th.error_fg),
        };
        Some(label("plan-save-notice", message, color, |d| d).into_any_element())
    }

    fn save_markdown(&mut self, version: String, source: SharedString, cx: &mut Context<Self>) {
        if self.saving.is_some() {
            return;
        }
        self.saving = Some(version.clone());
        self.saved = None;
        let chosen = cx.prompt_for_new_path(&std::env::home_dir().unwrap_or_default(), Some("plan.md"));
        cx.spawn(async move |this, cx| {
            let result = match chosen.await {
                Ok(Ok(Some(path))) => {
                    let result = cx.background_executor().spawn(async move { save_new(&path, source.as_bytes()) }).await;
                    Some(result.map(|_| ()).map_err(|error| match error {
                        ExportError::Exists(_) => tr(
                            "This file already exists. Choose a different name.",
                            "Ce fichier existe déjà. Choisis un autre nom.",
                        ).to_string(),
                        other => other.to_string(),
                    }))
                }
                Ok(Err(_)) => Some(Err(tr(
                    "The save dialog is unavailable. Nothing was written.",
                    "La fenêtre d’enregistrement est indisponible. Rien n’a été écrit.",
                ).to_string())),
                Ok(Ok(None)) | Err(_) => None,
            };
            let visible = this.update(cx, |this, cx| {
                this.saving = None;
                this.saved = result.clone().map(|result| (version.clone(), result));
                cx.notify();
                this.store.read(cx).plan(&this.task_id).and_then(|slot| slot.reading.as_ref())
                    .and_then(|reading| reading.latest.as_ref()).is_some_and(|p| p.plan_id == version)
            }).unwrap_or(false);
            if !visible && let Some(Err(error)) = result {
                cx.update(|cx| toast(cx, error, Tone::Error, ToastOptions::default()));
            }
        }).detach();
        cx.notify();
    }
}
