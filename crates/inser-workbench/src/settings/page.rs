//! Page des réglages de l'éditeur (features/settings/SettingsPage.tsx), affichée à la
//! place de l'éditeur : sections à gauche, une seule affichée à droite ; la recherche
//! montre les réglages correspondants de toutes les sections. Échap ou × la ferment
//! (`DismissEvent`, que la coquille écoute) et rendent le focus à l'éditeur (`FocusEditor`).
//! Chaque ouverture repart d'une page neuve (filtre, défilement, serveurs de langage) :
//! la coquille appelle `opened` en l'affichant.

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, App, AppContext, Context, DismissEvent, ElementId, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, KeyBinding, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, actions, div, px,
};
use inser_core::tr_format;
use inser_core::i18n::{Language, tr};
use inser_core::lsp::servers::FamilyDetection;
use inser_ui::{InserTheme, TokensExt};
use inser_ui::typography::{self, Typography as _};
use inser_ui::primitives::Lucide;
use inser_ui::settings::{
    IconTheme, NumberSetting, Settings, SettingsHandle, SettingsStore, TAB_SIZES, line_height_px,
};
use inser_ui::workspace::RemoteTag;

use super::controls::{NumberField, segmented, setting_row, toggle};
use super::languages::{family_icons, family_label, sort_detections, workspace_machines};
use super::search::matches;
use crate::git::model::mounted_folders;
use crate::ui::{field_frame, mini_button, small_button};

actions!(workbench_settings_page, [Close, ClearFilter]);

