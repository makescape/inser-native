//! Primitives du journal de travail et petits boutons du fil.
//!
//! Adapté du code source de T3 Code (MIT, © 2026 T3 Tools Inc.), projet non affilié.
//! Primitives de chat/WorkLog.tsx, chat/TimelineRowParts.tsx (heure au survol, reflet
//! d'activité), chat/TimelineToolActivityIcon.tsx (icônes des étapes), chat/MessageCopyButton.tsx
//! et ui/button.tsx (« th-btn » xs, ghost-muted, secondary, glass).
//!
//! Lignes du journal : une icône dans une case de 24 px, un libellé tronqué en
//! `secondary-label`, une heure qui n'apparaît qu'au survol de la ligne.

use std::time::Duration;

use gpui_kit::base::{SelectableText, TestSupportExt as _};
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, px,
};
use inser_agents::thread::rows::format_timestamp;
use inser_core::tr_format;
use inser_ui::primitives::{Lucide, tooltip};
use inser_ui::typography::{self, TextRole};

use crate::theme::{ThreadTheme, ThreadTypography as _, alpha};
use inser_ui::tokens::mix;
use crate::widgets::copy::use_copy;

/// Icône d'une étape (T3 : ToolActivityIconView).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkIcon {
    Terminal,
    Brain,
    Wrench,
    Hammer,
    SquarePen,
    Bot,
    CircleAlert,
    Zap,
    MessageCircle,
    CircleStop,
    Globe,
}

impl WorkIcon {
    pub fn lucide(self) -> Lucide {
        match self {
            WorkIcon::Terminal => Lucide::Terminal,
            WorkIcon::Brain => Lucide::Brain,
            WorkIcon::Wrench => Lucide::Wrench,
            WorkIcon::Hammer => Lucide::Hammer,
            WorkIcon::SquarePen => Lucide::SquarePen,
            WorkIcon::Bot => Lucide::Bot,
            WorkIcon::CircleAlert => Lucide::CircleAlert,
            WorkIcon::Zap => Lucide::Zap,
            WorkIcon::MessageCircle => Lucide::MessageCircle,
            WorkIcon::CircleStop => Lucide::CircleStop,
            WorkIcon::Globe => Lucide::Globe,
        }
    }
}

/// L'icône (16 px) dans sa teinte.
pub fn work_icon(icon: WorkIcon, color: gpui_kit::Rgba) -> AnyElement {
    div().flex_none().text_color(color).child(Icon::new(icon.lucide()).with_size(px(16.0))).into_any_element()
}

/// Même rythme que le fil pour les actions des outils.
pub const WORK_LINE_TEXT: TextRole = typography::CHAT_MESSAGE;

/// Groupe de survol d'une ligne (heure au survol).
pub const ROW_GROUP: &str = "th-row";

/// Une ligne du journal (`WorkLogLine`) : icône (case de 24 px), libellé, éléments de fin.
pub fn work_line(
    th: &ThreadTheme,
    icon: Option<AnyElement>,
    label: AnyElement,
    trailing: Vec<AnyElement>,
    wrap_label: bool,
) -> Div {
    div()
        .flex()
        .min_h(px(24.0))
        .min_w_0()
        .gap(px(6.0))
        .th_role(WORK_LINE_TEXT, th)
        .map(|d| if wrap_label { d.items_start() } else { d.items_center() })
        .child(
            div()
                .flex()
                .min_w_0()
                .flex_1()
                .map(|d| if wrap_label { d.items_start() } else { d.items_center() })
                .gap(px(6.0))
                .when_some(icon, |d, icon| {
                    d.child(div().w(px(24.0)).h(px(24.0)).flex_none().flex().items_center().justify_center().child(icon))
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_color(th.muted_fg)
                        .when(!wrap_label, |d| d.truncate())
                        .child(label),
                ),
        )
        .children(trailing)
}

/// Le cadre d'une ligne (`useRowClassName`) : 2 px de marge, rayon 6 px, groupe de survol.
pub fn row_frame(id: impl Into<ElementId>, grouped: bool) -> Stateful<Div> {
    div()
        .id(id)
        .group(ROW_GROUP)
        .relative()
        .w_full()
        .min_w_0()
        .rounded(px(6.0))
        .px(px(2.0))
        .when(!grouped, |d| d.py(px(2.0)))
}

/// Un bloc du journal et l'espace après lui (`WorkLogBlock`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockLayout {
    Standalone,
    GroupHeader,
    GroupContent,
}

pub fn work_block(layout: BlockLayout, child: impl IntoElement) -> Div {
    let pb = match layout {
        BlockLayout::Standalone => 8.0,
        BlockLayout::GroupHeader => 0.0,
        BlockLayout::GroupContent => 4.0,
    };
    div().pb(px(pb)).child(child)
}

