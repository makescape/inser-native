//! Réglages du canal SSH et commandes du seul fil associé.
use super::{Action, HarnessKind, Ssh, Phase, Session, View, draft};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Role,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use inser_agents::harness::ssh;
use inser_agents::persist::storage;
use inser_agents_ui::widgets::settings_ui::{Button, Tone, field, group, row, section};
use inser_core::{i18n::tr, tr_format};
use inser_ui::{TokensExt as _, typography::{self, Typography as _}};
use crate::controls::segmented;

fn status(phase: Phase) -> &'static str {
    match phase {
        Phase::Empty => tr("Ready for a new session", "Prêt pour une nouvelle session"),
        Phase::Starting => tr("Checking admission…", "Vérification du départ…"),
        Phase::Running => tr("Working on the server…", "En cours sur le serveur…"),
        Phase::Waiting => tr("An answer is needed on the server", "Réponse attendue sur le serveur"),
        Phase::Idle => tr("Ready for a follow-up", "Prêt à poursuivre"),
        Phase::Resumable => tr("Session closed · ready to resume", "Session fermée · reprise possible"),
        Phase::Closed => tr("Session closed", "Session fermée"),
        Phase::Failed => tr("Session failed", "Échec de la session"),
        Phase::Uncertain => tr("Receipt missing. Refresh before continuing.", "Reçu manquant. Actualise avant de continuer."),
    }
}

fn label(title: &'static str) -> Button {
    Button::new(title).name(title).label(title)
}

impl Render for Ssh {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reveal = inser_agents_ui::ssh::take_request(window, cx);
        if reveal && !self.expanded {
            self.ssh_open(cx);
        }
        let rows = self.ssh_rows(window, cx);
        section(
            "agents-application-ssh",
            tr("Linux server over SSH", "Serveur Linux par SSH"),
            None,
            false,
            group(rows, cx),
            cx,
        )
        .when(reveal, |d| d.relative().child(crate::reveal::here(px(8.0))))
    }
}

