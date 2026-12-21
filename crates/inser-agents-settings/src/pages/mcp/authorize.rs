//! US38 · Dans la section « Dans les sessions » : autoriser un serveur dans le navigateur,
//! annuler, révoquer, puis prévisualiser un prompt et l'insérer volontairement dans le brouillon
//! de la session choisie. Rien n'est envoyé.
//!
//! Le lien d'autorisation ne s'ouvre que sur le bouton « Ouvrir dans le navigateur » ; il n'est
//! ni affiché en entier, ni copié. Un lien de test (`.invalid`) n'est jamais ouvert. Le texte
//! rendu d'un prompt s'affiche comme contenu externe ; les arguments saisis sont oubliés dès que
//! le formulaire se ferme (autre prompt, autre session, insertion, abandon).

use std::rc::Rc;

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::input::InputEvent;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use inser_agents::harness::{AuthLink, McpPrompt, McpServerStatus, McpStatusKind};
use inser_agents::settings::mcp::auth::{AttemptPhase, McpAuthCapabilities, PreviewPhase};
use inser_agents_ui::widgets::settings_ui::{Button, Tone, pending, row, selectable};
use inser_core::i18n::tr;
use inser_core::tr_format;
use inser_ui::primitives::Lucide;
use inser_ui::typography::{self, Typography as _};
use inser_ui::TokensExt as _;

use super::McpPage;
use super::super::providers::{mono_field, note};
use super::sessions::{SessionButton, session_choices};

/// Ouvre un lien d'autorisation sur geste volontaire ; `false` : rien n'a été ouvert.
pub type LinkOpener = Rc<dyn Fn(&AuthLink, &mut App) -> bool>;

/// Un lien de domaine réservé (`.invalid`) n'est jamais ouvert.
pub fn opens_externally(link: &AuthLink) -> bool {
    !link.reserved_for_tests()
}

/// Le navigateur du système, sauf pour un lien de test.
pub fn system_opener() -> LinkOpener {
    Rc::new(|link, cx| {
        if !opens_externally(link) {
            return false;
        }
        cx.open_url(link.target());
        true
    })
}

/// Le prompt dont le formulaire est ouvert : (session, serveur, nom).
pub(super) type PromptPick = (String, String, String);

fn arg_key(name: &str) -> String {
    format!("arg:{name}")
}

fn prompt_label(p: &McpPrompt) -> String {
    format!("{} · {}", p.server, p.name)
}

