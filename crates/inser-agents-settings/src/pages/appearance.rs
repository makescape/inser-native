//! Page « Apparence » (`settings/AppearancePage.tsx`, lot 5, AC-5.4, d'après Codescape
//! `screens/appearance.rs`) : template du mode Agents, thème, couleur d'accent, taille du texte, densité des réglages.
//! La langue est commune aux deux modes. Les autres choix s'appliquent immédiatement.

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Background, Context, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, Rgba, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    div, linear_color_stop, linear_gradient, px, relative,
};
use inser_agents::settings::page_text::{RadioKey, radio_next};
use inser_agents_ui::widgets::settings_ui::{group, page_head, section};
use inser_core::i18n::{Language, tr};
use inser_core::tr_format;
use inser_ui::appearance::{Appearance, FONT_SIZE_DEFAULT, FONT_SIZE_MAX, FONT_SIZE_MIN};
use inser_ui::primitives::{Lucide, focus_ring, tooltip};
use inser_ui::tokens::{Accent, Density, ResolvedTheme, Template, ThemeChoice, Tokens};
use inser_ui::typography::{self, Typography as _, size};
use inser_ui::{InserTheme, TokensExt as _};

use crate::controls::{NumberChanged, NumberField, segmented, setting_row, setting_row_with_layout, stacked_controls};

/// Icône d'un thème.
fn theme_icon(theme: ThemeChoice) -> Lucide {
    match theme {
        ThemeChoice::Graphite => Lucide::Palette,
        ThemeChoice::Light => Lucide::Sun,
        ThemeChoice::Dark => Lucide::Moon,
        ThemeChoice::Bordeaux => Lucide::Wine,
        ThemeChoice::System => Lucide::Monitor,
    }
}

/// L'info-bulle d'une tuile de thème ; Système dit ce qu'il donne en ce moment.
pub fn theme_help(theme: ThemeChoice, system_light: bool) -> String {
    match theme {
        ThemeChoice::System => tr_format!(
            "{} (currently {})", "{} (en ce moment : {})", theme.help(),
            if system_light { ThemeChoice::Light.label() } else { ThemeChoice::Bordeaux.label() }
        ),
        t => t.help().to_string(),
    }
}

/// L'aide de la page : thème et accent du moment.
pub fn appearance_help(a: &Appearance) -> String {
    tr_format!(
        "{} theme · {} accent",
        "Thème {} · accent {}",
        a.theme.label(),
        a.accent.label().to_lowercase()
    )
}

/// La description de « Taille du texte ».
pub fn font_size_description() -> String {
    tr_format!(
        "{FONT_SIZE_MIN} to {FONT_SIZE_MAX} px, {FONT_SIZE_DEFAULT} by default. The editor and terminal have their own text sizes.",
        "{FONT_SIZE_MIN} à {FONT_SIZE_MAX} px, {FONT_SIZE_DEFAULT} par défaut, pour l'interface et le fil. L'éditeur et le terminal ont la leur."
    )
}

/// La taille du texte d'une saisie (arrondie, bornée).
pub fn font_size_of(value: f64) -> u8 {
    value.round().clamp(FONT_SIZE_MIN as f64, FONT_SIZE_MAX as f64) as u8
}

/// Le choix après une touche d'un groupe radio (flèches, Origine, Fin ; sans modificateur).
fn radio_step<T: Copy + PartialEq>(values: &[T], current: T, e: &KeyDownEvent) -> Option<T> {
    let m = &e.keystroke.modifiers;
    if m.alt || m.control || m.platform {
        return None;
    }
    let key = RadioKey::parse(&e.keystroke.key)?;
    let i = values.iter().position(|v| *v == current);
    radio_next(values.len(), i, key).and_then(|n| values.get(n).copied())
}

pub struct AppearancePage {
    templates: FocusHandle,
    themes: FocusHandle,
    accents: FocusHandle,
    font_size: Entity<NumberField>,
    _subscriptions: Vec<Subscription>,
}

