//! Seul un geste explicite publie le chemin. Les notifications du harness
//! et les changements de dossiers ne touchent jamais au texte en cours.
use std::collections::HashMap;
use std::path::Path;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{EntityId, Focusable as _, Global, Role, WindowId};
use inser_agents::review::preview::settings::{PreviewSettings, Source};
use inser_agents_ui::widgets::settings_ui::section;
use inser_core::backend::preview::{UnavailableReason, launch::EngineSelection};

use super::*;
use crate::pages::providers::mono_field;

/// Une reconnexion remonte tout le panneau. Le texte en cours appartient à la
/// fenêtre et reste lié à la sélection qui était affichée au début de la saisie.
struct Draft {
    settings: EntityId,
    initial: Option<EngineSelection>,
    text: String,
}

#[derive(Default)]
struct Drafts(HashMap<WindowId, Draft>);
impl Global for Drafts {}

pub(super) struct PreviewField {
    settings: Entity<PreviewSettings>,
    input: Entity<InputState>,
    initial: Option<EngineSelection>,
    result: Option<(SharedString, Result<(), String>)>,
}

impl PreviewField {
    pub(super) fn new(settings: Entity<PreviewSettings>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        if !cx.has_global::<Drafts>() {
            cx.set_global(Drafts::default());
            cx.on_window_closed(|cx, id| {
                cx.global_mut::<Drafts>().0.remove(&id);
            }).detach();
        }
        let id = window.window_handle().window_id();
        let draft = cx.global::<Drafts>().0.get(&id).filter(|d| d.settings == settings.entity_id());
        let (initial, text) = match draft {
            Some(d) => (d.initial.clone(), Some(d.text.clone())),
            None => {
                let initial = settings.read(cx).selection().cloned();
                let text = initial.as_ref().map(|s| s.path().display().to_string());
                (initial, text)
            }
        };
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(tr("Absolute path", "Chemin absolu"));
            if let Some(text) = text {
                input.set_value(text, window, cx);
            }
            input
        });
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, w, cx| {
            match event {
                InputEvent::Change => {
                    let text = this.input.read(cx).value().to_string();
                    // Entrée peut émettre Change après PressEnter sans modifier le texte.
                    if this.result.as_ref().is_some_and(|(submitted, _)| submitted.as_str() != text) {
                        this.result = None;
                    }
                    let id = w.window_handle().window_id();
                    let drafts = &mut cx.global_mut::<Drafts>().0;
                    if this.initial.as_ref().and_then(|s| s.path().to_str()).unwrap_or_default() == text {
                        drafts.remove(&id);
                    } else {
                        drafts.insert(id, Draft { settings: this.settings.entity_id(), initial: this.initial.clone(), text });
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.apply(false, w, cx),
                _ => {}
            }
        }).detach();
        Self { settings, input, initial, result: None }
    }

    fn apply(&mut self, clear: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut value = self.input.read(cx).value();
        let path = (!clear).then(|| Path::new(value.as_str()));
        let id = window.window_handle().window_id();
        let result = if self.initial.as_ref() != self.settings.read(cx).selection() {
            // Le champ reste copiable. Rouvrir la page doit maintenant montrer le nouveau choix.
            cx.global_mut::<Drafts>().0.remove(&id);
            Err(tr(
                "The saved path changed. Reopen this page to review it.",
                "Le chemin enregistré a changé. Rouvre cette page pour le vérifier.",
            ).into())
        } else {
            self.settings.update(cx, |s, cx| s.save(path, cx))
        };
        if result.is_ok() {
            cx.global_mut::<Drafts>().0.remove(&id);
            self.initial = self.settings.read(cx).selection().cloned();
            if clear {
                value = SharedString::default();
                self.input.update(cx, |i, cx| i.set_value("", window, cx));
            }
        }
        self.result = Some((value, result));
        self.input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }
}

