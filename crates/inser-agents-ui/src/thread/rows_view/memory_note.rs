//! « Note proposée » : un agent demande de retenir un fait (DEV-INS-311). Le tour continue sans
//! attendre ; la note, elle, n'atteint aucun modèle tant que l'utilisateur n'a pas accepté son texte
//! exact. L'événement ne porte que son identifiant : le texte se lit dans la mémoire du Kernel.

use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::{AppContext as _, Context, Entity, EventEmitter, Global, KeyDownEvent, Subscription};
use inser_agents::harness::{MemoryDecision, MemoryNote, MemoryScopeName, MemoryState};
use inser_agents::settings::memory::{NOTE_LIMIT, proposed, refusal, sources_line};
use inser_agents::store::MemoryOp;

use super::*;

pub const PROPOSED: &str = "memory.proposed";

/// La hauteur d'une ligne de note a pu changer.
pub struct NotesChanged;

/// Une rédaction ouverte. Elle survit au défilement, qui retire la ligne de l'écran.
struct Edit {
    /// La version lue à l'ouverture : c'est elle que l'accord désigne.
    version: u64,
    field: Entity<TextareaState>,
    _events: Subscription,
}

/// Les notes que montrent les fils, et leurs rédactions ouvertes.
pub struct ThreadNotes {
    edits: std::collections::HashMap<String, Edit>,
    seen: Seen,
    _store: Subscription,
}

/// Ce dont dépend la hauteur des lignes.
type Seen = (bool, Vec<(String, u64, MemoryState)>, Option<MemoryOp>, Option<String>);

impl EventEmitter<NotesChanged> for ThreadNotes {}

struct ThreadNotesGlobal(Entity<ThreadNotes>);
impl Global for ThreadNotesGlobal {}

fn seen(s: &AgentsStore) -> Seen {
    let slot = &s.memory;
    let notes = slot.view.iter().flat_map(|v| &v.scopes).flat_map(|scope| &scope.notes).map(|n| (n.id.clone(), n.version, n.state)).collect();
    (slot.view.as_ref().is_some_and(|v| v.enabled), notes, slot.op.clone(), slot.refused.clone())
}

impl ThreadNotes {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(global) = cx.try_global::<ThreadNotesGlobal>() {
            return global.0.clone();
        }
        let store = AgentsStore::global(cx);
        let notes = cx.new(|cx| Self {
            edits: Default::default(),
            seen: seen(store.read(cx)),
            _store: cx.observe(&store, |this: &mut Self, store, cx| {
                let now = seen(store.read(cx));
                if this.seen != now {
                    this.seen = now;
                    cx.emit(NotesChanged);
                    cx.notify();
                }
            }),
        });
        cx.set_global(ThreadNotesGlobal(notes.clone()));
        notes
    }

    fn open(&mut self, note: &MemoryNote, window: &mut Window, cx: &mut Context<Self>) {
        let text = note.text.clone();
        let field = cx.new(|cx| {
            let mut s = TextareaState::new(window, cx).auto_grow(1, 6).submit_on_enter(true);
            s.set_value(text, window, cx);
            s
        });
        field.update(cx, |s, cx| s.focus(window, cx));
        let id = note.id.clone();
        let events = cx.subscribe_in(&field, window, move |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::PressEnter { .. } => this.save(&id, cx),
            InputEvent::Change => {
                cx.emit(NotesChanged);
                cx.notify();
            }
            _ => {}
        });
        self.edits.insert(note.id.clone(), Edit { version: note.version, field, _events: events });
        cx.emit(NotesChanged);
        cx.notify();
    }

    fn close(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.edits.remove(id).is_some() {
            cx.emit(NotesChanged);
            cx.notify();
        }
    }

    /// Enregistre la rédaction. Refusée, elle reste ouverte avec le motif.
    fn save(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(edit) = self.edits.get(id) else { return };
        let (version, text) = (edit.version, edit.field.read(cx).value().trim().to_string());
        if text.is_empty() || text.len() > NOTE_LIMIT {
            return;
        }
        let task = AgentsStore::global(cx).update(cx, |s, cx| s.decide_memory_note(id, version, MemoryDecision::Approve, Some(text), cx));
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            if task.await {
                let _ = this.update(cx, |this, cx| this.close(&id, cx));
            }
        })
        .detach();
    }
}