impl Ssh {
    fn ssh_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *cx.tokens();
        let mut rows = Vec::new();
        if !self.expanded {
            let open = tr("Set up SSH", "Configurer SSH");
            rows.push(row().flex_wrap()
                .child(div().flex_1().min_w(px(170.0)).text_color(t.fg_soft).child(tr(
                    "Use a project and an agent on a Linux server. Local sessions stay here.",
                    "Travaille avec un projet et un agent sur un serveur Linux. Tes sessions locales restent ici.",
                )))
                .child(Button::new("ssh-open").name(open).label(open)
                    .on_click(cx.listener(|page, _, _, cx| page.ssh_open(cx))))
                .into_any_element());
            return rows;
        }
        if let Some(session) = self.session.clone() {
            self.ssh_session(&session, &mut rows, window, cx);
        } else if self.busy {
            rows.push(row().flex_wrap()
                .child(div().flex_1().child(tr("Checking host and package…", "Vérification de l’hôte et du paquet…")))
                .child(label(tr("Cancel", "Annuler")).on_click(cx.listener(|page, _, _, cx| page.ssh_close(cx))))
                .into_any_element());
        } else {
            self.ssh_form(&mut rows, window, cx);
        }
        if let Some(error) = &self.error {
            rows.push(row().child(div().flex_1().min_w_0().id("ssh-error").role(Role::Status)
                .aria_label(error.clone()).text_color(t.diag_error).child(error.clone())).into_any_element());
        }
        rows
    }

    fn ssh_form(&mut self, rows: &mut Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) {
        let t = *cx.tokens();
        let saved = self.saved.as_ref();
        rows.push(row().child(div().min_w_0().flex_1().text_role(typography::DESCRIPTION, cx).text_color(t.fg_soft).child(tr(
            "Use a known OpenSSH host and an installed Orcharness server. Get the SHA-256 of harness.json from a trusted copy. Connect checks the package and opens the remote service.",
            "Utilise un hôte connu d’OpenSSH avec le serveur Orcharness installé. Relève le SHA-256 de harness.json sur une copie de confiance. La connexion vérifie le paquet et ouvre le service distant.",
        ))).into_any_element());
        for (key, title, placeholder, initial) in [
            ("destination", tr("SSH host", "Hôte SSH"), tr("Alias or user@host", "Alias ou compte@hôte"), saved.map(|s| s.destination.as_str())),
            ("project", tr("Linux project", "Projet Linux"), "/srv/projet", saved.map(|s| s.project.as_str())),
            ("package", tr("Server package", "Paquet serveur"), "/opt/orcharness-server", saved.map(|s| s.package.as_str())),
            ("digest", "SHA-256", tr("Expected hash of harness.json", "Empreinte attendue de harness.json"), saved.map(|s| s.manifest_sha256.as_str())),
        ] {
            let input = self.fields.get(key, initial, false, |s| s.placeholder(placeholder), Self::ssh_edited, window, cx);
            rows.push(row().flex_wrap()
                .child(div().w(px(118.0)).child(title))
                .child(field(&input, window, cx).id(gpui_kit::ElementId::Name(format!("ssh-{key}").into()))
                    .aria_label(title).flex_1().min_w(px(160.0))).into_any_element());
        }
        let page = cx.entity().downgrade();
        let kind = segmented("ssh-kind", &self.kind,
            vec![
                (HarnessKind::Kernel, tr("Remote Kernel", "Kernel distant").into()),
                (HarnessKind::Bash, tr("Remote Bash", "Bash distant").into()),
            ],
            move |kind, _, cx| {
                let _ = page.update(cx, |page, cx| { page.kind = kind; cx.notify(); });
            }, cx);
        let page = cx.entity().downgrade();
        let engine = segmented("ssh-engine", &self.engine,
            vec![("codex", "Codex".into()), ("claude", "Claude Code".into()), ("opencode", "OpenCode".into())],
            move |engine, _, cx| {
                let _ = page.update(cx, |page, cx| { page.engine = engine; cx.notify(); });
            }, cx);
        rows.push(row().flex_wrap().justify_between().child(kind).child(engine).into_any_element());
        let target = self.target(cx);
        let connect = tr("Connect via SSH", "Connexion SSH");
        let mut actions = row().flex_wrap()
            .child(Button::new("ssh-connect").tone(Tone::Raised).name(connect).label(connect)
                .disabled(["destination", "package", "project", "digest"].iter().any(|key| !self.fields.filled(key, true, cx)))
                .on_click(cx.listener(|page, _, window, cx| page.ssh_connect(window, cx))))
            .child(label(tr("Collapse SSH", "Replier SSH")).tone(Tone::Ghost)
                .on_click(cx.listener(|page, _, _, cx| { page.expanded = false; cx.notify(); })));
        if self.saved.is_some() {
            actions = actions.child(label(tr("Forget saved target", "Oublier la cible")).tone(Tone::Ghost)
                .on_click(cx.listener(|page, _, window, cx| {
                    match ssh::forget(&storage(cx)) {
                        Ok(()) => {
                            page.saved = None;
                            for key in ["destination", "package", "digest", "project"] {
                                page.fields.drop_field(key, window, cx);
                            }
                            page.error = None;
                        }
                        Err(error) => page.error = Some(error),
                    }
                    cx.notify();
                })));
        }
        rows.push(actions.into_any_element());
        if self.fields.filled(&draft(&target), true, cx) {
            rows.push(row().child(div().flex_1().min_w_0().text_color(t.fg_soft).child(tr(
                "Reconnect to this target to see your unsent draft.",
                "Reconnecte cette cible pour retrouver ton brouillon.",
            ))).into_any_element());
        }
    }

    fn ssh_session(&mut self, session: &Session, rows: &mut Vec<AnyElement>, window: &mut Window, cx: &mut Context<Self>) {
        let t = *cx.tokens();
        let target = session.target();
        let saved = self.saved.as_ref() == Some(target);
        let save = if saved { tr("Forget target", "Oublier la cible") }
            else if self.saved.is_some() { tr("Replace saved target", "Remplacer la cible mémorisée") }
            else { tr("Remember target", "Mémoriser la cible") };
        let engine = match target.engine.as_str() {
            "codex" => "Codex", "claude" => "Claude Code", "opencode" => "OpenCode", other => other,
        };
        let name = format!("{} · {} · {}", session.machine(), target.kind.name(), engine);
        rows.push(row().flex_wrap()
            .child(div().min_w_0().flex_1()
                .child(div().id("ssh-host").role(Role::Label).aria_label(name.clone()).child(name))
                .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_soft)
                    .child(format!("{} · {}", target.project, session.build()))))
            .child(Button::new("ssh-disconnect").label(tr("Disconnect", "Déconnecter"))
                .description(tr("The session stays on the server.", "La session reste sur le serveur."))
                .on_click(cx.listener(|page, _, _, cx| page.ssh_close(cx)))).into_any_element());
        rows.push(row().flex_wrap()
            .child(div().flex_1().min_w(px(150.0)).text_role(typography::DESCRIPTION, cx)
                .text_color(t.fg_soft).child(tr(
                    "Remember the host, paths, hash and engine in this profile. Reconnection is manual.",
                    "Garde l’hôte, les chemins, l’empreinte et le moteur dans ce profil. La reconnexion reste manuelle.",
                )))
            .child(Button::new("ssh-remember").tone(Tone::Ghost).label(save)
                .on_click(cx.listener(|page, _, _, cx| page.ssh_save(cx)))).into_any_element());
        let View { phase, detail, messages, .. } = &self.view;
        let line = if self.action == Some(Action::Submit) {
            tr("Checking delivery…", "Vérification de l’envoi…")
        } else if self.action == Some(Action::Stop) {
            tr("Stopping the turn…", "Arrêt du tour…")
        } else if self.action == Some(Action::Reset) {
            tr("Preparing a session…", "Préparation de la session…")
        } else if self.stale {
            if self.busy { tr("Reading…", "Lecture…") }
            else { tr("Last known state. Refresh or reconnect.", "Dernier état connu. Actualise ou reconnecte-toi.") }
        } else if !session.account_ready() && *phase == Phase::Empty {
            tr("No account for this engine on the server.", "Aucun compte disponible pour ce moteur sur le serveur.")
        } else { status(*phase) };
        let mut controls = row().flex_wrap()
            .child(div().flex_1().min_w(px(108.0)).id("ssh-status").role(Role::Status).aria_label(line).child(line))
            .child(Button::new("ssh-refresh").label(tr("Refresh session", "Actualiser le fil"))
                .disabled(!self.can(Action::Read)).on_click(cx.listener(|page, _, window, cx| page.ssh_act(Action::Read, window, cx))));
        if matches!(phase, Phase::Waiting | Phase::Running) {
            controls = controls.child(Button::new("ssh-stop").tone(Tone::Warn).label(tr("Stop turn", "Arrêter le tour"))
                .disabled(!self.can(Action::Stop)).on_click(cx.listener(|page, _, window, cx| page.ssh_act(Action::Stop, window, cx))));
        }
        if matches!(phase, Phase::Closed | Phase::Failed | Phase::Resumable) {
            controls = controls.child(Button::new("ssh-new").label(tr("New session", "Nouvelle session"))
                .description(tr("Leave this thread on the server.", "Le fil actuel reste sur le serveur."))
                .disabled(!self.can(Action::Reset)).on_click(cx.listener(|page, _, window, cx| page.ssh_act(Action::Reset, window, cx))));
        }
        rows.push(controls.into_any_element());
        let masked = if self.stale { None } else { session.host_identity_masked() };
        rows.push(super::super::identity_row("ssh-host-identity", masked, cx));
        if session.account_ready() && !session.can_stop_turn() && !self.stale {
            let note = tr(
                "This server cannot stop a specific turn. Update the server to enable this action.",
                "Ce serveur ne peut pas arrêter un tour précis. Mets-le à jour pour activer cette action.",
            );
            rows.push(row().child(div().flex_1().min_w_0().id("ssh-stop-unavailable").role(Role::Status)
                .aria_label(note).text_role(typography::DESCRIPTION, cx).text_color(t.fg_soft)
                .child(note)).into_any_element());
        }
        if let Some(detail) = detail {
            rows.push(row().child(div().flex_1().min_w_0().id("ssh-detail").role(Role::Status)
                .aria_label(detail.clone()).text_color(t.diag_warning).child(detail.clone())).into_any_element());
        }
        if !session.account_ready() && !self.stale {
            rows.push(row().child(div().flex_1().min_w_0().text_color(t.diag_warning).child(tr(
                "Sign in to the engine on this server, then reconnect. No local credentials are sent.",
                "Connecte le moteur sur ce serveur puis rétablis la liaison. Tes identifiants locaux restent ici.",
            ))).into_any_element());
        }
        for (index, message) in messages.iter().enumerate() {
            let who = if message.user { tr("You", "Toi") } else { "Agent" };
            rows.push(row().child(div().flex_1().min_w_0()
                .child(div().text_role(typography::DESCRIPTION, cx).text_color(t.fg_soft).child(who))
                .child(div().id(("ssh-message", index)).role(Role::Label)
                    .aria_label(message.text.clone()).child(message.text.clone()))).into_any_element());
        }
        let key = draft(target);
        let input = self.fields.get(&key, None, false,
            |s| s.placeholder(tr_format!("Message to {}", "Message pour {}", target.destination)),
            Self::ssh_edited, window, cx);
        let text = self.fields.value(&key, cx);
        if *phase == Phase::Closed {
            let note = tr(
                "This session cannot be resumed here. Refresh the thread or start a new session to use your draft.",
                "Reprise indisponible sur ce fil. Actualise-le ou ouvre une nouvelle session pour utiliser ton brouillon.",
            );
            rows.push(row().child(div().flex_1().min_w_0().id("ssh-resume-unavailable").role(Role::Status)
                .aria_label(note).text_role(typography::DESCRIPTION, cx).text_color(t.fg_soft)
                .child(note)).into_any_element());
        }
        let error = ssh::message_error(&text);
        let send = if *phase == Phase::Resumable {
            tr("Resume and send", "Reprendre et envoyer")
        } else {
            tr("Send via SSH", "Envoyer par SSH")
        };
        rows.push(row().flex_wrap().child(field(&input, window, cx).id("ssh-message-input").flex_1().min_w(px(135.0)))
            .child(Button::new("ssh-submit").tone(Tone::Raised).name(send).label(send)
                .disabled(!self.can(Action::Submit) || error.is_some())
                .on_click(cx.listener(|page, _, window, cx| page.ssh_act(Action::Submit, window, cx)))).into_any_element());
        if let Some(reason) = error.filter(|_| !text.trim().is_empty()) {
            rows.push(row().child(div().flex_1().min_w_0().text_color(t.diag_warning)
                .id("ssh-message-error").role(Role::Status).aria_label(reason).child(reason)).into_any_element());
        }
    }
}
