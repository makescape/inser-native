//! US32 · T161 : choisir, relire, puis appliquer localement le favori d'une comparaison.
//!
//! Trois étapes visibles et séparées : le favori (réversible, n'écrit rien), la revue figée
//! (copie, point de sauvegarde, base, projet cible, test) et l'application locale, seconde
//! décision. Un écart depuis la revue est montré et exige une nouvelle revue ; un hôte sans
//! garantie bloque avec sa raison et propose le diff ; une réponse perdue est confrontée au reçu
//! et aux fichiers avant tout nouvel essai. Les autres essais restent accessibles à tout moment.
//!
//! Rendu dans le tableau des preuves (`inser-agents-shell`, `session_panes/evidence.rs`) et
//! rappelé dans l'onglet Changements d'un essai ([`trial_line`]). Logique :
//! `inser_agents::review::actions::comparison_apply`.

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px};
use inser_agents::new_session::comparison::short_revision;
use inser_agents::review::actions::apply_host::ApplyGuarantee;
use inser_agents::review::actions::comparison_apply::{ChoiceView, ComparisonApply, NoticeTone, Step};
use inser_agents::review::missions::choice::ApplyState;
use inser_agents::review::missions::evidence::Board;
use inser_agents::review::missions::proofs::ComparisonProofs;
use inser_agents::review::panel::SessionPanel;
use inser_agents::review::tabs::{ReviewTab, ReviewTabs};
use inser_agents::store::AgentsStore;
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::focus_ring_bordered;
use inser_ui::typography::{self, Typography as _};

fn button(id: impl Into<gpui_kit::ElementId>, label: SharedString, enabled: bool, selected: Option<bool>, cx: &App) -> Button {
    let t = *cx.tokens();
    Button::new(id)
        .accessibility_label(label.clone())
        .disabled(!enabled)
        .when_some(selected, |b, s| b.aria_selected(s))
        .focus_visible(move |d| d.shadow(vec![focus_ring_bordered(t.accent)]))
        .rounded(px(6.0))
        .px(px(8.0))
        .py(px(3.0))
        .border_1()
        .border_color(if selected == Some(true) { t.accent } else { t.hairline })
        .text_color(t.fg)
        .when(!enabled, |d| d.opacity(0.5))
        .when(enabled, |d| d.cursor_pointer().hover(move |d| d.bg(t.chrome_hover)))
        .child(label)
}

fn line(id: impl Into<gpui_kit::ElementId>, text: String, color: gpui_kit::Rgba) -> AnyElement {
    div().id(id).test_support().role(gpui_kit::Role::Label).aria_label(text.clone()).text_color(color).child(text).into_any_element()
}

/// Montre la session d'un essai dans le volet ; `diff` : sur l'onglet Changements. Le tableau se ferme.
pub fn reveal(task: &str, diff: bool, cx: &mut App) {
    let store = AgentsStore::global(cx);
    store.update(cx, |s, cx| s.open_session(task, false, cx));
    if diff {
        ReviewTabs::global(cx).update(cx, |t, cx| t.show(task, ReviewTab::Changes, cx));
        // La fiche s'ouvre si sa colonne tient ; sinon rien ne flotte et l'onglet suffit.
        SessionPanel::global(cx).update(cx, |p, cx| p.open_for(task, cx));
    }
    ComparisonProofs::global(cx).update(cx, |p, cx| p.show(None, cx));
}

fn files_label(n: usize) -> String {
    if n == 1 { tr("1 file", "1 fichier").into() } else { tr_format!("{n} files", "{n} fichiers") }
}

/// Le choix d'un groupe, lu pour ce rendu (une lecture par tableau).
pub fn view_of(group_id: &str, cx: &mut App) -> Result<ChoiceView, String> {
    ComparisonApply::view(group_id, cx)
}

/// « Retenir comme favori » d'une colonne, et l'état d'application de son essai.
pub fn favorite_button(view: &Result<ChoiceView, String>, attempt_id: &str, started: bool, variant: usize, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let Ok(view) = view else {
        return button(("evidence-favorite", variant), tr("Choose as favorite", "Retenir comme favori").into(), false, None, cx).into_any_element();
    };
    let chosen = view.favorite.as_ref().is_some_and(|f| f.attempt_id == attempt_id);
    let enabled = started && !chosen && view.busy != Some(Step::Applying) && !view.in_flight;
    let label: SharedString = if chosen { tr("Favorite", "Favori") } else { tr("Choose as favorite", "Retenir comme favori") }.into();
    let (group, attempt, seen) = (view.group_id.clone(), attempt_id.to_string(), view.revision);
    let state = view.states.get(attempt_id).copied();
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(button(("evidence-favorite", variant), label, enabled, Some(chosen), cx).when(enabled, |b| {
            b.on_click(move |_, _, cx| {
                let _ = ComparisonApply::global(cx).update(cx, |a, cx| a.select(&group, &attempt, seen, cx));
            })
        }))
        .when_some(state, |d, s| {
            let color = match s {
                ApplyState::Applied => t.git_added,
                ApplyState::Uncertain | ApplyState::Sending => t.diag_warning,
                _ => t.fg_muted,
            };
            d.child(line(("evidence-applied", variant), s.label().to_string(), color))
        })
        .into_any_element()
}

