//! Page « Mémoire » (DEV-INS-311) : les notes que l'utilisateur a écrites ou acceptées, données aux
//! sessions suivantes des deux harness. Le Kernel les garde ; ici on les lit, on décide, on oublie.
//! Aucun bouton d'accord n'a le clavier à l'ouverture, et aucune note n'est gardée sans un geste.

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use inser_agents::harness::{FlagView, MEMORY_FLAG, MemoryDecision, MemoryNote, MemoryScope, MemoryScopeName, MemoryState};
use inser_agents::settings::memory::{
    NOTE_LIMIT, forgotten_text, origin_line, recipients, refusal, scope_label, size_line, sources_line, state_line, waits,
};
use inser_agents::settings::trust::middle_ellipsis;
use inser_agents::store::AgentsStore;
use inser_agents_ui::widgets::settings_ui::{
    Button, Confirm, Tone, action_error, failed, group, on_escape, page_head, pending, row, section, selectable, toggle_named,
};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::TokensExt as _;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
use gpui_kit::base::TestSupportExt as _;

use super::flags::Restart;
use super::providers::{inline_panel, link_row, refresh_button};
use crate::roles;

/// Ce que l'utilisateur est en train d'écrire.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Editing {
    /// Une nouvelle note : pour tous les projets (`None`), ou pour le projet de ce dossier.
    New(Option<String>),
    /// Le texte d'une note, tel que lu à cette version.
    Note { id: String, version: u64 },
}

pub struct MemoryPage {
    store: Entity<AgentsStore>,
    editing: Option<(Editing, Entity<TextareaState>, Subscription)>,
    /// La note dont l'oubli attend une confirmation.
    forgetting: Option<String>,
    restarting: bool,
    _subscriptions: Vec<Subscription>,
}

