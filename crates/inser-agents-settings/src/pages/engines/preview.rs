//! Seul un geste explicite publie le chemin. Les notifications du harness
//! et les changements de dossiers ne touchent jamais au texte en cours.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{EntityId, Focusable as _, Global, Role, WindowId};
use inser_agents::review::preview::agent::AgentBrowser;
use inser_agents::review::preview::settings::{PreviewSettings, Source};
use inser_agents_ui::widgets::settings_ui::{section, toggle_named};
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

/// La navigation et le panneau sont des vues sœurs. Après le changement de
/// rubrique, seule la fenêtre qui a demandé ce profil reçoit le focus.
#[derive(Clone, PartialEq, Eq)]
struct FocusPath {
    window: WindowId,
    store: EntityId,
    epoch: u64,
    profile: String,
}
impl gpui_kit::EventEmitter<FocusPath> for PreviewSettings {}

fn target(window: &Window, cx: &gpui_kit::App) -> Option<FocusPath> {
    let store = AgentsStore::try_global(cx)?;
    let s = store.read(cx);
    (s.view == inser_agents::store::View::Settings
        && s.settings_page == SettingsPage::Named(inser_agents::settings::pages::NamedPage::Engines))
        .then(|| FocusPath {
            window: window.window_handle().window_id(),
            store: store.entity_id(),
            epoch: s.epoch,
            profile: s.draft_profile(),
        })
}

pub(crate) fn focus_preview_path(window: &mut Window, cx: &mut gpui_kit::App) {
    let (Some(settings), Some(request)) = (PreviewSettings::get(cx), target(window, cx)) else { return };
    // Laisser le panneau monter son champ si la navigation a changé de page.
    window.defer(cx, move |_, cx| {
        settings.update(cx, |_, cx| cx.emit(request));
    });
}

fn selected_file(paths: &[PathBuf]) -> Option<&str> {
    let [path] = paths else { return None };
    path.to_str().filter(|s| path.is_absolute() && !s.chars().any(char::is_control))
}

/// DEV-INS-307 : « Laisser l'agent piloter un navigateur », éteint au départ.
fn agent_row(cx: &mut gpui_kit::App) -> Option<AnyElement> {
    let browser = AgentBrowser::get(cx)?;
    let t = *cx.tokens();
    let on = browser.read(cx).enabled();
    let name = tr("Let the agent drive a browser", "Laisser l’agent piloter un navigateur");
    let service = AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).service_link.is_some());
    let taken = cx.try_global::<inser_ui::core::CoreHandle>().is_some_and(|c| c.0.harness.takes_tools());
    let engine = PreviewSettings::get(cx).is_some_and(|s| s.read(cx).status().is_ok());
    let note = if browser.read(cx).unsaved() {
        tr("Could not save this choice. Check the profile permissions and try again.", "Impossible d’enregistrer ce choix. Vérifie les droits du profil et réessaie.")
    } else if service {
        tr("Not available with the background service.", "Indisponible avec le service en arrière-plan.")
    } else if on && !taken {
        tr("The running harness does not support it yet. Update it to use this setting.", "Le harness en service ne le prend pas encore en charge. Mets-le à jour pour utiliser ce réglage.")
    } else if on && !engine {
        tr("Choose a preview engine above first.", "Choisis d’abord un moteur d’aperçu ci-dessus.")
    } else {
        tr(
            "It tries the thread’s local pages in a tab you can see, with a blank profile. Public sites stay out of reach. You can take control at any time.",
            "Il essaie les pages locales du fil dans un onglet que tu vois, avec un profil vierge. Les sites publics restent hors de portée. Tu peux prendre la main à tout moment.",
        )
    };
    Some(inser_agents_ui::widgets::settings_ui::row()
        .child(div().min_w_0().flex_1().flex().flex_col().gap(px(2.))
            .child(name)
            .child(div().id("agent-browser-note").role(Role::Label).aria_label(note).test_support().text_color(t.fg_muted).child(note)))
        .child(div().id("agent-browser").role(Role::Group).aria_label(name).test_support().flex_none()
            .child(toggle_named("agent-browser-switch", name, on, service && !on, None, move |next, _, cx| {
                browser.update(cx, |b, cx| b.set_enabled(next, cx));
            }, cx)))
        .into_any_element())
}