pub(crate) fn init(cx: &mut App) {
    super::controls::init(cx);
    cx.bind_keys([
        KeyBinding::new("escape", ClearFilter, Some("InserSettingsFilter > Input")),
        KeyBinding::new("escape", Close, Some("InserSettings")),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SectionId {
    Appearance,
    Editor,
    Terminal,
    Languages,
    About,
}

struct SectionDef {
    id: SectionId,
    title: &'static str,
    keywords: &'static str,
}

fn sections() -> [SectionDef; 5] {
    [
        SectionDef { id: SectionId::Appearance, title: tr("Appearance", "Apparence"), keywords: "" },
        SectionDef { id: SectionId::Editor, title: tr("Editor", "Éditeur"), keywords: "" },
        SectionDef { id: SectionId::Terminal, title: "Terminal", keywords: "" },
        SectionDef {
            id: SectionId::Languages,
            title: tr("Languages", "Langages"),
            keywords: tr(
                "language servers lsp rust typescript javascript python go c++ json css html install path program",
                "serveurs de langage lsp rust typescript javascript python go c++ json css html installer path programme",
            ),
        },
        SectionDef { id: SectionId::About, title: tr("About", "À propos"), keywords: "version inser application" },
    ]
}

fn section_title(id: SectionId) -> &'static str {
    sections().iter().find(|s| s.id == id).map(|s| s.title).unwrap_or("")
}

fn is_block(id: SectionId) -> bool {
    matches!(id, SectionId::Languages | SectionId::About)
}

/// Les réglages modifiables, dans l'ordre de la page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Language,
    IconTheme,
    EditorFontSize,
    EditorLineHeight,
    TabSize,
    InsertSpaces,
    WordWrap,
    LineNumbers,
    HighlightActiveLine,
    BracketMatching,
    TerminalFontSize,
}

struct Entry {
    key: Key,
    section: SectionId,
    label: &'static str,
    /// Texte de la description pour la recherche.
    search_text: &'static str,
}

fn entries() -> [Entry; 11] {
    [
        Entry {
            key: Key::Language,
            section: SectionId::Appearance,
            label: tr("Language", "Langue"),
            search_text: "English Français language langue",
        },
        Entry {
            key: Key::IconTheme,
            section: SectionId::Appearance,
            label: tr("File icon theme", "Thème d'icônes"),
            search_text: tr("File icons in the explorer, tabs and command palette.", "Icônes des fichiers dans l'explorateur, les onglets et la palette."),
        },
        Entry {
            key: Key::EditorFontSize,
            section: SectionId::Editor,
            label: tr("Font size", "Taille de police"),
            search_text: tr("Editor font size in pixels, from 10 to 24.", "Taille du texte dans l'éditeur, de 10 à 24 px."),
        },
        Entry {
            key: Key::EditorLineHeight,
            section: SectionId::Editor,
            label: tr("Line height", "Hauteur de ligne"),
            search_text: tr("Font size multiplier line spacing", "Multiple de la taille de police interligne espacement"),
        },
        Entry {
            key: Key::TabSize,
            section: SectionId::Editor,
            label: tr("Tab size", "Taille de tabulation"),
            search_text: tr("Width of a tab or indentation level in spaces.", "Largeur d'une tabulation et d'un niveau d'indentation, en espaces."),
        },
        Entry {
            key: Key::InsertSpaces,
            section: SectionId::Editor,
            label: "Indentation",
            search_text: tr("Characters inserted by Tab and automatic indentation.", "Caractères insérés par Tab et l'indentation automatique."),
        },
        Entry {
            key: Key::WordWrap,
            section: SectionId::Editor,
            label: tr("Word wrap", "Retour à la ligne automatique"),
            search_text: tr("Wrap long lines to fit the editor width.", "Les lignes trop longues continuent sur la ligne suivante au lieu de défiler."),
        },
        Entry {
            key: Key::LineNumbers,
            section: SectionId::Editor,
            label: tr("Line numbers", "Numéros de ligne"),
            search_text: tr("Show line numbers in the gutter.", "Affiche les numéros de ligne dans la gouttière."),
        },
        Entry {
            key: Key::HighlightActiveLine,
            section: SectionId::Editor,
            label: tr("Highlight active line", "Surlignage de la ligne active"),
            search_text: tr("Highlight the current line and its number.", "Teinte la ligne du curseur et son numéro."),
        },
        Entry {
            key: Key::BracketMatching,
            section: SectionId::Editor,
            label: tr("Matching brackets", "Parenthèses correspondantes"),
            search_text: tr(
                "Outline the matching parenthesis, bracket or brace at the cursor.",
                "Encadre la parenthèse, le crochet ou l'accolade qui correspond à celle du curseur.",
            ),
        },
        Entry {
            key: Key::TerminalFontSize,
            section: SectionId::Terminal,
            label: tr("Font size", "Taille de police"),
            search_text: tr("Terminal font size in pixels, from 10 to 24.", "Taille du texte des terminaux, de 10 à 24 px."),
        },
    ]
}

fn description(entry: &Entry, s: &Settings, cx: &App) -> String {
    match entry.key {
        Key::Language => InserTheme::get(cx).language_help().into(),
        Key::EditorLineHeight => {
            tr_format!(
                "Font size multiplier. Currently {} px per line.",
                "Multiple de la taille de police : {} px par ligne actuellement.", line_height_px(s))
        }
        _ => entry.search_text.to_string(),
    }
}

fn is_modified(key: Key, s: &Settings, cx: &App) -> bool {
    let d = Settings::default();
    match key {
        Key::Language => InserTheme::get(cx).appearance.language != Language::default(),
        Key::IconTheme => s.icon_theme != d.icon_theme,
        Key::EditorFontSize => s.editor_font_size != d.editor_font_size,
        Key::EditorLineHeight => s.editor_line_height != d.editor_line_height,
        Key::TabSize => s.tab_size != d.tab_size,
        Key::InsertSpaces => s.insert_spaces != d.insert_spaces,
        Key::WordWrap => s.word_wrap != d.word_wrap,
        Key::LineNumbers => s.line_numbers != d.line_numbers,
        Key::HighlightActiveLine => s.highlight_active_line != d.highlight_active_line,
        Key::BracketMatching => s.bracket_matching != d.bracket_matching,
        Key::TerminalFontSize => s.terminal_font_size != d.terminal_font_size,
    }
}

fn reset_one(key: Key, store: &Entity<SettingsStore>, cx: &mut App) {
    let d = Settings::default();
    let mut s = store.read(cx).settings;
    match key {
        Key::Language => return inser_ui::appearance::set(cx, |a| a.language = Language::default()),
        Key::IconTheme => s.icon_theme = d.icon_theme,
        Key::EditorFontSize => s.editor_font_size = d.editor_font_size,
        Key::EditorLineHeight => s.editor_line_height = d.editor_line_height,
        Key::TabSize => s.tab_size = d.tab_size,
        Key::InsertSpaces => s.insert_spaces = d.insert_spaces,
        Key::WordWrap => s.word_wrap = d.word_wrap,
        Key::LineNumbers => s.line_numbers = d.line_numbers,
        Key::HighlightActiveLine => s.highlight_active_line = d.highlight_active_line,
        Key::BracketMatching => s.bracket_matching = d.bracket_matching,
        Key::TerminalFontSize => s.terminal_font_size = d.terminal_font_size,
    }
    store.update(cx, |state, cx| state.update(|values| *values = s, cx));
}

/// Serveurs de langage d'une machine.
enum Detection {
    Loading,
    Ready(Vec<FamilyDetection>),
    Error(String),
}

// Dernière section vue : la page rouvre là où on l'a laissée.
static LAST_SECTION: std::sync::Mutex<SectionId> = std::sync::Mutex::new(SectionId::Appearance);

pub struct EditorSettings {
    store: Entity<SettingsStore>,
    filter: Entity<InputState>,
    query: String,
    current: SectionId,
    numbers: HashMap<NumberSetting, Entity<NumberField>>,
    /// « Rétablir » armé : le second clic confirme (4 s).
    armed: Option<Task<()>>,
    detections: HashMap<String, Detection>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DismissEvent> for EditorSettings {}

impl EditorSettings {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = SettingsHandle::get(cx);
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Search settings", "Rechercher dans les réglages")));
        let numbers = [
            (NumberSetting::EditorFontSize, Some("px")),
            (NumberSetting::EditorLineHeight, None),
            (NumberSetting::TerminalFontSize, Some("px")),
        ]
        .into_iter()
        .map(|(k, unit)| (k, cx.new(|cx| NumberField::new(k, unit, window, cx))))
        .collect();
        let subscriptions = vec![
            cx.subscribe(&filter, |this, input, ev: &InputEvent, cx| {
                if let InputEvent::Change = ev {
                    this.query = input.read(cx).value().to_string();
                    this.scroll.set_offset(Default::default());
                    this.ensure_languages(cx);
                    cx.notify();
                }
            }),
            cx.observe(&store, |this, _, cx| {
                if this.modified_count(cx) == 0 {
                    this.armed = None;
                }
                cx.notify();
            }),
        ];
        let mut subscriptions = subscriptions;
        // Un fichier ouvert ou choisi pendant que la page est affichée doit se voir : la page
        // laisse la place à l'éditeur (settings/open.ts).
        if cx.has_global::<inser_ui::workspace::WorkspaceHandle>() {
            let ws = inser_ui::workspace::WorkspaceHandle::get(cx);
            subscriptions.push(cx.subscribe_in(&ws, window, |this, _, ev, window, cx| {
                if matches!(ev, inser_ui::workspace::WorkspaceEvent::ActiveFileChanged) {
                    this.reset(window, cx);
                    cx.emit(DismissEvent);
                }
            }));
        }
        let current = last_section();
        let focus = cx.focus_handle();
        // Le focus quitte l'éditeur masqué pour la page elle-même : Échap et Tab partent d'ici.
        window.focus(&focus, cx);
        let mut this = Self {
            store,
            filter,
            query: String::new(),
            current,
            numbers,
            armed: None,
            detections: HashMap::new(),
            scroll: ScrollHandle::new(),
            focus,
            _subscriptions: subscriptions,
        };
        this.ensure_languages(cx);
        this
    }

    /// La page vient d'être affichée : état neuf (comme le composant React remonté), section
    /// laissée la dernière fois, focus sur la page.
    pub fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset(window, cx);
        window.focus(&self.focus, cx);
    }

    /// Filtre vidé, défilement en haut, « Rétablir » désarmé, serveurs de langage à revérifier.
    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.current = last_section();
        self.query.clear();
        self.filter.update(cx, |s, cx| s.set_value("", window, cx));
        self.scroll.set_offset(Default::default());
        self.armed = None;
        self.detections.clear();
        self.ensure_languages(cx);
        cx.notify();
    }

    /// Affiche une section (hors recherche).
    pub fn go_to(&mut self, id: SectionId, window: &mut Window, cx: &mut Context<Self>) {
        if let Ok(mut last) = LAST_SECTION.lock() {
            *last = id;
        }
        self.current = id;
        self.query.clear();
        self.filter.update(cx, |s, cx| s.set_value("", window, cx));
        self.scroll.set_offset(Default::default());
        self.ensure_languages(cx);
        cx.notify();
    }

    fn searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    /// Sections visibles en recherche, avec leurs réglages et leur bloc éventuel.
    fn visible(&self) -> Vec<(SectionId, Vec<Key>, bool)> {
        let entries = entries();
        sections()
            .iter()
            .filter_map(|s| {
                let own: Vec<Key> = entries
                    .iter()
                    .filter(|e| e.section == s.id && matches(&self.query, &[s.title, e.label, e.search_text]))
                    .map(|e| e.key)
                    .collect();
                let block = is_block(s.id) && matches(&self.query, &[s.title, s.keywords]);
                (!own.is_empty() || block).then_some((s.id, own, block))
            })
            .collect()
    }

    fn shown(&self) -> Vec<(SectionId, Vec<Key>, bool)> {
        if self.searching() {
            self.visible()
        } else {
            let own = entries().iter().filter(|e| e.section == self.current).map(|e| e.key).collect();
            vec![(self.current, own, is_block(self.current))]
        }
    }

    fn machines(&self, cx: &App) -> Vec<(String, Option<RemoteTag>)> {
        let folders: Vec<(String, Option<RemoteTag>)> =
            mounted_folders(cx).into_iter().map(|f| (f.root.machine, f.remote)).collect();
        workspace_machines(&folders)
    }

    /// Lance la recherche des serveurs de langage des machines pas encore vérifiées,
    /// si la section Langages est affichée.
    fn ensure_languages(&mut self, cx: &mut Context<Self>) {
        if !self.shown().iter().any(|(id, _, block)| *id == SectionId::Languages && *block) {
            return;
        }
        for (machine, _) in self.machines(cx) {
            if !self.detections.contains_key(&machine) {
                self.check(machine, cx);
            }
        }
    }

    fn check(&mut self, machine: String, cx: &mut Context<Self>) {
        if !cx.has_global::<inser_ui::core::CoreHandle>() {
            self.detections.insert(machine, Detection::Error(tr("Backend unavailable", "Backend indisponible").into()));
            return;
        }
        self.detections.insert(machine.clone(), Detection::Loading);
        cx.notify();
        let m = machine.clone();
        let fut = inser_ui::core::run(cx, move |c| async move {
            inser_core::commands::lsp_detect(&c.app, m).await.map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = fut.await;
            let _ = this.update(cx, |this, cx| {
                this.detections.insert(
                    machine,
                    match result {
                        Ok(list) => Detection::Ready(sort_detections(list)),
                        Err(e) => Detection::Error(e),
                    },
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// Referme la page et rend le focus à l'éditeur (settings/open.ts : `closeSettings`).
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset(window, cx);
        cx.emit(DismissEvent);
        window.dispatch_action(Box::new(inser_ui::actions::FocusEditor), cx);
    }

    fn modified_count(&self, cx: &App) -> usize {
        self.store.read(cx).modified_count() + usize::from(InserTheme::get(cx).appearance.language != Language::default())
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let count = self.modified_count(cx);
        let armed = self.armed.is_some();
        let reset_label = if armed {
            tr_format!("Reset {count} setting{}? Click to confirm", "Rétablir {count} réglage{} ? Cliquer pour confirmer", if count > 1 { "s" } else { "" })
        } else {
            tr("Restore defaults", "Rétablir les valeurs par défaut").to_string()
        };
        let all_default: SharedString = tr("All settings are at their defaults", "Tous les réglages ont leur valeur par défaut").into();
        let close_tip: SharedString = tr("Close (Esc)", "Fermer (Échap)").into();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.0))
            .h(px(36.0))
            .pr(px(4.0))
            .pl(px(12.0))
            .border_b_1()
            .border_color(t.divider)
            .child(Icon::new(Lucide::Settings).with_size(px(14.0)).text_color(t.fg_muted).flex_none())
            .child(
                div()
                    .id("settings-title")
                    .role(gpui_kit::Role::Heading)
                    .aria_label(tr("Settings", "Réglages"))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_role(typography::PAGE_TITLE, cx)
                    .text_color(t.fg)
                    .child(tr("Settings", "Réglages")),
            )
            .child(
                mini_button("settings-reset-all", 24.0, count > 0, cx)
                    .aria_label(reset_label.clone())
                    .child(reset_label)
                    .when(count == 0, |d| d.tooltip(move |window, cx| inser_ui::primitives::tooltip(all_default.clone(), window, cx)))
                    // Le focus quitte le bouton (clic ailleurs) : la confirmation est annulée.
                    .when(armed, |d| {
                        d.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.armed = None;
                            cx.notify();
                        }))
                    })
                    .when(count > 0, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            if this.armed.take().is_some() {
                                inser_ui::appearance::set(cx, |a| a.language = Language::default());
                                this.store.update(cx, |s, cx| s.reset(cx));
                            } else {
                                this.armed = Some(cx.spawn(async move |this, cx| {
                                    cx.background_executor().timer(Duration::from_secs(4)).await;
                                    let _ = this.update(cx, |this, cx| {
                                        this.armed = None;
                                        cx.notify();
                                    });
                                }));
                            }
                            cx.notify();
                        }))
                    }),
            )
            .child(
                div()
                    .id("settings-close")
                    .role(gpui_kit::Role::Button)
                    .aria_label(close_tip.clone())
                    .size(px(28.0))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .text_color(t.fg_muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(t.panel_hover).text_color(t.fg))
                    .child(Icon::new(Lucide::X).with_size(px(14.0)))
                    .tooltip(move |window, cx| inser_ui::primitives::tooltip(close_tip.clone(), window, cx))
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .into_any_element()
    }

    fn nav(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let searching = self.searching();
        let visible: Vec<SectionId> = if searching { self.visible().into_iter().map(|v| v.0).collect() } else { vec![] };
        div()
            .w(px(176.0))
            .flex_none()
            .border_r_1()
            .border_color(t.divider)
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(sections().iter().map(|s| {
                let id = s.id;
                let shown = !searching || visible.contains(&id);
                let active = !searching && self.current == id;
                div()
                    .id(ElementId::Name(format!("settings-nav-{id:?}").into()))
                    .role(gpui_kit::Role::Button)
                    .aria_label(s.title)
                    .aria_selected(active)
                    .h(px(28.0))
                    .px(px(10.0))
                    .flex()
                    .items_center()
                    .rounded(px(6.0))
                    .text_role(typography::SIDEBAR_NAV, cx)
                    .cursor_pointer()
                    .when(active, |d| d.bg(t.panel_active).text_color(t.fg))
                    .when(!active && shown, |d| d.text_color(t.fg_muted).hover(move |s| s.bg(t.panel_hover).text_color(t.fg)))
                    .when(!active && !shown, |d| {
                        d.text_color(t.fg_faint).hover(move |s| s.bg(t.panel_hover).text_color(t.fg_muted))
                    })
                    .child(s.title)
                    .on_click(cx.listener(move |this, _, window, cx| this.go_to(id, window, cx)))
            }))
            .into_any_element()
    }

    /// `label` : libellé du réglage, nom accessible de son contrôle.
    fn control(&self, key: Key, label: &'static str, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.clone();
        let id = format!("setting-{key:?}");
        let bool_toggle = |value: bool, set: fn(&mut Settings, bool), cx: &mut Context<Self>| {
            let store = store.clone();
            toggle(ElementId::Name(id.clone().into()), label, value, move |v, cx| store.update(cx, |st, cx| st.update(|s| set(s, v), cx)), cx)
        };
        match key {
            Key::Language => segmented(
                &id,
                label,
                InserTheme::get(cx).appearance.language,
                &Language::ALL.map(|lang| (lang, lang.name())),
                |v, cx| inser_ui::appearance::set(cx, |a| a.language = v),
                cx,
            ),
            Key::IconTheme => {
                let store = store.clone();
                segmented(
                    &id,
                    label,
                    s.icon_theme,
                    &[(IconTheme::Material, "Material"), (IconTheme::Minimal, "Minimal")],
                    move |v, cx| store.update(cx, |st, cx| st.update(|s| s.icon_theme = v, cx)),
                    cx,
                )
            }
            Key::TabSize => {
                let store = store.clone();
                let labels: Vec<(u8, String)> = TAB_SIZES.iter().map(|n| (*n, n.to_string())).collect();
                let options: Vec<(u8, &str)> = labels.iter().map(|(n, l)| (*n, l.as_str())).collect();
                segmented(&id, label, s.tab_size, &options, move |v, cx| store.update(cx, |st, cx| st.update(|s| s.tab_size = v, cx)), cx)
            }
            Key::InsertSpaces => {
                let store = store.clone();
                segmented(
                    &id,
                    label,
                    s.insert_spaces,
                    &[(true, tr("Spaces", "Espaces")), (false, tr("Tabs", "Tabulations"))],
                    move |v, cx| store.update(cx, |st, cx| st.update(|s| s.insert_spaces = v, cx)),
                    cx,
                )
            }
            Key::WordWrap => bool_toggle(s.word_wrap, |s, v| s.word_wrap = v, cx),
            Key::LineNumbers => bool_toggle(s.line_numbers, |s, v| s.line_numbers = v, cx),
            Key::HighlightActiveLine => bool_toggle(s.highlight_active_line, |s, v| s.highlight_active_line = v, cx),
            Key::BracketMatching => bool_toggle(s.bracket_matching, |s, v| s.bracket_matching = v, cx),
            Key::EditorFontSize => self.numbers[&NumberSetting::EditorFontSize].clone().into_any_element(),
            Key::EditorLineHeight => self.numbers[&NumberSetting::EditorLineHeight].clone().into_any_element(),
            Key::TerminalFontSize => self.numbers[&NumberSetting::TerminalFontSize].clone().into_any_element(),
        }
    }

    fn languages(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        div()
            .flex()
            .flex_col()
            .gap(px(24.0))
            .children(self.machines(cx).into_iter().map(|(machine, remote)| {
                let where_ = match &remote {
                    Some(r) => tr_format!("SSH host {}", "l'hôte SSH {}", r.alias),
                    None => tr("this computer", "cette machine").to_string(),
                };
                let detection = self.detections.get(&machine);
                let loading = matches!(detection, None | Some(Detection::Loading));
                let m = machine.clone();
                let head = div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .py(px(12.0))
                    .border_b_1()
                    .border_color(t.divider)
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(typography::scaled(typography::size::XS, cx))
                            .text_color(t.fg_muted)
                            .child(match &remote {
                                Some(_) => Icon::new(Lucide::Server).with_size(px(12.0)).text_color(t.accent),
                                None => Icon::new(Lucide::Monitor).with_size(px(12.0)).text_color(t.fg_faint),
                            })
                            .child(div().truncate().child(format!(
                                "{}{where_}",
                                if loading { tr("Checking ", "Recherche en cours sur ") } else { tr("Programs checked on ", "Programmes cherchés sur ") }
                            )))
                            .when_some(remote.clone(), |d, r| {
                                d.child(div().text_color(t.fg_faint).child(format!("({}@{})", r.user, r.host)))
                            }),
                    )
                    .child(
                        mini_button(ElementId::Name(format!("lsp-recheck-{machine}").into()), 24.0, !loading, cx)
                            .aria_label(tr("Check again", "Revérifier"))
                            .child(Icon::new(Lucide::RotateCw).with_size(px(12.0)))
                            .child(tr("Check again", "Revérifier"))
                            .when(!loading, |d| d.on_click(cx.listener(move |this, _, _, cx| this.check(m.clone(), cx)))),
                    );
                // État de la détection sur cette machine (un seul à la fois) : même id, dérivé de la machine.
                let state_id = ElementId::Name(format!("lsp-detect-{machine}").into());
                let state = |message: &'static str| div().id(state_id.clone()).role(gpui_kit::Role::Label).aria_label(message);
                let body = match detection {
                    None | Some(Detection::Loading) => {
                        let message = tr("Looking for language servers…", "Recherche des serveurs de langage…");
                        state(message).py(px(12.0)).text_color(t.fg_muted).child(message).into_any_element()
                    }
                    Some(Detection::Error(e)) => div()
                        .py(px(12.0))
                        .child({
                            let message = tr("Unable to check", "Vérification impossible");
                            state(message).text_color(t.danger).child(message)
                        })
                        .child(crate::ui::mono_message(e.clone(), cx).mt(px(4.0)))
                        .into_any_element(),
                    Some(Detection::Ready(list)) if list.is_empty() => {
                        let message = tr("No known language servers.", "Aucun serveur de langage connu.");
                        state(message).py(px(12.0)).text_color(t.fg_muted).child(message).into_any_element()
                    }
                    Some(Detection::Ready(list)) => div()
                        .children(list.iter().enumerate().map(|(i, item)| {
                            let last = i + 1 == list.len();
                            div()
                                .flex()
                                .items_start()
                                .gap(px(12.0))
                                .py(px(10.0))
                                .when(!last, |d| d.border_b_1().border_color(t.divider))
                                .child(
                                    div()
                                        .w(px(36.0))
                                        .flex()
                                        .flex_none()
                                        .gap(px(2.0))
                                        .pt(px(2.0))
                                        .children(family_icons(&item.key).iter().map(|id| language_icon(id, 16.0, cx))),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().text_color(t.fg).child(family_label(&item.key).to_string()))
                                        .child(match &item.found {
                                            Some(f) => div()
                                                .mt(px(2.0))
                                                .truncate()
                                                .text_role(typography::CODE_INLINE, cx)
                                                .text_color(t.fg_faint)
                                                .child(f.program.clone()),
                                            None => div()
                                                .mt(px(2.0))
                                                .text_size(typography::scaled(typography::size::XS, cx))
                                                .text_color(t.fg_faint)
                                                .child(tr_format!("Checked: {}", "Cherché : {}",
                                                    if item.searched.is_empty() { "—".into() } else { item.searched.join(", ") }
                                                )),
                                        }),
                                )
                                .child(match &item.found {
                                    Some(f) => div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(typography::scaled(typography::size::XS, cx))
                                        .text_color(t.fg)
                                        .child(Icon::new(Lucide::CircleCheck).with_size(px(13.0)).text_color(t.fg_muted))
                                        .child(tr("Found", "Trouvé"))
                                        .child(div().font_family(inser_ui::appearance::FONT_MONO).text_color(t.fg_muted).child(f.name.clone())),
                                    None => div()
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(typography::scaled(typography::size::XS, cx))
                                        .text_color(t.fg_faint)
                                        .child(Icon::new(Lucide::CircleDashed).with_size(px(13.0)))
                                        .child(tr("Missing", "Absent")),
                                })
                        }))
                        .into_any_element(),
                };
                div()
                    .child(head)
                    .child(body)
                    .child(div().mt(px(12.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(tr_format!(
                            "Install the language server on {where_}, make sure it’s on the PATH, then check again.",
                            "Inser n'installe aucun serveur de langage. Installez le programme sur {where_}, vérifiez qu'il est dans le PATH, puis revérifiez."
                    )))
            }))
            .into_any_element()
    }

    fn about(&self, cx: &App) -> AnyElement {
        let t = cx.tokens();
        div()
            .py(px(12.0))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(6.0))
                    .text_color(t.fg)
                    .child("Inser")
                    .child(
                        div()
                            .text_role(typography::CODE_INLINE, cx)
                            .text_color(t.fg_muted)
                            .child(inser_core::app_update::BUILD),
                    ),
            )
            .child(div().mt(px(4.0)).max_w(px(560.0)).text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(
                tr(
                    "A lightweight code editor for local and remote work over SSH. Built with Rust and GPUI. Settings are saved on this computer.",
                    "Éditeur de code léger et rapide, en local ou sur une machine distante par SSH. Rust et GPUI, \
                     de bout en bout. Les réglages sont enregistrés sur cet ordinateur.",
                ),
            ))
            .into_any_element()
    }
}

