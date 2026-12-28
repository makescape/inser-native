//! Scripts manuels de la copie confirmée par le journal de la session.

use std::path::Path;
use std::sync::Arc;

use gpui_kit::AppContext as _;
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use inser_agents::harness::{HarnessClient, JournalCall, JournalEvent, harness_client};
use inser_agents::review::terminals::project_actions::{ActionLedger, CREATED_WAIT_MS, ProjectActions, SessionRoots, session_roots};
use inser_core::backend::project_actions::manual::{AddError, ScriptFile};

use super::*;

#[derive(Clone, PartialEq, Eq)]
struct Session {
    id: String,
    project: String,
    epoch: u64,
    bash: bool,
}

fn changed() -> String {
    tr(
        "The session folder is uncertain. Check the session and reopen the editor.",
        "Le dossier de la session est incertain. Vérifie la session puis rouvre l’éditeur.",
    ).into()
}

impl Session {
    fn roots(&self, events: &[JournalEvent]) -> Result<SessionRoots, String> {
        let [event] = events else { return Err(changed()) };
        if event.kind != "task.created" || event.task_id != self.id
            || event.payload.get("repo").and_then(|v| v.as_str()) != Some(self.project.as_str())
            || event.payload.get("inPlace").and_then(|v| v.as_bool()).is_none()
            || event.payload.get("worktree").is_some_and(|v| !v.is_null() && v.as_str().is_none_or(str::is_empty))
        {
            return Err(changed());
        }
        session_roots(&self.project, Some(event))
    }

    async fn confirm(&self, client: HarnessClient, executor: &gpui_kit::BackgroundExecutor) -> Result<SessionRoots, String> {
        let call = JournalCall { limit: 2, kind: Some("task.created".into()), task_id: Some(self.id.clone()), ..Default::default() };
        let reply = if self.bash { client.bash_journal(call) } else { client.journal(call) };
        let deadline = executor.timer(Duration::from_millis(CREATED_WAIT_MS));
        match futures::future::select(reply, deadline).await {
            Either::Left((events, _)) => self.roots(&events?),
            Either::Right(_) => Err(tr(
                "The session log did not respond. Try again.",
                "Le journal de la session n’a pas répondu. Réessaie.",
            ).into()),
        }
    }
}

struct Opened {
    session: Session,
    roots: SessionRoots,
    file: ScriptFile,
}

enum State {
    Reading,
    Refused(String),
    Editing(Arc<Opened>, Option<SaveError>),
    Saving,
    Saved { bash: bool },
    Removed,
}

struct Fields {
    id: String,
    program: String,
    args: String,
}

struct SaveError {
    message: String,
    rejected: Option<Fields>,
}

impl SaveError {
    fn persistent(message: String) -> Self {
        Self { message, rejected: None }
    }
}

impl Fields {
    fn save(self, file: &ScriptFile) -> Result<(), SaveError> {
        file.add(&self.id, &self.program, &arguments(&self.args)).map_err(|error| SaveError {
            message: error.to_string(),
            rejected: matches!(error, AddError::Validation(_)).then_some(self),
        })
    }
}

pub(super) struct ProjectScript {
    id: Entity<InputState>,
    program: Entity<InputState>,
    args: Entity<TextareaState>,
    state: State,
    removing: Option<String>,
    _changes: [Subscription; 3],
}

impl ProjectScript {
    fn fields(&self, cx: &App) -> Fields {
        Fields {
            id: self.id.read(cx).value().to_string(),
            program: self.program.read(cx).value().to_string(),
            args: self.args.read(cx).value().to_string(),
        }
    }
}

fn arguments(input: &str) -> Vec<String> {
    input.lines().map(str::to_owned).collect()
}

fn title() -> &'static str {
    tr("Add project script", "Ajouter un script au projet")
}

