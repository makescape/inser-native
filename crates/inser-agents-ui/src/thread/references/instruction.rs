//! Consigne d’une seule citation. Aucune frappe ici n’agit sur le texte du compositeur.

use super::*;
use gpui_kit::Subscription;
use gpui_kit::component::input::InputEvent;

struct Editor {
    input: Entity<TextareaState>,
    shown: Result<Instruction, ReferenceRefusal>,
    _changed: Subscription,
}

impl QuoteDesk {
    fn begin_instruction(&mut self, target: &str, version: u64, r: &Reference, cx: &mut Context<Self>) {
        let SourceKey::Message { task, seq } = &r.source else { return };
        let drafts = DraftsStore::global(cx);
        let set = drafts.read(cx).excerpt_set(target);
        // Une autre fenêtre a pu remplacer la pièce en gardant son numéro.
        if !set.is_some_and(|s| s.version == version && s.profile == current_profile(cx) && s.references().any(|old| old == r)) {
            toast(cx, tr("The draft changed. Reopen this quote.", "Le brouillon a changé. Rouvre cette citation."), Tone::Warning, ToastOptions::default());
            return;
        }
        let pick = Pick::Thread { task: task.clone(), seq: Some(*seq), range: r.range.map(|(a, b)| a..b) };
        self.start(target, pick, Some(r.id.clone()), cx);
        if let Some(p) = self.picking.get_mut(target) {
            p.instruction = quote_instruction(r.instruction());
            p.editing = Some(r.clone());
            p.previewing = true;
        }
    }

    pub(super) fn change_instruction(&mut self, target: &str, selection: u64, next: Result<Instruction, ReferenceRefusal>, cx: &mut Context<Self>) {
        let Some(p) = self.picking.get_mut(target) else { return };
        if p.selection != selection || p.profile != current_profile(cx) {
            return;
        }
        if p.instruction != next {
            p.instruction = next;
            cx.notify();
        }
    }
}

pub(super) fn card(task: &str, version: u64, r: &Reference, th: &ThreadTheme) -> impl IntoElement + use<> {
    let task = task.to_string();
    let id = |what: &str| SharedString::from(format!("reference-instruction-{what}-{}", r.id));
    let has = !r.instruction().is_empty();
    let edit = if has { tr("Edit instruction", "Modifier la consigne") } else { tr("Add instruction", "Ajouter une consigne") };
    let button = id("edit");
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(div().flex().flex_wrap().items_center().justify_end().gap(px(4.0))
            .when(has, |d| d.child(notice(id("label"), tr("Instruction", "Consigne"), th.muted_fg, th).flex_1()))
            .child(th_text_button(button, edit, true, th)
                .on_click({
                    let r = r.clone();
                    move |_, _, cx| QuoteDesk::global(cx).update(cx, |d, cx| d.begin_instruction(&task, version, &r, cx))
                })
                .test_support()))
        .when(has, |d| d.child(preview(id("text"), r.instruction(), th)
            .aria_label(tr("Instruction for this quote", "Consigne pour cette citation"))
            .test_support()))
}

pub(super) fn field(
    target: &str, p: &Picking, th: &ThreadTheme, window: &mut Window, cx: &mut App,
) -> (impl IntoElement + use<>, Entity<TextareaState>) {
    let label = tr("Instruction for this quote (optional)", "Consigne pour cette citation (facultative)");
    let selection = p.selection;
    let initial = p.instruction.as_ref().map_or("", Instruction::text);
    let key = SharedString::from(format!("reference-instruction-{selection}"));
    let editor = window.use_keyed_state(key, cx, |window, cx| {
        let input = cx.new(|cx| {
            let mut field = TextareaState::new(window, cx).auto_grow(1, 3).submit_on_enter(false).placeholder(label);
            if !initial.is_empty() {
                field.set_value(initial.to_owned(), window, cx);
            }
            field
        });
        let target = target.to_owned();
        let changed = cx.subscribe(&input, move |this: &mut Editor, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let next = quote_instruction(&input.read(cx).value());
                if this.shown.as_ref().map(Instruction::text) != next.as_ref().map(Instruction::text) {
                    this.shown = next.clone();
                    QuoteDesk::global(cx).update(cx, |d, cx| d.change_instruction(&target, selection, next, cx));
                }
            }
        });
        Editor { input, shown: p.instruction.clone(), _changed: changed }
    });
    let input = editor.read(cx).input.clone();
    // Dans une autre fenêtre, reprendre le texte déjà masqué. Ne pas déplacer le curseur
    // quand c’est la fenêtre qui fait la saisie.
    if editor.read(cx).shown != p.instruction {
        editor.update(cx, |e, _| e.shown = p.instruction.clone());
        input.update(cx, |field, cx| field.set_value(initial.to_owned(), window, cx));
    }
    let masked = p.instruction.as_ref().map_or(0, Instruction::masked);
    let clear = target.to_owned();
    let active = input.clone();
    let view = div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(div().id("reference-instruction").min_w_0().flex_none().test_support()
            .child(Textarea::new(&input).small().aria_label(label).accessibility_id("reference-instruction")))
        .when(!initial.is_empty() || p.instruction.is_err(), |d| d.child(
            div().flex().flex_wrap().justify_end().items_center().gap(px(4.0))
                .when(masked > 0, |d| d.child(notice("reference-instruction-masked", super::super::attachments::masked_label(masked), th.muted_fg, th).test_support()))
                .child(th_text_button("reference-instruction-clear", tr("Clear instruction", "Effacer la consigne"), true, th)
                    .on_click(move |_, window, cx| {
                        input.update(cx, |field, cx| field.set_value("", window, cx));
                        QuoteDesk::global(cx).update(cx, |d, cx| d.change_instruction(&clear, selection, Ok(Instruction::default()), cx));
                    })
                    .test_support())
        ));
    (view, active)
}