impl AppearancePage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let size = InserTheme::get(cx).appearance.font_size as f64;
        let font_size = cx.new(|cx| {
            NumberField::new(size, FONT_SIZE_MIN as f64, FONT_SIZE_MAX as f64, 1.0, Some("px".into()), window, cx)
        });
        let subscriptions = vec![cx.subscribe(&font_size, |_, _, NumberChanged(v), cx| {
            let v = font_size_of(*v);
            inser_ui::appearance::set(cx, |a| a.font_size = v);
        })];
        Self { templates: cx.focus_handle().tab_stop(true), themes: cx.focus_handle().tab_stop(true), accents: cx.focus_handle().tab_stop(true), font_size, _subscriptions: subscriptions }
    }
}

/// Une fenêtre en miniature : châssis (barre latérale), panneau, deux lignes de texte, l'accent.
fn preview(template: Template, theme: ResolvedTheme, accent: Accent) -> Div {
    let p = Tokens::for_template(template, theme, accent);
    // Le châssis de Bordeaux est son dégradé lie-de-vin (100°), comme la vraie fenêtre.
    let chassis: Background = match p.chrome_fill {
        Some((from, to)) => linear_gradient(100.0, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0)),
        None => p.chrome.into(),
    };
    let bar = |width: f32, color: Rgba, opacity: f32| div().h(px(5.0)).w(relative(width)).rounded_full().bg(color).opacity(opacity);
    div()
        .flex()
        .h_full()
        .min_w_0()
        .flex_1()
        .gap(px(5.0))
        .p(px(5.0))
        .bg(chassis)
        .child(
            div()
                .flex()
                .flex_col()
                .w(relative(0.25))
                .gap(px(4.0))
                .pt(px(4.0))
                .child(bar(0.8, p.fg, 0.7))
                .child(div().h(px(9.0)).rounded(px(3.0)).bg(p.raised))
                .child(bar(0.6, p.fg_muted, 1.0)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_1()
                .gap(px(6.0))
                .rounded(px(5.0))
                .border_1()
                .border_color(p.hairline)
                .bg(p.panel)
                .p(px(6.0))
                .child(bar(0.55, p.fg, 0.85))
                .child(bar(0.8, p.fg_muted, 0.6))
                .child(div().mt_auto().child(bar(0.4, p.accent, 1.0))),
        )
}

