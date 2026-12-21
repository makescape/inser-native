//! US31 · T157 : la comparaison des preuves d'un groupe, posée par-dessus les volets.
//!
//! Une colonne par variante, dans l'ordre choisi ([`rank`]) : base prouvée, modèle relevé (le
//! modèle demandé est dit à part), diff et sa version, résultat du test et son ancienneté,
//! durées et coût. Un contrôle relevé par l'hôte (`goal.checked`) est montré sur son propre
//! arbre, jamais comme à jour ; « non relevé » et « non exécuté » (ignoré) restent distincts. Chaque indication manquante a son propre libellé ; rien d'inconnu n'est
//! écrit 0 et aucun gagnant n'est désigné. « Ouvrir le diff » et « Ouvrir l'essai » montrent la
//! session dans le volet ; le résultat se déplie sur place. « Relire » ne fait que lire l'hôte.
//!
//! Ouverte depuis le comparateur (`quick_start::comparison`), pour le groupe courant ou rouvert.

use gpui_kit::base::{Button, TestSupportExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, div, px};
use inser_agents::new_session::comparison::{AttemptState, short_revision};
use inser_agents::review::actions::comparison_apply::ChoiceView;
use inser_agents_ui::review::review_actions::choice;
use inser_agents::review::missions::evidence::{Board, Column, SortKey, rank};
use inser_agents::review::missions::proofs::ComparisonProofs;
use inser_agents::review::panel::SessionPanel;
use inser_agents::store::AgentsStore;
use inser_agents::thread::changes::versions::{CheckStatus, CommandAgreement, HostCheck, HostVerdict};
use inser_agents::usage_summary::attempt::{cost_label, duration_label, totals_label};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::focus_ring_bordered;
use inser_ui::typography::{self, Typography as _};

fn button(id: impl Into<gpui_kit::ElementId>, label: SharedString, enabled: bool, selected: Option<bool>, cx: &App) -> Button {
    let t = *cx.tokens();
    Button::new(id)
        .accessibility_label(label.clone())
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
        // Le bouton centre son libellé dans une rangée flex : sans bloc rétrécissable, un libellé
        // plus large que la colonne (résultat ancien, révisions) débordait sur les colonnes voisines.
        .max_w_full()
        .child(div().min_w_0().text_center().line_height(gpui_kit::relative(1.3)).child(label))
}

fn line(id: impl Into<gpui_kit::ElementId>, text: String, color: gpui_kit::Rgba) -> AnyElement {
    div().id(id).test_support().role(gpui_kit::Role::Label).aria_label(text.clone()).text_color(color).child(text).into_any_element()
}

/// Montre la session d'un essai dans le volet ; `diff` : la revue ouverte sur l'onglet
/// Changements. Le tableau se ferme.
fn reveal(task: &str, diff: bool, cx: &mut App) {
    let store = AgentsStore::global(cx);
    store.update(cx, |s, cx| s.open_session(task, false, cx));
    if diff {
        // SP-A02 : la revue s'ouvre toujours, sur Changements ; la fiche aussi si sa colonne
        // tient encore à côté d'elle, sinon rien ne flotte.
        store.update(cx, |s, cx| s.show_changes(task, None, cx));
        SessionPanel::global(cx).update(cx, |p, cx| p.open_for(task, cx));
    }
    ComparisonProofs::global(cx).update(cx, |p, cx| p.show(None, cx));
}

/// Un contrôle relevé par l'hôte : sur son propre arbre, jamais dit à jour ni relié au diff.
fn host_label(h: &HostCheck) -> String {
    if h.verdict == HostVerdict::Skipped {
        return tr_format!("Test not run · {}", "Test non exécuté · {}", h.origin.label());
    }
    let tree = h.tree.as_deref().map(short_revision).unwrap_or_else(|| tr("not reported", "non relevé").into());
    let mut text = tr_format!(
        "Host check: {} · tree {}, not linked to the diff",
        "Contrôle de l’hôte : {} · arbre {}, non relié au diff",
        h.verdict.label(),
        tree
    );
    if h.followed_by.is_some() {
        text.push_str(tr(" · checkpoint saved since", " · checkpoint enregistré depuis"));
    }
    text
}