impl Focusable for EditorSettings {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for EditorSettings {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = *cx.tokens();
        let values = self.store.read(cx).settings;
        let searching = self.searching();
        let shown = self.shown();
        let has_query = !self.query.is_empty();
        let header = self.header(cx);
        let nav = self.nav(cx);

        let mut sections: Vec<AnyElement> = Vec::new();
        let entries = entries();
        for (id, keys, block) in shown.iter() {
            let n = keys.len();
            let mut rows: Vec<AnyElement> = Vec::new();
            for (i, key) in keys.iter().enumerate() {
                let entry = entries.iter().find(|e| e.key == *key).expect("known setting");
                let control = self.control(*key, entry.label, &values, cx);
                let store = self.store.clone();
                let k = *key;
                rows.push(setting_row(
                    &format!("setting-{key:?}"),
                    entry.label,
                    description(entry, &values, cx),
                    is_modified(*key, &values, cx),
                    Box::new(move |_, _, cx| reset_one(k, &store, cx)),
                    control,
                    i + 1 == n && !*block,
                    cx,
                ));
            }
            let block_el = match (block, id) {
                (true, SectionId::Languages) => Some(self.languages(cx)),
                (true, SectionId::About) => Some(self.about(cx)),
                _ => None,
            };
            sections.push(
                div()
                    .pt(px(20.0))
                    .child(
                        div()
                            .id(ElementId::Name(format!("settings-section-{id:?}").into()))
                            .role(gpui_kit::Role::Heading)
                            .aria_label(section_title(*id))
                            .pb(px(4.0))
                            .text_role(typography::SECTION_HEADER, cx)
                            .text_color(t.fg)
                            .child(section_title(*id)),
                    )
                    .children(rows)
                    .children(block_el)
                    .into_any_element(),
            );
        }