/// La disposition d'un template en miniature, aux couleurs du thème et de l'accent choisis :
/// barre de titre sur toute la largeur et liste unie, ou en-tête dans le panneau et deux groupes.
fn template_preview(template: Template, theme: ResolvedTheme, accent: Accent) -> Div {
    let p = Tokens::for_template(template, theme, accent);
    let chassis: Background = match p.chrome_fill {
        Some((from, to)) => linear_gradient(100.0, linear_color_stop(from, 0.0), linear_color_stop(to, 1.0)),
        None => p.chrome.into(),
    };
    let line = |width: f32, color: Rgba, opacity: f32| div().flex_none().h(px(4.0)).w(relative(width)).rounded_full().bg(color).opacity(opacity);
    let lights = || div().flex().flex_none().gap(px(3.0)).children((0..3).map(|_| div().size(px(4.0)).rounded_full().bg(p.fg_faint)));
    let dot = |color: Rgba| div().flex_none().size(px(5.0)).rounded(px(1.5)).bg(color);
    let row = |width: f32| line(width, p.fg_muted, 0.8);
    let heading = || line(0.35, p.fg_faint, 0.7);
    let nav = div().flex().flex_col().flex_none().w(relative(0.27)).gap(px(6.0));
    let panel = div()
        .flex()
        .flex_col()
        .min_w_0()
        .flex_1()
        .rounded(px(5.0))
        .border_1()
        .border_color(p.hairline)
        .bg(p.thread)
        .px(px(7.0));
    let thread = |d: Div| {
        d.gap(px(6.0))
            .child(div().flex().justify_end().child(div().h(px(9.0)).w(relative(0.4)).rounded(px(3.0)).bg(p.panel_active)))
            .child(line(0.7, p.fg, 0.7))
            .child(line(0.5, p.fg_muted, 0.7))
            .child(div().mt_auto().mb(px(7.0)).h(px(13.0)).rounded(px(4.0)).border_1().border_color(p.hairline).bg(p.card))
    };
    let frame = div().flex().size_full().p(px(6.0)).gap(px(6.0)).bg(chassis);
    match template {
        Template::Classic => frame
            .flex_col()
            .child(div().flex().flex_none().items_center().justify_between().h(px(8.0)).child(lights()).child(div().flex().gap(px(3.0)).child(dot(p.fg_faint)).child(dot(p.fg_faint))))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(6.0))
                    .child(nav.child(div().h(px(10.0)).rounded(px(3.0)).bg(p.raised)).child(row(0.85)).child(row(0.65)).child(row(0.8)).child(row(0.55)))
                    .child(panel.child(div().flex().flex_none().items_center().h(px(15.0)).child(line(0.3, p.fg, 0.85))).map(thread)),
            ),
        Template::Studio => frame
            .child(
                nav.child(div().flex().flex_none().items_center().justify_between().h(px(8.0)).child(lights()).child(dot(p.fg_faint)))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(3.0))
                            .child(div().flex_1().h(px(10.0)).rounded(px(3.0)).border_1().border_color(p.hairline).bg(p.panel))
                            .child(div().flex_none().size(px(6.0)).rounded(px(2.0)).bg(p.fg_faint)),
                    )
                    .child(heading())
                    .child(line(0.85, p.diag_warning, 0.85))
                    .child(heading().mt(px(3.0)))
                    .child(row(0.8))
                    .child(row(0.6)),
            )
            .child(
                panel
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_between()
                            .h(px(15.0))
                            .child(line(0.3, p.fg, 0.85))
                            .child(div().flex().gap(px(3.0)).child(dot(p.accent)).child(dot(p.fg_faint)).child(dot(p.fg_faint))),
                    )
                    .map(thread),
            ),
    }
}