impl McpPage {
    /// Les boutons d'autorisation d'un serveur de la session : « Autoriser » quand il en attend
    /// une, « Révoquer » quand il est connecté. Seulement si le harness les annonce.
    pub(super) fn auth_buttons(&self, task: &str, s: &McpServerStatus, caps: McpAuthCapabilities, current: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let slot = self.auth.read(cx).slot(task).cloned().unwrap_or_default();
        let busy = slot.revoking || slot.attempt.as_ref().is_some_and(|a| a.phase.active());
        let mut out = Vec::new();
        let kind = s.status.kind();
        if current && caps.login && matches!(kind, McpStatusKind::NeedsAuth | McpStatusKind::Failed) {
            let (task, id) = (task.to_string(), s.id.clone());
            let label = tr("Authorize in browser", "Autoriser dans le navigateur");
            out.push(
                Button::new(SharedString::from(format!("mcp-auth-start-{}", s.id)))
                    .tone(Tone::Ghost)
                    .icon(Lucide::ArrowUpRight)
                    .label(label)
                    .name(format!("{label} · {}", s.name))
                    .title(tr(
                        "Starts an authorization for this session only. The link opens only when you ask.",
                        "Démarre une autorisation pour cette session seulement. Le lien ne s’ouvre qu’à ta demande.",
                    ))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let (task, id) = (task.clone(), id.clone());
                        this.link_note = None;
                        this.auth.update(cx, |a, cx| a.start(&task, &id, cx)).detach();
                    }))
                    .into_any_element(),
            );
        }
        if current && caps.logout && kind == McpStatusKind::Connected {
            let (task, id) = (task.to_string(), s.id.clone());
            let label = tr("Revoke authorization", "Révoquer l’autorisation");
            out.push(
                Button::new(SharedString::from(format!("mcp-auth-revoke-{}", s.id)))
                    .tone(Tone::Ghost)
                    .icon(Lucide::Unplug)
                    .label(if slot.revoking { tr("Revoking…", "Révocation…") } else { label })
                    .name(format!("{label} · {}", s.name))
                    .title(tr(
                        "Removes the authorization. This is not the same as disconnecting this session.",
                        "Retire l’autorisation. Ce n’est pas la même chose que déconnecter cette session.",
                    ))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let (task, id) = (task.clone(), id.clone());
                        this.auth.update(cx, |a, cx| a.revoke(&task, &id, cx)).detach();
                    }))
                    .into_any_element(),
            );
        }
        out
    }

    /// La tentative en cours ou terminée de la session, puis ses prompts.
    pub(super) fn auth_rows(&mut self, task: &str, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let caps = McpAuthCapabilities::of(self.store.read(cx));
        let slot = self.auth.read(cx).slot(task).cloned().unwrap_or_default();
        let mut rows: Vec<AnyElement> = Vec::new();
        // Une autre session est choisie : le formulaire d'arguments est oublié.
        if self.prompt_pick.as_ref().is_some_and(|(t, _, _)| t != task) {
            self.close_prompt(window, cx);
        }
        if let Some(notice) = &slot.notice {
            rows.push(row().text_color(t.diag_warning).child(selectable("mcp-auth-notice", notice, cx)).into_any_element());
        }
        if let Some(attempt) = &slot.attempt {
            let text = attempt.phase.text();
            let tone = match attempt.phase {
                AttemptPhase::Connected => t.git_added,
                AttemptPhase::Ended(_) => t.diag_warning,
                _ => t.fg_muted,
            };
            let mut line = row()
                .flex_wrap()
                .gap(px(8.0))
                .child(
                    div()
                        .id("mcp-auth-attempt")
                        .role(gpui_kit::Role::Status)
                        .aria_label(tr_format!("{}: {text}", "{} : {text}", attempt.server_name))
                        .min_w_0()
                        .flex_1()
                        .text_role(typography::DESCRIPTION, cx)
                        .text_color(tone)
                        .child(tr_format!("{}: {text}", "{} : {text}", attempt.server_name))
                        .test_support(),
                );
            if let Some(link) = attempt.link() {
                let host = link.host().to_string();
                line = line
                    .child(note(tr_format!("Opens {host}", "Ouvre {host}"), cx))
                    .child(
                        Button::new("mcp-auth-open")
                            .tone(Tone::Raised)
                            .icon(Lucide::ArrowUpRight)
                            .label(tr("Open in browser", "Ouvrir dans le navigateur"))
                            .on_click(cx.listener({
                                let task = task.to_string();
                                move |this, _, _, cx| this.open_link(&task, cx)
                            })),
                    )
                    .child(
                        Button::new("mcp-auth-check")
                            .tone(Tone::Ghost)
                            .icon(Lucide::RefreshCw)
                            .label(tr("Check now", "Vérifier"))
                            .on_click(cx.listener({
                                let task = task.to_string();
                                move |this, _, _, cx| this.auth.update(cx, |a, cx| a.check(&task, cx)).detach()
                            })),
                    );
            }
            if matches!(attempt.phase, AttemptPhase::Starting | AttemptPhase::Waiting) {
                line = line.child(
                    Button::new("mcp-auth-cancel").tone(Tone::Ghost).label(tr("Cancel", "Annuler")).on_click(cx.listener({
                        let task = task.to_string();
                        move |this, _, _, cx| {
                            this.link_note = None;
                            this.auth.update(cx, |a, cx| a.cancel(&task, cx)).detach();
                        }
                    })),
                );
            }
            if !attempt.phase.active() {
                line = line.child(
                    Button::new("mcp-auth-dismiss").tone(Tone::Ghost).label(tr("Close", "Fermer")).on_click(cx.listener({
                        let task = task.to_string();
                        move |this, _, _, cx| this.auth.update(cx, |a, cx| a.dismiss(&task, cx))
                    })),
                );
            }
            rows.push(line.into_any_element());
            if attempt.read_error {
                rows.push(row().child(note(tr("Could not read the authorization state. Check again.", "État de l’autorisation illisible. Vérifie de nouveau."), cx)).into_any_element());
            }
            if let Some(n) = self.link_note.filter(|_| attempt.link().is_some()) {
                rows.push(row().child(div().id("mcp-auth-link-note").role(gpui_kit::Role::Label).aria_label(n).child(note(n, cx)).test_support()).into_any_element());
            }
        }
        rows.extend(self.prompt_rows(task, caps, window, cx));
        rows
    }

    /// Le geste volontaire : seul chemin qui ouvre le lien.
    fn open_link(&mut self, task: &str, cx: &mut Context<Self>) {
        let link = self.auth.read(cx).slot(task).and_then(|s| s.attempt.as_ref()).and_then(|a| a.link().cloned());
        let Some(link) = link else { return };
        let opened = (self.opener)(&link, cx);
        self.link_note = (!opened).then(|| tr("Test link (.invalid): nothing was opened.", "Lien de test (.invalid) : rien n’a été ouvert."));
        cx.notify();
    }

    fn prompt_rows(&mut self, task: &str, caps: McpAuthCapabilities, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let slot = self.auth.read(cx).slot(task).cloned().unwrap_or_default();
        let presence = self.presence.read(cx).slot(task).and_then(|s| s.read.clone());
        let any_connected = presence.as_ref().is_some_and(|r| r.current() && r.servers.iter().any(|s| s.status.kind() == McpStatusKind::Connected));
        let mut rows: Vec<AnyElement> = Vec::new();
        if !caps.prompts || !(any_connected || slot.prompts.is_some() || slot.invalidated.is_some()) {
            return rows;
        }
        let usable = self.auth.read(cx).usable_prompts(task, cx);
        rows.push(
            row()
                .gap(px(8.0))
                .child(div().flex_1().text_color(t.fg).child(tr("Prompts", "Prompts")))
                .child(
                    Button::new("mcp-prompts-read")
                        .tone(Tone::Ghost)
                        .icon(Lucide::RefreshCw)
                        .label(if slot.prompts_loading { tr("Reading…", "Lecture…") } else { tr("Read prompts", "Lire les prompts") })
                        .disabled(slot.prompts_loading)
                        .on_click(cx.listener({
                            let task = task.to_string();
                            move |this, _, w, cx| {
                                this.close_prompt(w, cx);
                                this.auth.update(cx, |a, cx| a.load_prompts(&task, cx)).detach();
                            }
                        })),
                )
                .into_any_element(),
        );
        if let Some(why) = slot.invalidated {
            let text = why.text();
            rows.push(row().child(div().id("mcp-prompts-invalidated").role(gpui_kit::Role::Label).aria_label(text.clone()).child(note(text, cx)).test_support()).into_any_element());
        }
        if slot.prompts_unsupported {
            rows.push(pending(tr("This harness does not list prompts for a session.", "Ce harness ne liste pas les prompts d’une session."), cx));
        }
        if let Some(e) = &slot.prompts_error {
            rows.push(row().text_color(t.diag_error).child(selectable("mcp-prompts-error", e, cx)).into_any_element());
        }
        if slot.prompts.is_some() && usable.is_empty() {
            rows.push(pending(tr("No prompt offered by the connected servers.", "Aucun prompt proposé par les serveurs connectés."), cx));
        }
        // Le prompt choisi a disparu de la liste utilisable : son formulaire se ferme.
        if self.prompt_pick.as_ref().is_some_and(|(_, s, n)| !usable.iter().any(|p| &p.server == s && &p.name == n)) {
            self.close_prompt(window, cx);
        }
        if !usable.is_empty() {
            rows.push(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .children(usable.iter().enumerate().map(|(i, p)| {
                        let on = self.prompt_pick.as_ref().is_some_and(|(_, s, n)| s == &p.server && n == &p.name);
                        let label = prompt_label(p);
                        let pick = (task.to_string(), p.server.clone(), p.name.clone());
                        Button::new(SharedString::from(format!("mcp-prompt-pick-{i}")))
                            .tone(if on { Tone::Raised } else { Tone::Ghost })
                            .label(label.clone())
                            .name(if on { tr_format!("{label}, selected", "{label}, choisi") } else { label.clone() })
                            .when_some(p.description.clone().filter(|d| !d.trim().is_empty()), |b, d| b.title(d))
                            .on_click(cx.listener(move |this, _, w, cx| this.pick_prompt(pick.clone(), w, cx)))
                            .into_any_element()
                    }))
                    .into_any_element(),
            );
        }
        let Some(prompt) = self.prompt_pick.as_ref().and_then(|(_, s, n)| usable.iter().find(|p| &p.server == s && &p.name == n)).cloned() else {
            if let Some(done) = &self.inserted {
                rows.push(row().child(div().id("mcp-prompt-inserted").role(gpui_kit::Role::Status).aria_label(done.clone()).text_role(typography::DESCRIPTION, cx).text_color(t.git_added).child(done.clone()).test_support()).into_any_element());
            }
            return rows;
        };
        // Le formulaire d'arguments.
        let mut form = div().flex().flex_col().gap(px(8.0)).px(px(14.0)).py(px(8.0));
        for a in &prompt.arguments {
            let input = self.prompt_fields.get(&arg_key(&a.name), None, false, |s| s.placeholder(a.name.clone()), Self::on_prompt_field, window, cx);
            let label = if a.required { tr_format!("{}, required", "{}, obligatoire", a.name) } else { tr_format!("{}, optional", "{}, facultatif", a.name) };
            form = form.child(
                div()
                    .id(SharedString::from(format!("mcp-prompt-arg-{}", a.name)))
                    .role(gpui_kit::Role::Group)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().w(px(160.0)).flex_none().truncate().text_role(typography::DESCRIPTION, cx).text_color(t.fg_muted).child(label))
                    .child(mono_field(&input, window, cx).flex_1())
                    .when_some(a.description.clone().filter(|d| !d.trim().is_empty()), |d, desc| d.child(note(desc, cx)))
                    .test_support(),
            );
        }
        if let Some(e) = &slot.form_error {
            form = form.child(div().id("mcp-prompt-form-error").role(gpui_kit::Role::Label).aria_label(e.clone()).text_role(typography::DESCRIPTION, cx).text_color(t.diag_warning).child(e.clone()).test_support());
        }
        let rendering = slot.preview.as_ref().is_some_and(|p| p.phase == PreviewPhase::Rendering);
        form = form.child(
            div()
                .flex()
                .justify_end()
                .gap(px(6.0))
                .child(Button::new("mcp-prompt-close").tone(Tone::Ghost).label(tr("Close", "Fermer")).on_click(cx.listener({
                    let task = task.to_string();
                    move |this, _, w, cx| {
                        this.auth.update(cx, |a, cx| a.discard(&task, cx));
                        this.close_prompt(w, cx);
                    }
                })))
                .child(
                    Button::new("mcp-prompt-preview")
                        .tone(Tone::Raised)
                        .label(if rendering { tr("Rendering…", "Rendu…") } else { tr("Preview text", "Prévisualiser le texte") })
                        .disabled(rendering)
                        .on_click(cx.listener({
                            let (task, prompt) = (task.to_string(), prompt.clone());
                            move |this, _, _, cx| this.preview_prompt(&task, &prompt, cx)
                        })),
                ),
        );
        rows.push(form.into_any_element());
        // L'aperçu : contenu externe, jamais une commande.
        if let Some(preview) = &slot.preview {
            match &preview.phase {
                PreviewPhase::Rendering => rows.push(pending(tr("Rendering the prompt…", "Rendu du prompt…"), cx)),
                PreviewPhase::Failed(e) => rows.push(row().text_color(t.diag_error).child(selectable("mcp-prompt-failed", e, cx)).into_any_element()),
                PreviewPhase::Ready(text) => {
                    let choice = session_choices(self.store.read(cx)).into_iter().find(|c| c.id == task);
                    let session = choice.as_ref().map_or_else(|| task.to_string(), |c| c.label());
                    let caption = tr_format!(
                        "External text from {}. It is not a command and is not sent.",
                        "Texte externe de {}. Ce n’est pas une commande et il n’est pas envoyé.",
                        preview.server
                    );
                    let insert = tr_format!("Insert into the draft of {session}", "Insérer dans le brouillon de {session}");
                    rows.push(
                        div()
                            .id("mcp-prompt-preview-area")
                            .role(gpui_kit::Role::Group)
                            .aria_label(caption.clone())
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .px(px(14.0))
                            .py(px(8.0))
                            .child(note(caption, cx))
                            .child(
                                div()
                                    .id("mcp-prompt-text")
                                    .role(gpui_kit::Role::Label)
                                    .aria_label(text.clone())
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(t.hairline)
                                    .px(px(10.0))
                                    .py(px(8.0))
                                    .text_role(typography::DESCRIPTION, cx)
                                    .text_color(t.fg)
                                    .child(selectable("mcp-prompt-text-select", text, cx))
                                    .test_support(),
                            )
                            .child(
                                // Trop étroit pour les deux : le bouton d'insertion passe à la
                                // ligne, « Écarter » reste entier.
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .justify_end()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(Button::new("mcp-prompt-discard").tone(Tone::Ghost).label(tr("Discard", "Écarter")).on_click(cx.listener({
                                        let task = task.to_string();
                                        move |this, _, _, cx| this.auth.update(cx, |a, cx| a.discard(&task, cx))
                                    })))
                                    .child({
                                        let hint = tr("Adds the text after your draft. Nothing is sent.", "Ajoute le texte après ton brouillon. Rien n’est envoyé.");
                                        let on_click = cx.listener({
                                            let (task, session) = (task.to_string(), session.clone());
                                            move |this, _, w, cx| this.insert_prompt(&task, &session, w, cx)
                                        });
                                        match choice {
                                            // La session sur deux lignes, sous l'amorce.
                                            Some(choice) => SessionButton::new("mcp-prompt-insert", "mcp-prompt-insert", choice, insert, on_click)
                                                .lead(tr("Insert into the draft of", "Insérer dans le brouillon de"))
                                                .raised(true)
                                                .hint(hint)
                                                .into_element(),
                                            // Session disparue : son identifiant, comme avant.
                                            None => Button::new("mcp-prompt-insert").tone(Tone::Raised).label(insert.clone()).name(insert).title(hint).on_click(on_click).into_any_element(),
                                        }
                                    }),
                            )
                            .test_support()
                            .into_any_element(),
                    );
                }
            }
        }
        rows
    }

    fn on_prompt_field(&mut self, _key: &str, ev: &InputEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if let InputEvent::Change = ev {
            cx.notify();
        }
    }

    pub(super) fn pick_prompt(&mut self, pick: PromptPick, window: &mut Window, cx: &mut Context<Self>) {
        let task = pick.0.clone();
        self.close_prompt(window, cx);
        self.auth.update(cx, |a, cx| a.discard(&task, cx));
        self.prompt_pick = Some(pick);
        self.inserted = None;
        cx.notify();
    }

    /// Ferme le formulaire : les arguments saisis sont vidés puis oubliés.
    pub(super) fn close_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_fields.drop_prefix("arg:", window, cx);
        self.prompt_pick = None;
        cx.notify();
    }

    pub(super) fn preview_prompt(&mut self, task: &str, prompt: &McpPrompt, cx: &mut Context<Self>) {
        let values: Vec<(String, String)> = prompt.arguments.iter().map(|a| (a.name.clone(), self.prompt_fields.value(&arg_key(&a.name), cx))).collect();
        self.inserted = None;
        let (server, name) = (prompt.server.clone(), prompt.name.clone());
        let task = task.to_string();
        self.auth.update(cx, |a, cx| a.render(&task, &server, &name, values, cx)).detach();
    }

    /// Le geste volontaire « Insérer » : le texte rejoint le brouillon de la session, rien ne part.
    pub(super) fn insert_prompt(&mut self, task: &str, session: &str, window: &mut Window, cx: &mut Context<Self>) {
        let task = task.to_string();
        match self.auth.update(cx, |a, cx| a.insert(&task, cx)) {
            Ok(()) => {
                self.close_prompt(window, cx);
                self.inserted = Some(tr_format!("Inserted into the draft of {session}. Nothing was sent.", "Inséré dans le brouillon de {session}. Rien n’a été envoyé."));
            }
            Err(e) => self.inserted = Some(e),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lien_de_test_jamais_ouvert() {
        let test = AuthLink::read("https://auth.fixture.invalid/authorize?state=x").unwrap();
        assert!(!opens_externally(&test));
        let real = AuthLink::read("https://auth.example.com/authorize").unwrap();
        assert!(opens_externally(&real));
    }

    mod rendu {
        use std::cell::RefCell;
        use std::rc::Rc;

        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{Entity, SharedString, TestAppContext, VisualTestContext};
        use inser_agents::compose::drafts::{Draft, DraftsStore};
        use inser_agents::harness::mock::{MockHarness, MockOptions};
        use inser_agents::harness::{HarnessClient, HarnessTransport as _, McpStatus, McpStatusKind, TaskState, TaskView, set_harness_client};
        use inser_agents::settings::mcp::auth::{AttemptEnd, AttemptPhase, McpAuth};
        use inser_agents::settings::mcp::auth_fixture::{AuthFixture, FIXTURE_ID};
        use inser_agents::settings::mcp::fixture::{PresenceFixture, server};
        use inser_agents::store::{AgentsStore, HarnessLink};
        use inser_core::i18n::{Language, with_language};
        use serde_json::Value;

        use super::super::super::McpPage;
        use crate::test_support::fresh;

        const A: &str = "desk-1795940000000-aaaaaa";
        const B: &str = "desk-1795941000000-bbbbbb";
        const DRAFT: &str = "Mon brouillon déjà commencé";

        fn task(id: &str, repo: &str) -> TaskView {
            TaskView {
                task_id: id.into(),
                repo: repo.into(),
                engine: "claude".into(),
                account: Some("compte-1".into()),
                instance: "claude".into(),
                isolation: None,
                state: TaskState::Idle,
                error: None,
            }
        }

        fn settle(cx: &mut VisualTestContext) {
            for _ in 0..4 {
                cx.run_until_parked();
                cx.update(|w, _| w.refresh());
                cx.run_until_parked();
            }
        }

        struct Fixture {
            store: Entity<AgentsStore>,
            page: Entity<McpPage>,
            mock: MockHarness,
            auth_fixture: AuthFixture,
            opened: Rc<RefCell<Vec<String>>>,
            vcx: VisualTestContext,
        }

        /// La fixture rendable US38 du coordinateur : la page MCP avec deux sessions (A, B), le
        /// serveur synthétique `fixture` à autoriser dans chacune, `docs` en attente dans A, des
        /// brouillons commencés, et un ouvreur de liens qui n'ouvre rien (il note l'hôte).
        fn auth_page(cx: &mut TestAppContext) -> Fixture {
            let store = fresh(cx);
            let mock = MockHarness::new(MockOptions { plan_decision: true, ..MockOptions::instant() });
            cx.update(|cx| set_harness_client(cx, Some(HarnessClient::new(mock.clone()))));
            let presence = PresenceFixture::install(&mock, &[(A, vec![server("docs", McpStatus::Pending)]), (B, vec![])]);
            let auth_fixture = AuthFixture::install(&mock, &presence, &[A, B]);
            let methods: Vec<String> = serde_json::from_value(MockHarness::block_on(mock.call("harness_methods", Value::Null)).unwrap()).unwrap();
            store.update(cx, |s, cx| {
                s.connected = true;
                s.link = HarnessLink::Ready;
                s.harness_methods = Some(methods.into_iter().collect());
                s.tasks.insert(A.into(), task(A, "/projets/a"));
                s.tasks.insert(B.into(), task(B, "/projets/b"));
                cx.notify();
            });
            cx.update(|cx| {
                DraftsStore::global(cx).update(cx, |d, cx| {
                    d.save_delay = std::time::Duration::ZERO;
                    d.loaded = true;
                    d.set_draft(A, Draft::text(DRAFT), cx);
                });
                McpAuth::global(cx).update(cx, |a, _| a.set_poll(None));
            });
            let (page, vcx) = cx.add_window_view(McpPage::new);
            let mut vcx = vcx.clone();
            // Toute la page tient dans la fenêtre : la section des sessions est en bas.
            vcx.simulate_resize(gpui_kit::size(gpui_kit::px(1280.0), gpui_kit::px(4000.0)));
            let opened: Rc<RefCell<Vec<String>>> = Rc::default();
            let seen = opened.clone();
            page.update(&mut vcx, |p, _| {
                p.opener = Rc::new(move |link, _| {
                    seen.borrow_mut().push(link.host().to_string());
                    false
                })
            });
            settle(&mut vcx);
            mock.clear_calls();
            Fixture { store, page, mock, auth_fixture, opened, vcx }
        }

        fn click(f: &mut Fixture, id: &str) {
            let id = id.to_string();
            f.vcx.update(|w, cx| {
                w.render_frame(cx);
                w.click(SharedString::from(id), cx);
            });
            settle(&mut f.vcx);
        }

        fn label(f: &mut Fixture, id: &str) -> Option<String> {
            let id = id.to_string();
            f.vcx.update(|w, cx| {
                w.render_frame(cx);
                w.try_find(SharedString::from(id)).and_then(|e| e.label().map(str::to_string))
            })
        }

        fn present(f: &mut Fixture, id: &str) -> bool {
            let id = id.to_string();
            f.vcx.update(|w, cx| {
                w.render_frame(cx);
                w.try_find(SharedString::from(id)).is_some()
            })
        }

        fn phase(f: &mut Fixture) -> Option<AttemptPhase> {
            let auth = f.page.read_with(&f.vcx, |p, _| p.auth.clone());
            auth.read_with(&f.vcx, |a, _| a.slot(A).and_then(|s| s.attempt.as_ref()).map(|t| t.phase))
        }

        fn kind(f: &mut Fixture) -> Option<McpStatusKind> {
            let presence = f.page.read_with(&f.vcx, |p, _| p.presence.clone());
            presence.read_with(&f.vcx, |p, _| p.slot(A)?.read.as_ref()?.server(FIXTURE_ID).map(|s| s.status.kind()))
        }

        fn draft(f: &mut Fixture) -> String {
            f.vcx.update(|_, cx| DraftsStore::global(cx).read(cx).draft(A).text)
        }

        /// SC-038 rendu, par les boutons accessibles : autoriser, ouvrir le lien sur geste
        /// (jamais tout seul, lien de test non ouvert), annuler, reprendre, terminer, lire le
        /// prompt, refuser sans l'argument obligatoire, prévisualiser, insérer sans envoi, révoquer.
        #[gpui_kit::test]
        fn parcours_rendu_autorisation_et_prompt(cx: &mut TestAppContext) {
            let mut f = auth_page(cx);
            f.page.update(&mut f.vcx, |p, cx| p.pick_session(A.into(), cx));
            settle(&mut f.vcx);
            let start = format!("mcp-auth-start-{FIXTURE_ID}");
            assert_eq!(label(&mut f, &start).as_deref(), Some("Authorize in browser · fixture"));
            click(&mut f, &start);
            assert_eq!(f.mock.calls_to("harness_mcp_login").len(), 1);
            assert_eq!(phase(&mut f), Some(AttemptPhase::Waiting));
            assert!(label(&mut f, "mcp-auth-attempt").unwrap().contains("Waiting"));
            assert!(f.opened.borrow().is_empty(), "aucune ouverture sans geste");
            click(&mut f, "mcp-auth-open");
            assert_eq!(*f.opened.borrow(), ["auth.fixture.invalid"]);
            // Annuler : le serveur reste à autoriser, le lien disparaît.
            click(&mut f, "mcp-auth-cancel");
            assert_eq!(phase(&mut f), Some(AttemptPhase::Ended(AttemptEnd::Cancelled)));
            assert!(!present(&mut f, "mcp-auth-open"));
            assert_eq!(kind(&mut f), Some(McpStatusKind::NeedsAuth));
            // Reprendre, puis terminer dans le « navigateur » (le double).
            click(&mut f, "mcp-auth-dismiss");
            click(&mut f, &start);
            f.auth_fixture.complete(2);
            click(&mut f, "mcp-auth-check");
            assert_eq!(phase(&mut f), Some(AttemptPhase::Connected));
            assert_eq!(kind(&mut f), Some(McpStatusKind::Connected));
            assert_eq!(label(&mut f, "mcp-prompt-pick-0").as_deref(), Some("fixture · hello"));
            click(&mut f, "mcp-prompt-pick-0");
            assert_eq!(label(&mut f, "mcp-prompt-arg-topic").as_deref(), Some("topic, required"));
            assert_eq!(label(&mut f, "mcp-prompt-arg-tone").as_deref(), Some("tone, optional"));
            // Sans l'argument obligatoire : refus nommé, aucun appel.
            f.mock.clear_calls();
            click(&mut f, "mcp-prompt-preview");
            assert!(f.mock.calls_to("harness_mcp_prompt").is_empty());
            assert!(label(&mut f, "mcp-prompt-form-error").unwrap().contains("topic"));
            f.page.update_in(&mut f.vcx, |p, w, cx| p.prompt_fields.set("arg:topic", "oranges", w, cx));
            click(&mut f, "mcp-prompt-preview");
            assert_eq!(f.mock.calls_to("harness_mcp_prompt")[0]["arguments"], serde_json::json!({"topic": "oranges"}));
            assert!(label(&mut f, "mcp-prompt-preview-area").unwrap().contains("not a command"));
            assert!(present(&mut f, "mcp-prompt-text"));
            assert_eq!(draft(&mut f), DRAFT, "l'aperçu ne touche pas le brouillon");
            assert_eq!(label(&mut f, "mcp-prompt-insert").as_deref(), Some("Insert into the draft of Untitled session · a · aaaaaa"));
            click(&mut f, "mcp-prompt-insert");
            assert_eq!(draft(&mut f), format!("{DRAFT}\n\nRead oranges locally."));
            assert!(label(&mut f, "mcp-prompt-inserted").unwrap().contains("Nothing was sent"));
            assert!(f.store.read_with(&f.vcx, |s, _| s.queues.get(A).is_none_or(|q| q.items.is_empty())));
            // Les arguments saisis sont oubliés avec le formulaire.
            assert_eq!(f.page.read_with(&f.vcx, |p, cx| p.prompt_fields.value("arg:topic", cx)), "");
            // Révoquer : relu à autoriser, plus de prompt.
            click(&mut f, &format!("mcp-auth-revoke-{FIXTURE_ID}"));
            assert_eq!(f.mock.calls_to("harness_mcp_logout").len(), 1);
            assert_eq!(kind(&mut f), Some(McpStatusKind::NeedsAuth));
            assert!(!present(&mut f, "mcp-prompt-pick-0"));
            assert!(present(&mut f, "mcp-prompts-invalidated"));
            assert!(f.mock.calls().iter().all(|(m, _)| m.starts_with("harness_mcp_")), "{:?}", f.mock.calls());
        }

        /// Jusqu'à l'aperçu d'un prompt dans A, prêt à insérer.
        fn preview_in_a(f: &mut Fixture) {
            f.page.update(&mut f.vcx, |p, cx| p.pick_session(A.into(), cx));
            settle(&mut f.vcx);
            click(f, &format!("mcp-auth-start-{FIXTURE_ID}"));
            f.auth_fixture.complete(1);
            click(f, "mcp-auth-check");
            click(f, "mcp-prompt-pick-0");
            f.page.update_in(&mut f.vcx, |p, w, cx| p.prompt_fields.set("arg:topic", "oranges", w, cx));
            click(f, "mcp-prompt-preview");
        }

        /// US86 (DEV-INS-122), décision « deux lignes » : le bouton d'insertion nomme la session
        /// comme le choix de session (amorce, titre, puis « projet · suffixe »), FR et EN, aux
        /// largeurs réelles. Le suffixe reste entier dans le bouton, le début du titre se lit,
        /// « Écarter » reste entier, à part, et cliquable ; le nom accessible est entier.
        #[gpui_kit::test]
        fn insertion_sur_deux_lignes_aux_largeurs_reelles(cx: &mut TestAppContext) {
            use super::super::super::sessions::tests::rendu::{ACCENTED, LONG_PROJECT, WIDTHS, natural, only, resize, title_200, two_lines, within};
            use inser_ui::tokens::Density;
            let long_project = format!("/home/dev/src/{LONG_PROJECT}");
            let project_80: String = "projet-tres-long-".chars().cycle().take(80).collect();
            let cases = [
                (Some("API A".to_string()), long_project.clone()),
                (Some(title_200()), long_project.clone()),
                (Some(ACCENTED.to_string()), format!("/tmp/{project_80}")),
                (None, "/projets/a".to_string()),
            ];
            let mut last = None;
            for (title, repo) in cases {
                // Le dépôt fait partie du propriétaire de l'aperçu : chaque cas part d'une page
                // neuve, la session déjà posée.
                let mut f = auth_page(cx);
                f.store.update(&mut f.vcx, |s, cx| {
                    s.catalog = inser_agents::catalog::set_title(&s.catalog, A, title.as_deref());
                    s.tasks.insert(A.into(), task(A, &repo));
                    cx.notify();
                });
                preview_in_a(&mut f);
                resize(&mut f.vcx, Density::Standard, 1280.0);
                let wide = natural(&mut f.vcx, "mcp-prompt-insert", A);
                let leads = [Language::French, Language::English].map(|l| with_language(l, || only(&mut f.vcx, &format!("mcp-prompt-insert-lead-{A}")).size.width));
                let project = repo.rsplit('/').next().unwrap().to_string();
                for (lang, lead, untitled, discard, lead_w) in [
                    (Language::French, "Insérer dans le brouillon de", "Session sans titre", "Écarter", leads[0]),
                    (Language::English, "Insert into the draft of", "Untitled session", "Discard", leads[1]),
                ] {
                    for (density, width) in WIDTHS {
                        with_language(lang, || {
                            resize(&mut f.vcx, density, width);
                            let what = format!("{lang:?} {density:?} {width} {title:?} {project}");
                            let area = only(&mut f.vcx, "mcp-prompt-preview-area");
                            assert!((area.size.width - gpui_kit::px(width)).abs() < gpui_kit::px(0.5), "{what} : {area:?}");
                            // Titre mesuré à 1 280 px en anglais : seul le titre sans titre change avec la langue.
                            let wide = if title.is_none() { (gpui_kit::px(20.0), wide.1) } else { wide };
                            let b = two_lines(&mut f.vcx, "mcp-prompt-insert", "mcp-prompt-insert", A, title.is_some().then_some(wide), &what);
                            let lead_b = only(&mut f.vcx, &format!("mcp-prompt-insert-lead-{A}"));
                            let title_b = only(&mut f.vcx, &format!("mcp-prompt-insert-title-{A}"));
                            assert!(within(lead_b, b) && lead_b.bottom() <= title_b.top() + gpui_kit::px(0.5), "{what} : amorce {lead_b:?} au-dessus du titre {title_b:?}");
                            assert!((lead_b.size.width - lead_w).abs() < gpui_kit::px(0.5), "{what} : amorce coupée {lead_b:?}, attendu {lead_w:?}");
                            assert!(within(b, area), "{what} : bouton {b:?} hors de l'aperçu {area:?}");
                            let back = only(&mut f.vcx, "mcp-prompt-discard");
                            assert!(within(back, area) && back.size.width > gpui_kit::px(30.0), "{what} : « {discard} » {back:?} dans {area:?}");
                            let apart = back.right() <= b.left() || back.bottom() <= b.top() || b.bottom() <= back.top();
                            assert!(apart, "{what} : « {discard} » {back:?} chevauche {b:?}");
                            let session = format!("{} · {project} · aaaaaa", title.clone().unwrap_or_else(|| untitled.to_string()));
                            assert_eq!(label(&mut f, "mcp-prompt-insert"), Some(format!("{lead} {session}")), "{what}");
                            assert_eq!(label(&mut f, "mcp-prompt-discard").as_deref(), Some(discard), "{what}");
                        });
                    }
                }
                last = Some(f);
            }
            let mut f = last.unwrap();
            // À 268 px, « Écarter » reste cliquable : l'aperçu se ferme, rien n'est inséré.
            resize(&mut f.vcx, Density::Comfortable, 268.0);
            click(&mut f, "mcp-prompt-discard");
            assert!(!present(&mut f, "mcp-prompt-insert"));
            assert_eq!(draft(&mut f), DRAFT);
            // Et l'insertion, à la même largeur, insère et nomme la session entière.
            click(&mut f, "mcp-prompt-preview");
            click(&mut f, "mcp-prompt-insert");
            assert_eq!(draft(&mut f), format!("{DRAFT}\n\nRead oranges locally."));
            assert_eq!(label(&mut f, "mcp-prompt-inserted").as_deref(), Some("Inserted into the draft of Untitled session · a · aaaaaa. Nothing was sent."));
        }

        /// U86-A02 (revue RU86-R01, constat 2), repris : la confirmation d'insertion nomme la
        /// session A (titrée par sa première consigne) ; choisir B la vide, en anglais et en
        /// français. Rechoisir A ne la fait pas revenir ; rechoisir la session déjà choisie ne
        /// la vide pas.
        #[gpui_kit::test]
        fn confirmation_d_insertion_vide_au_changement_de_session(cx: &mut TestAppContext) {
            use inser_agents::harness::Entry;
            use inser_agents::store::TaskLog;
            const SECRET: &str = "Consigne privée de A : clé 42";
            let mut f = auth_page(cx);
            let first: Entry =
                serde_json::from_value(serde_json::json!({"seq": 1, "tsMs": 0, "role": "user", "content": [{"type": "text", "text": SECRET}]})).unwrap();
            f.store.update(&mut f.vcx, |s, cx| {
                s.logs.insert(A.into(), TaskLog { entries: vec![first], delta: None, loaded: true });
                cx.notify();
            });
            preview_in_a(&mut f);
            click(&mut f, "mcp-prompt-insert");
            let done = label(&mut f, "mcp-prompt-inserted").expect("confirmation dans A");
            assert!(done.contains(SECRET), "{done}");
            click(&mut f, &format!("mcp-session-pick-{A}"));
            assert!(label(&mut f, "mcp-prompt-inserted").is_some_and(|l| l.contains(SECRET)));
            let start = format!("mcp-auth-start-{FIXTURE_ID}");
            click(&mut f, &format!("mcp-session-pick-{B}"));
            click(&mut f, &start);
            f.auth_fixture.complete(2);
            click(&mut f, "mcp-auth-check");
            assert!(present(&mut f, "mcp-prompt-pick-0"), "B propose ses prompts");
            for lang in [Language::English, Language::French] {
                with_language(lang, || {
                    assert_eq!(label(&mut f, "mcp-prompt-inserted"), None, "{lang:?} : la confirmation de A sous B");
                });
            }
            click(&mut f, &format!("mcp-session-pick-{A}"));
            assert_eq!(label(&mut f, "mcp-prompt-inserted"), None);
        }

        /// Libellés FR et EN distincts pour les boutons d'autorisation et d'insertion.
        #[gpui_kit::test]
        fn libelles_fr_en(cx: &mut TestAppContext) {
            let mut f = auth_page(cx);
            f.page.update(&mut f.vcx, |p, cx| p.pick_session(A.into(), cx));
            settle(&mut f.vcx);
            let start = format!("mcp-auth-start-{FIXTURE_ID}");
            let en = label(&mut f, &start);
            let fr = with_language(Language::French, || label(&mut f, &start));
            assert_eq!(en.as_deref(), Some("Authorize in browser · fixture"));
            assert_eq!(fr.as_deref(), Some("Autoriser dans le navigateur · fixture"));
        }
    }
}