pub(super) struct PreviewField {
    settings: Entity<PreviewSettings>,
    input: Entity<InputState>,
    initial: Option<EngineSelection>,
    result: Option<(SharedString, Result<(), String>)>,
    choosing: bool,
    revision: u64,
    reveal_path: Option<FocusPath>,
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
        if let Some(browser) = AgentBrowser::get(cx) {
            cx.observe(&browser, |_, _, cx| cx.notify()).detach();
        }
        cx.subscribe_in(&settings, window, |this, _, request: &FocusPath, w, cx| {
            if request.window == w.window_handle().window_id() {
                this.reveal_path = Some(request.clone());
                cx.notify();
            }
        }).detach();
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, w, cx| {
            match event {
                InputEvent::Change => this.edited(w, cx),
                InputEvent::PressEnter { .. } => this.apply(false, w, cx),
                _ => {}
            }
        }).detach();
        Self { settings, input, initial, result: None, choosing: false, revision: 0, reveal_path: None }
    }

    fn edited(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.revision += 1;
        let text = self.input.read(cx).value().to_string();
        // Entrée peut émettre Change après PressEnter sans modifier le texte.
        if self.result.as_ref().is_some_and(|(submitted, _)| submitted.as_str() != text) {
            self.result = None;
        }
        let id = window.window_handle().window_id();
        let drafts = &mut cx.global_mut::<Drafts>().0;
        if self.initial.as_ref().and_then(|s| s.path().to_str()).unwrap_or_default() == text {
            drafts.remove(&id);
        } else {
            drafts.insert(id, Draft { settings: self.settings.entity_id(), initial: self.initial.clone(), text });
        }
        cx.notify();
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.choosing {
            return;
        }
        let context = |cx: &gpui_kit::App| {
            let store = AgentsStore::try_global(cx)?;
            let s = store.read(cx);
            Some((store.entity_id(), s.epoch, s.draft_profile(), s.view, s.settings_page.clone()))
        };
        let Some(profile) = context(cx) else { return };
        let revision = self.revision;
        let text = self.input.read(cx).value();
        self.choosing = true;
        cx.notify();
        let picked = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("Choose", "Choisir").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.choosing = false;
                cx.notify();
                // Ne jamais remplacer une saisie plus récente, même après un aller-retour.
                if this.revision != revision || this.input.read(cx).value() != text
                    || context(cx).as_ref() != Some(&profile)
                    || PreviewSettings::get(cx).as_ref() != Some(&this.settings)
                    || this.initial.as_ref() != this.settings.read(cx).selection()
                {
                    return;
                }
                let path = match &picked {
                    Ok(Ok(None)) => return,
                    Ok(Ok(Some(paths))) => selected_file(paths),
                    _ => None,
                };
                let Some(path) = path else {
                    this.result = Some((text, Err(tr(
                        "Could not select this file. Enter its absolute path.",
                        "Sélection impossible. Saisis le chemin absolu du fichier.",
                    ).into())));
                    return;
                };
                // Le sélecteur remplit uniquement le champ. Enregistrer garde toutes ses vérifications.
                this.result = None;
                this.input.update(cx, |i, cx| {
                    i.set_value(path.to_owned(), window, cx);
                    i.focus(window, cx);
                });
                // set_value n’émet pas Change. Garder la saisie lors du remontage de la page.
                this.edited(window, cx);
            });
        }).detach();
    }

    fn apply(&mut self, clear: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.revision += 1;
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
        let search = self.reveal_path.take().is_some_and(|request| {
            target(window, cx).as_ref() == Some(&request) && PreviewSettings::get(cx).as_ref() == Some(&self.settings)
        });
        let reveal = inser_agents_ui::review::preview::take_engine_request(&self.settings, cx) || search;
        if reveal {
            self.input.update(cx, |input, cx| input.focus(window, cx));
        }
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
        let text = self.input.read(cx).value();
        let edited = settings.path().and_then(Path::to_str).unwrap_or_default() != text.as_str();
        let pending = settings.awaiting_profile();
        let status = match (&self.result, settings.status()) {
            (Some((_, Err(e))), _) => (e.clone(), true),
            (_, Err(UnavailableReason::NotProvided)) if !text.is_empty() => (tr(
                "Choose Save to verify this path.",
                "Choisis Enregistrer pour vérifier ce chemin.",
            ).into(), false),
            (_, Err(UnavailableReason::NotProvided)) => (tr("No engine selected", "Aucun moteur sélectionné").into(), false),
            _ if pending && edited => (tr(
                "Path not saved. Profile folders still need verification.",
                "Chemin non enregistré. Les dossiers du profil restent à vérifier.",
            ).into(), false),
            _ if pending && AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).link == HarnessLink::Ready) => (tr(
                "Path saved. Profile folder verification is incomplete.",
                "Chemin enregistré. La vérification des dossiers du profil reste incomplète.",
            ).into(), false),
            _ if pending => (tr(
                "Saved. Connect the harness to verify the profile before using this engine.",
                "Enregistré. Connecte le harness pour vérifier le profil avant d’utiliser ce moteur.",
            ).into(), false),
            (_, Err(e)) => (e.text(), true),
            _ if edited && settings.source() == &Source::Profile => (tr("Path not saved", "Chemin non enregistré").into(), false),
            (Some((_, Ok(()))), _) => (tr("Profile saved", "Profil enregistré").into(), false),
            _ => (tr("Profile path", "Chemin du profil").into(), false),
        };
        let focused = self.input.focus_handle(cx).is_focused(window);
        let content = div()
            .min_w_0().flex().flex_col().gap(px(8.)).px(px(14.)).py(px(12.))
            .child(div().text_color(t.fg_muted).child(tr(
                "Install chrome-headless-shell separately, outside projects and session folders. Save its absolute path here.",
                "Installe chrome-headless-shell séparément, hors des projets et des dossiers de session. Enregistre ici son chemin absolu.",
            )))
            .child(div().id("preview-engine-source").role(Role::Label).aria_label(source).test_support().child(source))
            .child(mono_field(&self.input, window, cx)
                .id("preview-engine-path").role(Role::Group).aria_label(title).test_support()
                .border_2().border_color(if focused { t.accent } else { t.fills().field }))
            .child(div().flex().flex_wrap().gap(px(6.))
                .when(cfg!(target_os = "macos"), |d| d.child(
                    Button::new("preview-engine-choose")
                        .label(tr("Choose a file…", "Choisir un fichier…"))
                        .disabled(self.choosing)
                        .on_click(cx.listener(|this, _, w, cx| this.choose(w, cx)))))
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
        let mut rows = vec![content.into_any_element()];
        rows.extend(agent_row(cx));
        section("preview-engine", title, None, false, group(rows, cx), cx)
            .when(reveal, |d| d.relative().child(crate::reveal::here(px(8.))))
    }
}