fn check_label(c: &Column) -> String {
    match (&c.check, &c.host_check) {
        (Some(run), _) => format!("{} · {}", run.outcome.label(), c.status.label()),
        (None, Some(h)) => host_label(h),
        (None, None) => tr("Test not reported", "Test non relevé").into(),
    }
}

/// Le détail d'un contrôle relevé : ses commandes expurgées, jamais leur sortie.
fn host_detail(h: &HostCheck) -> String {
    let mut parts = vec![h.verdict.label().to_string()];
    if let Some(tree) = &h.tree {
        parts.push(tr_format!("Tree {}", "Arbre {}", short_revision(tree)));
    }
    if let Some(goal) = &h.goal_id {
        parts.push(tr_format!("Goal {goal}", "Objectif {goal}"));
    }
    parts.push(h.origin.label().to_string());
    for r in &h.results {
        let command = r.command.clone().unwrap_or_else(|| tr("command not reported", "commande non relevée").into());
        let mut item = format!("{command} : {}", r.status.label());
        if let Some(code) = r.exit_code {
            item.push_str(&tr_format!(" · exit {code}", " · code {code}"));
        }
        item.push_str(&format!(" · {}", duration_label(r.duration_ms)));
        if r.masked {
            item.push_str(tr(" · values masked", " · valeurs masquées"));
        }
        parts.push(item);
    }
    if h.cut {
        parts.push(tr("Some results were cut in the journal", "Des résultats ont été coupés dans le journal").into());
    }
    parts.push(tr("Output not kept", "Sortie non conservée").into());
    parts.join(" · ")
}

fn model_label(c: &Column) -> String {
    match (&c.observed_model, &c.requested_model) {
        (Some(m), _) => tr_format!("Model used: {}", "Modèle utilisé : {}", m.id),
        (None, Some(req)) => tr_format!("Model used: not reported (requested {req})", "Modèle utilisé : non relevé (demandé : {req})"),
        (None, None) => tr("Model used: not reported (requested: default)", "Modèle utilisé : non relevé (demandé : par défaut)").into(),
    }
}