impl AppearancePage {
    fn template_tiles(&self, a: Appearance, system_light: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        div()
            .id("appearance-template-group")
            .role(gpui_kit::Role::RadioGroup)
            .aria_label("Template")
            .track_focus(&self.templates)
            .focus_visible(move |s| s.rounded(px(8.0)).shadow(vec![focus_ring(t.accent)]))
            .on_key_down(cx.listener(move |_, e: &KeyDownEvent, _, cx| {
                if let Some(next) = radio_step(&Template::ALL, a.template, e) {
                    cx.stop_propagation();
                    inser_ui::appearance::set(cx, |x| x.template = next);
                }
            }))
            .flex()
            .flex_wrap()
            // Les tuiles touchent le bord du groupe : 2 px de marge pour l'anneau intérieur, rendus
            // par une marge négative (le groupe garde sa place).
            .p(px(2.0))
            .m(px(-2.0))
            .gap(px(8.0))
            .children(Template::ALL.into_iter().map(|template| {
                let selected = template == a.template;
                div()
                    .id(SharedString::from(format!("appearance-template-{template:?}")))
                    .role(gpui_kit::Role::RadioButton)
                    .aria_label(template.label())
                    .aria_description(template.help())
                    .aria_toggled(if selected { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .flex()
                    .flex_col()
                    .flex_grow(1.0)
                    .flex_basis(px(190.0))
                    .min_w(px(190.0))
                    .gap(px(8.0))
                    .rounded(px(8.0))
                    .border_1()
                    .p(px(8.0))
                    .cursor_pointer()
                    .when(selected, |d| d.border_color(t.fg_faint).bg(t.raised).text_color(t.fg))
                    .when(!selected, |d| d.border_color(t.hairline).text_color(t.fg_soft).hover(move |s| s.bg(t.panel_hover).text_color(t.fg)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        w.focus(&this.templates, cx);
                        inser_ui::appearance::set(cx, |x| x.template = template);
                    }))
                    .child(
                        div()
                            .h(px(124.0))
                            .overflow_hidden()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(t.hairline)
                            .child(template_preview(template, a.theme.resolve(system_light), a.accent)),
                    )
                    .child(
                        div()
                            .px(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .text_role(typography::LABEL, cx)
                                    .child(div().min_w_0().flex_1().truncate().child(template.label()))
                                    .when(selected, |d| d.child(div().flex_none().child(Icon::new(Lucide::Check).with_size(px(13.0))))),
                            )
                            .child(div().mt(px(2.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(template.help())),
                    )
            }))
            .into_any_element()
    }

    fn theme_tiles(&self, a: Appearance, system_light: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        div()
            .id("appearance-theme-group")
            .role(gpui_kit::Role::RadioGroup)
            .aria_label(tr("Theme", "Thème"))
            .track_focus(&self.themes)
            .focus_visible(move |s| s.rounded(px(8.0)).shadow(vec![focus_ring(t.accent)]))
            .on_key_down(cx.listener(move |_, e: &KeyDownEvent, _, cx| {
                if let Some(next) = radio_step(&ThemeChoice::ALL, a.theme, e) {
                    cx.stop_propagation();
                    inser_ui::appearance::set(cx, |x| x.theme = next);
                }
            }))
            // `repeat(auto-fill, minmax(132px, 1fr))` : les tuiles passent à la ligne quand la place manque.
            .flex()
            .flex_wrap()
            // Les tuiles touchent le bord du groupe : 2 px de marge pour l'anneau intérieur, rendus
            // par une marge négative (le groupe garde sa place).
            .p(px(2.0))
            .m(px(-2.0))
            .gap(px(8.0))
            .children(ThemeChoice::ALL.into_iter().map(|theme| {
                let selected = theme == a.theme;
                let help: SharedString = theme_help(theme, system_light).into();
                let miniature = div().flex().h(px(58.0)).overflow_hidden().rounded(px(6.0)).border_1().border_color(t.hairline);
                let miniature = match theme {
                    ThemeChoice::System => miniature.child(preview(a.template, ResolvedTheme::Light, a.accent)).child(preview(a.template, ResolvedTheme::Bordeaux, a.accent)),
                    other => miniature.child(preview(a.template, other.resolve(system_light), a.accent)),
                };
                div()
                    .id(SharedString::from(format!("appearance-theme-{theme:?}")))
                    .role(gpui_kit::Role::RadioButton)
                    .aria_label(theme.label())
                    .aria_toggled(if selected { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .flex()
                    .flex_col()
                    .flex_grow(1.0)
                    .flex_basis(px(132.0))
                    .min_w(px(132.0))
                    .gap(px(8.0))
                    .rounded(px(8.0))
                    .border_1()
                    .p(px(8.0))
                    .cursor_pointer()
                    .when(selected, |d| d.border_color(t.fg_faint).bg(t.raised).text_color(t.fg))
                    .when(!selected, |d| d.border_color(t.hairline).text_color(t.fg_soft).hover(move |s| s.bg(t.panel_hover).text_color(t.fg)))
                    .tooltip(move |w, cx| tooltip(help.clone(), w, cx))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        w.focus(&this.themes, cx);
                        inser_ui::appearance::set(cx, |x| x.theme = theme);
                    }))
                    .child(miniature)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(2.0))
                            .text_role(typography::LABEL, cx)
                            .child(div().flex_none().text_color(t.fg_muted).child(Icon::new(theme_icon(theme)).with_size(px(14.0))))
                            .child(div().min_w_0().flex_1().truncate().child(theme.label()))
                            .when(selected, |d| d.child(div().flex_none().child(Icon::new(Lucide::Check).with_size(px(13.0))))),
                    )
            }))
            .into_any_element()
    }