#[cfg(test)]
#[gpui_kit::test]
fn dev_ins_288_la_demande_est_bornee_a_sa_fenetre_et_son_profil(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    use inser_agents::settings::pages::NamedPage;
    let store = crate::test_support::fresh(cx);
    let option = Source::Command(Err(UnavailableReason::NotTrusted("option".into())));
    let settings = cx.update(|cx| inser_agents::review::preview::settings::install(cx, option.clone(), vec![]));
    store.update(cx, |s, cx| s.open_settings(Some(SettingsPage::Named(NamedPage::Engines)), cx));
    let open = |cx: &mut gpui_kit::TestAppContext| cx.update(|cx| {
        gpui_kit::open_window(Default::default(), cx, |w, cx| {
            cx.new(|cx| PreviewField::new(settings.clone(), w, cx))
        }).unwrap()
    });
    let (a, first) = open(cx);
    let (b, second) = open(cx);
    let input = |cx: &mut gpui_kit::TestAppContext, window, field: &Entity<PreviewField>| {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let input = &field.read(cx).input;
            (input.focus_handle(cx).is_focused(w), input.read(cx).value().to_string())
        }).unwrap()
    };
    let _ = input(cx, a, &first);
    let _ = input(cx, b, &second);
    cx.update_window(a, |_, w, cx| focus_preview_path(w, cx)).unwrap();
    assert_eq!(input(cx, b, &second), (false, String::new()));
    assert!(input(cx, a, &first).0);
    cx.update_window(a, |_, w, cx| w.input("/texte non enregistré", cx)).unwrap();
    assert_eq!(input(cx, a, &first).1, "/texte non enregistré");
    // Changer le lien avant la première image du champ annule la demande.
    cx.update_window(b, |_, w, cx| {
        focus_preview_path(w, cx);
        store.update(cx, |s, _| s.epoch += 1);
    }).unwrap();
    assert_eq!(input(cx, b, &second), (false, String::new()));
    cx.update_window(a, |_, w, cx| focus_preview_path(w, cx)).unwrap();
    assert_eq!(input(cx, a, &first), (true, "/texte non enregistré".into()));
    assert!(settings.read_with(cx, |s, _| s.source() == &option && s.path().is_none() && !s.can_clear()));
    cx.update_window(b, |_, w, cx| {
        focus_preview_path(w, cx);
        inser_agents::review::preview::settings::install(cx, Source::Profile, vec![]);
    }).unwrap();
    assert_eq!(input(cx, b, &second), (false, String::new()));
    assert!(!cx.did_prompt_for_paths());
}