fn column(c: &Column, opened: bool, connected: bool, chosen: &Result<ChoiceView, String>, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let v = c.variant;
    let head = format!("{} · {}", c.label, c.state.label());
    let base = match &c.base_revision {
        Some(rev) => tr_format!("Base {}", "Base {}", short_revision(rev)),
        None => tr("Base not proven", "Base non prouvée").into(),
    };
    let (diff_label, diff_enabled) = match &c.diff {
        Some(d) => (
            tr_format!(
                "Open diff · {} {} +{} −{} · version {}",
                "Ouvrir le diff · {} {} +{} −{} · version {}",
                d.files,
                if d.files == 1 { tr("file", "fichier") } else { tr("files", "fichiers") },
                d.add,
                d.del,
                short_revision(d.version.key())
            ),
            connected,
        ),
        None => (tr("Diff not read", "Diff non lu").to_string(), false),
    };
    let durations = tr_format!(
        "Elapsed {} · Agent time {}",
        "Temps écoulé {} · Durée des agents {}",
        duration_label(c.durations.elapsed_ms),
        duration_label(c.durations.agent_ms)
    );
    let flags: Vec<&str> = c.flags.iter().map(|f| f.label()).collect();
    let earlier: Vec<String> = c
        .earlier
        .iter()
        .map(|e| {
            let kept = if e.evidence.is_some() { tr(" · proofs kept", " · preuves gardées") } else { "" };
            format!("{} {}{kept}", e.attempt_id.rsplit('-').next().unwrap_or(&e.attempt_id), e.state.label())
        })
        .collect();
    let task = c.task_id.clone();
    let attempt = c.attempt_id.clone();
    let has_check = c.check.is_some() || c.host_check.is_some();
    let host = c.host_check.as_ref().filter(|_| opened).map(host_detail);
    let result = c.check.as_ref().filter(|_| opened).map(|run| {
        let mut text = tr_format!(
            "Command: {} · Environment: {} · Version {} · {} · {}",
            "Commande : {} · Environnement : {} · Version {} · {} · {}",
            run.command,
            run.environment,
            short_revision(&run.ran_on),
            duration_label(run.duration_ms),
            run.origin.label()
        );
        if let Some(summary) = &run.summary {
            text.push_str(" · ");
            text.push_str(summary);
        }
        text
    });
    let warn = |status: &CheckStatus| !matches!(status, CheckStatus::Current);
    div()
        .id(("evidence-column", v))
        .test_support()
        .role(gpui_kit::Role::Group)
        .aria_label(head.clone())
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(200.0))
        .gap(px(4.0))
        .p(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(if c.comparable { t.accent_line } else { t.hairline })
        .child(div().id(("evidence-label", v)).test_support().role(gpui_kit::Role::Heading).aria_label(head.clone()).text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(head))
        // US32 : retenir cet essai comme favori n'applique rien.
        .child(choice::favorite_button(chosen, &c.attempt_id, c.state == AttemptState::Started && c.task_id.is_some(), v, cx))
        .child(line(("evidence-column-base", v), base, if c.base_revision.is_some() { t.fg_soft } else { t.diag_warning }))
        .child(line(("evidence-model", v), model_label(c), if c.observed_model.is_some() { t.fg_soft } else { t.fg_muted }))
        .child({
            let task = task.clone();
            button(("evidence-diff", v), diff_label.into(), diff_enabled, None, cx)
                .when(diff_enabled, |b| b.on_click(move |_, _, cx| if let Some(task) = &task { reveal(task, true, cx) }))
        })
        .child({
            let attempt = attempt.clone();
            let color = if warn(&c.status) { t.diag_warning } else { t.fg };
            button(("evidence-check", v), check_label(c).into(), has_check, None, cx)
                .text_color(color)
                .when(has_check, |b| {
                    b.on_click(move |_, _, cx| ComparisonProofs::global(cx).update(cx, |p, cx| p.toggle_result(&attempt, cx)))
                })
        })
        .children(result.map(|r| line(("evidence-result", v), r, t.fg_soft)))
        .children(host.map(|r| line(("evidence-host-result", v), r, t.fg_soft)))
        .child(line(("evidence-duration", v), durations, t.fg_soft))
        .child(line(("evidence-cost", v), cost_label(c.cost.as_ref()), if c.cost.is_some() { t.fg } else { t.diag_warning }))
        .when(!flags.is_empty(), |d| d.child(line(("evidence-flags", v), flags.join(" · "), t.diag_warning)))
        .when(!earlier.is_empty(), |d| {
            d.child(line(
                ("evidence-earlier", v),
                tr_format!("Earlier attempts: {}", "Tentatives précédentes : {}", earlier.join(", ")),
                t.fg_muted,
            ))
        })
        .when_some(c.reason.clone(), |d, r| d.child(line(("evidence-reason", v), r, t.fg_muted)))
        .child({
            let enabled = connected && task.is_some();
            button(("evidence-trial", v), tr("Open trial", "Ouvrir l’essai").into(), enabled, None, cx)
                .when(enabled, |b| b.on_click(move |_, _, cx| if let Some(task) = &task { reveal(task, false, cx) }))
        })
        .into_any_element()
}

fn header(board: &Board, cx: &App) -> Vec<AnyElement> {
    let t = *cx.tokens();
    let branch = board.branch.clone().unwrap_or_else(|| tr("detached HEAD", "HEAD détachée").into());
    let base = tr_format!(
        "Every column starts from {} ({}).",
        "Chaque colonne part de {} ({}).",
        short_revision(&board.base_revision),
        branch
    );
    let command = match &board.agreement {
        CommandAgreement::Same { command, environment } => {
            tr_format!("Same test everywhere: {command} · {environment}", "Même test partout : {command} · {environment}")
        }
        CommandAgreement::Different => tr(
            "Test commands differ: those results aren’t compared directly.",
            "Commandes de test différentes : ces résultats ne sont pas comparés directement.",
        )
        .into(),
        CommandAgreement::None => tr("No test result yet.", "Aucun résultat de test pour l’instant.").into(),
    };
    vec![line("evidence-base", base, t.fg), line("evidence-command", command, t.fg_soft)]
}