fn saved_notice(bash: bool) -> &'static str {
    if bash {
        tr(
            "Script saved. Nothing ran. In Bash sessions, you can’t approve or run project scripts from Inser.",
            "Script enregistré. Rien n’a été lancé. En mode Bash, tu ne peux ni approuver ni lancer ce script depuis Inser.",
        )
    } else {
        tr(
            "Script saved. Nothing ran. In the Terminal tab, review the script and approve it if needed before running it.",
            "Script enregistré. Rien n’a été lancé. Dans l’onglet Terminal, vérifie le script et approuve-le si nécessaire avant de le lancer.",
        )
    }
}

impl SessionPanelView {
    fn script_session(&self, cx: &App) -> Option<Session> {
        let card = self.card.as_ref()?;
        let s = self.store.read(cx);
        let id = &card.task_id;
        if self.task(s) != Some(id.as_str()) || card.epoch != s.epoch || card.bash != s.is_bash()
            || card.waiting_for_folder || card.remote || self.checking_copy(id, cx)
            || s.tasks.get(id)?.state == inser_agents::harness::TaskState::Starting
            || !self.on_this_machine(cx) || inser_agents::catalog::is_side(&s.catalog, id)
        {
            return None;
        }
        Some(Session { id: id.clone(), project: self.project(id, cx)?, epoch: s.epoch, bash: s.is_bash() })
    }

    fn can_edit_script(&self, session: &Session, cx: &App) -> bool {
        let store = self.store.read(cx);
        cfg!(any(target_os = "macos", target_os = "linux"))
            && cx.has_global::<CoreHandle>() && AgentsStore::is_real_harness(cx)
            && store.connected && store.session_connected(&session.id) && !store.switching_harness()
            && store.read_only_service().is_none() && self.script_session(cx).as_ref() == Some(session)
    }

    fn script(&self) -> Option<&ProjectScript> {
        self.card.as_ref()?.script.as_ref()
    }

    // Le champ identifie cette ouverture précise, même après fermeture et réouverture du même fil.
    fn script_state(&mut self, field: &Entity<InputState>, state: State, cx: &mut Context<Self>) {
        if let Some(editor) = self.card.as_mut().and_then(|c| c.script.as_mut()).filter(|e| e.id == *field) {
            editor.removing = None;
            editor.state = state;
            cx.notify();
        }
    }

    fn script_changed(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        if !matches!(event, InputEvent::Change) { return }
        let Some(editor) = self.card.as_mut().and_then(|card| card.script.as_mut()) else { return };
        let State::Editing(_, error) = &mut editor.state else { return };
        // Entrée peut aussi produire Change à texte égal. Seule une vraie modification
        // rend caduc un refus de saisie, jamais un échec du journal ou de l’écriture.
        if let Some(old) = error.as_ref().and_then(|e| e.rejected.as_ref())
            && (editor.id.read(cx).value().as_str() != old.id
                || editor.program.read(cx).value().as_str() != old.program
                || editor.args.read(cx).value().as_str() != old.args)
        {
            *error = None;
            cx.notify();
        }
    }