#[cfg(test)]
#[gpui_kit::test]
fn dev_ins_164_reglages_deja_ouverts_sur_une_longue_liste(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{Bounds, WindowBounds, WindowOptions, size, test::TestWindowExt as _};
    use inser_agents::settings::pages::NamedPage;
    use inser_agents_ui::review::preview::configure_engine_button;

    struct Shortcut;
    impl Render for Shortcut {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().flex().children(configure_engine_button("configure", "desk-a", cx))
        }
    }

    let store = crate::test_support::fresh(cx);
    let settings = cx.update(|cx| inser_agents::review::preview::settings::install(cx, Source::Profile, vec![]));
    store.update(cx, |s, cx| {
        s.link = HarnessLink::Ready;
        s.harness_methods = Some(["harness_engine_maintenance".into()].into());
        s.engines = (0..9).map(|i| crate::test_support::engine(&format!("agent{i}"), "Agent", "Test")).collect();
        s.open_settings(Some(SettingsPage::Named(NamedPage::Engines)), cx);
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin: Default::default(), size: size(px(1000.), px(420.)) })),
        ..Default::default()
    };
    let (window, _) = cx.update(|cx| gpui_kit::open_window(options, cx, |w, cx| cx.new(|cx| crate::AgentsSettings::new(w, cx))).unwrap());
    let (other, _) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |_, cx| cx.new(|_| Shortcut)).unwrap());
    let visible = |cx: &mut gpui_kit::TestAppContext| {
        for _ in 0..4 {
            cx.run_until_parked();
            cx.update_window(window, |_, w, cx| w.render_frame(cx)).unwrap();
        }
        cx.update_window(window, |_, w, _| {
            let path = w.find("preview-engine-path");
            path.visible() && path.bounds().top() >= px(0.) && path.bounds().bottom() <= w.viewport_size().height
        }).unwrap()
    };
    assert!(!visible(cx));
    cx.update_window(other, |_, w, cx| w.click("configure", cx)).unwrap();
    assert!(visible(cx));
    cx.update_window(window, |_, w, cx| {
        w.input("chemin en cours", cx);
        w.render_frame(cx);
        assert_ne!(w.find("preview-engine-save").disabled(), Some(true), "le chemin a le focus");
    }).unwrap();
    assert!(settings.read_with(cx, |s, _| s.path().is_none() && !s.can_clear()));
}