fn totals(board: &Board, cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let n = board.totals.attempts;
    let text = tr_format!(
        "{} · Longest elapsed {} · Agent time {} ({} of {n} attempts without a measure)",
        "{} · Plus long temps écoulé {} · Durée des agents {} ({} tentatives sur {n} sans mesure)",
        totals_label(&board.totals),
        duration_label(board.totals.longest_elapsed_ms),
        duration_label((board.totals.without_agent < n).then_some(board.totals.agent_ms)),
        board.totals.without_agent
    );
    line("evidence-totals", text, t.fg_soft)
}

/// Le tableau du groupe affiché, ou rien.
pub(crate) fn overlay(cx: &mut App) -> Option<AnyElement> {
    let proofs = ComparisonProofs::try_global(cx)?;
    let p = proofs.read(cx);
    let group_id = p.shown()?.to_string();
    let (sort, opened, reading, notice) = (p.sort(), p.opened().map(str::to_string), p.reading(&group_id), p.notice(&group_id).map(str::to_string));
    let t = *cx.tokens();
    let title: SharedString = tr("Compare evidence", "Comparer les preuves").into();
    let board = ComparisonProofs::board(&group_id, cx);
    let chosen = choice::view_of(&group_id, cx);
    let mut body: Vec<AnyElement> = Vec::new();
    match &board {
        Err(e) => body.push(line("evidence-unavailable", e.clone(), t.diag_warning)),
        Ok(board) => {
            body.extend(header(board, cx));
            let ranking = rank(board, sort);
            let mut sorts = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(div().text_color(t.fg_muted).child(tr("Sort (no automatic winner):", "Trier (aucun gagnant automatique) :")));
            for (i, key) in SortKey::ALL.into_iter().enumerate() {
                sorts = sorts.child(
                    button(("evidence-sort", i), key.label().into(), true, Some(key == sort), cx)
                        .on_click(move |_, _, cx| ComparisonProofs::global(cx).update(cx, |p, cx| p.set_sort(key, cx))),
                );
            }
            body.push(sorts.into_any_element());
            if let Some(note) = ranking.note.clone() {
                body.push(line("evidence-ranking", note, t.diag_warning));
            }
            let s = AgentsStore::global(cx);
            let s = s.read(cx);
            let columns: Vec<AnyElement> = ranking
                .order
                .iter()
                .filter_map(|i| board.columns.get(*i))
                .map(|c| {
                    let connected = c.task_id.as_deref().is_some_and(|t| s.session_connected(t));
                    column(c, opened.as_deref() == Some(c.attempt_id.as_str()), connected, &chosen, cx)
                })
                .collect();
            body.push(div().id("evidence-columns").flex().gap(px(8.0)).overflow_x_scroll().children(columns).into_any_element());
            body.push(totals(board, cx));
            body.push(choice::panel(&chosen, board, cx));
        }
    }
    if let Some(n) = notice {
        body.push(
            div().id("evidence-notice").test_support().role(gpui_kit::Role::Status).aria_label(n.clone()).text_color(t.diag_warning).child(n).into_any_element(),
        );
    }
    let refresh_label: SharedString = if reading { tr("Reading…", "Lecture…") } else { tr("Read again", "Relire") }.into();
    let id = group_id.clone();
    Some(
        div()
            .id("evidence-board")
            .test_support()
            .role(gpui_kit::Role::Group)
            .aria_label(title.clone())
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(12.0))
            .rounded(px(10.0))
            .border_1()
            .border_color(t.hairline)
            .bg(t.panel)
            .overflow_y_scroll()
            .text_role(typography::BODY, cx)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("evidence-title")
                            .test_support()
                            .role(gpui_kit::Role::Heading)
                            .aria_label(title.clone())
                            .flex_1()
                            .text_role(typography::ROW_TITLE, cx)
                            .text_color(t.fg)
                            .child(title),
                    )
                    .child(button("evidence-refresh", refresh_label, !reading, None, cx).when(!reading, |b| {
                        b.on_click(move |_, _, cx| {
                            ComparisonProofs::global(cx).update(cx, |p, cx| p.refresh(&id, cx).detach());
                        })
                    }))
                    .child(
                        button("evidence-close", tr("Close", "Fermer").into(), true, None, cx)
                            .on_click(|_, _, cx| ComparisonProofs::global(cx).update(cx, |p, cx| p.show(None, cx))),
                    ),
            )
            .children(body)
            .into_any_element(),
    )
}

#[cfg(test)]
#[path = "evidence_tests.rs"]
mod tests;
