//! La carte de confiance du projet (`thread/TrustDock.tsx`, AC-3.6), au-dessus du champ comme dans
//! Codescape (`thread/trust_dock.rs`) : la session attend là avant que son moteur ne démarre.
//! « Pas maintenant » d'abord (le choix sûr : la session continue sans ces déclarations), puis
//! « Faire confiance » (pour toutes les sessions du projet, tant que ses déclarations ne changent
//! pas). Tranchée par `harness_answer` ; la carte part au `cardClosed` du harness.

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_agents::derive::repo_name;
use inser_agents::harness::{AnswerDecision, Card, DeclarationKind, Scope};
use inser_agents::store::AgentsStore;
use inser_agents::thread::trust::{trust_groups, trust_request};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::appearance::{FONT_MONO, FONT_SANS};
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, leading, size};

use super::queue_tray::th_text_button;
use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};

/// L'icône d'une sorte de déclaration.
pub fn kind_icon(kind: DeclarationKind) -> Lucide {
    match kind {
        DeclarationKind::Mcp => Lucide::Plug,
        DeclarationKind::Skill => Lucide::BookOpen,
        DeclarationKind::Agent => Lucide::Bot,
        DeclarationKind::System => Lucide::Workflow,
    }
}

/// La phrase d'explication de la carte.
pub fn trust_text(summary: &str, changed: bool) -> String {
    tr_format!(
        "{}{summary}. With your permission, the harness will load these declarations for every session in this project until they change. The agent hasn’t started yet.",
        "{}{summary}. Le harness ne les charge qu'avec ton accord, pour toutes les sessions de ce projet, tant qu'elles ne changent pas. L'agent n'a pas encore démarré.",
        if changed { tr("These declarations have changed since your last decision. ", "Ses déclarations ont changé depuis ta dernière décision. ") } else { "" }
    )
}

/// La carte d'une demande `trust`. Réutilisable hors du fil (page Approbations).
#[derive(IntoElement)]
pub struct TrustDock {
    card: Card,
}

impl TrustDock {
    pub fn new(card: Card) -> Self {
        Self { card }
    }
}