#[cfg(all(test, target_os = "macos"))]
#[gpui_kit::test]
fn dev_ins_188_choisir_un_fichier_ne_le_valide_pas(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let _store = crate::test_support::fresh(cx);
    let settings = cx.update(|cx| inser_agents::review::preview::settings::install(cx, Source::Profile, vec![]));
    let (window, page) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
        cx.new(|cx| PreviewField::new(settings.clone(), w, cx))
    }).unwrap());
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        assert!(w.try_find("preview-engine-choose").is_some(), "un choix explicite près du champ");
        w.click("preview-engine-choose", cx);
    }).unwrap();
    cx.run_until_parked();
    assert!(cx.did_prompt_for_paths());
    let file = "/Applications/Essai local/chrome-headless-shell";
    cx.simulate_path_prompt_response(|o| {
        assert!(o.files && !o.directories && !o.multiple);
        Some(vec![file.into()])
    });
    cx.run_until_parked();
    cx.update_window(window, |_, w, cx| {
        w.render_frame(cx);
        let input = &page.read(cx).input;
        assert!(input.focus_handle(cx).is_focused(w));
        assert!(input.read(cx).value().as_str() == file);
        assert!(cx.global::<Drafts>().0.get(&w.window_handle().window_id()).is_some_and(|d| d.text == file));
        assert!(settings.read(cx).path().is_none() && !settings.read(cx).can_clear());
        assert_ne!(w.find("preview-engine-save").disabled(), Some(true));
    }).unwrap();
}

#[cfg(all(test, target_os = "macos"))]
#[gpui_kit::test]
fn dev_ins_188_annulation_reponse_invalide_ou_perimee(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    let store = crate::test_support::fresh(cx);
    let settings = cx.update(|cx| inser_agents::review::preview::settings::install(cx, Source::Profile, vec![]));
    let (window, page) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
        cx.new(|cx| PreviewField::new(settings.clone(), w, cx))
    }).unwrap());
    let input = page.read_with(cx, |p, _| p.input.clone());
    let edit = |cx: &mut gpui_kit::TestAppContext, text: &'static str| {
        cx.update_window(window, |_, w, cx| {
            input.update(cx, |i, cx| i.focus(w, cx));
            w.render_frame(cx);
            w.press("cmd-a", cx);
            w.input(text, cx);
        }).unwrap();
        cx.run_until_parked();
        assert!(input.read_with(cx, |i, _| i.value().as_str() == text));
    };
    let open = |cx: &mut gpui_kit::TestAppContext| {
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.click("preview-engine-choose", cx);
        }).unwrap();
        cx.run_until_parked();
        assert!(cx.did_prompt_for_paths());
    };
    let reply = |cx: &mut gpui_kit::TestAppContext, paths: Option<Vec<PathBuf>>, alert: bool| {
        cx.simulate_path_prompt_response(|_| paths);
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(input.read(cx).value().as_str() == "saisie");
            assert_eq!(w.find("preview-engine-status").role() == Some(Role::Alert), alert);
            assert_ne!(w.find("preview-engine-choose").disabled(), Some(true));
            assert!(settings.read(cx).path().is_none() && !settings.read(cx).can_clear());
        }).unwrap();
    };
    edit(cx, "saisie");
    open(cx);
    reply(cx, None, false);
    open(cx);
    edit(cx, "édité");
    edit(cx, "saisie");
    reply(cx, Some(vec!["/nouveau".into()]), false);
    open(cx);
    store.update(cx, |s, _| s.epoch += 1);
    reply(cx, Some(vec!["/nouveau".into()]), false);
    // Le banc GPUI interrompt le test en cas de réponse multiple au sélecteur simple.
    assert!(selected_file(&["/a".into(), "/b".into()]).is_none());
    for paths in [
        vec!["relatif".into()],
        vec!["/a\nb".into()],
        vec![OsString::from_vec(vec![b'/', 0xff]).into()],
    ] {
        open(cx);
        reply(cx, Some(paths), true);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[gpui_kit::test]
fn dev_ins_188_annuler_conserve_la_saisie_non_enregistree_sur_profil_connecte(cx: &mut gpui_kit::TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    use gpui_kit::test::TestWindowExt as _;
    use inser_core::i18n::{Language, with_language};
    let store = crate::test_support::fresh(cx);
    store.update(cx, |s, _| {
        s.connected = true;
        s.link = HarnessLink::Ready;
    });
    let settings = cx.update(|cx| inser_agents::review::preview::settings::install(cx, Source::Profile, vec![]));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chrome-headless-shell");
    std::fs::write(&path, "inerte").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    with_language(Language::French, || settings.update(cx, |s, cx| s.save(Some(&path), cx))).unwrap();
    let (window, page) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| {
        cx.new(|cx| PreviewField::new(settings.clone(), w, cx))
    }).unwrap());
    with_language(Language::French, || {
        let draft = "/application/choix non enregistré";
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            assert!(settings.read(cx).awaiting_profile());
            assert_eq!(w.find("preview-engine-status").label(), Some(
                "Chemin enregistré. La vérification des dossiers du profil reste incomplète."
            ));
            page.read(cx).input.clone().update(cx, |i, cx| i.focus(w, cx));
            w.render_frame(cx);
            w.press("cmd-a", cx);
            w.input(draft, cx);
            w.render_frame(cx);
            w.click("preview-engine-choose", cx);
        }).unwrap();
        cx.run_until_parked();
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            let status = w.find("preview-engine-status");
            assert_eq!(status.role(), Some(Role::Status));
            assert_eq!(status.label(), Some("Chemin non enregistré. Les dossiers du profil restent à vérifier."));
            assert_eq!(page.read(cx).input.read(cx).value().as_str(), draft);
            assert_eq!(settings.read(cx).path(), Some(path.as_path()));
            assert!(settings.read(cx).awaiting_profile());
        }).unwrap();
    });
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
            check(cx, "relatifx", Role::Status, tr(
                "Path not saved. Profile folders still need verification.",
                "Chemin non enregistré. Les dossiers du profil restent à vérifier.",
            ));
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