    fn accent_choices(&self, a: Appearance, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        div()
            .id("appearance-accent-group")
            .role(gpui_kit::Role::RadioGroup)
            .aria_label(tr("Accent color", "Couleur d'accent"))
            .track_focus(&self.accents)
            .focus_visible(move |s| s.rounded(px(8.0)).shadow(vec![focus_ring(t.accent)]))
            .on_key_down(cx.listener(move |_, e: &KeyDownEvent, _, cx| {
                if let Some(next) = radio_step(&Accent::ALL, a.accent, e) {
                    cx.stop_propagation();
                    inser_ui::appearance::set(cx, |x| x.accent = next);
                }
            }))
            .flex()
            .flex_wrap()
            // Les tuiles touchent le bord du groupe : 2 px de marge pour l'anneau intérieur, rendus
            // par une marge négative (le groupe garde sa place).
            .p(px(2.0))
            .m(px(-2.0))
            .gap(px(4.0))
            .children(Accent::ALL.into_iter().map(|accent| {
                let selected = accent == a.accent;
                let swatch = div().size(px(28.0)).rounded_full().bg(accent.swatch());
                // Anneau `fg` décalé de 2 px sur le fond du groupe.
                let swatch = if selected {
                    div().p(px(2.0)).rounded_full().border_2().border_color(t.fg).child(swatch.size(px(24.0)))
                } else {
                    div().p(px(4.0)).child(swatch.size(px(24.0)))
                };
                div()
                    .id(SharedString::from(format!("appearance-accent-{accent:?}")))
                    .role(gpui_kit::Role::RadioButton)
                    .aria_label(accent.label())
                    .aria_toggled(if selected { gpui_kit::Toggled::True } else { gpui_kit::Toggled::False })
                    .flex()
                    .flex_col()
                    .items_center()
                    // Au moins 68 px, plus si le libellé grandit avec la taille du texte
                    // (« Émeraude » à 17 px frôlait « Sarcelle »).
                    .min_w(px(68.0))
                    .px(px(6.0))
                    .gap(px(6.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .cursor_pointer()
                    .text_color(if selected { t.fg } else { t.fg_muted })
                    .hover(move |s| s.bg(t.group_hover))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        w.focus(&this.accents, cx);
                        inser_ui::appearance::set(cx, |x| x.accent = accent);
                    }))
                    .child(swatch)
                    .child(div().text_size(typography::scaled(size::XS, cx)).child(accent.label()))
            }))
            .into_any_element()
    }
}

/// Ce que l'accent colore, avec l'accent du moment.
fn accent_sample(cx: &App) -> AnyElement {
    let t = *cx.tokens();
    let sample = || div().flex().items_center().gap(px(6.0)).text_role(typography::LABEL, cx).text_color(t.fg_soft);
    div()
        .mt(px(4.0))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(20.0))
        .gap_y(px(8.0))
        .border_t_1()
        .border_color(t.group_line)
        .px(px(4.0))
        .pt(px(12.0))
        .child(sample().child(div().flex().items_center().h(px(24.0)).rounded(px(6.0)).px(px(8.0)).border_2().border_color(t.accent).child(tr("Keyboard focus", "Focus clavier"))))
        .child(sample().child(
            div().rounded(px(4.0)).border_1().border_color(t.accent_line).px(px(5.0)).text_role(typography::CAPTION_SM, cx).text_color(t.accent).child(tr("active", "actif")),
        ))
        .child(sample().child(div().size(px(6.0)).rounded_full().bg(t.accent)).child(tr("Unread", "Non lue")))
        .child(sample().child(div().text_color(t.accent).child(tr("Settings", "Réglages"))))
        .child(sample().child(div().h(px(16.0)).w(px(2.0)).bg(t.accent)).child(tr("Caret", "Curseur")))
        .into_any_element()
}