impl Render for PreviewField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let settings = self.settings.read(cx);
        let title = tr("Preview engine", "Moteur d’aperçu");
        let source = match settings.source() {
            Source::Profile => tr(
                "This profile applies to the next opening or engine restart. Open previews keep running.",
                "Ce profil s’applique à la prochaine ouverture ou relance du moteur. Les aperçus ouverts restent actifs.",
            ),
            Source::Command(_) => tr(
                "--preview-engine takes precedence, even if refused. Restart without it to use this profile.",
                "--preview-engine est prioritaire, même en cas de refus. Relance sans cette option pour utiliser ce profil.",
            ),
            Source::Fixture => tr("The test fixture overrides this profile.", "Le double du banc remplace le choix du profil."),
        };
        let status = match (&self.result, settings.status()) {
            (Some((_, Err(e))), _) => (e.clone(), true),
            (_, Err(UnavailableReason::NotProvided)) => (tr("No engine selected", "Aucun moteur sélectionné").into(), false),
            _ if settings.awaiting_profile() => (tr(
                "Saved. Connect the harness to verify the profile before using this engine.",
                "Enregistré. Connecte le harness pour vérifier le profil avant d’utiliser ce moteur.",
            ).into(), false),
            (_, Err(e)) => (e.text(), true),
            (Some((_, Ok(()))), _) => (tr("Profile saved", "Profil enregistré").into(), false),
            _ => (tr("Profile path", "Chemin du profil").into(), false),
        };
        let focused = self.input.focus_handle(cx).is_focused(window);
        let content = div()
            .min_w_0().flex().flex_col().gap(px(8.)).px(px(14.)).py(px(12.))
            .child(div().text_color(t.fg_muted).child(tr(
                "Install chrome-headless-shell separately, outside projects and session folders. Enter its absolute path.",
                "Installe chrome-headless-shell séparément, hors des projets et des dossiers de session. Saisis son chemin absolu.",
            )))
            .child(div().id("preview-engine-source").role(Role::Label).aria_label(source).test_support().child(source))
            .child(mono_field(&self.input, window, cx)
                .id("preview-engine-path").role(Role::Group).aria_label(title).test_support()
                .border_2().border_color(if focused { t.accent } else { t.fills().field }))
            .child(div().flex().flex_wrap().gap(px(6.))
                .child(Button::new("preview-engine-save").tone(Tone::Raised)
                    .label(tr("Save", "Enregistrer"))
                    .disabled(self.input.read(cx).value().is_empty())
                    .on_click(cx.listener(|this, _, w, cx| this.apply(false, w, cx))))
                .child(Button::new("preview-engine-clear")
                    .label(tr("Clear", "Effacer"))
                    .disabled(!settings.can_clear())
                    .on_click(cx.listener(|this, _, w, cx| this.apply(true, w, cx)))))
            .child(div().id("preview-engine-status").role(if status.1 { Role::Alert } else { Role::Status })
                .aria_label(status.0.clone()).test_support().text_color(if status.1 { t.diag_error } else { t.fg_muted }).child(status.0));
        section("preview-engine", title, None, false, group(vec![content.into_any_element()], cx), cx)
    }
}

#[cfg(all(test, target_os = "macos"))]
#[gpui_kit::test]
fn us79_moteur_saisie_refus_focus_et_effacement(cx: &mut gpui_kit::TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    use gpui_kit::test::TestWindowExt as _;
    let _store = crate::test_support::fresh(cx);
    let settings = cx.update(|cx| inser_agents::review::preview::settings::install(cx, Source::Profile, vec![]));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chrome-headless-shell");
    std::fs::write(&path, "inerte").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (page, cx) = cx.add_window_view(|w, cx| PreviewField::new(settings.clone(), w, cx));
    let input = page.read_with(cx, |p, _| p.input.clone());
    input.update_in(cx, |i, w, cx| i.set_value(path.display().to_string(), w, cx));
    assert!(settings.read_with(cx, |s, _| s.path().is_none()));
    page.update_in(cx, |p, w, cx| p.apply(false, w, cx));
    assert!(settings.read_with(cx, |s, _| s.path() == Some(path.as_path())));
    input.update_in(cx, |i, w, cx| i.set_value("relatif", w, cx));
    page.update_in(cx, |p, w, cx| p.apply(false, w, cx));
    cx.update(|w, cx| {
        w.render_frame(cx);
        assert!(input.focus_handle(cx).is_focused(w));
        assert_eq!(input.read(cx).value().as_str(), "relatif");
        assert!(w.find("preview-engine-status").label().unwrap().contains("absolute"));
        assert_eq!(settings.read(cx).path(), Some(path.as_path()));
    });
    page.update_in(cx, |p, w, cx| p.apply(true, w, cx));
    assert!(settings.read_with(cx, |s, _| s.path().is_none()));
    assert!(input.read_with(cx, |i, _| i.value().is_empty()));
}