/// DEV-INS-307 : éteint au départ, gardé dans le profil, et ce qui manque est dit.
#[cfg(test)]
#[gpui_kit::test]
fn dev_ins_307_le_reglage_du_navigateur_de_l_agent(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;
    let _store = crate::test_support::fresh(cx);
    let storage = cx.update(|cx| inser_agents::persist::storage(cx));
    let (settings, browser) = cx.update(|cx| {
        (inser_agents::review::preview::settings::install(cx, Source::Profile, vec![]), inser_agents::review::preview::agent::install(cx))
    });
    let (window, _) = cx.update(|cx| gpui_kit::open_window(Default::default(), cx, |w, cx| cx.new(|cx| PreviewField::new(settings, w, cx))).unwrap());
    let draw = |cx: &mut gpui_kit::TestAppContext| {
        cx.run_until_parked();
        cx.update_window(window, |_, w, cx| {
            w.render_frame(cx);
            w.find("agent-browser-note").label().unwrap_or_default().to_string()
        }).unwrap()
    };
    assert!(draw(cx).contains("Public sites stay out of reach"));
    assert!(!browser.read_with(cx, |b, _| b.enabled()));
    cx.update_window(window, |_, w, cx| w.click("agent-browser", cx)).unwrap();
    assert!(browser.read_with(cx, |b, _| b.enabled()));
    assert_eq!(storage.get_json("inser.agents.agentBrowser"), true);
    // Aucun harness ne le prend ici : l'interrupteur allumé ne doit pas laisser croire le contraire.
    assert!(draw(cx).contains("does not support it yet"));
    cx.update_window(window, |_, w, cx| w.click("agent-browser", cx)).unwrap();
    assert!(!browser.read_with(cx, |b, _| b.enabled()));
    assert_eq!(storage.get_json("inser.agents.agentBrowser"), false);
    storage.set_failing(Some("disque plein"));
    cx.update_window(window, |_, w, cx| w.click("agent-browser", cx)).unwrap();
    assert!(draw(cx).contains("Could not save this choice"));
    assert!(!browser.read_with(cx, |b, _| b.enabled()));
}