/// Heure d'une ligne, montrée au survol de la ligne (T3 : TimelineRowTimestamp).
pub fn row_timestamp(th: &ThreadTheme, ts: i64, always: bool, group: &'static str) -> AnyElement {
    if ts <= 0 {
        return div().into_any_element();
    }
    let now = inser_agents::now_ms();
    let full: SharedString = full_date(ts).into();
    div()
        .id(ElementId::Name(format!("ts-{ts}").into()))
        .mr(px(4.0))
        .flex_none()
        // Méta du fil : légende 11 px, chiffres tabulaires.
        .th_role(typography::CAPTION.tabular(), th)
        .whitespace_nowrap()
        .text_color(th.muted_fg)
        .when(!always, |d| d.opacity(0.0).group_hover(group, |s| s.opacity(1.0)))
        .tooltip(move |w, cx| tooltip(full.clone(), w, cx))
        .child(format_timestamp(ts, now))
        .into_any_element()
}

/// Date et heure locales, dans le même ordre que le séparateur daté du fil.
pub fn full_date(ts: i64) -> String {
    use inser_agents::zone::{LocalZone, Zone as _};
    let zone = LocalZone;
    let offset = zone.offset_minutes(ts);
    let local = ts + offset as i64 * 60_000;
    let secs = local.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    tr_format!("{m:02}/{d:02}/{y} {:02}:{:02}:{:02}", "{d:02}/{m:02}/{y} {:02}:{:02}:{:02}", rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// Jours depuis 1970-01-01 → (année, mois, jour) (algorithme de H. Hinnant).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Variante d'un bouton du fil.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BtnKind {
    GhostMuted,
    Secondary,
    Glass,
}

/// Bouton « th-btn th-btn-xs » (24 px, petit bouton `typography::BUTTON_SM` : 12 / 16 px).
pub fn th_button(th: &ThreadTheme, id: impl Into<ElementId>, kind: BtnKind) -> Stateful<Div> {
    let th = *th;
    // Le nom accessible (`aria_label`) est posé par l'appelant, qui connaît le libellé.
    let d = div()
        .id(id)
        .role(gpui_kit::Role::Button)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .h(th.rem(1.5))
        .px(th.rem(0.5))
        .rounded(px(if th.studio { 6.0 } else { 8.0 }))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .th_role(typography::BUTTON_SM, &th)
        .whitespace_nowrap()
        .cursor_pointer();
    match kind {
        BtnKind::GhostMuted => d.text_color(th.muted_fg).hover(move |s| s.bg(th.accent).text_color(th.foreground)),
        BtnKind::Secondary => d.bg(th.secondary).text_color(th.foreground).hover(move |s| s.bg(alpha(th.secondary, 0.9))),
        BtnKind::Glass => d
            .rounded_full()
            .border_color(alpha(th.border, 0.6))
            .text_color(th.foreground)
            .bg(alpha(th.background, 0.8))
            .shadow_sm()
            .hover(move |s| s.border_color(th.border)),
    }
}

/// Bouton icône « th-btn-icon-xs » (24 px).
pub fn th_icon_button(
    th: &ThreadTheme,
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    th_button(th, id, BtnKind::GhostMuted)
        .aria_label(label.clone())
        .w(th.rem(1.5))
        .px_0()
        .child(Icon::new(icon).with_size(th.rem(0.75)))
        .tooltip(move |w, cx| tooltip(label.clone(), w, cx))
        .on_click(on_click)
}

/// Copier un message (T3 : MessageCopyButton, variante « ghost »).
pub fn copy_button(
    th: &ThreadTheme,
    id: impl Into<ElementId>,
    text: SharedString,
    label: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let id: ElementId = id.into();
    let copy = use_copy(ElementId::Name(format!("{id:?}-state").into()), window, cx);
    let copied = copy.read(cx).copied();
    let th2 = *th;
    th_button(th, id, BtnKind::GhostMuted)
        .aria_label(label)
        .w(th.rem(1.5))
        .px_0()
        .child(
            Icon::new(if copied { Lucide::Check } else { Lucide::Copy })
                .with_size(th.rem(0.75))
                .when(copied, |i| i.text_color(th2.primary)),
        )
        .tooltip(move |w, cx| tooltip(label, w, cx))
        .when(!copied, |d| d.on_click(move |_, _, cx| copy.update(cx, |c, cx| c.copy(&text, cx))))
        .test_support()
        .into_any_element()
}

/// Largeur du reflet de `th-live-tool-shine` (4,5 rem).
const SHINE_REM: f32 = 4.5;
/// Durée d'un passage du reflet, et ses pas (`2.2s steps(30)`).
const SHINE_MS: u64 = 2200;
const SHINE_STEPS: f32 = 30.0;

/// L'éclat (0 à 1) de chaque caractère sous le reflet `th-live-tool-shine` : un dégradé
/// transparent → texte → transparent de `band` px, dont le bord gauche va de `-band` à
/// `largeur` au fil de `progress` (0 à 1, en 30 pas). `advance` : la chasse d'un caractère.
pub fn shine_levels(chars: usize, progress: f32, advance: f32, band: f32) -> Vec<f32> {
    let width = chars as f32 * advance;
    let stepped = (progress * SHINE_STEPS).floor() / SHINE_STEPS;
    // `calc(100% + 4.5rem)` : en pourcentage, la place restante (largeur − bande), plus la bande.
    let left = -band + stepped * (width + band);
    let center = left + band / 2.0;
    (0..chars)
        .map(|i| {
            let x = (i as f32 + 0.5) * advance;
            (1.0 - (x - center).abs() / (band / 2.0)).max(0.0)
        })
        .collect()
}

/// Libellé d'une activité en cours : le reflet `th-live-tool-shine` de T3, une bande claire qui
/// balaie le texte gris en 2,2 s (la chasse des caractères est estimée : ~0,55 em).
pub fn live_label(id: impl Into<ElementId>, label: SharedString, th: &ThreadTheme) -> AnyElement {
    animated_label(id.into(), label, th, false)
}

fn animated_label(id: ElementId, label: SharedString, th: &ThreadTheme, selectable: bool) -> AnyElement {
    let th = *th;
    let text_id = ElementId::NamedChild(std::sync::Arc::new(id.clone()), "text".into());
    let advance = f32::from(th.role_size(WORK_LINE_TEXT)) * 0.55;
    let band = f32::from(th.rem(SHINE_REM));
    div()
        .min_w_0()
        .truncate()
        .text_color(th.muted_fg)
        .with_animation(id, Animation::new(Duration::from_millis(SHINE_MS)).repeat(), move |d, delta| {
            let chars: Vec<(usize, char)> = label.char_indices().collect();
            let levels = shine_levels(chars.len(), delta, advance, band);
            let highlights = chars.iter().zip(levels).filter(|(_, l)| *l > 0.0).map(|(&(at, c), level)| {
                let color = mix(th.foreground, level, th.muted_fg);
                (at..at + c.len_utf8(), gpui_kit::HighlightStyle { color: Some(color.into()), ..Default::default() })
            });
            if selectable {
                d.child(SelectableText::new(text_id.clone(), label.clone())
                    .highlights(highlights)
                    .selection_color(alpha(th.primary, 0.4).into()))
            } else {
                d.child(gpui_kit::StyledText::new(label.clone()).with_highlights(highlights))
            }
        })
        .into_any_element()
}

/// Activité en cours (`LiveActivityRow`) : icône et libellé animé.
pub fn live_activity_row(id: impl Into<ElementId>, th: &ThreadTheme, label: impl Into<SharedString>, icon: WorkIcon) -> AnyElement {
    live_activity_row_with_selection(id, th, label, icon, false)
}

pub(crate) fn live_activity_row_with_selection(
    id: impl Into<ElementId>, th: &ThreadTheme, label: impl Into<SharedString>, icon: WorkIcon, selectable: bool,
) -> AnyElement {
    let id: ElementId = id.into();
    let label: SharedString = label.into();
    div()
        .relative()
        .min_h(px(24.0))
        .max_w_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(6.0))
        .child(work_line(
            th,
            Some(work_icon(icon, th.muted_fg)),
            animated_label(ElementId::Name(format!("{id:?}-shine").into()), label, th, selectable),
            vec![],
            false,
        ))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Modifiers, MouseButton, TestAppContext, base::{TextSelection, TextSelectionLayer}, point};
    use inser_ui::tokens::{Accent, ResolvedTheme};

    struct Apercu;

    impl gpui_kit::Render for Apercu {
        fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            let th = ThreadTheme::resolve(ResolvedTheme::Graphite, Accent::Amber, &inser_ui::Tokens::graphite(), 1.0);
            div().w(px(250.0)).child(TextSelectionLayer)
                .child(super::super::rows_view::thinking_row(Some("Avant\n\nJe lis\nle guide"), &th))
        }
    }

    #[gpui_kit::test]
    fn reflexion_animee_selectionnable_sur_une_ligne(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Apercu);
        cx.update(|window, cx| { let _ = window.draw(cx); });
        cx.simulate_mouse_down(point(px(30.0), px(12.0)), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(point(px(230.0), px(12.0)), Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(point(px(230.0), px(12.0)), MouseButton::Left, Modifiers::default());
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            assert_eq!(TextSelection::selected_text(window, cx), "Je lis le guide");
        });
    }

    #[test]
    fn reflet_qui_balaie() {
        // Au départ, le reflet est à gauche du texte ; à mi-course, sur son milieu.
        assert!(shine_levels(10, 0.0, 8.0, 72.0).iter().all(|l| *l == 0.0));
        let mid = shine_levels(10, 0.5, 8.0, 72.0);
        assert!(mid[4] > 0.85 && mid[5] > 0.85 && mid[0] < mid[4]);
        assert!(shine_levels(10, 0.99, 8.0, 72.0).iter().all(|l| *l < 0.1));
    }

    #[test]
    fn calendrier() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_000), (2022, 1, 8));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
    }
}