impl MemoryPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AgentsStore::global(cx);
        store.update(cx, |s, cx| {
            // Un agent a pu proposer une note depuis la dernière lecture.
            s.load_memory(true, cx).detach();
            s.load_flags(false, cx).detach();
        });
        let subscriptions = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        Self { store, editing: None, forgetting: None, restarting: false, _subscriptions: subscriptions }
    }

    fn busy(&self, cx: &App) -> bool {
        self.store.read(cx).memory.op.is_some()
    }

    fn reload(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.load_memory(true, cx)).detach();
    }

    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.dismiss_memory(cx));
    }

    fn edit(&mut self, what: Editing, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.forgetting = None;
        self.dismiss(cx);
        let placeholder = tr("One fact, on one line. For example: the tests need Docker.", "Un fait, sur une ligne. Par exemple : les tests demandent Docker.");
        let text = text.to_string();
        let field = cx.new(|cx| {
            let mut s = TextareaState::new(window, cx).auto_grow(1, 6).submit_on_enter(true).placeholder(placeholder);
            s.set_value(text, window, cx);
            s
        });
        field.update(cx, |s, cx| s.focus(window, cx));
        let events = cx.subscribe_in(&field, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::PressEnter { .. } => this.save(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        self.editing = Some((what, field, events));
        cx.notify();
    }

    fn close_editor(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.dismiss(cx);
        cx.notify();
    }

    /// Enregistre la saisie. Refusée, elle reste dans le champ, avec le motif au-dessus.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some((what, field, _)) = &self.editing else { return };
        let (what, text) = (what.clone(), field.read(cx).value().trim().to_string());
        if text.is_empty() || text.len() > NOTE_LIMIT || self.busy(cx) {
            return;
        }
        let task = self.store.update(cx, |s, cx| match &what {
            Editing::New(None) => s.add_memory_note(MemoryScopeName::User, None, &text, cx),
            Editing::New(Some(folder)) => s.add_memory_note(MemoryScopeName::Project, Some(folder.clone()), &text, cx),
            Editing::Note { id, version } => s.decide_memory_note(id, *version, MemoryDecision::Approve, Some(text.clone()), cx),
        });
        cx.spawn(async move |this, cx| {
            if task.await {
                let _ = this.update(cx, |this, cx| {
                    if this.editing.as_ref().is_some_and(|(open, _, _)| *open == what) {
                        this.editing = None;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn decide(&mut self, note: &MemoryNote, decision: MemoryDecision, cx: &mut Context<Self>) {
        let (id, version) = (note.id.clone(), note.version);
        self.store.update(cx, |s, cx| s.decide_memory_note(&id, version, decision, None, cx)).detach();
    }

    fn forget(&mut self, id: String, cx: &mut Context<Self>) {
        let task = self.store.update(cx, |s, cx| s.forget_memory_note(&id, cx));
        cx.spawn(async move |this, cx| {
            if task.await {
                let _ = this.update(cx, |this, cx| {
                    this.forgetting = None;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Choisit un dossier, puis ouvre la saisie pour son projet ou y reprend les notes de `from`.
    fn pick(&mut self, from: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr("Choose project folder", "Choisir le dossier du projet").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next().map(|p| p.to_string_lossy().to_string()) else { return };
            let _ = this.update_in(cx, |this, window, cx| match from {
                Some(project) => this.store.update(cx, |s, cx| s.resume_memory(&project, path, cx)).detach(),
                None => this.edit(Editing::New(Some(path)), "", window, cx),
            });
        })
        .detach();
    }

    fn set_flag(&mut self, on: bool, cx: &mut Context<Self>) {
        self.store.update(cx, |s, cx| s.set_flag(MEMORY_FLAG, Some(on), cx)).detach();
    }

    fn restart_kind(&self, cx: &App) -> Restart {
        Restart::for_link(self.store.read(cx), AgentsStore::is_real_harness(cx) && cx.try_global::<inser_ui::core::CoreHandle>().is_some())
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        if self.restarting || self.restart_kind(cx) != Restart::Bound {
            return;
        }
        self.restarting = true;
        cx.notify();
        let task = self.store.update(cx, |s, cx| s.restart_harness(cx));
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |this, cx| {
                this.restarting = false;
                this.store.update(cx, |s, cx| {
                    s.load_flags(true, cx).detach();
                    s.load_memory(true, cx).detach();
                });
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- rendu ----------

    /// L'interrupteur. Le Kernel ne lit le drapeau qu'à son démarrage : la ligne le dit.
    fn switch_row(&self, flag: Option<&FlagView>, enabled: bool, saving: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let label = tr("Give notes to sessions", "Donner les notes aux sessions");
        let next = flag.map_or(enabled, |f| f.next);
        let settable = flag.is_some_and(|f| f.settable) && !saving && !self.restarting;
        let said = match (enabled, next) {
            (true, true) => tr("On. Notes go with the first message, then only what changed.", "Allumé. Les notes partent avec le premier message, puis seulement ce qui change."),
            (false, false) => tr("Off. Notes already kept can still be read and forgotten.", "Éteint. Les notes déjà gardées se lisent et s’oublient encore."),
            (_, true) => tr("Turned on. Restart the harness to apply it.", "Demandé. Relance le harness pour l’appliquer."),
            (_, false) => tr("Turned off. Restart the harness to apply it.", "Éteint au prochain démarrage. Relance le harness pour l’appliquer."),
        };
        let this = cx.entity().downgrade();
        let toggle = toggle_named("memory-toggle", label, next, !settable, None, move |on, _, cx| {
            let _ = this.update(cx, |this, cx| this.set_flag(on, cx));
        }, cx);
        let mut out = vec![
            row()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().text_role(typography::ROW_TITLE, cx).text_color(t.fg).child(label))
                        .child(self.line("memory-switch-state", said, t.fg_muted, cx)),
                )
                .child(toggle)
                .into_any_element(),
        ];
        if enabled != next {
            let restart = self.restart_kind(cx);
            out.push(
                inline_panel(cx)
                    .mt(px(12.0))
                    .child(self.line("memory-restart-guidance", restart.guidance(), t.fg_muted, cx))
                    .when(restart == Restart::Bound, |d| {
                        d.child(
                            div().flex().justify_end().child(
                                Button::new("memory-restart")
                                    .tone(Tone::Raised)
                                    .label(if self.restarting { tr("Restarting…", "Redémarrage…") } else { tr("Restart harness", "Redémarrer le harness") })
                                    .disabled(self.restarting)
                                    .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                            ),
                        )
                    })
                    .into_any_element(),
            );
        }
        out
    }

    fn line(&self, id: impl Into<SharedString>, text: impl Into<SharedString>, color: gpui_kit::Rgba, cx: &App) -> AnyElement {
        let (id, text): (SharedString, SharedString) = (id.into(), text.into());
        div()
            .id(id)
            .role(gpui_kit::Role::Label)
            .aria_label(text.clone())
            .min_w_0()
            .text_role(typography::DESCRIPTION, cx)
            .text_color(color)
            .child(text)
            .test_support()
            .into_any_element()
    }

    /// Le champ de saisie d'une note, avec sa taille et ce qui l'empêche de partir.
    fn editor(&self, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (what, field, _) = self.editing.as_ref()?;
        let t = *cx.tokens();
        let (busy, text) = (self.busy(cx), field.read(cx).value().trim().to_string());
        let long = text.len() > NOTE_LIMIT;
        let count = tr_format!("{} / 1,024 bytes", "{} / 1 024 octets", text.len());
        let hint = tr("Sent to the engine’s provider. No secrets here.", "Envoyée au fournisseur du moteur. Aucun secret ici.");
        let name = match what {
            Editing::New(_) => tr("New note", "Nouvelle note"),
            Editing::Note { .. } => tr("Edit note", "Modifier la note"),
        };
        // Le motif d'un refus reste sous les yeux : la page peut être longue.
        let refused = self.store.read(cx).memory.action_error.as_deref().map(refusal);
        let area = inser_ui::field::flush_textarea(Textarea::new(field).appearance(false).w_full().disabled(busy), typography::INPUT, cx);
        let escape = cx.entity().downgrade();
        Some(
            inline_panel(cx)
                .key_context("AgentsSettingsEditor")
                .on_key_down(on_escape(move |_, cx| {
                    let _ = escape.update(cx, |this, cx| this.close_editor(cx));
                }))
                .child(
                    div()
                        .id(SharedString::from(format!("memory-editor-{id}")))
                        .role(gpui_kit::Role::Group)
                        .aria_label(name)
                        .rounded(px(6.0))
                        .bg(t.fills().field)
                        .px(px(10.0))
                        .py(px(4.0))
                        .text_color(t.fg)
                        .on_key_down(|event, _, cx| {
                            // Entrée a déjà enregistré : elle n'ajoute pas une ligne, qu'une note refuse.
                            if event.keystroke.key == "enter" {
                                cx.stop_propagation();
                            }
                        })
                        .child(area)
                        .test_support(),
                )
                .children(refused.map(|said| self.line("memory-editor-refused", said, t.diag_error, cx)))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(div().min_w_0().child(self.line("memory-editor-hint", hint, t.fg_faint, cx)))
                        .child(self.line("memory-editor-size", count, if long { t.diag_error } else { t.fg_faint }, cx)),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(6.0))
                        .child(Button::new("memory-editor-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener(|this, _, _, cx| this.close_editor(cx))))
                        .child(
                            Button::new("memory-editor-save")
                                .tone(Tone::Raised)
                                .label(tr("Save", "Enregistrer"))
                                .disabled(busy || long || text.is_empty())
                                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    fn note_row(&self, note: &MemoryNote, busy: bool, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let id = note.id.clone();
        let s = self.store.read(cx);
        let title = note.origin.session.as_ref().and_then(|session| s.title_known(&session.task_id));
        let attention = waits(note);
        let mut facts = vec![
            self.line(format!("memory-state-{id}"), state_line(note), if attention { t.diag_warning } else { t.fg_muted }, cx),
            self.line(format!("memory-origin-{id}"), origin_line(&note.origin, title.as_deref()), t.fg_faint, cx),
        ];
        facts.extend(sources_line(&note.origin).map(|said| self.line(format!("memory-sources-{id}"), said, t.fg_muted, cx)));
        if let Some(old) = &note.replaces {
            let said = match &old.text {
                Some(text) => tr_format!("Replaces: “{text}”", "Remplace : « {text} »"),
                None => tr("Replaces a note already forgotten.", "Remplace une note déjà oubliée.").into(),
            };
            facts.push(self.line(format!("memory-replaces-{id}"), said, t.fg_muted, cx));
        }
        if self.editing.is_none() && s.memory.refused.as_deref() == Some(&id) {
            facts.extend(s.memory.action_error.as_deref().map(|e| self.line(format!("memory-refused-{id}"), refusal(e), t.diag_error, cx)));
        }
        // Le nom accessible porte le texte : « Oublier » seul ne dirait pas quelle note.
        let named = |action: &str| SharedString::from(format!("{action} · {}", note.text));
        let button = |key: &str, label: &'static str| Button::new(SharedString::from(format!("memory-{key}-{id}"))).label(label).name(named(label)).disabled(busy);
        let refusable = matches!(note.state, MemoryState::Proposed | MemoryState::Suspended);
        let (kept, refused, edited, asked) = (note.clone(), note.clone(), note.clone(), id.clone());
        let actions = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .justify_end()
            .gap(px(6.0))
            .when(attention && enabled, |d| {
                let label = if note.state == MemoryState::Proposed { tr("Save", "Enregistrer") } else { tr("Confirm", "Confirmer") };
                d.child(button("approve", label).tone(Tone::Raised).on_click(cx.listener(move |this, _, _, cx| this.decide(&kept, MemoryDecision::Approve, cx))))
            })
            .when(enabled, |d| {
                d.child(button("edit", tr("Edit", "Modifier")).tone(Tone::Ghost).on_click(cx.listener(move |this, _, w, cx| {
                    this.edit(Editing::Note { id: edited.id.clone(), version: edited.version }, &edited.text, w, cx);
                })))
            })
            .map(|d| {
                if refusable {
                    d.child(button("refuse", tr("Decline", "Refuser")).tone(Tone::Ghost).on_click(cx.listener(move |this, _, _, cx| this.decide(&refused, MemoryDecision::Refuse, cx))))
                } else {
                    d.child(button("forget", tr("Forget", "Oublier")).tone(Tone::Ghost).on_click(cx.listener(move |this, _, _, cx| {
                        this.editing = None;
                        this.forgetting = Some(asked.clone());
                        cx.notify();
                    })))
                }
            });
        let editing = self.editing.as_ref().is_some_and(|(what, _, _)| matches!(what, Editing::Note { id: open, .. } if *open == id));
        let confirming = (self.forgetting.as_deref() == Some(&id)).then(|| {
            let weak = cx.entity().downgrade();
            let target = id.clone();
            Confirm::new(
                &format!("memory-forget-{id}"),
                tr(
                    "Its text leaves the memory now. Sessions that received it, the engine’s provider and your backups keep what they have.",
                    "Son texte quitte la mémoire maintenant. Les sessions qui l’ont reçue, le fournisseur du moteur et tes sauvegardes gardent ce qu’ils ont.",
                ),
                tr("Forget this note", "Oublier cette note"),
            )
            .icon(Lucide::Trash)
            .busy(busy)
            .on_cancel(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.forgetting = None;
                    cx.notify();
                });
            })
            .on_confirm(cx.listener(move |this, _, _, cx| this.forget(target.clone(), cx)))
        });
        div()
            .child(
                row()
                    .items_start()
                    .flex_wrap()
                    .child(
                        div()
                            .min_w(px(220.0))
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .id(SharedString::from(format!("memory-note-{id}")))
                                    .role(gpui_kit::Role::Label)
                                    .aria_label(note.text.clone())
                                    .text_role(typography::ROW_TITLE, cx)
                                    .text_color(t.fg)
                                    .child(selectable(SharedString::from(format!("memory-text-{id}")), &note.text, cx))
                                    .test_support(),
                            )
                            .children(facts),
                    )
                    .child(actions),
            )
            .children(editing.then(|| self.editor(&id, cx)).flatten())
            .children(confirming)
            .into_any_element()
    }

    fn scope_section(&self, scope: &MemoryScope, busy: bool, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let project = scope.project.clone();
        let key = project.clone().unwrap_or_else(|| "user".into());
        // Ce qui attend une décision d'abord, puis du plus récent au plus ancien.
        let mut notes: Vec<&MemoryNote> = scope.notes.iter().collect();
        notes.sort_by_key(|n| (!waits(n), std::cmp::Reverse(n.created_ms)));
        let mut rows: Vec<AnyElement> = notes.into_iter().map(|note| self.note_row(note, busy, enabled, cx)).collect();
        if rows.is_empty() {
            rows.push(pending(tr("No notes. Add a useful fact, such as a test command.", "Aucune note. Ajoute un fait utile, comme une commande de test."), cx));
        }
        if !scope.present {
            let from = key.clone();
            rows.insert(0, row()
                .child(div().flex_1().min_w_0().child(self.line(
                    format!("memory-missing-{key}"),
                    tr("Nothing is at this path any more. Its notes are not given.", "Plus rien à ce chemin. Ses notes ne sont pas données."),
                    t.diag_warning, cx,
                )))
                .when(enabled, |d| d.child(Button::new(SharedString::from(format!("memory-resume-{key}"))).label(tr("Use here…", "Reprendre ici…"))
                    .title(tr("Choose where the project is now. You review each note there.", "Choisis où se trouve le projet maintenant. Tu y relis chaque note."))
                    .disabled(busy).on_click(cx.listener(move |this, _, w, cx| this.pick(Some(from.clone()), w, cx)))))
                .into_any_element());
        } else if enabled {
            let what = Editing::New(project.clone());
            if self.editing.as_ref().is_some_and(|(open, _, _)| *open == what) {
                // Seul sur sa ligne : sans cette marge, l'encadré touche le filet du dessus.
                rows.extend(self.editor(&key, cx).map(|panel| div().pt(px(12.0)).child(panel).into_any_element()));
            } else {
                // Le libellé dit où va la note : deux sections offrent le même geste.
                let add = match &project {
                    None => tr("Add a note for all your projects", "Ajouter une note pour tous tes projets").to_string(),
                    Some(path) => {
                        let name = path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path);
                        tr_format!("Add a note for {name}", "Ajouter une note pour {name}")
                    }
                };
                rows.push(link_row(SharedString::from(format!("memory-add-{key}")), Lucide::Plus, add, busy,
                    cx.listener(move |this, _, w, cx| this.edit(what.clone(), "", w, cx)), cx));
            }
        }
        let title: SharedString = match &project {
            Some(path) => middle_ellipsis(path, 56).into(),
            None => scope_label(MemoryScopeName::User).into(),
        };
        let size = div().text_role(roles::MONO_CAPTION, cx).child(self.line(format!("memory-size-{key}"), size_line(scope), t.fg_faint, cx)).into_any_element();
        section(SharedString::from(format!("agents-memory-{key}")), title, Some(size), false, group(rows, cx), cx).into_any_element()
    }
}

impl Render for MemoryPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.store.read(cx);
        let (view, loading, error, op) = (s.memory.view.clone(), s.memory.loading, s.memory.error.clone(), s.memory.op.clone());
        // Un refus se lit dans la saisie ouverte ou sous sa note ; ici, seulement s'il n'a pas de place.
        let placed = self.editing.is_some() || s.memory.refused.as_deref().is_some_and(|id| s.memory.note(id).is_some());
        let refused = s.memory.action_error.as_deref().filter(|_| !placed).map(refusal).or_else(|| s.flags.action_error.clone());
        let forgotten = s.memory.forgotten.as_ref().map(|done| forgotten_text(done, &recipients(&done.sessions, |id| s.title_known(id))));
        let flag = s.flags.flags.as_ref().and_then(|list| list.iter().find(|f| f.name == MEMORY_FLAG).cloned());
        let saving = s.flags.saving.is_some();
        let busy = op.is_some();
        let enabled = view.as_ref().is_some_and(|v| v.enabled);

        let aside = view.as_ref().map(|_| refresh_button("memory-reload", tr("Refresh notes", "Relire les notes"), loading, loading || busy, cx.listener(Self::reload), cx));
        let dismiss = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.dismiss(cx);
            this.store.update(cx, |s, cx| s.dismiss_flags_error(cx));
        });
        let mut body: Vec<AnyElement> = Vec::new();
        body.extend(action_error("memory-error", refused.as_deref(), dismiss, cx));
        body.extend(forgotten.map(|said| {
            let t = *cx.tokens();
            div().mb(px(24.0)).rounded(px(12.0)).bg(t.group).px(px(14.0)).py(px(10.0)).flex().items_center().gap(px(10.0))
                .child(div().flex_1().min_w_0().child(self.line("memory-forgotten", said, t.fg, cx)))
                .child(Button::new("memory-forgotten-close").tone(Tone::Ghost).label(tr("Close", "Fermer")).on_click(cx.listener(|this, _, _, cx| this.dismiss(cx))))
                .into_any_element()
        }));
        if let Some(view) = &view {
            body.push(section("agents-memory-switch", tr("Memory", "Mémoire"), None, true, group(self.switch_row(flag.as_ref(), enabled, saving, cx), cx), cx).into_any_element());
            let mut unread: Vec<AnyElement> = Vec::new();
            if let Some(e) = &error {
                unread.push(failed("memory-refetch", tr("Refresh failed", "Relecture en échec"), &refusal(e), cx.listener(Self::reload), cx));
            }
            for path in &view.unreadable {
                let said = tr_format!("This memory file can’t be read. Its notes are not given: {path}", "Ce fichier de mémoire est illisible. Ses notes ne sont pas données : {path}");
                unread.push(row().child(self.line(format!("memory-unreadable-{path}"), said, cx.tokens().diag_error, cx)).into_any_element());
            }
            if !unread.is_empty() {
                body.push(div().mb(px(24.0)).child(group(unread, cx)).into_any_element());
            }
            for scope in &view.scopes {
                body.push(self.scope_section(scope, busy, enabled, cx));
            }
            if enabled {
                let known = |folder: &str| view.scopes.iter().any(|s| s.project.as_deref() == Some(folder));
                let fresh = self.editing.as_ref().and_then(|(what, _, _)| match what {
                    Editing::New(Some(folder)) if !known(folder) => Some(folder.clone()),
                    _ => None,
                });
                let mut rows = Vec::new();
                match fresh {
                    Some(folder) => {
                        let t = *cx.tokens();
                        rows.push(row().child(self.line("memory-folder", folder.clone(), t.fg, cx)).into_any_element());
                        rows.extend(self.editor(&folder, cx).map(|panel| div().pt(px(12.0)).child(panel).into_any_element()));
                    }
                    None => rows.push(link_row("memory-pick", Lucide::FolderOpen, tr("Choose a project folder…", "Choisir le dossier d’un projet…"), busy, cx.listener(|this, _, w, cx| this.pick(None, w, cx)), cx)),
                }
                body.push(section("agents-memory-other", tr("Another project", "Un autre projet"), None, false, group(rows, cx), cx).into_any_element());
            }
        } else {
            let state = match &error {
                Some(e) => failed("memory-retry", tr("Could not load the notes", "Notes illisibles"), &refusal(e), cx.listener(Self::reload), cx),
                None => pending(tr("Loading notes…", "Lecture des notes…"), cx),
            };
            body.push(group([state], cx).into_any_element());
        }
        div()
            .child(page_head(
                tr("Memory", "Mémoire"),
                tr(
                    "Facts you wrote or approved, given to your next sessions with Kernel and Bash, whatever the engine. They are sent to the engine’s provider: no secrets here.",
                    "Des faits que tu as écrits ou acceptés, donnés à tes prochaines sessions sous Kernel et Bash, quel que soit le moteur. Ils sont envoyés au fournisseur du moteur : aucun secret ici.",
                ),
                aside,
                cx,
            ))
            .children(body)
    }
}

#[cfg(test)]
#[path = "memory/tests.rs"]
mod tests;
