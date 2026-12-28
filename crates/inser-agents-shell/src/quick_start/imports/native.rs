//! « Reprendre la conversation » depuis un fil importé. L'hôte est interrogé à l'ouverture du fil
//! (lecture seule, sans tour) : la reprise n'est proposée que sur son accord pour cette
//! conversation, ce projet et ce compte. Sinon l'archive reste, avec le motif.

use inser_agents::persist::imports::HostResumeContract;
use inser_agents_ui::widgets::settings_ui::{Button, Tone};

use super::*;

/// Ce que l'hôte a dit du fil ouvert.
#[derive(Default)]
pub(super) enum Native {
    /// Aucune question posée : l'hôte n'annonce rien pour ce fournisseur.
    #[default]
    Unasked,
    Checking,
    Answered(HostResumeContract),
    /// La question elle-même a échoué.
    Failed(String),
}

impl ImportHistoryPanel {
    /// Le compte choisi dans la nouvelle session, par moteur, avant celui des réglages.
    pub fn set_picked_accounts(&mut self, accounts: std::collections::HashMap<String, String>) {
        self.picked_accounts = accounts;
    }

    fn open_entry(&self) -> Option<&ThreadEntry> {
        let open = self.open.as_ref()?;
        self.threads.iter().find(|e| e.provider == open.provider && e.conversation_id == open.conversation_id)
    }

    /// Demande à l'hôte s'il peut poursuivre le fil ouvert. La réponse d'un fil quitté est ignorée.
    pub(super) fn check_native(&mut self, cx: &mut Context<Self>) {
        self.native = Native::Unasked;
        self.native_asked += 1;
        let asked = self.native_asked;
        let Some(entry) = self.open_entry().cloned().filter(|_| !self.fixture) else { return };
        let Some(store) = AgentsStore::try_global(cx) else { return };
        if store.read(cx).native_import_offer(entry.provider) == Err(NativeRefusal::NoHostContract) {
            return;
        }
        self.native = Native::Checking;
        let picked = self.picked_accounts.iter()
            .find(|(engine, _)| inser_agents::model_visibility::same_engine(engine) == entry.provider.key())
            .map(|(_, account)| account.clone());
        let check = store.update(cx, |s, cx| s.check_native_import(&entry, picked.as_deref(), cx));
        cx.spawn(async move |this, cx| {
            let answer = check.await;
            let _ = this.update(cx, |p, cx| {
                if p.native_asked != asked {
                    return;
                }
                p.native = match answer {
                    Ok(contract) => Native::Answered(contract),
                    Err(error) => Native::Failed(error),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Ouvre un brouillon libre dont le premier message poursuivra la conversation.
    fn continue_native(&mut self, cx: &mut Context<Self>) {
        let (Native::Answered(contract), Some(entry)) = (&self.native, self.open_entry()) else { return };
        let (contract, entry) = (contract.clone(), entry.clone());
        if self.running() || self.profile_changed(cx) {
            return;
        }
        match AgentsStore::global(cx).update(cx, |s, cx| s.continue_import(&entry, &contract, cx)) {
            Ok((slot, project)) => cx.emit(ImportPanelEvent::OpenDraft { slot, project }),
            Err(error) => {
                self.notice = Some(Notice::Host(error));
                cx.notify();
            }
        }
    }

    /// Le motif en toutes lettres, puis l'action que l'hôte permet.
    pub(super) fn native_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = *cx.tokens();
        let entry = self.open_entry();
        let (text, color) = match (&self.native, entry) {
            (Native::Checking, _) => (tr("Asking the host about this conversation…", "Vérification de cette conversation par l’hôte…").to_string(), t.fg_muted),
            (Native::Failed(error), _) => (tr_format!("The host could not check this conversation. {error}", "L’hôte n’a pas pu vérifier cette conversation. {error}"), t.diag_error),
            (Native::Answered(contract), Some(entry)) => match native_resume(entry, Some(contract)) {
                NativeResume::Available => (
                    tr(
                        "The host can continue this conversation in a session of its own. The original stays unchanged.",
                        "L’hôte peut poursuivre cette conversation dans une session à lui. L’original reste inchangé.",
                    ).to_string(),
                    t.fg,
                ),
                NativeResume::Unavailable(refusal) => (refusal.label().to_string(), t.fg_muted),
            },
            _ => (NativeRefusal::NoHostContract.label().to_string(), t.fg_muted),
        };
        let ready = matches!((&self.native, entry), (Native::Answered(c), Some(e)) if native_resume(e, Some(c)) == NativeResume::Available);
        let held = match &self.native {
            Native::Answered(contract) => contract.adopted_by()
                .filter(|id| AgentsStore::try_global(cx).is_some_and(|s| s.read(cx).tasks.contains_key(*id)))
                .map(str::to_owned),
            _ => None,
        };
        let again = !ready && held.is_none() && matches!(self.native, Native::Answered(_) | Native::Failed(_));
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(text_line("import-native", text, color, cx))
            .when(ready, |d| d.child(line().child(
                Button::new("import-continue")
                    .tone(Tone::Raised)
                    .icon(Lucide::MessageSquare)
                    .label(tr("Continue the conversation", "Reprendre la conversation"))
                    .description(tr("Opens a draft. Nothing is sent before you send it.", "Ouvre un brouillon. Rien ne part avant ton envoi."))
                    .disabled(self.running())
                    .on_click(cx.listener(|p, _, _, cx| p.continue_native(cx))),
            )))
            .when_some(held, |d, id| d.child(line().child(
                Button::new("import-open-session")
                    .tone(Tone::Raised)
                    .icon(Lucide::MessageSquare)
                    .label(tr("Open the session", "Ouvrir la session"))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        AgentsStore::global(cx).update(cx, |s, cx| s.open_session(&id, false, cx));
                    })),
            )))
            .when(again, |d| d.child(line().child(
                Button::new("import-check-again")
                    .tone(Tone::Ghost)
                    .icon(Lucide::RotateCcw)
                    .label(tr("Check again", "Vérifier de nouveau"))
                    .on_click(cx.listener(|p, _, _, cx| p.check_native(cx))),
            )))
            .into_any_element()
    }

    /// Avant l'import, ce que l'hôte annonce pour les fournisseurs choisis.
    pub(super) fn native_mode(&self, cx: &App) -> &'static str {
        let offered = AgentsStore::try_global(cx).is_some_and(|s| {
            let s = s.read(cx);
            self.sources.iter().any(|source| s.native_import_offer(source.provider).is_ok())
        });
        if offered {
            tr(
                "Same conversation: once imported, open a thread to see whether the host can continue it.",
                "Même conversation : une fois importé, ouvre un fil pour voir si l’hôte peut le poursuivre.",
            )
        } else {
            NativeRefusal::NoHostContract.label()
        }
    }
}
