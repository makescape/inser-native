//! Barre d'état (shell/StatusBar.tsx) : serveur de langage du fichier actif, compteurs
//! d'erreurs et d'avertissements, message bref du LSP.

use gpui_kit::component::{Icon, Sizable};
use gpui_kit::{
    Anchor, AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, anchored, div, point, px,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt;
use inser_ui::typography::{self, Typography as _};
use inser_ui::actions::ShowProblems;
use inser_ui::primitives::{Lucide, floating};
use inser_ui::workspace::WorkspaceHandle;

use crate::{DismissServerError, RestartLanguageServer};
use crate::languages::{lsp_language, server_programs};
use crate::paths::root_of;
use crate::server_key::server_for;
use crate::state::{ServerStatus, counts_label};
use crate::store::LspStore;

/// Observe le LSP et le workspace : la vue se redessine quand l'un change.
fn observers<T: 'static>(cx: &mut Context<T>) -> Vec<Subscription> {
    let mut subscriptions = Vec::new();
    if let Some(store) = LspStore::global(cx) {
        subscriptions.push(cx.observe(&store, |_, _, cx| cx.notify()));
    }
    if cx.has_global::<WorkspaceHandle>() {
        subscriptions.push(cx.observe(&WorkspaceHandle::get(cx), |_, _, cx| cx.notify()));
    }
    subscriptions
}

fn tip(text: String) -> impl Fn(&mut Window, &mut App) -> gpui_kit::AnyView {
    let text = SharedString::from(text);
    move |window, cx| inser_ui::primitives::tooltip(text.clone(), window, cx)
}

/// Libellé et info-bulle d'un état de serveur (sauf « arrêté », qui est un bouton).
pub fn status_text(status: &ServerStatus, fallback: &str, machine: Option<&str>) -> (String, String) {
    match status {
        ServerStatus::Starting => (format!("{fallback}…"), tr("Starting language server", "Démarrage du serveur de langage").into()),
        ServerStatus::Ready { name } => (name.clone(), tr_format!("Active language server: {name}", "Serveur de langage actif : {name}")),
        ServerStatus::Restarting { name, message } => (
            tr_format!("{name} restarting…", "{name} : relance…"),
            tr_format!("{name} stopped and is restarting.\n{message}", "{name} s'est arrêté et redémarre.\n{message}"),
        ),
        ServerStatus::Missing { programs } => {
            let first = programs.first().map_or(fallback, String::as_str);
            let place = machine.map_or(tr("on this machine", "de cette machine").to_string(), |m| tr_format!("on {m}", "de {m}"));
            (
                tr_format!("{first} missing", "{first} absent"),
                tr_format!(
                    "No language server found in PATH {place}. Install {} for completions, diagnostics and navigation, then run “Restart language server”.",
                    "Serveur de langage introuvable dans le PATH {place}. Installez {} pour la complétion, \
                     les diagnostics et la navigation, puis « Redémarrer le serveur de langage ».",
                    if programs.is_empty() { first.to_string() } else { programs.join(tr(" or ", " ou ")) }
                ),
            )
        }
        ServerStatus::Failed { name, message } => (
            tr_format!("{name} stopped", "{name} arrêté"),
            tr_format!("{name} stopped:\n{message}\n\nClick to restart.", "{name} s'est arrêté :\n{message}\n\nCliquer pour redémarrer."),
        ),
    }
}

/// Serveur de langage du fichier actif (celui de sa racine) : discret, sauf absent ou arrêté.
pub struct LspStatus {
    _subscriptions: Vec<Subscription>,
}

impl LspStatus {
    pub fn new(_window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self { _subscriptions: observers(cx) })
    }
}