impl Render for AppearancePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = InserTheme::get(cx);
        let a = theme.appearance;
        let system_light = theme.system_light;
        let language_help = theme.language_help();
        let stacked = stacked_controls(window.viewport_size().width, window.rem_size());
        let t = *cx.tokens();
        let d = Appearance::default();
        // Taille changée ailleurs (Rétablir) : le champ suit.
        self.font_size.update(cx, |f, cx| f.set_value(a.font_size as f64, window, cx));

        let templates = self.template_tiles(a, system_light, cx);
        let tiles = self.theme_tiles(a, system_light, cx);
        let accents = self.accent_choices(a, cx);
        let language_row = setting_row_with_layout(
            "appearance-language",
            tr("Language", "Langue"),
            language_help,
            a.language != d.language,
            Box::new(move |_, _, cx| inser_ui::appearance::set(cx, |x| x.language = d.language)),
            segmented(
                "appearance-language",
                &a.language,
                Language::ALL.map(|lang| (lang, lang.name().into())).to_vec(),
                |v, _, cx| inser_ui::appearance::set(cx, |x| x.language = v),
                cx,
            ),
            true,
            stacked,
            cx,
        );
        let size_row = setting_row(
            "appearance-font-size",
            tr("Text size", "Taille du texte"),
            font_size_description(),
            a.font_size != d.font_size,
            Box::new(move |_, _, cx| inser_ui::appearance::set(cx, |x| x.font_size = d.font_size)),
            self.font_size.clone(),
            false,
            cx,
        );
        let density_row = setting_row_with_layout(
            "appearance-density",
            tr("Settings density", "Densité des réglages"),
            tr("Adjust the spacing between settings.", "Ajuste l’espacement entre les réglages."),
            a.density != d.density,
            Box::new(move |_, _, cx| inser_ui::appearance::set(cx, |x| x.density = d.density)),
            segmented(
                "appearance-density",
                &a.density,
                Density::ALL.iter().map(|x| (*x, SharedString::from(x.label()))).collect(),
                |v, _, cx| inser_ui::appearance::set(cx, |x| x.density = v),
                cx,
            ),
            true,
            stacked,
            cx,
        );

        div()
            .child(page_head(tr("Appearance", "Apparence"), appearance_help(&a), None, cx))
            .child(group([div().px(px(16.0)).child(language_row).into_any_element()], cx))
            .child(section(
                "appearance-template",
                "Template",
                Some(div().child(tr("Changes the layout of Agents mode. Your sessions, drafts and other settings stay the same.", "Change la disposition du mode Agents. Tes sessions, tes brouillons et tes autres réglages ne bougent pas.")).into_any_element()),
                false,
                templates,
                cx,
            ))
            .child(section(
                "appearance-theme",
                tr("Theme", "Thème"),
                Some(div().child(tr("Light and Dark use neutral colors. Bordeaux adds a burgundy gradient.", "Clair et Sombre sont neutres. Bordeaux ajoute un dégradé lie-de-vin.")).into_any_element()),
                false,
                tiles,
                cx,
            ))
            .child(section(
                "appearance-accent",
                tr("Accent color", "Couleur d'accent"),
                Some(div().child(tr("Highlights the caret, focus, unread items and the active pane. All colors except Amber also tint Send.", "Colore le curseur, le focus, les éléments non lus et le volet actif. Sauf pour Ambre, colore aussi Envoyer.")).into_any_element()),
                false,
                div().rounded(px(12.0)).bg(t.group).p(px(12.0)).child(accents).child(accent_sample(cx)),
                cx,
            ))
            .child(section(
                "appearance-text",
                tr("Text and spacing", "Texte et espacement"),
                None,
                false,
                group([div().px(px(16.0)).child(size_row).child(density_row).into_any_element()], cx),
                cx,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::with_language;

    #[test]
    fn cinq_themes_et_huit_accents_dans_l_ordre() {
        let themes: Vec<_> = ThemeChoice::ALL.iter().map(|t| t.label()).collect();
        assert_eq!(themes, ["Graphite", "Light", "Dark", "Bordeaux", "System"]);
        let accents: Vec<_> = Accent::ALL.iter().map(|a| a.label()).collect();
        assert_eq!(accents, ["Amber", "Blue", "Indigo", "Violet", "Pink", "Teal", "Emerald", "Neutral"]);
        assert_eq!(Appearance::default().theme, ThemeChoice::Graphite);
    }

    #[test]
    fn deux_templates_classique_par_defaut() {
        assert_eq!(Template::ALL.map(|t| t.label()), ["Classic", "Studio"]);
        assert_eq!(Appearance::default().template, Template::Classic);
        with_language(Language::French, || {
            assert_eq!(Template::ALL.map(|t| t.label()), ["Classique", "Studio"]);
        });
        let next = radio_next(Template::ALL.len(), Some(0), RadioKey::Next).map(|i| Template::ALL[i]);
        assert_eq!(next, Some(Template::Studio));
    }

    #[test]
    fn clavier_des_groupes_radio() {
        // Comme le test DOM : → depuis Graphite choisit Clair, Fin Système, Origine Graphite, ← boucle.
        let all = ThemeChoice::ALL;
        let at = |key| radio_next(all.len(), all.iter().position(|t| *t == ThemeChoice::Graphite), key).map(|i| all[i]);
        assert_eq!(at(RadioKey::Next), Some(ThemeChoice::Light));
        assert_eq!(at(RadioKey::Last), Some(ThemeChoice::System));
        assert_eq!(at(RadioKey::First), Some(ThemeChoice::Graphite));
        assert_eq!(at(RadioKey::Previous), Some(ThemeChoice::System));
        // Accents : ↓ depuis Rose donne Sarcelle.
        let a = Accent::ALL;
        let next = radio_next(a.len(), a.iter().position(|x| *x == Accent::Pink), RadioKey::parse("down").unwrap_or(RadioKey::Next));
        assert_eq!(next.map(|i| a[i]), Some(Accent::Teal));
    }

    #[test]
    fn textes_et_bornes() {
        assert_eq!(
            appearance_help(&Appearance::default()),
            "Graphite theme · amber accent"
        );
        assert!(font_size_description().starts_with("12 to 17 px, 13 by default"));
        assert!(theme_help(ThemeChoice::System, true).ends_with("(currently Light)"));
        assert_eq!(Density::ALL.map(|d| d.label()), ["Compact", "Standard", "Comfortable"]);
        with_language(Language::French, || {
            assert_eq!(ThemeChoice::ALL.map(|t| t.label()), ["Graphite", "Clair", "Sombre", "Bordeaux", "Système"]);
            assert_eq!(Accent::ALL.map(|a| a.label()), ["Ambre", "Bleu", "Indigo", "Violet", "Rose", "Sarcelle", "Émeraude", "Neutre"]);
            assert!(appearance_help(&Appearance::default()).starts_with("Thème Graphite · accent ambre"));
            assert!(font_size_description().starts_with("12 à 17 px, 13 par défaut"));
            assert!(theme_help(ThemeChoice::System, true).ends_with("(en ce moment : Clair)"));
            assert!(theme_help(ThemeChoice::System, false).ends_with("(en ce moment : Bordeaux)"));
            assert_eq!(Density::ALL.map(|d| d.label()), ["Compacte", "Standard", "Aérée"]);
        });
        assert_eq!(font_size_of(13.6), 14);
        assert_eq!(font_size_of(40.0), 17);
        assert_eq!(font_size_of(2.0), 12);
        assert_eq!(Appearance::default().font_size, 13);
        assert_eq!(Density::Comfortable.scale(), 1.25);
    }
}