fn check_text(current: bool, passed: Option<bool>) -> String {
    match (current, passed) {
        (true, Some(true)) => tr("Test: passed on this version", "Test : réussi sur cette version").into(),
        (true, Some(false)) => tr("Test: failed on this version. Review before applying.", "Test : échoué sur cette version. Relis avant d’appliquer.").into(),
        (false, Some(_)) => tr("Test: not on this version", "Test : pas sur cette version").into(),
        (_, None) => tr("Test: not reported for this version", "Test : non relevé pour cette version").into(),
    }
}

fn record_text(r: &inser_agents::review::missions::choice::ApplyRecord) -> String {
    let mut text = tr_format!("Last application: {} · {}", "Dernière application : {} · {}", r.label, r.state.label());
    if let Some(receipt) = &r.receipt {
        text.push_str(&tr_format!(" · {} written, receipt {}", " · {} écrit(s), reçu {}", files_label(receipt.files.len()), receipt.apply_id));
    }
    if let Some(reason) = r.reason.as_ref().filter(|_| r.state != ApplyState::Applied) {
        text.push_str(" · ");
        text.push_str(reason);
    }
    text
}

/// Le panneau du choix, sous les colonnes du tableau des preuves.
pub fn panel(view: &Result<ChoiceView, String>, board: &Board, cx: &mut App) -> AnyElement {
    let t = *cx.tokens();
    let title: SharedString = tr("Choose and apply", "Choisir et appliquer").into();
    let mut body: Vec<AnyElement> = vec![line(
        "choice-steps",
        tr(
            "1. Choose a favorite · 2. Review its diff · 3. Apply it locally, as a separate decision. Nothing is committed or pushed.",
            "1. Retenir un favori · 2. Relire son diff · 3. L’appliquer localement, par une décision distincte. Rien n’est commité ni poussé.",
        )
        .into(),
        t.fg_muted,
    )];
    let view = match view {
        Ok(v) => v,
        Err(e) => {
            body.push(line("choice-unavailable", e.clone(), t.diag_warning));
            return frame(title, body, cx);
        }
    };
    let group = view.group_id.clone();
    // Une application restée sans résultat est confrontée une fois à l'ouverture.
    if view.open.is_some() && !view.in_flight && view.busy.is_none() {
        let g = group.clone();
        ComparisonApply::global(cx).update(cx, |a, cx| a.ensure_checked(&g, cx));
    }
    let favorite = view.favorite.clone();
    let favorite_task = favorite.as_ref().map(|f| f.task_id.clone());
    body.push(line(
        "choice-favorite",
        match &favorite {
            Some(f) => tr_format!(
                "Favorite: {}. Choosing doesn’t change the project.",
                "Favori : {}. Ce choix ne modifie pas le projet.",
                f.label
            ),
            None => tr("No favorite yet. Choosing doesn’t change the project.", "Aucun favori pour l’instant. Ce choix ne modifie pas le projet.").into(),
        },
        t.fg,
    ));
    let busy = view.busy;
    let blocked_by_open = view.open.is_some();
    let mut actions = div().flex().flex_wrap().items_center().gap(px(6.0));
    if let Some(f) = &favorite {
        let reviewing = busy == Some(Step::Previewing);
        let enabled = busy.is_none() && !blocked_by_open;
        let label: SharedString = if reviewing {
            tr("Reading…", "Lecture…").into()
        } else {
            tr_format!("Review {}’s diff", "Relire le diff de {}", f.label).into()
        };
        let g = group.clone();
        actions = actions.child(button("choice-review", label, enabled, None, cx).when(enabled, |b| {
            b.on_click(move |_, _, cx| ComparisonApply::global(cx).update(cx, |a, cx| a.preview(&g, cx).detach()))
        }));
        let task = f.task_id.clone();
        actions = actions.child(
            button("choice-open-diff", tr_format!("Open {}’s diff", "Ouvrir le diff de {}", f.label).into(), true, None, cx)
                .on_click(move |_, _, cx| reveal(&task, true, cx)),
        );
        let (g, seen) = (group.clone(), view.revision);
        let enabled = busy.is_none() && !view.in_flight;
        actions = actions.child(button("choice-clear", tr("Clear favorite", "Retirer le favori").into(), enabled, None, cx).when(enabled, |b| {
            b.on_click(move |_, _, cx| {
                let _ = ComparisonApply::global(cx).update(cx, |a, cx| a.clear(&g, seen, cx));
            })
        }));
    }
    body.push(actions.into_any_element());

    if let ApplyGuarantee::Absent(why) = &view.guarantee {
        body.push(line("choice-guarantee", why.clone(), t.diag_warning));
    }

    if let Some(p) = &view.preview {
        let others: Vec<String> = board.columns.iter().filter(|c| c.attempt_id != p.attempt_id).map(|c| c.label.clone()).collect();
        let target = &p.target;
        let mut files = p.files.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
        if p.files.len() > 8 || p.files_cut {
            files.push_str(" …");
        }
        let section = div()
            .id("choice-preview")
            .test_support()
            .role(gpui_kit::Role::Group)
            .aria_label(SharedString::from(tr("Frozen review", "Revue figée")))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .p(px(6.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(t.hairline)
            .child(line(
                "choice-preview-title",
                tr_format!("Frozen review of {}", "Revue figée de {}", p.label),
                t.fg,
            ))
            .child(line("choice-preview-copy", tr_format!("Copy: {}", "Copie : {}", p.copy_root), t.fg_soft))
            .child(line(
                "choice-preview-checkpoint",
                tr_format!(
                    "Checkpoint {} · base {}",
                    "Checkpoint {} · base {}",
                    short_revision(&p.diff_version),
                    short_revision(&p.base_revision)
                ),
                t.fg_soft,
            ))
            .child(line(
                "choice-preview-target",
                tr_format!(
                    "Target project: {} at {} · {} uncommitted",
                    "Projet cible : {} à {} · {} non commité(s)",
                    target.repo,
                    target.revision.as_deref().map(short_revision).unwrap_or_else(|| tr("unknown", "inconnue").into()),
                    files_label(target.dirty.len())
                ),
                t.fg_soft,
            ))
            .child(line(
                "choice-preview-files",
                tr_format!("{} +{} −{}: {}", "{} +{} −{} : {}", files_label(p.files.len()), p.add, p.del, files),
                t.fg_soft,
            ))
            .child(line(
                "choice-preview-check",
                check_text(p.check_current, p.check_passed),
                if p.check_current && p.check_passed == Some(true) { t.fg_soft } else { t.diag_warning },
            ))
            .child(line(
                "choice-preview-others",
                tr_format!(
                    "The other trials stay intact and available: {}.",
                    "Les autres essais restent intacts et disponibles : {}.",
                    others.join(", ")
                ),
                t.fg_muted,
            ))
            .children(view.incompatible.iter().enumerate().map(|(i, text)| line(("choice-incompatible", i), text.clone(), t.diag_warning)));
        body.push(section.into_any_element());

        let applying = matches!(busy, Some(Step::Confirming | Step::Applying));
        let ready = busy.is_none()
            && !blocked_by_open
            && view.incompatible.is_empty()
            && view.guarantee == ApplyGuarantee::Conditional;
        let label: SharedString = if applying {
            tr("Applying…", "Application…").into()
        } else {
            tr_format!("Apply {} locally", "Appliquer {} localement", p.label).into()
        };
        let (g, preview_id) = (group.clone(), p.preview_id.clone());
        let mut confirm_row = div().flex().items_center().gap(px(6.0)).child(button("choice-confirm", label, ready, None, cx).when(ready, |b| {
            b.on_click(move |_, _, cx| ComparisonApply::global(cx).update(cx, |a, cx| a.confirm(&g, &preview_id, cx).detach()))
        }));
        if matches!(busy, Some(Step::Previewing | Step::Confirming)) {
            let g = group.clone();
            confirm_row = confirm_row.child(
                button("choice-cancel", tr("Cancel", "Annuler").into(), true, None, cx)
                    .on_click(move |_, _, cx| {
                        ComparisonApply::global(cx).update(cx, |a, cx| a.cancel(&g, cx));
                    }),
            );
        }
        body.push(confirm_row.into_any_element());
    }

    if !view.drifts.is_empty() {
        body.push(line(
            "choice-drifts",
            tr_format!(
                "Changes since your review: {} Review again before applying.",
                "Changements depuis ta revue : {} Relis à nouveau avant d’appliquer.",
                view.drifts.join(" ")
            ),
            t.diag_warning,
        ));
    }

    if let Some(open) = &view.open {
        let text = if view.in_flight {
            tr_format!("Applying {}: waiting for the host’s answer.", "Application de {} : réponse de l’hôte attendue.", open.label)
        } else {
            tr_format!(
                "The application of {} has no confirmed result. The files and the receipt are compared before anything else; nothing will be sent again and no trial is cleaned up.",
                "L’application de {} n’a pas de résultat confirmé. Les fichiers et le reçu sont confrontés avant toute autre action ; rien ne sera renvoyé et aucun essai n’est nettoyé.",
                open.label
            )
        };
        body.push(line("choice-uncertain", text, t.diag_warning));
        if !view.in_flight {
            let checking = busy == Some(Step::Reconciling);
            let label: SharedString = if checking { tr("Checking…", "Vérification…") } else { tr("Check files and receipt", "Vérifier fichiers et reçu") }.into();
            let g = group.clone();
            let task = open.task_id.clone();
            body.push(
                div()
                    .flex()
                    .gap(px(6.0))
                    .child(button("choice-reconcile", label, !checking, None, cx).when(!checking, |b| {
                        b.on_click(move |_, _, cx| ComparisonApply::global(cx).update(cx, |a, cx| a.reconcile(&g, cx).detach()))
                    }))
                    .child(
                        button("choice-recovery-diff", tr("Open the trial’s diff", "Ouvrir le diff de l’essai").into(), true, None, cx)
                            .on_click(move |_, _, cx| reveal(&task, true, cx)),
                    )
                    .into_any_element(),
            );
        }
    } else if let Some(last) = &view.last {
        let color = match last.state {
            ApplyState::Applied => t.git_added,
            ApplyState::Refused => t.diag_warning,
            _ => t.fg_soft,
        };
        body.push(line("choice-receipt", record_text(last), color));
    }

    if let Some(n) = &view.notice {
        let color = match n.tone {
            NoticeTone::Info => t.fg_soft,
            NoticeTone::Success => t.git_added,
            NoticeTone::Warning => t.diag_warning,
        };
        body.push(
            div()
                .id("choice-notice")
                .test_support()
                .role(gpui_kit::Role::Status)
                .aria_label(n.text.clone())
                .text_color(color)
                .child(n.text.clone())
                .into_any_element(),
        );
    }

    // Les autres solutions restent accessibles après un succès comme après un refus.
    let others: Vec<AnyElement> = board
        .columns
        .iter()
        .filter(|c| favorite_task.is_none() || c.task_id != favorite_task)
        .filter_map(|c| {
            let task = c.task_id.clone()?;
            Some(
                button(("choice-other", c.variant), tr_format!("Open {}", "Ouvrir {}", c.label).into(), true, None, cx)
                    .on_click(move |_, _, cx| reveal(&task, false, cx))
                    .into_any_element(),
            )
        })
        .collect();
    if !others.is_empty() {
        body.push(
            div()
                .id("choice-others")
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(div().text_color(t.fg_muted).child(tr("Other solutions:", "Autres solutions :")))
                .children(others)
                .into_any_element(),
        );
    }
    frame(title, body, cx)
}

fn frame(title: SharedString, body: Vec<AnyElement>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    div()
        .id("choice-panel")
        .test_support()
        .role(gpui_kit::Role::Group)
        .aria_label(title.clone())
        .flex()
        .flex_col()
        .gap(px(6.0))
        .p(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(t.hairline)
        .child(
            div()
                .id("choice-title")
                .test_support()
                .role(gpui_kit::Role::Heading)
                .aria_label(title.clone())
                .text_role(typography::ROW_TITLE, cx)
                .text_color(t.fg)
                .child(title),
        )
        .children(body)
        .into_any_element()
}

/// Dans l'onglet Changements d'un essai comparé : son statut et l'accès à la comparaison.
pub fn trial_line(group_id: &str, attempt_id: &str, cx: &mut App) -> AnyElement {
    let t = *cx.tokens();
    let view = view_of(group_id, cx).ok();
    let favorite = view.as_ref().and_then(|v| v.favorite.as_ref()).is_some_and(|f| f.attempt_id == attempt_id);
    let state = view.as_ref().and_then(|v| v.states.get(attempt_id).copied());
    let mut text: String = if favorite {
        tr("Trial of a comparison · favorite", "Essai d’une comparaison · favori").into()
    } else {
        tr("Trial of a comparison · not the favorite", "Essai d’une comparaison · pas le favori").into()
    };
    if let Some(s) = state {
        text.push_str(" · ");
        text.push_str(s.label());
    }
    text.push_str(tr(
        ". Choose, review and apply it from the comparison.",
        ". Retiens-le, relis-le et applique-le depuis la comparaison.",
    ));
    let group = group_id.to_string();
    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(div().id("review-comparison").test_support().role(gpui_kit::Role::Label).aria_label(text.clone()).min_w_0().flex_1().text_color(t.fg_muted).child(text))
        .child(button("review-comparison-open", tr("Open the comparison", "Ouvrir la comparaison").into(), true, None, cx).on_click(move |_, _, cx| {
            ComparisonProofs::global(cx).update(cx, |p, cx| p.show(Some(group.clone()), cx));
        }))
        .into_any_element()
}