        let this = cx.entity();
        div()
            .id("editor-settings")
            .key_context("InserSettings")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .min_h_0()
            .bg(t.panel)
            .text_role(typography::BODY, cx)
            .on_action(cx.listener(|this, _: &Close, window, cx| this.close(window, cx)))
            .on_action(cx.listener(|this, _: &ClearFilter, window, cx| {
                if this.query.is_empty() {
                    this.close(window, cx);
                } else {
                    this.query.clear();
                    this.filter.update(cx, |s, cx| s.set_value("", window, cx));
                    cx.notify();
                }
            }))
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(nav)
                    .child(
                        div()
                            .id("settings-scroll")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(
                                div()
                                    .mx_auto()
                                    .max_w(px(720.0))
                                    .px(px(24.0))
                                    .pb(px(40.0))
                                    .child(
                                        div().pt(px(16.0)).pb(px(8.0)).bg(t.panel).key_context("InserSettingsFilter").child(
                                            field_frame(cx)
                                                .h(px(28.0))
                                                .gap(px(6.0))
                                                .pl(px(8.0))
                                                .pr(px(2.0))
                                                .child(Icon::new(Lucide::Search).with_size(px(13.0)).text_color(t.fg_faint).flex_none())
                                                .child(div().flex_1().min_w_0().child(inser_ui::field::bare_input(&self.filter, typography::INPUT, cx).small()))
                                                .when(has_query, |d| {
                                                    d.child(small_button(
                                                        "settings-filter-clear",
                                                        Lucide::X,
                                                        tr("Clear (Esc)", "Effacer (Échap)"),
                                                        false,
                                                        true,
                                                        move |_, window, cx| {
                                                            this.update(cx, |this, cx| {
                                                                this.query.clear();
                                                                this.filter.update(cx, |s, cx| {
                                                                    s.set_value("", window, cx);
                                                                    s.focus(window, cx);
                                                                });
                                                                cx.notify();
                                                            })
                                                        },
                                                        cx,
                                                    ))
                                                }),
                                        ),
                                    )
                                    .when(searching && shown.is_empty(), |d| {
                                        let message = tr_format!("No settings match “{}”.", "Aucun réglage ne correspond à « {} ».", self.query.trim());
                                        d.child(
                                            div()
                                                .id("settings-no-match")
                                                .role(gpui_kit::Role::Label)
                                                .aria_label(message.clone())
                                                .pt(px(24.0))
                                                .text_color(t.fg_muted)
                                                .child(message),
                                        )
                                    })
                                    .children(sections),
                            ),
                    ),
            )
    }
}