impl Render for LspStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let nothing = || div().into_any_element();
        let (Some(store), true) = (LspStore::global(cx), cx.has_global::<WorkspaceHandle>()) else {
            return nothing();
        };
        let ws = WorkspaceHandle::get(cx).read(cx);
        let Some(file) = ws.active_file.clone() else { return nothing() };
        let Some(language) = lsp_language(&file.path) else { return nothing() };
        let Some(home) = server_for(language.key, &file, &ws.folders) else { return nothing() };
        let Some(status) = store.read(cx).state.servers.get(&home.key).cloned() else { return nothing() };
        let remote = root_of(&file, &ws.folders).and_then(|f| f.remote.as_ref()).map(|r| r.alias.clone());
        let fallback = server_programs(language.key).first().map_or(language.key.to_string(), |p| p.to_string());
        let t = *cx.tokens();
        let (label, tooltip) = status_text(&status, &fallback, remote.as_deref());
        let base = div().id("lsp-status").flex().items_center().text_size(typography::scaled(typography::size::XS, cx)).text_color(t.fg_muted);
        // Nom : le libellé de l'état ; « arrêté » est un bouton (redémarrer), les autres états un texte.
        let base = base.aria_label(label.clone()).aria_description(tooltip.clone());
        let element: AnyElement = match status {
            ServerStatus::Missing { .. } => base.role(gpui_kit::Role::Label).text_color(t.fg_faint).child(label).tooltip(tip(tooltip)).into_any_element(),
            ServerStatus::Failed { .. } => base
                .role(gpui_kit::Role::Button)
                .h(px(20.0))
                .px(px(6.0))
                .mx(px(-6.0))
                .gap(px(4.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                .child(Icon::new(Lucide::CircleAlert).with_size(px(12.0)).text_color(t.danger))
                .child(label)
                .tooltip(tip(tooltip))
                .on_click(|_, window, cx| window.dispatch_action(Box::new(RestartLanguageServer), cx))
                .into_any_element(),
            _ => base.role(gpui_kit::Role::Label).child(label).tooltip(tip(tooltip)).into_any_element(),
        };
        element
    }
}

/// Erreurs et avertissements publiés ; ouvre « Problèmes ».
pub struct ProblemCounts {
    _subscriptions: Vec<Subscription>,
}

impl ProblemCounts {
    pub fn new(_window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self { _subscriptions: observers(cx) })
    }
}

impl Render for ProblemCounts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open = cx.has_global::<WorkspaceHandle>() && !WorkspaceHandle::get(cx).read(cx).folders.is_empty();
        let Some(store) = LspStore::global(cx).filter(|_| open) else { return div().into_any_element() };
        let (errors, warnings) = {
            let s = &store.read(cx).state;
            (s.errors, s.warnings)
        };
        let t = *cx.tokens();
        let label = counts_label(errors, warnings);
        let count = |icon: Lucide, n: usize, color| {
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(Icon::new(icon).with_size(px(12.0)).text_color(if n > 0 { color } else { t.fg_muted }))
                .child(SharedString::from(n.to_string()))
        };
        div()
            .id("lsp-problem-counts")
            // Deux chiffres sans texte : le nom est le libellé des compteurs (« 2 erreurs, 1 avertissement »).
            .role(gpui_kit::Role::Button)
            .aria_label(label.clone())
            .flex()
            .items_center()
            .h(px(20.0))
            .px(px(6.0))
            .mx(px(-6.0))
            .gap(px(8.0))
            .rounded(px(6.0))
            .text_size(typography::scaled(typography::size::XS, cx))
            .tabular_nums()
            .text_color(t.fg_muted)
            .cursor_pointer()
            .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
            .child(count(Lucide::CircleX, errors, t.diag_error))
            .child(count(Lucide::TriangleAlert, warnings, t.diag_warning))
            .tooltip(tip(inser_ui::keys::in_text(&tr_format!("{label} — Show problems (Ctrl+Shift+M)", "{label} — Afficher les problèmes (Ctrl+Maj+M)"))))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowProblems), cx))
            .into_any_element()
    }
}

/// Message bref du LSP (« Aucune définition trouvée »…), en `fg`.
pub struct LspNotice {
    _subscriptions: Vec<Subscription>,
}

impl LspNotice {
    pub fn new(_window: &mut Window, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| Self { _subscriptions: observers(cx) })
    }
}