/// Ce que montre la ligne d'une note, d'après la mémoire telle qu'elle est maintenant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// La mémoire n'est pas encore lue.
    Reading,
    /// Elle attend une décision : `scope`, et si les notes sont données sur cette machine.
    Waiting { note: MemoryNote, scope: MemoryScopeName, enabled: bool },
    /// Décidée, ou sortie de la mémoire : une phrase entre deux filets.
    Settled(&'static str),
}

pub fn shown(s: &AgentsStore, id: &str) -> Shown {
    let Some(view) = &s.memory.view else {
        return if s.memory.error.is_some() { Shown::Settled(tr("the notes can’t be read right now", "notes illisibles pour l’instant")) } else { Shown::Reading };
    };
    match s.memory.note(id) {
        // Proposée à l'instant : la liste gardée date d'avant elle.
        None if s.memory.loading || !s.memory.sought(id) => Shown::Reading,
        // Refusée, oubliée ou restée deux semaines sans réponse : le Kernel ne dit pas laquelle.
        None => Shown::Settled(tr("no longer waiting", "n’attend plus")),
        Some((scope, note)) => match note.state {
            MemoryState::Proposed => Shown::Waiting { note: note.clone(), scope: scope.scope, enabled: view.enabled },
            MemoryState::Active => Shown::Settled(tr("saved", "enregistrée")),
            MemoryState::Stale | MemoryState::Suspended => Shown::Settled(tr("to review in Settings › Memory", "à relire dans Réglages › Mémoire")),
        },
    }
}

fn label(id: String, text: String, color: gpui_kit::Rgba, th: &ThreadTheme) -> AnyElement {
    div()
        .id(ElementId::Name(id.into()))
        .role(gpui_kit::Role::Label)
        .aria_label(text.clone())
        .min_w_0()
        .th_role(typography::CAPTION, th)
        .text_color(color)
        .child(text)
        .test_support()
        .into_any_element()
}