fn last_section() -> SectionId {
    LAST_SECTION.lock().map(|s| *s).unwrap_or(SectionId::Appearance)
}

/// Icônes Material des familles de langages (LanguagesSection.tsx : `MaterialIcon`), embarquées.
macro_rules! icons {
    ($($id:literal),* $(,)?) => {
        &[$(($id, include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/file-icons/", $id, ".svg")) as &[u8])),*]
    };
}

const LANGUAGE_ICONS: &[(&str, &[u8])] = icons![
    "rust", "typescript", "javascript", "python", "go", "c", "cpp", "json", "css", "html", "yaml", "toml",
    "toml_light", "console", "markdown", "docker", "lua", "php", "file",
];

/// Images décodées une fois, par icône.
#[derive(Default)]
struct LanguageIconCache(HashMap<&'static str, std::sync::Arc<gpui_kit::Image>>);

impl gpui_kit::Global for LanguageIconCache {}

/// Icône Material `id` (variante `_light` sur un thème clair, s'il y en a une).
fn language_icon(id: &str, size: f32, cx: &mut App) -> AnyElement {
    let light = !inser_ui::InserTheme::get(cx).resolved.is_dark();
    let light_id = format!("{id}_light");
    let found = LANGUAGE_ICONS
        .iter()
        .find(|(n, _)| light && *n == light_id)
        .or_else(|| LANGUAGE_ICONS.iter().find(|(n, _)| *n == id))
        .or_else(|| LANGUAGE_ICONS.iter().find(|(n, _)| *n == "file"));
    let Some((name, bytes)) = found else { return div().size(px(size)).into_any_element() };
    if !cx.has_global::<LanguageIconCache>() {
        cx.set_global(LanguageIconCache::default());
    }
    let image = cx
        .global_mut::<LanguageIconCache>()
        .0
        .entry(name)
        .or_insert_with(|| std::sync::Arc::new(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Svg, bytes.to_vec())))
        .clone();
    gpui_kit::img(image).size(px(size)).flex_none().into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::with_language;

    #[test]
    fn language_is_searchable_in_either_language() {
        for language in Language::ALL {
            with_language(language, || {
                let item = entries().into_iter().find(|e| e.key == Key::Language).unwrap();
                assert_eq!(item.label, if language == Language::English { "Language" } else { "Langue" });
                for word in ["Français", "francais", "English", "Language", "Langue"] {
                    assert!(matches(word, &[item.search_text]));
                }
            });
        }
    }
}