impl Render for LspNotice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (notice, error) = LspStore::global(cx)
            .map(|s| {
                let state = &s.read(cx).state;
                (state.notice.clone(), state.error.clone())
            })
            .unwrap_or_default();
        let t = *cx.tokens();
        if let (None, Some(error)) = (&notice, error) {
            let close_tip = tr("Close", "Fermer");
            // Erreur d'un serveur : gardée jusqu'à ce qu'on la ferme.
            return div()
                .id("lsp-error")
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_size(typography::scaled(typography::size::XS, cx))
                .text_color(t.danger)
                .child(Icon::new(Lucide::CircleAlert).with_size(px(12.0)).flex_none())
                .child(
                    div()
                        .id("lsp-error-text")
                        .role(gpui_kit::Role::Label)
                        .aria_label(error.clone())
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(error.clone())),
                )
                .child(
                    div()
                        .id("lsp-error-close")
                        .role(gpui_kit::Role::Button)
                        .aria_label(close_tip)
                        .flex_none()
                        .size(px(16.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .text_color(t.fg_muted)
                        .hover(move |s| s.bg(t.chrome_hover).text_color(t.fg))
                        .child(Icon::new(Lucide::X).with_size(px(12.0)))
                        .tooltip(tip(close_tip.into()))
                        .on_click(|_, window, cx| window.dispatch_action(Box::new(DismissServerError), cx)),
                )
                .tooltip(tip(error))
                .into_any_element();
        }
        let Some(notice) = notice else { return div().into_any_element() };
        // À la largeur minimale, la position du curseur et le nom du serveur ne
        // laissent que quelques pixels. Garder la raison du refus lisible au-dessus.
        let notice = SharedString::from(notice);
        let body = floating(cx)
            .id("lsp-notice")
            .role(gpui_kit::Role::Label)
            .aria_label(notice.clone())
            .max_w(px(448.0))
            .max_h(px(144.0))
            .overflow_y_scroll()
            .px(px(12.0))
            .py(px(8.0))
            .text_size(typography::scaled(typography::size::XS, cx))
            .text_color(t.fg)
            .child(notice);
        div()
            .child(anchored().anchor(Anchor::BottomLeft).offset(point(px(0.0), px(-24.0))).snap_to_window_with_margin(px(12.0)).child(body))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libelles_des_etats() {
        use inser_core::i18n::{Language, with_language};
        assert_eq!(status_text(&ServerStatus::Starting, "rust-analyzer", None).0, "rust-analyzer…");
        assert_eq!(status_text(&ServerStatus::Ready { name: "gopls".into() }, "gopls", None).0, "gopls");
        let missing = ServerStatus::Missing { programs: vec!["pyright-langserver".into(), "pylsp".into()] };
        let (label, tip) = status_text(&missing, "pyright-langserver", Some("vps"));
        assert_eq!(label, "pyright-langserver missing");
        assert!(tip.contains("PATH on vps"));
        assert!(tip.contains("pyright-langserver or pylsp"));
        let no_candidates = ServerStatus::Missing { programs: vec![] };
        assert!(status_text(&no_candidates, "gopls", None).1.contains("Install gopls"));
        let failed = ServerStatus::Failed { name: "clangd".into(), message: "boom".into() };
        assert_eq!(status_text(&failed, "clangd", None).0, "clangd stopped");
        let restarting = ServerStatus::Restarting { name: "clangd".into(), message: "code 3".into() };
        assert_eq!(status_text(&restarting, "clangd", None).0, "clangd restarting…");
        assert!(status_text(&restarting, "clangd", None).1.ends_with("\ncode 3"));
        with_language(Language::French, || {
            let (label, tip) = status_text(&missing, "pyright-langserver", Some("vps"));
            assert_eq!(label, "pyright-langserver absent");
            assert!(tip.contains("PATH de vps"));
            assert!(tip.contains("pyright-langserver ou pylsp"));
            assert_eq!(status_text(&failed, "clangd", None).0, "clangd arrêté");
            assert_eq!(status_text(&restarting, "clangd", None).0, "clangd : relance…");
        });
    }

    #[test]
    fn onglets_et_raccourcis() {
        use crate::{ProblemsView, ReferencesView};
        use inser_core::i18n::{Language, with_language};
        assert_eq!(ProblemsView::tab_label(), "Problems");
        assert_eq!(ProblemsView::tab_tooltip(), "Problems (Ctrl+Shift+M)");
        assert_eq!(ReferencesView::tab_label(), "References");
        assert_eq!(ReferencesView::tab_tooltip(), "References (Shift+F12)");
        assert_eq!(ReferencesView::clear_label(), "Clear references");
        with_language(Language::French, || {
            assert_eq!(ProblemsView::tab_label(), "Problèmes");
            assert_eq!(ProblemsView::tab_tooltip(), "Problèmes (Ctrl+Maj+M)");
            assert_eq!(ReferencesView::tab_label(), "Références");
            assert_eq!(ReferencesView::tab_tooltip(), "Références (Maj+F12)");
            assert_eq!(ReferencesView::clear_label(), "Effacer les références");
        });
    }
}