impl RenderOnce for TrustDock {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let th = ThreadTheme::get(cx);
        let card = self.card;
        // Répondu : les boutons attendent la fermeture de la carte (une erreur les rend).
        let busy: Entity<bool> = window.use_keyed_state(ElementId::Name(format!("trust-busy-{}", card.id).into()), cx, |_, _| false);
        let is_busy = *busy.read(cx);
        let request = trust_request(&card.input);
        let decide = move |decision: AnswerDecision, card_id: String, busy: Entity<bool>| {
            move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                busy.update(cx, |b, cx| {
                    *b = true;
                    cx.notify();
                });
                let store = AgentsStore::global(cx);
                let task = store.update(cx, |s, cx| s.answer(&card_id, decision, Scope::Once, cx));
                let busy = busy.clone();
                cx.spawn(async move |cx| {
                    task.await;
                    busy.update(cx, |b, cx| {
                        *b = false;
                        cx.notify();
                    });
                })
                .detach();
            }
        };
        let fg80 = alpha(th.foreground, 0.8);
        let primary = th.primary;
        let primary_hover = alpha(th.primary, 0.9);
        div()
            .id(SharedString::from(format!("trust-{}", card.id)))
            .mb(px(8.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(th.border)
            .bg(th.card)
            .p(px(12.0))
            .text_size(th.text(size::XS))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_none().text_color(th.warning).child(Icon::new(Lucide::ShieldQuestionMark).with_size(th.rem(1.0))))
                    .child(
                        div()
                            .id("trust-title")
                            .role(gpui_kit::Role::Heading)
                            .aria_label(tr("Trust this project?", "Faire confiance à ce projet ?"))
                            .flex_none()
                            // Titre de la carte : 14 px semi-gras.
                            .th_role(typography::DIALOG_TITLE.size(size::BODY), &th)
                            .text_color(th.foreground)
                            .child(tr("Trust this project?", "Faire confiance à ce projet ?")),
                    )
                    .when_some(request.as_ref(), |d, r| {
                        let project: SharedString = r.project.clone().into();
                        d.child(
                            div()
                                .id("trust-project")
                                .role(gpui_kit::Role::Label)
                                .aria_label(project.clone())
                                .min_w_0()
                                .truncate()
                                .text_color(th.muted_fg)
                                .tooltip(move |w, cx| inser_ui::primitives::tooltip(project.clone(), w, cx))
                                .child(repo_name(&r.project)),
                        )
                    }),
            )
            .child({
                let text = trust_text(&card.summary, request.as_ref().is_some_and(|r| r.changed));
                div()
                    .id("trust-text")
                    .role(gpui_kit::Role::Label)
                    .aria_label(text.clone())
                    .line_height(gpui_kit::relative(leading::RELAXED))
                    .text_color(fg80)
                    .child(text)
            })
            .map(|d| match request.as_ref() {
                Some(r) => d.child(
                    div()
                        .id("trust-list")
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .max_h(px(240.0))
                        .overflow_y_scroll()
                        .rounded(px(8.0))
                        .bg(th.accent)
                        .px(px(12.0))
                        .py(px(8.0))
                        .children(trust_groups(r).into_iter().map(|group| {
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .th_role(typography::CAPTION, &th)
                                        .text_color(th.muted_fg)
                                        .child(Icon::new(kind_icon(group.kind)).with_size(th.rem(0.875)))
                                        .child(group.title),
                                )
                                .children(group.items.iter().map(|decl| {
                                    let fresh = r.fresh(decl);
                                    div()
                                        .flex()
                                        .flex_col()
                                        .min_w_0()
                                        .child(
                                            div()
                                                .flex()
                                                .min_w_0()
                                                .items_baseline()
                                                .gap(px(8.0))
                                                .child(div().font_weight(typography::rendered_weight(FONT_SANS, FontWeight::MEDIUM)).text_color(th.foreground).child(decl.name.clone()))
                                                .when(fresh, |d| {
                                                    d.child(div().th_role(typography::CAPTION, &th).text_color(th.warning_fg).child(tr("new or changed", "nouveau ou modifié")))
                                                })
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .th_role(typography::CAPTION.mono(), &th)
                                                        .text_color(th.muted_fg)
                                                        .child(decl.source.clone()),
                                                ),
                                        )
                                        .when(!decl.detail.is_empty(), |d| {
                                            d.child(
                                                div()
                                                    .truncate()
                                                    .text_color(fg80)
                                                    .when(decl.kind == DeclarationKind::Mcp, |d| d.font_family(FONT_MONO))
                                                    .child(decl.detail.clone()),
                                            )
                                        })
                                        .child(
                                            div()
                                                .truncate()
                                                .th_role(typography::MICRO.mono(), &th)
                                                .text_color(th.muted_fg)
                                                .child(format!("sha256 {}", decl.sha256)),
                                        )
                                }))
                        }))
                        .when(!r.skipped.is_empty(), |d| {
                            let list = r.skipped.iter().map(|s| format!("{} ({})", s.source, s.reason)).collect::<Vec<_>>().join(" · ");
                            d.child(div().th_role(typography::CAPTION, &th).text_color(th.muted_fg).child(tr_format!("Ignored, never loaded: {list}", "Ignorés, jamais chargés : {list}")))
                        }),
                ),
                None => {
                    let unreadable = tr("This request is unreadable. Select “Not now”.", "Contenu de la demande illisible : réponds « Pas maintenant ».");
                    d.child(div().id("trust-unreadable").role(gpui_kit::Role::Label).aria_label(unreadable).text_color(th.destructive).child(unreadable))
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        th_text_button("trust-deny", tr("Not now", "Pas maintenant"), true, &th)
                            .when(is_busy, |d| d.opacity(0.64))
                            .when(!is_busy, |d| d.on_click(decide(AnswerDecision::Deny, card.id.clone(), busy.clone()))),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id("trust-allow")
                            .role(gpui_kit::Role::Button)
                            .aria_label(tr("Trust", "Faire confiance"))
                            .flex()
                            .items_center()
                            .h(th.rem(1.5))
                            .px(px(7.0))
                            .rounded(px(8.0))
                            .th_role(typography::BUTTON_SM.weight(FontWeight::MEDIUM), &th)
                            .bg(primary)
                            .text_color(th.primary_fg)
                            .child(tr("Trust", "Faire confiance"))
                            .map(|d| {
                                if is_busy || request.is_none() {
                                    d.opacity(0.64)
                                } else {
                                    d.cursor_pointer()
                                        .hover(move |s| s.bg(primary_hover))
                                        .on_click(decide(AnswerDecision::Allow, card.id.clone(), busy.clone()))
                                }
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrase_de_la_carte() {
        let text = trust_text("3 déclarations", true);
        assert!(text.starts_with("These declarations have changed since your last decision. 3 déclarations."));
        assert!(trust_text("x", false).starts_with("x. With your permission"));
        assert_eq!(kind_icon(DeclarationKind::Mcp), Lucide::Plug);
    }
}