pub fn note_row(row: &NoticeRow, env: &RowEnv, cx: &mut App) -> AnyElement {
    let Some((id, _)) = proposed(&row.text) else { return div().pb(px(8.0)).child(system_divider(row, env)).into_any_element() };
    let store = AgentsStore::global(cx);
    let notes = ThreadNotes::global(cx);
    if store.read(cx).memory.note(id).is_none() {
        // Hors du rendu : la lecture prévient le store, donc ce fil.
        let (store, id) = (store.downgrade(), id.to_string());
        cx.defer(move |cx| {
            let _ = store.update(cx, |s, cx| s.seek_memory_note(&id, cx));
        });
    }
    let (note, scope, enabled) = match shown(store.read(cx), id) {
        Shown::Waiting { note, scope, enabled } => (note, scope, enabled),
        settled => {
            let detail = if let Shown::Settled(said) = settled { said } else { "" };
            let mut row = row.clone();
            (row.detail, row.text) = (detail.into(), String::new());
            return div().pb(px(8.0)).child(system_divider(&row, env)).into_any_element();
        }
    };
    let th = env.th;
    let slot = &store.read(cx).memory;
    let busy = slot.op.is_some();
    let refused = slot.action_error.as_deref().filter(|_| slot.refused.as_deref() == Some(id)).map(refusal);
    let edit = notes.read(cx).edits.get(id).map(|edit| edit.field.clone());
    let typed = edit.as_ref().map(|field| field.read(cx).value().trim().to_string());
    let sendable = typed.as_ref().is_none_or(|t| !t.is_empty() && t.len() <= NOTE_LIMIT);

    let place = match scope {
        MemoryScopeName::User => tr("for all your projects", "pour tous tes projets"),
        MemoryScopeName::Project => tr("for this project", "pour ce projet"),
    };
    let head = format!("{} · {place}", tr("Note suggested", "Note proposée"));
    let button = |key: &str, text: &'static str, kind: BtnKind, enabled: bool| {
        th_button(&th, ElementId::Name(format!("memory-note-{key}-{id}").into()), kind)
            .aria_label(SharedString::from(format!("{text} · {}", note.text)))
            .tab_index(0)
            .focus_visible(move |d| d.shadow(vec![focus_ring(th.foreground)]))
            .when(!enabled, |d| d.opacity(0.5))
            .child(text)
    };
    let decide = |decision: MemoryDecision| {
        let (store, id, version) = (store.clone(), note.id.clone(), note.version);
        move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| store.update(cx, |s, cx| s.decide_memory_note(&id, version, decision, None, cx)).detach()
    };
    let editing = edit.is_some();
    let can_save = enabled && !busy && sendable;
    let save = button("save", tr("Save", "Enregistrer"), BtnKind::Secondary, can_save).when(can_save, |d| {
        if editing {
            let (notes, id) = (notes.clone(), note.id.clone());
            d.on_click(move |_, _, cx| notes.update(cx, |n, cx| n.save(&id, cx)))
        } else {
            d.on_click(decide(MemoryDecision::Approve))
        }
    });
    let second = if editing {
        let (notes, id) = (notes.clone(), note.id.clone());
        button("cancel", tr("Cancel", "Annuler"), BtnKind::GhostMuted, true).on_click(move |_, _, cx| notes.update(cx, |n, cx| n.close(&id, cx)))
    } else {
        let (notes, note) = (notes.clone(), note.clone());
        button("edit", tr("Edit", "Modifier"), BtnKind::GhostMuted, enabled && !busy)
            .when(enabled && !busy, |d| d.on_click(move |_, w, cx| notes.update(cx, |n, cx| n.open(&note, w, cx))))
    };
    let decline = button("decline", tr("Decline", "Refuser"), BtnKind::GhostMuted, !busy).when(!busy, |d| d.on_click(decide(MemoryDecision::Refuse)));

    let body = match edit {
        Some(field) => {
            let (notes, id) = (notes.clone(), note.id.clone());
            div()
                .id(ElementId::Name(format!("memory-note-field-{id}").into()))
                .role(gpui_kit::Role::Group)
                .aria_label(tr("Edit note", "Modifier la note"))
                .rounded(px(8.0))
                .border_1()
                .border_color(th.input)
                .bg(th.background)
                .px(px(10.0))
                .py(px(5.0))
                .text_color(th.foreground)
                .on_key_down(move |event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                    // Entrée a déjà enregistré ; Échap ferme la rédaction, pas le tour de l'agent.
                    "enter" => cx.stop_propagation(),
                    "escape" => {
                        cx.stop_propagation();
                        notes.update(cx, |n, cx| n.close(&id, cx));
                    }
                    _ => {}
                })
                .child(inser_ui::field::flush_textarea(Textarea::new(&field).appearance(false).disabled(busy), typography::COMPOSER, cx))
                .into_any_element()
        }
        None => div()
            .id(ElementId::Name(format!("memory-note-text-{id}").into()))
            .role(gpui_kit::Role::Label)
            .aria_label(note.text.clone())
            .min_w_0()
            .th_role(typography::BODY, &th)
            .text_color(th.foreground)
            .child(selectable(ElementId::Name(format!("memory-note-body-{id}").into()), note.text.clone(), &th))
            .test_support()
            .into_any_element(),
    };
    let replaced = note.replaces.as_ref().map(|old| match &old.text {
        Some(text) => tr_format!("Replaces: “{text}”", "Remplace : « {text} »"),
        None => tr("Replaces a note already forgotten.", "Remplace une note déjà oubliée.").into(),
    });
    let off = (!enabled).then(|| tr("Notes are off. Turn them on in Settings › Memory to save this one.", "Les notes sont éteintes. Allume-les dans Réglages › Mémoire pour garder celle-ci.").to_string());
    let hint = tr("Sent to the engine’s provider once saved.", "Envoyée au fournisseur du moteur une fois enregistrée.");
    div()
        .pb(px(12.0))
        .child(
            div()
                .id(ElementId::Name(format!("memory-note-{}", row.id).into()))
                .role(gpui_kit::Role::Group)
                .aria_label(head.clone())
                .flex()
                .flex_col()
                .gap(px(6.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(alpha(th.border, 0.7))
                .px(px(12.0))
                .py(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .th_role(typography::CAPTION, &th)
                        .text_color(th.muted_fg)
                        .child(Icon::new(Lucide::NotebookPen).with_size(th.rem(0.75)))
                        .child(head),
                )
                .child(body)
                .children(replaced.map(|said| label(format!("memory-note-replaces-{id}"), said, th.muted_fg, &th)))
                .children(sources_line(&note.origin).map(|said| label(format!("memory-note-sources-{id}"), said, th.muted_fg, &th)))
                .children(refused.or(off).map(|said| label(format!("memory-note-refused-{id}"), said, th.warning_fg, &th)))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(6.0))
                        .child(save)
                        .child(second)
                        .when(!editing, |d| d.child(decline))
                        .child(div().min_w_0().ml(px(4.0)).child(label(format!("memory-note-hint-{id}"), hint.into(), alpha(th.muted_fg, 0.8), &th))),
                )
                .test_support(),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_agents::harness::{MemoryOrigin, MemoryScope, MemoryView};
    use inser_core::i18n::{Language, with_language};

    fn with(state: MemoryState, enabled: bool) -> AgentsStore {
        let note = MemoryNote {
            id: "m4f2a1c09".into(), version: 2, text: "Les tests demandent Docker.".into(), state, why: None,
            origin: MemoryOrigin { agent: true, ..Default::default() }, created_ms: 0, confirmed_ms: None, until_ms: 0, replaces: None,
        };
        let mut s = AgentsStore::empty();
        s.memory.view = Some(MemoryView {
            enabled, project: None, unreadable: vec![],
            scopes: vec![MemoryScope { scope: MemoryScopeName::Project, project: Some("/p".into()), present: true, used: 0, limit: 6144, notes: vec![note] }],
        });
        s
    }

    /// Une carte à décider seulement tant que la note attend ; ensuite, une phrase.
    #[test]
    fn la_ligne_suit_la_note_et_ne_repropose_pas_ce_qui_est_decide() {
        for enabled in [true, false] {
            let Shown::Waiting { note, scope, enabled: on } = shown(&with(MemoryState::Proposed, enabled), "m4f2a1c09") else { panic!() };
            assert_eq!((note.version, scope, on), (2, MemoryScopeName::Project, enabled));
        }
        for (state, english, french) in [
            (MemoryState::Active, "saved", "enregistrée"),
            (MemoryState::Suspended, "to review in Settings › Memory", "à relire dans Réglages › Mémoire"),
        ] {
            let s = with(state, true);
            assert_eq!(shown(&s, "m4f2a1c09"), Shown::Settled(english));
            with_language(Language::French, || assert_eq!(shown(&s, "m4f2a1c09"), Shown::Settled(french)));
        }
        assert_eq!(shown(&AgentsStore::empty(), "m4f2a1c09"), Shown::Reading, "rien n'est affirmé avant la lecture");
    }

    /// La liste gardée date d'avant la proposition : tant qu'elle n'est pas relue, la note attend peut-être.
    #[gpui_kit::test]
    fn une_note_tout_juste_proposee_n_est_pas_dite_perdue(cx: &mut gpui_kit::TestAppContext) {
        let store = cx.update(|cx| cx.new(|_| with(MemoryState::Active, true)));
        let seen = |cx: &gpui_kit::TestAppContext| store.read_with(cx, |s, _| shown(s, "m00000001"));
        assert_eq!(seen(cx), Shown::Reading);
        store.update(cx, |s, cx| s.seek_memory_note("m00000001", cx));
        assert_eq!(seen(cx), Shown::Reading);
        store.update(cx, |s, _| s.memory.loading = false);
        assert_eq!(seen(cx), Shown::Settled("no longer waiting"), "relue, elle n'y est toujours pas");
    }
}