    fn open_script(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.script_session(cx) else { return };
        let allowed = self.can_edit_script(&session, cx);
        let state = if allowed { State::Reading } else {
            State::Refused(tr(
                "A connected local session with write access on macOS or Linux is required.",
                "Une session locale connectée avec accès en écriture sur macOS ou Linux est nécessaire.",
            ).into())
        };
        let id = cx.new(|cx| InputState::new(window, cx).placeholder("dev"));
        let program = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Name or relative path", "Nom ou chemin relatif")));
        let args = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 4).placeholder("run\ndev"));
        let changes = [
            cx.subscribe(&id, |this, _, event, cx| this.script_changed(event, cx)),
            cx.subscribe(&program, |this, _, event, cx| this.script_changed(event, cx)),
            cx.subscribe(&args, |this, _, event, cx| this.script_changed(event, cx)),
        ];
        let Some(card) = &mut self.card else { return };
        card.script = Some(ProjectScript { id: id.clone(), program, args, state, removing: None, _changes: changes });
        self.scroll.set_offset(Default::default());
        cx.notify();
        if !allowed {
            return;
        }
        id.update(cx, |input, cx| input.focus(window, cx));
        let client = harness_client(cx);
        cx.spawn(async move |this, cx| {
            let result = async {
                let roots = session.confirm(client, cx.background_executor()).await?;
                let valid = this.update(cx, |view, cx| {
                    view.script().is_some_and(|s| s.id == id) && view.can_edit_script(&session, cx)
                }).unwrap_or(false);
                if !valid { return Err(changed()) }
                cx.background_executor().spawn(async move {
                    let file = ScriptFile::open(Path::new(&roots.project), Path::new(&roots.copy), roots.worktree)?;
                    Ok(Opened { session, roots, file })
                }).await
            }.await;
            let _ = this.update(cx, |view, cx| {
                let state = match result {
                    Ok(opened) if view.can_edit_script(&opened.session, cx) => State::Editing(Arc::new(opened), None),
                    Ok(_) => State::Refused(changed()),
                    Err(error) => State::Refused(error),
                };
                view.script_state(&id, state, cx);
            });
        }).detach();
    }

    fn ask_removal(&mut self, field: &Entity<InputState>, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.card.as_mut().and_then(|c| c.script.as_mut()) else { return };
        let State::Editing(opened, error) = &editor.state else { return };
        if editor.id != *field || editor.removing.is_some() || error.as_ref().is_some_and(|e| e.rejected.is_none())
            || !opened.file.manual_runs().any(|name| name == id)
        {
            return;
        }
        editor.removing = Some(id.to_owned());
        self.scroll.set_offset(Default::default());
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub(super) fn cancel_script_removal(&mut self, cx: &mut Context<Self>) -> bool {
        if self.card.as_mut().and_then(|c| c.script.as_mut()).and_then(|e| e.removing.take()).is_none() {
            return false;
        }
        cx.notify();
        true
    }

    fn save_script(&mut self, field: &Entity<InputState>, remove: Option<&str>, cx: &mut Context<Self>) {
        let Some(editor) = self.script() else { return };
        let State::Editing(opened, _) = &editor.state else { return };
        // Un clic issu d'une ancienne ouverture ou d'une confirmation
        // annulée ne vaut ni pour un ajout ni pour un autre identifiant.
        if editor.id != *field || editor.removing.as_deref() != remove { return; }
        let field = field.clone();
        if !self.can_edit_script(&opened.session, cx) {
            self.script_state(&field, State::Refused(changed()), cx);
            return;
        }
        let opened = opened.clone();
        let removal = editor.removing.clone().map(|id| (id, inser_agents::persist::storage(cx)));
        let removing = removal.is_some();
        let fields = editor.fields(cx);
        self.script_state(&field, State::Saving, cx);
        let client = harness_client(cx);
        cx.spawn(async move |this, cx| {
            let result = async {
                if opened.session.confirm(client, cx.background_executor()).await.map_err(SaveError::persistent)? != opened.roots {
                    return Err(SaveError::persistent(changed()));
                }
                let valid = this.update(cx, |view, cx| {
                    view.script().is_some_and(|s| s.id == field) && view.can_edit_script(&opened.session, cx)
                }).unwrap_or(false);
                if !valid { return Err(SaveError::persistent(changed())) }
                let target = opened.clone();
                cx.background_executor().spawn(async move {
                    match removal {
                        Some((id, storage)) => ActionLedger::remove_script(&storage, &target.file, &id).map_err(SaveError::persistent),
                        None => fields.save(&target.file),
                    }
                }).await
            }.await;
            let _ = this.update(cx, |view, cx| {
                let state = match result {
                    Err(error) => State::Editing(opened, Some(error)),
                    Ok(()) => {
                        // Le terminal Bash n'a pas de panneau d'actions à actualiser.
                        if !opened.session.bash && view.can_edit_script(&opened.session, cx) {
                            ProjectActions::global(cx).update(cx, |a, cx| a.open_session(&opened.session.id, cx)).detach();
                        }
                        if removing { State::Removed } else { State::Saved { bash: opened.session.bash } }
                    }
                };
                view.script_state(&field, state, cx);
            });
        }).detach();
    }

    pub(super) fn dismiss_script(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(editor) = self.script() else { return false };
        if !matches!(editor.state, State::Saving) {
            if let Some(card) = &mut self.card {
                card.script = None;
            }
            cx.notify();
        }
        true
    }

    pub(super) fn script_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.script_session(cx)?;
        let me = cx.entity().downgrade();
        let open = self.script().is_some();
        Some(small(
            "agents-sp-script-add".into(),
            if open { Lucide::X } else { Lucide::Plus },
            14.,
            if open { tr("Close script editor", "Fermer l’éditeur de script") } else { title() }.into(),
            move |w, cx| {
                let _ = me.update(cx, |this, cx| {
                    if !this.dismiss_script(cx) {
                        this.open_script(w, cx);
                    }
                });
            },
            cx,
        ))
    }

    pub(super) fn script_form(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.script().is_some() && self.script_session(cx).is_none() {
            self.dismiss_script(cx);
        }
        let editor = self.script()?;
        let t = *cx.tokens();
        let removal = editor.removing.as_deref();
        let heading = SharedString::from(match removal {
            Some(id) => tr_format!("Remove script “{id}”?", "Retirer le script « {id} » ?"),
            None if matches!(editor.state, State::Saving | State::Removed) => tr("Project scripts", "Scripts du projet").to_string(),
            None => title().to_string(),
        });
        let mut body = div()
            .id("agents-sp-script-form")
            .role(gpui_kit::Role::Group)
            .aria_label(heading.clone())
            .flex().flex_none().flex_col().min_w_0().gap(px(4.)).px(px(6.)).py(px(8.))
            .text_role(typography::CAPTION, cx).text_color(t.fg_muted)
            .child(div().text_role(typography::MENU_ITEM, cx).text_color(t.fg).child(heading));
        if removal.is_none() && matches!(editor.state, State::Reading | State::Editing(..)) {
            for (label, input) in [
                (tr("Script ID", "Identifiant du script"), &editor.id),
                (tr("Program", "Programme"), &editor.program),
            ] {
                body = body.child(label).child(inser_ui::field::framed_input(input, typography::INPUT.mono(), cx).small().aria_label(label));
            }
            let label = tr("Arguments (one per line)", "Arguments (un par ligne)");
            body = body.child(label).child(Textarea::new(&editor.args).small().aria_label(label).text_role(typography::INPUT.mono(), cx));
        }
        let (notice, error) = match &editor.state {
            State::Reading => (tr("Checking the folder…", "Vérification du dossier…"), false),
            State::Refused(error) => (error.as_str(), true),
            State::Editing(opened, error) => {
                let path = format!("{}/.inser/actions.json", opened.roots.copy.trim_end_matches('/'));
                body = body.child(div().id("agents-sp-script-path").test_support().role(gpui_kit::Role::Label)
                    .aria_label(SharedString::from(path.clone())).min_w_0().child(path));
                match error {
                    _ if removal.is_some() && (!editor.id.read(cx).value().is_empty()
                        || !editor.program.read(cx).value().is_empty() || !editor.args.read(cx).value().is_empty()) => (tr(
                        "Removing this definition will also discard the unsaved form. Nothing will start or stop. Existing approvals will remain.",
                        "Retirer cette définition effacera aussi la saisie non enregistrée. Rien ne sera lancé ni arrêté. Les accords seront conservés.",
                    ), false),
                    _ if removal.is_some() => (tr(
                        "Only the definition will be removed. Nothing will start or stop. Existing approvals will remain.",
                        "Seule la définition sera retirée. Rien ne sera lancé ni arrêté. Les accords existants seront conservés.",
                    ), false),
                    Some(error) => (error.message.as_str(), true),
                    None => (tr("Manual action. Nothing will run.", "Action manuelle. Rien ne sera lancé."), false),
                }
            }
            State::Saving => (tr("Saving…", "Enregistrement…"), false),
            State::Saved { bash } => (saved_notice(*bash), false),
            State::Removed => (tr(
                "Script removed. Nothing started or stopped. Approvals are unchanged.",
                "Script retiré. Rien n’a été lancé ni arrêté. Les accords restent inchangés.",
            ), false),
        };
        let notice = SharedString::from(notice.to_owned());
        body = body.child(div().id("agents-sp-script-notice").test_support().role(gpui_kit::Role::Label).aria_label(notice.clone())
            .text_color(if error { t.danger } else { t.fg_muted }).child(notice));
        if !matches!(editor.state, State::Saving) {
            let editing = matches!(editor.state, State::Editing(..));
            let confirming = removal.is_some();
            let close = if confirming { tr("Cancel removal", "Annuler le retrait") }
                else if editing { tr("Cancel", "Annuler") } else { tr("Close", "Fermer") };
            let save = if confirming { tr("Confirm removal", "Confirmer le retrait") } else { tr("Add script", "Ajouter le script") };
            let mut buttons = div().flex().flex_wrap().justify_end().items_center().gap(px(6.))
                .child(gpui_kit::base::Button::new(if confirming { "agents-sp-script-cancel-remove" } else { "agents-sp-script-cancel" })
                    .accessibility_label(close).cursor_pointer().rounded(px(6.)).px(px(8.)).py(px(5.))
                    .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                    .hover(move |d| d.bg(t.chrome_hover))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if confirming { this.cancel_script_removal(cx); } else { this.dismiss_script(cx); }
                        w.focus(&this.focus, cx);
                    })).child(close));
            if editing {
                let field = editor.id.clone();
                let selected = editor.removing.clone();
                buttons = buttons.child(gpui_kit::base::Button::new(if confirming { "agents-sp-script-confirm-remove" } else { "agents-sp-script-save" })
                    .accessibility_label(save).cursor_pointer().rounded(px(6.)).px(px(8.)).py(px(5.))
                    .bg(t.fg).text_color(t.raised).hover(|d| d.opacity(0.88))
                    .focus_visible(move |d| d.shadow(inser_ui::primitives::focus_ring_on_fill(t.accent, t.raised)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        w.focus(&this.focus, cx);
                        this.save_script(&field, selected.as_deref(), cx);
                    })).child(save));
            }
            body = body.child(buttons);
            if let State::Editing(opened, error) = &editor.state
                && !confirming && error.as_ref().is_none_or(|e| e.rejected.is_some())
            {
                for id in opened.file.manual_runs() {
                    let label = SharedString::from(tr_format!("Remove script “{id}”…", "Retirer le script « {id} »…"));
                    let field = editor.id.clone();
                    let id = id.to_owned();
                    body = body.child(gpui_kit::base::Button::new(SharedString::from(format!("agents-sp-script-remove-{id}")))
                        .accessibility_label(label.clone()).min_w_0().cursor_pointer().rounded(px(6.)).px(px(8.)).py(px(5.))
                        .text_color(t.fg).hover(move |d| d.bg(t.chrome_hover))
                        .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                        .on_click(cx.listener(move |this, _, w, cx| this.ask_removal(&field, &id, w, cx)))
                        .child(label));
                }
            }
        }
        Some(body.into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inser_core::i18n::{Language, with_language};
    use serde_json::json;

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    impl SessionPanelView {
        // Simuler uniquement la lecture initiale. La vérification à l'enregistrement doit
        // refuser l'hôte simulé, y compris si le formulaire a pu être rempli auparavant.
        pub(in crate::session_panel) fn project_script_loaded_for_test(&mut self, root: &Path, cx: &mut Context<Self>) {
            let session = self.script_session(cx).unwrap();
            let path = root.to_str().unwrap().to_string();
            let roots = SessionRoots { project: path.clone(), copy: path, worktree: false };
            let file = ScriptFile::open(root, root, false).unwrap();
            let field = self.script().unwrap().id.clone();
            self.script_state(&field, State::Editing(Arc::new(Opened { session, roots, file }), None), cx);
        }

        pub(in crate::session_panel) fn project_script_rejected_for_test(
            &mut self,
            values: (&str, &str, &str),
            w: &mut Window,
            cx: &mut Context<Self>,
        ) -> (Entity<InputState>, Entity<InputState>, Entity<TextareaState>) {
            let editor = self.script().unwrap();
            let State::Editing(opened, _) = &editor.state else { panic!("éditeur requis") };
            let field = editor.id.clone();
            let program = editor.program.clone();
            let args = editor.args.clone();
            field.update(cx, |input, cx| input.set_value(values.0.to_string(), w, cx));
            program.update(cx, |input, cx| input.set_value(values.1.to_string(), w, cx));
            args.update(cx, |input, cx| input.set_value(values.2.to_string(), w, cx));
            let error = editor.fields(cx).save(&opened.file).unwrap_err();
            self.script_state(&field, State::Editing(opened.clone(), Some(error)), cx);
            (field, program, args)
        }
    }

    fn session(bash: bool) -> Session {
        Session { id: "session".into(), project: "/projet".into(), epoch: 5, bash }
    }

    #[test]
    fn saved_script_only_points_to_terminal_when_project_actions_are_available() {
        for (language, saved, limit, review) in [
            (Language::French, "Script enregistré. Rien n’a été lancé.", "tu ne peux ni approuver ni lancer", "vérifie le script et approuve-le si nécessaire"),
            (Language::English, "Script saved. Nothing ran.", "you can’t approve or run", "review the script and approve it if needed"),
        ] {
            with_language(language, || {
                let bash = saved_notice(session(true).bash);
                assert!(bash.starts_with(saved) && bash.contains("Bash") && bash.contains(limit) && !bash.contains("Terminal"), "{bash}");
                let kernel = saved_notice(session(false).bash);
                assert!(kernel.starts_with(saved) && kernel.contains("Terminal") && kernel.contains(review) && !kernel.contains("Bash"), "{kernel}");
            });
        }
    }

    fn event(payload: serde_json::Value) -> JournalEvent {
        serde_json::from_value(json!({
            "taskId":"session", "kind":"task.created", "seq":1, "tsMs": 1, "payload":payload
        })).unwrap()
    }

    #[test]
    fn accepts_the_explicit_kernel_and_bash_locations() {
        for bash in [false, true] {
            let copy = if bash { None } else { Some("/projet") };
            let journal = event(json!({"repo":"/projet","inPlace":true,"worktree":copy}));
            let roots = session(bash).roots(&[journal]).unwrap();
            assert_eq!(roots.copy, "/projet");
            assert!(!roots.worktree);
            let journal = event(json!({"repo":"/projet","inPlace":false,"worktree":"/copie"}));
            let roots = session(bash).roots(&[journal]).unwrap();
            assert_eq!(roots.copy, "/copie");
            assert!(roots.worktree);
        }
    }

    #[test]
    fn refuses_an_ambiguous_stale_or_incomplete_journal() {
        let session = session(false);
        assert!(session.roots(&[]).is_err());
        let mut valid = event(json!({"repo":"/projet","inPlace":true}));
        assert!(session.roots(&[valid.clone(), valid.clone()]).is_err());
        valid.task_id = "other".into();
        assert!(session.roots(&[valid]).is_err());
        for payload in [
            json!({"repo":"/autre","inPlace":true}),
            json!({"repo":"/projet","inPlace":false}),
            json!({"repo":"/projet","inPlace":true,"worktree":123}),
            json!({"repo":"/projet","worktree":"/copie"}),
            json!({"truncated":"incomplete"}),
        ] {
            assert!(session.roots(&[event(payload)]).is_err());
        }
    }

    #[test]
    fn passes_one_literal_argument_per_line_without_shell_parsing() {
        assert!(arguments("").is_empty());
        assert_eq!(arguments("run\r\n dev tools \n\n$HOME && *\n"), ["run", " dev tools ", "", "$HOME && *"]);
    }
}