#[cfg(all(test, target_os = "macos"))]
#[gpui_kit::test]
fn us79_moteur_entree(cx: &mut gpui_kit::TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    use gpui_kit::test::TestWindowExt as _;
    use inser_core::i18n::{Language, with_language};
    let _store = crate::test_support::fresh(cx);
    let dir = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let path = dir.path().join("chrome-headless-shell");
    let forbidden = project.path().join("chrome-headless-shell");
    let missing = dir.path().join("absent");
    for file in [&path, &forbidden] {
        std::fs::write(file, "inerte").unwrap();
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let settings = cx.update(|cx| inser_agents::review::preview::settings::install(cx, Source::Profile, vec![project.path().into()]));
    for lang in Language::ALL {
        with_language(lang, || {
            let (page, cx) = cx.add_window_view(|w, cx| PreviewField::new(settings.clone(), w, cx));
            let input = page.read_with(cx, |p, _| p.input.clone());
            let check = |cx: &mut gpui_kit::VisualTestContext, text: &str, role, label: &str| {
                cx.run_until_parked();
                cx.update(|w, cx| {
                    w.render_frame(cx);
                    assert!(input.focus_handle(cx).is_focused(w));
                    assert_eq!(input.read(cx).value().as_str(), text);
                    let status = w.find("preview-engine-status");
                    assert_eq!(status.label(), Some(label));
                    assert_eq!(status.role(), Some(role));
                    let draft = cx.global::<Drafts>().0.get(&w.window_handle().window_id());
                    let saved = settings.read(cx).path().and_then(Path::to_str).unwrap_or_default();
                    assert_eq!(draft.map(|d| d.text.as_str()), (text != saved).then_some(text));
                });
            };
            let submit = |cx: &mut gpui_kit::VisualTestContext, text: &str, role, label: &str| {
                cx.simulate_keystrokes("cmd-a");
                cx.update(|w, cx| w.input(text, cx));
                cx.run_until_parked();
                // Distribuer aussi la saisie associée à Entrée, que w.press omet.
                cx.simulate_keystrokes("enter");
                check(cx, text, role, label);
                assert!(settings.read_with(cx, |s, _| s.path() == Some(path.as_path())));
            };
            let saved = tr(
                "Saved. Connect the harness to verify the profile before using this engine.",
                "Enregistré. Connecte le harness pour vérifier le profil avant d’utiliser ce moteur.",
            );
            cx.update(|w, cx| w.click("preview-engine-path", cx));
            submit(cx, path.to_str().unwrap(), Role::Status, saved);
            submit(cx, "relatif", Role::Alert, tr(
                "The preview engine was refused: the path must be absolute",
                "Le moteur d’aperçu a été refusé : le chemin doit être absolu",
            ));
            cx.update(|w, cx| w.input("x", cx));
            check(cx, "relatifx", Role::Status, saved);
            submit(cx, missing.to_str().unwrap(), Role::Alert, tr(
                "The preview engine was refused: the file cannot be found",
                "Le moteur d’aperçu a été refusé : le fichier est introuvable",
            ));
            submit(cx, forbidden.to_str().unwrap(), Role::Alert, tr(
                "The preview engine was refused: the engine cannot come from a project or session folder",
                "Le moteur d’aperçu a été refusé : le moteur ne peut pas venir d’un dossier de projet ou de session",
            ));
            cx.update(|w, cx| w.click("preview-engine-clear", cx));
            check(cx, "", Role::Status, tr("No engine selected", "Aucun moteur sélectionné"));
            assert!(settings.read_with(cx, |s, _| s.path().is_none()));
        });
    }
}
